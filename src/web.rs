//! ローカルブラウザから共通の管理処理を呼び出す。
use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{IpAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// ループバックで待ち受け、既定のブラウザを開く。
pub(super) fn run_server(
    host: &str,
    port: u16,
    no_open: bool,
    initial: Option<PathBuf>,
    ro: bool,
) -> Result<()> {
    let ip = if host == "localhost" {
        "127.0.0.1"
    } else {
        host
    }
    .parse::<IpAddr>();
    ensure!(
        ip.as_ref().is_ok_and(IpAddr::is_loopback),
        "web server binds to loopback only"
    );
    let listener = TcpListener::bind((ip?, port))?;
    let url = format!("http://{}/", listener.local_addr()?);
    println!("{url}");
    if !no_open {
        let opener = if cfg!(windows) {
            "explorer"
        } else if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        if let Err(e) = Command::new(opener).arg(url).spawn() {
            eprintln!("{e}")
        }
    }
    serve_on(listener, initial, ro, Arc::new(AtomicBool::new(false)))
}
/// 停止フラグが立つまで接続を受け付ける。
pub fn serve_on(
    listener: TcpListener,
    initial_home: Option<PathBuf>,
    ro: bool,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    ensure!(
        listener.local_addr()?.ip().is_loopback(),
        "web server binds to loopback only"
    );
    listener.set_nonblocking(true)?;
    while !stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let initial = initial_home.clone();
                std::thread::spawn(move || {
                    let (status, body) = route(&stream, initial, ro).unwrap_or_else(|e| {
                        let value = e
                            .downcast_ref::<Value>()
                            .cloned()
                            .unwrap_or_else(|| json!({"ok":false,"error":e.to_string()}));
                        ("400 Bad Request", value.to_string())
                    });
                    let mime = if body.starts_with('<') {
                        "text/html; charset=utf-8"
                    } else {
                        "application/json"
                    };
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(15))
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
/// クエリの符号化を復元する。
fn decode(s: &str) -> Result<String> {
    let mut bytes = s.bytes();
    let mut out = vec![];
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'+' => b' ',
            b'%' => {
                let mut pair = [0; 2];
                for v in &mut pair {
                    *v = bytes.next().context("invalid escape")?
                }
                u8::from_str_radix(std::str::from_utf8(&pair)?, 16)?
            }
            _ => b,
        })
    }
    Ok(String::from_utf8(out)?)
}
/// ヘッダーを検査し、一接続につき一件処理する。
fn route(stream: &TcpStream, initial: Option<PathBuf>, ro: bool) -> Result<(&'static str, String)> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut input = BufReader::new(stream.take(8 * 1024 * 1024));
    let mut first = String::new();
    input.read_line(&mut first)?;
    let mut parts = first.split_whitespace();
    let method = parts.next().context("missing method")?;
    let uri = parts.next().context("missing URI")?;
    let (path, query) = uri.split_once('?').unwrap_or((uri, ""));
    let mut client = false;
    let mut length = 0;
    let mut local = true;
    for line in input.by_ref().lines() {
        let line = line?;
        if line.is_empty() {
            break;
        }
        let (key, v) = line.split_once(':').context("invalid header")?;
        let v = v.trim();
        match key.to_ascii_lowercase().as_str() {
            "x-yhub-client" => client = v == "1",
            "content-length" => length = v.parse::<usize>()?,
            "host" => {
                local = v == stream.local_addr()?.to_string()
                    || v == format!("localhost:{}", stream.local_addr()?.port())
                    || matches!(v, "localhost" | "127.0.0.1")
            }
            _ => (),
        }
    }
    if !local || method == "POST" && (ro || !client) {
        return Ok((
            "403 Forbidden",
            json!({"ok":false,"error":if ro{"read-only mode"}else{"forbidden"}}).to_string(),
        ));
    }
    let value = match (method, path) {
        ("GET", "/") => return Ok(("200 OK", include_str!("web_ui.html").into())),
        ("GET", "/api/state") => {
            let home = query
                .split('&')
                .find_map(|p| p.strip_prefix("home="))
                .filter(|s| !s.is_empty())
                .map(decode)
                .transpose()?
                .map(PathBuf::from)
                .or(initial);
            snapshot(home, ro)?
        }
        ("POST", "/api/action") => {
            ensure!(length <= 8 * 1024 * 1024, "request too large");
            let mut bytes = vec![0; length];
            input.read_exact(&mut bytes)?;
            let v: Value = serde_json::from_slice(&bytes)?;
            let (home, result) = action(&v, initial)?;
            json!({"ok":true,"result":result,"state":snapshot(Some(home),ro)?})
        }
        _ => return Ok(("404 Not Found", "{}".into())),
    };
    Ok(("200 OK", value.to_string()))
}
/// 選択した管理領域をロックして開く。
fn open(home: PathBuf) -> Result<Core> {
    let (lock, state) = Core::locked_state(&home)?;
    Core::load(home, lock, state)
}
/// 登録一覧に明示指定の管理領域を加える。
fn snapshot(home: Option<PathBuf>, ro: bool) -> Result<Value> {
    let mut list = BTreeMap::new();
    if let Ok(dir) = global_dir() {
        if dir.join("projects.json").exists() {
            let lock = fs::File::open(dir.join("lock"))?;
            lock.lock_shared()?;
            for (source, path) in projects(&dir)? {
                list.insert(path, PathBuf::from(source));
            }
        }
    }
    let mut project = Value::Null;
    if let Some(path) = home {
        let core = open(path.clone())?;
        list.insert(path, core.state.source.clone().unwrap_or_default());
        project = core.snapshot()?;
    }
    let rows: Vec<_> = list
        .iter()
        .map(|(home, source)| {
            let name = source.file_name().unwrap_or_default().to_string_lossy();
            json!({"home":home,"source":source,"name":name})
        })
        .collect();
    Ok(json!({"version":crate::version(),"read_only":ro,"projects":rows,"project":project}))
}
/// スコープを再入力可能な文字列にそろえる。
fn names(scopes: &[Scope]) -> Vec<String> {
    scopes.iter().map(ToString::to_string).collect()
}
/// 前後の行番号と増減をファイルごとに集計する。
fn diff(file: &str, old: Option<&[u8]>, new: Option<&[u8]>, matched: Vec<String>) -> Value {
    use similar::{ChangeTag, TextDiff};
    let mut status = if old.is_none() {
        "added"
    } else if new.is_none() {
        "deleted"
    } else {
        "modified"
    };
    let mut lines = vec![];
    let (mut added, mut removed) = (0, 0);
    match (
        std::str::from_utf8(old.unwrap_or_default()),
        std::str::from_utf8(new.unwrap_or_default()),
    ) {
        (Ok(a), Ok(b)) if !a.contains('\0') && !b.contains('\0') => {
            for change in TextDiff::from_lines(a, b).iter_all_changes() {
                let tag = match change.tag() {
                    ChangeTag::Insert => {
                        added += 1;
                        "add"
                    }
                    ChangeTag::Delete => {
                        removed += 1;
                        "del"
                    }
                    _ => "context",
                };
                lines.push(json!({"tag":tag,"old_ln":change.old_index().map(|i|i+1),"new_ln":change.new_index().map(|i|i+1),"text":change.value().trim_end_matches(['\r','\n'])}))
            }
        }
        _ => status = "binary",
    }
    json!({"file":file,"matched_scopes":matched,"status":status,"added":added,"removed":removed,"lines":lines})
}
impl Core {
    /// 保存済みの内容を読み、存在しない側は空欄にする。
    fn bytes(&self, b: Option<&Blob>) -> Result<Option<Vec<u8>>> {
        b.map(|b| self.objects.get(b)).transpose()
    }
    /// 開始前の制約と版ごとの差分を作業単位に添える。
    fn review(&self, id: &str, c: &ClauseState) -> Result<Value> {
        let mut row = self.clause_json(id)?;
        if !matches!(c.status, Active { .. }) {
            row["pending"] = json!(false);
            row["verified"] = Value::Null;
        }
        row["scopes"] = json!(names(&c.scopes));
        row["depends"] = json!(c.depends);
        let mut blockers = vec![];
        let mut context = vec![];
        let mut work = vec![];
        let mut diffs = vec![];
        let checks: Vec<_> = self
            .state
            .checks
            .values()
            .filter(|check| check.matches(c))
            .map(|check| &check.id)
            .collect();
        for s in &c.scopes {
            for (p, b) in &self.base {
                if !s.matches_file(p) {
                    continue;
                }
                if let Ok(code) = self.objects.text(b) {
                    let excerpt = if let Some(symbol) = &s.symbol {
                        let Some(range) =
                            s.elements(&code).ok().and_then(|m| m.get(symbol).cloned())
                        else {
                            continue;
                        };
                        &code[range]
                    } else {
                        &code
                    };
                    context.push(
                        json!({"label":if s.is_dir(){p.clone()}else{s.to_string()},"code":excerpt}),
                    )
                }
            }
        }
        let pair = match &c.status {
            Stack => {
                for dep in &c.depends {
                    if !matches!(self.clause(dep)?.status, Merged { .. }) {
                        blockers.push(format!("前提待ち: {dep}"))
                    }
                }
                for s in &c.scopes {
                    if let Some(key) =
                        Self::is_path_hidden(&self.state.hides, s.file.trim_end_matches('/'))
                    {
                        blockers.push(format!("秘匿中 (key: {key}): unhide が必要"))
                    }
                    if let Some(other) = self.conflict(id, std::slice::from_ref(s)) {
                        blockers.push(format!("スコープ競合: {s} ({other})"))
                    }
                    if let Err(e) = self.validate(s) {
                        blockers.push(format!("予約不可: {s} ({e})"))
                    }
                }
                if self.work(id).exists() {
                    blockers.push("作業フォルダが既に存在します".into())
                }
                None
            }
            Active { start, .. } => {
                row["start_revision"] = json!(
                    self.state
                        .history
                        .iter()
                        .rev()
                        .find(|h| h.tree == *start)
                        .map(|h| h.revision)
                );
                let before = self.start(id)?;
                match self.scan_work(id, &before, false) {
                    Ok(after) => {
                        for p in self
                            .base
                            .keys()
                            .chain(after.keys())
                            .collect::<BTreeSet<_>>()
                        {
                            let key = Self::is_path_hidden(&self.state.hides, p);
                            let role = if key.is_some() {
                                "hidden"
                            } else if c.scopes.iter().any(|s| s.matches_file(p)) {
                                "editable"
                            } else {
                                "readonly"
                            };
                            work.push(json!({"file":p,"role":role,"hidden_by":key}))
                        }
                        Some((before, after))
                    }
                    Err(e) => {
                        row["error"] = json!(e.to_string());
                        None
                    }
                }
            }
            Merged { revision } => {
                row["revision"] = json!(revision);
                let h = &self.state.history;
                let i = h
                    .iter()
                    .position(|h| h.revision == *revision)
                    .context("missing revision")?;
                ensure!(i > 0, "missing previous revision");
                match (self.trees.get(&h[i - 1].tree), self.trees.get(&h[i].tree)) {
                    (Ok(before), Ok(after)) => Some((before, after)),
                    (Err(e), _) | (_, Err(e)) => {
                        row["error"] = json!(format!("過去の版を取得できません: {e}"));
                        None
                    }
                }
            }
        };
        if let Some((before, after)) = pair {
            for p in before.keys().chain(after.keys()).collect::<BTreeSet<_>>() {
                if before.get(p) == after.get(p) {
                    continue;
                }
                let new = if matches!(c.status, Active { .. }) && after.contains_key(p) {
                    Some(fs::read(self.work(id).join(p))?)
                } else {
                    self.bytes(after.get(p))?
                };
                diffs.push(diff(
                    p,
                    self.bytes(before.get(p))?.as_deref(),
                    new.as_deref(),
                    c.scopes
                        .iter()
                        .filter(|s| s.matches_file(p))
                        .map(ToString::to_string)
                        .collect(),
                ))
            }
        }
        row["blockers"] = json!(blockers);
        row["matching_checks"] = json!(checks);
        row["context_blocks"] = json!(context);
        row["work_files"] = json!(work);
        row["diffs"] = json!(diffs);
        Ok(row)
    }
    /// 最新の管理状態と退避差分を読み取る。
    fn snapshot(&self) -> Result<Value> {
        let state = &self.state;
        let mut functions = BTreeMap::new();
        for (p, b) in &self.base {
            if let Ok(map) = self.objects.text(b).and_then(|s| scope::bodies(p, &s)) {
                functions.insert(
                    p,
                    map.keys()
                        .map(|n| format!("{}:{p}#{n}", function_kind(p).prefix()))
                        .collect::<Vec<_>>(),
                );
            }
        }
        let mut findings = vec![];
        for entry in fs::read_dir(self.root.join("findings"))? {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "toml") {
                findings.push(
                    self.finding(
                        path.file_stem()
                            .unwrap()
                            .to_str()
                            .context("invalid finding")?,
                    )?,
                )
            }
        }
        let mut drafts = vec![];
        for d in self.drafts()? {
            let mut diffs = vec![];
            for change in &d.changes {
                diffs.push(match change {
                    Symbol {
                        file,
                        kind,
                        symbol,
                        old_body,
                        new_body,
                    } => diff(
                        file,
                        Some(old_body.as_bytes()),
                        Some(new_body.as_bytes()),
                        vec![format!("{}:{file}#{symbol}", kind.prefix())],
                    ),
                    Whole {
                        file,
                        kind,
                        old,
                        new,
                    } => diff(
                        file,
                        self.bytes(old.as_ref())?.as_deref(),
                        self.bytes(new.as_ref())?.as_deref(),
                        vec![format!("{}:{file}", kind.prefix())],
                    ),
                })
            }
            drafts.push(json!({"id":d.id,"clause_id":d.clause_id,"note":d.note,"diffs":diffs}))
        }
        let clauses = state
            .clauses
            .iter()
            .map(|(id, c)| self.review(id, c))
            .collect::<Result<Vec<_>>>()?;
        let mut history = Vec::new();
        for h in &state.history {
            let title = match &h.clause {
                Some(id) => self.doc(id)?.title,
                None => "初期版".into(),
            };
            history
                .push(json!({"revision":h.revision,"tree":h.tree,"clause":h.clause,"title":title}));
        }
        let checks:Vec<_>=state.checks.values().map(|c|{
            json!({"id":c.id,"targets":names(&c.targets),"expect":c.expect,"command":c.command})
        }).collect();
        let hides: Vec<_> = state.hides.values().map(|r| self.hide_row(r)).collect();
        Ok(json!({
            "home":self.root,"source":state.source,"revision":state.revision,"base":state.base,
            "files":self.base.keys().collect::<Vec<_>>(),"functions":functions,
            "history":history,"clauses":clauses,"drafts":drafts,
            "findings":findings,"checks":checks,"hides":hides
        }))
    }
}
/// 受け取った操作をCLIと共通の検査・更新処理へ渡す。
fn action(v: &Value, initial: Option<PathBuf>) -> Result<(PathBuf, Value)> {
    let opt = |key: &str| v[key].as_str().map(str::to_owned);
    let required = |k: &str| opt(k).with_context(|| format!("missing {k}"));
    let list = |k: &str| -> Result<Vec<String>> {
        if v[k].is_null() {
            Ok(vec![])
        } else {
            Ok(serde_json::from_value(v[k].clone())?)
        }
    };
    let name = required("action")?;
    if name == "init_project" {
        let source = PathBuf::from(required("source")?);
        init(None, source.clone())?;
        return Ok((resolve_home(None, &source.canonicalize()?)?.0, json!({})));
    }
    let home = opt("home")
        .map(PathBuf::from)
        .or(initial)
        .context("missing home")?;
    let mut core = open(home.clone())?;
    let mut result = json!({});
    let id = || required("id");
    let clause = || required("clause_id");
    let scopes = || list("scopes");
    let requirements = || -> Result<Requirements> {
        Ok(Requirements {
            depends: list("depends")?,
            criteria: list("criteria")?,
            criteria_checks: list("criteria_checks")?,
        })
    };
    let empty = |k: &str| v[k].as_array().is_some_and(Vec::is_empty);
    match name.as_str() {
        "clause_create" => {
            ensure!(!scopes()?.is_empty(), "missing scopes");
            result = json!({"id":core.create_clause(required("title")?,scopes()?,requirements()?,String::new())?})
        }
        "clause_update" => {
            let clause_id = id()?;
            let mut scopes = scopes()?;
            if scopes == names(&core.clause(&clause_id)?.scopes) {
                scopes.clear()
            }
            core.clauses_cmd(ClauseCmd::Update {
                clause_id,
                title: opt("title"),
                scopes,
                requirements: requirements()?,
                clear_depends: empty("depends"),
                clear_criteria: empty("criteria"),
                clear_criteria_checks: empty("criteria_checks"),
            })?
        }
        "clause_delete" => core.clauses_cmd(ClauseCmd::Delete { clause_id: id()? })?,
        "comment_create" => core.comment_cmd(CommentCmd::Create {
            clause_id: clause()?,
            author: required("author")?,
            body: required("body")?,
        })?,
        "comment_update" => core.comment_cmd(CommentCmd::Update {
            clause_id: clause()?,
            comment_id: required("comment_id")?,
            body: required("body")?,
        })?,
        "comment_delete" => core.comment_cmd(CommentCmd::Delete {
            clause_id: clause()?,
            comment_id: required("comment_id")?,
        })?,
        "hub_activate" => core.activate(&id()?)?,
        "hub_verify" => {
            core.json = true;
            result = verify(core, &id()?)?;
        }
        "hub_merge" => core.merge(&id()?, &required("accept")?)?,
        "hub_stack" => core.stack(&id()?, v["discard"] == true, None)?,
        "hide_set" => core.hide(
            HideCmd::Set {
                key: required("key")?,
                paths: list("paths")?,
                hidden: v["hidden"] == true,
            },
            true,
        )?,
        "hide_toggle" => core.hide(
            HideCmd::Keys(list("keys")?),
            v["hidden"].as_bool().context("missing hidden")?,
        )?,
        "hide_delete" => core.hide(
            HideCmd::Delete {
                keys: list("keys")?,
            },
            true,
        )?,
        "check_create" => core.checks_cmd(CheckCmd::Create {
            target: list("targets")?,
            expect: opt("expect"),
            command: list("command")?,
        })?,
        "check_update" => core.checks_cmd(CheckCmd::Update {
            check_id: id()?,
            target: list("targets")?,
            all_targets: empty("targets"),
            expect: opt("expect"),
            clear_expect: v.get("expect") == Some(&Value::Null),
            command: list("command")?,
        })?,
        "check_delete" => core.checks_cmd(CheckCmd::Delete { check_id: id()? })?,
        "draft_create" => core.drafts_cmd(
            DraftCmd::Create {
                clause_id: Some(clause()?),
                note: opt("note").unwrap_or_default(),
            },
            None,
        )?,
        "draft_update" => core.drafts_cmd(
            DraftCmd::Update {
                draft_id: id()?,
                note: required("note")?,
            },
            None,
        )?,
        "draft_delete" => core.drafts_cmd(DraftCmd::Delete { draft_id: id()? }, None)?,
        "draft_apply" => core.drafts_cmd(
            DraftCmd::Apply {
                clause_id: Some(clause()?),
                draft_id: Some(required("draft_id")?),
            },
            None,
        )?,
        "finding_create" => core.findings_cmd(
            FindingCmd::Create {
                title: required("title")?,
                kind: serde_json::from_value(v["kind"].clone())?,
                body: opt("body").unwrap_or_default(),
                scopes: scopes()?,
                from_clause: opt("from_clause"),
            },
            None,
        )?,
        "finding_update" => core.findings_cmd(
            FindingCmd::Update {
                finding_id: id()?,
                title: opt("title"),
                kind: serde_json::from_value(v["kind"].clone())?,
                status: serde_json::from_value(v["status"].clone())?,
                body: opt("body"),
                scopes: scopes()?,
            },
            None,
        )?,
        "finding_promote" => core.findings_cmd(
            FindingCmd::Promote {
                finding_id: id()?,
                targets: scopes()?,
            },
            None,
        )?,
        "finding_delete" => core.findings_cmd(FindingCmd::Delete { finding_id: id()? }, None)?,
        "base_export" => core.export(Path::new(&required("dest")?))?,
        "gc" => core.gc()?,
        _ => anyhow::bail!("unknown action"),
    }
    Ok((home, result))
}
