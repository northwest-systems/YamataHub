//! Base と Hub の状態を排他的に更新し、保存済みの内容から作業コピーを作る。
//! ロックは管理情報の保護に使い、検査コマンドを起動する前に解放する。
use crate::{
    files::{self, Ignore, Objects, Tree},
    scope::{self, DraftChange, Scope, ScopeKind},
};
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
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
    /// 結果を JSON で出力する。
    #[arg(long, global = true)]
    json: bool,
    /// Core の保存先。元のプロジェクトの外に指定する。
    #[arg(long, global = true)]
    home: Option<PathBuf>,
    /// 実行するサブコマンド。
    #[command(subcommand)]
    action: Action,
}

#[path = "groups.rs"]
mod groups;
#[path = "revisions.rs"]
mod revisions;
use ClauseStatus::*;
use DraftChange::*;
use files::{Blob, Trees};
/// 操作を選択するサブコマンド。
#[derive(Subcommand)]
enum Action {
    /// 編集範囲の履歴を表示する。
    #[command(subcommand)]
    Scope(revisions::ScopeCmd),
    /// 複数のClauseをまとめてレビューする。
    #[command(subcommand)]
    Group(groups::GroupCmd),
    /// 別件メモを管理する。
    #[command(subcommand)]
    Finding(
        /// 実行するメモ操作。
        FindingCmd,
    ),
    /// シェルに読み込む関数を出力する。
    Env {
        /// 使用するシェル。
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
    /// キーごとに作業コピーからファイルを隠す。
    Hide(
        /// 秘匿対象と操作。
        HideArgs,
    ),
    /// 秘匿していたファイルを戻す。
    Unhide {
        /// 全件を戻す。
        #[arg(long)]
        all: bool,
        /// 表示する登録名。
        keys: Vec<String>,
    },
    /// ブラウザ用のローカル操作画面を起動または停止する。
    Web(
        /// 実行する Web サーバー操作と起動条件。
        WebArgs,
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
/// ローカル Web サーバーの待受と起動条件。
#[derive(clap::Args, Clone)]
pub(crate) struct WebStartOpts {
    /// バックグラウンドで切り離して起動する。
    #[arg(short = 'd', long)]
    pub(crate) daemon: bool,
    /// 待ち受けるループバックアドレス。
    #[arg(long, default_value = "127.0.0.1")]
    pub(crate) host: String,
    /// ポート番号。ゼロなら自動割当。
    #[arg(long, default_value_t = 4173)]
    pub(crate) port: u16,
    /// ブラウザを開かない。
    #[arg(long)]
    pub(crate) no_open: bool,
    /// 状態変更を拒否する。
    #[arg(long)]
    pub(crate) read_only: bool,
}

/// Web サーバーの操作と既定の起動引数をまとめる。
#[derive(clap::Args)]
#[command(args_conflicts_with_subcommands = true)]
pub(crate) struct WebArgs {
    /// サブコマンド省略時の起動条件。
    #[command(flatten)]
    pub(crate) opts: WebStartOpts,
    /// 起動・停止・状態確認のサブコマンド。
    #[command(subcommand)]
    pub(crate) cmd: Option<WebCmd>,
}

/// Web サーバーの起動、停止、稼働確認を選択するサブコマンド。
#[derive(Subcommand)]
pub(crate) enum WebCmd {
    /// ローカル Web サーバーを起動する。
    Start(
        /// 待受とバックグラウンド起動の条件。
        WebStartOpts,
    ),
    /// バックグラウンド稼働中の Web サーバーを停止する。
    Stop,
    /// バックグラウンド稼働中の Web サーバー状態を表示する。
    Status,
    /// 切り離された子プロセスとして待受を実行する内部コマンド。
    #[command(hide = true)]
    ServeDaemon {
        /// 待ち受けるループバックアドレス。
        #[arg(long)]
        host: String,
        /// ポート番号。
        #[arg(long)]
        port: u16,
        /// 状態変更を拒否する。
        #[arg(long)]
        read_only: bool,
        /// 稼働確認と停止要求の照合トークン。
        #[arg(long)]
        token: String,
        /// 親プロセスへ起動結果を書き出す一時ファイル。
        #[arg(long)]
        ready: PathBuf,
    },
}

/// 全件指定と個別の秘匿操作。
#[derive(clap::Args)]
#[command(args_conflicts_with_subcommands = true)]
struct HideArgs {
    /// 登録済み全件を秘匿する。
    #[arg(long)]
    all: bool,
    /// 省略時は全件を秘匿する。
    #[command(subcommand)]
    cmd: Option<HideCmd>,
}
/// 秘匿設定の管理操作。
#[derive(Subcommand)]
enum HideCmd {
    /// 対象パスを登録または置換する。
    #[command(visible_aliases=["create","add"])]
    Set {
        /// 登録名。
        key: String,
        /// ファイルまたはフォルダの相対パス。
        #[arg(required = true)]
        paths: Vec<String>,
        /// 登録と同時に秘匿する。
        #[arg(long)]
        hidden: bool,
    },
    /// 登録済みの設定を一覧表示する。
    List,
    /// 対象ファイルを確認する。
    Show {
        /// 確認する登録名。
        key: String,
    },
    /// 登録を解除する。
    #[command(visible_alias = "remove")]
    Delete {
        /// 解除する登録名一覧。
        #[arg(required = true)]
        keys: Vec<String>,
    },
    /// 指定したキーを秘匿する。
    #[command(external_subcommand)]
    Keys(
        /// 入力順のキー一覧。
        Vec<String>,
    ),
}

/// 検査コマンドを管理する。
#[derive(Subcommand)]
enum CheckCmd {
    /// 検査を登録する。
    Create {
        /// 適用範囲。省略時はすべての作業に適用する。
        #[arg(long,num_args=1..)]
        target: Vec<String>,
        /// 標準出力に必要な文字列。
        #[arg(long)]
        expect: Option<String>,
        /// 実行コマンドと引数。
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// 検査を列挙する。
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
        /// 新しい適用範囲。
        #[arg(long,num_args=1..)]
        target: Vec<String>,
        /// 全作業に適用する。
        #[arg(long, conflicts_with = "target")]
        all_targets: bool,
        /// 標準出力に必要な文字列。
        #[arg(long)]
        expect: Option<String>,
        /// 標準出力の条件を解除する。
        #[arg(long, conflicts_with = "expect")]
        clear_expect: bool,
        /// 新しい実行コマンドと引数。
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// 検査を削除する。
    Delete {
        /// 検査の識別子。
        check_id: String,
    },
}
/// 別件メモの分類。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
enum FindingKind {
    /// 不具合や問題。
    Issue,
    /// 改善の提案。
    Proposal,
}
/// 別件メモへの対応状況。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
enum FindingStatus {
    /// 未対応。
    Open,
    /// 採用済み。
    Accepted,
    /// 保留。
    Deferred,
    /// 見送り。
    Dismissed,
    /// 解決済み。
    Resolved,
}
/// 作業中に発見した別件を保存する文書。
#[derive(Serialize, Deserialize, Clone, Debug)]
struct FindingDoc {
    /// メモの識別子。
    id: String,
    /// 課題か提案かの分類。
    kind: FindingKind,
    /// 現在の対応状態。
    status: FindingStatus,
    /// 要約タイトル。
    title: String,
    /// 内容と根拠。
    #[serde(default)]
    body: String,
    /// 想定する編集範囲。
    #[serde(default)]
    scopes: Vec<String>,
    /// 発見元の作業識別子。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from_clause: Option<String>,
    /// 昇格先の作業識別子。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    promoted_clause: Option<String>,
}
/// 別件メモを管理する操作。
#[derive(Subcommand)]
enum FindingCmd {
    /// メモを登録する。
    Create {
        /// 要約タイトル。
        title: String,
        /// メモの分類。
        #[arg(long, default_value = "issue")]
        kind: FindingKind,
        /// 詳しい内容。
        #[arg(long, default_value = "")]
        body: String,
        /// 想定する編集範囲。
        #[arg(long,num_args=1..)]
        scopes: Vec<String>,
        /// 発見元の作業識別子。
        #[arg(long)]
        from_clause: Option<String>,
    },
    /// メモを絞り込んで列挙する。
    List {
        /// 表示する対応状態。
        #[arg(long)]
        status: Option<FindingStatus>,
        /// 表示する分類。
        #[arg(long)]
        kind: Option<FindingKind>,
    },
    /// メモの詳細を表示する。
    Show {
        /// メモの識別子。
        finding_id: String,
    },
    /// メモの指定項目を変更する。
    Update {
        /// メモの識別子。
        finding_id: String,
        /// 新しいタイトル。
        #[arg(long)]
        title: Option<String>,
        /// 新しい本文。
        #[arg(long)]
        body: Option<String>,
        /// 新しい分類。
        #[arg(long)]
        kind: Option<FindingKind>,
        /// 新しい対応状態。
        #[arg(long)]
        status: Option<FindingStatus>,
        /// 新しい編集範囲。
        #[arg(long,num_args=1..)]
        scopes: Vec<String>,
    },
    /// メモを削除する。
    Delete {
        /// メモの識別子。
        finding_id: String,
    },
    /// メモから待機中の作業を登録する。
    Promote {
        /// メモの識別子。
        finding_id: String,
        /// メモに優先する編集範囲。
        targets: Vec<String>,
    },
}
/// メモの編集範囲を構文検査して正規表記にそろえる。
fn finding_scopes(args: Vec<String>) -> Result<Vec<String>> {
    args.iter()
        .map(|v| Ok(Scope::parse(v)?.to_string()))
        .collect()
}
/// 作業の前提と達成条件。
#[derive(clap::Args, Default)]
struct Requirements {
    /// 先に取り込む作業の識別子。
    #[arg(long,num_args=1..)]
    depends: Vec<String>,
    /// 文章で示す達成条件。
    #[arg(long,num_args=1..)]
    criteria: Vec<String>,
    /// 合格が必要な検査の識別子。
    #[arg(long="criteria-check",num_args=1..)]
    criteria_checks: Vec<String>,
}
/// 作業単位の編集を選択するサブコマンド。
#[derive(Subcommand)]
enum ClauseCmd {
    /// 待機状態の作業を登録する。
    Create {
        /// 作業内容を表すタイトル。
        title: String,
        #[arg(long)]
        group: Option<String>,
        /// 編集対象のファイルまたは関数の一覧。
        #[arg(required = true)]
        targets: Vec<String>,
        /// 前提と達成条件。
        #[command(flatten)]
        requirements: Requirements,
    },
    /// 作業を状態別に列挙する。
    List {
        /// 一覧に表示する作業状態。
        #[arg(long,value_parser=["stack","active","integrated","merged"])]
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
        /// 前提と達成条件。
        #[command(flatten)]
        requirements: Requirements,
        /// 前提を解除する。
        #[arg(long, conflicts_with = "depends")]
        clear_depends: bool,
        /// 文章の達成条件を消去する。
        #[arg(long, conflicts_with = "criteria")]
        clear_criteria: bool,
        /// 必須検査の指定を解除する。
        #[arg(long, conflicts_with = "criteria_checks")]
        clear_criteria_checks: bool,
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
    /// 検証済みの変更をGroupだけに反映する。
    Integrate {
        clause_id: String,
        #[arg(long)]
        accept: String,
    },
    /// 稼働中の作業コピーのパスを表示する。
    Cd {
        /// 作業単位の識別子。
        clause_id: String,
    },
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
        /// 重ならない先行変更を保持して復元する。
        #[arg(long)]
        adapt: bool,
        /// 書き込まずに適用予定の差分を表示する。
        #[arg(long)]
        dry_run: bool,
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
    /// 人や AI に提示する文章の達成条件一覧。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    criteria: Vec<String>,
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
/// キーごとの秘匿対象と表示状態。
#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct HideRule {
    /// 小文字に統一したキー。
    pub(crate) key: String,
    /// 末尾の区切りを除いた相対パス一覧。
    pub(crate) paths: Vec<String>,
    /// 作業コピーから除く場合に真。
    #[serde(default)]
    pub(crate) hidden: bool,
}
/// コマンド名と衝突しないキーを小文字で返す。
fn valid_hide_key(raw: &str) -> Result<String> {
    ensure!(
        (1..=64).contains(&raw.len())
            && !raw.starts_with('-')
            && raw
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)),
        "invalid hide key: {raw}"
    );
    let key = raw.to_ascii_lowercase();
    ensure!(
        ![
            "set", "create", "add", "list", "show", "delete", "remove", "all", "help"
        ]
        .contains(&key.as_str()),
        "reserved hide key: {key}"
    );
    Ok(key)
}
/// ファイル名とディレクトリ名から関数の予約種別を選ぶ。
fn function_kind(file: &str) -> ScopeKind {
    let lower = file.to_lowercase();
    let name = lower.rsplit('/').next().unwrap();
    if lower.split('/').any(|d| matches!(d, "test" | "tests"))
        || name.starts_with("test_")
        || ["_test.", ".test.", ".spec."]
            .iter()
            .any(|s| name.contains(s))
    {
        ScopeKind::Test
    } else {
        ScopeKind::Fn
    }
}
/// 検証時に実行するコマンドと適用条件。

/// 検証時に実行するコマンドと適用条件。
#[derive(Serialize, Deserialize, Clone, Debug)]
struct Check {
    /// 16進数6桁の検査識別子。
    id: String,
    /// 適用範囲。空なら全作業に適用する。
    #[serde(default)]
    targets: Vec<Scope>,
    /// 標準出力に必要な文字列。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expect: Option<String>,
    /// 実行するコマンドと引数。
    command: Vec<String>,
}

impl Check {
    /// 必須検査とファイル範囲に一致する検査を選ぶ。
    fn matches(&self, c: &ClauseState) -> bool {
        self.targets.is_empty()
            || c.criteria_checks.contains(&self.id)
            || self
                .targets
                .iter()
                .any(|t| c.scopes.iter().any(|s| t.same_or_overlapping_file(s)))
    }
}
/// 保存するプロジェクトの論理状態。
#[derive(Serialize, Deserialize, Default)]
struct State {
    /// 未所属の旧データもそのまま開けるよう、所属の正本はこの表だけに置く。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    groups: BTreeMap<String, ReviewGroup>,
    /// 登録元のディレクトリ。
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
    /// 正規化したキーに対応する秘匿設定。
    #[serde(default)]
    pub(crate) hides: BTreeMap<String, HideRule>,

    /// 検査識別子と実行条件の対応表。
    checks: BTreeMap<String, Check>,
}
/// 各取り込みの不変なツリーを保持し、同じ関数への連続変更も追跡する。
#[derive(Serialize, Deserialize, Clone)]
struct ReviewGroup {
    #[serde(default)]
    closed: bool,
    #[serde(default)]
    approved: bool,
    #[serde(default)]
    description: String,
    #[serde(default)]
    comments: Vec<ClauseComment>,
    title: String,
    anchor: String,
    depends: Vec<String>,
    members: Vec<String>,
    steps: Vec<(String, String)>,
    verified: Option<String>,
    merged: Option<u64>,
}
impl ReviewGroup {
    fn head(&self) -> &str {
        self.steps.last().map_or(&self.anchor, |(_, tree)| tree)
    }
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
    /// 先に取り込む必要がある作業の識別子一覧。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    depends: Vec<String>,
    /// 合格が必須の検査識別子一覧。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    criteria_checks: Vec<String>,
    /// 編集対象のファイルと関数の一覧。
    scopes: Vec<Scope>,
    /// 予約や取り込みの進行状態。
    status: ClauseStatus,
}
/// 作業コピーの有無と取り込み状況。
#[derive(Serialize, Deserialize, Clone)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ClauseStatus {
    Integrated,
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
            Integrated => "integrated",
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

/// 管理領域に必要なディレクトリ名。
const DIRS: [&str; 5] = ["clauses", "drafts", "hubs", "trees", "objects"];
/// Base、各 Hub、検査設定を管理し、状態の更新を排他制御する。
struct Core {
    /// JSON 形式で結果を返すか。
    json: bool,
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

/// 一つの JSON 値を標準出力に書き出す。
fn output(value: impl Serialize) -> Result<()> {
    println!("{}", serde_json::to_string(&value)?);
    Ok(())
}
impl Core {
    /// 新規登録の識別子を指定された形式で返す。
    fn print_id(&self, id: &str) {
        if self.json {
            println!("{}", json!({"id":id}))
        } else {
            println!("{id}")
        }
    }
    /// 出力先や作業場所を指定された形式で返す。
    fn print_path(&self, path: &Path) {
        if self.json {
            println!("{}", json!({"path":path}))
        } else {
            println!("{}", path.display())
        }
    }
    /// 作業の条件と依存先の状態をまとめて返す。
    fn clause_json(&self, id: &str) -> Result<Value> {
        let clause = self.clause(id)?;
        let document = self.doc(id)?;
        let mut deps = vec![];
        for dep in &clause.depends {
            deps.push(json!({"id":dep,"status":self.clause(dep)?.status.label()}))
        }
        let mut row = json!({
            "group":self.group_of(id), "id": id, "title": document.title, "status": clause.status.label(), "scopes": clause.scopes,
            "criteria": document.criteria, "criteria_checks": clause.criteria_checks,
            "depends": deps, "comments": document.comments
        });
        if let Active {
            start, verified, ..
        } = &clause.status
        {
            row["path"] = json!(self.work(id));
            row["pending"] = json!(start != self.working_key(id));
            row["start"] = json!(start);
            row["verified"] = json!(verified);
        }
        Ok(row)
    }
    /// 変更ファイルごとに変更前後の保存内容を返す。
    fn changes(&self, t: &Tree) -> Vec<Value> {
        self.base
            .keys()
            .chain(t.keys())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter(|p| self.base.get(*p) != t.get(*p))
            .map(|p| json!({"file":p,"old":self.base.get(p),"new":t.get(p)}))
            .collect()
    }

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
        state.validate_groups()?;
        for id in state.clauses.keys() {
            valid_id(id)?;
        }
        Ok((lock, state))
    }
    /// ロック済みの状態に保存先と最新の除外設定を関連付ける。
    fn load(root: PathBuf, lock: fs::File, state: State) -> Result<Self> {
        fs::create_dir_all(root.join("findings"))?;
        files::directory(&root.join("findings"))?;
        for dir in DIRS {
            files::directory(&root.join(dir))?;
        }
        let trees = Trees(root.join("trees"));
        let base = trees.get(&state.base)?;
        let objects = Objects(root.join("objects"));

        Ok(Self {
            json: false,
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
        for review_group in self.state.groups.values_mut() {
            review_group.approved = false;
            review_group.verified = None;
        }
        for c in self.state.clauses.values_mut() {
            if let Active { verified, .. } = &mut c.status {
                *verified = None
            }
        }
    }
    // 編集対象の指定を検査し、関数指定の場合は Base にその関数があることを確認する。
    fn validate(&self, scope: &Scope) -> Result<()> {
        self.validate_in(scope, &self.base)
    }
    fn validate_in(&self, scope: &Scope, tree: &Tree) -> Result<()> {
        ensure!(
            !self
                .ignore
                .excluded(scope.file.trim_end_matches('/'), scope.is_dir(), tree),
            "ignored path: {}",
            scope.file
        );
        scope.validate_base(tree, &self.objects)
    }

    /// 予約対象の妥当性と同一作業内の競合を確認する。
    fn validate_scopes(&self, scopes: &[Scope]) -> Result<()> {
        for (i, s) in scopes.iter().enumerate() {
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
                !self
                    .ignore
                    .excluded(scope.file.trim_end_matches('/'), scope.is_dir(), start),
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
            let scopes: Vec<_> = h.scopes.iter().filter(|s| s.matches_file(p)).collect();
            ensure!(!scopes.is_empty(), "outside scope: {p}");
            scope::project_file(p, &scopes, a, b, &mut merged, &self.objects, &mut changes)?;
        }
        files::validate_tree(&merged)?;
        Ok((merged, changes))
    }

    /// パスを秘匿している最初のキーを返す。
    fn is_path_hidden<'a>(hides: &'a BTreeMap<String, HideRule>, path: &str) -> Option<&'a str> {
        hides
            .values()
            .find(|r| r.hidden && r.paths.iter().any(|rp| scope::path_matches_dir(rp, path)))
            .map(|r| r.key.as_str())
    }
    /// 開始版から物理的に取り除くファイルを列挙する。
    fn hidden_for(hides: &BTreeMap<String, HideRule>, start: &Tree) -> BTreeSet<String> {
        start
            .keys()
            .filter(|p| Self::is_path_hidden(hides, p).is_some())
            .cloned()
            .collect()
    }
    /// 新規ファイルも含め秘匿先への書き込みを拒否する。
    fn require_visible(&self, p: &str) -> Result<()> {
        if let Some(key) = Self::is_path_hidden(&self.state.hides, p) {
            anyhow::bail!("hidden path ({key}): {p}")
        }
        Ok(())
    }
    /// 予約先自体が秘匿中なら作業開始を拒否する。
    fn visible_scopes(&self, scopes: &[Scope]) -> Result<()> {
        for s in scopes {
            if let Some(key) = Self::is_path_hidden(&self.state.hides, s.file.trim_end_matches('/'))
            {
                anyhow::bail!("scope {s} is hidden by key '{key}'; run `yhub unhide {key}` first")
            }
        }
        Ok(())
    }

    /// 秘匿したファイルの再作成を拒否し、論理上の開始内容を補完する。
    fn scan_work(&self, id: &str, start: &Tree, save: bool) -> Result<Tree> {
        let mut current = self.objects.scan_with(&self.work(id), save, |p, dir| {
            // 秘匿先では通常は無視するファイルも検査する。
            if dir && Self::is_path_hidden(&self.state.hides, p).is_some() {
                return Ok(false);
            }
            if !dir {
                self.require_visible(p)?
            }
            Ok(self.ignore.excluded(p, dir, start))
        })?;
        for p in Self::hidden_for(&self.state.hides, start) {
            current.insert(p.clone(), start[&p].clone());
        }
        Ok(current)
    }
    /// 全作業の変更有無を先に検査し、表示状態が変わるファイルだけを同期する。
    fn save_hides(&mut self, old: BTreeMap<String, HideRule>) -> Result<()> {
        let mut changes = Vec::new();
        for (id, c) in &self.state.clauses {
            if !matches!(c.status, Active { .. }) {
                continue;
            }
            let start = self.start(id)?;
            let after = Self::hidden_for(&self.state.hides, &start);
            let before = Self::hidden_for(&old, &start);
            let work = self.work(id);

            let disk = self.objects.scan_with(&work, false, |p, dir| {
                if Self::is_path_hidden(&self.state.hides, p).is_some()
                    && Self::is_path_hidden(&old, p).is_none()
                {
                    ensure!(
                        dir || start.contains_key(p),
                        "modified file in hub {id}: {p}"
                    );
                    return Ok(false);
                }
                Ok(self.ignore.excluded(p, dir, &start))
            })?;
            for p in before.symmetric_difference(&after) {
                let hide = after.contains(p);
                if hide {
                    ensure!(
                        disk.get(p) == Some(&start[p]),
                        "modified file in hub {id}: {p}"
                    );
                } else {
                    ensure!(!disk.contains_key(p), "outside scope: {p}");
                }
                changes.push((work.clone(), p.clone(), start[p].clone(), hide));
            }
        }

        let mut done = 0;
        let result = (|| {
            for (work, p, blob, hide) in &changes {
                if *hide {
                    let path = work.join(p);
                    fs::remove_file(&path)?;
                    for parent in path.ancestors().skip(1) {
                        if parent == work || fs::remove_dir(parent).is_err() {
                            break;
                        }
                    }
                } else {
                    self.objects.restore(work, p, blob)?
                }
                done += 1;
            }
            self.save()
        })();
        if result.is_err() {
            for (work, p, blob, hide) in changes[..done].iter().rev() {
                if *hide {
                    self.objects.restore(work, p, blob)?
                } else {
                    fs::remove_file(work.join(p))?
                }
            }
        }
        result
    }
    /// 作業コピーを開始時の版と照合し、指定された版に変更を重ねる。
    fn inspect(&self, id: &str, latest: bool) -> Result<(Tree, Vec<DraftChange>)> {
        let start = self.start(id)?;
        let current = self.scan_work(id, &start, true)?;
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
            current == self.scan_work(id, &self.start(id)?, false)?,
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
    fn draft_plan(&self, id: &str, d: &Draft, adapt: bool) -> Result<(Tree, Tree)> {
        ensure!(d.clause_id == id, "wrong clause");
        let (current, _) = self.inspect(id, false)?;
        let scopes = &self.clause(id)?.scopes;
        let next = if adapt {
            scope::restore_changes(scopes, &current, &d.changes, &self.objects, true)?
        } else {
            scope::apply_changes(scopes, &current, &d.changes, &self.objects)?
        };
        files::validate_tree(&next)?;
        Ok((current, next))
    }

    /// 適用時と同じ計算結果を使用し、作業ファイルと検証状態は変更しない。
    fn draft_preview(&self, id: &str, draft: &Draft, adapt: bool) -> Result<String> {
        let (current, next) = self.draft_plan(id, draft, adapt)?;
        let mut preview = String::new();
        for file in current.keys().chain(next.keys()).collect::<BTreeSet<_>>() {
            if current.get(file) == next.get(file) {
                continue;
            }
            self.require_visible(file)?;
            let read = |tree: &Tree| -> Result<String> {
                Ok(tree
                    .get(file)
                    .map(|blob| self.objects.text(blob))
                    .transpose()?
                    .unwrap_or_default())
            };
            let before = read(&current)?;
            let after = read(&next)?;
            preview.push_str(&format!("=== {file} ===\n"));
            preview.push_str(
                &similar::TextDiff::from_lines(&before, &after)
                    .unified_diff()
                    .header(file, file)
                    .to_string(),
            );
        }
        Ok(preview)
    }

    fn apply(&mut self, id: &str, draft: Draft, adapt: bool) -> Result<()> {
        let (current, next) = self.draft_plan(id, &draft, adapt)?;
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
                self.require_visible(file)?;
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
        if self.json {
            return output(self.changes(t));
        }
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
                self.print_id(&id);
            }
            List { clause } => {
                if let Some(id) = &clause {
                    self.clause(id)?;
                }
                if self.json {
                    return output(
                        self.drafts()?
                            .into_iter()
                            .filter(|d| clause.as_ref().is_none_or(|v| v == &d.clause_id))
                            .collect::<Vec<_>>(),
                    );
                }
                for d in self.drafts()? {
                    if clause.as_ref().is_none_or(|v| v == &d.clause_id) {
                        Self::summary(&d)
                    }
                }
            }
            Show { draft_id } => {
                let d = self.draft(&draft_id)?;
                if self.json {
                    return output(d);
                }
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
                adapt,
                dry_run,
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
                if dry_run {
                    let preview = self.draft_preview(&clause_id, &d, adapt)?;
                    if self.json {
                        return output(json!({"ok":true,"dry_run":true,"diff":preview}));
                    }
                    print!("{preview}");
                } else {
                    self.apply(&clause_id, d, adapt)?;
                }
            }
        }
        Ok(())
    }

    /// 登録パスを正規化し、将来追加できないパスを除く。
    fn norm_hide_path(&self, raw: &str) -> Result<String> {
        let path = raw.trim_end_matches('/');
        files::valid_path(path)?;
        ensure!(
            !self.ignore.excluded(path, true, &self.base),
            "ignored path: {path}"
        );
        ensure!(
            !self.base.keys().any(|f| path
                .to_lowercase()
                .starts_with(&format!("{}/", f.to_lowercase()))),
            "file exists at directory path"
        );
        Ok(path.into())
    }
    /// 現在のBaseに一致するファイルを添える。
    fn hide_row(&self, r: &HideRule) -> Value {
        let files: Vec<_> = self
            .base
            .keys()
            .filter(|p| r.paths.iter().any(|rp| scope::path_matches_dir(rp, p)))
            .collect();
        json!({"key":r.key,"paths":r.paths,"hidden":r.hidden,"files":files})
    }
    /// 秘匿ルールの照会と作業コピーへの反映を行う。
    fn hide(&mut self, cmd: HideCmd, hidden: bool) -> Result<()> {
        use HideCmd::*;
        let old = self.state.hides.clone();
        let delete = matches!(cmd, Delete { .. });
        match cmd {
            Set { key, paths, hidden } => {
                let key = valid_hide_key(&key)?;
                let mut seen = BTreeSet::new();
                let mut normalized = vec![];
                for raw in paths {
                    let path = self.norm_hide_path(&raw)?;
                    if seen.insert(path.to_lowercase()) {
                        normalized.push(path)
                    }
                }
                ensure!(!normalized.is_empty(), "missing paths");
                let hidden = hidden || old.get(&key).is_some_and(|r| r.hidden);
                self.state.hides.insert(
                    key.clone(),
                    HideRule {
                        key,
                        paths: normalized,
                        hidden,
                    },
                );
            }
            List | Show { .. } => {
                let single = matches!(cmd, Show { .. });
                let rules = if let Show { key } = cmd {
                    let key = valid_hide_key(&key)?;
                    vec![
                        old.get(&key)
                            .with_context(|| format!("unknown hide key: {key}"))?,
                    ]
                } else {
                    old.values().collect()
                };
                if self.json {
                    if single {
                        return output(self.hide_row(rules[0]));
                    }
                    return output(rules.iter().map(|r| self.hide_row(r)).collect::<Vec<_>>());
                }
                for r in rules {
                    println!(
                        "{} {} {}",
                        r.key,
                        if r.hidden { "hidden" } else { "visible" },
                        r.paths.join(" ")
                    );
                    if single {
                        for p in self.hide_row(r)["files"].as_array().unwrap() {
                            println!("{}", p.as_str().unwrap())
                        }
                    }
                }
                return Ok(());
            }
            Delete { keys } | Keys(keys) => {
                let keys = if !delete && keys.is_empty() {
                    old.keys().cloned().collect()
                } else {
                    keys
                };
                for raw in keys {
                    ensure!(!raw.starts_with('-'), "unknown option: {raw}");
                    let key = valid_hide_key(&raw)?;
                    let rule = self
                        .state
                        .hides
                        .get_mut(&key)
                        .with_context(|| format!("unknown hide key: {key}"))?;
                    if delete {
                        self.state.hides.remove(&key);
                    } else {
                        rule.hidden = hidden
                    }
                }
            }
        }
        self.save_hides(old)
    }

    /// 検査の適用条件と実行内容を一行で表示する。
    fn print_check(c: &Check) {
        let targets = if c.targets.is_empty() {
            "*".to_owned()
        } else {
            c.targets
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(" ")
        };
        println!(
            "{} targets={} expect={} -- {}",
            c.id,
            targets,
            c.expect.as_deref().unwrap_or("none"),
            c.command.join(" ")
        );
    }
    /// 実行条件を検査し、変更前の承認を無効にする。
    fn register(&mut self, c: Check) -> Result<()> {
        ensure!(
            c.command.first().is_some_and(|v| !v.is_empty()),
            "empty command"
        );
        ensure!(
            c.expect.as_ref().is_none_or(|v| !v.is_empty()),
            "empty expect"
        );
        self.state.checks.insert(c.id.clone(), c);
        self.invalidate();
        self.save()
    }
    /// 検査コマンドの登録、参照、更新、削除を行う。
    fn checks_cmd(&mut self, cmd: CheckCmd) -> Result<()> {
        use CheckCmd::*;
        let parse_targets = |target: Vec<String>| {
            target
                .iter()
                .map(|raw| Scope::parse(raw))
                .collect::<Result<Vec<_>>>()
        };
        match cmd {
            Create {
                target,
                expect,
                command,
            } => {
                let id = fresh(self.state.checks.keys());
                self.register(Check {
                    id: id.clone(),
                    targets: parse_targets(target)?,
                    expect,
                    command,
                })?;
                self.print_id(&id);
            }
            List => {
                if self.json {
                    return output(self.state.checks.values().collect::<Vec<_>>());
                }
                for c in self.state.checks.values() {
                    Self::print_check(c)
                }
            }
            Show { check_id } => {
                valid_id(&check_id)?;
                let c = self.state.checks.get(&check_id).context("unknown check")?;
                if self.json {
                    return output(c);
                }
                Self::print_check(c);
            }
            Update {
                check_id,
                target,
                all_targets,
                expect,
                clear_expect,
                command,
            } => {
                valid_id(&check_id)?;
                let mut c = self
                    .state
                    .checks
                    .get(&check_id)
                    .context("unknown check")?
                    .clone();
                if all_targets || !target.is_empty() {
                    c.targets = parse_targets(target)?;
                }
                if clear_expect || expect.is_some() {
                    c.expect = expect;
                }
                if !command.is_empty() {
                    c.command = command;
                }
                self.register(c)?;
            }
            Delete { check_id } => {
                ensure!(
                    !self
                        .state
                        .clauses
                        .values()
                        .any(|c| !matches!(c.status, Merged { .. })
                            && c.criteria_checks.contains(&check_id)),
                    "referenced by clause criteria"
                );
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
    fn checkout(&self, path: &Path, tree: &Tree) -> Result<()> {
        self.objects.checkout(tree, path)?;
        ensure!(
            self.objects.scan(path, false, &self.ignore, tree)? == *tree,
            "checkout mismatch"
        );
        Ok(())
    }
    /// 待機中の作業に最新のBaseと新しい作業識別子を割り当てる。
    fn activate(&mut self, id: &str) -> Result<()> {
        self.select_group(id)?;
        if let Some(key) = self.group_of(id) {
            ensure!(!self.group(key)?.closed, "group closed");
            for dep in &self.group(key)?.depends {
                ensure!(self.group(dep)?.merged.is_some(), "blocked by group {dep}");
            }
        }
        let clause = self.clause(id)?;
        ensure!(matches!(clause.status, Stack), "not stacked");
        self.ready(id, &clause.depends)?;
        self.visible_scopes(&clause.scopes)?;
        self.validate_scopes(&clause.scopes)?;
        if let Some(other) = self.conflict(id, &clause.scopes) {
            anyhow::bail!("scope reserved by {other}")
        }
        let path = self.work(id);
        ensure!(!path.try_exists()?, "existing work directory");
        let tmp = self.temp_hub()?;
        let mut visible = self.base.clone();
        for hidden_path in Self::hidden_for(&self.state.hides, &self.base) {
            visible.remove(&hidden_path);
        }
        self.checkout(tmp.path(), &visible)?;
        fs::rename(tmp.path(), &path)?;
        self.state.clauses.get_mut(id).unwrap().status = Active {
            session_id: Uuid::new_v4().to_string(),
            start: self.working_key(id).to_owned(),
            verified: None,
            verifying: None,
        };
        if let Err(save_error) = self.save() {
            let _ = fs::rename(path, tmp.path());
            return Err(save_error);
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
        if !self.json
            && let Some(key) = draft
        {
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
    /// 全作業のコメントと重ならない識別子を返す。
    fn comment_id(&self) -> Result<String> {
        let docs = self
            .state
            .clauses
            .keys()
            .map(|k| self.doc(k))
            .collect::<Result<Vec<_>>>()?;
        Ok(fresh(
            docs.iter().flat_map(|d| d.comments.iter().map(|c| &c.id)),
        ))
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
                let id = self.comment_id()?;
                doc.comments.push(ClauseComment {
                    id: id.clone(),
                    author,
                    body,
                });
                self.write_doc(&doc)?;
                self.print_id(&id);
                return Ok(());
            }
            List { .. } => {
                if self.json {
                    return output(doc.comments);
                }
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
        let mut rows = vec![];
        for (id, c) in &self.state.clauses {
            let label = c.status.label();
            if status.is_some_and(|v| v != label) {
                continue;
            }
            let n = drafts.iter().filter(|d| d.clause_id == *id).count();
            if self.json {
                let mut row = self.clause_json(id)?;
                row["drafts"] = json!(n);
                rows.push(row);
                continue;
            }
            print!(
                "{id} {label} drafts={n} {} {}",
                labels(c),
                self.doc(id)?.title
            );
            if paths && let Active { start, .. } = &c.status {
                print!(
                    " pending={} {}",
                    start != self.working_key(id),
                    self.work(id).display()
                );
            }
            println!();
        }
        if self.json {
            if paths {
                return output(
                    json!({"revision":self.state.revision,"base":self.state.base,"clauses":rows}),
                );
            }
            return output(rows);
        }
        Ok(())
    }
    /// タイトルを更新し、稼働中の範囲変更では変更を退避して予約を取り直す。
    fn update(&mut self, id: &str, title: Option<String>, args: Vec<String>) -> Result<()> {
        self.select_group(id)?;
        let status = self.clause(id)?.status.clone();
        ensure!(
            title.as_ref().is_none_or(|t| !t.trim().is_empty()),
            "empty title"
        );
        if !args.is_empty() {
            ensure!(!matches!(status, Merged { .. }), "already merged");
            let scopes = self.parse_scopes(args)?;
            if matches!(status, Active { .. }) {
                self.visible_scopes(&scopes)?;
                let blocked = self.conflict(id, &scopes).is_some();
                self.stack(id, false, Some(scopes))?;
                if blocked {
                    if !self.json {
                        println!("stacked")
                    }
                } else {
                    self.activate(id)?;
                    if !self.json {
                        println!("activated {}", self.work(id).display());
                    }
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
    /// メモの識別子を検査して保存先を返す。
    fn finding_path(&self, id: &str) -> Result<PathBuf> {
        valid_id(id)?;
        Ok(self.root.join(format!("findings/{id}.toml")))
    }
    /// メモの内容とファイル名の一致を確認する。
    fn finding(&self, id: &str) -> Result<FindingDoc> {
        let d: FindingDoc = toml::from_str(&fs::read_to_string(self.finding_path(id)?)?)?;
        ensure!(d.id == id, "invalid finding document");
        Ok(d)
    }
    /// タイトルを確認してメモを一括保存する。
    fn write_finding(&self, d: &FindingDoc) -> Result<()> {
        ensure!(!d.title.trim().is_empty(), "empty title");
        files::atomic(&self.finding_path(&d.id)?, toml::to_string(d)?.as_bytes())
    }
    /// メモの登録、参照、変更、削除と作業への昇格を行う。
    fn findings_cmd(&mut self, cmd: FindingCmd, inferred: Option<String>) -> Result<()> {
        use FindingCmd::*;
        match cmd {
            Create {
                title,
                kind,
                body,
                scopes,
                from_clause,
            } => {
                if let Some(id) = &from_clause {
                    self.clause(id)?;
                }
                let from_clause = from_clause.or_else(|| {
                    inferred.filter(|id| {
                        matches!(
                            self.state.clauses.get(id).map(|c| &c.status),
                            Some(Active { .. })
                        )
                    })
                });
                let mut id = fresh(std::iter::empty());
                while self.finding_path(&id)?.try_exists()? {
                    id = fresh(std::iter::empty())
                }
                self.write_finding(&FindingDoc {
                    id: id.clone(),
                    title,
                    kind,
                    body,
                    scopes: finding_scopes(scopes)?,
                    status: FindingStatus::Open,
                    from_clause,
                    promoted_clause: None,
                })?;
                self.print_id(&id);
            }
            List { kind, status } => {
                let mut rows = vec![];
                for entry in fs::read_dir(self.root.join("findings"))? {
                    let path = entry?.path();
                    if path.extension().is_some_and(|v| v == "toml") {
                        let d = self.finding(
                            path.file_stem()
                                .and_then(|v| v.to_str())
                                .context("invalid finding name")?,
                        )?;
                        if kind.is_none_or(|k| k == d.kind) && status.is_none_or(|v| v == d.status)
                        {
                            rows.push(d)
                        }
                    }
                }
                rows.sort_by(|a, b| a.id.cmp(&b.id));
                if self.json {
                    return output(rows);
                }
                for d in rows {
                    use clap::ValueEnum;
                    println!(
                        "{} {} {} {}",
                        d.id,
                        d.status.to_possible_value().unwrap().get_name(),
                        d.kind.to_possible_value().unwrap().get_name(),
                        d.title
                    )
                }
            }
            Show { finding_id } => {
                let d = self.finding(&finding_id)?;
                if self.json {
                    return output(d);
                }
                print!("{}", toml::to_string(&d)?);
            }
            Update {
                finding_id,
                title,
                body,
                kind,
                status,
                scopes,
            } => {
                let mut d = self.finding(&finding_id)?;
                if let Some(t) = title {
                    d.title = t
                }
                if let Some(b) = body {
                    d.body = b
                }
                if let Some(k) = kind {
                    d.kind = k
                }
                if let Some(v) = status {
                    d.status = v
                }
                if !scopes.is_empty() {
                    d.scopes = finding_scopes(scopes)?
                }
                self.write_finding(&d)?;
            }
            Delete { finding_id } => fs::remove_file(self.finding_path(&finding_id)?)?,
            Promote {
                finding_id,
                targets,
            } => {
                let mut d = self.finding(&finding_id)?;
                let targets = if targets.is_empty() {
                    d.scopes.clone()
                } else {
                    targets
                };
                ensure!(!targets.is_empty(), "missing scopes");
                let id = self.create_clause(
                    d.title.clone(),
                    targets,
                    Requirements::default(),
                    d.body.clone(),
                    None,
                )?;
                d.promoted_clause = Some(id.clone());
                d.status = FindingStatus::Accepted;
                self.write_finding(&d)?;
                self.print_id(&id);
            }
        }
        Ok(())
    }
    /// 前提がすべて取り込まれているかを確認する。
    fn ready(&self, id: &str, deps: &[String]) -> Result<()> {
        for dep in deps {
            ensure!(
                matches!(self.clause(dep)?.status, Merged { .. })
                    || (matches!(self.clause(dep)?.status, Integrated)
                        && self.group_of(id) == self.group_of(dep)),
                "blocked by dependency {dep}"
            )
        }
        Ok(())
    }
    /// 更新する作業に戻る依存経路と未登録の参照を拒否する。
    fn validate_requirements(&self, id: &str, r: &Requirements) -> Result<()> {
        let mut pending = r.depends.iter().collect::<Vec<_>>();
        let mut seen = BTreeSet::new();
        while let Some(dep) = pending.pop() {
            ensure!(dep != id, "dependency cycle: {id}");
            if seen.insert(dep) {
                pending.extend(&self.clause(dep)?.depends)
            }
        }
        for check in &r.criteria_checks {
            ensure!(
                self.state.checks.contains_key(check),
                "unknown check: {check}"
            )
        }
        Ok(())
    }
    /// 作業文書と待機状態を登録し、必要なら最初のコメントを付ける。
    fn create_clause(
        &mut self,
        title: String,
        targets: Vec<String>,
        requirements: Requirements,
        body: String,
        group: Option<String>,
    ) -> Result<String> {
        if let Some(key) = &group {
            let review_group = self.group(key)?;
            ensure!(!review_group.closed, "group closed");
            ensure!(review_group.merged.is_none(), "already merged");
            self.base = self.trees.get(review_group.head())?;
        }
        ensure!(!title.trim().is_empty(), "empty title");
        let scopes = self.parse_scopes(targets)?;
        let id = fresh(
            self.state
                .clauses
                .keys()
                .chain(self.state.history.iter().filter_map(|e| e.clause.as_ref())),
        );
        self.validate_requirements(&id, &requirements)?;
        let mut comments = vec![];
        if !body.is_empty() {
            comments.push(ClauseComment {
                id: self.comment_id()?,
                author: "finding".into(),
                body,
            })
        }
        self.write_doc(&ClauseDoc {
            id: id.clone(),
            title,
            criteria: requirements.criteria,
            comments,
        })?;
        if let Some(key) = group {
            let review_group = self.state.groups.get_mut(&key).unwrap();
            review_group.members.push(id.clone());
            review_group.approved = false;
            review_group.verified = None;
        }
        self.state.clauses.insert(
            id.clone(),
            ClauseState {
                scopes,
                status: Stack,
                depends: requirements.depends,
                criteria_checks: requirements.criteria_checks,
            },
        );
        self.save()?;
        Ok(id)
    }
    /// 達成条件と前提の現在の状態を表示する。
    fn conditions(&self, c: &ClauseState, d: &ClauseDoc) -> Result<()> {
        for text in &d.criteria {
            println!("criteria {text}")
        }
        for check in &c.criteria_checks {
            println!("criteria_checks {check}")
        }
        for dep in &c.depends {
            println!("depends {dep} {}", self.clause(dep)?.status.label())
        }
        Ok(())
    }
    /// 作業単位と作業文書の管理操作を実行する。
    fn clauses_cmd(&mut self, cmd: ClauseCmd) -> Result<()> {
        use ClauseCmd::*;
        match cmd {
            Create {
                title,
                targets,
                requirements,
                group,
            } => {
                let id = self.create_clause(title, targets, requirements, String::new(), group)?;
                self.print_id(&id);
            }
            List { status } => self.list(status.as_deref(), false)?,
            Show { clause_id: id } => {
                let clause = self.clause(&id)?;
                let document = self.doc(&id)?;
                if self.json {
                    let mut row = self.clause_json(&id)?;
                    row["drafts"] = json!(
                        self.drafts()?
                            .iter()
                            .filter(|draft| draft.clause_id == id)
                            .map(|draft| &draft.id)
                            .collect::<Vec<_>>()
                    );
                    return output(row);
                }
                println!(
                    "{id} {} {} {}",
                    clause.status.label(),
                    labels(clause),
                    document.title
                );
                for draft in self.drafts()?.iter().filter(|draft| draft.clause_id == id) {
                    println!("draft {}", draft.id)
                }
                self.conditions(clause, &document)?;
                Self::comments(&document);
            }
            Update {
                clause_id,
                title,
                scopes,
                requirements,
                clear_depends,
                clear_criteria,
                clear_criteria_checks,
            } => {
                let clause = self.clause(&clause_id)?;
                ensure!(
                    !matches!(clause.status, Integrated),
                    "clause already integrated"
                );
                self.validate_requirements(&clause_id, &requirements)?;
                if matches!(clause.status, Active { .. }) {
                    self.ready(&clause_id, &requirements.depends)?
                }
                self.update(&clause_id, title, scopes)?;
                if clear_criteria || !requirements.criteria.is_empty() {
                    let mut document = self.doc(&clause_id)?;
                    document.criteria = requirements.criteria;
                    self.write_doc(&document)?;
                }
                if clear_depends
                    || clear_criteria_checks
                    || !requirements.depends.is_empty()
                    || !requirements.criteria_checks.is_empty()
                {
                    let clause = self.state.clauses.get_mut(&clause_id).unwrap();
                    if clear_depends || !requirements.depends.is_empty() {
                        clause.depends = requirements.depends
                    }
                    if clear_criteria_checks || !requirements.criteria_checks.is_empty() {
                        clause.criteria_checks = requirements.criteria_checks
                    }
                    if let Active { verified, .. } = &mut clause.status {
                        *verified = None
                    }
                    self.save()?;
                }
            }
            Delete { clause_id: id } => {
                ensure!(
                    !self
                        .state
                        .clauses
                        .values()
                        .any(|clause| clause.depends.contains(&id)),
                    "referenced by depends"
                );
                match self.clause(&id)?.status {
                    Stack => (),
                    Active { .. } => anyhow::bail!("use hub delete or hub stack first"),
                    Integrated | Merged { .. } => anyhow::bail!("cannot delete merged clause"),
                }
                ensure!(self.group_of(&id).is_none(), "remove from group first");
                let drafts = self.drafts()?;
                self.state.clauses.remove(&id);
                self.save()?;
                fs::remove_file(self.root.join(format!("clauses/{id}.toml")))?;
                for draft in drafts.iter().filter(|draft| draft.clause_id == id) {
                    fs::remove_file(self.draft_path(&draft.id))?;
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
            self.working_key(id),
            session_id,
            &c.scopes,
            &c.depends,
            &c.criteria_checks,
            &self.state.checks,
            &self.ignore.patterns,
            tree,
        ))?))
    }
    /// 承認を再確認して取り込みを確定し、その後の片付け失敗は警告する。
    fn merge(&mut self, id: &str, accept: &str) -> Result<()> {
        ensure!(
            self.group_of(id).is_none(),
            "use hub integrate for grouped clauses"
        );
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
    /// 版履歴、作業開始版、検証候補、退避内容から参照されないデータを回収する。
    fn gc(&self) -> Result<()> {
        let mut trees = BTreeSet::from([self.state.base.clone()]);
        for group in self.state.groups.values() {
            trees.insert(group.anchor.clone());
            trees.extend(group.steps.iter().map(|(_, key)| key.clone()));
        }
        for entry in &self.state.history {
            // 以前のバージョンで回収済みの版は参照できない。
            if self
                .trees
                .0
                .join(format!("{}.json", entry.tree))
                .try_exists()?
            {
                trees.insert(entry.tree.clone());
            }
        }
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
        self.checkout(tmp.path(), &self.base)?;
        if exists {
            fs::remove_dir(&path)?;
        }
        if let Err(e) = fs::rename(tmp.path(), &path) {
            if exists {
                let _ = fs::create_dir(&path);
            }
            return Err(e.into());
        }
        self.print_path(&clean_path(dest));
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
                self.print_path(&clean_path(source));
            }
            Show => {
                if self.json {
                    return output(json!({
                        "revision": self.state.revision,
                        "base": self.state.base,
                        "files": self.base.keys().collect::<Vec<_>>(),
                        "clause": self.state.history.last().and_then(|e|e.clause.as_ref())
                    }));
                }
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
                let mut rows = vec![];
                for entry in &self.state.history {
                    let title = match &entry.clause {
                        None => self.merged_group(entry.revision).map_or_else(
                            || "init".into(),
                            |(key, review_group)| format!("group {key} {}", review_group.title),
                        ),
                        Some(id) => self.doc(id)?.title,
                    };
                    if self.json {
                        rows.push(json!({"revision":entry.revision,"tree":entry.tree,"title":title,"clause":entry.clause,"group":self.merged_group(entry.revision).map(|(id,_)|id)}));
                        continue;
                    }
                    println!(
                        "{} {} {} {title}",
                        entry.revision,
                        entry.tree,
                        entry.clause.as_deref().unwrap_or("-")
                    );
                }
                if self.json {
                    return output(rows);
                }
            }
            Functions { file } => {
                let src = self
                    .objects
                    .text(self.base.get(&file).context("unknown file")?)?;
                let kind = function_kind(&file);
                let functions = scope::bodies(&file, &src)?;

                if self.json {
                    return output(
                        functions
                            .keys()
                            .map(|name| format!("{}:{file}#{name}", kind.prefix()))
                            .collect::<Vec<_>>(),
                    );
                }
                for name in functions.keys() {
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
                self.print_path(&path);
            }
            Create { clause_id: id } => {
                self.activate(&id)?;
                self.print_path(&self.work(&id));
            }
            List => {
                if self.json {
                    return self.list(Some("active"), false);
                }
                for (id, c) in &self.state.clauses {
                    if let Active { start, .. } = &c.status {
                        println!(
                            "{id} {} {} pending={} {}",
                            self.work(id).display(),
                            labels(c),
                            start != self.working_key(id),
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
                if self.json {
                    return output(self.clause_json(&id)?);
                }
                println!(
                    "{id} {} start={start} pending={} verified={} {} {}",
                    self.work(&id).display(),
                    start != self.working_key(&id),
                    verified.as_deref().unwrap_or("none"),
                    labels(c),
                    self.doc(&id)?.title
                );
            }
            Context { clause_id } => {
                let id = resolve(clause_id)?;
                self.select_group(&id)?;
                self.start(&id)?;
                let c = self.clause(&id)?;
                if !self.json {
                    self.conditions(c, &self.doc(&id)?)?;
                }
                let mut entries = vec![];
                for s in &c.scopes {
                    if !self.json {
                        println!("{s}");
                    }
                    if let Some(b) = self.base.get(&s.file) {
                        let src = self.objects.text(b)?;
                        let span = match &s.symbol {
                            Some(f) => s.elements(&src)?.remove(f).context("unknown function")?,
                            None => 0..src.len(),
                        };
                        if self.json {
                            entries.push(json!({"scope":s,"text":&src[span]}))
                        } else {
                            println!("{}", &src[span]);
                        }
                    } else if self.json {
                        entries.push(json!({"scope":s,"text":null}))
                    }
                }
                if self.json {
                    let mut row = self.clause_json(&id)?;
                    row["context"] = json!(entries);
                    return output(row);
                }
            }
            Diff { clause_id } => {
                let id = resolve(clause_id)?;
                self.select_group(&id)?;
                self.diff(&self.candidate(&id)?)?
            }
            Verify { clause_id } => {
                let result = verify(self, &resolve(clause_id)?)?;
                if !result.is_null() {
                    output(result)?
                }
            }
            Integrate { clause_id, accept } => self.integrate(&clause_id, &accept)?,
            Merge { clause_id, accept } => {
                let id = resolve(clause_id)?;
                self.merge(&id, &accept)?;
                if self.json {
                    return output(
                        json!({"ok":true,"id":id,"revision":self.state.revision,"base":self.state.base}),
                    );
                }
            }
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
/// 個別の一時コピーで終了状態、期待する出力、管理ファイルを確認する。
fn run_checks(
    home: &Path,
    tree: &Tree,
    checks: &BTreeMap<String, Check>,
    ignore: &Ignore,
    json: bool,
    results: &mut Vec<Value>,
) -> Result<()> {
    let mut failed = false;
    for check in checks.values() {
        let dir = tempfile::tempdir()?;
        Objects(home.join("objects")).checkout(tree, dir.path())?;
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
            && check
                .expect
                .as_ref()
                .is_none_or(|exp| !exp.is_empty() && stdout.contains(exp))
            && Objects(home.join("objects")).scan(dir.path(), false, ignore, tree)? == *tree;
        let label = if passed { "PASS" } else { "FAIL" };
        if json {
            let mut row = json!(check);
            row["passed"] = json!(passed);
            row["ok"] = json!(passed);
            row["code"] = json!(result.status.code());
            row["stdout"] = json!(stdout);
            row["stderr"] = json!(String::from_utf8_lossy(&result.stderr));
            results.push(row);
        } else {
            println!("{label} {} ({})", check.id, check.command[0]);
        }
        if !passed {
            if !json {
                eprintln!("{stdout}{}", String::from_utf8_lossy(&result.stderr));
            }
            failed = true;
        }
    }
    ensure!(
        !failed,
        "check failed, expected output missing, or files changed during verification"
    );

    Ok(())
}
/// 適用される検査に合格した候補の承認チケットを保存する。
fn verify(mut core: Core, clause_id: &str) -> Result<Value> {
    core.select_group(clause_id)?;
    let tree = core.candidate(clause_id)?;
    ensure!(tree != core.base, "no changes");
    let hub = core.clause(clause_id)?;
    let mut checks = core.state.checks.clone();
    core.ready(clause_id, &hub.depends)?;
    for id in &hub.criteria_checks {
        ensure!(checks.contains_key(id), "unknown check: {id}")
    }
    checks.retain(|_, check| check.matches(hub));
    let key = core.trees.put(&tree)?;
    let ticket = core.ticket(clause_id, &key)?;
    let Active {
        session_id,
        verified,
        verifying,
        ..
    } = &mut core.state.clauses.get_mut(clause_id).unwrap().status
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
    let json = core.json;
    drop(core);
    let mut results = vec![];
    let result = run_checks(&home, &tree, &checks, &ignore, json, &mut results);
    let (lock, mut state) = Core::locked_state(&home)?;
    let Some(ClauseState {
        status: Active {
            session_id,
            verifying,
            ..
        },
        ..
    }) = state.clauses.get_mut(clause_id)
    else {
        anyhow::bail!("changed during verification")
    };
    ensure!(
        *session_id == session && verifying.as_ref() == Some(&key),
        "changed during verification"
    );
    *verifying = None;
    files::atomic(&home.join("state.json"), &serde_json::to_vec(&state)?)?;
    if let Err(error) = result {
        if json {
            let failure = json!({"ok":false,"error":error.to_string(),"checks":results});
            return Err(error.context(failure));
        }
        return Err(error);
    }
    let mut core = Core::load(home, lock, state)?;
    core.select_group(clause_id)?;
    let current = core.candidate(clause_id)?;
    ensure!(
        core.ticket(clause_id, &files::digest(&serde_json::to_vec(&current)?))? == ticket,
        "changed during verification"
    );
    if let Active { verified, .. } = &mut core.state.clauses.get_mut(clause_id).unwrap().status {
        *verified = Some(ticket.clone());
    }
    core.save()?;
    if json {
        return Ok(
            json!({"ok":true,"ticket":ticket,"checks":results,"changes":core.changes(&tree)}),
        );
    }
    core.diff(&tree)?;
    println!("--accept {ticket}");
    Ok(Value::Null)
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

/// Windows のローカルパスから拡張接頭辞を外す。
fn clean_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    if let Some(rest) = path.to_str().and_then(|p| p.strip_prefix(r"\\?\")) {
        if rest.as_bytes().get(1) == Some(&b':') {
            return PathBuf::from(rest);
        }
    }
    path.to_owned()
}

/// プロジェクトの照合用にパスを正規化する。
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

/// プロジェクト登録簿の保存先を選ぶ。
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

/// 登録済みプロジェクトと保存先の対応を読む。
fn projects(dir: &Path) -> Result<BTreeMap<String, PathBuf>> {
    let path = dir.join("projects.json");
    if !path.try_exists()? {
        return Ok(BTreeMap::new());
    }
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

/// 管理領域を作成しプロジェクトを登録する。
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

/// 明示指定や現在地から管理領域と作業単位を特定する。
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

/// 明示指定を優先して作業識別子を決める。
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
        for name in DIRS.into_iter().chain(["findings"]) {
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
    let cli = Cli::parse();
    let json = cli.json;
    let result = execute(cli);
    if json && let Err(error) = &result {
        if let Some(failure) = error.downcast_ref::<Value>() {
            output(failure)?;
            anyhow::bail!("{}", failure["error"].as_str().unwrap_or("check failed"));
        }
        output(json!({"ok":false,"error":error.to_string()}))?;
    }
    result
}

/// 解析済みの操作を実行し、変更だけの操作には成功応答を付ける。
fn execute(Cli { home, action, json }: Cli) -> Result<()> {
    if let Action::Web(args) = action {
        let initial = resolve_home(home, &std::env::current_dir()?)
            .ok()
            .map(|v| v.0);
        return web::handle_cmd(args, initial, json);
    }
    let acknowledge = json
        && matches!(
            &action,
            Action::Gc
                | Action::Unhide { .. }
                | Action::Hide(HideArgs {
                    cmd: None
                        | Some(HideCmd::Keys(_) | HideCmd::Set { .. } | HideCmd::Delete { .. }),
                    ..
                })
                | Action::Check(CheckCmd::Update { .. } | CheckCmd::Delete { .. })
                | Action::Finding(FindingCmd::Update { .. } | FindingCmd::Delete { .. })
                | Action::Clause(
                    ClauseCmd::Update { .. }
                        | ClauseCmd::Delete { .. }
                        | ClauseCmd::Comment(CommentCmd::Update { .. } | CommentCmd::Delete { .. })
                )
                | Action::Draft(
                    DraftCmd::Update { .. }
                        | DraftCmd::Delete { .. }
                        | DraftCmd::Apply { dry_run: false, .. }
                )
                | Action::Hub(HubCmd::Delete { .. })
        );
    if let Action::Init { source } = action {
        init(home, source.unwrap_or_else(|| PathBuf::from(".")))?;
        if json {
            return output(json!({"ok":true}));
        }
        return Ok(());
    }
    if let Action::Env { shell } = action {
        if json {
            return output(json!({"script":if shell=="pwsh"{PWSH_ENV}else{SHELL_ENV}}));
        }
        println!("{}", if shell == "pwsh" { PWSH_ENV } else { SHELL_ENV });
        return Ok(());
    }
    let (mut home, inferred) = resolve_home(home, &std::env::current_dir()?)?;
    // Windows では削除対象の中にプロセスの作業ディレクトリを残せない。
    if cfg!(windows)
        && inferred.is_some()
        && matches!(
            action,
            Action::Hub(HubCmd::Merge { .. } | HubCmd::Integrate { .. } | HubCmd::Delete { .. })
        )
    {
        home = clean_path(&home.canonicalize()?);
        std::env::set_current_dir(&home)?;
    }
    let (lock, state) = Core::locked_state(&home)?;
    let mut core = Core::load(home, lock, state)?;
    core.json = json;
    match action {
        Action::Scope(cmd) => core.scope_cmd(cmd),
        Action::Group(cmd) => core.group_cmd(cmd),
        Action::Finding(cmd) => core.findings_cmd(cmd, inferred),
        Action::Init { .. } | Action::Env { .. } => unreachable!(),
        Action::Status => {
            if json {
                return core.list(None, true);
            }
            println!(
                "Base revision {} ({})",
                core.state.revision,
                &core.state.base[..12]
            );
            core.list(None, true)
        }
        Action::Gc => core.gc(),
        Action::Base(cmd) => core.base_cmd(cmd),
        Action::Hide(args) => core.hide(args.cmd.unwrap_or(HideCmd::Keys(vec![])), true),
        Action::Unhide { all, keys } => {
            core.hide(HideCmd::Keys(if all { vec![] } else { keys }), false)
        }
        Action::Web(_) => unreachable!(),
        Action::Check(cmd) => core.checks_cmd(cmd),
        Action::Clause(cmd) => core.clauses_cmd(cmd),
        Action::Hub(cmd) => core.hubs_cmd(cmd, inferred),
        Action::Draft(cmd) => core.drafts_cmd(cmd, inferred),
    }?;
    if acknowledge {
        output(json!({"ok":true}))?;
    }
    Ok(())
}
#[path = "web.rs"]
pub mod web;
