//! Base と Hub の状態を排他的に更新し、保存済みの内容から作業コピーを作る。
//! ロックは管理情報の保護に使い、検査コマンドを起動する前に解放する。
use crate::{
    files::{self, Ignore, Objects, Tree},
    scope::{self, DraftChange, Scope, ScopeKind},
};
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use uuid::Uuid;

/// Base と Hub を管理し、予約した範囲の変更を検証して取り込む。
#[derive(Parser)]
#[command(name = "yhub", version)]
pub struct Cli {
    /// Core の保存先。元のプロジェクトの外に指定する。
    #[arg(long, global = true)]
    home: Option<PathBuf>,
    /// 実行するサブコマンド。
    #[command(subcommand)]
    action: Action,
}

use ClauseStatus::*;
use DraftChange::*;
use files::{Blob, Trees};
/// 操作を選択するサブコマンド。
#[derive(Subcommand)]
enum Action {
    /// シェルに読み込む関数を出力する。
    Env {
        #[arg(default_value = "sh", value_parser = ["sh","bash","zsh","pwsh"])]
        shell: String,
    },
    /// 初期のBaseを取り込む。
    Init {
        /// 取り込むディレクトリ。
        source: Option<PathBuf>,
    },
    /// Baseと全作業の状態を表示する。
    Status,
    /// 未参照の保存データを回収する。
    Gc,
    /// 現在のBaseと履歴を参照する。
    #[command(subcommand)]
    Base(
        /// 実行するBaseの操作。
        BaseCmd,
    ),
    /// 検査設定を管理する。
    #[command(subcommand)]
    Check(
        /// 実行するCheckの操作。
        CheckCmd,
    ),
    /// 作業単位を管理する。
    #[command(subcommand)]
    Clause(
        /// 実行するClauseの操作。
        ClauseCmd,
    ),
    /// 作業コピーを管理する。
    #[command(subcommand)]
    Hub(
        /// 実行するHubの操作。
        HubCmd,
    ),
    /// 退避差分を管理する。
    #[command(subcommand)]
    Draft(
        /// 実行するDraftの操作。
        DraftCmd,
    ),
}
/// Baseの参照を選択するサブコマンド。
#[derive(Subcommand)]
enum BaseCmd {
    /// 登録元のディレクトリを表示する。
    Cd,
    /// 最新版とファイル一覧を表示する。
    Show,
    /// 版ごとの取り込み履歴を表示する。
    History,
    /// 予約可能な関数を列挙する。
    Functions {
        /// 対象ファイルの相対パス。
        file: String,
    },
    /// 最新版を書き出す。
    Export {
        /// 書き出し先のディレクトリ。
        dest: PathBuf,
    },
}
/// 検査設定の編集を選択するサブコマンド。
#[derive(Subcommand)]
enum CheckCmd {
    /// 検査を登録する。
    Create {
        /// 検査対象のファイルまたは関数。
        target: String,
        /// 検証用コピー内のテストパス。
        test: String,
        /// 外部テストの読み込み元。
        #[arg(long)]
        from: Option<PathBuf>,
        /// テストパスを引数に含む検査コマンド。
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// 登録済みの検査を列挙する。
    List,
    /// 検査の詳細を表示する。
    Show {
        /// 検査の識別子。
        check_id: String,
    },
    /// 検査条件を更新する。
    Update {
        /// 検査の識別子。
        check_id: String,
        /// 検査対象のファイルまたは関数。
        #[arg(long)]
        target: Option<String>,
        /// 検証用コピー内のテストパス。
        #[arg(long)]
        test: Option<String>,
        /// 外部テストの読み込み元。
        #[arg(long)]
        from: Option<PathBuf>,
        /// テストパスを引数に含む検査コマンド。
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// 検査を削除する。
    Delete {
        /// 検査の識別子。
        check_id: String,
    },
}
/// 作業単位の編集を選択するサブコマンド。
#[derive(Subcommand)]
enum ClauseCmd {
    /// 待機状態の作業を登録する。
    Create {
        /// 作業内容を表すタイトル。
        title: String,
        /// 編集対象のファイルまたは関数の一覧。
        #[arg(required = true)]
        targets: Vec<String>,
    },
    /// 作業を状態別に列挙する。
    List {
        /// 一覧に表示する作業状態。
        #[arg(long,value_parser=["stack","active","merged"])]
        status: Option<String>,
    },
    /// 作業とコメントを表示する。
    Show {
        /// 作業単位の識別子。
        clause_id: String,
    },
    /// タイトルや編集範囲を変更する。
    Update {
        /// 作業単位の識別子。
        clause_id: String,
        /// 作業内容を表すタイトル。
        #[arg(long)]
        title: Option<String>,
        /// 変更後の編集範囲。
        #[arg(long,num_args=1..)]
        scopes: Vec<String>,
    },
    /// 待機中の作業と退避差分を削除する。
    Delete {
        /// 作業単位の識別子。
        clause_id: String,
    },
    /// 作業コメントを管理する。
    #[command(subcommand)]
    Comment(
        /// 実行するCommentの操作。
        CommentCmd,
    ),
}
/// コメントの編集を選択するサブコマンド。
#[derive(Subcommand)]
enum CommentCmd {
    /// コメントを追加する。
    Create {
        /// 作業単位の識別子。
        clause_id: String,
        /// コメントの本文。
        body: String,
        /// コメントの作成者。
        #[arg(long, default_value = "user")]
        author: String,
    },
    /// コメントを列挙する。
    List {
        /// 作業単位の識別子。
        clause_id: String,
    },
    /// コメント本文を更新する。
    Update {
        /// 作業単位の識別子。
        clause_id: String,
        /// コメントの識別子。
        comment_id: String,
        /// コメントの本文。
        body: String,
    },
    /// コメントを削除する。
    Delete {
        /// 作業単位の識別子。
        clause_id: String,
        /// コメントの識別子。
        comment_id: String,
    },
}
/// 作業コピーの操作を選択するサブコマンド。
#[derive(Subcommand)]
enum HubCmd {
    /// 稼働中の作業コピーのパスを表示する。
    Cd { clause_id: String },
    /// 編集範囲を予約して作業を開始する。
    #[command(visible_alias = "activate")]
    Create {
        /// 作業単位の識別子。
        clause_id: String,
    },
    /// 稼働中の作業を列挙する。
    List,
    /// 作業コピーと承認状態を表示する。
    Show {
        /// 作業単位の識別子。
        clause_id: Option<String>,
    },
    /// 最新版の予約部分を表示する。
    Context {
        /// 作業単位の識別子。
        clause_id: Option<String>,
    },
    /// 取り込み候補の差分を表示する。
    Diff {
        /// 作業単位の識別子。
        clause_id: Option<String>,
    },
    /// 取り込み候補を検証する。
    Verify {
        /// 作業単位の識別子。
        clause_id: Option<String>,
    },
    /// 承認した候補を取り込む。
    Merge {
        /// 作業単位の識別子。
        clause_id: Option<String>,
        /// 検証時に発行された承認チケット。
        #[arg(long)]
        accept: String,
    },
    /// 作業を休止して予約を解除する。
    #[command(visible_alias = "stack")]
    Delete {
        /// 作業単位の識別子。
        clause_id: Option<String>,
        /// 編集内容を退避せずに破棄する。
        #[arg(long)]
        discard: bool,
    },
}
/// 退避差分の操作を選択するサブコマンド。
#[derive(Subcommand)]
enum DraftCmd {
    /// 作業を続けながら変更を退避する。
    Create {
        /// 作業単位の識別子。
        clause_id: Option<String>,
        /// 退避差分の補足メモ。
        #[arg(long, default_value = "")]
        note: String,
    },
    /// 退避差分を新しい順に表示する。
    List {
        /// 退避元の作業単位の識別子。
        #[arg(long)]
        clause: Option<String>,
    },
    /// 退避内容を表示する。
    Show {
        /// 退避差分の識別子。
        draft_id: String,
    },
    /// 補足メモを変更する。
    Update {
        /// 退避差分の識別子。
        draft_id: String,
        /// 退避差分の補足メモ。
        #[arg(long)]
        note: String,
    },
    /// 退避した変更を作業コピーに適用する。
    Apply {
        /// 作業単位の識別子。
        clause_id: Option<String>,
        /// 退避差分の識別子。
        draft_id: Option<String>,
    },
    /// 退避差分を削除する。
    Delete {
        /// 退避差分の識別子。
        draft_id: String,
    },
}

/// タイトルとコメントを保存する作業文書。
#[derive(Serialize, Deserialize, Clone, Debug)]
struct ClauseDoc {
    /// 作業単位の識別子。
    id: String,
    /// 作業内容を表すタイトル。
    title: String,
    /// 作業メモとレビューコメント。
    #[serde(default)]
    comments: Vec<ClauseComment>,
}
/// 作業文書に付けたコメント。
#[derive(Serialize, Deserialize, Clone, Debug)]
struct ClauseComment {
    /// コメントの識別子。
    id: String,
    /// コメントを書いた人の名前。
    author: String,
    /// コメントの本文。
    body: String,
}
/// 作業コピーから退避した変更の記録。
#[derive(Serialize, Deserialize, Clone, Debug)]
struct Draft {
    /// 退避差分の識別子。
    id: String,
    /// 退避元の作業単位の識別子。
    clause_id: String,
    /// 退避した順序を示す通し番号。
    seq: u64,
    /// 退避内容の補足メモ。
    #[serde(default)]
    note: String,
    /// 予約範囲ごとの変更一覧。
    changes: Vec<DraftChange>,
}
/// 編集範囲に対して登録した検査の実行条件。
#[derive(Serialize, Deserialize, Clone)]
struct Check {
    /// 検査の識別子。
    id: String,
    /// 検査の対象となる編集範囲。
    scope: Scope,
    /// 検証用コピー内のテストファイルの相対パス。
    test_file: String,
    /// 外部から追加したテストの保存内容。Base 内のテストなら未指定。
    extra: Option<files::Blob>,
    /// 検査に使うコマンドと引数。
    command: Vec<String>,
}

/// 保存するプロジェクトの論理状態。
#[derive(Serialize, Deserialize, Default)]
struct State {
    #[serde(default)]
    source: Option<PathBuf>,
    /// 現在のBaseの版番号。
    revision: u64,
    /// 最新版のファイル一覧を指すハッシュ。
    base: String,
    /// 次の退避に割り当てる通し番号。
    next_seq: u64,
    /// 初期版からの取り込み履歴。
    history: Vec<BaseEntry>,
    /// 作業単位の識別子と状態の対応表。
    clauses: BTreeMap<String, ClauseState>,
    /// 検査識別子と実行条件の対応表。
    checks: BTreeMap<String, Check>,
}
/// 取り込み後も残す版の記録。
#[derive(Serialize, Deserialize, Clone)]
struct BaseEntry {
    /// 取り込み後の版番号。
    revision: u64,
    /// この版のファイル一覧のハッシュ。
    tree: String,
    /// 取り込んだ作業の識別子。初期版では空。
    clause: Option<String>,
}
/// 一つの作業の編集範囲と進行状態。
#[derive(Serialize, Deserialize, Clone)]
struct ClauseState {
    /// 編集対象のファイルと関数の一覧。
    scopes: Vec<Scope>,
    /// 予約や取り込みの進行状態。
    status: ClauseStatus,
}
/// 作業コピーの有無と取り込み状況。
#[derive(Serialize, Deserialize, Clone)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ClauseStatus {
    /// 編集範囲を予約せずに待機中。
    Stack,
    /// 編集範囲を予約して作業中。
    Active {
        /// 過去の承認を無効にする作業ごとのUUID。
        session_id: String,
        /// 作業開始時のファイル一覧のハッシュ。
        start: String,
        /// 検証に成功した候補の承認チケット。
        verified: Option<String>,
        /// 検証中に回収から保護する候補のハッシュ。
        verifying: Option<String>,
    },
    /// Baseへの取り込みが完了した状態。
    Merged {
        /// 取り込み後の版番号。
        revision: u64,
    },
}
impl ClauseStatus {
    /// 一覧に表示する状態名を返す。
    fn label(&self) -> &str {
        match self {
            Stack => "stack",
            Active { .. } => "active",
            Merged { .. } => "merged",
        }
    }
}
/// パスにも使える小文字の十六進識別子だけを受け付ける。
fn valid_id(id: &str) -> Result<()> {
    ensure!(
        (4..=6).contains(&id.len()) && id.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f')),
        "invalid id"
    );
    Ok(())
}
/// 同じ種類の既存識別子と重ならない六桁の識別子を生成する。
fn fresh<'a>(ids: impl Iterator<Item = &'a String>) -> String {
    let used: BTreeSet<_> = ids.collect();
    loop {
        let id = Uuid::new_v4().simple().to_string()[..6].to_owned();
        if !used.contains(&id) {
            return id;
        }
    }
}
/// ファイル全体を表す範囲を作る。
fn whole(file: &str) -> Scope {
    Scope {
        file: file.into(),
        symbol: None,
        kind: ScopeKind::File,
    }
}
/// 管理領域に必要なディレクトリ名。
const DIRS: [&str; 5] = ["clauses", "drafts", "hubs", "trees", "objects"];
/// Base、各 Hub、検査設定を管理し、状態の更新を排他制御する。
struct Core {
    /// Core が管理するデータの保存先。
    root: PathBuf,
    /// ファイル一覧をハッシュで管理する保存先。
    trees: Trees,
    /// 現在のBaseから読み込んだファイル一覧。
    base: Tree,
    /// ファイル内容をハッシュで管理する保存先。
    objects: Objects,
    /// 未管理ファイルに適用する除外ルール。
    ignore: Ignore,
    /// 状態の更新中に排他ロックを保持するファイル。
    _lock: fs::File,
    /// 読み込んだプロジェクトの状態。
    state: State,
}

// 読み込んだバイト列を UTF-8 の文字列に変換する。
fn text(data: Vec<u8>) -> Result<String> {
    Ok(String::from_utf8(data)?)
}

impl Core {
    /// 検証中に設定が壊れた場合も検証フラグを解除できるよう、状態を先にロックして読む。
    fn locked_state(root: &Path) -> Result<(fs::File, State)> {
        files::directory(&root)?;
        ensure!(root.join("state.json").is_file(), "missing project state");
        let lock = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.join("lock"))?;
        lock.lock()?;
        let state: State = serde_json::from_slice(&fs::read(root.join("state.json"))?)?;
        for id in state.clauses.keys() {
            valid_id(id)?;
        }
        Ok((lock, state))
    }
    /// ロック済みの状態に保存先と最新の除外設定を関連付ける。
    fn load(root: PathBuf, lock: fs::File, state: State) -> Result<Self> {
        for dir in DIRS {
            files::directory(&root.join(dir))?;
        }
        let trees = Trees(root.join("trees"));
        let base = trees.get(&state.base)?;
        let objects = Objects(root.join("objects"));

        Ok(Self {
            ignore: Ignore::load(&root)?,
            trees,
            base,
            root,
            objects,
            state,
            _lock: lock,
        })
    }
    // 現在のプロジェクト状態を state.json に保存する。
    fn save(&self) -> Result<()> {
        files::atomic(
            &self.root.join("state.json"),
            &serde_json::to_vec(&self.state)?,
        )
    }

    /// 識別子から作業の状態を取得する。
    fn clause(&self, id: &str) -> Result<&ClauseState> {
        valid_id(id)?;
        self.state.clauses.get(id).context("unknown clause")
    }
    /// 作業中であることを確認して開始時のファイル一覧を返す。
    fn start(&self, id: &str) -> Result<Tree> {
        let Active { start, .. } = &self.clause(id)?.status else {
            anyhow::bail!("not active")
        };
        self.trees.get(start)
    }
    /// 作業コピーのパスを返す。
    fn work(&self, id: &str) -> PathBuf {
        self.root.join("hubs").join(id)
    }
    /// 作業文書を読み出し識別子を照合する。
    fn doc(&self, id: &str) -> Result<ClauseDoc> {
        valid_id(id)?;
        let doc: ClauseDoc = toml::from_str(&fs::read_to_string(
            self.root.join(format!("clauses/{id}.toml")),
        )?)?;
        ensure!(doc.id == id, "invalid clause document");
        Ok(doc)
    }
    /// 作業文書をTOMLで一括保存する。
    fn write_doc(&self, d: &ClauseDoc) -> Result<()> {
        files::atomic(
            &self.root.join(format!("clauses/{}.toml", d.id)),
            toml::to_string(d)?.as_bytes(),
        )
    }
    /// 稼働中の全作業の承認を取り消す。
    fn invalidate(&mut self) {
        for c in self.state.clauses.values_mut() {
            if let Active { verified, .. } = &mut c.status {
                *verified = None
            }
        }
    }
    // 編集対象の指定を検査し、関数指定の場合は Base にその関数があることを確認する。
    fn validate(&self, s: &Scope) -> Result<()> {
        ensure!(
            !self.ignore.excluded(&s.file, false, &self.base),
            "ignored path: {}",
            s.file
        );
        s.validate_base(&self.base, &self.objects)
    }

    /// 予約対象の妥当性と保護テストや同一作業内の競合を確認する。
    fn validate_scopes(&self, scopes: &[Scope]) -> Result<()> {
        for (i, s) in scopes.iter().enumerate() {
            ensure!(
                !self
                    .state
                    .checks
                    .values()
                    .any(|c| whole(&c.test_file).conflicts(s)
                        && (!s.allows_protected_test() || c.extra.is_some())),
                "protected test"
            );
            self.validate(s)?;
            ensure!(
                !scopes[..i].iter().any(|o| o.conflicts(s)),
                "conflicting scopes"
            );
        }
        Ok(())
    }
    /// 入力された編集範囲をまとめて解析して検査する。
    fn parse_scopes(&self, args: Vec<String>) -> Result<Vec<Scope>> {
        let scopes = args
            .iter()
            .map(|v| Scope::parse(v))
            .collect::<Result<Vec<_>>>()?;
        self.validate_scopes(&scopes)?;
        Ok(scopes)
    }
    /// 編集範囲をすでに予約している別の作業を探す。
    fn conflict(&self, id: &str, scopes: &[Scope]) -> Option<&String> {
        self.state
            .clauses
            .iter()
            .find(|(other, c)| {
                other.as_str() != id
                    && matches!(c.status, Active { .. })
                    && c.scopes
                        .iter()
                        .any(|s| scopes.iter().any(|o| o.conflicts(s)))
            })
            .map(|(key, _)| key)
    }

    // 開始時との差分が予約範囲に収まることを確認し、最新の Base に反映する。
    fn project(
        &self,
        h: &ClauseState,
        start: &Tree,
        draft: &Tree,
        base: &Tree,
    ) -> Result<(Tree, Vec<DraftChange>)> {
        for scope in &h.scopes {
            ensure!(
                !self.ignore.excluded(&scope.file, false, start),
                "reserved path now ignored: {}",
                scope.file
            );
        }
        let mut changes = Vec::new();
        let mut merged = base.clone();
        for p in start.keys().chain(draft.keys()).collect::<BTreeSet<_>>() {
            let a = start.get(p);
            let b = draft.get(p);
            if a == b {
                continue;
            }
            let scopes: Vec<_> = h.scopes.iter().filter(|s| &s.file == p).collect();
            ensure!(!scopes.is_empty(), "outside scope: {p}");
            scope::project_file(&scopes, a, b, &mut merged, &self.objects, &mut changes)?;
        }
        files::validate_tree(&merged)?;
        Ok((merged, changes))
    }

    /// 作業コピーを開始時の版と照合し、指定された版に変更を重ねる。
    fn inspect(&self, id: &str, latest: bool) -> Result<(Tree, Vec<DraftChange>)> {
        let start = self.start(id)?;
        let current = self
            .objects
            .scan(&self.work(id), true, &self.ignore, &start)?;
        self.project(
            self.clause(id)?,
            &start,
            &current,
            if latest { &self.base } else { &start },
        )
    }
    /// 最新版に作業中の変更を取り込んだ候補を返す。
    fn candidate(&self, id: &str) -> Result<Tree> {
        Ok(self.inspect(id, true)?.0)
    }
    /// 退避差分の保存先を返す。
    fn draft_path(&self, id: &str) -> PathBuf {
        self.root.join(format!("drafts/{id}.json"))
    }
    /// 退避差分を読み出して識別子を照合する。
    fn draft(&self, id: &str) -> Result<Draft> {
        valid_id(id)?;
        let d: Draft = serde_json::from_slice(&fs::read(self.draft_path(id))?)?;
        ensure!(d.id == id, "invalid draft");
        Ok(d)
    }
    /// 退避差分を新しい順に取得する。
    fn drafts(&self) -> Result<Vec<Draft>> {
        let mut all = vec![];
        for e in fs::read_dir(self.root.join("drafts"))? {
            let path = e?.path();
            if path.extension().is_some_and(|v| v == "json") {
                all.push(
                    self.draft(
                        path.file_stem()
                            .and_then(|s| s.to_str())
                            .context("invalid draft name")?,
                    )?,
                );
            }
        }
        all.sort_by_key(|d| std::cmp::Reverse(d.seq));
        Ok(all)
    }
    /// 退避差分をJSONで一括保存する。
    fn write_draft(&self, d: &Draft) -> Result<()> {
        files::atomic(&self.draft_path(&d.id), &serde_json::to_vec(d)?)
    }
    /// 作業コピーに変更がある場合だけ退避して識別子を返す。
    fn stash(&mut self, id: &str, note: String) -> Result<Option<String>> {
        let (current, changes) = self.inspect(id, false)?;
        ensure!(
            current
                == self
                    .objects
                    .scan(&self.work(id), false, &self.ignore, &self.start(id)?)?,
            "files changed during stash"
        );
        if changes.is_empty() {
            return Ok(None);
        }
        let key = fresh(self.drafts()?.iter().map(|d| &d.id));
        let seq = self.state.next_seq;
        self.state.next_seq += 1;
        self.write_draft(&Draft {
            id: key.clone(),
            clause_id: id.into(),
            seq,
            note,
            changes,
        })?;
        Ok(Some(key))
    }
    /// 全変更の予約と元の内容を確認し、関数はファイルごとに末尾から置換する。
    fn apply(&mut self, id: &str, d: Draft) -> Result<()> {
        ensure!(d.clause_id == id, "wrong clause");
        let (current, _) = self.inspect(id, false)?;
        let scopes = &self.clause(id)?.scopes;
        let next = scope::apply_changes(scopes, &current, &d.changes, &self.objects)?;
        files::validate_tree(&next)?;
        let work = self.work(id);
        let tmp = self.temp_hub()?;
        let updates: Tree = next
            .iter()
            .filter(|(k, v)| current.get(*k) != Some(*v))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        self.objects.checkout(&updates, tmp.path())?;
        let backup = self.temp_hub()?;
        let mut moved = vec![];
        let mut installed = vec![];
        let result = (|| -> Result<()> {
            for file in current.keys().chain(next.keys()).collect::<BTreeSet<_>>() {
                if current.get(file) == next.get(file) {
                    continue;
                }
                let path = work.join(file);
                if current.contains_key(file) {
                    let saved = backup.path().join(file);
                    fs::create_dir_all(saved.parent().unwrap())?;
                    fs::rename(&path, &saved)?;
                    moved.push((saved, path.clone()));
                } else {
                    ensure!(!path.try_exists()?, "draft conflict on {file}");
                }
                if next.contains_key(file) {
                    fs::create_dir_all(path.parent().unwrap())?;
                    fs::rename(tmp.path().join(file), &path)?;
                    installed.push(path);
                }
            }
            if let Active { verified, .. } = &mut self.state.clauses.get_mut(id).unwrap().status {
                *verified = None
            }
            self.save()
        })();
        if result.is_err() {
            for path in installed {
                let _ = fs::remove_file(path);
            }
            for (saved, path) in moved {
                if let Err(e) = fs::rename(saved, &path) {
                    anyhow::bail!("restore {path:?} from {:?}: {e}", backup.keep())
                }
            }
        }
        result
    }
    /// テキストの統一差分を表示する。
    fn unified(label: &str, a: &str, b: &str) {
        print!(
            "{}",
            similar::TextDiff::from_lines(a, b)
                .unified_diff()
                .header(label, label)
        )
    }
    /// ファイルの変更内容をテキストまたはバイナリとして表示する。
    fn file_diff(&self, file: &str, a: Option<&Blob>, b: Option<&Blob>) -> Result<()> {
        println!("{file}: {a:?} => {b:?}");
        let bytes = |v: Option<&Blob>| {
            v.map(|x| self.objects.get(x))
                .transpose()
                .map(Option::unwrap_or_default)
        };
        match (text(bytes(a)?), text(bytes(b)?)) {
            (Ok(old), Ok(new)) if !old.contains('\0') && !new.contains('\0') => {
                Self::unified(file, &old, &new)
            }
            _ => println!("binary: {file}"),
        }
        Ok(())
    }
    /// 最新版と候補の異なるファイルを表示する。
    fn diff(&self, t: &Tree) -> Result<()> {
        for p in self.base.keys().chain(t.keys()).collect::<BTreeSet<_>>() {
            if self.base.get(p) != t.get(p) {
                self.file_diff(p, self.base.get(p), t.get(p))?;
            }
        }
        Ok(())
    }
    /// 退避差分の概要を表示する。
    fn summary(d: &Draft) {
        println!(
            "{} clause={} changes={} {}",
            d.id,
            d.clause_id,
            d.changes.len(),
            d.note
        )
    }
    /// 退避差分の保存、参照、編集、適用、削除を行う。
    fn drafts_cmd(&mut self, cmd: DraftCmd, inferred: Option<String>) -> Result<()> {
        use DraftCmd::*;
        match cmd {
            Create { clause_id, note } => {
                let clause_id = resolve_clause(clause_id, inferred)?;
                let id = self.stash(&clause_id, note)?.context("no changes")?;
                self.save()?;
                println!("{id}");
            }
            List { clause } => {
                if let Some(id) = &clause {
                    self.clause(id)?;
                }
                for d in self.drafts()? {
                    if clause.as_ref().is_none_or(|v| v == &d.clause_id) {
                        Self::summary(&d)
                    }
                }
            }
            Show { draft_id } => {
                let d = self.draft(&draft_id)?;
                Self::summary(&d);
                for change in d.changes {
                    match change {
                        Whole { file, old, new, .. } => {
                            self.file_diff(&file, old.as_ref(), new.as_ref())?
                        }
                        Symbol {
                            kind,
                            file,
                            symbol,
                            old_body,
                            new_body,
                        } => Self::unified(
                            &format!("{}:{file}#{symbol}", kind.prefix()),
                            &old_body,
                            &new_body,
                        ),
                    }
                }
            }
            Update { draft_id, note } => {
                let mut d = self.draft(&draft_id)?;
                d.note = note;
                self.write_draft(&d)?;
            }
            Delete { draft_id } => {
                valid_id(&draft_id)?;
                fs::remove_file(self.draft_path(&draft_id))?;
            }
            Apply {
                clause_id,
                draft_id,
            } => {
                let (clause_id, draft_id) = match (clause_id, draft_id) {
                    (Some(arg), None)
                        if inferred.as_ref().is_some_and(|id| {
                            id != &arg
                                && matches!(
                                    self.state.clauses.get(id).map(|c| &c.status),
                                    Some(Active { .. })
                                )
                        }) && valid_id(&arg).is_ok()
                            && self.draft_path(&arg).is_file() =>
                    {
                        (None, Some(arg))
                    }
                    pair => pair,
                };
                let clause_id = resolve_clause(clause_id, inferred)?;
                self.start(&clause_id)?;
                let d = match draft_id {
                    Some(id) => self.draft(&id)?,
                    None => self
                        .drafts()?
                        .into_iter()
                        .find(|d| d.clause_id == clause_id)
                        .context("no draft")?,
                };
                self.apply(&clause_id, d)?;
            }
        }
        Ok(())
    }

    /// 予約とテストの整合性を確認して検査設定を登録する。
    fn register(&mut self, mut c: Check, from: Option<PathBuf>) -> Result<()> {
        self.validate(&c.scope)?;
        let test = &c.test_file;
        files::valid_path(test)?;
        ensure!(
            !self.ignore.excluded(test, false, &self.base),
            "ignored path: {test}"
        );
        if let Some(path) = from {
            c.extra = Some(self.objects.put(&fs::read(path)?, false)?);
        }
        if let Some(blob) = &c.extra {
            let mut t = self.base.clone();
            ensure!(
                t.insert(test.clone(), blob.clone()).is_none(),
                "cannot replace a Base test"
            );
            files::validate_tree(&t)?;
        } else {
            ensure!(
                self.base.contains_key(test),
                "test must exist in Base or use --from"
            );
        }
        ensure!(
            !self
                .state
                .clauses
                .values()
                .any(|v| !matches!(v.status, Merged { .. })
                    && v.scopes.iter().any(|s| whole(test).conflicts(s)
                        && (!s.allows_protected_test() || c.extra.is_some()))),
            "test already writable"
        );
        ensure!(
            c.command.iter().skip(1).any(|v| v == test),
            "pass the registered test path to the runner"
        );
        ensure!(
            !self.state.checks.values().any(|o| o.id != c.id
                && o.scope == c.scope
                && o.test_file.to_lowercase() == test.to_lowercase()),
            "test already registered"
        );
        self.state.checks.insert(c.id.clone(), c);
        self.invalidate();
        self.save()
    }
    /// 検査の識別子と対象とコマンドを表示する。
    fn print_check(c: &Check) {
        println!(
            "{} {} {} {}",
            c.id,
            c.scope,
            c.test_file,
            c.command.join(" ")
        )
    }
    /// 検査の登録、一覧表示、更新、削除を実行する。
    fn checks_cmd(&mut self, cmd: CheckCmd) -> Result<()> {
        use CheckCmd::*;
        match cmd {
            Create {
                target,
                test,
                from,
                command,
            } => {
                let id = fresh(self.state.checks.keys());
                self.register(
                    Check {
                        id: id.clone(),
                        scope: Scope::parse(&target)?,
                        test_file: test,
                        extra: None,
                        command,
                    },
                    from,
                )?;
                println!("{id}");
            }
            List => {
                for c in self.state.checks.values() {
                    Self::print_check(c)
                }
            }
            Show { check_id } => {
                valid_id(&check_id)?;
                let c = self.state.checks.get(&check_id).context("unknown check")?;
                Self::print_check(c);
                println!("extra={:?}", c.extra);
            }
            Update {
                check_id,
                target,
                test,
                from,
                command,
            } => {
                valid_id(&check_id)?;
                let mut c = self
                    .state
                    .checks
                    .get(&check_id)
                    .context("unknown check")?
                    .clone();
                if let Some(t) = target {
                    c.scope = Scope::parse(&t)?;
                }
                if let Some(t) = test {
                    if self.base.contains_key(&t) {
                        c.extra = None;
                    }
                    c.test_file = t;
                }
                if !command.is_empty() {
                    c.command = command;
                }
                self.register(c, from)?;
            }
            Delete { check_id } => {
                valid_id(&check_id)?;
                self.state
                    .checks
                    .remove(&check_id)
                    .context("unknown check")?;
                self.invalidate();
                self.save()?;
            }
        }
        Ok(())
    }
    /// 作業コピーと同じファイルシステムに一時領域を確保する。
    fn temp_hub(&self) -> Result<tempfile::TempDir> {
        Ok(tempfile::Builder::new()
            .prefix(".tmp-")
            .tempdir_in(self.root.join("hubs"))?)
    }
    /// 最新版を展開してファイル内容と実行権限を照合する。
    fn checkout(&self, path: &Path) -> Result<()> {
        self.objects.checkout(&self.base, path)?;
        ensure!(
            self.objects.scan(path, false, &self.ignore, &self.base)? == self.base,
            "checkout mismatch"
        );
        Ok(())
    }
    /// 待機中の作業に最新のBaseと新しい作業識別子を割り当てる。
    fn activate(&mut self, id: &str) -> Result<()> {
        let c = self.clause(id)?;
        ensure!(matches!(c.status, Stack), "not stacked");
        self.validate_scopes(&c.scopes)?;
        if let Some(other) = self.conflict(id, &c.scopes) {
            anyhow::bail!("scope reserved by {other}")
        }
        let path = self.work(id);
        ensure!(!path.try_exists()?, "existing work directory");
        let tmp = self.temp_hub()?;
        self.checkout(tmp.path())?;
        fs::rename(tmp.path(), &path)?;
        self.state.clauses.get_mut(id).unwrap().status = Active {
            session_id: Uuid::new_v4().to_string(),
            start: self.state.base.clone(),
            verified: None,
            verifying: None,
        };
        if let Err(e) = self.save() {
            let _ = fs::rename(path, tmp.path());
            return Err(e);
        }
        Ok(())
    }
    /// 必要なら変更を退避し、予約解除を保存してから作業コピーを削除する。
    fn stack(&mut self, id: &str, discard: bool, scopes: Option<Vec<Scope>>) -> Result<()> {
        ensure!(
            matches!(self.clause(id)?.status, Active { .. }),
            "not active"
        );
        let draft = if discard {
            None
        } else {
            self.stash(id, String::new())?
        };
        let c = self.state.clauses.get_mut(id).unwrap();
        c.status = Stack;
        if let Some(new) = scopes {
            c.scopes = new;
        }
        self.save()?;
        if let Some(key) = draft {
            println!("{key}");
        }
        fs::remove_dir_all(self.work(id))?;
        Ok(())
    }
    /// 登録されたコメントを作成順に表示する。
    fn comments(d: &ClauseDoc) {
        for c in &d.comments {
            println!("{} [{}] {}", c.id, c.author, c.body)
        }
    }
    /// 指定した作業文書のコメントを操作する。
    fn comment_cmd(&self, cmd: CommentCmd) -> Result<()> {
        use CommentCmd::*;
        let id = match &cmd {
            Create { clause_id, .. }
            | List { clause_id }
            | Update { clause_id, .. }
            | Delete { clause_id, .. } => clause_id,
        };
        self.clause(id)?;
        let mut doc = self.doc(id)?;
        match cmd {
            Create { author, body, .. } => {
                let docs = self
                    .state
                    .clauses
                    .keys()
                    .map(|k| self.doc(k))
                    .collect::<Result<Vec<_>>>()?;
                let id = fresh(docs.iter().flat_map(|d| d.comments.iter().map(|c| &c.id)));
                doc.comments.push(ClauseComment {
                    id: id.clone(),
                    author,
                    body,
                });
                self.write_doc(&doc)?;
                println!("{id}");
                return Ok(());
            }
            List { .. } => {
                Self::comments(&doc);
                return Ok(());
            }
            Update {
                comment_id, body, ..
            } => {
                valid_id(&comment_id)?;
                doc.comments
                    .iter_mut()
                    .find(|c| c.id == comment_id)
                    .context("unknown comment")?
                    .body = body;
            }
            Delete { comment_id, .. } => {
                valid_id(&comment_id)?;
                let i = doc
                    .comments
                    .iter()
                    .position(|c| c.id == comment_id)
                    .context("unknown comment")?;
                doc.comments.remove(i);
            }
        }
        self.write_doc(&doc)
    }
    /// 作業の一覧を指定された状態に絞り、必要なら作業パスも表示する。
    fn list(&self, status: Option<&str>, paths: bool) -> Result<()> {
        let drafts = self.drafts()?;
        for (id, c) in &self.state.clauses {
            let label = c.status.label();
            if status.is_some_and(|v| v != label) {
                continue;
            }
            let n = drafts.iter().filter(|d| d.clause_id == *id).count();
            print!(
                "{id} {label} drafts={n} {} {}",
                labels(c),
                self.doc(id)?.title
            );
            if paths && let Active { start, .. } = &c.status {
                print!(
                    " pending={} {}",
                    start != &self.state.base,
                    self.work(id).display()
                );
            }
            println!();
        }
        Ok(())
    }
    /// タイトルを更新し、稼働中の範囲変更では変更を退避して予約を取り直す。
    fn update(&mut self, id: &str, title: Option<String>, args: Vec<String>) -> Result<()> {
        let status = self.clause(id)?.status.clone();
        ensure!(
            title.as_ref().is_none_or(|t| !t.trim().is_empty()),
            "empty title"
        );
        if !args.is_empty() {
            ensure!(!matches!(status, Merged { .. }), "already merged");
            let scopes = self.parse_scopes(args)?;
            if matches!(status, Active { .. }) {
                let blocked = self.conflict(id, &scopes).is_some();
                self.stack(id, false, Some(scopes))?;
                if blocked {
                    println!("stacked")
                } else {
                    self.activate(id)?;
                    println!("activated {}", self.work(id).display());
                }
            } else {
                self.state.clauses.get_mut(id).unwrap().scopes = scopes;
                self.save()?;
            }
        }
        if let Some(title) = title {
            let mut d = self.doc(id)?;
            d.title = title;
            self.write_doc(&d)?;
        }
        Ok(())
    }
    /// 作業単位と作業文書の管理操作を実行する。
    fn clauses_cmd(&mut self, cmd: ClauseCmd) -> Result<()> {
        use ClauseCmd::*;
        match cmd {
            Create { title, targets } => {
                ensure!(!title.trim().is_empty(), "empty title");
                let scopes = self.parse_scopes(targets)?;
                let id = fresh(
                    self.state
                        .clauses
                        .keys()
                        .chain(self.state.history.iter().filter_map(|e| e.clause.as_ref())),
                );
                self.write_doc(&ClauseDoc {
                    id: id.clone(),
                    title,
                    comments: vec![],
                })?;
                self.state.clauses.insert(
                    id.clone(),
                    ClauseState {
                        scopes,
                        status: Stack,
                    },
                );
                self.save()?;
                println!("{id}");
            }
            List { status } => self.list(status.as_deref(), false)?,
            Show { clause_id: id } => {
                let c = self.clause(&id)?;
                let d = self.doc(&id)?;
                println!("{id} {} {} {}", c.status.label(), labels(c), d.title);
                for draft in self.drafts()?.iter().filter(|v| v.clause_id == id) {
                    println!("draft {}", draft.id)
                }
                Self::comments(&d);
            }
            Update {
                clause_id,
                title,
                scopes,
            } => self.update(&clause_id, title, scopes)?,
            Delete { clause_id: id } => {
                match self.clause(&id)?.status {
                    Stack => (),
                    Active { .. } => anyhow::bail!("use hub delete or hub stack first"),
                    Merged { .. } => anyhow::bail!("cannot delete merged clause"),
                }
                let drafts = self.drafts()?;
                self.state.clauses.remove(&id);
                self.save()?;
                fs::remove_file(self.root.join(format!("clauses/{id}.toml")))?;
                for d in drafts.iter().filter(|d| d.clause_id == id) {
                    fs::remove_file(self.draft_path(&d.id))?;
                }
            }
            Comment(cmd) => self.comment_cmd(cmd)?,
        }
        Ok(())
    }

    /// 版、作業セッション、予約、検査、除外設定と候補を承認チケットに結び付ける。
    fn ticket(&self, id: &str, tree: &str) -> Result<String> {
        let c = self.clause(id)?;
        let Active { session_id, .. } = &c.status else {
            anyhow::bail!("not active")
        };
        Ok(files::digest(&serde_json::to_vec(&(
            self.state.revision,
            session_id,
            &c.scopes,
            &self.state.checks,
            &self.ignore.patterns,
            tree,
        ))?))
    }
    /// 承認を再確認して取り込みを確定し、その後の片付け失敗は警告する。
    fn merge(&mut self, id: &str, accept: &str) -> Result<()> {
        let t = self.candidate(id)?;
        let key = files::digest(&serde_json::to_vec(&t)?);
        ensure!(
            matches!(&self.clause(id)?.status,Active{verified:Some(v),..} if v==accept)
                && self.ticket(id, &key)? == accept,
            "verify again"
        );
        self.state.base = self.trees.put(&t)?;
        self.state.revision += 1;
        let revision = self.state.revision;
        self.state.history.push(BaseEntry {
            revision,
            tree: key,
            clause: Some(id.into()),
        });
        self.state.clauses.get_mut(id).unwrap().status = Merged { revision };
        self.invalidate();
        self.save()?;
        if let Err(e) = fs::remove_dir_all(self.work(id)) {
            eprintln!("merged, cleanup failed: {e}");
        }
        if let Err(e) = self.gc() {
            eprintln!("merged, gc failed: {e}");
        }
        Ok(())
    }
    /// 最新版、作業開始版、検証候補、外部検査、退避内容から参照されないデータを回収する。
    fn gc(&self) -> Result<()> {
        let mut trees = BTreeSet::from([self.state.base.clone()]);
        for c in self.state.clauses.values() {
            if let Active {
                start, verifying, ..
            } = &c.status
            {
                trees.insert(start.clone());
                trees.extend(verifying.iter().cloned());
            }
        }
        let mut blobs = BTreeSet::new();
        for key in &trees {
            blobs.extend(self.trees.get(key)?.into_values().map(|b| b.hash));
        }
        blobs.extend(
            self.state
                .checks
                .values()
                .filter_map(|c| c.extra.as_ref().map(|b| b.hash.clone())),
        );
        for draft in self.drafts()? {
            for change in draft.changes {
                if let Whole { old, new, .. } = change {
                    blobs.extend(old.into_iter().chain(new).map(|b| b.hash));
                }
            }
        }
        let mut unused = vec![];
        for (dir, suffix, used) in [
            (&self.trees.0, ".json", &trees),
            (&self.objects.0, "", &blobs),
        ] {
            for entry in fs::read_dir(dir)? {
                let path = entry?.path();
                if let Some(key) = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .and_then(|s| s.strip_suffix(suffix))
                    && key.len() == 64
                    && key.bytes().all(|b| b.is_ascii_hexdigit())
                    && !used.contains(key)
                {
                    unused.push(path);
                }
            }
        }
        for path in unused {
            fs::remove_file(path)?;
        }
        Ok(())
    }
    /// 最新版を管理領域外の空の出力先に展開する。
    fn export(&self, dest: &Path) -> Result<()> {
        let parent = parent_dir(dest)?;
        ensure!(
            !parent.starts_with(self.root.canonicalize()?),
            "destination inside home"
        );
        let path = parent.join(dest.file_name().context("invalid destination")?);
        let exists = path.try_exists()?;
        if exists {
            files::directory(&path)?;
            ensure!(
                !path.canonicalize()?.starts_with(self.root.canonicalize()?),
                "destination inside home"
            );
            ensure!(
                fs::read_dir(&path)?.next().is_none(),
                "destination must be empty"
            );
        }
        let tmp = tempfile::tempdir_in(parent)?;
        self.checkout(tmp.path())?;
        if exists {
            fs::remove_dir(&path)?;
        }
        if let Err(e) = fs::rename(tmp.path(), &path) {
            if exists {
                let _ = fs::create_dir(&path);
            }
            return Err(e.into());
        }
        println!("{}", clean_path(dest).display());
        Ok(())
    }
    /// 最新版や版履歴を表示し、指定があれば最新版を書き出す。
    fn base_cmd(&self, cmd: BaseCmd) -> Result<()> {
        use BaseCmd::*;
        match cmd {
            Cd => {
                let source = self
                    .state
                    .source
                    .as_ref()
                    .filter(|p| p.is_dir())
                    .context("missing base directory")?;
                println!("{}", clean_path(source).display());
            }
            Show => {
                println!(
                    "Base revision {} ({})",
                    self.state.revision, self.state.base
                );
                if let Some(id) = self.state.history.last().and_then(|e| e.clause.as_ref()) {
                    println!("{id} {}", self.doc(id)?.title);
                }
                for p in self.base.keys() {
                    println!("{p}")
                }
            }
            History => {
                for e in &self.state.history {
                    let title = match &e.clause {
                        None => "init".into(),
                        Some(id) => self.doc(id)?.title,
                    };
                    println!(
                        "{} {} {} {title}",
                        e.revision,
                        e.tree,
                        e.clause.as_deref().unwrap_or("-")
                    );
                }
            }
            Functions { file } => {
                let src = self
                    .objects
                    .text(self.base.get(&file).context("unknown file")?)?;
                let kind = if self
                    .state
                    .checks
                    .values()
                    .any(|c| c.test_file.to_lowercase() == file.to_lowercase())
                {
                    ScopeKind::Test
                } else {
                    ScopeKind::Fn
                };
                for name in scope::bodies(&file, &src)?.keys() {
                    println!("{}:{file}#{name}", kind.prefix());
                }
            }
            Export { dest } => self.export(&dest)?,
        }
        Ok(())
    }
    /// 稼働中の作業コピーを操作する。
    fn hubs_cmd(mut self, cmd: HubCmd, inferred: Option<String>) -> Result<()> {
        use HubCmd::*;
        let resolve = |id| resolve_clause(id, inferred);
        match cmd {
            Cd { clause_id } => {
                ensure!(
                    matches!(self.clause(&clause_id)?.status, Active { .. }),
                    "not active"
                );
                let path = self.work(&clause_id);
                ensure!(path.is_dir(), "missing hub directory");
                println!("{}", path.display());
            }
            Create { clause_id: id } => {
                self.activate(&id)?;
                println!("{}", self.work(&id).display());
            }
            List => {
                for (id, c) in &self.state.clauses {
                    if let Active { start, .. } = &c.status {
                        println!(
                            "{id} {} {} pending={} {}",
                            self.work(id).display(),
                            labels(c),
                            start != &self.state.base,
                            self.doc(id)?.title
                        );
                    }
                }
            }
            Show { clause_id } => {
                let id = resolve(clause_id)?;
                let c = self.clause(&id)?;
                let Active {
                    start, verified, ..
                } = &c.status
                else {
                    anyhow::bail!("not active")
                };
                println!(
                    "{id} {} start={start} pending={} verified={} {} {}",
                    self.work(&id).display(),
                    start != &self.state.base,
                    verified.as_deref().unwrap_or("none"),
                    labels(c),
                    self.doc(&id)?.title
                );
            }
            Context { clause_id } => {
                let id = resolve(clause_id)?;
                self.start(&id)?;
                for s in &self.clause(&id)?.scopes {
                    println!("{s}");
                    if let Some(b) = self.base.get(&s.file) {
                        let src = self.objects.text(b)?;
                        let span = match &s.symbol {
                            Some(f) => s.elements(&src)?.remove(f).context("unknown function")?,
                            None => 0..src.len(),
                        };
                        println!("{}", &src[span]);
                    }
                }
            }
            Diff { clause_id } => self.diff(&self.candidate(&resolve(clause_id)?)?)?,
            Verify { clause_id } => verify(self, &resolve(clause_id)?)?,
            Merge { clause_id, accept } => self.merge(&resolve(clause_id)?, &accept)?,
            Delete { clause_id, discard } => self.stack(&resolve(clause_id)?, discard, None)?,
        }
        Ok(())
    }
}
/// 編集範囲の一覧を空白区切りに整形する。
fn labels(c: &ClauseState) -> String {
    c.scopes
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(" ")
}
/// 個別の一時コピーで全検査の終了状態、合格行、管理ファイルを確認する。
fn run_checks(
    home: &Path,
    tree: &Tree,
    checks: &BTreeMap<String, Check>,
    ignore: &Ignore,
) -> Result<()> {
    let mut failed = false;
    for check in checks.values() {
        let dir = tempfile::tempdir()?;
        let mut test_tree = tree.clone();
        if let Some(blob) = &check.extra {
            ensure!(
                test_tree
                    .insert(check.test_file.clone(), blob.clone())
                    .is_none(),
                "test collision"
            );
        }
        Objects(home.join("objects")).checkout(&test_tree, dir.path())?;
        let mut cmd = Command::new(&check.command[0]);
        cmd.env_remove("PYTHONOPTIMIZE");
        cmd.args(&check.command[1..]).current_dir(dir.path());
        for (key, _) in std::env::vars_os() {
            if key
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("GIT_")
            {
                cmd.env_remove(key);
            }
        }
        let result = cmd
            .output()
            .with_context(|| format!("cannot run {:?}", check.command))?;
        let stdout = String::from_utf8_lossy(&result.stdout);
        let passed = result.status.success()
            && stdout.lines().any(|line| line == "YAMATA_PASS")
            && Objects(home.join("objects")).scan(dir.path(), false, ignore, &test_tree)?
                == test_tree;
        let label = if passed { "PASS" } else { "FAIL" };
        println!(
            "{label} {}#{} ({})",
            check.scope.file,
            check.scope.symbol.as_deref().unwrap_or("*"),
            check.test_file
        );
        if !passed {
            eprintln!("{stdout}{}", String::from_utf8_lossy(&result.stderr));
            failed = true;
        }
    }
    ensure!(
        !failed,
        "check failed, no positive test result, or files changed during verification"
    );

    Ok(())
}
// 登録済みの全検査を個別のコピーで実行し、合格した候補の承認用識別子を記録する。
fn verify(mut core: Core, n: &str) -> Result<()> {
    let tree = core.candidate(n)?;
    ensure!(tree != core.base, "no changes");
    let hub = core.clause(n)?;
    let checks = core.state.checks.clone();
    for s in &hub.scopes {
        ensure!(
            s.checked(
                checks.values().map(|c| (&c.scope, c.test_file.as_str())),
                &core.base,
                &core.objects
            )?,
            "no check for {s}"
        );
    }
    let key = core.trees.put(&tree)?;
    let ticket = core.ticket(n, &key)?;
    let Active {
        session_id,
        verified,
        verifying,
        ..
    } = &mut core.state.clauses.get_mut(n).unwrap().status
    else {
        anyhow::bail!("not active")
    };
    ensure!(verifying.is_none(), "verification already running");
    let session = session_id.clone();
    *verified = None;
    *verifying = Some(key.clone());
    core.save()?;
    let home = core.root.clone();
    let ignore = core.ignore.clone();
    drop(core);
    let result = run_checks(&home, &tree, &checks, &ignore);
    let (lock, mut state) = Core::locked_state(&home)?;
    let Some(ClauseState {
        status: Active {
            session_id,
            verifying,
            ..
        },
        ..
    }) = state.clauses.get_mut(n)
    else {
        anyhow::bail!("changed during verification")
    };
    ensure!(
        *session_id == session && verifying.as_ref() == Some(&key),
        "changed during verification"
    );
    *verifying = None;
    files::atomic(&home.join("state.json"), &serde_json::to_vec(&state)?)?;
    result?;
    let mut core = Core::load(home, lock, state)?;
    let current = core.candidate(n)?;
    ensure!(
        core.ticket(n, &files::digest(&serde_json::to_vec(&current)?))? == ticket,
        "changed during verification"
    );
    if let Active { verified, .. } = &mut core.state.clauses.get_mut(n).unwrap().status {
        *verified = Some(ticket.clone());
    }
    core.save()?;
    core.diff(&tree)?;
    println!("--accept {ticket}");
    Ok(())
}
/// 相対パスの親が空なら現在地として実パスを取得する。
fn parent_dir(path: &Path) -> Result<PathBuf> {
    let parent = path.parent().context("invalid destination")?;
    Ok(if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    }
    .canonicalize()?)
}

fn clean_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    if let Some(rest) = path.to_str().and_then(|p| p.strip_prefix(r"\\?\")) {
        if rest.as_bytes().get(1) == Some(&b':') {
            return PathBuf::from(rest);
        }
    }
    path.to_owned()
}

fn norm_key(path: &Path) -> Result<String> {
    let key = clean_path(&path.canonicalize()?)
        .into_os_string()
        .into_string()
        .map_err(|_| anyhow::anyhow!("invalid project path"))?;
    Ok(if cfg!(windows) {
        key.to_lowercase()
    } else {
        key
    })
}

fn global_dir() -> Result<PathBuf> {
    let lookup = |key| std::env::var_os(key).map(PathBuf::from);
    if let Some(dir) = lookup("YHUB_DATA_DIR") {
        return Ok(dir);
    }
    if cfg!(windows) {
        lookup("LOCALAPPDATA")
            .map(|p| p.join("yhub"))
            .or_else(|| lookup("USERPROFILE").map(|p| p.join(".yhub")))
    } else {
        lookup("XDG_DATA_HOME")
            .map(|p| p.join("yhub"))
            .or_else(|| lookup("HOME").map(|p| p.join(".local/share/yhub")))
    }
    .context("missing data directory")
}

fn projects(dir: &Path) -> Result<BTreeMap<String, PathBuf>> {
    let path = dir.join("projects.json");
    if !path.try_exists()? {
        return Ok(BTreeMap::new());
    }
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

fn init(home: Option<PathBuf>, source: PathBuf) -> Result<()> {
    files::directory(&source)?;
    let src = clean_path(&source.canonicalize()?);
    let global = match global_dir() {
        Ok(dir) => dir,
        Err(_) if home.is_some() => return init_core(home.as_ref().unwrap(), &src),
        Err(err) => return Err(err),
    };
    fs::create_dir_all(&global)?;
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(global.join("lock"))?;
    lock.lock()?;
    let mut registry = projects(&global)?;
    let key = norm_key(&src)?;
    let home = if let Some(path) = home {
        path
    } else {
        ensure!(
            !registry
                .get(&key)
                .is_some_and(|p| p.join("state.json").is_file()),
            "already initialized"
        );
        let homes = global.join("homes");
        fs::create_dir_all(&homes)?;
        let name: String = src
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            .collect();
        let name = if name.is_empty() { "project" } else { &name };
        loop {
            let path = homes.join(format!("{name}-{}", fresh(std::iter::empty())));
            if !path.try_exists()? {
                break path;
            }
        }
    };
    init_core(&home, &src)?;
    registry.insert(key, clean_path(&home.canonicalize()?));
    files::atomic(
        &global.join("projects.json"),
        &serde_json::to_vec(&registry)?,
    )
}

fn resolve_home(explicit: Option<PathBuf>, cwd: &Path) -> Result<(PathBuf, Option<String>)> {
    let cwd = clean_path(&cwd.canonicalize()?);
    for root in cwd.ancestors() {
        if root.join("state.json").is_file() && DIRS.iter().all(|dir| root.join(dir).is_dir()) {
            let inferred = cwd
                .strip_prefix(root.join("hubs"))
                .ok()
                .and_then(|path| path.iter().next()?.to_str())
                .filter(|id| valid_id(id).is_ok())
                .map(str::to_owned);
            if let Some(home) = explicit {
                let same = norm_key(&home)? == norm_key(root)?;
                return Ok((clean_path(&home), inferred.filter(|_| same)));
            }
            return Ok((root.to_owned(), inferred));
        }
    }
    if let Some(home) = explicit {
        return Ok((clean_path(&home), None));
    }
    if let Ok(dir) = global_dir() {
        let registry = projects(&dir)?;
        for path in cwd.ancestors() {
            if let Some(home) = registry
                .get(&norm_key(path)?)
                .filter(|p| p.join("state.json").is_file())
            {
                return Ok((clean_path(home), None));
            }
        }
    }
    anyhow::bail!("project not initialized; run `yhub init` or pass --home")
}

fn resolve_clause(id: Option<String>, inferred: Option<String>) -> Result<String> {
    id.or(inferred)
        .context("specify clause_id or run inside hubs/<id>")
}

// 元のディレクトリから初期の Base を作り、Core に保存する。
fn init_core(home: &Path, source: &Path) -> Result<()> {
    files::directory(source)?;
    let src = source.canonicalize()?;
    let parent = parent_dir(home)?;
    ensure!(!parent.starts_with(&src), "home must be outside source");
    for p in parent.ancestors() {
        ensure!(!p.join(".git").try_exists()?, "home inside Git project");
    }
    let dir = parent.join(home.file_name().context("invalid home")?);
    let existed = dir.try_exists()?;
    if existed {
        files::directory(&dir)?;
        ensure!(dir.canonicalize()? != src, "home must be outside source");
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            ensure!(
                entry.file_name() == "config.toml" && entry.file_type()?.is_file(),
                "home must be empty or contain only config.toml"
            );
        }
    } else {
        fs::create_dir(&dir)?;
    }

    let config = dir.join("config.toml");
    let had_config = config.try_exists()?;
    let mut created = vec![];
    let result = (|| -> Result<()> {
        let lock = fs::File::create_new(dir.join("lock"))?;
        created.push(dir.join("lock"));
        lock.lock()?;
        let ignore = Ignore::load(&dir)?;
        for name in DIRS {
            let path = dir.join(name);
            fs::create_dir(&path)?;
            created.push(path);
        }
        let tree = Objects(dir.join("objects")).scan(&src, true, &ignore, &Tree::new())?;
        let base = Trees(dir.join("trees")).put(&tree)?;
        let state = State {
            source: Some(clean_path(&src)),
            history: vec![BaseEntry {
                revision: 0,
                tree: base.clone(),
                clause: None,
            }],
            base,
            ..State::default()
        };
        files::atomic(&dir.join("state.json"), &serde_json::to_vec(&state)?)
    })();
    if result.is_err() && !created.is_empty() {
        for path in created.iter().skip(1) {
            let _ = fs::remove_dir_all(path);
        }
        if !had_config {
            let _ = fs::remove_file(config);
        }
        let _ = fs::remove_file(&created[0]);
        if !existed {
            let _ = fs::remove_dir(dir);
        }
    }
    result
}

const SHELL_ENV: &str = r#"yhub() {
    local group op arg skip out dir base_dir
    group= op= skip=
    for arg in "$@"; do
        if [ -n "$skip" ]; then skip=; continue; fi
        case "$arg" in
            --home) skip=1; continue ;;
            --home=*) continue ;;
        esac
        if [ -z "$group" ]; then group=$arg; else op=$arg; break; fi
    done
    case "$group $op" in
        "hub create"|"hub activate"|"hub cd"|"base cd")
            out=$(command yhub "$@") || return $?
            dir=$(printf '%s\n' "$out" | tail -n 1)
            if [ -d "$dir" ]; then cd "$dir" || return $?; fi
            printf '%s\n' "$out"
            ;;
        "hub merge"|"hub delete"|"hub stack")
            base_dir=
            case "$PWD" in
                */hubs/*) base_dir=$(command yhub base cd 2>/dev/null || true) ;;
            esac
            command yhub "$@" || return $?
            if [ ! -d "$PWD" ] && [ -n "$base_dir" ] && [ -d "$base_dir" ]; then
                cd "$base_dir" || return $?
            fi
            ;;
        *) command yhub "$@" ;;
    esac
}"#;

const PWSH_ENV: &str = r#"function yhub {
    $exe = (Get-Command yhub -CommandType Application | Select-Object -First 1).Source
    $params = @()
    $words = @()
    $homePath = $null
    for ($index = 0; $index -lt $args.Count; $index++) {
        $word = $args[$index]
        if ($word -eq '--home') { $index++; $homePath = $args[$index]; continue }
        if ($word -match '^--home=(.*)$') { $homePath = $Matches[1]; continue }
        $params += $word
        if ($word -eq '--accept') { $index++; $params += $args[$index]; continue }
        if ($word -notlike '-*') { $words += $word }
    }
    $action = "$($words[0]) $($words[1])"
    if ($action -in 'hub create','hub activate','hub cd','base cd') {
        $lines = @(& $exe @args)
        if ($LASTEXITCODE -eq 0 -and $lines.Count -and (Test-Path -LiteralPath $lines[-1] -PathType Container)) {
            Set-Location -LiteralPath $lines[-1]
        }
        return $lines
    }
    $old = $PWD.Path
    if ($action -in 'hub merge','hub delete','hub stack' -and
        $old -match '^(.*)[\\/]hubs[\\/]([0-9a-f]{6})(?:[\\/]|$)') {
        $root = $Matches[1]
        $id = $Matches[2]
        if ((!$words[2] -or $words[2] -eq $id) -and
            (!$homePath -or (Resolve-Path -LiteralPath $homePath).Path -eq $root)) {
            $base = & $exe --home $root base cd 2>$null
            if ($LASTEXITCODE -eq 0 -and $base) {
                if (!$words[2]) { $params += $id }
                Set-Location -LiteralPath $base -ErrorAction Stop
                & $exe --home $root @params
                if ($LASTEXITCODE -ne 0 -and (Test-Path -LiteralPath $old)) {
                    Set-Location -LiteralPath $old
                }
                return
            }
        }
    }
    & $exe @args
}"#;

/// コマンドラインを解析し、管理領域をロックして操作を実行する。
pub fn run() -> Result<()> {
    let Cli { home, action } = Cli::parse();
    if let Action::Init { source } = action {
        return init(home, source.unwrap_or_else(|| PathBuf::from(".")));
    }
    if let Action::Env { shell } = action {
        println!("{}", if shell == "pwsh" { PWSH_ENV } else { SHELL_ENV });
        return Ok(());
    }
    let (mut home, inferred) = resolve_home(home, &std::env::current_dir()?)?;
    // Windows では削除対象の中にプロセスの作業ディレクトリを残せない。
    if cfg!(windows)
        && inferred.is_some()
        && matches!(
            action,
            Action::Hub(HubCmd::Merge { .. } | HubCmd::Delete { .. })
        )
    {
        home = clean_path(&home.canonicalize()?);
        std::env::set_current_dir(&home)?;
    }
    let (lock, state) = Core::locked_state(&home)?;
    let mut core = Core::load(home, lock, state)?;
    match action {
        Action::Init { .. } | Action::Env { .. } => unreachable!(),
        Action::Status => {
            println!(
                "Base revision {} ({})",
                core.state.revision,
                &core.state.base[..12]
            );
            core.list(None, true)
        }
        Action::Gc => core.gc(),
        Action::Base(cmd) => core.base_cmd(cmd),
        Action::Check(cmd) => core.checks_cmd(cmd),
        Action::Clause(cmd) => core.clauses_cmd(cmd),
        Action::Hub(cmd) => core.hubs_cmd(cmd, inferred),
        Action::Draft(cmd) => core.drafts_cmd(cmd, inferred),
    }
}
