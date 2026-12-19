//! The interface drawn with egui into the game's frames (`crates/sixm-egui`):
//! the server browser and the name prompt, built here each tick from what
//! `menu` knows, and the keys, mouse and typed text they are given.
//!
//! `no-egui.txt` in the mod's data folder keeps it off: the browser is then
//! the one shown before (the page, or the panel of text).

pub mod browser;
pub mod console;
pub mod fade;
pub mod list;
pub mod panels;
pub mod plates;
pub mod race_hud;
pub mod settings;
pub mod store;

use std::sync::Mutex;

use larp_mod_api::{Mod, vk};
use sixm_egui::egui;

/// Virtual keys `larp_mod_api::vk` has no names for.
/// Shift and Ctrl, either side: larp reports the left and right keys, not
/// these (see [`either_down`]).
const SHIFT: u32 = 0x10;
const CONTROL: u32 = 0x11;
const PAGE_UP: u32 = 0x21;
const PAGE_DOWN: u32 = 0x22;
const LEFT_BUTTON: u32 = 0x01;
const RIGHT_BUTTON: u32 = 0x02;

/// The keys that go with Ctrl: copy, cut, paste and select all.
const SHORTCUTS: [u32; 4] = [b'C' as u32, b'X' as u32, b'V' as u32, b'A' as u32];

/// Which of the [`SHORTCUTS`] went down with Ctrl since `held` was seen;
/// `held` becomes `down`. A key held stays one press.
fn shortcuts_pressed(ctrl: bool, down: [bool; 4], held: &mut [bool; 4]) -> [bool; 4] {
    let pressed = std::array::from_fn(|i| ctrl && down[i] && !held[i]);
    *held = down;
    pressed
}

struct Ui {
    context: egui::Context,
    /// Typed since the last frame built (see [`typed`]).
    typed: String,
    /// The mouse buttons as last seen: left, right.
    held: [bool; 2],
    /// The [`SHORTCUTS`] keys as last seen.
    shortcuts_held: [bool; 4],
    /// Text that was cut and did not get to the clipboard: put back where it
    /// was in the next frame.
    put_back: Option<String>,
    said_error: bool,
    browser: browser::State,
    settings: settings::State,
    console: console::State,
    /// The resources' panels: left (`Surface::Menu`) and top right (`Surface::Hud`).
    panels: [Option<larp_mod_api::Panel>; 2],
    /// A frame was built this tick.
    drew: bool,
    /// Something is drawn (not hidden).
    shown: bool,
    /// The note that sixm is loaded: its key, and until when it shows.
    notice: Option<(String, std::time::Instant)>,
    /// The note was shown once (the runner's own text taken away).
    greeted: bool,
    /// Notifications shown now, oldest first.
    toasts: Vec<panels::Toast>,
    /// Other players' nameplates, nearest first, and when they were placed.
    plates: Vec<plates::Plate>,
    plates_at: Option<std::time::Instant>,
    /// The plates were placed again since they were last drawn.
    plates_new: bool,
    /// What the painter has now is the plates alone, drawn the quick way.
    plates_alone: bool,
    /// Each plate's picture, made once.
    pictures: plates::Pictures,
    /// The race's numbers in the game's look (`race.hud`).
    race_hud: Option<race_hud::RaceHud>,
    /// How dark the screen is from `screen.fade`, 0 to 1; set each tick.
    fade: f32,
    /// Captured NUI pages' textures, by page: the image's serial and its texture.
    nui: std::collections::BTreeMap<String, (u64, egui::TextureHandle)>,
}

impl Ui {
    /// The nameplates to draw: none once the game stopped placing them (off
    /// a server, or names hidden), as each lasts only until the next.
    fn plates(&self) -> &[plates::Plate] {
        if self.plates_fresh() {
            &self.plates
        } else {
            &[]
        }
    }
    fn plates_fresh(&self) -> bool {
        self.plates_at
            .is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(150))
    }
}

static UI: Mutex<Option<Ui>> = Mutex::new(None);

fn ui() -> std::sync::MutexGuard<'static, Option<Ui>> {
    UI.lock().unwrap_or_else(|e| e.into_inner())
}

/// The runner reads its settings toggle after its pad sweep. The caller
/// checks the game window is in front before asking for this one key.
#[cfg(windows)]
pub(crate) fn runner_toggle_down() -> bool {
    mouse::down(0x79) // F10
}

/// Hooks the game's frames, unless `no-egui.txt` says not to.
pub fn start(m: &Mod) {
    let dir = m.data_dir();
    if dir.join("no-egui.txt").exists() {
        return m.log("ui: no-egui.txt: the browser is the one shown before");
    }
    match sixm_egui::install() {
        Ok(()) => {
            clear_host_note_soon(m);
            let context = egui::Context::default();
            browser::style(&context);
            if let Err(e) = race_hud::load_font(&context) {
                m.log(&format!("ui: the race HUD's type: {e}; egui's own instead"));
            }
            *ui() = Some(Ui {
                context,
                typed: String::new(),
                held: [false; 2],
                shortcuts_held: [false; 4],
                put_back: None,
                said_error: false,
                browser: browser::State::load(&dir),
                settings: settings::State::load(&dir),
                console: console::State::default(),
                panels: [None, None],
                drew: false,
                shown: false,
                notice: None,
                greeted: false,
                toasts: Vec::new(),
                plates: Vec::new(),
                plates_at: None,
                plates_new: false,
                plates_alone: false,
                pictures: plates::Pictures::default(),
                race_hud: None,
                fade: 0.0,
                nui: Default::default(),
            });
            m.log("ui: the game's frames are hooked for egui");
        }
        Err(e) => m.log(&format!("ui: {e}; the browser is the one shown before")),
    }
}

/// Before the mod is unloaded: the frames are the game's alone again.
pub fn stop() {
    if let Some(clearing) = CLEARING.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = clearing.join();
    }
    mouse::stop();
    sixm_egui::uninstall();
    let old = ui().take();
    if let Some(mut previous) = old {
        previous.settings.unload();
    }
}

/// Whether the interface can be drawn: the frames are hooked, one has been
/// seen and nothing has failed.
pub fn usable(m: &Mod) -> bool {
    let mut held = ui();
    let Some(u) = held.as_mut() else { return false };
    let status = sixm_egui::status();
    if let Some(error) = &status.error {
        if !std::mem::replace(&mut u.said_error, true) {
            m.log(&format!("ui: {error}; the browser is the one shown before"));
        }
        return false;
    }
    status.hooked && status.size.is_some()
}

/// Text typed while the interface has the keys (from `menu::typed`).
pub fn typed(text: &str) {
    if let Some(u) = ui().as_mut() {
        u.typed.push_str(text);
        // Never more than a paste's worth waiting.
        if u.typed.len() > 4096 {
            u.typed.clear();
        }
    }
}

/// Draws nothing from the next frame on.
pub fn hide() {
    if let Some(u) = ui().as_mut() {
        u.shown = false;
        u.plates_alone = false;
    }
    sixm_egui::hide();
}

/// Shows a resource's panel with egui; false where egui is not drawing
/// (the runner shows it then).
pub fn show_panel(m: &Mod, surface: larp_mod_api::Surface, panel: &larp_mod_api::Panel) -> bool {
    if !usable(m) {
        return false;
    }
    if let Some(u) = ui().as_mut() {
        u.panels[surface as usize] = Some(panel.clone());
    }
    true
}

/// Other players' nameplates this frame, nearest first: whether egui draws
/// them (else the game's own rectangles do).
pub fn show_plates(m: &Mod, list: Vec<plates::Plate>) -> bool {
    if !usable(m) {
        return false;
    }
    if let Some(u) = ui().as_mut() {
        u.plates = list;
        u.plates_at = Some(std::time::Instant::now());
        u.plates_new = true;
    }
    true
}

/// Shows the race's numbers in the game's look, or takes them away: false
/// where egui is not drawing (show them another way).
pub fn show_race_hud(m: &Mod, hud: Option<race_hud::RaceHud>) -> bool {
    let shown = hud.is_some();
    if shown && !usable(m) {
        return false;
    }
    if let Some(u) = ui().as_mut() {
        u.race_hud = hud;
        return true;
    }
    !shown
}

/// Whether a fade can be drawn: egui is in use and has not failed. (A call
/// before the first frame is seen still counts: it is drawn from then on.)
pub fn can_fade() -> bool {
    ui().is_some() && sixm_egui::status().error.is_none()
}

/// Whether a fade is being drawn now: egui is in use, has not failed, and
/// has drawn a frame. A request taken before the first frame is not shown
/// until then, and none is once drawing failed.
pub fn fade_shown() -> bool {
    let status = sixm_egui::status();
    ui().is_some() && status.error.is_none() && status.drawn > 0
}

/// How dark the screen is from `screen.fade` from the next frame on, 0 clear
/// to 1 black. Set again each tick; 0 once nothing holds a fade.
pub fn set_fade(alpha: f32) {
    if let Some(u) = ui().as_mut() {
        u.fade = if alpha.is_finite() { alpha.clamp(0.0, 1.0) } else { 0.0 };
    }
}

pub fn hide_panel(surface: larp_mod_api::Surface) {
    if let Some(u) = ui().as_mut() {
        u.panels[surface as usize] = None;
    }
}

/// The thread that clears sixm_host's note, joined on unload.
static CLEARING: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);

/// Set in the game's environment once the host's note was cleared, so a
/// reload (whose host shows no note) leaves the left panel alone.
const HOST_NOTE_CLEARED: &str = "SIXM_HOST_NOTE_CLEARED";

/// sixm_host (p11.185 and before) puts a text note that sixm is loaded on
/// the runner's left panel just after it loads sixm, and leaves it there
/// through the whole loading screen, long before sixm's first tick. egui
/// shows its own note once the game runs (F8 does nothing before then), so
/// the host's goes at once: a few tries over the first two seconds, from a
/// thread of its own, as sixm loads before the host shows it.
fn clear_host_note_soon(m: &Mod) {
    if std::env::var_os(HOST_NOTE_CLEARED).is_some() {
        return;
    }
    // SAFETY: at load, on the thread loading the mods; no thread of sixm's
    // reads the environment now.
    unsafe { std::env::set_var(HOST_NOTE_CLEARED, "1") };
    let m = m.clone();
    let clearing = std::thread::spawn(move || {
        for wait in [50, 100, 250, 500, 1000] {
            std::thread::sleep(std::time::Duration::from_millis(wait));
            clear_host_banner(&m);
        }
    });
    *CLEARING.lock().unwrap_or_else(|e| e.into_inner()) = Some(clearing);
}

/// Takes away sixm_host's own text note that sixm is loaded. The host
/// puts it straight on the runner's left panel, not as a mod's panel, so a
/// mod's `hide_panel` alone leaves it: a blank panel of ours takes the
/// place, then goes.
fn clear_host_banner(m: &Mod) {
    let mut blank = larp_mod_api::Panel::new(4);
    blank.row(
        larp_mod_api::Band::Plain,
        [(0, " ".to_owned(), larp_mod_api::Tone::Dim)],
    );
    if m.show_panel(larp_mod_api::Surface::Menu, &blank) {
        m.hide_panel(larp_mod_api::Surface::Menu);
    }
}

/// Tells the player something for `ms` milliseconds: a card drawn with
/// egui, or the runner's text where egui does not draw.
pub fn notify(m: &Mod, text: &str, ms: u32) {
    if !usable(m) {
        return m.notify(text, ms);
    }
    if let Some(u) = ui().as_mut() {
        panels::add_toast(&mut u.toasts, text, ms);
    }
}

/// Whole wheel notches turned since the last tick, up positive.
pub fn take_wheel_notches() -> i32 {
    mouse::take_tick_wheel()
}

/// How long the note that sixm is loaded shows.
const NOTICE: std::time::Duration = std::time::Duration::from_secs(15);

/// After everything else in the tick: the resources' panels drawn when no
/// screen was, or nothing drawn when there is nothing to draw.
pub fn end_tick(m: &Mod) {
    forward_nui_input();
    // Once egui draws: the note that sixm is loaded, in its look (the
    // host's text one was taken away at load). Where egui failed, the
    // runner's text says it instead.
    let greeting = ui().as_ref().is_some_and(|u| !u.greeted);
    if greeting && sixm_egui::status().error.is_some() {
        if let Some(u) = ui().as_mut() {
            u.greeted = true;
        }
        let key = crate::keys::name(m, crate::keys::Action::Menu);
        m.notify(
            &format!("sixm is loaded - press {key} (on a laptop it may be Fn+{key})"),
            15_000,
        );
    }
    let greet = greeting && usable(m);
    if greet {
        let key = crate::keys::name(m, crate::keys::Action::Menu);
        if let Some(u) = ui().as_mut() {
            u.greeted = true;
            u.notice = Some((key, std::time::Instant::now() + NOTICE));
        }
    }
    let (drew, others, plates, plates_redrawn, shown) = {
        let mut held = ui();
        let Some(u) = held.as_mut() else { return };
        if u.notice
            .as_ref()
            .is_some_and(|(_, until)| std::time::Instant::now() >= *until)
        {
            u.notice = None;
        }
        let now = std::time::Instant::now();
        u.toasts.retain(|t| !t.over(now));
        (
            std::mem::take(&mut u.drew),
            u.panels.iter().any(Option::is_some)
                || u.notice.is_some()
                || crate::voice::badge()
                || crate::update::TEST_BUILD.is_some()
                || !u.toasts.is_empty()
                || u.race_hud.is_some()
                || u.fade > 0.0
                || crate::nui_frames::any(),
            !u.plates().is_empty(),
            u.plates_alone && !u.plates_new,
            u.shown,
        )
    };
    if drew {
        return;
    }
    // The plates alone: moved where the game last placed them, once a frame
    // of the game's (the scripts run more often), without a frame of egui's
    // while each plate's picture is made already.
    if plates && !others && usable(m) {
        if plates_redrawn {
            return;
        }
        let began = std::time::Instant::now();
        let quick = plates_alone();
        if !quick {
            frame(m, false, |_, _, _| {});
        }
        if let Some(u) = ui().as_mut() {
            u.drew = false;
            u.plates_alone = true;
        }
        // Drawn by frame() instead, it timed them itself.
        if quick {
            crate::nameplates::perf::drawn(began.elapsed(), crate::nameplates::perf::Drawn::Quick);
        }
        return;
    }
    if (others || plates) && usable(m) {
        frame(m, false, |_, _, _| {});
        if let Some(u) = ui().as_mut() {
            u.drew = false;
        }
    } else if shown {
        hide();
    }
}

/// Hands the painter the plates alone, a square each with its picture on
/// it: false where it cannot draw yet.
fn plates_alone() -> bool {
    let mut held = ui();
    let Some(u) = held.as_mut() else { return false };
    let Some(size) = sixm_egui::status().size else {
        return false;
    };
    let points = points_per_pixel(size, u.browser.size());
    let screen = egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(size.0 as f32 / points, size.1 as f32 / points),
    );
    let list = if u.plates_fresh() { &u.plates[..] } else { &[] };
    let (primitives, textures) = u.pictures.squares(list, screen, points);
    sixm_egui::submit(sixm_egui::Frame {
        primitives,
        textures,
        pixels_per_point: points,
    });
    u.shown = true;
    u.plates_new = false;
    true
}

/// A server joined: it goes first in the browser's history.
/// Favourites and history read again, after the F8 page changed them.
pub fn reload_store(m: &Mod) {
    if let Some(u) = ui().as_mut() {
        u.browser.reload(&m.data_dir());
    }
}

fn key(
    m: &Mod,
    events: &mut Vec<egui::Event>,
    modifiers: egui::Modifiers,
    virtual_key: u32,
    key: egui::Key,
) {
    if m.key_pressed(virtual_key) {
        for pressed in [true, false] {
            events.push(egui::Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            });
        }
    }
}

/// Whether [`SHIFT`] or [`CONTROL`] is held, by the left or the right key.
/// Not Ctrl while the right Alt is: Windows reports AltGr as both, and it
/// types characters (`@` on a German keyboard).
fn either_down(m: &Mod, virtual_key: u32) -> bool {
    held(virtual_key, |k| m.key_down(k))
}

fn held(virtual_key: u32, down: impl Fn(u32) -> bool) -> bool {
    const RIGHT_ALT: u32 = 0xA5;
    let left = 0xA0 + (virtual_key - SHIFT) * 2;
    !(virtual_key == CONTROL && down(RIGHT_ALT))
        && [virtual_key, left, left + 1].into_iter().any(down)
}

/// What the player did since the last frame, as egui takes it.
/// `screen`: a menu or the console has the keys (see [`frame`]).
///
/// With Ctrl and X the clipboard comes back too, held already: text is cut
/// only when there is a place for it, in the same frame, so what goes from
/// its box is what is put there. Another program may have the clipboard:
/// then nothing is cut.
fn input(
    m: &Mod,
    u: &mut Ui,
    size: (u32, u32),
    window: usize,
    points: f32,
    screen: bool,
) -> (egui::RawInput, Option<mouse::Clipboard>) {
    let mut events = Vec::new();
    // The keys as Windows has them too, where the game's runner does not
    // pass the mod a key (Ctrl and a letter, while text is typed). Not while
    // playing: the clipboard is nobody's business then.
    let in_front = screen && mouse::in_front(window);
    let ctrl = either_down(m, CONTROL) || (in_front && held(CONTROL, mouse::down));
    let modifiers = egui::Modifiers {
        ctrl,
        shift: either_down(m, SHIFT),
        command: ctrl,
        ..Default::default()
    };
    events.push(egui::Event::ModifiersChanged(modifiers));
    let down = SHORTCUTS.map(|k| m.key_down(k) || (in_front && mouse::down(k)));
    let [copy, cut, paste, all] = shortcuts_pressed(ctrl && in_front, down, &mut u.shortcuts_held);
    // Cut goes alone: the cursor stays where the text was, and there is one
    // use of the clipboard in a frame.
    let [copy, paste, all] = [copy, paste && !copy, all].map(|pressed| pressed && !cut);
    if let Some(text) = u.put_back.take() {
        events.push(egui::Event::Paste(text));
    }
    for ch in std::mem::take(&mut u.typed).chars() {
        let named = match ch {
            '\r' | '\n' => Some(egui::Key::Enter),
            '\u{8}' => Some(egui::Key::Backspace),
            '\u{1b}' => Some(egui::Key::Escape),
            '\t' => Some(egui::Key::Tab),
            _ => None,
        };
        match named {
            Some(key) => {
                for pressed in [true, false] {
                    events.push(egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers,
                    });
                }
            }
            None if !ch.is_control() && !modifiers.ctrl => {
                events.push(egui::Event::Text(ch.to_string()))
            }
            None => {}
        }
    }
    for (virtual_key, named) in [
        (vk::LEFT, egui::Key::ArrowLeft),
        (vk::RIGHT, egui::Key::ArrowRight),
        (vk::UP, egui::Key::ArrowUp),
        (vk::DOWN, egui::Key::ArrowDown),
        (vk::DELETE, egui::Key::Delete),
        (vk::HOME, egui::Key::Home),
        (vk::END, egui::Key::End),
        (PAGE_UP, egui::Key::PageUp),
        (PAGE_DOWN, egui::Key::PageDown),
    ] {
        key(m, &mut events, modifiers, virtual_key, named);
    }
    if copy {
        events.push(egui::Event::Copy);
    }
    // These two only with a text box to take from or to put into.
    let editing = u.context.text_edit_focused();
    let mut clipboard = None;
    if cut && editing {
        clipboard = mouse::Clipboard::open(window);
        if clipboard.is_some() {
            events.push(egui::Event::Cut);
        } else {
            m.log("the clipboard could not be used: nothing was cut");
        }
    }
    if paste
        && editing
        && let Some(text) = mouse::clipboard()
    {
        events.push(egui::Event::Paste(text));
    }
    if all {
        for pressed in [true, false] {
            events.push(egui::Event::Key {
                key: egui::Key::A,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            });
        }
    }
    if let Some((x, y)) = mouse::position(window, size) {
        let at = egui::pos2(x / points, y / points);
        events.push(egui::Event::PointerMoved(at));
        for (i, (virtual_key, button)) in [
            (LEFT_BUTTON, egui::PointerButton::Primary),
            (RIGHT_BUTTON, egui::PointerButton::Secondary),
        ]
        .into_iter()
        .enumerate()
        {
            let down = mouse::down(virtual_key);
            if down != u.held[i] {
                u.held[i] = down;
                events.push(egui::Event::PointerButton {
                    pos: at,
                    button,
                    pressed: down,
                    modifiers,
                });
            }
        }
        let wheel = mouse::take_wheel();
        if wheel != 0.0 {
            events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, wheel),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers,
            });
        }
    } else {
        events.push(egui::Event::PointerGone);
    }
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(size.0 as f32 / points, size.1 as f32 / points),
        )),
        time: Some(m.seconds()),
        events,
        focused: true,
        // Text is drawn at the screen's own pixels, so at 4K and at large
        // sizes the glyphs need room.
        max_texture_side: Some(8192),
        ..Default::default()
    };
    (raw, clipboard)
}

/// Pixels per point: the interface is laid out for a 1920 by 1080 screen
/// and drawn at the screen's own resolution, so it is as sharp at 1440 or
/// 2160 lines as at 1080. `percent` makes it larger or smaller, but never
/// so large that less than 1000 by 600 points fit.
fn points_per_pixel(size: (u32, u32), percent: u32) -> f32 {
    let (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
    let fit = (w / 1920.0).min(h / 1080.0);
    let most = (w / 1000.0).min(h / 600.0);
    (fit * percent as f32 / 100.0).min(most).max(0.5)
}

/// `ui size [percent]` from the console.
pub fn command(m: &Mod, what: Option<&str>, value: Option<&str>) -> Result<String, String> {
    match what {
        Some("size") => {
            let mut held = ui();
            let u = held
                .as_mut()
                .ok_or("ui: egui is not in use (no-egui.txt, or the frames could not be hooked)")?;
            if let Some(value) = value {
                let percent = value
                    .trim_end_matches('%')
                    .parse::<u32>()
                    .map_err(|_| "ui size <percent>, for example ui size 125")?;
                u.browser.set_size(&m.data_dir(), percent);
            }
            Ok(format!("ui size: {}%", u.browser.size()))
        }
        _ => Err("ui size [percent]".into()),
    }
}

/// The clipboard's text as one line, for a script's box (see
/// `resources::with_paste`). None when it holds no text or is in use.
pub(crate) fn clipboard() -> Option<String> {
    mouse::clipboard()
}

/// Text from the clipboard as one line: up to its end (a zero), line breaks
/// and tabs as spaces, nothing else that can't be seen.
fn one_line(wide: &[u16]) -> String {
    let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    let text = String::from_utf16_lossy(&wide[..end])
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    lines
        .join(" ")
        .trim_end()
        .chars()
        .map(|c| if c == '\t' { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{one_line, points_per_pixel, shortcuts_pressed};

    /// What our input relies on: one Cut gives the very text it takes, also
    /// when the selection changes in the same frame, and nothing else goes.
    #[test]
    fn what_is_cut_is_what_is_copied() {
        use sixm_egui::egui::{self, Event, Key, Modifiers, OutputCommand};
        let ctx = egui::Context::default();
        let mut text = "one two".to_owned();
        let run = |events: Vec<Event>, text: &mut String| {
            let raw = egui::RawInput {
                events,
                focused: true,
                ..Default::default()
            };
            let mut output = ctx.run_ui(raw, |ui| {
                ui.text_edit_singleline(text).request_focus();
            });
            output.textures_delta.clear();
            output
                .platform_output
                .commands
                .into_iter()
                .filter_map(|c| match c {
                    OutputCommand::CopyText(t) if !t.is_empty() => Some(t),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let press = |key, modifiers| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        run(Vec::new(), &mut text);
        assert!(ctx.text_edit_focused(), "a text box has the keys");
        // The last letter selected, cut, and all selected at once.
        let ctrl = Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        let copied = run(
            vec![
                press(Key::End, Modifiers::NONE),
                press(Key::ArrowLeft, Modifiers::SHIFT),
                Event::Cut,
                press(Key::A, ctrl),
            ],
            &mut text,
        );
        assert_eq!((copied, text.as_str()), (vec!["o".to_owned()], "one tw"));
        run(vec![press(Key::End, Modifiers::NONE)], &mut text);
        assert_eq!(text, "one tw", "nothing more goes in the next frame");
        // Cut, and the clipboard did not take it: put back where it was.
        let start = press(Key::Home, Modifiers::NONE);
        let word = press(Key::ArrowRight, Modifiers::SHIFT);
        let copied = run(vec![start, word, Event::Cut], &mut text);
        assert_eq!((copied.len(), text.as_str()), (1, "ne tw"));
        run(vec![Event::Paste(copied[0].clone())], &mut text);
        assert_eq!(text, "one tw");
    }

    #[test]
    fn pasted_lines_become_one() {
        let wide = |s: &str| s.encode_utf16().collect::<Vec<_>>();
        assert_eq!(
            one_line(&wide("connect\r\nhere\tnow\n")),
            "connect here now"
        );
        assert_eq!(one_line(&wide("to the end\0not this")), "to the end");
        assert_eq!(one_line(&wide("a\u{7}b\rc")), "ab c");
        assert_eq!(one_line(&[]), "");
    }

    #[test]
    fn a_place_in_the_window_is_found_in_a_frame_of_another_size() {
        use super::in_frame;
        let same = (1280, 720);
        assert_eq!(in_frame((640, 360), same, (1280, 720)), (640.0, 360.0));
        let (window, frame) = ((2560, 1440), (3840, 2160));
        assert_eq!(in_frame((1280, 720), window, frame), (1920.0, 1080.0));
        // A minimised window has no size.
        assert_eq!(in_frame((5, 6), (0, 0), frame), (5.0, 6.0));
    }

    #[test]
    fn a_shortcut_is_one_press_while_held_and_only_with_ctrl() {
        let mut held = [false; 4];
        // Ctrl and C: copy, once however long it is held.
        assert_eq!(
            shortcuts_pressed(true, [true, false, false, false], &mut held),
            [true, false, false, false]
        );
        assert_eq!(
            shortcuts_pressed(true, [true, false, false, false], &mut held),
            [false; 4]
        );
        // Let go, then Ctrl and V.
        shortcuts_pressed(true, [false; 4], &mut held);
        assert_eq!(
            shortcuts_pressed(true, [false, false, true, false], &mut held),
            [false, false, true, false]
        );
        // V without Ctrl is typed, not pasted.
        let mut held = [false; 4];
        assert_eq!(
            shortcuts_pressed(false, [false, false, true, false], &mut held),
            [false; 4]
        );
        // Ctrl pressed while V is already down: not a paste.
        assert_eq!(
            shortcuts_pressed(true, [false, false, true, false], &mut held),
            [false; 4]
        );
    }

    #[test]
    fn either_ctrl_is_ctrl_but_altgr_is_not() {
        use super::{CONTROL, SHIFT, held};
        let with = |keys: &'static [u32]| move |k| keys.contains(&k);
        assert!(
            held(CONTROL, with(&[0xA2]))
                && held(CONTROL, with(&[0xA3]))
                && held(CONTROL, with(&[0x11]))
        );
        assert!(held(SHIFT, with(&[0xA1])) && !held(SHIFT, with(&[0xA2])));
        assert!(!held(CONTROL, with(&[0xA2, 0xA5])), "AltGr");
    }

    #[test]
    fn the_interface_follows_the_resolution_and_the_size_chosen() {
        let near = |size, percent, want: f32| {
            let got = points_per_pixel(size, percent);
            assert!(
                (got - want).abs() < 1e-4,
                "{size:?} at {percent}%: {got}, not {want}"
            );
        };
        near((1920, 1080), 100, 1.0);
        near((2560, 1440), 100, 1440.0 / 1080.0);
        near((3840, 2160), 100, 2.0);
        near((1280, 720), 100, 720.0 / 1080.0);
        // Ultrawide: laid out by its height, not stretched.
        near((3440, 1440), 100, 1440.0 / 1080.0);
        near((1920, 1080), 150, 1.5);
        // Never so large it does not fit.
        near((1920, 1080), 250, 1.8);
        near((800, 600), 50, 0.5);
    }
}

/// Builds the browser for this frame from `view` and hands it to be drawn.
/// What the player asked for comes back.
pub fn browse(m: &Mod, view: &browser::View) -> Vec<browser::Action> {
    let mut actions = Vec::new();
    if let Some(u) = ui().as_mut() {
        u.notice = None;
    }
    frame(m, true, |ui, u, dir| {
        actions.clear();
        u.browser.show(ui, view, dir, &mut actions);
    });
    actions
}

/// Builds the key settings for this frame; what the player changed comes back.
pub fn settings(m: &Mod, view: &settings::View) -> Vec<settings::Action> {
    let mut actions = Vec::new();
    // A key being chosen is taken before anything else sees it.
    let chosen = with_settings(|s| s.waiting())
        .flatten()
        .and_then(|id| settings::pressed_key(m, id));
    frame(m, true, |ui, u, dir| {
        actions.clear();
        u.settings
            .show(ui, view, &mut u.browser, dir, chosen, &mut actions);
    });
    CHOOSING.store(
        with_settings(|s| s.waiting().is_some()).unwrap_or(false),
        std::sync::atomic::Ordering::Relaxed,
    );
    actions
}

/// Builds the console for this frame; a line to run comes back.
pub fn console(m: &Mod, view: &console::View) -> Vec<console::Action> {
    let mut actions = Vec::new();
    frame(m, true, |ui, u, _| {
        actions.clear();
        u.console.show(ui, view, &mut actions);
    });
    actions
}

/// Whether the settings are waiting for a key to bind: that key does
/// nothing else (it does not open or close anything).
pub fn choosing_key() -> bool {
    CHOOSING.load(std::sync::atomic::Ordering::Relaxed)
}

/// Leaves any key choice (the settings were closed).
pub fn stop_choosing() {
    CHOOSING.store(false, std::sync::atomic::Ordering::Relaxed);
    let _ = with_settings(settings::State::cancel);
}

static CHOOSING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn with_settings<R>(f: impl FnOnce(&mut settings::State) -> R) -> Option<R> {
    ui().as_mut().map(|u| f(&mut u.settings))
}

/// One frame of the interface: the size, the input, `build`, the cursor;
/// handed to be drawn.
/// `build` may run more than once in a frame (egui asks for another pass):
/// it starts from nothing each time.
/// With `screen` (a menu or the console, which has the keys) the size keys
/// work and a pointer is drawn where the system shows none; without, only
/// the panels are.
/// Captured NUI pages get what was recorded for them since the last tick,
/// whether anything is drawn or not.
fn forward_nui_input() {
    crate::nui_input::flush(|| {
        let status = sixm_egui::status();
        let client = mouse::client(status.window);
        let size = status
            .size
            .unwrap_or((client.0.max(0) as u32, client.1.max(0) as u32));
        let pointer = mouse::position(status.window, size).map(|(x, y)| (x as i32, y as i32));
        (pointer, client, size)
    });
}

fn frame(m: &Mod, screen: bool, mut build: impl FnMut(&mut egui::Ui, &mut Ui, &std::path::Path)) {
    let mut held = ui();
    let Some(u) = held.as_mut() else { return };
    let status = sixm_egui::status();
    let Some(size) = status.size else { return };
    // Ctrl and + or - (or 0 for the default) change the size while it is shown.
    if screen && either_down(m, CONTROL) {
        let now = u.browser.size();
        let wanted = if m.key_pressed(0xBB) || m.key_pressed(0x6B) {
            store::step_size(now, true)
        } else if m.key_pressed(0xBD) || m.key_pressed(0x6D) {
            store::step_size(now, false)
        } else if m.key_pressed(b'0' as u32) || m.key_pressed(0x60) {
            100
        } else {
            now
        };
        if wanted != now {
            u.browser.set_size(&m.data_dir(), wanted);
        }
    }
    let points = points_per_pixel(size, u.browser.size());
    mouse::start(status.window);
    crate::quit::window_is(status.window);
    let nui_pointer = crate::nui_input::pointer();
    let (raw, mut clipboard) = input(m, u, size, status.window, points, screen);
    let context = u.context.clone();
    context.set_pixels_per_point(points);
    let dir = m.data_dir();
    #[cfg(windows)]
    let badge = crate::voice::badge();
    let whole = egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(size.0 as f32 / points, size.1 as f32 / points),
    );
    let shots = crate::nui_frames::all();
    u.nui
        .retain(|name, _| shots.iter().any(|shot| shot.0 == *name));
    for (name, serial, _, image) in &shots {
        if u.nui.get(name).map(|(s, _)| *s) == Some(*serial) {
            continue;
        }
        if let Some((s, texture)) = u.nui.get_mut(name) {
            // Only what changed since the last upload: a whole screen's
            // image each time made every such frame slow, and the uneven
            // frame times flickered variable refresh rate screens.
            match crate::nui_frames::since(name, *s, *serial) {
                Some(None) => {}
                Some(Some(area)) if texture.resolution() == image.resolution() => texture.set_partial(
                    [area[0], area[1]],
                    crate::nui_frames::part(image, area),
                    egui::TextureOptions::LINEAR,
                ),
                _ => texture.set(image.clone(), egui::TextureOptions::LINEAR),
            }
            *s = *serial;
        } else {
            let [w, h] = image.resolution();
            m.log(&format!("nui capture: {name} shown, {w}x{h} pixels"));
            let texture = context.load_texture(
                format!("nui-{name}"),
                image.clone(),
                egui::TextureOptions::LINEAR,
            );
            u.nui.insert(name.clone(), (*serial, texture));
        }
    }
    // In the order drawn, each where its view lies.
    let nui: Vec<_> = shots
        .iter()
        .filter_map(|(name, _, at, _)| {
            let (_, texture) = u.nui.get(name)?;
            Some((texture.id(), texture.resolution(), *at))
        })
        .collect();
    let output = context.run_ui(raw, |ui| {
        // First, so everything else is drawn over it: a menu or the console
        // stays readable on a black screen.
        fade::paint(ui, whole, u.fade);
        // Captured NUI pages lie under everything egui draws.
        let painter = ui.ctx().layer_painter(egui::LayerId::new(
            egui::Order::Background,
            egui::Id::unique("sixm-nui"),
        ));
        let points = ui.ctx().pixels_per_point();
        for (texture, [w, h], (x, y)) in &nui {
            let rect = egui::Rect::from_min_size(
                egui::pos2(*x as f32 / points, *y as f32 / points),
                egui::vec2(*w as f32 / points, *h as f32 / points),
            );
            let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            painter.image(*texture, rect, uv, egui::Color32::WHITE);
        }
        for (i, surface) in [larp_mod_api::Surface::Menu, larp_mod_api::Surface::Hud]
            .into_iter()
            .enumerate()
        {
            if let Some(panel) = &u.panels[i] {
                panels::paint(ui, surface, panel);
            }
        }
        // Not over a page or the console.
        if !screen && let Some(hud) = &u.race_hud {
            race_hud::paint(ui, hud);
        }
        if let Some((key, until)) = &u.notice {
            let left = until.saturating_duration_since(std::time::Instant::now());
            panels::notice(ui, key, (left.as_secs_f32() / 1.5).min(1.0));
        }
        build(ui, u, &dir);
        panels::toasts(ui, &u.toasts);
        #[cfg(windows)]
        if badge {
            let painter = ui.ctx().layer_painter(egui::LayerId::new(
                egui::Order::Tooltip, egui::Id::new("sixm_hot_mic")));
            let sending = crate::voice::transmitting();
            let at = ui.max_rect().right_top() + egui::vec2(-14.0, 12.0);
            let rect = egui::Rect::from_min_size(at - egui::vec2(172.0,0.0), egui::vec2(172.0,28.0));
            painter.rect_filled(rect, 5.0, egui::Color32::from_gray(20));
            painter.text(rect.center(), egui::Align2::CENTER_CENTER,
                if sending { "HOT MIC · SENDING" } else { "HOT MIC" },
                egui::FontId::proportional(15.0),
                if sending { egui::Color32::LIGHT_GREEN } else { egui::Color32::YELLOW });
        }
        // A test build says so in every frame, screenshots included.
        if let Some(test) = crate::update::test_label() {
            let painter = ui.ctx().layer_painter(egui::LayerId::new(
                egui::Order::Tooltip, egui::Id::new("sixm_test_build")));
            let font = egui::FontId::proportional(14.0);
            let size = painter.layout_no_wrap(test.clone(), font.clone(), egui::Color32::BLACK).size();
            let at = ui.max_rect().left_bottom() + egui::vec2(12.0, -12.0 - size.y - 8.0);
            let rect = egui::Rect::from_min_size(at, size + egui::vec2(16.0, 8.0));
            painter.rect_filled(rect, 4.0, egui::Color32::from_rgba_unmultiplied(20, 20, 20, 200));
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, test, font, egui::Color32::from_rgb(255, 196, 0));
        }
        // Never two: the runner shows the system's own whenever it lets the
        // mouse go, and hides it while it looks around with it.
        if (screen || nui_pointer) && !mouse::system_pointer_shown() {
            browser::cursor(ui);
        }
    });
    u.drew = true;
    u.shown = true;
    u.plates_alone = false;
    if !screen {
        u.plates_new = false;
    }
    // What was copied or cut goes to Windows' clipboard.
    for command in &output.platform_output.commands {
        if let egui::OutputCommand::CopyText(text) = command
            && !text.is_empty()
        {
            let cut = clipboard.is_some();
            let held = clipboard
                .take()
                .or_else(|| mouse::Clipboard::open(status.window));
            if !held.is_some_and(|c| c.put(text)) {
                m.log("the clipboard could not be used: nothing was copied");
                if cut {
                    u.put_back = Some(text.clone());
                }
            }
        }
    }
    drop(clipboard);
    let mut primitives = context.tessellate(output.shapes, output.pixels_per_point);
    let mut textures = output.textures_delta;
    // The names under everything else; not with a page open, where they
    // would lie over its text.
    if !screen {
        let list = if u.plates_fresh() { &u.plates[..] } else { &[] };
        let began = std::time::Instant::now();
        let (names, theirs) = u.pictures.squares(list, whole, points);
        primitives.splice(0..0, names);
        textures.append(theirs);
        if !list.is_empty() {
            // Drawn with the menus' egui (or where the plates alone could not
            // be): only the plates' part of the frame.
            crate::nameplates::perf::drawn(began.elapsed(), crate::nameplates::perf::Drawn::Egui);
        }
    }
    sixm_egui::submit(sixm_egui::Frame {
        primitives,
        textures,
        pixels_per_point: output.pixels_per_point,
    });
    #[cfg(windows)]
    if badge { crate::voice::submitted(sixm_egui::status().drawn); }
}

/// Where in a frame of `frame` pixels a place in a window of `client` pixels
/// is: the frame is stretched over the window, so both need not be the same.
fn in_frame(at: (i32, i32), client: (i32, i32), frame: (u32, u32)) -> (f32, f32) {
    let along = |at: i32, client: i32, frame: u32| {
        if client > 0 {
            at as f32 * frame as f32 / client as f32
        } else {
            at as f32
        }
    };
    (
        along(at.0, client.0, frame.0),
        along(at.1, client.1, frame.1),
    )
}

/// The mouse and the clipboard, read from Windows.
#[cfg(windows)]
mod mouse {
    use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, OpenClipboard,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CURSOR_SHOWING, CURSORINFO, CallNextHookEx, GetClientRect, GetCursorInfo, GetCursorPos,
        GetForegroundWindow, GetWindowThreadProcessId, MSG, SetWindowsHookExW, UnhookWindowsHookEx,
        WH_GETMESSAGE, WM_MOUSEWHEEL,
    };

    /// Wheel turns since last taken, in 120ths of a notch.
    static WHEEL: AtomicI32 = AtomicI32::new(0);
    /// The same, for the resources (a chat box scrolled): taken each tick.
    static TICK_WHEEL: AtomicI32 = AtomicI32::new(0);
    static HOOK: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "system" fn message(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        // SAFETY: a WH_GETMESSAGE hook: `lparam` is the message read.
        unsafe {
            if code >= 0 && wparam == 1 {
                let msg = &*(lparam as *const MSG);
                if msg.message == WM_MOUSEWHEEL {
                    let turn = i32::from((msg.wParam >> 16) as i16);
                    WHEEL.fetch_add(turn, Ordering::Relaxed);
                    TICK_WHEEL.fetch_add(turn, Ordering::Relaxed);
                }
            }
            CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
        }
    }

    /// Listens for the wheel among the messages of the game window's
    /// thread, once. Where that fails the wheel is not heard, and the bars
    /// are dragged.
    pub fn start(window: usize) {
        if window == 0 || HOOK.load(Ordering::Acquire) != 0 {
            return;
        }
        // SAFETY: a hook on a thread of this process, taken off in `stop`.
        unsafe {
            let mut process = 0;
            let thread = GetWindowThreadProcessId(window as HWND, &mut process);
            if thread == 0 || process != GetCurrentProcessId() {
                return;
            }
            let hook =
                SetWindowsHookExW(WH_GETMESSAGE, Some(message), std::ptr::null_mut(), thread);
            // A hook not set is not asked for again.
            HOOK.store(
                if hook.is_null() { 1 } else { hook as usize },
                Ordering::Release,
            );
        }
    }

    pub fn stop() {
        let hook = HOOK.swap(0, Ordering::AcqRel);
        if hook > 1 {
            // SAFETY: the hook `start` set.
            unsafe { UnhookWindowsHookEx(hook as _) };
        }
    }

    /// Notches the wheel turned since last asked, up positive.
    pub fn take_wheel() -> f32 {
        WHEEL.swap(0, Ordering::Relaxed) as f32 / 120.0
    }

    /// Whole notches turned since the last tick, up positive (part of one
    /// is kept for the next).
    pub fn take_tick_wheel() -> i32 {
        let turned = TICK_WHEEL.load(Ordering::Relaxed);
        let notches = turned / 120;
        TICK_WHEEL.fetch_sub(notches * 120, Ordering::Relaxed);
        notches
    }

    /// Whether Windows shows its own pointer now. It does not while its
    /// count of hides is below zero (`ShowCursor`), and neither where a
    /// window set no shape for it (`SetCursor(NULL)`).
    pub fn system_pointer_shown() -> bool {
        // SAFETY: a plain query into a struct of the size given.
        unsafe {
            let mut info: CURSORINFO = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<CURSORINFO>() as u32;
            GetCursorInfo(&mut info) != 0
                && info.flags & CURSOR_SHOWING != 0
                && !info.hCursor.is_null()
        }
    }

    /// The size of the window's client area.
    pub fn client(window: usize) -> (i32, i32) {
        // SAFETY: a plain query on the game's window.
        unsafe {
            let mut client: RECT = std::mem::zeroed();
            GetClientRect(window as HWND, &mut client);
            (client.right, client.bottom)
        }
    }

    /// Where the pointer is in the game's frame of `frame` pixels, while
    /// the game's window is in front.
    pub fn position(window: usize, frame: (u32, u32)) -> Option<(f32, f32)> {
        let window = window as HWND;
        // SAFETY: plain queries on the game's window.
        unsafe {
            if window.is_null() || GetForegroundWindow() != window {
                return None;
            }
            let mut at = POINT { x: 0, y: 0 };
            if GetCursorPos(&mut at) == 0 || ScreenToClient(window, &mut at) == 0 {
                return None;
            }
            let mut client: RECT = std::mem::zeroed();
            GetClientRect(window, &mut client);
            Some(super::in_frame(
                (at.x, at.y),
                (client.right, client.bottom),
                frame,
            ))
        }
    }

    /// Whether the game's window is the one in front.
    pub fn in_front(window: usize) -> bool {
        // SAFETY: a plain query.
        window != 0 && unsafe { GetForegroundWindow() } == window as HWND
    }

    /// The clipboard, open for our window: nobody else can use it until this
    /// is dropped. Without a window Windows has no owner for the text and
    /// may refuse it after the old one is gone.
    pub struct Clipboard(());

    impl Clipboard {
        pub fn open(window: usize) -> Option<Clipboard> {
            // SAFETY: a plain call; closed when dropped, on the same thread.
            let open = window != 0 && unsafe { OpenClipboard(window as HWND) } != 0;
            // Made only when it is open: dropping it closes it.
            open.then(|| Clipboard(()))
        }

        /// Puts `text` (its first million characters) on it. Whether it went.
        pub fn put(self, text: &str) -> bool {
            use windows_sys::Win32::Foundation::GlobalFree;
            use windows_sys::Win32::System::DataExchange::{EmptyClipboard, SetClipboardData};
            use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc};
            const CF_UNICODETEXT: u32 = 13;
            let mut wide: Vec<u16> = Vec::new();
            for c in text.chars().take(1_000_000) {
                wide.extend_from_slice(c.encode_utf16(&mut [0; 2]));
            }
            wide.push(0);
            // SAFETY: memory of `wide`'s size, filled before the old text
            // goes. Windows owns it once it is on the clipboard, else it is
            // freed.
            unsafe {
                let memory = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2);
                if memory.is_null() {
                    return false;
                }
                let at = GlobalLock(memory) as *mut u16;
                let mut put = false;
                if !at.is_null() {
                    std::ptr::copy_nonoverlapping(wide.as_ptr(), at, wide.len());
                    GlobalUnlock(memory);
                    put = EmptyClipboard() != 0
                        && !SetClipboardData(CF_UNICODETEXT, memory).is_null();
                }
                if !put {
                    GlobalFree(memory);
                }
                put
            }
        }
    }

    impl Drop for Clipboard {
        fn drop(&mut self) {
            // SAFETY: opened by `open`.
            unsafe { CloseClipboard() };
        }
    }

    pub fn down(virtual_key: u32) -> bool {
        // SAFETY: a plain query.
        unsafe { GetAsyncKeyState(virtual_key as i32) < 0 }
    }

    /// The text on the clipboard, at most 512 characters of it.
    pub fn clipboard() -> Option<String> {
        const CF_UNICODETEXT: u32 = 13;
        // SAFETY: the clipboard opened, read and closed here, and no more
        // read than Windows says the text's memory has.
        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return None;
            }
            let handle = GetClipboardData(CF_UNICODETEXT);
            let mut text = None;
            if !handle.is_null() {
                let at = GlobalLock(handle) as *const u16;
                if !at.is_null() {
                    let len = (GlobalSize(handle) / 2).min(512);
                    text = Some(super::one_line(std::slice::from_raw_parts(at, len)));
                    GlobalUnlock(handle);
                }
            }
            CloseClipboard();
            text
        }
    }
}

#[cfg(not(windows))]
mod mouse {
    pub fn start(_: usize) {}
    pub fn stop() {}
    pub fn take_wheel() -> f32 {
        0.0
    }
    pub fn take_tick_wheel() -> i32 {
        0
    }
    pub fn system_pointer_shown() -> bool {
        false
    }
    pub fn client(_: usize) -> (i32, i32) {
        (0, 0)
    }
    pub fn position(_: usize, _: (u32, u32)) -> Option<(f32, f32)> {
        None
    }
    pub fn down(_: u32) -> bool {
        false
    }
    pub fn in_front(_: usize) -> bool {
        false
    }
    pub fn clipboard() -> Option<String> {
        None
    }
    pub struct Clipboard(());
    impl Clipboard {
        pub fn open(_: usize) -> Option<Clipboard> {
            None
        }
        pub fn put(self, _: &str) -> bool {
            false
        }
    }
}
