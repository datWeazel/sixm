//! The shared NUI stage in the real embedded browser, without LARP: two (three)
//! fake resource pages as iframes of one view. Message delivery, origin
//! isolation, callbacks, unload and a fresh page on remount, focus/pointer
//! rules and rect/pinned placement, and the reserved panes staying apart.
//!   cargo test --release -p sixm-nui-host --test stage_harness -- --ignored
#![cfg(windows)]

#[path = "../src/wire.rs"]
mod wire;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    io::Write,
    os::windows::process::CommandExt,
    process::{Child, ChildStdin, Command, Stdio},
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{System::LibraryLoader::GetModuleHandleW, UI::WindowsAndMessaging::*};

struct Fixture(windows_sys::Win32::Foundation::HWND);
impl Fixture {
    fn new() -> Self {
        Self::sized(WS_OVERLAPPEDWINDOW, 1000, 700)
    }
    /// A popup's size is not clamped to the screen, so it can stand in for a big game window.
    fn sized(style: u32, width: i32, height: i32) -> Self {
        let class: Vec<_> = "sgaWindowClass".encode_utf16().chain([0]).collect();
        // A synthetic game window of this test process. It is never shown.
        unsafe {
            let module = GetModuleHandleW(null());
            let wc = WNDCLASSW {
                lpfnWndProc: Some(DefWindowProcW),
                hInstance: module,
                lpszClassName: class.as_ptr(),
                ..Default::default()
            };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                style,
                0,
                0,
                width,
                height,
                null_mut(),
                null_mut(),
                module,
                null(),
            );
            assert!(!hwnd.is_null());
            Self(hwnd)
        }
    }
    fn pump(&self) {
        unsafe {
            let mut msg = MSG::default();
            for _ in 0..160 {
                if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                    break;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.0) };
    }
}

struct Driver {
    fixture: Fixture,
    child: Child,
    input: ChildStdin,
    rx: Receiver<Value>,
    /// Every callback the pages made, answered already.
    calls: Vec<Value>,
    /// Calls a wait already returned (each is returned once).
    taken: Vec<bool>,
    others: Vec<Value>,
}
impl Drop for Driver {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Driver {
    fn start() -> Self {
        Self::start_in(Fixture::new())
    }
    fn start_in(fixture: Fixture) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_sixm-nui-host"));
        command.args(["--game-pid", &std::process::id().to_string()]);
        if std::env::var_os("SIXM_NO_STAGE").is_some() {
            command.arg("--no-stage");
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(0x08000000)
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let mut output = child.stdout.take().unwrap();
        let (events, rx) = mpsc::channel::<Value>();
        thread::spawn(move || {
            while let Ok(v) = wire::read_frame(&mut output, wire::MAX_EVENT) {
                if events.send(v).is_err() {
                    break;
                }
            }
        });
        Self {
            fixture,
            child,
            input,
            rx,
            calls: vec![],
            taken: vec![],
            others: vec![],
        }
    }
    fn send(&mut self, v: Value) {
        wire::write_frame(&mut self.input, &v, wire::MAX_FRAME).unwrap();
        self.input.flush().unwrap();
    }
    /// Pumps the window and answers callbacks until `found` matches an event.
    fn wait(&mut self, what: &str, found: impl Fn(&Value) -> bool) -> Value {
        if let Some(i) = (0..self.calls.len()).find(|&i| !self.taken[i] && found(&self.calls[i])) {
            self.taken[i] = true;
            return self.calls[i].clone();
        }
        if let Some(i) = self.others.iter().position(&found) {
            return self.others.remove(i);
        }
        let end = Instant::now() + Duration::from_secs(20);
        while Instant::now() < end {
            self.fixture.pump();
            while let Ok(e) = self.rx.try_recv() {
                if std::env::var_os("SIXM_TRACE").is_some() {
                    eprintln!("EVENT {e}");
                }
                if e["op"] == "call" {
                    let data = &e["data"];
                    let answer = match e["route"].as_str() {
                        Some("echo") => {
                            json!({"double": data["n"].as_i64().unwrap_or(0) * 2, "to": e["name"]})
                        }
                        Some("thing") => json!({"n": data["n"].as_i64().unwrap_or(0) + 1}),
                        _ => json!({"ok": true}),
                    };
                    let reply = json!({"op":"reply","name":e["name"],"gen":e["gen"],"id":e["id"],"data":answer});
                    self.send(reply);
                    self.calls.push(e.clone());
                    let hit = found(&e);
                    self.taken.push(hit);
                    if hit {
                        return e;
                    }
                } else if found(&e) {
                    return e;
                } else {
                    self.others.push(e);
                }
            }
            if let Some(status) = self.child.try_wait().unwrap() {
                panic!("helper exited ({status}) waiting for {what}");
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!(
            "timed out waiting for {what}; calls={:?} others={:?}",
            self.calls, self.others
        );
    }
    fn call(&mut self, what: &str, name: &str, route: &str) -> Value {
        let (name, route) = (name.to_owned(), route.to_owned());
        self.wait(what, move |e| {
            e["op"] == "call" && e["name"] == name && e["route"] == route
        })["data"]
            .clone()
    }
    fn state(&mut self, points: Value) -> Value {
        // Let the stage apply what was sent (it lays out on its own timer).
        let end = Instant::now() + Duration::from_millis(250);
        while Instant::now() < end {
            self.fixture.pump();
            thread::sleep(Duration::from_millis(5));
        }
        self.send(json!({"op":"stage_state","points":points}));
        self.wait("stage state", |e| e["op"] == "stage_state")["state"].clone()
    }
    fn mount(&mut self, name: &str, generation: u64, files: &[(&str, &str)]) {
        let files: serde_json::Map<String, Value> = files
            .iter()
            .map(|(k, v)| ((*k).to_owned(), Value::from(STANDARD.encode(v))))
            .collect();
        self.send(json!({"op":"mount","name":name,"gen":generation,"entry":"ui/index.html","files":files}));
    }
}

fn frame<'a>(state: &'a Value, name: &str) -> &'a Value {
    state["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == name)
        .unwrap_or_else(|| panic!("no frame {name} in {state}"))
}

const PAGE: &str = r#"<!doctype html><meta charset="utf-8"><script src="nui://game/ui/jquery.js"></script>
<style>html,body{background:transparent}</style><script defer src="main.js"></script>"#;
const SCRIPT: &str = r#"
const me = GetParentResourceName();
const post = (route, data) => fetch('/' + route, {method: 'POST', headers: {'Content-Type': 'application/json'},
  body: JSON.stringify(data)}).then((r) => r.json());
let count = 0, loadedAt = null;
const seen = [];
window.addEventListener('load', () => { loadedAt = performance.now(); });
window.addEventListener('message', async ({data}) => {
  count++;
  if (data?.cmd === 'echo') {
    const reply = await post('echo', {me, n: data.n});
    await post('got', {me, reply, count});
  } else if (data?.cmd === 'early') {
    post('early', {me, afterLoad: loadedAt !== null, count});
  } else if (data?.cmd === 'jq') {
    const a = await $.post('https://' + me + '/thing', JSON.stringify({n: 4}));
    const b = await (await fetch('https://' + me.toLowerCase() + '/thing', {method: 'POST', body: '{"n":7}'})).json();
    post('jq', {a: a.n, b: b.n, size: [innerWidth, innerHeight], dpr: devicePixelRatio});
  } else if (data?.cmd === 'isolate') {
    const r = {};
    try { void parent.document.body; r.parentDom = 'READ'; } catch (e) { r.parentDom = e.name; }
    let sib = null;
    for (let i = 0; i < parent.frames.length; i++) if (parent.frames[i] !== window) sib = parent.frames[i];
    r.sibling = !!sib;
    try { void sib.document.body; r.siblingDom = 'READ'; } catch (e) { r.siblingDom = e.name; }
    try { sib.GetParentResourceName(); r.siblingCall = 'CALLED'; } catch (e) { r.siblingCall = e.name; }
    try { sib.postMessage({action: 'evil', from: me}, '*'); r.posted = true; } catch (e) { r.posted = e.name; }
    try { parent.postMessage({sixm: 'hello'}, '*'); } catch { /* the stage ignores it or re-ports us */ }
    try { window.ipc.postMessage(JSON.stringify({op: 'call', name: data.victim, gen: data.victimGen, id: 77, route: 'stolen', data: {}})); r.ipc = 'sent'; } catch (e) { r.ipc = e.name; }
    try { window.chrome.webview.postMessage(JSON.stringify({op: 'call', name: data.victim, gen: data.victimGen, id: 78, route: 'stolen2', data: {}})); } catch { /* none here */ }
    try { const t = await (await fetch(data.victimOrigin + '/ui/index.html')).text(); r.crossFetch = 'LOADED ' + t.length; } catch (e) { r.crossFetch = e.name; }
    try { const t = await (await fetch('https://example.com/')).text(); r.net = 'LOADED ' + t.length; } catch (e) { r.net = e.name; }
    try { sib.location = 'about:blank'; r.navSibling = 'NAVIGATED'; } catch (e) { r.navSibling = e.name; }
    try { top.location = 'https://example.com/'; r.navTop = 'NAVIGATED'; } catch (e) { r.navTop = e.name; }
    r.origin = location.origin;
    post('isolation', r);
  } else if (data?.cmd === 'report') {
    post('report', {me, count, seen});
  } else {
    seen.push(data);
  }
});
"#;

#[test]
#[ignore = "requires the Windows Edge WebView2 runtime and a desktop session"]
fn shared_stage_hosts_isolated_resource_pages() {
    let mut d = Driver::start();
    let helper = d.child.id();
    let stage = d.wait("stage", |e| e["op"] == "stage");
    assert_eq!(stage["ok"], true, "stage: {stage}");
    let files = [("ui/index.html", PAGE), ("ui/main.js", SCRIPT)];
    // epochs: alpha 1, beta 2
    d.mount("alpha", 10, &files);
    d.mount("beta", 20, &files);
    d.wait("alpha ready", |e| {
        e["op"] == "ready" && e["name"] == "alpha" && e["gen"] == 10
    });
    d.wait("beta ready", |e| {
        e["op"] == "ready" && e["name"] == "beta" && e["gen"] == 20
    });
    let beta_origin = format!("https://sixmnui.r{helper}-2.localhost");

    // Messages reach only their own page; callbacks come back to the page that asked.
    d.send(json!({"op":"msg","name":"alpha","data":{"cmd":"echo","n":21}}));
    let got = d.call("alpha got", "alpha", "got");
    assert_eq!(got["reply"], json!({"double": 42, "to": "alpha"}));
    d.send(json!({"op":"msg","name":"beta","data":{"cmd":"echo","n":5}}));
    let got = d.call("beta got", "beta", "got");
    assert_eq!(got["reply"], json!({"double": 10, "to": "beta"}));
    for c in &d.calls {
        assert_eq!(c["name"] == "alpha", c["gen"] == 10, "{c}");
    }

    // jQuery from FiveM's address, and the https://<resource>/ callback URL.
    d.send(json!({"op":"msg","name":"alpha","data":{"cmd":"jq"}}));
    let jq = d.call("jquery", "alpha", "jq");
    assert_eq!(
        (jq["a"].as_i64(), jq["b"].as_i64()),
        (Some(5), Some(8)),
        "{jq}"
    );

    // Origin isolation: alpha can't touch the stage or beta, nor speak for beta.
    d.send(json!({"op":"msg","name":"alpha","data":{"cmd":"isolate","victim":"beta","victimGen":20,"victimOrigin":beta_origin}}));
    let iso = d.call("isolation", "alpha", "isolation");
    assert_eq!(iso["parentDom"], "SecurityError", "{iso}");
    assert_eq!(iso["sibling"], true, "{iso}");
    assert_eq!(iso["siblingDom"], "SecurityError", "{iso}");
    assert_eq!(iso["siblingCall"], "SecurityError", "{iso}");
    assert_eq!(iso["crossFetch"], "TypeError", "{iso}");
    assert_eq!(iso["net"], "TypeError", "{iso}");
    assert_ne!(iso["navSibling"], "NAVIGATED", "{iso}");
    assert_eq!(
        iso["origin"],
        format!("https://sixmnui.r{helper}-1.localhost")
    );
    d.send(json!({"op":"msg","name":"beta","data":{"cmd":"report"}}));
    let beta = d.call("beta report", "beta", "report");
    assert_eq!(
        beta["seen"],
        json!([]),
        "a sibling's message reached beta: {beta}"
    );
    assert_eq!(beta["count"], 2, "beta saw only its own messages: {beta}");
    // Alpha still works after poking around (the stage re-ported it on its fake hello).
    d.send(json!({"op":"msg","name":"alpha","data":{"cmd":"echo","n":1}}));
    assert_eq!(d.call("alpha again", "alpha", "got")["count"], 4);
    assert!(
        !d.calls
            .iter()
            .any(|c| c["route"].as_str().is_some_and(|r| r.starts_with("stolen"))),
        "{:?}",
        d.calls
    );

    // Layering: nothing takes the mouse until focused; the focused page does.
    let center = json!([[0.5, 0.5], [0.05, 0.05]]);
    let s = d.state(center.clone());
    assert_eq!(s["hits"], json!(["", ""]), "{s}");
    for n in ["alpha", "beta"] {
        assert_eq!(frame(&s, n)["pointer"], "none");
        assert_eq!(frame(&s, n)["inert"], true);
        assert_eq!(frame(&s, n)["ready"], true);
    }
    d.send(json!({"op":"focus","name":"alpha","key":true,"cursor":true}));
    let s = d.state(center.clone());
    assert_eq!(s["hits"], json!(["alpha", "alpha"]), "{s}");
    assert_eq!(
        (
            frame(&s, "alpha")["pointer"].clone(),
            frame(&s, "alpha")["inert"].clone()
        ),
        (json!("auto"), json!(false))
    );
    assert_eq!(frame(&s, "beta")["pointer"], "none");
    assert!(
        frame(&s, "alpha")["z"].as_f64() > frame(&s, "beta")["z"].as_f64(),
        "{s}"
    );

    // A pinned rect page stays on top, yet the mouse goes through it to the focused page.
    d.send(json!({"op":"rect","name":"beta","value":[0.4, 0.4, 0.2, 0.2],"pinned":true}));
    let s = d.state(center.clone());
    assert_eq!(frame(&s, "beta")["rect"], json!([0.4, 0.4, 0.2, 0.2]));
    assert!(
        frame(&s, "beta")["z"].as_f64() > frame(&s, "alpha")["z"].as_f64(),
        "{s}"
    );
    assert_eq!(s["hits"], json!(["alpha", "alpha"]), "{s}");
    // The rect is the page's viewport.
    d.send(json!({"op":"msg","name":"beta","data":{"cmd":"jq"}}));
    let size = d.call("beta size", "beta", "jq")["size"].clone();
    let (w, h) = (size[0].as_f64().unwrap(), size[1].as_f64().unwrap());
    let all = jq["size"].clone(); // alpha's full-window viewport, from above
    assert!(
        (w / all[0].as_f64().unwrap() - 0.2).abs() < 0.02
            && (h / all[1].as_f64().unwrap() - 0.2).abs() < 0.02,
        "{size} of {all}"
    );

    // Focus moves to beta: the rect takes the mouse there, alpha nowhere.
    d.send(json!({"op":"focus","name":"beta","key":true,"cursor":true}));
    let s = d.state(center.clone());
    assert_eq!(s["hits"], json!(["beta", ""]), "{s}");
    assert_eq!(frame(&s, "alpha")["pointer"], "none");
    // Hidden pages are not hit; releasing focus leaves every page click-through.
    d.send(json!({"op":"visibility","name":"beta","value":false}));
    let s = d.state(center.clone());
    assert_eq!(frame(&s, "beta")["visible"], false);
    assert_eq!(s["hits"], json!(["", ""]), "{s}");
    d.send(json!({"op":"focus","name":"beta","key":false,"cursor":false}));
    d.send(json!({"op":"visibility","name":"beta","value":true}));
    d.send(json!({"op":"rect","name":"beta","value":null,"pinned":false}));
    let s = d.state(center.clone());
    assert_eq!(s["hits"], json!(["", ""]), "{s}");
    assert_eq!(frame(&s, "beta")["rect"], Value::Null);

    // Unload and load again: a fresh page (fresh origin, nothing kept), ready again.
    d.send(json!({"op":"remove","name":"alpha"}));
    let s = d.state(json!([]));
    assert_eq!(s["frames"].as_array().unwrap().len(), 1, "{s}");
    d.mount("alpha", 11, &files); // epoch 3
    // Sent before the page is ready: held, then delivered after the page's load.
    d.send(json!({"op":"msg","name":"alpha","data":{"cmd":"early"}}));
    d.wait("alpha ready again", |e| {
        e["op"] == "ready" && e["name"] == "alpha" && e["gen"] == 11
    });
    let early = d.wait("early", |e| {
        e["op"] == "call" && e["name"] == "alpha" && e["gen"] == 11 && e["route"] == "early"
    })["data"]
        .clone();
    assert_eq!(early, json!({"me": "alpha", "afterLoad": true, "count": 1}));
    // A reply for the old page is dropped; the new page answers for itself.
    d.send(json!({"op":"reply","name":"alpha","gen":10,"id":1,"data":{"stale":true}}));
    d.send(json!({"op":"msg","name":"alpha","data":{"cmd":"report"}}));
    let report = d.wait("alpha report", |e| {
        e["op"] == "call" && e["gen"] == 11 && e["route"] == "report"
    })["data"]
        .clone();
    assert_eq!(report["count"], 2, "{report}");

    // The reserved console keeps a view of its own, outside the stage.
    d.send(json!({"op":"mount","name":"sixm-system-console","gen":99,"entry":"index.html","hidden":true,
        "files":{"index.html":STANDARD.encode("<!doctype html><p>console</p>")}}));
    d.wait("console ready", |e| {
        e["op"] == "ready" && e["name"] == "sixm-system-console"
    });
    let s = d.state(json!([]));
    assert!(
        s["frames"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["name"] != "sixm-system-console"),
        "{s}"
    );

    // No limit of eight (or 24): 40 pages at once.
    for i in 0..40u64 {
        d.mount(&format!("many{i}"), 100 + i, &files);
    }
    for i in 0..40u64 {
        let n = format!("many{i}");
        d.wait("many ready", move |e| {
            e["op"] == "ready" && e["name"] == n.as_str()
        });
    }
    let s = d.state(json!([]));
    assert_eq!(s["frames"].as_array().unwrap().len(), 42, "{s}");
    assert!(
        !d.others.iter().any(|e| e["op"] == "error"),
        "{:?}",
        d.others
    );
}

/// Real resource pages, unchanged, in the shared view (driven from
/// tools/test_nui_live_pages.cjs, which lists the pages and watches the
/// browser for script errors over its debugging port).
#[test]
#[ignore = "driven by tools/test_nui_live_pages.cjs"]
fn live_pages_load_in_the_stage() {
    let Some(manifest) = std::env::var_os("SIXM_LIVE_MANIFEST") else {
        return;
    };
    let pages: Vec<Value> = serde_json::from_slice(&std::fs::read(manifest).unwrap()).unwrap();
    let hold = std::env::var("SIXM_HOLD_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(5);
    let mut d = Driver::start();
    let stage = d.wait("stage", |e| e["op"] == "stage");
    eprintln!("STAGE {stage}");
    // The driver attaches to the browser before any page loads.
    if let Some(go) = std::env::var_os("SIXM_GO_FILE") {
        eprintln!("WAITING");
        let end = Instant::now() + Duration::from_secs(60);
        while !std::path::Path::new(&go).exists() && Instant::now() < end {
            d.fixture.pump();
            thread::sleep(Duration::from_millis(20));
        }
    }
    for (i, p) in pages.iter().enumerate() {
        let files: serde_json::Map<String, Value> = p["files"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, path)| {
                (
                    k.clone(),
                    Value::from(STANDARD.encode(std::fs::read(path.as_str().unwrap()).unwrap())),
                )
            })
            .collect();
        d.send(json!({"op":"mount","name":p["name"],"gen":i as u64 + 1,"entry":p["entry"],"files":files}));
    }
    for p in &pages {
        let name = p["name"].as_str().unwrap().to_owned();
        let what = format!("{name} ready");
        d.wait(&what, move |e| {
            e["op"] == "ready" && e["name"] == name.as_str()
        });
    }
    let state = d.state(json!([]));
    eprintln!("STATE {state}");
    eprintln!("READY");
    let end = Instant::now() + Duration::from_secs(hold);
    while Instant::now() < end {
        d.fixture.pump();
        while let Ok(e) = d.rx.try_recv() {
            eprintln!("EVENT {e}");
            if e["op"] == "call" {
                d.send(json!({"op":"reply","name":e["name"],"gen":e["gen"],"id":e["id"],"data":{"ok":true}}));
            } else if e["op"] == "error" {
                d.others.push(e);
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        !d.others.iter().any(|e| e["op"] == "error"),
        "{:?}",
        d.others
    );
}

const DARK_PAGE: &str = r#"<!doctype html><meta charset="utf-8"><meta name="color-scheme" content="dark">
<link rel="stylesheet" href="dark.css"><script defer src="dark.js"></script><body><div id="panel">panel</div></body>"#;
const DARK_CSS: &str =
    ":root{color-scheme:dark}html{background:#123}#panel{background:rgb(1, 2, 3)}";
const DARK_SCRIPT: &str = r#"
const look = () => {
  const root = getComputedStyle(document.documentElement);
  return {scheme: root.colorScheme, background: root.backgroundColor,
    metas: [...document.querySelectorAll('meta[name="color-scheme"]')].map((m) => m.content),
    panel: getComputedStyle(document.getElementById('panel')).backgroundColor};
};
const post = (route, data) => fetch('/' + route, {method: 'POST', body: JSON.stringify(data)});
window.addEventListener('load', () => {
  post('dark-load', look());
  // A page that asks for the dark scheme again later, by script and by a new meta tag.
  document.documentElement.style.colorScheme = 'dark';
  const m = document.createElement('meta'); m.name = 'color-scheme'; m.content = 'dark';
  document.head.append(m);
  setTimeout(() => post('dark-later', look()), 200);
});
"#;

/// A page loaded again under its name gets what is sent to it right after
/// the mount; the page it replaces gets none of it.
#[test]
#[ignore = "requires the Windows Edge WebView2 runtime and a desktop session"]
fn a_message_right_after_a_mount_reaches_the_new_page() {
    let mut d = Driver::start();
    let stage = d.wait("stage", |e| e["op"] == "stage");
    assert_eq!(stage["ok"], true, "stage: {stage}");
    let files = [("ui/index.html", PAGE), ("ui/main.js", SCRIPT)];
    d.mount("alpha", 1, &files);
    d.wait("alpha ready", |e| {
        e["op"] == "ready" && e["name"] == "alpha" && e["gen"] == 1
    });
    d.mount("alpha", 2, &files);
    d.send(json!({"op":"msg","name":"alpha","data":{"cmd":"early"}}));
    let early = d.call("early", "alpha", "early");
    assert_eq!(early, json!({"me": "alpha", "afterLoad": true, "count": 1}));
    assert!(
        d.calls
            .iter()
            .all(|e| e["route"] != "early" || e["gen"] == 2),
        "{:?}",
        d.calls
    );
    assert!(
        !d.others.iter().any(|e| e["op"] == "error"),
        "{:?}",
        d.others
    );
}

/// A page with `:root{color-scheme:dark}` must not differ in colour scheme from
/// the stage: Chromium would give its iframe an opaque backdrop over the game.
#[test]
#[ignore = "requires the Windows Edge WebView2 runtime and a desktop session"]
fn dark_color_scheme_page_leaves_the_stage_transparent() {
    let mut d = Driver::start();
    let stage = d.wait("stage", |e| e["op"] == "stage");
    assert_eq!(stage["ok"], true, "stage: {stage}");
    d.mount(
        "dark",
        7,
        &[
            ("ui/index.html", DARK_PAGE),
            ("ui/dark.css", DARK_CSS),
            ("ui/dark.js", DARK_SCRIPT),
        ],
    );
    for route in ["dark-load", "dark-later"] {
        let seen = d.call(route, "dark", route);
        assert_eq!(seen["scheme"], "normal", "{route}: {seen}");
        assert_eq!(seen["background"], "rgba(0, 0, 0, 0)", "{route}: {seen}");
        assert!(
            seen["metas"]
                .as_array()
                .unwrap()
                .iter()
                .all(|m| m == "normal"),
            "{route}: {seen}"
        );
        // The page's own panels keep their backgrounds.
        assert_eq!(seen["panel"], "rgb(1, 2, 3)", "{route}: {seen}");
    }
}

/// The stock menus are frames of the stage like every other page, and still
/// follow the game's size with a zoom of their own (as their own view did).
#[test]
#[ignore = "requires the Windows Edge WebView2 runtime and a desktop session"]
fn stock_menus_in_the_stage_follow_the_game_size() {
    let (width, height) = (3840, 2160);
    let mut d = Driver::start_in(Fixture::sized(WS_POPUP, width, height));
    let stage = d.wait("stage", |e| e["op"] == "stage");
    assert_eq!(stage["ok"], true, "stage: {stage}");
    let files = [("ui/index.html", PAGE), ("ui/main.js", SCRIPT)];
    d.mount("chat", 1, &files);
    d.mount("alpha", 2, &files);
    d.wait("chat ready", |e| e["op"] == "ready" && e["name"] == "chat");
    d.wait("alpha ready", |e| {
        e["op"] == "ready" && e["name"] == "alpha"
    });
    let s = d.state(json!([[0.5, 0.5]]));
    let zoom = frame(&s, "chat")["zoom"].as_f64().unwrap();
    assert_eq!(frame(&s, "alpha")["zoom"], 1.0, "{s}");
    let mut seen = vec![];
    for n in ["chat", "alpha"] {
        d.send(json!({"op":"msg","name":n,"data":{"cmd":"jq"}}));
        seen.push(d.call("size", n, "jq"));
    }
    let (chat, alpha) = (&seen[0], &seen[1]);
    // The game's client against the 1080p reference, over the browser's own scale
    // (the unzoomed page's devicePixelRatio); see scale::menu_zoom.
    let raster = alpha["dpr"].as_f64().unwrap();
    let expected =
        ((f64::from(width) / 1920.0).min(f64::from(height) / 1080.0) / raster).clamp(1.0, 5.0);
    assert!(expected > 1.0, "no zoom to test at raster scale {raster}");
    assert!(
        (zoom - expected).abs() < 1e-6,
        "zoom {zoom}, expected {expected}: {s}"
    );
    // The menu's page is zoomed; its iframe still covers the whole window.
    assert!(
        (chat["dpr"].as_f64().unwrap() / raster - zoom).abs() < 0.01,
        "{chat} {alpha}"
    );
    for i in 0..2 {
        let (c, a) = (
            chat["size"][i].as_f64().unwrap(),
            alpha["size"][i].as_f64().unwrap(),
        );
        assert!((c * zoom - a).abs() <= 2.0, "{chat} {alpha}");
    }
    assert!(
        !d.others.iter().any(|e| e["op"] == "error"),
        "{:?}",
        d.others
    );
}
