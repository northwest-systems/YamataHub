use super::*;
use std::{
    env,
    io::Read,
    process::{Child, Command, Stdio},
    time::Instant,
};

pub(super) struct SnapshotWriter<'a>(pub &'a File);

impl Write for SnapshotWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = self.0.write(bytes)?;
        if n > 0 {
            checkpoint("writing");
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

// The parent controls when the child may proceed by keeping its stdin open.
pub(super) fn checkpoint(stage: &str) {
    if env::var("YAMATA_TEST_STAGE").as_deref() == Ok(stage) {
        let root = PathBuf::from(env::var_os("YAMATA_TEST_ROOT").unwrap());
        File::create(root.join("ready")).unwrap();
        io::stdin().read_exact(&mut [0]).unwrap();
    }
}

#[test]
#[ignore = "spawned by the process tests"]
fn child_writer() {
    let root = PathBuf::from(env::var_os("YAMATA_TEST_ROOT").unwrap());
    let store = ExternalStore::open_or_init(&root, "project").unwrap();
    store
        .commit_mutation(1, |state| {
            checkpoint("locked");
            state.cleanup_pending.push("child".into());
        })
        .unwrap();
}

fn paused_writer(root: &Path, stage: &str) -> Child {
    let mut child = Command::new(env::current_exe().unwrap())
        .args(["--ignored", "--exact", "store::process_tests::child_writer"])
        .env("YAMATA_TEST_ROOT", root)
        .env("YAMATA_TEST_STAGE", stage)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while !root.join("ready").exists() {
        assert!(
            child.try_wait().unwrap().is_none(),
            "child exited before {stage}"
        );
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "waiting for {stage}"
        );
        thread::sleep(Duration::from_millis(10));
    }
    child
}

fn initialized(root: &Path) -> ExternalStore {
    let store = ExternalStore::open_or_init(root, "project").unwrap();
    store
        .mutate_state(|s| s.cleanup_pending.push("committed".into()))
        .unwrap();
    store
}

#[test]
fn another_process_times_out_then_rejects_stale_update() {
    let dir = tempfile::tempdir().unwrap();
    let store = initialized(dir.path());
    let mut child = paused_writer(dir.path(), "locked");
    let start = Instant::now();
    assert!(matches!(
        store.commit_mutation(1, |_| panic!()),
        Err(StoreError::LockTimeout)
    ));
    assert!(start.elapsed() >= Duration::from_millis(490));
    child.stdin.take().unwrap().write_all(&[1]).unwrap();
    assert!(child.wait().unwrap().success());
    assert!(matches!(
        store.commit_mutation(1, |_| panic!()),
        Err(StoreError::ConcurrencyConflict)
    ));
    let state = store
        .commit_mutation(2, |s| s.cleanup_pending.push("parent".into()))
        .unwrap();
    assert_eq!(state.cleanup_pending, ["committed", "child", "parent"]);
}

#[test]
fn killed_writer_releases_lock_and_preserves_commit() {
    for stage in ["writing", "before_rename"] {
        let dir = tempfile::tempdir().unwrap();
        initialized(dir.path());
        let mut child = paused_writer(dir.path(), stage);
        child.kill().unwrap();
        assert!(!child.wait().unwrap().success());
        let orphan = dir.path().join("project/state/snapshots/00000002.json");
        let bytes = fs::read(&orphan).unwrap();
        assert!(!bytes.is_empty());
        assert_eq!(
            serde_json::from_slice::<RuntimeState>(&bytes).is_ok(),
            stage == "before_rename"
        );
        let store = ExternalStore::open_or_init(dir.path(), "project").unwrap();
        let state = store.load_state().unwrap();
        assert_eq!(state.seq, 1);
        assert_eq!(state.cleanup_pending, ["committed"]);
        let next = store
            .commit_mutation(1, |s| s.cleanup_pending.push("retry".into()))
            .unwrap();
        assert_eq!(next.seq, 3);
        assert_eq!(
            store.load_state().unwrap().cleanup_pending,
            ["committed", "retry"]
        );
        assert_eq!(fs::read(orphan).unwrap(), bytes);
    }
}
