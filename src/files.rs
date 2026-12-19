//! Content-addressed file storage. Live workspaces are ordinary, independent copies.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, io::Write, path::Path};

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct Blob {
    pub hash: String,
    pub executable: bool,
}
pub type Tree = BTreeMap<String, Blob>;

pub fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn excluded(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    matches!(
        n.as_str(),
        ".git" | "node_modules" | "target" | "dist" | "__pycache__" | ".venv" | ".env"
    ) || n.starts_with(".env.")
        || n.ends_with(".pem")
        || n.ends_with(".key")
}

pub fn valid_path(path: &str) -> Result<()> {
    for p in path.split('/') {
        ensure!(
            !p.is_empty()
                && !p.ends_with(['.', ' '])
                && !p.contains([':', '\\', '#'])
                && !p.chars().any(char::is_control)
                && !excluded(p),
            "invalid or excluded path: {path:?}"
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

pub fn directory(path: &Path) -> Result<()> {
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_dir() && !link(&meta),
        "expected real directory {path:?}"
    );
    Ok(())
}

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

pub struct Objects(pub std::path::PathBuf);
impl Objects {
    pub fn get(&self, b: &Blob) -> Result<Vec<u8>> {
        let data = fs::read(self.0.join(&b.hash))?;
        ensure!(digest(&data) == b.hash, "corrupt object {}", b.hash);
        Ok(data)
    }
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
    pub fn scan(&self, root: &Path, save: bool) -> Result<Tree> {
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
                if excluded(&name) {
                    continue;
                }
                let key = format!("{prefix}{name}");
                valid_path(&key)?;
                ensure!(seen.insert(key.to_lowercase()), "case collision: {key}");
                let m = entry.path().symlink_metadata()?;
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

    pub fn checkout(&self, tree: &Tree, root: &Path) -> Result<()> {
        directory(root)?;
        ensure!(
            fs::read_dir(root)?.next().is_none(),
            "destination must be empty"
        );
        for (key, b) in tree {
            valid_path(key)?;
            let path = root.join(key);
            fs::create_dir_all(path.parent().unwrap())?;
            let mut f = fs::File::create_new(path)?;
            f.write_all(&self.get(b)?)?;
            #[cfg(unix)]
            if b.executable {
                use std::os::unix::fs::PermissionsExt;
                f.set_permissions(fs::Permissions::from_mode(0o755))?;
            }
        }
        Ok(())
    }
}
