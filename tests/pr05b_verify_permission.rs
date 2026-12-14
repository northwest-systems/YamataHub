use std::path::Path;
use tempfile::tempdir;
use yamatahub::{
    protocol::{RequestError, StdioRequest, authorize_check},
    spec::{CheckPolicy, Clause, SpecSnapshot, SpecStore},
    store::{UnitRecord, UnitStatus},
};

fn fixture(root: &Path) -> (SpecSnapshot, UnitRecord) {
    SpecStore::init(root, "Test").unwrap();
    let mut spec = SpecStore::load(root).unwrap();
    let clause: Clause = toml::from_str(r#"
id = "clause-context"
intent_id = "intent-test"
area = "test"
source_anchor = "request"
origin = "assumption"
resolution = "unresolved"
statement = "Permit selected context"
expected = { changes = [], preserve = [], examples = [] }
authorization = { read = ["source/**", "test/**"], write = [], export = ["source/public/**", "outside/**"], dependency_changes = false, allowed_public_symbols = [] }
verification = { required_checks = ["check-unit", "check-missing"], manual_checks = [], confirm_modes = [] }
"#).unwrap();
    spec.clauses.insert(clause.id.clone(), clause);
    for check_id in ["check-unit", "check-unassigned"] {
        spec.checks.insert(check_id.into(), CheckPolicy {
            check_id: check_id.into(),
            command: vec!["cargo".into(), "test".into()],
            protected_inputs: vec![],
            min_executed_tests: 1,
            timeout_secs: 10,
        });
    }
    let unit = UnitRecord {
        unit_id: "unit-context".into(),
        assigned_clauses: vec!["clause-context".into()],
        depends_on: vec![],
        base_commit: "base".into(),
        resume_commit: None,
        status: UnitStatus::Running,
        active_attempt_id: None,
        active_lease_nonce: None,
        accepted_artifact_digest: None,
    };
    (spec, unit)
}

#[test]
fn verification_request_rejects_commands_and_unknown_fields() {
    let request = serde_json::from_str::<StdioRequest>(r#"{"type":"NeedVerification","check_id":"check-unit","candidate_patch":""}"#).unwrap();
    assert!(matches!(request, StdioRequest::NeedVerification { check_id, .. } if check_id == "check-unit"));
    for invalid in [
        r#"{"type":"NeedVerification","check_id":"check-unit","candidate_patch":"","command":"sh"}"#,
        r#"{"type":"NeedVerification","command":"sh"}"#,
        r#"{"type":"NeedVerification","check_id":"check-unit","candidate_patch":"","extra":true}"#,
    ] {
        assert!(serde_json::from_str::<StdioRequest>(invalid).is_err());
    }
}

#[test]
fn verification_requires_a_registered_and_assigned_check() {
    let directory = tempdir().unwrap();
    let (spec, unit) = fixture(directory.path());
    assert_eq!(authorize_check(&spec, &unit, "check-unit").unwrap().command, ["cargo", "test"]);
    for id in ["check-unassigned", "check-missing", "sh -c test"] {
        assert!(matches!(authorize_check(&spec, &unit, id), Err(RequestError::CheckDenied)));
    }
}
