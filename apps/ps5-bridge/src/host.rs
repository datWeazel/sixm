// SPDX-License-Identifier: GPL-3.0-or-later
//! The server's client scripts, run on the laptop for the PS5 player.
//!
//! A FasterMP server sends every player its resources' client scripts (the chat
//! box, the player list, menus...). The PS5 can't run Luau, so the bridge
//! runs them here, in FasterMP's own sandbox (`sixm-script`: one VM per
//! resource, no files, no network, memory and time limits), with the same
//! rules as FasterMP's game client (`mods/sixm/src/resources.rs`):
//! - at the welcome the server names its resources with their hashes; one
//!   cached here (`resources-cache/<hash>.json`, checked against its hash)
//!   runs from the cache, else it is fetched;
//! - what the scripts ask for goes where the PS5 can show it: `ui.show` and
//!   `ui.notify` become SXB1 PANEL / NOTIFY messages the PS5 draws;
//!   `skin`/`teleport` become CMD messages;
//! - their keys come from the PS5's controller (PAD) and from typed text
//!   (TEXT: the companion page or the bridge's terminal).
//!
//! HTML pages (NUI) can't be drawn on the PS5: `SendNUIMessage` says no, and
//! FasterMP's resources then use their native panels (the chat box does). The
//! companion page (`companion.rs`) shows them on a phone or the laptop.
//! FiveM-style resources are not run yet (their natives need the game).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use larp_net::{Bundle, Client, Event, ResourceRef, View};
use mlua::{Table, Value, Variadic};
use sixm_script::{Json, Limits, Vm, to_json, to_lua};

/// A row of a panel: its band (0 plain, 1 title, 2 selected, 3 rule, 4 head)
/// and its spans (column, text, tone).
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub band: u8,
    pub spans: Vec<(u16, String, Tone)>,
}

/// A colour: a named one, or RGB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tone {
    Named(u8), // 0 text, 1 heading, 2 dim, 3 value, 4 good, 5 warn, 6 accent, 7 red
    Rgb(u8, u8, u8),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Panel {
    pub columns: u16,
    pub rows: Vec<Row>,
    /// The same as on PC (canvas.rs), for a PS5 that can draw it; empty: there is none.
    pub look: crate::canvas::Look,
}

/// What the scripts asked of the PS5 this tick.
#[derive(Clone, Debug, PartialEq)]
pub enum ToPs5 {
    /// Surface 0 (left) or 1 (hud): the panel, or None to hide it.
    Panel(u8, Option<Panel>),
    Notify(String, u32),
    /// Play as another ped (model hash), or None: be yourself again.
    Skin(Option<u64>),
    /// XEL port: the model we have, as it was made (its clothes come off).
    SkinAgain(u64),
    /// The same, with this look.
    SkinLook(u64, u32),
    /// Where to; true: z doesn't count, the ground there does.
    Teleport([f32; 3], bool),
}

enum Out {
    Emit(String, Vec<Json>),
    Command(String),
    Execute(String),
    /// M15b76: a FiveM script's event for the other resources: from, all but, name, arguments.
    Others(String, Option<String>, String, Vec<Json>),
}

#[derive(Default)]
struct Shared {
    /// M15b49m: server effect capabilities (CAP_* bits) allowed for this server, the last use of each, the ones
    /// already reported as off (one notice each).
    /// M15b64: also per resource; `cap_said` holds (resource, capability).
    caps: Caps,
    /// XEL port, step 10: caps.txt alone; the server runs XEL; what the PS5 says of it (switches.txt no_xel: false, not heard
    /// yet: none); the version told in the log; a change of that answer still to be acted on; a script without XEL uses weapons.
    file_caps: Caps,
    xel: bool,
    able: Option<bool>,
    xel_said: Option<String>,
    xel_redo: bool,
    weapon_used: bool,
    /// What the PS5 was told of it and answered: mask, when, how often a 0; the answer.
    feat: (Option<u16>, Option<Instant>, u8),
    feat_ack: Option<u16>,
    /// `weapon_step`: number, weapon, since when while it is under way; what the PS5 said.
    equip: (u8, u32, Option<Instant>),
    equip_said: Option<(u8, u8)>,
    equip_at: Option<(u8, Instant)>,
    cap_last: [Option<std::time::Instant>; CAPS.len()],
    cap_said: BTreeSet<(String, usize)>,
    me: Option<(u32, String)>,
    view: Option<View>,
    out: Vec<Out>,
    to_ps5: Vec<ToPs5>,
    /// Who shows on each surface.
    surfaces: [Option<String>; 2],
    /// Resources holding the keys (the game gets none while any does).
    capture: BTreeSet<String>,
    /// Resources asking for typed text, newest last: the newest gets it.
    text: Vec<String>,
    /// This tick's typed text (for the resource that has the typing).
    typed: String,
    /// Keys pressed this tick (names as `input.pressed` takes them), and held.
    pressed: BTreeSet<String>,
    down: BTreeSet<String>,
    /// M15b60: each PC key's chord (defaults + keys.txt), the keys those chords give this tick, and whether the
    /// server browser covers the scripts' keys.
    keymap: crate::keymap::Map,
    keys: crate::keymap::Keys,
    overlay: bool,
    /// M15b60: what each resource keeps from the game: game actions (`input.block`) and pad buttons (`input.hide_pad`).
    blocked: BTreeMap<String, BTreeSet<u32>>,
    hidden: BTreeMap<String, u32>,
    in_car: bool,
    /// The model of the vehicle we are in, 0 on foot (`car.model`).
    car_model: u64,
    /// PS5 pad buttons pressed this tick, and held (bits, PS layout).
    pad_pressed: u32,
    pad_down: u32,
    /// L1 / R1 tapped this tick (pressed and let go with nothing else pressed meanwhile), and the
    /// ones held so far with nothing else pressed (M15c).
    taps: u32,
    clean: u32,
    /// Pages the resources put in FasterMP's menu (`ui.page`), for the peds resource's F3 menu (M15c).
    menu: MenuPages,
    /// M15c: resources whose page (NUI) holds the controller, and the player list being received.
    nui_focus: BTreeSet<String>,
    /// M15c: each resource's latest panel per surface (with when it came); what the PS5 shows is
    /// picked from these once a tick (`arbitrate`), and what it last got.
    panels: [BTreeMap<String, (u64, Panel)>; 2],
    panel_clock: u64,
    sent: [Option<Panel>; 2],
    /// M15c: the PS5 player's last state (the server never echoes our own), for `player(me)`.
    own: Option<([f32; 3], f32)>,
    /// M15b76: our speed, and whether we lie ragdolled already.
    own_moves: ([f32; 3], bool),
    /// M15b76, for FiveM scripts: our whole state, how many bodies we have had, and the server's certificate.
    own_state: Option<larp_net::proto::PlayerState>,
    bodies: u32,
    server_fp: Option<String>,
    /// M15b76: the labels the PS5 was told, when, and how many times more to say there are none.
    labels: (Vec<u8>, Option<Instant>, u8),
    roster: Vec<Json>,
    roster_head: Json,
    skin: Option<u64>,
    /// Robust (b194r): NUI calls from resources with no page on the PS5, already noted once ("resource:function"),
    /// and the notes waiting for the host's log.
    noted: BTreeSet<String>,
    notes: Vec<String>,
    /// M15b50m: NUI fallback menus (nui_menu.rs) by resource, the picks waiting for their resource, and the
    /// resources using their own adapter (`ps5menu`).
    nui_menus: BTreeMap<String, crate::nui_menu::Menu>,
    nui_q: Vec<(String, crate::nui_menu::Pick)>,
    adapters: BTreeSet<String>,
    /// M15b66: the resource whose menu waits for the PS5's keyboard, and what was typed so far.
    nui_typing: Option<(String, String)>,
    /// M15b76: a script began a new text since the PS5 was last told: its keyboard has to open again (KiwiRP's first, then last name).
    retype: bool,
    /// The bridge's own keyboard (osk.rs); and, after it, that its last button is still down (neither the scripts' nor the game's).
    osk: Option<crate::osk::Osk>,
    osk_off: bool,
    osk_tail: bool,
    /// M15b66: our player's wanted level as the PS5 last said, the level asked for (with its number), and each
    /// resource's highest.
    wanted: u8,
    wanted_ask: Option<(u8, std::time::Instant)>,
    wanted_serial: u8,
    wanted_caps: BTreeMap<String, u8>,
    /// M15b70: the car our player is in as the PS5 last said; a repair or flip asked for, with its number; what each
    /// resource holds of the lights and the engine (the newest counts).
    car: Option<(crate::wire::CarReport, std::time::Instant)>,
    car_ask: Option<(u8, std::time::Instant)>,
    car_serial: u8,
    car_holds: [Vec<(String, bool)>; 2],
    /// M15b72: `skin.outfit`: who asked, the body it is for, the items with their colours, its number; what the PS5 said.
    wear: Option<(String, u64, Vec<(u32, u32)>)>,
    wear_serial: u8,
    wear_said: (u8, u8, u8),
    /// M15b71: `screen.fade`.
    fades: crate::fade::Fades,
    /// M15b65: what `commands()` answers, refreshed once a second.
    commands: Vec<Json>,
    commands_at: Option<std::time::Instant>,
    /// Built-in pages (pages.rs) by resource; their callbacks waiting to go out, the answers to those, and an arrow held down
    /// (the key, when it goes again).
    pages: BTreeMap<String, Box<dyn crate::pages::Page>>,
    page_q: VecDeque<(String, &'static str, Json)>,
    page_replies: Vec<(String, &'static str, Option<String>)>,
    page_held: Option<(u32, Instant)>,
    page_clock: Option<Instant>,
    page_right: BTreeMap<String, Instant>,
    /// Where `teleport.to` is taking us, since when.
    moving: Option<([f32; 3], Instant, bool)>,
    /// XEL port: a skin.set that came too soon after the last one: sent when its time has come.
    skin_later: Option<ToPs5>,
    /// The look `skin.set` asked for with that model: what `skin.preset` says while the PS5 itself does not (xel_scene off).
    skin_look: Option<(u64, u32)>,
    /// XEL port: keys the scripts ask for, the chord now held, and what the game must not see of it.
    polled: std::collections::BTreeSet<String>,
    chords: [u32; 3],
    /// XEL port: map.marks, marker.*, seat.*, weapon.remove, health.*
    fx: crate::effects::Effects,
    anim: crate::anim::Anim,
    natives: crate::natives::Natives, // M15b75
    sounds: crate::sounds::Sounds,
    /// M15b75: what the running resources' scripts use of `wire::feat`, on any server; and a server's cars were seen.
    uses: BTreeMap<String, u16>,
    cars_used: bool,
    scene: crate::scene::Scene,
    dead: bool,
}

/// M15c: the HTML pages the PS5 can't show, drawn as panels instead. Only FasterMP's own player list
/// (roster: left box) and voice range map (voice: the hud) are known; any other page says no.
const NUI_PANELS: &[&str] = &["roster", "voice"];
/// M15b49m: named server-effect capabilities, with the least time between two uses (ms). Default on: the first 5.
const CAPS: [(&str, u64); 13] = [("fx.teleport", 1000), ("fx.skin", 1000), ("fx.map", 100), ("fx.marker", 50), ("fx.notice", 250), ("fx.car", 1000), ("fx.weapon", 1000), ("ui.menu", 0), ("fx.input", 0), ("fx.wanted", 100), ("fx.health", 0), ("fx.anim", 0), ("fx.scene", 0)];
const CAP_TELEPORT: usize = 0;
const CAP_SKIN: usize = 1;
const CAP_NOTICE: usize = 4;
const CAP_CAR: usize = 5; // M15b70: car.* on the car you drive
const CAP_MENU: usize = 7; // M15b50m: NUI pages as pad menus (nui_menu.rs)
const CAP_INPUT: usize = 8; // M15b60: input.block / input.hide_pad
const CAP_WANTED: usize = 9; // M15b66: wanted.set / clear / set_max, and the server setting it
const CAP_MAP: usize = 2; // XEL port: map.marks
const CAP_MARKER: usize = 3; // marker.set / clear
const CAP_WEAPON: usize = 6; // weapon.remove
const CAP_HEALTH: usize = 10; // health.*: off, as it goes with the PS5's switch xel_health (the functions aren't there then)
const CAP_ANIM: usize = 11; // anim.*: not there for a resource that may not
const CAP_SCENE: usize = 12; // camera.*, peds.*, ped.hide, ped.face, looks: off, as they go with the PS5's switch xel_scene; not there for a resource that may not
const CAPS_DEFAULT: u16 = 0b0011_1111_1111; // M15b75: fx.car too, as on PC
/// What a server with XEL gets on top, unless caps.txt takes it away.
const XEL_CAPS: u16 = 1 << CAP_MAP | 1 << CAP_MARKER | 1 << CAP_ANIM | 1 << CAP_SCENE | 1 << CAP_HEALTH | 1 << CAP_WEAPON | 1 << CAP_CAR;
/// FasterMP's `weapon_step`: the weapons it hands out (mods/sixm/src/resources.rs, VERIFIED).
const EQUIPMENT: &[&str] = &["13a8dc79", "362c337e", "29e48687", "0208ac5f", "027df103", "ed6e6008", "6b992eee", "d39bacd9", "517ab3f0", "25eae03c", "c24e18bf", "82ace2d4", "eba4bbde", "9b1c613c", "ccca787d"];

/// M15b64: what caps.txt allows: every resource's capabilities, and what single resources get or lose on top.
#[derive(Clone, Debug, PartialEq)]
pub struct Caps {
    all: u16,
    /// What caps.txt takes away from all: a XEL server doesn't give it back.
    deny: u16,
    /// Resource -> (allowed, denied). Denied wins, whichever line came first.
    res: BTreeMap<String, (u16, u16)>,
}
impl Default for Caps {
    fn default() -> Caps { Caps { all: CAPS_DEFAULT, deny: 0, res: BTreeMap::new() } }
}
impl Caps {
    fn bits(&self, resource: &str) -> u16 {
        let (on, off) = self.res.get(resource).copied().unwrap_or_default();
        (self.all | on) & !off
    }
    /// Without any resource's own lines: for what the server itself does.
    fn all_has(&self, k: usize) -> bool { self.all & (1 << k) != 0 }
    fn has(&self, resource: &str, k: usize) -> bool { self.bits(resource) & (1 << k) != 0 }
}
fn cap_names(bits: u16) -> String {
    let on: Vec<&str> = CAPS.iter().enumerate().filter(|(i, _)| bits & (1 << i) != 0).map(|(_, c)| c.0).collect();
    if on.is_empty() { "none".to_string() } else { on.join(" ") }
}
fn cap_bits(name: &str) -> Option<u16> {
    if name == "all" { return Some((1 << CAPS.len()) - 1); }
    CAPS.iter().position(|(c, _)| *c == name).map(|i| 1 << i)
}

/// M15b49m: caps.txt (in the bridge's folder; never sent anywhere): `<server|*> cap -cap resource:cap -resource:cap ...`,
/// `#` comments. Lines are read in order from the defaults; a line counts when its first word is `*` or this server's
/// address. `all` stands for every capability.
/// M15b64: `resource:cap` is for that resource only (no capability or resource name has a `:`, so it can't be an old
/// word). It goes on top of the general words wherever it stands, and a resource's deny wins over its allow.
/// Also returns what was ignored (line number and why; never an address).
pub fn caps_for(text: &str, server: &str) -> (Caps, Vec<String>) {
    let (mut c, mut bad) = (Caps::default(), Vec::new());
    let text = text.strip_prefix('\u{feff}').unwrap_or(text); // some Windows editors' byte-order mark
    for (i, l) in text.lines().enumerate() {
        let mut no = |why: String| if bad.len() < 20 { bad.push(format!("line {}: {why}", i + 1)); };
        let l = l.split('#').next().unwrap_or("");
        let mut w = l.split_whitespace();
        match w.next() {
            Some(k) if k == "*" || k == server => {}
            Some(k) => {
                let k = k.strip_prefix('-').unwrap_or(k);
                if cap_bits(k.rsplit(':').next().unwrap_or(k)).is_some() { no("starts with a capability, not with * or a server".into()); }
                continue;
            }
            None => continue,
        }
        for x in w {
            let (off, n) = match x.strip_prefix('-') { Some(n) => (true, n), None => (false, x) };
            let (res, n) = match n.split_once(':') { Some((r, n)) => (Some(r), n), None => (None, n) };
            let named = res.is_none_or(|r| !r.is_empty() && r.len() <= 48 && r.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
            let (true, Some(bits)) = (named, cap_bits(n)) else {
                // a server's address in the wrong place is not repeated in the log
                let address = x.parse::<std::net::IpAddr>().is_ok() || x.rsplit_once(':').is_some_and(|(_, p)| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
                let word: String = x.chars().filter(|c| c.is_ascii_graphic()).take(60).collect();
                no(if address { "an address after the first word".into() } else { format!("unknown word {word}") });
                continue;
            };
            match res {
                None => if off { c.all &= !bits; c.deny |= bits } else { c.all |= bits; c.deny &= !bits },
                Some(r) => { let e = c.res.entry(r.to_owned()).or_default(); if off { e.1 |= bits } else { e.0 |= bits } }
            }
        }
    }
    (c, bad)
}

/// M15b72: `skin.outfit`'s argument, read as PC does: `{items = {...}, variants = {{item, variant}...}}`, hashes as numbers
/// or hex text. 1 to 32 different items; a colour only for an item of the list (0: the item's own).
fn look_of(t: &Table) -> Result<Vec<(u32, u32)>, String> {
    fn hash(v: &Value) -> Result<u32, String> {
        let n = match v {
            Value::Integer(n) => u32::try_from(*n).ok(),
            Value::Number(n) if n.fract() == 0.0 && (1.0..=u32::MAX as f64).contains(n) => Some(*n as u32),
            Value::String(s) => {
                let s = s.to_string_lossy();
                let d = s.trim_start_matches("0x");
                (d.len() <= 8).then(|| u32::from_str_radix(d, 16).ok()).flatten()
            }
            _ => None,
        };
        n.filter(|&n| n != 0).ok_or_else(|| "skin.outfit: an item is a whole number or hex text, not 0".to_owned())
    }
    let list = |name: &str| -> Result<Vec<Value>, String> {
        match t.get::<Value>(name).map_err(|e| e.to_string())? {
            Value::Nil => Ok(Vec::new()),
            Value::Table(l) => l.sequence_values::<Value>().take(33).collect::<mlua::Result<_>>().map_err(|e| e.to_string()),
            _ => Err(format!("skin.outfit: {name} is a list")),
        }
    };
    let mut out: Vec<(u32, u32)> = Vec::new();
    for v in list("items")? { let i = hash(&v)?; if !out.iter().any(|o| o.0 == i) { out.push((i, 0)); } }
    if out.is_empty() || out.len() > 32 { return Err("skin.outfit: 1 to 32 items".into()); }
    for p in list("variants")? {
        let Value::Table(p) = p else { return Err("skin.outfit: a variant is {item, variant}".into()) };
        let get = |k: i32| p.get::<Value>(k).map_err(|e| e.to_string()).and_then(|v| hash(&v));
        let (i, c) = (get(1)?, get(2)?);
        out.iter_mut().find(|o| o.0 == i).ok_or("skin.outfit: a variant is for an item of the list")?.1 = c;
    }
    Ok(out)
}

/// M15b71: seconds, for `screen.fade`.
fn fade_clock() -> f64 {
    static T0: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    T0.get_or_init(std::time::Instant::now).elapsed().as_secs_f64()
}

/// A look's key as `skin.preset` writes it: 8 hex digits.
fn look_key(t: &str) -> Option<u32> { if t.len() != 8 { return None; } u32::from_str_radix(t, 16).ok() }

/// XEL port: a capability without `cap`'s pause and error, for calls that answer false where they can't be done.
fn allowed(s: &mut Shared, owner: &str, k: usize) -> bool {
    let ok = s.caps.has(owner, k);
    if !ok && s.cap_said.insert((owner.to_owned(), k)) { log!("capability off: {} ({owner}); allow it in caps.txt", CAPS[k].0); }
    ok
}

/// M15b70: fx.car without `cap`'s pause between two uses: these calls are safe every frame, as on PC.
fn car_allowed(s: &mut Shared, owner: &str) -> bool {
    let ok = s.caps.has(owner, CAP_CAR);
    if !ok && s.cap_said.insert((owner.to_owned(), CAP_CAR)) { log!("capability off: fx.car ({owner}): car.* does nothing; allow it in caps.txt"); }
    ok
}

/// M15b49m: the gate every server effect passes first (Duo checks again): allowed here, and not too soon.
/// `owner` is the resource whose VM the calling function was made for, so handlers, callbacks and timers count as their own.
/// The time between two uses is for all resources together: they share one player.
fn cap(s: &mut Shared, owner: &str, k: usize) -> mlua::Result<()> {
    let (name, gap) = CAPS[k];
    if !s.caps.has(owner, k) {
        if s.cap_said.insert((owner.to_owned(), k)) {
            log!("capability off: {name} (resource {owner})");
            let who: String = ps5_words(owner).chars().take(48).collect();
            s.to_ps5.push(ToPs5::Notify(format!("Resource {who} asked for {name} (off in caps.txt)"), 5000));
        }
        return Err(mlua::Error::runtime(format!("capability off: {name} (resource {owner})")));
    }
    let now = std::time::Instant::now();
    if s.cap_last[k].is_some_and(|t| now.duration_since(t) < std::time::Duration::from_millis(gap)) {
        return Err(mlua::Error::runtime(format!("{name}: too fast (one each {gap} ms)")));
    }
    s.cap_last[k] = Some(now);
    Ok(())
}

/// M15b59 (195): the PS5 can't play the server's radio station or gestures; not offered, so the server sends no
/// station audio and other players' gesture invites aren't left waiting for us.
pub const OFFER_STATION_AUDIO: bool = false;
pub const OFFER_GESTURES: bool = false;
pub fn offer_195() {
    use std::sync::atomic::Ordering::Relaxed;
    larp_net::client::OFFER_STATION_AUDIO.store(OFFER_STATION_AUDIO, Relaxed);
    larp_net::client::OFFER_GESTURES.store(OFFER_GESTURES, Relaxed);
}
/// M15b59: what this client offers in Hello `mod_v1`, as larp-net builds it (for the test).
#[cfg(test)]
pub fn offered_bits() -> u32 {
    use larp_net::world as w;
    let mut out = 0;
    if !OFFER_STATION_AUDIO { out |= w::STATION_AUDIO; }
    if !OFFER_GESTURES { out |= w::GESTURES | w::GESTURE_READY; }
    w::offer_without(out).unwrap_or(0)
}

/// M15b59 (195): declared maps and models in a bundle (`.sixm-content-v1`) do nothing on the PS5; they are
/// dropped before the bundle is cached or run.
pub const STRIP_CONTENT: bool = true;
/// M15b59: `resources-cache` stays under this; the least recently written files go first.
pub const CACHE_CAP: u64 = 64 * 1024 * 1024;
/// M15b59: chat.filter_swearing's answer (the PS5 player has no setting for it: on).
pub const CHAT_FILTER_SWEARING: bool = true;

/// M15b59: 195 client APIs the PS5 can't do: no-ops, noted once per resource and function (as NUI_STUBS).
/// Each answers nil (falsy), which the shipped scripts read as "not playing / not available".
const NOOP_APIS: &[(&str, &str)] = &[
    ("station", "name"), ("station", "tune"), ("station", "tuned"),
    ("light", "set"), ("light", "clear"),
    ("hud", "visible"), ("discord", "presence"),
    ("voice", "settings"),
];

fn is_content_path(p: &str) -> bool {
    let l = p.to_ascii_lowercase();
    (l.starts_with("maps/") && l.ends_with(".map.json")) || (l.starts_with("models/") && l.ends_with(".model.json"))
}

/// Drops a bundle's declared content files and their index (never a script). The bytes dropped.
pub fn strip_content(b: &mut Bundle) -> usize {
    if !STRIP_CONTENT { return 0; }
    let mut gone: Vec<String> = match sixm_script::content::declared(&b.files) {
        Ok((maps, models)) => maps.iter().chain(models.iter()).map(|(p, _)| (*p).clone()).collect(),
        Err(_) => Vec::new(),
    };
    gone.extend(b.files.keys().filter(|p| is_content_path(p) || p.as_str() == sixm_script::content::INDEX).cloned());
    gone.retain(|p| !b.scripts.contains(p));
    gone.into_iter().filter_map(|p| b.files.remove(&p).map(|t| p.len() + t.len())).sum()
}

/// Removes the oldest `*.json` files in `dir` until the rest fit in `cap` bytes (`keep` is never removed).
pub fn evict(dir: &std::path::Path, cap: u64, keep: &std::path::Path) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = rd.flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| { let m = e.metadata().ok()?; Some((m.modified().ok()?, m.len(), e.path())) })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort();
    let mut n = 0;
    for (_, len, path) in files {
        if total <= cap { break; }
        if path == keep { continue; }
        if std::fs::remove_file(&path).is_ok() { total -= len; n += 1; }
    }
    n
}

/// M15b59: voice mutes and who talked lately, from what this bridge sent and heard (voice.rs fills it).
pub mod talk {
    use std::collections::{BTreeSet, HashMap};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    pub const WINDOW: Duration = Duration::from_millis(400);
    static MUTED: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());
    static HEARD: Mutex<Option<HashMap<u32, Instant>>> = Mutex::new(None);
    static SENT: Mutex<Option<Instant>> = Mutex::new(None);
    pub fn mutes() -> Vec<u32> { MUTED.lock().unwrap_or_else(|e| e.into_inner()).iter().copied().collect() }
    pub fn muted(id: u32) -> bool { MUTED.lock().unwrap_or_else(|e| e.into_inner()).contains(&id) }
    pub fn set_muted(id: u32, mute: bool) {
        let mut m = MUTED.lock().unwrap_or_else(|e| e.into_inner());
        if mute { m.insert(id); } else { m.remove(&id); }
    }
    #[allow(dead_code)]
    pub fn heard(id: u32) { HEARD.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(id, Instant::now()); }
    #[allow(dead_code)]
    pub fn sent() { *SENT.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now()); }
    pub fn talking(id: Option<u32>) -> bool {
        let at = match id {
            Some(id) => HEARD.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|h| h.get(&id).copied()),
            None => *SENT.lock().unwrap_or_else(|e| e.into_inner()),
        };
        at.is_some_and(|t| t.elapsed() <= WINDOW) && !id.is_some_and(muted)
    }
}

/// Robust (b194r): NUI functions other resources may call; harmless no-ops here (SendNUIMessage, IsNuiReady
/// and IsNuiFocused have their own answers).
const NUI_STUBS: &[&str] = &[
    "RegisterNUICallback", "RegisterNuiCallbackType", "RegisterNuiCallback", "SetNuiFocus", "SetNuiFocusKeepInput",
    "SetNuiCursorLocation", "SetCursorLocation", "SendNuiMessage", "DoesNuiExist", "CloseNui",
    "SetNuiPersistent", "SetNuiVisible", "SetNuiRect", // M15b43m: xel_character, xel_core call these unguarded
];

fn roster_panel(head: &Json, rows: &[Json]) -> Panel {
    let cut = |t: &str, n: usize| -> String { t.chars().filter(|c| !c.is_control()).take(n).collect() };
    let mut title = vec![(0, format!("Players ({})", rows.len()), Tone::Named(1))];
    if let Some(ms) = head["latency"].as_u64() { title.push((22, format!("ping {ms} ms"), Tone::Named(2))); }
    let mut out = vec![Row { band: 1, spans: title }];
    for r in rows.iter().take(17) {
        let me = r["self"].as_bool() == Some(true);
        let mut spans = vec![(0, format!("#{}", r["id"].as_u64().unwrap_or(0)), Tone::Named(3)), (7, cut(r["name"].as_str().unwrap_or("?"), 26), Tone::Named(if me { 6 } else { 0 }))];
        if me { spans.push((34, "you".into(), Tone::Named(2))); }
        if r["muted"].as_bool() == Some(true) { spans.push((34, "muted".into(), Tone::Named(5))); }
        out.push(Row { band: 0, spans });
    }
    if rows.len() > 17 { out.push(Row { band: 0, spans: vec![(0, format!("and {} more", rows.len() - 17), Tone::Named(2))] }); }
    let close = head["closeKey"].as_str().map(|k| format!("{k} or Circle closes")).unwrap_or_else(|| "Circle closes".into());
    out.push(Row { band: 0, spans: vec![(0, close, Tone::Named(2))] });
    Panel { columns: 40, rows: out, look: vec![] }
}

fn voicemap_panel(map: &Json) -> Panel {
    let metres = map["metres"].as_f64().unwrap_or(0.0);
    let mut out = vec![Row { band: 1, spans: vec![(0, format!("Voice range {metres:.0} m"), Tone::Named(1))] }];
    let mut rows: Vec<&Json> = map["rows"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
    rows.sort_by(|a, b| a["d"].as_f64().unwrap_or(1e9).total_cmp(&b["d"].as_f64().unwrap_or(1e9)));
    if rows.is_empty() { out.push(Row { band: 0, spans: vec![(0, "no one near".into(), Tone::Named(2))] }); }
    for r in rows.iter().take(10) {
        let inside = r["inside"].as_bool() == Some(true);
        let name: String = r["name"].as_str().unwrap_or("?").chars().filter(|c| !c.is_control()).take(20).collect();
        out.push(Row { band: 0, spans: vec![(0, name, Tone::Named(if inside { 4 } else { 2 })), (22, format!("{:.0} m", r["d"].as_f64().unwrap_or(0.0)), Tone::Named(3)),
            (29, if inside { "in range" } else { "out" }.into(), Tone::Named(if inside { 4 } else { 2 }))] });
    }
    Panel { columns: 38, rows: out, look: vec![] }
}

/// FasterMP's menu pages (mods/sixm/src/resources.rs `MenuPages`, p11.197): each resource may publish
/// one page; the stock F3 menu (the peds resource) lists them and picks a row, which goes back to
/// its resource as the `menu_select` event.
#[derive(Default)]
struct MenuPages {
    removed: u64,
    epoch: u64,
    pages: BTreeMap<String, (u64, Json)>,
    pending: Option<(String, u64, String)>,
}

fn valid_page(page: &Json) -> bool {
    fn text(v: &Json, max: usize) -> bool {
        v.as_str().is_some_and(|s| s.len() <= max && !s.trim().is_empty() && !s.contains(char::is_control))
    }
    let Some(rows) = page["rows"].as_array() else { return false };
    let mut ids = BTreeSet::new();
    text(&page["title"], 48) && page.as_object().is_some_and(|m| m.len() == 2)
        && (1..=100).contains(&rows.len()) && rows.iter().all(|row| {
            let Some(id) = row["id"].as_str() else { return false };
            !id.is_empty() && id.len() <= 48 && ids.insert(id)
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                && text(&row["label"], 80)
                && row.as_object().is_some_and(|m| m.iter().all(|(k, v)| match k.as_str() {
                    "id" | "label" => true,
                    "admin" | "state" => v.is_boolean(),
                    "number" => v.as_f64().is_some_and(|n| n.abs() <= 1e6 && n.fract() == 0.0),
                    _ => false,
                }))
        })
}

impl MenuPages {
    fn withdraw(&mut self, owner: &str) {
        if self.pages.remove(owner).is_some() { self.removed += 1; }
        if owner == "peds" || self.pending.as_ref().is_some_and(|p| p.0 == owner) { self.pending = None; }
    }
    fn publish(&mut self, owner: &str, page: Json) -> bool {
        if !valid_page(&page) { return false; }
        if let Some((_, old)) = self.pages.get_mut(owner) {
            let a = old["rows"].as_array().unwrap();
            let b = page["rows"].as_array().unwrap();
            // display-only changes keep the page's revision (a pick made on it stays good)
            if old["title"] == page["title"] && a.len() == b.len()
                && a.iter().zip(b).all(|(x, y)| ["id", "label", "admin"].iter().all(|k| x[*k] == y[*k])) {
                *old = page;
                return true;
            }
        }
        if self.pages.len() >= 64 && !self.pages.contains_key(owner) { return false; }
        self.epoch += 1;
        self.pages.insert(owner.to_owned(), (self.epoch, page));
        true
    }
    fn pick(&mut self, owner: String, rev: u64, id: String) -> bool {
        let Some((version, page)) = self.pages.get(&owner) else { return false };
        if self.pending.is_some() || *version != rev || !page["rows"].as_array().unwrap().iter().any(|row| row["id"] == id) {
            return false;
        }
        self.pending = Some((owner, rev, id));
        true
    }
    fn take(&mut self) -> Option<(String, String)> {
        let (owner, rev, id) = self.pending.take()?;
        (self.pages.get(&owner)?.0 == rev).then_some((owner, id))
    }
}

/// FasterMP's actions (mods/sixm/src/keys.rs, p11.197): id, the key name scripts use for it, and its
/// controller combo on the PS5 (PS layout). FasterMP's own pad defaults, Xbox names turned into PS
/// buttons; the actions FasterMP leaves without a pad button get one here, marked "PS5".
pub const ACTIONS: &[(&str, &str, u32)] = {
    use pad::*;
    &[
        ("menu", "f8", R1 | UP),           // the server browser
        ("console", "f9", 0),              // FasterMP's console: on the PS5, commands go through chat ("/")
        ("ride", "h", R1 | RIGHT),
        ("spawn", "f3", L1 | LEFT),        // the F3 menu (peds): peds, cars, and every resource's page
        ("chat", "t", L1 | RIGHT),
        ("command_chat", "slash", L1 | UP),// PS5: chat opened with "/" typed
        ("roster", "grave", R1 | DOWN),    // the player list
        ("talk", "n", TOUCHPAD),           // PS5: hold the touchpad to talk
        ("up", "up", UP),
        ("down", "down", DOWN),
        ("left", "left", LEFT),
        ("right", "right", RIGHT),
        ("accept", "enter", CROSS),
        ("back", "escape", CIRCLE),
        ("secondary", "r", SQUARE),
        ("tertiary", "m", TRIANGLE),
        ("page_up", "pageup", L1),         // a tap of L1
        ("page_down", "pagedown", R1),     // a tap of R1
        ("hotmic", "", R1 | LEFT),         // PS5: hot mic on / off
        ("voicemap", "f11", L1 | DOWN),    // PS5: the voice range map
    ]
};

pub fn action(id: &str) -> Option<(&'static str, u32)> {
    ACTIONS.iter().find(|a| a.0 == id).map(|a| (a.1, a.2))
}

const MODS: u32 = pad::L1 | pad::R1;
fn primary(b: u32) -> u32 {
    if b & !MODS == 0 { b } else { b & !MODS }
}
/// keys.rs `pad_matches`: the combo is held, and L1/R1 are held exactly as the combo says
/// (so R1 + Up is not also Up).
fn pad_matches(held: u32, b: u32) -> bool {
    if b == 0 || held & b != b { return false; }
    let p = primary(b);
    p == b && b & MODS != 0 || held & MODS == b & MODS
}
/// Whether the action with combo `b` was pressed this tick: L1 or R1 alone is a tap; anything else
/// is its button going down with the right modifiers held (keys.rs `pad_edge_matches`).
pub fn pad_action(pressed: u32, held: u32, taps: u32, b: u32) -> bool {
    if b == 0 { return false; }
    if b & !MODS == 0 { return taps & b != 0; }
    let p = primary(b);
    pressed & p != 0 && pad_matches(held | p, b)
}
/// How a combo is shown (scripts put it in hints: "Open L1 + Left again").
pub fn pad_label(b: u32) -> String {
    use pad::*;
    if b == 0 { return "unbound".into(); }
    let name = |x: u32| match x {
        UP => "Up", DOWN => "Down", LEFT => "Left", RIGHT => "Right", CROSS => "Cross", CIRCLE => "Circle",
        SQUARE => "Square", TRIANGLE => "Triangle", L1 => "L1", R1 => "R1", TOUCHPAD => "Touchpad", OPTIONS => "Options",
        _ => "?",
    };
    let p = primary(b);
    let m = b & !p;
    if m == 0 { name(p).into() } else if m == MODS { format!("L1 + R1 + {}", name(p)) } else { format!("{} + {}", name(m), name(p)) }
}

/// What FiveM scripts are answered from.
#[derive(Clone)]
struct Known(Rc<RefCell<Shared>>);
impl crate::fivem::World for Known {
    fn me(&self) -> Option<u32> { self.0.borrow().me.as_ref().map(|m| m.0) }
    fn state(&self, id: u32) -> Option<larp_net::proto::PlayerState> {
        let s = self.0.borrow();
        if s.me.as_ref().is_some_and(|m| m.0 == id) { return s.own_state.clone(); }
        s.view.as_ref()?.states.get(&id).map(|x| x.0.clone())
    }
    fn ids(&self) -> Vec<u32> {
        let s = self.0.borrow();
        s.me.iter().map(|m| m.0).chain(s.view.iter().flat_map(|v| v.states.keys().copied())).collect()
    }
    fn body(&self) -> u32 { self.0.borrow().bodies }
    fn health(&self) -> Option<(i32, i32)> { self.0.borrow().fx.health_now().map(|h| (h.now, h.most)) }
    fn camera(&self) -> Option<crate::scene::Shot> { self.0.borrow().scene.view() }
}

impl Shared {
    /// Sounds are heard from the camera if the PS5 told it lately, else from the player.
    fn ears(&mut self) { use crate::sounds::Ear; let ear = self.scene.view().map(|v| Ear { at: v.at, heading: Some(v.heading) }).or(self.own.map(|o| Ear { at: o.0, heading: None })); self.sounds.hear_from(ear); }

    /// XEL port: our player as the rules of effects.rs need them.
    fn own_now(&self) -> crate::effects::Me {
        crate::effects::Me { pos: self.own.map(|o| o.0), in_car: self.in_car, dead: self.dead, moving: self.moving.is_some_and(|m| m.1.elapsed().as_secs() < 15) }
    }
    /// M15b70: the last car report, while it's fresh.
    fn car_now(&self) -> Option<crate::wire::CarReport> {
        self.car.filter(|(_, at)| at.elapsed().as_millis() < 2500).map(|c| c.0)
    }
    fn car_hold(&mut self, owner: &str, k: usize, want: Option<bool>) {
        self.car_holds[k].retain(|(o, _)| o != owner);
        if let Some(on) = want { self.car_holds[k].push((owner.to_owned(), on)); }
    }
    /// `car.repair` and `car.flip`, by PC's rules and words; the Duo checks again.
    fn car_act(&mut self, action: u8) -> Result<(), &'static str> {
        let unavailable = "Stop in the driver's seat of your own car in free roam.";
        let c = self.car_now().filter(|c| c.driving).ok_or(unavailable)?;
        if action == 1 && c.body >= 0.999 && c.parts == 0 { return Err("The car is not damaged."); }
        if !c.still { return Err("Stop the car first."); }
        if action == 2 {
            if let (Some((at, _)), Some(v)) = (self.own, self.view.as_ref()) {
                let near = v.states.iter().any(|(id, (s, _))| Some(*id) != v.id && (0..3).map(|i| (s.pos[i] - at[i]).powi(2)).sum::<f32>() <= 9.0);
                if near { return Err("Another player is too close. Give them room first."); }
            }
            if !c.on_side { return Err("The car needs to be on its side or roof."); }
        }
        // asked every frame: the one on its way counts
        if self.car_ask.is_some_and(|(a, at)| a == action && at.elapsed().as_millis() < 1500) { return Ok(()); }
        self.car_serial = self.car_serial.wrapping_add(1);
        self.car_ask = Some((action, std::time::Instant::now()));
        Ok(())
    }
    /// M15b66: a level to set; sent until the PS5 has surely seen it.
    fn ask_wanted(&mut self, level: u8) {
        self.wanted_serial = self.wanted_serial.wrapping_add(1);
        self.wanted_ask = Some((level, std::time::Instant::now()));
    }
    /// The highest level allowed now: the server's and every resource's.
    fn wanted_max(&self) -> u8 {
        let world = self.view.as_ref().and_then(|v| v.world_now().map(|w| w.effective_max_wanted_with(v.mod_bits))).unwrap_or(6);
        self.wanted_caps.values().copied().chain([world]).min().unwrap_or(6)
    }

    fn put(&mut self, k: u8, owner: &str, p: Option<Panel>) {
        let k = (k as usize).min(1);
        match p {
            Some(p) => { self.panel_clock += 1; let c = self.panel_clock; self.panels[k].insert(owner.to_owned(), (c, p)); }
            None => { self.panels[k].remove(owner); }
        }
    }
    /// Does this resource hold the controller?
    fn holds(&self, who: &str) -> bool { self.capture.contains(who) || self.nui_focus.contains(who) }
    /// Seconds on the pages' clock.
    fn page_now(&mut self) -> f64 { self.page_clock.get_or_insert_with(Instant::now).elapsed().as_secs_f64() }
    /// What a page asked for. Its panels are drawn again after.
    fn page_acts(&mut self, owner: &str, acts: Vec<crate::pages::Act>) {
        use crate::pages::Act;
        for a in acts {
            match a {
                Act::Post(route, data) => if self.page_q.len() < 256 { self.page_q.push_back((owner.to_owned(), route, data)); },
                Act::Type => self.nui_typing = Some((owner.to_owned(), String::new())),
                Act::Notify(t, ms) => self.to_ps5.push(ToPs5::Notify(ps5_words(&crate::pages::plain(&t)).chars().take(300).collect(), ms.clamp(500, 15_000))),
            }
        }
        self.page_draw(owner);
    }
    /// The pad to the built-in page that has the controller and is on screen. An arrow held down goes on by itself.
    fn page_pad(&mut self, pressed: u32, down: u32, typing: bool) {
        use crate::pages::Key;
        let Some(o) = self.surfaces[0].clone().filter(|o| !typing && !self.overlay && self.nui_focus.contains(o) && self.pages.contains_key(o)) else { self.page_held = None; return };
        const KEYS: [(u32, Key); 8] = [(pad::UP, Key::Up), (pad::DOWN, Key::Down), (pad::LEFT, Key::Left), (pad::RIGHT, Key::Right), (pad::CROSS, Key::Accept), (pad::CIRCLE, Key::Back), (pad::SQUARE, Key::Secondary), (pad::TRIANGLE, Key::Tertiary)];
        let mut go = vec![];
        // with L1 or R1 held it is a chord, somebody else's key
        if down & MODS == 0 { go.extend(KEYS.iter().filter(|k| pressed & k.0 != 0).map(|k| k.1)); }
        if self.taps & pad::L1 != 0 { go.push(Key::PageUp); }
        if self.taps & pad::R1 != 0 { go.push(Key::PageDown); }
        let now = Instant::now();
        let arrow = pressed & (pad::UP | pad::DOWN | pad::LEFT | pad::RIGHT);
        if arrow != 0 && down & MODS == 0 { self.page_held = Some((arrow, now + Duration::from_millis(400))); }
        else if let Some((b, at)) = self.page_held {
            if down & b != b || down & MODS != 0 { self.page_held = None; }
            else if now >= at { self.page_held = Some((b, now + Duration::from_millis(80))); go.extend(KEYS.iter().filter(|k| b & k.0 != 0).map(|k| k.1)); }
        }
        let t = self.page_now();
        for k in go {
            let acts = self.pages.get_mut(&o).map(|p| p.press(k, t)).unwrap_or_default();
            self.page_acts(&o, acts);
        }
    }
    fn page_draw(&mut self, owner: &str) {
        let now = self.page_now();
        let Some(p) = self.pages.get(owner) else { return };
        let new = [p.left(now), p.right(now)];
        for (k, p) in new.into_iter().enumerate() {
            if self.panels[k].get(owner).map(|x| &x.1) == p.as_ref() { continue; }
            // a speedometer changes all the time: ten panels a second are enough
            if k == 1 && p.is_some() {
                if self.page_right.get(owner).is_some_and(|t| t.elapsed().as_millis() < 100) { continue; }
                self.page_right.insert(owner.to_owned(), Instant::now());
            }
            self.put(k as u8, owner, p);
        }
    }
    /// What each surface shows: the panel of a resource that holds the controller (a menu, the open
    /// chat box) wins, else the newest; only changes go to the PS5. A built-in page's menu goes before panels that are only
    /// to read, and on the right its lines go under another resource's (on PC both show).
    fn arbitrate(&mut self) {
        for k in 0..2 {
            let rank = |o: &String| (self.holds(o), match self.pages.get(o) { None => 1, Some(p) if k == 0 && !p.quiet() => 2, _ => 0 });
            let pick = self.panels[k].iter().max_by_key(|(o, (c, _))| (rank(o), *c)).map(|(o, (_, p))| (o.clone(), p.clone()));
            self.surfaces[k] = pick.as_ref().map(|x| x.0.clone());
            let mut p = pick.map(|x| x.1);
            if let (1, Some(p), Some(top)) = (k, &mut p, &self.surfaces[1]) {
                for (_, (_, more)) in self.panels[1].iter().filter(|(o, _)| *o != top && self.pages.contains_key(*o)) {
                    p.columns = p.columns.max(more.columns);
                    p.rows.extend(more.rows.iter().take(12usize.saturating_sub(p.rows.len())).cloned());
                }
            }
            if let (0, Some(o)) = (k, &self.osk) { p = Some(o.draw()); }
            if p != self.sent[k] {
                self.sent[k] = p.clone();
                self.to_ps5.push(ToPs5::Panel(k as u8, p));
            }
        }
    }
    fn typing(&self, who: &str) -> bool {
        self.text.last().is_some_and(|w| w == who)
    }
    fn others_typing(&self, who: &str) -> bool {
        !self.text.is_empty() && !self.typing(who)
    }
    /// M15b60: whether the pad's key chords are `who`'s to see: not under the server browser or a page (as on PC),
    /// nor while another resource has the typing.
    fn chords(&self, who: &str) -> bool {
        !self.overlay && self.nui_focus.is_empty() && !self.others_typing(who)
    }
}

/// PS5 pad bits (the PS layout of the LDP1 packet / scePad): what the
/// FasterMP names mean. Xbox A = cross, B = circle, X = square, Y = triangle.
pub mod pad {
    pub const UP: u32 = 0x0010;
    pub const RIGHT: u32 = 0x0020;
    pub const DOWN: u32 = 0x0040;
    pub const LEFT: u32 = 0x0080;
    pub const L1: u32 = 0x0400;
    pub const R1: u32 = 0x0800;
    pub const TRIANGLE: u32 = 0x1000;
    pub const CIRCLE: u32 = 0x2000;
    pub const CROSS: u32 = 0x4000;
    pub const SQUARE: u32 = 0x8000;
    pub const L2: u32 = 0x0100;
    pub const R2: u32 = 0x0200;
    pub const L3: u32 = 0x0002;
    pub const R3: u32 = 0x0004;
    pub const OPTIONS: u32 = 0x0008;
    pub const TOUCHPAD: u32 = 0x100000;
}

fn pad_bits(name: &str) -> Option<(u32, u32)> {
    use pad::*;
    Some(match name {
        "a" => (CROSS, 0),
        "b" => (CIRCLE, 0),
        "x" => (SQUARE, 0),
        "y" => (TRIANGLE, 0),
        "up" => (UP, 0),
        "down" => (DOWN, 0),
        "left" => (LEFT, 0),
        "right" => (RIGHT, 0),
        "rb+up" => (UP, R1),
        "rb+down" => (DOWN, R1),
        "lb+left" => (LEFT, L1),
        "lb+right" => (RIGHT, L1),
        "lb" => (L1, 0),
        "rb" => (R1, 0),
        _ => return None,
    })
}

/// M15b60: as on PC, a key no keyboard has is the script's error.
fn key_name(k: &str) -> mlua::Result<String> {
    crate::keymap::canon(k).ok_or_else(|| mlua::Error::runtime(format!("no key `{k}`")))
}

struct Running {
    vm: Vm,
    hash: String,
    /// Script errors lately: (window start, count). Too many too fast and the resource is switched off.
    errors: (Instant, u32),
}

/// A resource that throws this many errors within ERROR_WINDOW is stopped and not started again (until
/// the server sends a different version): one bad resource must not cost the PS5 player the others.
const MAX_ERRORS: u32 = 25;
const ERROR_WINDOW: Duration = Duration::from_secs(60);

pub struct Host {
    running: BTreeMap<String, Running>,
    wanted: BTreeMap<String, String>,
    /// Resources switched off after too many errors, or that failed to start: name -> hash. Not retried
    /// at the same hash (a server's resource list arrives again at every join).
    disabled: BTreeMap<String, String>,
    shared: Rc<RefCell<Shared>>,
    cache: PathBuf,
    /// Lines for the log / the companion page's console.
    pub lines: VecDeque<String>,
}

fn tone(v: &Value) -> Tone {
    match v {
        Value::String(s) => Tone::Named(match s.to_str().map(|s| s.to_owned()).unwrap_or_default().as_str() {
            "heading" => 1,
            "dim" => 2,
            "value" => 3,
            "good" => 4,
            "warn" => 5,
            "accent" => 6,
            "red" => 7,
            _ => 0,
        }),
        Value::Table(t) => {
            let c = |i: usize| t.raw_get::<f64>(i).unwrap_or(255.0).clamp(0.0, 255.0) as u8;
            Tone::Rgb(c(1), c(2), c(3))
        }
        _ => Tone::Named(0),
    }
}

fn surface(name: &str) -> mlua::Result<u8> {
    match name {
        "left" | "menu" => Ok(0),
        "hud" | "right" => Ok(1),
        _ => Err(mlua::Error::runtime(format!("no surface `{name}` (left or hud)"))),
    }
}

/// M15c: the bundled scripts' keyboard hints, as the PS5 player presses them (exact phrases only:
/// a chat line that happens to say "Enter" stays as it is). Longest first.
const PS5_HINTS: &[(&str, &str)] = &[
    ("Enter: send | Esc: close | Tab: complete | Up/Down: what you sent | PgUp/PgDn: scroll",
     "Send: send | Cancel: close | Up/Down: what you sent | L1/R1: scroll"),
    ("  Enter pick  Bksp back  F3 close", "  Cross pick  Circle back  L1+Left close"),
    ("F3, Map marker, or /meet go", "L1+Left, Map marker, or /meet go"),
    ("Up/Down to choose, Esc to leave", "Up/Down to choose, Circle to leave"),
    ("Open F3 again.", "Open L1+Left again."),
    ("E: set the start line", "Left: set the start line"),
    ("/help Enter Esc", "/help Send Cancel"),
    ("Esc to leave", "Circle to leave"),
];
pub fn ps5_words(t: &str) -> String {
    for (a, b) in PS5_HINTS {
        if t.contains(a) { return t.replace(a, b); }
    }
    t.to_string()
}

/// A script's rows as a panel (FasterMP's limits: 40 rows, 32 spans, 200 chars).
fn panel(columns: u16, rows: Table) -> mlua::Result<Panel> {
    let mut p = Panel { columns: columns.clamp(4, 120), rows: Vec::new(), look: vec![] };
    for row in rows.sequence_values::<Table>().take(40) {
        let row = row?;
        let band = match row.raw_get::<Option<String>>("band")?.as_deref() {
            Some("title") => 1,
            Some("selected") => 2,
            Some("rule") => 3,
            Some("head") => 4,
            _ => 0,
        };
        let mut spans = Vec::new();
        if let Some(list) = row.raw_get::<Option<Table>>("spans")? {
            for span in list.sequence_values::<Table>().take(32) {
                let span = span?;
                let col = span.raw_get::<Option<f64>>(1)?.unwrap_or(0.0).clamp(0.0, 200.0) as u16;
                let text: String = ps5_words(&span.raw_get::<Option<String>>(2)?.unwrap_or_default()).chars().take(200).collect();
                spans.push((col, text, tone(&span.raw_get::<Value>(3)?)));
            }
        }
        p.rows.push(Row { band, spans });
    }
    Ok(p)
}

/// M15b50m: a resource's fallback menu taken down (its page lost the controller).
fn menu_off(s: &mut Shared, owner: &str) {
    s.nui_focus.remove(owner);
    s.capture.remove(owner);
    s.nui_menus.remove(owner);
    if s.nui_typing.as_ref().is_some_and(|t| t.0 == owner) { s.nui_typing = None; }
    s.put(0, owner, None);
}
/// The NUI callbacks a resource registered (vm.enable_nui_callbacks' table), sorted.
fn nui_callbacks(lua: &mlua::Lua) -> Vec<String> {
    let Ok(t) = lua.named_registry_value::<Table>("sixm:nui:handlers") else { return Vec::new() };
    let mut v: Vec<String> = t.pairs::<String, Value>().filter_map(|p| p.ok().map(|p| p.0)).take(128).collect();
    v.sort();
    v
}

/// The resource that makes a server a XEL one.
const XEL: &str = "xel_core";

impl Shared {
    /// Whether this is a XEL session: the server runs it and the PS5 doesn't refuse.
    fn xel_on(&self) -> bool { self.xel && self.able != Some(false) }
    fn caps_now(&mut self) {
        self.caps = self.file_caps.clone();
        if self.xel_on() || (!self.uses.is_empty() && self.able != Some(false)) { self.caps.all |= XEL_CAPS & !self.caps.deny; }
    }
    /// What the PS5 has to have on for this server (`wire::feat`).
    fn features(&self) -> u16 {
        use crate::wire::feat::*;
        if self.able == Some(false) { return 0; }
        let any = |k: usize| self.caps.all & (1 << k) != 0 || self.caps.res.values().any(|(on, off)| on & !off & (1 << k) != 0);
        let mut m = if self.weapon_used && any(CAP_WEAPON) { WEAPON } else { 0 };
        if self.cars_used { m |= CARS; }
        if self.panel_clock > 0 || self.osk.is_some() { m |= TEXT; } // panels in the game's font, on any server (M15b76)
        let uses = self.uses.values().fold(0, |m, u| m | u);
        for (f, ok) in [(FX, any(CAP_MAP) || any(CAP_MARKER) || any(CAP_CAR)), (ANIM, any(CAP_ANIM)), (SCENE, any(CAP_SCENE)), (HEALTH, any(CAP_HEALTH)), (LOOKS, any(CAP_SKIN))] {
            if uses & f != 0 && ok { m |= f; }
        }
        if self.xel_on() {
            m |= TEXT | CARS | LOOKS;
            if any(CAP_MAP) || any(CAP_MARKER) || any(CAP_CAR) { m |= FX; }
            for (k, f) in [(CAP_ANIM, ANIM), (CAP_SCENE, SCENE), (CAP_HEALTH, HEALTH), (CAP_WEAPON, WEAPON)] { if any(k) { m |= f; } }
        }
        m
    }
    /// FasterMP's `weapon_step` with its words: a weapon's 8 hex digits begin, nil asks how it goes.
    fn weapon_step(&mut self, key: Option<&str>) -> &'static str {
        let odd = "Equipment change not confirmed.";
        if self.own.is_none() { return "Not in the world yet."; }
        if self.dead || self.in_car { self.equip.2 = None; return "Equipment needs free roam, alive and on foot."; }
        let Some(since) = self.equip.2 else {
            let Some(hash) = key.filter(|k| EQUIPMENT.contains(k)).and_then(|k| u32::from_str_radix(k, 16).ok()) else { return odd };
            self.weapon_used = true;
            self.fx.weapon_kept(hash);
            self.equip = (self.equip.0.wrapping_add(1), hash, Some(Instant::now()));
            self.equip_said = None;
            return "waiting";
        };
        let said = self.equip_said.filter(|s| s.0 == self.equip.0).map(|s| s.1);
        if key.is_some() { self.equip.2 = None; return odd; }
        let word = match said {
            Some(1) => "Equipment selected.",
            Some(3) => "Couldn't confirm it was selected. Try choosing it again.",
            Some(4) => "Equipment needs free roam, alive and on foot.",
            Some(5) => odd,
            None if since.elapsed() < Duration::from_secs(5) => return "waiting",
            _ => "Couldn't confirm delivery. You may already carry too many of that kind.",
        };
        self.equip.2 = None;
        word
    }
    /// Every quarter of a second while it is under way (it is lost on the way now and then), and then no more.
    fn equip_out(&mut self) -> Option<Vec<u8>> {
        self.equip.2?;
        if self.equip_at.is_some_and(|(n, t)| n == self.equip.0 && t.elapsed() < Duration::from_millis(250)) { return None; }
        self.equip_at = Some((self.equip.0, Instant::now()));
        Some(crate::wire::equip(self.equip.0, self.equip.1))
    }
}

impl Host {
    /// The server runs XEL, or no longer. What XEL needs is on for that time only. Its other resources that run already begin
    /// again, so that they find what is there now.
    fn xel_server(&mut self, on: bool, client: Option<&Client>, restart: bool) {
        if self.shared.borrow().xel == on { return; }
        self.shared.borrow_mut().xel = on;
        self.xel_changed(client, restart, false);
    }
    fn xel_changed(&mut self, client: Option<&Client>, restart: bool, core: bool) {
        { let mut s = self.shared.borrow_mut(); s.caps_now();
          if !s.xel_on() { if s.xel_said.take().is_some() { log!("xel: off"); } crate::pages::set_wide(false); } }
        let again: Vec<ResourceRef> = self.running.iter().filter(|(n, _)| n.starts_with("xel_") && (core || *n != XEL))
            .map(|(n, r)| ResourceRef { name: n.clone(), hash: r.hash.clone() }).collect();
        if !restart { return; } // all of them stop
        for r in &again { self.stop(&r.name); }
        for r in again {
            match self.cached(&r) {
                Some(b) => self.start(b),
                None => if let Some(c) = client { self.want(c, r) },
            }
        }
    }
    fn xel_log(&mut self, b: &Bundle) {
        let v = b.files.values().find_map(|t| t.split_once("local VERSION = \"")?.1.split('"').next().map(|v| crate::pages::plain(v).chars().take(20).collect::<String>())).unwrap_or_else(|| "(version unknown)".into());
        let mut s = self.shared.borrow_mut();
        if !s.xel { return; }
        if s.able == Some(false) { log!("xel: server uses XEL {v}: off (the PS5's switches.txt says no_xel)"); return; }
        if s.xel_said.as_ref() != Some(&v) { log!("xel: server uses XEL {v}: on"); s.xel_said = Some(v); }
    }
    /// M15b75: the server made our player a car: the PS5 has to have that on first.
    pub fn use_cars(&mut self) { self.shared.borrow_mut().cars_used = true; }
    pub fn xel_on(&self) -> bool { self.shared.borrow().xel_on() }
    /// The PS5's answer to what we need changed: act on it.
    pub fn xel_step(&mut self, client: Option<&Client>) {
        if !std::mem::take(&mut self.shared.borrow_mut().xel_redo) { return; }
        let was = self.shared.borrow().caps.clone();
        self.shared.borrow_mut().caps_now();
        if self.shared.borrow().xel && (self.shared.borrow().caps != was || self.shared.borrow().able == Some(false)) { self.xel_changed(client, true, true); }
    }
    /// The mask for the PS5, when it is due: a change at once, else each second; a 0 only until it is heard.
    pub fn features_out(&mut self) -> Option<u16> {
        let mut s = self.shared.borrow_mut();
        let (m, (sent, at, n)) = (s.features(), s.feat);
        let changed = sent != Some(m);
        if !changed && (at.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) || (m == 0 && (n >= 5 || s.feat_ack == Some(0)))) { return None; }
        if changed { s.feat_ack = None; }
        s.feat = (Some(m), Some(Instant::now()), if changed { 1 } else { n.saturating_add(1) });
        Some(m)
    }

    pub fn new(cache: PathBuf) -> Host {
        Host { running: BTreeMap::new(), wanted: BTreeMap::new(), disabled: BTreeMap::new(), shared: Rc::new(std::cell::RefCell::new(Shared { keymap: crate::keymap::defaults(), ..Default::default() })), cache, lines: VecDeque::new() }
    }

    /// M15b49m: the capabilities for this server, from caps.txt (no file: the defaults). Logs the names only.
    pub fn set_server(&mut self, caps_file: &std::path::Path, server: &str) {
        // bytes, not read_to_string: one odd character in a comment must not drop the whole file, denies included
        let text = std::fs::read(caps_file).map(|b| {
            if b.contains(&0) { log!("caps.txt isn't plain text (UTF-16?): save it as UTF-8; until then its rules don't count"); }
            String::from_utf8_lossy(&b).into_owned()
        }).unwrap_or_else(|e| {
            if e.kind() != std::io::ErrorKind::NotFound { log!("caps.txt can't be read ({}): the defaults", e.kind()); }
            String::new()
        });
        let mut s = self.shared.borrow_mut();
        let (caps, bad) = caps_for(&text, server);
        for b in bad { log!("caps.txt {b} (ignored)"); }
        log!("capabilities: {}", cap_names(caps.all));
        for r in caps.res.keys() { log!("capabilities of resource {r}: {}", cap_names(caps.bits(r))); }
        s.file_caps = caps;
        s.caps_now();
        s.cap_said.clear();
        // M15b60: keys.txt beside it
        let text = std::fs::read(caps_file.with_file_name("keys.txt")).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let (map, bad) = crate::keymap::keys_for(&text, server);
        for b in bad { log!("keys.txt {b} (ignored)"); }
        let shown: Vec<String> = map.iter().map(|(k, b)| format!("{k}={}", pad_label(*b).replace(' ', ""))).collect();
        log!("keys: {}", shown.join(" "));
        s.keymap = map;
        s.keys = Default::default();
    }

    /// M15b50m: a page the PS5 can't draw, as a pad menu. A resource that draws its own panels when there is
    /// no page (its scripts call `ui.show`) keeps them: IsNuiReady stays false for it.
    fn nui_fallback(&self, vm: &Vm, b: &Bundle) -> Result<(), String> {
        let name = b.name.clone();
        let native = b.scripts.iter().any(|p| b.files.get(p).is_some_and(|t| t.contains("ui.show(")));
        if !b.scripts.iter().any(|p| b.files.get(p).is_some_and(|t| t.contains("NUI") || t.contains("Nui"))) { return Ok(()); }
        // M15b65: the fields each callback reads, from the scripts
        let keys = crate::nui_keys::scan(b.scripts.iter().filter_map(|p| b.files.get(p)).map(|t| t.as_str()));
        vm.enable_nui_callbacks()?;
        let (shared, owner) = (self.shared.clone(), name.clone());
        vm.function("", "IsNuiReady", move |_, ()| Ok(!native && !shared.borrow().adapters.contains(&owner)))?;
        let (shared, owner) = (self.shared.clone(), name.clone());
        vm.function("", "IsNuiFocused", move |_, ()| Ok(shared.borrow().nui_focus.contains(&owner)))?;
        vm.function("", "SetNuiFocusKeepInput", |_, _: Variadic<Value>| Ok(()))?;
        let (shared, owner) = (self.shared.clone(), name.clone());
        vm.function("", "SetNuiFocus", move |_, (focus, _cursor): (bool, Option<bool>)| {
            let mut s = shared.borrow_mut();
            if s.adapters.contains(&owner) { return Ok(false); }
            if focus {
                s.nui_focus.insert(owner.clone());
                s.capture.insert(owner.clone());
                if let Some(m) = s.nui_menus.get(&owner) { let p = crate::nui_menu::draw(m); s.put(0, &owner, Some(p)); }
            } else { menu_off(&mut s, &owner); }
            Ok(true)
        })?;
        let (shared, owner) = (self.shared.clone(), name.clone());
        vm.function("", "SendNUIMessage", move |lua, msg: Value| {
            use crate::nui_menu as nm;
            let Ok(m) = sixm_script::nui::message(msg) else { return Ok((false, Some("bad message".to_string()))) };
            if shared.borrow().adapters.contains(&owner) { return Ok((false, Some("no page on the PS5 (adapter)".to_string()))); }
            let kind = m["action"].as_str().or(m["type"].as_str()).unwrap_or("").to_owned();
            let mut s = shared.borrow_mut();
            let menu = match kind.as_str() {
                nm::SHOW => Some(nm::from_mod(&m, s.nui_menus.get(&owner))),
                nm::HIDE => { s.nui_menus.remove(&owner); s.put(0, &owner, None); return Ok((true, None)); }
                _ => {
                    let cbs = nui_callbacks(lua).into_iter().map(|name| nm::Act { keys: keys.get(&name).cloned(), name }).collect();
                    match nm::from_generic(&owner, &m, cbs, s.nui_menus.get(&owner), s.nui_focus.contains(&owner)) {
                        nm::Update::Show(m) => Some(m),
                        nm::Update::Keep => None,
                        nm::Update::Off => { s.nui_menus.remove(&owner); s.put(0, &owner, None); None }
                    }
                }
            };
            if let Some(menu) = menu {
                if s.nui_focus.contains(&owner) { let p = nm::draw(&menu); s.put(0, &owner, Some(p)); }
                s.nui_menus.insert(owner.clone(), menu);
            }
            Ok((true, None))
        })?;
        Ok(())
    }

    /// The calls of a resource whose page is built in (pages.rs): it is there from the start, as a page that loads at once.
    fn page_api(&self, vm: &Vm, name: &str) -> Result<(), String> {
        vm.enable_nui_callbacks()?;
        let (shared, owner) = (self.shared.clone(), name.to_owned());
        vm.function("", "IsNuiReady", move |_, ()| Ok(shared.borrow().pages.contains_key(&owner)))?;
        let (shared, owner) = (self.shared.clone(), name.to_owned());
        vm.function("", "IsNuiFocused", move |_, ()| Ok(shared.borrow().nui_focus.contains(&owner)))?;
        for f in ["SetNuiFocusKeepInput", "SetNuiPersistent", "SetNuiVisible", "SetNuiRect", "SetNuiCursorLocation"] {
            vm.function("", f, |_, _: Variadic<Value>| Ok(()))?;
        }
        let (shared, owner) = (self.shared.clone(), name.to_owned());
        vm.function("", "SetNuiFocus", move |_, (focus, _cursor): (bool, Option<bool>)| {
            let mut s = shared.borrow_mut();
            let on = focus && s.pages.contains_key(&owner);
            if on { s.nui_focus.insert(owner.clone()); } else {
                s.nui_focus.remove(&owner);
                if s.nui_typing.as_ref().is_some_and(|t| t.0 == owner) { s.nui_typing = None; }
            }
            Ok(on)
        })?;
        let (shared, owner) = (self.shared.clone(), name.to_owned());
        vm.function("", "SendNUIMessage", move |_, msg: Value| {
            let Ok(m) = sixm_script::nui::message(msg) else { return Ok((false, Some("bad message".to_string()))) };
            let mut s = shared.borrow_mut();
            let now = s.page_now();
            let Some(p) = s.pages.get_mut(&owner) else { return Ok((false, Some("no page on the PS5".to_string()))) };
            let acts = p.message(&m, now);
            s.page_acts(&owner, acts);
            Ok((true, None))
        })?;
        Ok(())
    }
    /// A built-in page is ready once its script runs; a script that lacks the page's callbacks isn't the one it is for.
    fn page_ready(&mut self, name: &str) {
        let Some(r) = self.running.get(name) else { return };
        let have = nui_callbacks(r.vm.lua());
        let mut s = self.shared.borrow_mut();
        let Some(p) = s.pages.get(name) else { return };
        if let Some(no) = p.needs().iter().find(|n| !have.iter().any(|h| h == *n)) {
            let no = format!("[{name}] its page isn't the one built in (no callback {no}): no page");
            s.pages.remove(name);
            s.notes.push(no);
            return;
        }
        s.page_q.push_back((name.to_owned(), "ready", Json::Object(Default::default())));
    }
    /// The pages' callbacks to their scripts (no borrow held: they call back in), and the answers back to the pages.
    fn run_pages(&mut self) {
        let names: Vec<String> = self.shared.borrow().pages.keys().cloned().collect();
        for n in &names {
            let mut s = self.shared.borrow_mut();
            let now = s.page_now();
            let acts = s.pages.get_mut(n).map(|p| p.tick(now)).unwrap_or_default();
            s.page_acts(n, acts);
        }
        for _ in 0..64 {
            let Some((owner, route, data)) = self.shared.borrow_mut().page_q.pop_front() else { break };
            let Some(r) = self.running.get(&owner) else { continue };
            let (sh, who) = (self.shared.clone(), owner.clone());
            let res = r.vm.dispatch_nui(route, &data, move |reply| {
                let error = match reply { Ok(j) if j["ok"] == Json::Bool(false) => Some(j["error"].as_str().unwrap_or("").to_owned()), Ok(_) => None, Err(e) => { log!("[{who}] {route}: {e}"); Some(String::new()) } };
                sh.borrow_mut().page_replies.push((who.clone(), route, error));
            });
            let mut s = self.shared.borrow_mut();
            if let Err(e) = res { s.page_replies.push((owner.clone(), route, Some(String::new()))); s.notes.push(format!("[{owner}] {route}: {e}")); }
            for (owner, route, error) in std::mem::take(&mut s.page_replies) {
                let now = s.page_now();
                let acts = s.pages.get_mut(&owner).map(|p| p.reply(route, error, now)).unwrap_or_default();
                s.page_acts(&owner, acts);
            }
        }
    }

    /// M15b65: XEL's inventory, which its script can only refuse to open without its page. False: not ours to show.
    fn xel_inventory(&self, owner: &str, args: &[Json]) -> bool {
        use crate::nui_menu as nm;
        let mut s = self.shared.borrow_mut();
        let Some(m) = args.first().filter(|_| s.caps.has(owner, CAP_MENU)) else { return false };
        match nm::xel_inventory(m, s.nui_menus.get(owner)) {
            nm::Update::Show(menu) => {
                s.adapters.insert(owner.to_owned()); // its own focus calls leave this menu alone
                s.nui_focus.insert(owner.to_owned());
                s.capture.insert(owner.to_owned());
                let p = nm::draw(&menu);
                s.put(0, owner, Some(p));
                s.nui_menus.insert(owner.to_owned(), menu);
            }
            _ => if s.nui_menus.contains_key(owner) { menu_off(&mut s, owner) },
        }
        true
    }

    /// M15b50m: the adapter API: `ps5menu.show(title, rows, onpick)` (rows as SixM's menu library: `{id, label, detail?, disabled?, kind?, value?, options?, min?, max?, step?, maxLength?}`,
    /// `onpick(id, value)`), `ps5menu.hide()`, `ps5menu.open()` (is one showing). Using it turns this resource's automatic fallback off.
    fn ps5menu_api(&self, vm: &Vm, name: &str) -> Result<(), String> {
        let (shared, owner) = (self.shared.clone(), name.to_owned());
        vm.function("ps5menu", "show", move |lua, (title, rows, pick): (String, Table, mlua::Function)| {
            let rows = to_json(lua, Variadic::from_iter([Value::Table(rows)]))?.pop().unwrap_or_default();
            lua.set_named_registry_value("ps5menu:pick", pick)?;
            let mut s = shared.borrow_mut();
            s.adapters.insert(owner.clone());
            let m = crate::nui_menu::from_adapter(&title, &rows, s.nui_menus.get(&owner));
            s.nui_focus.insert(owner.clone());
            s.capture.insert(owner.clone());
            let p = crate::nui_menu::draw(&m);
            s.put(0, &owner, Some(p));
            s.nui_menus.insert(owner.clone(), m);
            Ok(true)
        })?;
        let (shared, owner) = (self.shared.clone(), name.to_owned());
        vm.function("ps5menu", "hide", move |_, ()| { menu_off(&mut shared.borrow_mut(), &owner); Ok(()) })?;
        let (shared, owner) = (self.shared.clone(), name.to_owned());
        vm.function("ps5menu", "open", move |_, ()| Ok(shared.borrow().nui_menus.contains_key(&owner) && shared.borrow().adapters.contains(&owner)))?;
        Ok(())
    }

    fn say(&mut self, text: String) {
        log!("resources: {text}");
        self.lines.push_back(text);
        while self.lines.len() > 200 {
            self.lines.pop_front();
        }
    }

    /// Script errors, as (resource, message): logged, counted per resource; a resource that keeps failing
    /// is switched off (the bridge and the other resources go on).
    fn report(&mut self, errs: Vec<(String, String)>) {
        let notes = std::mem::take(&mut self.shared.borrow_mut().notes);
        for n in notes {
            self.say(n);
        }
        let now = Instant::now();
        let mut off = Vec::new();
        for (name, e) in errs {
            self.say(format!("[{name}] {e}"));
            let Some(r) = self.running.get_mut(&name) else { continue };
            if now.duration_since(r.errors.0) > ERROR_WINDOW { r.errors = (now, 0); }
            r.errors.1 += 1;
            // a script that ran out of time or memory is not given another go
            let fatal = e.contains("took longer than") || e.contains("out of memory");
            if (fatal || r.errors.1 >= MAX_ERRORS) && !off.contains(&name) { off.push(name); }
        }
        for name in off {
            if let Some(r) = self.running.get(&name) { self.disabled.insert(name.clone(), r.hash.clone()); }
            self.say(format!("resource {name} switched off after script errors (it stays off until the server changes it)"));
            self.stop(&name);
        }
    }

    fn cache_path(&self, hash: &str) -> PathBuf {
        self.cache.join(format!("{hash}.json"))
    }

    fn cached(&self, r: &ResourceRef) -> Option<Bundle> {
        if r.hash.len() != 64 || !r.hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut v: Json = serde_json::from_str(&std::fs::read_to_string(self.cache_path(&r.hash)).ok()?).ok()?;
        // M15b59: a stripped bundle keeps the server's hash and the hash of what is left ("kept")
        let kept = v.as_object_mut()?.remove("kept").and_then(|k| k.as_str().map(str::to_string));
        let b: Bundle = serde_json::from_value(v).ok()?;
        let whole = b.is_whole() || kept.is_some_and(|k| k == Bundle::hash_of(&b.name, &b.scripts, &b.files));
        (b.name == r.name && b.hash == r.hash && whole).then_some(b)
    }

    /// `b` already stripped (M15b59); `stripped` says whether files were dropped from it.
    fn keep(&self, b: &Bundle, stripped: bool) {
        let _ = std::fs::create_dir_all(&self.cache);
        let Ok(mut v) = serde_json::to_value(b) else { return };
        if stripped { v["kept"] = Json::from(Bundle::hash_of(&b.name, &b.scripts, &b.files)); }
        let path = self.cache_path(&b.hash);
        if let Ok(text) = serde_json::to_string(&v) {
            let _ = std::fs::write(&path, text);
        }
        let n = evict(&self.cache, CACHE_CAP, &path);
        if n > 0 { log!("resources-cache: {n} old bundle(s) removed (cap {} MB)", CACHE_CAP >> 20); }
    }

    /// Which resource shows on surface `k` now.
    /// The PS5 player's own state as it was sent (M15c).
    pub fn set_own(&mut self, pos: [f32; 3], heading: f32) {
        self.shared.borrow_mut().own = Some((pos, heading));
    }
    pub fn set_own_state(&mut self, st: larp_net::proto::PlayerState) {
        let mut s = self.shared.borrow_mut();
        if s.own_state.as_ref().is_none_or(|o| o.model != st.model || o.flags & larp_net::proto::flags::DEAD > st.flags & larp_net::proto::flags::DEAD) { s.bodies = s.bodies.wrapping_add(1); }
        s.own_state = Some(st);
    }
    pub fn set_own_moves(&mut self, velocity: [f32; 3], down: bool) { self.shared.borrow_mut().own_moves = (velocity, down); }
    /// M15b66: the PS5's report. The level before, if it changed.
    pub fn wanted_report(&mut self, level: u8) -> Option<u8> {
        let was = std::mem::replace(&mut self.shared.borrow_mut().wanted, level);
        if was == level { return None; }
        self.fire_all("wanted_changed", &[serde_json::json!({"level": level, "previous": was})]);
        Some(was)
    }
    pub fn wanted_level(&self) -> u8 { self.shared.borrow().wanted }
    pub fn busted(&mut self, pos: [f32; 3], level: u8) {
        self.fire_all("player_busted", &[serde_json::json!({"x": pos[0], "y": pos[1], "z": pos[2], "wanted": level})]);
    }
    /// The server itself sets our player's level (its `wanted.set` / `wanted.clear`).
    pub fn wanted_from_server(&mut self, level: u8) {
        let mut s = self.shared.borrow_mut();
        if !s.caps.all_has(CAP_WANTED) { if s.cap_said.insert((String::new(), CAP_WANTED)) { log!("capability off: fx.wanted (the server's wanted.set)"); } return; }
        s.ask_wanted(level);
    }
    /// What the PS5 is told: the highest level (None: the game's own), a level to set, its number. `world`: the server's
    /// highest, 0 when wanted is off there.
    pub fn wanted_out(&self, world: Option<u8>) -> (Option<u8>, Option<u8>, u8) {
        let s = self.shared.borrow();
        let caps = s.wanted_caps.iter().filter(|(o, _)| s.caps.has(o, CAP_WANTED)).map(|(_, v)| *v).min();
        let max = world.filter(|_| s.caps.all_has(CAP_WANTED)).into_iter().chain(caps).min().filter(|m| *m < 6);
        (max, s.wanted_ask.filter(|(_, at)| at.elapsed().as_secs() < 3).map(|a| a.0), s.wanted_serial)
    }
    /// M15b70: the PS5's report of our player's car. Leaving the driver's seat ends every hold, as on PC.
    pub fn car_report(&mut self, c: crate::wire::CarReport) {
        let mut s = self.shared.borrow_mut();
        if !c.driving { s.car_holds = Default::default(); }
        s.car = Some((c, std::time::Instant::now()));
    }
    /// M15b71: how dark the screen is now, 0 clear to 255 black.
    pub fn fade_out(&self) -> u8 {
        (self.shared.borrow_mut().fades.alpha(fade_clock()).clamp(0.0, 1.0) * 255.0).round() as u8
    }
    /// What the PS5 is told: serial, action, lights, engine.
    pub fn car_out(&self) -> (u8, u8, u8, u8) {
        let s = self.shared.borrow();
        let hold = |k: usize| s.car_holds[k].iter().rev().find(|(o, _)| s.caps.has(o, CAP_CAR)).map_or(0, |(_, on)| 1 + *on as u8);
        (s.car_serial, s.car_ask.filter(|(_, at)| at.elapsed().as_secs() < 3).map_or(0, |a| a.0), hold(0), hold(1))
    }
    /// M15b60: whether our player is in a vehicle (`input.block`'s buttons mean other things there).
    pub fn set_in_car(&mut self, on: bool) {
        self.shared.borrow_mut().in_car = on;
    }
    pub fn set_dead(&mut self, dead: bool) { self.shared.borrow_mut().dead = dead; }
    /// XEL port: a report of what became of the effects (types 0x62-0x64).
    pub fn effects_report(&mut self, t: u8, b: &[u8]) {
        use crate::effects as e;
        let mut s = self.shared.borrow_mut();
        match t {
            e::T_EFFECTS => if let Some(r) = e::get_report(b) && let Some(line) = s.fx.told(r) { log!("{line}"); },
            e::T_CARRIED => if let Some(l) = e::get_carried(b) { s.fx.told_carried(l); },
            crate::anim::T_ANIM => if let Some(a) = crate::anim::get_said(b) && let Some(line) = s.anim.told(a) { log!("{line}"); },
            crate::scene::T_SCENE => if let Some(r) = crate::scene::get_scene(b) && let Some(line) = s.scene.told(r) { log!("{line}"); },
            crate::scene::T_PEOPLE => if let Some((n, l)) = crate::scene::get_people(b) && let Some(line) = s.scene.told_people(n, l) { log!("{line}"); },
            crate::wire::T_FEATURES => if let [able, took, ..] = *b { s.feat_ack = Some(took.into()); if s.able != Some(able == 1) { s.able = Some(able == 1); s.xel_redo = true; } },
            crate::wire::T_EQUIP => if let [serial, how, ..] = *b { if how != 0 && serial == s.equip.0 { s.equip_said = Some((serial, how)); } },
            crate::natives::T_RESULT => s.natives.answer(b), // M15b75
            e::T_HEALTH => if let Some(h) = e::get_health(b) { s.fx.told_health(h); },
            _ => {}
        }
    }
    /// Another PS5 session: everything is told again.
    pub fn effects_again(&mut self) { let mut s = self.shared.borrow_mut(); s.fx.forget_sent(); s.anim.forget(); s.scene.forget(); s.natives.forget(); s.feat = Default::default(); s.feat_ack = None; }
    /// What goes to the PS5 for them now.
    pub fn effects_out(&mut self) -> Vec<Vec<u8>> {
        let s = &mut *self.shared.borrow_mut();
        let (me, view) = (s.own_now(), s.view.as_ref());
        let claims = |car: u32| {
            let Some(v) = view else { return Default::default() };
            let mut seats = 0u32;
            for (id, (st, at)) in &v.states {
                if Some(*id) != v.id && at.elapsed() <= Duration::from_secs(2) && st.seat_parent == car && st.flags & larp_net::flags::IN_VEHICLE != 0 {
                    let seat = if st.flags & larp_net::flags::DRIVER != 0 { -1 } else { i32::from(st.seat) };
                    if (-1..=crate::effects::LAST_SEAT).contains(&seat) { seats |= 1 << (seat + 1); }
                }
            }
            let o = v.objects.get(&car);
            crate::effects::Claims { seats, ours: o.as_ref().is_some_and(|o| Some(o.owner) == v.id), known: o.is_some() }
        };
        let caps = s.caps.clone();
        let any = |k: usize| caps.all & (1 << k) != 0 || caps.res.values().any(|(on, off)| on & !off & (1 << k) != 0);
        let mut out = s.fx.out(me, claims, any(CAP_WEAPON) && (s.xel && s.able != Some(false) || s.weapon_used), any(CAP_HEALTH));
        if let Some(b) = s.equip_out() { out.push(b); }
        out.extend(s.anim.out());
        out.extend(s.scene.out());
        out
    }
    /// M15b75: also after leaving a server, so that what it froze is let go.
    pub fn natives_out(&mut self) -> Vec<Vec<u8>> { let s = &mut *self.shared.borrow_mut(); // on its way until it is there, whether a script asks teleport.busy or not (the first second: not left yet)
        let moving = s.moving.is_some_and(|(to, at, ground)| at.elapsed().as_secs() < 15 && (at.elapsed().as_millis() < 1000
            || !s.own.is_some_and(|(p, _)| (p[0] - to[0]).hypot(p[1] - to[1]) < 5.0 && (ground || (p[2] - to[2]).abs() < 10.0))));
        let mut out = s.natives.out(moving);
        // M15b76: the labels near us: on a change (four times a second at most), and again each half second
        if (crate::labels::any() || s.labels.2 > 0) && s.labels.1.is_none_or(|t| t.elapsed() >= Duration::from_millis(250)) {
            let b = crate::wire::labels(&s.own.map_or(Vec::new(), |o| crate::labels::nearest(o.0)));
            if b[6] > 0 { s.labels.2 = 3; }
            if b != s.labels.0 || s.labels.2 > 0 && s.labels.1.is_none_or(|t| t.elapsed() >= Duration::from_millis(500)) {
                if b[6] == 0 { s.labels.2 = s.labels.2.saturating_sub(1); }
                out.push(b.clone());
                s.labels.0 = b;
                s.labels.1 = Some(Instant::now());
            }
        }
        out }
    pub fn set_car_model(&mut self, model: u64) { self.shared.borrow_mut().car_model = model; }
    /// M15b60: the server browser is open: no script sees a key.
    pub fn set_overlay(&mut self, on: bool) {
        self.shared.borrow_mut().overlay = on;
    }
    /// M15b60: the pad buttons the game must not see now: (from `input.block`, from `input.hide_pad`).
    pub fn input_mask(&self) -> (u32, u32) {
        let s = self.shared.borrow();
        (crate::keymap::blocked_buttons(s.blocked.iter().filter(|(o, _)| s.caps.has(o, CAP_INPUT)).flat_map(|(_, h)| h).copied(), s.in_car),
            s.hidden.iter().filter(|(o, _)| s.caps.has(o, CAP_INPUT)).fold(0, |m, (_, b)| m | b) & crate::keymap::MASKABLE)
    }
    /// XEL port: see `keymap::chord_words`.
    pub fn chords(&self) -> [u32; 3] { self.shared.borrow().chords }
    /// A resource's own latest panel on a surface, shown or not (M15c: the chat feed reads the chat box).
    pub fn panel_of(&self, k: u8, owner: &str) -> Option<Panel> {
        self.shared.borrow().panels[(k as usize).min(1)].get(owner).map(|(_, p)| p.clone())
    }

    pub fn running(&self) -> Vec<String> {
        self.running.keys().cloned().collect()
    }

    /// A network event (those for resources; the rest are ignored).
    pub fn event(&mut self, client: &Client, e: &Event) {
        match e {
            Event::Disconnected(_) | Event::Refused(_) => { self.stop_all(); self.disabled.clear(); }
            Event::Resources(list) => {
                self.xel_server(list.iter().any(|r| r.name == XEL), Some(client), true);
                let gone: Vec<String> = self.running.keys().filter(|n| !list.iter().any(|r| &r.name == *n)).cloned().collect();
                for n in gone {
                    self.stop(&n);
                }
                self.wanted.clear();
                for r in list {
                    self.want(client, r.clone());
                }
            }
            Event::Started(r) => { if r.name == XEL { self.xel_server(true, Some(client), true); } self.want(client, r.clone()) }
            Event::Stopped(name) => {
                self.wanted.remove(name);
                self.stop(name);
                if name == XEL { self.xel_server(false, Some(client), true); }
            }
            Event::Bundle(b) => {
                if self.wanted.get(&b.name) != Some(&b.hash) {
                    self.say(format!("{} came unasked (or changed since); dropped", b.name));
                    return;
                }
                if !b.is_whole() {
                    self.say(format!("resource {}: its files don't match their hash; not run", b.name));
                    return;
                }
                self.wanted.remove(&b.name);
                let mut b = b.clone();
                let dropped = strip_content(&mut b);
                if dropped > 0 { self.say(format!("resource {}: {} KB of maps/models dropped (not on the PS5)", b.name, dropped >> 10)); }
                self.keep(&b, dropped > 0);
                self.start(b);
            }
            Event::Script { name, args } => {
                let mut errs = Vec::new();
                for (rname, r) in &self.running {
                    if rname == "xel_core" && name == "xel:client:inventory" && !self.shared.borrow().pages.contains_key(rname) && self.xel_inventory(rname, args) { continue; } // M15b65
                    if r.vm.listens(name) {
                        errs.extend(r.vm.fire_net(name, None, args).into_iter().map(|e| (rname.clone(), e)));
                    }
                }
                self.report(errs);
            }
            Event::Notice(text) => self.fire_all("server_notice", &[Json::from(text.clone())]),
            Event::Joined(p) => self.fire_all("player_joined", &[serde_json::json!({"id": p.id, "name": p.name})]),
            Event::Left(id) => {
                let name = self.shared.borrow().view.as_ref().and_then(|v| v.players.get(id).map(|p| p.name.clone()));
                self.fire_all("player_left", &[serde_json::json!({"id": id, "name": name})]);
            }
            _ => {}
        }
    }

    fn fire_all(&mut self, event: &str, args: &[Json]) {
        let mut errs = Vec::new();
        for (name, r) in &self.running {
            errs.extend(r.vm.fire(event, args).into_iter().map(|e| (name.clone(), e)));
        }
        self.report(errs);
    }

    fn want(&mut self, client: &Client, r: ResourceRef) {
        self.shared.borrow_mut().server_fp = client.view().server;
        if self.running.get(&r.name).is_some_and(|x| x.hash == r.hash) {
            return;
        }
        if self.disabled.get(&r.name) == Some(&r.hash) {
            return;
        }
        match self.cached(&r) {
            Some(b) => self.start(b),
            None => {
                self.wanted.insert(r.name.clone(), r.hash.clone());
                client.fetch(&r.name);
            }
        }
    }

    /// M15b72: what the PS5 is told to wear (no items: nothing more is put on), once a script has asked.
    pub fn wear_out(&self) -> Option<(u8, u64, Vec<(u32, u32)>)> {
        let s = self.shared.borrow();
        if s.wear_serial == 0 && s.wear.is_none() { return None; }
        Some(match &s.wear { Some((_, m, i)) => (s.wear_serial, *m, i.clone()), None => (s.wear_serial, 0, Vec::new()) })
    }
    pub fn wear_report(&mut self, serial: u8, state: u8, on: u8) {
        let mut s = self.shared.borrow_mut();
        if s.wear_said != (serial, state, on) { log!("clothes {serial}: {} ({on} items taken)", ["waiting", "on", "failed", "not on the story body"][state as usize & 3]); }
        s.wear_said = (serial, state, on);
    }

    pub fn stop_all(&mut self) {
        for n in self.running() {
            self.stop(&n);
        }
        self.wanted.clear();
        { let mut s = self.shared.borrow_mut(); s.weapon_used = false; s.cars_used = false; s.sounds.left(); crate::labels::release_all(); }
        self.xel_server(false, None, false);
        self.skin_home();
    }

    /// M15b72: leaving a server: its body and clothes stay there. True: there was one to take off.
    pub fn skin_home(&mut self) -> bool {
        let mut s = self.shared.borrow_mut();
        s.skin_later = None;
        if s.skin.take().is_none() { return false; }
        s.wear = None;
        s.wear_serial = s.wear_serial.wrapping_add(1);
        s.to_ps5.push(ToPs5::Skin(None));
        true
    }

    fn stop(&mut self, name: &str) {
        let Some(r) = self.running.remove(name) else { return };
        if name == "voice" {
            crate::voice::WIDEBAND.store(false, std::sync::atomic::Ordering::Release);
        }
        let errs = r.vm.fire("resource_stopping", &[]);
        for e in errs {
            self.say(format!("[{name}] {e}"));
        }
        {
            let mut s = self.shared.borrow_mut();
            s.capture.remove(name);
            s.blocked.remove(name); // M15b60
            s.hidden.remove(name);
            s.text.retain(|w| w != name);
            s.menu.withdraw(name);
            s.nui_focus.remove(name);
            s.nui_menus.remove(name); // M15b50m
            s.adapters.remove(name);
            s.nui_q.retain(|(o, _)| o != name);
            s.wanted_caps.remove(name); // M15b66
            for k in 0..2 { s.car_hold(name, k, None); } // M15b70
            s.fades.release(name); // M15b71
            if s.wear.as_ref().is_some_and(|w| w.0 == name) { s.wear = None; s.wear_serial = s.wear_serial.wrapping_add(1); } // M15b72
            s.fx.release(name); // XEL port
            s.anim.stop(name, 1.0);
            s.scene.release(name);
            s.natives.release(name); // M15b75
            s.sounds.release(name);
            crate::labels::release(name);
            if s.uses.remove(name).is_some() { s.caps_now(); }
            s.pages.remove(name);
            s.page_right.remove(name);
            s.page_q.retain(|q| q.0 != name);
            if s.nui_typing.as_ref().is_some_and(|t| t.0 == name) { s.nui_typing = None; }
            for k in 0..2u8 { s.put(k, name, None); }
            s.arbitrate();
        }
        self.say(format!("resource {name} stopped"));
    }

    fn start(&mut self, b: Bundle) {
        let name = b.name.clone();
        self.stop(&name);
        if self.disabled.get(&name) == Some(&b.hash) { return; }
        let made = (|| -> Result<Vm, String> {
            let channel = name.clone();
            let vm = Vm::new(&name, Limits::CLIENT, move |l| log!("[{channel}] {l}"))?;
            { // M15b75: before its functions are made, as some are there only when they work
                let of = |words: &[&str]| b.scripts.iter().filter_map(|p| b.files.get(p)).any(|t| words.iter().any(|w| t.contains(w)));
                let mut u = 0;
                for (f, words) in [(crate::wire::feat::FX, &["map.marks", "marker.", "seat."][..]), (crate::wire::feat::ANIM, &["anim."]), (crate::wire::feat::SCENE, &["GetGameplayCam", "GetFinalRenderedCam", "camera.", "peds.", "ped.hide", "ped.face", "sound.play"]),
                    (crate::wire::feat::HEALTH, &["health.", "MaxHealth"]), (crate::wire::feat::LOOKS, &["skin.preset"])] { if of(words) { u |= f; } }
                let mut s = self.shared.borrow_mut();
                if u != 0 { s.uses.insert(name.clone(), u); s.caps_now(); }
            }
            self.api(&vm, &b)?;
            let fivem = self.fivem(&vm, &b)?;
            self.shared.borrow_mut().natives.scan(&name, b.scripts.iter().filter_map(|p| b.files.get(p)).map(|t| t.as_str())); // M15b75
            for path in &b.scripts {
                let source = b.files.get(path).ok_or_else(|| format!("{path}: not sent"))?;
                let ours = crate::kiwi::adapt(&name, path, source);
                if ours.is_some() { log!("[{name}] text menus with the PS5's car screens"); }
                let source = ours.as_ref().unwrap_or(source);
                if fivem { vm.load_fivem(path, source) } else { vm.load(path, source) }.map_err(|e| format!("{path}: {e}"))?;
            }
            if fivem {
                let missing = vm.fivem_missing(b.scripts.iter().filter_map(|p| b.files.get(p)).map(String::as_str));
                if !missing.is_empty() { log!("[{name}] FiveM functions it names that aren't here: {}", missing.join(", ")); }
            }
            // M15b50m: a shipped PS5 adapter (in `files`, not a client script), run last
            if self.shared.borrow().caps.has(&name, CAP_MENU) && !b.scripts.iter().any(|p| p == "ps5_menu.luau") {
                if let Some(src) = b.files.get("ps5_menu.luau") { vm.load("ps5_menu.luau", src).map_err(|e| format!("ps5_menu.luau: {e}"))?; }
            }
            Ok(vm)
        })();
        match made {
            Ok(vm) => {
                let errs = vm.fire("resource_started", &[Json::from(name.clone())]);
                self.running.insert(name.clone(), Running { vm, hash: b.hash.clone(), errors: (Instant::now(), 0) });
                self.report(errs.into_iter().map(|e| (name.clone(), e)).collect());
                self.page_ready(&name);
                if name == XEL { self.xel_log(&b); }
                if self.running.contains_key(&name) {
                    self.say(format!("resource {name} running ({})", &b.hash[..8.min(b.hash.len())]));
                }
            }
            Err(e) => {
                // its scripts failed to load: off, and not tried again at this version
                { let mut s = self.shared.borrow_mut(); s.blocked.remove(&name); s.hidden.remove(&name); s.natives.release(&name); if s.uses.remove(&name).is_some() { s.caps_now(); } s.pages.remove(&name); s.page_q.retain(|q| q.0 != name); } // M15b60
                self.disabled.insert(name.clone(), b.hash.clone());
                self.say(format!("resource {name} not run: {e}"));
                self.report(Vec::new());
            }
        }
    }

    /// M15b76: `label.*`: FasterMP's rules (labels.rs) and words (resources.rs); the PS5 draws 24 letters of each.
    fn api_labels(&self, vm: &Vm, name: &str) -> Result<(), String> {
        use crate::labels::{IdRef, Style};
        fn id<R>(v: &Value, then: impl FnOnce(IdRef) -> mlua::Result<R>) -> mlua::Result<R> {
            match v {
                Value::String(s) => then(IdRef::Text(&s.to_str()?)),
                Value::Integer(n) => then(IdRef::Number(i64::from(*n))),
                Value::Number(n) if n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_992.0 => then(IdRef::Number(*n as i64)),
                _ => Err(mlua::Error::runtime("label: an id is a string or a whole number")),
            }
        }
        let owner = name.to_owned();
        vm.function("label", "set", move |_, (i, t): (Value, Table)| {
            let at = [t.get("x")?, t.get("y")?, t.get("z")?];
            let text: String = t.get("text")?;
            let colour = t.get::<Option<Table>>("colour")?.or(t.get::<Option<Table>>("color")?).map(|c| -> mlua::Result<[u8; 3]> {
                let part = |k: i32| c.get::<f32>(k).and_then(|n| if (0.0..=255.0).contains(&n) { Ok(n.round() as u8) } else { Err(mlua::Error::runtime("label.set: colour components are 0 to 255")) });
                Ok([part(1)?, part(2)?, part(3)?])
            }).transpose()?;
            let style = Style { colour, size: t.get::<Option<f32>>("size")?.unwrap_or(1.0), height: t.get::<Option<f32>>("height")?.unwrap_or(0.0) };
            let range = t.get("range")?;
            id(&i, |i| crate::labels::set(&owner, i, at, &text, range, style).map_err(mlua::Error::runtime))
        })?;
        let owner = name.to_owned();
        vm.function("label", "clear", move |_, i: Value| id(&i, |i| Ok(crate::labels::clear(&owner, i))))
    }

    /// M15b76: a FiveM resource gets what its scripts expect (fivem.rs). Whether it is one. Words and files as on PC.
    fn fivem(&self, vm: &Vm, b: &Bundle) -> Result<bool, String> {
        let Some(info) = b.files.get(sixm_script::fivem::INDEX) else { return Ok(false) };
        let info = serde_json::from_str(info).map_err(|_| "its FiveM manifest can't be read")?;
        let (shared, owner) = (self.shared.clone(), b.name.clone());
        vm.function("__fivem", "others", move |lua, (event, args): (String, Variadic<Value>)| {
            shared.borrow_mut().out.push(Out::Others(owner.clone(), None, event, to_json(lua, args)?));
            Ok(())
        })?;
        let (shared, owner) = (self.shared.clone(), b.name.clone());
        vm.function("__fivem", "others_except", move |lua, (except, event, args): (String, String, Variadic<Value>)| {
            shared.borrow_mut().out.push(Out::Others(owner.clone(), Some(except), event, to_json(lua, args)?));
            Ok(())
        })?;
        let server = self.shared.borrow().server_fp.clone().filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())).ok_or("the server's certificate isn't known")?;
        if b.name.is_empty() || b.name.len() > 64 || !b.name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') { return Err("its name is no plain word".into()); }
        vm.fivem_kvp(self.cache.with_file_name("resources-kept").join(server.to_ascii_lowercase()).join(format!("{}.json", b.name.to_ascii_lowercase())))?;
        crate::fivem::enable(Known(self.shared.clone()), vm, &info)?;
        Ok(true)
    }

    /// M15b70: `waypoint()` and the part of `car.*` the PS5 can do, with PC's answers. The rest of `car` isn't there, so a
    /// script that checks first carries on without it.
    fn api_car(&self, vm: &Vm, name: &str) -> Result<(), String> {
        let shared = self.shared.clone();
        vm.function("", "waypoint", move |lua, ()| {
            use mlua::IntoLuaMulti;
            match shared.borrow().car_now().and_then(|c| c.waypoint) {
                Some([x, y, z]) => (x, y, z).into_lua_multi(lua),
                None => Value::Nil.into_lua_multi(lua),
            }
        })?;
        let shared = self.shared.clone();
        vm.function("car", "health", move |lua, ()| {
            let Some(c) = shared.borrow().car_now().filter(|c| c.in_car) else { return Ok(None) };
            let t = lua.create_table()?;
            t.set("body", c.body)?;
            t.set("parts", c.parts)?;
            Ok(Some(t))
        })?;
        for (f, action) in [("repair", 1u8), ("flip", 2)] {
            let (shared, owner) = (self.shared.clone(), name.to_string());
            vm.function("car", f, move |_, ()| {
                let mut s = shared.borrow_mut();
                if !car_allowed(&mut s, &owner) { return Ok((false, Some("Not allowed on this PS5."))); }
                Ok(match s.car_act(action) { Ok(()) => (true, None), Err(why) => (false, Some(why)) })
            })?;
        }
        let (shared, owner) = (self.shared.clone(), name.to_string());
        vm.function("car", "engine", move |_, on: Value| {
            let want = match on { Value::Nil => None, Value::Boolean(b) => Some(b), _ => return Err(mlua::Error::runtime("car.engine: true, false, or nil to release")) };
            let mut s = shared.borrow_mut();
            let driving = s.car_now().is_some_and(|c| c.driving);
            if want.is_some() && (!driving || !car_allowed(&mut s, &owner)) { return Ok(false); }
            s.car_hold(&owner, 1, want);
            Ok(driving)
        })?;
        let (shared, owner) = (self.shared.clone(), name.to_string());
        // only the headlights: beams, indicators and the siren pattern are checked, then left to the game
        vm.function("car", "lights", move |lua, opts: Option<Table>| {
            let driving = shared.borrow().car_now().is_some_and(|c| c.driving);
            let Some(opts) = opts else {
                return if driving { Ok(Value::Table(lua.create_table()?)) } else { Ok(Value::Nil) };
            };
            let (mut head, mut other) = (None, false);
            for p in opts.pairs::<String, Value>() {
                match p? {
                    (k, Value::Boolean(b)) if k == "headlights" => head = Some(b),
                    (k, Value::Boolean(_)) if k == "high_beams" => other = true,
                    (k, Value::String(v)) if k == "indicators" && ["off", "left", "right", "hazard"].iter().any(|w| v.as_bytes() == w.as_bytes()) => other = true,
                    (k, Value::Integer(0..=5)) if k == "siren" => other = true,
                    (k, Value::Number(n)) if k == "siren" && n.fract() == 0.0 && (0.0..=5.0).contains(&n) => other = true,
                    _ => return Err(mlua::Error::runtime("car.lights: headlights and high_beams are true or false, indicators is \"off\", \"left\", \"right\" or \"hazard\", siren is 0 to 5")),
                }
            }
            let mut s = shared.borrow_mut();
            if head.is_some() && (!driving || !car_allowed(&mut s, &owner)) { return Ok(Value::Boolean(false)); }
            s.car_hold(&owner, 0, head);
            Ok(Value::Boolean(driving && (head.is_some() || !other)))
        })
    }

    /// XEL port: `anim.*`, with PC's arguments, errors and answers (anim.rs). A prop is checked but not shown.
    fn api_anim(&self, vm: &Vm, name: &str) -> Result<(), String> {
        let (shared, owner) = (self.shared.clone(), name.to_string());
        vm.function("anim", "play", move |_, (dict, clip, opts): (String, String, Option<Table>)| {
            let bad = |what: &str| mlua::Error::runtime(what.to_owned());
            let mut how = crate::anim::How::default();
            if let Some(t) = opts {
                how.once = match t.get::<Value>("mode")? {
                    Value::Nil => false,
                    Value::String(s) if s.to_str()? == "loop" => false,
                    Value::String(s) if s.to_str()? == "once" => true,
                    _ => return Err(bad("mode: \"loop\" or \"once\"")),
                };
                how.duration = match t.get::<Value>("duration")? {
                    Value::Nil => None,
                    Value::Integer(ms) => Some(u32::try_from(ms).map_err(|_| bad("duration: 1 to 600000 ms"))?),
                    Value::Number(ms) if ms.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(&ms) => Some(ms as u32),
                    _ => return Err(bad("duration: whole ms, 1 to 600000")),
                };
                how.cancel_on_move = match t.get::<Value>("cancel_on_move")? {
                    Value::Nil => false,
                    Value::Boolean(b) => b,
                    _ => return Err(bad("cancel_on_move: true or false")),
                };
                match t.get::<Value>("prop")? {
                    Value::Nil => {}
                    Value::Table(p) => {
                        let model: String = p.get("model").map_err(|_| bad("prop.model: a 64-bit model as hex"))?;
                        let model = u64::from_str_radix(model.trim_start_matches("0x"), 16).map_err(|_| bad("prop.model: a 64-bit model as hex"))?;
                        let bone: i64 = p.get("bone").map_err(|_| bad("prop.bone: a bone number"))?;
                        let bone = u16::try_from(bone).map_err(|_| bad("prop.bone: 0 to 4095"))?;
                        if model == 0 || bone >= 4096 { return Err(bad("prop: a model and a bone below 4096")); }
                    }
                    _ => return Err(bad("prop: {model = hex, bone = number}")),
                }
            }
            shared.borrow_mut().anim.play(&owner, &dict, &clip, how).map_err(mlua::Error::runtime)?;
            Ok(true)
        })?;
        let (shared, owner) = (self.shared.clone(), name.to_string());
        vm.function("anim", "stop", move |_, blend: Option<f32>| Ok(shared.borrow_mut().anim.stop(&owner, blend.unwrap_or(1.0))))?;
        let (shared, owner) = (self.shared.clone(), name.to_string());
        vm.function("anim", "playing", move |_, ()| Ok(shared.borrow().anim.playing(&owner)))
    }

    /// M15b75: what needs no more than a game function (natives.rs), with PC's arguments, errors and answers.
    /// M15b75: `sound.*`, as PC's resources.rs has them.
    fn api_sounds(&self, vm: &Vm, name: &str) -> Result<(), String> {
        let with = || (self.shared.clone(), name.to_string());
        fn bad<T>(t: String) -> mlua::Result<T> { Err(mlua::Error::runtime(t)) }
        let point = |t: &Table, what: &str| {
            let get = |k: &str| t.get::<Option<f64>>(k).ok().flatten().filter(|v| v.is_finite());
            match (get("x"), get("y"), get("z")) { (Some(x), Some(y), Some(z)) => Ok([x as f32, y as f32, z as f32]), _ => bad(format!("{what}: at is {{x = , y = , z = }}")) }
        };
        let (shared, owner) = with();
        vm.function("sound", "play", move |_, (file, opts): (String, Option<Table>)| {
            let mut o = crate::sounds::Options::default();
            if let Some(t) = opts {
                if let Some(at) = t.get::<Option<Table>>("at")? { o.at = Some(point(&at, "sound.play")?); }
                if let Some(r) = t.get::<Option<f64>>("range")? {
                    if !(1.0..=f64::from(crate::sounds::RANGE_MAX)).contains(&r) { return bad(format!("sound.play: range is 1 to {} metres", crate::sounds::RANGE_MAX)); }
                    o.range = r as f32;
                }
                if let Some(v) = t.get::<Option<f64>>("volume")? {
                    if !(0.0..=1.0).contains(&v) { return bad("sound.play: volume is 0 to 1".into()); }
                    o.volume = v as f32;
                }
                o.looped = t.get::<Option<bool>>("loop")?.unwrap_or(false);
            }
            let mut s = shared.borrow_mut();
            s.ears();
            Ok(match s.sounds.play(&owner, &file, o) { Ok(id) => (Value::Integer(i64::from(id)), None), Err(why) => (Value::Boolean(false), Some(why)) })
        })?;
        let (shared, owner) = with();
        vm.function("sound", "stop", move |_, id: i64| Ok(u32::try_from(id).is_ok_and(|id| shared.borrow_mut().sounds.stop(&owner, id))))?;
        let (shared, owner) = with();
        vm.function("sound", "move", move |_, (id, at): (i64, Table)| {
            let at = point(&at, "sound.move")?;
            Ok(u32::try_from(id).is_ok_and(|id| shared.borrow_mut().sounds.place(&owner, id, at)))
        })?;
        let (shared, owner) = with();
        vm.function("sound", "playing", move |_, id: i64| Ok(u32::try_from(id).is_ok_and(|id| shared.borrow().sounds.playing(&owner, id))))
    }
    /// The server's sound files that have come; and the SPEAK packets of them to send now.
    pub fn sounds_take(&mut self, files: Vec<larp_net::streams::Staged>) {
        let n = self.shared.borrow_mut().sounds.take(files);
        if n > 0 { self.say(format!("sounds: {n} of the server's ready")); }
    }
    pub fn sounds_out(&mut self) -> Vec<Vec<u8>> {
        let mut s = self.shared.borrow_mut();
        s.ears();
        s.sounds.frames(Instant::now())
    }

    fn api_natives(&self, vm: &Vm, name: &str) -> Result<(), String> {
        let with = || (self.shared.clone(), name.to_string());
        let whole = |v: &Value| match v { Value::Integer(i) => Some(i64::from(*i)), Value::Number(f) if f.fract() == 0.0 && f.abs() < 1e15 => Some(*f as i64), _ => None };
        let err = |t: &str| mlua::Error::runtime(t.to_owned());
        let (shared, _) = with();
        vm.function("weapon", "current", move |_, ()| Ok(shared.borrow_mut().natives.weapon().map(|w| format!("{w:08x}"))))?;
        let (shared, _) = with();
        vm.function("ammo", "count", move |_, ()| Ok(shared.borrow_mut().natives.ammo()))?;
        let (shared, owner) = with();
        vm.function("ammo", "fill", move |_, amount: Option<i64>| {
            if amount.is_some_and(|a| !(0..=9999).contains(&a)) { return Err(err("ammo is 0 to 9999")); }
            let mut s = shared.borrow_mut();
            Ok(allowed(&mut s, &owner, CAP_WEAPON) && s.natives.fill(amount.map(|a| a as i32)))
        })?;
        let obj = move |v: &Value| match v { Value::Nil => Ok(false), v => whole(v).filter(|i| u32::try_from(*i).is_ok()).map(|_| true).ok_or_else(|| err("car.door: car is a shared car's id, or nil for the car you drive")) };
        let (shared, owner) = with();
        vm.function("car", "door", move |_, (a, b, c): (Value, Value, Value)| {
            let (car, door, open) = if c.is_nil() { (Value::Nil, a, b) } else { (a, b, c) };
            let Value::Boolean(open) = open else { return Err(err("car.door: open is true or false")) };
            let other = obj(&car)?;
            let door = match &door {
                Value::String(s) => crate::natives::DOORS.iter().position(|n| s.as_bytes() == n.as_bytes()).map(|i| i as u8),
                v => whole(v).filter(|i| (0..6).contains(i)).map(|i| i as u8),
            }.ok_or_else(|| err("car.door: door is 0 to 5 or front_left, rear_left, front_right, rear_right, hood or boot"))?;
            if other { return Ok((false, Some("no car"))); } // a shared car by its id: not known to the PS5's bridge
            let mut s = shared.borrow_mut();
            if !car_allowed(&mut s, &owner) { return Ok((false, Some("not yours"))); }
            let driving = s.car_now().is_some_and(|c| c.driving);
            Ok(match s.natives.door(driving, door, open) { Ok(()) => (true, None), Err(why) => (false, Some(why)) })
        })?;
        let (shared, _) = with();
        vm.function("car", "doors", move |_, car: Value| if obj(&car)? { Ok(None) } else { Ok(shared.borrow_mut().natives.doors()) })?;
        let (shared, _) = with();
        vm.function("car", "horn", move |_, ()| { let mut s = shared.borrow_mut(); let driving = s.car_now().is_some_and(|c| c.driving); Ok(s.natives.horn(driving)) })?;
        let shared = self.shared.clone();
        vm.function("car", "key_locked", move |_, ()| Ok(shared.borrow_mut().natives.key_locked()))?;
        let (shared, owner) = (self.shared.clone(), name.to_string());
        vm.function("car", "unlock_keys", move |_, ()| {
            let mut s = shared.borrow_mut();
            let driving = s.car_now().is_some_and(|c| c.driving) && car_allowed(&mut s, &owner);
            Ok(match s.natives.unlock_keys(driving) { Ok(()) => (true, None), Err(why) => (false, Some(why)) })
        })?;
        let (shared, owner) = with();
        vm.function("ped", "set", move |_, opts: Option<Table>| {
            let mut s = shared.borrow_mut();
            let Some(t) = opts else { s.natives.ped_forget(&owner); return Ok((true, None)) };
            let bad = || err("ped.set: {frozen = true|false, invincible = true|false, move = 0.5 to 1.15}, or nil");
            let (mut frozen, mut invincible, mut pace) = (None, None, 1.0);
            for pair in t.pairs::<Value, Value>() {
                let (Value::String(key), value) = pair? else { return Err(bad()) };
                match (&*key.to_str()?, value) {
                    ("frozen", Value::Boolean(on)) => frozen = Some(on),
                    ("invincible", Value::Boolean(on)) => invincible = Some(on),
                    ("move", Value::Number(n)) if (0.5..=1.15).contains(&n) => pace = n,
                    ("move", Value::Integer(1)) => {}
                    _ => return Err(bad()),
                }
            }
            s.natives.ped_set(&owner, frozen, invincible);
            Ok((true, (pace != 1.0).then_some("move: no effect on your own character seen in the game yet")))
        })?;
        let (shared, owner) = with();
        vm.function("noclip", "set", move |_, on: bool| { shared.borrow_mut().natives.noclip_set(&owner, on); Ok(()) })?;
        let (shared, _) = with();
        vm.function("noclip", "on", move |_, ()| Ok(shared.borrow().natives.noclip_on()))?;
        let (shared, _) = with();
        // M15b76: FasterMP's ragdoll.rs: its limits, its order of refusals
        vm.function("ped", "ragdoll", move |_, (ms, opts): (f64, Option<Table>)| {
            let mut push = None;
            if !(250.0..=10_000.0).contains(&ms) { return Err(err("ped.ragdoll: ms is a number from 250 to 10000")); }
            if let Some(p) = opts.map(|o| o.get::<Option<Table>>("push")).transpose()?.flatten() {
                let (Some(x), Some(y), Some(z)) = (p.get::<Option<f64>>("x")?, p.get::<Option<f64>>("y")?, p.get::<Option<f64>>("z")?) else { return Err(err("ped.ragdoll: push needs x, y and z")) };
                if !((x * x + y * y + z * z).sqrt() <= 40.0) { return Err(err("ped.ragdoll: push is x, y and z in metres a second, 40 at most in all")); }
                push = Some([x as f32, y as f32, z as f32]);
            }
            let s = &mut *shared.borrow_mut();
            let (me, (v, down)) = (s.own_now(), s.own_moves);
            let no = if s.natives.fall_busy() { Some("busy") } else if me.pos.is_none() { Some("no player") } else if me.dead { Some("dead") } else if me.in_car { Some("in car") }
                else if me.moving { Some("moving") } else if down { Some("down") } else { None };
            if no.is_none() { s.natives.fall(ms.round() as i32, push.map(|p| std::array::from_fn(|i| v[i] + p[i]))); }
            Ok((no.is_none(), no))
        })?;
        let effect = move |v: &Value| match v {
            Value::String(n) => Ok(crate::effects::joaat(&n.to_str()?)),
            v => whole(v).and_then(|n| u32::try_from(n).ok()).ok_or_else(|| err("screen.effect: the effect is a name or a hash")),
        };
        let (shared, owner) = with();
        vm.function("screen", "effect", move |_, v: Value| {
            let h = effect(&v)?;
            Ok(match shared.borrow_mut().natives.effect(&owner, h) { Ok(()) => (true, None), Err(why) => (false, Some(why)) })
        })?;
        let (shared, owner) = with();
        vm.function("screen", "filter", move |_, (name, opts): (Option<String>, Option<Table>)| {
            let mut s = shared.borrow_mut();
            let Some(name) = name else { s.natives.filter(&owner, None).ok(); return Ok((true, None)) };
            let get = |k: &str| opts.as_ref().map_or(Ok(None), |t| t.get::<Option<f64>>(k));
            let (strength, ms) = (get("strength")?.unwrap_or(1.0), get("ms")?.unwrap_or(0.0));
            if !(0.0..=1.0).contains(&strength) { return Err(err("screen.filter: `strength` is a number from 0 to 1")); }
            if !(0.0..=10_000.0).contains(&ms) { return Err(err("screen.filter: `ms` is a number from 0 to 10000")); }
            Ok(match s.natives.filter(&owner, Some((&name, strength as f32, ms as u32))) { Ok(()) => (true, None), Err(why) => (false, Some(why)) })
        })?;
        let (shared, owner) = with();
        vm.function("screen", "effect_stop", move |_, v: Option<Value>| { let h = v.map(|v| effect(&v)).transpose()?; shared.borrow_mut().natives.effect_stop(&owner, h); Ok(()) })
    }

    /// XEL port, step 5: `camera.*`, `peds.*`, `ped.hide`, `ped.face`, `skin.preset`, with PC's arguments, errors and answers.
    fn api_scene(&self, vm: &Vm, name: &str) -> Result<(), String> {
        const OFF: &str = "the PS5 has its side off (switches.txt xel_scene)";
        fn point(t: &Table, what: &str) -> mlua::Result<[f32; 3]> {
            let get = |k: &str| t.get::<Option<f32>>(k).ok().flatten();
            match (get("x"), get("y"), get("z")) {
                (Some(x), Some(y), Some(z)) => Ok([x, y, z]),
                _ => Err(mlua::Error::runtime(format!("camera.set: {what} is {{x = , y = , z = }}"))),
            }
        }
        fn ease(ms: Option<f64>) -> mlua::Result<u16> {
            let ms = ms.unwrap_or(0.0);
            if !(0.0..=10_000.0).contains(&ms) { return Err(mlua::Error::runtime("camera: ms is 0 to 10000")); }
            Ok(ms as u16)
        }
        let with = || (self.shared.clone(), name.to_string());
        let (shared, owner) = with();
        vm.function("camera", "set", move |_, (at, look, fov, ms): (Table, Table, Option<f64>, Option<f64>)| {
            let (at, look) = (point(&at, "the place")?, point(&look, "what it looks at")?);
            let (fov, ms) = (fov.filter(|f| f.is_finite()).map(|f| f as f32), ease(ms)?);
            let s = &mut shared.borrow_mut().scene;
            if !s.works() { return Ok((false, Some(OFF))); }
            Ok(match s.set_camera(&owner, at, look, fov, ms) { Ok(()) => (true, None), Err(why) => (false, Some(why)) })
        })?;
        let (shared, owner) = with();
        vm.function("camera", "clear", move |_, ms: Option<f64>| Ok(shared.borrow_mut().scene.clear_camera(&owner, ease(ms)?)))?;
        let (shared, owner) = with();
        vm.function("camera", "held", move |_, ()| Ok(shared.borrow().scene.held(&owner)))?;
        let (shared, _) = with();
        vm.function("camera", "get", move |lua, ()| match shared.borrow().scene.view() {
            Some(c) => to_lua(lua, &serde_json::json!({"x": c.at[0], "y": c.at[1], "z": c.at[2], "pitch": c.pitch.to_degrees(), "heading": c.heading.to_degrees().rem_euclid(360.0), "fov": c.fov})),
            None => Ok(Value::Nil),
        })?;

        let (shared, owner) = with();
        vm.function("peds", "place", move |_, list: Table| {
            let bad = |what: String| mlua::Error::runtime(what);
            let (mut want, mut clothes) = (Vec::new(), false);
            for item in list.sequence_values::<Table>() {
                let t = item?;
                let num = |k: &str| match t.get::<Value>(k)? {
                    Value::Number(v) => Ok(v as f32),
                    Value::Integer(v) => Ok(v as f32),
                    _ => Err(bad(format!("an organizer needs a number {k}"))),
                };
                let at = [num("x")?, num("y")?, num("z")?];
                let heading = if t.get::<Value>("heading")?.is_nil() { 0.0 } else { num("heading")? };
                if !at.iter().chain([&heading]).all(|v| v.is_finite()) { return Err(bad("an organizer's place is not a number".into())); }
                let model = match t.get::<Value>("model")? {
                    Value::String(s) => { let s = s.to_str()?; u64::from_str_radix(s.trim_start_matches("0x"), 16).map_err(|_| bad(format!("model {} is not a hex hash", &*s)))? }
                    Value::Nil => return Err(bad("a person needs a model (a hex hash)".into())),
                    _ => return Err(bad("an organizer's model is a hex string".into())),
                };
                let look = match t.get::<Value>("preset")? {
                    Value::Nil => 0,
                    Value::String(s) => { let s = s.to_str()?; look_key(&s).ok_or_else(|| bad(format!("preset {} is not 8 hex digits", &*s)))? }
                    _ => return Err(bad("a preset is 8 hex digits, as skin.preset gives it".into())),
                };
                clothes |= !t.get::<Value>("items")?.is_nil();
                if want.len() == crate::scene::MOST { return Err(bad("peds.place takes at most 16 people".into())); }
                want.push(crate::scene::Person { at, heading: heading.rem_euclid(360.0), model, look });
            }
            let s = &mut shared.borrow_mut().scene;
            if !s.works() { return Ok((false, Some(OFF))); }
            if clothes { return Ok((false, Some("the PS5 can't dress placed people yet"))); }
            Ok(match s.place(&owner, want) { Ok(()) => (true, None), Err(why) => (false, Some(why)) })
        })?;
        let (shared, owner) = with();
        vm.function("peds", "presets", move |lua, ()| {
            let t = lua.create_table()?;
            for (i, look) in shared.borrow().scene.looks(&owner).into_iter().enumerate() {
                match look { Some(k) => t.raw_set(i + 1, format!("{k:08x}"))?, None => t.raw_set(i + 1, false)? }
            }
            Ok(t)
        })?;
        let (shared, owner) = with();
        vm.function("peds", "clear", move |_, ()| { shared.borrow_mut().scene.clear(&owner); Ok(true) })?;

        let (shared, _) = with();
        vm.function("ped", "face", move |_, heading: f64| {
            if !heading.is_finite() { return Err(mlua::Error::runtime("ped.face: a heading in degrees")); }
            let s = &mut *shared.borrow_mut();
            let me = s.own_now();
            let no = if !s.scene.works() { Some(OFF) } else if me.pos.is_none() || me.dead { Some("no player") } else if me.in_car { Some("in a vehicle") } else if me.moving { Some("moving") } else { None };
            if no.is_none() { s.scene.face(heading as f32); }
            Ok((no.is_none(), no))
        })?;
        let (shared, owner) = with();
        vm.function("ped", "hide", move |_, on: bool| { shared.borrow_mut().scene.hide(&owner, on); Ok(()) })?;
        Ok(())
    }

    /// XEL port: `map.marks`, `marker.*`, `seat.*`, `weapon.remove`, `health.*`, with PC's arguments, errors and answers.
    fn api_effects(&self, vm: &Vm, name: &str) -> Result<(), String> {
        use crate::effects as e;
        let err = mlua::Error::runtime::<String>;
        let (shared, owner) = (self.shared.clone(), name.to_string());
        vm.function("map", "marks", move |_, list: Option<Table>| {
            let mut out = Vec::new();
            if let Some(list) = list {
                for m in list.sequence_values::<Table>() {
                    let m = m?;
                    if out.len() == e::MAX_MARKS { return Err(err(format!("at most {} race marks", e::MAX_MARKS))); }
                    let t = |k: &str| m.get::<Option<String>>(k);
                    let kind: String = m.get("kind")?;
                    out.push(e::mark([m.get("x")?, m.get("y")?, m.get("z")?], &kind, t("label")?.as_deref(), t("icon")?.as_deref(), t("colour")?.as_deref(), t("icon_colour")?.as_deref()).map_err(err)?);
                }
            }
            let mut s = shared.borrow_mut();
            if !allowed(&mut s, &owner, CAP_MAP) { return Ok(false); }
            s.fx.map_marks(&owner, out);
            Ok(true)
        })?;
        fn marker_id(call: &str, id: &Value) -> mlua::Result<e::Id> {
            Some(match id {
                Value::String(s) => s.to_str().ok().filter(|t| (1..=e::ID_LEN).contains(&t.len())).map(|t| e::Id::Name(t.to_string())),
                Value::Integer(n) => Some(e::Id::Num(*n as i64)),
                Value::Number(n) => (n.is_finite() && n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_992.0).then_some(e::Id::Num(*n as i64)),
                _ => None,
            }).flatten().ok_or_else(|| mlua::Error::runtime(format!("{call}: id is a text of 1 to {} bytes or a whole number", e::ID_LEN)))
        }
        let (shared, owner) = (self.shared.clone(), name.to_string());
        vm.function("marker", "set", move |_, (id, t): (Value, Table)| {
            let num = |k: &str| t.get::<Option<f64>>(k)?.ok_or_else(|| mlua::Error::runtime("marker.set: x, y and z are numbers"));
            let or = |k: &str, d: f64| t.get::<Option<f64>>(k).map(|v| v.unwrap_or(d));
            let word = |k: &str, d: &str, f: fn(&str) -> Option<u32>, what: &str| -> mlua::Result<u32> {
                let bad = || mlua::Error::runtime(format!("marker.set: {k} is {what}"));
                match t.get::<Value>(k)? {
                    Value::Nil => f(d).ok_or_else(bad),
                    Value::String(s) => s.to_str().ok().and_then(|s| f(&s)).ok_or_else(bad),
                    _ => Err(bad()),
                }
            };
            let at = [num("x")?, num("y")?, num("z")?];
            let model = word("kind", "cylinder", e::shape, "\"cylinder\", \"chevron\" or \"pink_cylinder\"")?;
            let key = if matches!(t.get::<Value>("colour")?, Value::Nil) { "color" } else { "colour" };
            let colour = word(key, "red", e::colour, "a colour name (letters, digits and underscores)")?;
            let spec = e::Spec::new(at, model, colour, or("scale", 1.0)?, [or("rx", 0.0)?, or("ry", 0.0)?, or("rz", 0.0)?], or("alpha", 1.0)?).map_err(err)?;
            let id = marker_id("marker.set", &id)?;
            let mut s = shared.borrow_mut();
            if !allowed(&mut s, &owner, CAP_MARKER) { return Ok(false); }
            s.fx.ground.set(&owner, id, spec).map(|_| true).map_err(err)
        })?;
        let (shared, owner) = (self.shared.clone(), name.to_string());
        vm.function("marker", "clear", move |_, id: Value| Ok(shared.borrow_mut().fx.ground.clear(&owner, &marker_id("marker.clear", &id)?)))?;

        let (shared, owner) = (self.shared.clone(), name.to_string());
        vm.function("seat", "put", move |_, (car, seat, secs): (Option<u32>, Option<i32>, Option<f64>)| {
            if car.is_some() {
                if seat.is_some_and(|n| !(-1..=e::LAST_SEAT).contains(&n)) { return Err(err(format!("seat.put: seat is -1 (the driver) or 0 to {}", e::LAST_SEAT))); }
                if secs.is_some_and(|n| !(1.0..=60.0).contains(&n)) { return Err(err("seat.put: retry window is 1 to 60 seconds".into())); }
            }
            let mut s = shared.borrow_mut();
            if car.is_some() && !car_allowed(&mut s, &owner) { return Ok((false, Some("not allowed on this PS5"))); }
            Ok(match s.fx.seat_put(&owner, car, seat, secs) { Ok(()) => (true, None), Err(why) => (false, Some(why)) })
        })?;
        let (shared, owner) = (self.shared.clone(), name.to_string());
        vm.function("seat", "leave", move |_, ()| {
            let mut s = shared.borrow_mut();
            let me = s.own_now();
            if me.in_car && !car_allowed(&mut s, &owner) { return Ok((false, Some("not allowed on this PS5"))); }
            Ok(match s.fx.seat_leave(me) { Ok(()) => (true, None), Err(why) => (false, Some(why)) })
        })?;

        let (shared, owner) = (self.shared.clone(), name.to_string());
        vm.function("weapon", "remove", move |_, weapon: String| {
            let hash = Some(&weapon).filter(|w| (1..=8).contains(&w.len())).and_then(|w| u32::from_str_radix(w, 16).ok())
                .ok_or_else(|| mlua::Error::runtime("weapon.remove: a weapon's hash, as weapon.current gives it"))?;
            let mut s = shared.borrow_mut();
            if !allowed(&mut s, &owner, CAP_WEAPON) { return Ok((false, Some("not allowed on this PS5"))); }
            s.weapon_used = true;
            let me = s.own_now();
            Ok(match s.fx.weapon_remove(hash, me) { Ok(()) => (true, None), Err(why) => (false, Some(why)) })
        })?;

        // `weapon_step`, for FasterMP's own `weapons` resource only, as on PC: a weapon given and taken in hand
        if name == "weapons" && self.shared.borrow().caps.has(name, CAP_WEAPON) {
            let shared = self.shared.clone();
            vm.function("", "weapon_step", move |_, key: Option<String>| Ok(shared.borrow_mut().weapon_step(key.as_deref())))?;
        }

        // without the game side the functions aren't there, so a script that looks for them goes its other way
        if !self.shared.borrow().caps.has(name, CAP_HEALTH) { return Ok(()); }
        let shared = self.shared.clone();
        vm.function("health", "set", move |_, n: f64| {
            if !n.is_finite() || !(0.0..=100_000.0).contains(&n) { return Err(mlua::Error::runtime("health.set: health is a number from 0 to 100000")); }
            let n = if n > 0.0 { (n.round() as i32).max(1) } else { 0 };
            Ok(shared.borrow_mut().fx.health_set(n).map_or(Value::Boolean(false), |h| Value::Integer(h.into())))
        })?;
        let shared = self.shared.clone();
        vm.function("health", "revive", move |_, at: (Option<f64>, Option<f64>, Option<f64>)| {
            let at = match at {
                (None, None, None) => None,
                (Some(x), Some(y), Some(z)) if [x, y, z].iter().all(|v| v.is_finite() && v.abs() <= 100_000.0) => Some([x as f32, y as f32, z as f32]),
                (Some(_), Some(_), Some(_)) => return Err(mlua::Error::runtime("health.revive: x, y and z are numbers within 100000 of the origin")),
                _ => return Err(mlua::Error::runtime("health.revive: give x, y and z together, or none")),
            };
            Ok(shared.borrow_mut().fx.health_revive(at))
        })?;
        let (shared, owner) = (self.shared.clone(), name.to_string());
        vm.function("health", "hold", move |_, on: bool| Ok(shared.borrow_mut().fx.health_hold(&owner, on)))
    }

    /// M15b59: 195's bridge-only APIs (chat, voice, map, playerblips) and the noted no-ops.
    fn api_195(&self, vm: &Vm, name: &str) -> Result<(), String> {
        vm.function("chat", "masked", |_, text: String| Ok(larp_net::names::masked(&text).into_owned()))?;
        vm.function("chat", "filter_swearing", |_, ()| Ok(CHAT_FILTER_SWEARING))?;
        vm.function("chat", "show_ids", |_, _: Variadic<Value>| Ok(true))?;
        vm.function("chat", "set_tags", |_, _: Variadic<Value>| Ok(true))?;
        vm.function("voice", "mutes", |_, ()| Ok(talk::mutes()))?;
        let shared = self.shared.clone();
        vm.function("voice", "mute", move |_, (id, mute): (u32, bool)| {
            let here = shared.borrow().view.as_ref().is_some_and(|v| v.players.contains_key(&id));
            if here { talk::set_muted(id, mute); }
            Ok(here)
        })?;
        vm.function("voice", "talking", |_, id: Option<u32>| Ok(talk::talking(id)))?;
        // M15b66: our player's wanted level
        let shared = self.shared.clone();
        vm.function("wanted", "get", move |_, ()| Ok(shared.borrow().wanted))?;
        let level = |v: f64| if v.fract() == 0.0 && (0.0..=6.0).contains(&v) { Ok(v as u8) } else { Err(mlua::Error::runtime("a whole number from 0 to 6")) };
        let (shared, owner) = (self.shared.clone(), name.to_string());
        vm.function("wanted", "set", move |_, v: f64| {
            let v = level(v)?;
            let mut s = shared.borrow_mut();
            cap(&mut s, &owner, CAP_WANTED)?;
            if v > 0 && s.wanted_max() == 0 { return Ok(false); }
            s.ask_wanted(v);
            Ok(true)
        })?;
        let (shared, owner) = (self.shared.clone(), name.to_string());
        vm.function("wanted", "clear", move |_, ()| {
            let mut s = shared.borrow_mut();
            cap(&mut s, &owner, CAP_WANTED)?;
            s.ask_wanted(0);
            Ok(true)
        })?;
        let (shared, owner) = (self.shared.clone(), name.to_string());
        vm.function("wanted", "set_max", move |_, v: Option<f64>| {
            let v = v.map(level).transpose()?;
            let mut s = shared.borrow_mut();
            match v {
                Some(v) => { cap(&mut s, &owner, CAP_WANTED)?; s.wanted_caps.insert(owner.clone(), v); }
                None => { s.wanted_caps.remove(&owner); }
            }
            Ok(())
        })?;
        self.api_car(vm, name)?; // M15b70
        self.api_effects(vm, name)?; // XEL port
        self.api_natives(vm, name)?; // M15b75
        self.api_sounds(vm, name)?;
        self.api_labels(vm, name)?;
        if self.shared.borrow().caps.has(name, CAP_ANIM) { self.api_anim(vm, name)?; }
        if self.shared.borrow().caps.has(name, CAP_SCENE) { self.api_scene(vm, name)?; }
        // M15b72: PC's `skin.outfit`, for a body the server gave
        let (shared, owner) = (self.shared.clone(), name.to_string());
        vm.function("skin", "outfit", move |_, look: Option<Table>| {
            let no = |why: &str| Ok((Value::Boolean(false), Some(why.to_owned())));
            let Some(look) = look else { return Ok((Value::Nil, Some("The PS5 can't read its clothes yet.".to_owned()))) };
            let items = look_of(&look).map_err(mlua::Error::runtime)?;
            if look.get::<Option<bool>>("replace")?.unwrap_or(false) { return no("Taking clothes off first is not on the PS5 yet."); }
            let mut s = shared.borrow_mut();
            if !s.caps.has(&owner, CAP_SKIN) { return no("Not allowed on this PS5."); }
            let Some(model) = s.skin else { return no("On the PS5 clothes only go on a body the server gave you.") };
            let want = (owner.clone(), model, items);
            if s.wear.as_ref() != Some(&want) { s.wear = Some(want); s.wear_serial = s.wear_serial.wrapping_add(1).max(1); }
            Ok((Value::Boolean(true), None))
        })?;
        let shared = self.shared.clone();
        vm.function("skin", "outfit_done", move |_, ()| {
            let s = shared.borrow();
            let asked = s.wear.as_ref().map_or(0, |w| w.2.len());
            Ok((if s.wear_said.0 == s.wear_serial && s.wear_said.1 == 1 { (s.wear_said.2 as usize).min(asked) } else { 0 }, asked))
        })?;
        // M15b71: the same rules and words as PC's `screen.fade`
        let (shared, owner) = (self.shared.clone(), name.to_string());
        vm.function("screen", "fade", move |_, (to, ms): (f64, f64)| {
            use crate::fade::MAX_MS;
            if !to.is_finite() || !(0.0..=1.0).contains(&to) { return Err(mlua::Error::runtime("screen.fade: `to` is a number from 0 (clear) to 1 (black)")); }
            if !ms.is_finite() || !(0.0..=MAX_MS).contains(&ms) { return Err(mlua::Error::runtime(format!("screen.fade: `ms` is a number from 0 to {MAX_MS}"))); }
            shared.borrow_mut().fades.ask(&owner, to as f32, ms, fade_clock(), 0);
            Ok(true)
        })?;
        // the PS5 has no IPLs to load from here
        vm.function("map", "load", |_, _: Variadic<Value>| Ok(false))?;
        vm.function("map", "loaded", |_, _: Variadic<Value>| Ok(false))?;
        vm.function("map", "unload", |_, _: Variadic<Value>| Ok(false))?;
        let note = |vm: &Vm, ns: &'static str, f: &'static str, ret: Option<bool>| {
            let (shared, owner) = (self.shared.clone(), name.to_string());
            vm.function(ns, f, move |_, _: Variadic<Value>| {
                let mut s = shared.borrow_mut();
                if s.noted.insert(format!("{owner}:{ns}.{f}")) {
                    s.notes.push(format!("[{owner}] {ns}.{f}: not on the PS5, ignored"));
                }
                Ok(ret)
            })
        };
        // no player-blip command in this bridge yet (PNUT's CMD 11 isn't in our tree): says no, so /blips
        // tells the player it's unavailable
        note(vm, "playerblips", "enable", Some(false))?;
        for (ns, f) in NOOP_APIS { note(vm, ns, f, None)?; }
        Ok(())
    }

    /// The functions FasterMP gives client scripts, aimed at the PS5.
    fn api(&self, vm: &Vm, b: &Bundle) -> Result<(), String> {
        let name = b.name.clone();
        vm.function("", "IsTitleOverlayOpen", |_, ()| Ok(false))?;
        if name == "voice" {
            vm.function("voice", "wideband", |_, ()| {
                crate::voice::WIDEBAND.store(true, std::sync::atomic::Ordering::Release);
                Ok(())
            })?;
        }
        // No HTML on the PS5: resources fall back to their native panels.
        // M15c: FasterMP's player list and voice range map, drawn as panels (NUI_PANELS); other pages: no page
        let page = if { let s = self.shared.borrow(); s.xel_on() && s.caps.has(&name, CAP_MENU) } { crate::pages::page_for(&name, &self.shared.borrow().keymap) } else { None };
        let built_in = page.is_some();
        if let Some(p) = page { self.shared.borrow_mut().pages.insert(name.clone(), p); self.page_api(vm, &name)?; }
        else if NUI_PANELS.contains(&name.as_str()) {
            vm.enable_nui_callbacks()?;
            vm.function("", "IsNuiReady", |_, ()| Ok(true))?;
            let (shared, owner) = (self.shared.clone(), name.clone());
            vm.function("", "IsNuiFocused", move |_, ()| Ok(shared.borrow().nui_focus.contains(&owner)))?;
            vm.function("", "SetNuiFocusKeepInput", |_, _: Variadic<Value>| Ok(()))?;
            let (shared, owner) = (self.shared.clone(), name.clone());
            vm.function("", "SetNuiFocus", move |_, (focus, _cursor): (bool, Option<bool>)| {
                let mut s = shared.borrow_mut();
                if focus { s.nui_focus.insert(owner.clone()); s.capture.insert(owner.clone()); }
                else { s.nui_focus.remove(&owner); s.capture.remove(&owner); }
                Ok(true)
            })?;
            let (shared, owner) = (self.shared.clone(), name.clone());
            vm.function("", "SendNUIMessage", move |_, msg: Value| {
                let Ok(m) = sixm_script::nui::message(msg) else { return Ok((false, Some("bad message".to_string()))) };
                let mut s = shared.borrow_mut();
                let shown = |s: &mut Shared, k: u8, p: Option<Panel>| s.put(k, &owner, p);
                match (owner.as_str(), m["type"].as_str().unwrap_or("")) {
                    ("roster", "sixm-roster-start") => { s.roster_head = m.clone(); s.roster.clear(); }
                    ("roster", "sixm-roster-part") => { let rows = m["rows"].as_array().cloned().unwrap_or_default(); s.roster.extend(rows); }
                    ("roster", "sixm-roster-commit") => { let p = roster_panel(&s.roster_head, &s.roster); shown(&mut s, 0, Some(p)); }
                    ("roster", "sixm-roster-close") => shown(&mut s, 0, None),
                    ("voice", "sixm-voicemap") => { let p = voicemap_panel(&m["map"]); shown(&mut s, 1, Some(p)); }
                    ("voice", "sixm-voicemap-hide") => shown(&mut s, 1, None),
                    _ => return Ok((false, Some("no page on the PS5".to_string()))),
                }
                Ok((true, None))
            })?;
        } else {
            vm.function("", "IsNuiReady", |_, ()| Ok(false))?;
            vm.function("", "IsNuiFocused", |_, ()| Ok(false))?;
            vm.function("", "SendNUIMessage", |_, _: Value| Ok((false, Some("no page on the PS5".to_string()))))?;
            // Robust (b194r): FiveM-style resources (KiwiRP...) call these at load; with no page they are
            // no-ops, noted once per resource and function, so the script goes on instead of failing.
            for f in NUI_STUBS {
                let (shared, owner) = (self.shared.clone(), name.clone());
                vm.function("", f, move |_, _: Variadic<Value>| {
                    let mut s = shared.borrow_mut();
                    if s.noted.insert(format!("{owner}:{f}")) {
                        s.notes.push(format!("[{owner}] {f}: no page on the PS5, ignored"));
                    }
                    Ok(())
                })?;
            }
            if self.shared.borrow().caps.has(&name, CAP_MENU) { self.nui_fallback(vm, b)?; }
        }
        if built_in {}
        else if self.shared.borrow().caps.has(&name, CAP_MENU) { self.ps5menu_api(vm, &name)?; }
        else if b.files.contains_key("ps5_menu.luau") || b.scripts.iter().any(|p| b.files.get(p).is_some_and(|t| ["NUI", "Nui", "ps5menu"].iter().any(|w| t.contains(w)))) {
            // nothing to refuse (the functions aren't there), so only the log says why it has no menu
            let mut s = self.shared.borrow_mut();
            if s.cap_said.insert((name.clone(), CAP_MENU)) { s.notes.push(format!("capability off: ui.menu (resource {name})")); }
        }
        self.api_195(vm, &name)?;
        // M15b65: as FasterMP's client: the running resources' own commands, restricted ones left out
        let shared = self.shared.clone();
        vm.function("", "commands", move |lua, ()| to_lua(lua, &Json::Array(shared.borrow().commands.clone())))?;
        let shared = self.shared.clone();
        vm.function("net", "emit", move |lua, (event, args): (String, Variadic<Value>)| {
            shared.borrow_mut().out.push(Out::Emit(event, to_json(lua, args)?));
            Ok(())
        })?;
        let shared = self.shared.clone();
        vm.function("", "execute", move |_, line: String| {
            shared.borrow_mut().out.push(Out::Execute(line));
            Ok(())
        })?;

        let (shared, owner) = (self.shared.clone(), name.clone());
        vm.function("ui", "show", move |_, (surf, columns, rows): (String, u16, Table)| {
            let k = surface(&surf)?;
            let p = panel(columns, rows)?;
            shared.borrow_mut().put(k, &owner, Some(p));
            Ok(true)
        })?;
        let (shared, owner) = (self.shared.clone(), name.clone());
        vm.function("ui", "hide", move |_, surf: String| {
            let k = surface(&surf)?;
            shared.borrow_mut().put(k, &owner, None);
            Ok(())
        })?;
        let (shared, owner) = (self.shared.clone(), name.clone());
        // M15b49m: the game's own notices are not on the PS5 yet: shown with Duo's ticker, title and line in one.
        vm.function("ui", "game_notice", move |_, (kind, title, line, secs): (String, String, Option<String>, Option<f64>)| {
            if !matches!(kind.as_str(), "big" | "toast" | "tip" | "card" | "banner") {
                return Err(mlua::Error::runtime(format!("ui.game_notice: unknown kind {kind}")));
            }
            let mut s = shared.borrow_mut();
            cap(&mut s, &owner, CAP_NOTICE)?;
            let cut = |t: &str| -> String { t.chars().filter(|c| !c.is_control()).take(200).collect() };
            let mut text = cut(&title);
            if let Some(l) = line.as_deref().filter(|l| !l.is_empty()) { text.push_str(": "); text.push_str(&cut(l)); }
            let ms = (secs.filter(|v| v.is_finite()).unwrap_or(4.0).clamp(0.5, 30.0) * 1000.0) as u32;
            s.to_ps5.push(ToPs5::Notify(ps5_words(&text).chars().take(300).collect(), ms.min(15_000)));
            Ok(true)
        })?;
        let shared = self.shared.clone();
        vm.function("ui", "notify", move |_, (text, ms): (String, Option<u32>)| {
            shared.borrow_mut().to_ps5.push(ToPs5::Notify(ps5_words(&text).chars().take(300).collect(), ms.unwrap_or(4000).clamp(500, 15_000)));
            Ok(())
        })?;

        let (shared, owner) = (self.shared.clone(), name.clone());
        vm.function("input", "capture", move |_, on: bool| {
            let mut s = shared.borrow_mut();
            if on { s.capture.insert(owner.clone()); } else { s.capture.remove(&owner); }
            Ok(())
        })?;
        let (shared, owner) = (self.shared.clone(), name.clone());
        vm.function("input", "text", move |_, on: bool| {
            let mut s = shared.borrow_mut();
            let had = s.text.contains(&owner);
            s.text.retain(|w| w != &owner);
            if on {
                s.retype |= !had;
                s.text.push(owner.clone());
                s.capture.insert(owner.clone());
            }
            Ok(())
        })?;
        let (shared, owner) = (self.shared.clone(), name.clone());
        vm.function("input", "typed", move |_, ()| {
            let mut s = shared.borrow_mut();
            Ok(if s.typing(&owner) { std::mem::take(&mut s.typed) } else { String::new() })
        })?;
        let (shared, owner) = (self.shared.clone(), name.clone());
        vm.function("input", "pressed", move |_, k: String| {
            let k = key_name(&k)?;
            let mut s = shared.borrow_mut();
            if !s.polled.contains(&k) { s.polled.insert(k.clone()); }
            Ok(!s.others_typing(&owner) && s.pressed.contains(&k) || s.chords(&owner) && s.keys.pressed.contains(&k))
        })?;
        let (shared, owner) = (self.shared.clone(), name.clone());
        vm.function("input", "down", move |_, k: String| {
            let k = key_name(&k)?;
            let mut s = shared.borrow_mut();
            if !s.polled.contains(&k) { s.polled.insert(k.clone()); }
            Ok(!s.others_typing(&owner) && s.down.contains(&k) || s.chords(&owner) && s.keys.down.contains(&k))
        })?;
        // M15b60: the PS5's own (the PC client has no `released`): a key's chord was let go this tick
        let (shared, owner) = (self.shared.clone(), name.clone());
        vm.function("input", "released", move |_, k: String| {
            let k = key_name(&k)?;
            let s = shared.borrow();
            Ok(s.chords(&owner) && s.keys.released.contains(&k))
        })?;
        // M15b60: input.block / input.hide_pad, with the PC client's names, limits and errors (resources.rs
        // `input_claims`). Giving back always works; the mask itself is `input_mask`.
        let (shared, owner) = (self.shared.clone(), name.clone());
        vm.function("input", "hide_pad", move |_, (name, on): (String, bool)| {
            let bit = crate::keymap::hide_button(&name).ok_or_else(|| mlua::Error::runtime(format!("no pad button `{name}`")))?;
            let mut s = shared.borrow_mut();
            if on { cap(&mut s, &owner, CAP_INPUT)?; }
            let h = s.hidden.entry(owner.clone()).or_insert(0);
            if on { *h |= bit } else { *h &= !bit }
            if *h == 0 { s.hidden.remove(&owner); }
            Ok(())
        })?;
        let (shared, owner) = (self.shared.clone(), name.clone());
        vm.function("input", "block", move |_, (name, on): (Value, bool)| {
            use crate::keymap as km;
            let act = match name {
                Value::String(n) => n.to_str().ok().and_then(|n| km::action(&n)),
                Value::Integer(n) => km::action_hash(n as f64),
                Value::Number(n) => km::action_hash(n),
                _ => None,
            }.ok_or_else(|| mlua::Error::runtime("expected an INPUT_* name or a non-zero 32-bit action hash"))?;
            let mut s = shared.borrow_mut();
            if on {
                cap(&mut s, &owner, CAP_INPUT)?;
                if !s.blocked.get(&owner).is_some_and(|h| h.contains(&act)) {
                    if s.blocked.get(&owner).is_some_and(|h| h.len() >= km::PER_RESOURCE) {
                        return Err(mlua::Error::runtime("too many blocked controls for this resource"));
                    }
                    let all: BTreeSet<u32> = s.blocked.values().flatten().copied().collect();
                    if !all.contains(&act) && all.len() >= km::ALL {
                        return Err(mlua::Error::runtime("too many blocked controls across resources"));
                    }
                    if !km::has_button(act) && s.noted.len() < 256 && s.noted.insert(format!("{owner}:block:{act:08x}")) {
                        s.notes.push(format!("{owner}: input.block {act:08x}: no pad button known for it; not blocked on the PS5"));
                    }
                    s.blocked.entry(owner.clone()).or_default().insert(act);
                }
            } else if let Some(h) = s.blocked.get_mut(&owner) {
                h.remove(&act);
                if h.is_empty() { s.blocked.remove(&owner); }
            }
            Ok(())
        })?;
        let (shared, owner) = (self.shared.clone(), name.clone());
        vm.function("input", "pad_pressed", move |_, b: String| {
            let s = shared.borrow();
            Ok(!s.others_typing(&owner)
                && pad_bits(&b).is_some_and(|(bit, held)| s.pad_pressed & bit != 0 && s.pad_down & held == held))
        })?;
        vm.function("input", "has_key", |_, k: String| Ok(crate::keymap::canon(&k).is_some()))?;
        // M15c: FasterMP's actions, on the PS5's controller (ACTIONS). A key press that came as typed text
        // (Enter / Escape from the PS5 keyboard) counts too. While another resource's box has the
        // typing, only presses that type nothing get through: on the PS5 that is every pad press.
        let (shared, owner) = (self.shared.clone(), name.clone());
        vm.function("input", "action_pressed", move |_, id: String| {
            let s = shared.borrow();
            let Some((key, b)) = action(&id) else { return Ok(false) };
            let pad = pad_action(s.pad_pressed, s.pad_down, s.taps, b);
            let key = !key.is_empty() && s.pressed.contains(key);
            Ok(if s.others_typing(&owner) { pad } else { pad || key })
        })?;
        let shared = self.shared.clone();
        vm.function("input", "action_pad_pressed", move |_, id: String| {
            let s = shared.borrow();
            Ok(action(&id).is_some_and(|(_, b)| pad_action(s.pad_pressed, s.pad_down, s.taps, b)))
        })?;
        vm.function("input", "action_types_nothing", |_, (id, pad): (String, Option<bool>)| {
            Ok(pad.unwrap_or(false) || action(&id).is_some_and(|(k, _)| k.len() > 1 && k.starts_with('f') && k[1..].bytes().all(|c| c.is_ascii_digit())))
        })?;
        vm.function("input", "action_key", |_, id: String| Ok(action(&id).map(|(_, b)| pad_label(b))))?;
        // M15c: FasterMP's menu pages (resources.rs): only the peds resource (the F3 menu) lists and picks
        let (shared, owner) = (self.shared.clone(), name.clone());
        vm.function("ui", "page", move |lua, (arg, rev, id): (Value, Option<u64>, Option<String>)| {
            if owner == "peds" {
                let Value::String(op) = arg else { return Ok(Value::Boolean(false)) };
                let op = op.to_str()?.to_string();
                if let (Some(rev), Some(id)) = (rev, id) {
                    return Ok(Value::Boolean(shared.borrow_mut().menu.pick(op, rev, id)));
                }
                if op == "epoch" { return Ok(Value::Number(shared.borrow().menu.removed as f64)); }
                if op != "list" { return Ok(Value::Nil); }
                let list = Json::Array(shared.borrow().menu.pages.iter().map(|(name, (rev, page))| {
                    serde_json::json!({"owner": name, "rev": rev, "title": page["title"], "rows": page["rows"]})
                }).collect());
                return to_lua(lua, &list);
            }
            if matches!(arg, Value::Nil) {
                shared.borrow_mut().menu.withdraw(&owner);
                return Ok(Value::Boolean(true));
            }
            let Ok(page) = sixm_script::nui::message(arg) else { return Ok(Value::Boolean(false)) };
            Ok(Value::Boolean(shared.borrow_mut().menu.publish(&owner, page)))
        })?;
        // a built-in page's script asks before it takes the keys: what it holds itself is no reason not to (as on PC)
        let (shared, owner) = (self.shared.clone(), name.clone());
        vm.function("input", "overlay_busy", move |_, ()| {
            let s = shared.borrow();
            Ok(if built_in { s.overlay || s.capture.iter().chain(&s.nui_focus).any(|o| *o != owner) } else { !s.capture.is_empty() || !s.nui_focus.is_empty() })
        })?;

        let shared = self.shared.clone();
        vm.function("", "roster_session", move |lua, ()| {
            let s = shared.borrow();
            let latency = s.view.as_ref().and_then(|v| v.server_rtt).map(|r| r.as_millis().min(99_999) as u32);
            to_lua(lua, &serde_json::json!({ "mode": "free", "latency": latency }))
        })?;
        let shared = self.shared.clone();
        vm.function("", "me", move |lua, ()| match &shared.borrow().me {
            Some((id, name)) => to_lua(lua, &serde_json::json!({"id": id, "name": name})),
            None => Ok(Value::Nil),
        })?;
        let shared = self.shared.clone();
        vm.function("", "players", move |lua, ()| {
            let s = shared.borrow();
            let mut list: Vec<Json> = Vec::new();
            if let Some((id, name)) = &s.me {
                list.push(serde_json::json!({"id": id, "name": name}));
            }
            if let Some(v) = &s.view {
                list.extend(v.players.values().map(|p| serde_json::json!({"id": p.id, "name": p.name})));
            }
            to_lua(lua, &Json::Array(list))
        })?;
        let shared = self.shared.clone();
        vm.function("", "player", move |lua, id: u32| {
            let s = shared.borrow();
            let pos = |p: [f32; 3]| serde_json::json!({"x": p[0], "y": p[1], "z": p[2]});
            let v = s.view.as_ref();
            let j = match &s.me {
                // our own place: the state the PS5 sent last
                Some((me, name)) if *me == id => Some(serde_json::json!({"id": id, "name": name,
                    "pos": s.own.map(|o| pos(o.0)), "heading": s.own.map(|o| o.1)})),
                _ => v.and_then(|v| v.players.get(&id).map(|p| serde_json::json!({"id": id, "name": p.name,
                    "pos": v.states.get(&id).map(|(st, _)| pos(st.pos)), "heading": v.states.get(&id).map(|(st, _)| st.heading)}))),
            };
            match j { Some(j) => to_lua(lua, &j), None => Ok(Value::Nil) }
        })?;
        let (shared, owner) = (self.shared.clone(), name.clone());
        vm.function("skin", "set", move |_, (model, preset): (String, Option<String>)| {
            let model = u64::from_str_radix(model.trim_start_matches("0x"), 16).map_err(|_| mlua::Error::runtime("not a model hash"))?;
            let look = preset.map(|p| look_key(&p).ok_or_else(|| mlua::Error::runtime("not a preset key"))).transpose()?.filter(|k| *k != 0);
            let mut s = shared.borrow_mut();
            // as on PC it never fails for coming too often; the last one counts
            let soon = s.caps.has(&owner, CAP_SKIN) && s.cap_last[CAP_SKIN].is_some_and(|t| t.elapsed() < Duration::from_millis(CAPS[CAP_SKIN].1));
            if !soon { cap(&mut s, &owner, CAP_SKIN)?; }
            // the model we have: made again, as on PC. The clothes stay with the old body either way.
            let again = s.skin == Some(model) && !matches!(s.skin_later, Some(ToPs5::Skin(_)));
            let what = if let Some(k) = look { ToPs5::SkinLook(model, k) } else if again { ToPs5::SkinAgain(model) } else { ToPs5::Skin(Some(model)) };
            s.skin = Some(model);
            s.skin_look = look.map(|k| (model, k));
            if s.wear.take().is_some() { s.wear_serial = s.wear_serial.wrapping_add(1); }
            if soon { s.skin_later = Some(what); } else { s.skin_later = None; s.to_ps5.push(what); }
            Ok(())
        })?;
        let (shared, owner) = (self.shared.clone(), name.clone());
        vm.function("skin", "reset", move |_, ()| {
            let mut s = shared.borrow_mut();
            cap(&mut s, &owner, CAP_SKIN)?;
            s.skin = None; s.skin_later = None; s.skin_look = None;
            s.wear = None; s.wear_serial = s.wear_serial.wrapping_add(1); // M15b72
            s.to_ps5.push(ToPs5::Skin(None));
            Ok(())
        })?;
        // there whenever fx.skin is: a script with a saved look reads it back (xel_core's `looks`) and must not find nil
        if self.shared.borrow().caps.has(&name, CAP_SKIN) {
            let shared = self.shared.clone();
            vm.function("skin", "preset", move |_, ()| {
                let s = shared.borrow();
                let asked = |m: u64| s.skin_look.filter(|l| l.0 == m).map(|l| l.1);
                Ok(s.skin.and_then(|m| s.scene.look(m).or_else(|| asked(m))).map(|k| format!("{k:08x}")))
            })?;
        }
        let shared = self.shared.clone();
        vm.function("skin", "current", move |_, ()| Ok(shared.borrow().skin.map(|m| format!("{m:016x}"))))?;
        let (shared, owner) = (self.shared.clone(), name.clone());
        vm.function("teleport", "to", move |_, (x, y, z, ground, _opts): (f32, f32, f32, Option<bool>, Option<Table>)| {
            if ![x, y, z].iter().all(|v| v.is_finite() && v.abs() < 100_000.0) {
                return Err(mlua::Error::runtime("not a place"));
            }
            let mut s = shared.borrow_mut();
            cap(&mut s, &owner, CAP_TELEPORT)?;
            let ground = ground == Some(true);
            s.to_ps5.push(ToPs5::Teleport([x, y, z], ground));
            s.moving = Some(([x, y, z], Instant::now(), ground));
            Ok(())
        })?;
        // on the way until the PS5 says we stand there, at that height too (the floor can take 10 s to load); never for ever
        let shared = self.shared.clone();
        let of_car = self.shared.clone();
        vm.function("car", "model", move |_, ()| Ok(Some(of_car.borrow().car_model).filter(|m| *m != 0).map(|m| format!("{m:016x}"))))?;
        vm.function("teleport", "busy", move |_, ()| {
            let mut s = shared.borrow_mut();
            let Some((to, at, ground)) = s.moving else { return Ok(false) };
            let there = s.own.is_some_and(|(p, _)| (p[0] - to[0]).hypot(p[1] - to[1]) < 5.0 && (ground || (p[2] - to[2]).abs() < 5.0));
            if there || at.elapsed().as_secs() >= 20 { s.moving = None; }
            Ok(s.moving.is_some())
        })?;
        let files = b.files.clone();
        vm.function("files", "read", move |_, path: String| Ok(files.get(&path).cloned()))?;
        vm.set("CLIENT", true)?;
        Ok(())
    }

    /// Typed text for the resource with the typing ("\r" Enter, "\u{8}"
    /// Backspace, "\u{1b}" Escape), and named key presses.
    pub fn type_text(&mut self, text: &str) {
        let mut s = self.shared.borrow_mut();
        match &mut s.nui_typing { Some((_, t)) => t.push_str(text), None => s.typed.push_str(text) }
    }
    pub fn press_key(&mut self, key: &str) {
        // M15b66: the end of a menu's text row
        if key == "enter" || key == "escape" {
            let mut s = self.shared.borrow_mut();
            if let Some((owner, t)) = s.nui_typing.take() {
                if s.pages.contains_key(&owner) {
                    let now = s.page_now();
                    let acts = s.pages.get_mut(&owner).filter(|_| key == "enter").map(|p| p.typed(&t, now)).unwrap_or_default();
                    s.page_acts(&owner, acts);
                    return;
                }
                let pick = if key == "enter" { s.nui_menus.get_mut(&owner).and_then(|m| crate::nui_menu::typed(m, &t)) } else { None };
                if let Some(p) = pick { s.nui_q.push((owner, p)); }
                return;
            }
        }
        if let Some(k) = crate::keymap::canon(key) { self.shared.borrow_mut().pressed.insert(k); }
    }
    /// Whether a resource holds the keys / wants typing (the PS5 then keeps its
    /// controller out of the game while a box is open).
    pub fn capturing(&self) -> bool {
        let s = self.shared.borrow();
        !s.capture.is_empty() || !s.nui_focus.is_empty() || s.osk.is_some() || s.osk_tail
    }
    /// `--ps5-keyboard`: the PS5's keyboard, which stops the game, instead of ours.
    pub fn ps5_keyboard(&mut self) { self.shared.borrow_mut().osk_off = true; }
    /// Whether the PS5's keyboard has to open.
    pub fn ps5_typing(&self) -> bool { self.shared.borrow().osk_off && self.texting() }
    /// Our keyboard takes the pad while a text box is open; returns what is left of it for the others.
    fn osk_pad(&mut self, pressed: u32, down: u32) -> (u32, u32) {
        if self.shared.borrow().osk_off { return (pressed, down); }
        if !self.texting() {
            let mut s = self.shared.borrow_mut();
            if s.osk.take().is_some() { s.osk_tail = down != 0; }
            s.osk_tail &= down != 0;
            return if s.osk_tail { (0, 0) } else { (pressed, down) };
        }
        if self.take_retype() || self.shared.borrow().osk.is_none() {
            // the press that opened the box isn't typed
            let k = crate::osk::Osk::new(&self.typing_title());
            self.shared.borrow_mut().osk = Some(k);
            return (0, 0);
        }
        let end = self.shared.borrow_mut().osk.as_mut().and_then(|k| k.press(pressed, down, Instant::now()));
        if let Some(e) = end {
            { let mut s = self.shared.borrow_mut(); s.osk = None; s.osk_tail = true; }
            match e {
                crate::osk::End::Done(t) => { log!("typed {} characters", t.chars().count()); self.type_text(&t); self.press_key("enter"); }
                crate::osk::End::Gone => self.press_key("escape"),
            }
        }
        (0, 0)
    }
    /// What the open keyboard is for: the chosen row's words ("First name"); empty for the chat.
    pub fn typing_title(&self) -> String {
        let s = self.shared.borrow();
        let Some((o, _)) = &s.nui_typing else { return String::new() };
        s.panels[0].get(o).and_then(|(_, p)| p.rows.iter().find(|r| r.band == 2)).and_then(|r| r.spans.first()).map_or(String::new(), |x| x.1.trim().to_owned())
    }
    /// Whether a new text began since this was last asked.
    pub fn take_retype(&mut self) -> bool { std::mem::take(&mut self.shared.borrow_mut().retype) }
    pub fn texting(&self) -> bool {
        let s = self.shared.borrow();
        s.nui_typing.is_some() || s.text.iter().any(|o| s.pages.get(o).is_none_or(|p| p.script_types()))
    }

    /// Once a tick: the scripts run with this tick's pad and view, then what
    /// they asked goes to the server; returns what goes to the PS5.
    pub fn tick(&mut self, client: &Client, view: &View, name: &str, pad_pressed: u32, pad_down: u32) -> Vec<ToPs5> {
        let (pad_pressed, pad_down) = self.osk_pad(pad_pressed, pad_down);
        {
            let mut s = self.shared.borrow_mut();
            s.me = view.id.map(|id| (id, name.to_owned()));
            s.view = Some(view.clone());
            // L1 / R1 taps (M15c): let go with nothing else pressed while held; a press and release
            // between two ticks counts too
            let was = s.pad_down;
            let mut taps = 0;
            for m in [pad::L1, pad::R1] {
                let others = pad_pressed & !m != 0;
                if pad_pressed & m != 0 { s.clean |= m; }
                if others && (was | pad_down) & m != 0 { s.clean &= !m; }
                if pad_down & m == 0 && (was & m != 0 || pad_pressed & m != 0) {
                    if s.clean & m != 0 && !others { taps |= m; }
                    s.clean &= !m;
                }
            }
            s.taps = taps;
            // a page's own close key (the player list: its action again), as its HTML page does on PC
            let roster_key = action("roster").map_or(0, |a| a.1);
            let close_roster = s.nui_focus.contains("roster") && pad_action(pad_pressed, pad_down, 0, roster_key);
            if close_roster { s.nui_focus.remove("roster"); s.capture.remove("roster"); }
            // M15b50m: the fallback menu shown on the left panel takes the pad (its O goes to it, not the close-all below)
            let mut pad_pressed = pad_pressed;
            let shown = s.surfaces[0].clone().filter(|o| s.nui_menus.contains_key(o) && s.nui_focus.contains(o));
            // a keyboard that never came up or was lost: O gives the menu back
            let typing = s.nui_typing.is_some();
            if typing && pad_pressed & pad::CIRCLE != 0 { s.nui_typing = None; pad_pressed &= !pad::CIRCLE; }
            s.page_pad(pad_pressed, pad_down, typing);
            if let Some(o) = shown.filter(|_| !typing) {
                if let Some(m) = s.nui_menus.get_mut(&o) {
                    let pick = crate::nui_menu::press(m, pad_pressed);
                    let p = crate::nui_menu::draw(m);
                    s.put(0, &o, Some(p));
                    if pick == Some(crate::nui_menu::Pick::Type) { s.nui_typing = Some((o.clone(), String::new())); }
                    else if let Some(k) = pick { s.nui_q.push((o.clone(), k)); }
                }
                pad_pressed &= !pad::CIRCLE;
            }
            if pad_pressed & pad::CIRCLE != 0 && !s.nui_focus.is_empty() {
                // a built-in page has had it already, and says itself when it closes
                let gone: Vec<String> = s.nui_focus.iter().filter(|o| !s.pages.contains_key(*o)).cloned().collect();
                for g in gone { s.nui_focus.remove(&g); s.capture.remove(&g); }
            }
            s.pad_pressed = pad_pressed;
            s.pad_down = pad_down;
            let s = &mut *s;
            s.keys.tick(&s.keymap, pad_pressed, pad_down); // M15b60
            if s.skin_later.is_some() && s.cap_last[CAP_SKIN].is_none_or(|t| t.elapsed() >= Duration::from_millis(CAPS[CAP_SKIN].1)) {
                s.cap_last[CAP_SKIN] = Some(Instant::now());
                if let Some(w) = s.skin_later.take() { s.to_ps5.push(w); }
            }
            let any = !s.overlay && s.nui_focus.is_empty(); // else the pad is kept from the game anyway
            let chords = ACTIONS.iter().map(|a| a.2).chain(s.keymap.iter().filter(|(k, _)| s.polled.contains(k)).map(|k| k.1)).filter(|_| any);
            s.chords = crate::keymap::chord_words(chords, s.in_car);
        }
        self.run_scripts();
        self.flush(client);
        let mut s = self.shared.borrow_mut();
        s.arbitrate();
        s.pressed.clear();
        // Text no resource took this tick is dropped, as in FasterMP.
        s.typed.clear();
        std::mem::take(&mut s.to_ps5)
    }

    /// M15b65: the answer of `commands()`.
    fn list_commands(&mut self) {
        if self.shared.borrow().commands_at.is_some_and(|t| t.elapsed().as_millis() < 1000) { return; }
        let list: Vec<Json> = self.running.iter().flat_map(|(resource, r)| r.vm.commands().into_iter().filter(|c| !c.restricted).take(200)
            .map(move |c| serde_json::json!({"name": c.name, "help": c.help, "usage": c.usage, "details": c.details, "complete": c.complete, "resource": resource}))).collect();
        let mut s = self.shared.borrow_mut();
        s.commands = list;
        s.commands_at = Some(std::time::Instant::now());
    }

    /// One tick of every resource's scripts; their errors are reported per resource.
    fn run_scripts(&mut self) {
        self.list_commands();
        let mut errs = Vec::new();
        for (rname, r) in &self.running {
            let mut e = r.vm.fire("tick", &[]);
            e.extend(r.vm.tick());
            errs.extend(e.into_iter().map(|e| (rname.clone(), e)));
        }
        // M15b50m: fallback menu picks, to the resource's page callback or adapter (no borrow held: they call back in)
        let picks = std::mem::take(&mut self.shared.borrow_mut().nui_q);
        for (owner, pick) in picks {
            let Some(r) = self.running.get(&owner) else { continue };
            use crate::nui_menu::Pick;
            let res = match pick {
                Pick::Callback(cb, data) => {
                    let sh = self.shared.clone();
                    r.vm.dispatch_nui(&cb, &data, move |reply| {
                        // the page shows a refusal as a note; here it goes to the ticker
                        if let Ok(j) = reply { if j["ok"] == Json::Bool(false) {
                            let e = j["error"].as_str().unwrap_or("refused").chars().take(160).collect::<String>();
                            sh.borrow_mut().to_ps5.push(ToPs5::Notify(ps5_words(&e), 3000));
                        } }
                    })
                }
                Pick::Type => Ok(()),
                Pick::Adapter(id, value) => r.vm.guarded(|| {
                    let f: mlua::Function = r.vm.lua().named_registry_value("ps5menu:pick")?;
                    f.call::<()>((to_lua(r.vm.lua(), &id)?, to_lua(r.vm.lua(), &value)?))
                }),
                Pick::Emit(event, args, off) => {
                    let mut s = self.shared.borrow_mut();
                    s.out.push(Out::Emit(event, args));
                    if off { menu_off(&mut s, &owner); }
                    Ok(())
                }
                Pick::Close(close) => {
                    let res = match close { Some((c, d)) => r.vm.dispatch_nui(&c, &d, |_| {}), None => Ok(()) };
                    menu_off(&mut self.shared.borrow_mut(), &owner);
                    res
                }
            };
            if let Err(e) = res { errs.push((owner.clone(), format!("menu pick: {e}"))); }
        }
        self.run_pages();
        // a row picked in the F3 menu goes to the resource whose page it is (FasterMP: `menu_select`)
        let picked = self.shared.borrow_mut().menu.take();
        if let Some((owner, id)) = picked {
            if let Some(r) = self.running.get(&owner) {
                errs.extend(r.vm.fire("menu_select", &[Json::from(id)]).into_iter().map(|e| (owner.clone(), e)));
            }
        }
        self.report(errs);
    }

    fn flush(&mut self, client: &Client) {
        for _ in 0..4 {
            let out = std::mem::take(&mut self.shared.borrow_mut().out);
            if out.is_empty() {
                break;
            }
            for o in out {
                match o {
                    Out::Emit(name, args) => client.emit(&name, args),
                    Out::Command(line) => client.command(&line),
                    Out::Execute(line) => self.execute(&line),
                    Out::Others(from, except, event, args) => {
                        let errs: Vec<_> = self.running.iter().filter(|(n, _)| **n != from && Some(n.as_str()) != except.as_deref())
                            .flat_map(|(n, r)| r.vm.fire(&event, &args).into_iter().map(|e| (n.clone(), e))).collect();
                        self.report(errs);
                    }
                }
            }
        }
    }

    /// A command line: a client resource's command, else the server's.
    pub fn execute(&mut self, line: &str) {
        let line = line.trim().trim_start_matches('/');
        let mut words = line.split_whitespace();
        let Some(cmd) = words.next() else { return };
        let args: Vec<String> = words.map(str::to_owned).collect();
        let me = self.shared.borrow().me.as_ref().map_or(0, |(id, _)| *id);
        let mut err = None;
        for (rname, r) in &self.running {
            match r.vm.command(cmd, me, &args, line) {
                None => continue,
                Some(Err(e)) => err = Some((rname.clone(), format!("/{cmd}: {e}"))),
                Some(Ok(())) => {}
            }
            if let Some(e) = err {
                self.report(vec![e]);
            }
            return;
        }
        self.shared.borrow_mut().out.push(Out::Command(line.to_owned()));
    }
}

/// Tests only (feature sim-ps5-unwind): the PS5 payload's unwinder finds no frames (its `dl_iterate_phdr` stub
/// reports no loaded objects), so a C++ throw has no handler and the process aborts ("phase 1 unwinding").
/// This makes the same true on Linux: a Luau build that reports errors by C++ throw dies in the tests below;
/// one built with `-DLUA_USE_LONGJMP=1` (what `ps5/build-bridge-ps5.sh` does) does not.
#[cfg(all(test, feature = "sim-ps5-unwind"))]
#[unsafe(no_mangle)]
pub extern "C" fn _Unwind_Find_FDE(_pc: *const std::ffi::c_void, _bases: *mut std::ffi::c_void) -> *const std::ffi::c_void {
    std::ptr::null()
}

#[cfg(test)]
mod robust_tests {
    use super::*;

    fn bundle(name: &str, script: &str) -> Bundle {
        let mut files = BTreeMap::new();
        files.insert("client.luau".to_string(), script.to_string());
        Bundle::new(name, vec!["client.luau".to_string()], files)
    }

    fn lines(h: &Host) -> String {
        h.lines.iter().cloned().collect::<Vec<_>>().join("\n")
    }

    /// XEL's own client scripts (XEL_RESOURCES: its resources folder), unchanged, with the pages built in.
    fn xel(name: &str) -> Option<Bundle> {
        let dir = PathBuf::from(std::env::var_os("XEL_RESOURCES")?).join(name);
        let toml = std::fs::read_to_string(dir.join("resource.toml")).unwrap();
        let part = toml.split("client_scripts = [").nth(1).unwrap().split(']').next().unwrap();
        let scripts: Vec<String> = part.split('"').skip(1).step_by(2).map(str::to_owned).collect();
        let files = scripts.iter().map(|f| (f.clone(), std::fs::read_to_string(dir.join(f)).unwrap())).collect();
        Some(Bundle::new(name, scripts, files))
    }
    fn net(h: &mut Host, name: &str, args: Json) {
        let mut errs = vec![];
        let a = args.as_array().unwrap();
        for (n, r) in &h.running { if r.vm.listens(name) { errs.extend(r.vm.fire_net(name, None, a).into_iter().map(|e| (n.clone(), e))); } }
        h.report(errs);
    }
    /// One whole tick without a server: the pad, the scripts, what shows.
    fn whole(h: &mut Host, pressed: u32) {
        { let mut s = h.shared.borrow_mut(); s.me = Some((1, "Me".into())); s.pad_pressed = pressed; s.pad_down = pressed; s.taps = 0; let t = s.nui_typing.is_some(); s.page_pad(pressed, pressed, t); let s = &mut *s; s.keys.tick(&s.keymap, pressed, pressed); }
        h.run_scripts();
        let mut s = h.shared.borrow_mut(); s.arbitrate(); s.pressed.clear(); s.typed.clear();
    }
    fn sent(h: &Host) -> Vec<(String, Json)> { h.shared.borrow_mut().out.drain(..).filter_map(|o| match o { Out::Emit(n, a) => Some((n, Json::Array(a))), _ => None }).collect() }
    fn left(h: &Host) -> String { h.shared.borrow().sent[0].as_ref().map(|p| p.rows.iter().map(|r| r.spans.iter().map(|s| s.1.as_str()).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("\n")).unwrap_or_default() }
    fn sleep(h: &mut Host, ms: u64) { for _ in 0..ms / 20 { std::thread::sleep(Duration::from_millis(20)); whole(h, 0); } }

    /// ps5port's check: the resource folders in PS5PORT_DIRS (`:` between them) start and run for a second.
    #[test]
    fn ported_folders_run() {
        let Some(dirs) = std::env::var_os("PS5PORT_DIRS") else { eprintln!("PS5PORT_DIRS isn't set: skipped"); return };
        let mut bad = 0;
        for dir in std::env::split_paths(&dirs) {
            let name = dir.file_name().unwrap().to_string_lossy().into_owned();
            let toml = std::fs::read_to_string(dir.join("resource.toml")).unwrap();
            let list = |k: &str| -> Vec<String> {
                let Some(part) = toml.lines().position(|l| l.split('=').next().unwrap().trim() == k) else { return vec![] };
                let rest = toml.lines().skip(part).collect::<Vec<_>>().join("\n");
                rest.split('[').nth(1).unwrap().split(']').next().unwrap().split('"').skip(1).step_by(2).map(str::to_owned).collect()
            };
            let scripts = list("client_scripts");
            let files = scripts.iter().chain(&list("files")).filter_map(|f| Some((f.clone(), std::fs::read_to_string(dir.join(f)).ok()?))).collect();
            let mut h = Host::new(std::env::temp_dir().join("sixm-ps5port-cache"));
            h.start(Bundle::new(&name, scripts, files));
            sleep(&mut h, 1000);
            let errors = h.running.get(&name).map(|r| r.errors.1);
            if errors != Some(0) { bad += 1; }
            eprintln!("{name}: {}\n{}", match errors { Some(0) => "runs".to_string(), Some(n) => format!("{n} script errors"), None => "DID NOT START".into() }, lines(&h));
        }
        assert_eq!(bad, 0);
    }

    #[test]
    fn xels_own_scripts_with_the_built_in_pages() {
        let Some(core) = xel("xel_core") else { eprintln!("XEL_RESOURCES isn't set: skipped"); return };
        use serde_json::json;
        let mut h = Host::new(std::env::temp_dir().join("sixm-xel-cache"));
        h.xel_server(true, None, false);
        for b in [Some(core), xel("xel_id"), xel("xel_school"), xel("xel_chat")] { h.start(b.unwrap()); }
        assert_eq!(h.running().len(), 4, "{}", lines(&h));
        whole(&mut h, 0);
        assert_eq!(h.shared.borrow().pages.len(), 4, "{}", lines(&h));
        let out: Vec<String> = sent(&h).into_iter().map(|e| e.0).collect();
        for n in ["xel_id:hello", "xel_school:page", "xel_chat:hello"] { assert!(out.contains(&n.to_string()), "{n}: {out:?}"); }
        net(&mut h, "xel:client:init", json!([{"currency": "$", "locale": {"menu_select": "Choose"}, "keys": {"inventory": "i", "interact": "e", "hud": "u", "cancel": "x"}, "pad": {"inventory": "rb+down", "interact": "right"}, "theme": {}, "hudMode": "always", "hudShift": 0, "drive": {"enabled": true}}]));
        // a menu the player walks about with: no focus, the game keeps its controls; X picks
        net(&mut h, "xel:ui:menu", json!(["m1", {"title": "Garage", "items": [{"label": "Car A"}, {"label": "Car B"}]}]));
        whole(&mut h, 0);
        assert!(left(&h).contains("Garage") && left(&h).contains("X Choose") && !h.capturing() && !h.texting(), "{} {}", left(&h), lines(&h));
        whole(&mut h, pad::DOWN);
        whole(&mut h, 0);
        whole(&mut h, pad::CROSS);
        whole(&mut h, 0);
        assert!(sent(&h).contains(&("xel:ui:result".into(), json!(["m1", 2]))), "{}", left(&h));
        sleep(&mut h, 400);
        assert_eq!(left(&h), "", "the script closed it");
        // a form holds the controller; its field opens the keyboard, not before
        net(&mut h, "xel:ui:dialog", json!(["d1", {"title": "Transfer", "fields": [{"name": "n", "label": "Amount", "type": "number", "required": true, "min": 1}]}]));
        whole(&mut h, 0);
        assert!(left(&h).contains("Transfer") && h.capturing() && !h.texting(), "{}", left(&h));
        whole(&mut h, pad::CROSS);
        assert!(h.texting() && !h.typing_title().is_empty() && left(&h).contains(&h.typing_title()), "{:?}", h.typing_title());
        h.type_text("250");
        h.press_key("enter");
        whole(&mut h, pad::DOWN);
        assert!(!h.texting() && left(&h).contains("[250]"), "{}", left(&h));
        whole(&mut h, pad::CROSS);
        assert!(sent(&h).contains(&("xel:ui:result".into(), json!(["d1", {"n": 250}]))));
        sleep(&mut h, 400);
        assert!(!h.capturing() && left(&h).is_empty(), "{}", left(&h));
        // the inventory
        net(&mut h, "xel:client:inventory", json!([{"open": true, "nearby": [], "player": {"id": "p", "label": "Pockets", "slots": 5, "weight": 1, "maxWeight": 10, "items": [{"slot": 1, "name": "water", "label": "Water", "count": 2, "usable": true}]}}]));
        whole(&mut h, 0);
        assert!(left(&h).contains("Pockets") && h.capturing() && !h.texting(), "{}", left(&h));
        whole(&mut h, pad::TRIANGLE);
        whole(&mut h, pad::CIRCLE);
        let out = sent(&h);
        assert!(out.contains(&("xel:inv:use".into(), json!([1]))) && out.iter().any(|e| e.0 == "xel:inv:close"), "{out:?}");
        assert!(!h.capturing() && left(&h).is_empty());
        // choosing a character: no outfits, no scene on the PS5 yet, so the list and Play
        net(&mut h, "xel:client:characters", json!([{"open": true, "max": 3, "canDelete": true, "models": {"m": [{"id": "casual", "label": "Casual", "model": "aa"}], "f": []}, "list": [{"citizenid": "C1", "fullname": "Ann Lee", "sex": "f", "dob": "1990-05-17", "model": "aa"}]}]));
        for _ in 0..600 { whole(&mut h, 0); if left(&h).contains("Ann Lee") && !left(&h).contains("Getting") { break; } std::thread::sleep(Duration::from_millis(20)); }
        assert!(left(&h).contains("Choose a character") && left(&h).contains("Ann Lee"), "{} {}", left(&h), lines(&h));
        whole(&mut h, pad::CROSS);
        whole(&mut h, 0);
        assert!(sent(&h).contains(&("xel:char:select".into(), json!(["C1"]))), "{}", left(&h));
        assert!(left(&h).contains("Entering the city"), "{}", left(&h));
        net(&mut h, "xel:client:charactersError", json!(["Not now."]));
        whole(&mut h, 0);
        assert!(left(&h).contains("Not now."), "{}", left(&h));
        net(&mut h, "xel:client:characters", json!([{"open": false}]));
        // the theory test, someone's papers, a line of chat
        net(&mut h, "xel_school:tablet", json!([{"question": {"id": "q", "n": 1, "count": 1, "seconds": 30, "text": "Yellow?", "answers": ["Stop", "Go"], "words": {"title": "Theory", "leave": "Leave"}}}]));
        whole(&mut h, 0);
        assert!(left(&h).contains("Yellow?"), "{}", left(&h));
        whole(&mut h, pad::CROSS);
        assert!(sent(&h).contains(&("xel_school:answer".into(), json!(["q", 1]))));
        net(&mut h, "xel_school:tablet", json!([false]));
        net(&mut h, "xel_id:card", json!([{"papers": [{"title": "Identity card", "fields": [["Name", "Ann"]]}]}, true]));
        whole(&mut h, 0);
        assert!(left(&h).contains("Identity card"), "{}", left(&h));
        whole(&mut h, pad::CIRCLE);
        whole(&mut h, 0);
        assert!(!h.capturing() && !left(&h).contains("Identity card"));
        net(&mut h, "chat:add", json!([{"kind": "say", "author": "Ann", "text": "hello"}]));
        whole(&mut h, 0);
        assert!(left(&h).contains("Ann  hello"), "{} {}", left(&h), lines(&h));
        // a menu goes before lines that are only to read
        net(&mut h, "xel:ui:menu", json!(["m2", {"title": "Shop", "items": [{"label": "Water"}]}]));
        net(&mut h, "chat:add", json!([{"kind": "say", "author": "Ann", "text": "again"}]));
        whole(&mut h, 0);
        assert!(left(&h).contains("Shop"), "{}", left(&h));
        // the speedometer, from the place and the model the PS5 sends
        net(&mut h, "xel:ui:close", json!(["m2"]));
        net(&mut h, "xel:client:load", json!([{"citizenid": "C1", "source": 1, "fullname": "Ann Lee", "charinfo": {"firstname": "Ann", "lastname": "Lee"}, "money": {"cash": 5, "bank": 10}, "metadata": {"hunger": 50, "thirst": 50}, "job": {"name": "unemployed", "label": "None", "onduty": true, "grade": {"name": "x", "level": 0}}, "gang": {"name": "none", "label": "None", "grade": {"name": "x", "level": 0}}, "items": []}, {"items": {}, "jobs": {}, "gangs": {}}]));
        h.set_car_model(0x6fb8715d528cae);
        for i in 0..40 { h.set_own([i as f32 * 0.5, 0.0, 10.0], 0.0); whole(&mut h, 0); std::thread::sleep(Duration::from_millis(20)); }
        let hud = h.shared.borrow().sent[1].as_ref().map(|p| format!("{:?}", p.rows)).unwrap_or_default();
        assert!(hud.contains("km/h") && !hud.contains("\"0 km/h"), "{hud} {}", lines(&h));
        let l = lines(&h);
        assert!(!l.contains("error") && !l.contains("luau:"), "{l}");
        h.stop_all();
        assert!(h.shared.borrow().pages.is_empty() && !h.capturing() && h.shared.borrow().panels.iter().all(|p| p.is_empty()));
    }
    #[test]
    fn a_move_is_busy_until_we_are_there() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-xel-cache"));
        h.xel_server(true, None, false);
        h.start(bundle("t", "function go() teleport.to(100, 0, 10) end\nfunction busy() return teleport.busy() end"));
        let busy = |h: &Host| eval(h, "t", "busy()") == Json::Bool(true);
        h.set_own([0.0; 3], 0.0);
        assert!(!busy(&h) && eval(&h, "t", "car.model()").is_null());
        eval(&h, "t", "go()");
        assert!(busy(&h));
        h.set_own([98.0, 1.0, -8.0], 0.0);
        assert!(busy(&h), "still in the water under the dock");
        h.set_own([98.0, 1.0, 12.0], 0.0);
        assert!(!busy(&h));
        h.shared.borrow_mut().cap_last[CAP_TELEPORT] = None;
        eval(&h, "t", "teleport.to(5, 6, 0, true, {direct = true})");
        assert_eq!(h.shared.borrow().to_ps5.iter().filter_map(|o| match o { ToPs5::Teleport(_, g) => Some(*g), _ => None }).collect::<Vec<_>>(), [false, true]);
        h.set_own([5.0, 6.0, 88.0], 0.0);
        assert!(!busy(&h), "the ground, wherever it is");
        let b = |g| crate::wire::to_ps5(&mut [0; 2], &ToPs5::Teleport([1.0, 2.0, 3.0], g)).remove(0);
        assert!(b(false).len() == 18 && b(true).len() == 19 && b(true)[18] == 1);
        h.set_own([0.0; 3], 0.0);
        assert!(!busy(&h), "over is over");
        h.shared.borrow_mut().moving = Some(([100.0, 0.0, 10.0], Instant::now().checked_sub(Duration::from_secs(21)).unwrap(), false));
        assert!(!busy(&h), "refused by the game: not for ever");
    }
    /// Some other resource of the same name, and `ui.menu` off: no page, and the script is told so.
    #[test]
    fn a_built_in_page_only_for_its_own_script() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-xel-cache"));
        h.xel_server(true, None, false);
        h.start(bundle("xel_id", "RegisterNUICallback('other', function() end)\nfunction there() return IsNuiReady() end"));
        assert!(h.shared.borrow().pages.is_empty() && eval(&h, "xel_id", "there()") == Json::Bool(false));
        const ID: &str = "got = 0\nRegisterNUICallback('ready', function(_, cb) got += 1 cb({ok = true}) end)\nRegisterNUICallback('close', function(_, cb) cb({ok = false, error = 'no'}) end)";
        h.start(bundle("xel_id", ID));
        h.run_scripts();
        h.run_scripts();
        assert_eq!(eval(&h, "xel_id", "got"), Json::from(1), "{}", lines(&h));
        h.shared.borrow_mut().caps.all &= !(1 << CAP_MENU);
        h.start(bundle("xel_id", ID));
        assert!(h.shared.borrow().pages.is_empty());
    }

    /// KiwiRP's kiwi_rideau/client.luau:109: RegisterNUICallback at load, in a resource with no page.
    #[test]
    fn no_page_nui_calls_are_noted_once_and_ignored() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-robust-cache"));
        h.shared.borrow_mut().caps.all &= !(1 << CAP_MENU); // M15b50m: as before the fallback menus (ui.menu off)
        h.start(bundle("kiwi_rideau", "RegisterNUICallback('a', function() end)\nRegisterNUICallback('b', function() end)\nSetNuiFocus(true, true)\nSendNUIMessage({type='x'})\non('tick', function() SetNuiFocus(false, false) end)"));
        assert_eq!(h.running(), vec!["kiwi_rideau".to_string()], "{}", lines(&h));
        h.run_scripts();
        h.run_scripts();
        let l = lines(&h);
        assert_eq!(l.matches("RegisterNUICallback: no page").count(), 1, "{l}");
        assert_eq!(l.matches("SetNuiFocus: no page").count(), 1, "{l}");
    }

    /// The same calls, but the function is one nobody defined: the load fails, the resource is off, the rest run.
    #[test]
    fn a_script_that_fails_at_load_is_not_run_and_the_others_are() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-robust-cache"));
        h.start(bundle("good", "n = 0\non('tick', function() n = n + 1; if n == 2 then execute('') end end)"));
        h.start(bundle("nil_call", "NoSuchFunction('x')"));
        h.start(bundle("syntax", "local = = ("));
        h.start(bundle("thrower", "error('boom at load')"));
        h.start(bundle("table_error", "error({code = 7})"));
        assert_eq!(h.running(), vec!["good".to_string()], "{}", lines(&h));
        h.run_scripts();
        let l = lines(&h);
        for n in ["nil_call", "syntax", "thrower", "table_error"] {
            assert!(l.contains(&format!("resource {n} not run")), "{n}: {l}");
        }
        // a failed one is not tried again at the same version
        let b = bundle("nil_call", "NoSuchFunction('x')");
        h.start(b.clone());
        assert!(!h.running().contains(&"nil_call".to_string()));
    }

    /// An error in every tick: reported, counted, and the resource switched off after MAX_ERRORS; the good one keeps going.
    #[test]
    fn a_resource_that_keeps_throwing_is_switched_off() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-robust-cache"));
        h.start(bundle("good", "ticks = 0\non('tick', function() ticks = ticks + 1 end)"));
        h.start(bundle("bad", "RegisterNUICallback('x', function() end)\non('tick', function() error('tick failed') end)"));
        assert_eq!(h.running().len(), 2, "{}", lines(&h));
        for _ in 0..(MAX_ERRORS + 5) {
            h.run_scripts();
        }
        assert_eq!(h.running(), vec!["good".to_string()], "{}", lines(&h));
        let l = lines(&h);
        assert!(l.contains("resource bad switched off"), "{l}");
        assert_eq!(l.matches("tick failed").count() as u32, MAX_ERRORS, "{l}");
        // and the good one's scripts still run
        let good = h.running.get("good").unwrap();
        assert_eq!(good.vm.eval("ticks").unwrap(), serde_json::json!(MAX_ERRORS + 5));
    }

    /// An error inside a network event handler, and inside a stopping handler.
    #[test]
    fn event_and_stop_handler_errors_are_contained() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-robust-cache"));
        h.start(bundle("evil", "on('player_joined', function() error('joined') end)\non('resource_stopping', function() error('stopping') end)"));
        for _ in 0..3 { h.fire_all("player_joined", &[serde_json::json!({"id": 1, "name": "x"})]); }
        h.stop_all();
        let l = lines(&h);
        assert_eq!(l.matches("client.luau:1: joined").count(), 3, "{l}");
        assert!(l.contains("stopping"), "{l}");
        assert!(h.running().is_empty());
    }

    /// A script that never ends is stopped by the VM's time limit and the resource switched off.
    #[test]
    fn a_script_stuck_in_a_loop_is_switched_off() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-robust-cache"));
        h.start(bundle("good", "on('tick', function() end)"));
        h.start(bundle("loop", "on('tick', function() while true do end end)"));
        assert_eq!(h.running().len(), 2, "{}", lines(&h));
        h.run_scripts();
        assert_eq!(h.running(), vec!["good".to_string()], "{}", lines(&h));
    }

    /// M15b60: a pad step as `tick` does it (without a server), then the scripts.
    fn pad_step(h: &mut Host, pressed: u32, held: u32) {
        { let mut s = h.shared.borrow_mut(); let s = &mut *s; s.keys.tick(&s.keymap, pressed, held); }
        h.run_scripts();
    }

    #[test]
    fn scripts_see_keys_from_chords() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-keymap-cache"));
        h.start(bundle("k", "p, d, r = 0, 0, 0\non('tick', function() if input.pressed('E') then p += 1 end if input.down('e') then d += 1 end if input.released('e') then r += 1 end end)\nassert(input.has_key('f7') and not input.has_key('nope') and not pcall(input.pressed, 'nope') and not pcall(input.down, 'nope'))"));
        assert_eq!(h.running().len(), 1, "{}", lines(&h));
        let see = |h: &Host| { let vm = &h.running["k"].vm; ["p", "d", "r"].map(|v| vm.eval(v).unwrap().as_f64().unwrap() as i32) };
        let go = |h: &mut Host| { pad_step(h, pad::L1, pad::L1); pad_step(h, pad::CROSS, pad::L1 | pad::CROSS); pad_step(h, 0, pad::L1 | pad::CROSS); pad_step(h, 0, 0); pad_step(h, 0, 0); };
        go(&mut h);
        assert_eq!(see(&h), [1, 2, 1]);
        // the browser, a page, and another resource's typing each hide them
        h.set_overlay(true); go(&mut h); h.set_overlay(false);
        h.shared.borrow_mut().nui_focus.insert("page".into()); go(&mut h); h.shared.borrow_mut().nui_focus.clear();
        h.shared.borrow_mut().text.push("chat".into()); go(&mut h); h.shared.borrow_mut().text.clear();
        assert_eq!(see(&h), [1, 2, 1]);
        go(&mut h);
        assert_eq!(see(&h), [2, 4, 2]);
    }

    #[test]
    fn keys_txt_is_read_beside_caps_txt() {
        let d = std::env::temp_dir().join(format!("sixm-keys-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("keys.txt"), "* e=R1+Circle\n* f=bad\nb:2 g=none\n").unwrap();
        let mut h = Host::new(d.join("cache"));
        h.set_server(&d.join("caps.txt"), "a:1");
        let m = h.shared.borrow().keymap.clone();
        std::fs::remove_dir_all(&d).unwrap();
        assert!(m.contains(&("e".into(), pad::R1 | pad::CIRCLE)) && m.contains(&("f".into(), pad::L1 | pad::TRIANGLE)) && m.contains(&("g".into(), pad::L1 | pad::SQUARE)));
    }

    #[test]
    fn blocked_and_hidden_buttons_last_as_long_as_their_resource() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-keymap-cache"));
        h.start(bundle("a", "input.block('attack', true); input.block('jump', true); input.block('INPUT_MOVE_UD', true); input.hide_pad('UP', true)\nassert(not pcall(input.block, 'menu', true) and not pcall(input.hide_pad, 'menu', true) and not pcall(input.hide_pad, 'options', true))"));
        h.start(bundle("b", "input.block('jump', true); input.hide_pad('ls', true); input.hide_pad('ls', false)"));
        assert_eq!(h.running().len(), 2, "{}", lines(&h));
        assert_eq!(h.input_mask(), (pad::R2 | pad::CROSS, pad::UP));
        h.set_in_car(true);
        assert_eq!(h.input_mask(), (0, pad::UP));
        h.set_in_car(false);
        h.stop("a");
        assert_eq!(h.input_mask(), (pad::CROSS, 0));
        h.stop_all();
        assert_eq!(h.input_mask(), (0, 0));
        // one that fails to load, and one switched off after its errors, leave nothing
        h.start(bundle("c", "input.hide_pad('a', true); input.block('aim', true); error('no')"));
        assert_eq!(h.input_mask(), (0, 0));
        h.start(bundle("d", "input.hide_pad('a', true)\non('tick', function() error('x') end)"));
        assert_eq!(h.input_mask(), (0, pad::CROSS));
        for _ in 0..(MAX_ERRORS + 1) { h.run_scripts(); }
        assert_eq!(h.input_mask(), (0, 0), "{}", lines(&h));
    }

    #[test]
    fn block_limits_as_on_pc() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-keymap-cache"));
        h.start(bundle("a", "for i = 1, 16 do input.block(i, true) end input.block(1, true) assert(not pcall(input.block, 17, true)) input.block(1, false) input.block('INPUT_DUCK', true)"));
        for i in 1..4 { h.start(bundle(&format!("b{i}"), &format!("for i = 1, 16 do input.block({i}00 + i, true) end"))); }
        h.start(bundle("z", "input.block(2, true) assert(not pcall(input.block, 999, true))"));
        assert_eq!(h.running().len(), 5, "{}", lines(&h));
        assert_eq!(h.input_mask(), (pad::CIRCLE, 0));
    }

    #[test]
    fn fx_input_off_refuses_and_masks_nothing() {
        assert_ne!(CAPS_DEFAULT & (1 << CAP_INPUT), 0, "on by default");
        let mut h = Host::new(std::env::temp_dir().join("sixm-keymap-cache"));
        h.start(bundle("a", "input.hide_pad('a', true)"));
        h.shared.borrow_mut().caps = caps_for("* -fx.input", "x").0;
        assert_eq!(h.input_mask(), (0, 0));
        h.start(bundle("b", "ok, why = pcall(input.block, 'jump', true); assert(not ok and string.find(tostring(why), 'capability off: fx.input', 1, true)); assert(not pcall(input.hide_pad, 'a', true)); input.block('jump', false); input.hide_pad('a', false)"));
        assert_eq!(h.running().len(), 2, "{}", lines(&h));
    }

    #[test]
    fn caps_file() {
        assert_eq!(caps_for("", "a:1").0.all, CAPS_DEFAULT);
        assert_eq!(caps_for("* -fx.skin\nb:2 fx.car", "a:1").0.all, CAPS_DEFAULT & !2);
        assert_eq!(caps_for("* -all  # nothing\na:1 fx.notice fx.car", "a:1").0.all, (1 << CAP_NOTICE) | (1 << 5));
    }

    // ---- M15b64: permissions per resource ----
    /// The parser before M15b64, verbatim: old files must mean the same.
    fn old_caps_for(text: &str, server: &str) -> u16 {
        let mut c = CAPS_DEFAULT;
        for l in text.lines() {
            let l = l.split('#').next().unwrap_or("");
            let mut w = l.split_whitespace();
            match w.next() { Some(k) if k == "*" || k == server => {}, _ => continue }
            for x in w {
                let (off, n) = match x.strip_prefix('-') { Some(n) => (true, n), None => (false, x) };
                let bits = if n == "all" { (1 << CAPS.len()) - 1 } else { match CAPS.iter().position(|(c, _)| *c == n) { Some(i) => 1u16 << i, None => continue } };
                if off { c &= !bits } else { c |= bits }
            }
        }
        c
    }
    fn with_caps(text: &str) -> Host {
        let h = Host::new(std::env::temp_dir().join("sixm-perms-cache"));
        h.shared.borrow_mut().caps = caps_for(text, "a:1").0;
        h
    }
    fn teleports(h: &Host) -> usize { h.shared.borrow().to_ps5.iter().filter(|t| matches!(t, ToPs5::Teleport(..))).count() }
    /// The rate limits are not what these tests are about.
    fn rested(h: &Host) { h.shared.borrow_mut().cap_last = Default::default(); }
    const TP: &str = "function tp() local ok, why = pcall(teleport.to, 1, 2, 3); return ok and 'ok' or tostring(why) end ";

    #[test]
    fn perms_old_files_mean_the_same() {
        // every line of up to 2 words from these, in files of 2 lines
        let first = ["*", "a:1", "b:2", "", "# x"];
        let mut words: Vec<String> = vec!["".into(), "fx.nope".into(), "-".into(), "--fx.car".into(), "FX.CAR".into(), "# -all".into()];
        for n in CAPS.iter().map(|c| c.0).chain(["all"]) { words.push(n.into()); words.push(format!("-{n}")); }
        let lines: Vec<String> = first.iter().flat_map(|f| words.iter().map(move |w| format!("{f} {w} -fx.map"))).collect();
        let mut seen = BTreeSet::new();
        for a in &lines { for b in &lines {
            let text = format!("{a}\r\n{b}\n");
            let (c, _) = caps_for(&text, "a:1");
            assert_eq!((c.all, c.res.len()), (old_caps_for(&text, "a:1"), 0), "{text}");
            assert_eq!(c.bits("any"), c.all);
            seen.insert(c.all);
        } }
        assert!(seen.len() > 20, "{}", seen.len());
        // and an older bridge ignores the new words
        assert_eq!(old_caps_for("* race:fx.car -race:fx.skin -race:all", "a:1"), CAPS_DEFAULT);
    }

    #[test]
    fn perms_file_from_windows() {
        assert!(!caps_for("\u{feff}* -fx.teleport\r\n", "a:1").0.has("race", CAP_TELEPORT), "a byte-order mark doesn't hide line 1");
        let dir = std::env::temp_dir().join(format!("sixm-perms-win-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("caps.txt"), b"* -fx.teleport # caf\xe9\r\n").unwrap(); // not UTF-8
        let mut h = Host::new(dir.join("cache"));
        h.set_server(&dir.join("caps.txt"), "a:1");
        assert!(!h.shared.borrow().caps.has("race", CAP_TELEPORT), "one odd character doesn't drop the rules");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn perms_rules() {
        let has = |t: &str, r: &str, k| caps_for(t, "a:1").0.has(r, k);
        for t in ["* -fx.teleport race:fx.teleport", "* race:fx.teleport -fx.teleport", "* race:fx.teleport\na:1 -fx.teleport"] {
            assert!(has(t, "race", CAP_TELEPORT) && !has(t, "chat", CAP_TELEPORT) && !has(t, "Race", CAP_TELEPORT), "{t}");
        }
        // deny wins for the same resource, in either order, on any line, and over the general words
        for t in ["* race:fx.teleport -race:fx.teleport", "* -race:fx.teleport race:fx.teleport", "* -race:fx.teleport\na:1 race:all fx.teleport", "* -race:all race:fx.teleport"] {
            assert!(!has(t, "race", CAP_TELEPORT) && has(t, "chat", CAP_TELEPORT), "{t}");
        }
        assert!(has("b:2 -race:fx.car", "race", 5), "another server's line");
        assert_eq!(caps_for("* -all race:all -race:fx.car", "a:1").0.bits("race"), (1u16 << CAPS.len()) - 1 & !(1 << 5));
    }

    #[test]
    fn perms_unknown_words_are_reported() {
        let (c, bad) = caps_for("* fx.telport race:fx.nope ra.ce:fx.car :fx.car race: a:b:fx.car fx.car\nrace:fx.teleport\n-fx.skin\nb:2 nonsense\n* 10.9.8.7:30120 10.9.8.7 host.example:30120 # junk", "a:1");
        assert_eq!(c, Caps { all: CAPS_DEFAULT | (1 << 5), deny: 0, res: BTreeMap::new() });
        assert_eq!(bad, ["line 1: unknown word fx.telport", "line 1: unknown word race:fx.nope", "line 1: unknown word ra.ce:fx.car", "line 1: unknown word :fx.car",
            "line 1: unknown word race:", "line 1: unknown word a:b:fx.car", "line 2: starts with a capability, not with * or a server", "line 3: starts with a capability, not with * or a server",
            "line 5: an address after the first word", "line 5: an address after the first word", "line 5: an address after the first word"]);
        assert_eq!(caps_for(&"* zzz\n".repeat(500), "a:1").1.len(), 20);
    }

    /// Every gated function, one resource allowed and another refused; the refusal names it, once per capability.
    #[test]
    fn perms_one_allowed_another_refused() {
        let mut h = with_caps("* -all race:all");
        let script = "function try(f, ...) local ok, why = pcall(f, ...); return ok and 'ok' or tostring(why) end";
        h.start(bundle("race", script));
        h.start(bundle("other", script));
        for (call, name) in [("teleport.to, 1, 2, 3", "fx.teleport"), ("skin.set, '1'", "fx.skin"), ("skin.reset", "fx.skin"), ("ui.game_notice, 'big', 'hi'", "fx.notice"),
            ("input.block, 'jump', true", "fx.input"), ("input.hide_pad, 'up', true", "fx.input")] {
            let e = format!("try({call})");
            for _ in 0..2 {
                let why = eval(&h, "other", &e);
                assert!(why.as_str().unwrap().contains(&format!("capability off: {name} (resource other)")), "{call}: {why}");
            }
            rested(&h);
            assert_eq!(eval(&h, "race", &e), Json::from("ok"), "{call}");
        }
        assert_eq!(h.input_mask(), (pad::CROSS, pad::UP));
        let s = h.shared.borrow();
        let said: Vec<&String> = s.to_ps5.iter().filter_map(|t| match t { ToPs5::Notify(n, _) if n.contains("caps.txt") => Some(n), _ => None }).collect();
        assert_eq!(said, ["fx.teleport", "fx.skin", "fx.notice", "fx.input"].map(|n| format!("Resource other asked for {n} (off in caps.txt)")).iter().collect::<Vec<_>>());
        assert_eq!(s.to_ps5.len(), said.len() + 4, "only race's four effects");
    }

    /// A refused call doesn't use up the allowed resource's turn.
    #[test]
    fn perms_a_refusal_costs_no_turn() {
        let mut h = with_caps("* -fx.teleport race:fx.teleport");
        h.start(bundle("other", TP));
        h.start(bundle("race", TP));
        assert_ne!(eval(&h, "other", "tp()"), Json::from("ok"));
        assert_eq!(eval(&h, "race", "tp()"), Json::from("ok"));
        assert!(eval(&h, "race", "tp()").as_str().unwrap().contains("too fast"));
    }

    /// What a resource's claims do to the pad follows the rules now in force, resource by resource.
    #[test]
    fn perms_input_claims_are_masked_per_resource() {
        let mut h = with_caps("");
        h.start(bundle("a", "input.block('jump', true); input.hide_pad('up', true)"));
        h.start(bundle("b", "input.block('attack', true); input.hide_pad('down', true)"));
        assert_eq!(h.input_mask(), (pad::CROSS | pad::R2, pad::UP | pad::DOWN));
        h.shared.borrow_mut().caps = caps_for("* -a:fx.input", "a:1").0;
        assert_eq!(h.input_mask(), (pad::R2, pad::DOWN));
    }

    /// ui.menu is asked when a resource starts: page functions, the ps5menu API and the shipped adapter.
    #[test]
    fn perms_ui_menu_per_resource() {
        let mut h = with_caps("* -ui.menu shop:ui.menu garage:ui.menu");
        let page = "RegisterNUICallback('buy', function() end) ready = IsNuiReady() SetNuiFocus(true, true) SendNUIMessage({items = {{name = 'A'}}}) has = ps5menu ~= nil";
        h.start(bundle("shop", page));
        h.start(bundle("bank", page));
        for (r, on) in [("shop", true), ("bank", false)] {
            assert_eq!((eval(&h, r, "ready"), eval(&h, r, "has"), h.shared.borrow().nui_menus.contains_key(r)), (on.into(), on.into(), on));
        }
        for (r, on) in [("garage", true), ("depot", false)] {
            let mut files = BTreeMap::new();
            files.insert("client.luau".to_string(), "x = 1".to_string());
            files.insert("ps5_menu.luau".to_string(), "adapter = true".to_string());
            h.start(Bundle::new(r, vec!["client.luau".to_string()], files));
            assert_eq!(eval(&h, r, "adapter == true"), Json::Bool(on), "{r}");
        }
        h.start(bundle("plain", "x = 1"));
        h.report(Vec::new());
        let l = lines(&h);
        for (r, n) in [("bank", 1), ("depot", 1), ("shop", 0), ("garage", 0), ("plain", 0)] { assert_eq!(l.matches(&format!("capability off: ui.menu (resource {r})")).count(), n, "{l}"); }
    }

    /// Timers, ticks, net handlers, commands and menu picks run as the resource that made them.
    #[test]
    fn perms_callbacks_and_timers_are_their_own_resource() {
        let mut h = with_caps("* -fx.teleport race:fx.teleport");
        let script = format!("{TP} got = {{}}
            set_timeout(0, function() got.timer = tp() end)
            on('tick', function() got.tick = got.tick or tp() end)
            net.on('go', function() got.net = tp() end)
            register_command('go_' .. who, function() got.command = tp() end)
            ps5menu.show('M', {{{{id = 1, label = 'A'}}}}, function() got.menu = tp() end)");
        for r in ["race", "other"] { h.start(bundle(r, &format!("who = '{r}' {script}"))); }
        assert_eq!(h.running().len(), 2, "{}", lines(&h));
        for r in ["race", "other"] {
            h.execute(&format!("go_{r}"));
            assert!(h.running[r].vm.fire_net("go", None, &[]).is_empty());
            press(&mut h, r, pad::CROSS);
        }
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(30) { h.run_scripts(); std::thread::sleep(Duration::from_millis(2)); }
        for way in ["timer", "tick", "net", "command", "menu"] {
            let of = |r: &str| eval(&h, r, &format!("got.{way}")).as_str().unwrap_or("never ran").to_string();
            assert!(of("other").contains("capability off: fx.teleport (resource other)"), "{way}: {}", of("other"));
            assert!(of("race") == "ok" || of("race").contains("too fast"), "{way}: {}", of("race"));
        }
        assert_eq!(teleports(&h), 1);
    }

    /// No way round through another resource: events emitted here go to the server only, the same event runs each handler
    /// as its own resource, and `call` reaches nobody on the PS5.
    #[test]
    fn perms_are_not_borrowed_through_events_or_exports() {
        let mut h = with_caps("* -fx.teleport race:fx.teleport");
        h.start(bundle("race", &format!("{TP} net.on('race:go', function() mine = tp() end) on('race:go', function() mine = tp() end) provide('tp', tp)")));
        h.start(bundle("thief", &format!("{TP} net.on('race:go', function() mine = tp() end) net.emit('race:go') r, why = call('race', 'tp')
            seen = rawget(_G, 'mine') or (race and 1)")));
        assert_eq!(h.running().len(), 2, "{}", lines(&h));
        h.run_scripts();
        assert_eq!(eval(&h, "race", "mine"), Json::Null, "an emit stays off the other resources");
        assert!(matches!(h.shared.borrow().out.as_slice(), [Out::Emit(n, _)] if n == "race:go"));
        assert_eq!(eval(&h, "thief", "r"), Json::Null);
        assert!(eval(&h, "thief", "why").as_str().unwrap().contains("race is not running"), "{}", eval(&h, "thief", "why"));
        assert_eq!(eval(&h, "thief", "seen"), Json::Null, "separate globals");
        assert_eq!(teleports(&h), 0);
        for r in ["thief", "race"] { assert!(h.running[r].vm.fire_net("race:go", None, &[]).is_empty()); }
        assert!(eval(&h, "thief", "mine").as_str().unwrap().contains("(resource thief)"));
        assert_eq!(eval(&h, "race", "mine"), Json::from("ok"));
        assert_eq!(teleports(&h), 1);
    }

    /// Restarts and new versions keep the rule of their name, and the notice isn't repeated.
    #[test]
    fn perms_survive_a_restart() {
        let mut h = with_caps("* -fx.teleport race:fx.teleport");
        for i in 0..3 {
            for (r, ok) in [("race", true), ("other", false)] {
                h.start(bundle(r, &format!("{TP} version = {i}")));
                rested(&h);
                assert_eq!(eval(&h, r, "tp()") == "ok", ok, "{r} {i}");
            }
            if i == 1 { h.stop("race"); h.stop("other"); }
        }
        assert_eq!(teleports(&h), 3);
        assert_eq!(h.shared.borrow().to_ps5.len(), 4, "three teleports, one notice");
        // another server: the file is read again, and the notice may come again
        let d = std::env::temp_dir().join(format!("sixm-perms-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("caps.txt"), "* -fx.teleport\na:1 race:fx.teleport\nb:2 other:fx.teleport\n").unwrap();
        h.stop_all();
        h.set_server(&d.join("caps.txt"), "b:2");
        std::fs::remove_dir_all(&d).unwrap();
        for (r, ok) in [("race", false), ("other", true)] {
            h.start(bundle(r, TP));
            rested(&h);
            assert_eq!(eval(&h, r, "tp()") == "ok", ok, "{r}");
        }
        assert!(matches!(&h.shared.borrow().to_ps5[4], ToPs5::Notify(n, _) if n.starts_with("Resource race ")));
    }

    // ---- M15b50m: NUI fallback menus ----
    fn eval(h: &Host, name: &str, e: &str) -> Json { h.running.get(name).unwrap().vm.eval(e).unwrap() }
    fn press(h: &mut Host, name: &str, bits: u32) {
        let mut s = h.shared.borrow_mut();
        let pick = crate::nui_menu::press(s.nui_menus.get_mut(name).expect("menu shown"), bits);
        if let Some(p) = pick { s.nui_q.push((name.to_string(), p)); }
        drop(s);
        h.run_scripts();
    }

    /// SixM's own menu library (peds/menu.luau, verbatim) behind its HTML page: drawn and worked with the pad.
    #[test]
    fn sixm_mod_menu_on_the_pad() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-robust-cache"));
        let mut files = BTreeMap::new();
        files.insert("menu.luau".to_string(), include_str!("../tests-data/sixm_mod_menu.luau").to_string());
        files.insert("client.luau".to_string(), r#"
            hits, tog = 0, false
            local m = SixMModMenu.new({ title = "Test", pages = {
                main = { title = "Main", items = {
                    { id = "hi", label = "Say hi", kind = "button", onSelect = function() hits += 1 end },
                    { id = "t", label = "Toggle", kind = "toggle", value = false, onSelect = function(v) tog = v end },
                    { id = "sub", label = "More", kind = "submenu", page = "more" } } },
                more = { title = "More", items = { { id = "no", label = "Nope", kind = "button", onSelect = function() return false, "not today" end } } } } })
            opened = m.open()
        "#.to_string());
        files.insert("ui/index.html".to_string(), "<html></html>".to_string());
        h.start(Bundle::new("zz_menu", vec!["menu.luau".to_string(), "client.luau".to_string()], files));
        assert_eq!(h.running(), vec!["zz_menu".to_string()], "{}", lines(&h));
        assert_eq!(eval(&h, "zz_menu", "opened"), Json::Bool(true));
        assert!(h.shared.borrow().capture.contains("zz_menu"));
        assert_eq!(h.shared.borrow().nui_menus["zz_menu"].items.len(), 3);
        press(&mut h, "zz_menu", pad::CROSS);
        assert_eq!(eval(&h, "zz_menu", "hits"), Json::from(1));
        press(&mut h, "zz_menu", pad::DOWN);
        press(&mut h, "zz_menu", pad::CROSS);
        assert_eq!(eval(&h, "zz_menu", "tog"), Json::Bool(true));
        assert_eq!(h.shared.borrow().nui_menus["zz_menu"].items[1].value, Json::Bool(true), "redrawn from the page's new message");
        press(&mut h, "zz_menu", pad::DOWN);
        press(&mut h, "zz_menu", pad::CROSS); // submenu
        assert_eq!(h.shared.borrow().nui_menus["zz_menu"].page, "More");
        press(&mut h, "zz_menu", pad::CROSS); // declined: a ticker note
        assert!(h.shared.borrow().to_ps5.iter().any(|t| matches!(t, ToPs5::Notify(n, _) if n.contains("not today"))));
        press(&mut h, "zz_menu", pad::CIRCLE); // back to Main
        assert_eq!(h.shared.borrow().nui_menus["zz_menu"].page, "Main");
        press(&mut h, "zz_menu", pad::CIRCLE); // closes
        let s = h.shared.borrow();
        assert!(s.nui_menus.is_empty() && s.nui_focus.is_empty() && !s.capture.contains("zz_menu"), "{}", lines(&h));
    }

    /// A resource with its own panels (ui.show) keeps them; one with a plain page gets a list from its messages.
    #[test]
    fn native_panels_kept_and_generic_pages_listed() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-robust-cache"));
        h.start(bundle("own", "ready = IsNuiReady()\nif not ready then ui.show('left', 20, {}) end"));
        assert_eq!(eval(&h, "own", "ready"), Json::Bool(false));
        h.start(bundle("shop", r#"
            bought = nil
            RegisterNUICallback('buy', function(d, cb) bought = d.name; cb({ok = true}) end)
            RegisterNUICallback('close', function(d, cb) closed = true; cb({}) end)
            ready = IsNuiReady()
            SetNuiFocus(true, true)
            SendNUIMessage({type = 'open', items = {{name = 'Bread'}, {name = 'Milk'}}})
        "#));
        assert_eq!(eval(&h, "shop", "ready"), Json::Bool(true));
        press(&mut h, "shop", pad::DOWN);
        press(&mut h, "shop", pad::CROSS);
        assert_eq!(eval(&h, "shop", "bought"), Json::from("Milk"));
        press(&mut h, "shop", pad::CIRCLE);
        assert_eq!(eval(&h, "shop", "closed"), Json::Bool(true));
        assert!(h.shared.borrow().nui_menus.is_empty());
        // M15b63: several actions, and a page that sends its list again after each
        h.start(bundle("market", r#"
            log = {}
            local function show() SendNUIMessage({type = 'open', items = {{name = 'Bread'}, {name = 'Milk'}}}) end
            for _, n in ipairs({'buy', 'sell'}) do
                RegisterNUICallback(n, function(d, cb) table.insert(log, n .. ' ' .. d.name); show(); cb({ok = true}) end)
            end
            RegisterNUICallback('ready', function(d, cb) table.insert(log, 'ready'); cb({}) end)
            RegisterNUICallback('close', function(d, cb) SetNuiFocus(false, false); cb({}) end)
            SetNuiFocus(true, true)
            show()
        "#));
        // Milk: sell ("are you sure?": yes), then buy
        for b in [pad::DOWN, pad::CROSS, pad::DOWN, pad::CROSS, pad::DOWN, pad::CROSS, pad::CROSS, pad::CROSS] { press(&mut h, "market", b); }
        assert_eq!(eval(&h, "market", "table.concat(log, ',')"), Json::from("sell Milk,buy Milk"));
        press(&mut h, "market", pad::CIRCLE);
        assert!(h.shared.borrow().nui_menus.is_empty());
    }

    /// M15b65: XEL's inventory from its server event (its own handler, which would say no, isn't asked); `commands()`.
    #[test]
    fn xel_inventory_and_commands() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-robust-cache"));
        const C: &str = "refused = 0\nnet.on('xel:client:inventory', function(m) refused += 1 end)\nregister_command('hi', function() end, {help = 'says hi'})\nregister_command('op', function() end, {restricted = true})\nfunction list() local t = {} for _, c in commands() do table.insert(t, c.resource .. ':' .. c.name .. ':' .. c.help) end return table.concat(t, ',') end";
        h.start(bundle("xel_core", C));
        h.start(bundle("fake", C));
        h.run_scripts();
        assert_eq!(eval(&h, "fake", "list()"), Json::from("fake:hi:says hi,xel_core:hi:says hi"));
        let inv = [serde_json::json!({"open": true, "player": {"slots": 4, "items": [{"slot": 2, "label": "Water", "count": 1, "usable": true}]}, "nearby": []})];
        assert!(h.xel_inventory("xel_core", &inv));
        assert!(h.shared.borrow().capture.contains("xel_core"));
        press(&mut h, "xel_core", pad::CROSS);
        press(&mut h, "xel_core", pad::CROSS);
        assert!(matches!(h.shared.borrow().out.as_slice(), [Out::Emit(n, a)] if n == "xel:inv:use" && a == &[Json::from(2)]), "{:?}", h.shared.borrow().nui_menus["xel_core"]);
        press(&mut h, "xel_core", pad::CIRCLE);
        let s = h.shared.borrow();
        assert!(matches!(s.out.last(), Some(Out::Emit(n, _)) if n == "xel:inv:close") && s.nui_menus.is_empty() && !s.capture.contains("xel_core"));
        drop(s);
        h.shared.borrow_mut().caps = caps_for("* -ui.menu", "x").0;
        assert!(!h.xel_inventory("xel_core", &inv), "ui.menu off: the script's own answer");
    }

    /// M15b66: wanted.* for scripts, the server's own, the limits together, and what a stopped resource leaves.
    #[test]
    fn wanted_level() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-robust-cache"));
        h.start(bundle("cops", "seen = {}\non('wanted_changed', function(s) table.insert(seen, s.previous .. '>' .. s.level) end)\nfunction bad(v) return not pcall(wanted.set, v) end"));
        assert_eq!(h.wanted_out(Some(6)), (None, None, 0), "nothing asked: the game's own");
        assert_eq!(eval(&h, "cops", "wanted.set(3)"), Json::Bool(true));
        assert_eq!(h.wanted_out(Some(6)), (None, Some(3), 1));
        assert_eq!(h.wanted_report(3), Some(0));
        assert_eq!(h.wanted_report(3), None);
        assert_eq!(eval(&h, "cops", "wanted.get() .. seen[1] .. #seen"), Json::from("30>31"));
        assert_eq!(eval(&h, "cops", "bad(7) and bad(-1) and bad(1.5) and not pcall(wanted.set_max, 9)"), Json::Bool(true));
        rested(&h);
        eval(&h, "cops", "wanted.set_max(2)");
        assert_eq!(h.wanted_out(Some(4)).0, Some(2));
        assert_eq!(h.wanted_out(Some(0)).0, Some(0), "off on this server");
        h.stop("cops");
        assert_eq!(h.wanted_out(Some(6)).0, None);
        h.wanted_from_server(0);
        assert_eq!(h.wanted_out(None), (None, Some(0), 2));
        // refused
        let mut h = Host::new(std::env::temp_dir().join("sixm-robust-cache"));
        h.shared.borrow_mut().caps = caps_for("* -fx.wanted", "x").0;
        h.start(bundle("cops", "ok, why = pcall(wanted.set, 2)"));
        assert_eq!(eval(&h, "cops", "ok"), Json::Bool(false));
        h.wanted_from_server(5);
        assert_eq!(h.wanted_out(Some(0)), (None, None, 0));
    }

    #[test]
    fn own_clothes() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-robust-cache"));
        h.start(bundle("shop", ""));
        let ask = "select(1, skin.outfit({items = {'36f36229', 0x18451689}, variants = {{0x18451689, '1e2f0834'}}}))";
        assert_eq!(eval(&h, "shop", ask), Json::Bool(false), "the story body is never dressed");
        assert!(h.wear_out().is_none());
        eval(&h, "shop", "skin.set('0123456789abcdef')");
        assert_eq!(eval(&h, "shop", ask), Json::Bool(true));
        let w = h.wear_out().unwrap();
        assert_eq!(w, (1, 0x0123456789abcdef, vec![(0x36f36229, 0), (0x18451689, 0x1e2f0834)]));
        eval(&h, "shop", ask);
        assert_eq!(h.wear_out().unwrap().0, 1, "asked again and again: the same request");
        let done = "select(1, skin.outfit_done()) .. ' of ' .. select(2, skin.outfit_done())";
        assert_eq!(eval(&h, "shop", done), Json::from("0 of 2"));
        h.wear_report(1, 1, 2);
        assert_eq!(eval(&h, "shop", done), Json::from("2 of 2"));
        for bad in ["{items = {}}", "{items = {0}}", "{items = {'zz'}}", "{items = {5}, variants = {{6, 7}}}", "{items = 3}"] {
            assert_eq!(eval(&h, "shop", &format!("select(1, pcall(skin.outfit, {bad}))")), Json::Bool(false), "{bad}");
        }
        let b = crate::wire::wear(w.0, w.1, &w.2);
        assert_eq!((b.len(), b[5], b[6], b[15]), (32, 71, 1, 2));
        assert_eq!(crate::wire::get_wear(&[1, 1, 2]), Some((1, 1, 2)));
        assert!(crate::wire::get_wear(&[1, 4, 2]).is_none() && crate::wire::get_wear(&[1, 1]).is_none());
        // something taken off: the same body made again comes bare, also right after the last change
        eval(&h, "shop", "skin.set('0123456789ABCDEF')");
        assert_eq!(h.wear_out().unwrap(), (2, 0, vec![]), "the old clothes are not put on the new body");
        assert!(matches!(h.shared.borrow().skin_later, Some(ToPs5::SkinAgain(0x0123456789abcdef))), "not refused for coming soon");
        assert_eq!(eval(&h, "shop", ask), Json::Bool(true));
        let w = h.wear_out().unwrap();
        assert_eq!((w.0, w.2.len()), (3, 2));
        let b = crate::wire::to_ps5(&mut [0; 2], &ToPs5::SkinAgain(5)).remove(0);
        assert_eq!((b.len(), b[5], b[6], b[14]), (15, 1, 5, 1));
        h.stop("shop");
        assert_eq!(h.wear_out().unwrap(), (4, 0, vec![]), "nothing more is put on");
        h.shared.borrow_mut().to_ps5.clear();
        h.stop_all();
        let homes = |h: &Host| h.shared.borrow().to_ps5.iter().filter(|o| matches!(o, ToPs5::Skin(None))).count();
        assert_eq!(homes(&h), 1, "the server's body stays at the server");
        assert!(!h.skin_home() && homes(&h) == 1, "said once");
    }

    /// What the main loop does with a Host around a server's resources, without a server.
    fn says(h: &mut Host) -> Vec<u8> { h.xel_step(None); let m = h.features_out(); if let Some(m) = m { h.effects_report(crate::wire::T_FEATURES, &[1, m as u8, 255, 0]); } m.map(|m| m as u8).into_iter().collect() }
    fn tick_kinds(h: &mut Host) -> Vec<u8> { h.effects_out().iter().map(|b| b[5]).collect() }

    #[test]
    fn what_a_plain_servers_scripts_use_goes_on() {
        use crate::wire::feat::*;
        let mut h = Host::new(std::env::temp_dir().join("sixm-uses"));
        h.start(bundle("a", "if marker then marker.clear(1) end if anim then anim.stop() end"));
        h.start(bundle("b", "ok = camera.set ~= nil and health ~= nil"));
        let m = |h: &Host| h.shared.borrow().features();
        assert_eq!(m(&h), FX | ANIM | SCENE);
        assert_eq!(eval(&h, "b", "camera.set ~= nil"), Json::Bool(true));
        h.stop("b");
        assert_eq!(m(&h), FX | ANIM);
        h.use_cars();
        h.stop("a");
        assert_eq!((m(&h), h.shared.borrow().caps.all), (CARS, CAPS_DEFAULT));
        // caps.txt still takes away
        h.shared.borrow_mut().file_caps = caps_for("* -fx.anim", "x").0;
        h.start(bundle("a", "if anim then end local x = 'anim.play marker.set'"));
        assert_eq!(m(&h), FX | CARS);
    }

    #[test]
    fn fivem_scripts_run() {
        use larp_net::proto::{PlayerState, flags};
        use serde_json::json;
        let mut h = Host::new(std::env::temp_dir().join(format!("sixm-five-{}", std::process::id())).join("cache"));
        let five = |name: &str, script: &str| {
            let files = [("client.lua".to_string(), script.to_string()), (sixm_script::fivem::INDEX.to_string(), r#"{"meta":{},"exports":[],"convars":{}}"#.to_string())];
            Bundle::new(name, vec!["client.lua".to_string()], files.into())
        };
        h.start(five("early", "x = 1"));
        assert!(h.running.get("early").is_none(), "no certificate yet: nothing it keeps could be told apart");
        {
            let mut s = h.shared.borrow_mut();
            s.server_fp = Some("ab".repeat(32));
            s.me = Some((7, "Me".into()));
        }
        h.start(bundle("ours", "got = nil on('kiwi:voiture', function(v) got = v end)"));
        h.start(five("theirs", "local last\nCreateThread(function() while true do Wait(0) local v = IsPedInAnyVehicle(PlayerPedId(), false) if v ~= last then last = v TriggerEvent('kiwi:voiture', v) end end end)"));
        assert_eq!(eval(&h, "theirs", "PlayerPedId()"), json!(0), "not heard from the game yet");
        let st = PlayerState { pos: [1.0, 2.0, 3.0], heading: 90.0, velocity: [3.0, 4.0, 0.0], health: 150, ..Default::default() };
        h.set_own_state(st.clone());
        let on_foot = eval(&h, "theirs", "PlayerPedId()");
        for (e, want) in [("GetEntityCoords(PlayerPedId()).y", json!(2)), ("GetEntitySpeed(PlayerPedId())", json!(5)), ("GetEntityHealth(PlayerPedId())", json!(150)), ("GetEntityMaxHealth(PlayerPedId())", json!(0)),
            ("GetVehiclePedIsIn(PlayerPedId(), false)", json!(0)), ("DoesEntityExist(12)", json!(false)), ("GetEntityModel(nil)", json!(0)), ("IsVehicleSeatFree == nil", json!(true)), ("#GetGamePool('CPed')", json!(1)),
            ("GetOffsetFromEntityInWorldCoords(PlayerPedId(), 0.0, 5.0, 0.0).x", json!(-4)), ("GetOffsetFromEntityInWorldCoords(PlayerPedId(), 5.0, 0.0, 0.0).y", json!(7))] {
            let got = eval(&h, "theirs", e);
            assert!(got == want || got.as_f64().zip(want.as_f64()).is_some_and(|(a, b)| (a - b).abs() < 0.001), "{e}: {got}");
        }
        h.set_own_state(PlayerState { flags: flags::IN_VEHICLE, vehicle: 0xabcd, seat: -1, model: 5, ..st });
        assert_ne!(eval(&h, "theirs", "PlayerPedId()"), on_foot, "another body, another number");
        for (e, want) in [("GetEntityModel(GetVehiclePedIsIn(PlayerPedId(), false))", json!(0xabcd)), ("GetPedInVehicleSeat(GetVehiclePedIsIn(PlayerPedId()), -1) == PlayerPedId()", json!(true)), ("GetPedInVehicleSeat(GetVehiclePedIsIn(PlayerPedId()), 0)", json!(0))] {
            assert_eq!(eval(&h, "theirs", e).as_f64().map(|x| x as i64).map(Json::from).unwrap_or_else(|| eval(&h, "theirs", e)), want, "{e}");
        }
        eval(&h, "theirs", "SetResourceKvp('a', 'b')");
        assert_eq!(eval(&h, "theirs", "GetResourceKvpString('a')"), json!("b"));
    }

    /// KiwiRP's own scripts, when they are at hand: its dealer, station and car menu with the pad.
    #[test]
    fn kiwi_cars() {
        let Some(dir) = std::env::var_os("SIXM_BUNDLES") else { return };
        let mut h = Host::new(std::env::temp_dir().join(format!("sixm-kiwi-{}", std::process::id())).join("cache"));
        { let mut s = h.shared.borrow_mut(); s.server_fp = Some("cd".repeat(32)); s.me = Some((7, "[PS5] Me".into())); }
        h.set_own_state(larp_net::proto::PlayerState { pos: [1.0, 2.0, 3.0], health: 150, ..Default::default() });
        for f in std::fs::read_dir(dir).unwrap().filter_map(|f| std::fs::read(f.ok()?.path()).ok()) {
            if let Ok(b) = serde_json::from_slice::<Bundle>(&f) && b.name == "kiwi" { h.start(b); }
        }
        let turn = |h: &mut Host, ms: u64, pad: u32| { h.shared.borrow_mut().pad_pressed = pad; h.run_scripts(); h.shared.borrow_mut().pad_pressed = 0; for _ in 0..ms / 20 { std::thread::sleep(Duration::from_millis(20)); h.run_scripts(); } };
        turn(&mut h, 700, 0);
        let show = |h: &Host| { let s = h.shared.borrow(); s.panels.iter().flat_map(|p| p.values()).map(|p| format!("{p:?}")).collect::<Vec<_>>().join("\n") };
        let open = |h: &mut Host, e: &str| { eval(h, "kiwi", &format!("SendNUIMessage({{t='ouvrir', v={{ecran='{e}', ouverture={}}}}}) == SetNuiFocus(true)", e.len())); turn(h, 60, 0); };
        let speed = "(function() local v = GetVehiclePedIsIn(PlayerPedId(), false) return if v ~= 0 then GetEntitySpeed(v) else -1 end)()";
        assert_eq!(eval(&h, "kiwi", speed).as_f64(), Some(-1.0), "on foot");
        h.car_report(crate::wire::CarReport { in_car: true, driving: true, still: false, on_side: false, parts: 0, body: 1.0, waypoint: None });
        for i in 0..10 { h.set_own([1.0 + i as f32, 2.0, 3.0], 0.0); h.set_own_state(larp_net::proto::PlayerState { pos: [1.0 + i as f32, 2.0, 3.0], health: 150, flags: larp_net::flags::IN_VEHICLE | larp_net::flags::DRIVER, vehicle: 0xabcd, seat: -1, seat_parent: 7163, ..Default::default() }); turn(&mut h, 100, 0); }
        assert!(eval(&h, "kiwi", speed).as_f64().is_some_and(|v| (4.0..14.0).contains(&v)), "rolling: {}", eval(&h, "kiwi", speed));
        eval(&h, "kiwi", "SendNUIMessage({t='etat', v={banque=90000, cash=5, metier='chomeur', vehicule={obj=4, plaque='AB', modele='m', nom='Zed'}, essence=50}})");
        open(&mut h, "concession"); println!("{}\n", show(&h));
        let a = pad_bits("a").unwrap().0;
        turn(&mut h, 60, a); println!("{}\n", show(&h));
        turn(&mut h, 60, a); turn(&mut h, 60, a);
        for e in ["station", "vehicule", "garage"] { open(&mut h, e); println!("{}\n", show(&h)); if e == "station" { turn(&mut h, 60, a); } }
        println!("{}", lines(&h));
        println!("{}", h.shared.borrow().out.iter().filter_map(|o| if let Out::Emit(n, a) = o { Some(format!("{n} {a:?}")) } else { None }).collect::<Vec<_>>().join("\n"));
    }

    /// A server's own bundles (SIXM_BUNDLES: a folder of resources-cache files), started and run for a moment.
    #[test]
    fn real_bundles_run() {
        use larp_net::proto::PlayerState;
        let Some(dir) = std::env::var_os("SIXM_BUNDLES") else { return };
        let mut h = Host::new(std::env::temp_dir().join(format!("sixm-real-{}", std::process::id())).join("cache"));
        { let mut s = h.shared.borrow_mut(); s.server_fp = Some("cd".repeat(32)); s.me = Some((7, "[PS5] Me".into())); }
        h.set_own_state(PlayerState { pos: [1.0, 2.0, 3.0], health: 150, ..Default::default() });
        let mut all: Vec<Bundle> = std::fs::read_dir(dir).unwrap().filter_map(|f| serde_json::from_slice(&std::fs::read(f.ok()?.path()).ok()?).ok()).collect();
        all.sort_by(|a, b| a.name.cmp(&b.name));
        let names: Vec<String> = all.iter().map(|b| b.name.clone()).collect();
        for b in all { h.start(b); }
        for _ in 0..40 { std::thread::sleep(Duration::from_millis(30)); h.run_scripts(); }
        println!("{}", lines(&h));
        for n in names { assert!(h.running.contains_key(&n), "{n}"); }
    }

    #[test]
    fn labels_near_us_are_told() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-labels"));
        h.start(bundle("lab_test", "label.set('far', {x = 90, y = 0, z = 0, text = 'Far'}) label.set(2, {x = 1, y = 0, z = 5, text = 'Épicerie du coin de la rue', range = 25, colour = {200, 245, 96}, size = 0.9, height = 1.5})"));
        h.set_own([0.0; 3], 0.0);
        let told = |h: &mut Host| { h.shared.borrow_mut().labels.1 = None; h.natives_out().into_iter().filter(|b| b[5] == 74).collect::<Vec<_>>() };
        let b = told(&mut h).remove(0);
        assert_eq!((b[6], f32::from_le_bytes(b[15..19].try_into().unwrap()), &b[23..28], &b[28..]), (1, 6.5, &[200u8, 245, 96, 90, 24][..], &b"Epicerie du coin de la.."[..]));
        assert!(h.natives_out().is_empty(), "not each time");
        assert_eq!(eval(&h, "lab_test", "pcall(label.set, 1, {x = 0, y = 0, z = 0, text = 'a', size = 9})"), Json::Bool(false));
        h.stop("lab_test");
        assert_eq!((0..5).map(|_| told(&mut h).iter().map(|b| b[6]).collect::<Vec<_>>()).collect::<Vec<_>>(), [vec![0u8], vec![0], vec![0], vec![], vec![]], "gone, said a few times");
    }

    #[test]
    fn our_keyboard_answers_a_script() {
        use pad::*;
        let mut h = Host::new(std::env::temp_dir().join("sixm-osk"));
        h.start(bundle("kiwi", "got = '' on('tick', function() got ..= input.typed() if input.pressed('enter') then got ..= '|' input.text(false) if #got < 4 then input.text(true) else input.capture(false) end end if input.pressed('escape') then got ..= '!' input.text(false) end end) input.text(true)"));
        let step = |h: &mut Host, p: u32, d: u32| { h.osk_pad(p, d); h.run_scripts(); h.shared.borrow_mut().pressed.clear(); };
        step(&mut h, CROSS, CROSS);
        assert!(h.texting() && !h.ps5_typing() && h.capturing(), "the press that opened it isn't typed");
        step(&mut h, CROSS, CROSS); step(&mut h, R2, R2);
        assert_eq!(eval(&h, "kiwi", "got").as_str().unwrap(), "q|");
        step(&mut h, 0, 0); // the second question: a new, empty one
        assert!(h.shared.borrow().osk.is_some());
        step(&mut h, RIGHT, RIGHT); step(&mut h, CROSS, CROSS); step(&mut h, R2, R2);
        assert_eq!(eval(&h, "kiwi", "got").as_str().unwrap(), "q|w|");
        assert!(!h.texting() && h.capturing(), "R2 is still down: not yet the game's");
        assert_eq!(h.osk_pad(0, R2), (0, 0));
        assert_eq!((h.osk_pad(0, 0), h.capturing()), ((0, 0), false));
        assert_eq!(h.osk_pad(CROSS, CROSS), (CROSS, CROSS));
        eval(&h, "kiwi", "input.text(true)"); step(&mut h, 0, 0); step(&mut h, CIRCLE, CIRCLE);
        assert_eq!(eval(&h, "kiwi", "got").as_str().unwrap(), "q|w|!");
        h.ps5_keyboard(); eval(&h, "kiwi", "input.text(true)");
        assert!(h.ps5_typing() && h.osk_pad(CROSS, 0) == (CROSS, 0));
    }

    #[test]
    fn a_second_question_opens_the_keyboard_again() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-retype"));
        h.start(bundle("kiwi", "input.text(true)"));
        assert!(h.texting() && h.take_retype() && !h.take_retype());
        eval(&h, "kiwi", "input.text(true)");
        assert!(!h.take_retype(), "the same text goes on");
        eval(&h, "kiwi", "input.text(false)"); eval(&h, "kiwi", "input.text(true)");
        assert!(h.texting() && h.take_retype(), "the first name, then the last name, in one tick");
    }

    #[test]
    fn small_game_functions_for_scripts() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-natives"));
        h.start(bundle("menu", "weapon.current() car.doors() car.horn()"));
        h.start(bundle("plain", ""));
        let turn = |h: &mut Host| for _ in 0..4 { let o = h.natives_out(); let mut log = vec![]; crate::natives::tests::play(&mut h.shared.borrow_mut().natives, o, &mut log, &crate::natives::tests::game); };
        turn(&mut h);
        h.car_report(crate::wire::CarReport { in_car: true, driving: true, still: true, on_side: false, parts: 0, body: 1.0, waypoint: None });
        for (e, want) in [("weapon.current()", "\"29e48687\""), ("ammo.count()", "80"), ("select(2, ammo.count())", "250"), ("car.doors()[1]", "\"hood\""), ("car.horn()", "true"),
            ("car.door('boot', true)", "true"), ("car.door(5, 0, true)", "false"), ("select(2, car.door(5, 0, true))", "\"no car\""), ("pcall(car.door, 'roof', true)", "false"),
            ("ped.set({frozen = true})", "true"), ("pcall(ped.set, {frozen = 1})", "false"), ("select(2, ped.set({move = 0.8})) ~= nil", "true"), ("ped.set(nil)", "true"),
            ("screen.effect(0x9FCA3277)", "true"), ("select(2, screen.effect('nope'))", "\"unknown\""), ("pcall(screen.effect, true)", "false"), ("ammo.fill(-1 + 2)", "false"), ("noclip.on()", "false"), ("select(2, ped.ragdoll(500, {push = {x = 1, y = 2, z = 3}}))", "\"no player\""), ("pcall(ped.ragdoll, 5)", "false"), ("screen.filter('timelapse_sleep', {ms = 5})", "true"), ("pcall(screen.filter, 'x', {strength = 2})", "false"), ("select(2, screen.filter('x'))", "\"unknown\""), ("pcall(ammo.fill, -1)", "false")] {
            assert_eq!(eval(&h, "menu", e).to_string(), want, "{e}");
        }
        let fall = |h: &Host| eval(h, "menu", "select(2, ped.ragdoll(500)) or 'fell'").as_str().unwrap().to_owned();
        h.set_own([0.0; 3], 0.0);
        h.set_own_moves([0.0; 3], true);
        assert_eq!(fall(&h), "down");
        h.set_own_moves([0.0; 3], false);
        assert_eq!([fall(&h), fall(&h)], ["fell", "busy"]);
        h.stop("menu");
        assert_eq!(eval(&h, "plain", "screen.effect_stop()"), Json::Null);
    }

    #[test]
    fn xel_only_where_the_server_runs_it() {
        let cache = std::env::temp_dir().join(format!("sixm-xel-on-{}", std::process::id()));
        std::fs::create_dir_all(&cache).unwrap();
        let yes = Json::Bool(true);
        let all = "anim.play ~= nil and camera.set ~= nil and health.set ~= nil and peds.place ~= nil";
        let none = "(anim == nil or anim.play == nil) and (camera == nil or camera.set == nil) and (health == nil or health.set == nil) and (peds == nil or peds.place == nil)";
        let page = "if RegisterNUICallback then for _, n in {'ready', 'close'} do RegisterNUICallback(n, function(_, cb) cb({ok = true}) end) end end";
        // a plain server: a 0 until it is heard, then not a word, no page, nothing of XEL's
        let mut h = Host::new(cache.clone());
        h.set_server(&cache.join("no-caps.txt"), "a:1");
        h.start(bundle("car", "")); h.start(bundle("xel_id", page));
        h.set_own([1.0, 2.0, 3.0], 0.0);
        assert_eq!(says(&mut h), [0]);
        for _ in 0..50 { whole(&mut h, 0); assert!(says(&mut h).is_empty() && tick_kinds(&mut h).is_empty()); }
        assert_eq!((eval(&h, "car", none), eval(&h, "xel_id", none)), (yes.clone(), yes.clone()));
        assert!(h.shared.borrow().pages.is_empty() && !h.xel_on() && h.shared.borrow().caps.all == CAPS_DEFAULT);
        // XEL starts there: its other resources begin again and find everything
        let id = bundle("xel_id", page); h.keep(&id, false);
        h.xel_server(true, None, true);
        h.start(bundle("xel_core", "local VERSION = \"9.8.7\""));
        assert_eq!((says(&mut h), h.shared.borrow().xel_said.as_deref()), (vec![255], Some("9.8.7")));
        assert_eq!((eval(&h, "xel_core", all), eval(&h, "xel_id", all)), (yes.clone(), yes.clone()));
        assert_eq!(h.shared.borrow().pages.len(), 1);
        assert!(says(&mut h).is_empty(), "again only after a second");
        h.shared.borrow_mut().feat.1 = Some(Instant::now() - Duration::from_secs(2));
        assert_eq!(says(&mut h), [255]);
        h.effects_again();
        assert_eq!(says(&mut h), [255], "a new PS5 session is told at once");
        // it stops while we are there
        let core = bundle("xel_core", ""); h.keep(&core, false);
        h.stop("xel_core"); h.xel_server(false, None, true);
        assert_eq!((says(&mut h), eval(&h, "xel_id", none)), (vec![0], yes.clone()));
        assert!(h.shared.borrow().pages.is_empty() && h.shared.borrow().caps.all == CAPS_DEFAULT && says(&mut h).is_empty());
        for _ in 0..5 { whole(&mut h, 0); let _ = tick_kinds(&mut h); }
        assert!(tick_kinds(&mut h).is_empty(), "nothing more goes out");
        // on again, then another server
        h.xel_server(true, None, true); h.start(core);
        assert_eq!(says(&mut h), [255]);
        h.stop_all();
        assert_eq!((says(&mut h), h.xel_on()), (vec![0], false));
        h.start(bundle("car", ""));
        assert_eq!(eval(&h, "car", none), yes);
        // no_xel on the PS5: heard late, or before
        h.stop_all(); h.xel_server(true, None, true); h.start(bundle("xel_core", "")); h.start(id.clone());
        for b in [bundle("xel_core", ""), id] { h.keep(&b, false); }
        assert_eq!(says(&mut h), [255]);
        assert_eq!(h.shared.borrow().pages.len(), 1);
        h.effects_report(crate::wire::T_FEATURES, &[0, 0, 0, 0]);
        h.xel_step(None);
        assert_eq!((eval(&h, "xel_core", none), eval(&h, "xel_id", none), h.xel_on()), (yes.clone(), yes.clone(), false));
        assert!(h.shared.borrow().pages.is_empty());
        assert_eq!(h.features_out(), Some(0));
        h.stop_all(); h.xel_server(true, None, true); h.start(bundle("xel_core", ""));
        assert_eq!(eval(&h, "xel_core", none), yes);
        // caps.txt takes away, for all or for one
        let file = cache.join("caps.txt");
        std::fs::write(&file, "* -fx.scene -fx.health xel_id:fx.health -xel_id:fx.anim\n").unwrap();
        let mut h = Host::new(cache.clone());
        h.set_server(&file, "a:1");
        h.xel_server(true, None, true); h.start(bundle("xel_core", "")); h.start(bundle("xel_id", ""));
        assert_eq!(eval(&h, "xel_core", "anim.play ~= nil and (camera == nil or camera.set == nil) and (health == nil or health.set == nil)"), yes);
        assert_eq!(eval(&h, "xel_id", "(anim == nil or anim.play == nil) and health.set ~= nil"), yes);
        use crate::wire::feat::*;
        assert_eq!(says(&mut h), [(FX | ANIM | HEALTH | TEXT | CARS | LOOKS | WEAPON) as u8]);
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn weapon_step_as_on_pc() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-robust-cache"));
        h.start(bundle("weapons", "")); h.start(bundle("a", ""));
        assert_eq!(eval(&h, "a", "weapon_step == nil"), Json::Bool(true));
        let step = |h: &Host, k: &str| eval(h, "weapons", &format!("weapon_step({k})"));
        assert_eq!(step(&h, "'362c337e'"), "Not in the world yet.");
        h.set_own([1.0, 2.0, 3.0], 0.0);
        assert_eq!((step(&h, "nil"), step(&h, "'deadbeef'")), ("Equipment change not confirmed.".into(), "Equipment change not confirmed.".into()));
        assert!(h.effects_out().is_empty() && says(&mut h) == [0], "nobody used it yet");
        assert_eq!((step(&h, "'362c337e'"), step(&h, "nil")), ("waiting".into(), "waiting".into()));
        assert_eq!(says(&mut h), [128], "on a plain server: the weapons alone");
        let out = h.effects_out();
        assert_eq!(out.iter().find(|b| b[5] == 67).unwrap()[6..], [1, 0x7e, 0x33, 0x2c, 0x36]);
        assert!(out.iter().any(|b| b[5] == 60) && !h.effects_out().iter().any(|b| b[5] == 67), "not every frame");
        h.effects_report(crate::wire::T_EQUIP, &[0, 1, 0]);
        assert_eq!(step(&h, "nil"), "waiting", "an older one's answer");
        h.effects_report(crate::wire::T_EQUIP, &[1, 1, 0]);
        assert_eq!((step(&h, "nil"), step(&h, "nil")), ("Equipment selected.".into(), "Equipment change not confirmed.".into()));
        assert!(!h.effects_out().iter().any(|b| b[5] == 67));
        step(&h, "'362c337e'");
        h.effects_report(crate::wire::T_EQUIP, &[2, 2, 0]);
        assert!(step(&h, "nil").as_str().unwrap().contains("may already"));
        h.set_in_car(true);
        assert!(step(&h, "'362c337e'").as_str().unwrap().contains("on foot"));
        h.stop_all();
        assert_eq!(says(&mut h), [0]);
    }

    #[test]
    fn anim_functions() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-robust-cache"));
        h.shared.borrow_mut().caps = caps_for("* fx.anim -no:fx.anim", "x").0;
        h.start(bundle("a", "")); h.start(bundle("no", ""));
        let yes = Json::Bool(true);
        assert_eq!(eval(&h, "no", "anim == nil or anim.play == nil"), yes);
        for bad in ["{mode = 'x'}", "{duration = 0}", "{duration = 1.5}", "{duration = 700000}", "{cancel_on_move = 1}", "{prop = 3}", "{prop = {model = 'zz', bone = 1}}", "{prop = {model = '1', bone = 4096}}"] {
            assert_eq!(eval(&h, "a", &format!("not pcall(anim.play, 'd', 'c', {bad})")), yes, "{bad}");
        }
        assert_eq!(eval(&h, "a", "not anim.playing() and not anim.stop() and anim.play('d', 'c', {mode = 'once', duration = 900, cancel_on_move = true, prop = {model = '0x12', bone = 5}}) and anim.playing()"), yes);
        let of = |h: &mut Host| h.effects_out().into_iter().find(|b| b[5] == 62);
        assert_eq!(of(&mut h).unwrap()[6..8], [1, 0]);
        h.effects_report(0x65, &[1, 0, 1, 1, 1]);
        assert_eq!(eval(&h, "a", "anim.playing()"), yes);
        h.stop("a");
        assert_eq!(of(&mut h).unwrap()[6..8], [0, 1], "a resource's clip ends with it");
    }

    #[test]
    fn scene_functions() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-robust-cache"));
        h.start(bundle("off", ""));
        h.shared.borrow_mut().caps = caps_for("* fx.scene", "x").0;
        h.start(bundle("a", ""));
        let yes = Json::Bool(true);
        assert_eq!(eval(&h, "off", "(camera == nil or camera.set == nil) and (peds == nil or peds.place == nil)"), yes, "off by default");
        // looks go with fx.skin: saved ones can be put on and read back with the scene off
        assert_eq!(eval(&h, "off", "skin.preset() == nil and (skin.set('abd', '0000C0DE') == nil) and skin.preset() == '0000c0de' and skin.current() == '0000000000000abd'"), yes);
        assert_eq!(h.shared.borrow().to_ps5.last(), Some(&ToPs5::SkinLook(0xabd, 0xc0de)));
        { let mut s = h.shared.borrow_mut(); s.cap_last[CAP_SKIN] = None; s.skin = None; s.skin_look = None; }
        let set = "camera.set({x=0,y=0,z=0}, {x=0,y=5,z=0})";
        assert_eq!(eval(&h, "a", &format!("({set}) == false and peds.place({{}}) == false and camera.get() == nil")), yes, "the PS5 has not said it can");
        let mut r = vec![0u8; 39];
        r[3..7].copy_from_slice(&12.5f32.to_le_bytes()); r[23..27].copy_from_slice(&45f32.to_le_bytes());
        r[27..35].copy_from_slice(&0xabcu64.to_le_bytes()); r[35..39].copy_from_slice(&0x1234u32.to_le_bytes());
        h.effects_report(0x67, &r);
        assert_eq!(eval(&h, "a", "camera.get().x == 12.5 and camera.get().fov == 45 and camera.get().heading == 0"), yes);
        for bad in ["camera.set, {x=1}, {x=0,y=0,z=0}", "camera.set, {x=0,y=0,z=0}, {x=0,y=5,z=0}, 50, 20000", "camera.clear, -1", "ped.face, 0/0", "peds.place, {{x=1,y=2,z=3}}",
            "peds.place, {{x=1,y=2,z=3,model='zz'}}", "peds.place, {{x=1,y=2,z=3,model='1',preset='c3cf458'}}", "peds.place, {{x=1,y=2,z=0/0,model='1'}}", "skin.set, '1', '12345'"] {
            assert_eq!(eval(&h, "a", &format!("not pcall({bad})")), yes, "{bad}");
        }
        assert_eq!(eval(&h, "a", &format!("{set} and camera.held() and select(2, camera.set({{x=0,y=0,z=0}}, {{x=0,y=0,z=0}})) ~= nil")), yes);
        assert_eq!(eval(&h, "a", "peds.place({{x=1,y=2,z=3,heading=-90,model='0c5b4035',preset='C3CF4581'}}) and peds.presets()[1] == false and #peds.presets() == 1"), yes);
        assert_eq!(eval(&h, "a", "select(2, peds.place({{x=1,y=2,z=3,model='1',items={5}}}))"), Json::from("the PS5 can't dress placed people yet"));
        let out = h.effects_out();
        let p = out.iter().find(|b| b[5] == 64).unwrap();
        assert_eq!((p.len(), p[32], p[33]), (36, 0x81, 0x45));
        h.effects_report(0x68, &[1, 1, 0, 2, 0x81, 0x45, 0xcf, 0xc3]);
        assert_eq!(eval(&h, "a", "peds.presets()[1]"), Json::from("c3cf4581"));
        eval(&h, "a", "skin.set('abc', '0000beef')");
        assert_eq!(h.shared.borrow().to_ps5.last(), Some(&ToPs5::SkinLook(0xabc, 0xbeef)));
        assert_eq!(crate::wire::to_ps5(&mut [0; 2], &ToPs5::SkinLook(0xabc, 0xbeef))[0][14..], [1, 0xef, 0xbe, 0, 0]);
        assert_eq!(eval(&h, "a", "skin.preset()"), Json::from("00001234"), "what the PS5 says it wears");
        eval(&h, "a", "ped.hide(true)");
        assert_eq!(h.effects_out().iter().find(|b| b[5] == 63).unwrap()[6], 3);
        h.stop("a");
        let out = h.effects_out();
        assert_eq!((out.iter().find(|b| b[5] == 63).unwrap()[6] & 3, out.iter().find(|b| b[5] == 64).unwrap()[7]), (0, 0), "all of it ends with the resource");
    }

    /// XEL port, step 2: the functions as scripts see them; effects.rs has the rules' own tests.
    #[test]
    fn effects_functions() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-robust-cache"));
        h.shared.borrow_mut().caps = caps_for("* fx.car fx.weapon", "x").0;
        h.shared.borrow_mut().weapon_used = true;
        h.start(bundle("a", "function why(f, ...) local ok, w = f(...) return tostring(ok) .. ':' .. tostring(w) end"));
        let yes = Json::Bool(true);
        assert_eq!(eval(&h, "a", "health == nil or health.revive == nil"), yes, "no health.* without its game side");
        assert_eq!(eval(&h, "a", "map.marks({{x = 1, y = 2, z = 3, kind = 'place', label = 'Bank', icon = 'blip_bank', colour = 'red'}})"), yes);
        assert_eq!(eval(&h, "a", "not pcall(map.marks, {{x = 1, y = 2, z = 3}}) and not pcall(map.marks, {{x = 1, y = 2, z = 3, kind = 'x'}})"), yes);
        assert_eq!(eval(&h, "a", "marker.set('a', {x = 1, y = 2, z = 3, kind = 'chevron', colour = 'blue'}) and marker.set(4, {x = 1, y = 2, z = 3}) and marker.clear(4) and not marker.clear(4)"), yes);
        assert_eq!(eval(&h, "a", "not pcall(marker.set, 1.5, {x = 1, y = 2, z = 3}) and not pcall(marker.set, 'a', {x = 1, y = 2}) and not pcall(marker.set, 'a', {x = 1, y = 2, z = 3, kind = 'cube'})"), yes);
        h.set_own([0.0; 3], 0.0);
        let out = h.effects_out();
        assert_eq!(out.iter().map(|b| b[5]).collect::<Vec<_>>(), [57, 58, 60]);
        assert_eq!(eval(&h, "a", "why(seat.leave)"), Json::from("false:not in a vehicle"));
        h.set_in_car(true);
        assert_eq!(eval(&h, "a", "why(seat.leave) .. why(seat.put, 5, -1, 20) .. why(seat.put)"), Json::from("true:niltrue:niltrue:nil"));
        assert_eq!(eval(&h, "a", "not pcall(seat.put, 5, 15) and not pcall(seat.put, 5, 0, 99) and not pcall(weapon.remove, 'xyz')"), yes);
        assert_eq!(eval(&h, "a", "why(weapon.remove, '29e48687')"), Json::from("false:in car"));
        h.set_in_car(false);
        h.effects_report(0x63, &[1, 0, 0, 0, 0x87, 0x86, 0xE4, 0x29]);
        assert_eq!(eval(&h, "a", "why(weapon.remove, '29e48687')"), Json::from("true:nil"));
        h.stop("a");
        let out = h.effects_out();
        assert!(out.iter().any(|b| b[5] == 57 && b[7] == 0) && out.iter().any(|b| b[5] == 58 && b[6] == 0), "a stopped resource takes its own away");
        // off in caps.txt: false, as a PC that can't draw them
        h.shared.borrow_mut().caps = caps_for("* -fx.map -fx.marker -fx.car", "x").0;
        h.start(bundle("b", ""));
        assert_eq!(eval(&h, "b", "map.marks({}) or marker.set(1, {x = 1, y = 2, z = 3}) or seat.put(1) or weapon.remove('1')"), Json::Bool(false));
    }

    /// M15b70: car.* and waypoint(): PC's answers, once per ask, holds that end with the seat, the resource or the permission.
    #[test]
    fn screen_fade() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-robust-cache"));
        h.start(bundle("intro", "")); h.start(bundle("other", ""));
        assert_eq!(h.fade_out(), 0);
        assert_eq!(eval(&h, "intro", "screen.fade(1, 0)"), Json::Bool(true));
        assert_eq!(h.fade_out(), 255);
        eval(&h, "other", "screen.fade(0.5, 0)");
        assert_eq!(h.fade_out(), 255, "the darkest counts");
        h.stop("intro");
        assert_eq!(h.fade_out(), 128, "a stopped resource takes its cover along");
        eval(&h, "other", "screen.fade(0, 0)");
        assert_eq!(h.fade_out(), 0);
        assert_eq!(eval(&h, "other", "pcall(screen.fade, 2, 0) or pcall(screen.fade, 1, 20000)"), Json::Bool(false));
        assert_eq!(h.fade_out(), 0);
        assert_eq!(crate::wire::fade(9), b"SXB1\x09\x46\x09");
    }

    #[test]
    fn car_functions() {
        use crate::wire::CarReport;
        let mut h = Host::new(std::env::temp_dir().join("sixm-robust-cache"));
        h.shared.borrow_mut().caps = caps_for("* fx.car", "x").0;
        h.start(bundle("garage", "function why(f) local ok, w = f() return tostring(ok) .. ':' .. tostring(w) end"));
        assert_eq!(eval(&h, "garage", "waypoint() == nil and car.health() == nil and car.lights() == nil and not car.engine(true)"), Json::Bool(true));
        assert_eq!(eval(&h, "garage", "why(car.repair)"), Json::from("false:Stop in the driver's seat of your own car in free roam."));
        let c = CarReport { in_car: true, driving: true, still: true, on_side: false, parts: 0, body: 1.0, waypoint: Some([1.0, 2.0, 3.0]) };
        h.car_report(c);
        assert_eq!(eval(&h, "garage", "select('#', waypoint()) .. ' ' .. select(2, waypoint())"), Json::from("3 2"));
        assert_eq!(eval(&h, "garage", "why(car.repair)"), Json::from("false:The car is not damaged."));
        assert_eq!(h.car_out(), (0, 0, 0, 0));
        h.car_report(CarReport { body: 0.5, parts: 257, still: false, ..c });
        assert_eq!(eval(&h, "garage", "why(car.repair)"), Json::from("false:Stop the car first."));
        h.car_report(CarReport { body: 0.5, parts: 257, ..c });
        assert_eq!(eval(&h, "garage", "car.health().body .. ' ' .. car.health().parts"), Json::from("0.5 257"));
        assert_eq!(eval(&h, "garage", "why(car.repair) .. why(car.repair)"), Json::from("true:niltrue:nil"));
        assert_eq!(h.car_out(), (1, 1, 0, 0), "every frame: asked once");
        assert_eq!(eval(&h, "garage", "why(car.flip)"), Json::from("false:The car needs to be on its side or roof."));
        h.car_report(CarReport { on_side: true, ..c });
        assert_eq!(eval(&h, "garage", "why(car.flip)"), Json::from("true:nil"));
        assert_eq!(h.car_out(), (2, 2, 0, 0));
        // holds
        assert_eq!(eval(&h, "garage", "car.lights({headlights = true}) and car.engine(false)"), Json::Bool(true));
        assert_eq!((h.car_out().2, h.car_out().3), (2, 1));
        assert_eq!(eval(&h, "garage", "car.lights({siren = 2}) == false and not pcall(car.lights, {siren = 9}) and not pcall(car.lights, {horn = true}) and not pcall(car.engine, 1)"), Json::Bool(true));
        assert_eq!(h.car_out().2, 0, "the headlights were left out: the game's again");
        h.car_report(CarReport { driving: false, ..c });
        assert_eq!((h.car_out().2, h.car_out().3), (0, 0), "out of the seat");
        h.car_report(c);
        eval(&h, "garage", "car.engine(false)");
        h.stop("garage");
        assert_eq!(h.car_out().3, 0);
        // switched off in caps.txt
        let mut h = Host::new(std::env::temp_dir().join("sixm-robust-cache"));
        h.shared.borrow_mut().caps = caps_for("* -fx.car", "x").0;
        h.start(bundle("garage", ""));
        h.car_report(CarReport { body: 0.2, ..c });
        assert_eq!(eval(&h, "garage", "car.repair() or car.engine(false) or car.lights({headlights = true})"), Json::Bool(false));
        assert_eq!(h.car_out(), (0, 0, 0, 0));
        // the wire
        let mut b = vec![0b10111u8, 1, 1];
        for v in [0.5f32, 1.0, 2.0, 3.0] { b.extend_from_slice(&v.to_le_bytes()); }
        assert_eq!(crate::wire::get_car(&b), Some(CarReport { body: 0.5, parts: 257, ..c }));
        assert_eq!(crate::wire::get_car(&b[1..]), None);
        assert_eq!(crate::wire::car((1, 2, 0, 1))[4..], [crate::wire::car((0, 0, 0, 0))[4], 56, 1, 2, 0, 1]);
    }

    /// A shipped ps5_menu.luau adapter; and ui.menu off in caps.txt: no fallback at all.
    #[test]
    fn adapter_and_cap_off() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-robust-cache"));
        let mut files = BTreeMap::new();
        files.insert("client.luau".to_string(), "SendNUIMessage({type='x'})".to_string());
        files.insert("ps5_menu.luau".to_string(), "ps5menu.show('Garage', {{id = 1, label = 'Car A'}, {id = 2, label = 'Car B'}, {id = 'plate', label = 'Plate', kind = 'text', maxLength = 8}}, function(id, v) got = id; val = v end)".to_string());
        h.start(Bundle::new("garage", vec!["client.luau".to_string()], files));
        press(&mut h, "garage", pad::DOWN);
        press(&mut h, "garage", pad::CROSS);
        assert_eq!(eval(&h, "garage", "got"), Json::from(2));
        // M15b66: a text row: the PS5's keyboard, then the text; cancelled: nothing
        h.shared.borrow_mut().nui_menus.get_mut("garage").unwrap().at = 2;
        for (end, want) in [("escape", Json::from(2)), ("enter", Json::from("plate"))] {
            h.shared.borrow_mut().nui_typing = Some(("garage".into(), String::new()));
            assert!(h.texting());
            h.type_text("MIAMI 123"); h.press_key(end); h.run_scripts();
            assert_eq!(eval(&h, "garage", "got"), want);
            assert!(!h.texting());
        }
        assert_eq!(eval(&h, "garage", "val"), Json::from("MIAMI 12"));
        let mut h = Host::new(std::env::temp_dir().join("sixm-robust-cache"));
        h.shared.borrow_mut().caps = caps_for("* -ui.menu", "x").0;
        h.start(bundle("shop", "RegisterNUICallback('buy', function() end)\nready = IsNuiReady()\nSetNuiFocus(true, true)\nSendNUIMessage({items = {{name = 'A'}}})\nhas = ps5menu ~= nil"));
        assert_eq!(eval(&h, "shop", "ready"), Json::Bool(false));
        assert_eq!(eval(&h, "shop", "has"), Json::Bool(false));
        assert!(h.shared.borrow().nui_menus.is_empty());
    }

    // ---- M15b59: 195 cleanup and APIs ----
    fn content_bundle(name: &str) -> Bundle {
        let mut files = BTreeMap::new();
        files.insert("client.luau".to_string(), "x = 1".to_string());
        let mut maps = Vec::new();
        for i in 0..3 {
            let p = format!("maps/m{i}.map.json");
            files.insert(p.clone(), format!("[{}]", "0,".repeat(2 * 1024 * 1024) + "0"));
            maps.push(p);
        }
        files.insert("models/a.model.json".to_string(), "{\"x\":\"".to_string() + &"y".repeat(1 << 20) + "\"}");
        files.insert(sixm_script::content::INDEX.to_string(),
            serde_json::json!({"maps": maps, "models": ["models/a.model.json"]}).to_string());
        Bundle::new(name, vec!["client.luau".to_string()], files)
    }

    #[test]
    fn map_bundle_is_cached_small_and_read_back() {
        let dir = std::env::temp_dir().join(format!("sixm-195-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let b = content_bundle("maps_res");
        assert!(b.size() > 12 * 1024 * 1024, "{}", b.size());
        let mut h = Host::new(dir.clone());
        let mut s = b.clone();
        let dropped = strip_content(&mut s);
        assert!(dropped > 12 * 1024 * 1024);
        h.keep(&s, true);
        let len = std::fs::metadata(h.cache_path(&b.hash)).unwrap().len();
        assert!(len < 100 * 1024, "cached {len} bytes");
        let back = h.cached(&b.reference()).expect("stripped bundle read back from the cache");
        assert_eq!(back.files.keys().collect::<Vec<_>>(), vec!["client.luau"]);
        h.start(back);
        assert_eq!(h.running(), vec!["maps_res".to_string()], "{}", lines(&h));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_cap_evicts_oldest() {
        let dir = std::env::temp_dir().join(format!("sixm-195-evict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let t0 = std::time::SystemTime::now() - Duration::from_secs(1000);
        for i in 0..5u64 {
            let p = dir.join(format!("{i}.json"));
            std::fs::write(&p, vec![b'x'; 1000]).unwrap();
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(t0 + Duration::from_secs(i)).unwrap();
        }
        let keep = dir.join("0.json"); // the newest write, even if its time says old
        assert_eq!(evict(&dir, 2500, &keep), 3);
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, vec!["0.json", "4.json"]);
        assert_eq!(CACHE_CAP, 64 * 1024 * 1024);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn offer_has_no_station_audio_or_gestures() {
        use larp_net::world as w;
        let bits = offered_bits();
        assert_eq!(bits & w::STATION_AUDIO, 0);
        assert_eq!(bits & (w::GESTURES | w::GESTURE_READY), 0);
        assert_ne!(bits, 0);
        offer_195();
        assert!(!larp_net::client::OFFER_STATION_AUDIO.load(std::sync::atomic::Ordering::Relaxed));
        assert!(!larp_net::client::OFFER_GESTURES.load(std::sync::atomic::Ordering::Relaxed));
    }

    #[test]
    fn chat_voice_and_noop_apis() {
        let mut h = Host::new(std::env::temp_dir().join("sixm-robust-cache"));
        h.start(bundle("apis", r#"
            m = chat.masked("well fuck that")
            f = chat.filter_swearing()
            ids = chat.show_ids() and chat.set_tags({})
            mutes = #voice.mutes()
            mt = voice.mute(999, true)
            tk = voice.talking()
            ml = map.load("x") or map.loaded("x") or map.unload("x")
            pb = playerblips.enable(true)
            station.tune("w"); station.tune("x"); light.set(1); screen.effect("x"); hud.visible(false); discord.presence("x")
            ok = true
        "#));
        assert_eq!(h.running(), vec!["apis".to_string()], "{}", lines(&h));
        assert_eq!(eval(&h, "apis", "m"), Json::from("well f*** that"));
        for (k, v) in [("f", true), ("ids", true), ("mt", false), ("tk", false), ("ml", false), ("pb", false), ("ok", true)] {
            assert_eq!(eval(&h, "apis", k), Json::Bool(v), "{k}");
        }
        h.run_scripts();
        let l = lines(&h);
        assert_eq!(l.matches("station.tune: not on the PS5").count(), 1, "{l}");
        assert!(l.contains("playerblips.enable: not on the PS5"), "{l}");
    }

    /// Every shipped resource with client scripts, run in the host sim: no nil calls.
    #[test]
    fn shipped_resources_load_without_nil_calls() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut dirs = Vec::new();
        for top in ["apps/sixm-server/resources", "resources", "mods"] {
            let Ok(rd) = std::fs::read_dir(root.join(top)) else { continue };
            dirs.extend(rd.flatten().map(|e| e.path()).filter(|p| p.join("resource.toml").is_file()));
        }
        dirs.sort();
        let mut h = Host::new(std::env::temp_dir().join("sixm-robust-cache"));
        let mut n = 0;
        for d in &dirs {
            let toml = std::fs::read_to_string(d.join("resource.toml")).unwrap();
            let list = |key: &str| -> Vec<String> {
                toml.lines().find(|l| l.trim_start().starts_with(key) && l.contains('=')).map(|l| {
                    l.split('=').nth(1).unwrap().split(',').map(|x| x.trim_matches(|c: char| c == '[' || c == ']' || c == '"' || c.is_whitespace()).to_string()).filter(|x| !x.is_empty()).collect()
                }).unwrap_or_default()
            };
            let scripts = list("client_scripts");
            if scripts.is_empty() { continue; }
            let mut files = BTreeMap::new();
            for p in scripts.iter().chain(list("files").iter()) {
                if let Ok(t) = std::fs::read_to_string(d.join(p)) { files.insert(p.clone(), t); }
            }
            let name = d.file_name().unwrap().to_string_lossy().to_string();
            h.start(Bundle::new(&name, scripts, files));
            n += 1;
        }
        assert!(n >= 15, "{n} resources");
        for _ in 0..5 { h.run_scripts(); }
        h.fire_all("player_joined", &[serde_json::json!({"id": 2, "name": "x"})]);
        let l = lines(&h);
        eprintln!("{n} resources, running {:?}\n{l}", h.running());
        assert!(!l.contains("attempt to call a nil value"), "{l}");
        assert!(!l.contains(" not run:"), "{l}");
    }
}
