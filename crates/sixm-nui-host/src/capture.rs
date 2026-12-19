//! Captured pages: where a child pane cannot be seen over the game (Wine,
//! whose Vulkan output covers child windows and which has no
//! DirectComposition for transparent panes), each page renders in a window
//! off screen. Its pixels are read through the DevTools protocol and sent to
//! the mod, which draws them into the game's frames.

use crate::input::{
    self, Doc, InputEvent, Outcome, PageInput, Release, Reply, Step, StepKind, Trouble, View,
};
use crate::pace::Pace;
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
        mpsc::SyncSender,
    },
    time::Instant,
};
use webview2_com::{
    CallDevToolsProtocolMethodCompletedHandler,
    Microsoft::Web::WebView2::Win32::{ICoreWebView2, ICoreWebView2Controller3},
};
use windows::core::{HSTRING, Interface, w};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use wry::{WebView, WebViewExtWindows};

/// Where captured panes are placed: outside every monitor.
pub const OFF_SCREEN: (i32, i32) = (-20000, -20000);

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
    pace: Pace,
    /// The hash of the last image sent; nothing is sent while it stays the same.
    sent: Option<u64>,
    /// The mod was told the page is hidden.
    hidden_sent: bool,
    /// Input and steps: the calls not sent yet, and what the pages hold down.
    input: PageInput,
    /// What waits for the answer of a step.
    answers: HashMap<u64, Box<dyn FnOnce(Value)>>,
}

/// One page's capture.
#[derive(Default)]
pub struct Capture(Rc<RefCell<State>>);

impl Capture {
    /// Makes the page's background transparent in its captures, and lets it
    /// act focused (caret, `document.hasFocus()`) though its window never is.
    pub fn prepare(view: &WebView) {
        unsafe {
            let Ok(core) = view.controller().CoreWebView2() else {
                return;
            };
            for (method, params) in [
                (
                    w!("Emulation.setDefaultBackgroundColorOverride"),
                    w!(r#"{"color":{"r":0,"g":0,"b":0,"a":0}}"#),
                ),
                (
                    w!("Emulation.setFocusEmulationEnabled"),
                    w!(r#"{"enabled":true}"#),
                ),
            ] {
                let done =
                    CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
                let _ = core.CallDevToolsProtocolMethod(method, params, &done);
            }
        }
    }

    /// Hands the player's input to the page; `at` is where the view lies in
    /// the game's frame.
    pub fn input(&self, view: &WebView, events: &[InputEvent], at: (i32, i32)) {
        let place = View {
            at,
            scale: scale(view),
        };
        let now = now_ms();
        let mut st = self.0.borrow_mut();
        st.pace.input(Instant::now());
        st.input.input(events, place, now);
        drop(st);
        self.send(view);
    }

    /// Lets go of the keys or buttons the page holds down, as `what` says,
    /// and drops their calls not sent yet.
    pub fn let_go(&self, view: &WebView, what: Release) {
        self.0.borrow_mut().input.let_go(what);
        self.send(view);
    }

    /// The capture of a view that holds one document: its input goes there.
    pub fn of(doc: Doc) -> Self {
        Self(Rc::new(RefCell::new(State {
            input: PageInput::of(doc),
            ..State::default()
        })))
    }

    /// Runs a script in the view in the same sequence as its input.
    pub fn step(&self, view: &WebView, step: Step) {
        self.0.borrow_mut().input.step(step);
        self.send(view);
    }

    /// Runs a script in the view in the same sequence as its input, and
    /// hands its value to `answer`.
    pub fn ask(&self, view: &WebView, js: String, answer: impl FnOnce(Value) + 'static) {
        let mut st = self.0.borrow_mut();
        let id = st.input.step(Step {
            js,
            kind: StepKind::State,
        });
        st.answers.insert(id, Box::new(answer));
        drop(st);
        self.send(view);
    }

    /// Whether a step is queued or on its way.
    pub fn steps_pending(&self) -> bool {
        self.0.borrow().input.steps_pending()
    }

    /// What `doc` was owed ends with it: it is gone.
    pub fn expire(&self, doc: &Doc) {
        self.0.borrow_mut().input.expire(doc);
    }

    /// Why the view's sequence cannot go on, if it cannot.
    pub fn trouble(&self) -> Option<Trouble> {
        self.0.borrow().input.trouble()
    }

    fn send(&self, view: &WebView) {
        if let Ok(core) = unsafe { view.controller().CoreWebView2() } {
            send_next(self.0.clone(), core);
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
        self.0.borrow_mut().input.tick(now_ms());
        self.send(view);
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
        if st.busy || !st.pace.due(Instant::now()) {
            return;
        }
        if FRAMES_QUEUED.load(Ordering::Acquire) >= FRAMES_AHEAD {
            return;
        }
        let Ok(core) = (unsafe { view.controller().CoreWebView2() }) else {
            return;
        };
        st.busy = true;
        st.pace.started(Instant::now());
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
                let changed = st.sent != Some(hash) || st.hidden_sent;
                st.pace.captured(changed, Instant::now());
                if !changed {
                    return Ok(());
                }
                let message =
                    json!({"op":"frame","name":owner,"gen":generation,"at":[at.0, at.1],"png":png});
                FRAMES_QUEUED.fetch_add(1, Ordering::AcqRel);
                if events.try_send(message).is_ok() {
                    st.sent = Some(hash);
                    st.hidden_sent = false;
                } else {
                    FRAMES_QUEUED.fetch_sub(1, Ordering::AcqRel);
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

/// Captured images queued for the mod and not yet written out. At most
/// [`FRAMES_AHEAD`]: the images share the helper's one event queue with the
/// pages' calls, and a queue full of images drops a page's "close".
pub static FRAMES_QUEUED: AtomicUsize = AtomicUsize::new(0);
const FRAMES_AHEAD: usize = 2;

/// Whether `v` is a captured image counted in [`FRAMES_QUEUED`].
pub fn counted(v: &Value) -> bool {
    v["op"] == "frame" && v.get("png").is_some()
}

static START: OnceLock<Instant> = OnceLock::new();

/// Milliseconds on the helper's own clock, for clicks and waiting key presses.
fn now_ms() -> u64 {
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// The view's CSS pixel size in device pixels.
fn scale(view: &WebView) -> f64 {
    let controller = view.controller();
    let mut raster = 1.0;
    let raster = controller
        .cast::<ICoreWebView2Controller3>()
        .and_then(|c| unsafe { c.RasterizationScale(&mut raster) })
        .map(|_| raster);
    let mut zoom = 1.0;
    let zoom = unsafe { controller.ZoomFactor(&mut zoom) }.map(|_| zoom);
    css_scale(raster.ok(), zoom.ok())
}

/// The DevTools protocol places input in CSS pixels, and a view's own zoom
/// (`MenuScale`, at 1440p and up) makes those larger than device pixels, as
/// the display scale does. Leaving the zoom out put every click that much
/// further from the page's corner than the pointer.
fn css_scale(raster: Option<f64>, zoom: Option<f64>) -> f64 {
    let usable = |v: Option<f64>| v.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(1.0);
    usable(raster) * usable(zoom)
}

/// Sends the next call of the view's sequence once the one before it is
/// done, so the view sees them in order. How each ended is read from what
/// came back (see [`input::classify`]).
fn send_next(state: Rc<RefCell<State>>, core: ICoreWebView2) {
    loop {
        let (call, seq) = {
            let mut st = state.borrow_mut();
            let Some(call) = st.input.next() else {
                return;
            };
            (call, st.input.seq())
        };
        let (method, params) = call;
        let step = method == "Runtime.evaluate";
        let next = state.clone();
        let again = core.clone();
        let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
            move |result, json: String| {
                let outcome = input::classify(
                    step,
                    Reply::Done {
                        ok: result.is_ok(),
                        json: &json,
                    },
                );
                finish(&next, seq, outcome, &json);
                send_next(next.clone(), again.clone());
                Ok(())
            },
        ));
        let sent = unsafe {
            core.CallDevToolsProtocolMethod(
                &HSTRING::from(method),
                &HSTRING::from(params.to_string()),
                &done,
            )
        };
        if sent.is_ok() {
            return;
        }
        finish(&state, seq, input::classify(step, Reply::NotSent), "");
    }
}

/// Books how call `seq` ended, and answers a step that waited for its value.
fn finish(state: &Rc<RefCell<State>>, seq: u64, outcome: Outcome, json: &str) {
    let answer = {
        let mut st = state.borrow_mut();
        let id = st.input.done_seq(seq, outcome);
        id.and_then(|id| st.answers.remove(&id))
    };
    if let Some(answer) = answer {
        let v: Value = serde_json::from_str(json).unwrap_or(Value::Null);
        answer(v["result"]["value"].clone());
    }
}

#[cfg(test)]
mod tests {
    use super::css_scale;

    #[test]
    fn input_follows_the_views_zoom_as_well_as_the_display_scale() {
        // 1440p, 100% display scale: the menus are zoomed by 1440/1080.
        let zoom = 1440.0 / 1080.0;
        assert_eq!(css_scale(Some(1.0), Some(zoom)), zoom);
        // The bottom-right corner of the game lands on the page's, not past it.
        assert_eq!(2560.0 / css_scale(Some(1.0), Some(zoom)), 1920.0);
        // 4K at 150% display scale, zoomed to fill it.
        assert_eq!(css_scale(Some(1.5), Some(4.0 / 3.0)), 2.0);
        // 1080p, or a page without a zoom of its own: as before.
        assert_eq!(css_scale(Some(1.0), Some(1.0)), 1.0);
        assert_eq!(css_scale(Some(1.25), None), 1.25);
    }

    #[test]
    fn unreadable_or_odd_scales_count_as_one() {
        for bad in [None, Some(0.0), Some(-1.0), Some(f64::NAN), Some(f64::INFINITY)] {
            assert_eq!(css_scale(bad, bad), 1.0);
            assert_eq!(css_scale(bad, Some(2.0)), 2.0);
            assert_eq!(css_scale(Some(2.0), bad), 2.0);
        }
    }
}
