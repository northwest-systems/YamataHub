use std::{fs, process::Command};
use yamatahub::store::{ExternalStore, StoreError, UnitRecord, UnitStatus};

fn unit() -> UnitRecord {
    UnitRecord {
        unit_id: "unit".into(),
        assigned_clauses: vec![],
        depends_on: vec![],
        base_commit: "base".into(),
        status: UnitStatus::Running,
        active_attempt_id: Some("attempt".into()),
        active_lease_nonce: Some("lease".into()),
        accepted_artifact_digest: None,
    }
}

#[test]
fn atomic_snapshot_mutation_and_crash_recovery_from_orphan_tmp() {
    let dir = tempfile::tempdir().unwrap();
    let store = ExternalStore::open_or_init(dir.path(), "project").unwrap();
    store
        .mutate_state(|state| state.cleanup_pending.push("first".into()))
        .unwrap();
    let committed = store
        .mutate_state(|state| state.cleanup_pending.push("second".into()))
        .unwrap();
    let state_dir = dir.path().join("project/state");
    fs::write(state_dir.join("snapshots/00000099.json"), "orphan").unwrap();
    fs::write(state_dir.join("current.json.tmp.abc"), "partial").unwrap();
    let reopened = ExternalStore::open_or_init(dir.path(), "project").unwrap();
    let recovered = reopened.load_state().unwrap();
    assert_eq!(recovered.seq, committed.seq);
    assert_eq!(recovered.cleanup_pending, ["first", "second"]);
    assert!(!state_dir.join("current.json.tmp.abc").exists());
}

#[test]
fn optimistic_seq_conflict_prevents_lost_update() {
    let dir = tempfile::tempdir().unwrap();
    let store = ExternalStore::open_or_init(dir.path(), "project").unwrap();
    let initial = store.load_state().unwrap();
    let updated = store
        .commit_mutation(initial.seq, |state| {
            state.cleanup_pending.push("new".into())
        })
        .unwrap();
    assert!(matches!(
        store.commit_mutation(initial.seq, |state| state.cleanup_pending.clear()),
        Err(StoreError::ConcurrencyConflict)
    ));
    let current = store.load_state().unwrap();
    assert_eq!(current.seq, updated.seq);
    assert_eq!(current.cleanup_pending, ["new"]);
}

fn git(repo: &std::path::Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn git_branch_switch_in_repo_does_not_rollback_external_lease() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir_all(repo.join(".yamata")).unwrap();
    git(&repo, &["init", "-b", "main"]);
    fs::write(
        repo.join(".yamata/project.toml"),
        "project_id = 'project'\n",
    )
    .unwrap();
    git(&repo, &["add", ".yamata"]);
    git(
        &repo,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-m",
            "initial",
        ],
    );
    let store = ExternalStore::open_or_init(&dir.path().join("external"), "project").unwrap();
    let before = store
        .mutate_state(|state| {
            state.units.insert("unit".into(), unit());
        })
        .unwrap();
    git(&repo, &["checkout", "-b", "other"]);
    let after = store.load_state().unwrap();
    assert_eq!(after.seq, before.seq);
    assert_eq!(
        after.units["unit"].active_lease_nonce.as_deref(),
        Some("lease")
    );
}

#[test]
fn missing_or_corrupt_pointer_never_reinitializes_existing_store() {
    let dir = tempfile::tempdir().unwrap();
    let store = ExternalStore::open_or_init(dir.path(), "project").unwrap();
    store
        .mutate_state(|s| {
            s.units.insert("unit".into(), unit());
        })
        .unwrap();
    let state = dir.path().join("project/state");
    let pointer = state.join("current.json");
    let backup = fs::read(&pointer).unwrap();
    let snapshots = state.join("snapshots");
    let committed = snapshots.join("00000001.json");
    let bytes = fs::read(&committed).unwrap();
    let temp = state.join("current.json.tmp.pending");
    fs::write(&temp, "partial").unwrap();

    fs::remove_file(&pointer).unwrap();
    assert!(matches!(
        ExternalStore::open_or_init(dir.path(), "project"),
        Err(StoreError::Invalid(_))
    ));
    assert!(!pointer.exists());
    fs::write(&pointer, "{").unwrap();
    assert!(matches!(
        ExternalStore::open_or_init(dir.path(), "project"),
        Err(StoreError::Json(_))
    ));
    assert_eq!(fs::read(&pointer).unwrap(), b"{");
    assert_eq!(fs::read(&temp).unwrap(), b"partial");
    assert_eq!(fs::read_dir(snapshots).unwrap().count(), 2);
    assert_eq!(fs::read(committed).unwrap(), bytes);

    fs::write(pointer, backup).unwrap();
    let recovered = ExternalStore::open_or_init(dir.path(), "project")
        .unwrap()
        .load_state()
        .unwrap();
    assert_eq!(
        recovered.units["unit"].active_lease_nonce.as_deref(),
        Some("lease")
    );
}

#[test]
fn reserved_project_ids_are_rejected_before_creating_directories() {
    let dir = tempfile::tempdir().unwrap();
    for id in ["CON", "aux.txt", "Com1", "LPT9.json"] {
        assert!(matches!(
            ExternalStore::open_or_init(dir.path(), id),
            Err(StoreError::Invalid(_))
        ));
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}
