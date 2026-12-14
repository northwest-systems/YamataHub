use std::{fs, process::Command};
use tempfile::tempdir;

fn run(repo: &std::path::Path, state: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_yamata")).arg("--repo").arg(repo).arg("--state-dir").arg(state).args(args).output().unwrap()
}
#[test]
fn review_records_are_append_only_and_repo_scoped() {
    let root = tempdir().unwrap();
    let repo = root.path().join("repo");
    let other = root.path().join("other");
    let state = root.path().join("state");
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&other).unwrap();
    let input = root.path().join("review.yaml");
    let revision = "a".repeat(64);
    fs::write(&input, format!(r#"{{"pr":"PR-04B","revision":"{revision}","decision":"approved","items":[{{"title":"目的","decision":"approved"}}],"comments":[{{"file":"src/main.rs","line":123,"side":"+","text":"確認"}}]}}"#)).unwrap();
    assert!(run(&repo, &state, &["review", "record", input.to_str().unwrap()]).status.success());
    let revised = fs::read_to_string(&input).unwrap().replace("approved", "changes_requested");
    fs::write(&input, revised).unwrap();
    assert!(run(&repo, &state, &["review", "record", input.to_str().unwrap()]).status.success());
    let output = run(&repo, &state, &["review", "show", "PR-04B"]);
    assert!(output.status.success());
    let records: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(records.as_array().unwrap().len(), 2);
    assert_eq!(records[0]["comments"][0]["text"], "確認");
    assert_eq!(records[0]["decision"], "approved");
    assert_eq!(records[1]["decision"], "changes_requested");
    let output = run(&other, &state, &["review", "show", "PR-04B"]);
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap().as_array().unwrap().len(), 0);
    assert!(!run(&repo, &state, &["review", "show", "../other"]).status.success());
    fs::write(&input, r#"{"pr":"PR-04B","revision":"bad","decision":"approved","items":[{{"title":"目的","decision":"approved"}}],"comments":[]}"#).unwrap();
    assert!(!run(&repo, &state, &["review", "record", input.to_str().unwrap()]).status.success());
    let output = run(&repo, &state, &["review", "show", "PR-04B"]);
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap().as_array().unwrap().len(), 2);
}

#[test]
fn item_decisions_are_required_consistent_and_legacy_records_remain_readable() {
    let root = tempdir().unwrap();
    let repo = root.path().join("repo");
    let state = root.path().join("state");
    fs::create_dir_all(&repo).unwrap();
    let input = root.path().join("review.yaml");
    let mut document = serde_json::json!({
        "pr": "PR-04B", "revision": "a".repeat(64), "decision": "approved",
        "comments": [], "items": [{"title": "目的", "decision": "approved"}]
    });
    let save = |value: &serde_json::Value| {
        fs::write(&input, serde_json::to_vec(value).unwrap()).unwrap();
        run(&repo, &state, &["review", "record", input.to_str().unwrap()]).status.success()
    };
    assert!(save(&document));
    document["items"] = serde_json::json!([]);
    assert!(!save(&document));
    document["items"] = serde_json::json!([
        {"title": "目的", "decision": "approved"},
        {"title": " 目的 ", "decision": "approved"}
    ]);
    assert!(!save(&document));
    document["items"] = serde_json::json!([
        {"title": "目的", "decision": "approved"},
        {"title": "動作", "decision": "pending"}
    ]);
    assert!(!save(&document));
    document["decision"] = "changes_requested".into();
    assert!(!save(&document));
    document["items"][0]["decision"] = "changes_requested".into();
    assert!(save(&document));
    document.as_object_mut().unwrap().remove("items");
    assert!(!save(&document));
    let project_folder = fs::read_dir(state.join("reviews")).unwrap().next().unwrap().unwrap().path();
    let legacy = project_folder.join("PR-04B").join("000-legacy.json");
    fs::write(legacy, serde_json::to_vec(&document).unwrap()).unwrap();
    let output = run(&repo, &state, &["review", "show", "PR-04B"]);
    assert!(output.status.success());
    let records: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(records.as_array().unwrap().len(), 3);
    assert!(records[0].get("items").is_none());
}
