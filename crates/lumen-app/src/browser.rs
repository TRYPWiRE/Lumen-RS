//! Drives a real browser (Microsoft Edge, or Chrome) for the Web Images window, over the DevTools protocol.
//!
//! Why a real browser: sites with bot protection (Fandom, Cloudflare…) block download tools, but they let a
//! normal browser through. Lumen starts Edge with its own profile folder (so the person's logins stick and
//! their everyday browser is untouched), shows it in an ordinary window, and asks it for the page's images:
//!
//! 1. images the page already loaded are read straight from the browser's memory (exact bytes, instant);
//! 2. anything else is downloaded directly with the browser's own identity (user agent, cookies, referer);
//! 3. if a site refuses that, a minimised helper tab of the same browser opens the image, exactly like a
//!    person doing "open image in new tab" - challenge pages that redirect to the image are waited out.
//!    The helper can also redraw the image as PNG for formats Lumen can't read (AVIF, SVG).
//!
//! Nothing is automated in a detectable way: no `--enable-automation`, no webdriver flag.
//! The DevTools port listens only on 127.0.0.1, on a random port.

use std::collections::{HashMap, VecDeque};
use std::io::ErrorKind;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{json, Value};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

const HELPERS: usize = 2;
const HELPER_TIMEOUT: Duration = Duration::from_secs(40);
const MAX_IMAGE: usize = 60 * 1024 * 1024;

/// Draws the image the helper tab is showing onto a canvas and returns it as PNG (base64). The image is the
/// tab's own document, so the canvas isn't "tainted" and this works for AVIF, SVG and anything Edge shows.
const TO_PNG_JS: &str = r#"(async () => {
  const im = new Image();
  im.src = location.href;
  try { await im.decode(); } catch (e) { return null; }
  let w = im.naturalWidth, h = im.naturalHeight;
  if (!w || !h) { w = 1024; h = 1024; }
  // createElementNS: an SVG (XML) document's createElement wouldn't make an HTML canvas
  const c = document.createElementNS('http://www.w3.org/1999/xhtml', 'canvas'); c.width = w; c.height = h;
  c.getContext('2d').drawImage(im, 0, 0, w, h);
  return c.toDataURL('image/png').split(',')[1];
})()"#;

#[derive(Clone, Debug, Default)]
pub struct PageState {
    pub url: String,
    pub title: String,
    pub loading: bool,
    /// False once the page's tab (or the whole browser) was closed.
    pub alive: bool,
    /// False once the browser itself is gone (closed, crashed).
    pub connected: bool,
    pub user_agent: String,
    pub browser_name: String,
}

enum Req {
    Navigate(String),
    History(i32),
    Reload,
    Front,
    Eval { js: String, promise: bool, reply: Sender<Result<Value, String>> },
    Cookies { url: String, reply: Sender<Result<String, String>> },
    Fetch(FetchJob),
    Shutdown,
}

struct FetchJob {
    url: String,
    /// Have the browser redraw it as PNG (for formats Lumen can't read).
    convert: bool,
    reply: Sender<Result<Vec<u8>, String>>,
}

pub struct Browser {
    tx: Sender<Req>,
    pub state: Arc<Mutex<PageState>>,
}

// ------------------------------------------------------------------------------------------------ finding a browser
/// Edge first (every Windows PC has it), then Chrome. LUMEN_BROWSER can point at another Chromium browser.
pub fn find_browser() -> Option<(PathBuf, &'static str)> {
    if let Some(p) = std::env::var_os("LUMEN_BROWSER").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some((p, "Browser"));
    }
    let mut c: Vec<(PathBuf, &'static str)> = Vec::new();
    #[cfg(windows)]
    {
        for var in ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"] {
            if let Some(base) = std::env::var_os(var).map(PathBuf::from) {
                c.push((base.join(r"Microsoft\Edge\Application\msedge.exe"), "Microsoft Edge"));
            }
        }
        for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(base) = std::env::var_os(var).map(PathBuf::from) {
                c.push((base.join(r"Google\Chrome\Application\chrome.exe"), "Google Chrome"));
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        c.push(("/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge".into(), "Microsoft Edge"));
        c.push(("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome".into(), "Google Chrome"));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        for (n, label) in [("microsoft-edge", "Microsoft Edge"), ("google-chrome", "Google Chrome"), ("chromium", "Chromium"), ("chromium-browser", "Chromium")] {
            if let Some(path) = std::env::var_os("PATH") {
                for dir in std::env::split_paths(&path) {
                    c.push((dir.join(n), label));
                }
            }
        }
    }
    c.into_iter().find(|(p, _)| p.is_file())
}

fn profile_dir() -> PathBuf {
    crate::settings::data_dir().join("browser-profile")
}

/// "port\n/devtools/browser/<id>" written by the browser once its DevTools server is up.
fn read_port_file(dir: &Path) -> Option<(u16, String)> {
    let s = std::fs::read_to_string(dir.join("DevToolsActivePort")).ok()?;
    let mut lines = s.lines();
    let port: u16 = lines.next()?.trim().parse().ok()?;
    let path = lines.next()?.trim().to_string();
    path.starts_with("/devtools/browser/").then_some((port, path))
}

type Ws = WebSocket<MaybeTlsStream<TcpStream>>;

fn connect(port: u16, path: &str) -> Result<Ws, String> {
    let cfg = tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(256 << 20))
        .max_frame_size(Some(256 << 20));
    let (ws, _) = tungstenite::client::connect_with_config(format!("ws://127.0.0.1:{port}{path}"), Some(cfg), 0)
        .map_err(|e| format!("couldn't connect to the browser: {e}"))?;
    if let MaybeTlsStream::Plain(s) = ws.get_ref() {
        let _ = s.set_read_timeout(Some(Duration::from_millis(30)));
        let _ = s.set_nodelay(true);
    }
    Ok(ws)
}

// ------------------------------------------------------------------------------------------------ public API
impl Browser {
    /// Start (or reuse) the browser and open `url` in a new window. Blocks for up to ~25 s: call it off the UI thread.
    pub fn launch(url: &str) -> Result<Browser, String> {
        let dir = profile_dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        // a browser already running with Lumen's profile (from earlier) is reused
        let mut ws = read_port_file(&dir).and_then(|(p, path)| connect(p, &path).ok());
        let fresh = ws.is_none();
        let mut name = "Browser";
        if ws.is_none() {
            let (exe, label) = find_browser().ok_or_else(|| {
                "Couldn't find Microsoft Edge or Google Chrome. Please install one of them (Edge comes with Windows).".to_string()
            })?;
            name = label;
            let _ = std::fs::remove_file(dir.join("DevToolsActivePort"));
            let mut cmd = std::process::Command::new(&exe);
            cmd.arg(format!("--user-data-dir={}", dir.display()))
                .arg("--remote-debugging-port=0")
                .args(["--no-first-run", "--no-default-browser-check", "--disable-sync", "--hide-crash-restore-bubble"])
                .arg("about:blank");
            #[cfg(unix)]
            if std::env::var_os("LUMEN_BROWSER_NO_SANDBOX").is_some() {
                cmd.arg("--no-sandbox");
            }
            cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            cmd.spawn().map_err(|e| format!("couldn't start {label}: {e}"))?;
            let start = Instant::now();
            while ws.is_none() && start.elapsed() < Duration::from_secs(25) {
                std::thread::sleep(Duration::from_millis(150));
                ws = read_port_file(&dir).and_then(|(p, path)| connect(p, &path).ok());
            }
        }
        let ws = ws.ok_or("The browser started but didn't answer. Close any open Lumen browser windows and try again.")?;
        let state = Arc::new(Mutex::new(PageState { alive: true, connected: true, loading: true, browser_name: name.into(), ..Default::default() }));
        let (tx, rx) = channel();
        let (ready_tx, ready_rx) = channel();
        let st = state.clone();
        let start_url = url.to_string();
        std::thread::Builder::new().name("lumen-browser".into()).spawn(move || {
            let mut w = Worker::new(ws, st);
            match w.open_page_in(&start_url, fresh) {
                Ok(()) => {
                    let _ = ready_tx.send(Ok(()));
                    w.run(rx);
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            }
        }).map_err(|e| e.to_string())?;
        ready_rx.recv_timeout(Duration::from_secs(20)).map_err(|_| "The browser didn't open the page.".to_string())??;
        Ok(Browser { tx, state })
    }

    pub fn connected(&self) -> bool {
        self.state.lock().map(|s| s.connected).unwrap_or(false)
    }

    pub fn alive(&self) -> bool {
        self.state.lock().map(|s| s.alive).unwrap_or(false)
    }

    pub fn page(&self) -> PageState {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn navigate(&self, url: &str) {
        let _ = self.tx.send(Req::Navigate(url.to_string()));
    }

    pub fn back(&self) {
        let _ = self.tx.send(Req::History(-1));
    }

    pub fn forward(&self) {
        let _ = self.tx.send(Req::History(1));
    }

    pub fn reload(&self) {
        let _ = self.tx.send(Req::Reload);
    }

    pub fn bring_to_front(&self) {
        let _ = self.tx.send(Req::Front);
    }

    /// Run JavaScript in the page and get its (JSON) result. Blocks.
    pub fn eval(&self, js: &str, promise: bool, timeout: Duration) -> Result<Value, String> {
        let (reply, rx) = channel();
        self.tx.send(Req::Eval { js: js.to_string(), promise, reply }).map_err(|_| "The browser was closed.".to_string())?;
        rx.recv_timeout(timeout).map_err(|_| "The page took too long to answer.".to_string())?
    }

    /// An image's bytes, the most reliable way available (see the module notes). Blocks; call from a worker.
    pub fn fetch(&self, url: &str, referer: &str, convert: bool) -> Result<Vec<u8>, String> {
        if let Some(b64) = url.strip_prefix("data:").and_then(|d| d.split_once(";base64,").map(|x| x.1)) {
            return base64::engine::general_purpose::STANDARD.decode(b64.trim()).map_err(|e| e.to_string());
        }
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err("Only web addresses can be downloaded.".into());
        }
        let mut problems = Vec::new();
        if !convert {
            // 1 + 2: from the page's memory, else directly with the browser's identity
            match self.ask_fetch(url, false, true) {
                Ok(b) => return Ok(b),
                Err(e) => problems.push(e),
            }
            match self.direct(url, referer) {
                Ok(b) => return Ok(b),
                Err(e) => problems.push(e),
            }
        }
        // 3: the browser itself opens the image
        self.ask_fetch(url, convert, false).map_err(|e| {
            problems.push(e);
            problems.into_iter().find(|p| !p.is_empty() && p != "not cached").unwrap_or_else(|| "Couldn't download it.".into())
        })
    }

    fn ask_fetch(&self, url: &str, convert: bool, cache_only: bool) -> Result<Vec<u8>, String> {
        let (reply, rx) = channel();
        let u = if cache_only { format!("cache-only:{url}") } else { url.to_string() };
        self.tx.send(Req::Fetch(FetchJob { url: u, convert, reply })).map_err(|_| "The browser was closed.".to_string())?;
        // helper downloads queue up behind each other, so allow for the queue
        let wait = if cache_only { Duration::from_secs(30) } else { HELPER_TIMEOUT * 6 };
        rx.recv_timeout(wait).map_err(|_| "The browser took too long.".to_string())?
    }

    fn cookies(&self, url: &str) -> String {
        let (reply, rx) = channel();
        if self.tx.send(Req::Cookies { url: url.to_string(), reply }).is_err() {
            return String::new();
        }
        rx.recv_timeout(Duration::from_secs(5)).ok().and_then(|r| r.ok()).unwrap_or_default()
    }

    /// A plain download that looks like the browser: same user agent, cookies and referer.
    fn direct(&self, url: &str, referer: &str) -> Result<Vec<u8>, String> {
        let ua = self.page().user_agent;
        let mut req = ureq::get(url)
            .timeout(Duration::from_secs(30))
            .set("Accept", "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8")
            .set("Accept-Language", "en-GB,en;q=0.9")
            .set("Sec-Fetch-Dest", "image")
            .set("Sec-Fetch-Mode", "no-cors")
            .set("Sec-Fetch-Site", "cross-site");
        if !ua.is_empty() {
            req = req.set("User-Agent", &ua);
        }
        if !referer.is_empty() {
            req = req.set("Referer", referer);
        }
        let cookies = self.cookies(url);
        if !cookies.is_empty() {
            req = req.set("Cookie", &cookies);
        }
        let resp = req.call().map_err(|e| match e {
            ureq::Error::Status(code, r) => format!("HTTP {code} {}", r.status_text()),
            other => other.to_string(),
        })?;
        let ctype = resp.content_type().to_ascii_lowercase();
        if ctype.starts_with("text/html") {
            return Err("the site sent a web page instead of the image (probably a bot check)".into());
        }
        let mut data = Vec::new();
        use std::io::Read;
        resp.into_reader().take(MAX_IMAGE as u64 + 1).read_to_end(&mut data).map_err(|e| e.to_string())?;
        if data.len() > MAX_IMAGE {
            return Err("The image is larger than 60 MB.".into());
        }
        Ok(data)
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.tx.send(Req::Shutdown);
    }
}

// ------------------------------------------------------------------------------------------------ the worker
enum Pending {
    Ignore,
    Eval(Sender<Result<Value, String>>),
    Cookies(Sender<Result<String, String>>),
    CacheBody(Sender<Result<Vec<u8>, String>>),
    HelperCreated,
    HelperAttached(String),
    HelperWindow,
    HelperBody(usize),
    HelperPng(usize),
    History(i32),
    Title,
}

struct HelperJob {
    job: FetchJob,
    request: Option<String>,
    started: Instant,
    note: String,
}

struct Helper {
    target: String,
    session: String,
    job: Option<HelperJob>,
}

struct Worker {
    ws: Ws,
    next: u64,
    pending: HashMap<u64, Pending>,
    page_target: String,
    page_session: String,
    /// url → (requestId, finished): what the page itself loaded
    images: HashMap<String, (String, bool)>,
    request_url: HashMap<String, String>,
    helpers: Vec<Helper>,
    creating: usize,
    queue: VecDeque<FetchJob>,
    state: Arc<Mutex<PageState>>,
    closed: bool,
}

impl Worker {
    fn new(ws: Ws, state: Arc<Mutex<PageState>>) -> Worker {
        Worker {
            ws,
            next: 1,
            pending: HashMap::new(),
            page_target: String::new(),
            page_session: String::new(),
            images: HashMap::new(),
            request_url: HashMap::new(),
            helpers: Vec::new(),
            creating: 0,
            queue: VecDeque::new(),
            state,
            closed: false,
        }
    }

    fn send(&mut self, method: &str, params: Value, session: Option<&str>, pending: Pending) -> u64 {
        let id = self.next;
        self.next += 1;
        let mut msg = json!({"id": id, "method": method, "params": params});
        if let Some(s) = session.filter(|s| !s.is_empty()) {
            msg["sessionId"] = json!(s);
        }
        self.pending.insert(id, pending);
        if self.ws.send(Message::text(msg.to_string())).is_err() {
            self.closed = true;
        }
        id
    }

    /// Send and wait for the answer (only used while setting up).
    fn request(&mut self, method: &str, params: Value, session: Option<&str>) -> Result<Value, String> {
        let id = self.send(method, params, session, Pending::Ignore);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(15) && !self.closed {
            if let Some(msg) = self.read() {
                if msg.get("id").and_then(Value::as_u64) == Some(id) {
                    self.pending.remove(&id);
                    if let Some(e) = msg.get("error") {
                        return Err(e["message"].as_str().unwrap_or("error").to_string());
                    }
                    return Ok(msg["result"].clone());
                }
                self.handle(msg);
            }
        }
        Err("The browser didn't answer.".into())
    }

    fn read(&mut self) -> Option<Value> {
        match self.ws.read() {
            Ok(Message::Text(t)) => serde_json::from_str(t.as_str()).ok(),
            Ok(_) => None,
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => None,
            Err(_) => {
                self.closed = true;
                None
            }
        }
    }

    fn open_page(&mut self, url: &str) -> Result<(), String> {
        self.open_page_in(url, false)
    }

    /// `reuse_blank`: a browser Lumen just started has one empty tab - use it instead of opening a second window.
    fn open_page_in(&mut self, url: &str, reuse_blank: bool) -> Result<(), String> {
        if let Ok(v) = self.request("Browser.getVersion", json!({}), None) {
            if let Ok(mut s) = self.state.lock() {
                s.user_agent = v["userAgent"].as_str().unwrap_or("").to_string();
                let product = v["product"].as_str().unwrap_or("");
                if product.contains("Edg") {
                    s.browser_name = "Microsoft Edge".into();
                } else if product.contains("Chrome") && s.browser_name == "Browser" {
                    s.browser_name = "Google Chrome".into();
                }
            }
        }
        let _ = self.request("Target.setDiscoverTargets", json!({"discover": true}), None);
        let blank = if reuse_blank {
            self.request("Target.getTargets", json!({}), None).ok().and_then(|v| {
                v["targetInfos"].as_array()?.iter()
                    .find(|t| t["type"] == "page" && t["attached"] != true && matches!(t["url"].as_str(), Some("about:blank") | Some("chrome://newtab/") | Some("edge://newtab/")))
                    .and_then(|t| t["targetId"].as_str().map(str::to_string))
            })
        } else {
            None
        };
        self.page_target = match blank {
            Some(t) => t,
            None => {
                let t = self.request("Target.createTarget", json!({"url": "about:blank", "newWindow": true}), None)?;
                t["targetId"].as_str().unwrap_or("").to_string()
            }
        };
        let a = self.request("Target.attachToTarget", json!({"targetId": self.page_target, "flatten": true}), None)?;
        self.page_session = a["sessionId"].as_str().unwrap_or("").to_string();
        let s = self.page_session.clone();
        self.request("Page.enable", json!({}), Some(&s))?;
        // keep what the page loads in memory so images can be read back exactly
        self.request("Network.enable", json!({"maxTotalBufferSize": 200_000_000, "maxResourceBufferSize": 40_000_000}), Some(&s))?;
        self.request("Page.navigate", json!({"url": url}), Some(&s))?;
        let _ = self.request("Page.bringToFront", json!({}), Some(&s));
        Ok(())
    }

    fn run(&mut self, rx: Receiver<Req>) {
        while !self.closed {
            loop {
                match rx.try_recv() {
                    Ok(Req::Shutdown) => {
                        self.cleanup();
                        return;
                    }
                    Ok(r) => self.request_from_ui(r),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(_) => {
                        self.cleanup();
                        return;
                    }
                }
            }
            // read everything waiting (each read waits at most 30 ms)
            for _ in 0..200 {
                match self.read() {
                    Some(m) => self.handle(m),
                    None => break,
                }
            }
            self.check_helpers();
        }
        if let Ok(mut s) = self.state.lock() {
            s.alive = false;
            s.connected = false;
        }
        for h in &mut self.helpers {
            if let Some(j) = h.job.take() {
                let _ = j.job.reply.send(Err("The browser was closed.".into()));
            }
        }
        for j in self.queue.drain(..) {
            let _ = j.reply.send(Err("The browser was closed.".into()));
        }
    }

    fn cleanup(&mut self) {
        // helper tabs are Lumen's own: close them; the person's page stays open
        let targets: Vec<String> = self.helpers.iter().map(|h| h.target.clone()).collect();
        for t in targets {
            self.send("Target.closeTarget", json!({"targetId": t}), None, Pending::Ignore);
        }
        let _ = self.ws.flush();
        let _ = self.ws.close(None);
    }

    fn page_alive(&self) -> bool {
        self.state.lock().map(|s| s.alive).unwrap_or(false)
    }

    fn request_from_ui(&mut self, r: Req) {
        let s = self.page_session.clone();
        let alive = self.page_alive();
        match r {
            Req::Navigate(url) if alive => {
                self.send("Page.navigate", json!({"url": url}), Some(&s), Pending::Ignore);
            }
            Req::Navigate(url) => {
                // the person closed the tab: open a new one
                if self.open_page(&url).is_ok() {
                    if let Ok(mut st) = self.state.lock() {
                        st.alive = true;
                    }
                }
            }
            Req::History(d) if alive => {
                self.send("Page.getNavigationHistory", json!({}), Some(&s), Pending::History(d));
            }
            Req::Reload if alive => {
                self.send("Page.reload", json!({}), Some(&s), Pending::Ignore);
            }
            Req::Front if alive => {
                self.send("Page.bringToFront", json!({}), Some(&s), Pending::Ignore);
            }
            Req::Eval { js, promise, reply } => {
                if !alive {
                    let _ = reply.send(Err("The browser tab was closed - open a page first.".into()));
                    return;
                }
                self.send("Runtime.evaluate", json!({"expression": js, "returnByValue": true, "awaitPromise": promise,
                                                     "userGesture": true}), Some(&s), Pending::Eval(reply));
            }
            Req::Cookies { url, reply } => {
                self.send("Network.getCookies", json!({"urls": [url]}), Some(&s), Pending::Cookies(reply));
            }
            Req::Fetch(job) => {
                if let Some(url) = job.url.strip_prefix("cache-only:") {
                    match self.images.get(url) {
                        Some((rid, true)) if alive => {
                            let rid = rid.clone();
                            self.send("Network.getResponseBody", json!({"requestId": rid}), Some(&s), Pending::CacheBody(job.reply));
                        }
                        _ => {
                            let _ = job.reply.send(Err("not cached".into()));
                        }
                    }
                    return;
                }
                self.queue.push_back(job);
                self.pump();
            }
            _ => {}
        }
    }

    // ---------------------------------------------------------------- helper tabs
    fn pump(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        if self.helpers.len() + self.creating < HELPERS {
            self.creating += 1;
            self.send("Target.createTarget", json!({"url": "about:blank", "newWindow": true, "background": true}), None, Pending::HelperCreated);
        }
        while let Some(i) = self.helpers.iter().position(|h| h.job.is_none() && !h.session.is_empty()) {
            let Some(job) = self.queue.pop_front() else { break };
            let session = self.helpers[i].session.clone();
            let url = job.url.clone();
            self.helpers[i].job = Some(HelperJob { job, request: None, started: Instant::now(), note: String::new() });
            self.send("Page.navigate", json!({"url": url}), Some(&session), Pending::Ignore);
        }
    }

    fn finish_helper(&mut self, i: usize, r: Result<Vec<u8>, String>) {
        if let Some(j) = self.helpers.get_mut(i).and_then(|h| h.job.take()) {
            let _ = j.job.reply.send(r);
        }
        let s = self.helpers[i].session.clone();
        // leave nothing heavy loaded in the helper
        self.send("Page.navigate", json!({"url": "about:blank"}), Some(&s), Pending::Ignore);
        self.pump();
    }

    fn check_helpers(&mut self) {
        let late: Vec<(usize, String)> = self.helpers.iter().enumerate()
            .filter_map(|(i, h)| h.job.as_ref().filter(|j| j.started.elapsed() > HELPER_TIMEOUT).map(|j| (i, j.note.clone())))
            .collect();
        for (i, note) in late {
            let msg = if note.is_empty() { "The browser couldn't load it in time.".to_string() } else { note };
            self.finish_helper(i, Err(msg));
        }
    }

    fn helper_index(&self, session: &str) -> Option<usize> {
        self.helpers.iter().position(|h| h.session == session)
    }

    // ---------------------------------------------------------------- messages
    fn handle(&mut self, msg: Value) {
        if let Some(id) = msg.get("id").and_then(Value::as_u64) {
            let Some(p) = self.pending.remove(&id) else { return };
            let err = msg.get("error").map(|e| e["message"].as_str().unwrap_or("error").to_string());
            let res = &msg["result"];
            match p {
                Pending::Ignore => {}
                Pending::Eval(reply) => {
                    let r = match err {
                        Some(e) => Err(e),
                        None if res.get("exceptionDetails").is_some() => {
                            Err(res["exceptionDetails"]["exception"]["description"].as_str()
                                .or(res["exceptionDetails"]["text"].as_str()).unwrap_or("script error").to_string())
                        }
                        None => Ok(res["result"]["value"].clone()),
                    };
                    let _ = reply.send(r);
                }
                Pending::Cookies(reply) => {
                    let c = res["cookies"].as_array().map(|a| a.iter().filter_map(|c| {
                        Some(format!("{}={}", c["name"].as_str()?, c["value"].as_str()?))
                    }).collect::<Vec<_>>().join("; ")).unwrap_or_default();
                    let _ = reply.send(Ok(c));
                }
                Pending::CacheBody(reply) => {
                    let _ = reply.send(match err {
                        Some(e) => Err(e),
                        None => decode_body(res),
                    });
                }
                Pending::HelperCreated => {
                    if res["targetId"].as_str().is_none() {
                        self.creating = self.creating.saturating_sub(1);
                    }
                    if let Some(t) = res["targetId"].as_str() {
                        let t = t.to_string();
                        self.send("Target.attachToTarget", json!({"targetId": t, "flatten": true}), None, Pending::HelperAttached(t.clone()));
                        self.send("Browser.getWindowForTarget", json!({"targetId": t}), None, Pending::HelperWindow);
                    }
                }
                Pending::HelperAttached(target) => {
                    // only now is it counted as a helper (until then it's "being created")
                    self.creating = self.creating.saturating_sub(1);
                    if let Some(s) = res["sessionId"].as_str() {
                        let s = s.to_string();
                        self.send("Network.enable", json!({"maxTotalBufferSize": 100_000_000, "maxResourceBufferSize": 60_000_000}), Some(&s), Pending::Ignore);
                        self.send("Page.enable", json!({}), Some(&s), Pending::Ignore);
                        self.helpers.push(Helper { target, session: s, job: None });
                        self.pump();
                    }
                }
                Pending::HelperWindow => {
                    // tuck the helper window away
                    if let Some(w) = res["windowId"].as_i64() {
                        self.send("Browser.setWindowBounds", json!({"windowId": w, "bounds": {"windowState": "minimized"}}), None, Pending::Ignore);
                    }
                }
                Pending::HelperBody(i) => {
                    let r = match err {
                        Some(e) => Err(e),
                        None => decode_body(res),
                    };
                    self.finish_helper(i, r);
                }
                Pending::HelperPng(i) => {
                    let r = match (err, res["result"]["value"].as_str()) {
                        (Some(e), _) => Err(e),
                        (None, Some(b64)) => base64::engine::general_purpose::STANDARD.decode(b64).map_err(|e| e.to_string()),
                        (None, None) => Err("The browser couldn't show that image.".into()),
                    };
                    self.finish_helper(i, r);
                }
                Pending::Title => {
                    if let (Some(t), Ok(mut st)) = (res["result"]["value"].as_str(), self.state.lock()) {
                        st.title = t.to_string();
                    }
                }
                Pending::History(d) => {
                    let cur = res["currentIndex"].as_i64().unwrap_or(0) + d as i64;
                    if let Some(e) = res["entries"].as_array().and_then(|a| a.get(cur.max(0) as usize)) {
                        if cur >= 0 {
                            let id = e["id"].clone();
                            let s = self.page_session.clone();
                            self.send("Page.navigateToHistoryEntry", json!({"entryId": id}), Some(&s), Pending::Ignore);
                        }
                    }
                }
            }
            return;
        }
        let method = msg["method"].as_str().unwrap_or("");
        let session = msg["sessionId"].as_str().unwrap_or("").to_string();
        let p = &msg["params"];
        if session == self.page_session && !session.is_empty() {
            match method {
                "Network.responseReceived" => {
                    if p["type"] == "Image" || p["response"]["mimeType"].as_str().unwrap_or("").starts_with("image/") {
                        let url = p["response"]["url"].as_str().unwrap_or("").to_string();
                        let rid = p["requestId"].as_str().unwrap_or("").to_string();
                        if !url.is_empty() && p["response"]["status"].as_i64().unwrap_or(0) < 400 {
                            self.request_url.insert(rid.clone(), url.clone());
                            self.images.insert(url, (rid, false));
                        }
                    }
                }
                "Network.loadingFinished" => {
                    if let Some(url) = p["requestId"].as_str().and_then(|r| self.request_url.get(r)).cloned() {
                        if let Some(e) = self.images.get_mut(&url) {
                            e.1 = true;
                        }
                    }
                }
                "Page.frameStartedLoading" => {
                    if let Ok(mut s) = self.state.lock() {
                        s.loading = true;
                    }
                }
                "Page.loadEventFired" | "Page.frameStoppedLoading" => {
                    if let Ok(mut s) = self.state.lock() {
                        s.loading = false;
                    }
                    let s = self.page_session.clone();
                    self.send("Runtime.evaluate", json!({"expression": "document.title", "returnByValue": true}), Some(&s), Pending::Title);
                }
                "Page.frameNavigated" => {
                    if p["frame"].get("parentId").is_none() {
                        // a new page: forget the old page's images (the browser drops their bodies too)
                        if self.images.len() > 5000 {
                            self.images.clear();
                            self.request_url.clear();
                        }
                        if let Ok(mut s) = self.state.lock() {
                            s.url = p["frame"]["url"].as_str().unwrap_or("").to_string();
                        }
                    }
                }
                _ => {}
            }
            return;
        }
        if let Some(i) = self.helper_index(&session).filter(|_| !session.is_empty()) {
            if debug() && method.starts_with("Network.") {
                eprintln!("[helper {i}] {method} {} {} {}", p["type"], p["response"]["status"], p["requestId"]);
            }
            let Some(job) = self.helpers[i].job.as_mut() else { return };
            match method {
                "Network.responseReceived" if p["type"] == "Document" => {
                    let status = p["response"]["status"].as_i64().unwrap_or(0);
                    let mime = p["response"]["mimeType"].as_str().unwrap_or("").to_string();
                    if mime.starts_with("text/html") {
                        // a bot check or error page: these usually redirect to the image once they're happy
                        job.note = if status >= 400 { format!("HTTP {status} (the site refused the browser too)") } else { "the site showed a check page instead of the image".into() };
                        job.request = None;
                    } else if status >= 400 {
                        job.note = format!("HTTP {status}");
                        job.request = None;
                    } else {
                        job.request = p["requestId"].as_str().map(str::to_string);
                    }
                }
                "Network.loadingFinished" => {
                    if job.request.is_some() && p["requestId"].as_str() == job.request.as_deref() {
                        let rid = job.request.clone().unwrap();
                        let convert = job.job.convert;
                        let s = self.helpers[i].session.clone();
                        if convert {
                            self.send("Runtime.evaluate", json!({"expression": TO_PNG_JS, "returnByValue": true, "awaitPromise": true}), Some(&s), Pending::HelperPng(i));
                        } else {
                            self.send("Network.getResponseBody", json!({"requestId": rid}), Some(&s), Pending::HelperBody(i));
                        }
                    }
                }
                "Network.loadingFailed" => {
                    if job.request.is_some() && p["requestId"].as_str() == job.request.as_deref() {
                        let why = p["errorText"].as_str().unwrap_or("failed").to_string();
                        self.finish_helper(i, Err(format!("The browser couldn't load it ({why}).")));
                    }
                }
                _ => {}
            }
            return;
        }
        match method {
            "Target.targetInfoChanged" => {
                let info = &p["targetInfo"];
                if info["targetId"].as_str() == Some(&self.page_target) {
                    if let Ok(mut s) = self.state.lock() {
                        s.title = info["title"].as_str().unwrap_or("").to_string();
                        s.url = info["url"].as_str().unwrap_or("").to_string();
                    }
                }
            }
            "Target.targetDestroyed" | "Target.detachedFromTarget" => {
                let id = p["targetId"].as_str().or(p["sessionId"].as_str()).unwrap_or("");
                if id == self.page_target || id == self.page_session {
                    if let Ok(mut s) = self.state.lock() {
                        s.alive = false;
                    }
                }
                // a helper closed by hand: forget it (its job fails and a new helper is made when needed)
                if let Some(i) = self.helpers.iter().position(|h| h.target == id || h.session == id) {
                    let h = self.helpers.remove(i);
                    if let Some(j) = h.job {
                        self.queue.push_front(j.job);
                    }
                    self.pump();
                }
            }
            _ => {}
        }
    }
}

fn debug() -> bool {
    static D: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *D.get_or_init(|| std::env::var_os("LUMEN_DEBUG_BROWSER").is_some())
}

fn decode_body(res: &Value) -> Result<Vec<u8>, String> {
    let body = res["body"].as_str().unwrap_or("");
    let data = if res["base64Encoded"].as_bool().unwrap_or(false) {
        base64::engine::general_purpose::STANDARD.decode(body).map_err(|e| e.to_string())?
    } else {
        body.as_bytes().to_vec()
    };
    if data.is_empty() {
        return Err("The browser had no data for it.".into());
    }
    if data.len() > MAX_IMAGE {
        return Err("The image is larger than 60 MB.".into());
    }
    Ok(data)
}
