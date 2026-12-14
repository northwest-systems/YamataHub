use std::{fs, path::Path};
use tempfile::tempdir;
use yamatahub::{
    protocol::{ContextFragment, RequestError, StdioRequest, authorize_context},
    spec::{Clause, SpecSnapshot, SpecStore},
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
verification = { required_checks = [], manual_checks = [], confirm_modes = [] }
"#).unwrap();
    let mut other: Clause = toml::from_str(&toml::to_string(&clause).unwrap()).unwrap();
    other.id = "clause-other".into();
    other.authorization.read = vec!["outside/**".into()];
    other.authorization.export.clear();
    spec.clauses.insert(clause.id.clone(), clause);
    spec.clauses.insert(other.id.clone(), other);
    let unit = UnitRecord {
        unit_id: "unit-context".into(),
        assigned_clauses: vec!["clause-context".into(), "clause-other".into()],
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

fn fragment(path: &str) -> ContextFragment {
    ContextFragment { path: path.into(), start_line: 1, end_line: 2 }
}

#[test]
fn context_request_rejects_unknown_fields() {
    let request = serde_json::from_str::<StdioRequest>(r#"{"type":"NeedContext","fragments":[{"path":"source/public/name","start_line":1,"end_line":2}]}"#).unwrap();
    assert!(matches!(request, StdioRequest::NeedContext { fragments } if fragments.len() == 1));
    for invalid in [
        r#"{"type":"NeedContext","fragments":[{"path":"x","start_line":1,"end_line":2,"root":"/"}]}"#,
    ] {
        assert!(serde_json::from_str::<StdioRequest>(invalid).is_err());
    }
}

#[test]
fn context_requires_read_and_export_from_one_assigned_clause() {
    let directory = tempdir().unwrap();
    let root = directory.path();
    let (spec, unit) = fixture(root);
    fs::create_dir_all(root.join("source/public")).unwrap();
    fs::write(root.join("source/public/name"), "hello\nworld\n").unwrap();
    authorize_context(&spec, &unit, root, &[fragment("source/public/name")]).unwrap();
    for path in ["source/internal", "outside/readme", "test/example", "elsewhere"] {
        assert!(matches!(
            authorize_context(&spec, &unit, root, &[fragment("source/public/name"), fragment(path)]),
            Err(RequestError::ContextDenied)
        ), "{path}");
    }
    for path in ["/source/public/name", "source//public/name", "source/public/../private", "source\\public\\name", "C:example", "source/public/name:stream", "source/public/NUL.txt", "source/public/name.", "source/.git/config"] {
        assert!(matches!(authorize_context(&spec, &unit, root, &[fragment(path)]), Err(RequestError::InvalidFragment)), "{path}");
    }
    let mut invalid_range = fragment("source/public/name");
    invalid_range.end_line = 0;
    assert!(matches!(authorize_context(&spec, &unit, root, &[invalid_range]), Err(RequestError::InvalidFragment)));
    assert!(matches!(authorize_context(&spec, &unit, root, &[fragment("source/public")]), Err(RequestError::ContextDenied)));
}

#[cfg(unix)]
#[test]
fn context_rejects_external_file_and_ancestor_links() {
    use std::os::unix::fs::symlink;

    let directory = tempdir().unwrap();
    let outside = tempdir().unwrap();
    let root = directory.path();
    let (spec, unit) = fixture(root);
    fs::create_dir_all(root.join("source/public")).unwrap();
    let external = outside.path().join("external");
    fs::write(&external, "not exported").unwrap();
    symlink(&external, root.join("source/public/direct")).unwrap();
    symlink(outside.path(), root.join("source/public/nested")).unwrap();
    fs::hard_link(&external, root.join("source/public/hard")).unwrap();
    for path in ["source/public/direct", "source/public/nested/external", "source/public/hard"] {
        assert!(matches!(authorize_context(&spec, &unit, root, &[fragment(path)]), Err(RequestError::ContextDenied)), "{path}");
    }
}
