use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, io::Write, path::Path};
use thiserror::Error;

/// 仕様の読み書きや検証で発生するエラー。
#[derive(Debug, Error)]
pub enum SpecError {
    /// 仕様ファイルの読み書きに失敗した。
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// 設定を TOML に変換できなかった。
    #[error(transparent)]
    Encode(#[from] toml::ser::Error),
    /// 書式、参照先、識別子などに問題がある。
    #[error("invalid spec: {0}")]
    Invalid(String),
}

/// プロジェクトの基本設定。
#[derive(Debug, Serialize, Deserialize)]
pub struct ProjectConfig {
    /// プロジェクトを一意に識別する ID。
    pub project_id: String,
    /// 画面やログに表示するプロジェクト名。
    pub name: String,
    /// 既定の AI 実行環境の名前。
    pub default_adapter: Option<String>,
}

/// 依頼文の先頭に記録する TOML ヘッダー。
#[derive(Debug, Serialize, Deserialize)]
struct IntentHeader {
    /// 依頼文の識別子。
    id: String,
    /// 依頼文の改訂番号。
    rev: u32,
    /// 依頼文を作成した人または AI の名前。
    actor: String,
    /// 依頼文の作成日時。
    created_at: String,
}

/// 依頼文のヘッダー情報と元の本文。
#[derive(Debug)]
pub struct IntentDoc {
    /// 依頼文の識別子。
    pub id: String,
    /// 依頼文の改訂番号。
    pub rev: u32,
    /// 依頼文を作成した人または AI の名前。
    pub actor: String,
    /// 依頼文の作成日時。
    pub created_at: String,
    /// ヘッダーを除き、改行を含めて保持した本文。
    pub raw_text: String,
}

impl IntentDoc {
    /// Markdown の先頭にある TOML と本文を読み取り、意図を表す文書に変換する。
    pub fn parse_markdown(markdown: &str) -> Result<Self, SpecError> {
        reject_conflicts(markdown)?;
        let delimiter = |line: &str| matches!(line, "+++\n" | "+++\r\n" | "+++");
        let mut lines = markdown.split_inclusive('\n');
        let invalid = || SpecError::Invalid("expected +++ intent frontmatter".into());
        if !lines.next().is_some_and(delimiter) {
            return Err(invalid());
        }
        let mut frontmatter = String::new();
        for line in lines.by_ref() {
            if delimiter(line) {
                let header: IntentHeader = parse_toml(&frontmatter, "intent frontmatter")?;
                validate_id(&header.id)?;
                return Ok(Self {
                    id: header.id,
                    rev: header.rev,
                    actor: header.actor,
                    created_at: header.created_at,
                    raw_text: lines.collect(),
                });
            }
            frontmatter.push_str(line);
        }
        Err(invalid())
    }

    /// 識別子と本文を検査し、TOML のヘッダーを付けた Markdown を生成する。
    pub fn to_markdown(&self) -> Result<String, SpecError> {
        validate_id(&self.id)?;
        reject_conflicts(&self.raw_text)?;
        let header = toml::to_string(&IntentHeader {
            id: self.id.clone(),
            rev: self.rev,
            actor: self.actor.clone(),
            created_at: self.created_at.clone(),
        })?;
        Ok(format!("+++\n{header}+++\n{}", self.raw_text))
    }
}

/// 依頼文から定めた仕様項目と、その実装・検証の条件。
#[derive(Debug, Serialize, Deserialize)]
pub struct Clause {
    /// 仕様項目の識別子。
    pub id: String,
    /// 元の依頼文の識別子。
    pub intent_id: String,
    /// 対象となる機能の分類。
    pub area: String,
    /// この項目が置き換える旧仕様の識別子一覧。
    #[serde(default)]
    pub supersedes: Vec<String>,
    /// 根拠となる依頼文の箇所を示す目印。
    pub source_anchor: String,
    /// 仕様項目を定めた根拠。
    pub origin: ClauseOrigin,
    /// 仕様項目の承認・置き換え状況。
    pub resolution: ClauseResolution,
    /// 満たすべき要件をまとめた一文。
    pub statement: String,
    /// 変更する動作と維持する動作の定義。
    pub expected: ExpectedSpec,
    /// 作業中に許可する操作の範囲。
    pub authorization: AuthorizationSpec,
    /// 完了に必要な検査と確認方法。
    pub verification: VerificationRef,
}

impl Clause {
    /// 条項の確認方法に人のレビューが含まれるかを判定する。
    pub fn requires_human_review(&self) -> bool {
        self.verification.confirm_modes.iter().any(|mode| {
            matches!(
                mode,
                ConfirmMode::Review | ConfirmMode::Preview | ConfirmMode::Manual
            )
        }) || (self.origin == ClauseOrigin::Assumption
            && self.resolution == ClauseResolution::Unresolved)
    }
}

/// 仕様項目の根拠の種類。
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClauseOrigin {
    /// ユーザーが依頼文に明記した要件。
    Explicit,
    /// 明記された要件から導いた仕様。
    Derived,
    /// 依頼文にない内容を AI が補った仮定。
    Assumption,
}

/// 仕様項目の承認・置き換え状況。
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClauseResolution {
    /// 人の承認を待っている。
    Unresolved,
    /// 人が内容を確認して承認した。
    Confirmed,
    /// 新しい仕様項目に置き換えられた。
    Superseded,
}

/// 仕様項目が求める動作とその具体例。
#[derive(Debug, Serialize, Deserialize)]
pub struct ExpectedSpec {
    /// 追加または変更する動作の一覧。
    pub changes: Vec<String>,
    /// 維持すべき既存の動作の一覧。
    pub preserve: Vec<String>,
    /// 入力と期待結果の組み合わせ。
    pub examples: Vec<ClauseExample>,
}

/// 仕様項目の具体的な入出力例。
#[derive(Debug, Serialize, Deserialize)]
pub struct ClauseExample {
    /// 例を区別する名前。
    pub case: String,
    /// 与える入力や前提条件。
    pub input: String,
    /// 入力に対して期待する結果。
    pub expected: String,
}

/// 仕様項目ごとに AI に許可する操作の範囲。
#[derive(Debug, Serialize, Deserialize)]
pub struct AuthorizationSpec {
    /// 読み取りを許可するパスのパターン。
    pub read: Vec<String>,
    /// 作成や変更を許可するパスのパターン。
    pub write: Vec<String>,
    /// 内容の外部送信を許可するパスのパターン。
    pub export: Vec<String>,
    /// 依存ライブラリの追加や変更を許可するかどうか。
    pub dependency_changes: bool,
    /// 追加や変更を許可する公開関数や公開型の名前。
    pub allowed_public_symbols: Vec<String>,
}

/// 仕様項目の完了判定に使う検査と確認方法。
#[derive(Debug, Serialize, Deserialize)]
pub struct VerificationRef {
    /// 合格が必要な自動検査の識別子一覧。
    pub required_checks: Vec<String>,
    /// 人が手作業で確認する項目。
    pub manual_checks: Vec<String>,
    /// 自動検査後の通知や承認の方法。
    pub confirm_modes: Vec<ConfirmMode>,
}

/// 自動検査後に必要な確認方法。
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfirmMode {
    /// 人の確認を待たずに進める。
    Auto,
    /// 完了したことを人に通知する。
    Notify,
    /// コードの差分について人の承認を求める。
    Review,
    /// 画面や生成物の見た目について人の承認を求める。
    Preview,
    /// 人による動作確認を求める。
    Manual,
}

/// 自動検査の実行方法と合格条件。
#[derive(Debug, Serialize, Deserialize)]
pub struct CheckPolicy {
    /// 検査の識別子。
    pub check_id: String,
    /// 実行するコマンドと引数。
    pub command: Vec<String>,
    /// 変更から保護するテストや設定ファイルのパス。
    pub protected_inputs: Vec<String>,
    /// 合格に必要なテストの最小実行件数。
    pub min_executed_tests: u32,
    /// 検査を打ち切るまでの制限時間（秒）。
    pub timeout_secs: u64,
}

/// 読み込み時点の仕様一式と変更検出用のハッシュ。
#[derive(Debug)]
pub struct SpecSnapshot {
    /// プロジェクトの基本設定。
    pub project: ProjectConfig,
    /// 識別子ごとにまとめた依頼文。
    pub intents: BTreeMap<String, IntentDoc>,
    /// 識別子ごとにまとめた仕様項目。
    pub clauses: BTreeMap<String, Clause>,
    /// 識別子ごとにまとめた自動検査の設定。
    pub checks: BTreeMap<String, CheckPolicy>,
    /// 仕様ファイルの相対パスごとの内容ハッシュ。
    pub file_digests: BTreeMap<String, String>,
    /// 全ファイルの相対パスと内容ハッシュから計算した仕様全体のハッシュ。
    pub spec_digest: String,
}

/// 仕様ディレクトリの初期化と読み込みを担う。
pub struct SpecStore;

impl SpecStore {
    /// 仕様用のディレクトリとプロジェクト設定ファイルを作成する。
    pub fn init(repo_root: &Path, name: &str) -> Result<ProjectConfig, SpecError> {
        let root = repo_root.join(".yamata");
        for folder in ["intents", "clauses", "checks"] {
            fs::create_dir_all(root.join(folder))?;
        }
        let project = ProjectConfig {
            project_id: uuid::Uuid::new_v4().to_string(),
            name: name.into(),
            default_adapter: None,
        };
        let contents = toml::to_string(&project)?;
        fs::File::create_new(root.join("project.toml"))?.write_all(contents.as_bytes())?;
        Ok(project)
    }

    /// 仕様間の参照を検査し、各ファイルと仕様全体のハッシュを含むスナップショットを作る。
    pub fn load(repo_root: &Path) -> Result<SpecSnapshot, SpecError> {
        let root = repo_root.join(".yamata");
        let mut file_digests = BTreeMap::new();
        let project: ProjectConfig = parse_toml(
            &read_spec(&root, "project.toml", &mut file_digests)?,
            "project.toml",
        )?;
        validate_id(&project.project_id)?;
        let intents = load_dir(&root, "intents", "md", &mut file_digests, |text, _| {
            let intent = IntentDoc::parse_markdown(text)?;
            Ok((intent.id.clone(), intent))
        })?;
        let checks = load_dir(&root, "checks", "toml", &mut file_digests, |text, path| {
            let check: CheckPolicy = parse_toml(text, path)?;
            if check.command.is_empty() {
                return Err(SpecError::Invalid(format!("{path}: empty command")));
            }
            Ok((check.check_id.clone(), check))
        })?;
        let clauses = load_dir(&root, "clauses", "toml", &mut file_digests, |text, path| {
            let clause: Clause = parse_toml(text, path)?;
            for id in &clause.supersedes {
                validate_id(id)?;
            }
            if !intents.contains_key(&clause.intent_id) {
                return Err(SpecError::Invalid(format!(
                    "{path}: unknown intent {}",
                    clause.intent_id
                )));
            }
            for id in &clause.verification.required_checks {
                if !checks.contains_key(id) {
                    return Err(SpecError::Invalid(format!("{path}: unknown check {id}")));
                }
            }
            Ok((clause.id.clone(), clause))
        })?;
        let mut digest = Sha256::new();
        for (path, hash) in &file_digests {
            digest.update(path);
            digest.update([0]);
            digest.update(hash);
        }
        Ok(SpecSnapshot {
            project,
            intents,
            clauses,
            checks,
            file_digests,
            spec_digest: hex::encode(digest.finalize()),
        })
    }
}

// 識別子に使えない文字や Windows の予約名を拒否する。
fn validate_id(id: &str) -> Result<(), SpecError> {
    let device = id
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let numbered_device = device
        .strip_prefix("COM")
        .or_else(|| device.strip_prefix("LPT"));
    if id.is_empty()
        || id.starts_with('.')
        || id.ends_with('.')
        || id.contains("..")
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        || matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || matches!(numbered_device.map(str::as_bytes), Some([b'1'..=b'9']))
    {
        return Err(SpecError::Invalid(format!("invalid portable ID {id:?}")));
    }
    Ok(())
}

// 未解決のマージ競合を示す行があれば読み書きを拒否する。
fn reject_conflicts(text: &str) -> Result<(), SpecError> {
    if text.lines().any(|line| {
        let line = line.trim_start();
        ["<<<<<<<", "|||||||", ">>>>>>>"]
            .iter()
            .any(|marker| line.starts_with(marker))
    }) {
        return Err(SpecError::Invalid("git conflict marker".into()));
    }
    Ok(())
}

// TOML を指定の型に変換し、解析エラーにはファイルパスを添える。
fn parse_toml<T: DeserializeOwned>(text: &str, path: &str) -> Result<T, SpecError> {
    toml::from_str(text).map_err(|error| SpecError::Invalid(format!("{path}: {error}")))
}

// 仕様ファイルの文字コードと競合の有無を確認し、ハッシュを記録して本文を返す。
fn read_spec(
    root: &Path,
    path: &str,
    digests: &mut BTreeMap<String, String>,
) -> Result<String, SpecError> {
    let bytes = fs::read(root.join(path))?;
    let hash = hex::encode(Sha256::digest(&bytes));
    let text =
        String::from_utf8(bytes).map_err(|error| SpecError::Invalid(format!("{path}: {error}")))?;
    reject_conflicts(&text).map_err(|error| SpecError::Invalid(format!("{path}: {error}")))?;
    digests.insert(format!(".yamata/{path}"), hash);
    Ok(text)
}

// 指定の拡張子を持つ仕様ファイルを読み込み、ファイル名と識別子の一致を確認する。
fn load_dir<T>(
    root: &Path,
    folder: &str,
    extension: &str,
    digests: &mut BTreeMap<String, String>,
    parse: impl Fn(&str, &str) -> Result<(String, T), SpecError>,
) -> Result<BTreeMap<String, T>, SpecError> {
    let mut entries = BTreeMap::new();
    for entry in fs::read_dir(root.join(folder))? {
        let filename = entry?.file_name();
        let path = Path::new(&filename);
        if path.extension().and_then(|ext| ext.to_str()) != Some(extension) {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .ok_or_else(|| SpecError::Invalid(format!("invalid filename {filename:?}")))?;
        let relative = format!("{folder}/{stem}.{extension}");
        let (id, spec) = parse(&read_spec(root, &relative, digests)?, &relative)?;
        validate_id(&id)?;
        if stem != id {
            return Err(SpecError::Invalid(format!(
                "{relative}: ID {id:?} differs from filename"
            )));
        }
        entries.insert(id, spec);
    }
    Ok(entries)
}
