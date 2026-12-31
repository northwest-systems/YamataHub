use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// 同じファイルの別の行が先に変更されたケースを独立した一時環境で再現する。
#[test]
fn adapt_preserves_independent_edits_and_rejects_conflicts() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("panel.txt"), "old\r\nmiddle\r\nend").unwrap();
    let run = |args: &[&str], success: bool| {
        let result = Command::new(env!("CARGO_BIN_EXE_yhub"))
            .env("YHUB_DATA_DIR", root.path().join("global"))
            .arg("--home")
            .arg(root.path().join("home"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(result.status.success(), success, "{args:?} {result:?}");
        String::from_utf8(result.stdout).unwrap().trim().to_owned()
    };
    run(&["init", source.to_str().unwrap()], true);
    let clause = run(&["clause", "create", "panel", "file:panel.txt"], true);
    let work = PathBuf::from(run(&["hub", "create", &clause], true));
    let file = work.join("panel.txt");
    fs::write(&file, "saved\r\nmiddle\r\nend").unwrap();
    let draft = run(&["draft", "create", &clause], true);
    let live = "old\r\nmiddle\r\nlive";
    fs::write(&file, live).unwrap();
    run(&["draft", "apply", &clause, &draft], false);
    let preview = run(
        &[
            "draft",
            "apply",
            &clause,
            &draft,
            "--adapt",
            "--dry-run",
            "--json",
        ],
        true,
    );
    let report: Value = serde_json::from_str(&preview).unwrap();
    assert!(report["diff"].as_str().unwrap().contains("+saved"));
    assert_eq!(fs::read_to_string(&file).unwrap(), live);
    let adapt = ["draft", "apply", &clause, &draft, "--adapt"];
    run(&adapt, true);
    run(&adapt, true);
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "saved\r\nmiddle\r\nlive"
    );
    for conflict in ["other\r\nmiddle\r\nlive", "old\0binary"] {
        fs::write(&file, conflict).unwrap();
        run(&adapt, false);
        assert_eq!(fs::read_to_string(&file).unwrap(), conflict);
    }
}

fn http_json(addr: SocketAddr, path: &str, body: Option<Value>, expected: u16) -> Value {
    let mut stream = TcpStream::connect(addr).unwrap();
    let method = if body.is_some() { "POST" } else { "GET" };
    let payload = body.map(|v| v.to_string()).unwrap_or_default();
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nX-Yhub-Client: 1\r\nContent-Length: {}\r\n\r\n{payload}",
        payload.len()
    )
    .unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    assert!(raw.starts_with(&format!("HTTP/1.1 {expected} ")), "{raw}");
    serde_json::from_str(raw.split_once("\r\n\r\n").unwrap().1).unwrap()
}

/// Web API の軽量スナップショット、オンデマンド詳細取得、および Draft Adapt/Preview を検証する。
#[test]
fn web_lite_on_demand_and_draft_adapt() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let home = root.path().join("home");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("a.txt"), "top\nmid\nbot\n").unwrap();
    fs::write(source.join("b.txt"), "one\ntwo\n").unwrap();
    let yhub = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_yhub"))
            .env("YHUB_DATA_DIR", root.path().join("global"))
            .arg("--home")
            .arg(&home)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?} {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    yhub(&["init", source.to_str().unwrap()]);
    let group_id = yhub(&["group", "create", "grp"]);
    let c1 = yhub(&[
        "clause",
        "create",
        "first",
        "file:a.txt",
        "--group",
        &group_id,
    ]);
    let w1 = PathBuf::from(yhub(&["hub", "create", &c1]));
    fs::write(w1.join("a.txt"), "top-edited\nmid\nbot\n").unwrap();
    let t1: Value = serde_json::from_str(&yhub(&["hub", "verify", &c1, "--json"])).unwrap();
    yhub(&[
        "hub",
        "integrate",
        &c1,
        "--accept",
        t1["ticket"].as_str().unwrap(),
    ]);

    let c2 = yhub(&["clause", "create", "second", "file:b.txt"]);
    let w2 = PathBuf::from(yhub(&["hub", "create", &c2]));
    fs::write(w2.join("b.txt"), "saved-one\ntwo\n").unwrap();
    let draft_id = yhub(&["draft", "create", &c2]);
    fs::write(w2.join("b.txt"), "one\nlive-two\n").unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let initial = home.clone();
    let server = std::thread::spawn(move || {
        yamatahub::web::serve_on(listener, Some(initial), false, flag).unwrap()
    });

    // lite=1 では選択中 (active な c2) のみ detail_loaded=true になり、未選択の c1・group・draft は省略される。
    let lite = http_json(addr, "/api/state?lite=1", None, 200);
    let clauses = lite["project"]["clauses"].as_array().unwrap();
    let row_c1 = clauses.iter().find(|c| c["id"] == c1).unwrap();
    let row_c2 = clauses.iter().find(|c| c["id"] == c2).unwrap();
    assert_eq!(row_c1["detail_loaded"], false);
    assert!(row_c1["diffs"].as_array().unwrap().is_empty());
    assert_eq!(row_c2["detail_loaded"], true);
    assert_eq!(row_c2["diffs"].as_array().unwrap().len(), 1);
    assert_eq!(lite["project"]["groups"][&group_id]["detail_loaded"], false);
    assert!(
        lite["project"]["groups"][&group_id]["diffs"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(lite["project"]["drafts"][0]["detail_loaded"], false);
    assert!(
        lite["project"]["drafts"][0]["diffs"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // /api/detail で c1・group・drafts の差分をオンデマンド取得できる。
    let detail = http_json(
        addr,
        &format!("/api/detail?clause={c1}&group={group_id}&drafts=1"),
        None,
        200,
    );
    assert_eq!(detail["clause"]["detail_loaded"], true);
    assert_eq!(detail["clause"]["diffs"].as_array().unwrap().len(), 1);
    assert_eq!(detail["group"]["detail_loaded"], true);
    assert_eq!(detail["group"]["diffs"].as_array().unwrap().len(), 1);
    assert_eq!(detail["drafts"][0]["detail_loaded"], true);
    assert_eq!(detail["drafts"][0]["diffs"].as_array().unwrap().len(), 1);

    // Web API の draft_preview と draft_adapt を検証する。
    let preview = http_json(
        addr,
        "/api/action",
        Some(json!({
            "action": "draft_preview",
            "lite": true,
            "clause_id": c2,
            "draft_id": draft_id
        })),
        200,
    );
    assert!(
        preview["result"]["diff"]
            .as_str()
            .unwrap()
            .contains("+saved-one")
    );
    assert_eq!(
        fs::read_to_string(w2.join("b.txt")).unwrap(),
        "one\nlive-two\n"
    );

    let adapted = http_json(
        addr,
        "/api/action",
        Some(json!({
            "action": "draft_adapt",
            "lite": true,
            "view_clause": c2,
            "clause_id": c2,
            "draft_id": draft_id
        })),
        200,
    );
    assert_eq!(adapted["ok"], true);
    assert_eq!(
        fs::read_to_string(w2.join("b.txt")).unwrap(),
        "saved-one\nlive-two\n"
    );

    stop.store(true, Ordering::Release);
    server.join().unwrap();

    // read-only サーバーでは draft_preview / draft_adapt も拒否される。
    let ro_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let ro_addr = ro_listener.local_addr().unwrap();
    let ro_stop = Arc::new(AtomicBool::new(false));
    let ro_flag = ro_stop.clone();
    let ro_server = std::thread::spawn(move || {
        yamatahub::web::serve_on(ro_listener, Some(home), true, ro_flag).unwrap()
    });
    let denied = http_json(
        ro_addr,
        "/api/action",
        Some(json!({"action": "draft_preview", "clause_id": c2, "draft_id": draft_id})),
        403,
    );
    assert_eq!(denied["error"], "read-only mode");
    ro_stop.store(true, Ordering::Release);
    ro_server.join().unwrap();
}
