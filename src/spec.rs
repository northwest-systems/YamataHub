use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, io::Write, path::Path};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SpecError {
    #[error(transparent)]
    Io(#[from] std::io::Error), // 仕様ファイルの読み書きに失敗したときのエラー
    #[error(transparent)]
    Encode(#[from] toml::ser::Error), // 設定データをTOML形式のテキストへ変換できなかったエラー
    #[error("invalid spec: {0}")]
    Invalid(String), // 仕様書の書式違反・参照先不在・禁止IDなどの入力エラー
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ProjectConfig {
    pub project_id: String, // このプロジェクトを他と区別するための一意な識別ID（UUID）
    pub name: String,       // 画面やログに表示するプロジェクト名
    pub default_adapter: Option<String>, // 指定がないときに自動で使うAI実行環境の名前（未設定ならNone）
}

#[derive(Debug, Serialize, Deserialize)]
struct IntentHeader {
    id: String,         // 元の依頼文ファイルを見分けるID
    rev: u32,           // 依頼文を書き換えた回数（改訂番号、1から増加）
    actor: String,      // この依頼文を書いた人またはAIの名前
    created_at: String, // この依頼文が作られた日時（例: 2026-12-13T00:00:00Z）
}

#[derive(Debug)]
pub struct IntentDoc {
    pub id: String,         // 元の依頼文ファイルを見分けるID
    pub rev: u32,           // 依頼文を書き換えた回数（改訂番号）
    pub actor: String,      // この依頼文を書いた人またはAIの名前
    pub created_at: String, // この依頼文が作られた日時
    pub raw_text: String,   // 見出し設定（+++区切り）を除いた依頼本文のテキストそのまま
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

#[derive(Debug, Serialize, Deserialize)]
pub struct Clause {
    pub id: String,        // 個別の仕様項目を見分けるID
    pub intent_id: String, // この仕様の元になった依頼文ファイルのID
    pub area: String,      // この仕様が関わる機能グループ名（例: spec, ui）
    #[serde(default)]
    pub supersedes: Vec<String>, // この新しい仕様で上書き・廃止した古い仕様IDの一覧
    pub source_anchor: String, // 元の依頼文のどの部分から作った仕様かを示す目印
    pub origin: ClauseOrigin, // 仕様の出どころ（explicit: ユーザーの直接指示 / derived: 指示からの導出 / assumption: AIの推測）
    pub resolution: ClauseResolution, // 人間の承認状態（unresolved: 承認が必要 / confirmed: 承認済み / superseded: 新仕様へ置き換え済み）
    pub statement: String,            // この仕様で満たすべき内容を1文で表した説明
    pub expected: ExpectedSpec,       // 変える点・変えてはいけない点・具体的な入出力例
    pub authorization: AuthorizationSpec, // AIに許すファイルの読み取り・書き換え・外部送信・ライブラリ変更の範囲
    pub verification: VerificationRef, // 完了条件となる自動テスト一覧と、人間の確認が必要かの設定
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

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClauseOrigin {
    Explicit,   // 直接指示: ユーザーが依頼文ではっきり指定した仕様
    Derived,    // 導出: 直接指示を実現するために必然的に決まる仕様
    Assumption, // AIの推測: 依頼文にない細部をAIが補った仕様（unresolvedの間は人間の承認が必要）
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClauseResolution {
    Unresolved, // 承認が必要: まだ人間が内容を確認・承認していない状態
    Confirmed,  // 承認済み: 人間が確認し、正式な仕様として確定した状態
    Superseded, // 置き換え済み: 後から作られた新しい仕様に更新され無効になった状態
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ExpectedSpec {
    pub changes: Vec<String>,  // 今回の作業で新しく変える・追加する動作の一覧
    pub preserve: Vec<String>, // 今回の作業で壊してはいけない既存の動作一覧
    pub examples: Vec<ClauseExample>, // 仕様の解釈違いを防ぐための具体的な入力と期待出力の例
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ClauseExample {
    pub case: String,     // 具体例の名前（例: 空文字のとき）
    pub input: String,    // テストで与える入力値や前提条件
    pub expected: String, // その入力に対して返るべき正しい結果
}

#[derive(Debug, Serialize, Deserialize)]
pub struct AuthorizationSpec {
    pub read: Vec<String>,        // AIに読み取りを許すファイルパスのパターン一覧
    pub write: Vec<String>,       // AIに作成・変更を許すファイルパスのパターン一覧
    pub export: Vec<String>,      // 外部のAIサービスへ中身を送信してよいファイルパスのパターン一覧
    pub dependency_changes: bool, // 外部ライブラリの追加・変更を許すか（true: 許可 / false: 禁止）
    pub allowed_public_symbols: Vec<String>, // 外部公開（pub）として追加・変更を許す関数名や型名の一覧
}

#[derive(Debug, Serialize, Deserialize)]
pub struct VerificationRef {
    pub required_checks: Vec<String>, // 合格が必須の自動テスト設定ID一覧
    pub manual_checks: Vec<String>,   // 人間が手作業で確認する項目の一覧
    pub confirm_modes: Vec<ConfirmMode>, // 自動テスト後にどう人間へ確認を求めるかの一覧（auto: 自動通過 / review: 承認が必要 等）
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfirmMode {
    Auto,    // 自動通過: 自動テストに合格すれば人間の確認なしで進める
    Notify,  // 事後通知: 自動で進めつつ、完了した事実だけ人間へ知らせる
    Review,  // コード承認が必要: 人間がコード差分を見て承認するまで止める
    Preview, // 見た目確認が必要: 人間が画面や生成物を見て承認するまで止める
    Manual,  // 手動確認が必要: 人間が実機・手作業で動作確認するまで止める
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CheckPolicy {
    pub check_id: String,              // この自動テスト設定を見分けるID
    pub command: Vec<String>,          // 実行するコマンドと引数の配列（シェル経由にせず直接実行）
    pub protected_inputs: Vec<String>, // AIが勝手に書き換えてはいけないテストや設定ファイルのパス一覧
    pub min_executed_tests: u32,       // テスト0件で合格扱いになるのを防ぐ最低実行テスト件数
    pub timeout_secs: u64,             // テスト実行を強制打ち切りするまでの最大秒数
}

#[derive(Debug)]
pub struct SpecSnapshot {
    pub project: ProjectConfig, // 読み込んだプロジェクト基本設定（.yamata/project.toml）
    pub intents: BTreeMap<String, IntentDoc>, // 読み込んだ全依頼文ファイル（ID -> 依頼文）
    pub clauses: BTreeMap<String, Clause>, // 読み込んだ全仕様項目（ID -> 仕様項目）
    pub checks: BTreeMap<String, CheckPolicy>, // 読み込んだ全自動テスト設定（ID -> テスト設定）
    pub file_digests: BTreeMap<String, String>, // .yamata内の各ファイルごとの内容ハッシュ値（改変検知用）
    pub spec_digest: String, // 全仕様ファイルをまとめた全体のハッシュ値（どこかが1文字変わると変化）
}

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
