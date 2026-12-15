//! Player-owned SixM bindings. The server never receives or writes them.
use std::{
    fs,
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
};

use larp_mod_api::{Mod, pad, vk};

use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Menu,
    Console,
    Ride,
    Spawn,
    Chat,
    CommandChat,
    Roster,
    Talk,
    Up,
    Down,
    Left,
    Right,
    Accept,
    Back,
    Secondary,
    Tertiary,
    PageUp,
    PageDown,
    HotMic,
    VoiceMap,
}
use Action::*;

const N: usize = 20;
const ACTIONS: [(Action, &str, &str, u32, u32); N] = [
    (
        Menu,
        "menu",
        "Server browser",
        vk::F8,
        pad::RIGHT_SHOULDER | pad::UP,
    ),
    (Console, "console", "SixM console", vk::F9, 0),
    (
        Ride,
        "ride",
        "Enter passenger seat",
        b'H' as u32,
        pad::RIGHT_SHOULDER | pad::RIGHT,
    ),
    (
        Spawn,
        "spawn",
        "Spawn menu",
        vk::F1 + 2,
        pad::LEFT_SHOULDER | pad::LEFT,
    ),
    (
        Chat,
        "chat",
        "Open chat",
        b'T' as u32,
        pad::LEFT_SHOULDER | pad::RIGHT,
    ),
    (CommandChat, "command_chat", "Open chat with /", 0xBF, 0),
    (
        Roster,
        "roster",
        "Player list",
        0xC0,
        pad::RIGHT_SHOULDER | pad::DOWN,
    ),
    (Talk, "talk", "Proximity chat (hold to talk)", b'N' as u32, 0),
    (Up, "up", "Move up", vk::UP, pad::UP),
    (Down, "down", "Move down", vk::DOWN, pad::DOWN),
    (Left, "left", "Move left", vk::LEFT, pad::LEFT),
    (Right, "right", "Move right", vk::RIGHT, pad::RIGHT),
    (Accept, "accept", "Select / confirm", vk::ENTER, pad::A),
    (Back, "back", "Back / close", vk::ESCAPE, pad::B),
    (
        Secondary,
        "secondary",
        "Secondary action",
        b'R' as u32,
        pad::X,
    ),
    (Tertiary, "tertiary", "Third action", b'M' as u32, pad::Y),
    (PageUp, "page_up", "Previous page / tab", vk::PAGE_UP, pad::LEFT_SHOULDER),
    (PageDown, "page_down", "Next page / tab", vk::PAGE_DOWN, pad::RIGHT_SHOULDER),
    (HotMic, "hotmic", "Hot mic on / off", 0, 0),
    (VoiceMap, "voicemap", "Voice range map", vk::F11, 0),
];
const KEYS: &[(&str, u32)] = &[
    ("Enter", vk::ENTER),
    ("Escape", vk::ESCAPE),
    ("Space", vk::SPACE),
    ("Tab", vk::TAB),
    ("Backspace", vk::BACK),
    ("Up", vk::UP),
    ("Down", vk::DOWN),
    ("Left", vk::LEFT),
    ("Right", vk::RIGHT),
    ("Page Up", vk::PAGE_UP),
    ("Page Down", vk::PAGE_DOWN),
    ("Home", vk::HOME),
    ("End", vk::END),
    ("Insert", vk::INSERT),
    ("Delete", vk::DELETE),
    ("/", 0xBF),
    ("Backtick", 0xC0),
    ("-", 0xBD),
    ("=", 0xBB),
    ("[", 0xDB),
    ("]", 0xDD),
    ("Backslash", 0xDC),
    (";", 0xBA),
    ("Apostrophe", 0xDE),
    (",", 0xBC),
    (".", 0xBE),
];
/// Keys only a held action can have: they type nothing, and some (the mouse's)
/// never come as a key press from larp.
const HOLD_KEYS: &[(&str, u32)] = &[
    ("Mouse 4", 0x05),
    ("Mouse 5", 0x06),
    ("Middle Mouse", 0x04),
    ("Caps Lock", 0x14),
    ("Left Alt", 0xA4),
    ("Right Alt", 0xA5),
    ("Left Ctrl", vk::CTRL),
    ("Right Ctrl", 0xA3),
    ("Left Shift", vk::SHIFT),
    ("Right Shift", 0xA1),
];
const BUTTONS: &[(&str, u32)] = &[
    ("A", pad::A),
    ("B", pad::B),
    ("X", pad::X),
    ("Y", pad::Y),
    ("D-pad Up", pad::UP),
    ("D-pad Down", pad::DOWN),
    ("D-pad Left", pad::LEFT),
    ("D-pad Right", pad::RIGHT),
    ("LB", pad::LEFT_SHOULDER),
    ("RB", pad::RIGHT_SHOULDER),
    ("LS click", pad::LEFT_STICK),
    ("RS click", pad::RIGHT_STICK),
];
const MODS: u32 = pad::LEFT_SHOULDER | pad::RIGHT_SHOULDER;

#[derive(Clone, Copy)]

struct Binding {
    key: u32,
    pad: u32,
}
type Profile = [Binding; N];
static BOUND: Mutex<Option<Profile>> = Mutex::new(None);
static EPOCH: AtomicU64 = AtomicU64::new(0);
/// The pad shortcuts made of a modifier and a button, for the runner's pad
/// reads to see (they run on its threads, without a `Mod`). Only those of
/// shortcuts, not of the menu's own controls: while those work, sixm holds
/// all of the input anyway.
static CHORDS: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];
/// When each action was last asked for ([`pad_pressed`]), in milliseconds
/// since [`clock`] began; 0 never. Those asking ask only when the action can
/// run (the player list only while a resource shows it, the ride only while
/// sixm does not hold the input), and every tick while it can.
static ASKED: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
/// How long after it was last asked for a shortcut still counts as live:
/// several ticks, so the runner's reads between two ticks see it.
const LIVE_MS: u64 = 250;

fn clock() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    // From 1, so 0 can mean never.
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64 + 1
}

fn publish(p: &Profile) {
    for (i, (chord, b)) in CHORDS.iter().zip(p).enumerate() {
        let shortcut = !modal(ACTIONS[i].0) && is_chord(b.pad);
        chord.store(if shortcut { b.pad } else { 0 }, Ordering::Relaxed);
    }
}

/// Whether an action last asked for at `asked` is live at `now`.
fn live(asked: u64, now: u64) -> bool {
    asked != 0 && now.saturating_sub(asked) <= LIVE_MS
}

/// The buttons of `chords` that the game is not to see with `held` down: a
/// shortcut's button while exactly its modifiers are held, as when pressing
/// it runs the shortcut ([`pad_matches`]), so it opens sixm's menu and not
/// the game's phone as well.
fn kept(chords: impl Iterator<Item = u32>, held: u32) -> u32 {
    chords.filter(|&c| c != 0 && held & MODS == c & MODS).fold(0, |kept, c| kept | (c & !MODS))
}

/// Which pad a read is of: each has its own [`GAME_HELD`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadId {
    /// An XInput slot.
    Xinput(u32),
    /// An SDL pad, by the runner's pointer to it.
    Sdl(usize),
}

/// Per pad, the shortcut buttons the game saw go down and that are still
/// held: they stay the game's when a modifier comes after. Holding D-pad Left
/// (the radio wheel) and then pressing LB (the next station) is not the spawn
/// menu, and keeping Left then would let go of it for the game and close the
/// wheel. Only pads holding some are listed, so the list stays short.
static GAME_HELD: Mutex<Vec<(PadId, u32)>> = Mutex::new(Vec::new());

/// [`kept_after`] for `pad`, with its entry in `list` brought up to date.
fn kept_for(list: &mut Vec<(PadId, u32)>, pad: PadId, wanted: u32, held: u32, seen: u32) -> u32 {
    let at = list.iter().position(|e| e.0 == pad);
    let (kept, theirs) = kept_after(wanted, held, seen, at.map_or(0, |i| list[i].1));
    match (at, theirs) {
        (Some(i), 0) => {
            list.swap_remove(i);
        }
        (Some(i), t) => list[i].1 = t,
        (None, 0) => {}
        (None, t) => list.push((pad, t)),
    }
    kept
}

/// Of the buttons [`kept`] would keep (`wanted`), those still kept with
/// `held` down, and the buttons the game holds after this read (`theirs`
/// before it). `seen`: the buttons whose state this read knows.
fn kept_after(wanted: u32, held: u32, seen: u32, theirs: u32) -> (u32, u32) {
    let down = held & seen & !MODS;
    let theirs = theirs & !seen | down & (theirs | !wanted);
    (wanted & !theirs, theirs)
}

/// The buttons the game is not to see now, with `held` down ([`kept`]): of
/// the shortcuts live now, and not those the game had before their modifier
/// ([`GAME_HELD`]). `seen`: the buttons of `pad` whose state `held` gives.
pub fn kept_from_game(pad: PadId, held: u32, seen: u32) -> u32 {
    let wanted = if held & MODS == 0 {
        0
    } else {
        let now = clock();
        let live = CHORDS
            .iter()
            .zip(&ASKED)
            .filter(|(_, asked)| live(asked.load(Ordering::Relaxed), now))
            .map(|(c, _)| c.load(Ordering::Relaxed));
        kept(live, held)
    };
    let mut list = GAME_HELD.lock().unwrap_or_else(|e| e.into_inner());
    kept_for(&mut list, pad, wanted, held, seen)
}
pub fn epoch() -> u64 {
    EPOCH.load(Ordering::Relaxed)
}

fn defaults() -> Profile {
    ACTIONS.map(|(_, _, _, key, pad)| Binding { key, pad })
}
fn index(id: &str) -> Option<Action> {
    ACTIONS.iter().find(|r| r.1 == id).map(|r| r.0)
}
fn modal(action: Action) -> bool {
    (Up as usize..=PageDown as usize).contains(&(action as usize))
}

fn code(name: &str) -> Option<u32> {
    let n = name.trim();
    if let Some(f) = n
        .to_ascii_uppercase()
        .strip_prefix('F')
        .and_then(|v| v.parse::<u32>().ok())
    {
        return (1..=12).contains(&f).then(|| vk::F1 + f - 1);
    }
    let bytes = n.as_bytes();
    if bytes.len() == 1 && bytes[0].is_ascii_alphanumeric() {
        return Some(u32::from(bytes[0].to_ascii_uppercase()));
    }
    // `mouse4` as well as `Mouse 4`: the console splits its line at spaces.
    let plain = |s: &str| s.replace(' ', "").to_ascii_lowercase();
    KEYS.iter()
        .chain(HOLD_KEYS)
        .find(|r| plain(r.0) == plain(n))
        .map(|r| r.1)
}
fn name_of(k: u32) -> String {
    if k == 0 {
        return "Unbound".into();
    }
    if (vk::F1..=vk::F12).contains(&k) {
        return format!("F{}", k - vk::F1 + 1);
    }
    KEYS.iter().chain(HOLD_KEYS).find(|r| r.1 == k).map_or_else(
        || char::from_u32(k).unwrap_or('?').to_string(),
        |r| r.0.into(),
    )
}
fn key_ok(k: u32) -> bool {
    k == 0
        || (vk::F1..=vk::F12).contains(&k)
        || (48..=57).contains(&k)
        || (65..=90).contains(&k)
        || KEYS.iter().any(|r| r.1 == k)
}
fn hold_key(k: u32) -> bool {
    HOLD_KEYS.iter().any(|r| r.1 == k)
}
/// Whether the action `id` can have the key `k` at all.
pub fn takes(id: &str, k: u32) -> bool {
    key_ok(k) || holds(id) && hold_key(k)
}
/// Whether the action `id` is held, so it can have a mouse button.
fn holds(id: &str) -> bool {
    index(id) == Some(Talk)
}
/// The mouse buttons held that the action `id` can have: larp reports none.
pub fn mouse_held(id: &str) -> Option<u32> {
    (0x04..=0x06).find(|&k| holds(id) && mouse_down(k))
}
pub fn pad_primary(bits: u32) -> u32 {
    let non_modifier = bits & !MODS;
    if non_modifier == 0 {
        bits
    } else {
        non_modifier
    }
}
fn pad_ok(bits: u32) -> bool {
    let primary = pad_primary(bits);
    (bits == 0 || BUTTONS.iter().any(|r| r.1 == primary))
        && (bits & !primary & !MODS) == 0
        && (bits & !primary).count_ones() <= 1
}
fn pad_label(bits: u32) -> String {
    if bits == 0 {
        return "Unbound".into();
    }
    let primary = pad_primary(bits);
    let prefix = match bits & !primary {
        pad::LEFT_SHOULDER => "LB + ",
        pad::RIGHT_SHOULDER => "RB + ",
        _ => "",
    };
    format!(
        "{prefix}{}",
        BUTTONS.iter().find(|r| r.1 == primary).map_or("?", |r| r.0)
    )
}
/// Whether one key can't do both: a shortcut and a menu control may share it,
/// but the server browser's and the console's keys work inside menus too.
fn clash(a: Action, b: Action) -> bool {
    modal(a) == modal(b) || [a, b].iter().any(|x| matches!(x, Menu | Console))
}
fn validate(p: &Profile) -> Result<(), String> {
    for (i, (action, _, label, _, _)) in ACTIONS.iter().enumerate() {
        let b = p[i];
        if !(key_ok(b.key) || *action == Talk && hold_key(b.key)) || !pad_ok(b.pad) {
            return Err(format!("{label}: unsupported key or controller binding."));
        }
        if matches!(action, Menu | Console)
            && b.key != 0
            && !(vk::F1..=vk::F12).contains(&b.key)
            && ![vk::HOME, vk::END, vk::INSERT, vk::DELETE].contains(&b.key)
        {
            return Err(format!("{label}: use F1–F12, Home, End, Insert or Delete."));
        }
        if matches!(
            action,
            Up | Down | Left | Right | Accept | Back | PageUp | PageDown
        ) && (b.key == vk::SPACE
            || (48..=57).contains(&b.key)
            || (65..=90).contains(&b.key)
            || b.key >= 0xBA)
        {
            return Err(format!(
                "{label}: choose a key that does not type a character."
            ));
        }
        if matches!(action, Menu | Console | Accept | Back) && b.key == 0 && b.pad == 0 {
            return Err(format!("{label} needs at least one binding."));
        }
        for (j, (other, _, other_label, _, _)) in ACTIONS[..i].iter().enumerate() {
            if !clash(*action, *other) {
                continue;
            }
            if b.key != 0 && p[j].key == b.key {
                return Err(format!(
                    "{} is assigned to {other_label} and {label}.",
                    name_of(b.key)
                ));
            }
            if b.pad != 0 && p[j].pad == b.pad {
                return Err(format!(
                    "{} is assigned to {other_label} and {label}.",
                    pad_label(b.pad)
                ));
            }
        }
    }
    Ok(())
}
fn load_profile(dir: &Path) -> Profile {
    if let Some(p) = fs::read(dir.join("bindings.json"))
        .ok()
        .filter(|b| b.len() <= 8192)
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| parse_saved(v).ok())
    {
        return p;
    }
    let mut p = defaults();
    if let Ok(text) = fs::read_to_string(dir.join("keys.txt")) {
        for (id, value) in text.lines().filter_map(|line| line.split_once('=')) {
            let Some(a) = index(id.trim()).filter(|a| matches!(a, Menu | Console | Ride)) else {
                continue;
            };
            let Some(key) = code(value) else { continue };
            let mut trial = p;
            trial[a as usize].key = key;
            if validate(&trial).is_ok() {
                p = trial;
            }
        }
    }
    p
}
fn all(m: &Mod) -> Profile {
    let mut kept = BOUND.lock().unwrap_or_else(|e| e.into_inner());
    *kept.get_or_insert_with(|| {
        let p = load_profile(&m.data_dir());
        publish(&p);
        p
    })
}
fn save(m: &Mod, p: Profile) -> Result<(), String> {
    validate(&p)?;
    let dir = m.data_dir();
    let path = dir.join("bindings.json");
    let temp = dir.join(format!("bindings-{}.tmp", std::process::id()));
    let rows = ACTIONS
        .iter()
        .enumerate()
        .map(|(i, (_, id, _, _, _))| json!({"id":id,"key":p[i].key,"pad":p[i].pad}))
        .collect::<Vec<_>>();
    let bytes = serde_json::to_vec_pretty(&json!({"layout":LAYOUT,"rows":rows})).map_err(|e| e.to_string())?;
    let mut kept = BOUND.lock().unwrap_or_else(|e| e.into_inner());
    fs::create_dir_all(dir)
        .and_then(|()| fs::write(&temp, bytes))
        .and_then(|()| fs::rename(&temp, &path))
        .map_err(|e| format!("Could not save your bindings: {e}"))?;
    *kept = Some(p);
    publish(&p);
    EPOCH.fetch_add(1, Ordering::Relaxed);
    Ok(())
}
/// The pad button or shortcut for `a`, as shown; empty if none.
pub fn pad_name(m: &Mod, a: Action) -> String {
    let bits = pad_bits(m, a);
    if bits == 0 { String::new() } else { pad_label(bits) }
}
pub fn name(m: &Mod, a: Action) -> String {
    name_of(of(m, a))
}
pub fn of(m: &Mod, a: Action) -> u32 {
    all(m)[a as usize].key
}
fn pad_bits(m: &Mod, a: Action) -> u32 {
    all(m)[a as usize].pad
}
pub fn pad_matches(held: u32, binding: u32) -> bool {
    if binding == 0 || held & binding != binding {
        return false;
    }
    let primary = pad_primary(binding);
    primary == binding && binding & MODS != 0 || held & MODS == binding & MODS
}
/// The host latches a press even if its primary button is already back up.
/// A chord still needs its modifiers held; unrelated clicks never open it.
pub fn pad_edge_matches(held: u32, binding: u32, pressed: u32) -> bool {
    let primary = pad_primary(binding);
    primary != 0 && pressed & primary != 0 && pad_matches(held | primary, binding)
}
pub fn pad_pressed(m: &Mod, a: Action) -> bool {
    ASKED[a as usize].store(clock(), Ordering::Relaxed);
    let b = pad_bits(m, a);
    // LB or RB alone, which are also the shortcuts' modifiers: a tap.
    if b != 0 && b & !MODS == 0 {
        return crate::pad_source::tapped(m, b) && crate::controller::foreground();
    }
    let primary = pad_primary(b);
    primary != 0
        && crate::pad_source::pressed(m, primary)
        && crate::controller::foreground()
        && crate::pad_source::sample(m).is_some_and(|p| pad_edge_matches(p.buttons, b, primary))
}
/// The fixed console recovery gesture takes priority even when the player
/// gave F8 to another action (ride runs before the console sees that press).
fn reserved(key: u32, down: impl Fn(u32) -> bool) -> bool {
    key == vk::F8 && down(vk::CTRL) && down(vk::SHIFT)
}
/// Whether the pad's button for `a` is held down now.
pub fn pad_held(m: &Mod, a: Action) -> bool {
    let primary = pad_primary(pad_bits(m, a));
    primary != 0
        && crate::controller::foreground()
        && crate::pad_source::sample(m).is_some_and(|p| p.buttons & primary != 0)
}
pub fn pressed(m: &Mod, a: Action) -> bool {
    let k = of(m, a);
    (k != 0 && m.key_pressed(k) && !reserved(k, |key| m.key_down(key))) || pad_pressed(m, a)
}
/// Ignore repeats, UI dismissal, and keys already held on focus or join.
pub fn hot_toggle(m: &Mod, allowed: bool) -> bool {
    static READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !allowed {
        READY.store(false, Ordering::Relaxed);
        return false;
    }
    let b = all(m)[HotMic as usize];
    let held = b.key != 0 && down(m, b.key) || pad_held(m, HotMic);
    let edge = pressed(m, HotMic);
    READY.swap(!held, Ordering::Relaxed) && edge
}
/// Whether the talk key or button is held. `was`: it was last time, so letting
/// go of nothing but pressing LB or RB too does not cut a sentence off.
pub fn talk_held(m: &Mod, was: bool) -> bool {
    let b = all(m)[Talk as usize];
    let key = b.key != 0 && down(m, b.key);
    key || b.pad != 0
        && crate::pad_source::sample(m).is_some_and(|p| pad_matches(p.buttons, b.pad) || was && p.buttons & b.pad == b.pad)
}
/// Whether a key or a mouse button is down: the host follows no mouse buttons
/// (it begins at virtual key 8), so they are asked for from Windows.
pub(crate) fn down(m: &Mod, k: u32) -> bool {
    if k < 0x08 { mouse_down(k) } else { m.key_down(k) }
}
#[cfg(windows)]
fn mouse_down(k: u32) -> bool {
    // SAFETY: a plain query.
    unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(k as i32) < 0 }
}
#[cfg(not(windows))]
fn mouse_down(_: u32) -> bool {
    false
}
/// What to hold to talk, as shown to the player; none if nothing is bound.
pub fn talk_name(m: &Mod) -> Option<String> {
    let b = all(m)[Talk as usize];
    match (b.key, b.pad) {
        (0, 0) => None,
        (0, pad) => Some(pad_label(pad)),
        (key, _) => Some(name_of(key)),
    }
}
pub fn resource_pressed(m: &Mod, id: &str, pad_only: bool) -> bool {
    index(id).is_some_and(|a| {
        if pad_only {
            pad_pressed(m, a)
        } else {
            pressed(m, a)
        }
    })
}
pub fn resource_key(m: &Mod, id: &str) -> Option<String> {
    index(id).map(|a| dom_as(of(m, a)))
}
/// Whether the action `id` is bound to nothing a chat box types with: a
/// function key, and (`pad`) a pad shortcut held with LB or RB. Those work
/// while a box takes the typing, so F3 opens the spawn menu from chat.
pub fn types_nothing(m: &Mod, id: &str, pad: bool) -> bool {
    index(id).is_some_and(|a| {
        let b = all(m)[a as usize];
        if pad {
            is_chord(b.pad)
        } else {
            function_key(b.key)
        }
    })
}
/// Whether the action `id` was pressed in a way that reaches past a box
/// that takes the typing. The key and the controller press are told apart:
/// with Spawn on J and LB+Left only the second reaches the menu, with Spawn
/// on F3 and A only the first.
pub fn pressed_past_box(m: &Mod, id: &str) -> bool {
    index(id).is_some_and(|a| {
        let b = all(m)[a as usize];
        let key_hit = || m.key_pressed(b.key) && !reserved(b.key, |key| m.key_down(key));
        reaches(b.key, b.pad, key_hit, || pad_pressed(m, a))
    })
}
fn reaches(key: u32, pad: u32, key_hit: impl Fn() -> bool, pad_hit: impl Fn() -> bool) -> bool {
    function_key(key) && key_hit() || is_chord(pad) && pad_hit()
}
fn function_key(k: u32) -> bool {
    (vk::F1..=vk::F12).contains(&k)
}
fn is_chord(buttons: u32) -> bool {
    buttons & MODS != 0 && buttons & !MODS != 0
}
pub fn nav(m: &Mod) -> [u32; 10] {
    let p = all(m);
    [
        Up, Down, Left, Right, Accept, Back, Secondary, Tertiary, PageUp, PageDown,
    ]
    .map(|a| p[a as usize].pad)
}
fn dom_as(k: u32) -> String {
    match k {
        0 => String::new(),
        0xC0 => char::from(96u8).to_string(),
        vk::SPACE => " ".into(),
        vk::UP => "ARROWUP".into(),
        vk::DOWN => "ARROWDOWN".into(),
        vk::LEFT => "ARROWLEFT".into(),
        vk::RIGHT => "ARROWRIGHT".into(),
        vk::PAGE_UP => "PAGEUP".into(),
        vk::PAGE_DOWN => "PAGEDOWN".into(),
        0xDC => "\\".into(),
        0xDE => "'".into(),
        _ => name_of(k).to_ascii_uppercase(),
    }
}
pub fn browser_map(m: &Mod) -> Value {
    let p = all(m);
    let default = defaults();
    let rows = ACTIONS
        .iter()
        .filter(|(a, _, _, _, _)| modal(*a))
        .map(|(a, id, _, _, _)| {
            let i = *a as usize;
            json!({"action":id,"key":dom_as(p[i].key),"default":dom_as(default[i].key)})
        })
        .collect::<Vec<_>>();
    json!({"type":"sixm-keymap","rows":rows})
}
pub fn model(m: &Mod) -> Value {
    let p = all(m);
    let rows=ACTIONS.iter().enumerate().map(|(i,(a,id,label,key,pad))|
        json!({"id":id,"label":label,"group":if modal(*a){"Menu controls"}else{"Shortcuts"},"key":p[i].key,"pad":p[i].pad,"defaultKey":key,"defaultPad":pad})).collect::<Vec<_>>();
    let keys = (0..=255)
        .filter(|&k| key_ok(k))
        .map(|k| json!([k, name_of(k)]))
        .collect::<Vec<_>>();
    // The hold-only keys first: they are what most people talk with.
    let talk = std::iter::once(0)
        .chain(HOLD_KEYS.iter().map(|r| r.1))
        .chain((1..=255).filter(|&k| key_ok(k)))
        .map(|k| json!([k, name_of(k)]))
        .collect::<Vec<_>>();
    let mut pads = vec![json!([0, "Unbound"])];
    for &(_, b) in BUTTONS {
        pads.push(json!([b, pad_label(b)]));
        if b & MODS == 0 {
            for r in [pad::LEFT_SHOULDER, pad::RIGHT_SHOULDER] {
                pads.push(json!([b | r, pad_label(b | r)]));
            }
        }
    }
    json!({"type":"sixm-rebinds","rows":rows,"keys":keys,"holdKeys":{"talk":talk},"pads":pads,"voice":crate::voice::settings_model()})
}
/// The saved file: one from before the talk key could be changed (build 169)
/// has no row for it. Everything else in it stays as the player set it; the talk
/// key is N as it was, or unbound if they gave N to something else.
/// The layout the saved bindings were made for: 2 since the browser took F8
/// and the console F9, 3 since LB and RB turn pages and tabs.
const LAYOUT: u64 = 3;

/// Bindings saved before [`LAYOUT`] 2 that still hold what were then the
/// defaults (browser F7, console F8) move to the new ones. Keys the player
/// chose stay.
fn moved(saved_layout: u64, mut p: Profile) -> Profile {
    if saved_layout < LAYOUT && p[Menu as usize].key == vk::F7 && p[Console as usize].key == vk::F8 {
        let mut trial = p;
        trial[Menu as usize].key = vk::F8;
        trial[Console as usize].key = vk::F9;
        if validate(&trial).is_ok() {
            p = trial;
        }
    }
    // Pages and tabs had no pad buttons before 3.
    if saved_layout < 3 && p[PageUp as usize].pad == 0 && p[PageDown as usize].pad == 0 {
        let mut trial = p;
        trial[PageUp as usize].pad = pad::LEFT_SHOULDER;
        trial[PageDown as usize].pad = pad::RIGHT_SHOULDER;
        if validate(&trial).is_ok() {
            p = trial;
        }
    }
    p
}

/// Shortcuts added after the first saved bindings, oldest first: a file from
/// before one has no row for it. It gets its default key, or none if the
/// player gave that key to another shortcut.
const ADDED: [Action; 2] = [Talk, VoiceMap];

fn parse_saved(mut body: Value) -> Result<Profile, String> {
    if let Some(rows) = body["rows"].as_array_mut()
        && !rows.iter().any(|r| r["id"] == "hotmic")
    {
        rows.push(json!({"id":"hotmic","key":0,"pad":0}));
    }
    if let Some(rows) = body["rows"].as_array_mut()
        && rows.len() < N
        && rows.len() + ADDED.len() >= N
    {
        for a in ADDED {
            let (_, id, _, default, _) = ACTIONS[a as usize];
            if rows.iter().any(|r| r["id"] == id) {
                continue;
            }
            let taken = rows.iter().any(|r| r["key"] == default && r["id"].as_str().and_then(index).is_some_and(|o| !modal(o)));
            rows.push(json!({"id":id,"key":if taken { 0 } else { default },"pad":0}));
        }
    }
    let layout = body["layout"].as_u64().unwrap_or(1);
    parse_rows(&body).map(|p| moved(layout, p))
}
fn parse_rows(body: &Value) -> Result<Profile, String> {
    let rows = body["rows"]
        .as_array()
        .filter(|r| r.len() == N)
        .ok_or("Invalid binding list.")?;
    let mut p = defaults();
    let mut seen = [false; N];
    for r in rows {
        let a = r["id"]
            .as_str()
            .and_then(index)
            .ok_or("Unknown SixM action.")? as usize;
        if std::mem::replace(&mut seen[a], true) {
            return Err("Duplicate SixM action.".into());
        }
        let read = |field: &str| {
            r[field]
                .as_u64()
                .and_then(|v| u32::try_from(v).ok())
                .ok_or("Invalid binding value.")
        };
        p[a] = Binding {
            key: read("key")?,
            pad: read("pad")?,
        };
    }
    validate(&p)?;
    Ok(p)
}
pub fn save_model(m: &Mod, body: &Value) -> Result<(), String> {
    save(m, parse_rows(body)?)
}
/// `p` with `a`'s key (or its button) changed to `to`. What had it before gets
/// `a`'s old one, or none where it can't take that.
fn assign(p: &Profile, a: Action, pad: bool, to: u32) -> Result<(Profile, Vec<Action>), String> {
    fn slot(b: &mut Binding, pad: bool) -> &mut u32 {
        if pad { &mut b.pad } else { &mut b.key }
    }
    let mut next = *p;
    let old = std::mem::replace(slot(&mut next[a as usize], pad), to);
    let Err(why) = validate(&next) else { return Ok((next, Vec::new())) };
    // The choice by itself has to be a good one before anything gives way.
    let mut moved = Vec::new();
    for &(other, ..) in &ACTIONS {
        if to != 0 && other != a && clash(a, other) && *slot(&mut next[other as usize], pad) == to {
            *slot(&mut next[other as usize], pad) = 0;
            moved.push(other);
        }
    }
    if let Some(&first) = moved.first() {
        let mut swapped = next;
        *slot(&mut swapped[first as usize], pad) = old;
        if validate(&swapped).is_ok() {
            return Ok((swapped, moved));
        }
        if validate(&next).is_ok() {
            return Ok((next, moved));
        }
    }
    Err(why)
}
/// One change from the settings page, saved at once. The answer has every
/// binding as it is now, and what to tell the player.
pub fn set_one(m: &Mod, body: &Value) -> Result<Value, String> {
    let a = body["id"].as_str().and_then(index).ok_or("Unknown SixM action.")?;
    let pad = match body["field"].as_str() {
        Some("key") => false,
        Some("pad") => true,
        _ => return Err("Invalid binding value.".into()),
    };
    let to = body["value"].as_u64().and_then(|v| u32::try_from(v).ok()).ok_or("Invalid binding value.")?;
    let (p, moved) = assign(&all(m), a, pad, to)?;
    save(m, p)?;
    let shown = |a: Action| if pad { pad_label(p[a as usize].pad) } else { name_of(p[a as usize].key) };
    let mut note = format!("{} is now {}.", ACTIONS[a as usize].2, shown(a));
    for other in moved {
        note += &format!(" {} had it and is now {}.", ACTIONS[other as usize].2, shown(other));
    }
    let rows = ACTIONS.iter().enumerate().map(|(i, r)| json!({"id":r.1,"key":p[i].key,"pad":p[i].pad})).collect::<Vec<_>>();
    Ok(json!({"ok":true,"rows":rows,"note":note}))
}
/// One action as the settings screen shows it.
pub struct Setting {
    pub id: &'static str,
    pub label: &'static str,
    /// A control inside menus (up, down, accept, ...), not a shortcut.
    pub menu_control: bool,
    pub key: String,
    pub pad: u32,
    pub pad_name: String,
    /// Neither the key nor the button differs from the default.
    pub default: bool,
}

/// Every action and what it is bound to now.
pub fn settings(m: &Mod) -> Vec<Setting> {
    let p = all(m);
    ACTIONS
        .iter()
        .enumerate()
        .map(|(i, &(a, id, label, key, pad))| Setting {
            id,
            label,
            menu_control: modal(a),
            key: name_of(p[i].key),
            pad: p[i].pad,
            pad_name: pad_label(p[i].pad),
            default: p[i].key == key && p[i].pad == pad,
        })
        .collect()
}

/// The pad buttons and RB/LB chords an action can have, "Unbound" first.
pub fn pad_choices() -> Vec<(u32, String)> {
    let mut pads = vec![(0, pad_label(0))];
    for &(_, b) in BUTTONS {
        pads.push((b, pad_label(b)));
        if b & MODS == 0 {
            for r in [pad::LEFT_SHOULDER, pad::RIGHT_SHOULDER] {
                pads.push((b | r, pad_label(b | r)));
            }
        }
    }
    pads
}

/// Binds `id`'s key (or, with `pad`, its button) to `value` and saves it;
/// what to tell the player.
pub fn set(m: &Mod, id: &str, pad: bool, value: u32) -> Result<String, String> {
    let answer = set_one(m, &json!({"id": id, "field": if pad { "pad" } else { "key" }, "value": value}))?;
    Ok(answer["note"].as_str().unwrap_or("Saved.").to_owned())
}

/// Every binding back to its default, saved.
pub fn reset(m: &Mod) -> Result<(), String> {
    save(m, defaults())
}

pub fn command(m: &Mod, action: Option<&str>, key: Option<&str>) -> Result<String, String> {
    let mut p = all(m);
    if let Some(action) = action {
        let a = index(action).ok_or("Unknown SixM action. Open /rebinds for the full list.")?;
        p[a as usize].key = code(key.ok_or("bind <action> <key>")?).ok_or("Unknown key.")?;
        save(m, p)?;
    }
    Ok(ACTIONS
        .iter()
        .map(|(a, id, _, _, _)| {
            let b = p[*a as usize];
            format!("{id}: {} / {}", name_of(b.key), pad_label(b.pad))
        })
        .collect::<Vec<_>>()
        .join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recovery_wins_over_rebound_ride_but_plain_f8_still_works() {
        let mut p = defaults();
        p[Menu as usize].key = vk::HOME;
        p[Ride as usize].key = vk::F8;
        assert!(validate(&p).is_ok());
        assert!(reserved(p[Ride as usize].key, |_| true));
        assert!(!reserved(vk::F8, |k| k == vk::CTRL));
        assert!(!reserved(vk::F8, |_| false));
        assert!(!reserved(vk::F9, |_| true));
    }
    #[test]
    fn a_box_lets_the_key_and_the_controller_past_apart() {
        let (f3, j, chord) = (vk::F1 + 2, u32::from(b'J'), pad::LEFT_SHOULDER | pad::LEFT);
        // Spawn's key and button, and which of them was hit.
        let past = |key, button, k: bool, p: bool| reaches(key, button, || k, || p);
        assert!(past(j, chord, false, true), "LB + Left with Spawn on J");
        assert!(!past(j, chord, true, false), "J is the box's to type");
        assert!(past(f3, pad::A, true, false), "F3 with Spawn on A too");
        assert!(!past(f3, pad::A, false, true), "A is the box's to confirm");
        assert!(!past(f3, chord, false, false), "nothing was hit");
    }
    #[test]
    fn only_keys_that_type_nothing_reach_past_a_chat_box() {
        let d = defaults();
        // F3 and LB + Left (the spawn menu) type nothing: they work from chat.
        assert!(function_key(d[Spawn as usize].key) && is_chord(d[Spawn as usize].pad));
        // T, backtick, H and the menu's own keys are a chat box's to type with.
        for a in [Chat, Roster, Ride, Up, Accept, Back, PageUp] {
            assert!(!function_key(d[a as usize].key), "{a:?}");
        }
        // A lone shoulder or face button is no shortcut.
        assert!(!is_chord(pad::LEFT_SHOULDER) && !is_chord(pad::A) && !is_chord(0));
    }
    #[test]
    fn defaults_validate_and_conflicts_are_contextual() {
        let mut p = defaults();
        assert!(validate(&p).is_ok());
        p[Roster as usize].key = p[Spawn as usize].key;
        assert!(validate(&p).is_err());
        p[Roster as usize].key = vk::UP;
        assert!(validate(&p).is_ok());
        p[Roster as usize].pad = p[Chat as usize].pad;
        assert!(validate(&p).is_err());
    }
    fn saved(p: &Profile, layout: Option<u64>) -> Value {
        let rows = ACTIONS.iter().enumerate().map(|(i, (_, id, _, _, _))| json!({"id":id,"key":p[i].key,"pad":p[i].pad})).collect::<Vec<_>>();
        match layout {
            Some(layout) => json!({"layout":layout,"rows":rows}),
            None => json!({"rows":rows}),
        }
    }
    #[test]
    fn a_shortcuts_button_is_kept_from_the_game_only_while_its_modifier_is_held() {
        let chords = || defaults().into_iter().map(|b| b.pad).filter(|c| c & MODS != 0 && c & !MODS != 0);
        // R1 held: Up (the browser), Right (ride) and Down (roster) are sixm's.
        assert_eq!(kept(chords(), pad::RIGHT_SHOULDER), pad::UP | pad::RIGHT | pad::DOWN);
        // L1 held: Left (spawn) and Right (chat).
        assert_eq!(kept(chords(), pad::LEFT_SHOULDER), pad::LEFT | pad::RIGHT);
        assert_eq!(kept(chords(), 0), 0);
        // LB and RB alone (pages and tabs) are not shortcuts, and keep nothing.
        assert!(!chords().any(|c| c == pad::LEFT_SHOULDER || c == pad::RIGHT_SHOULDER));
        // Both held: no shortcut runs (each needs exactly its own), and the
        // game sees every button.
        assert_eq!(kept(chords(), pad::LEFT_SHOULDER | pad::RIGHT_SHOULDER), 0);
        // R1 + Up held after letting go of L1: the browser's again.
        assert_eq!(kept(chords(), pad::RIGHT_SHOULDER | pad::UP) & pad::UP, pad::UP);
    }
    #[test]
    fn a_shortcut_is_kept_only_while_something_can_run_it() {
        assert!(!live(0, 1000), "never asked for");
        assert!(live(1000, 1000));
        assert!(live(1000, 1000 + LIVE_MS));
        assert!(!live(1000, 1001 + LIVE_MS), "not asked for lately");
        // Only shortcuts: the menu's own controls are left to the hold.
        let mut p = defaults();
        p[Up as usize].pad = pad::RIGHT_SHOULDER | pad::LEFT;
        publish(&p);
        assert_eq!(CHORDS[Up as usize].load(Ordering::Relaxed), 0);
        assert_eq!(CHORDS[Roster as usize].load(Ordering::Relaxed), pad::RIGHT_SHOULDER | pad::DOWN);
        // Nothing asked for: nothing kept.
        let (all, me) = (!0, PadId::Xinput(3));
        assert_eq!(kept_from_game(me, pad::RIGHT_SHOULDER, all), 0);
        ASKED[Roster as usize].store(clock(), Ordering::Relaxed);
        assert_eq!(kept_from_game(me, pad::RIGHT_SHOULDER, all), pad::DOWN);
        // Down held first, then R1: Down stays the game's until let go.
        assert_eq!(kept_from_game(me, pad::DOWN, all), 0);
        assert_eq!(
            kept_from_game(me, pad::RIGHT_SHOULDER | pad::DOWN, all) & pad::DOWN,
            0
        );
        assert_eq!(kept_from_game(me, pad::RIGHT_SHOULDER, all), pad::DOWN);
        ASKED[Roster as usize].store(0, Ordering::Relaxed);
        assert_eq!(kept_from_game(me, 0, all), 0);
    }
    #[test]
    fn a_button_the_game_had_before_the_modifier_stays_the_games() {
        let (lb, rb, left, right) = (
            pad::LEFT_SHOULDER,
            pad::RIGHT_SHOULDER,
            pad::LEFT,
            pad::RIGHT,
        );
        let chords = || {
            defaults()
                .into_iter()
                .map(|b| b.pad)
                .filter(|c| c & MODS != 0 && c & !MODS != 0)
        };
        let all = !0;
        // One read of the whole pad after another, as XInput gives it.
        let read = |theirs: &mut u32, held: u32| {
            let (k, t) = kept_after(kept(chords(), held), held, all, *theirs);
            *theirs = t;
            k & held
        };
        // The radio wheel: D-pad Left held, then LB for the next station. The
        // game keeps Left the whole time, so the wheel stays open.
        let mut theirs = 0;
        assert_eq!(read(&mut theirs, left), 0);
        assert_eq!(read(&mut theirs, left | lb), 0, "Left stays the game's");
        assert_eq!(read(&mut theirs, left), 0);
        assert_eq!(read(&mut theirs, left | lb), 0, "LB again");
        assert_eq!(read(&mut theirs, lb), 0);
        assert_eq!(theirs, 0, "let go");
        // Then Left pressed while LB is held: the spawn menu's, as before.
        assert_eq!(read(&mut theirs, lb | left), left);
        assert_eq!(read(&mut theirs, lb | left), left);
        // LB let go while Left is still down: the game has Left from then on.
        assert_eq!(read(&mut theirs, left), 0);
        assert_eq!(read(&mut theirs, left | lb), 0);
        assert_eq!(read(&mut theirs, 0), 0);
        // Only the button held first: Right pressed with LB is still chat's.
        assert_eq!(read(&mut theirs, left), 0);
        assert_eq!(read(&mut theirs, left | lb | right), right);
        assert_eq!(read(&mut theirs, 0), 0);
        // R1 + Up (the browser) is untouched by a Left the game holds.
        assert_eq!(read(&mut theirs, left), 0);
        assert_eq!(read(&mut theirs, left | rb | pad::UP), pad::UP);
        assert_eq!(read(&mut theirs, 0), 0);
    }
    #[test]
    fn each_pad_keeps_what_its_game_had() {
        let (lb, left) = (pad::LEFT_SHOULDER, pad::LEFT);
        let wanted = left | pad::RIGHT;
        let (one, two, all) = (PadId::Xinput(0), PadId::Xinput(1), !0);
        let mut list = Vec::new();
        // Left held on the first pad, a second pad connected and idle: its
        // read does not forget the first pad's Left.
        assert_eq!(kept_for(&mut list, one, 0, left, all), 0);
        assert_eq!(kept_for(&mut list, two, 0, 0, all), 0);
        assert_eq!(kept_for(&mut list, one, wanted, left | lb, all) & left, 0);
        assert_eq!(list, [(one, left)]);
        // Nor does an SDL pad's one-button read.
        let sdl = PadId::Sdl(0x1000);
        kept_for(&mut list, sdl, wanted, lb, left | MODS);
        assert_eq!(list, [(one, left)]);
        assert_eq!(kept_for(&mut list, one, wanted, left | lb, all) & left, 0);
        // LB + Left on the second pad is still the spawn menu's.
        assert_eq!(
            kept_for(&mut list, two, wanted, lb | left, all) & left,
            left
        );
        // Let go: the list empties.
        assert_eq!(kept_for(&mut list, one, 0, 0, all), 0);
        assert_eq!(kept_for(&mut list, two, 0, 0, all), 0);
        assert!(list.is_empty());
    }
    #[test]
    fn a_read_of_one_button_leaves_the_others_alone() {
        let (lb, left, right) = (pad::LEFT_SHOULDER, pad::LEFT, pad::RIGHT);
        let wanted = left | right;
        // SDL asks for one button at a time: a read of Right while Left is
        // the game's does not forget Left.
        let (_, theirs) = kept_after(0, left, left | MODS, 0);
        assert_eq!(theirs, left);
        let (k, theirs) = kept_after(wanted, lb | right, right | MODS, theirs);
        assert_eq!((k & right, theirs), (right, left));
        let (k, theirs) = kept_after(wanted, lb | left, left | MODS, theirs);
        assert_eq!((k & left, theirs), (0, left));
        // Left let go: the next read of it forgets it.
        let (_, theirs) = kept_after(wanted, lb, left | MODS, theirs);
        assert_eq!(theirs, 0);
        // The shoulders themselves are never the game's to hold here.
        assert_eq!(kept_after(0, lb, !0, 0).1, 0);
    }
    #[test]
    fn pages_and_tabs_get_lb_and_rb_once_and_keep_a_players_choice() {
        let d = defaults();
        assert_eq!((d[PageUp as usize].pad, d[PageDown as usize].pad), (pad::LEFT_SHOULDER, pad::RIGHT_SHOULDER));
        assert!(validate(&d).is_ok());
        let mut old = d;
        old[PageUp as usize].pad = 0;
        old[PageDown as usize].pad = 0;
        let p = parse_saved(saved(&old, Some(2))).unwrap();
        assert_eq!((p[PageUp as usize].pad, p[PageDown as usize].pad), (pad::LEFT_SHOULDER, pad::RIGHT_SHOULDER));
        // Unbound since layout 3: the player's choice.
        let p = parse_saved(saved(&old, Some(LAYOUT))).unwrap();
        assert_eq!((p[PageUp as usize].pad, p[PageDown as usize].pad), (0, 0));
        // One the player set before stays.
        let mut chosen = old;
        chosen[PageDown as usize].pad = pad::Y;
        chosen[Tertiary as usize].pad = 0;
        if validate(&chosen).is_ok() {
            let p = parse_saved(saved(&chosen, Some(2))).unwrap();
            assert_eq!((p[PageUp as usize].pad, p[PageDown as usize].pad), (0, pad::Y));
        }
    }
    #[test]
    fn the_browser_is_f8_and_the_console_f9() {
        let p = defaults();
        assert_eq!(p[Menu as usize].key, vk::F8);
        assert_eq!(p[Console as usize].key, vk::F9);
    }
    #[test]
    fn bindings_saved_with_the_old_defaults_move_once() {
        // Saved before the move, still the old defaults: moved.
        let mut old = defaults();
        old[Menu as usize].key = vk::F7;
        old[Console as usize].key = vk::F8;
        old[Chat as usize].key = b'U' as u32;
        let p = parse_saved(saved(&old, None)).unwrap();
        assert_eq!((p[Menu as usize].key, p[Console as usize].key), (vk::F8, vk::F9));
        assert_eq!(p[Chat as usize].key, b'U' as u32, "the player's other keys stay");
        // A key the player chose stays.
        let mut chosen = old;
        chosen[Menu as usize].key = vk::HOME;
        let p = parse_saved(saved(&chosen, None)).unwrap();
        assert_eq!((p[Menu as usize].key, p[Console as usize].key), (vk::HOME, vk::F8));
        // Chosen after the move, F7 and F8 are the player's own.
        let p = parse_saved(saved(&old, Some(LAYOUT))).unwrap();
        assert_eq!((p[Menu as usize].key, p[Console as usize].key), (vk::F7, vk::F8));
        // F9 taken by something that clashes: nothing moves.
        let mut taken = old;
        taken[Ride as usize].key = vk::F9;
        if validate(&taken).is_ok() {
            let p = parse_saved(saved(&taken, None)).unwrap();
            let mut trial = taken;
            trial[Menu as usize].key = vk::F8;
            trial[Console as usize].key = vk::F9;
            let expect = if validate(&trial).is_ok() { (vk::F8, vk::F9) } else { (vk::F7, vk::F8) };
            assert_eq!((p[Menu as usize].key, p[Console as usize].key), expect);
        }
    }
    #[cfg(windows)]
    #[test]
    fn saves_valid_choices_and_preserves_typing_actions() {
        let mut p = defaults();
        p[Chat as usize].key = b'U' as u32;
        let rows = ACTIONS
            .iter()
            .enumerate()
            .map(|(i, (_, id, _, _, _))| json!({"id":id,"key":p[i].key,"pad":p[i].pad}))
            .collect::<Vec<_>>();
        let disk = json!({"rows":rows});
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("bindings.json"), disk.to_string()).unwrap();
        assert_eq!(load_profile(dir.path())[Chat as usize].key, b'U' as u32);
        p[Accept as usize].key = b'E' as u32;
        assert!(validate(&p).is_err());
        let mut malformed = disk;
        malformed["rows"][1]["id"] = json!("menu");
        assert!(parse_rows(&malformed).is_err());
    }
    #[test]
    fn old_profile_has_no_hot_mic_binding() {
        let rows: Vec<_> = ACTIONS.iter().filter(|r| r.0 != HotMic)
            .map(|r| json!({"id":r.1,"key":r.3,"pad":r.4})).collect();
        let p = parse_saved(json!({"layout":3,"rows":rows})).unwrap();
        let b = p[HotMic as usize];
        assert_eq!((b.key,b.pad,p[Talk as usize].key),(0,0,b'N' as u32));
    }
    #[test]
    fn bindings_from_before_the_talk_key_are_kept() {
        let old = |edit: &[(Action, u32)]| {
            let rows = ACTIONS
                .iter()
                .filter(|r| r.0 != Talk)
                .map(|(a, id, _, key, pad)| json!({"id":id,"key":edit.iter().find(|e| e.0 == *a).map_or(*key, |e| e.1),"pad":pad}))
                .collect::<Vec<_>>();
            parse_saved(json!({"rows":rows})).unwrap()
        };
        let p = old(&[(Chat, b'U' as u32)]);
        assert_eq!((p[Chat as usize].key, p[Talk as usize].key), (b'U' as u32, b'N' as u32));
        // N was given to something else: theirs stays, talking waits for a key.
        let p = old(&[(Ride, b'N' as u32)]);
        assert_eq!((p[Ride as usize].key, p[Talk as usize].key), (b'N' as u32, 0));
    }
    #[test]
    fn bindings_from_before_the_voice_map_are_kept() {
        let old = |without: &[Action], edit: &[(Action, u32)]| {
            let rows = ACTIONS
                .iter()
                .filter(|r| !without.contains(&r.0))
                .map(|(a, id, _, key, pad)| json!({"id":id,"key":edit.iter().find(|e| e.0 == *a).map_or(*key, |e| e.1),"pad":pad}))
                .collect::<Vec<_>>();
            parse_saved(json!({"rows":rows})).unwrap()
        };
        let p = old(&[VoiceMap], &[(Chat, b'U' as u32)]);
        assert_eq!((p[Chat as usize].key, p[VoiceMap as usize].key), (b'U' as u32, vk::F11));
        // F11 was given to another shortcut: theirs stays, the map waits for a key.
        let p = old(&[VoiceMap], &[(Spawn, vk::F11)]);
        assert_eq!((p[Spawn as usize].key, p[VoiceMap as usize].key), (vk::F11, 0));
        // From before both: each gets its default.
        let p = old(&[Talk, VoiceMap], &[(Chat, b'U' as u32)]);
        assert_eq!((p[Chat as usize].key, p[Talk as usize].key, p[VoiceMap as usize].key), (b'U' as u32, b'N' as u32, vk::F11));
    }
    #[test]
    fn only_talking_takes_the_hold_keys() {
        for k in HOLD_KEYS {
            let mut p = defaults();
            p[Talk as usize].key = k.1;
            assert!(validate(&p).is_ok(), "{}", k.0);
            assert_eq!(code(&name_of(k.1)), Some(k.1));
            p[Chat as usize].key = k.1;
            p[Talk as usize].key = b'N' as u32;
            assert!(validate(&p).is_err(), "{}", k.0);
        }
        assert_eq!((code("mouse4"), code("CapsLock")), (Some(0x05), Some(0x14)));
        // In order: an action's place in the list is its number.
        assert!(ACTIONS.iter().enumerate().all(|(i, a)| a.0 as usize == i));
    }
    #[test]
    fn a_key_in_use_is_swapped() {
        let d = defaults();
        // Free: nothing else changes.
        let (p, moved) = assign(&d, Chat, false, b'Y' as u32).unwrap();
        assert!(p[Chat as usize].key == b'Y' as u32 && moved.is_empty());
        // Another shortcut's: it takes the old one.
        let (p, moved) = assign(&d, Chat, false, b'H' as u32).unwrap();
        assert_eq!((p[Chat as usize].key, p[Ride as usize].key), (b'H' as u32, b'T' as u32));
        assert_eq!(moved, [Ride]);
        // A menu control may share a shortcut's key.
        let (p, moved) = assign(&d, Chat, false, b'R' as u32).unwrap();
        assert!(p[Secondary as usize].key == b'R' as u32 && moved.is_empty());
        // The old key is no key for the other one: it has none then.
        let (p, _) = assign(&d, Talk, false, 0x05).unwrap();
        let (p, moved) = assign(&p, Talk, false, b'H' as u32).unwrap();
        assert_eq!((p[Talk as usize].key, p[Ride as usize].key, moved), (b'H' as u32, 0, vec![Ride]));
        // Buttons as well.
        let (p, _) = assign(&d, Chat, true, pad::RIGHT_SHOULDER | pad::RIGHT).unwrap();
        assert_eq!(p[Ride as usize].pad, pad::LEFT_SHOULDER | pad::RIGHT);
        // None at all, where that is allowed.
        assert_eq!(assign(&d, Chat, false, 0).unwrap().0[Chat as usize].key, 0);
        assert!(assign(&d, Console, false, 0).is_err(), "no way left into the console");
        assert!(assign(&d, Menu, false, b'G' as u32).is_err(), "a typing key for the browser");
        assert!(assign(&d, Chat, false, 0x05).is_err(), "only talking takes the mouse");
    }
    #[test]
    fn quick_confirm_and_back_work_even_after_release() {
        assert!(pad_edge_matches(0, pad::A, pad::A));
        assert!(pad_edge_matches(0, pad::B, pad::B));
        assert!(!pad_edge_matches(0, pad::B, pad::A));
        assert!(!pad_edge_matches(0, pad::LEFT_SHOULDER | pad::LEFT, pad::LEFT));
        assert!(pad_edge_matches(pad::LEFT_SHOULDER, pad::LEFT_SHOULDER | pad::LEFT, pad::LEFT));
    }
    #[test]
    fn only_talk_takes_a_mouse_button_or_a_held_key() {
        assert!(takes("talk", 0x05) && takes("talk", vk::SHIFT) && takes("talk", b'N' as u32));
        assert!(!takes("chat", 0x05) && !takes("chat", vk::SHIFT) && takes("chat", b'Y' as u32));
        assert!(!takes("talk", 0x60), "the number pad");
    }
    #[test]
    fn chord_does_not_also_trigger_plain_dpad() {
        let combo = pad::LEFT_SHOULDER | pad::DOWN;
        assert!(pad_matches(combo, combo));
        assert!(!pad_matches(combo, pad::DOWN));
        assert!(!pad_matches(combo, pad::RIGHT_SHOULDER | pad::DOWN));
        assert!(!pad_ok(pad::UP | pad::LEFT));
    }
}
