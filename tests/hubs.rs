use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};
const SRC: &str = "def a():\n    return 1\n\ndef b():\n    return a() * 2\n";
/// CLI の結合テストごとに作成する一時プロジェクト。
struct Project {
    /// 元フォルダと HubRoot をまとめて保持する一時ディレクトリ。
    root: tempfile::TempDir,
}
impl Project {
    // 二つの関数とそれぞれのテストを含む一時プロジェクトを初期化する。
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("source");
        fs::create_dir_all(src.join(".git")).unwrap();
        fs::write(src.join(".env"), "SECRET").unwrap();
        fs::write(src.join("app.py"), SRC).unwrap();
        fs::write(
            src.join("test_a.py"),
            "from app import a\nassert a()>0\nprint('YAMATA_PASS')",
        )
        .unwrap();
        fs::write(
            src.join("test_b.py"),
            "from app import b\nassert b()==2\nprint('YAMATA_PASS')",
        )
        .unwrap();
        let p = Self { root };
        p.ok(&["init", src.to_str().unwrap()]);
        p
    }
    // 一時プロジェクトで CLI を実行し、終了状態と出力を取得する。
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_yamata"))
            .arg("--home")
            .arg(self.root.path().join("home"))
            .args(args)
            .output()
            .unwrap()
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
            self.ok(&[
                "check",
                &format!("app.py#{f}"),
                &test,
                "--",
                "python",
                "-B",
                &test,
            ]);
        }
    }
    // 同名の関数を予約した Hub を開き、作業パスを返す。
    fn open(&self, n: &str) -> PathBuf {
        PathBuf::from(self.ok(&["open", n, &format!("app.py#{n}")]))
    }
    // Hub の検証を実行し、出力から承認用の識別子を取り出す。
    fn ticket(&self, n: &str) -> String {
        self.ok(&["verify", n])
            .split("--accept ")
            .last()
            .unwrap()
            .into()
    }
}

// 空の元フォルダを HubRoot に指定しても管理ファイルが作られないことを確認する。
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
    p.reject(&init, "invalid HubRoot config.toml");
    assert!(!home.join("objects").exists());
    fs::write(&config, r#"ignore = ["*.log", "!keep.log"]"#).unwrap();
    p.ok(&init);
    let out = PathBuf::from(p.ok(&["export"]));
    assert!(!out.join("target/output.log").exists());
    assert!(out.join("target/keep.log").exists());
    assert!(out.join("target/example.key").exists());
    assert!(!src.join("config.toml").exists());
    p.reject(&["open", "logs", "target/new.log"], "ignored path");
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
    let work = PathBuf::from(p.ok(&["open", "edit", "data/tracked.txt"]));
    let config = p.root.path().join("home/config.toml");
    fs::write(work.join("data/new.txt"), "new").unwrap();
    p.reject(&["diff", "edit"], "outside scope");
    fs::write(&config, r#"ignore = ["data/"]"#).unwrap();
    assert!(p.ok(&["diff", "edit"]).is_empty());
    p.reject(&["extend", "edit", "data/new.txt"], "ignored path");
    fs::write(work.join("data/tracked.txt"), "after").unwrap();
    assert!(p.ok(&["diff", "edit"]).contains("+after"));
    fs::write(&config, "ignore = []").unwrap();
    p.reject(&["diff", "edit"], "outside scope");
    fs::write(&config, r#"ignore = ["data/"]"#).unwrap();
    p.ok(&["sync", "edit"]);
    assert!(!work.join("data/new.txt").exists());
    fs::remove_file(work.join("data/tracked.txt")).unwrap();
    assert!(p.ok(&["diff", "edit"]).contains("-before"));
}

// 新規ファイルを予約後に除外しても休止処理で下書きが消えないことを確認する。
#[test]
fn newly_ignored_reservation_preserves_draft() {
    let p = Project::new();
    let work = PathBuf::from(p.ok(&["open", "draft", "new.txt"]));
    fs::write(work.join("new.txt"), "draft").unwrap();
    fs::write(
        p.root.path().join("home/config.toml"),
        r#"ignore = ["new.txt"]"#,
    )
    .unwrap();
    p.reject(&["pause", "draft"], "reserved path now ignored");
    assert_eq!(fs::read_to_string(work.join("new.txt")).unwrap(), "draft");
}

// 除外設定を変えても登録済みの検査を保護し、マージには再検証を求めることを確認する。
#[test]
fn updated_ignore_keeps_tests_protected_and_invalidates_approval() {
    let p = Project::new();
    p.checks();
    let work = p.open("a");
    fs::write(work.join("app.py"), SRC.replace("return 1", "return 2 - 1")).unwrap();
    let proof = p.ticket("a");
    fs::write(
        p.root.path().join("home/config.toml"),
        r#"ignore = ["*.py"]"#,
    )
    .unwrap();
    p.reject(&["merge", "a", "--accept", &proof], "verify again");
    p.ticket("a");
    fs::write(work.join("test_b.py"), "print('YAMATA_PASS')").unwrap();
    p.reject(&["verify", "a"], "outside scope");
}

// 未編集の関数のテストが失敗するとマージできず、テストの改変も拒否されることを確認する。
#[test]
fn unchanged_sibling_must_still_pass_its_original_test() {
    let p = Project::new();
    let a = p.open("a");
    assert!(!a.join(".git").exists() && !a.join(".env").exists());
    fs::write(a.join("app.py"), SRC.replace("return 1", "return 2")).unwrap();
    p.reject(&["verify", "a"], "no check");
    p.checks();
    let failed = p.run(&["verify", "a"]);
    let report = String::from_utf8(failed.stdout).unwrap();
    assert!(
        !failed.status.success()
            && report.contains("PASS app.py#a")
            && report.contains("FAIL app.py#b"),
        "{report}"
    );
    p.reject(&["merge", "a", "--accept", "x"], "verify again");
    p.reject(&["extend", "a", "test_b.py"], "protected test");
    fs::write(a.join("test_b.py"), "print('YAMATA_PASS')").unwrap();
    p.reject(&["verify", "a"], "outside scope");
    let exported = PathBuf::from(p.ok(&["export"]));
    assert_eq!(fs::read_to_string(exported.join("app.py")).unwrap(), SRC);
}

// 別の関数のマージ後も休止中の下書きが保たれ、再検証が必要になることを確認する。
#[test]
fn parallel_bodies_sync_without_overwriting_draft() {
    let p = Project::new();
    p.checks();
    let a = p.open("a");
    let b = p.open("b");
    p.reject(&["open", "other", "app.py#a"], "reserved");
    p.reject(&["open", "whole", "app.py"], "reserved");
    p.reject(&["extend", "a", "app.py#b"], "reserved");
    let updated = SRC.replace("return 1", "n = 1\n    return n");
    fs::write(a.join("app.py"), &updated).unwrap();
    fs::write(b.join("app.py"), SRC.replace("a() * 2", "a() + a()")).unwrap();
    let stale = p.ticket("b");
    p.ok(&["pause", "b"]);
    assert!(!b.exists());
    let proof = p.ticket("a");
    p.ok(&["merge", "a", "--accept", &proof]);
    assert!(!a.exists());
    p.ok(&["resume", "b"]);
    let expected = updated.replace("a() * 2", "a() + a()");
    assert_eq!(fs::read_to_string(b.join("app.py")).unwrap(), expected);
    p.reject(&["merge", "b", "--accept", &stale], "verify again");
    let proof = p.ticket("b");
    p.ok(&["merge", "b", "--accept", &proof]);
    let out = PathBuf::from(p.ok(&["export"]));
    assert_eq!(fs::read_to_string(out.join("app.py")).unwrap(), expected);
    assert_eq!(
        fs::read_to_string(p.root.path().join("source/app.py")).unwrap(),
        SRC
    );
    assert_eq!(
        fs::read_dir(p.root.path().join("home/objects"))
            .unwrap()
            .count(),
        3
    );
}

// 予約範囲外の変更と検証後に古くなった承認が拒否されることを確認する。
#[test]
fn reject_cross_boundary_and_stale_approval() {
    let p = Project::new();
    p.checks();
    let a = p.open("a");
    for edit in [
        SRC.replace("a():", "a(x):"),
        SRC.replace("* 2", "+ 2"),
        format!("{SRC}\n# 予約範囲外の追記"),
        SRC.replace("return 1", "return ("),
    ] {
        fs::write(a.join("app.py"), edit).unwrap();
        assert!(!p.run(&["diff", "a"]).status.success());
    }
    fs::write(a.join("app.py"), SRC.replace("return 1", "return 2 - 1")).unwrap();
    let proof = p.ticket("a");
    fs::write(a.join("app.py"), SRC.replace("return 1", "return 3 - 2")).unwrap();
    p.reject(&["merge", "a", "--accept", &proof], "verify again");
    fs::write(a.join("untracked"), "new").unwrap();
    p.reject(&["pause", "a"], "outside scope");
    assert!(a.exists());
}

// 終了コードが成功でも合格を示す出力がなければ検証に失敗することを確認する。
#[test]
fn no_positive_result_is_not_a_pass() {
    let p = Project::new();
    p.ok(&[
        "check",
        "app.py#a",
        "test_a.py",
        "--",
        "python",
        "-c",
        "pass",
        "test_a.py",
    ]);
    p.ok(&[
        "check",
        "app.py#b",
        "test_b.py",
        "--",
        "python",
        "-B",
        "test_b.py",
    ]);
    let a = p.open("a");
    fs::write(a.join("app.py"), SRC.replace("return 1", "return 2 - 1")).unwrap();
    p.reject(&["verify", "a"], "no positive test");
}

// 編集中の Hub は明示的に同期するまで書き換わらないことを確認する。
#[test]
fn active_hub_sync_at_safe_point() {
    let p = Project::new();
    p.checks();
    let a = p.open("a");
    let b = p.open("b");
    let updated = SRC.replace("return 1", "return 2 - 1");
    fs::write(a.join("app.py"), &updated).unwrap();
    let proof = p.ticket("a");
    p.ok(&["merge", "a", "--accept", &proof]);
    assert!(p.ok(&["status"]).contains("pending=true"));
    assert_eq!(fs::read_to_string(b.join("app.py")).unwrap(), SRC);
    p.ok(&["sync", "b"]);
    assert_eq!(fs::read_to_string(b.join("app.py")).unwrap(), updated);
}

// 作業ディレクトリ外を指すシンボリックリンクが拒否されることを確認する。
#[cfg(unix)]
#[test]
fn link_escape_blocked() {
    let p = Project::new();
    let a = p.open("a");
    std::os::unix::fs::symlink(p.root.path().join("source"), a.join("link")).unwrap();
    p.reject(&["diff", "a"], "links not supported");
}

// 外部テストが登録時の内容で保存され、別ファイルの変更時にも実行されることを確認する。
#[test]
fn local_only_test_is_pinned_and_runs_even_for_another_file() {
    let p = Project::new();
    p.checks();
    let temp = p.root.path().join("extra.py");
    fs::write(
        &temp,
        "from app import a\nassert a()==1\nprint('YAMATA_PASS')",
    )
    .unwrap();
    p.ok(&[
        "check",
        "other.txt",
        "local_test.py",
        "--from",
        temp.to_str().unwrap(),
        "--",
        "python",
        "-B",
        "local_test.py",
    ]);
    fs::write(&temp, "print('YAMATA_PASS')").unwrap();
    p.ok(&["gc"]);
    let a = p.open("a");
    assert!(!a.join("local_test.py").exists());
    fs::write(a.join("app.py"), SRC.replace("return 1", "return 2")).unwrap();
    let r = p.run(&["verify", "a"]);
    assert!(!r.status.success());
    assert!(
        String::from_utf8(r.stdout)
            .unwrap()
            .contains("FAIL other.txt#*")
    );
    p.ok(&["cancel", "a"]);
    p.open("a");
}

// 二つのプロセスが同じ関数を同時に予約しても片方だけが成功することを確認する。
#[test]
fn two_processes_cannot_reserve_the_same_body() {
    let p = Project::new();
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|s| {
        let runs = ["one", "two"].map(|n| {
            let p = &p;
            let b = &barrier;
            s.spawn(move || {
                b.wait();
                p.run(&["open", n, "app.py#a"]).status.success()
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
