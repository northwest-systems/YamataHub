//! ローカルブラウザから共通の管理処理を呼び出す。
use super::*;
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    net::{IpAddr, SocketAddr, TcpListener, TcpStream},
    ops::Range,
    process::Stdio,
    sync::{
        Arc, Mutex, OnceLock, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// バックグラウンド稼働中の Web サーバー記録。
#[derive(Serialize, Deserialize, Clone)]
struct DaemonRecord {
    /// サーバープロセスの識別子。
    pid: u32,
    /// 旧版は稼働中のロックを持たないため疎通確認で判定する。
    #[serde(default)]
    runtime_lock: bool,
    /// 待受中のソケットアドレス。
    addr: String,
    /// ブラウザで開く待受 URL。
    url: String,
    /// 稼働確認と停止要求の認証に使う秘密トークン。
    token: String,
    /// 閲覧専用モードかどうか。
    read_only: bool,
}

/// ホスト文字列を検証しループバック IP アドレスへ変換する。
fn parse_loopback(host: &str) -> Result<IpAddr> {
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
    Ok(ip?)
}

/// OS 既定のブラウザで指定 URL を開く。
fn open_browser(url: &str) {
    let opener = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    if let Err(e) = Command::new(opener).arg(url).spawn() {
        eprintln!("{e}");
    }
}

/// Web サブコマンド（start / stop / status / 省略起動）を振り分ける。
pub(super) fn handle_cmd(args: WebArgs, initial: Option<PathBuf>, json: bool) -> Result<()> {
    match args.cmd {
        None => start_web(args.opts, initial, json),
        Some(WebCmd::Start(opts)) => start_web(opts, initial, json),
        Some(WebCmd::Stop) => stop_daemon(json),
        Some(WebCmd::Status) => daemon_status(json),
        Some(WebCmd::ServeDaemon {
            host,
            port,
            read_only,
            token,
            ready,
        }) => run_daemon_child(&host, port, initial, read_only, token, &ready),
    }
}

/// フォアグラウンドまたはバックグラウンド（-d）で Web サーバーを起動する。
fn start_web(opts: WebStartOpts, initial: Option<PathBuf>, json: bool) -> Result<()> {
    if opts.daemon {
        return start_daemon(&opts, initial, json);
    }
    run_foreground(&opts.host, opts.port, opts.no_open, initial, opts.read_only)
}

/// Ctrl+C で終了するまでフォアグラウンドで待ち受ける。
fn run_foreground(
    host: &str,
    port: u16,
    no_open: bool,
    initial: Option<PathBuf>,
    ro: bool,
) -> Result<()> {
    let ip = parse_loopback(host)?;
    let listener = TcpListener::bind((ip, port))?;
    let url = format!("http://{}/", listener.local_addr()?);
    println!("{url}");
    if !no_open {
        open_browser(&url);
    }
    serve_on(listener, initial, ro, Arc::new(AtomicBool::new(false)))
}

/// CLI 同士の排他とは別に、子プロセスが起動から後片付けまで保持する。
fn try_runtime_lock(dir: &Path) -> Result<Option<fs::File>> {
    let file = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("web.running.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

/// 管理ロックの保持中に稼働を確認し、破損した記録や停止済みの記録を取り除く。
fn active_record(dir: &Path) -> Result<Option<DaemonRecord>> {
    let path = dir.join("web.json");
    let occupied = try_runtime_lock(dir)?.is_none();
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if !occupied && e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if let Ok(rec) = serde_json::from_slice::<DaemonRecord>(&bytes)
        && (occupied || !rec.runtime_lock)
        && let Ok(sock) = rec.addr.parse::<SocketAddr>()
        && sock.ip().is_loopback()
    {
        // 一度でも通信が不確実なら、後続の接続拒否だけで記録を捨てない。
        let mut failure = None;
        for attempt in 0..2 {
            if attempt != 0 {
                std::thread::sleep(Duration::from_millis(50));
            }
            match probe_daemon(&rec, sock) {
                Ok(true) => return Ok(Some(rec)),
                Ok(false) => (),
                Err(e) => failure = Some(e),
            }
        }
        if let Some(e) = failure {
            return Err(e.context("web daemon status unknown; retained web.json"));
        }
    }
    ensure!(
        !occupied,
        "web daemon busy or record damaged; retained web.json"
    );
    fs::remove_file(path)?;
    Ok(None)
}

/// 接続拒否だけを停止の根拠に使い、接続後の異常はすべて状態不明とする。
fn probe_daemon(rec: &DaemonRecord, sock: SocketAddr) -> Result<bool> {
    let mut stream = match TcpStream::connect_timeout(&sock, Duration::from_millis(300)) {
        Ok(stream) => stream,
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    stream.set_read_timeout(Some(Duration::from_millis(500)))?;
    stream.set_write_timeout(Some(Duration::from_millis(500)))?;
    write!(
        stream,
        "GET /api/daemon HTTP/1.1\r\nHost: {}\r\nX-Yhub-Token: {}\r\nConnection: close\r\n\r\n",
        rec.addr, rec.token
    )?;
    let mut resp = String::new();
    stream.take(8192).read_to_string(&mut resp)?;
    let (headers, body) = resp
        .split_once("\r\n\r\n")
        .context("invalid daemon response")?;
    let value: Value = serde_json::from_str(body)?;
    ensure!(
        headers.starts_with("HTTP/1.1 200 ") && value["ok"] == true && value["pid"] == rec.pid,
        "unexpected daemon response"
    );
    Ok(true)
}

/// デーモン管理用の排他ロックを取得したディレクトリを返す。
fn lock_web_dir() -> Result<(PathBuf, fs::File)> {
    let dir = global_dir()?;
    fs::create_dir_all(&dir)?;
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("web.lock"))?;
    lock.lock()?;
    Ok((dir, lock))
}

/// バックグラウンド子プロセスを起動し、待受完了を確認して戻る。
fn start_daemon(opts: &WebStartOpts, initial: Option<PathBuf>, json: bool) -> Result<()> {
    parse_loopback(&opts.host)?;
    let (dir, _lock) = lock_web_dir()?;
    if let Some(rec) = active_record(&dir)? {
        anyhow::bail!(
            "web server already running at {} (pid {})",
            rec.url,
            rec.pid
        );
    }
    let token = Uuid::new_v4().to_string();
    let ready = dir.join(format!("web-ready-{token}.json"));
    let mut cmd = Command::new(std::env::current_exe()?);
    if let Some(home) = &initial {
        cmd.arg("--home").arg(home);
    }
    cmd.args([
        "web",
        "serve-daemon",
        "--host",
        &opts.host,
        "--port",
        &opts.port.to_string(),
        "--token",
        &token,
    ])
    .arg("--ready")
    .arg(&ready)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    if opts.read_only {
        cmd.arg("--read-only");
    }
    #[cfg(windows)]
    {
        use std::os::windows::{io::AsRawHandle, process::CommandExt};
        unsafe extern "system" {
            fn SetHandleInformation(object: *mut std::ffi::c_void, mask: u32, flags: u32) -> i32;
        }
        // 呼び出し元のパイプハンドルがデーモン子プロセスに継承されて EOF 待ちになるのを防ぐ。
        for raw in [
            std::io::stdin().as_raw_handle(),
            std::io::stdout().as_raw_handle(),
            std::io::stderr().as_raw_handle(),
        ] {
            unsafe {
                SetHandleInformation(raw as *mut std::ffi::c_void, 1, 0);
            }
        }
        cmd.creation_flags(0x0000_0200 | 0x0800_0000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().context("failed to spawn web daemon")?;
    for _ in 0..200 {
        if ready.is_file() {
            let data = fs::read(&ready)?;
            let _ = fs::remove_file(&ready);
            let v: Value = serde_json::from_slice(&data)?;
            if v["ok"] == true {
                let url = v["url"].as_str().unwrap_or_default();
                let pid = v["pid"].as_u64().unwrap_or_default();
                if !opts.no_open {
                    open_browser(url);
                }
                if json {
                    return output(json!({
                        "ok": true,
                        "running": true,
                        "daemon": true,
                        "pid": pid,
                        "url": url,
                        "read_only": opts.read_only
                    }));
                }
                println!("{url} (pid {pid})");
                return Ok(());
            }
            anyhow::bail!(
                "{}",
                v["error"].as_str().unwrap_or("failed to start web daemon")
            );
        }
        if let Some(status) = child.try_wait()?
            && !ready.is_file()
        {
            anyhow::bail!("web daemon exited early: {status}");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let _ = child.kill();
    let _ = fs::remove_file(&ready);
    anyhow::bail!("timed out waiting for web daemon to start")
}

/// 切り離されたデーモン子プロセスとして待受を開始し、停止時に記録を片付ける。
fn run_daemon_child(
    host: &str,
    port: u16,
    initial: Option<PathBuf>,
    ro: bool,
    token: String,
    ready: &Path,
) -> Result<()> {
    let setup = (|| -> Result<(PathBuf, TcpListener, DaemonRecord, fs::File)> {
        let dir = global_dir()?;
        fs::create_dir_all(&dir)?;
        let runtime = try_runtime_lock(&dir)?.context("web daemon already running")?;
        let ip = parse_loopback(host)?;
        let listener = TcpListener::bind((ip, port))?;
        let addr = listener.local_addr()?.to_string();
        let url = format!("http://{addr}/");
        let rec = DaemonRecord {
            pid: std::process::id(),
            runtime_lock: true,
            addr,
            url,
            token: token.clone(),
            read_only: ro,
        };
        files::atomic(&dir.join("web.json"), &serde_json::to_vec(&rec)?)?;
        Ok((dir, listener, rec, runtime))
    })();
    match setup {
        Ok((dir, listener, rec, _runtime)) => {
            let _ = files::atomic(
                ready,
                &serde_json::to_vec(&json!({"ok": true, "pid": rec.pid, "url": rec.url}))?,
            );
            let res = serve_inner(
                listener,
                initial,
                ro,
                Arc::new(AtomicBool::new(false)),
                Some(token.clone()),
            );
            if fs::read(dir.join("web.json"))
                .ok()
                .and_then(|data| serde_json::from_slice::<DaemonRecord>(&data).ok())
                .is_some_and(|cur| cur.token == token)
            {
                let _ = fs::remove_file(dir.join("web.json"));
            }
            res
        }
        Err(e) => {
            let _ = files::atomic(
                ready,
                &serde_json::to_vec(&json!({"ok": false, "error": e.to_string()}))?,
            );
            Err(e)
        }
    }
}

/// バックグラウンド稼働中の Web サーバーへ停止要求を送り終了を待つ。
fn stop_daemon(json: bool) -> Result<()> {
    let (dir, _lock) = lock_web_dir()?;
    let rec = active_record(&dir)?.context("web server is not running")?;
    let sock: SocketAddr = rec.addr.parse()?;
    let mut stream = TcpStream::connect_timeout(&sock, Duration::from_millis(500))?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    write!(
        stream,
        "POST /api/shutdown HTTP/1.1\r\nHost: {}\r\nX-Yhub-Client: 1\r\nX-Yhub-Token: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        rec.addr, rec.token
    )?;
    let mut resp = String::new();
    let _ = stream.read_to_string(&mut resp);
    ensure!(
        resp.starts_with("HTTP/1.1 200"),
        "failed to stop web server"
    );
    // 子プロセスが待受を閉じてから記録を消すまで次の起動を待たせる。
    let path = dir.join("web.json");
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        if !path.try_exists()? && try_runtime_lock(&dir)?.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    ensure!(
        !path.try_exists()? && try_runtime_lock(&dir)?.is_some(),
        "web daemon still stopping; pending actions may still be running"
    );
    if json {
        return output(json!({"ok": true, "stopped": true, "pid": rec.pid, "url": rec.url}));
    }
    println!("stopped {} (pid {})", rec.url, rec.pid);
    Ok(())
}

/// バックグラウンド稼働中の Web サーバーの状態を表示する。
fn daemon_status(json: bool) -> Result<()> {
    let (dir, _lock) = lock_web_dir()?;
    if let Some(rec) = active_record(&dir)? {
        if json {
            return output(json!({
                "running": true,
                "pid": rec.pid,
                "url": rec.url,
                "read_only": rec.read_only
            }));
        }
        println!(
            "running {} pid={} read_only={}",
            rec.url, rec.pid, rec.read_only
        );
        return Ok(());
    }
    if json {
        return output(json!({"running": false}));
    }
    println!("stopped");
    Ok(())
}

/// 停止フラグが立つまで接続を受け付ける。
pub fn serve_on(
    listener: TcpListener,
    initial_home: Option<PathBuf>,
    ro: bool,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    serve_inner(listener, initial_home, ro, stop, None)
}

/// トークン付きデーモン制御と通常待受を共通処理する。
fn serve_inner(
    listener: TcpListener,
    initial_home: Option<PathBuf>,
    ro: bool,
    stop: Arc<AtomicBool>,
    daemon_token: Option<String>,
) -> Result<()> {
    ensure!(
        listener.local_addr()?.ip().is_loopback(),
        "web server binds to loopback only"
    );
    listener.set_nonblocking(true)?;
    let actions = Arc::new(RwLock::new(()));
    let result = loop {
        if stop.load(Ordering::Acquire) {
            break Ok(());
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let initial = initial_home.clone();
                let stop_req = stop.clone();
                let actions = actions.clone();
                let token = daemon_token.clone();
                std::thread::spawn(move || {
                    let mut shutdown = false;
                    let (status, body) = route(
                        &stream,
                        initial,
                        ro,
                        &mut shutdown,
                        token.as_deref(),
                        &actions,
                        &stop_req,
                    )
                    .unwrap_or_else(|e| {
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
                    // 停止応答を送信する前にプロセスが終了するのを防ぐ。
                    if shutdown {
                        drop(stream);
                        stop_req.store(true, Ordering::Release);
                    }
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(15))
            }
            Err(e) => break Err(e.into()),
        }
    };
    // 更新処理が終了するまで子プロセスと稼働ロックを維持する。
    drop(listener);
    stop.store(true, Ordering::Release);
    drop(actions.write().unwrap_or_else(|e| e.into_inner()));
    result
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
fn route(
    stream: &TcpStream,
    initial: Option<PathBuf>,
    ro: bool,
    shutdown: &mut bool,
    daemon_token: Option<&str>,
    actions: &RwLock<()>,
    stop: &AtomicBool,
) -> Result<(&'static str, String)> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut input = BufReader::new(stream.take(8 * 1024 * 1024));
    let mut first = String::new();
    input.read_line(&mut first)?;
    let mut parts = first.split_whitespace();
    let method = parts.next().context("missing method")?;
    let uri = parts.next().context("missing URI")?;
    let (path, query) = uri.split_once('?').unwrap_or((uri, ""));
    let mut client = false;
    let mut auth_token = None;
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
            "x-yhub-token" => auth_token = Some(v.to_owned()),
            "content-length" => length = v.parse::<usize>()?,
            "host" => {
                local = v == stream.local_addr()?.to_string()
                    || v == format!("localhost:{}", stream.local_addr()?.port())
                    || matches!(v, "localhost" | "127.0.0.1")
            }
            _ => (),
        }
    }
    if local && (method, path) == ("GET", "/api/daemon") {
        if daemon_token.is_some_and(|t| auth_token.as_deref() == Some(t)) {
            return Ok((
                "200 OK",
                json!({"ok": true, "pid": std::process::id(), "read_only": ro}).to_string(),
            ));
        }
        return Ok((
            "403 Forbidden",
            json!({"ok": false, "error": "forbidden"}).to_string(),
        ));
    }
    if local && client && (method, path) == ("POST", "/api/shutdown") {
        if daemon_token.is_some_and(|t| auth_token.as_deref() == Some(t)) {
            *shutdown = true;
            return Ok(("200 OK", json!({"ok": true, "stopped": true}).to_string()));
        }
        return Ok((
            "403 Forbidden",
            json!({"ok": false, "error": "forbidden"}).to_string(),
        ));
    }
    if !local || method == "POST" && (ro || !client) {
        // 未読の本文を残して接続を閉じると、拒否応答が接続リセットで失われる。
        if method == "POST" {
            std::io::copy(&mut input.take(length as u64), &mut std::io::sink())?;
        }
        return Ok((
            "403 Forbidden",
            json!({"ok":false,"error":if ro{"read-only mode"}else{"forbidden"}}).to_string(),
        ));
    }
    let value = match (method, path) {
        ("GET", "/") => return Ok(("200 OK", include_str!("web_ui.html").into())),
        ("GET", "/api/state") => {
            let (home, view) = parse_view_query(query, initial)?;
            snapshot_with(home, ro, &view)?
        }
        ("GET", "/api/detail") => {
            let (home, view) = parse_view_query(query, initial)?;
            detail_response(home.context("missing home")?, &view)?
        }
        ("POST", "/api/action") => {
            ensure!(length <= 8 * 1024 * 1024, "request too large");
            let mut bytes = vec![0; length];
            input.read_exact(&mut bytes)?;
            let v: Value = serde_json::from_slice(&bytes)?;
            // 本文の受信待ちや応答の送信待ちは終了を妨げない。
            let _active = actions.read().unwrap_or_else(|e| e.into_inner());
            if stop.load(Ordering::Acquire) {
                return Ok((
                    "503 Service Unavailable",
                    json!({"ok":false,"error":"stopping"}).to_string(),
                ));
            }
            let (home, result) = action(&v, initial)?;
            let view = view_from_action(&v, &result);
            json!({"ok":true,"result":result,"state":snapshot_with(Some(home),ro,&view)?})
        }
        _ => return Ok(("404 Not Found", "{}".into())),
    };
    Ok(("200 OK", value.to_string()))
}
/// 一覧取得時に詳細差分を含める範囲を指定する条件。
#[derive(Default)]
struct ViewQuery {
    /// true の場合は未選択項目の重い差分・元コード生成を省略する。
    lite: bool,
    /// 詳細を含める Clause ID。
    clause: Option<String>,
    /// 統合差分を含める Group ID。
    group: Option<String>,
    /// 全退避差分の diffs を含めるかどうか。
    drafts: bool,
}
/// URL クエリ文字列から対象プロジェクトと詳細取得対象を取り出す。
fn parse_view_query(query: &str, initial: Option<PathBuf>) -> Result<(Option<PathBuf>, ViewQuery)> {
    let mut home = None;
    let mut view = ViewQuery::default();
    for part in query.split('&').filter(|part| !part.is_empty()) {
        if let Some((key, raw)) = part.split_once('=') {
            if raw.is_empty() {
                continue;
            }
            let val = decode(raw)?;
            match key {
                "home" => home = Some(PathBuf::from(val)),
                "lite" => view.lite = val == "1" || val == "true",
                "clause" => view.clause = Some(val),
                "group" => view.group = Some(val),
                "drafts" => view.drafts = val == "1" || val == "true",
                _ => (),
            }
        }
    }
    Ok((home.or(initial), view))
}
/// POST /api/action の要求と結果から直後に表示する詳細対象を引き継ぐ。
fn view_from_action(request: &Value, result: &Value) -> ViewQuery {
    let lite = request["lite"] == true;
    if !lite {
        return ViewQuery::default();
    }
    let created = result["id"].as_str().map(str::to_owned);
    let clause = created.or_else(|| request["view_clause"].as_str().map(str::to_owned));
    let action_name = request["action"].as_str().unwrap_or_default();
    let group = request["view_group"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| {
            action_name
                .starts_with("group_")
                .then(|| request["id"].as_str().map(str::to_owned))
                .flatten()
        });
    ViewQuery {
        lite: true,
        clause,
        group,
        drafts: request["view_drafts"] == true,
    }
}
/// 選択した管理領域をロックして開く。
fn open(home: PathBuf) -> Result<Core> {
    let (lock, state) = Core::locked_state(&home)?;
    Core::load(home, lock, state)
}
/// 指定された Clause・Group・退避差分の詳細だけをオンデマンドで返す。
fn detail_response(home: PathBuf, view: &ViewQuery) -> Result<Value> {
    let core = open(home)?;
    let mut out = json!({"ok": true});
    if let Some(id) = &view.clause {
        let clause = core.clause(id)?;
        out["clause"] = core.review_clause(id, clause, true)?;
        if matches!(clause.status, Stack)
            && let Some(d) = core
                .drafts()?
                .into_iter()
                .find(|draft| &draft.clause_id == id)
        {
            out["draft"] = core.draft_view(&d, true)?;
        }
    }
    if let Some(group_id) = &view.group {
        let review_group = core.group(group_id)?;
        out["group"] = core.group_view(group_id, review_group, true)?;
    }
    if view.drafts {
        let drafts = core
            .drafts()?
            .iter()
            .map(|d| core.draft_view(d, true))
            .collect::<Result<Vec<_>>>()?;
        out["drafts"] = json!(drafts);
    }
    Ok(out)
}
/// 登録一覧に明示指定の管理領域を加える。
fn snapshot_with(home: Option<PathBuf>, ro: bool, view: &ViewQuery) -> Result<Value> {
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
        project = core.snapshot_with(view)?;
    }
    let rows: Vec<_> = list
        .iter()
        .map(|(home, source)| {
            let name = source.file_name().unwrap_or_default().to_string_lossy();
            // URLから渡された文字列は登録済みの選択肢との照合にだけ使う。
            let project_key = files::digest(home.to_string_lossy().as_bytes());
            json!({"home":home,"source":source,"name":name,"project_key":&project_key[..16]})
        })
        .collect();
    Ok(json!({"version":crate::version(),"read_only":ro,"projects":rows,"project":project}))
}
/// スコープを再入力可能な文字列にそろえる。
fn names(scopes: &[Scope]) -> Vec<String> {
    scopes.iter().map(ToString::to_string).collect()
}
/// 不変の Blob ハッシュに対する関数位置の構文解析結果をキャッシュする。
fn cached_bodies(
    file: &str,
    blob: &Blob,
    objects: &Objects,
) -> Option<BTreeMap<String, Range<usize>>> {
    static CACHE: OnceLock<
        Mutex<HashMap<(String, String), Option<BTreeMap<String, Range<usize>>>>>,
    > = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (file.to_owned(), blob.hash.clone());
    if let Some(found) = cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .cloned()
    {
        return found;
    }
    let parsed = objects
        .text(blob)
        .and_then(|s| scope::bodies(file, &s))
        .ok();
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() >= 2048 {
        guard.clear();
    }
    guard.insert(key, parsed.clone());
    parsed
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
    /// 両側が不変の保存済み Blob である差分結果をキャッシュして返す。
    fn cached_blob_diff(
        &self,
        file: &str,
        old: Option<&Blob>,
        new: Option<&Blob>,
        matched: Vec<String>,
    ) -> Result<Value> {
        type DiffKey = (String, Option<String>, Option<String>, Vec<String>);
        static CACHE: OnceLock<Mutex<HashMap<DiffKey, Value>>> = OnceLock::new();
        let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        let key = (
            file.to_owned(),
            old.map(|b| b.hash.clone()),
            new.map(|b| b.hash.clone()),
            matched.clone(),
        );
        if let Some(found) = cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .cloned()
        {
            return Ok(found);
        }
        let computed = diff(
            file,
            self.bytes(old)?.as_deref(),
            self.bytes(new)?.as_deref(),
            matched,
        );
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() >= 256 {
            guard.clear();
        }
        guard.insert(key, computed.clone());
        Ok(computed)
    }
    /// 開始前の制約と、必要に応じて版ごとの詳細差分を作業単位に添える。
    fn review_clause(&self, id: &str, clause: &ClauseState, include_detail: bool) -> Result<Value> {
        let mut row = self.clause_json(id)?;
        let group = self.group_of(id).map(|key| &self.state.groups[key]);
        let working = group
            .filter(|review_group| review_group.merged.is_none())
            .map(|review_group| self.trees.get(review_group.head()))
            .transpose()?;
        let source = working.as_ref().unwrap_or(&self.base);
        if let Some(review_group) = group {
            row["group_step"] = json!(
                review_group
                    .steps
                    .iter()
                    .position(|(member, _)| member == id)
                    .map(|step_index| step_index + 1)
            );
            if let Active { start, .. } = &clause.status {
                row["group_start"] = json!(
                    review_group
                        .steps
                        .iter()
                        .rposition(|(_, tree)| tree == start)
                        .map_or(0, |step_index| step_index + 1)
                );
            }
        }
        if let Merged { revision } = clause.status {
            row["revision"] = json!(revision);
        }
        if !matches!(clause.status, Active { .. }) {
            row["pending"] = json!(false);
            row["verified"] = Value::Null;
        }
        row["scopes"] = json!(names(&clause.scopes));
        row["depends"] = json!(clause.depends);
        let mut blockers = vec![];
        let mut context = vec![];
        let mut work = vec![];
        let mut diffs = vec![];
        let checks: Vec<_> = self
            .state
            .checks
            .values()
            .filter(|check| check.matches(clause))
            .map(|check| &check.id)
            .collect();
        if let Stack = &clause.status {
            if let Some(review_group) = group {
                for dep in &review_group.depends {
                    if self.group(dep)?.merged.is_none() {
                        blockers.push(format!("Group待ち: {dep}"));
                    }
                }
            }
            for dep in &clause.depends {
                if self.ready(id, std::slice::from_ref(dep)).is_err() {
                    blockers.push(format!("前提待ち: {dep}"))
                }
            }
            for scope in &clause.scopes {
                if let Some(key) =
                    Self::is_path_hidden(&self.state.hides, scope.file.trim_end_matches('/'))
                {
                    blockers.push(format!("秘匿中 (key: {key}): 秘匿解除が必要です"))
                }
                if let Some(other) = self.conflict(id, std::slice::from_ref(scope)) {
                    blockers.push(format!("スコープ競合: {scope} ({other})"))
                }
                if let Err(error) = self.validate_in(scope, source) {
                    blockers.push(format!("予約不可: {scope} ({error})"))
                }
            }
            if self.work(id).exists() {
                blockers.push("作業フォルダが既に存在します".into())
            }
        }
        if let Active { start, .. } = &clause.status {
            row["start_revision"] = json!(
                self.state
                    .history
                    .iter()
                    .rev()
                    .find(|entry| entry.tree == *start)
                    .map(|entry| entry.revision)
            );
        }
        if include_detail {
            for scope in &clause.scopes {
                for (file_path, blob) in source {
                    if !scope.matches_file(file_path) {
                        continue;
                    }
                    if let Ok(code) = self.objects.text(blob) {
                        let excerpt = if let Some(symbol) = &scope.symbol {
                            let Some(range) = cached_bodies(file_path, blob, &self.objects)
                                .and_then(|spans| spans.get(symbol).cloned())
                            else {
                                continue;
                            };
                            &code[range]
                        } else {
                            &code
                        };
                        context.push(
                            json!({"label":if scope.is_dir(){file_path.clone()}else{scope.to_string()},"code":excerpt}),
                        )
                    }
                }
            }
            let pair = match &clause.status {
                Stack => None,
                Active { .. } => {
                    let before = self.start(id)?;
                    match self.scan_work(id, &before, false) {
                        Ok(after) => {
                            for file_path in self
                                .base
                                .keys()
                                .chain(after.keys())
                                .collect::<BTreeSet<_>>()
                            {
                                let key = Self::is_path_hidden(&self.state.hides, file_path);
                                let role = if key.is_some() {
                                    "hidden"
                                } else if clause
                                    .scopes
                                    .iter()
                                    .any(|scope| scope.matches_file(file_path))
                                {
                                    "editable"
                                } else {
                                    "readonly"
                                };
                                work.push(json!({"file":file_path,"role":role,"hidden_by":key}))
                            }
                            Some((before, after))
                        }
                        Err(error) => {
                            row["error"] = json!(error.to_string());
                            None
                        }
                    }
                }
                Integrated => Some(self.step_pair(id)?),
                Merged { .. } if self.group_of(id).is_some() => Some(self.step_pair(id)?),
                Merged { revision } => {
                    row["revision"] = json!(revision);
                    let history = &self.state.history;
                    let history_index = history
                        .iter()
                        .position(|entry| entry.revision == *revision)
                        .context("missing revision")?;
                    ensure!(history_index > 0, "missing previous revision");
                    match (
                        self.trees.get(&history[history_index - 1].tree),
                        self.trees.get(&history[history_index].tree),
                    ) {
                        (Ok(before), Ok(after)) => Some((before, after)),
                        (Err(error), _) | (_, Err(error)) => {
                            row["error"] = json!(format!("過去の版を取得できません: {error}"));
                            None
                        }
                    }
                }
            };
            if let Some((before, after)) = pair {
                for file_path in before.keys().chain(after.keys()).collect::<BTreeSet<_>>() {
                    if before.get(file_path) == after.get(file_path) {
                        continue;
                    }
                    let matched: Vec<String> = clause
                        .scopes
                        .iter()
                        .filter(|scope| scope.matches_file(file_path))
                        .map(ToString::to_string)
                        .collect();
                    let entry = if matches!(clause.status, Active { .. }) {
                        let new = if after.contains_key(file_path) {
                            Some(fs::read(self.work(id).join(file_path))?)
                        } else {
                            None
                        };
                        diff(
                            file_path,
                            self.bytes(before.get(file_path))?.as_deref(),
                            new.as_deref(),
                            matched,
                        )
                    } else {
                        self.cached_blob_diff(
                            file_path,
                            before.get(file_path),
                            after.get(file_path),
                            matched,
                        )?
                    };
                    diffs.push(entry);
                }
            }
        }
        row["detail_loaded"] = json!(include_detail);
        row["blockers"] = json!(blockers);
        row["matching_checks"] = json!(checks);
        row["context_blocks"] = json!(context);
        row["work_files"] = json!(work);
        row["diffs"] = json!(diffs);
        Ok(row)
    }
    /// 単一 Group の管理状態と、必要に応じて統合差分を組み立てる。
    fn group_view(
        &self,
        id: &str,
        review_group: &ReviewGroup,
        include_detail: bool,
    ) -> Result<Value> {
        let mut diffs = vec![];
        if include_detail {
            let before = self.trees.get(&review_group.anchor)?;
            let after = self.trees.get(review_group.head())?;
            for file in before.keys().chain(after.keys()).collect::<BTreeSet<_>>() {
                if before.get(file) == after.get(file)
                    || Self::is_path_hidden(&self.state.hides, file).is_some()
                {
                    continue;
                }
                let labels = review_group
                    .members
                    .iter()
                    .filter(|member_id| {
                        self.state.clauses[*member_id]
                            .scopes
                            .iter()
                            .any(|scope| scope.matches_file(file))
                    })
                    .cloned()
                    .collect();
                diffs.push(self.cached_blob_diff(
                    file,
                    before.get(file),
                    after.get(file),
                    labels,
                )?);
            }
        }
        Ok(json!({
            "id": id,
            "title": review_group.title,
            "description": review_group.description,
            "comments": review_group.comments,
            "members": review_group.members,
            "depends": review_group.depends,
            "merged": review_group.merged,
            "closed": review_group.closed,
            "approved": review_group.approved,
            "steps": review_group.steps.len(),
            "verified": review_group.verified,
            "stale": review_group.anchor != self.state.base,
            "detail_loaded": include_detail,
            "diffs": diffs
        }))
    }
    /// 最新の管理状態と、指定された Group のみの統合差分を読み取る。
    fn group_views(&self, view: &ViewQuery) -> Result<Value> {
        let mut rows = json!({});
        for (id, review_group) in &self.state.groups {
            let include_detail = !view.lite || view.group.as_deref() == Some(id.as_str());
            rows[id] = self.group_view(id, review_group, include_detail)?;
        }
        Ok(rows)
    }
    /// 退避差分のメタデータと、必要に応じて差分本文を組み立てる。
    fn draft_view(&self, d: &Draft, include_detail: bool) -> Result<Value> {
        let mut diffs = vec![];
        if include_detail {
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
                    } => self.cached_blob_diff(
                        file,
                        old.as_ref(),
                        new.as_ref(),
                        vec![format!("{}:{file}", kind.prefix())],
                    )?,
                })
            }
        }
        Ok(json!({
            "id": d.id,
            "clause_id": d.clause_id,
            "note": d.note,
            "detail_loaded": include_detail,
            "diffs": diffs
        }))
    }
    fn snapshot_with(&self, view: &ViewQuery) -> Result<Value> {
        let state = &self.state;
        let mut functions = BTreeMap::new();
        for (p, b) in &self.base {
            if let Some(map) = cached_bodies(p, b, &self.objects) {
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
        let selected_clause = if view.lite {
            view.clause
                .as_deref()
                .filter(|id| state.clauses.contains_key(*id))
                .or_else(|| {
                    state
                        .clauses
                        .iter()
                        .find(|(_, c)| matches!(c.status, Active { .. }))
                        .map(|(id, _)| id.as_str())
                })
                .or_else(|| state.clauses.keys().next().map(String::as_str))
        } else {
            None
        };
        let selected_stack_clause =
            selected_clause.filter(|id| matches!(state.clauses[*id].status, Stack));
        let mut loaded_stack_draft = false;
        let mut drafts = vec![];
        for d in self.drafts()? {
            let include_draft = !view.lite
                || view.drafts
                || (!loaded_stack_draft && selected_stack_clause == Some(d.clause_id.as_str()));
            if selected_stack_clause == Some(d.clause_id.as_str()) && !loaded_stack_draft {
                loaded_stack_draft = true;
            }
            drafts.push(self.draft_view(&d, include_draft)?);
        }
        let clauses = state
            .clauses
            .iter()
            .map(|(id, c)| {
                let include_detail = !view.lite || selected_clause == Some(id.as_str());
                self.review_clause(id, c, include_detail)
            })
            .collect::<Result<Vec<_>>>()?;
        let mut history = Vec::new();
        for history_entry in &state.history {
            let title = match &history_entry.clause {
                Some(id) => self.doc(id)?.title,
                None => self.merged_group(history_entry.revision).map_or_else(
                    || "初期版".into(),
                    |(key, review_group)| format!("Group {key} {}", review_group.title),
                ),
            };
            history
                .push(json!({"revision":history_entry.revision,"tree":history_entry.tree,"clause":history_entry.clause,"title":title}));
        }
        let checks:Vec<_>=state.checks.values().map(|c|{
            json!({"id":c.id,"targets":names(&c.targets),"expect":c.expect,"command":c.command})
        }).collect();
        let hides: Vec<_> = state.hides.values().map(|r| self.hide_row(r)).collect();
        Ok(json!({
            "home":self.root,"source":state.source,"revision":state.revision,"base":state.base,
            "files":self.base.keys().collect::<Vec<_>>(),"functions":functions,
            "history":history,"clauses":clauses,"drafts":drafts,"groups":self.group_views(view)?,
            "findings":findings,"checks":checks,"hides":hides
        }))
    }
}
/// 受け取った操作をCLIと共通の検査・更新処理へ渡す。
fn action(request: &Value, initial: Option<PathBuf>) -> Result<(PathBuf, Value)> {
    let opt = |key: &str| request[key].as_str().map(str::to_owned);
    let required =
        |field_name: &str| opt(field_name).with_context(|| format!("missing {field_name}"));
    let list = |field_name: &str| -> Result<Vec<String>> {
        if request[field_name].is_null() {
            Ok(vec![])
        } else {
            Ok(serde_json::from_value(request[field_name].clone())?)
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
    let empty = |field_name: &str| request[field_name].as_array().is_some_and(Vec::is_empty);
    match name.as_str() {
        "hub_integrate" => core.integrate(&id()?, &required("accept")?)?,
        "group_verify" => {
            core.json = true;
            result = core.verify_group(&id()?)?;
        }
        "group_merge" => core.merge_group(&id()?, &required("accept")?)?,
        "group_close" => core.group_cmd(groups::GroupCmd::Close { group: id()? })?,
        "group_reopen" => core.group_cmd(groups::GroupCmd::Reopen { group: id()? })?,
        "group_rebase" => core.group_cmd(groups::GroupCmd::Rebase { group: id()? })?,
        "group_comment" => core.group_cmd(groups::GroupCmd::Comment {
            group: id()?,
            body: required("body")?,
        })?,
        "group_create" => core.group_cmd(groups::GroupCmd::Create {
            description: opt("body").unwrap_or_default(),
            title: required("title")?,
            depends: list("depends")?,
        })?,
        "group_add" => core.group_cmd(groups::GroupCmd::Add {
            group: id()?,
            clauses: list("clauses")?,
        })?,
        "group_remove" => core.group_cmd(groups::GroupCmd::Remove {
            group: id()?,
            clause: clause()?,
        })?,
        "clause_create" => {
            ensure!(!scopes()?.is_empty(), "missing scopes");
            result = json!({"id":core.create_clause(required("title")?,scopes()?,requirements()?,String::new(),request["group"].as_str().map(str::to_owned))?})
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
        "hub_stack" => core.stack(&id()?, request["discard"] == true, None)?,
        "hide_set" => core.hide(
            HideCmd::Set {
                key: required("key")?,
                paths: list("paths")?,
                hidden: request["hidden"] == true,
            },
            true,
        )?,
        "hide_toggle" => core.hide(
            HideCmd::Keys(list("keys")?),
            request["hidden"].as_bool().context("missing hidden")?,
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
            clear_expect: request.get("expect") == Some(&Value::Null),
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
        "draft_apply" | "draft_adapt" | "draft_preview" => {
            let target = clause()?;
            let draft = core.draft(&required("draft_id")?)?;
            if name == "draft_preview" {
                result = json!({"diff": core.draft_preview(&target, &draft, true)?});
            } else {
                core.apply(&target, draft, name == "draft_adapt")?;
            }
        }
        "finding_create" => core.findings_cmd(
            FindingCmd::Create {
                title: required("title")?,
                kind: serde_json::from_value(request["kind"].clone())?,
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
                kind: serde_json::from_value(request["kind"].clone())?,
                status: serde_json::from_value(request["status"].clone())?,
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
