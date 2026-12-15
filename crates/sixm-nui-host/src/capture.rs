//! Captured pages: where a child pane cannot be seen over the game (Wine,
//! whose Vulkan output covers child windows and which has no
//! DirectComposition for transparent panes), each page renders in a window
//! off screen. Its pixels are read through the DevTools protocol and sent to
//! the mod, which draws them into the game's frames.

use serde_json::{Value, json};
use std::{
    cell::RefCell,
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
    sync::{OnceLock, mpsc::SyncSender},
    time::{Duration, Instant},
};
use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
use windows::core::w;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use wry::{WebView, WebViewExtWindows};

/// Where captured panes are placed: outside every monitor.
pub const OFF_SCREEN: (i32, i32) = (-20000, -20000);
/// The shortest time between two captures of one page.
const INTERVAL: Duration = Duration::from_millis(33);
/// The longest: a page that stays the same is captured ever more rarely.
const IDLE_INTERVAL: Duration = Duration::from_millis(500);

/// Whether pages are captured: `SIXM_NUI_CAPTURE=1` or `0` decides,
/// otherwise they are under Wine.
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| match std::env::var("SIXM_NUI_CAPTURE").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        _ => under_wine(),
    })
}

fn under_wine() -> bool {
    unsafe {
        let ntdll = GetModuleHandleW(windows_sys::w!("ntdll.dll"));
        !ntdll.is_null() && GetProcAddress(ntdll, c"wine_get_version".as_ptr().cast()).is_some()
    }
}

#[derive(Default)]
struct State {
    busy: bool,
    last: Option<Instant>,
    interval: Duration,
    /// The hash of the last image sent; nothing is sent while it stays the same.
    sent: Option<u64>,
    /// The mod was told the page is hidden.
    hidden_sent: bool,
}

/// One page's capture.
#[derive(Default)]
pub struct Capture(Rc<RefCell<State>>);

impl Capture {
    /// Makes the page's background transparent in its captures.
    pub fn prepare(view: &WebView) {
        unsafe {
            let Ok(core) = view.controller().CoreWebView2() else {
                return;
            };
            let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
            let _ = core.CallDevToolsProtocolMethod(
                w!("Emulation.setDefaultBackgroundColorOverride"),
                w!(r#"{"color":{"r":0,"g":0,"b":0,"a":0}}"#),
                &done,
            );
        }
    }

    /// Called every pass of the host's loop: captures a shown view when it
    /// is due, with where it lies in the game's frame (`at`), and tells the
    /// mod once when it is hidden.
    pub fn tick(
        &self,
        view: &WebView,
        shown: bool,
        ev: &SyncSender<Value>,
        name: &str,
        generation: u64,
        at: (i32, i32),
    ) {
        let mut st = self.0.borrow_mut();
        if !shown {
            if !st.hidden_sent {
                let message = json!({"op":"frame","name":name,"gen":generation,"hidden":true});
                if ev.try_send(message).is_ok() {
                    st.hidden_sent = true;
                    st.sent = None;
                }
            }
            return;
        }
        if st.busy
            || st
                .last
                .is_some_and(|t| t.elapsed() < st.interval.max(INTERVAL))
        {
            return;
        }
        let Ok(core) = (unsafe { view.controller().CoreWebView2() }) else {
            return;
        };
        st.busy = true;
        st.last = Some(Instant::now());
        drop(st);
        let state = self.0.clone();
        let events = ev.clone();
        let owner = name.to_owned();
        let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
            move |result, json: String| {
                let mut st = state.borrow_mut();
                st.busy = false;
                if result.is_err() {
                    return Ok(());
                }
                let Ok(reply) = serde_json::from_str::<Value>(&json) else {
                    return Ok(());
                };
                let Some(png) = reply["data"].as_str() else {
                    return Ok(());
                };
                let mut h = DefaultHasher::new();
                png.hash(&mut h);
                let hash = h.finish();
                if st.sent == Some(hash) && !st.hidden_sent {
                    st.interval = (st.interval.max(INTERVAL) * 2).min(IDLE_INTERVAL);
                    return Ok(());
                }
                st.interval = INTERVAL;
                let message =
                    json!({"op":"frame","name":owner,"gen":generation,"at":[at.0, at.1],"png":png});
                if events.try_send(message).is_ok() {
                    st.sent = Some(hash);
                    st.hidden_sent = false;
                }
                Ok(())
            },
        ));
        unsafe {
            if core
                .CallDevToolsProtocolMethod(
                    w!("Page.captureScreenshot"),
                    w!(r#"{"format":"png","optimizeForSpeed":true}"#),
                    &done,
                )
                .is_err()
            {
                self.0.borrow_mut().busy = false;
            }
        }
    }
}
