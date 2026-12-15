use crate::{
    input::{self, Step, StepKind},
    scale::MenuScale,
    wire,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use raw_window_handle::{
    HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::{BTreeMap, VecDeque},
    num::NonZeroIsize,
    ptr::{null, null_mut},
    rc::Rc,
    sync::mpsc::{self, SyncSender},
    thread,
    time::{Duration, Instant},
};
use webview2_com::{
    AcceleratorKeyPressedEventHandler, Microsoft::Web::WebView2::Win32::*,
    PermissionRequestedEventHandler, ProcessFailedEventHandler, WebResourceRequestedEventHandler,
    take_pwstr,
};
use windows::core::{Interface, PCWSTR, PWSTR, w};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Input::KeyboardAndMouse::{
            EnableWindow, GetKeyState, SetFocus, VK_CONTROL, VK_F8, VK_SHIFT,
        },
        WindowsAndMessaging::*,
    },
};
use wry::{
    PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows,
    WebViewExtWindows,
    dpi::{PhysicalPosition, PhysicalSize},
    http::{Request, Response},
};
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
struct Window(HWND);
impl HasWindowHandle for Window {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let h = NonZeroIsize::new(self.0 as isize).ok_or(HandleError::Unavailable)?;
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(h))) })
    }
}
struct Owned(Window);
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0.0);
        }
    }
}
fn register_class() -> Result<Vec<u16>, String> {
    let c = wide("SixM.NUI.Pane");
    let cls = WNDCLASSW {
        lpfnWndProc: Some(DefWindowProcW),
        hInstance: unsafe { GetModuleHandleW(null()) },
        lpszClassName: c.as_ptr(),
        ..Default::default()
    };
    if unsafe { RegisterClassW(&cls) } == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(c)
}
fn window(parent: HWND, class: &[u16]) -> Result<Owned, String> {
    if crate::capture::enabled() {
        return offscreen_window(class);
    }
    let h = unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_NOPARENTNOTIFY,
            class.as_ptr(),
            null(),
            // Not WS_CLIPSIBLINGS: every pane covers the game, and Windows
            // would draw only the top one's page, the others clipped away.
            WS_CHILD | WS_CLIPCHILDREN,
            0,
            0,
            1,
            1,
            parent,
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        )
    };
    if h.is_null() {
        Err(std::io::Error::last_os_error().to_string())
    } else {
        Ok(Owned(Window(h)))
    }
}
/// A captured page's window: an unowned popup off screen, which the game
/// never covers or shows.
fn offscreen_window(class: &[u16]) -> Result<Owned, String> {
    let (x, y) = crate::capture::OFF_SCREEN;
    let h = unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            class.as_ptr(),
            null(),
            WS_POPUP | WS_CLIPCHILDREN,
            x,
            y,
            1,
            1,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        )
    };
    if h.is_null() {
        Err(std::io::Error::last_os_error().to_string())
    } else {
        Ok(Owned(Window(h)))
    }
}
fn game_window_class(class: &[u16]) -> bool {
    // The desktop title owns this window; LARP does not create a "larp"
    // class for it. Keep the legacy class for standalone development hosts.
    const TITLE: &[u16] = &[
        115, 103, 97, 87, 105, 110, 100, 111, 119, 67, 108, 97, 115, 115,
    ];
    const LEGACY: &[u16] = &[108, 97, 114, 112];
    class == TITLE || class == LEGACY
}

unsafe extern "system" fn find_game(h: HWND, arg: LPARAM) -> i32 {
    let state = unsafe { &mut *(arg as *mut (u32, HWND)) };
    let mut pid = 0;
    let mut class = [0u16; 48];
    unsafe {
        GetWindowThreadProcessId(h, &mut pid);
    }
    if pid != state.0 || unsafe { GetAncestor(h, GA_ROOT) } != h {
        return 1;
    }
    let n = unsafe { GetClassNameW(h, class.as_mut_ptr(), class.len() as i32) };
    if n > 0 && game_window_class(&class[..n as usize]) {
        state.1 = h;
        return 0;
    }
    1
}
fn game(pid: u32) -> Result<HWND, String> {
    let mut p: (u32, HWND) = (pid, null_mut());
    unsafe { EnumWindows(Some(find_game), &mut p as *mut _ as isize) };
    if p.1.is_null() {
        Err("No supported SixM game window in the parent process".into())
    } else {
        Ok(p.1)
    }
}
fn mime(path: &str) -> &'static str {
    match path
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript",
        "css" => "text/css",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "txt" => "text/plain; charset=utf-8",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}
/// What every page is served with. A resource page in the shared stage may be
/// framed by the stage document only; a page with a view of its own by nobody.
fn page_csp(ancestors: &str) -> String {
    format!(
        "default-src 'none'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; media-src 'self'; connect-src 'self'; object-src 'none'; frame-src 'none'; worker-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors {ancestors}; sandbox allow-scripts allow-same-origin"
    )
}
/// The stage document: its own script, the resource frames, nothing else.
const STAGE_CSP: &str = "default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; frame-src https://*.localhost; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
const STAGE_HTML: &str = include_str!("stage.html");
const STAGE_JS: &str = include_str!("stage.js");
/// Pages in the shared stage at once: a safety bound, not a budget.
const MAX_FRAMES: usize = 64;

/// One origin's files, served by the `sixmnui` protocol at `https://sixmnui.<domain>/`.
struct Site {
    files: BTreeMap<String, Vec<u8>>,
    csp: String,
    jquery: bool,
}
type Sites = Rc<RefCell<BTreeMap<String, Rc<Site>>>>;

fn asset(req: Request<Vec<u8>>, sites: &Sites) -> Response<Cow<'static, [u8]>> {
    let p = req.uri().path().strip_prefix('/').unwrap_or("");
    let site = req
        .uri()
        .host()
        .and_then(|domain| sites.borrow().get(domain).cloned());
    let mine = req.method() == "GET" && wire::path_ok(p);
    let data = match (&site, p) {
        (Some(_), _) if !mine => None,
        (Some(s), wire::JQUERY) if s.jquery => {
            Some(include_bytes!("jquery-3.6.0.min.js").as_slice())
        }
        (Some(s), _) => s.files.get(p).map(Vec::as_slice),
        (None, _) => None,
    };
    let csp = site
        .as_ref()
        .map_or_else(|| page_csp("'none'"), |s| s.csp.clone());
    Response::builder().status(if data.is_some(){200}else{404}).header("content-type",mime(p)).header("content-security-policy",csp).header("cache-control","no-store").header("x-content-type-options","nosniff").header("referrer-policy","no-referrer").header("origin-agent-cluster","?1").header("permissions-policy","camera=(), microphone=(), geolocation=(), display-capture=(), clipboard-read=(), clipboard-write=(), usb=(), serial=()").body(Cow::Owned(data.unwrap_or_default().to_vec())).unwrap()
}
type Emitter = SyncSender<Value>;
// Native-owned passive F8 console. No server resource can claim this name.
const CONSOLE_PANE: &str = "sixm-system-console";
// The built-in server browser. Both reserved panes keep a view of their own.
const DIRECTORY_PANE: &str = "sixm-system-browser";
fn reserved(name: &str) -> bool {
    name == CONSOLE_PANE || name == DIRECTORY_PANE
}
// Same stock resource names as the SixM controller keymap. Other pages
// keep their own layout and WebView2's normal monitor-relative scaling.
// These follow the game's size with a zoom of their own: the zoom of their
// iframe in the shared stage, or of their view without the stage.
fn menu_page(name: &str) -> bool {
    matches!(
        name,
        DIRECTORY_PANE | CONSOLE_PANE | "peds" | "chat" | "roster"
    )
}
fn pane_height(game_height: i32, top_console: bool) -> i32 {
    if top_console {
        (game_height / 4).max(1)
    } else {
        game_height.max(1)
    }
}
/// Every view of this helper shares one profile (one browser process); each
/// page still has an origin of its own, so they share no storage.
fn context() -> Result<WebContext, String> {
    let dir = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .parent()
        .ok_or("helper parent missing")?
        .join("browser-profile")
        .join("shared");
    Ok(WebContext::new(Some(dir)))
}
fn builder(context: &mut WebContext) -> WebViewBuilder<'_> {
    WebViewBuilder::with_web_context(context)
        .with_incognito(true)
        .with_transparent(true)
        .with_background_color((0, 0, 0, 0))
        .with_visible(false)
        .with_focused(false)
        .with_autoplay(true)
        .with_devtools(false)
        .with_clipboard(false)
        .with_hotkeys_zoom(false)
        .with_https_scheme(true)
        .with_additional_browser_args(BROWSER_ARGS)
        .with_drag_drop_handler(|_| true)
        .with_new_window_req_handler(|_| false)
        .with_download_started_handler(|_, _| false)
}
struct Page {
    scale: Option<MenuScale>,
    view: WebView,
    container: Owned,
    _context: WebContext,
    generation: u64,
    keyboard: bool,
    cursor: bool,
    visible: bool,
    shown: bool,
    top_console: bool,
    position: crate::scale::ParentPosition,
    /// Last placement: (position, size) in the game's client area.
    sz: Option<((i32, i32), (i32, i32))>,
    /// A page sized to part of the window (left, top, width, height as fractions of
    /// the game's client area), and kept above the other pages when pinned.
    rect: Option<[f64; 4]>,
    pinned: bool,
    capture: Option<crate::capture::Capture>,
}
type FailedHandler = Box<dyn Fn(&ICoreWebView2ProcessFailedEventArgs)>;
fn harden(
    view: &WebView,
    allowed: String,
    ev: &Emitter,
    failed: FailedHandler,
    frames: bool,
) -> Result<(), String> {
    let guard = || -> windows::core::Result<()> {
        unsafe {
            let core = view.controller().CoreWebView2()?;
            let settings = core.Settings()?;
            settings.SetAreHostObjectsAllowed(false)?;
            settings.SetAreDefaultScriptDialogsEnabled(false)?;
            settings.SetAreDefaultContextMenusEnabled(false)?;
            settings.SetAreDevToolsEnabled(false)?;
            if let Ok(s) = settings.cast::<ICoreWebView2Settings3>() {
                s.SetAreBrowserAcceleratorKeysEnabled(false)?;
            }
            if let Ok(c) = view.controller().cast::<ICoreWebView2Controller4>() {
                c.SetAllowExternalDrop(false)?;
            }
            let mut token = Default::default();
            core.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(move |_, a| {
                    if let Some(a) = a {
                        failed(&a);
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let events = ev.clone();
            view.controller().add_AcceleratorKeyPressed(
                &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, a| {
                    if let Some(a) = a {
                        let mut key = 0;
                        let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                        a.VirtualKey(&mut key)?;
                        a.KeyEventKind(&mut kind)?;
                        if key == u32::from(VK_F8)
                            && (kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                                || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN)
                            && GetKeyState(i32::from(VK_CONTROL)) < 0
                            && GetKeyState(i32::from(VK_SHIFT)) < 0
                        {
                            a.SetHandled(true)?;
                            let _ = events.try_send(json!({"op":"release_focus"}));
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            core.add_PermissionRequested(
                &PermissionRequestedEventHandler::create(Box::new(|_, a| {
                    if let Some(a) = a {
                        a.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let env = core.cast::<ICoreWebView2_2>()?.Environment()?;
            // Requests from out-of-process (cross-origin) iframes raise the event only
            // with a filter for every request source; then also the custom protocol
            // serves a stage page's own files.
            match core.cast::<ICoreWebView2_22>() {
                Ok(c) => c.AddWebResourceRequestedFilterWithRequestSourceKinds(
                    w!("*"),
                    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                    COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
                )?,
                Err(e) if frames => return Err(e),
                Err(_) => core.AddWebResourceRequestedFilter(
                    w!("*"),
                    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                )?,
            }
            core.add_WebResourceRequested(
                &WebResourceRequestedEventHandler::create(Box::new(move |_, a| {
                    if let Some(a) = a {
                        let req = a.Request()?;
                        let mut u = PWSTR::null();
                        req.Uri(&mut u)?;
                        let uri = take_pwstr(u);
                        if !uri.starts_with(&allowed) && !uri.starts_with("data:") {
                            let no = env.CreateWebResourceResponse(
                                None,
                                403,
                                w!("Blocked"),
                                PCWSTR::null(),
                            )?;
                            a.SetResponse(&no)?;
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            Ok(())
        }
    };
    guard().map_err(|e| {
        if frames {
            format!("this WebView2 runtime cannot serve NUI pages in frames ({e}); update Microsoft Edge WebView2")
        } else {
            e.to_string()
        }
    })
}
/// A page has no network: what is not answered in this process (its files and
/// callbacks are) goes to a proxy that isn't there.
const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI --disable-background-networking --autoplay-policy=no-user-gesture-required --force-webrtc-ip-handling-policy=disable_non_proxied_udp --proxy-server=http://127.0.0.1:1 --proxy-bypass-list=<-loopback>";
/// A mount's checked name, generation, entry and files (FiveM addresses made local).
type Bundle = (String, u64, String, BTreeMap<String, Vec<u8>>);
fn bundle(v: &Value) -> Result<Bundle, String> {
    let name = v["name"].as_str().ok_or("name")?.to_owned();
    let generation = v["gen"].as_u64().ok_or("gen")?;
    let entry = v["entry"].as_str().ok_or("entry")?;
    let map = v["files"].as_object().ok_or("missing files")?;
    if !wire::name_ok(&name) || !wire::path_ok(entry) || !map.contains_key(entry) || map.len() > 512
    {
        return Err("invalid or missing NUI page".into());
    }
    let mut size = 0;
    let mut files = BTreeMap::new();
    for (k, b) in map {
        if !wire::path_ok(k) {
            return Err("invalid asset path".into());
        }
        let bytes = STANDARD
            .decode(b.as_str().ok_or("invalid file")?)
            .map_err(|_| "invalid base64")?;
        size += bytes.len();
        if size > 8 * 1024 * 1024 {
            return Err("assets too large".into());
        }
        files.insert(k.clone(), wire::local_addresses(&name, k, bytes));
    }
    Ok((name, generation, entry.to_owned(), files))
}
/// A rect op's value: four fractions of the game's client area, or none (full window).
fn rect_of(v: &Value) -> Option<[f64; 4]> {
    v.as_array().and_then(|a| {
        let f: Vec<f64> = a.iter().filter_map(serde_json::Value::as_f64).collect();
        (f.len() == 4 && f.iter().all(|x| x.is_finite() && (0.0..=1.0).contains(x)))
            .then(|| [f[0], f[1], f[2], f[3]])
    })
}
fn make_page(
    parent: HWND,
    class: &[u16],
    v: &Value,
    ev: &Emitter,
    epoch: u64,
) -> Result<Page, String> {
    let (name, generation, entry, files) = bundle(v)?;
    // Every mount uses a fresh inaccessible-to-other-views origin. No disk URLs or filesystem mapping.
    let domain = format!("r{}-{epoch}.localhost", std::process::id());
    let host = format!("sixmnui.{domain}");
    let origin = format!("https://{host}");
    let url = format!("{origin}/{entry}");
    let sites: Sites = Rc::default();
    sites.borrow_mut().insert(
        domain,
        Rc::new(Site {
            files,
            csp: page_csp("'none'"),
            jquery: true,
        }),
    );
    let bootstrap = include_str!("bridge.js")
        .replace("__RESOURCE_NAME__", &json!(name).to_string())
        .replace("__RESOURCE_ORIGIN__", &json!(origin).to_string());
    let nav = url.clone();
    let ipcname = name.clone();
    let ipchost = host.clone();
    let sender = ev.clone();
    let readyname = name.clone();
    let ready = ev.clone();
    let readyurl = url.clone();
    let container = window(parent, class)?;
    let mut context = context()?;
    // The bridge goes in before the page's own scripts, in every frame (it
    // leaves all but the page's top frame alone): wry runs a main-frame-only
    // script only once the page has begun, after them where loading is slow.
    let view=builder(&mut context)
 .with_navigation_handler(move|u|u==nav).with_custom_protocol("sixmnui".into(),move|_,req|asset(req,&sites))
 .with_initialization_script_for_main_only(&bootstrap,false).with_ipc_handler(move|req|{
 if req.uri().scheme_str()!=Some("https")||req.uri().authority().map(|a|a.as_str())!=Some(&ipchost)||req.body().len()>36*1024{return}
 let Ok(v)=serde_json::from_str::<Value>(req.body())else{return};let (Some(id),Some(route))=(v["id"].as_u64(),v["route"].as_str())else{return};
 if id==0||id>9_007_199_254_740_991||!wire::route_ok(route)||v["data"].to_string().len()>32768{return}
 let _=sender.try_send(json!({"op":"call","name":ipcname,"gen":generation,"id":id,"route":route,"data":v["data"]}));
 }).with_on_page_load_handler(move|e,url|{if matches!(e,PageLoadEvent::Finished)&&url==readyurl {let _=ready.try_send(json!({"op":"ready","name":readyname,"gen":generation,"capture":crate::capture::enabled()}));}})
 .build_as_child(&container.0).map_err(|e|e.to_string())?;
    let sender = ev.clone();
    let owner = name.clone();
    harden(
        &view,
        format!("{origin}/"),
        ev,
        Box::new(move |_| {
            let _=sender.try_send(json!({"op":"error","name":owner,"gen":generation,"message":"NUI renderer failed; input released"}));
        }),
        false,
    )?;
    let capture = crate::capture::enabled().then(|| {
        crate::capture::Capture::prepare(&view);
        crate::capture::Capture::of(input::Doc {
            page: name.clone(),
            generation,
        })
    });
    view.load_url(&url).map_err(|e| e.to_string())?;
    Ok(Page {
        scale: if menu_page(&name) {
            MenuScale::new(&view.controller(), name != DIRECTORY_PANE)
        } else {
            None
        },
        view,
        container,
        _context: context,
        generation,
        keyboard: false,
        cursor: false,
        visible: v["hidden"] != true,
        shown: false,
        top_console: name == CONSOLE_PANE,
        position: Default::default(),
        sz: None,
        rect: rect_of(&v["rect"]),
        pinned: v["pinned"] == true,
        capture,
    })
}
fn resize_if_needed<T: PartialEq + Copy>(
    cached: &mut Option<T>,
    dims: T,
    place: impl FnOnce() -> bool,
) {
    if *cached != Some(dims) {
        // The native pane can move even when the browser resize fails.
        // Returning to the previous dimensions must retry both operations.
        *cached = None;
        if place() {
            *cached = Some(dims);
        }
    }
}

/// A resource page in the shared stage.
struct Frame {
    generation: u64,
    domain: String,
    keyboard: bool,
    cursor: bool,
    visible: bool,
}
/// What the stage's renderer lost.
enum Fault {
    /// Pages that fail (by their iframe names), and why.
    Frames(Vec<String>, String),
    /// The stage document or the browser: every page goes.
    All(String),
}
/// One transparent view over the game for every resource page. Its document
/// is trusted SixM code; each page is an iframe from its own origin.
struct Stage {
    view: WebView,
    container: Owned,
    _context: WebContext,
    sites: Sites,
    origin: String,
    ready: Rc<Cell<bool>>,
    faults: Rc<RefCell<VecDeque<Fault>>>,
    /// Scripts that wait for the stage document, and what kind of step each is.
    queue: Vec<(String, StepKind)>,
    frames: BTreeMap<String, Frame>,
    shown: bool,
    enabled: bool,
    sz: Option<(i32, i32)>,
    position: crate::scale::ParentPosition,
    focus_sent: Option<(String, bool, bool)>,
    /// The stock menus' zoom, given to their iframes (see `menu_page`).
    scale: Option<MenuScale>,
    zoom_sent: Option<f64>,
    capture: Option<crate::capture::Capture>,
}
impl Stage {
    fn new(parent: HWND, class: &[u16], ev: &Emitter, attempt: u64) -> Result<Self, String> {
        let pid = std::process::id();
        let domain = format!("top{attempt}-{pid}.localhost");
        let host = format!("sixmnui.{domain}");
        let origin = format!("https://{host}");
        let url = format!("{origin}/index.html");
        let sites: Sites = Rc::default();
        sites.borrow_mut().insert(
            domain,
            Rc::new(Site {
                files: BTreeMap::from([
                    ("index.html".to_owned(), STAGE_HTML.as_bytes().to_vec()),
                    ("stage.js".to_owned(), STAGE_JS.as_bytes().to_vec()),
                ]),
                csp: STAGE_CSP.into(),
                jquery: false,
            }),
        );
        // Runs in every frame; only a resource iframe of this stage keeps it.
        let bootstrap = include_str!("bridge.js")
            .replace("\"__STAGE_ORIGIN__\"", &json!(origin).to_string())
            .replace("__RESOURCE_NAME__", "null")
            .replace("__RESOURCE_ORIGIN__", "null");
        let ready = Rc::new(Cell::new(false));
        let faults: Rc<RefCell<VecDeque<Fault>>> = Rc::default();
        let container = window(parent, class)?;
        let mut context = context()?;
        let nav = url.clone();
        let served = sites.clone();
        let sender = ev.clone();
        let loaded = ready.clone();
        let stage_ready = ev.clone();
        let view = builder(&mut context)
            .with_navigation_handler(move |u| u == nav)
            .with_custom_protocol("sixmnui".into(), move |_, req| asset(req, &served))
            .with_initialization_script_for_main_only(&bootstrap, false)
            .with_ipc_handler(move |req| stage_event(&req, &host, &sender))
            .with_on_page_load_handler(move |e, u| {
                if matches!(e, PageLoadEvent::Finished) && u == url && !loaded.get() {
                    loaded.set(true);
                    let _ = stage_ready.try_send(json!({"op":"stage","ok":true,"gen":attempt,"capture":crate::capture::enabled()}));
                }
            })
            .build_as_child(&container.0)
            .map_err(|e| e.to_string())?;
        let lost = faults.clone();
        harden(
            &view,
            "https://sixmnui.".into(),
            ev,
            Box::new(move |a| {
                if let Some(f) = stage_fault(a) {
                    lost.borrow_mut().push_back(f);
                }
            }),
            true,
        )?;
        let capture = crate::capture::enabled().then(|| {
            crate::capture::Capture::prepare(&view);
            crate::capture::Capture::default()
        });
        view.load_url(&format!("{origin}/index.html"))
            .map_err(|e| e.to_string())?;
        let scale = MenuScale::new(&view.controller(), true);
        Ok(Self {
            view,
            container,
            _context: context,
            sites,
            origin,
            ready,
            faults,
            queue: Vec::new(),
            frames: BTreeMap::new(),
            shown: false,
            enabled: false,
            sz: None,
            position: Default::default(),
            focus_sent: None,
            scale,
            zoom_sent: None,
            capture,
        })
    }
    /// Runs stage script in order; what comes before the stage document has
    /// loaded waits. A captured stage runs it in the same sequence as its
    /// input, as what it changes decides where input lands; a message goes
    /// at once while no step waits, as it moves nothing.
    fn run(&mut self, js: String, kind: StepKind) {
        if self.ready.get() {
            self.flush();
            self.send_script(js, kind);
        } else {
            self.queue.push((js, kind));
        }
    }
    fn flush(&mut self) {
        if self.ready.get() {
            for (js, kind) in std::mem::take(&mut self.queue) {
                self.send_script(js, kind);
            }
        }
    }
    fn send_script(&self, js: String, kind: StepKind) {
        match &self.capture {
            Some(capture) if kind != StepKind::Once || capture.steps_pending() => {
                capture.step(&self.view, Step { js, kind });
            }
            _ => {
                let _ = self.view.evaluate_script(&js);
            }
        }
    }
    fn mount(&mut self, v: &Value, epoch: u64) -> Result<(), String> {
        let (name, generation, entry, files) = bundle(v)?;
        self.remove(&name);
        if self.frames.len() >= MAX_FRAMES {
            return Err(format!("maximum {MAX_FRAMES} NUI pages"));
        }
        let domain = format!("r{}-{epoch}.localhost", std::process::id());
        let origin = format!("https://sixmnui.{domain}");
        let url = format!("{origin}/{entry}");
        self.sites.borrow_mut().insert(
            domain.clone(),
            Rc::new(Site {
                files,
                csp: page_csp(&self.origin),
                jquery: true,
            }),
        );
        let visible = v["hidden"] != true;
        let rect = rect_of(&v["rect"]);
        self.run(
            format!(
                "__sixmStage.mount({},{generation},{},{},{visible},{},{},{});",
                json!(name),
                json!(url),
                json!(origin),
                json!(rect),
                v["pinned"] == true,
                menu_page(&name)
            ),
            StepKind::State,
        );
        self.frames.insert(
            name,
            Frame {
                generation,
                domain,
                keyboard: false,
                cursor: false,
                visible,
            },
        );
        Ok(())
    }
    fn remove(&mut self, name: &str) -> bool {
        let Some(f) = self.frames.remove(name) else {
            return false;
        };
        self.sites.borrow_mut().remove(&f.domain);
        self.run(
            format!("__sixmStage.remove({});", json!(name)),
            StepKind::State,
        );
        true
    }
    fn resize(&mut self, game: HWND, visible: bool) {
        let Some((width, height)) = crate::scale::surface_size(game) else {
            return;
        };
        let dims = (width.max(1), height.max(1));
        // A captured stage is drawn by the mod; its window stays off screen.
        let at = if self.capture.is_some() {
            crate::capture::OFF_SCREEN
        } else {
            (0, 0)
        };
        resize_if_needed(&mut self.sz, dims, || {
            let placed = unsafe {
                SetWindowPos(
                    self.container.0.0,
                    null_mut(),
                    at.0,
                    at.1,
                    dims.0,
                    dims.1,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                )
            };
            placed != 0
                && self
                    .view
                    .set_bounds(Rect {
                        position: PhysicalPosition::new(0, 0).into(),
                        size: PhysicalSize::new(dims.0 as u32, dims.1 as u32).into(),
                    })
                    .is_ok()
        });
        self.position.update(game, &self.view.controller());
        // Stock menus follow the game's size with a zoom of their own, as in a view of their own.
        if visible
            && let Some(zoom) = self.scale.as_ref().and_then(|s| s.zoom((width, height)))
            && self.zoom_sent != Some(zoom)
        {
            self.run(format!("__sixmStage.zoom({zoom});"), StepKind::State);
            self.zoom_sent = Some(zoom);
        }
        if visible != self.shown {
            if !visible {
                unsafe {
                    ShowWindow(self.container.0.0, SW_HIDE);
                }
            }
            let _ = self.view.set_visible(visible);
            if visible {
                unsafe {
                    ShowWindow(self.container.0.0, SW_SHOWNA);
                }
            }
            self.shown = visible;
        }
    }
    /// The stage takes input only while one of its pages has the focus.
    fn apply_focus(&mut self, game: HWND, focus: &str, active: bool) {
        let target = self
            .frames
            .get(focus)
            .filter(|f| f.visible && (f.keyboard || f.cursor));
        let enabled = active && target.is_some();
        let keyboard = target.is_some_and(|f| f.keyboard);
        // A captured stage's window never takes the input: the mod hands it on.
        if self.capture.is_none() {
            unsafe {
                EnableWindow(self.container.0.0, enabled.into());
                if enabled {
                    SetWindowPos(
                        self.container.0.0,
                        HWND_TOP,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                    );
                    if keyboard
                        && (!self.enabled || self.focus_sent.as_ref().is_none_or(|s| s.0 != focus))
                        && GetForegroundWindow() == game
                    {
                        let _ = self.view.focus();
                    }
                }
            }
        }
        self.enabled = enabled;
        // A captured stage is told its focus in the sequence of its input
        // (see `focus_to`).
        if self.capture.is_some() {
            return;
        }
        let want = (
            if target.is_some() {
                focus.to_owned()
            } else {
                String::new()
            },
            keyboard,
            enabled,
        );
        if self.focus_sent.as_ref() != Some(&want) {
            self.run(
                format!(
                    "__sixmStage.focus({},{},{});",
                    json!(want.0),
                    want.1,
                    want.2
                ),
                StepKind::Target(None),
            );
            self.focus_sent = Some(want);
        }
    }
    /// Tells a captured stage its focus, in the sequence of its input: what
    /// comes after goes to `target`.
    fn focus_to(&mut self, want: (String, bool, bool), target: Option<input::Doc>) {
        if self.focus_sent.as_ref() == Some(&want) {
            return;
        }
        self.run(
            format!(
                "__sixmStage.focus({},{},{});",
                json!(want.0),
                want.1,
                want.2
            ),
            StepKind::Target(target),
        );
        self.focus_sent = Some(want);
    }
}
/// What the stage document tells the host: a page is ready, or a page's callback.
fn stage_event(req: &Request<String>, host: &str, ev: &Emitter) {
    if req.uri().scheme_str() != Some("https")
        || req.uri().authority().map(|a| a.as_str()) != Some(host)
        || req.body().len() > 40 * 1024
    {
        return;
    }
    let Ok(v) = serde_json::from_str::<Value>(req.body()) else {
        return;
    };
    let (Some(name), Some(generation)) = (v["name"].as_str(), v["gen"].as_u64()) else {
        return;
    };
    if !wire::name_ok(name) || reserved(name) {
        return;
    }
    match v["op"].as_str() {
        Some("ready") => {
            let _ = ev.try_send(json!({"op":"ready","name":name,"gen":generation}));
        }
        Some("call") => {
            let (Some(id), Some(route)) = (v["id"].as_u64(), v["route"].as_str()) else {
                return;
            };
            if id == 0
                || id > 9_007_199_254_740_991
                || !wire::route_ok(route)
                || v["data"].to_string().len() > 32768
            {
                return;
            }
            let _ = ev.try_send(json!({"op":"call","name":name,"gen":generation,"id":id,"route":route,"data":v["data"]}));
        }
        _ => {}
    }
}
/// Which pages a renderer failure took. A page's own iframe renderer is just
/// that page; the GPU process recovers by itself.
fn stage_fault(a: &ICoreWebView2ProcessFailedEventArgs) -> Option<Fault> {
    let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
    unsafe { a.ProcessFailedKind(&mut kind) }.ok()?;
    // For the log: what failed, why, and its exit code.
    let detail = {
        let (mut reason, mut code) = (COREWEBVIEW2_PROCESS_FAILED_REASON::default(), 0);
        if let Ok(a2) = a.cast::<ICoreWebView2ProcessFailedEventArgs2>() {
            unsafe {
                let _ = a2.Reason(&mut reason);
                let _ = a2.ExitCode(&mut code);
            }
        }
        format!("kind {}, reason {}, exit {code:#x}", kind.0, reason.0)
    };
    if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED {
        let names = (|| -> windows::core::Result<Vec<String>> {
            let mut names = Vec::new();
            unsafe {
                let it = a
                    .cast::<ICoreWebView2ProcessFailedEventArgs2>()?
                    .FrameInfosForFailedProcess()?
                    .GetIterator()?;
                let mut more = Default::default();
                it.HasCurrent(&mut more)?;
                while more.as_bool() {
                    let mut n = PWSTR::null();
                    it.GetCurrent()?.Name(&mut n)?;
                    names.push(take_pwstr(n));
                    it.MoveNext(&mut more)?;
                }
            }
            Ok(names)
        })();
        return Some(match names {
            Ok(names) => Fault::Frames(names, format!("NUI page renderer failed ({detail})")),
            Err(_) => Fault::All(format!("NUI page renderer failed ({detail})")),
        });
    }
    (kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
        || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE
        || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED)
        .then(|| Fault::All(format!("NUI renderer failed ({detail})")))
}
fn resize(p: &mut Page, game: HWND, visible: bool) {
    let Some((width, height)) = crate::scale::surface_size(game) else {
        return;
    };
    let (gw, gh) = (width.max(1), height.max(1));
    let place = match p.rect {
        Some([l, t, w, h]) => (
            (
                (l * f64::from(gw)).round() as i32,
                (t * f64::from(gh)).round() as i32,
            ),
            (
                ((w * f64::from(gw)).round() as i32).max(1),
                ((h * f64::from(gh)).round() as i32).max(1),
            ),
        ),
        None => ((0, 0), (gw, pane_height(height, p.top_console))),
    };
    resize_if_needed(&mut p.sz, place, || {
        let (at, dims) = place;
        // A captured page is drawn by the mod; its window stays off screen.
        let at = if p.capture.is_some() {
            crate::capture::OFF_SCREEN
        } else {
            at
        };
        let placed = unsafe {
            SetWindowPos(
                p.container.0.0,
                null_mut(),
                at.0,
                at.1,
                dims.0,
                dims.1,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        };
        placed != 0
            && p.view
                .set_bounds(Rect {
                    position: PhysicalPosition::new(0, 0).into(),
                    size: PhysicalSize::new(dims.0 as u32, dims.1 as u32).into(),
                })
                .is_ok()
    });
    p.position.update(game, &p.view.controller());
    if visible && let Some(scale) = &mut p.scale {
        // Even the quarter-height console uses the full game's text scale.
        scale.update((width, height));
    }
    if visible != p.shown {
        // Remove the native pane from the compositor before asking WebView
        // to stop drawing. A slow renderer must not delay removing stale pixels.
        if !visible {
            unsafe {
                ShowWindow(p.container.0.0, SW_HIDE);
            }
        }
        let _ = p.view.set_visible(visible);
        if visible {
            unsafe {
                ShowWindow(p.container.0.0, SW_SHOWNA);
            }
        }
        p.shown = visible;
    }
}
/// Who holds the input now: the focused page, while it is shown, with the
/// devices it asked for, at its current load, while no SixM menu covers the
/// pages and the game's window is in front.
fn current_hold(
    focus: &str,
    pages: &BTreeMap<String, Page>,
    stage: &Option<Stage>,
    suspended: bool,
    game: HWND,
) -> Option<input::Hold> {
    let page = pages.get(focus).filter(|p| p.visible);
    let frame = stage
        .as_ref()
        .and_then(|s| s.frames.get(focus))
        .filter(|f| f.visible);
    let (keyboard, cursor) = page
        .map(|p| (p.keyboard, p.cursor))
        .or(frame.map(|f| (f.keyboard, f.cursor)))
        .unwrap_or_default();
    let holder = input::Holder {
        own: page.map(|p| p.generation),
        framed: frame.map(|f| f.generation),
        stage_ready: stage.as_ref().is_some_and(|s| s.ready.get()),
    };
    let active = !suspended && unsafe { IsIconic(game) == 0 && GetForegroundWindow() == game };
    input::hold(focus, holder, keyboard, cursor, active)
}

/// Hands the input to `new`: the page that held it lets go of what it holds
/// no longer, in the view it held it in.
fn pass_input(
    hold: &mut Option<input::Hold>,
    new: Option<input::Hold>,
    pages: &BTreeMap<String, Page>,
    stage: &Option<Stage>,
) {
    let what = input::letting_go(hold, &new);
    if let Some(old) = hold.as_ref()
        && (what.keys || what.buttons)
    {
        if old.stage {
            if let Some(s) = stage
                && let Some(capture) = &s.capture
            {
                capture.let_go(&s.view, what);
            }
        } else if let Some(p) = pages.get(&old.page)
            && let Some(capture) = &p.capture
        {
            capture.let_go(&p.view, what);
        }
    }
    *hold = new;
}

/// Settles who holds the input: the page that held it lets go of what it
/// holds no longer, then a captured stage is told its new focus, in that
/// order in its sequence. Runs wherever the focus, a page or a frame
/// changes, before the script that changes the frame.
fn reconcile(
    hold: &mut Option<input::Hold>,
    focus: &str,
    pages: &BTreeMap<String, Page>,
    stage: &mut Option<Stage>,
    suspended: bool,
    game: HWND,
) {
    let now = current_hold(focus, pages, stage, suspended, game);
    pass_input(hold, now, pages, stage);
    if let Some(s) = stage.as_mut()
        && s.capture.is_some()
    {
        let shown = s
            .frames
            .get(focus)
            .filter(|f| f.visible && (f.keyboard || f.cursor))
            .map(|f| (focus, f.keyboard));
        let (want, target) = input::stage_want(shown, hold);
        s.focus_to(want, target);
    }
}

fn apply_focus(p: &Page, game: HWND, active: bool) {
    // A captured page's window never takes the input: the mod hands it on.
    if p.capture.is_some() {
        return;
    }
    unsafe {
        EnableWindow(p.container.0.0, active.into());
        if active {
            SetWindowPos(
                p.container.0.0,
                HWND_TOP,
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            );
            if p.keyboard && GetForegroundWindow() == game {
                let _ = p.view.focus();
            }
        }
    }
}
fn pump() {
    unsafe {
        let mut msg = MSG::default();
        for _ in 0..256 {
            if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                break;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
/// Stage rebuilds after renderer failures, before the stage gives up for good.
const STAGE_RETRIES: u32 = 3;
/// Resource pages with a view each, when there is no shared view.
const MAX_VIEWS: usize = 24;
pub fn run() -> Result<(), String> {
    let args = std::env::args().collect::<Vec<_>>();
    let probe = args.len() == 4 && args[3] == "--probe";
    // `--no-stage`: every page in a view of its own, as before the shared view.
    let no_stage = args.len() == 4 && args[3] == "--no-stage";
    if (args.len() != 3 && !probe && !no_stage) || args[1] != "--game-pid" {
        return Err("expected --game-pid".into());
    }
    let pid = args[2].parse().map_err(|_| "bad PID")?;
    let parent = game(pid)?;
    if probe {
        let report = json!({ "op": "probe", "window": parent as usize });
        wire::write_frame(&mut std::io::stdout().lock(), &report, wire::MAX_EVENT)
            .map_err(|error| error.to_string())?;
        return Ok(());
    }
    crate::scale::bind_surface_thread(parent)?;
    let class = register_class()?;
    let (tx, rx) = mpsc::sync_channel::<Value>(8);
    thread::spawn(move || {
        let mut r = std::io::stdin().lock();
        while let Ok(v) = wire::read_frame(&mut r, wire::MAX_FRAME) {
            if tx.send(v).is_err() {
                break;
            }
        }
    });
    let (ev, out) = mpsc::sync_channel::<Value>(128);
    thread::spawn(move || {
        let mut w = std::io::stdout().lock();
        while let Ok(v) = out.recv() {
            // Captured pages' images are larger than other events.
            let written = wire::write_frame(&mut w, &v, wire::event_limit(&v));
            if crate::capture::counted(&v) {
                crate::capture::FRAMES_QUEUED.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
            }
            if written.is_err() {
                break;
            }
        }
    });
    let mut pages: BTreeMap<String, Page> = BTreeMap::new();
    // The shared view is made at once, so the first page opens warm.
    let mut stage_attempts: u64 = 1;
    let mut stage = match if no_stage {
        Err("turned off".into())
    } else {
        Stage::new(parent, &class, &ev, stage_attempts)
    } {
        Ok(s) => Some(s),
        Err(e) => {
            let _ = ev.try_send(json!({"op":"stage","ok":false,"message":e}));
            None
        }
    };
    let mut stage_rebuilds = 0;
    let mut focus = String::new();
    let mut input_hold: Option<input::Hold> = None;
    let mut suspended = false;
    let mut epoch = 0;
    let mut last = Instant::now();
    let mut previously_active = false;
    let mut had_browser_focus = false;
    loop {
        pump();
        if unsafe { IsWindow(parent) } == 0 {
            break;
        }
        let mut current = 0;
        unsafe {
            GetWindowThreadProcessId(parent, &mut current);
        }
        if current != pid {
            break;
        }
        let mut update = false;
        // Renderer failures: the pages concerned go (SixM loads them again when
        // they are next wanted); a lost stage is made again.
        let fault = stage
            .as_ref()
            .and_then(|s| s.faults.borrow_mut().pop_front());
        if let Some(fault) = fault {
            let s = stage.as_mut().unwrap();
            let (lost, why): (Vec<String>, String) = match &fault {
                Fault::Frames(names, detail) => (
                    names
                        .iter()
                        .filter(|n| s.frames.contains_key(*n))
                        .cloned()
                        .collect(),
                    format!("{detail}; input released"),
                ),
                Fault::All(message) => (
                    s.frames.keys().cloned().collect(),
                    format!("{message}; input released"),
                ),
            };
            // A lost frame owes nothing any more: its document is gone. The
            // focus leaves it before the stage is told it is gone.
            let gone: Vec<(String, Option<u64>)> = lost
                .iter()
                .map(|n| (n.clone(), s.frames.get(n).map(|f| f.generation)))
                .collect();
            for (n, generation) in &gone {
                if focus == *n {
                    focus.clear();
                }
                if let (Some(capture), Some(generation)) = (&s.capture, generation) {
                    capture.expire(&input::Doc {
                        page: n.clone(),
                        generation: *generation,
                    });
                }
            }
            if matches!(fault, Fault::All(_)) {
                // The view goes, and what it was owed with it.
                if input_hold.as_ref().is_some_and(|h| h.stage) {
                    input_hold = None;
                }
            } else {
                reconcile(
                    &mut input_hold,
                    &focus,
                    &pages,
                    &mut stage,
                    suspended,
                    parent,
                );
            }
            let s = stage.as_mut().unwrap();
            for (n, generation) in &gone {
                s.remove(n);
                let _ = ev.try_send(json!({"op":"error","name":n,"gen":generation,"message":why}));
            }
            if let Fault::All(message) = fault {
                stage = None;
                stage_rebuilds += 1;
                if stage_rebuilds <= STAGE_RETRIES {
                    stage_attempts += 1;
                    stage = Stage::new(parent, &class, &ev, stage_attempts)
                        .map_err(|e| {
                            let _ = ev.try_send(json!({"op":"stage","ok":false,"message":e}));
                        })
                        .ok();
                } else {
                    let _ = ev.try_send(json!({"op":"stage","ok":false,"message":message}));
                }
            }
            update = true;
        }
        if let Some(s) = stage.as_mut() {
            s.flush();
        }
        for _ in 0..16 {
            let v = match rx.try_recv() {
                Ok(v) => v,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(_) => return Ok(()),
            };
            let n = v["name"].as_str().unwrap_or("");
            // Every resource page goes in the stage; the reserved panes keep a view each.
            let framed = !reserved(n);
            match v["op"].as_str().unwrap_or("") {
                "mount" if framed && stage.is_some() => {
                    if focus == n {
                        focus.clear();
                    }
                    pages.remove(n);
                    // The page replaced lets go before the stage loses its frame.
                    reconcile(
                        &mut input_hold,
                        &focus,
                        &pages,
                        &mut stage,
                        suspended,
                        parent,
                    );
                    epoch += 1;
                    let result = stage.as_mut().unwrap().mount(&v, epoch);
                    if let Err(e) = result {
                        let _ =
                            ev.try_send(json!({"op":"error","name":n,"gen":v["gen"],"message":e}));
                    }
                    update = true;
                }
                // System panes, and every page when there is no shared view
                // (a WebView2 runtime too old for it): a view each.
                "mount" => {
                    pages.remove(n);
                    if focus == n {
                        focus.clear();
                    }
                    epoch += 1;
                    let spare = pages.keys().filter(|k| !menu_page(k)).count() < MAX_VIEWS;
                    match if reserved(n) || spare {
                        make_page(parent, &class, &v, &ev, epoch)
                    } else {
                        Err(format!(
                            "maximum {MAX_VIEWS} NUI pages without the shared view"
                        ))
                    } {
                        Ok(p) => {
                            pages.insert(n.into(), p);
                        }
                        Err(e) => {
                            let _ = ev.try_send(
                                json!({"op":"error","name":n,"gen":v["gen"],"message":e}),
                            );
                        }
                    }
                    update = true;
                }
                "remove" => {
                    let known = pages.contains_key(n)
                        || stage.as_ref().is_some_and(|s| s.frames.contains_key(n));
                    if known && focus == n {
                        focus.clear();
                        update = true;
                    }
                    // The page lets go before it goes.
                    reconcile(
                        &mut input_hold,
                        &focus,
                        &pages,
                        &mut stage,
                        suspended,
                        parent,
                    );
                    if pages.remove(n).is_none()
                        && let Some(s) = stage.as_mut()
                    {
                        s.remove(n);
                    }
                }
                "msg" => {
                    if let Some(p) = pages.get(n) {
                        let _ = p.view.evaluate_script(&format!(
                            "window.dispatchEvent(new MessageEvent('message',{{data:{}}}));",
                            v["data"]
                        ));
                    } else if let Some(s) = stage.as_mut().filter(|s| s.frames.contains_key(n)) {
                        s.run(
                            format!("__sixmStage.msg({},{});", json!(n), v["data"]),
                            StepKind::Once,
                        );
                    }
                }
                "reply" => {
                    let (Some(generation), Some(id)) = (v["gen"].as_u64(), v["id"].as_u64()) else {
                        continue;
                    };
                    if let Some(p) = pages.get(n) {
                        if generation == p.generation {
                            let _ = p.view.evaluate_script(&format!(
                                "window.__sixmReply?.({id},{});",
                                v["data"]
                            ));
                        }
                    } else if let Some(s) = stage
                        .as_mut()
                        .filter(|s| s.frames.get(n).is_some_and(|f| f.generation == generation))
                    {
                        s.run(
                            format!(
                                "__sixmStage.reply({},{generation},{id},{});",
                                json!(n),
                                v["data"]
                            ),
                            StepKind::Once,
                        );
                    }
                }
                "focus" => {
                    let (keyboard, cursor) = (v["key"] == true, v["cursor"] == true);
                    let known = if let Some(p) = pages.get_mut(n) {
                        (p.keyboard, p.cursor) = (keyboard, cursor);
                        true
                    } else if let Some(f) = stage.as_mut().and_then(|s| s.frames.get_mut(n)) {
                        (f.keyboard, f.cursor) = (keyboard, cursor);
                        true
                    } else {
                        false
                    };
                    if known {
                        if keyboard || cursor {
                            focus = n.to_owned()
                        } else if focus == n {
                            focus.clear();
                        }
                        update = true;
                    }
                }
                "visibility" => {
                    let visible = v["value"] == true;
                    // A page hidden lets go before it is hidden; one shown
                    // gets its input only after it is.
                    if let Some(p) = pages.get_mut(n) {
                        p.visible = visible;
                        reconcile(
                            &mut input_hold,
                            &focus,
                            &pages,
                            &mut stage,
                            suspended,
                            parent,
                        );
                        update = true;
                    } else if let Some(f) = stage.as_mut().and_then(|s| s.frames.get_mut(n)) {
                        f.visible = visible;
                        if visible {
                            stage.as_mut().unwrap().run(
                                format!("__sixmStage.show({},{visible});", json!(n)),
                                StepKind::State,
                            );
                        }
                        reconcile(
                            &mut input_hold,
                            &focus,
                            &pages,
                            &mut stage,
                            suspended,
                            parent,
                        );
                        if !visible {
                            stage.as_mut().unwrap().run(
                                format!("__sixmStage.show({},{visible});", json!(n)),
                                StepKind::State,
                            );
                        }
                        update = true;
                    }
                }
                "rect" => {
                    let (rect, pinned) = (rect_of(&v["value"]), v["pinned"] == true);
                    if let Some(p) = pages.get_mut(n) {
                        p.rect = rect;
                        p.pinned = pinned;
                        p.sz = None;
                        update = true;
                    } else if let Some(s) = stage.as_mut().filter(|s| s.frames.contains_key(n)) {
                        s.run(
                            format!("__sixmStage.place({},{},{pinned});", json!(n), json!(rect)),
                            StepKind::State,
                        );
                        update = true;
                    }
                }
                "stage_state" => {
                    // Diagnostics (tests, `nui status`): the stage's frames, no page contents.
                    // A captured stage answers in the sequence of its input, so
                    // the state shows what the input before it met.
                    let js = format!("JSON.stringify(__sixmStage.state({}))", v["points"]);
                    let sender = ev.clone();
                    if let Some(s) = stage.as_ref().filter(|s| s.ready.get())
                        && let Some(capture) = &s.capture
                    {
                        capture.ask(&s.view, js, move |r| {
                            let state = r
                                .as_str()
                                .and_then(|t| serde_json::from_str::<Value>(t).ok())
                                .unwrap_or(Value::Null);
                            let _ = sender.try_send(json!({"op":"stage_state","state":state}));
                        });
                    } else if let Some(s) = stage.as_ref().filter(|s| s.ready.get()) {
                        let _ = s.view.evaluate_script_with_callback(&js, move |r| {
                            let state = serde_json::from_str::<String>(&r)
                                .ok()
                                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                                .unwrap_or(Value::Null);
                            let _ = sender.try_send(json!({"op":"stage_state","state":state}));
                        });
                    } else {
                        let _ = ev.try_send(json!({"op":"stage_state","state":null}));
                    }
                }
                "suspend" => {
                    suspended = v["value"] == true;
                    update = true;
                }
                // The player's input for a captured page, which only the page
                // holding the focus, at the load it was sent for, gets.
                "input" if crate::capture::enabled() => {
                    let generation = v["gen"].as_u64().unwrap_or(0);
                    let events: Vec<_> = v["events"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(input::InputEvent::from_value)
                        .collect();
                    // Whoever held the input lets go first of what it holds
                    // no longer: a key down in one page must not stay down
                    // while the next gets the keyboard.
                    reconcile(
                        &mut input_hold,
                        &focus,
                        &pages,
                        &mut stage,
                        suspended,
                        parent,
                    );
                    let Some(hold) = &input_hold else {
                        continue;
                    };
                    let events: Vec<_> = events.into_iter().filter(|e| hold.takes(e)).collect();
                    match input::route(n, generation, &input_hold) {
                        input::Route::Own => {
                            if let Some(p) = pages.get(n)
                                && let Some(capture) = &p.capture
                            {
                                capture.input(&p.view, &events, p.sz.map_or((0, 0), |(at, _)| at));
                            }
                        }
                        input::Route::Stage => {
                            if let Some(s) = &stage
                                && let Some(capture) = &s.capture
                            {
                                capture.input(&s.view, &events, (0, 0));
                            }
                        }
                        input::Route::Nowhere => {}
                    }
                }
                _ => {}
            }
        }
        // A captured view that loses the focus or a device, is removed or
        // reloaded, or whose game window goes behind another, lets go of
        // what it holds down.
        reconcile(
            &mut input_hold,
            &focus,
            &pages,
            &mut stage,
            suspended,
            parent,
        );
        let restored = unsafe { IsIconic(parent) == 0 };
        let present = !suspended && restored;
        // Losing foreground disables browser input, but the pane remains
        // part of the game window and follows its z-order during Alt-Tab.
        let active = present && unsafe { GetForegroundWindow() == parent };
        if last.elapsed() >= Duration::from_millis(50) || update || previously_active != active {
            if let Some(s) = stage.as_mut() {
                let any = s.frames.values().any(|f| f.visible);
                s.resize(parent, present && any);
                if update || active != previously_active {
                    s.apply_focus(parent, &focus, active);
                }
            }
            for (n, p) in &mut pages {
                resize(
                    p,
                    parent,
                    (present || (restored && p.top_console)) && p.visible,
                );
                if update || active != previously_active {
                    apply_focus(
                        p,
                        parent,
                        !p.top_console && active && p.visible && *n == focus,
                    );
                }
            }
            // Pinned pages (a HUD) stay above full-window pages, also focused ones.
            if update || active != previously_active {
                for p in pages.values().filter(|p| p.pinned && p.visible) {
                    unsafe {
                        SetWindowPos(
                            p.container.0.0,
                            HWND_TOP,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                        );
                    }
                }
            }
            let browser_focused = active
                && (pages.get(&focus).is_some_and(|p| p.visible)
                    || stage
                        .as_ref()
                        .is_some_and(|s| s.frames.get(&focus).is_some_and(|f| f.visible)));
            if had_browser_focus && !browser_focused && unsafe { GetForegroundWindow() == parent } {
                unsafe {
                    SetFocus(parent);
                }
            }
            had_browser_focus = browser_focused;
            previously_active = active;
            last = Instant::now();
        }
        // Not before the stage has said it is up: the mod takes its images from then on.
        if let Some(s) = &stage
            && s.ready.get()
            && let Some(capture) = &s.capture
        {
            capture.tick(
                &s.view,
                s.shown,
                &ev,
                wire::STAGE_VIEW,
                stage_attempts,
                (0, 0),
            );
        }
        for (n, p) in &pages {
            if let Some(capture) = &p.capture {
                let at = p.sz.map_or((0, 0), |(at, _)| at);
                capture.tick(&p.view, p.shown, &ev, n, p.generation, at);
            }
        }
        // A view whose sequence cannot go on: a page that does not let go of
        // its input is unloaded, a stage whose own scripts fail is made again.
        if let Some(s) = &stage
            && let Some(trouble) = s.capture.as_ref().and_then(|c| c.trouble())
        {
            let mut faults = s.faults.borrow_mut();
            match trouble {
                input::Trouble::Debtor(Some(doc)) => {
                    s.capture.as_ref().unwrap().expire(&doc);
                    if s.frames
                        .get(&doc.page)
                        .is_some_and(|f| f.generation == doc.generation)
                    {
                        faults.push_back(Fault::Frames(
                            vec![doc.page],
                            "NUI page does not let go of its input".into(),
                        ));
                    }
                }
                _ if faults.iter().any(|f| matches!(f, Fault::All(_))) => {}
                _ => faults.push_back(Fault::All("NUI stage stopped answering".into())),
            }
        }
        let stuck: Vec<String> = pages
            .iter()
            .filter(|(_, p)| p.capture.as_ref().is_some_and(|c| c.trouble().is_some()))
            .map(|(n, _)| n.clone())
            .collect();
        for n in stuck {
            if focus == n {
                focus.clear();
            }
            let generation = pages.get(&n).map(|p| p.generation);
            if input_hold.as_ref().is_some_and(|h| !h.stage && h.page == n) {
                input_hold = None;
            }
            pages.remove(&n);
            let _ = ev.try_send(json!({"op":"error","name":n,"gen":generation,"message":"NUI page does not let go of its input; removed"}));
        }
        thread::sleep(Duration::from_millis(8));
    }
    Ok(())
}

#[cfg(test)]
mod game_window_tests {
    use super::*;
    #[test]
    fn returning_to_old_size_retries_after_partial_resize() {
        let a = (1920, 1080);
        let b = (1536, 864);
        let mut cached = Some(a);
        let mut pane = a;
        resize_if_needed(&mut cached, b, || {
            pane = b;
            false // native placement succeeded, browser bounds failed
        });
        assert_eq!(pane, b);
        assert_eq!(cached, None);
        resize_if_needed(&mut cached, a, || {
            pane = a;
            true
        });
        assert_eq!(pane, a);
        assert_eq!(cached, Some(a));
        resize_if_needed(&mut cached, a, || panic!("redundant placement"));
    }

    #[test]
    fn only_the_stock_menus_follow_the_game_and_only_console_is_short() {
        for page in [
            "sixm-system-browser",
            CONSOLE_PANE,
            "peds",
            "chat",
            "roster",
        ] {
            assert!(menu_page(page));
        }
        assert!(!menu_page("nui_demo"));
        assert!(!menu_page("chat-custom"));
        assert_eq!(pane_height(2160, true), 540);
        assert_eq!(pane_height(2160, false), 2160);
    }

    #[test]
    fn accepts_the_game_class_without_matching_foreign_window_classes() {
        for name in ["sgaWindowClass", "larp"] {
            assert!(game_window_class(&name.encode_utf16().collect::<Vec<_>>()));
        }
        for name in [
            "larp-unrelated",
            "Chrome_WidgetWin_1",
            "",
            "sgaWindowClass2",
        ] {
            assert!(!game_window_class(&name.encode_utf16().collect::<Vec<_>>()));
        }
    }
    #[test]
    fn stage_pages_may_be_framed_only_by_the_stage() {
        let framed = page_csp("https://sixmnui.top1-7.localhost");
        assert!(framed.contains("frame-ancestors https://sixmnui.top1-7.localhost;"));
        assert!(page_csp("'none'").contains("frame-ancestors 'none';"));
        assert!(STAGE_CSP.contains("script-src 'self';") && !STAGE_CSP.contains("unsafe-eval"));
        assert!(reserved(CONSOLE_PANE) && reserved(DIRECTORY_PANE) && !reserved("chat"));
    }
    #[test]
    fn rects_are_four_fractions() {
        assert_eq!(
            rect_of(&json!([0.1, 0.2, 0.3, 0.4])),
            Some([0.1, 0.2, 0.3, 0.4])
        );
        assert_eq!(rect_of(&json!([0.1, 0.2, 1.3, 0.4])), None);
        assert_eq!(rect_of(&json!(null)), None);
    }
}
