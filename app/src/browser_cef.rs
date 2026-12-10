//! Lary's browser engine: Chromium, run by Lary itself through the
//! Chromium Embedded Framework, the way an Electron app runs its views. Each
//! page tab is a Chromium browser made as a child window of a frame laid
//! over the Browser tab's area. Lary does what a browser's own chrome
//! would: it shows its own page for an address that can't be reached,
//! opens pop-ups and new windows as tabs, and DevTools in a tab; agents
//! drive the very same pages over the engine's DevTools port.
//!
//! The engine's runtime (libcef.dll and its files, about 410 MB) isn't part
//! of Lary's program: it's fetched once per engine version into the
//! user's `%LOCALAPPDATA%\Lary\engine\<version>` and loaded on first use
//! (libcef.dll is delay-loaded). Its helper processes are this program,
//! started with `--type=…` (see [`subprocess`]).

#![cfg(windows)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use cef::*;
use serde_json::{json, Value};
use tokio::sync::mpsc::UnboundedSender;
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, CreateRoundRectRgn, CreateSolidBrush, DeleteObject, FillRect, GetStockObject, InvalidateRect, ScreenToClient, SetWindowRgn, HBRUSH, HDC, RGN_DIFF, WHITE_BRUSH};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, SetDllDirectoryW};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetAsyncKeyState, GetFocus, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetAncestor, GetClientRect, LoadCursorW, PostMessageW, SetCursor, SetLayeredWindowAttributes, SetWindowTextW, GA_ROOT, IDC_ARROW, IDC_SIZENS, IDC_SIZEWE, GetCursorPos, GetWindowThreadProcessId, GetWindowRect, IsChild, IsWindowVisible, RegisterClassW, SetWindowPos, WindowFromPoint, HWND_TOP,
    LWA_ALPHA, SET_WINDOW_POS_FLAGS, SWP_ASYNCWINDOWPOS, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, WA_CLICKACTIVE, WA_INACTIVE, WM_ACTIVATE, WM_CAPTURECHANGED, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_ERASEBKGND, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_SETFOCUS,
    WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOPARENTNOTIFY, WS_VISIBLE,
};

use crate::browser_host::{Area, DevtoolsLayout, Dock, Ev, Hole};

// ------------------------------------------------------------- the engine

/// The engine this build runs on: the runtime version it needs.
pub fn version() -> &'static str {
    static V: OnceLock<String> = OnceLock::new();
    V.get_or_init(|| {
        let raw = String::from_utf8_lossy(sys::CEF_VERSION).trim_end_matches('\0').to_string();
        raw.split('+').next().unwrap_or(&raw).to_string()
    })
}

/// Where engine runtimes are kept: the user's own Lary folder, which
/// every install can write to (one for everyone can't write beside the
/// program).
pub fn root() -> PathBuf {
    crate::install::layout(crate::install::Scope::User).shared_dir.join("engine")
}

/// Where this build's engine runtime is: `<root>/<version>`
/// (`LARY_CEF_DIR` points elsewhere, for development).
pub fn dir() -> PathBuf {
    if let Some(d) = std::env::var_os("LARY_CEF_DIR") {
        return d.into();
    }
    root().join(version())
}

/// Remove runtimes of older engines, and unfinished downloads (at
/// startup, before the engine runs).
pub fn tidy() {
    let Ok(list) = std::fs::read_dir(root()) else { return };
    let ours = crate::version::Version::parse(version());
    for e in list.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let older = match (crate::version::Version::parse(&name), &ours) {
            (Some(v), Some(o)) => v < *o,
            _ => false,
        };
        if older || name.ends_with(".unpacking") || name.ends_with(".zip.part") {
            let p = e.path();
            let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
        }
    }
}

/// The engine's runtime is here.
pub fn present() -> bool {
    dir().join("libcef.dll").is_file()
}

/// Its profile: cookies, sign-ins, cache, and the DevTools port file the
/// agents' tools read.
pub fn profile() -> PathBuf {
    lary_agents::browser::engine_dir()
}

/// Let libcef.dll (delay-loaded) be found where the runtime is.
fn load_from_dir() {
    let d = dir();
    unsafe {
        let _ = SetDllDirectoryW(&HSTRING::from(d.as_os_str()));
    }
}

/// One of the engine's helper processes (renderer, GPU, …): this program
/// started with `--type=…`. Its exit code.
pub fn subprocess() -> i32 {
    if !present() {
        return 1;
    }
    load_from_dir();
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
    let args = args::Args::new();
    execute_process(Some(args.as_main_args()), None, std::ptr::null_mut())
}

pub fn is_subprocess(args: &[String]) -> bool {
    args.iter().any(|a| a.starts_with("--type="))
}

wrap_app! {
    struct EngineApp;

    impl App {
        fn on_before_command_line_processing(&self, _process_type: Option<&CefString>, command_line: Option<&mut CommandLine>) {
            let Some(cl) = command_line else { return };
            // Pages out of sight (other tabs, a closed panel) keep running:
            // agents work in them.
            cl.append_switch_with_value(Some(&CefString::from("disable-features")), Some(&CefString::from("CalculateNativeWinOcclusion")));
            cl.append_switch(Some(&CefString::from("disable-renderer-backgrounding")));
            cl.append_switch(Some(&CefString::from("disable-background-timer-throttling")));
            cl.append_switch(Some(&CefString::from("disable-backgrounding-occluded-windows")));
            // Lary's own browser: not the extensions other programs
            // register for Google Chrome on this computer.
            cl.append_switch(Some(&CefString::from("disable-extensions")));
        }
    }
}

static STARTED: OnceLock<bool> = OnceLock::new();

/// Start the engine (on the UI thread, once): whether it runs.
fn start() -> bool {
    *STARTED.get_or_init(|| match init() {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!("browser engine: {e}");
            emit(Ev::EngineFailed { error: e });
            false
        }
    })
}

fn init() -> Result<(), String> {
    if !present() {
        return Err("The browser engine isn't installed yet.".into());
    }
    load_from_dir();
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
    let args = args::Args::new();
    let profile = profile();
    std::fs::create_dir_all(&profile).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(profile.join("DevToolsActivePort"));
    let port = free_port();
    let d = dir();
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let s = |p: &std::path::Path| CefString::from(p.to_string_lossy().as_ref());
    let settings = Settings {
        no_sandbox: 1,
        multi_threaded_message_loop: 1,
        browser_subprocess_path: s(&exe),
        root_cache_path: s(&profile),
        cache_path: s(&profile),
        persist_session_cookies: 1,
        resources_dir_path: s(&d),
        locales_dir_path: s(&d.join("locales")),
        log_file: s(&profile.join("engine.log")),
        log_severity: LogSeverity::WARNING,
        remote_debugging_port: port as i32,
        background_color: 0xFFFF_FFFF,
        ..Default::default()
    };
    let mut app = EngineApp::new();
    if initialize(Some(args.as_main_args()), Some(&settings), Some(&mut app), std::ptr::null_mut()) != 1 {
        return Err("The browser engine didn't start.".into());
    }
    // The agents' tools find the pages through the DevTools port.
    std::thread::spawn(move || announce(port, profile));
    Ok(())
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map(|a| a.port()).unwrap_or(9229)
}

/// Write the DevTools port file once the engine answers on its port.
fn announce(port: u16, profile: PathBuf) {
    let until = Instant::now() + Duration::from_secs(20);
    while Instant::now() < until {
        if let Ok(mut s) = std::net::TcpStream::connect(("127.0.0.1", port)) {
            use std::io::{Read, Write};
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = s.write_all(format!("GET /json/version HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").as_bytes());
            let mut body = String::new();
            let _ = s.read_to_string(&mut body);
            if let Some(v) = body.split("\r\n\r\n").nth(1).and_then(|b| serde_json::from_str::<Value>(b.trim()).ok()) {
                if let Some(ws) = v["webSocketDebuggerUrl"].as_str() {
                    let path = ws.splitn(4, '/').nth(3).map(|p| format!("/{p}")).unwrap_or_default();
                    let _ = std::fs::write(profile.join("DevToolsActivePort"), format!("{port}\n{path}"));
                    return;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

// ------------------------------------------------------------- fetching it

/// The engine's runtime for this version, published as a release of its
/// own (it changes far less often than Lary): the archive and its
/// checksum, under each name it may be published as. Engines published
/// before the rename are named `Larrier-engine-…`; later ones `Lary-engine-…`.
fn sources() -> Vec<(String, String)> {
    let v = version();
    ["Lary", "Larrier"]
        .into_iter()
        .map(|name| {
            let base = format!("https://github.com/{}/releases/download/engine-{v}/{name}-engine-{v}-windows-x64.zip", crate::update::repo());
            (base.clone(), format!("{base}.sha256"))
        })
        .collect()
}

static FETCHING: AtomicBool = AtomicBool::new(false);

/// Fetch the runtime if it isn't here (in the background, once at a time),
/// reporting progress, then start what waited for it.
pub fn ensure() {
    if present() || FETCHING.swap(true, Ordering::SeqCst) {
        return;
    }
    dioxus::core::spawn_forever(async {
        let r = fetch(|done, total| emit(Ev::EngineProgress { done, total })).await;
        FETCHING.store(false, Ordering::SeqCst);
        match r {
            Ok(()) => emit(Ev::EngineReady),
            Err(e) => emit(Ev::EngineFailed { error: format!("Couldn't get the browser engine: {e}") }),
        }
    });
}

async fn fetch(progress: impl Fn(u64, u64)) -> Result<(), String> {
    use sha2::Digest;
    let client = reqwest::Client::builder().user_agent(concat!("Lary/", env!("CARGO_PKG_VERSION"))).build().map_err(|e| e.to_string())?;
    // The first name the release has a checksum under.
    let mut found = None;
    let mut last_err = String::new();
    for (url, sha_url) in sources() {
        match client.get(&sha_url).send().await.and_then(|r| r.error_for_status()) {
            Ok(r) => {
                found = Some((url, r.text().await.map_err(|e| e.to_string())?));
                break;
            }
            Err(e) => last_err = e.to_string(),
        }
    }
    let (url, want) = found.ok_or(last_err)?;
    let want = want.split_whitespace().next().unwrap_or("").to_lowercase();
    let mut resp = client.get(&url).send().await.map_err(|e| e.to_string())?.error_for_status().map_err(|e| e.to_string())?;
    let total = resp.content_length().unwrap_or(0);
    let target = dir();
    let parent = target.parent().map(|p| p.to_path_buf()).ok_or("no folder for the engine")?;
    std::fs::create_dir_all(&parent).map_err(|e| e.to_string())?;
    let zip = parent.join(format!("{}.zip.part", version()));
    let mut file = std::fs::File::create(&zip).map_err(|e| e.to_string())?;
    let mut hash = sha2::Sha256::new();
    let mut done = 0u64;
    let mut last = Instant::now();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        use std::io::Write;
        file.write_all(&chunk).map_err(|e| e.to_string())?;
        hash.update(&chunk);
        done += chunk.len() as u64;
        if last.elapsed() > Duration::from_millis(150) {
            last = Instant::now();
            progress(done, total);
        }
    }
    drop(file);
    let got = format!("{:x}", hash.finalize());
    if got != want {
        let _ = std::fs::remove_file(&zip);
        return Err("the download doesn't match its published checksum".into());
    }
    progress(total, total);
    // Unpacked beside its final place, then moved in whole.
    let tmp = parent.join(format!("{}.unpacking", version()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let (z, t) = (zip.clone(), tmp.clone());
    let ok = tokio::task::spawn_blocking(move || {
        let mut c = std::process::Command::new("tar");
        c.arg("-xf").arg(&z).arg("-C").arg(&t);
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000);
        }
        c.status().map(|s| s.success()).unwrap_or(false)
    })
    .await
    .unwrap_or(false);
    let _ = std::fs::remove_file(&zip);
    if !ok || !tmp.join("libcef.dll").is_file() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err("the engine couldn't be unpacked".into());
    }
    let _ = std::fs::remove_dir_all(&target);
    std::fs::rename(&tmp, &target).map_err(|e| e.to_string())?;
    Ok(())
}

// ------------------------------------------------------------- the pages

#[derive(Default)]
struct Page {
    browser: Option<Browser>,
    hwnd: isize,
    /// Its DevTools target (for the agents' tools), once asked.
    target: Option<String>,
    /// Keeps its DevTools messages coming.
    observer: Option<Registration>,
    /// Chromium's DevTools for it, while open.
    tools: Option<Tools>,
    /// Its DevTools close to open again elsewhere (the user moved them
    /// between docked and a window).
    reopen_tools: bool,
    /// What was asked of it while its page was still being made (many tabs
    /// coming back at once): done once it's there.
    waiting: Vec<Cmd>,
}

/// A page's DevTools: docked beside it in the frame, or a window of its own.
struct Tools {
    browser: Browser,
    /// Its window (0 until Chromium has made it).
    hwnd: isize,
    window: bool,
}

struct Shared {
    frame: isize,
    /// Where the frame goes (x, y, width, height), when a page shows.
    rect: Option<(i32, i32, i32, i32)>,
    size: (i32, i32),
    shown: Option<u64>,
    /// Where the frame is cut away for what the app draws over the page
    /// (frame pixels: x, y, width, height, corner radius), as applied.
    holes: Vec<(i32, i32, i32, i32, i32)>,
    /// Of those, the unlock button's.
    unlock: Option<RECT>,
}

static PAGES: Mutex<Option<HashMap<u64, Page>>> = Mutex::new(None);
static SHARED: Mutex<Option<Shared>> = Mutex::new(None);
static EVENTS: OnceLock<UnboundedSender<Ev>> = OnceLock::new();
static ANNOTATE: OnceLock<String> = OnceLock::new();
static MAIN: AtomicIsize = AtomicIsize::new(0);
/// Commands that came before the engine was there.
static QUEUED: Mutex<Vec<Cmd>> = Mutex::new(Vec::new());
/// Tabs the engine opens itself (pop-ups): ids of their own.
static NEXT_ID: AtomicU64 = AtomicU64::new(1 << 40);
/// Where DevTools goes and how big, as the user left it.
static TOOLS_AT: Mutex<Option<DevtoolsLayout>> = Mutex::new(None);
/// The side they were last docked on (where they go when their own window
/// closes), as DevTools names it.
static LAST_DOCKED: Mutex<String> = Mutex::new(String::new());
/// Lary's theme is dark (the frame's own color, between page and DevTools).
static DARK: AtomicBool = AtomicBool::new(false);

fn tools_at() -> DevtoolsLayout {
    TOOLS_AT.lock().unwrap().unwrap_or_default()
}

fn pages<R>(f: impl FnOnce(&mut HashMap<u64, Page>) -> R) -> R {
    let mut g = PAGES.lock().unwrap();
    f(g.get_or_insert_with(HashMap::new))
}

fn emit(ev: Ev) {
    if let Some(tx) = EVENTS.get() {
        let _ = tx.send(ev);
    }
}

/// Off to the side: still rendering, out of sight.
const AWAY: i32 = -40_000;

/// A window's place: x, y, width, height.
type Place = (i32, i32, i32, i32);

/// Where each page's and docked DevTools' window was last put.
static PLACED: Mutex<Option<HashMap<isize, Place>>> = Mutex::new(None);

/// A window just made (its handle may be one a closed window had): placed
/// anew.
fn fresh(h: isize) {
    if let Some(p) = PLACED.lock().unwrap().as_mut() {
        p.remove(&h);
    }
}

/// Called by the browser host first: the app's window, where pages' news
/// goes, and the annotate script.
pub fn setup(main: isize, events: UnboundedSender<Ev>, annotate_js: String) {
    MAIN.store(main, Ordering::Relaxed);
    let _ = EVENTS.set(events);
    let _ = ANNOTATE.set(annotate_js);
}

/// What the UI asks of the engine.
pub enum Cmd {
    NewTab { id: u64, url: String },
    Close { id: u64 },
    Navigate { id: u64, url: String },
    History { id: u64, back: bool },
    Reload { id: u64 },
    Stop { id: u64 },
    DevTools { id: u64 },
    Script { id: u64, js: String },
}

/// Do `cmd` (from the UI thread): the engine starts with the first, once
/// its runtime is here; until then commands wait.
pub fn send(cmd: Cmd) {
    if !present() {
        QUEUED.lock().unwrap().push(cmd);
        ensure();
        return;
    }
    if !ensure_frame() || !start() {
        return;
    }
    on_ui(move || run(cmd));
}

/// The runtime arrived: run what waited for it (UI thread).
pub fn flush() {
    let cmds: Vec<Cmd> = std::mem::take(&mut *QUEUED.lock().unwrap());
    for c in cmds {
        send(c);
    }
}

type Job = Box<dyn FnOnce() + Send>;

wrap_task! {
    struct RunJob {
        job: Arc<Mutex<Option<Job>>>,
    }

    impl Task {
        fn execute(&self) {
            if let Some(job) = self.job.lock().unwrap().take() {
                job();
            }
        }
    }
}

/// Run `f` on the engine's UI thread (where browsers are made and driven).
/// Nothing is posted before the engine has started: a task it gets then
/// ends the whole program (CEF aborts on a task it can't read). What was
/// asked of a page before applies when the page is made (its input state
/// is kept in `LOCKED`, its commands wait in `QUEUED`).
fn on_ui(f: impl FnOnce() + Send + 'static) {
    if STARTED.get() != Some(&true) {
        return;
    }
    let mut t = RunJob::new(Arc::new(Mutex::new(Some(Box::new(f) as Job))));
    post_task(ThreadId::UI, Some(&mut t));
}

fn browser(id: u64) -> Option<Browser> {
    pages(|p| p.get(&id).and_then(|x| x.browser.clone()))
}

fn child_info() -> WindowInfo {
    let frame = SHARED.lock().unwrap().as_ref().map(|s| (s.frame, s.size)).unwrap_or((0, (1200, 800)));
    let parent = sys::HWND(frame.0 as *mut _);
    WindowInfo { runtime_style: RuntimeStyle::ALLOY, ..Default::default() }.set_as_child(parent, &Rect { x: AWAY, y: 0, width: frame.1 .0, height: frame.1 .1 })
}

fn run(cmd: Cmd) {
    // A tab whose page is still being made: what's asked of it waits.
    let tab = match &cmd {
        Cmd::Navigate { id, .. } | Cmd::History { id, .. } | Cmd::Reload { id } | Cmd::Stop { id } | Cmd::DevTools { id } | Cmd::Script { id, .. } => Some(*id),
        _ => None,
    };
    if let Some(id) = tab.filter(|id| browser(*id).is_none()) {
        pages(|p| {
            if let Some(x) = p.get_mut(&id) {
                x.waiting.push(cmd);
            }
        });
        return;
    }
    match cmd {
        Cmd::NewTab { id, url } => {
            pages(|p| {
                p.entry(id).or_default();
            });
            let mut client = PageClient::new(id, PAGE);
            browser_host_create_browser(Some(&child_info()), Some(&mut client), Some(&CefString::from(url.as_str())), Some(&BrowserSettings::default()), None, None);
        }
        Cmd::Close { id } => {
            if let Some(b) = pages(|p| p.remove(&id)).and_then(|x| x.browser) {
                if let Some(h) = b.host() {
                    *LEAVING.lock().unwrap().get_or_insert_with(HashMap::new).entry(id).or_insert(0) += 1;
                    h.close_dev_tools();
                    h.close_browser(1);
                }
            }
        }
        Cmd::Navigate { id, url } => {
            if let Some(f) = browser(id).and_then(|b| b.main_frame()) {
                f.load_url(Some(&CefString::from(url.as_str())));
            }
        }
        Cmd::History { id, back } => {
            if let Some(b) = browser(id) {
                if back {
                    b.go_back();
                } else {
                    b.go_forward();
                }
            }
        }
        Cmd::Reload { id } => {
            if let Some(b) = browser(id) {
                b.reload();
            }
        }
        Cmd::Stop { id } => {
            if let Some(b) = browser(id) {
                b.stop_load();
            }
        }
        Cmd::DevTools { id } => toggle_tools(id, None),
        Cmd::Script { id, js } => {
            if let Some(f) = browser(id).and_then(|b| b.main_frame()) {
                f.execute_java_script(Some(&CefString::from(js.as_str())), Some(&CefString::from("")), 0);
            }
        }
    }
}

/// A browser was made for tab `id`: keep it, wire its DevTools messages,
/// mark its pages with their tab and the annotate script, and lay it out.
/// Tabs whose pages take no input from the user (their agent works there).
static LOCKED: Mutex<Option<std::collections::HashSet<u64>>> = Mutex::new(None);

fn locked(id: u64) -> bool {
    LOCKED.lock().unwrap().as_ref().is_some_and(|l| l.contains(&id))
}

/// Let the user's mouse and keys reach tab `id`'s page, or not. A page
/// window that's off takes no clicks or keys (nor do its children, Chromium's
/// own); the agent's input goes to the page directly, not through it.
pub fn set_input(id: u64, on: bool) {
    {
        let mut g = LOCKED.lock().unwrap();
        let l = g.get_or_insert_with(Default::default);
        if on {
            l.remove(&id);
        } else {
            l.insert(id);
        }
    }
    // The shade goes over the page, or away.
    lay_out();
    on_ui(move || apply_input(id));
}

/// On the engine's thread (its windows are).
fn apply_input(id: u64) {
    let Some(h) = pages(|p| p.get(&id).map(|x| x.hwnd)).filter(|h| *h != 0) else { return };
    let off = locked(id);
    unsafe {
        let page = HWND(h as *mut _);
        // Typing that was going to the page goes to the app instead.
        if off {
            let f = GetFocus();
            if !f.is_invalid() && (f == page || IsChild(page, f).as_bool()) {
                let main = MAIN.load(Ordering::Relaxed);
                if main != 0 {
                    let _ = SetFocus(Some(HWND(main as *mut _)));
                }
            }
        }
        let _ = EnableWindow(page, !off);
    }
}

fn created(id: u64, browser: Option<Browser>) {
    let Some(b) = browser else { return };
    let Some(host) = b.host() else { return };
    let hwnd = host.window_handle().0 as isize;
    let mut tools = PageTools::new(id);
    let observer = host.add_dev_tools_message_observer(Some(&mut tools));
    let gone = pages(|p| match p.get_mut(&id) {
        Some(page) => {
            page.browser = Some(b.clone());
            page.hwnd = hwnd;
            page.observer = observer;
            false
        }
        None => true,
    });
    if gone {
        // Its tab closed while it was being made.
        host.close_browser(1);
        return;
    }
    fresh(hwnd);
    lay_out();
    if locked(id) {
        apply_input(id);
    }
    let waiting = pages(|p| p.get_mut(&id).map(|x| std::mem::take(&mut x.waiting)).unwrap_or_default());
    for c in waiting {
        run(c);
    }
}

fn mark_js(id: u64) -> String {
    format!("Object.defineProperty(window, '__laryTab', {{ value: {id}, configurable: true }});")
}

/// What reaches Lary from a page's annotate script: a console message
/// starting with this (taken, never shown).
const POST: &str = "\u{1}lary-post:";

/// Lary's scripts for a page of tab `id`, run as it starts: its tab, the
/// annotate script, and the way that reports back (the console).
fn page_js(id: u64) -> String {
    let post = "if (!window.__laryPost) Object.defineProperty(window, '__laryPost', { value: (s) => console.debug('\\u0001lary-post:' + s), configurable: true });";
    format!("{}\n{post}\n{}", mark_js(id), ANNOTATE.get().cloned().unwrap_or_default())
}

/// Tab `id`'s browser closed by itself (the page closed it).
/// Tab `id`'s DevTools: opened where the user keeps them (at a point of the
/// page: the element there inspected), or closed. Engine UI thread.
fn toggle_tools(id: u64, at: Option<(i32, i32)>) {
    let Some(host) = browser(id).and_then(|b| b.host()) else { return };
    let open = pages(|p| p.get(&id).is_some_and(|x| x.tools.is_some()));
    if open && at.is_none() {
        host.close_dev_tools();
        return;
    }
    open_tools(&host, id, at);
}

fn open_tools(host: &BrowserHost, id: u64, at: Option<(i32, i32)>) {
    let window = tools_at().dock == Dock::Window;
    let info = if window {
        // A window of its own: Chrome's own undocked DevTools window (a
        // top-level window can't be Alloy-style).
        WindowInfo { runtime_style: RuntimeStyle::CHROME, ..Default::default() }.set_as_popup(sys::HWND(std::ptr::null_mut()), "DevTools")
    } else {
        child_info()
    };
    let mut client = PageClient::new(id, if window { WINDOW_TOOLS } else { DOCKED_TOOLS });
    let point = at.map(|(x, y)| Point { x, y });
    host.show_dev_tools(Some(&info), Some(&mut client), Some(&BrowserSettings::default()), point.as_ref());
}

/// DevTools were made for tab `tab`, docked or (`window`) in a window.
fn tools_created(tab: u64, browser: Option<Browser>, window: bool) {
    let Some(b) = browser else { return };
    let Some(host) = b.host() else { return };
    let hwnd = host.window_handle().0 as isize;
    let known = pages(|p| p.get_mut(&tab).map(|x| x.tools = Some(Tools { browser: b.clone(), hwnd, window })).is_some());
    if !known {
        host.close_browser(1);
        return;
    }
    emit(Ev::Tools { id: tab, open: true });
    fresh(hwnd);
    if hwnd == 0 {
        // Its window comes a moment later: laid out once it's there.
        std::thread::spawn(move || {
            for _ in 0..40 {
                std::thread::sleep(Duration::from_millis(50));
                let (tx, rx) = mpsc::channel();
                on_ui(move || {
                    let h = pages(|p| {
                        let t = p.get_mut(&tab)?.tools.as_mut()?;
                        if t.hwnd == 0 {
                            t.hwnd = t.browser.host()?.window_handle().0 as isize;
                            fresh(t.hwnd);
                        }
                        Some(t.hwnd)
                    });
                    let _ = tx.send(h);
                });
                match rx.recv_timeout(Duration::from_secs(2)).ok().flatten() {
                    Some(0) => continue,
                    Some(_) => {
                        lay_out();
                        return;
                    }
                    None => return,
                }
            }
        });
    }
    lay_out();
}

/// Tab `tab`'s DevTools closed (or are moving elsewhere).
fn tools_closed(tab: u64) {
    let (reopen, was_window) = pages(|p| match p.get_mut(&tab) {
        Some(x) => {
            let window = x.tools.as_ref().is_some_and(|t| t.window);
            x.tools = None;
            (Some(std::mem::take(&mut x.reopen_tools)), window)
        }
        None => (None, false),
    });
    // Their own window closed by the user: docked again next time, where
    // they last were beside the page.
    if was_window && reopen == Some(false) && CLOSING.load(Ordering::Relaxed) == OPEN {
        emit(Ev::ToolsDock { dock: Dock::from_side(&LAST_DOCKED.lock().unwrap().clone()).unwrap_or(Dock::Right) });
    }
    lay_out();
    if reopen.is_some() {
        // Shown closed until (if) they open again elsewhere.
        emit(Ev::Tools { id: tab, open: false });
    }
    if reopen == Some(true) {
        // Once these have gone (opened again while they close, the engine
        // takes the new ones for them and fails).
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            on_ui(move || {
                if let Some(h) = browser(tab).and_then(|b| b.host()) {
                    open_tools(&h, tab, None);
                }
            });
        });
    }
}

/// Where DevTools shows (the user's choice), its sizes included: open ones
/// move there.
pub fn set_tools_layout(l: DevtoolsLayout) {
    if l.dock != Dock::Window {
        *LAST_DOCKED.lock().unwrap() = l.dock.side().to_string();
    }
    let before = TOOLS_AT.lock().unwrap().replace(l);
    if STARTED.get() != Some(&true) {
        return;
    }
    let window = l.dock == Dock::Window;
    if before.map(|b| b.dock == Dock::Window) != Some(window) {
        // Between docked and a window: made again where they now go.
        on_ui(move || {
            let moving: Vec<Browser> = pages(|p| {
                p.values_mut()
                    .filter(|x| x.tools.as_ref().is_some_and(|t| t.window != window))
                    .filter_map(|x| {
                        x.reopen_tools = true;
                        x.browser.clone()
                    })
                    .collect()
            });
            for b in moving {
                if let Some(h) = b.host() {
                    h.close_dev_tools();
                }
            }
        });
    }
    lay_out();
}

/// Lary's theme, for the frame's own color.
pub fn set_dark(dark: bool) {
    if DARK.swap(dark, Ordering::Relaxed) != dark {
        let frame = FRAME.load(Ordering::Relaxed);
        if frame != 0 {
            unsafe {
                let _ = InvalidateRect(Some(HWND(frame as *mut _)), None, true);
            }
        }
    }
}

/// Pages Lary is closing itself (their tab closed, or went to sleep), by
/// tab: how many of each are still on their way out. A tab that sleeps and
/// wakes has a new page under the same number before the old one has gone,
/// and the old one's end must not be taken for the new one's.
static LEAVING: Mutex<Option<HashMap<u64, u32>>> = Mutex::new(None);

fn closed(id: u64) {
    let own = {
        let mut l = LEAVING.lock().unwrap();
        let m = l.get_or_insert_with(HashMap::new);
        match m.get_mut(&id) {
            Some(n) => {
                *n -= 1;
                if *n == 0 {
                    m.remove(&id);
                }
                true
            }
            None => false,
        }
    };
    if own {
        // (The app may be closing meanwhile, waiting for its pages.)
        if CLOSING.load(Ordering::Relaxed) != OPEN && pages(|p| p.len()) == 0 {
            go_on_closing();
        }
        return;
    }
    let (was, left) = pages(|p| (p.remove(&id).is_some(), p.len()));
    if CLOSING.load(Ordering::Relaxed) != OPEN {
        // The app is closing: its tabs stay kept for next time.
        if left == 0 {
            go_on_closing();
        }
        return;
    }
    if was {
        emit(Ev::Gone { id });
    }
}

// ------------------------------------------------------------- handlers

/// What a client is for: a page, or its DevTools docked or in a window.
const PAGE: u8 = 0;
const DOCKED_TOOLS: u8 = 1;
const WINDOW_TOOLS: u8 = 2;

wrap_client! {
    // A page's (`PAGE`), or its DevTools'.
    struct PageClient {
        tab: u64,
        kind: u8,
    }

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(PageLife::new(self.tab, self.kind))
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            match self.kind {
                PAGE => Some(PageLoad::new(self.tab)),
                // Docked DevTools: their own Dock side menu drives where Lary
                // lays them. (A window of their own is Chrome's, as it is:
                // closing it docks them again.)
                DOCKED_TOOLS => Some(ToolsLoad::new()),
                _ => None,
            }
        }

        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(PageDisplay::new(self.tab, self.kind != PAGE))
        }

        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(PageKeys::new(self.tab))
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            (self.kind == PAGE).then(|| PageMenu::new(self.tab))
        }

        fn focus_handler(&self) -> Option<FocusHandler> {
            Some(PageFocus::new())
        }
    }
}

wrap_life_span_handler! {
    struct PageLife {
        tab: u64,
        kind: u8,
    }

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: ::std::os::raw::c_int,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            target_disposition: WindowOpenDisposition,
            _user_gesture: ::std::os::raw::c_int,
            _popup_features: Option<&PopupFeatures>,
            window_info: Option<&mut WindowInfo>,
            client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            // A link to a new tab or window, a pop-up (a sign-in window):
            // a tab of Lary's, still reaching the page that opened it.
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            if let Some(w) = window_info {
                *w = child_info();
            }
            if let Some(c) = client {
                *c = Some(PageClient::new(id, PAGE));
            }
            pages(|p| {
                p.entry(id).or_default();
            });
            let url = target_url.map(|u| u.to_string()).unwrap_or_default();
            let background = target_disposition.get_raw() == WindowOpenDisposition::NEW_BACKGROUND_TAB.get_raw();
            emit(Ev::Popup { id, url, from: Some(self.tab), background });
            0
        }

        fn on_after_created(&self, browser: Option<&mut Browser>) {
            if self.kind == PAGE {
                created(self.tab, browser.cloned());
            } else {
                tools_created(self.tab, browser.cloned(), self.kind == WINDOW_TOOLS);
            }
        }

        fn do_close(&self, browser: Option<&mut Browser>) -> ::std::os::raw::c_int {
            // The page's window sits inside Lary's: close just it (the
            // default would ask Lary's own window to close).
            if let Some(h) = browser.and_then(|b| b.host()) {
                let hwnd = h.window_handle().0 as isize;
                on_ui(move || unsafe {
                    let _ = DestroyWindow(HWND(hwnd as *mut _));
                });
            }
            1
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            if self.kind == PAGE {
                closed(self.tab);
            } else {
                tools_closed(self.tab);
            }
        }
    }
}

/// Modifier keys in a key event's flags.
const SHIFT: u32 = 1 << 1;
const CONTROL: u32 = 1 << 2;

wrap_keyboard_handler! {
    struct PageKeys {
        tab: u64,
    }

    impl KeyboardHandler {
        fn on_pre_key_event(&self, _browser: Option<&mut Browser>, event: Option<&KeyEvent>, os_event: Option<&mut sys::MSG>, _is_keyboard_shortcut: Option<&mut ::std::os::raw::c_int>) -> ::std::os::raw::c_int {
            let Some(e) = event else { return 0 };
            // The user's keys (the system's, not the agent's) while the agent
            // has the page.
            if os_event.is_some() && locked(self.tab) {
                return 1;
            }
            if e.type_.get_raw() != KeyEventType::RAWKEYDOWN.get_raw() {
                return 0;
            }
            // F12 or Ctrl+Shift+I, as in Chrome: DevTools open or close.
            let ctrl_shift = e.modifiers & (SHIFT | CONTROL) == SHIFT | CONTROL;
            if e.windows_key_code == 0x7B || (ctrl_shift && e.windows_key_code == 0x49) {
                toggle_tools(self.tab, None);
                return 1;
            }
            0
        }
    }
}

/// The page's right-click menu: Chromium's, and Inspect.
const INSPECT: i32 = sys::cef_menu_id_t::MENU_ID_USER_FIRST as i32;

wrap_context_menu_handler! {
    struct PageMenu {
        tab: u64,
    }

    impl ContextMenuHandler {
        fn on_before_context_menu(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, _params: Option<&mut ContextMenuParams>, model: Option<&mut MenuModel>) {
            if let Some(m) = model {
                if m.count() > 0 {
                    m.add_separator();
                }
                m.add_item(INSPECT, Some(&CefString::from("Inspect")));
            }
        }

        fn on_context_menu_command(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, params: Option<&mut ContextMenuParams>, command_id: ::std::os::raw::c_int, _event_flags: EventFlags) -> ::std::os::raw::c_int {
            if command_id != INSPECT {
                return 0;
            }
            let at = params.map(|p| (p.xcoord(), p.ycoord())).unwrap_or((0, 0));
            toggle_tools(self.tab, Some(at));
            1
        }
    }
}

wrap_focus_handler! {
    struct PageFocus;

    impl FocusHandler {
        fn on_set_focus(&self, _browser: Option<&mut Browser>, source: FocusSource) -> ::std::os::raw::c_int {
            // A page loading (one an agent drives, a new tab) doesn't take
            // the keyboard from where the user is typing; clicking it does.
            (source.get_raw() == FocusSource::NAVIGATION.get_raw()) as ::std::os::raw::c_int
        }
    }
}

fn is_main(frame: &Option<&mut Frame>) -> bool {
    frame.as_ref().is_some_and(|f| f.is_main() != 0)
}

wrap_load_handler! {
    struct PageLoad {
        tab: u64,
    }

    impl LoadHandler {
        fn on_loading_state_change(&self, browser: Option<&mut Browser>, is_loading: ::std::os::raw::c_int, can_go_back: ::std::os::raw::c_int, can_go_forward: ::std::os::raw::c_int) {
            let url = browser.and_then(|b| b.main_frame()).map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default();
            emit(Ev::Load { id: self.tab, started: is_loading != 0, url });
            emit(Ev::Nav { id: self.tab, back: can_go_back != 0, forward: can_go_forward != 0 });
        }

        fn on_load_start(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, _transition_type: TransitionType) {
            if is_main(&frame) {
                emit(Ev::PageError { id: self.tab, code: None });
                // Lary's scripts, as the page starts.
                if let Some(f) = frame {
                    f.execute_java_script(Some(&CefString::from(page_js(self.tab).as_str())), Some(&CefString::from("")), 0);
                }
            }
        }

        fn on_load_error(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, error_code: Errorcode, _error_text: Option<&CefString>, _failed_url: Option<&CefString>) {
            // A load stopped by hand or replaced by another isn't an error.
            if !is_main(&frame) || error_code.get_raw() == Errorcode::ABORTED.get_raw() {
                return;
            }
            let name = format!("{:?}", error_code.as_ref());
            emit(Ev::PageError { id: self.tab, code: Some(name) });
        }
    }
}

/// DevTools telling Lary where the user docked them (from their own menu).
const DOCK_POST: &str = "\u{1}lary-dock:";

/// In DevTools: as Lary has them now (`__SIDE__`), then each dock side the
/// user picks in their own menu (⋮ → Dock side), told to Lary. Lary lays
/// the page beside them itself, so they fill their own view rather than
/// keep room for the page (as they do in Chrome's own window).
const DOCK_JS: &str = r#"(async () => {
  if (window.__laryDock) return;
  window.__laryDock = true;
  const at = (p) => new URL(p, location.href).href;
  const sides = ['right', 'bottom', 'left', 'undocked'];
  let last = null;
  // Once DevTools are up (asked sooner, their parts aren't ready, or one
  // that can't dock is made in place of theirs): tried again until then.
  for (let i = 0; i < 100; i++) {
    try {
      if (!sides.some((s) => document.body && document.body.classList.contains(s))) throw new Error('DevTools not up yet');
      const { DockController: m } = await import(at('./ui/legacy/legacy.js'));
      const dc = m.DockController.instance();
      if (!dc.canDock()) throw new Error('DevTools not docking yet');
      const { AdvancedApp: a } = await import(at('./panels/emulation/emulation.js'));
      a.AdvancedApp.prototype.updateForDocked = function () { return this.updateForUndocked(); };
      a.AdvancedApp.instance().updateForUndocked();
      const docked = (s) => s !== 'undocked';
      if (dc.dockSide() !== '__SIDE__' && docked(dc.dockSide()) && docked('__SIDE__')) dc.setDockSide('__SIDE__');
      // Into a window of their own or out of one: Lary opens them there
      // (the engine can't move them itself). Beside the page, they move.
      const set = dc.setDockSide.bind(dc);
      dc.setDockSide = (side) => {
        if ((side === 'undocked') !== ('__SIDE__' === 'undocked')) {
          console.debug('\u0001lary-dock:' + side);
          return;
        }
        set(side);
      };
      dc.addEventListener(m.Events.DOCK_SIDE_CHANGED, () => console.debug('\u0001lary-dock:' + dc.dockSide()));
      return;
    } catch (e) {
      last = e;
      await new Promise((r) => setTimeout(r, 150));
    }
  }
  console.debug('\u0001lary-dock-error:' + (last && last.stack || last));
})();"#;

wrap_load_handler! {
    struct ToolsLoad;

    impl LoadHandler {
        fn on_load_end(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, _http_status_code: ::std::os::raw::c_int) {
            if !is_main(&frame) {
                return;
            }
            let Some(f) = frame else { return };
            let url = CefString::from(&f.url()).to_string();
            if !url.starts_with("devtools://") {
                return;
            }
            let Some(b) = browser.cloned() else { return };
            let Some(host) = b.host() else { return };
            let side = tools_at().dock.side();
            // DevTools offer their own Dock side menu, as in Chrome, only when
            // told they can dock. Starting so, they tell the engine whether
            // they're docked, from the side they kept: first it's where Lary
            // shows them (docked, or a window), as the engine can't move them.
            if !url.contains("can_dock=") {
                let keep = format!("InspectorFrontendHost.setPreference('currentDockState', JSON.stringify('{side}'))");
                tell(&host, next_msg(), "Runtime.evaluate", json!({"expression": keep}));
                let to = format!("{url}&can_dock=true");
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(300));
                    on_ui(move || {
                        if let Some(f) = b.main_frame() {
                            f.load_url(Some(&CefString::from(to.as_str())));
                        }
                    });
                });
                return;
            }
            // Evaluated the DevTools protocol's way, as the page's own code
            // (its modules, as it loaded them).
            let js = DOCK_JS.replace("__SIDE__", side);
            tell(&host, next_msg(), "Runtime.evaluate", json!({"expression": js, "awaitPromise": false}));
        }
    }
}

wrap_display_handler! {
    struct PageDisplay {
        tab: u64,
        tools: bool,
    }

    impl DisplayHandler {
        fn on_address_change(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, url: Option<&CefString>) {
            if !self.tools && is_main(&frame) {
                emit(Ev::Url { id: self.tab, url: url.map(|u| u.to_string()).unwrap_or_default() });
            }
        }

        fn on_title_change(&self, browser: Option<&mut Browser>, title: Option<&CefString>) {
            let title = title.map(|t| t.to_string()).unwrap_or_default();
            if !self.tools {
                emit(Ev::Title { id: self.tab, title });
                return;
            }
            // DevTools in a window of its own: the window says what it inspects.
            if let Some(h) = browser.and_then(|b| b.host()) {
                let hwnd = HWND(h.window_handle().0 as *mut _);
                if !in_frame(hwnd) {
                    unsafe {
                        let root = GetAncestor(hwnd, GA_ROOT);
                        let _ = SetWindowTextW(root, &HSTRING::from(title.as_str()));
                    }
                }
            }
        }

        fn on_console_message(&self, _browser: Option<&mut Browser>, _level: LogSeverity, message: Option<&CefString>, _source: Option<&CefString>, _line: ::std::os::raw::c_int) -> ::std::os::raw::c_int {
            let text = message.map(|m| m.to_string()).unwrap_or_default();
            if self.tools {
                // Docked elsewhere from their own menu: Lary lays them out so.
                if let Some(side) = text.strip_prefix(DOCK_POST) {
                    if let Some(dock) = Dock::from_side(side.trim()) {
                        emit(Ev::ToolsDock { dock });
                    }
                    return 1;
                }
                if let Some(e) = text.strip_prefix("\u{1}lary-dock-error:") {
                    tracing::warn!("browser engine: DevTools' dock script failed: {e}");
                    return 1;
                }
                return 0;
            }
            // The annotate script reporting back: taken, never shown.
            match text.strip_prefix(POST) {
                Some(body) => {
                    emit(Ev::Annotate { id: self.tab, body: body.to_string() });
                    1
                }
                None => 0,
            }
        }
    }
}

// ------------------------------------------------------------- DevTools channel

/// Replies awaited from pages' DevTools channels, by message id.
static WAITING: Mutex<Option<HashMap<i32, mpsc::Sender<Option<Value>>>>> = Mutex::new(None);
static NEXT_MSG: AtomicI32 = AtomicI32::new(1);

fn next_msg() -> i32 {
    NEXT_MSG.fetch_add(1, Ordering::Relaxed)
}

/// Send a DevTools message on a page's own channel (engine UI thread):
/// whether it was taken.
fn tell(host: &BrowserHost, id: i32, method: &str, params: Value) -> bool {
    let msg = json!({"id": id, "method": method, "params": params}).to_string();
    host.send_dev_tools_message(Some(msg.as_bytes())) != 0
}

/// Call a DevTools method on tab `tab`'s page and wait for its result.
fn call(tab: u64, method: &str, params: Value, wait: Duration) -> Option<Value> {
    if STARTED.get() != Some(&true) {
        return None;
    }
    let host = browser(tab)?.host()?;
    let id = next_msg();
    let (tx, rx) = mpsc::channel();
    WAITING.lock().unwrap().get_or_insert_with(HashMap::new).insert(id, tx);
    let method = method.to_string();
    on_ui(move || {
        tell(&host, id, &method, params);
    });
    let r = rx.recv_timeout(wait).ok().flatten();
    WAITING.lock().unwrap().get_or_insert_with(HashMap::new).remove(&id);
    r
}

wrap_dev_tools_message_observer! {
    struct PageTools {
        tab: u64,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(&self, _browser: Option<&mut Browser>, message_id: ::std::os::raw::c_int, success: ::std::os::raw::c_int, result: Option<&[u8]>) {
            if success == 0 {
                tracing::debug!(tab = self.tab, message_id, "browser engine: DevTools call failed: {}", result.map(|r| String::from_utf8_lossy(r).to_string()).unwrap_or_default());
            }
            let tx = WAITING.lock().unwrap().get_or_insert_with(HashMap::new).remove(&message_id);
            if let Some(tx) = tx {
                let v = result.and_then(|r| serde_json::from_slice::<Value>(r).ok()).filter(|_| success != 0);
                let _ = tx.send(v);
            }
        }
    }
}

/// A picture of tab `id` (or part of it), base64 JPEG.
pub fn capture(id: u64, clip: Option<(f64, f64, f64, f64)>) -> Option<String> {
    let mut params = json!({"format": "jpeg", "quality": 85});
    if let Some((x, y, w, h)) = clip {
        params["clip"] = json!({"x": x.max(0.0), "y": y.max(0.0), "width": w.max(1.0), "height": h.max(1.0), "scale": 1});
    }
    call(id, "Page.captureScreenshot", params, Duration::from_secs(4)).and_then(|v| v["data"].as_str().map(String::from))
}

/// Run `js` in tab `id`'s page: its value.
pub fn eval(id: u64, js: &str) -> Option<Value> {
    call(id, "Runtime.evaluate", json!({"expression": js, "returnByValue": true}), Duration::from_secs(5)).map(|v| v["result"]["value"].clone())
}

/// Tab `tab`'s DevTools target, for the agents' tools.
pub fn target_of(tab: u64) -> Option<String> {
    if let Some(t) = pages(|p| p.get(&tab).and_then(|x| x.target.clone())) {
        return Some(t);
    }
    let t = call(tab, "Target.getTargetInfo", json!({}), Duration::from_secs(3))?["targetInfo"]["targetId"].as_str()?.to_string();
    pages(|p| p.get_mut(&tab).map(|x| x.target = Some(t.clone())));
    Some(t)
}

// ------------------------------------------------------------- the frame

/// The frame: a plain child window of the app's, over the Browser tab's
/// area, that the pages are children of. Made on the UI thread.
fn ensure_frame() -> bool {
    let mut g = SHARED.lock().unwrap();
    if g.is_some() {
        return true;
    }
    let main = MAIN.load(Ordering::Relaxed);
    let Some(frame) = make_frame(main) else { return false };
    *g = Some(Shared { frame, rect: None, size: (1200, 800), shown: None, holes: Vec::new(), unlock: None });
    true
}

/// Cut the frame away where the app draws over the page (`holes`, in the
/// window's pixels, for the area at `area`): menus, tooltips and the unlock
/// button show through at once, over a page that stays live around them.
/// Only a change is applied. On the app's thread (the frame is its).
pub fn set_holes(area: Option<Area>, holes: &[Hole]) {
    let (ax, ay) = area.map(|a| (a.x.round() as i32, a.y.round() as i32)).unwrap_or_default();
    let local: Vec<(i32, i32, i32, i32, i32)> = if area.is_none() {
        Vec::new()
    } else {
        holes
            .iter()
            .map(|o| {
                let (w, h) = (o.w.ceil() as i32, o.h.ceil() as i32);
                (o.x.floor() as i32 - ax, o.y.floor() as i32 - ay, w, h, (o.r.round() as i32).clamp(0, w.min(h) / 2))
            })
            .collect()
    };
    let unlock = holes.iter().zip(&local).find(|(o, _)| o.unlock).map(|(_, &(x, y, w, h, _))| RECT { left: x, top: y, right: x + w, bottom: y + h });
    let frame = {
        let mut g = SHARED.lock().unwrap();
        let Some(s) = g.as_mut() else { return };
        s.unlock = unlock;
        if s.holes == local {
            return;
        }
        s.holes = local.clone();
        s.frame
    };
    unsafe {
        let h = HWND(frame as *mut _);
        if local.is_empty() {
            let _ = SetWindowRgn(h, None, true);
            return;
        }
        // Wider than any frame: it doesn't change as the frame is sized.
        let rgn = CreateRectRgn(-32_000, -32_000, 32_000, 32_000);
        for (x, y, w, hh, r) in local {
            let cut = if r > 0 { CreateRoundRectRgn(x, y, x + w + 1, y + hh + 1, 2 * r, 2 * r) } else { CreateRectRgn(x, y, x + w, y + hh) };
            let _ = CombineRgn(Some(rgn), Some(rgn), Some(cut), RGN_DIFF);
            let _ = DeleteObject(cut.into());
        }
        // The window owns the region from here.
        let _ = SetWindowRgn(h, Some(rgn), true);
    }
}

// ------------------------------------------------------------- the lock shade

/// The shade over a locked page: a see-through child of the frame above it
/// that takes the user's mouse (the page gets none), and greys the page a
/// little while the pointer is on it, when the unlock button shows.
static SHADE: AtomicIsize = AtomicIsize::new(0);
/// The locked tab the pointer is on (0: none).
static HOVER: AtomicU64 = AtomicU64::new(0);
/// The shade watches for the pointer leaving it.
static TRACKING: AtomicBool = AtomicBool::new(false);
/// How much the shade shows: all but nothing (it still takes the mouse:
/// a layered window that shows nothing doesn't), and pointed at.
const FAINT: u8 = 1;
const SHADED: u8 = 30;
/// The pointer left a window it was tracked over.
const WM_MOUSELEAVE: u32 = 0x02A3;

fn make_shade(inst: HINSTANCE, frame: HWND) {
    unsafe {
        static CLASS: OnceLock<u16> = OnceLock::new();
        CLASS.get_or_init(|| {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(shade_proc),
                hInstance: inst,
                lpszClassName: w!("LaryBrowserShade"),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hbrBackground: CreateSolidBrush(COLORREF(0x0018_1818)),
                ..Default::default()
            })
        });
        let Ok(shade) = CreateWindowExW(WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_NOPARENTNOTIFY, w!("LaryBrowserShade"), w!(""), WS_CHILD | WS_CLIPSIBLINGS, 0, 0, 1, 1, Some(frame), None, Some(inst), None) else { return };
        let _ = SetLayeredWindowAttributes(shade, COLORREF(0), FAINT, LWA_ALPHA);
        SHADE.store(shade.0 as isize, Ordering::Relaxed);
    }
}

unsafe extern "system" fn shade_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            if !TRACKING.swap(true, Ordering::Relaxed) {
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                unsafe {
                    let _ = TrackMouseEvent(&mut t);
                }
            }
            let shown = SHARED.lock().unwrap().as_ref().and_then(|s| s.shown);
            hover(shown.filter(|id| locked(*id)));
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            TRACKING.store(false, Ordering::Relaxed);
            // Onto the unlock button the hover stays (the button says when
            // the pointer leaves it).
            if !on_unlock() {
                hover(None);
            }
            return LRESULT(0);
        }
        // The user's clicks don't reach the page.
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MBUTTONDOWN | WM_MBUTTONUP | WM_CONTEXTMENU => return LRESULT(0),
        _ => {}
    }
    unsafe { DefWindowProcW(h, msg, wp, lp) }
}

/// The pointer is on the unlock button (shown through the frame).
fn on_unlock() -> bool {
    let Some((frame, Some(r))) = SHARED.lock().unwrap().as_ref().map(|s| (s.frame, s.unlock)) else { return false };
    let mut p = POINT::default();
    unsafe {
        if GetCursorPos(&mut p).is_err() {
            return false;
        }
        let _ = ScreenToClient(HWND(frame as *mut _), &mut p);
    }
    inside(&r, p)
}

/// The pointer is on locked tab `id`'s page (the shade greys it and the
/// unlock button shows), or on none.
fn hover(id: Option<u64>) {
    let now = id.unwrap_or(0);
    if HOVER.swap(now, Ordering::Relaxed) == now {
        return;
    }
    let shade = SHADE.load(Ordering::Relaxed);
    if shade != 0 {
        unsafe {
            let _ = SetLayeredWindowAttributes(HWND(shade as *mut _), COLORREF(0), if id.is_some() { SHADED } else { FAINT }, LWA_ALPHA);
        }
    }
    emit(Ev::LockHover { id });
}

/// The pointer left the unlock button: still on the page's shade, the hover
/// goes on; elsewhere it ends.
pub fn left_unlock() {
    let shade = SHADE.load(Ordering::Relaxed);
    let mut p = POINT::default();
    let on_shade = shade != 0 && unsafe { GetCursorPos(&mut p).is_ok() && WindowFromPoint(p).0 as isize == shade };
    if !on_shade {
        hover(None);
    }
}

fn make_frame(main: isize) -> Option<isize> {
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        static CLASS: OnceLock<u16> = OnceLock::new();
        CLASS.get_or_init(|| {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(frame_proc),
                hInstance: inst,
                lpszClassName: w!("LaryBrowserFrame"),
                hbrBackground: HBRUSH(GetStockObject(WHITE_BRUSH).0),
                ..Default::default()
            })
        });
        let frame = CreateWindowExW(
            WS_EX_NOPARENTNOTIFY,
            w!("LaryBrowserFrame"),
            w!(""),
            WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
            AWAY,
            0,
            1200,
            800,
            Some(HWND(main as *mut _)),
            None,
            Some(inst),
            None,
        )
        .ok()?;
        FRAME.store(frame.0 as isize, Ordering::Relaxed);
        make_shade(inst, frame);
        let _ = SetWindowSubclass(HWND(main as *mut _), Some(main_focus_proc), 0x4C52_4246, 0);
        Some(frame.0 as isize)
    }
}

unsafe extern "system" fn frame_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_DESTROY if STARTED.get() == Some(&true) => {
            // The app's window is going (its pages already closed): the
            // engine stops.
            let _ = std::panic::catch_unwind(shutdown);
        }
        // What shows of the frame is the line between a page and its
        // DevTools: in the app's border color.
        WM_ERASEBKGND => unsafe {
            let mut r = RECT::default();
            let _ = GetClientRect(h, &mut r);
            let c = if DARK.load(Ordering::Relaxed) { COLORREF(0x0036_3A3A) } else { COLORREF(0x00DA_DEDE) };
            let brush = CreateSolidBrush(c);
            FillRect(HDC(wp.0 as *mut _), &r, brush);
            let _ = DeleteObject(brush.into());
            return LRESULT(1);
        },
        // Dragging that line sizes DevTools.
        WM_SETCURSOR => {
            let mut p = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut p);
                let _ = ScreenToClient(h, &mut p);
            }
            if let Some((_, across)) = split_line().filter(|(r, _)| inside(r, p)) {
                unsafe {
                    let _ = SetCursor(LoadCursorW(None, if across { IDC_SIZEWE } else { IDC_SIZENS }).ok());
                }
                return LRESULT(1);
            }
        }
        WM_LBUTTONDOWN => {
            let p = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 };
            if split_line().is_some_and(|(r, _)| inside(&r, p)) {
                DRAGGING.store(true, Ordering::Relaxed);
                unsafe {
                    SetCapture(h);
                }
                return LRESULT(0);
            }
        }
        // Only moves with the button held drag (not the system's own
        // reports of where the pointer is).
        WM_MOUSEMOVE if DRAGGING.load(Ordering::Relaxed) && wp.0 & 0x0001 != 0 => {
            let p = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 };
            drag_to(p);
            return LRESULT(0);
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED if DRAGGING.swap(false, Ordering::Relaxed) => {
            if msg == WM_LBUTTONUP {
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            // Kept as the user left it.
            let l = tools_at();
            emit(Ev::ToolsSize { right: l.right, bottom: l.bottom });
            return LRESULT(0);
        }
        _ => {}
    }
    unsafe { DefWindowProcW(h, msg, wp, lp) }
}

/// The line between a page and its docked DevTools is being dragged.
static DRAGGING: AtomicBool = AtomicBool::new(false);
/// That line's thickness, and the least a page or DevTools gets.
const LINE: i32 = 5;
const LEAST: i32 = 160;

fn inside(r: &RECT, p: POINT) -> bool {
    p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
}

/// A frame of `size` holding a page and (`tools`) its docked DevTools: the
/// page's rectangle, DevTools', and the line between them (x, y, w, h).
fn split(size: (i32, i32), tools: bool, l: &DevtoolsLayout) -> [(i32, i32, i32, i32); 3] {
    let (w, h) = size;
    if !tools || l.dock == Dock::Window {
        return [(0, 0, w, h), (AWAY, 0, 1, 1), (0, 0, 0, 0)];
    }
    let fit = |total: i32, share: f64| ((total as f64 * share).round() as i32).clamp(LEAST.min(total / 2), (total - LINE - LEAST).max(total / 2));
    match l.dock {
        Dock::Bottom => {
            let th = fit(h, l.bottom);
            [(0, 0, w, (h - th - LINE).max(1)), (0, h - th, w, th), (0, h - th - LINE, w, LINE)]
        }
        Dock::Left => {
            let tw = fit(w, l.right);
            [(tw + LINE, 0, (w - tw - LINE).max(1), h), (0, 0, tw, h), (tw, 0, LINE, h)]
        }
        _ => {
            let tw = fit(w, l.right);
            [(0, 0, (w - tw - LINE).max(1), h), (w - tw, 0, tw, h), (w - tw - LINE, 0, LINE, h)]
        }
    }
}

/// The line between the shown page and its docked DevTools (and whether it
/// runs top to bottom), in the frame's pixels.
fn split_line() -> Option<(RECT, bool)> {
    let (shown, size) = SHARED.lock().unwrap().as_ref().map(|s| (s.shown, s.size))?;
    let docked = pages(|p| shown.and_then(|id| p.get(&id)).and_then(|x| x.tools.as_ref()).is_some_and(|t| !t.window && t.hwnd != 0));
    let l = tools_at();
    if !docked || l.dock == Dock::Window {
        return None;
    }
    let (x, y, w, h) = split(size, true, &l)[2];
    // A little wider to grab than it looks.
    let r = if l.dock == Dock::Bottom { RECT { left: x, top: y - 2, right: x + w, bottom: y + h + 2 } } else { RECT { left: x - 2, top: y, right: x + w + 2, bottom: y + h } };
    Some((r, l.dock != Dock::Bottom))
}

/// The line dragged to `p`: DevTools' share follows.
fn drag_to(p: POINT) {
    let Some(size) = SHARED.lock().unwrap().as_ref().map(|s| s.size) else { return };
    let mut l = tools_at();
    match l.dock {
        Dock::Bottom => l.bottom = ((size.1 - p.y - LINE / 2) as f64 / size.1.max(1) as f64).clamp(0.1, 0.9),
        Dock::Right => l.right = ((size.0 - p.x - LINE / 2) as f64 / size.0.max(1) as f64).clamp(0.1, 0.9),
        Dock::Left => l.right = ((p.x - LINE / 2) as f64 / size.0.max(1) as f64).clamp(0.1, 0.9),
        Dock::Window => return,
    }
    *TOOLS_AT.lock().unwrap() = Some(l);
    lay_out();
}

/// Closing the app: the pages close first, while the app's window still
/// runs (they save their cookies and the rest, and their windows go with
/// no thread waiting on another), then the window closes.
static CLOSING: AtomicU8 = AtomicU8::new(OPEN);
const OPEN: u8 = 0;
const PAGES_CLOSING: u8 = 1;
const GO: u8 = 2;

/// On the app's window being asked to close: whether to hold the close
/// while the pages close (it's asked again once they have).
fn hold_close() -> bool {
    match CLOSING.load(Ordering::Relaxed) {
        GO => false,
        PAGES_CLOSING => true,
        _ => {
            let all: Vec<Browser> = pages(|p| p.values().filter_map(|x| x.browser.clone()).collect());
            if all.is_empty() {
                return false;
            }
            CLOSING.store(PAGES_CLOSING, Ordering::Relaxed);
            on_ui(move || {
                for b in all {
                    if let Some(h) = b.host() {
                        h.close_browser(1);
                    }
                }
            });
            // A page that doesn't close doesn't keep the app open.
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_secs(2));
                go_on_closing();
            });
            true
        }
    }
}

fn go_on_closing() {
    if CLOSING.compare_exchange(PAGES_CLOSING, GO, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
        unsafe {
            let _ = PostMessageW(Some(HWND(MAIN.load(Ordering::Relaxed) as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

/// Put the frame over the area (window pixels) showing tab `active`, or out
/// of sight (`None`).
pub fn place(area: Option<Area>, active: Option<u64>) {
    {
        let mut g = SHARED.lock().unwrap();
        let Some(s) = g.as_mut() else { return };
        s.rect = area.filter(|_| active.is_some()).map(|a| (a.x.round() as i32, a.y.round() as i32, a.w.round().max(1.0) as i32, a.h.round().max(1.0) as i32));
        if let Some((_, _, w, h)) = s.rect {
            s.size = (w, h);
        }
        if active.is_some() {
            s.shown = active;
        }
    }
    lay_out();
}

/// The shown tab's page fills the frame; the others wait out of sight at the
/// same size (their pages keep laying out as if shown). The frame sits over
/// the area while the shown tab has a page. Called from the app's thread and
/// the engine's: windows are moved with no lock held (moving one can wait on
/// the thread that owns it), and without waiting on another thread's.
fn lay_out() {
    let Some((frame, rect, shown, size)) = SHARED.lock().unwrap().as_ref().map(|s| (s.frame, s.rect, s.shown, s.size)) else { return };
    let l = tools_at();
    // Each page, and its DevTools when they're docked beside it.
    let list: Vec<(u64, isize, Option<isize>)> = pages(|p| p.iter().filter(|(_, x)| x.hwnd != 0).map(|(id, x)| (*id, x.hwnd, x.tools.as_ref().filter(|t| !t.window && t.hwnd != 0).map(|t| t.hwnd))).collect());
    // The page coming in first, over the one leaving: switching tabs never
    // shows the frame between them.
    let away = |(_, y, w, hh): (i32, i32, i32, i32)| (AWAY, y, w, hh);
    let mut order: Vec<&(u64, isize, Option<isize>)> = list.iter().collect();
    order.sort_by_key(|&&(id, _, _)| Some(id) != shown);
    let mut wanted: Vec<(isize, Place, bool)> = Vec::new();
    for &&(id, h, tools) in &order {
        let [page, dev, _] = split(size, tools.is_some(), &l);
        let on = Some(id) == shown;
        wanted.push((h, if on { page } else { away(page) }, on));
        if let Some(t) = tools {
            wanted.push((t, if on { dev } else { away(dev) }, on));
        }
    }
    // Where each window was last put: one already there isn't moved again.
    // (The lock is let go before any window moves.)
    let moves: Vec<(isize, Place, bool)> = {
        let mut g = PLACED.lock().unwrap();
        let placed = g.get_or_insert_with(HashMap::new);
        placed.retain(|h, _| list.iter().any(|&(_, p, t)| p == *h || t == Some(*h)));
        wanted
            .into_iter()
            .map(|(h, (x, y, w, hh), top)| (h, (x, y, w.max(1), hh.max(1)), top))
            .filter(|&(h, to, _)| placed.insert(h, to) != Some(to))
            .collect()
    };
    for (h, to, top) in moves {
        // Async: the page windows are the engine thread's.
        let z = if top { SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS } else { SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS };
        unsafe {
            let _ = SetWindowPos(HWND(h as *mut _), Some(HWND_TOP), to.0, to.1, to.2, to.3, z);
        }
    }
    let shows = list.iter().any(|&(id, _, _)| Some(id) == shown);
    let frame = HWND(frame as *mut _);
    let own = unsafe { GetWindowThreadProcessId(frame, None) == GetCurrentThreadId() };
    let wait = if own { SET_WINDOW_POS_FLAGS(0) } else { SWP_ASYNCWINDOWPOS };
    // Over a locked page, the shade (it takes the user's mouse).
    let shade = SHADE.load(Ordering::Relaxed);
    if shade != 0 {
        let s = HWND(shade as *mut _);
        let lock = shown.filter(|id| locked(*id)).and_then(|id| list.iter().find(|x| x.0 == id));
        unsafe {
            match lock {
                Some(&(_, _, tools)) => {
                    let (x, y, w, h) = split(size, tools.is_some(), &l)[0];
                    let _ = SetWindowPos(s, Some(HWND_TOP), x, y, w.max(1), h.max(1), SWP_NOACTIVATE | SWP_SHOWWINDOW | wait);
                }
                None => {
                    let _ = SetWindowPos(s, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_HIDEWINDOW | wait);
                    hover(None);
                }
            }
        }
    }
    unsafe {
        let _ = match rect.filter(|_| shows) {
            // Above the app's own page (its webview window is a sibling).
            Some((x, y, w, h)) => SetWindowPos(frame, Some(HWND_TOP), x, y, w, h, SWP_NOACTIVATE | wait),
            None => SetWindowPos(frame, None, AWAY, 0, 0, 0, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSIZE | wait),
        };
    }
}

// ------------------------------------------------------------- keyboard focus

/// The frame, for the focus guard (which runs inside window messages).
static FRAME: AtomicIsize = AtomicIsize::new(0);
/// The page's window that had keyboard focus when the app was left.
static PAGE_FOCUS: AtomicIsize = AtomicIsize::new(0);
/// The app was just activated by a click.
static CLICKED: AtomicBool = AtomicBool::new(false);

/// Keyboard focus between the app and a page. Activating the app's window
/// hands its focus to the app's own webview (wry moves it there on
/// WM_SETFOCUS), which would take the typing meant for a page field. When
/// the window is activated by a click on the page, or comes back while the
/// page had focus, the page gets the focus instead. Closing the window
/// waits for the pages to close first (see [`hold_close`]).
unsafe extern "system" fn main_focus_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    match msg {
        WM_CLOSE if hold_close() => return LRESULT(0),
        WM_ACTIVATE => {
            let state = (wp.0 & 0xFFFF) as u32;
            if state == WA_INACTIVE {
                let f = unsafe { GetFocus() };
                PAGE_FOCUS.store(if in_frame(f) { f.0 as isize } else { 0 }, Ordering::Relaxed);
            } else {
                CLICKED.store(state == WA_CLICKACTIVE, Ordering::Relaxed);
            }
        }
        WM_SETFOCUS => {
            if let Some(page) = page_to_focus() {
                unsafe {
                    let _ = SetFocus(Some(page));
                }
                return LRESULT(0);
            }
        }
        _ => {}
    }
    unsafe { DefSubclassProc(h, msg, wp, lp) }
}

fn in_frame(h: HWND) -> bool {
    let frame = FRAME.load(Ordering::Relaxed);
    !h.is_invalid() && frame != 0 && unsafe { IsChild(HWND(frame as *mut _), h) }.as_bool()
}

fn rect(h: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(h, &mut r);
    }
    r
}

/// Where focus goes as the app's window takes it: the page clicked, or the
/// page that had it, while a page shows. Otherwise the app's webview.
fn page_to_focus() -> Option<HWND> {
    let frame = HWND(FRAME.load(Ordering::Relaxed) as *mut _);
    if frame.is_invalid() {
        return None;
    }
    let clicked = CLICKED.swap(false, Ordering::Relaxed)
        || [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().any(|k| unsafe { GetAsyncKeyState(k.0 as i32) } as u16 & 0x8000 != 0);
    let mut at = POINT::default();
    let r = rect(frame);
    let shown = r.left > AWAY / 2 && r.right > r.left && unsafe { IsWindowVisible(frame) }.as_bool();
    if !shown || unsafe { GetCursorPos(&mut at) }.is_err() {
        return None;
    }
    if clicked {
        let over = at.x >= r.left && at.x < r.right && at.y >= r.top && at.y < r.bottom;
        let target = unsafe { WindowFromPoint(at) };
        // Not the lock's shade: the page under it isn't the user's to type in.
        return (over && in_frame(target) && target.0 as isize != SHADE.load(Ordering::Relaxed)).then_some(target);
    }
    // Kept until the app is left again: activating can set focus more than once.
    let had = HWND(PAGE_FOCUS.load(Ordering::Relaxed) as *mut _);
    (in_frame(had) && unsafe { IsWindowVisible(had) }.as_bool()).then_some(had)
}

