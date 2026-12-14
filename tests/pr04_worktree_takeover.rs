use std::{fs, path::Path, process::Command};
use tempfile::tempdir;
use yamatahub::{
    spec::{IntentDoc, SpecStore},
    store::{AttemptRecord, ExternalStore, UnitRecord, UnitStatus},
    worktree::{prepare_attempt_worktree, takeover_unit, write_unit_handover_md},
};

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}
fn fixture(root: &Path) -> (String, UnitRecord) {
    git(root, &["init"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "Test"]);
    let project = SpecStore::init(root, "Test").unwrap();
    let intent = IntentDoc {
        id: "intent-test".into(),
        rev: 1,
        actor: "human".into(),
        created_at: "now".into(),
        raw_text: "Test".into(),
    };
    fs::write(
        root.join(".yamata/intents/intent-test.md"),
        intent.to_markdown().unwrap(),
    )
    .unwrap();
    fs::write(root.join(".yamata/clauses/clause-test.toml"), r#"id = "clause-test"
intent_id = "intent-test"
area = "test"
source_anchor = "request"
origin = "assumption"
resolution = "unresolved"
statement = "Keep the useful work"
expected = { changes = [], preserve = [], examples = [{ case = "sample", input = "before", expected = "after" }] }
authorization = { read = [], write = ["source"], export = [], dependency_changes = false, allowed_public_symbols = [] }
verification = { required_checks = ["check-test"], manual_checks = [], confirm_modes = [] }
"#).unwrap();
    fs::write(root.join(".yamata/checks/check-test.toml"), "check_id = \"check-test\"\ncommand = [\"cargo\", \"test\", \"--offline\"]\nprotected_inputs = [\"Cargo.lock\"]\nmin_executed_tests = 1\ntimeout_secs = 60\n").unwrap();
    fs::create_dir(root.join("source")).unwrap();
    fs::write(root.join("source/file"), "base").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "base"]);
    let unit = UnitRecord {
        unit_id: "unit-test".into(),
        assigned_clauses: vec!["clause-test".into()],
        depends_on: vec![],
        base_commit: git(root, &["rev-parse", "HEAD"]),
        resume_commit: None,
        status: UnitStatus::Running,
        active_attempt_id: Some("attempt-one".into()),
        active_lease_nonce: Some("old-lease".into()),
        accepted_artifact_digest: None,
    };
    (project.project_id, unit)
}
fn attempt(unit: &UnitRecord, path: &Path) -> AttemptRecord {
    AttemptRecord {
        attempt_id: "attempt-one".into(),
        unit_id: unit.unit_id.clone(),
        executor: "worker".into(),
        worktree_path: path.to_string_lossy().into_owned(),
        lease_nonce: "old-lease".into(),
        input_digest: "digest".into(),
        artifact_digest: None,
        quarantined: false,
    }
}
#[test]
fn prepare_worktree_and_offline_unit_md_projection() {
    let repo = tempdir().unwrap();
    let state = tempdir().unwrap();
    let (project, unit) = fixture(repo.path());
    let path = prepare_attempt_worktree(
        repo.path(),
        state.path(),
        &project,
        &unit.unit_id,
        "attempt-one",
        &unit.base_commit,
    )
    .unwrap();
    let doc = write_unit_handover_md(
        &path,
        &SpecStore::load(repo.path()).unwrap(),
        &unit,
        &attempt(&unit, &path),
        None,
    )
    .unwrap();
    let text = fs::read_to_string(doc).unwrap();
    for expected in [
        "Keep the useful work",
        "[ASK/Assumption]",
        "sample",
        "cargo test --offline",
        "git merge",
        "Cargo.lock",
    ] {
        assert!(text.contains(expected), "{expected}");
    }
}
#[test]
fn unstoppable_or_locked_worker_takeover_isolates_old_worktree() {
    let repo = tempdir().unwrap();
    let state_dir = tempdir().unwrap();
    let (project, unit) = fixture(repo.path());
    let old = prepare_attempt_worktree(
        repo.path(),
        state_dir.path(),
        &project,
        &unit.unit_id,
        "attempt-one",
        &unit.base_commit,
    )
    .unwrap();
    fs::write(old.join("source/file"), "worker work").unwrap();
    fs::write(old.join("source/new"), "new work").unwrap();
    let _handle = fs::File::open(old.join("source/file")).unwrap();
    let store = ExternalStore::open_or_init(state_dir.path(), &project).unwrap();
    let old_attempt = attempt(&unit, &old);
    store
        .mutate_state(|state| {
            state.units.insert(unit.unit_id.clone(), unit.clone());
            state
                .attempts
                .insert(old_attempt.attempt_id.clone(), old_attempt);
        })
        .unwrap();
    let (human, doc) = takeover_unit(
        repo.path(),
        state_dir.path(),
        &SpecStore::load(repo.path()).unwrap(),
        &store,
        &unit.unit_id,
        false,
        None,
    )
    .unwrap();
    assert_ne!(old, human);
    assert!(
        human
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("unit-test-human-")
    );
    assert!(doc.exists());
    assert_eq!(
        fs::read_to_string(human.join("source/file")).unwrap(),
        "worker work"
    );
    assert_eq!(
        fs::read_to_string(human.join("source/new")).unwrap(),
        "new work"
    );
    let state = store.load_state().unwrap();
    assert!(state.attempts["attempt-one"].quarantined);
    assert_ne!(
        state.units["unit-test"].active_lease_nonce.as_deref(),
        Some("old-lease")
    );
    assert!(
        state
            .cleanup_pending
            .contains(&old.to_string_lossy().into_owned())
    );
    fs::write(old.join("source/file"), "zombie").unwrap();
    assert_eq!(
        fs::read_to_string(human.join("source/file")).unwrap(),
        "worker work"
    );

    let human_attempt_id = state.units["unit-test"].active_attempt_id.clone().unwrap();
    let spec = SpecStore::load(repo.path()).unwrap();
    assert!(
        takeover_unit(
            repo.path(),
            state_dir.path(),
            &spec,
            &store,
            &unit.unit_id,
            true,
            None
        )
        .is_err()
    );
    let release = || {
        Command::new(env!("CARGO_BIN_EXE_yamata"))
            .arg("--repo")
            .arg(repo.path())
            .arg("--state-dir")
            .arg(state_dir.path())
            .args(["--json", "release", "unit-test"])
            .output()
            .unwrap()
    };
    let rejected = release();
    assert!(!rejected.status.success());
    let error = String::from_utf8(rejected.stderr).unwrap();
    assert!(error.contains(human.to_str().unwrap()));
    assert!(error.contains("git commit"));
    assert_eq!(store.load_state().unwrap().seq, state.seq);

    git(&human, &["add", "source"]);
    assert!(!release().status.success());
    git(&human, &["commit", "-m", "human changes"]);
    let commit = git(&human, &["rev-parse", "HEAD"]);
    let released = release();
    assert!(
        released.status.success(),
        "{}",
        String::from_utf8_lossy(&released.stderr)
    );
    let receipt: serde_json::Value = serde_json::from_slice(&released.stdout).unwrap();
    assert_eq!(receipt["resume_commit"], commit);
    let state = store.load_state().unwrap();
    let released_unit = &state.units["unit-test"];
    assert_eq!(released_unit.status, UnitStatus::Ready);
    assert_eq!(released_unit.base_commit, unit.base_commit);
    assert_eq!(
        released_unit.resume_commit.as_deref(),
        Some(commit.as_str())
    );
    assert!(released_unit.active_attempt_id.is_none());
    assert!(released_unit.active_lease_nonce.is_none());
    assert!(state.attempts["attempt-one"].quarantined);
    assert!(state.attempts[&human_attempt_id].quarantined);
    assert!(
        !state
            .cleanup_pending
            .contains(&human.to_string_lossy().into_owned())
    );
    assert!(!release().status.success());

    let (resumed, _) = takeover_unit(
        repo.path(),
        state_dir.path(),
        &spec,
        &store,
        &unit.unit_id,
        false,
        None,
    )
    .unwrap();
    assert_ne!(resumed, human);
    assert_ne!(resumed, old);
    assert_eq!(git(&resumed, &["rev-parse", "HEAD"]), commit);
    assert_eq!(git(&human, &["rev-parse", "HEAD"]), commit);
    assert_eq!(
        fs::read_to_string(resumed.join("source/new")).unwrap(),
        "new work"
    );
    let state = store.load_state().unwrap();
    assert_ne!(
        state.units["unit-test"].active_lease_nonce,
        Some("old-lease".into())
    );
    assert_ne!(
        state.units["unit-test"].active_lease_nonce.as_ref(),
        Some(&state.attempts[&human_attempt_id].lease_nonce)
    );
}
