//! ファイルを内容のハッシュで管理し、各作業ディレクトリに独立したコピーを展開する。
use anyhow::{Context, Result, ensure};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, io::Write, path::Path};

/// 保存したファイルの内容と実行権限を表す。
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct Blob {
    /// 保存先のキーとなるファイル内容の SHA-256 ハッシュ。
    pub hash: String,
    /// 復元時に実行権限を付けるかどうか。
    pub executable: bool,
}
/// プロジェクト内の相対パスと保存したファイルの対応表。
pub type Tree = BTreeMap<String, Blob>;

/// ハッシュをキーに不変のファイル一覧を管理する。
pub struct Trees(
    /// ファイル一覧の保存先ディレクトリ。
    pub std::path::PathBuf,
);
impl Trees {
    /// ファイル一覧を保存し、既存の場合も内容を検証する。
    pub fn put(&self, tree: &Tree) -> Result<String> {
        let data = serde_json::to_vec(tree)?;
        let id = digest(&data);
        let path = self.0.join(format!("{id}.json"));
        if path.try_exists()? {
            self.get(&id)?;
        } else {
            atomic(&path, &data)?;
        }
        Ok(id)
    }
    /// 保存したバイト列をハッシュで照合してから一覧を復元する。
    pub fn get(&self, id: &str) -> Result<Tree> {
        ensure!(
            id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid tree id"
        );
        let data = fs::read(self.0.join(format!("{id}.json")))?;
        ensure!(digest(&data) == id, "corrupt tree {id}");
        Ok(serde_json::from_slice(&data)?)
    }
}
/// 異なる表記の同一パスやファイルとディレクトリの重複を拒否する。
pub fn validate_tree(tree: &Tree) -> Result<()> {
    let mut seen = BTreeMap::new();
    for file in tree.keys() {
        valid_path(file)?;
        for path in file
            .match_indices('/')
            .map(|(i, _)| &file[..i])
            .chain([file.as_str()])
        {
            let entry = (path, path == file);
            ensure!(
                *seen.entry(path.to_lowercase()).or_insert(entry) == entry,
                "path collision: {file}"
            );
        }
    }
    Ok(())
}

/// ファイル内容の SHA-256 ハッシュを十六進数で返す。
pub fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Core の設定ファイルから読み込む項目。
#[derive(Deserialize)]
struct Config {
    /// 未管理のファイルに適用する除外パターンの一覧。
    ignore: Vec<String>,
}

/// 除外パターンの原文と照合用のルールを保持する。
#[derive(Clone)]
pub struct Ignore {
    /// 検証後の設定変更を検出するために保持するパターンの原文。
    pub patterns: Vec<String>,
    /// パスの照合に使う解析済みの除外ルール。
    matcher: Gitignore,
}

impl Ignore {
    /// Core に設定がなければ初期設定を作り、除外パターンを読み込む。
    pub fn load(root: &Path) -> Result<Self> {
        let path = root.join("config.toml");
        if !path.try_exists()? {
            fs::File::create_new(&path)?.write_all(include_bytes!("../config.toml"))?;
        }
        let config: Config =
            toml::from_str(&fs::read_to_string(&path)?).context("invalid Core config.toml")?;
        let mut builder = GitignoreBuilder::new("");
        builder.case_insensitive(true)?;
        for pattern in &config.ignore {
            builder
                .add_line(None, pattern)
                .with_context(|| format!("invalid ignore pattern: {pattern}"))?;
        }
        Ok(Self {
            patterns: config.ignore,
            matcher: builder.build()?,
        })
    }

    /// 管理中のファイルとその親を残し、それ以外は親ディレクトリも含めて除外を判定する。
    pub fn excluded(&self, key: &str, is_dir: bool, tracked: &Tree) -> bool {
        if tracked.contains_key(key) {
            return false;
        }
        let path = Path::new(key);
        let ignored = path
            .ancestors()
            .take_while(|p| !p.as_os_str().is_empty())
            .any(|p| self.matcher.matched(p, is_dir || p != path).is_ignore());
        if !ignored || !is_dir {
            return ignored;
        }
        let prefix = format!("{key}/");
        tracked
            .range(prefix.clone()..)
            .next()
            .is_none_or(|(p, _)| !p.starts_with(&prefix))
    }
}

/// 各パス要素を検査し、不正な相対パスや予約名を拒否する。
pub fn valid_path(path: &str) -> Result<()> {
    for p in path.split('/') {
        ensure!(
            !p.is_empty()
                && !p.ends_with(['.', ' '])
                && !p.contains([':', '\\', '#', '<', '>', '"', '|', '?', '*'])
                && !p.chars().any(char::is_control),
            "invalid path: {path:?}"
        );
        let stem = p.split('.').next().unwrap().to_ascii_uppercase();
        ensure!(
            !matches!(stem.as_str(), "CON" | "AUX" | "NUL" | "PRN")
                && !matches!(
                    stem.as_bytes(),
                    [b'C', b'O', b'M', b'0'..=b'9'] | [b'L', b'P', b'T', b'0'..=b'9']
                ),
            "reserved path"
        );
    }
    Ok(())
}

/// 指定先がリンクではない実ディレクトリであることを確認する。
pub fn directory(path: &Path) -> Result<()> {
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_dir() && !link(&meta),
        "expected real directory {path:?}"
    );
    Ok(())
}

// シンボリックリンクまたは Windows の再解析ポイントかどうかを判定する。
fn link(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        m.is_symlink()
    }
}

/// 同じディレクトリ内の一時ファイルを使って保存先を一括で置き換える。
pub fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("missing parent")?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    #[cfg(unix)]
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}

/// ファイルの内容をハッシュ単位で保存・復元する。
pub struct Objects(
    /// ハッシュをファイル名として使う保存先ディレクトリ。
    pub std::path::PathBuf,
);
impl Objects {
    /// 保存内容を照合して UTF-8 テキストとして読み出す。
    pub fn text(&self, blob: &Blob) -> Result<String> {
        String::from_utf8(self.get(blob)?).context("invalid UTF-8")
    }

    /// 保存した内容を読み出し、ハッシュが一致することを確認する。
    pub fn get(&self, b: &Blob) -> Result<Vec<u8>> {
        let data = fs::read(self.0.join(&b.hash))?;
        ensure!(digest(&data) == b.hash, "corrupt object {}", b.hash);
        Ok(data)
    }
    /// 同じ内容のデータを再利用し、ハッシュと実行権限を返す。
    pub fn put(&self, data: &[u8], executable: bool) -> Result<Blob> {
        let b = Blob {
            hash: digest(data),
            executable,
        };
        let path = self.0.join(&b.hash);
        if !path.try_exists()? {
            atomic(&path, data)?;
        } else {
            self.get(&b)?;
        }
        Ok(b)
    }
    /// 除外対象を飛ばしてファイル一覧を作り、必要に応じて内容を保存する。
    pub fn scan(&self, root: &Path, save: bool, ignore: &Ignore, tracked: &Tree) -> Result<Tree> {
        self.scan_with(root, save, |path, dir| {
            Ok(ignore.excluded(path, dir, tracked))
        })
    }
    /// 内容を読み込む前に各パスの除外判定と書き込み制限の検査を行う。
    pub fn scan_with(
        &self,
        root: &Path,
        save: bool,
        excluded: impl Fn(&str, bool) -> Result<bool>,
    ) -> Result<Tree> {
        directory(root)?;
        let mut out = Tree::new();
        let mut stack = vec![String::new()];
        let mut seen = std::collections::BTreeSet::new();
        while let Some(prefix) = stack.pop() {
            for entry in fs::read_dir(root.join(&prefix))? {
                let entry = entry?;
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("non UTF-8 filename"))?;
                let key = format!("{prefix}{name}");
                let m = entry.path().symlink_metadata()?;
                if excluded(&key, m.is_dir())? {
                    continue;
                }
                valid_path(&key)?;
                ensure!(seen.insert(key.to_lowercase()), "case collision: {key}");
                ensure!(!link(&m), "links not supported: {key}");
                if m.is_dir() {
                    stack.push(format!("{key}/"));
                    continue;
                }
                ensure!(m.is_file(), "not a file: {key}");
                #[cfg(unix)]
                let executable = {
                    use std::os::unix::fs::PermissionsExt;
                    m.permissions().mode() & 0o111 != 0
                };
                #[cfg(not(unix))]
                let executable = false;
                let bytes = fs::read(entry.path())?;
                let b = if save {
                    self.put(&bytes, executable)?
                } else {
                    Blob {
                        hash: digest(&bytes),
                        executable,
                    }
                };
                out.insert(key, b);
            }
        }
        Ok(out)
    }

    /// 空のディレクトリに保存済みのファイル一式を復元する。
    pub fn checkout(&self, tree: &Tree, root: &Path) -> Result<()> {
        directory(root)?;
        ensure!(
            fs::read_dir(root)?.next().is_none(),
            "destination must be empty"
        );
        for (key, b) in tree {
            self.restore(root, key, b)?;
        }
        Ok(())
    }
    /// 保存した内容と実行権限を既存ファイルに上書きせず復元する。
    pub fn restore(&self, root: &Path, key: &str, b: &Blob) -> Result<()> {
        valid_path(key)?;
        let data = self.get(b)?;
        let path = root.join(key);
        fs::create_dir_all(path.parent().unwrap())?;
        let mut f = fs::File::create_new(path)?;
        f.write_all(&data)?;
        #[cfg(unix)]
        if b.executable {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(fs::Permissions::from_mode(0o755))?;
        }
        Ok(())
    }
}
