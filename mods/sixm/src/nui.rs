//! Coordinates browser pages, their generations and focus on the SixM side.
//!
//! Resource pages are registered when their resource starts and loaded into
//! the helper's shared view only when first wanted (a message, focus, being
//! shown or placed). A loaded page that is not persistent and has been left
//! alone for the idle time (`nui-idle-seconds.txt`, default 60 s) is unloaded
//! again; the next use loads a fresh copy. A page is persistent when its
//! resource says so (`SetNuiPersistent(true)`, or a
//! `<meta name="sixm-nui-persistent">` tag in the page) or once it is used as
//! an overlay: given a message, shown or placed while it has no focus and
//! without taking focus around that time (a HUD, a phone that is told things
//! while closed). The reserved system panes (F8 console, server browser) are
//! loaded at once and keep their own views, as before.

use serde_json::Value;
use std::collections::BTreeMap;

/// What the resource runtime passes on to a resource's scripts or the log.
#[derive(Debug, Clone, PartialEq)]
pub enum Note {
    /// The page finished loading; `reloaded` when an earlier copy was unloaded.
    Ready {
        resource: String,
        reloaded: bool,
    },
    /// The page was unloaded (idle, or its renderer failed); the next use loads it again.
    Unloaded {
        resource: String,
    },
    Log(String),
}

/// When a resource page may be unloaded. Pure bookkeeping, tested below.
pub(crate) mod life {
    use std::time::{Duration, Instant};

    /// Use around a focus change belongs to that focus session (an open or a
    /// close), not to an overlay.
    pub const GRACE: Duration = Duration::from_secs(3);
    /// Failed loads in a row before a page is given up until its resource restarts.
    pub const MAX_FAILURES: u32 = 5;

    #[derive(Debug, Clone)]
    pub struct Life {
        /// SetNuiPersistent / the page's meta tag.
        pub explicit: Option<bool>,
        /// Seen working as an overlay: never unloaded while its resource runs.
        pub overlay: bool,
        overlay_at: Option<Instant>,
        focus_edge: Option<Instant>,
        pub focused: bool,
        pub last_used: Instant,
        pub failures: u32,
        retry_at: Option<Instant>,
    }

    impl Life {
        pub fn new(now: Instant, explicit: Option<bool>) -> Self {
            Self {
                explicit,
                overlay: false,
                overlay_at: None,
                focus_edge: None,
                focused: false,
                last_used: now,
                failures: 0,
                retry_at: None,
            }
        }
        pub fn persistent(&self) -> bool {
            self.explicit.unwrap_or(self.overlay)
        }
        /// The resource used the page: `shows` for a message, being shown or placed.
        pub fn used(&mut self, now: Instant, shows: bool) {
            self.last_used = now;
            let near_focus = self
                .focus_edge
                .is_some_and(|edge| now.saturating_duration_since(edge) < GRACE);
            if shows && !self.focused && !near_focus && self.overlay_at.is_none() {
                self.overlay_at = Some(now);
            }
        }
        pub fn focus(&mut self, now: Instant, on: bool) {
            if on != self.focused {
                self.focus_edge = Some(now);
            }
            self.focused = on;
            self.last_used = now;
            if on {
                // Told something just before being opened: that's the open.
                self.overlay_at = None;
            }
        }
        pub fn tick(&mut self, now: Instant) {
            if let Some(at) = self.overlay_at
                && now.saturating_duration_since(at) >= GRACE
            {
                self.overlay_at = None;
                self.overlay = true;
            }
        }
        /// Loaded, not persistent, not focused, and idle for `idle` (None: never unload).
        pub fn idle_due(&self, now: Instant, idle: Option<Duration>) -> bool {
            idle.is_some_and(|idle| {
                !self.persistent()
                    && !self.focused
                    && self.overlay_at.is_none()
                    && now.saturating_duration_since(self.last_used) >= idle
            })
        }
        pub fn failed(&mut self, now: Instant) {
            self.failures = self.failures.saturating_add(1);
            let wait = Duration::from_secs((2u64 << self.failures.min(5)).min(60));
            self.retry_at = Some(now + wait);
        }
        pub fn loaded(&mut self) {
            self.failures = 0;
            self.retry_at = None;
        }
        pub fn broken(&self) -> bool {
            self.failures >= MAX_FAILURES
        }
        pub fn may_load(&self, now: Instant) -> bool {
            !self.broken() && self.retry_at.is_none_or(|at| now >= at)
        }
    }
}

/// A page asks to stay loaded with `<meta name="sixm-nui-persistent">`
/// (`content="false"` says the opposite).
pub(crate) fn meta_persistent(html: &[u8]) -> Option<bool> {
    let text = String::from_utf8_lossy(&html[..html.len().min(64 * 1024)]).to_ascii_lowercase();
    let mut rest = text.as_str();
    while let Some(at) = rest.find("<meta") {
        let tag = &rest[at..];
        let tag = &tag[..tag.find('>').unwrap_or(tag.len())];
        if tag.contains("sixm-nui-persistent") {
            let off = ["false", "no", "0"].iter().any(|v| {
                [
                    format!("content=\"{v}\""),
                    format!("content='{v}'"),
                    format!("content={v}"),
                ]
                .iter()
                .any(|c| tag.contains(c.as_str()))
            });
            return Some(!off);
        }
        rest = &rest[at + 5..];
    }
    None
}

/// The idle time from `nui-idle-seconds.txt` (0 = never unload); default 60 s.
pub(crate) fn idle_setting(text: Option<&str>) -> Option<std::time::Duration> {
    let secs = text
        .and_then(|t| t.trim().parse::<u64>().ok())
        .unwrap_or(60);
    (secs > 0).then(|| std::time::Duration::from_secs(secs.clamp(5, 24 * 3600)))
}

/// `SetNuiRect`'s numbers: left, top, width and height in fractions of the
/// window (0 to 1), or none of them for full-window. Anything else is refused.
pub(crate) fn rect_arg(v: [Option<f64>; 4]) -> Result<Option<[f64; 4]>, ()> {
    match v {
        [None, None, None, None] => Ok(None),
        [Some(l), Some(t), Some(w), Some(h)]
            if [l, t, w, h]
                .iter()
                .all(|x| x.is_finite() && (0.0..=1.0).contains(x)) =>
        {
            Ok(Some([l, t, w, h]))
        }
        _ => Err(()),
    }
}

/// Reads the NUI settings from the mod's data folder: `nui-idle-seconds.txt`
/// and `no-nui-stage.txt` (resource pages in a view each, as before).
pub(crate) fn configure_from(dir: &std::path::Path) {
    let idle = std::fs::read_to_string(dir.join("nui-idle-seconds.txt")).ok();
    configure(
        idle_setting(idle.as_deref()),
        !dir.join("no-nui-stage.txt").exists(),
    );
}

#[cfg(windows)]
mod platform {
    use super::{BTreeMap, Note, Value, life::Life};
    use crate::nui_browser::{Browser, Event};
    use std::{
        collections::VecDeque,
        io::Write,
        sync::{Arc, LazyLock, Mutex},
        time::{Duration, Instant},
    };

    static HOST: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/sixm-nui-host.exe"));
    static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State::default()));
    /// Resource pages loaded at once: a safety bound, not a budget. The least
    /// recently used page that may unload makes room for another.
    const MAX_LOADED: usize = 64;
    const MAX_PENDING: usize = 64;
    const MAX_PENDING_BYTES: usize = 2 * 1024 * 1024;
    const MAX_CALLBACKS: usize = 128;
    const CALLBACK_TTL: Duration = Duration::from_secs(15);
    const MAX_MESSAGE: usize = 32 * 1024;
    const START_TIMEOUT: Duration = Duration::from_secs(20);
    const MAX_NOTES: usize = 256;

    struct Engine {
        // Browser drops and waits before the containing scratch folder is removed.
        browser: Browser,
        _folder: tempfile::TempDir,
    }

    impl Engine {
        fn start(shared: bool) -> Result<Self, String> {
            if HOST.is_empty() {
                return Err("This build was packaged without the SixM NUI helper.".into());
            }
            let folder = tempfile::Builder::new()
                .prefix("sixm-nui-")
                .tempdir()
                .map_err(|e| format!("Could not prepare the NUI helper: {e}"))?;
            let path = folder.path().join("sixm-nui-host.exe");
            {
                let mut exe = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                    .map_err(|e| format!("Could not create the NUI helper: {e}"))?;
                exe.write_all(HOST)
                    .map_err(|e| format!("Could not extract the NUI helper: {e}"))?;
            }
            let browser = Browser::start(&path, shared)?;
            Ok(Self {
                browser,
                _folder: folder,
            })
        }
    }

    struct Load {
        generation: u64,
        input_generation: u64,
        mounted_at: Instant,
        ready: bool,
    }

    struct Page {
        entry: String,
        assets: Arc<BTreeMap<String, Vec<u8>>>,
        /// System panes: loaded at once with a view of their own, dropped on failure.
        reserved: bool,
        life: Life,
        visible: bool,
        rect: Option<[f64; 4]>,
        pinned: bool,
        keep_input: bool,
        queued: VecDeque<Value>,
        queued_bytes: usize,
        /// Wanted loaded (something was sent or asked of it).
        demand: bool,
        load: Option<Load>,
        loads: u32,
    }

    impl Page {
        fn ready(&self) -> bool {
            self.load.as_ref().is_some_and(|l| l.ready)
        }
    }

    struct Request {
        resource: String,
        generation: u64,
        host_id: u64,
        received: Instant,
    }

    struct State {
        engine: Option<Engine>,
        /// The helper said it can take pages (its shared view is up, or it
        /// fell back to a view per page).
        helper_ready: bool,
        stage_note: Option<String>,
        engine_failures: u32,
        engine_retry_at: Option<Instant>,
        next_generation: u64,
        next_callback: u64,
        callbacks: BTreeMap<u64, Request>,
        pages: BTreeMap<String, Page>,
        focus: Option<(String, bool, bool)>,
        controller: crate::controller::Navigation,
        keymap_sent: Option<(u64, u64)>,
        suspended: bool,
        map_hidden: bool,
        chat_mask_generation: Option<u64>,
        last_error: Option<String>,
        idle: Option<Duration>,
        /// False with `no-nui-stage.txt`: a view per page, as before.
        shared: bool,
        /// Whether the helper captures pages and hands them input, once it said.
        capture: Option<bool>,
        /// Input could not go into the helper's pipe (said once in the log).
        input_waits: bool,
        notes: VecDeque<Note>,
    }

    impl Default for State {
        fn default() -> Self {
            Self {
                engine: None,
                helper_ready: false,
                stage_note: None,
                engine_failures: 0,
                engine_retry_at: None,
                next_generation: 0,
                next_callback: 0,
                callbacks: BTreeMap::new(),
                pages: BTreeMap::new(),
                focus: None,
                controller: Default::default(),
                keymap_sent: None,
                suspended: false,
                map_hidden: false,
                chat_mask_generation: None,
                last_error: None,
                idle: super::idle_setting(None),
                shared: true,
                capture: None,
                input_waits: false,
                notes: VecDeque::new(),
            }
        }
    }

    fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
        f(&mut STATE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()))
    }

    fn reserved(resource: &str) -> bool {
        resource == crate::directory::OWNER || resource == crate::console_ui::OWNER
    }

    impl State {
        fn live(&self, resource: &str, generation: u64) -> bool {
            self.pages
                .get(resource)
                .and_then(|p| p.load.as_ref())
                .is_some_and(|l| l.generation == generation)
        }

        fn note(&mut self, note: Note) {
            if self.notes.len() >= MAX_NOTES {
                self.notes.pop_front();
            }
            self.notes.push_back(note);
        }

        fn error(&mut self, reason: &str) {
            self.last_error = Some(reason.chars().take(240).collect());
        }

        fn ensure_engine(&mut self) -> Result<(), String> {
            if self.engine.is_some() {
                return Ok(());
            }
            if self.engine_retry_at.is_some_and(|at| Instant::now() < at) {
                return Err("The NUI browser is restarting.".into());
            }
            let engine = Engine::start(self.shared).inspect_err(|e| self.error(e))?;
            self.engine = Some(engine);
            self.helper_ready = false;
            if self.suspended {
                let result = self.engine.as_mut().unwrap().browser.suspend(true);
                if let Err(reason) = result {
                    self.fail(reason.clone());
                    return Err(reason);
                }
            }
            Ok(())
        }

        /// Removes a page altogether (its resource stopped, or a system pane failed).
        fn drop_page(&mut self, resource: &str) {
            self.callbacks.retain(|_, req| req.resource != resource);
            let Some(page) = self.pages.remove(resource) else {
                return;
            };
            if self.focus.as_ref().is_some_and(|f| f.0 == resource) {
                self.focus = None;
            }
            if page.load.is_some()
                && let Some(engine) = self.engine.as_mut()
                && engine.browser.remove(resource).is_err()
            {
                self.fail("Could not detach a browser pane.".into());
            }
            if self.pages.is_empty() {
                self.engine = None;
                self.helper_ready = false;
            }
        }

        /// Takes a loaded resource page out of the browser; it stays registered.
        fn unload(&mut self, resource: &str) {
            let Some(page) = self.pages.get_mut(resource) else {
                return;
            };
            if page.load.take().is_none() {
                return;
            }
            self.callbacks.retain(|_, req| req.resource != resource);
            if let Some(engine) = self.engine.as_mut()
                && engine.browser.remove(resource).is_err()
            {
                self.fail("Could not detach a browser pane.".into());
            }
            self.note(Note::Unloaded {
                resource: resource.to_owned(),
            });
        }

        /// A resource page failed to load or its renderer died: unload it, let go
        /// of input it had, and try again later when it is wanted.
        fn page_failed(&mut self, resource: &str, reason: &str) {
            let now = Instant::now();
            if self.focus.as_ref().is_some_and(|f| f.0 == resource) {
                self.focus = None;
                if let Some(page) = self.pages.get_mut(resource) {
                    page.life.focus(now, false);
                }
            }
            self.unload(resource);
            if let Some(page) = self.pages.get_mut(resource) {
                page.life.failed(now);
                let broken = page.life.broken();
                self.error(reason);
                self.note(Note::Log(if broken {
                    format!("{resource}: NUI page failed ({reason}); given up until the resource restarts")
                } else {
                    format!("{resource}: NUI page failed ({reason}); it loads again when next used")
                }));
            }
        }

        /// The helper is gone. System panes go (their owners mount them again);
        /// resource pages stay registered and load again in a new helper.
        fn fail(&mut self, reason: String) {
            self.error(&reason);
            self.note(Note::Log(format!(
                "NUI browser stopped: {}",
                reason.chars().take(200).collect::<String>()
            )));
            self.focus = None;
            self.callbacks.clear();
            let now = Instant::now();
            self.engine_failures = self.engine_failures.saturating_add(1);
            self.engine_retry_at =
                Some(now + Duration::from_secs((1u64 << self.engine_failures.min(6)).min(60)));
            let mut unloaded = Vec::new();
            self.pages.retain(|name, page| {
                if page.reserved {
                    return false;
                }
                page.life.focus(now, false);
                if page.load.take().is_some() {
                    unloaded.push(name.clone());
                }
                true
            });
            for resource in unloaded {
                self.note(Note::Unloaded { resource });
            }
            self.engine = None;
            self.helper_ready = false;
        }

        fn force_release_focus(&mut self) {
            // Revoke both input claims without invalidating the browser session,
            // its outstanding replies or any other pane's input.
            if let Some((owner, _, _)) = &self.focus
                && let Some(load) = self.pages.get_mut(owner).and_then(|p| p.load.as_mut())
            {
                self.next_generation = self.next_generation.wrapping_add(1);
                load.input_generation = self.next_generation;
            }
            self.release_focus();
        }

        fn release_focus(&mut self) {
            if let Some((resource, _, _)) = self.focus.take() {
                if let Some(page) = self.pages.get_mut(&resource) {
                    page.life.focus(Instant::now(), false);
                }
                if let Some(engine) = self.engine.as_mut()
                    && let Err(reason) = engine.browser.focus(&resource, false, false)
                {
                    self.fail(reason);
                }
            }
        }

        fn chat_mask(&mut self, hidden: bool) {
            let changed = self.map_hidden != hidden;
            self.map_hidden = hidden;
            if hidden && self.focus.as_ref().is_some_and(|f| f.0 == "chat") {
                // The stock resource closes its web composer when it loses focus.
                self.release_focus();
            }
            // Only a loaded chat page is told; one loading takes the mask with it.
            let Some((generation, wants_visible)) = self
                .pages
                .get("chat")
                .and_then(|p| p.load.as_ref().map(|l| (l.generation, p.visible)))
            else {
                self.chat_mask_generation = None;
                return;
            };
            if (changed || self.chat_mask_generation != Some(generation))
                && let Some(engine) = self.engine.as_ref()
            {
                if let Err(reason) = engine.browser.visibility("chat", !hidden && wants_visible) {
                    self.last_error = Some(reason);
                    self.chat_mask_generation = None;
                } else {
                    self.chat_mask_generation = Some(generation);
                }
            }
        }

        fn push_focus(&mut self) -> Result<(), String> {
            let Some((resource, keyboard, cursor)) = self.focus.as_ref() else {
                return Ok(());
            };
            if !self.suspended
                && self.pages.get(resource).is_some_and(Page::ready)
                && let Some(engine) = self.engine.as_mut()
            {
                engine.browser.focus(resource, *keyboard, *cursor)?;
            }
            Ok(())
        }

        fn loaded_resource_pages(&self) -> usize {
            self.pages
                .values()
                .filter(|p| !p.reserved && p.load.is_some())
                .count()
        }

        /// Makes room for one more loaded page if the safety bound is reached.
        fn make_room(&mut self) -> Result<(), String> {
            if self.loaded_resource_pages() < MAX_LOADED {
                return Ok(());
            }
            let focus = self.focus.as_ref().map(|f| f.0.clone());
            let victim = self
                .pages
                .iter()
                .filter(|(name, p)| {
                    !p.reserved
                        && p.ready()
                        && !p.life.persistent()
                        && focus.as_ref() != Some(*name)
                        && !self.callbacks.values().any(|r| &r.resource == *name)
                })
                .min_by_key(|(_, p)| p.life.last_used)
                .map(|(name, _)| name.clone());
            match victim {
                Some(name) => {
                    self.unload(&name);
                    Ok(())
                }
                None => Err(format!(
                    "{MAX_LOADED} NUI pages are loaded and none can be unloaded."
                )),
            }
        }

        /// Loads a registered page now.
        fn load(&mut self, resource: &str) -> Result<(), String> {
            let Some(page) = self.pages.get(resource) else {
                return Err("No browser page for this resource.".into());
            };
            if page.load.is_some() {
                return Ok(());
            }
            if !page.reserved {
                self.make_room()?;
            }
            self.ensure_engine()?;
            let page = self.pages.get(resource).unwrap();
            let (entry, assets, visible, rect, pinned) = (
                page.entry.clone(),
                page.assets.clone(),
                page.visible && !(self.map_hidden && resource == "chat"),
                page.rect,
                page.pinned,
            );
            self.next_generation = self.next_generation.wrapping_add(1);
            let generation = self.next_generation;
            let result = self
                .engine
                .as_mut()
                .unwrap()
                .browser
                .mount(resource, generation, &entry, &assets, visible, rect, pinned);
            if let Err(reason) = result {
                self.fail(reason.clone());
                return Err(reason);
            }
            let page = self.pages.get_mut(resource).unwrap();
            page.demand = false;
            page.load = Some(Load {
                generation,
                input_generation: generation,
                mounted_at: Instant::now(),
                ready: false,
            });
            Ok(())
        }

        /// The page is wanted loaded: load it now if the helper can take it,
        /// else at the next tick that can.
        fn want(&mut self, resource: &str) {
            let now = Instant::now();
            let Some(page) = self.pages.get_mut(resource) else {
                return;
            };
            if page.load.is_some() || page.reserved {
                return;
            }
            page.demand = true;
            // The helper queues what comes before its shared view is up.
            if page.life.may_load(now)
                && let Err(reason) = self.load(resource)
            {
                self.error(&reason);
            }
        }

        fn tick(&mut self) {
            let now = Instant::now();
            let idle = self.idle;
            let mut load = Vec::new();
            let mut unload = Vec::new();
            let mut late = Vec::new();
            for (name, page) in &mut self.pages {
                page.life.tick(now);
                match &page.load {
                    None if page.demand && !page.reserved && page.life.may_load(now) => {
                        load.push(name.clone())
                    }
                    Some(l)
                        if !l.ready
                            && now.saturating_duration_since(l.mounted_at) >= START_TIMEOUT =>
                    {
                        late.push(name.clone())
                    }
                    Some(l)
                        if l.ready
                            && !page.reserved
                            && page.queued.is_empty()
                            && page.life.idle_due(now, idle) =>
                    {
                        unload.push(name.clone())
                    }
                    _ => {}
                }
            }
            for name in late {
                if self.pages.get(&name).is_some_and(|p| p.reserved) {
                    self.error("The NUI browser did not finish loading a page.");
                    self.drop_page(&name);
                } else {
                    self.page_failed(&name, "the page did not finish loading");
                }
            }
            for name in unload {
                if self.focus.as_ref().is_some_and(|f| f.0 == name)
                    || self.callbacks.values().any(|r| r.resource == name)
                {
                    continue;
                }
                self.unload(&name);
            }
            {
                for name in load {
                    if let Err(reason) = self.load(&name) {
                        self.error(&reason);
                        // A helper restart is not the page's fault.
                        if self.engine.is_some()
                            && let Some(page) = self.pages.get_mut(&name)
                        {
                            page.life.failed(now);
                        }
                        self.note(Note::Log(format!(
                            "{name}: NUI page could not load: {reason}"
                        )));
                    }
                }
            }
        }

        fn add(
            &mut self,
            resource: &str,
            entry: &str,
            assets: BTreeMap<String, Vec<u8>>,
            reserved: bool,
        ) {
            let explicit = assets
                .get(entry)
                .and_then(|html| super::meta_persistent(html));
            let life = Life::new(Instant::now(), explicit);
            self.pages.insert(
                resource.into(),
                Page {
                    entry: entry.into(),
                    assets: Arc::new(assets),
                    reserved,
                    life,
                    visible: !reserved,
                    rect: None,
                    pinned: false,
                    keep_input: false,
                    queued: VecDeque::new(),
                    queued_bytes: 0,
                    demand: explicit == Some(true),
                    load: None,
                    loads: 0,
                },
            );
        }
    }

    /// A system pane (F8 console, server browser): loaded at once, as before.
    pub fn mount(
        resource: &str,
        page: &str,
        assets: BTreeMap<String, Vec<u8>>,
    ) -> Result<(), String> {
        with_state(|s| {
            s.drop_page(resource);
            s.add(resource, page, assets, true);
            let result = s.load(resource);
            if result.is_err() {
                s.pages.remove(resource);
                if s.pages.is_empty() {
                    s.engine = None;
                    s.helper_ready = false;
                }
            }
            result
        })
    }

    /// A resource's page: registered now, loaded when first wanted. The helper
    /// starts now so its shared view is ready by then.
    pub fn register(
        resource: &str,
        page: &str,
        assets: BTreeMap<String, Vec<u8>>,
    ) -> Result<(), String> {
        if reserved(resource) {
            return mount(resource, page, assets);
        }
        with_state(|s| {
            s.drop_page(resource);
            s.add(resource, page, assets, false);
            if let Err(reason) = s.ensure_engine() {
                // Stays registered: the next use tries again.
                return Err(reason);
            }
            if s.pages.get(resource).is_some_and(|p| p.demand) {
                s.want(resource);
            }
            Ok(())
        })
    }

    pub fn unmount(resource: &str) {
        with_state(|s| s.drop_page(resource));
    }

    /// Settings from the mod's data folder: the idle time, and whether resource
    /// pages share one view (the next helper start uses it).
    pub fn configure(idle: Option<Duration>, shared: bool) {
        with_state(|s| {
            s.idle = idle;
            s.shared = shared;
        });
    }

    /// SetNuiPersistent: keep the page loaded (and load it now), or let it unload when idle.
    pub fn set_persistent(resource: &str, persistent: bool) -> Result<(), String> {
        with_state(|s| {
            let page = s
                .pages
                .get_mut(resource)
                .ok_or("No browser page for this resource.")?;
            page.life.explicit = Some(persistent);
            if persistent {
                s.want(resource);
            }
            Ok(())
        })
    }

    pub fn send(resource: &str, message: Value) -> Result<(), String> {
        let size = serde_json::to_vec(&message)
            .map_err(|e| e.to_string())?
            .len();
        if size > MAX_MESSAGE {
            return Err("NUI message exceeds 32 KiB.".into());
        }
        with_state(|s| {
            let page = s
                .pages
                .get_mut(resource)
                .ok_or("No browser page for this resource.")?;
            if page.life.broken() {
                return Err("This NUI page failed to load.".into());
            }
            page.life.used(Instant::now(), true);
            if !page.ready() {
                if page.queued.len() >= MAX_PENDING || page.queued_bytes + size > MAX_PENDING_BYTES
                {
                    return Err("NUI page has too many messages waiting to load.".into());
                }
                page.queued.push_back(message);
                page.queued_bytes += size;
                s.want(resource);
                return Ok(());
            }
            s.engine
                .as_mut()
                .ok_or("NUI browser is unavailable.")?
                .browser
                .message(resource, &message)
        })
    }

    pub fn focus(resource: &str, keyboard: bool, cursor: bool) -> Result<(), String> {
        if resource == crate::console_ui::OWNER {
            return Err("The console uses native input.".into());
        }
        with_state(|s| {
            let page = s
                .pages
                .get(resource)
                .ok_or("No browser page for this resource.")?;
            let on = keyboard || cursor;
            if on && page.life.broken() {
                return Err("This NUI page failed to load.".into());
            }
            if resource == "chat" && s.map_hidden && on {
                // Accept then immediately relinquish the request. Returning an error
                // would make the stock web chat fall back to native keyboard capture.
                return Ok(());
            }
            let now = Instant::now();
            if let Some((old, _, _)) = s.focus.clone() {
                if old == crate::directory::OWNER && old != resource {
                    return Err("The SixM server browser has focus.".into());
                }
                if !on && old != resource {
                    return Ok(());
                }
                if old != resource || !on {
                    if let Some(page) = s.pages.get_mut(&old) {
                        page.life.focus(now, false);
                    }
                    if s.pages.get(&old).is_some_and(|p| p.load.is_some()) {
                        let result = s
                            .engine
                            .as_mut()
                            .ok_or("NUI browser is unavailable.")?
                            .browser
                            .focus(&old, false, false);
                        if let Err(reason) = result {
                            s.fail(reason.clone());
                            return Err(reason);
                        }
                    }
                }
            }
            if let Some(page) = s.pages.get_mut(resource) {
                page.life.focus(now, on);
            }
            s.focus = on.then(|| (resource.to_owned(), keyboard, cursor));
            if on {
                s.want(resource);
            }
            if let Err(reason) = s.push_focus() {
                s.fail(reason.clone());
                return Err(reason);
            }
            Ok(())
        })
    }

    pub fn keep_input(resource: &str, keep: bool) -> Result<(), String> {
        with_state(|s| {
            s.pages
                .get_mut(resource)
                .ok_or("No browser page for this resource.")?
                .keep_input = keep;
            Ok(())
        })
    }

    pub fn set_suspended(suspended: bool) {
        with_state(|s| {
            if s.suspended == suspended {
                return;
            }
            s.suspended = suspended;
            if let Some(engine) = s.engine.as_mut()
                && let Err(reason) = engine
                    .browser
                    .suspend(suspended)
                    .and_then(|_| s.push_focus())
            {
                s.fail(reason);
            }
        });
    }

    pub fn has_page(resource: &str) -> bool {
        with_state(|s| s.pages.contains_key(resource))
    }
    /// The current input instance of a loaded page (claims made from an
    /// earlier load, or before a forced release, no longer count).
    pub fn input_generation(resource: &str) -> Option<u64> {
        with_state(|s| {
            s.pages
                .get(resource)
                .and_then(|p| p.load.as_ref())
                .map(|l| l.input_generation)
        })
    }
    pub fn focused_input_generation(resource: &str) -> Option<u64> {
        with_state(|s| {
            s.focus.as_ref().filter(|f| f.0 == resource)?;
            s.pages
                .get(resource)
                .and_then(|p| p.load.as_ref())
                .map(|l| l.input_generation)
        })
    }
    /// IsNuiReady: a system pane once loaded; a resource page once loaded, or
    /// while unloaded when it can be loaded at once (it loads on first use and
    /// messages wait for it). False while it loads, after a failure until it may
    /// try again, and before the helper is up.
    pub fn page_ready(resource: &str) -> bool {
        with_state(|s| {
            s.pages.get(resource).is_some_and(|p| {
                p.ready()
                    || (!p.reserved
                        && p.load.is_none()
                        && s.engine.is_some()
                        && s.helper_ready
                        && p.life.may_load(Instant::now()))
            })
        })
    }
    pub fn owns_focus(resource: &str) -> bool {
        with_state(|s| s.focus.as_ref().is_some_and(|f| f.0 == resource))
    }

    /// The focused page that takes input while the helper captures it:
    /// (page, its load, whether it takes keys, and the pointer). The helper
    /// hands it to the view that holds the page. A page that lets the game
    /// keep the input takes it too, as its window does on Windows.
    pub fn input_target() -> Option<(String, u64, bool, bool)> {
        with_state(|s| {
            let (resource, keyboard, cursor) = s.focus.as_ref()?;
            let focus = Some((*keyboard, *cursor));
            if !crate::nui_input::forwards(s.capture == Some(true), focus, s.suspended) {
                return None;
            }
            let load = s.pages.get(resource)?.load.as_ref().filter(|l| l.ready)?;
            Some((resource.clone(), load.generation, *keyboard, *cursor))
        })
    }
    /// Whether the input went into the helper's pipe; said once in the log
    /// while it does not.
    pub fn send_input(
        view: &str,
        generation: u64,
        events: &[crate::nui_input::InputEvent],
    ) -> bool {
        with_state(|s| {
            let Some(engine) = s.engine.as_ref() else {
                return false;
            };
            match engine.browser.input(view, generation, events) {
                Ok(()) => {
                    s.input_waits = false;
                    true
                }
                Err(reason) => {
                    if !s.input_waits {
                        s.input_waits = true;
                        s.note(Note::Log(format!("NUI input waits: {reason}")));
                    }
                    false
                }
            }
        })
    }
    pub fn captures_game_input() -> bool {
        with_state(|s| {
            !s.suspended
                && s.focus.as_ref().is_some_and(|(resource, _, _)| {
                    s.pages.get(resource).is_some_and(|p| !p.keep_input) // focus is reserved even while the page loads
                })
        })
    }

    pub fn controller_tick(m: &larp_mod_api::Mod) {
        let hidden = crate::map_visibility::open();
        with_state(|s| {
            s.chat_mask(hidden);
            let owner = s.focus.as_ref().and_then(|(name, keys, _)| {
                (*keys && !s.suspended && crate::controller::foreground())
                    .then(|| s.pages.get(name))
                    .flatten()
                    .and_then(|p| p.load.as_ref())
                    .filter(|l| l.ready)
                    .map(|l| l.generation)
            });
            if let Some(generation) = owner
                && let Some((resource, _, _)) = s.focus.as_ref()
                && matches!(resource.as_str(), crate::directory::OWNER | "peds" | "chat" | "roster")
                && let Some(engine) = s.engine.as_mut()
            {
                let token = (generation, crate::keys::epoch());
                if s.keymap_sent != Some(token)
                    && engine
                        .browser
                        .message(resource, &crate::keys::browser_map(m))
                        .is_ok()
                {
                    s.keymap_sent = Some(token);
                }
            } else {
                s.keymap_sent = None;
            }
            let mapping = crate::keys::nav(m);
            let mut pressed = 0;
            if owner.is_some() {
                for binding in mapping {
                    let bit = crate::keys::pad_primary(binding);
                    if bit != 0 && crate::pad_source::pressed(m, bit) {
                        pressed |= bit;
                    }
                }
            }
            let taps = if owner.is_some() { crate::pad_source::taps(m) } else { 0 };
            if let Some(action) = s.controller.tick_sample(owner, crate::pad_source::sample(m), Instant::now(), mapping, pressed, taps)
                && let Some((resource, _, _)) = s.focus.as_ref()
                && let Some(engine) = s.engine.as_mut()
            {
                let _ = engine.browser.message(resource, &serde_json::json!({
                    "type": "sixm-controller", "action": action
                }));
            }
        });
    }

    /// Once per frame: loads wanted pages, unloads idle ones, expires slow loads.
    pub fn tick() {
        with_state(State::tick);
    }

    pub fn pop_note() -> Option<Note> {
        with_state(|s| s.notes.pop_front())
    }

    pub fn pop_callback() -> Option<(String, String, u64, u64, Value)> {
        with_state(|s| {
            s.callbacks
                .retain(|_, req| req.received.elapsed() < CALLBACK_TTL);
            // A fixed poll budget keeps a busy page from monopolising the game thread.
            for _ in 0..32 {
                let event = s.engine.as_mut()?.browser.poll();
                match event {
                    None => break,
                    Some(Event::Exited { message }) => {
                        s.fail(message);
                        return None;
                    }
                    Some(Event::ReleaseFocus) => s.force_release_focus(),
                    Some(Event::Stage {
                        ok,
                        message,
                        capture,
                    }) => {
                        s.helper_ready = true;
                        if ok {
                            s.capture = Some(capture);
                        }
                        s.engine_failures = 0;
                        s.engine_retry_at = None;
                        let note = (!ok).then(|| {
                            format!("NUI shared view unavailable ({message}); resource pages use a view each")
                        });
                        if let Some(note) = note.clone()
                            && s.stage_note.as_ref() != Some(&note)
                        {
                            s.note(Note::Log(note));
                        }
                        s.stage_note = note;
                    }
                    Some(Event::Ready {
                        resource,
                        generation,
                        capture,
                    }) if s.live(&resource, generation) => {
                        if capture.is_some() {
                            s.capture = capture;
                        }
                        let page = s.pages.get_mut(&resource).unwrap();
                        let load = page.load.as_mut().unwrap();
                        if load.ready {
                            continue;
                        }
                        load.ready = true;
                        page.loads = page.loads.saturating_add(1);
                        page.life.loaded();
                        let reloaded = page.loads > 1;
                        let reserved = page.reserved;
                        let queued = std::mem::take(&mut page.queued);
                        page.queued_bytes = 0;
                        for message in queued {
                            if let Err(reason) =
                                s.engine.as_mut()?.browser.message(&resource, &message)
                            {
                                s.fail(reason);
                                return None;
                            }
                        }
                        if let Err(reason) = s.push_focus() {
                            s.fail(reason);
                            return None;
                        }
                        if !reserved {
                            s.note(Note::Ready { resource, reloaded });
                        }
                    }
                    Some(Event::Callback {
                        resource,
                        generation,
                        id,
                        route,
                        data,
                    }) if s.live(&resource, generation) => {
                        if s.callbacks.len() >= MAX_CALLBACKS {
                            let error = serde_json::json!({ "ok": false, "error": "browser callback queue full" });
                            let _ = s
                                .engine
                                .as_mut()?
                                .browser
                                .reply(&resource, generation, id, &error);
                            continue;
                        }
                        if let Some(page) = s.pages.get_mut(&resource) {
                            page.life.used(Instant::now(), false);
                        }
                        s.next_callback = s.next_callback.wrapping_add(1);
                        let token = s.next_callback;
                        s.callbacks.insert(
                            token,
                            Request {
                                resource: resource.clone(),
                                generation,
                                host_id: id,
                                received: Instant::now(),
                            },
                        );
                        let input_generation = s.pages[&resource]
                            .load
                            .as_ref()
                            .map_or(generation, |l| l.input_generation);
                        return Some((resource, route, token, input_generation, data));
                    }
                    Some(Event::Error {
                        resource,
                        generation,
                        message,
                    }) if s.live(&resource, generation) => {
                        if s.pages.get(&resource).is_some_and(|p| p.reserved) {
                            s.error(&message);
                            s.drop_page(&resource);
                        } else {
                            s.page_failed(&resource, &message);
                        }
                    }
                    _ => {}
                }
            }
            None
        })
    }

    pub fn reply(resource: &str, id: u64, result: Result<Value, String>) {
        with_state(|s| {
            if !s
                .callbacks
                .get(&id)
                .is_some_and(|req| req.resource == resource)
            {
                return;
            }
            let req = s.callbacks.remove(&id).unwrap();
            if s.live(resource, req.generation)
                && req.received.elapsed() < CALLBACK_TTL
                && let Some(engine) = s.engine.as_mut()
            {
                let result = result
                    .unwrap_or_else(|error| serde_json::json!({ "ok": false, "error": error }));
                if let Err(reason) =
                    engine
                        .browser
                        .reply(resource, req.generation, req.host_id, &result)
                {
                    s.error(&reason);
                }
            }
        });
    }

    pub fn last_error() -> Option<String> {
        with_state(|s| s.last_error.clone())
    }
    pub fn visibility(resource: &str, visible: bool) -> Result<(), String> {
        with_state(|s| {
            let page = s.pages.get_mut(resource).ok_or("No page to show.")?;
            page.visible = visible;
            if visible {
                page.life.used(Instant::now(), true);
            }
            if page.load.is_none() {
                if visible {
                    s.want(resource);
                }
                return Ok(());
            }
            // The chat stays hidden while the map is open, and comes back as asked.
            let visible = visible && !(s.map_hidden && resource == "chat");
            s.engine
                .as_mut()
                .ok_or("Browser host closed.")?
                .browser
                .visibility(resource, visible)
        })
    }
    pub fn rect(resource: &str, value: Option<[f64; 4]>, pinned: bool) -> Result<(), String> {
        with_state(|s| {
            let page = s.pages.get_mut(resource).ok_or("No page to place.")?;
            page.rect = value;
            page.pinned = pinned;
            page.life.used(Instant::now(), true);
            if page.load.is_none() {
                if value.is_some() {
                    s.want(resource);
                }
                return Ok(());
            }
            s.engine
                .as_mut()
                .ok_or("Browser host closed.")?
                .browser
                .rect(resource, value, pinned)
        })
    }

    pub fn status() -> String {
        with_state(|s| {
            let loaded = s.pages.values().filter(|p| p.load.is_some()).count();
            let ready = s.pages.values().filter(|p| p.ready()).count();
            let owner = s.focus.as_ref().map(|f| f.0.as_str()).unwrap_or("none");
            let mut out = format!(
                "NUI: {} pages registered, {loaded} loaded, {ready} ready; focus: {owner}; paused: {}",
                s.pages.len(),
                s.suspended
            );
            let idle = s
                .idle
                .map_or("never".into(), |d| format!("{} s", d.as_secs()));
            out.push_str(&format!("\nIdle pages unload after: {idle}"));
            let persistent: Vec<_> = s
                .pages
                .iter()
                .filter(|(_, p)| !p.reserved && p.life.persistent())
                .map(|(n, _)| n.as_str())
                .collect();
            if !persistent.is_empty() {
                out.push_str(&format!("\nKept loaded: {}", persistent.join(", ")));
            }
            let broken: Vec<_> = s
                .pages
                .iter()
                .filter(|(_, p)| p.life.broken())
                .map(|(n, _)| n.as_str())
                .collect();
            if !broken.is_empty() {
                out.push_str(&format!("\nGiven up: {}", broken.join(", ")));
            }
            if HOST.is_empty() {
                out.push_str("\nThis build lacks the embedded NUI helper.");
            }
            if let Some(note) = &s.stage_note {
                out.push('\n');
                out.push_str(note);
            }
            if s.engine.as_ref().is_some_and(|e| e.browser.directory_is_composed()) {
                out.push_str("\nF7 browser: single-window composition");
            }
            if let Some(reason) = &s.last_error {
                out.push_str("\nLast NUI error: ");
                out.push_str(reason);
            }
            out
        })
    }

    pub fn release_focus() {
        with_state(State::force_release_focus);
    }

    #[cfg(test)]
    #[test]
    fn forced_release_keeps_the_page_but_retires_its_input_generation() {
        let mut s = State::default();
        for (name, generation) in [("editor", 1), ("other", 2)] {
            s.add(name, "index.html", BTreeMap::new(), false);
            s.pages.get_mut(name).unwrap().load = Some(Load {
                generation,
                input_generation: generation,
                mounted_at: Instant::now(),
                ready: true,
            });
        }
        s.next_generation = 2;
        s.focus = Some(("editor".into(), true, false));
        s.force_release_focus();
        assert!(s.focus.is_none());
        assert!(s.live("editor", 1));
        let input = |s: &State, n: &str| s.pages[n].load.as_ref().unwrap().input_generation;
        assert_eq!(input(&s, "editor"), 3);
        assert_eq!(input(&s, "other"), 2);
        s.force_release_focus(); // No current owner.
        assert_eq!(input(&s, "editor"), 3);
    }

    pub fn shutdown() {
        with_state(|s| *s = State::default());
    }
}

#[cfg(not(windows))]
mod platform {
    use super::{BTreeMap, Note, Value};
    const UNSUPPORTED: &str = "SixM's browser backend is only available on Windows.";
    pub fn mount(_: &str, _: &str, _: BTreeMap<String, Vec<u8>>) -> Result<(), String> {
        Err(UNSUPPORTED.into())
    }
    pub fn register(_: &str, _: &str, _: BTreeMap<String, Vec<u8>>) -> Result<(), String> {
        Err(UNSUPPORTED.into())
    }
    pub fn configure(_: Option<std::time::Duration>, _: bool) {}
    pub fn set_persistent(_: &str, _: bool) -> Result<(), String> {
        Err(UNSUPPORTED.into())
    }
    pub fn send(_: &str, _: Value) -> Result<(), String> {
        Err(UNSUPPORTED.into())
    }
    pub fn focus(_: &str, _: bool, _: bool) -> Result<(), String> {
        Err(UNSUPPORTED.into())
    }
    pub fn keep_input(_: &str, _: bool) -> Result<(), String> {
        Err(UNSUPPORTED.into())
    }

    pub fn has_page(_: &str) -> bool {
        false
    }
    pub fn input_generation(_: &str) -> Option<u64> {
        None
    }
    pub fn focused_input_generation(_: &str) -> Option<u64> {
        None
    }
    pub fn page_ready(_: &str) -> bool {
        false
    }
    pub fn owns_focus(_: &str) -> bool {
        false
    }
    pub fn input_target() -> Option<(String, u64, bool, bool)> {
        None
    }
    pub fn send_input(_: &str, _: u64, _: &[crate::nui_input::InputEvent]) -> bool {
        false
    }
    pub fn captures_game_input() -> bool {
        false
    }
    pub fn controller_tick(_: &larp_mod_api::Mod) {}
    pub fn tick() {}
    pub fn pop_note() -> Option<Note> {
        None
    }
    pub fn pop_callback() -> Option<(String, String, u64, u64, Value)> {
        None
    }
    pub fn reply(_: &str, _: u64, _: Result<Value, String>) {}
    pub fn unmount(_: &str) {}
    pub fn set_suspended(_: bool) {}
    pub fn last_error() -> Option<String> {
        None
    }
    pub fn rect(_: &str, _: Option<[f64; 4]>, _: bool) -> Result<(), String> {
        Err(UNSUPPORTED.into())
    }
    pub fn visibility(_: &str, _: bool) -> Result<(), String> {
        Err(UNSUPPORTED.into())
    }
    pub fn status() -> String {
        UNSUPPORTED.into()
    }
    pub fn release_focus() {}
    pub fn shutdown() {}
}

pub(crate) use platform::*;

#[cfg(test)]
mod tests {
    use super::life::{GRACE, Life, MAX_FAILURES};
    use super::{idle_setting, meta_persistent, rect_arg};
    use std::time::{Duration, Instant};

    const IDLE: Option<Duration> = Some(Duration::from_secs(60));

    #[test]
    fn a_menu_opened_and_closed_with_messages_unloads_when_idle() {
        let t = Instant::now();
        let mut life = Life::new(t, None);
        // SendNUIMessage({open}); SetNuiFocus(true, true)
        life.used(t, true);
        life.focus(t, true);
        life.tick(t + GRACE * 2);
        // SetNuiFocus(false, false); SendNUIMessage({close})
        let closed = t + Duration::from_secs(20);
        life.focus(closed, false);
        life.used(closed + Duration::from_millis(5), true);
        life.tick(closed + GRACE * 2);
        assert!(!life.persistent());
        assert!(!life.idle_due(closed + Duration::from_secs(59), IDLE));
        assert!(life.idle_due(closed + Duration::from_secs(61), IDLE));
        // Never while focused.
        life.focus(closed + Duration::from_secs(70), true);
        assert!(!life.idle_due(closed + Duration::from_secs(500), IDLE));
    }

    #[test]
    fn a_page_told_things_without_focus_is_an_overlay_and_stays() {
        let t = Instant::now();
        let mut life = Life::new(t, None);
        life.used(t, true); // a HUD update, a phone told the player's data
        life.tick(t + GRACE / 2);
        assert!(!life.persistent());
        assert!(
            !life.idle_due(t + Duration::from_secs(61), IDLE),
            "undecided use keeps it"
        );
        life.tick(t + GRACE);
        assert!(life.persistent());
        assert!(!life.idle_due(t + Duration::from_secs(3600), IDLE));
    }

    #[test]
    fn callbacks_and_explicit_choices() {
        let t = Instant::now();
        let mut life = Life::new(t, Some(true));
        assert!(life.persistent() && !life.idle_due(t + Duration::from_secs(3600), IDLE));
        life.explicit = Some(false);
        life.used(t, true);
        life.tick(t + GRACE);
        assert!(
            !life.persistent(),
            "SetNuiPersistent(false) overrides the overlay guess"
        );
        // A callback (not a show) keeps it alive but does not make it an overlay.
        let mut life = Life::new(t, None);
        life.used(t + Duration::from_secs(50), false);
        life.tick(t + Duration::from_secs(60));
        assert!(!life.persistent());
        assert!(!life.idle_due(t + Duration::from_secs(100), IDLE));
        assert!(life.idle_due(t + Duration::from_secs(111), IDLE));
        assert!(
            !life.idle_due(t + Duration::from_secs(9999), None),
            "0 = never unload"
        );
    }

    #[test]
    fn failures_back_off_then_give_up() {
        let t = Instant::now();
        let mut life = Life::new(t, None);
        life.failed(t);
        assert!(!life.may_load(t + Duration::from_secs(1)));
        assert!(life.may_load(t + Duration::from_secs(5)));
        life.loaded();
        assert!(life.may_load(t));
        for _ in 0..MAX_FAILURES {
            life.failed(t);
        }
        assert!(life.broken() && !life.may_load(t + Duration::from_secs(3600)));
    }

    #[test]
    fn settings() {
        assert_eq!(idle_setting(None), Some(Duration::from_secs(60)));
        assert_eq!(idle_setting(Some(" 120\n")), Some(Duration::from_secs(120)));
        assert_eq!(idle_setting(Some("0")), None);
        assert_eq!(idle_setting(Some("1")), Some(Duration::from_secs(5)));
        assert_eq!(idle_setting(Some("soon")), Some(Duration::from_secs(60)));
        assert_eq!(meta_persistent(b"<html><head><meta charset=utf-8><META NAME=\"sixm-nui-persistent\" content=\"true\"></head>"), Some(true));
        assert_eq!(
            meta_persistent(b"<meta name='sixm-nui-persistent'>"),
            Some(true)
        );
        assert_eq!(
            meta_persistent(b"<meta name=\"sixm-nui-persistent\" content=\"false\">"),
            Some(false)
        );
        assert_eq!(
            meta_persistent(b"<meta name=\"viewport\" content=\"width=device-width\">"),
            None
        );
    }

    #[test]
    fn rect_arguments() {
        assert_eq!(rect_arg([None; 4]), Ok(None));
        assert_eq!(
            rect_arg([Some(0.75), Some(0.0), Some(0.25), Some(0.4)]),
            Ok(Some([0.75, 0.0, 0.25, 0.4]))
        );
        assert_eq!(
            rect_arg([Some(0.0), Some(0.0), Some(1.0), Some(1.0)]),
            Ok(Some([0.0, 0.0, 1.0, 1.0]))
        );
        for bad in [
            [Some(0.1), Some(0.1), Some(0.5), None],
            [Some(-0.1), Some(0.0), Some(0.5), Some(0.5)],
            [Some(0.0), Some(0.0), Some(1.5), Some(0.5)],
            [Some(f64::NAN), Some(0.0), Some(0.5), Some(0.5)],
            [Some(0.0), Some(0.0), Some(f64::INFINITY), Some(0.5)],
        ] {
            assert_eq!(rect_arg(bad), Err(()), "{bad:?}");
        }
    }
}

/// SixM's side with the real helper and embedded browser: pages load on first
/// use, messages sent before wait for them, idle pages unload, overlays stay,
/// and a page loaded again says so.
///   cargo test --release -p sixm --lib nui::live -- --ignored
#[cfg(all(test, windows))]
mod live {
    use super::Note;
    use serde_json::json;
    use std::{
        collections::BTreeMap,
        ptr::{null, null_mut},
        time::{Duration, Instant},
    };
    use windows_sys::Win32::{System::LibraryLoader::GetModuleHandleW, UI::WindowsAndMessaging::*};

    fn window() -> windows_sys::Win32::Foundation::HWND {
        let class: Vec<u16> = "sgaWindowClass".encode_utf16().chain([0]).collect();
        unsafe {
            let module = GetModuleHandleW(null());
            let wc = WNDCLASSW {
                lpfnWndProc: Some(DefWindowProcW),
                hInstance: module,
                lpszClassName: class.as_ptr(),
                ..Default::default()
            };
            RegisterClassW(&wc);
            CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                800,
                600,
                null_mut(),
                null_mut(),
                module,
                null(),
            )
        }
    }
    fn pump() {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    /// Runs SixM's frame until `done` holds; callbacks are answered with their data.
    fn run(what: &str, secs: u64, log: &mut Vec<String>, mut done: impl FnMut(&[String]) -> bool) {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            pump();
            super::tick();
            while let Some(note) = super::pop_note() {
                log.push(match note {
                    Note::Ready { resource, reloaded } => format!("ready {resource} {reloaded}"),
                    Note::Unloaded { resource } => format!("unloaded {resource}"),
                    Note::Log(l) => format!("log {l}"),
                });
            }
            while let Some((owner, route, id, _input, data)) = super::pop_callback() {
                log.push(format!("call {owner} {route} {data}"));
                super::reply(&owner, id, Ok(json!({"ok": true})));
            }
            if done(log) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out: {what}; {log:?}\n{}", super::status());
    }
    fn page(tag: &str) -> BTreeMap<String, Vec<u8>> {
        let html =
            format!(r#"<!doctype html><meta charset="utf-8">{tag}<script src="main.js"></script>"#);
        let js = r#"let n = 0; const me = GetParentResourceName();
window.addEventListener('message', (e) => { n++; fetch('https://' + me + '/got', {method: 'POST', body: JSON.stringify({n, v: e.data.v})}); });"#;
        BTreeMap::from([
            ("index.html".into(), html.into_bytes()),
            ("main.js".into(), js.as_bytes().to_vec()),
        ])
    }
    fn has(log: &[String], line: &str) -> bool {
        log.iter().any(|l| l == line)
    }

    #[test]
    #[ignore = "requires the Windows Edge WebView2 runtime and a desktop session"]
    fn pages_load_on_use_unload_when_idle_and_reload() {
        let _game = window();
        let mut log = Vec::new();
        super::configure(Some(Duration::from_secs(5)), true);
        super::register("menu", "index.html", page("")).unwrap();
        super::register("hud", "index.html", page("")).unwrap();
        super::register(
            "pinned",
            "index.html",
            page(r#"<meta name="sixm-nui-persistent" content="true">"#),
        )
        .unwrap();
        // The helper comes up; unused pages are available but not loaded.
        run("helper", 20, &mut log, |_| super::page_ready("menu"));
        assert!(super::page_ready("hud"));
        run("persistent page loads at once", 20, &mut log, |l| {
            has(l, "ready pinned false")
        });
        assert!(
            !log.iter()
                .any(|l| l.contains("ready menu") || l.contains("ready hud")),
            "{log:?}"
        );

        // A menu: message then focus (an open); sent before load, delivered after.
        super::send("menu", json!({"v": 1})).unwrap();
        super::focus("menu", true, true).unwrap();
        assert!(
            super::captures_game_input(),
            "focus is held while the page loads"
        );
        run("menu loads and gets the message", 20, &mut log, |l| {
            has(l, r#"call menu got {"n":1,"v":1}"#)
        });
        assert!(has(&log, "ready menu false"));
        super::focus("menu", false, false).unwrap();
        super::send("menu", json!({"v": 2})).unwrap(); // the close
        // A HUD: told things while nobody has focus.
        super::send("hud", json!({"v": 1})).unwrap();
        run("hud", 20, &mut log, |l| {
            has(l, r#"call hud got {"n":1,"v":1}"#)
        });

        // Idle: the menu goes; the HUD (overlay) and the persistent page stay.
        run("menu unloads", 30, &mut log, |l| has(l, "unloaded menu"));
        assert!(
            super::page_ready("menu"),
            "an unloaded page is still available: {log:?}\n{}",
            super::status()
        );
        let quiet = Instant::now() + Duration::from_secs(7);
        run("hud and pinned stay", 10, &mut log, |_| {
            Instant::now() >= quiet
        });
        assert!(
            !has(&log, "unloaded hud") && !has(&log, "unloaded pinned"),
            "{log:?}"
        );

        // Used again: a fresh page, which says it was reloaded; its count restarts.
        super::focus("menu", true, true).unwrap();
        super::send("menu", json!({"v": 3})).unwrap();
        run("menu reloads", 20, &mut log, |l| {
            has(l, r#"call menu got {"n":1,"v":3}"#)
        });
        assert!(has(&log, "ready menu true"), "{log:?}");
        // Never unloaded while focused.
        let quiet = Instant::now() + Duration::from_secs(7);
        run("focused menu stays", 10, &mut log, |_| {
            Instant::now() >= quiet
        });
        assert_eq!(
            log.iter().filter(|l| *l == "unloaded menu").count(),
            1,
            "{log:?}"
        );
        super::focus("menu", false, false).unwrap();
        // SetNuiPersistent(true) keeps it from then on.
        super::set_persistent("menu", true).unwrap();
        let quiet = Instant::now() + Duration::from_secs(7);
        run("persistent menu stays", 10, &mut log, |_| {
            Instant::now() >= quiet
        });
        assert_eq!(
            log.iter().filter(|l| *l == "unloaded menu").count(),
            1,
            "{log:?}"
        );
        assert!(
            super::status().contains("Kept loaded: hud, menu, pinned"),
            "{}",
            super::status()
        );
        super::unmount("menu");
        super::unmount("hud");
        super::unmount("pinned");
        super::shutdown();
    }
}
