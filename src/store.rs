use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    thread,
    time::Duration,
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error(transparent)]
    Io(#[from] io::Error), // 状態保存ファイルの読み書きやロック操作の失敗
    #[error(transparent)]
    Json(#[from] serde_json::Error), // 状態保存JSONの変換・読み込み失敗
    #[error("state lock timed out")]
    LockTimeout, // 他プロセスがロックを離さず制限時間内に取得できなかったエラー
    #[error("state sequence changed")]
    ConcurrencyConflict, // 読み込んだ後に別処理が先に状態を更新したための保存競合
    #[error("invalid store data: {0}")]
    Invalid(String), // プロジェクトID不一致やファイル破損などの異常データ検出
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeState {
    pub project_id: String, // この実行状態が属するプロジェクトのID
    pub seq: u64, // 状態を保存するたびに1ずつ増える通し番号（同時更新の競合検知用）
    pub units: BTreeMap<String, UnitRecord>, // 各作業タスクごとの進行状況マップ（タスクID -> タスク状態）
    pub attempts: BTreeMap<String, AttemptRecord>, // 各作業試行（1回ごとの作業フォルダ）の履歴マップ（試行ID -> 試行記録）
    pub cleanup_pending: Vec<String>, // ファイル使用中などで後回しにした、不要な旧作業フォルダのパス一覧
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnitRecord {
    pub unit_id: String, // 作業タスクを見分けるID
    pub assigned_clauses: Vec<String>, // このタスクで実装を担当する仕様項目IDの一覧
    pub depends_on: Vec<String>, // このタスクを始める前に終わっている必要がある先行タスクID一覧
    pub base_commit: String, // このタスクを開始した時点の基準GitコミットID
    pub status: UnitStatus, // このタスクの現在状態（ready: 待機中 / running: 作業中 / review: 承認待ち 等）
    pub active_attempt_id: Option<String>, // 現在このタスクを担当している作業試行のID（待機中ならNone）
    pub active_lease_nonce: Option<String>, // 今の担当者だけを有効と認める使い捨て照合トークン（古いAIの横入り防止）
    pub accepted_artifact_digest: Option<String>, // 承認された成果物の内容ハッシュ値（後続タスクが前提一致を確認するため）
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnitStatus {
    Planned, // 計画済み: タスク登録だけ終わり、前提タスクの完了待ち
    Ready, // 待機中: 前提が揃い、次のAIや人間が作業を始められる状態
    Running, // 作業中: AIまたは巻き取った人間が作業フォルダで編集中
    Submitted, // 提出済み: 作業が提出され、自動検証の開始を待っている状態
    Verifying, // 自動検証中: 禁止ファイル変更検査や自動テストを実行中
    Review, // 承認待ち: 自動テストに合格し、人間のレビュー承認を待っている状態
    Accepted, // 承認済み: 人間が承認し、本線コードへの合流テストを待っている状態
    Integrating, // 合流テスト中: 本線の最新コードと仮マージして最終テスト中
    Integrated, // 完了: 本線への取り込みまですべて終わった最終状態
    Failed, // 失敗停止: テスト不合格やエラーにより停止した状態
    Stale, // やり直し必要: 作業中に仕様や前提コードが変わり、結果が古くなった状態
    Blocked, // 安全停止: 前のAIの停止を確認できない等の理由で保護停止中
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttemptRecord {
    pub attempt_id: String, // 1回の作業試行（1試行＝1専用作業フォルダ）のID
    pub unit_id: String, // この試行が属する作業タスクのID
    pub executor: String, // 作業を実行した主体名（AI名、人間が巻き取った場合は "human"）
    pub worktree_path: String, // この試行専用の外部Git作業フォルダ（worktree）のパス
    pub lease_nonce: String, // この試行に発行した使い捨て担当トークン（タスク側と一致する間だけ有効）
    pub input_digest: String, // 作業開始時の仕様と前提をまとめたハッシュ値（途中変更の検知用）
    pub artifact_digest: Option<String>, // 提出された作業結果ファイル群のハッシュ値（提出後の改変検知用）
    pub quarantined: bool, // 隔離済みか（true: 巻き取りや失効で無効化済み / false: 有効）
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LedgerEvent {
    pub event_type: String, // 履歴ログに記録する出来事の種類名
    pub timestamp: String, // 出来事が起きた日時（UTC）
    pub payload: serde_json::Value, // 出来事ごとの詳細データ（JSON形式）
}

#[derive(Serialize, Deserialize)]
struct StatePointer {
    seq: u64, // いま最新として有効なスナップショットの通し番号
    snapshot_file: String, // 最新状態が書かれているJSONファイル名
    updated_at: String, // 最新ポインタを更新した日時（UTC）
}

pub struct ExternalStore {
    root: PathBuf, // Gitリポジトリの外側に置いた状態保存用ルートフォルダ（ブランチ切替で消えない）
    project_id: String, // 保存対象のプロジェクトID
}

impl ExternalStore {
    pub fn open_or_init(state_root: &Path, project_id: &str) -> Result<Self, StoreError> {
        crate::spec::validate_id(project_id)
            .map_err(|_| StoreError::Invalid("invalid project ID".into()))?;
        let store = Self {
            root: state_root.join(project_id),
            project_id: project_id.into(),
        };
        fs::create_dir_all(store.root.join("locks"))?;
        let _guard = store.lock()?;
        let state_dir = store.root.join("state");
        let events = store.root.join("events");
        // Only a fresh store may create seq 0. Even an empty state directory
        // can be evidence of an interrupted initialization or data loss.
        if !state_dir.try_exists()? && !events.try_exists()? {
            fs::create_dir(&state_dir)?;
            fs::create_dir(state_dir.join("snapshots"))?;
            let state = RuntimeState {
                project_id: project_id.into(),
                seq: 0,
                units: BTreeMap::new(),
                attempts: BTreeMap::new(),
                cleanup_pending: Vec::new(),
            };
            store.write_snapshot(&state)?;
        } else {
            if !state_dir.join("current.json").try_exists()? {
                return Err(StoreError::Invalid(
                    "missing current.json; restore the committed pointer from backup".into(),
                ));
            }
            store.load_state()?;
            for entry in fs::read_dir(&state_dir)? {
                let entry = entry?;
                if entry.file_name().to_string_lossy().starts_with("current.json.tmp.")
                    && entry.file_type()?.is_file()
                {
                    fs::remove_file(entry.path())?;
                }
            }
        }
        fs::create_dir_all(events)?;
        Ok(store)
    }

    fn lock(&self) -> Result<FileLockGuard, StoreError> {
        FileLockGuard::acquire(&self.root.join("locks/state.lock"))
    }

    pub fn load_state(&self) -> Result<RuntimeState, StoreError> {
        let pointer: StatePointer =
            serde_json::from_reader(File::open(self.root.join("state/current.json"))?)?;
        let expected = format!("{:08}.json", pointer.seq);
        if pointer.snapshot_file != expected {
            return Err(StoreError::Invalid("invalid snapshot pointer".into()));
        }
        let state: RuntimeState = serde_json::from_reader(File::open(
            self.root.join("state/snapshots").join(expected),
        )?)?;
        if state.seq != pointer.seq || state.project_id != self.project_id {
            return Err(StoreError::Invalid(
                "snapshot does not match pointer".into(),
            ));
        }
        Ok(state)
    }

    pub fn mutate_state<F>(&self, mutate: F) -> Result<RuntimeState, StoreError>
    where
        F: FnOnce(&mut RuntimeState),
    {
        let _guard = self.lock()?;
        let mut state = self.load_state()?;
        let seq = state.seq;
        mutate(&mut state);
        state.seq = seq;
        self.finish_mutation(state)
    }

    pub fn commit_mutation<F>(
        &self,
        expected_seq: u64,
        mutate: F,
    ) -> Result<RuntimeState, StoreError>
    where
        F: FnOnce(&mut RuntimeState),
    {
        let _guard = self.lock()?;
        let mut state = self.load_state()?;
        if state.seq != expected_seq {
            return Err(StoreError::ConcurrencyConflict);
        }
        let seq = state.seq;
        mutate(&mut state);
        state.seq = seq;
        self.finish_mutation(state)
    }

    fn finish_mutation(&self, mut state: RuntimeState) -> Result<RuntimeState, StoreError> {
        if state.project_id != self.project_id {
            return Err(StoreError::Invalid("project ID changed".into()));
        }
        loop {
            state.seq = state
                .seq
                .checked_add(1)
                .ok_or_else(|| StoreError::Invalid("sequence exhausted".into()))?;
            if !self
                .root
                .join("state/snapshots")
                .join(format!("{:08}.json", state.seq))
                .exists()
            {
                break;
            }
        }
        self.write_snapshot(&state)?;
        Ok(state)
    }

    fn write_snapshot(&self, state: &RuntimeState) -> Result<(), StoreError> {
        let filename = format!("{:08}.json", state.seq);
        let snapshot = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.root.join("state/snapshots").join(&filename))?;
        #[cfg(test)]
        let mut writer = process_tests::SnapshotWriter(&snapshot);
        #[cfg(not(test))]
        let mut writer = &snapshot;
        serde_json::to_writer(&mut writer, state)?;
        snapshot.sync_all()?;
        let pointer = StatePointer {
            seq: state.seq,
            snapshot_file: filename,
            updated_at: Utc::now().to_rfc3339(),
        };
        let temp = self
            .root
            .join("state")
            .join(format!("current.json.tmp.{}", uuid::Uuid::new_v4()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        serde_json::to_writer(&mut file, &pointer)?;
        file.sync_all()?;
        drop(file);
        #[cfg(test)]
        process_tests::checkpoint("before_rename");
        fs::rename(temp, self.root.join("state/current.json"))?;
        Ok(())
    }

    pub fn append_event(&self, event: &LedgerEvent) -> Result<(), StoreError> {
        let _guard = self.lock()?;
        let mut line = serde_json::to_vec(event)?;
        line.push(b'\n');
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.root.join("events/ledger.jsonl"))?;
        file.write_all(&line)?;
        file.sync_all()?;
        Ok(())
    }
}

pub struct FileLockGuard {
    file: File, // 同時書き込みを防ぐOSロックを握っているファイル（変数が破棄されると自動解放）
}

impl FileLockGuard {
    fn acquire(path: &Path) -> Result<Self, StoreError> {
        for _ in 0..50 {
            #[cfg(windows)]
            let result = {
                use std::os::windows::fs::OpenOptionsExt;
                OpenOptions::new()
                    .write(true)
                    .create(true)
                    .share_mode(0)
                    .open(path)
            };
            #[cfg(unix)]
            let result = {
                use std::os::fd::AsRawFd;
                let file = OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .open(path)?;
                if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                    Ok(file)
                } else {
                    Err(io::Error::last_os_error())
                }
            };
            match result {
                Ok(file) => return Ok(Self { file }),
                Err(error) if lock_busy(&error) => thread::sleep(Duration::from_millis(10)),
                Err(error) => return Err(error.into()),
            }
        }
        Err(StoreError::LockTimeout)
    }
}

#[cfg(unix)]
fn lock_busy(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::WouldBlock
}
#[cfg(windows)]
fn lock_busy(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(32 | 33))
}

impl Drop for FileLockGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            unsafe {
                libc::flock(self.file.as_raw_fd(), libc::LOCK_UN);
            }
        }
        #[cfg(windows)]
        {
            let _ = &self.file;
        }
    }
}

#[cfg(test)]
mod process_tests;
