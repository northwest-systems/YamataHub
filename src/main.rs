use clap::{Parser, Subcommand};
use std::{error::Error, path::PathBuf};
mod review;
use yamatahub::{
    spec::SpecStore,
    store::ExternalStore,
    worktree::{release_unit, takeover_unit},
};

#[derive(Parser)]
#[command(name = "yamata")]
struct Cli {
    #[arg(long, global = true, default_value = ".")]
    repo: PathBuf, // 操作対象のGitリポジトリのフォルダパス（既定はカレントディレクトリ）
    #[arg(long, global = true)]
    state_dir: Option<PathBuf>, // リポジトリ外の状態保存フォルダ（省略時はOS標準のアプリデータ領域）
    #[arg(long, global = true)]
    json: bool, // 画面表示を機械処理しやすいJSON形式にするフラグ（true: JSON出力 / false: 通常表示）
    #[command(subcommand)]
    command: Commands, // 実行するサブコマンド（init / status / review / takeover / release）
}
#[derive(Subcommand)]
enum Commands {
    Init { // リポジトリに .yamata 仕様フォルダと外部状態ストアを新規作成する
        #[arg(long)]
        name: Option<String>, // 初期化するプロジェクト名（省略時はフォルダ名を使用）
    },
    Status, // プロジェクトと各タスクの現在状態・有効トークンを一覧表示する
    /// 人間のレビュー記録を保存・表示する
    Review { // 人間のローカルPRレビュー判定を保存・閲覧する
        #[command(subcommand)]
        command: ReviewCommands, // レビュー用の下位コマンド（record: 記録 / show: 履歴表示）
    },
    Takeover { // AIの作業を安全に止めて隔離し、人間が引き継ぐ作業フォルダとUNIT.mdを作る
        unit_id: String, // 対象とする作業タスクのID
        #[arg(long)]
        assume_unstopped: bool, // 前のAIが止まったか確認できない前提で旧フォルダを残したまま隔離するフラグ
    },
    /// 人間の作業コミットを保存してユニットを待機状態に戻す
    Release { // 人間の作業コミットを保存したうえで、タスクを次のAIが再開できる待機状態へ戻す
        unit_id: String, // 対象とする作業タスクのID
    },
}
#[derive(Subcommand)]
enum ReviewCommands {
    Record { file: PathBuf }, // ビューアから書き出したレビュー判定YAMLファイルを履歴へ追記保存する
    Show { pr: String }, // 指定PR（例: PR-01）の保存済みレビュー履歴を古い順に表示する
}
fn run() -> Result<(), Box<dyn Error>> {
    let cli = Cli::parse();
    let state_dir = cli.state_dir.unwrap_or(
        dirs::data_local_dir()
            .ok_or("local data directory unavailable")?
            .join("yamatahub"),
    );
    match cli.command {
        Commands::Review { command } => match command {
            ReviewCommands::Record { file } => {
                let path = review::record(&cli.repo, &state_dir, &file)?;
                println!("レビュー記録を保存しました: {}", path.display());
            }
            ReviewCommands::Show { pr } => {
                let records = review::show(&cli.repo, &state_dir, &pr)?;
                println!("{}", serde_json::to_string_pretty(&records)?);
            }
        },
        Commands::Init { name } => {
            let name = name.unwrap_or_else(|| {
                cli.repo
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            });
            let project = SpecStore::init(&cli.repo, &name)?;
            ExternalStore::open_or_init(&state_dir, &project.project_id)?;
            if cli.json {
                println!("{}", serde_json::to_string(&project)?);
            } else {
                println!("Initialized {} ({})", project.name, project.project_id);
            }
        }
        Commands::Status => {
            let spec = SpecStore::load(&cli.repo)?;
            let state =
                ExternalStore::open_or_init(&state_dir, &spec.project.project_id)?.load_state()?;
            if cli.json {
                println!(
                    "{}",
                    serde_json::json!({"project": spec.project, "units": state.units, "cleanup_pending": state.cleanup_pending})
                );
            } else {
                println!(
                    "Project: {} ({})",
                    spec.project.name, spec.project.project_id
                );
                println!("{:<24} {:<14} LEASE", "UNIT", "STATUS");
                for unit in state.units.values() {
                    println!(
                        "{:<24} {:<14} {}",
                        unit.unit_id,
                        format!("{:?}", unit.status),
                        unit.active_lease_nonce.as_deref().unwrap_or("-")
                    );
                }
                for path in state.cleanup_pending {
                    println!("Cleanup pending: {path}");
                }
            }
        }
        Commands::Takeover {
            unit_id,
            assume_unstopped,
        } => {
            let spec = SpecStore::load(&cli.repo)?;
            let store = ExternalStore::open_or_init(&state_dir, &spec.project.project_id)?;
            let (path, handover) = takeover_unit(
                &cli.repo,
                &state_dir,
                &spec,
                &store,
                &unit_id,
                !assume_unstopped,
                None,
            )?;
            if cli.json {
                println!(
                    "{}",
                    serde_json::json!({"worktree": path, "unit_md": handover})
                );
            } else {
                println!(
                    "Worktree: {}\nUNIT.md: {}",
                    path.display(),
                    handover.display()
                );
            }
        }
        Commands::Release { unit_id } => {
            let spec = SpecStore::load(&cli.repo)?;
            let store = ExternalStore::open_or_init(&state_dir, &spec.project.project_id)?;
            let resume_commit = release_unit(&store, &unit_id)?;
            if cli.json {
                println!(
                    "{}",
                    serde_json::json!({"unit_id": unit_id, "status": "Ready", "resume_commit": resume_commit})
                );
            } else {
                println!("{unit_id} を待機状態に戻しました。再開コミットは {resume_commit} です。");
            }
        }
    }
    Ok(())
}
fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
