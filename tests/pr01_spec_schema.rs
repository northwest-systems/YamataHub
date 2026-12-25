use std::{fs, path::Path};
use tempfile::tempdir;
use yamatahub::spec::{IntentDoc, SpecStore};

const CLAUSE: &str = r#"id = "Clause-001"
intent_id = "Intent-001"
area = "spec"
source_anchor = "request"
origin = "assumption"
resolution = "unresolved"
statement = "Preserve the request"
expected = { changes = ["parse"], preserve = ["body"], examples = [{ case = "newline", input = "a", expected = "a" }] }
authorization = { read = ["src"], write = ["tests"], export = ["report"], dependency_changes = false, allowed_public_symbols = ["SpecStore"] }
verification = { required_checks = ["test"], manual_checks = [], confirm_modes = ["auto"] }
"#;
const CHECK: &str = r#"check_id = "test"
command = ["cargo", "test"]
protected_inputs = ["Cargo.toml"]
min_executed_tests = 1
timeout_secs = 60
"#;
const CLAUSE_PATH: &str = ".yamata/clauses/Clause-001.toml";
const CHECK_PATH: &str = ".yamata/checks/test.toml";

// 読み込み試験用のプロジェクトに意図、条項、検査の仕様を書き込む。
fn write_spec(root: &Path) -> IntentDoc {
    SpecStore::init(root, "Example").unwrap();
    let intent = IntentDoc {
        id: "Intent-001".into(),
        rev: 1,
        actor: "author".into(),
        created_at: "2026-12-13T00:00:00Z".into(),
        raw_text: "\nPreserve this request.\r\n".into(),
    };
    fs::write(
        root.join(".yamata/intents/Intent-001.md"),
        intent.to_markdown().unwrap(),
    )
    .unwrap();
    fs::write(root.join(CLAUSE_PATH), CLAUSE).unwrap();
    fs::write(root.join(CHECK_PATH), CHECK).unwrap();
    intent
}

// 初期化したプロジェクトで正常な仕様を保存して読み戻せることを確認する。
#[test]
fn init_and_roundtrip_valid_spec() {
    let repo = tempdir().unwrap();
    let intent = write_spec(repo.path());
    let snapshot = SpecStore::load(repo.path()).unwrap();
    let loaded = &snapshot.intents["Intent-001"];
    assert_eq!(snapshot.project.name, "Example");
    assert_eq!(loaded.to_markdown().unwrap(), intent.to_markdown().unwrap());
    let clause = &snapshot.clauses["Clause-001"];
    assert!(clause.requires_human_review());
    assert!(clause.supersedes.is_empty());
    assert_eq!(clause.expected.examples[0].expected, "a");
    assert_eq!(clause.authorization.read, ["src"]);
    assert_eq!(clause.authorization.write, ["tests"]);
    assert_eq!(clause.authorization.export, ["report"]);
    assert!(!clause.authorization.dependency_changes);
    assert_eq!(snapshot.checks["test"].command, ["cargo", "test"]);
    assert_eq!(snapshot.file_digests.len(), 4);
}

// エディタで直接変更した仕様のハッシュが変わることを確認する。
#[test]
fn detects_direct_human_editor_modification() {
    let repo = tempdir().unwrap();
    write_spec(repo.path());
    let before = SpecStore::load(repo.path()).unwrap();
    fs::write(
        repo.path().join(CLAUSE_PATH),
        format!("{CLAUSE}\n# エディタでの変更\n"),
    )
    .unwrap();
    let after = SpecStore::load(repo.path()).unwrap();
    assert_ne!(
        before.file_digests[CLAUSE_PATH],
        after.file_digests[CLAUSE_PATH]
    );
    assert_ne!(before.spec_digest, after.spec_digest);
    let again = SpecStore::load(repo.path()).unwrap();
    assert_eq!(after.file_digests, again.file_digests);
    assert_eq!(after.spec_digest, again.spec_digest);
}

// 壊れた TOML、参照切れ、Windows の予約名を含む仕様の読み込みが失敗することを確認する。
#[test]
fn fail_close_on_corrupt_toml_or_dangling_refs_or_windows_reserved_id() {
    let repo = tempdir().unwrap();
    write_spec(repo.path());
    for broken in [
        "id = [".into(),
        format!("<<<<<<< HEAD\n{CLAUSE}=======\n{CLAUSE}>>>>>>> edit\n"),
        CLAUSE.replace("\"test\"", "\"missing\""),
        CLAUSE.replace("\"Intent-001\"", "\"Intent-999\""),
        CLAUSE.replace("\"Clause-001\"", "\"Clause-002\""),
    ] {
        fs::write(repo.path().join(CLAUSE_PATH), &broken).unwrap();
        assert!(SpecStore::load(repo.path()).is_err(), "{broken}");
    }
    fs::write(repo.path().join(CLAUSE_PATH), CLAUSE).unwrap();
    for id in ["CON", "../evil", "lPt9.txt"] {
        fs::write(
            repo.path().join(CHECK_PATH),
            CHECK.replace("= \"test\"", &format!("= \"{id}\"")),
        )
        .unwrap();
        let error = SpecStore::load(repo.path()).unwrap_err();
        assert!(error.to_string().contains("invalid portable ID"), "{error}");
    }
    fs::write(
        repo.path().join(CHECK_PATH),
        CHECK.replace("[\"cargo\", \"test\"]", "[]"),
    )
    .unwrap();
    assert!(SpecStore::load(repo.path()).is_err());
    fs::write(repo.path().join(CHECK_PATH), CHECK).unwrap();
    fs::write(
        repo.path().join(".yamata/intents/Intent-001.md"),
        "+++\nid = [\n+++\n",
    )
    .unwrap();
    assert!(SpecStore::load(repo.path()).is_err());
}
