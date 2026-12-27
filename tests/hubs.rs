use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};
const SRC: &str = "def a():\n    return 1\n\ndef b():\n    return a() * 2\n";

/// 親の予約を維持したまま秘匿先への新規書き込みを拒否する。
#[test]
fn hidden_subdirectory() {
    let p = Project::with_files(&[
        ("docs/public.md", "public"),
        ("docs/secret/private.md", "secret"),
    ]);
    p.ok(&[
        "hide",
        "set",
        "Secret",
        "docs/secret/",
        "DOCS/secret",
        "future",
        "--hidden",
    ]);
    assert_eq!(
        p.json(&["hide", "show", "SECRET"])["paths"],
        serde_json::json!(["docs/secret", "future"])
    );
    let id = p.create("doc:docs/");
    let work = p.activate(&id);
    assert!(!work.join("docs/secret").exists());
    fs::write(work.join("docs/public.md"), "changed").unwrap();
    let leak = work.join("docs/secret/leak.md");
    fs::create_dir(leak.parent().unwrap()).unwrap();
    fs::write(&leak, "leak").unwrap();
    p.reject(
        &["hub", "verify", &id],
        "hidden path (secret): docs/secret/leak.md",
    );
    fs::remove_file(leak).unwrap();
    let ignored = work.join("docs/secret/.env");
    fs::write(&ignored, "ignored").unwrap();
    p.reject(
        &["hub", "verify", &id],
        "hidden path (secret): docs/secret/.env",
    );
    fs::remove_file(ignored).unwrap();
    p.ok(&["hub", "merge", &id, "--accept", &p.ticket(&id)]);
    let out = p.export();
    assert_eq!(fs::read(out.join("docs/public.md")).unwrap(), b"changed");
    assert_eq!(
        fs::read(out.join("docs/secret/private.md")).unwrap(),
        b"secret"
    );
}
/// テスト用の予約も明示的に解除するまで開始できない。
#[test]
fn unhide_before_activation() {
    let p = Project::with_files(&[("tests/test_a.py", SRC)]);
    p.ok(&["hide", "set", "test1", "tests/", "--hidden"]);
    let id = p.create("test:tests/test_a.py");
    p.reject(&["hub", "create", &id], "yhub unhide test1");
    p.ok(&["unhide", "test1"]);
    fs::write(p.activate(&id).join("tests/test_a.py"), "pass").unwrap();
    p.ok(&["hub", "merge", &id, "--accept", &p.ticket(&id)]);
    assert_eq!(
        fs::read(p.export().join("tests/test_a.py")).unwrap(),
        b"pass"
    );
}
/// 予約語、キーの一括指定と失敗時の状態保持を検査する。
#[test]
fn hide_keys() {
    let p = Project::new();
    p.reject(
        &["hide", "set", "HeLP", "future"],
        "reserved hide key: help",
    );
    p.reject(&["hide", "set", " invalid", "future"], "invalid hide key");
    p.ok(&["hide", "add", "first", "test_a.py"]);
    p.ok(&["hide", "create", "second", "test_b.py"]);
    p.reject(&["hide", "first", "--oops"], "unknown option: --oops");
    p.ok(&["hide", "FIRST", "second"]);
    p.ok(&["hide", "set", "First", "test_a.py", "future"]);
    p.reject(&["hide", "delete", "first", "missing"], "unknown hide key");
    assert_eq!(p.json(&["hide", "list"])[0]["hidden"], true);
    p.ok(&["unhide", "--all"]);
    p.ok(&["hide", "--all"]);
    p.ok(&["hide", "remove", "first", "second"]);
    assert_eq!(p.ok(&["hide", "list"]), "");
}
/// ブラウザと同じヘッダーで単発の要求を送り、応答を読む。
fn http(
    addr: std::net::SocketAddr,
    path: &str,
    body: Option<serde_json::Value>,
    client: bool,
    status: u16,
) -> String {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(addr).unwrap();
    let method = if body.is_some() { "POST" } else { "GET" };
    let body = body.map(|v| v.to_string()).unwrap_or_default();
    let header = if client { "X-Yhub-Client: 1\r\n" } else { "" };
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\n{header}Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert!(
        response.starts_with(&format!("HTTP/1.1 {status} ")),
        "{response}"
    );
    response.split_once("\r\n\r\n").unwrap().1.to_string()
}
/// 実際のHTTP接続で秘匿、検査、取り込みと閲覧制限を確認する。
#[test]
fn web_actions() {
    use serde_json::{Value, json};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let p = Project::new();
    let home = p.root.path().join("home");
    for ro in [false, true] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let initial = home.clone();
        let server = std::thread::spawn(move || {
            yamatahub::web::serve_on(listener, Some(initial), ro, flag).unwrap()
        });
        let get =
            || serde_json::from_str::<Value>(&http(addr, "/api/state", None, false, 200)).unwrap();
        let post = |body| {
            serde_json::from_str::<Value>(&http(addr, "/api/action", Some(body), true, 200))
                .unwrap()
        };
        assert!(http(addr, "/", None, false, 200).contains("YamataHub"));
        assert_eq!(get()["read_only"], ro);
        let hide = json!({"action":"hide_set","key":"test1","paths":["test_a.py"],"hidden":true});
        assert!(
            http(addr, "/api/action", Some(hide.clone()), ro, 403).contains(if ro {
                "read-only mode"
            } else {
                "forbidden"
            })
        );
        if !ro {
            assert_eq!(post(hide)["state"]["project"]["hides"][0]["hidden"], true);
            post(json!({"action":"hide_toggle","keys":[],"hidden":false}));
            let created =
                post(json!({"action":"clause_create","title":"編集","scopes":["fn:app.py#a"]}));
            let id = created["result"]["id"].as_str().unwrap();
            post(json!({"action":"hub_activate","id":id}));
            fs::write(
                home.join("hubs").join(id).join("app.py"),
                SRC.replace("return 1", "return 3"),
            )
            .unwrap();
            assert_eq!(get()["project"]["clauses"][0]["diffs"][0]["added"], 1);
            post(json!({"action":"check_create","command":["uv","--version"]}));
            let proof = post(json!({"action":"hub_verify","id":id}));
            assert_eq!(proof["result"]["checks"][0]["code"], 0);
            let merged =
                post(json!({"action":"hub_merge","id":id,"accept":proof["result"]["ticket"]}));
            assert_eq!(merged["state"]["project"]["revision"], 1);
            assert_eq!(
                get()["project"]["clauses"][0]["diffs"][0]["lines"][1]["tag"],
                "del"
            );
        }
        stop.store(true, Ordering::Release);
        server.join().unwrap();
    }
}
/// 初回スキャンの途中で失敗しても同じ保存先で再実行できることを確認する。
#[test]
fn init_retry_after_scan_error() {
    let p = Project {
        root: tempfile::tempdir().unwrap(),
    };
    let src = p.root.path().join("source");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("bad#name"), "invalid").unwrap();
    let init = ["init", src.to_str().unwrap()];
    p.reject(&init, "invalid path");
    assert!(!p.root.path().join("home").exists());
    fs::remove_file(src.join("bad#name")).unwrap();
    p.ok(&init);
}
/// 複数の関数とバイナリの退避を回収後もまとめて復元できることを確認する。
#[test]
fn draft_multiple_changes() {
    let p = Project::new();
    let id = p.ok(&[
        "clause",
        "create",
        "changes",
        "app.py#a",
        "app.py#b",
        "data/raw.bin",
    ]);
    let work = p.activate(&id);
    let edited = SRC
        .replace("return 1", "return 123456")
        .replace("* 2", "+ a()");
    fs::write(work.join("app.py"), &edited).unwrap();
    fs::create_dir(work.join("data")).unwrap();
    fs::write(work.join("data/raw.bin"), [0, 255, 1]).unwrap();
    let draft = p.ok(&["hub", "stack", &id]);
    p.ok(&["gc"]);
    assert!(p.ok(&["draft", "show", &draft]).contains("binary"));
    p.activate(&id);
    p.ok(&["draft", "apply", &id, &draft]);
    assert_eq!(fs::read(work.join("data/raw.bin")).unwrap(), [0, 255, 1]);
    assert_eq!(fs::read_to_string(work.join("app.py")).unwrap(), edited);
}
/// CLI の結合テストごとに作成する一時プロジェクト。
struct Project {
    /// 元フォルダと Core の保存先をまとめて保持する一時ディレクトリ。
    root: tempfile::TempDir,
}
const PRICE_SOURCE: &str =
    "def unit_price():\n    return 1\n\ndef total_price():\n    return unit_price() * 2\n";

/// 先行する別の変更を残し、衝突時には統合済みツリーも変更しない。
#[test]
fn group_rebase_checks_function_boundary() {
    for conflict in [false, true] {
        let project = Project::with_files(&[("prices.py", PRICE_SOURCE)]);
        let group_id = project.ok(&["group", "create", "one"]);
        let id = project.create("prices.py#unit_price");
        project.ok(&["group", "add", &group_id, &id]);
        let path = project.activate(&id);
        fs::write(
            path.join("prices.py"),
            PRICE_SOURCE.replace("return 1", "return 3"),
        )
        .unwrap();
        project.ok(&["hub", "integrate", &id, "--accept", &project.ticket(&id)]);
        let old = project.json(&["group", "verify", &group_id]);
        let other = project.create(if conflict {
            "prices.py#unit_price"
        } else {
            "prices.py#total_price"
        });
        let dir = project.activate(&other);
        let change = if conflict {
            PRICE_SOURCE.replace("return 1", "return 7")
        } else {
            PRICE_SOURCE.replace("* 2", "* 4")
        };
        fs::write(dir.join("prices.py"), change).unwrap();
        project.ok(&["hub", "merge", &other, "--accept", &project.ticket(&other)]);
        project.reject(
            &[
                "group",
                "merge",
                &group_id,
                "--accept",
                old["ticket"].as_str().unwrap(),
            ],
            "verify",
        );
        let saved = project.json(&["group", "show", &group_id]);
        if conflict {
            assert!(
                !project
                    .run(&["group", "rebase", &group_id])
                    .status
                    .success()
            );
            assert_eq!(project.json(&["group", "show", &group_id]), saved);
        } else {
            project.ok(&["group", "rebase", &group_id]);
            let export = project.root.path().join("preview");
            project.ok(&["group", "export", &group_id, export.to_str().unwrap()]);
            assert_eq!(
                fs::read_to_string(export.join("prices.py")).unwrap(),
                PRICE_SOURCE
                    .replace("* 2", "* 4")
                    .replace("return 1", "return 3")
            );
        }
    }
}
/// 先行Groupを待ち、追加した関数を同じGroup内の次の作業で予約する。
#[test]
fn group_dependencies_new_function_and_approval() {
    let project = Project::with_files(&[("prices.py", PRICE_SOURCE)]);
    let group_id = project.ok(&[
        "group",
        "create",
        "feature",
        "--description",
        "new function",
    ]);
    let dependent_group_id = project.ok(&["group", "create", "use", "--depends", &group_id]);
    let consumer = project.ok(&[
        "clause",
        "create",
        "consumer",
        "file:caller.py",
        "--group",
        &dependent_group_id,
    ]);
    project.reject(&["hub", "create", &consumer], "blocked by group");
    let create_function_id = project.ok(&[
        "clause",
        "create",
        "add",
        "file:new.py",
        "--group",
        &group_id,
    ]);
    let dir = project.activate(&create_function_id);
    fs::write(dir.join("new.py"), "def unit_price(): return 1\n").unwrap();
    project.ok(&[
        "hub",
        "integrate",
        &create_function_id,
        "--accept",
        &project.ticket(&create_function_id),
    ]);
    let update_function_id = project.ok(&[
        "clause",
        "create",
        "body",
        "fn:new.py#unit_price",
        "--group",
        &group_id,
        "--depends",
        &create_function_id,
    ]);
    project.reject(&["group", "verify", &group_id], "integrate all");
    let dir = project.activate(&update_function_id);
    assert!(
        project
            .ok(&["hub", "context", &update_function_id])
            .contains("return 1")
    );
    fs::write(dir.join("new.py"), "def unit_price(): return 2\n").unwrap();
    project.ok(&[
        "hub",
        "integrate",
        &update_function_id,
        "--accept",
        &project.ticket(&update_function_id),
    ]);
    let ticket = project.json(&["group", "verify", &group_id]);
    project.ok(&[
        "group",
        "approve",
        &group_id,
        "--accept",
        ticket["ticket"].as_str().unwrap(),
    ]);
    let extra = project.create("file:other");
    project.ok(&["group", "add", &group_id, &extra]);
    project.reject(&["group", "merge", &group_id], "approve group first");
    project.ok(&["group", "remove", &group_id, &extra]);
    let fresh = project.json(&["group", "verify", &group_id]);
    project.ok(&[
        "group",
        "approve",
        &group_id,
        "--accept",
        fresh["ticket"].as_str().unwrap(),
    ]);
    project.ok(&["group", "merge", &group_id]);
    project.ok(&["group", "rebase", &dependent_group_id]);
    assert!(project.activate(&consumer).join("new.py").exists());
}
/// 別のClauseが依存先を変更した場合、単体検証の成功だけでは取り込めない。
#[test]
fn group_verify_reruns_checks_on_combined_tree() {
    let project = Project::with_files(&[("prices.py", PRICE_SOURCE), ("other.py", "quantity=1")]);
    let group_id = project.ok(&["group", "create", "checks"]);
    project.ok(&[
        "check",
        "create",
        "--target",
        "file:other.py",
        "--",
        "uv",
        "run",
        "--offline",
        "--no-project",
        "python",
        "-B",
        "-c",
        "import prices; assert prices.unit_price()==1",
    ]);
    for (name, body) in [
        ("other.py", "quantity=2".to_string()),
        ("prices.py", PRICE_SOURCE.replace("return 1", "return 2")),
    ] {
        let id = project.ok(&[
            "clause",
            "create",
            "edit",
            &format!("file:{name}"),
            "--group",
            &group_id,
        ]);
        fs::write(project.activate(&id).join(name), body).unwrap();
        project.ok(&["hub", "integrate", &id, "--accept", &project.ticket(&id)]);
    }
    assert!(
        !project
            .run(&["group", "verify", &group_id])
            .status
            .success()
    );
    assert!(project.json(&["group", "show", &group_id])["verified"].is_null());
    assert_eq!(project.json(&["base", "show"])["revision"], 0);
}
/// 終了は削除と区別し、保留中の作業を誤って開始させない。
#[test]
fn group_close_preserves_review() {
    let project = Project::with_files(&[("prices.py", PRICE_SOURCE)]);
    let group_id = project.ok(&["group", "create", "review"]);
    let id = project.create("prices.py#unit_price");
    project.ok(&["group", "add", &group_id, &id]);
    project.ok(&["group", "comment", &group_id, "check unit_price"]);
    project.ok(&["group", "close", &group_id]);
    project.reject(&["hub", "create", &id], "group closed");
    let view = project.json(&["group", "show", &group_id]);
    assert_eq!(view["comments"][0]["body"], "check unit_price");
    assert_eq!(view["members"][0], id);
    project.ok(&["group", "reopen", &group_id]);
    project.activate(&id);
    project.reject(&["group", "close", &group_id], "stack or integrate");
}
/// 関数外のコメントを動かしても、同じ内容ならコメントの版を増やさない。
#[test]
fn group_comment_scope_history() {
    let project = Project::with_files(&[("prices.py", PRICE_SOURCE)]);
    let group_id = project.ok(&["group", "create", "comments"]);
    for body in [
        format!("# note\n{PRICE_SOURCE}"),
        format!("{PRICE_SOURCE}# note\n"),
        format!("{PRICE_SOURCE}# revised\n"),
    ] {
        let id = project.ok(&[
            "clause",
            "create",
            "note",
            "file:prices.py",
            "--group",
            &group_id,
        ]);
        fs::write(project.activate(&id).join("prices.py"), body).unwrap();
        project.ok(&["hub", "integrate", &id, "--accept", &project.ticket(&id)]);
    }
    for (scope, rev) in [
        ("file:prices.py", 3),
        ("fn:prices.py#unit_price", 0),
        ("comment:prices.py", 2),
    ] {
        assert_eq!(
            project.json(&["scope", "history", scope, "--group", &group_id])["revision"],
            rev
        );
    }
}
/// 同一ファイルの片方の関数だけを二度変更し、Baseへの反映回数と区別する。
#[test]
fn group_atomic_scope_history() {
    let project = Project::with_files(&[("prices.py", PRICE_SOURCE)]);
    let group_id = project.ok(&["group", "create", "parser"]);
    let mut prior = String::new();
    for unit_price in [2, 3] {
        let mut args = vec![
            "clause",
            "create",
            "edit",
            "fn:prices.py#unit_price",
            "--group",
            &group_id,
        ];
        if unit_price == 3 {
            args.extend(["--depends", prior.as_str()]);
        }
        let id = project.ok(&args);
        let path = project.activate(&id).join("prices.py");
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .contains(&format!("return {}", unit_price - 1))
        );
        fs::write(
            path,
            PRICE_SOURCE.replace("return 1", &format!("return {unit_price}")),
        )
        .unwrap();
        let ticket = project.ticket(&id);
        project.reject(&["hub", "merge", &id, "--accept", &ticket], "integrate");
        project.ok(&["hub", "integrate", &id, "--accept", &ticket]);
        project.ok(&["gc"]);
        prior = id;
    }
    assert_eq!(project.json(&["base", "show"])["revision"], 0);
    assert_eq!(
        project.json(&[
            "scope",
            "history",
            "fn:prices.py#unit_price",
            "--group",
            &group_id
        ])["revision"],
        2
    );
    let diff = project.json(&[
        "scope",
        "diff",
        "fn:prices.py#unit_price",
        "2",
        "--group",
        &group_id,
    ]);
    assert_eq!(diff["before"], "return 2");
    assert_eq!(diff["after"], "return 3");
    let ticket = project.json(&["group", "verify", &group_id]);
    project.reject(
        &["group", "merge", &group_id, "--accept", "stale"],
        "verify",
    );
    project.ok(&[
        "group",
        "merge",
        &group_id,
        "--accept",
        ticket["ticket"].as_str().unwrap(),
    ]);
    assert_eq!(project.json(&["base", "show"])["revision"], 1);
    assert_eq!(
        project.json(&["scope", "history", "fn:prices.py#unit_price"])["revision"],
        2
    );
    assert_eq!(
        project.json(&["scope", "history", "fn:prices.py#total_price"])["revision"],
        0
    );
    assert_eq!(
        fs::read_to_string(project.export().join("prices.py")).unwrap(),
        PRICE_SOURCE.replace("return 1", "return 3")
    );
}
impl Project {
    // 二つの関数とそれぞれのテストを含む一時プロジェクトを初期化する。
    fn new() -> Self {
        Self::with_files(&[])
    }
    /// 任意の追加ファイルを含むBaseを作る。
    fn with_files(files: &[(&str, &str)]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("source");
        fs::create_dir_all(src.join(".git")).unwrap();
        fs::write(src.join(".env"), "SECRET").unwrap();
        fs::write(src.join("app.py"), SRC).unwrap();
        fs::write(src.join("test_a.py"), "from app import a\nassert a()>0").unwrap();
        fs::write(src.join("test_b.py"), "from app import b\nassert b()==2").unwrap();
        for (path, content) in files {
            let file = src.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, content).unwrap();
        }
        let p = Self { root };
        p.ok(&["init", src.to_str().unwrap()]);
        p
    }
    // 一時プロジェクト専用の保存先を指定する。
    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_yhub"));
        cmd.env("YHUB_DATA_DIR", self.root.path().join("global"))
            .arg("--home")
            .arg(self.root.path().join("home"));
        cmd
    }
    // 一時プロジェクトで CLI を実行し、終了状態と出力を取得する。
    fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().unwrap()
    }
    // コマンドの成功を確認し、標準出力の前後の空白を除いて返す。
    fn ok(&self, args: &[&str]) -> String {
        let r = self.run(args);
        assert!(r.status.success(), "{args:?} {r:?}");
        String::from_utf8(r.stdout).unwrap().trim().to_string()
    }
    // コマンドが失敗し、標準エラーに指定の文言が含まれることを確認する。
    fn reject(&self, args: &[&str], msg: &str) {
        let r = self.run(args);
        assert!(
            !r.status.success() && String::from_utf8_lossy(&r.stderr).contains(msg),
            "{args:?}: {r:?}"
        );
    }
    // サンプルの両関数に対応する Python テストを登録する。
    fn checks(&self) {
        for f in ["a", "b"] {
            let test = format!("test_{f}.py");
            self.ok(&["hide", "set", &format!("test_{f}"), &test]);
            self.ok(&[
                "check",
                "create",
                "--target",
                &format!("app.py#{f}"),
                &test,
                "--",
                "uv",
                "run",
                "--offline",
                "--no-project",
                "python",
                "-B",
                &test,
            ]);
        }
    }
    /// 作業を登録して識別子を検査する。
    fn create(&self, scope: &str) -> String {
        let id = self.ok(&["clause", "create", "task", scope]);
        assert_id(&id);
        id
    }
    /// 作業を開始して作業パスを返す。
    fn activate(&self, id: &str) -> PathBuf {
        self.ok(&["hub", "create", id]).into()
    }
    /// 指定された関数の作業を登録して開始する。
    fn open(&self, n: &str) -> (String, PathBuf) {
        let id = self.create(&format!("app.py#{n}"));
        let path = self.activate(&id);
        (id, path)
    }
    /// 最新版を一時プロジェクトの出力先に展開する。
    fn export(&self) -> PathBuf {
        self.ok(&[
            "base",
            "export",
            self.root.path().join("out").to_str().unwrap(),
        ])
        .into()
    }
    // Hub の検証を実行し、出力から承認用の識別子を取り出す。
    fn ticket(&self, n: &str) -> String {
        self.ok(&["hub", "verify", n])
            .split("--accept ")
            .last()
            .unwrap()
            .into()
    }
}

// 空の元フォルダを Core の保存先に指定しても管理ファイルが作られないことを確認する。
#[test]
fn init_rejects_source_as_home() {
    let p = Project {
        root: tempfile::tempdir().unwrap(),
    };
    let home = p.root.path().join("home");
    fs::create_dir(&home).unwrap();
    p.reject(
        &["init", home.to_str().unwrap()],
        "home must be outside source",
    );
    assert!(fs::read_dir(home).unwrap().next().is_none());
}

// 初期設定を置き換えた場合に指定したパターンだけが取り込みと予約に使われることを確認する。
#[test]
fn custom_ignore_replaces_defaults_at_init() {
    let p = Project {
        root: tempfile::tempdir().unwrap(),
    };
    let src = p.root.path().join("source");
    let home = p.root.path().join("home");
    fs::create_dir_all(src.join("target")).unwrap();
    fs::create_dir(&home).unwrap();
    fs::write(src.join("target/output.log"), "omit").unwrap();
    fs::write(src.join("target/keep.log"), "keep").unwrap();
    fs::write(src.join("target/example.key"), "example").unwrap();
    let config = home.join("config.toml");
    let init = ["init", src.to_str().unwrap()];
    fs::write(&config, "ignore = 5").unwrap();
    p.reject(&init, "invalid Core config.toml");
    assert!(!home.join("objects").exists());
    fs::write(&config, r#"ignore = ["*.log", "!keep.log"]"#).unwrap();
    p.ok(&init);
    let out = p.export();
    assert!(!out.join("target/output.log").exists());
    assert!(out.join("target/keep.log").exists());
    assert!(out.join("target/example.key").exists());
    assert!(!src.join("config.toml").exists());
    p.reject(
        &["clause", "create", "logs", "target/new.log"],
        "ignored path",
    );
    p.reject(&init, "home must be empty");
}

// 初期化後に除外したフォルダでも管理中のファイルだけは変更と削除を追跡することを確認する。
#[test]
fn updated_ignore_preserves_tracked_files_inside_ignored_directories() {
    let p = Project {
        root: tempfile::tempdir().unwrap(),
    };
    let src = p.root.path().join("source");
    fs::create_dir_all(src.join("data")).unwrap();
    fs::write(src.join("data/tracked.txt"), "before").unwrap();
    p.ok(&["init", src.to_str().unwrap()]);
    let edit = p.create("data/tracked.txt");
    let work = p.activate(&edit);
    let config = p.root.path().join("home/config.toml");
    fs::write(work.join("data/new.txt"), "new").unwrap();
    p.reject(&["hub", "diff", &edit], "outside scope");
    fs::write(&config, r#"ignore = ["data/"]"#).unwrap();
    assert!(p.ok(&["hub", "diff", &edit]).is_empty());
    p.reject(
        &["clause", "update", &edit, "--scopes", "data/new.txt"],
        "ignored path",
    );
    fs::write(work.join("data/tracked.txt"), "after").unwrap();
    assert!(p.ok(&["hub", "diff", &edit]).contains("+after"));
    fs::write(&config, "ignore = []").unwrap();
    p.reject(&["hub", "diff", &edit], "outside scope");
    fs::write(&config, r#"ignore = ["data/"]"#).unwrap();
    p.ok(&["clause", "update", &edit, "--scopes", "data/tracked.txt"]);
    assert!(!work.join("data/new.txt").exists());
    fs::remove_file(work.join("data/tracked.txt")).unwrap();
    assert!(p.ok(&["hub", "diff", &edit]).contains("-before"));
}

// 新規ファイルを予約後に除外しても休止処理で下書きが消えないことを確認する。
#[test]
fn newly_ignored_reservation_preserves_draft() {
    let p = Project::new();
    let draft = p.create("new.txt");
    let work = p.activate(&draft);
    fs::write(work.join("new.txt"), "draft").unwrap();
    fs::write(
        p.root.path().join("home/config.toml"),
        r#"ignore = ["new.txt"]"#,
    )
    .unwrap();
    p.reject(&["hub", "stack", &draft], "reserved path now ignored");
    assert_eq!(fs::read_to_string(work.join("new.txt")).unwrap(), "draft");
}

// 除外設定を変えても登録済みの検査を保護し、マージには再検証を求めることを確認する。
#[test]
fn updated_ignore_keeps_tests_protected_and_invalidates_approval() {
    let p = Project::new();
    p.checks();
    let (id_a, work) = p.open("a");
    fs::write(work.join("app.py"), SRC.replace("return 1", "return 2 - 1")).unwrap();
    let proof = p.ticket(&id_a);
    fs::write(
        p.root.path().join("home/config.toml"),
        r#"ignore = ["*.py"]"#,
    )
    .unwrap();
    p.reject(&["hub", "merge", &id_a, "--accept", &proof], "verify again");
    p.ticket(&id_a);
    fs::write(work.join("test_b.py"), "pass").unwrap();
    p.reject(&["hub", "verify", &id_a], "outside scope");
}

// 未編集の関数のテストが失敗するとマージできず、テストの改変も拒否されることを確認する。
#[test]
fn unchanged_sibling_must_still_pass_its_original_test() {
    let p = Project::new();
    let (id_a, a) = p.open("a");
    assert!(!a.join(".git").exists() && !a.join(".env").exists());
    fs::write(a.join("app.py"), SRC.replace("return 1", "return 2")).unwrap();
    p.ticket(&id_a);
    p.checks();
    let failed = p.run(&["hub", "verify", &id_a]);
    let report = String::from_utf8(failed.stdout).unwrap();
    assert!(
        !failed.status.success() && report.contains("PASS ") && report.contains("FAIL "),
        "{report}"
    );
    p.reject(&["hub", "merge", &id_a, "--accept", "x"], "verify again");
    p.ok(&["hide", "test_b"]);
    p.reject(
        &["clause", "update", &id_a, "--scopes", "test_b.py"],
        "is hidden by key",
    );
    p.ok(&["unhide", "test_b"]);
    fs::write(a.join("test_b.py"), "pass").unwrap();
    p.reject(&["hub", "verify", &id_a], "outside scope");
    let exported = p.export();
    assert_eq!(fs::read_to_string(exported.join("app.py")).unwrap(), SRC);
}

// 別の関数のマージ後も休止中の下書きが保たれ、再検証が必要になることを確認する。
#[test]
fn parallel_bodies_sync_without_overwriting_draft() {
    let p = Project::new();
    p.checks();
    let (id_a, a) = p.open("a");
    let (id_b, b) = p.open("b");
    p.reject(&["hub", "create", &p.create("app.py#a")], "reserved");
    p.reject(&["hub", "create", &p.create("app.py")], "reserved");

    let updated = SRC.replace("return 1", "n = 1\n    return n");
    fs::write(a.join("app.py"), &updated).unwrap();
    fs::write(b.join("app.py"), SRC.replace("a() * 2", "a() + a()")).unwrap();
    let stale = p.ticket(&id_b);
    p.ok(&["hub", "stack", &id_b]);
    assert!(!b.exists());
    let proof = p.ticket(&id_a);
    p.ok(&["hub", "merge", &id_a, "--accept", &proof]);
    assert!(!a.exists());
    p.activate(&id_b);
    p.ok(&["draft", "apply", &id_b]);
    let expected = updated.replace("a() * 2", "a() + a()");
    assert_eq!(fs::read_to_string(b.join("app.py")).unwrap(), expected);
    p.reject(&["hub", "merge", &id_b, "--accept", &stale], "verify again");
    let proof = p.ticket(&id_b);
    p.ok(&["hub", "merge", &id_b, "--accept", &proof]);
    let out = p.export();
    assert_eq!(fs::read_to_string(out.join("app.py")).unwrap(), expected);
    assert_eq!(
        fs::read_to_string(p.root.path().join("source/app.py")).unwrap(),
        SRC
    );
    assert_eq!(
        fs::read_dir(p.root.path().join("home/objects"))
            .unwrap()
            .count(),
        // テスト二件と、初期版を含む三版の実装を保持する。
        5
    );
}

// 予約範囲外の変更と検証後に古くなった承認が拒否されることを確認する。
#[test]
fn reject_cross_boundary_and_stale_approval() {
    let p = Project::new();
    p.checks();
    let (id_a, a) = p.open("a");
    for edit in [
        SRC.replace("a():", "a(x):"),
        SRC.replace("* 2", "+ 2"),
        format!("{SRC}\n# 予約範囲外の追記"),
        SRC.replace("return 1", "return ("),
    ] {
        fs::write(a.join("app.py"), edit).unwrap();
        assert!(!p.run(&["hub", "diff", &id_a]).status.success());
    }
    fs::write(a.join("app.py"), SRC.replace("return 1", "return 2 - 1")).unwrap();
    let proof = p.ticket(&id_a);
    fs::write(a.join("app.py"), SRC.replace("return 1", "return 3 - 2")).unwrap();
    p.reject(&["hub", "merge", &id_a, "--accept", &proof], "verify again");
    fs::write(a.join("untracked"), "new").unwrap();
    p.reject(&["hub", "stack", &id_a], "outside scope");
    assert!(a.exists());
}

/// 共通検査の終了状態、任意の期待文字列、キャッシュと管理対象の違いを検証する。
#[test]
fn global_check() {
    let p = Project::new();
    let script = r#"from pathlib import Path
import app
assert app.b()==2
cache = Path('.pytest_cache')
cache.mkdir()
(cache / 'data').write_text('cache')
print('all done')"#;
    let check = p.ok(&[
        "check",
        "create",
        "--",
        "uv",
        "run",
        "--offline",
        "--no-project",
        "python",
        "-c",
        script,
    ]);
    let id = p.ok(&["clause", "create", "both", "app.py#a", "app.py#b"]);
    let file = p.activate(&id).join("app.py");
    fs::write(
        &file,
        SRC.replace("return 1", "return 1+0")
            .replace("* 2", "+ a()"),
    )
    .unwrap();
    assert!(
        p.ok(&["hub", "verify", &id])
            .contains(&format!("PASS {check} (uv)"))
    );
    p.ok(&["check", "update", &check, "--expect", "missing"]);
    p.reject(&["hub", "verify", &id], "all done");
    p.ok(&["check", "update", &check, "--expect", "done"]);
    p.ticket(&id);
    fs::write(&file, SRC.replace("return 1", "return 3")).unwrap();
    p.reject(&["hub", "verify", &id], "AssertionError");
    p.ok(&[
        "check",
        "update",
        &check,
        "--clear-expect",
        "--",
        "uv",
        "run",
        "--offline",
        "--no-project",
        "python",
        "-c",
        "open('app.py','w').close()",
    ]);
    p.reject(&["hub", "verify", &id], "files changed");
}

// 編集中の Hub は再度開くまで書き換わらないことを確認する。
#[test]
fn active_hub_sync_at_safe_point() {
    let p = Project::new();
    p.checks();
    let (id_a, a) = p.open("a");
    let (id_b, b) = p.open("b");
    let updated = SRC.replace("return 1", "return 2 - 1");
    fs::write(a.join("app.py"), &updated).unwrap();
    let proof = p.ticket(&id_a);
    p.ok(&["hub", "merge", &id_a, "--accept", &proof]);
    assert!(p.ok(&["status"]).contains("pending=true"));
    assert_eq!(fs::read_to_string(b.join("app.py")).unwrap(), SRC);
    p.ok(&["hub", "stack", &id_b]);
    p.activate(&id_b);
    assert_eq!(fs::read_to_string(b.join("app.py")).unwrap(), updated);
}

// 作業ディレクトリ外を指すシンボリックリンクが拒否されることを確認する。
#[cfg(any(unix, windows))]
#[test]
fn link_escape_blocked() {
    let p = Project::new();
    let (id_a, a) = p.open("a");
    #[cfg(unix)]
    std::os::unix::fs::symlink(p.root.path().join("source"), a.join("link")).unwrap();
    #[cfg(windows)]
    {
        let source = p.root.path().join("source");
        if let Err(err) = std::os::windows::fs::symlink_dir(&source, a.join("link")) {
            // シンボリックリンク作成権限がない環境では同じ再解析ポイントのジャンクションを使う。
            assert_eq!(err.raw_os_error(), Some(1314));
            assert!(Command::new("powershell.exe").args(["-NoProfile","-Command","New-Item -ItemType Junction -Path link -Target $env:YHUB_SOURCE -ErrorAction Stop"]).env("YHUB_SOURCE",source).current_dir(&a).output().unwrap().status.success());
        }
    }
    p.reject(&["hub", "diff", &id_a], "links not supported");
}

/// 共通検査は作業コピーから隠した別ファイルも実行できる。
#[test]
fn hidden_cross_file_test_runs_even_for_another_file() {
    let p = Project::new();
    p.checks();
    let add_test = p.create("test:local_test.py");
    fs::write(
        p.activate(&add_test).join("local_test.py"),
        "from app import a\nassert a()==1",
    )
    .unwrap();
    p.ok(&[
        "check",
        "create",
        "--target",
        "test:local_test.py",
        "--",
        "uv",
        "run",
        "--offline",
        "--no-project",
        "python",
        "-B",
        "local_test.py",
    ]);
    p.ok(&["hub", "merge", &add_test, "--accept", &p.ticket(&add_test)]);
    p.ok(&["hide", "set", "local_test", "local_test.py", "--hidden"]);
    let cid = p.ok(&[
        "check",
        "create",
        "--",
        "uv",
        "run",
        "--offline",
        "--no-project",
        "python",
        "-B",
        "local_test.py",
    ]);
    p.reject(
        &["hub", "create", &p.create("file:local_test.py")],
        "is hidden by key",
    );
    p.ok(&["gc"]);
    let (id_a, a) = p.open("a");
    assert!(!a.join("local_test.py").exists());
    fs::write(a.join("app.py"), SRC.replace("return 1", "return 2")).unwrap();
    let r = p.run(&["hub", "verify", &id_a]);
    assert!(!r.status.success());
    assert!(
        String::from_utf8(r.stdout)
            .unwrap()
            .contains(&format!("FAIL {cid} (uv)"))
    );
    p.ok(&["hub", "delete", &id_a]);
    p.open("a");
}

// 二つのプロセスが同じ関数を同時に予約しても片方だけが成功することを確認する。
#[test]
fn two_processes_cannot_reserve_the_same_body() {
    let p = Project::new();
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|s| {
        let runs = [p.create("app.py#a"), p.create("app.py#a")].map(|n| {
            let p = &p;
            let b = &barrier;
            s.spawn(move || {
                b.wait();
                p.run(&["hub", "create", &n]).status.success()
            })
        });
        assert_eq!(
            runs.into_iter()
                .filter_map(|t| t.join().unwrap().then_some(()))
                .count(),
            1
        );
    });
}
/// 自動採番した識別子の桁数と文字種を確認する。
fn assert_id(id: &str) {
    assert_eq!(id.len(), 6);
    assert!(id.bytes().all(|v| matches!(v,b'0'..=b'9'|b'a'..=b'f')))
}

/// 検査の登録と変更がテスト保護から独立していることを確認する。
#[test]
fn checks_crud() {
    let p = Project::new();
    let id = p.ok(&[
        "check", "create", "--target", "app.py#a", "src/", "--target", "docs/", "--", "runner",
    ]);
    assert_id(&id);
    assert_eq!(
        p.json(&["check", "list"])[0]["targets"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    p.reject(&["check", "update", &id, "--expect", ""], "empty expect");
    p.ok(&[
        "check",
        "update",
        &id,
        "--target",
        "app.py#b",
        "--expect",
        "ok",
        "--",
        "other",
        "test_b.py",
    ]);
    assert_eq!(
        p.ok(&["check", "show", &id]),
        format!("{id} targets=fn:app.py#b expect=ok -- other test_b.py")
    );
    p.ok(&["check", "update", &id, "--all-targets", "--clear-expect"]);
    assert_eq!(
        p.ok(&["check", "list"]),
        format!("{id} targets=* expect=none -- other test_b.py")
    );
    p.create("test_b.py");
    p.ok(&["hide", "set", "test_b", "TEST_B.py"]);
    p.ok(&["check", "delete", &id]);
    assert!(p.ok(&["check", "list"]).is_empty());
}
/// 作業文書の更新、コメント操作と状態ごとの削除制限を確認する。
#[test]
fn clause_and_comment_crud() {
    let p = Project::new();
    let id = p.create("app.py#a");
    assert!(
        p.root
            .path()
            .join(format!("home/clauses/{id}.toml"))
            .exists()
    );
    let comment = p.ok(&["clause", "comment", "create", &id, "memo"]);
    assert_id(&comment);
    assert!(
        p.ok(&["clause", "comment", "list", &id])
            .contains("[user] memo")
    );
    p.ok(&["clause", "comment", "update", &id, &comment, "revised"]);
    p.ok(&["clause", "update", &id, "--title", "new title"]);
    let shown = p.ok(&["clause", "show", &id]);
    assert!(shown.contains("new title") && shown.contains("revised"));
    p.ok(&["clause", "comment", "delete", &id, &comment]);
    assert!(p.ok(&["clause", "comment", "list", &id]).is_empty());
    let work = PathBuf::from(p.ok(&["hub", "activate", &id]));
    p.reject(&["clause", "delete", &id], "hub delete");
    assert!(p.ok(&["hub", "list"]).contains(&id));
    assert!(p.ok(&["hub", "show", &id]).contains("pending=false"));
    assert!(p.ok(&["hub", "context", &id]).contains("return 1"));
    fs::write(work.join("app.py"), SRC.replace("return 1", "return 2")).unwrap();
    let draft = p.ok(&["hub", "delete", &id]);
    assert_id(&draft);
    p.ok(&["clause", "delete", &id]);
    assert!(
        !p.root
            .path()
            .join(format!("home/drafts/{draft}.json"))
            .exists()
    );
    assert!(p.ok(&["clause", "list"]).is_empty());
}
/// 範囲変更時に旧編集を保護し、予約競合の有無で再開と待機を切り替える。
#[test]
fn update_active_scopes() {
    let p = Project::new();
    p.checks();
    let (id, work) = p.open("a");
    let (other, b) = p.open("b");
    let latest = SRC.replace("* 2", "+ a()");
    fs::write(b.join("app.py"), &latest).unwrap();
    p.ok(&["hub", "merge", &other, "--accept", &p.ticket(&other)]);
    p.reject(&["clause", "delete", &other], "merged");
    assert!(p.ok(&["base", "history"]).contains(&other));
    assert!(p.ok(&["base", "show"]).contains(&other));
    assert!(p.ok(&["base", "functions", "app.py"]).contains("app.py#b"));
    let update = ["clause", "update", &id, "--scopes", "extra.txt"];
    fs::write(work.join("app.py"), &latest).unwrap();
    p.reject(&update, "outside scope");
    assert_eq!(fs::read_to_string(work.join("app.py")).unwrap(), latest);
    fs::write(work.join("app.py"), SRC.replace("return 1", "return 3")).unwrap();
    assert!(p.ok(&update).contains("activated"));
    assert_eq!(fs::read_to_string(work.join("app.py")).unwrap(), latest);
    p.open("a");
    fs::write(work.join("extra.txt"), "extra").unwrap();
    assert!(
        p.ok(&["clause", "update", &id, "--scopes", "app.py#a"])
            .contains("stacked")
    );
    assert!(!work.exists());
    assert!(
        p.ok(&["clause", "list", "--status", "stack"])
            .contains("drafts=2")
    );
}
/// ファイルと親パスの競合と管理領域内への書き出しを拒否する。
#[test]
fn paths_and_export() {
    let p = Project::new();
    p.reject(
        &["clause", "create", "paths", "data", "data/item.json"],
        "conflicting",
    );
    let parent = p.create("DATA");
    p.activate(&parent);
    let child = p.create("data/item.json");
    p.reject(&["hub", "create", &child], "scope reserved");
    p.reject(
        &[
            "base",
            "export",
            p.root.path().join("home/out").to_str().unwrap(),
        ],
        "inside home",
    );
    let out = p.root.path().join("out");
    fs::create_dir(&out).unwrap();
    p.export();
    p.reject(&["base", "export", out.to_str().unwrap()], "empty");
}
/// 同じ関数やファイルが更新された場合と予約範囲が狭まった場合に一括適用を拒否する。
#[test]
fn draft_conflicts_preserve_all_files() {
    for scope in ["app.py#a", "app.py"] {
        let p = Project::new();
        let id = p.ok(&["clause", "create", "draft", "added.txt", scope]);
        let work = p.activate(&id);
        fs::write(work.join("added.txt"), "added").unwrap();
        fs::write(work.join("app.py"), SRC.replace("return 1", "return 3")).unwrap();
        let key = p.ok(&["draft", "create", &id, "--note", "first"]);
        assert_id(&key);
        assert!(p.ok(&["draft", "show", &key]).contains("return 3"));
        p.ok(&["draft", "update", &key, "--note", "second"]);
        assert!(p.ok(&["draft", "list", "--clause", &id]).contains("second"));
        p.ok(&["hub", "delete", &id, "--discard"]);
        p.ok(&["clause", "update", &id, "--scopes", "added.txt"]);
        p.activate(&id);
        let apply = ["draft", "apply", &id, &key];
        p.reject(&apply, "outside scope");
        assert!(!work.join("added.txt").exists());
        p.ok(&["hub", "stack", &id]);
        p.checks();
        let (other, path) = p.open("a");
        let updated = SRC.replace("return 1", "return 2 - 1");
        fs::write(path.join("app.py"), &updated).unwrap();
        p.ok(&["hub", "merge", &other, "--accept", &p.ticket(&other)]);
        p.ok(&["clause", "update", &id, "--scopes", "added.txt", scope]);
        p.activate(&id);
        p.reject(&apply, "draft conflict on app.py");
        assert!(!work.join("added.txt").exists());
        assert_eq!(fs::read(work.join("app.py")).unwrap(), updated.as_bytes());
        p.ok(&["draft", "delete", &key]);
        assert!(p.ok(&["draft", "list"]).is_empty());
    }
}
/// 検査コマンドから回収を実行し、検証中の一覧と本文が残ることを確認する。
#[test]
fn gc_during_verify() {
    let p = Project::new();
    let home = p.root.path().join("home");
    let script = r#"import sys,subprocess,json,pathlib
exe,root,key=sys.argv[1:4]
home=pathlib.Path(root)
state=json.loads((home/'state.json').read_bytes())
candidate=state['clauses'][key]['status']['verifying']
subprocess.run([exe,'--home',root,'gc'],check=True)
tree=json.loads((home/'trees'/(candidate+'.json')).read_bytes())
assert (home/'objects'/tree['new.txt']['hash']).read_bytes()==b'candidate'
"#;
    let id = p.create("new.txt");
    let work = p.activate(&id);
    fs::write(work.join("new.txt"), "candidate").unwrap();
    p.ok(&[
        "check",
        "create",
        "--target",
        "new.txt",
        "--",
        "uv",
        "run",
        "--offline",
        "--no-project",
        "python",
        "-c",
        script,
        env!("CARGO_BIN_EXE_yhub"),
        home.to_str().unwrap(),
        &id,
        "test_a.py",
    ]);
    p.ticket(&id);
    p.ok(&["gc"]);
    assert_eq!(fs::read_dir(home.join("trees")).unwrap().count(), 1);
}

/// 文書のバイナリ混入を拒否し、検査未登録でも文書を承認できる。
#[test]
fn document_text() {
    let p = Project::new();
    let id = p.create("doc:notes.md");
    let path = p.activate(&id).join("notes.md");
    for (bytes, msg) in [([0, 1], "binary document"), ([255, 1], "UTF-8")] {
        fs::write(&path, bytes).unwrap();
        p.reject(&["hub", "diff", &id], msg);
    }
    fs::write(&path, "説明").unwrap();
    p.ok(&["hub", "merge", &id, "--accept", &p.ticket(&id)]);
    let id = p.create("doc:notes.md");
    fs::remove_file(p.activate(&id).join("notes.md")).unwrap();
    p.ticket(&id);
}

/// 関数検査だけでコメント変更を退避、復元、検証して統合できる。
#[test]
fn comments_use_function_checks() {
    let p = Project::new();
    p.checks();
    let id = p.create("comment:app.py");
    let path = p.activate(&id).join("app.py");
    fs::remove_file(&path).unwrap();
    p.reject(&["hub", "diff", &id], "cannot remove");
    fs::write(&path, SRC.replace('1', "2")).unwrap();
    p.reject(&["hub", "verify", &id], "non-comment changes");
    let edited = format!("# 説明\n{SRC}");
    fs::write(&path, &edited).unwrap();
    let draft = p.ok(&["hub", "stack", &id]);
    p.activate(&id);
    p.ok(&["draft", "apply", &id, &draft]);
    p.ok(&["hub", "merge", &id, "--accept", &p.ticket(&id)]);
    assert_eq!(
        fs::read_to_string(p.export().join("app.py")).unwrap(),
        edited
    );
}

/// 実装と保護テストの同時更新では候補側のテストを実行する。
#[test]
fn update_protected_test() {
    let p = Project::new();
    let id = p.ok(&[
        "clause",
        "create",
        "change",
        "fn:app.py#a",
        "test:test_b.py",
    ]);
    p.checks();
    p.ok(&["hide", "test_b"]);
    p.reject(&["hub", "create", &id], "is hidden by key");
    p.ok(&["unhide", "test_b"]);
    let work = p.activate(&id);
    fs::write(work.join("app.py"), SRC.replace("return 1", "return 2")).unwrap();
    let test = work.join("test_b.py");
    fs::write(&test, "from app import b\nassert b()==2").unwrap();
    p.reject(&["hub", "verify", &id], "AssertionError");
    fs::write(test, "from app import b\nassert b()==4").unwrap();
    let draft = p.ok(&["hub", "stack", &id]);
    p.activate(&id);
    p.ok(&["draft", "apply", &id, &draft]);
    p.ok(&["hub", "merge", &id, "--accept", &p.ticket(&id)]);
    assert!(
        fs::read_to_string(p.export().join("test_b.py"))
            .unwrap()
            .contains("==4")
    );
}

/// 同じ保護テストの異なる関数を並行して変更し、他の本体の上書きを防ぐ。
#[test]
fn parallel_tests() {
    let p = Project::new();
    p.checks();
    let src = "def test_1():\n    assert 1\n\ndef test_2():\n    assert 2\n\ntest_1()\ntest_2()\n";
    let setup = p.create("test:test_a.py");
    fs::write(p.activate(&setup).join("test_a.py"), src).unwrap();
    p.ok(&["hub", "merge", &setup, "--accept", &p.ticket(&setup)]);
    assert_eq!(
        p.ok(&["base", "functions", "test_a.py"]),
        "test:test_a.py#test_1\ntest:test_a.py#test_2"
    );
    assert!(
        p.ok(&["base", "functions", "app.py"])
            .starts_with("fn:app.py#a")
    );
    let first = p.create("test:test_a.py#test_1");
    let second = p.create("test:test_a.py#test_2");
    let left = p.activate(&first).join("test_a.py");
    let right = p.activate(&second).join("test_a.py");
    fs::write(&left, src.replace("assert 2", "assert 4")).unwrap();
    p.reject(&["hub", "verify", &first], "outside scope");
    fs::write(&left, src.replace("assert 1", "assert 3")).unwrap();
    fs::write(&right, src.replace("assert 2", "assert 4")).unwrap();
    for id in [&first, &second] {
        p.ok(&["hub", "merge", id, "--accept", &p.ticket(id)]);
    }
    assert_eq!(
        fs::read_to_string(p.export().join("test_a.py")).unwrap(),
        src.replace("assert 1", "assert 3")
            .replace("assert 2", "assert 4")
    );
}

/// ファイル予約では定数や関数の追加と画像をまとめて復元できる。
#[test]
fn file_draft_with_image() {
    let p = Project::new();
    let id = p.ok(&[
        "clause",
        "create",
        "add",
        "file:app.py",
        "file:assets/logo.png",
    ]);
    let work = p.activate(&id);
    let edited = format!("{SRC}\nLIMIT = 3\ndef limit():\n    return LIMIT\n");
    let image = b"\x89PNG\r\n\x1a\n\0";
    fs::create_dir(work.join("assets")).unwrap();
    fs::write(work.join("assets/logo.png"), image).unwrap();
    fs::write(work.join("app.py"), &edited).unwrap();
    let draft = p.ok(&["hub", "stack", &id]);
    p.activate(&id);
    p.ok(&["draft", "apply", &id, &draft]);
    assert_eq!(fs::read(work.join("assets/logo.png")).unwrap(), image);
    assert_eq!(fs::read_to_string(work.join("app.py")).unwrap(), edited);
}

impl Project {
    /// 指定した作業場所から実行し、成否に応じて出力を返す。
    fn at(&self, cwd: &std::path::Path, args: &[&str], success: bool) -> String {
        let result = Command::new(env!("CARGO_BIN_EXE_yhub"))
            .env("YHUB_DATA_DIR", self.root.path().join("global"))
            .current_dir(cwd)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(result.status.success(), success, "{args:?} {result:?}");
        String::from_utf8(if success {
            result.stdout
        } else {
            result.stderr
        })
        .unwrap()
        .trim()
        .into()
    }
}

/// プロジェクト外でもシェル用の関数を取得できることを確認する。
#[test]
fn shell_functions_outside_project() {
    let project = Project {
        root: tempfile::tempdir().unwrap(),
    };
    let root = project.root.path();
    assert!(project.at(root, &["env"], true).starts_with("yhub() {"));
    assert!(
        project
            .at(root, &["env", "pwsh"], true)
            .starts_with("function yhub {")
    );
    assert!(!root.join("global").exists());
}

/// 現在地から管理領域と作業単位を特定できることを確認する。
#[test]
fn automatic_home_and_current_hub() {
    let project = Project {
        root: tempfile::tempdir().unwrap(),
    };
    let root = project.root.path();
    let src = root.join("source with spaces");
    let sub = src.join("sub");
    fs::create_dir_all(src.join(".git")).unwrap();
    fs::create_dir(&sub).unwrap();
    let original = "def a():\n    return 1\n";
    fs::write(src.join("app.py"), original).unwrap();
    fs::write(src.join("test.py"), "from app import a\nassert a()==3").unwrap();
    let run = |cwd: &std::path::Path, args: &[&str]| project.at(cwd, args, true);
    run(&src, &["init"]);
    assert!(
        project
            .at(&src, &["init"], false)
            .contains("already initialized")
    );
    assert!(
        project
            .at(&sub, &["hub", "show"], false)
            .contains("specify clause_id or run inside hubs/<id>")
    );
    run(
        &sub,
        &[
            "check",
            "create",
            "--target",
            "app.py#a",
            "--",
            "uv",
            "run",
            "--offline",
            "--no-project",
            "python",
            "-B",
            "test.py",
        ],
    );
    let id = run(&src, &["clause", "create", "task", "app.py#a"]);
    assert!(
        project
            .at(&src, &["hub", "cd", &id], false)
            .contains("not active")
    );
    let path = run(&sub, &["hub", "create", &id]);
    let work = PathBuf::from(&path);
    let home = work.parent().unwrap().parent().unwrap();
    assert_eq!(
        home.parent().unwrap().canonicalize().unwrap(),
        root.join("global/homes").canonicalize().unwrap()
    );
    assert_eq!(work, home.join("hubs").join(&id));
    assert!(run(&sub, &["status"]).contains(&id));
    assert_eq!(run(&src, &["hub", "cd", &id]), path);
    let base = run(&work, &["base", "cd"]);
    for output in [&base, &path] {
        assert!(!output.starts_with(r"\\?\"));
    }
    assert_eq!(
        PathBuf::from(base).canonicalize().unwrap(),
        src.canonicalize().unwrap()
    );
    fs::create_dir(work.join("sub")).unwrap();
    assert!(run(&work.join("sub"), &["hub", "show"]).contains(&id));
    run(&work, &["hub", "context"]);
    let edited = original.replace("return 1", "return 3");
    fs::write(work.join("app.py"), &edited).unwrap();
    assert!(run(&work, &["hub", "diff"]).contains("return 3"));
    let draft = run(&work, &["draft", "create", "--note", "saved"]);
    run(&work, &["hub", "stack"]);
    run(&src, &["hub", "activate", &id]);
    run(&work, &["draft", "apply", &draft]);
    assert_eq!(fs::read_to_string(work.join("app.py")).unwrap(), edited);
    run(&work, &["hub", "delete", "--discard"]);
    run(&src, &["hub", "create", &id]);
    run(&work, &["draft", "apply"]);
    let verify = run(&work, &["hub", "verify"]);
    let ticket = verify.split("--accept ").last().unwrap();
    run(&work, &["hub", "merge", "--accept", ticket]);
    assert!(!work.exists());
    assert!(
        project
            .at(&src, &["hub", "cd", &id], false)
            .contains("not active")
    );
}

impl Project {
    /// 正常終了したコマンドの標準出力全体を単一の JSON 値として読む。
    fn json(&self, args: &[&str]) -> serde_json::Value {
        let mut command = vec!["--json"];
        command.extend_from_slice(args);
        serde_json::from_str(&self.ok(&command)).unwrap()
    }
}

/// 稼働中と再展開時の秘匿、退避と復元、承認後の表示変更を確認する。
#[test]
fn hidden_work_and_approval() {
    let p = Project::new();
    p.checks();
    let (id, work) = p.open("a");
    let test = work.join("test_a.py");
    let original = fs::read(&test).unwrap();
    let other = p.create("doc:other.md");
    let second = p.activate(&other).join("test_a.py");
    fs::write(&second, "modified").unwrap();
    p.reject(&["hide"], "modified file in hub");
    assert_eq!(fs::read(&test).unwrap(), original);
    assert_eq!(fs::read(&second).unwrap(), b"modified");
    fs::write(&second, &original).unwrap();
    assert_eq!(p.json(&["hide"])["ok"], true);
    assert!(!test.exists() && !second.exists());
    fs::write(&test, &original).unwrap();
    p.reject(&["hub", "diff", &id], "hidden path");
    fs::remove_file(&test).unwrap();
    fs::write(work.join("app.py"), SRC.replace("return 1", "return 1 + 0")).unwrap();
    assert!(p.ok(&["hub", "diff", &id]).contains("return 1 + 0"));
    let draft = p.ok(&["hub", "stack", &id]);
    p.activate(&id);
    assert!(!test.exists());
    p.json(&["draft", "apply", &id, &draft]);
    assert!(!test.exists());
    let result = p.json(&["hub", "verify", &id]);
    assert_eq!(result["checks"].as_array().unwrap().len(), 2);
    assert!(result.to_string().contains("test_a.py"));
    p.ok(&["unhide"]);
    assert_eq!(fs::read(&test).unwrap(), original);
    assert_eq!(fs::read(&second).unwrap(), original);
    p.ok(&["hide"]);
    p.json(&[
        "hub",
        "merge",
        &id,
        "--accept",
        result["ticket"].as_str().unwrap(),
    ]);
    assert_eq!(fs::read(p.export().join("test_a.py")).unwrap(), original);
}

/// 秘匿中も検査結果を表示し、解除後にテストを編集できることを確認する。
#[test]
fn hidden_failure_and_test_scope() {
    let p = Project::new();
    p.ok(&["hide", "set", "test_a", "test_a.py", "--hidden"]);
    let check = p.ok(&[
        "check",
        "create",
        "--target",
        "file:app.py",
        "--",
        "uv",
        "run",
        "--offline",
        "--no-project",
        "python",
        "-B",
        "test_a.py",
    ]);
    let id = p.create("app.py");
    let work = p.activate(&id);
    let test = work.join("test_a.py");
    assert!(!test.exists());
    assert!(p.ok(&["check", "show", &check]).contains("test_a.py"));
    fs::write(work.join("app.py"), SRC.replace("return 1", "return -1")).unwrap();
    for json in [false, true] {
        let mut args = vec!["hub", "verify", &id];
        if json {
            args.push("--json")
        }
        let r = p.run(&args);
        assert!(!r.status.success());
        let out = String::from_utf8(r.stdout).unwrap();
        let err = String::from_utf8(r.stderr).unwrap();
        if json {
            let value: serde_json::Value = serde_json::from_str(&out).unwrap();
            assert_eq!(value["ok"], false);
            assert_eq!(value["checks"][0]["id"], check);
            assert!(
                value["checks"][0]["stderr"]
                    .as_str()
                    .unwrap()
                    .contains("AssertionError")
            );
        } else {
            assert!(out.contains(&format!("FAIL {check} (uv)")));
            assert!(err.contains("AssertionError"));
        }
    }
    assert!(!test.exists());
    p.ok(&["unhide", "test_a"]);
    assert!(test.exists());
    p.reject(&["hub", "verify", &id], "test_a.py");
    p.ok(&["hide", "test_a"]);
    assert!(!test.exists());
    let editor = p.create("test:test_a.py");
    p.reject(&["hub", "create", &editor], "is hidden by key");
    p.ok(&["unhide", "test_a"]);
    let visible = p.activate(&editor).join("test_a.py");
    assert!(visible.exists());
    fs::write(&visible, "pass").unwrap();
    assert!(p.ok(&["hub", "diff", &editor]).contains("test_a.py"));
}

/// 前提の取り込みと秘匿必須検査で文書作業を承認できることを確認する。
#[test]
fn requirements_and_dependencies() {
    let p = Project::new();
    let setup = p.create("test:accept.py");
    fs::write(
        p.activate(&setup).join("accept.py"),
        "from pathlib import Path\nif Path('notes.md').exists(): assert Path('notes.md').read_text()=='done'",
    )
    .unwrap();
    let setup_check = p.ok(&[
        "check",
        "create",
        "--target",
        "test:accept.py",
        "--",
        "uv",
        "run",
        "--offline",
        "--no-project",
        "python",
        "-B",
        "accept.py",
    ]);
    p.ok(&["hub", "merge", &setup, "--accept", &p.ticket(&setup)]);
    p.ok(&["check", "delete", &setup_check]);
    p.ok(&["hide", "set", "accept", "accept.py", "--hidden"]);
    let check = p.ok(&[
        "check",
        "create",
        "--target",
        "file:app.py",
        "--",
        "uv",
        "run",
        "--offline",
        "--no-project",
        "python",
        "-B",
        "accept.py",
    ]);
    let first = p.create("app.py");
    let created = p.json(&[
        "clause",
        "create",
        "docs",
        "doc:notes.md",
        "--depends",
        &first,
        "--criteria",
        "write notes",
        "--criteria-check",
        &check,
    ]);
    let id = created["id"].as_str().unwrap();
    assert_eq!(p.json(&["status"])["clauses"].as_array().unwrap().len(), 3);
    p.reject(
        &["hub", "create", id],
        &format!("blocked by dependency {first}"),
    );
    let blocked = p.run(&["hub", "create", id, "--json"]);
    assert!(!blocked.status.success());
    let failure: serde_json::Value = serde_json::from_slice(&blocked.stdout).unwrap();
    assert_eq!(failure["ok"], false);
    assert!(failure["error"].as_str().unwrap().contains(&first));
    p.reject(&["clause", "delete", &first], "referenced by depends");
    p.reject(
        &["check", "delete", &check],
        "referenced by clause criteria",
    );
    p.reject(&["clause", "update", &first, "--depends", id], "cycle");
    p.reject(&["clause", "update", id, "--depends", id], "cycle");
    p.reject(
        &["clause", "update", id, "--criteria-check", "0000000"],
        "unknown check",
    );
    fs::write(p.activate(&first).join("app.py"), format!("{SRC}\n")).unwrap();
    p.ok(&["hub", "merge", &first, "--accept", &p.ticket(&first)]);
    let path = p.activate(id).join("notes.md");
    for cmd in [["hub", "context", id], ["clause", "show", id]] {
        let text = p.ok(&cmd);
        for value in ["write notes", &first, "merged", &check] {
            assert!(text.contains(value))
        }
        assert_eq!(p.json(&cmd)["depends"][0]["status"], "merged");
    }
    fs::write(&path, "wrong").unwrap();
    p.reject(&["hub", "verify", id], "check failed");
    fs::write(&path, "done").unwrap();
    p.ok(&["hub", "merge", id, "--accept", &p.ticket(id)]);
    p.ok(&["check", "delete", &check]);
}

/// 関数の必須検査を実行し、依存と検査条件を個別に消去できる。
#[test]
fn function_requirements_and_clear() {
    let p = Project::new();
    let check = p.ok(&[
        "check",
        "create",
        "--target",
        "app.py#a",
        "--",
        "uv",
        "run",
        "--offline",
        "--no-project",
        "python",
        "test_a.py",
    ]);
    let dep = p.create("notes.md");
    let id = p.create("app.py#a");
    p.ok(&[
        "clause",
        "update",
        &id,
        "--depends",
        &dep,
        "--criteria",
        "first",
        "second",
        "--criteria-check",
        &check,
    ]);
    p.ok(&[
        "clause",
        "update",
        &id,
        "--clear-depends",
        "--clear-criteria",
    ]);
    let row = p.json(&["clause", "show", &id]);
    assert_eq!(row["criteria"], serde_json::json!([]));
    assert_eq!(row["criteria_checks"][0], check);
    fs::write(
        p.activate(&id).join("app.py"),
        SRC.replace("return 1", "return 2"),
    )
    .unwrap();
    p.ticket(&id);
    p.ok(&["clause", "update", &id, "--clear-criteria-checks"]);
    p.ok(&["check", "delete", &check]);
}

/// 作業場所から記録した別件を絞り込み、本文と範囲を引き継いで昇格する。
#[test]
fn finding_lifecycle() {
    let p = Project::new();
    let (source, work) = p.open("a");
    fs::remove_dir(p.root.path().join("home/findings")).unwrap();
    let id = p.at(
        &work,
        &[
            "finding", "create", "note", "--body", "reason", "--scopes", "notes.md",
        ],
        true,
    );
    assert_id(&id);
    let row = p.json(&["finding", "show", &id]);
    assert_eq!(row["from_clause"], source);
    assert_eq!(row["kind"], "issue");
    assert_eq!(row["status"], "open");
    assert_eq!(row["scopes"][0], "file:notes.md");
    p.json(&[
        "finding",
        "update",
        &id,
        "--title",
        "follow up",
        "--kind",
        "proposal",
        "--status",
        "deferred",
    ]);
    assert!(
        p.ok(&[
            "finding", "list", "--status", "deferred", "--kind", "proposal"
        ])
        .contains(&id)
    );
    assert!(p.ok(&["finding", "list", "--status", "open"]).is_empty());
    let promoted = p.ok(&["finding", "promote", &id]);
    let clause = p.json(&["clause", "show", &promoted]);
    assert_eq!(clause["status"], "stack");
    assert_eq!(clause["title"], "follow up");
    assert_eq!(clause["comments"][0]["body"], "reason");
    let row = p.json(&["finding", "show", &id]);
    assert_eq!(row["promoted_clause"], promoted);
    assert_eq!(row["status"], "accepted");
    p.ok(&["finding", "delete", &id]);
    assert!(p.json(&["finding", "list"]).as_array().unwrap().is_empty());
}

/// 作業コピーから隠した複数のテストを検証環境で実行できる。
#[test]
fn complete_hidden_tests() {
    let p = Project::new();
    let id = p.create("app.py");
    let work = p.activate(&id);
    for name in ["test_a.py", "test_b.py"] {
        p.ok(&[
            "hide",
            "set",
            name.trim_end_matches(".py"),
            name,
            "--hidden",
        ]);
        let created = p.json(&[
            "check",
            "create",
            "--target",
            "file:app.py",
            "--",
            "uv",
            "run",
            "--offline",
            "--no-project",
            "python",
            "-B",
            name,
        ]);
        let check = created["id"].as_str().unwrap();
        assert_eq!(p.json(&["check", "show", check])["command"][6], name);
        assert!(!work.join(name).exists());
    }
    fs::write(work.join("app.py"), SRC.replace("return 1", "return 2 - 1")).unwrap();
    assert_eq!(p.json(&["hub", "verify", &id])["ok"], true);
}
/// テストフォルダ全体の表示を全作業コピーで切り替える。
#[test]
fn test_directory() {
    let p = Project::with_files(&[("tests/test_a.py", SRC), ("tests/helper.py", SRC)]);
    let (_, work) = p.open("a");
    let dir = work.join("tests");
    p.ok(&["hide", "set", "tests", "tests/", "--hidden"]);
    assert!(!dir.exists());
    assert_eq!(p.ok(&["hide", "list"]), "tests hidden tests");
    assert_eq!(
        p.json(&["hide", "show", "TESTS"])["files"],
        serde_json::json!(["tests/helper.py", "tests/test_a.py"])
    );
    assert!(
        p.ok(&["base", "functions", "tests/helper.py"])
            .contains("test:tests/helper.py#a")
    );
    for scope in ["file:tests/helper.py", "file:tests/", "comment:tests/"] {
        p.reject(&["hub", "create", &p.create(scope)], "is hidden by key");
    }
    p.ok(&["unhide"]);
    for file in ["test_a.py", "helper.py"] {
        assert_eq!(fs::read_to_string(dir.join(file)).unwrap(), SRC);
    }
    p.ok(&["hide", "tests"]);
    let id = p.create("test:tests/");
    p.reject(&["hub", "create", &id], "is hidden by key");
    p.ok(&["unhide", "tests"]);
    let edit = p.activate(&id).join("tests");
    for file in ["test_a.py", "helper.py", "new.py"] {
        fs::write(edit.join(file), "assert True").unwrap();
    }
    let draft = p.ok(&["hub", "stack", &id]);
    p.activate(&id);
    p.ok(&["draft", "apply", &id, &draft]);
    p.ok(&["hub", "merge", &id, "--accept", &p.ticket(&id)]);
    assert_eq!(
        fs::read(p.export().join("tests/new.py")).unwrap(),
        b"assert True"
    );
    p.ok(&["hide", "delete", "tests"]);
    assert!(dir.join("helper.py").exists() && dir.join("test_a.py").exists());
    p.ok(&["hide", "add", "future", "future/tests/", "--hidden"]);
    p.activate(&p.create("future/"));
}
/// 文書フォルダの各ファイルを検査し、無関係な文書だけ並行編集できる。
#[test]
fn document_directory() {
    let p = Project::new();
    let id = p.create("doc:docs/");
    let dir = p.activate(&id).join("docs");
    let blocked = p.create("doc:docs/a.md");
    assert!(!p.run(&["hub", "create", &blocked]).status.success());
    p.activate(&p.create("doc:README.md"));
    fs::create_dir_all(dir.join("sub")).unwrap();
    for path in ["a.md", "sub/b.txt"] {
        fs::write(dir.join(path), "文書").unwrap();
    }
    p.ticket(&id);
    fs::write(dir.join("bad.py"), "pass").unwrap();
    p.reject(&["hub", "verify", &id], "document path");
    fs::remove_file(dir.join("bad.py")).unwrap();
    fs::write(dir.join("a.md"), [0, 1]).unwrap();
    p.reject(&["hub", "verify", &id], "binary document");
    fs::write(dir.join("a.md"), "更新").unwrap();
    p.ok(&["hub", "merge", &id, "--accept", &p.ticket(&id)]);
}
/// 対象外の文書は検査なしで承認し、ソース配下ではコメントだけを許す。
#[test]
fn comment_directory() {
    let p = Project::with_files(&[("src/app.py", SRC), ("src/sub/helper.py", SRC)]);
    let check = p.ok(&[
        "check",
        "create",
        "--target",
        "file:src/",
        "--",
        "uv",
        "run",
        "--offline",
        "--no-project",
        "python",
        "-c",
        "pass",
    ]);
    let doc = p.create("doc:README.md");
    fs::write(p.activate(&doc).join("README.md"), "説明").unwrap();
    let result = p.json(&["hub", "verify", &doc]);
    assert_eq!(result["checks"], serde_json::json!([]));
    p.ok(&[
        "hub",
        "merge",
        &doc,
        "--accept",
        result["ticket"].as_str().unwrap(),
    ]);
    let id = p.create("comment:src/");
    let src = p.activate(&id).join("src");
    for path in ["app.py", "sub/helper.py"] {
        fs::write(src.join(path), format!("# 注釈\n{SRC}")).unwrap();
    }
    assert_eq!(p.json(&["hub", "verify", &id])["checks"][0]["id"], check);
    fs::write(src.join("sub/helper.py"), SRC.replace('1', "3")).unwrap();
    p.reject(&["hub", "verify", &id], "non-comment changes");
}
/// フォルダ単位でバイナリの作成、削除、退避、復元を行う。
#[test]
fn asset_directory() {
    let p = Project::with_files(&[("assets/old", "old")]);
    let id = p.create("file:assets/");
    let dir = p.activate(&id).join("assets");
    fs::remove_file(dir.join("old")).unwrap();
    fs::write(dir.join("new"), [0, 255]).unwrap();
    let draft = p.ok(&["hub", "stack", &id]);
    p.activate(&id);
    p.ok(&["draft", "apply", &id, &draft]);
    assert!(!dir.join("old").exists());
    assert_eq!(fs::read(dir.join("new")).unwrap(), [0, 255]);
    let ticket = p.ticket(&id);
    p.ok(&["hide", "set", "tests", "tests/", "--hidden"]);
    p.ok(&["hub", "merge", &id, "--accept", &ticket]);
}
/// 予約先の通常ファイル、未対応言語だけのフォルダ、構文不正を開始前に拒否する。
#[test]
fn directory_validation() {
    let p = Project::with_files(&[
        ("docs/readme.md", "text"),
        ("src/good.py", SRC),
        ("src/broken.py", "def bad("),
    ]);
    p.reject(
        &["clause", "create", "blocked", "file:app.py/"],
        "file exists at directory path",
    );
    p.reject(
        &["clause", "create", "blocked", "comment:docs/"],
        "no supported source files",
    );
    assert!(
        !p.run(&["clause", "create", "blocked", "comment:src/"])
            .status
            .success()
    );
    p.reject(
        &["hide", "set", "app", "app.py/tests"],
        "file exists at directory path",
    );
    p.reject(&["hide", "set", "cache", ".pytest_cache/"], "ignored path");
}

/// 起動形式ごとの待受、稼働確認、停止と記録の自動復旧を検証する。
#[test]
fn web_daemon_lifecycle() {
    use serde_json::json;
    use std::io::{BufRead, BufReader};

    let p = Project::new();
    let record = p.root.path().join("global/web.json");
    let addr = |url: &str| -> std::net::SocketAddr {
        url.strip_prefix("http://")
            .unwrap()
            .strip_suffix('/')
            .unwrap()
            .parse()
            .unwrap()
    };
    let stopped = || {
        assert_eq!(p.ok(&["web", "status"]), "stopped");
        assert_eq!(p.json(&["web", "status"]), json!({"running": false}));
        assert!(!record.exists());
    };
    stopped();
    p.reject(&["web", "stop"], "web server is not running");

    for args in [&["web"][..], &["web", "start"]] {
        let mut child = p
            .command()
            .args(args)
            .args(["--port", "0", "--no-open"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut url = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut url)
            .unwrap();
        let state = http(addr(url.trim()), "/api/state", None, false, 200);
        let running = child.try_wait().unwrap().is_none();
        let status = p.ok(&["web", "status"]);
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(running);
        assert_eq!(status, "stopped");
        assert!(!record.exists());
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&state).unwrap()["read_only"],
            false
        );
    }

    let mut stale = b"{".to_vec();
    for (args, ro) in [
        (&["web", "-d"][..], false),
        (&["web", "start", "-d", "--read-only"], true),
        (&["web", "--daemon"], false),
    ] {
        // 初回は壊れた記録、以降は直前に停止したサーバーの記録を戻す。
        fs::write(&record, &stale).unwrap();
        stopped();
        fs::write(&record, &stale).unwrap();
        p.reject(&["web", "stop"], "web server is not running");
        assert!(!record.exists());
        fs::write(&record, &stale).unwrap();
        let started = p.json(&[args, &["--port", "0", "--no-open"]].concat());
        let url = started["url"].as_str().unwrap();
        let pid = started["pid"].as_u64().unwrap();
        stale = fs::read(&record).unwrap();
        let state = http(addr(url), "/api/state", None, false, 200);
        let status = p.ok(&["web", "status"]);
        let details = p.ok(&["web", "status", "--json"]);
        p.reject(
            &["web", "-d", "--port", "0", "--no-open"],
            "web server already running",
        );
        if ro {
            assert_eq!(
                p.json(&["web", "stop"]),
                json!({"ok":true,"stopped":true,"url":url,"pid":pid})
            );
        } else {
            assert_eq!(p.ok(&["web", "stop"]), format!("stopped {url} (pid {pid})"));
        }
        assert!(!record.exists());
        stopped();
        assert_eq!(
            started,
            json!({"ok":true,"running":true,"daemon":true,"url":url,"pid":pid,"read_only":ro})
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&state).unwrap()["read_only"],
            ro
        );
        assert_eq!(status, format!("running {url} pid={pid} read_only={ro}"));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&details).unwrap(),
            json!({"running":true,"pid":pid,"url":url,"read_only":ro})
        );
    }
}

/// 稼働確認が二度タイムアウトしても、保存したトークンで停止できる。
#[test]
fn web_slow_probe_retains_record() {
    use std::io::{BufRead, BufReader, Write};
    let p = Project::new();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let path = p.root.path().join("global/web.json");
    let runtime = fs::File::create(path.with_file_name("web.running.lock")).unwrap();
    runtime.lock().unwrap();
    let record = serde_json::json!({"runtime_lock":true,"addr":addr,"pid":42,"url":format!("http://{addr}/"),
        "token":"test-token","read_only":false})
    .to_string();
    fs::write(&path, &record).unwrap();
    let file = path.clone();
    let server = std::thread::spawn(move || {
        let _runtime = runtime;
        let mut stalled = Vec::new();
        for i in 0..4 {
            let (mut stream, _) = listener.accept().unwrap();
            let lines: Vec<_> = BufReader::new(&stream)
                .lines()
                .map(Result::unwrap)
                .take_while(|s| !s.is_empty())
                .collect();
            assert!(lines.iter().any(|s| s == "X-Yhub-Token: test-token"));
            if i < 2 {
                stalled.push(stream);
                continue;
            }
            if i == 3 {
                assert!(lines[0].starts_with("POST /api/shutdown "));
                fs::remove_file(&file).unwrap();
            }
            write!(stream, "HTTP/1.1 200 OK\r\n\r\n{{\"ok\":true,\"pid\":42}}").unwrap();
        }
    });
    p.reject(&["web", "status"], "status unknown");
    assert_eq!(fs::read_to_string(path).unwrap(), record);
    p.ok(&["web", "stop"]);
    server.join().unwrap();

    // 同じポートを別プロセスが使用中でも、稼働ロックが解放済みなら接続しない。
    let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut stale: serde_json::Value = serde_json::from_str(&record).unwrap();
    stale["addr"] = serde_json::json!(other.local_addr().unwrap());
    fs::write(p.root.path().join("global/web.json"), stale.to_string()).unwrap();
    assert_eq!(p.ok(&["web", "status"]), "stopped");
    other.set_nonblocking(true).unwrap();
    assert_eq!(
        other.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

/// 検査コマンド自身が停止を要求しても、検証結果を保存してから終了する。
#[test]
fn web_stop_during_verify() {
    use std::{
        io::{Read, Write},
        net::TcpStream,
        time::{Duration, Instant},
    };
    let p = Project::new();
    let id = p.create("new.txt");
    let work = p.activate(&id);
    fs::write(work.join("new.txt"), "candidate").unwrap();
    let record = p.root.path().join("global/web.json");
    let script = r#"import http.client,json,pathlib,sys,time
r=json.loads(pathlib.Path(sys.argv[1]).read_bytes())
c=http.client.HTTPConnection(r['addr'],timeout=5)
c.request('POST','/api/shutdown',headers={'X-Yhub-Client':'1','X-Yhub-Token':r['token']})
assert c.getresponse().status==200
time.sleep(0.25)
"#;
    p.ok(&[
        "check",
        "create",
        "--target",
        "new.txt",
        "--",
        "uv",
        "run",
        "--offline",
        "--no-project",
        "python",
        "-c",
        script,
        record.to_str().unwrap(),
        "test_a.py",
    ]);
    let start = ["web", "-d", "--port", "0", "--no-open"];
    p.ok(&start);
    let rec: serde_json::Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    let addr = rec["addr"].as_str().unwrap();
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let body = serde_json::json!({"action":"hub_verify","id":id}).to_string();
    write!(stream,"POST /api/action HTTP/1.1\r\nHost: {addr}\r\nX-Yhub-Client: 1\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
    // 終了時の HTTP 応答よりも、再起動後の永続状態を検証する。
    let _ = stream.read_to_end(&mut Vec::new());
    let deadline = Instant::now() + Duration::from_secs(5);
    while record.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    if record.exists() {
        let _ = p.run(&["web", "stop"]);
        panic!("shutdown failed");
    }
    p.ok(&start);
    p.ok(&["web", "stop"]);
    let state: serde_json::Value =
        serde_json::from_slice(&fs::read(p.root.path().join("home/state.json")).unwrap()).unwrap();
    let status = &state["clauses"][&id]["status"];
    assert!(status["verifying"].is_null());
    p.ok(&[
        "hub",
        "merge",
        &id,
        "--accept",
        status["verified"].as_str().unwrap(),
    ]);
    assert_eq!(fs::read(p.export().join("new.txt")).unwrap(), b"candidate");
}
