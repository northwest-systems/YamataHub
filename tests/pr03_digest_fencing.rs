use std::{fs, path::Path};
use tempfile::tempdir;
use yamatahub::{
    fencing::{
        BarrierStage, ClauseApproval, EvidenceBinding, FencingError, compute_artifact_digest,
        compute_input_digest, validate_barrier,
    },
    spec::{IntentDoc, SpecStore},
    store::{AttemptRecord, RuntimeState, UnitRecord, UnitStatus},
};

const CLAUSE: &str = r#"id = "clause-assigned"
intent_id = "intent-spec"
area = "spec"
source_anchor = "request"
origin = "explicit"
resolution = "confirmed"
statement = "Preserve the request"
expected = { changes = [], preserve = [], examples = [] }
authorization = { read = [], write = [], export = [], dependency_changes = false, allowed_public_symbols = [] }
verification = { required_checks = ["check-test"], manual_checks = [], confirm_modes = ["review"] }
"#;
const CHECK: &str = r#"check_id = "check-test"
command = ["cargo", "test"]
protected_inputs = []
min_executed_tests = 1
timeout_secs = 60
"#;

fn fixture(root: &Path) -> (RuntimeState, UnitRecord, AttemptRecord) {
    let project = SpecStore::init(root, "Fencing").unwrap();
    let intent = IntentDoc {
        id: "intent-spec".into(),
        rev: 1,
        actor: "author".into(),
        created_at: "2026-12-13T00:00:00Z".into(),
        raw_text: "Preserve the request".into(),
    };
    fs::write(
        root.join(".yamata/intents/intent-spec.md"),
        intent.to_markdown().unwrap(),
    )
    .unwrap();
    fs::write(root.join(".yamata/clauses/clause-assigned.toml"), CLAUSE).unwrap();
    fs::write(root.join(".yamata/checks/check-test.toml"), CHECK).unwrap();
    let unit = UnitRecord {
        unit_id: "unit-current".into(),
        assigned_clauses: vec!["clause-assigned".into()],
        depends_on: vec!["unit-upstream".into()],
        base_commit: "base-original".into(),
        resume_commit: None,
        status: UnitStatus::Running,
        active_attempt_id: Some("attempt-current".into()),
        active_lease_nonce: Some("lease-current".into()),
        accepted_artifact_digest: None,
    };
    let dependency = UnitRecord {
        unit_id: "unit-upstream".into(),
        status: UnitStatus::Accepted,
        accepted_artifact_digest: Some("artifact-original".into()),
        ..unit.clone()
    };
    let state = RuntimeState {
        project_id: project.project_id,
        seq: 0,
        units: [(dependency.unit_id.clone(), dependency)].into(),
        attempts: Default::default(),
        cleanup_pending: vec![],
    };
    let attempt = AttemptRecord {
        attempt_id: "attempt-current".into(),
        unit_id: unit.unit_id.clone(),
        executor: "worker".into(),
        worktree_path: root.to_str().unwrap().into(),
        lease_nonce: "lease-current".into(),
        input_digest: compute_input_digest(&SpecStore::load(root).unwrap(), &state, &unit).unwrap(),
        artifact_digest: None,
        quarantined: false,
    };
    (state, unit, attempt)
}

#[test]
fn input_digest_changes_on_clause_edit_base_advance_or_dep_change() {
    let repo = tempdir().unwrap();
    let root = repo.path();
    let (mut state, mut unit, attempt) = fixture(root);
    let digest = |state: &RuntimeState, unit: &UnitRecord| {
        compute_input_digest(&SpecStore::load(root).unwrap(), state, unit).unwrap()
    };
    let unrelated = CLAUSE.replace("clause-assigned", "clause-unrelated");
    let path = root.join(".yamata/clauses/clause-unrelated.toml");
    fs::write(&path, &unrelated).unwrap();
    assert_eq!(digest(&state, &unit), attempt.input_digest);
    fs::write(&path, format!("{unrelated}# edited\n")).unwrap();
    assert_eq!(digest(&state, &unit), attempt.input_digest);
    for (path, original) in [
        (".yamata/clauses/clause-assigned.toml", CLAUSE),
        (".yamata/checks/check-test.toml", CHECK),
    ] {
        fs::write(root.join(path), format!("{original}# edited\n")).unwrap();
        assert_ne!(digest(&state, &unit), attempt.input_digest);
        fs::write(root.join(path), original).unwrap();
    }
    let original_base = std::mem::replace(&mut unit.base_commit, "base-advanced".into());
    assert_ne!(digest(&state, &unit), attempt.input_digest);
    unit.base_commit = original_base;
    state
        .units
        .get_mut("unit-upstream")
        .unwrap()
        .accepted_artifact_digest = Some("artifact-updated".into());
    assert_ne!(digest(&state, &unit), attempt.input_digest);
}

#[test]
fn post_gate_manual_file_edit_invalidates_evidence_and_approval() {
    let repo = tempdir().unwrap();
    let root = repo.path();
    let (_, unit, attempt) = fixture(root);
    let spec = SpecStore::load(root).unwrap();
    fs::create_dir(root.join("src")).unwrap();
    let source = root.join("src/lib.rs");
    fs::write(&source, b"// a").unwrap();
    fs::write(root.join("UNIT.md"), b"original handover").unwrap();
    let artifact = compute_artifact_digest(root).unwrap();
    let evidence = EvidenceBinding {
        evidence_id: "evidence-gate".into(),
        unit_id: unit.unit_id.clone(),
        attempt_id: attempt.attempt_id.clone(),
        input_digest: attempt.input_digest.clone(),
        artifact_digest: artifact.clone(),
        all_checks_passed: true,
    };
    let approvals = [ClauseApproval {
        clause_id: "clause-assigned".into(),
        input_digest: attempt.input_digest.clone(),
        artifact_digest: artifact.clone(),
        approved_by: "reviewer".into(),
    }];
    let pre_integrate = |live: &str, evidence: &EvidenceBinding| {
        validate_barrier(
            BarrierStage::PreIntegrate,
            &spec,
            &unit,
            &attempt,
            &attempt.input_digest,
            live,
            Some(evidence),
            &approvals,
        )
    };
    fs::write(root.join("UNIT.md"), b"updated handover").unwrap();
    let refreshed = compute_artifact_digest(root).unwrap();
    assert_eq!(refreshed, artifact);
    pre_integrate(&refreshed, &evidence).unwrap();

    fs::write(source, b"// b").unwrap();
    let edited = compute_artifact_digest(root).unwrap();
    assert!(matches!(
        pre_integrate(&edited, &evidence),
        Err(FencingError::StaleArtifact)
    ));
    let new_evidence = EvidenceBinding {
        artifact_digest: edited.clone(),
        ..evidence
    };
    assert!(matches!(
        pre_integrate(&edited, &new_evidence),
        Err(FencingError::StaleArtifact)
    ));
}

#[test]
fn late_or_revoked_lease_submission_rejected() {
    let repo = tempdir().unwrap();
    let (_, mut unit, attempt) = fixture(repo.path());
    let spec = SpecStore::load(repo.path()).unwrap();
    for lease in [Some("lease-renewed".into()), None] {
        unit.active_lease_nonce = lease;
        assert!(matches!(
            validate_barrier(
                BarrierStage::SubmissionReceive,
                &spec,
                &unit,
                &attempt,
                &attempt.input_digest,
                "",
                None,
                &[]
            ),
            Err(FencingError::StaleLease)
        ));
    }
}
