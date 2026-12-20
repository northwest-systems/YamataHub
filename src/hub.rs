//! Serialized decisions, immutable content, disposable work directories.
//! The lock protects metadata only. No child process runs under the lock.
use crate::{
    files::{self, Ignore, Objects, Tree},
    scope::{self, Scope},
};
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use uuid::Uuid;

#[derive(Parser)]
#[command(name = "yamata", version)]
pub struct Cli {
    /// Dedicated external directory for this project
    #[arg(long)]
    home: PathBuf,
    #[command(subcommand)]
    action: Action,
}
#[derive(Subcommand)]
enum Action {
    /// Import a source tree once using the ignore rules in HOME/config.toml
    Init {
        source: PathBuf,
    },
    /// List reservable top-level function bodies
    List {
        file: String,
    },
    /// Register a trusted check for a path or path#function
    Check {
        scope: String,
        test_file: String,
        /// Pin a new local test from outside Base, only in verification copies
        #[arg(long)]
        from: Option<PathBuf>,
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// Reserve non-overlapping paths or path#function bodies
    Open {
        name: String,
        #[arg(required = true)]
        scopes: Vec<String>,
    },
    /// Explicitly extend a reservation
    Extend {
        name: String,
        scope: String,
    },
    Status,
    /// Show only the reserved code from the latest Base
    Context {
        name: String,
    },
    /// Show the exact candidate delta against the latest Base
    Diff {
        name: String,
    },
    /// Stop editing and release the work directory, retaining the draft
    Pause {
        name: String,
    },
    /// Materialize a paused draft on the current Base
    Resume {
        name: String,
    },
    /// Refresh a stopped editor's working copy
    Sync {
        name: String,
    },
    /// Run every registered check against fresh copies of the candidate
    Verify {
        name: String,
    },
    /// Accept exactly the verified candidate
    Merge {
        name: String,
        #[arg(long)]
        accept: String,
    },
    /// Export the current Base to an empty directory inside app storage
    Export,
    /// Release reservations without destroying a live draft
    Cancel {
        name: String,
    },
    /// Reclaim unreferenced content
    Gc,
}

#[derive(Serialize, Deserialize, Clone)]
struct Check {
    scope: Scope,
    test_file: String,
    extra: Option<files::Blob>,
    command: Vec<String>,
}
#[derive(Serialize, Deserialize)]
struct Hub {
    id: String,
    scopes: Vec<Scope>,
    start: Tree,
    paused: Option<Tree>,
    verified: Option<String>,
}
#[derive(Serialize, Deserialize, Default)]
struct State {
    revision: u64,
    base: Tree,
    hubs: BTreeMap<String, Hub>,
    checks: Vec<Check>,
}

struct Store {
    root: PathBuf,
    objects: Objects,
    ignore: Ignore,
    _lock: fs::File,
    state: State,
}

// 読み込んだバイト列を UTF-8 の文字列に変換する。
fn text(data: Vec<u8>) -> Result<String> {
    Ok(String::from_utf8(data)?)
}

impl Store {
    // プロジェクトをロックし、保存状態とオブジェクトの格納先を確認する。
    fn load(root: PathBuf) -> Result<Self> {
        files::directory(&root)?;
        ensure!(root.join("state.json").is_file(), "missing project state");
        let lock = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.join("lock"))?;
        lock.try_lock().context("busy project")?;
        let state: State = serde_json::from_slice(&fs::read(root.join("state.json"))?)?;
        for hub in state.hubs.values() {
            Uuid::parse_str(&hub.id).context("invalid work directory id")?;
        }
        let objects = Objects(root.join("objects"));
        files::directory(&objects.0)?;
        Ok(Self {
            ignore: Ignore::load(&root)?,
            root,
            objects,
            state,
            _lock: lock,
        })
    }
    // 現在のプロジェクト状態を state.json に保存する。
    fn save(&self) -> Result<()> {
        files::atomic(
            &self.root.join("state.json"),
            &serde_json::to_vec(&self.state)?,
        )
    }
    // 指定された名前の Hub を取得する。
    fn hub(&self, n: &str) -> Result<&Hub> {
        self.state.hubs.get(n).context("unknown Hub")
    }
    // Hub 固有の識別子から作業ディレクトリのパスを組み立てる。
    fn work(&self, n: &str) -> Result<PathBuf> {
        Ok(self.root.join(format!("work-{}", self.hub(n)?.id)))
    }
    // 編集対象の指定を検査し、関数指定の場合は Base にその関数があることを確認する。
    fn validate(&self, s: &Scope) -> Result<()> {
        ensure!(
            !self.ignore.excluded(&s.file, false, &self.state.base),
            "ignored path: {}",
            s.file
        );
        if let Some(f) = &s.function {
            let b = self.state.base.get(&s.file).context("unknown file")?;
            ensure!(
                scope::bodies(&s.file, &text(self.objects.get(b)?)?)?.contains_key(f),
                "unknown function {f}"
            );
        }
        Ok(())
    }
    // 既存の予約や保護されたテストとの競合を確認し、編集範囲を追加する。
    fn reserve(&mut self, n: &str, s: Scope) -> Result<()> {
        self.validate(&s)?;
        for (name, h) in &self.state.hubs {
            for existing in &h.scopes {
                ensure!(!existing.conflicts(&s), "scope reserved by {name}");
            }
        }
        ensure!(
            !self
                .state
                .checks
                .iter()
                .any(|c| c.test_file.eq_ignore_ascii_case(&s.file)),
            "protected test"
        );
        let h = self.state.hubs.get_mut(n).context("unknown Hub")?;
        ensure!(h.start == self.state.base, "sync before extending");
        h.scopes.push(s);
        h.verified = None;
        Ok(())
    }

    // 開始時との差分が予約範囲に収まることを確認し、最新の Base に反映する。
    fn project(&self, h: &Hub, draft: &Tree, base: &Tree) -> Result<Tree> {
        for scope in &h.scopes {
            ensure!(
                !self.ignore.excluded(&scope.file, false, &h.start),
                "reserved path now ignored: {}",
                scope.file
            );
        }
        let mut merged = base.clone();
        for p in h.start.keys().chain(draft.keys()).collect::<BTreeSet<_>>() {
            let a = h.start.get(p);
            let b = draft.get(p);
            if a == b {
                continue;
            }
            let scopes: Vec<_> = h.scopes.iter().filter(|s| &s.file == p).collect();
            ensure!(!scopes.is_empty(), "outside scope: {p}");
            if scopes[0].function.is_none() {
                ensure!(a == base.get(p), "both edited {p}");
                if let Some(blob) = b {
                    merged.insert(p.clone(), blob.clone());
                } else {
                    merged.remove(p);
                }
            } else {
                let names: Vec<_> = scopes
                    .iter()
                    .filter_map(|s| s.function.as_deref())
                    .collect();
                let old = a.context("missing original")?;
                let new = b.context("cannot remove scoped file")?;
                ensure!(
                    old.executable == new.executable,
                    "mode change outside scope"
                );
                let live = base.get(p).context("file deleted")?;
                let result = scope::integrate(
                    p,
                    &names,
                    &text(self.objects.get(old)?)?,
                    &text(self.objects.get(new)?)?,
                    &text(self.objects.get(live)?)?,
                )?;
                merged.insert(
                    p.clone(),
                    self.objects.put(result.as_bytes(), live.executable)?,
                );
            }
        }
        Ok(merged)
    }
    // 保存中または編集中の下書きから最新の Base に対するマージ候補を作る。
    fn candidate(&self, n: &str) -> Result<Tree> {
        let h = self.hub(n)?;
        let draft = if let Some(t) = &h.paused {
            t.clone()
        } else {
            self.objects
                .scan(&self.work(n)?, true, &self.ignore, &h.start)?
        };
        self.project(h, &draft, &self.state.base)
    }
    // Base の版、Hub、予約範囲、検査、除外設定とマージ候補から承認用の識別子を作る。
    fn ticket(&self, n: &str, t: &Tree) -> Result<String> {
        let h = self.hub(n)?;
        Ok(files::digest(&serde_json::to_vec(&(
            self.state.revision,
            &h.id,
            &h.scopes,
            &self.state.checks,
            &self.ignore.patterns,
            t,
        ))?))
    }
    // 下書きの保存後に作業ディレクトリを回収し、Hub を休止する。
    fn pause(&mut self, n: &str) -> Result<()> {
        ensure!(self.hub(n)?.paused.is_none(), "already paused");
        let path = self.work(n)?;
        let hub = self.hub(n)?;
        let draft = self.objects.scan(&path, true, &self.ignore, &hub.start)?;
        let projected = self.project(hub, &draft, &self.state.base)?;
        ensure!(
            draft == self.objects.scan(&path, false, &self.ignore, &hub.start)?,
            "files changed during pause"
        );
        let h = self.state.hubs.get_mut(n).unwrap();
        h.paused = Some(projected);
        h.start = self.state.base.clone();
        self.save()?;
        fs::remove_dir_all(path)?;
        Ok(())
    }
    // 休止中の下書きを作業ディレクトリに復元し、編集を再開する。
    fn resume(&mut self, n: &str) -> Result<()> {
        let path = self.work(n)?;
        let h = self.state.hubs.get_mut(n).context("unknown Hub")?;
        let t = h.paused.take().context("already active")?;
        let tmp = tempfile::tempdir_in(&self.root)?;
        self.objects.checkout(&t, tmp.path())?;
        ensure!(
            self.objects.scan(tmp.path(), false, &self.ignore, &t)? == t,
            "checkout mismatch"
        );
        ensure!(
            !path.try_exists()?,
            "existing work directory must be recovered first"
        );
        fs::rename(tmp.path(), &path)?;
        self.save()?;
        println!("{}", path.display());
        Ok(())
    }
    // 承認された検証済みの候補を Base に取り込み、休止中の Hub を同期する。
    fn merge(&mut self, n: &str, accept: &str) -> Result<()> {
        let candidate = self.candidate(n)?;
        let h = self.hub(n)?;
        ensure!(
            h.verified.as_deref() == Some(accept) && self.ticket(n, &candidate)? == accept,
            "verify again; candidate or checks changed"
        );
        let work = self.work(n)?;
        let cleanup = h.paused.is_none();
        let mut rebased = Vec::new();
        for (name, other) in &self.state.hubs {
            if name == n {
                continue;
            }
            if let Some(t) = &other.paused {
                rebased.push((name.clone(), self.project(other, t, &candidate)?));
            } else {
                println!("{name}: sync pending until safe point");
            }
        }
        for (name, t) in rebased {
            let other = self.state.hubs.get_mut(&name).unwrap();
            other.paused = Some(t);
            other.start = candidate.clone();
        }
        self.state.hubs.remove(n);
        self.state.base = candidate;
        self.state.revision += 1;
        for h in self.state.hubs.values_mut() {
            h.verified = None;
        }
        self.save()?;
        if cleanup && let Err(e) = fs::remove_dir_all(&work) {
            eprintln!("merged; cleanup pending {work:?}: {e}");
        }
        self.gc()
    }
    // Base、Hub、追加テストのいずれからも参照されないオブジェクトを削除する。
    fn gc(&self) -> Result<()> {
        let mut used = BTreeSet::new();
        for tree in std::iter::once(&self.state.base).chain(
            self.state
                .hubs
                .values()
                .flat_map(|h| std::iter::once(&h.start).chain(h.paused.iter())),
        ) {
            used.extend(tree.values().map(|b| b.hash.clone()));
        }
        used.extend(
            self.state
                .checks
                .iter()
                .filter_map(|c| c.extra.as_ref().map(|b| b.hash.clone())),
        );
        for e in fs::read_dir(&self.objects.0)? {
            let e = e?;
            let key = e.file_name().to_string_lossy().into_owned();
            if key.len() == 64 && key.bytes().all(|c| c.is_ascii_hexdigit()) && !used.contains(&key)
            {
                fs::remove_file(e.path())?;
            }
        }
        Ok(())
    }
    // Base とマージ候補の変更ファイルを列挙し、テキストの行差分を表示する。
    fn diff(&self, t: &Tree) -> Result<()> {
        let base = &self.state.base;
        for p in base.keys().chain(t.keys()).collect::<BTreeSet<_>>() {
            if base.get(p) == t.get(p) {
                continue;
            }
            println!("{p}: {:?} => {:?}", base.get(p), t.get(p));
            let bytes = |tree: &Tree| -> Result<Vec<u8>> {
                Ok(tree
                    .get(p)
                    .map(|b| self.objects.get(b))
                    .transpose()?
                    .unwrap_or_default())
            };
            if let (Ok(a), Ok(b)) = (
                String::from_utf8(bytes(base)?),
                String::from_utf8(bytes(t)?),
            ) {
                print!(
                    "{}",
                    similar::TextDiff::from_lines(&a, &b)
                        .unified_diff()
                        .header(p, p)
                );
            }
        }
        Ok(())
    }
}

// 登録済みの全検査を個別のコピーで実行し、合格した候補の承認用識別子を記録する。
fn verify(mut store: Store, n: &str) -> Result<()> {
    let tree = store.candidate(n)?;
    ensure!(tree != store.state.base, "no changes");
    let hub = store.hub(n)?;
    let checks = store.state.checks.clone();
    for s in &hub.scopes {
        let mut required = vec![s.clone()];
        // Siblings can be affected even when their bytes did not change.
        if s.function.is_some() {
            let source = text(store.objects.get(&store.state.base[&s.file])?)?;
            required = scope::bodies(&s.file, &source)?
                .into_keys()
                .map(|f| Scope {
                    file: s.file.clone(),
                    function: Some(f),
                })
                .collect();
        }
        for target in required {
            ensure!(
                checks.iter().any(|c| c.scope == target),
                "no check for {:?}",
                target
            );
        }
    }
    let ticket = store.ticket(n, &tree)?;
    store.state.hubs.get_mut(n).unwrap().verified = None;
    store.save()?;
    let home = store.root.clone();
    let ignore = store.ignore.clone();
    drop(store);
    let mut failed = false;
    for check in &checks {
        // Materialize only one candidate at a time. Pin the object set
        // during checkout, then let other Hubs proceed while tests run.
        let dir = tempfile::tempdir_in(&home)?;
        let mut test_tree = tree.clone();
        if let Some(blob) = &check.extra {
            ensure!(
                test_tree
                    .insert(check.test_file.clone(), blob.clone())
                    .is_none(),
                "test collision"
            );
        }
        {
            let current = Store::load(home.clone())?;
            ensure!(
                current.ticket(n, &tree)? == ticket,
                "inputs changed during checks"
            );
            ensure!(
                tree.get(&check.test_file) == current.state.base.get(&check.test_file),
                "test changed"
            );
            current.objects.checkout(&test_tree, dir.path())?;
        }
        let mut cmd = Command::new(&check.command[0]);
        cmd.env_remove("PYTHONOPTIMIZE");
        cmd.args(&check.command[1..]).current_dir(dir.path());
        for (key, _) in std::env::vars_os() {
            if key
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("GIT_")
            {
                cmd.env_remove(key);
            }
        }
        let result = cmd
            .output()
            .with_context(|| format!("cannot run {:?}", check.command))?;
        let stdout = String::from_utf8_lossy(&result.stdout);
        let passed = result.status.success()
            && stdout.lines().any(|line| line == "YAMATA_PASS")
            && Objects(home.join("objects")).scan(dir.path(), false, &ignore, &test_tree)?
                == test_tree;
        let label = if passed { "PASS" } else { "FAIL" };
        println!(
            "{label} {}#{} ({})",
            check.scope.file,
            check.scope.function.as_deref().unwrap_or("*"),
            check.test_file
        );
        if !passed {
            eprintln!("{stdout}{}", String::from_utf8_lossy(&result.stderr));
            failed = true;
        }
    }
    ensure!(
        !failed,
        "check failed, no positive test result, or files changed during verification"
    );
    let mut store = Store::load(home)?;
    let current = store.candidate(n)?;
    ensure!(
        store.ticket(n, &current)? == ticket,
        "changed during verification"
    );
    store.state.hubs.get_mut(n).unwrap().verified = Some(ticket.clone());
    store.save()?;
    store.diff(&tree)?;
    println!("--accept {ticket}");
    Ok(())
}

// 元のディレクトリから初期の Base を作り、外部の保存先に記録する。
fn init(home: &Path, source: &Path) -> Result<()> {
    files::directory(source)?;
    let src = source.canonicalize()?;
    let parent = home.parent().context("provide a new directory")?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    let parent = parent.canonicalize()?;
    ensure!(!parent.starts_with(&src), "home must be outside source");
    for p in parent.ancestors() {
        ensure!(
            !p.join(".git").is_file() && !p.join(".git/HEAD").try_exists()?,
            "home inside Git project"
        );
    }
    let dir = parent.join(home.file_name().context("invalid home")?);
    if dir.try_exists()? {
        files::directory(&dir)?;
        ensure!(dir.canonicalize()? != src, "home must be outside source");
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            ensure!(
                entry.file_name() == "config.toml" && entry.file_type()?.is_file(),
                "home must be empty or contain only config.toml"
            );
        }
    } else {
        fs::create_dir(&dir)?;
    }
    let ignore = Ignore::load(&dir)?;
    let objects = Objects(dir.join("objects"));
    fs::create_dir(&objects.0)?;
    let base = objects.scan(&src, true, &ignore, &Tree::new())?;
    let state = State {
        base,
        ..State::default()
    };
    files::atomic(&dir.join("state.json"), &serde_json::to_vec(&state)?)
}

/// コマンドライン引数を解析し、指定された操作を実行する。
pub fn run() -> Result<()> {
    let Cli { home, action } = Cli::parse();
    if let Action::Init { source } = action {
        return init(&home, &source);
    }
    let mut store = Store::load(home)?;
    match action {
        Action::Init { .. } => unreachable!(),
        Action::List { file } => {
            let b = store.state.base.get(&file).context("unknown file")?;
            for name in scope::bodies(&file, &text(store.objects.get(b)?)?)?.keys() {
                println!("{file}#{name}");
            }
        }
        Action::Check {
            scope,
            test_file,
            from,
            command,
        } => {
            let scope = Scope::parse(&scope)?;
            store.validate(&scope)?;
            files::valid_path(&test_file)?;
            ensure!(
                !store.ignore.excluded(&test_file, false, &store.state.base),
                "ignored path: {test_file}"
            );
            let extra = if let Some(path) = from {
                ensure!(
                    !store.state.base.contains_key(&test_file),
                    "cannot replace a Base test"
                );
                Some(store.objects.put(&fs::read(path)?, false)?)
            } else {
                ensure!(
                    store.state.base.contains_key(&test_file),
                    "test must exist in Base or use --from"
                );
                None
            };
            ensure!(
                !store.state.hubs.values().any(|h| h
                    .scopes
                    .iter()
                    .any(|s| s.file.eq_ignore_ascii_case(&test_file))),
                "test already writable"
            );
            ensure!(
                command.iter().any(|arg| arg == &test_file),
                "pass the registered test path to the runner"
            );
            ensure!(
                !store
                    .state
                    .checks
                    .iter()
                    .any(|c| c.scope == scope && c.test_file == test_file),
                "test already registered"
            );
            store.state.checks.push(Check {
                scope,
                extra,
                test_file,
                command,
            });
            for h in store.state.hubs.values_mut() {
                h.verified = None
            }
            store.save()?;
        }
        Action::Open { name, scopes } => {
            ensure!(!store.state.hubs.contains_key(&name), "duplicate Hub");
            let base = store.state.base.clone();
            store.state.hubs.insert(
                name.clone(),
                Hub {
                    id: Uuid::new_v4().to_string(),
                    scopes: vec![],
                    start: base.clone(),
                    paused: Some(base),
                    verified: None,
                },
            );
            for s in scopes {
                store.reserve(&name, Scope::parse(&s)?)?;
            }
            store.resume(&name)?;
        }
        Action::Extend { name, scope } => {
            store.reserve(&name, Scope::parse(&scope)?)?;
            store.save()?;
        }
        Action::Status => {
            println!("Base revision {}", store.state.revision);
            for (name, h) in &store.state.hubs {
                let state = if h.paused.is_some() {
                    "paused".to_string()
                } else {
                    store.work(name)?.display().to_string()
                };
                println!(
                    "{name} {state} {:?} pending={}",
                    h.scopes,
                    h.start != store.state.base
                );
            }
        }
        Action::Context { name } => {
            for s in &store.hub(&name)?.scopes {
                if let Some(b) = store.state.base.get(&s.file) {
                    let src = text(store.objects.get(b)?)?;
                    let span = if let Some(f) = &s.function {
                        scope::bodies(&s.file, &src)?[f].clone()
                    } else {
                        0..src.len()
                    };
                    println!(
                        "{}#{}\n{}",
                        s.file,
                        s.function.as_deref().unwrap_or("*"),
                        &src[span]
                    );
                }
            }
        }
        Action::Diff { name } => store.diff(&store.candidate(&name)?)?,
        Action::Pause { name } => store.pause(&name)?,
        Action::Resume { name } => store.resume(&name)?,
        Action::Sync { name } => {
            store.pause(&name)?;
            store.resume(&name)?;
        }
        Action::Verify { name } => verify(store, &name)?,
        Action::Merge { name, accept } => store.merge(&name, &accept)?,
        Action::Cancel { name } => {
            let h = store.hub(&name)?;
            let dest = store.root.join(format!("saved-{}", Uuid::new_v4()));
            if let Some(t) = &h.paused {
                fs::create_dir(&dest)?;
                store.objects.checkout(t, &dest)?;
                ensure!(
                    store.objects.scan(&dest, false, &store.ignore, t)? == *t,
                    "checkout mismatch"
                );
            } else {
                fs::rename(store.work(&name)?, &dest)?;
            }
            store.state.hubs.remove(&name);
            store.save()?;
            println!("saved {}", dest.display());
        }
        Action::Gc => store.gc()?,
        Action::Export => {
            let dest = store.root.join(format!("export-{}", Uuid::new_v4()));
            fs::create_dir(&dest)?;
            store.objects.checkout(&store.state.base, &dest)?;
            println!("{}", dest.display());
        }
    }
    Ok(())
}
