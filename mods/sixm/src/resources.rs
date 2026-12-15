//! The server's resources in the game: the client scripts a server sends
//! (its chat box and whatever else it makes), run here in `sixm-script`'s
//! sandbox, one VM each.
//!
//! At the welcome the server names its resources with their hashes; a
//! resource cached here (`resources/<hash>.json` in the mod's data folder,
//! checked against its hash) runs from the cache, else it is fetched. A
//! restart on the server sends new files at once; leaving the server stops
//! them all.
//!
//! Client scripts have the common functions (`sixm_script`) and these
//! (`docs/resources.md` in sixm-server has them all):
//! - `net.emit(name, ...)`: to the server's scripts;
//! - `execute(line)`: a command line: a client command (`register_command`
//!   in a client script) runs here, any other goes to the server;
//! - `ui.show(surface, columns, rows)`, `ui.hide(surface)`,
//!   `ui.notify(text, ms)`: panels on "left" (a fifth of the way down) or
//!   "hud" (top right); a row is `{band = "plain"|"title"|"selected"|
//!   "rule"|"head", spans = {{col, text, color}}}`, a colour `{r, g, b}`
//!   or "text", "heading", "dim", "value", "good", "warn", "accent";
//! - `input.capture(on)` (the game gets no keys), `input.text(on)` (keys
//!   type and request capture), `input.typed()` (what was typed: text, "\r" Enter, "\b"
//!   Backspace, "\27" Escape), `input.pressed(key)`, `input.down(key)`
//!   (keys: a letter or digit, "enter", "escape", "tab", "space",
//!   "backspace", "up", "down", "left", "right", "pageup", "pagedown",
//!   "home", "end", "slash", "f1".."f12");
//! - `me()` (`{id, name}`), `players()`, `player(id)` (`{id, name, pos}`);
//! - `commands()`: the running resources' own commands here (`{name, help,
//!   usage, details, resource}`), for the chat's suggestions and help;
//! - `skin.set(hex)`, `skin.reset()`, `skin.current()`, `teleport.to(x, y, z)`: play as another ped, and be yourself
//!   again; `teleport.player(who)`: go to a player, as `/tp who` does. A
//!   resource that registers `tp` gets every `/tp`, the console's too;
//! - `files.read(path)`: a file the resource sent;
//! - events `tick` (each frame), `player_joined(p)`, `player_left(p)`,
//!   `player_died(p, death)`, `player_respawned(p)` (other players'),
//!   `server_notice(text)`, `resource_started(name)`.
//!
//! What scripts can't do: run sixm's own commands (join, name, spawn...),
//! touch files, the network or the game beyond this. While sixm's console
//! (F9) is open, they get no keys.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use larp_mod_api::{Band, Mod, Panel, Surface, Tone, Vector3, game, vk};
use larp_net::{Bundle, Client, Event, ResourceRef, View};
use mlua::{Lua, Table, Value, Variadic};
use sixm_script::{Json, Limits, Vm, to_json, to_lua};

use crate::console;

/// Whether a box, a menu or a script has the keys or the typing now.
static HOLDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Whether a resource's box (a chat box) takes the typing now.
static TYPING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether a resource's box (a chat box) takes what is typed: sixm's own
/// keys (the browser, the console) do nothing meanwhile.
pub fn resource_typing() -> bool {
    TYPING.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn holding_input() -> bool {
    HOLDING.load(std::sync::atomic::Ordering::Relaxed)
}

#[derive(Default)]
struct Claim {
    /// Native editor (None), or the input generation of the page that asked.
    page: Option<u64>,
    /// Distinguishes a fresh request from a handler repeating an old one.
    epoch: u64,
}

#[derive(Default)]
struct MenuPages {
    // F3 keeps a snapshot until reopened, except for actual withdrawals.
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
                && row.as_object().is_some_and(|m| m.iter().all(|(k,v)| match k.as_str() {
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
        if owner == "peds" || self.pending.as_ref().is_some_and(|p| p.0 == owner) {
            self.pending = None;
        }
    }

    fn publish(&mut self, owner: &str, page: Json) -> bool {
        if !valid_page(&page) { return false; }
        if let Some((_, old)) = self.pages.get_mut(owner) {
            let a = old["rows"].as_array().unwrap();
            let b = page["rows"].as_array().unwrap();
            // Display-only samples do not invalidate stable actions.
            if old["title"] == page["title"] && a.len() == b.len()
                && a.iter().zip(b).all(|(x,y)| ["id","label","admin"].iter().all(|k| x[*k] == y[*k])) {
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
        if self.pending.is_some() || *version != rev
            || !page["rows"].as_array().unwrap().iter().any(|row| row["id"] == id) {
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

#[test]
fn menu_rows_are_scoped_and_expire() {
    use serde_json::json;
    let mut pages = MenuPages::default();
    let row = json!({"id":"ride","label":"Ride","state":false,"number":0});
    assert!(!pages.publish("a", json!({"title":"A","rows":[row,row]})));
    assert!(!pages.publish("a", json!({"title":"A","rows":[{"id":"x","label":"Bad","admin":1}]})));
    let page = json!({"title":"A","rows":[row]});
    assert!(pages.publish("a", page.clone()));
    assert!(!pages.pick("b".into(), 1, "ride".into()));
    assert!(!pages.pick("a".into(), 1, "other".into()));
    assert!(pages.pick("a".into(), 1, "ride".into()));
    pages.withdraw("a");
    assert!(pages.publish("a", page));
    assert!(pages.take().is_none());
    assert!(!pages.pick("a".into(), 1, "ride".into()));
    assert!(pages.pick("a".into(), 2, "ride".into()));
    for n in 1..=120 {
        assert!(pages.publish("a", json!({"title":"A","rows":[{"id":"ride","label":"Ride","number":n}]})));
        assert_eq!(pages.removed, 1);
    }
    assert_eq!(pages.take(), Some(("a".into(), "ride".into())));
    assert!(pages.publish("a", json!({"title":"A","rows":[{"id":"ride","label":"Ride","admin":true}]})));
    assert!(!pages.pick("a".into(), 2, "ride".into()));
}

/// What a resource's functions share with the runtime (not the VMs).
/// A `race.menu` call, applied on the game's thread.
enum MenuAsk {
    Open(Vec<String>, usize),
    Highlight(usize),
    Close,
}

#[derive(Default)]
struct Shared {
    menu: MenuPages,
    /// This tick's typed text, for the resource that wants text.
    typed: String,
    capture: BTreeMap<String, Claim>,
    text: BTreeMap<String, Claim>,
    /// `input.hide_pad`: the gamepad buttons (GameInput's bits) each
    /// resource keeps from the game, until it gives them back or stops.
    pad_hidden: BTreeMap<String, u32>,
    text_order: Vec<String>,
    text_switched: bool,
    start_epoch: u64,
    /// A page may ask for input from a callback without taking NUI focus.
    callback: Option<(String, u64)>,
    /// Resources in the order they took the keys (a menu, a box), the last
    /// on top: one under another that took them since (the chat box under
    /// the spawn menu) gets no keys and no typing meanwhile.
    held: Vec<String>,
    /// Each surface's panels, shown and not hidden since, by resource: the
    /// one shown last at the end.
    panels: BTreeMap<u32, Vec<(String, Panel)>>,
    /// Which resource each surface shows.
    surfaces: BTreeMap<u32, String>,
    /// Surfaces the runner shows as text (egui was not drawing yet).
    native: BTreeSet<u32>,
    /// Wheel notches turned this tick while a resource takes the typing,
    /// up positive: that resource reads them as Page Up and Page Down.
    wheel: i32,
    /// What to send once the calls are done (the network's lock is not to be
    /// taken inside them).
    out: Vec<Out>,
    view: Option<View>,
    me: Option<(u32, String)>,
    player_blips: bool,
    /// What the race resource asked the map to show (`race.marks`).
    race_marks: Vec<crate::race::Mark>,
    /// What each other resource asked the map to show (`map.marks`), by
    /// resource name.
    map_marks: std::collections::BTreeMap<String, Vec<crate::race::Mark>>,
    /// The organizers the race resource asked for (`race.organizers`).
    race_organizers: Vec<crate::race_organizers::Want>,
    /// The words of the game's interaction on each organizer
    /// (`race.organizer_prompt`), and the organizer (from 1) whose
    /// interaction was pressed since the script last looked.
    race_organizer_words: Option<String>,
    race_organizer_pressed: Option<usize>,
    race_organizer_states: Vec<&'static str>,
    /// `race.seat` and `race.ghost` since the last frame.
    race_seat: Option<Option<u32>>,
    race_ghost: Option<bool>,
    /// `race.ghost_only` since the last frame: Some(None) clears it.
    race_ghost_only: Option<Option<Vec<u32>>>,
    race_hold: Option<bool>,
    /// `race.menu` calls since the last frame, and whether the last open failed.
    race_menu: Vec<MenuAsk>,
    race_menu_failed: bool,
    /// The organizer focused on (from 1), the prompt asked for, and the
    /// presses of it and of the menu's buttons since the script last looked.
    race_focus: Option<usize>,
    race_prompt: Option<Option<(String, u32)>>,
    race_prompt_pressed: bool,
    race_menu_pressed: Option<&'static str>,
    /// `race.respawn(point, now)`, to hand the race's car; and its resets so
    /// far (done, wrecked) for `race.resets()`.
    race_respawn: Option<(Option<([f32; 3], f32)>, bool)>,
    race_resets: (u32, u32),
    /// `ui.game_notice` calls, to post on the game's thread: resource, kind,
    /// title, line, seconds.
    game_notices: Vec<(String, &'static crate::game_notice::Kind, String, String, Option<f32>)>,
    car_tool: Option<String>,
    repair: Option<crate::damage::tools::Pending>,
    /// `god(on)` since the last frame.
    god: Option<bool>,
    /// The running resources' own commands, with the resource each is from,
    /// for `commands()`.
    commands: Vec<(sixm_script::CommandInfo, String)>,
}

impl Shared {
    /// Asking the host for characters does not consume the keys that made
    /// them. A text box holds input even without a separate capture request.
    fn holds_input(&self) -> bool {
        !self.capture.is_empty() || !self.text.is_empty()
    }

    fn feed_text(&mut self, enabled: bool, typed: &str, wheel: i32) {
        if enabled && !self.text_switched {
            self.typed.push_str(typed);
            self.wheel = wheel;
        } else {
            self.typed.clear();
            self.wheel = 0;
        }
    }

    fn finish_input(&mut self) { self.text_switched = false; }

    fn typing(&self, owner: &str) -> bool {
        self.typist() == Some(owner)
    }

    /// The box the typing goes to: the one opened last, unless a resource
    /// took the keys over it since (the spawn menu over the chat box).
    fn typist(&self) -> Option<&str> {
        self.text_order
            .last()
            .filter(|n| !self.covered(n))
            .map(String::as_str)
    }

    fn holding(&self, owner: &str) -> bool {
        self.capture.contains_key(owner) || self.text.contains_key(owner)
    }

    /// Whether a resource other than `owner` holds the keys or a text box
    /// (a panel of its own open, say over the game's menu).
    fn others_hold(&self, owner: &str) -> bool {
        self.capture.keys().chain(self.text.keys()).any(|o| o != owner)
    }

    /// Whether `owner` holds the keys under a resource that took them since.
    fn covered(&self, owner: &str) -> bool {
        let live: Vec<&String> = self.held.iter().filter(|o| self.holding(o)).collect();
        live.iter()
            .position(|o| *o == owner)
            .is_some_and(|i| i + 1 < live.len())
    }

    /// The typing changed hands (a menu opened over a box, or closed): what
    /// was typed, and the key that did it, are nobody's.
    fn retyped(&mut self, before: Option<String>) {
        if self.typist() != before.as_deref() {
            self.typed.clear();
            self.wheel = 0;
            self.text_switched = true;
        }
    }

    fn read_text(&mut self, owner: &str) -> String {
        if self.typing(owner) { std::mem::take(&mut self.typed) } else { String::new() }
    }

    // Keys belong to the box active at collection. Discard unread keys
    // when switching, including a page reclaim under the same resource ID.
    fn route_text(&mut self, opened: Option<&str>) {
        if opened.is_some() || self.text_order.last().is_some_and(|n| !self.text.contains_key(n)) {
            self.typed.clear();
            self.wheel = 0;
            self.text_switched = true;
        }
        self.text_order.retain(|n| self.text.contains_key(n) && Some(n.as_str()) != opened);
        if let Some(name) = opened { self.text_order.push(name.to_owned()); }
    }

    fn release_input(&mut self, owner: &str) {
        self.menu.withdraw(owner);
        let before = self.typist().map(str::to_owned);
        self.capture.remove(owner);
        self.text.remove(owner);
        self.pad_hidden.remove(owner);
        self.route_text(None);
        self.retyped(before);
    }

    /// What a resource whose start failed may still hold: a script can ask
    /// for input, map marks or the respawn hold before a later load fails,
    /// and with no running VM stop() never releases them.
    fn release_failed_start(&mut self, owner: &str) {
        self.release_input(owner);
        self.map_marks.remove(owner);
        crate::combat::release_hold(owner);
    }

    fn expire_pages(&mut self, generation: impl Fn(&str) -> Option<u64>) {
        let before = self.typist().map(str::to_owned);
        for claims in [&mut self.capture, &mut self.text] {
            claims.retain(|owner, claim| claim.page.is_none() || generation(owner) == claim.page);
        }
        self.route_text(None);
        self.retyped(before);
    }

    /// The panel surface `k` is to show: of the resources with one there,
    /// the one holding the keys on top, else the one shown last.
    fn top(&self, k: u32) -> Option<&(String, Panel)> {
        let list = self.panels.get(&k)?;
        let rank = |(o, _): &&(String, Panel)| {
            self.holding(o)
                .then(|| self.held.iter().position(|h| h == o))
                .flatten()
        };
        list.iter()
            .filter(|e| rank(e).is_some())
            .max_by_key(rank)
            .or(list.last())
    }

    /// `owner`'s new rows on surface `k`.
    fn put(&mut self, k: u32, owner: &str, p: Panel) {
        let list = self.panels.entry(k).or_default();
        list.retain(|(o, _)| o != owner);
        list.push((owner.to_owned(), p));
    }

    /// `owner`'s panel off surface `k`; whether it had one there.
    fn take(&mut self, k: u32, owner: &str) -> bool {
        let Some(list) = self.panels.get_mut(&k) else {
            return false;
        };
        let had = list.len();
        list.retain(|(o, _)| o != owner);
        let taken = list.len() != had;
        if list.is_empty() {
            self.panels.remove(&k);
        }
        taken
    }

    /// What surface `k` is to do now: show the panel on top when it shows
    /// another resource's (or `again`, that one's new rows), hide when none
    /// is left; nothing when it already shows the right one.
    fn settle(&mut self, k: u32, again: bool) -> Option<Change> {
        match self.top(k).cloned() {
            Some((owner, p)) => {
                if !again && self.surfaces.get(&k) == Some(&owner) {
                    return None;
                }
                self.surfaces.insert(k, owner);
                Some(Change::Show(p))
            }
            None => self.surfaces.remove(&k).map(|_| Change::Hide),
        }
    }

    /// Every surface's [`settle`](Self::settle), once the keys changed hands.
    fn settle_all(&mut self) -> Vec<(u32, Change)> {
        let ks: BTreeSet<u32> = self
            .panels
            .keys()
            .chain(self.surfaces.keys())
            .copied()
            .collect();
        ks.into_iter()
            .filter_map(|k| self.settle(k, false).map(|c| (k, c)))
            .collect()
    }
}

/// What a surface is to do: show a resource's panel, or nothing.
#[derive(Debug, PartialEq)]
enum Change {
    Show(Panel),
    Hide,
}

/// Puts surface `k`'s [`Change`] on screen: drawn with egui where it draws,
/// the runner's text otherwise. Whether a panel shows.
fn apply(m: &Mod, sh: &mut Shared, k: u32, change: Change) -> bool {
    let s = if k == 0 { Surface::Menu } else { Surface::Hud };
    match change {
        Change::Show(p) => {
            // The console has the top right while it is open.
            if s == Surface::Hud && console::is_open() {
                sh.surfaces.remove(&k);
                return false;
            }
            if crate::ui::show_panel(m, s, &p) {
                if sh.native.remove(&k) {
                    m.hide_panel(s);
                }
                return true;
            }
            sh.native.insert(k);
            m.show_panel(s, &p)
        }
        Change::Hide => {
            sh.native.remove(&k);
            crate::ui::hide_panel(s);
            if !(s == Surface::Hud && console::is_open()) {
                m.hide_panel(s);
            }
            false
        }
    }
}

/// Which resource has the left when two want it, as the chat (its lines,
/// or its box) and the spawn menu: the one that took the keys last is on top
/// until it lets go, and lines that hold no keys never cover a menu.
fn apply_all(m: &Mod, sh: &mut Shared) {
    for (k, change) in sh.settle_all() {
        apply(m, sh, k, change);
    }
}

/// No borrow of Shared across a Lua call: its input functions borrow it too.
fn from_page<T>(shared: &RefCell<Shared>, owner: &str, page: Option<u64>, call: impl FnOnce() -> T) -> T {
    let old = std::mem::replace(&mut shared.borrow_mut().callback, page.map(|g| (owner.to_owned(), g)));
    let result = call();
    shared.borrow_mut().callback = old;
    result
}

fn input_claims(vm: &Vm, shared: &Rc<RefCell<Shared>>) -> Result<(), String> {
    for key in ["capture", "text"] {
        let (shared, owner) = (shared.clone(), vm.name().to_owned());
        vm.function("input", key, move |_, on: bool| {
            let mut s = shared.borrow_mut();
            let before = s.typist().map(str::to_owned);
            let callback = s.callback.as_ref().filter(|(name, _)| name == &owner).map(|(_, g)| *g);
            let epoch = s.start_epoch;
            let claims = if key == "text" { &mut s.text } else { &mut s.capture };
            let mut opened = on && !claims.contains_key(&owner);
            if on {
                // Idempotent: a later handler cannot change an existing
                // native claim into a page claim (or vice versa).
                let page = callback.or_else(|| crate::nui::focused_input_generation(&owner));
                let claim = claims.entry(owner.clone()).or_insert(Claim { page, epoch });
                // A callback can reclaim before the next frame sweeps stale claims.
                if page.is_some() && claim.page.is_some() && page != claim.page {
                    opened = true;
                    *claim = Claim { page, epoch };
                }
            } else {
                claims.remove(&owner);
            }
            // Taking the keys anew puts it on top (a menu over the chat box).
            if opened {
                s.held.retain(|o| o != &owner);
                s.held.push(owner.clone());
            }
            if key == "text" { s.route_text(opened.then_some(owner.as_str())); }
            s.retyped(before);
            Ok(())
        })?;
    }
    let (shared, owner) = (shared.clone(), vm.name().to_owned());
    vm.function("input", "hide_pad", move |_, (name, on): (String, bool)| {
        let bit = pad_button(&name).ok_or_else(|| mlua::Error::runtime(format!("no pad button `{name}`")))?;
        let mut s = shared.borrow_mut();
        let hidden = s.pad_hidden.entry(owner.clone()).or_insert(0);
        if on { *hidden |= bit } else { *hidden &= !bit }
        if *hidden == 0 {
            s.pad_hidden.remove(&owner);
        }
        Ok(())
    })?;
    Ok(())
}

/// `map.marks(list)`: this resource's marks on the map, a list of
/// `{x, y, z, kind, label?}` as `race.marks` takes them (`next` and `finish`
/// also stand as the game's checkpoint beam). Nil or an empty list takes them
/// off. All resources share the 20 the game is given. True when this build
/// can draw them; false: show it another way.
fn map_marks(vm: &Vm, shared: &Rc<RefCell<Shared>>, supported: bool) -> Result<(), String> {
    let (shared, owner) = (shared.clone(), vm.name().to_owned());
    vm.function("map", "marks", move |_, list: Option<Table>| {
        let marks = match list {
            Some(l) => crate::race::parse(&l)?,
            None => Vec::new(),
        };
        if !supported {
            return Ok(false);
        }
        let mut sh = shared.borrow_mut();
        if marks.is_empty() {
            sh.map_marks.remove(&owner);
        } else {
            sh.map_marks.insert(owner.clone(), marks);
        }
        Ok(true)
    })
}

/// The most `health.set` takes before the ped's own maximum caps it.
const HEALTH_LIMIT: f64 = 100_000.0;
/// The farthest from the origin on any axis `health.revive` takes a point.
const REVIVE_RANGE: f64 = 100_000.0;

/// `health.set`'s number as a whole health: finite, from 0 to the limit. A
/// number above 0 is at least 1, so only 0 itself kills.
fn health_amount(v: f64) -> Result<i32, String> {
    if !v.is_finite() || !(0.0..=HEALTH_LIMIT).contains(&v) {
        return Err(format!(
            "health.set: health is a number from 0 to {HEALTH_LIMIT}"
        ));
    }
    Ok(if v > 0.0 { (v.round() as i32).max(1) } else { 0 })
}

/// `health.revive`'s point: none, or all of x, y and z, finite and in range.
fn revive_point(x: Option<f64>, y: Option<f64>, z: Option<f64>) -> Result<Option<Vector3>, String> {
    let (Some(x), Some(y), Some(z)) = (x, y, z) else {
        return if x.is_none() && y.is_none() && z.is_none() {
            Ok(None)
        } else {
            Err("health.revive: give x, y and z together, or none".into())
        };
    };
    let in_range = |v: &f64| v.is_finite() && v.abs() <= REVIVE_RANGE;
    if ![x, y, z].iter().all(in_range) {
        return Err(format!(
            "health.revive: x, y and z are numbers within {REVIVE_RANGE} of the origin"
        ));
    }
    Ok(Some(Vector3::new(x as f32, y as f32, z as f32)))
}

/// `health.set(n)`, `health.revive(x?, y?, z?)` and `health.hold(on)`: the
/// player's own health, from a script. `set` caps `n` at the ped's maximum
/// and returns the health it reads back (0 kills); `revive` brings the
/// player back from a death, where they lie or at a point, and returns
/// whether it did; `hold(true)` keeps the player down after a death instead
/// of the automatic respawn, for up to ten minutes. `set` and `revive`
/// return false where the game would fight them (story mode, a race, or
/// `revive` on a player who is alive); `hold` returns false with no player
/// yet. A hold goes when the resource stops.
fn health_calls(vm: &Vm, m: &Mod) -> Result<(), String> {
    let mm = m.clone();
    vm.function("health", "set", move |_, n: f64| {
        let n = health_amount(n).map_err(mlua::Error::runtime)?;
        Ok(match crate::combat::set_health(&mm, n) {
            Some(hp) => Value::Integer(hp.into()),
            None => Value::Boolean(false),
        })
    })?;
    let mm = m.clone();
    vm.function(
        "health",
        "revive",
        move |_, at: (Option<f64>, Option<f64>, Option<f64>)| {
            let at = revive_point(at.0, at.1, at.2).map_err(mlua::Error::runtime)?;
            Ok(crate::combat::revive(&mm, at))
        },
    )?;
    let (mm, owner) = (m.clone(), vm.name().to_owned());
    vm.function("health", "hold", move |_, on: bool| {
        Ok(crate::combat::hold(&mm, &owner, on))
    })
}

/// `input.hide_pad`'s button names: GameInput's gamepad bits (v0). Menu and
/// view are left out: the game's own pause menu stays reachable.
fn pad_button(name: &str) -> Option<u32> {
    Some(match name.to_ascii_lowercase().as_str() {
        "a" => 0x0004,
        "b" => 0x0008,
        "x" => 0x0010,
        "y" => 0x0020,
        "up" => 0x0040,
        "down" => 0x0080,
        "left" => 0x0100,
        "right" => 0x0200,
        "lb" => 0x0400,
        "rb" => 0x0800,
        "ls" => 0x1000,
        "rs" => 0x2000,
        _ => return None,
    })
}

/// A resource's scripts end: `resource_stopping` runs first, then the clip
/// they played on our ped goes, so nothing asked for while stopping is left.
fn end_scripts(vm: &Vm, name: &str) -> Vec<String> {
    let errors = vm.fire("resource_stopping", &[]);
    crate::anim::release(name);
    errors
}

/// A resource that never ran: what its scripts asked for while loading goes.
fn drop_claims(shared: &RefCell<Shared>, name: &str) {
    // input claims and map marks
    shared.borrow_mut().release_failed_start(name);
    crate::anim::release(name);
}

/// Only the failing handler's new claims are lost. Never undo a release.
fn run_started(shared: &RefCell<Shared>, vm: &Vm) -> Vec<String> {
    let owner = vm.name();
    vm.fire_with_rollback("resource_started", &[Json::from(owner)], || {
        let epoch = {
            let mut s = shared.borrow_mut();
            s.start_epoch = s.start_epoch.wrapping_add(1);
            s.start_epoch
        };
        move || {
            let s = &mut *shared.borrow_mut();
            for claims in [&mut s.capture, &mut s.text] {
                if claims.get(owner).is_some_and(|claim| claim.epoch == epoch) {
                    claims.remove(owner);
                }
            }
            s.route_text(None);
        }
    })
}

enum Out {
    Emit(String, Vec<Json>),
    /// A command line no client resource took.
    Command(String),
    /// A command line, to run once the calls are done.
    Execute(String),
    /// A script's event for the other resources: whose, its name, its values.
    Others(String, String, Vec<Json>),
}

struct Running {
    vm: Vm,
    hash: String,
}

/// A player's slot in a group move, and the centre everybody's is around.
type GroupSpot = (u8, [f32; 3]);

/// Reads `5 1.5 -20 3.25` (`group_code` in larp-net).
fn group_spot(code: &str) -> Option<GroupSpot> {
    let mut words = code.split(' ');
    let slot = words.next()?.parse::<u8>().ok().filter(|s| *s < crate::tp::GROUP_SLOTS)?;
    let mut centre = [0f32; 3];
    for n in &mut centre { *n = words.next()?.parse::<f32>().ok().filter(|n| n.is_finite())?; }
    words.next().is_none().then_some((slot, centre))
}

#[derive(Default)]
struct Runtime {
    intent: Option<(u32, String, std::time::Instant, larp_mod_api::Guid)>,
    visit: Option<(u32,u32,[Option<(u32,u32)>;3],Option<GroupSpot>)>,
    running: BTreeMap<String, Running>,
    /// Resources asked for: name -> the hash expected.
    wanted: BTreeMap<String, String>,
    /// The network's events for resources, until the next tick.
    queue: Vec<Event>,
    changing_server: bool,
    shared: Rc<RefCell<Shared>>,
    /// Whether sixm holds the keys / wants text (for the console or a resource).
    capturing: bool,
    texting: bool,
    engine_gate: Option<bool>,
    player_blips: crate::playerblips::PlayerBlips,
    race_marks: crate::race::RaceMarks,
    /// The game's blips and checkpoints for `map.marks`, all resources together.
    map_marks: crate::race::RaceMarks,
    race_organizers: crate::race_organizers::Organizers,
    /// The game prompt shown for the race resource (handle, words), and how
    /// the focused organizer was last seen.
    race_prompt: Option<(i32, (String, u32))>,
    race_focus_how: Option<&'static str>,
    race_car: crate::race::RaceCar,
    god: crate::god::God,
    /// The last game notice each resource posted of each kind: a new one
    /// takes its place.
    notice_ids: BTreeMap<(String, &'static str), u32>,
    /// Frames the keys have waited to go back to the game for a key to be up.
    releasing: crate::focus_release::Release,
    /// The gamepad buttons kept from the game now (`input.hide_pad`).
    pad_hidden: u32,
}

/// The runtime, behind a lock: larp calls a mod's ticks from whichever
/// thread runs the title's script update, and its commands from another, so
/// a thread's own copy would be a different, empty runtime each time.
static RT: std::sync::LazyLock<std::sync::Mutex<Held>> = std::sync::LazyLock::new(|| std::sync::Mutex::new(Held(Runtime::default())));

/// The runtime as kept in [`RT`].
struct Held(Runtime);

// SAFETY: the Lua states and the `Rc`s shared with their functions are only
// ever touched with RT's lock held (every way in is `with_rt`), so no two
// threads touch them at once; Luau has no tie to the thread that made it.
unsafe impl Send for Held {}

fn with_rt<R>(f: impl FnOnce(&mut Runtime) -> R) -> R {
    f(&mut RT.lock().unwrap_or_else(|e| e.into_inner()).0)
}

/// A network event for the resources (from `net`'s tick, which holds the
/// connection's lock: they run at [`tick`]).
static VOICE_WIDEBAND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn wideband_voice() -> bool { VOICE_WIDEBAND.load(std::sync::atomic::Ordering::Acquire) }

/// The resource with the player list.
#[cfg(windows)]
const ROSTER_RESOURCE: &str = "roster";

static VOICE_RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn voice_running() -> bool {
    VOICE_RUNNING.load(std::sync::atomic::Ordering::Acquire)
}

// Called while publishing a receiver, before it can queue any events.
// The menu may switch servers between the network and resource ticks.
pub fn new_connection() {
    with_rt(Runtime::change_server);
}

pub fn queue(e: &Event) {
    if matches!(
        e,
        Event::Connected { .. }
            | Event::Disconnected(_)
            | Event::Refused(_)
            | Event::Resources(_)
            | Event::Started(_)
            | Event::Stopped(_)
            | Event::Bundle(_)
            | Event::Script { .. }
            | Event::Notice(_)
            | Event::Joined(_)
            | Event::Left(_)
            | Event::Died { .. }
            | Event::Respawned(_)
    ) {
        with_rt(|rt| rt.queue.push(e.clone()));
    }
}

fn cache_path(m: &Mod, hash: &str) -> std::path::PathBuf {
    m.data_dir().join("resources").join(format!("{hash}.json"))
}

fn cached(m: &Mod, r: &ResourceRef) -> Option<Bundle> {
    if r.hash.len() != 64 || !r.hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let text = std::fs::read_to_string(cache_path(m, &r.hash)).ok()?;
    let b: Bundle = serde_json::from_str(&text).ok()?;
    (b.name == r.name && b.hash == r.hash && b.is_whole()).then_some(b)
}

fn keep(m: &Mod, b: &Bundle) {
    let path = cache_path(m, &b.hash);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // Whole or not at all, also with a second game open.
    let new = path.with_extension(format!("{}.new", std::process::id()));
    let Ok(text) = serde_json::to_string(b) else { return };
    if std::fs::write(&new, text).and_then(|()| std::fs::rename(&new, &path)).is_err() {
        let _ = std::fs::remove_file(&new);
    } else if let Some(dir) = path.parent() {
        prune(dir, &path, CACHE_MOST);
    }
}

/// About how much of a player's disk the servers' files are kept on.
const CACHE_MOST: u64 = 512 << 20;

/// Removes the oldest bundles in `dir` beyond `most` bytes, never `newest`.
/// One that is needed again is fetched again.
fn prune(dir: &std::path::Path, newest: &std::path::Path, most: u64) {
    let Ok(all) = std::fs::read_dir(dir) else { return };
    let mut kept: Vec<_> = all
        .flatten()
        .filter_map(|f| {
            let (path, about) = (f.path(), f.metadata().ok()?);
            // Only what `keep` names: 64 hex digits. Nothing else is ours.
            let ours = path.extension().is_some_and(|e| e == "json")
                && path.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()));
            (ours && about.is_file()).then(|| (path != newest, about.modified().ok(), about.len(), path))
        })
        .collect();
    // The newest first, then by age.
    kept.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    let mut sum = 0u64;
    for (older, _, len, path) in kept {
        sum = sum.saturating_add(len);
        if older && sum > most {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn say(m: &Mod, text: &str, tone: Tone) {
    m.log(&format!("resources: {text}"));
    console::line_from(m, "resources", text, tone);
}

/// Once a tick, after the network's: takes the queued events, the keys and
/// the typed text, runs the scripts, sends what they asked to.
pub fn tick(m: &Mod, client: Option<&Client>, view: Option<View>) {
    with_rt(|rt| {
        rt.finish_change(|rt, name| rt.stop(m, name));
        {
            let mut s = rt.shared.borrow_mut();
            s.me = view.as_ref().and_then(|v| v.id).map(|id| (id, crate::net::name(m)));
            crate::script_map::refresh(client.and(view.as_ref()).filter(|v| v.id.is_some()));
            s.view = view;
        }
        if rt.intent.is_some() {
            rt.check_intent(client.is_some_and(Client::joined).then(|| live_ped(m)).flatten());
        }
        for e in std::mem::take(&mut rt.queue) {
            rt.event(m, client, e);
        }
        // No connection (disconnected, joining another): nothing of the last
        // server's runs.
        if client.is_none() && !rt.running.is_empty() {
            let names: Vec<String> = rt.running.keys().cloned().collect();
            for n in names {
                rt.stop(m, &n);
            }
            rt.wanted.clear();
        }
        if let Some((id,stamp,anchors,slot)) = rt.visit.take() && let Some(c) = client {
            let v = c.view();
            let result = if v.id.is_some() && live_ped(m).is_some() && !crate::tp::pending()
                && crate::net::sample_clock().wrapping_sub(stamp) < 2000
                && v.history.get(&id).is_some_and(|h| h.iter().any(|(s,_)| anchors.contains(&Some((s.time,s.seq))))) {
                crate::tp::visit(m,&v,id,String::new(),true,slot).map(|_| "Admin travel starting.".to_string())
            } else { Err("Admin visit unavailable. Try again in Free Roam.".into()) };
            // Say why to the server too, so the admin who asked is told. A
            // move that starts says nothing: the server sees us arrive.
            if let Err(why) = &result { c.emit("moderation:refused", vec![why.as_str().into()]); }
            crate::ui::notify(m,&result.unwrap_or_else(|e| e),4000);
        }
        // Never call a resource VM from the browser callback thread. Keep total
        // work bounded and let the browser expire unanswered requests.
        let start = std::time::Instant::now();
        crate::nui::tick();
        // A page loaded (again) or unloaded: tell its resource, so state a page
        // only had in memory can be sent again (`nui_ready` with reloaded = true).
        for _ in 0..16 {
            let Some(note) = crate::nui::pop_note() else {
                break;
            };
            match note {
                crate::nui::Note::Ready { resource, reloaded } => {
                    if let Some(r) = rt.running.get(&resource) {
                        for e in r.vm.fire("nui_ready", &[Json::from(reloaded)]) {
                            say(m, &format!("[{resource}] {e}"), Tone::Warn);
                        }
                    }
                }
                crate::nui::Note::Unloaded { resource } => {
                    if let Some(r) = rt.running.get(&resource) {
                        for e in r.vm.fire("nui_unloaded", &[]) {
                            say(m, &format!("[{resource}] {e}"), Tone::Warn);
                        }
                    }
                }
                crate::nui::Note::Log(line) => m.log(&format!("resources: {line}")),
            }
        }
        for _ in 0..4 {
            let Some((owner, route, id, generation, data)) = crate::nui::pop_callback() else {
                break;
            };
            if owner == crate::directory::OWNER {
                crate::directory::enqueue(route, id, data);
            } else if let Some(r) = rt.running.get(&owner) {
                let target = owner.clone();
                let sent = from_page(&rt.shared, &owner, Some(generation), || {
                    r.vm.dispatch_nui(&route, &data, move |answer| {
                        crate::nui::reply(&target, id, answer)
                    })
                });
                if sent.is_err() {
                    crate::nui::reply(&owner, id, Err("NUI callback unavailable".into()));
                }
            } else {
                crate::nui::reply(&owner, id, Err("resource stopped".into()));
            }
            if start.elapsed() >= std::time::Duration::from_millis(2) {
                break;
            }
        }

        crate::fivem::new_frame();
        rt.input(m);
        crate::nui::controller_tick(m);
        let names: Vec<String> = rt.running.keys().cloned().collect();
        for name in names {
            let Some(r) = rt.running.get(&name) else { continue };
            let mut errors = r.vm.fire("tick", &[]);
            errors.extend(r.vm.tick());
            for e in errors {
                say(m, &format!("[{name}] {e}"), Tone::Warn);
            }
        }
        let selection = rt.shared.borrow_mut().menu.take();
        if let Some((owner, id)) = selection {
            if let Some(r) = rt.running.get(&owner) {
                for e in r.vm.fire("menu_select", &[Json::from(id)]) {
                    say(m, &format!("[{owner}] {e}"), Tone::Warn);
                }
            }
        }
        rt.flush(m, client);
        let mut shared = rt.shared.borrow_mut();
        let Shared { car_tool, repair, view, .. } = &mut *shared;
        if let Some(v) = view.as_ref() {
            crate::damage::tools::tick(m, v, car_tool.take(), repair);
        } else {
            *car_tool = None;
            *repair = None;
        }
        if let Some(on) = shared.god.take() {
            rt.god.want(on);
        }
        drop(shared);
        rt.god.tick(m);
        // The keys changed hands: the left shows the panel of the one on top.
        apply_all(m, &mut rt.shared.borrow_mut());
        {
            let s = rt.shared.borrow();
            let enabled = s.player_blips && rt.running.contains_key(crate::playerblips::RESOURCE);
            crate::low_fps::span("blips", || rt.player_blips.tick(m, enabled, s.view.as_ref()));
            rt.race_marks.tick(m, rt.running.contains_key(crate::race::RESOURCE), &s.race_marks);
            let mine = crate::race::merged(&s.map_marks);
            rt.map_marks.tick(m, !mine.is_empty(), &mine);
            rt.race_organizers.tick(m, rt.running.contains_key(crate::race::RESOURCE), &s.race_organizers, s.race_organizer_words.as_deref());
        }
        {
            let mut s = rt.shared.borrow_mut();
            if let Some(car) = s.race_seat.take() {
                // Out of the race (left, finished): a move to its grid not
                // yet started never comes.
                if car.is_none() { crate::tp::drop_asked(crate::race::RESOURCE); }
                rt.race_car.seat(car);
            }
            if let Some(on) = s.race_ghost.take() { rt.race_car.ghost(on); }
            if let Some(cars) = s.race_ghost_only.take() { rt.race_car.ghost_only(cars); }
            if let Some(on) = s.race_hold.take() { rt.race_car.hold(on); }
            let focus = rt.race_organizers.focused(m);
            if focus.map(|f| f.1) != rt.race_focus_how {
                if let Some((i, how)) = focus {
                    m.log(&format!("race: focused on organizer {} ({how})", i + 1));
                }
                rt.race_focus_how = focus.map(|f| f.1);
            }
            s.race_focus = focus.map(|f| f.0 + 1);
            if let Some(i) = rt.race_organizers.take_pressed() {
                s.race_organizer_pressed = Some(i + 1);
            }
            s.race_organizer_states = rt.race_organizers.states(s.race_organizer_words.is_some());
            if let Some(want) = s.race_prompt.take()
                && want.as_ref() != rt.race_prompt.as_ref().map(|p| &p.1)
            {
                if let Some((h, _)) = rt.race_prompt.take() {
                    crate::game_prompt::delete(m, h);
                }
                if let Some((words, action)) = want {
                    match crate::game_prompt::create(m, &words, action) {
                        Some(h) => rt.race_prompt = Some((h, (words, action))),
                        None => m.log("race: the game's prompt could not be made"),
                    }
                }
            }
            if let Some((h, _)) = rt.race_prompt
                && crate::game_prompt::pressed(m, h)
            {
                s.race_prompt_pressed = true;
            }
            // The menu's buttons are the game's: while chat or another of
            // sixm's pages has the keyboard, what is typed there is not for it.
            let elsewhere = s.text_switched
                || s.others_hold(crate::race::RESOURCE)
                || s.typist().is_some_and(|t| t != crate::race::RESOURCE)
                || s.covered(crate::race::RESOURCE)
                || crate::console::is_open()
                || crate::menu::is_open()
                || crate::nui::captures_game_input();
            if let Some(b) = crate::list_menu::pressed(m)
                && !elsewhere
            {
                s.race_menu_pressed = Some(b);
            }
            for ask in std::mem::take(&mut s.race_menu) {
                match ask {
                    MenuAsk::Open(rows, hl) => {
                        if let Err(e) = crate::list_menu::open(m, &rows, hl, None) {
                            m.log(&format!("race: the game's list menu did not open: {e}"));
                            s.race_menu_failed = true;
                        }
                    }
                    MenuAsk::Highlight(row) => crate::list_menu::highlight(m, row),
                    MenuAsk::Close => crate::list_menu::close(m),
                }
            }
            if let Some((at, now)) = s.race_respawn.take() { rt.race_car.respawn(at, now); }
            rt.race_car.tick(m, s.view.as_ref());
            s.race_resets = rt.race_car.resets();
            for (owner, kind, title, line, seconds) in std::mem::take(&mut s.game_notices) {
                if let Some(old) = rt.notice_ids.remove(&(owner.clone(), kind.name)) {
                    crate::game_notice::clear(m, kind, old);
                }
                if let Some(id) = crate::game_notice::post(kind, &title, &line, seconds) {
                    rt.notice_ids.insert((owner, kind.name), id);
                }
            }
        }
        // Keep pre-sample callback/expiry switches through every tick handler.
        // A switch during a tick must not suppress next frame's fresh keys.
        rt.shared.borrow_mut().finish_input();
        // A script may have opened its panel while handling this tick's input.
        // Acquire immediately rather than exposing the opening press for a frame.
        if !rt.capturing && rt.capture_requested() {
            rt.capture(m, true);
            HOLDING.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    });
}

/// Whether a running resource has its own `/tp`, which the console's `tp`
/// then goes through, so the server's rules for it hold there too.
pub fn takes_tp() -> bool {
    let mut takes = false;
    with_rt(|rt| takes = rt.takes_tp());
    takes
}

/// Runs a command line as a resource's `execute` would (`mod sixm execute`).
pub fn execute_line(line: &str) {
    with_rt(|rt| rt.shared.borrow_mut().out.push(Out::Execute(line.to_owned())));
}

/// Answers as `resource`'s page would (`mod sixm nui press`): tries a page's
/// buttons without a mouse.
pub fn press(resource: &str, route: &str, data: &str) -> Result<String, String> {
    let data = if data.is_empty() { Json::Object(Default::default()) } else { serde_json::from_str(data).map_err(|e| e.to_string())? };
    let answer: Rc<RefCell<Option<Result<Json, String>>>> = Rc::default();
    let a = answer.clone();
    let mut sent = Err(format!("{resource} isn't running"));
    with_rt(|rt| {
        if let Some(r) = rt.running.get(resource) {
            sent = from_page(&rt.shared, resource, crate::nui::input_generation(resource), || {
                r.vm.dispatch_nui(route, &data, move |v| *a.borrow_mut() = Some(v))
            }).map_err(|e| format!("{e:?}"));
        }
    });
    sent?;
    let said = answer.borrow().as_ref().map_or("no answer yet".into(), |v| format!("{v:?}"));
    Ok(said)
}

/// What `code` gives in `resource`'s scripts (`mod sixm eval`), to see why
/// one doesn't do what it should. Only this PC's own control file can ask.
pub fn eval(resource: &str, code: &str) -> Result<String, String> {
    with_rt(|rt| rt.running.get(resource).ok_or_else(|| format!("{resource} isn't running"))?.vm.eval(code).map(|v| v.to_string()))
}

/// Stops every resource (leaving a server, sixm unloading).
pub fn stop_all(m: &Mod) {
    crate::script_map::refresh(None);
    with_rt(|rt| {
        let names: Vec<String> = rt.running.keys().cloned().collect();
        for n in names {
            rt.stop(m, &n);
        }
        rt.player_blips.clear(m);
        rt.race_marks.clear(m);
        rt.map_marks.clear(m);
        rt.race_organizers.clear(m);
        rt.race_car.clear(m);
        rt.god.clear(m);
        crate::list_menu::close(m);
        if let Some((h, _)) = rt.race_prompt.take() {
            crate::game_prompt::delete(m, h);
        }
        crate::ui::show_race_hud(m, None);
        crate::race::set_lock(None);
        rt.wanted.clear();
        rt.queue.clear();
        crate::fivem::new_frame();
        rt.input(m);
        crate::nui::controller_tick(m);
        // Nothing is left to hand the keys back later: now, held or not.
        if rt.capturing {
            m.capture_input(false);
            rt.capturing = false;
        }
    });
}

/// Sixm unloading: every resource stopped, and nothing left for a next tick.
pub fn unload(m: &Mod) {
    stop_all(m);
    with_rt(|rt| rt.race_organizers.unload(m));
}

/// What runs, for `mod sixm resources`.
pub fn player_blips_report(m: &Mod) -> String {
    with_rt(|rt| format!("{} | {} | {} | {}", rt.player_blips.report(m, rt.shared.borrow().player_blips), rt.race_marks.report(m), rt.race_organizers.report(), rt.race_car.report()))
}

pub fn report() -> String {
    with_rt(|rt| {
        let mut lines: Vec<String> =
            rt.running.iter().map(|(n, r)| format!("  {n} ({}): running, {} KiB", &r.hash[..8], r.vm.memory() / 1024)).collect();
        lines.extend(rt.wanted.keys().map(|n| format!("  {n}: coming")));
        format!("{} resources from the server\n{}", rt.running.len(), lines.join("\n"))
    })
}

/// Every key, mouse button and pad control that is down. When a menu closes
/// they stay its own until let go of: the click that closed it is no shot,
/// and doesn't open the microphone either.
fn held_controls(m: &Mod) -> [u64;5] {
    let mut bits = [0;5];
    for k in (1u32..=6).filter(|k| *k != 3).chain(8..=254) {
        if crate::keys::down(m, k) { bits[(k/64) as usize] |= 1 << (k%64); }
    }
    if let Some(p) = crate::pad_source::sample(m) {
        bits[4] = crate::focus_release::held_pad(p);
    }
    bits
}

/// A key's name as its virtual key.
fn key(name: &str) -> Option<u32> {
    let n = name.to_ascii_lowercase();
    Some(match n.as_str() {
        "enter" | "return" => vk::ENTER,
        "escape" | "esc" => vk::ESCAPE,
        "tab" => vk::TAB,
        "space" => vk::SPACE,
        "backspace" => vk::BACK,
        "up" => vk::UP,
        "down" => vk::DOWN,
        "left" => vk::LEFT,
        "right" => vk::RIGHT,
        "pageup" => vk::PAGE_UP,
        "pagedown" => vk::PAGE_DOWN,
        "home" => vk::HOME,
        "end" => vk::END,
        "shift" => vk::SHIFT,
        "ctrl" => vk::CTRL,
        "insert" => vk::INSERT,
        "delete" => vk::DELETE,
        "capital" | "capslock" => 0x14,
        "lalt" | "alt" => 0xA4,
        "rshift" => 0xA1,
        "rcontrol" => 0xA3,
        "minus" => 0xBD,
        "equals" => 0xBB,
        "lbracket" => 0xDB,
        "rbracket" => 0xDD,
        "backslash" => 0xDC,
        "semicolon" => 0xBA,
        "apostrophe" => 0xDE,
        "comma" => 0xBC,
        "period" => 0xBE,
        "numpadmultiply" => 0x6A,
        "numpadadd" => 0x6B,
        "numpadsubtract" => 0x6D,
        "numpaddecimal" => 0x6E,
        "numpaddivide" => 0x6F,
        _ if n.len() == 7 && n.starts_with("numpad") && n.as_bytes()[6].is_ascii_digit() => 0x60 + u32::from(n.as_bytes()[6] - b'0'),
        "slash" | "/" => 0xBF,
        "grave" | "backquote" | "`" => 0xC0,
        _ if n.len() == 1 && n.chars().all(|c| c.is_ascii_alphanumeric()) => vk::key(n.chars().next()?),
        _ if n.starts_with('f') => {
            let f: u32 = n[1..].parse().ok()?;
            if (1..=12).contains(&f) { vk::F1 + f - 1 } else { return None }
        }
        _ => return None,
    })
}

fn tone(v: &Value) -> Tone {
    match v {
        Value::String(s) => match s.to_str().map(|s| s.to_owned()).unwrap_or_default().as_str() {
            "heading" => Tone::Heading,
            "dim" => Tone::Dim,
            "value" => Tone::Value,
            "good" => Tone::Good,
            "warn" => Tone::Warn,
            "accent" => Tone::Accent,
            "red" => Tone::RED,
            _ => Tone::Text,
        },
        Value::Table(t) => {
            let c = |i: usize| t.raw_get::<f64>(i).unwrap_or(255.0).clamp(0.0, 255.0) as u8;
            Tone::Rgb(c(1), c(2), c(3))
        }
        _ => Tone::Text,
    }
}

fn surface(name: &str) -> mlua::Result<Surface> {
    match name {
        "left" | "menu" => Ok(Surface::Menu),
        "hud" | "right" => Ok(Surface::Hud),
        _ => Err(mlua::Error::runtime(format!("no surface `{name}` (left or hud)"))),
    }
}

/// A script's rows as a panel.
fn panel(columns: u16, rows: Table) -> mlua::Result<Panel> {
    let mut p = Panel::new(columns.clamp(4, 120));
    for row in rows.sequence_values::<Table>().take(40) {
        let row = row?;
        let band = match row.raw_get::<Option<String>>("band")?.as_deref() {
            Some("title") => Band::Title,
            Some("selected") => Band::Selected,
            Some("rule") => Band::Rule,
            Some("head") => Band::Head,
            _ => Band::Plain,
        };
        let mut spans = Vec::new();
        if let Some(list) = row.raw_get::<Option<Table>>("spans")? {
            for span in list.sequence_values::<Table>().take(32) {
                let span = span?;
                let col: u16 = span.raw_get::<Option<f64>>(1)?.unwrap_or(0.0).clamp(0.0, 200.0) as u16;
                let text: String = span.raw_get::<Option<String>>(2)?.unwrap_or_default().chars().take(200).collect();
                spans.push((col, text, tone(&span.raw_get::<Value>(3)?)));
            }
        }
        p.row(band, spans);
    }
    Ok(p)
}

// Sample on the deadline tick too: the title may have completed between frames.
fn equipment_result(
    deadline: bool, selected: &mut bool,
    held: impl Fn() -> bool, equip: impl FnOnce() -> bool,
) -> Option<&'static str> {
    if held() { return Some("Equipment selected."); }
    let just_selected = !*selected && equip();
    *selected |= just_selected;
    if !deadline { return None; }
    Some(if just_selected && held() {
        "Equipment selected."
    } else if *selected {
        "Couldn't confirm it was selected. Try choosing it again."
    } else {
        "Couldn't confirm delivery. You may already carry too many of that kind."
    })
}

#[test]
fn equipment_deadline_observes_the_last_frame() {
    let mut selected = false;
    assert_eq!(equipment_result(false, &mut selected, || false, || true), None);
    assert_eq!(equipment_result(true, &mut selected, || true, || panic!()), Some("Equipment selected."));
    assert!(equipment_result(true, &mut selected, || false, || panic!()).unwrap().contains("selected"));
    let arrived = std::cell::Cell::new(false);
    assert_eq!(equipment_result(true, &mut false, || arrived.get(), || {
        arrived.set(true);
        true
    }), Some("Equipment selected."));
    assert!(equipment_result(true, &mut false, || false, || false).unwrap().contains("may already"));
}

fn live_ped(m: &Mod) -> Option<larp_mod_api::Guid> {
    game::player_ped(m).filter(|p| !crate::story::must_switch(m,false)
        && !crate::combat::dead() && crate::tp::alive(m,*p))
}

impl Runtime {
    fn check_intent(&mut self, live: Option<larp_mod_api::Guid>) {
        if !self.intent.as_ref().is_some_and(|(_,_,at,p)| Some(*p) == live && at.elapsed().as_secs() < 2) {
            self.intent = None; self.visit = None;
        }
    }

    fn movement(&mut self, args: Vec<Json>) {
        let Ok((op,code,stamp,id,anchors)) =
            serde_json::from_value::<(String,String,u32,u32,[Option<(u32,u32)>;3])>(Json::Array(args)) else { return };
        if matches!(op.as_str(),"goto" | "bring") && self.intent.take().is_some_and(|(target,expected,_,_)|
            target == id && expected == code && (op == "goto") == code.is_empty()) {
            self.visit = Some((id,stamp,anchors,None));
        }
        // A request, not an arrival. The visit checks readiness and safety.
        if op == "summon" && code.is_empty() {
            self.visit = Some((id, stamp, anchors,None));
        }
        // Separate operation: old clients ignore it rather than stack at one point.
        if op == "summon_group" && let Some(spot) = group_spot(&code) {
            self.visit = Some((id, stamp, anchors,Some(spot)));
        }
    }

    fn change_server(&mut self) {
        self.check_intent(None);
        self.queue.clear();
        self.changing_server = true;
    }

    fn finish_change(&mut self, mut stop: impl FnMut(&mut Self, &str)) {
        if !std::mem::take(&mut self.changing_server) { return; }
        for name in self.running.keys().cloned().collect::<Vec<_>>() {
            stop(self, &name);
        }
        self.wanted.clear();
        // Stop handlers and commands queued before the switch belong to
        // the previous server. Keep the incoming receiver's events.
        let mut s = self.shared.borrow_mut();
        s.out.clear();
        s.typed.clear();
    }

    fn event(&mut self, m: &Mod, client: Option<&Client>, e: Event) {
        match e {
            Event::Connected { .. } => self.check_intent(None),
            Event::Disconnected(_) | Event::Refused(_) => {
                self.check_intent(None);
                // An ended connection ends its resources.
                let names: Vec<String> = self.running.keys().cloned().collect();
                for n in names {
                    self.stop(m, &n);
                }
                self.wanted.clear();
            }
            // A welcome names every resource that runs; it comes before the
            // client's Connected, so that one changes nothing here.
            Event::Resources(list) => {
                let names: Vec<String> =
                    self.running.keys().filter(|n| !list.iter().any(|r| &r.name == *n)).cloned().collect();
                for n in names {
                    self.stop(m, &n);
                }
                self.wanted.clear();
                for r in list {
                    self.want(m, client, r);
                }
            }
            Event::Started(r) => self.want(m, client, r),
            Event::Stopped(name) => {
                self.wanted.remove(&name);
                self.stop(m, &name);
            }
            Event::Bundle(b) => {
                if self.wanted.get(&b.name) != Some(&b.hash) {
                    m.log(&format!("resources: {} came unasked (or changed since); dropped", b.name));
                    return;
                }
                if !b.is_whole() {
                    say(m, &format!("resource {}: its files don't match their hash; not run", b.name), Tone::Warn);
                    return;
                }
                self.wanted.remove(&b.name);
                keep(m, &b);
                self.start(m, b);
            }
            Event::Script { name, args } if name == "moderation:move" => {
                if self.running.contains_key("moderation") { self.movement(args); }
            }
            Event::Script { name, args } => {
                for (rname, r) in &self.running {
                    if r.vm.listens(&name) {
                        for e in r.vm.fire_net(&name, None, &args) {
                            say(m, &format!("[{rname}] {e}"), Tone::Warn);
                        }
                    }
                }
            }
            Event::Notice(text) => {
                say(m, &format!("server: {text}"), Tone::Warn);
                self.fire_all(m, "server_notice", &[Json::from(text)]);
            }
            Event::Joined(p) => self.fire_all(m, "player_joined", &[serde_json::json!({"id": p.id, "name": p.name})]),
            Event::Left(id) => {
                let name = self.shared.borrow().view.as_ref().and_then(|v| v.players.get(&id).map(|p| p.name.clone()));
                self.fire_all(m, "player_left", &[serde_json::json!({"id": id, "name": name})]);
            }
            Event::Died { id, killer, weapon } => {
                let (p, death) = self.death_args(id, killer, weapon);
                self.fire_all(m, "player_died", &[p, death]);
            }
            Event::Respawned(id) => {
                let p = self.player_args(id);
                self.fire_all(m, "player_respawned", &[p]);
            }
            _ => {}
        }
    }

    /// `{id, name}` of a player in view (`name` is nil once they are gone).
    fn player_args(&self, id: u32) -> Json {
        let name = self.shared.borrow().view.as_ref().and_then(|v| v.players.get(&id).map(|p| p.name.clone()));
        serde_json::json!({"id": id, "name": name})
    }

    /// What `player_died` gets: the player, and `{weapon, killer}` (no
    /// `killer` when the game named none).
    fn death_args(&self, id: u32, killer: Option<u32>, weapon: u64) -> (Json, Json) {
        let mut death = serde_json::json!({"weapon": weapon});
        if let Some(k) = killer {
            death["killer"] = Json::from(k);
        }
        (self.player_args(id), death)
    }

    fn fire_all(&self, m: &Mod, event: &str, args: &[Json]) {
        for (name, r) in &self.running {
            for e in r.vm.fire(event, args) {
                say(m, &format!("[{name}] {e}"), Tone::Warn);
            }
        }
    }

    /// Runs resource `r` from the cache, or asks for it.
    fn want(&mut self, m: &Mod, client: Option<&Client>, r: ResourceRef) {
        if self.running.get(&r.name).is_some_and(|x| x.hash == r.hash) {
            return;
        }
        match cached(m, &r) {
            Some(b) => self.start(m, b),
            None => {
                self.wanted.insert(r.name.clone(), r.hash.clone());
                if let Some(c) = client {
                    c.fetch(&r.name);
                }
            }
        }
    }

    fn stop(&mut self, m: &Mod, name: &str) {
        if name == "moderation" { self.check_intent(None); }
        let Some(r) = self.running.remove(name) else { return };
        self.refresh_commands();
        if name == larp_net::server::VOICE_RESOURCE {
            VOICE_RUNNING.store(false, std::sync::atomic::Ordering::Release);
            VOICE_WIDEBAND.store(false, std::sync::atomic::Ordering::Release);
        }
        for e in end_scripts(&r.vm, name) {
            say(m, &format!("[{name}] {e}"), Tone::Warn);
        }
        // A move it asked for that has not started goes with it.
        crate::tp::drop_asked(name);
        let mut s = self.shared.borrow_mut();
        if !(name.eq_ignore_ascii_case(crate::directory::OWNER) || name.eq_ignore_ascii_case(crate::console_ui::OWNER)) {
            crate::nui::unmount(name);
        }
        // The chat's admin tags go with it: none stays on a nameplate.
        if name == crate::chat_ids::RESOURCE {
            crate::nameplates::clear_tags();
        }
        if name == crate::playerblips::RESOURCE {
            s.player_blips = false;
            self.player_blips.retire(m);
        }
        // Its map marks go with it; the next tick takes them off the map.
        s.map_marks.remove(name);
        // So does its hold on the respawn: the normal respawn comes.
        crate::combat::release_hold(name);
        if name == crate::race::RESOURCE {
            s.race_marks.clear();
            s.race_organizers.clear();
            s.race_organizer_words = None;
            s.race_organizer_pressed = None;
            s.race_organizer_states.clear();
            s.race_menu_pressed = None;
            s.race_seat = None;
            s.race_ghost = None;
            s.race_ghost_only = None;
            s.race_hold = None;
            s.race_respawn = None;
            s.race_menu.clear();
            crate::list_menu::close(m);
            s.race_prompt = None;
            s.race_focus = None;
            if let Some((h, _)) = self.race_prompt.take() {
                crate::game_prompt::delete(m, h);
            }
            crate::ui::show_race_hud(m, None);
            self.race_marks.clear(m);
            self.race_organizers.clear(m);
            self.race_car.clear(m);
            crate::race::set_lock(None);
        }
        if name == "car-tools" { s.car_tool = None; s.repair = None; }
        if name == crate::god::RESOURCE { s.god = None; self.god.clear(m); }
        // Its notices go with it: one asked for a long time (a tip held
        // while a menu is open) would otherwise stay with nothing to end it.
        s.game_notices.retain(|(owner, ..)| owner != name);
        let posted: Vec<(String, &'static str)> = self.notice_ids.keys().filter(|(owner, _)| owner == name).cloned().collect();
        for key in posted {
            if let (Some(id), Some(kind)) = (self.notice_ids.remove(&key), crate::game_notice::kind(key.1)) {
                crate::game_notice::clear(m, kind, id);
            }
        }
        s.release_input(name);
        let ks: Vec<u32> = s.panels.keys().copied().collect();
        for k in ks {
            s.take(k, name);
        }
        // What it showed goes; another resource's panel there comes back.
        apply_all(m, &mut s);
        drop(s);
        say(m, &format!("resource {name} stopped"), Tone::Dim);
    }

    fn start(&mut self, m: &Mod, b: Bundle) {
        let name = b.name.clone();
        self.stop(m, &name);
        let made = (|| -> Result<Vm, String> {
            let log_m = m.clone();
            let channel = name.clone();
            let vm = Vm::new(&name, Limits::CLIENT, move |l| {
                log_m.log(&l);
                console::line_from(&log_m, &channel, &l, Tone::Text);
            })?;
            self.api(m, &vm, &b)?;
            if name.eq_ignore_ascii_case(crate::directory::OWNER) || name.eq_ignore_ascii_case(crate::console_ui::OWNER) {
                return Err("Reserved SixM system UI resource name".into());
            }
            if let Some((page, assets)) = sixm_script::nui::unpack(&b.files, &b.scripts)? {
                crate::nui::configure_from(&m.data_dir());
                // Loaded into the shared browser view when first used.
                if let Err(e) = crate::nui::register(&name, &page, assets) {
                    m.log(&format!("resources: [{name}] NUI unavailable: {e}"));
                }
                // Keep the page loaded (true; loads it now) or let it unload when idle (false).
                let owner = name.clone();
                vm.function("", "SetNuiPersistent", move |_, keep: bool| {
                    Ok(crate::nui::set_persistent(&owner, keep).is_ok())
                })?;
                vm.enable_nui_callbacks()?;
                let owner = name.clone();
                vm.function("", "IsNuiReady", move |_, ()| {
                    Ok(crate::nui::page_ready(&owner))
                })?;
                // Hide a page without unloading it, so it doesn't cover the pages below it
                // (each page is a full-window layer; only visible ones are drawn).
                let owner = name.clone();
                vm.function("", "SetNuiVisible", move |_, v: bool| {
                    Ok(crate::nui::visibility(&owner, v).is_ok())
                })?;
                // Place the page in part of the window (fractions 0..1), on top of the others
                // when pinned; SetNuiRect() with no numbers makes it full-window again.
                let owner = name.clone();
                type RectArgs = (
                    Option<f64>,
                    Option<f64>,
                    Option<f64>,
                    Option<f64>,
                    Option<bool>,
                );
                vm.function("", "SetNuiRect", move |_, (l, t, w, h, pinned): RectArgs| {
                    let Ok(rect) = crate::nui::rect_arg([l, t, w, h]) else {
                        return Ok(false);
                    };
                    Ok(crate::nui::rect(&owner, rect, pinned.unwrap_or(false)).is_ok())
                })?;
                let owner = name.clone();
                vm.function("", "IsNuiFocused", move |_, ()| {
                    Ok(crate::nui::owns_focus(&owner))
                })?;
                let owner = name.clone();
                vm.function("", "SendNUIMessage", move |_, v: Value| {
                    let data = sixm_script::nui::message(v)?;
                    Ok(match crate::nui::send(&owner, data) {
                        Ok(()) => (true, None),
                        Err(e) => (false, Some(e)),
                    })
                })?;
                let owner = name.clone();
                vm.function(
                    "",
                    "SetNuiFocus",
                    move |_, (keyboard, cursor): (bool, bool)| {
                        Ok(match crate::nui::focus(&owner, keyboard, cursor) {
                            Ok(()) => (true, None),
                            Err(e) => (false, Some(e)),
                        })
                    },
                )?;
                let owner = name.clone();
                vm.function("", "SetNuiFocusKeepInput", move |_, keep: bool| {
                    Ok(match crate::nui::keep_input(&owner, keep) {
                        Ok(()) => (true, None),
                        Err(e) => (false, Some(e)),
                    })
                })?;
            }

            let fivem = self.fivem(m, &vm, &b)?;
            for path in &b.scripts {
                let source = b.files.get(path).ok_or_else(|| format!("{path}: not sent"))?;
                if fivem { vm.load_fivem(path, source) } else { vm.load(path, source) }.map_err(|e| format!("{path}: {e}"))?;
            }
            if fivem {
                let missing = vm.fivem_missing(b.scripts.iter().filter_map(|p| b.files.get(p)).map(String::as_str));
                if !missing.is_empty() {
                    m.log(&format!("resources: [{name}] uses what sixm doesn't have: {}", missing.join(", ")));
                }
            }
            Ok(vm)
        })();
        match made {
            Ok(vm) => {
                let errors = run_started(&self.shared, &vm);
                for e in errors {
                    say(m, &format!("[{name}] {e}"), Tone::Warn);
                }
                say(m, &format!("resource {name} running ({} scripts)", b.scripts.len()), Tone::Dim);
                let voice = name == larp_net::server::VOICE_RESOURCE;
                self.running.insert(name, Running { vm, hash: b.hash });
                if voice { VOICE_RUNNING.store(true, std::sync::atomic::Ordering::Release); }
                self.refresh_commands();
            }
            Err(e) => {
                // A script can ask for input, map marks or animations before a
                // later load fails. No running VM means stop() will never release them.
                drop_claims(&self.shared, &name);
                if !(name.eq_ignore_ascii_case(crate::directory::OWNER) || name.eq_ignore_ascii_case(crate::console_ui::OWNER)) {
                    crate::nui::unmount(&name);
                }
                say(m, &format!("resource {name} not run: {e}"), Tone::Warn);
            }
        }
    }

    fn capture_requested(&self) -> bool {
        self.shared.borrow_mut().expire_pages(crate::nui::input_generation);
        console::is_open() || crate::menu::is_open() || crate::nui::captures_game_input()
            || self.shared.borrow().holds_input()
    }

    fn capture(&mut self, m: &Mod, keep: bool) {
        if keep != self.capturing {
            m.capture_input(keep);
            // Where the runner's capture does not keep the input from the
            // game (the stock runner with sixm_host), this does.
            crate::game_input::set_blocked(keep);
            if let Some(note) = crate::game_input::take_note() {
                for line in note.lines() { m.log(line); }
            }
            self.capturing = keep;
        }
        if keep {
            // Americas DISABLE_ALL_CONTROL_ACTIONS (EF835089D65467A5):
            // title+4BC9550 -> +4BED200 -> +37CF030 clears a byte mask
            // (enabled &= 0xff ^ mask). Zero is a no-op, not PLAYER_CONTROL.
            // Do not enable all on exit: other game systems own their controls.
            let gated = m.call(larp_mod_api::natives::DISABLE_ALL_CONTROL_ACTIONS,
                &larp_mod_api::Args::new().int(crate::focus_release::ALL_ACTIONS_MASK)).is_some();
            if self.engine_gate != Some(gated) {
                m.log(if gated { "input: modal engine gate accepted (mask=ff)" } else { "input: modal engine gate UNAVAILABLE; host-only capture may not isolate gameplay" });
                self.engine_gate = Some(gated);
            }
        } else {
            self.engine_gate = None;
        }
    }

    /// Sets sixm's hold on the keys and typed text from the console and the
    /// resources; hands the typed text out.
    fn input(&mut self, m: &Mod) {
        let console_open = console::is_open();
        let menu_open = crate::menu::is_open();
        // Drawn with egui, the menu takes the typed text itself.
        let directory_ready = crate::directory::ready() && !crate::menu::drawn_with_egui();
        let menu_text = crate::menu::wants_text() && !directory_ready;
        crate::nui::set_suspended(console_open || (menu_open && !directory_ready));
        let nui_capture = crate::nui::captures_game_input();
        let (capture, text) = {
            // Forced release retires input even if the page is still mounted.
            // The ordinary held-control grace below still applies.
            let mut s = self.shared.borrow_mut();
            s.expire_pages(crate::nui::input_generation);
            (
                console_open || menu_open || nui_capture || s.holds_input(),
                // A box under a menu (`Shared::covered`) types nothing meanwhile.
                console_open || menu_text || (!menu_open && !nui_capture && s.typist().is_some()),
            )
        };
        // The hold ends only once every key is up: the Enter or Esc that
        // closed a box is still down that frame, and the title would take
        // it as a press of its own (Esc opens the pause menu).
        // (At most about two seconds, should a key read as stuck down.)
        let keep = if capture || !self.capturing {
            self.releasing.reset();
            capture
        } else {
            self.releasing.hold(std::time::Instant::now(), held_controls(m))
        };
        self.capture(m, keep);
        let hidden = self.shared.borrow().pad_hidden.values().fold(0, |all, b| all | b);
        if hidden != self.pad_hidden {
            self.pad_hidden = hidden;
            match crate::rig::title_hook::hide(hidden) {
                Ok(()) => m.log(&format!("input: gamepad buttons kept from the game: {hidden:#06x}")),
                Err(e) => m.log(&format!("input: cannot keep gamepad buttons from the game: {e}")),
            }
        }
        HOLDING.store(self.capturing || text, std::sync::atomic::Ordering::Relaxed);
        TYPING.store(
            text && !console_open && !menu_text,
            std::sync::atomic::Ordering::Relaxed,
        );
        if text != self.texting {
            // The host will no longer let this mod drain after want_text(false).
            if !text { let _ = m.typed(); }
            m.want_text(text);
            self.texting = text;
        }
        // While sixm holds the input the message hook sees the typing; the
        // host may not, with the key presses kept from everyone.
        let ours = crate::game_input::take_typed();
        let typed: String = if text {
            let host: String = m.typed().into_iter().collect();
            ours.unwrap_or(host)
        } else {
            String::new()
        };
        let wheel = crate::ui::take_wheel_notches();
        if console_open {
            console::typed(m, &typed);
        } else if menu_text {
            crate::menu::typed(&typed);
        }
        self.shared.borrow_mut().feed_text(resource_typing(), &typed, wheel);
    }

    /// Sends what the scripts asked to, and runs their command lines.
    fn flush(&mut self, m: &Mod, client: Option<&Client>) {
        for _ in 0..4 {
            let out: Vec<Out> = std::mem::take(&mut self.shared.borrow_mut().out);
            if out.is_empty() {
                break;
            }
            for o in out {
                match o {
                    Out::Emit(name, args) => {
                        if let Some(c) = client {
                            c.emit(&name, args);
                        }
                    }
                    Out::Command(line) => match client {
                        Some(c) => {
                            let mut words = line.split_whitespace();
                            if let Some(cmd) = words.next().filter(|w| w.eq_ignore_ascii_case("goto") || w.eq_ignore_ascii_case("acceptbring")) {
                                let id = words.next().and_then(|s| s.strip_prefix('#')?.parse::<u32>().ok());
                                let code = if cmd.eq_ignore_ascii_case("goto") { Some("") } else { words.next() };
                                self.intent = id.zip(code).filter(|_| words.next().is_none()
                                    && self.running.contains_key("moderation") && c.joined())
                                    .and_then(|(id,code)| Some((id,code.to_owned(),std::time::Instant::now(),live_ped(m)?)));
                            }
                            c.command(&line)
                        },
                        None => say(m, "not connected", Tone::Warn),
                    },
                    Out::Execute(line) => self.execute(m, &line),
                    Out::Others(from, event, args) => {
                        for (name, r) in self.running.iter().filter(|(n, _)| **n != from) {
                            for e in r.vm.fire(&event, &args) {
                                say(m, &format!("[{name}] {e}"), Tone::Warn);
                            }
                        }
                    }
                }
            }
        }
    }

    /// Keeps the running resources' commands for `commands()`.
    fn refresh_commands(&self) {
        let all = self
            .running
            .iter()
            .flat_map(|(rname, r)| r.vm.commands().into_iter().map(|c| (c, rname.clone())))
            .collect();
        self.shared.borrow_mut().commands = all;
    }

    /// Whether a running resource has its own `/tp`: then it decides what
    /// `/tp` does (the server's rules: to the waypoint, to a player, or an
    /// admin moving others), and `teleport.player` does the rest.
    fn takes_tp(&self) -> bool {
        self.running
            .values()
            .any(|r| r.vm.command_info("tp").is_some())
    }

    /// A command line: a client resource's command, else the server's.
    fn execute(&self, m: &Mod, line: &str) {
        let line = line.trim().trim_start_matches('/');
        let mut words = line.split_whitespace();
        let Some(name) = words.next() else { return };
        let args: Vec<String> = words.map(str::to_owned).collect();
        // sixm's own: client scripts cannot move the player.
        if name.eq_ignore_ascii_case("rebinds") || name.eq_ignore_ascii_case("settings") {
            crate::menu::open_rebinds(m,name.eq_ignore_ascii_case("rebinds"));
            return;
        }
        if name.eq_ignore_ascii_case("tp") && !self.takes_tp() {
            // Not now: the connection is locked while resources run.
            crate::tp::ask(&args.join(" "));
            return;
        }
        let me = self.shared.borrow().me.as_ref().map_or(0, |(id, _)| *id);
        for (rname, r) in &self.running {
            match r.vm.command(name, me, &args, line) {
                None => continue,
                Some(Err(e)) => say(m, &format!("[{rname}] /{name}: {e}"), Tone::Warn),
                Some(Ok(())) => {}
            }
            return;
        }
        self.shared.borrow_mut().out.push(Out::Command(line.to_owned()));
    }

    /// Gives a FiveM resource (the server says it is one) what its scripts
    /// expect. Whether it is one.
    fn fivem(&self, m: &Mod, vm: &Vm, b: &Bundle) -> Result<bool, String> {
        let Some(info) = b.files.get(sixm_script::fivem::INDEX) else { return Ok(false) };
        let info = serde_json::from_str(info).map_err(|_| "its FiveM manifest can't be read")?;
        let (shared, owner) = (self.shared.clone(), b.name.clone());
        vm.function("__fivem", "others", move |lua, (event, args): (String, Variadic<Value>)| {
            shared.borrow_mut().out.push(Out::Others(owner.clone(), event, to_json(lua, args)?));
            Ok(())
        })?;
        // The name is the server's: only a plain one names a file.
        if b.name.is_empty() || b.name.len() > 64 || !b.name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') {
            return Err("its name is no plain word".into());
        }
        vm.fivem_kvp(m.data_dir().join("resources").join("kept").join(format!("{}.json", b.name.to_ascii_lowercase())))?;
        let shared = self.shared.clone();
        crate::fivem::enable(m, vm, &info, move || shared.borrow().me.as_ref().map(|(id, _)| *id))?;
        Ok(true)
    }

    /// The game's functions for a resource's scripts.
    fn api(&self, m: &Mod, vm: &Vm, b: &Bundle) -> Result<(), String> {
        let name = b.name.clone();
        // A named VM can only replace its own page. Only the stock F3 VM
        // sees the directory and queues a fixed, owner-local event.
        let shared = self.shared.clone();
        let owner = name.clone();
        vm.function("ui", "page", move |lua, (arg, rev, id): (Value, Option<u64>, Option<String>)| {
            if owner == "peds" {
                let Value::String(op) = arg else { return Ok(Value::Boolean(false)) };
                let op = op.to_str()?.to_string();
                if let (Some(rev), Some(id)) = (rev, id) {
                    return Ok(Value::Boolean(shared.borrow_mut().menu.pick(op, rev, id)));
                }
                if op == "epoch" { return Ok(Value::Number(shared.borrow().menu.removed as f64)); }
                if op != "list" { return Ok(Value::Nil); }
                let snapshot = Json::Array(shared.borrow().menu.pages.iter().map(|(name,(rev,page))| {
                    serde_json::json!({"owner":name,"rev":rev,"title":page["title"],"rows":page["rows"]})
                }).collect());
                return to_lua(lua, &snapshot);
            }
            if matches!(arg, Value::Nil) {
                shared.borrow_mut().menu.withdraw(&owner);
                return Ok(Value::Boolean(true));
            }
            let Ok(page) = sixm_script::nui::message(arg) else { return Ok(Value::Boolean(false)) };
            Ok(Value::Boolean(shared.borrow_mut().menu.publish(&owner, page)))
        })?;
        vm.function("", "IsTitleOverlayOpen", |_, ()| Ok(crate::map_visibility::open()))?;
        #[cfg(windows)]
        if name == larp_net::server::VOICE_RESOURCE {
            vm.function("voice", "wideband", move |_, ()| {
                VOICE_WIDEBAND.store(true, std::sync::atomic::Ordering::Release);
                Ok(())
            })?;
            let settings = m.clone();
            vm.function("voice", "settings", move |_, ()| {
                crate::menu::open_rebinds(&settings, false);
                Ok(())
            })?;
            // Who talked a moment ago, for the range map: player `id`, or
            // this one with none. Only what the Players list already shows;
            // someone this player muted is not lit, as there.
            vm.function("voice", "talking", |_, id: Option<u32>| {
                Ok(voice_running()
                    && crate::voice::talking(id)
                    && !id.is_some_and(|id| crate::voice::mutes().contains(&id)))
            })?;
        }
        // The player list's microphone buttons. Who this player muted is theirs
        // to say: no other resource can read or change it.
        #[cfg(windows)]
        if name == ROSTER_RESOURCE {
            vm.function("voice", "mutes", |_, ()| Ok(voice_running().then(crate::voice::mutes)))?;
            let shared = self.shared.clone();
            vm.function("voice", "mute", move |_, (id, mute): (u32, bool)| {
                let here = shared.borrow().view.as_ref().is_some_and(|v| v.players.contains_key(&id));
                if !here || !voice_running() { return Ok(false); }
                crate::voice::set_muted(id, mute);
                Ok(true)
            })?;
        }
        // Dropping the VM drops the pending poll, never the player's existing inventory.
        if name == "weapons" {
            use crate::world;
            use std::time::{Duration, Instant};
            // Only local-player grants witnessed on this title, even on a custom server.
            const VERIFIED: &[&str] = &[
                "13a8dc79", "362c337e", "29e48687", "0208ac5f", "027df103",
                "ed6e6008", "6b992eee", "d39bacd9", "517ab3f0", "25eae03c",
                "c24e18bf", "82ace2d4", "eba4bbde", "9b1c613c", "ccca787d",
            ];
            let mm = m.clone();
            let pending = RefCell::new(None::<(larp_mod_api::Guid, Instant, bool, u64)>);
            vm.function("", "weapon_step", move |_, key: Option<String>| {
                let mut slot = pending.borrow_mut();
                let old = slot.take();
                let Some(ped) = game::player_ped(&mm) else { return Ok("Not in the world yet.") };
                if crate::story::active(&mm) || crate::combat::dead() || world::is_dead(&mm, ped)
                    || !world::health(&mm, ped).is_some_and(|hp| hp > 0)
                    || game::in_any_vehicle(&mm, ped) != Some(false)
                {
                    return Ok("Equipment needs free roam, alive and on foot.");
                }
                let (start, selected, first, item) = match (old, key.as_deref()) {
                    (None, Some(id)) if VERIFIED.contains(&id) => {
                        (Instant::now(), false, true, u64::from_str_radix(id, 16).unwrap())
                    }
                    (Some((owner, start, selected, item)), None) if owner == ped => {
                        (start, selected, false, item)
                    }
                    _ => return Ok("Equipment change not confirmed."),
                };
                let mut selected = selected;
                if let Some(result) = equipment_result(
                    start.elapsed() >= Duration::from_secs(3), &mut selected,
                    || world::weapon(&mm, ped) == item,
                    || world::equip(&mm, ped, item, first),
                ) {
                    return Ok(result);
                }
                *slot = Some((ped, start, selected, item));
                Ok("waiting")
            })?;
        }
        // Whether this player wants IDs by names in text chat (the settings).
        if name == crate::chat_ids::RESOURCE {
            vm.function("chat", "show_ids", |_, ()| Ok(crate::chat_ids::shown()))?;
            // Admins' tags, for their nameplates.
            vm.function("chat", "set_tags", |_, list: Table| {
                crate::nameplates::set_tags(&list);
                Ok(())
            })?;
        }
        if name == crate::playerblips::RESOURCE {
            let shared = self.shared.clone();
            let supported = crate::playerblips::supported(m);
            vm.function("playerblips", "enable", move |_, enabled: bool| {
                if !supported { return Ok(false); }
                shared.borrow_mut().player_blips = enabled;
                Ok(true)
            })?;
        }
        if name == crate::race::RESOURCE {
            let shared = self.shared.clone();
            let supported = crate::race::supported(m);
            vm.function("race", "marks", move |_, list: Table| {
                let marks = crate::race::parse(&list)?;
                if !supported { return Ok(false); }
                shared.borrow_mut().race_marks = marks;
                Ok(true)
            })?;
            // `race.organizers(list)`: a person standing at each
            // {x, y, z, heading, model} (a hex hash, else a raceway visitor).
            let shared = self.shared.clone();
            vm.function("race", "organizers", move |_, list: Table| {
                let want = crate::race_organizers::parse(&list)?;
                if !supported { return Ok(false); }
                let mut sh = shared.borrow_mut();
                // A press not yet read is the old list's number: dropped
                // when the list changes.
                if sh.race_organizers != want {
                    sh.race_organizer_pressed = None;
                    sh.race_organizer_states.clear();
                    sh.race_menu_pressed = None;
                }
                sh.race_organizers = want;
                Ok(true)
            })?;
            // `race.organizer_prompt(words)`: the game's own interaction on
            // each organizer, with these words (nil takes them off). False
            // where this build cannot make one.
            let shared = self.shared.clone();
            vm.function("race", "organizer_prompt", move |_, words: Option<String>| {
                if !crate::game_interaction::supported() {
                    return Ok(false);
                }
                shared.borrow_mut().race_organizer_words = words.filter(|w| !w.trim().is_empty());
                Ok(true)
            })?;
            // `race.organizer_states()`: each organizer asked for, in order:
            // "ready" (standing, with its interaction where one is asked
            // for), "failed", or "waiting" (not made yet).
            let shared = self.shared.clone();
            vm.function("race", "organizer_states", move |_, ()| Ok(shared.borrow().race_organizer_states.clone()))?;
            // `race.organizer_pressed()`: the organizer (its place in
            // `race.organizers`' list, from 1) whose interaction was pressed
            // since the last call, or nil.
            let shared = self.shared.clone();
            vm.function("race", "organizer_pressed", move |_, ()| Ok(shared.borrow_mut().race_organizer_pressed.take()))?;
            // `race.menu({row, ...}, highlight)`: the game's own list menu
            // with these rows (at most 12), the highlight from 1; nil closes
            // it. False when this build cannot show it, or an open failed
            // (then the caller draws its own).
            let shared = self.shared.clone();
            vm.function("race", "menu", move |_, (rows, hl): (Option<Vec<String>>, Option<usize>)| {
                let mut s = shared.borrow_mut();
                if !crate::list_menu::supported() || s.race_menu_failed {
                    return Ok(false);
                }
                s.race_menu.push(match rows {
                    Some(rows) if !rows.is_empty() && rows.len() <= crate::list_menu::MOST_ROWS => {
                        MenuAsk::Open(rows, hl.unwrap_or(1).saturating_sub(1))
                    }
                    Some(_) => return Ok(false),
                    None => MenuAsk::Close,
                });
                Ok(true)
            })?;
            // `race.focused()`: the organizer the player is focused on (its
            // place in `race.organizers`' list, from 1), or nil.
            let shared = self.shared.clone();
            vm.function("race", "focused", move |_, ()| Ok(shared.borrow().race_focus))?;
            // `race.prompt(words, button)`: the game's own prompt with these
            // words, on its "use" button or (`"focus"`) the one that focuses
            // on a person; nil takes it down. False where this build cannot
            // show one.
            let shared = self.shared.clone();
            vm.function("race", "prompt", move |_, (words, button): (Option<String>, Option<String>)| {
                if !crate::game_prompt::supported() {
                    return Ok(false);
                }
                let action = match button.as_deref() {
                    None | Some("use") => crate::game_prompt::USE,
                    Some("focus") => crate::game_prompt::FOCUS,
                    Some(_) => return Err(mlua::Error::runtime("race.prompt: button is \"use\" or \"focus\"")),
                };
                shared.borrow_mut().race_prompt = Some(words.filter(|w| !w.trim().is_empty()).map(|w| (w, action)));
                Ok(true)
            })?;
            // `race.prompt_pressed()`: whether the prompt's button went down
            // since the last call.
            let shared = self.shared.clone();
            vm.function("race", "prompt_pressed", move |_, ()| Ok(std::mem::take(&mut shared.borrow_mut().race_prompt_pressed)))?;
            // `race.menu_pressed()`: the game's menu button pressed since the
            // last call while the menu is open ("up", "down", "accept",
            // "back"), or nil.
            let shared = self.shared.clone();
            vm.function("race", "menu_pressed", move |_, ()| Ok(shared.borrow_mut().race_menu_pressed.take()))?;
            // `race.menu_ok()`: false once an open of the game's menu failed.
            let shared = self.shared.clone();
            vm.function("race", "menu_ok", move |_, ()| Ok(!shared.borrow().race_menu_failed))?;
            // `race.menu_highlight(row)`: moves the open menu's highlight
            // (from 1).
            let shared = self.shared.clone();
            vm.function("race", "menu_highlight", move |_, row: usize| {
                let mut s = shared.borrow_mut();
                s.race_menu.push(MenuAsk::Highlight(row.saturating_sub(1)));
                Ok(!s.race_menu_failed)
            })?;
            // `race.seat(object)`: put the player in that shared car (the
            // race's) once it is here; nil forgets it.
            let shared = self.shared.clone();
            vm.function("race", "seat", move |_, car: Option<u32>| {
                shared.borrow_mut().race_seat = Some(car);
                Ok(true)
            })?;
            // `race.ghost(on)`: the other cars here pass through the race's
            // car; off, each turns solid once it is out of it.
            let shared = self.shared.clone();
            vm.function("race", "ghost", move |_, on: bool| {
                shared.borrow_mut().race_ghost = Some(on);
                Ok(true)
            })?;
            // `race.ghost_only(ids)`: the race's cars (shared object ids),
            // the only ones `race.ghost` makes ghosts; nil, any here.
            let shared = self.shared.clone();
            vm.function("race", "ghost_only", move |_, cars: Option<Vec<u32>>| {
                shared.borrow_mut().race_ghost_only = Some(cars.map(|mut c| {
                    c.truncate(64);
                    c
                }));
                Ok(true)
            })?;
            // `race.hold(on)`: the race's car held still (until GO).
            let shared = self.shared.clone();
            vm.function("race", "hold", move |_, on: bool| {
                shared.borrow_mut().race_hold = Some(on);
                Ok(true)
            })?;
            // `race.respawn({x, y, z, heading}, now?)` or nil: where a racer
            // who gets out is put back, in their car, repaired; `now` puts
            // them there at once. Nil: put back in the car where it is.
            let shared = self.shared.clone();
            vm.function("race", "respawn", move |_, (t, now): (Option<Table>, Option<bool>)| {
                let at = match t {
                    None => None,
                    Some(t) => {
                        let (x, y, z, h): (f32, f32, f32, f32) = (t.get("x")?, t.get("y")?, t.get("z")?, t.get("heading")?);
                        if ![x, y, z, h].iter().all(|v| v.is_finite()) {
                            return Err(mlua::Error::runtime("race.respawn: x, y, z and heading must be numbers"));
                        }
                        Some(([x, y, z], h.rem_euclid(360.0)))
                    }
                };
                shared.borrow_mut().race_respawn = Some((at, now.unwrap_or(false)));
                Ok(true)
            })?;
            // `race.resets()`: how many times the racer was put back, and how
            // many of those found the car wrecked.
            let shared = self.shared.clone();
            vm.function("race", "resets", move |_, ()| Ok(shared.borrow().race_resets))?;
            // `race.hud{progress, place, racers, ms, running?}` or nil: the
            // race's numbers in the look of the game's race HUD. False where
            // sixm draws no such thing: show them another way.
            let mm = m.clone();
            vm.function("race", "hud", move |_, t: Option<Table>| {
                let hud = match t {
                    None => None,
                    Some(t) => {
                        let progress: f32 = t.get::<Option<f32>>("progress")?.unwrap_or(0.0);
                        let ms: f64 = t.get::<Option<f64>>("ms")?.unwrap_or(0.0);
                        Some(crate::ui::race_hud::RaceHud {
                            progress: if progress.is_finite() { progress.clamp(0.0, 1.0) } else { 0.0 },
                            place: t.get::<Option<u32>>("place")?.unwrap_or(1).clamp(1, 999),
                            racers: t.get::<Option<u32>>("racers")?.unwrap_or(1).clamp(1, 999),
                            ms: if ms.is_finite() { ms.clamp(0.0, 360_000_000.0) as u64 } else { 0 },
                            running: t.get::<Option<bool>>("running")?.unwrap_or(false),
                            at: std::time::Instant::now(),
                            lobby: false,
                            title: String::new(),
                            total_ms: 0,
                        })
                    }
                };
                Ok(crate::ui::show_race_hud(&mm, hud))
            })?;
            // `race.lobby{title, racers, ms?, total?}` or nil: before the
            // start, a box at the top right: the race, how many racers are
            // in, and a meter filling to the start `ms` away (of `total` the
            // lobby is open), counting down by itself; none without `ms`.
            let mm = m.clone();
            vm.function("race", "lobby", move |_, t: Option<Table>| {
                let hud = match t {
                    None => None,
                    Some(t) => {
                        let ms: Option<f64> = t.get("ms")?;
                        let ms = ms.filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 3_600_000.0) as u64);
                        let total: Option<f64> = t.get("total")?;
                        let title: String = t.get::<Option<String>>("title")?.unwrap_or_default();
                        Some(crate::ui::race_hud::RaceHud {
                            progress: 0.0,
                            place: 1,
                            racers: t.get::<Option<u32>>("racers")?.unwrap_or(1).clamp(1, 999),
                            ms: ms.unwrap_or(0),
                            running: ms.is_some(),
                            at: std::time::Instant::now(),
                            lobby: true,
                            title: title.chars().filter(|c| !c.is_control()).take(32).collect(),
                            total_ms: total.filter(|v| v.is_finite()).map_or(0, |v| v.clamp(0.0, 3_600_000.0) as u64),
                        })
                    }
                };
                Ok(crate::ui::show_race_hud(&mm, hud))
            })?;
            // `race.world{hour, minute, weather?, traffic?}` or nil: this
            // game's own time, weather and traffic while in a race.
            vm.function("race", "world", move |_, t: Option<Table>| {
                let lock = match t {
                    None => None,
                    Some(t) => {
                        let weather: Option<String> = t.get("weather")?;
                        let traffic: Option<bool> = t.get("traffic")?;
                        Some(crate::race::lock(t.get("hour")?, t.get("minute")?, weather.as_deref(), traffic.unwrap_or(true))
                            .map_err(mlua::Error::runtime)?)
                    }
                };
                crate::race::set_lock(lock);
                Ok(true)
            })?;
        }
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

        map_marks(vm, &self.shared, crate::race::supported(m))?;
        health_calls(vm, m)?;

        // `ui.game_notice(kind, title, line?, seconds?)`: the game's own
        // notice (banner, big, tip, toast or card). True when this build has
        // them (it is posted next frame, in place of this resource's last one
        // of that kind); false: show it another way.
        let (shared, owner) = (self.shared.clone(), name.clone());
        vm.function("ui", "game_notice", move |_, (kind, title, line, seconds): (String, String, Option<String>, Option<f32>)| {
            let k = crate::game_notice::kind(&kind).ok_or_else(|| mlua::Error::runtime("ui.game_notice: kind is banner, big, tip, toast or card"))?;
            if !crate::game_notice::supported() {
                return Ok(false);
            }
            let mut sh = shared.borrow_mut();
            // A runaway script fills no queue.
            if sh.game_notices.len() < 16 {
                sh.game_notices.push((owner.clone(), k, title, line.unwrap_or_default(), seconds));
            }
            Ok(true)
        })?;
        let (shared, mm, owner) = (self.shared.clone(), m.clone(), name.clone());
        vm.function("ui", "show", move |_, (surf, columns, rows): (String, u16, Table)| {
            let s = surface(&surf)?;
            let k = s as u32;
            // The console has the top right while it is open.
            if s == Surface::Hud && console::is_open() {
                return Ok(false);
            }
            let p = panel(columns, rows)?;
            let mut sh = shared.borrow_mut();
            sh.put(k, &owner, p);
            // Under another resource's open menu (the chat's lines under the
            // spawn menu) it waits there, and shows once that one closes.
            let mine = sh.top(k).is_some_and(|(o, _)| *o == owner);
            Ok(match sh.settle(k, mine) {
                Some(change) => apply(&mm, &mut sh, k, change) && mine,
                None => false,
            })
        })?;
        let (shared, mm, owner) = (self.shared.clone(), m.clone(), name.clone());
        vm.function("ui", "hide", move |_, surf: String| {
            let k = surface(&surf)? as u32;
            let mut sh = shared.borrow_mut();
            // Only its own: what was under it comes back.
            if sh.take(k, &owner)
                && let Some(change) = sh.settle(k, false)
            {
                apply(&mm, &mut sh, k, change);
            }
            Ok(())
        })?;
        let mm = m.clone();
        vm.function("ui", "notify", move |_, (text, ms): (String, Option<u32>)| {
            crate::ui::notify(&mm, &text.chars().take(300).collect::<String>(), ms.unwrap_or(4000).clamp(500, 15_000));
            Ok(())
        })?;

        input_claims(vm, &self.shared)?;
        let (shared, owner) = (self.shared.clone(), name.clone());
        vm.function("input", "typed", move |_, ()| {
            let mut s = shared.borrow_mut();
            // The text goes to a resource that asked for it, once.
            if crate::nui::captures_game_input() {
                return Ok(String::new());
            }
            Ok(s.read_text(&owner))
        })?;
        // While another resource takes the typing (a chat box), what is typed
        // is not this one's keys.
        let others_typing = {
            let (shared, me) = (self.shared.clone(), name.clone());
            Rc::new(move || {
                let s = shared.borrow();
                // Closing a box cannot give the same raw Enter to a later tick handler.
                s.text_switched || s.typist().is_some_and(|t| t != me)
            })
        };
        // Under a resource that took the keys since (the chat box under the
        // spawn menu), none are this one's.
        let covered = {
            let (shared, me) = (self.shared.clone(), name.clone());
            Rc::new(move || shared.borrow().covered(&me))
        };
        // The wheel, for the resource taking the typing (a chat box): up is
        // Page Up, down Page Down, so its history scrolls.
        let wheel = {
            let (shared, me) = (self.shared.clone(), name.clone());
            Rc::new(move |id: &str| {
                let s = shared.borrow();
                s.typing(&me)
                    && match id {
                        "page_up" | "pageup" => s.wheel > 0,
                        "page_down" | "pagedown" => s.wheel < 0,
                        _ => false,
                    }
            })
        };
        let (mm, busy, under) = (m.clone(), others_typing.clone(), covered.clone());
        vm.function("input", "pad_pressed", move |_, name: String| {
            Ok(!console::is_open() && !crate::menu::is_open() && !busy() && !under()
                && !crate::nui::captures_game_input() && crate::controller::pressed(&mm, &name))
        })?;
        let mm = m.clone();
        vm.function("input", "has_key", |_, key_name: String| Ok(key(&key_name).is_some()))?;
        // A shortcut on a key that types nothing (F3) still works while a
        // chat box takes the typing: the box steps aside for it.
        let (actions, busy, turned, under) = (
            m.clone(),
            others_typing.clone(),
            wheel.clone(),
            covered.clone(),
        );
        vm.function("input", "action_pressed", move |_, id: String| {
            Ok(!console::is_open() && !crate::menu::is_open() && !crate::nui::captures_game_input() && !under()
                && if busy() { crate::keys::pressed_past_box(&actions, &id) }
                    else { crate::keys::resource_pressed(&actions,&id,false) || turned(&id) })
        })?;
        let (buttons, busy, under) = (m.clone(), others_typing.clone(), covered.clone());
        vm.function("input", "action_pad_pressed", move |_, id: String| {
            Ok(!console::is_open() && !crate::menu::is_open() && !crate::nui::captures_game_input() && !under()
                && (!busy() || crate::keys::types_nothing(&buttons, &id, true))
                && crate::keys::resource_pressed(&buttons,&id,true))
        })?;
        // What a box that takes the typing lets through: the same test as
        // `action_pressed` makes for every other resource meanwhile.
        let eligible = m.clone();
        vm.function("input", "action_types_nothing", move |_, (id, pad): (String, Option<bool>)| {
            Ok(crate::keys::types_nothing(&eligible, &id, pad.unwrap_or(false)))
        })?;
        let names = m.clone();
        vm.function("input", "action_key", move |_, id: String| {
            Ok(crate::keys::resource_key(&names,&id))
        })?;
        vm.function("input", "overlay_busy", |_, ()| {
            Ok(holding_input() || console::is_open() || crate::menu::is_open()
                || crate::nui::captures_game_input())
        })?;
        let (busy, turned, under) = (others_typing.clone(), wheel, covered.clone());
        vm.function("input", "pressed", move |_, k: String| {
            let vk = key(&k).ok_or_else(|| mlua::Error::runtime(format!("no key `{k}`")))?;
            Ok(!console::is_open() && !crate::menu::is_open() && !crate::nui::captures_game_input() && !busy() && !under()
                && (mm.key_pressed(vk) || turned(&k)))
        })?;
        let (mm, busy, under) = (m.clone(), others_typing, covered);
        vm.function("input", "down", move |_, k: String| {
            let vk = key(&k).ok_or_else(|| mlua::Error::runtime(format!("no key `{k}`")))?;
            Ok(!console::is_open()
                && !crate::menu::is_open()
                && !crate::nui::captures_game_input()
                && !busy()
                && !under()
                && mm.key_down(vk))
        })?;

        let shared = self.shared.clone();
        let session = self.shared.clone();
        let mode = if crate::story::active(m) { "story" } else { "free" };
        vm.function("", "roster_session", move |lua, ()| {
            let s = session.borrow();
            let latency = s.view.as_ref().and_then(|v| v.server_rtt)
                .map(|r| r.as_millis().min(99_999) as u32);
            to_lua(lua, &serde_json::json!({ "mode": mode, "latency": latency }))
        })?;
        vm.function("", "me", move |lua, ()| match &shared.borrow().me {
            Some((id, name)) => to_lua(lua, &serde_json::json!({"id": id, "name": name})),
            None => Ok(Value::Nil),
        })?;
        let shared = self.shared.clone();
        vm.function("", "commands", move |lua, ()| {
            let list: Vec<Json> = shared.borrow().commands.iter().filter(|(c, _)| !c.restricted)
                .map(|(c, resource)| serde_json::json!({"name": c.name, "help": c.help, "usage": c.usage, "details": c.details, "complete": c.complete, "resource": resource}))
                .collect();
            to_lua(lua, &Json::Array(list))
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
        let (shared, mm) = (self.shared.clone(), m.clone());
        vm.function("", "player", move |lua: &Lua, id: u32| {
            let s = shared.borrow();
            let pos = |p: [f32; 3]| serde_json::json!({"x": p[0], "y": p[1], "z": p[2]});
            let j = match &s.me {
                Some((me, name)) if *me == id => {
                    let ped = game::player_ped(&mm);
                    let at = ped.and_then(|ped| game::coords(&mm, ped)).map(|v| pos([v.x, v.y, v.z]));
                    // Which way this player faces, for maps that turn with them.
                    let heading = ped.and_then(|ped| crate::world::heading(&mm, ped));
                    Some(serde_json::json!({"id": id, "name": name, "pos": at, "heading": heading}))
                }
                _ => s.view.as_ref().and_then(|v| {
                    v.players.get(&id).map(|p| serde_json::json!({"id": id, "name": p.name, "pos": v.states.get(&id).map(|(st, _)| pos(st.pos))}))
                }),
            };
            match j {
                Some(j) => to_lua(lua, &j),
                None => Ok(Value::Nil),
            }
        })?;
        // Playing as another ped (`crate::skin`): the model as hex.
        vm.function("skin", "set", move |_, model: String| {
            let model = u64::from_str_radix(model.trim_start_matches("0x"), 16).map_err(|_| mlua::Error::runtime("not a model hash"))?;
            crate::skin::become_model(model);
            Ok(())
        })?;
        vm.function("skin", "reset", move |_, ()| {
            crate::skin::back();
            Ok(())
        })?;
        vm.function("skin", "current", move |_, ()| Ok(crate::skin::current().map(|model| format!("{model:016x}"))))?;
        anim_api(vm)?;
        let mm = m.clone();
        vm.function("", "waypoint", move |lua, ()| {
            use mlua::IntoLuaMulti;
            let active = mm.call(larp_mod_api::natives::IS_WAYPOINT_ACTIVE,
                &larp_mod_api::Args::new()).map(|r| r.int());
            if let Some(point) = read_marker(active, || larp_mod_api::script::map::get_waypoint_coords(&mm)) {
                return (point.x, point.y, point.z).into_lua_multi(lua);
            }
            Value::Nil.into_lua_multi(lua)
        })?;
        // Going to a place (`crate::tp`, in stages when it is far).
        let from = b.name.clone();
        vm.function("teleport", "to", move |_, (x, y, z, ground): (f32, f32, f32, Option<bool>)| {
            if ![x, y, z].iter().all(|v| v.is_finite() && v.abs() < 100_000.0) {
                return Err(mlua::Error::runtime("not a place"));
            }
            if ground == Some(true) {
                crate::tp::ask_ground(x, y, &from);
            } else {
                crate::tp::ask_at(x, y, z, &from);
            }
            Ok(())
        })?;
        vm.function("teleport", "busy", move |_, ()| Ok(crate::tp::pending()))?;
        // Whether this player may turn the sky camera off (`skycam off`): the
        // waypoint resource says so for the server's admins.
        vm.function("teleport", "sky_optional", move |_, may: bool| {
            crate::sky_cam::allow_off(may);
            Ok(())
        })?;
        // Going to a player, as `/tp <name or #id>` does: for a resource that
        // has its own `/tp`.
        vm.function("teleport", "player", move |_, who: String| {
            if who.trim().is_empty() || who.len() > 200 {
                return Err(mlua::Error::runtime("name a player"));
            }
            crate::tp::ask(&who);
            Ok(())
        })?;
        if b.name == "car-tools" {
            let shared = self.shared.clone();
            vm.function("", "car_tool", move |_, action: String| {
                if matches!(action.as_str(), "fix" | "flip") {
                    shared.borrow_mut().car_tool = Some(action);
                }
                Ok(())
            })?;
        }
        car_functions(vm, &self.shared, m)?;
        // Only the server's god resource, which lets admins alone ask.
        if b.name == crate::god::RESOURCE {
            let shared = self.shared.clone();
            vm.function("", "god", move |_, on: bool| {
                shared.borrow_mut().god = Some(on);
                crate::god::asked();
                Ok(())
            })?;
            // Whether it is on as the game has done it: nil while a change
            // is still pending (an off whose undo fails stays nil).
            vm.function("", "god_state", move |_, ()| Ok(crate::god::state()))?;
        }
        let files = b.files.clone();
        vm.function("files", "read", move |_, path: String| Ok(files.get(&path).cloned()))?;
        vm.set("CLIENT", true)?;
        Ok(())
    }
}

/// `car.repair()` and `car.flip()` for the car you drive, and `car.health()`
/// for the car you are in. A call that cannot be done answers false and why.
/// No request is kept, so nothing is given back when the resource stops or
/// fails to start.
fn car_functions(vm: &Vm, shared: &Rc<RefCell<Shared>>, m: &Mod) -> Result<(), String> {
    let act = |action: &'static str| {
        let (shared, m) = (shared.clone(), m.clone());
        move |_: &mlua::Lua, ()| {
            let sh = shared.borrow();
            Ok(
                match crate::damage::tools::act(&m, sh.view.as_ref(), action) {
                    Ok(()) => (true, None),
                    Err(why) => (false, Some(why)),
                },
            )
        }
    };
    vm.function("car", "repair", act("fix"))?;
    vm.function("car", "flip", act("flip"))?;
    let m = m.clone();
    vm.function("car", "health", move |lua, ()| {
        let Some((body, parts)) = crate::damage::tools::health(&m) else {
            return Ok(None);
        };
        let t = lua.create_table()?;
        t.set("body", body)?;
        t.set("parts", parts)?;
        Ok(Some(t))
    })
}

/// `anim.play(dict, clip, {mode, duration, cancel_on_move})`,
/// `anim.stop([blend])` and `anim.playing()`: a clip on our own ped only, by
/// its names. The others see it through the pose; which clips a server
/// allows is the server's to say.
fn anim_api(vm: &Vm) -> Result<(), String> {
    let owner = vm.name().to_owned();
    vm.function(
        "anim",
        "play",
        move |_, (dict, clip, opts): (String, String, Option<Table>)| {
            let how = match opts {
                Some(t) => anim_how(&t)?,
                None => crate::anim::How::default(),
            };
            crate::anim::request(&owner, &dict, &clip, how).map_err(mlua::Error::runtime)?;
            Ok(true)
        },
    )?;
    let owner = vm.name().to_owned();
    vm.function("anim", "stop", move |_, blend: Option<f32>| {
        Ok(crate::anim::request_stop(&owner, blend.unwrap_or(1.)))
    })?;
    let owner = vm.name().to_owned();
    vm.function("anim", "playing", move |_, ()| {
        Ok(crate::anim::playing_for(&owner))
    })
}

/// `anim.play`'s options: `mode` "loop" (default) or "once", `duration` in
/// whole ms, `cancel_on_move`.
fn anim_how(t: &Table) -> mlua::Result<crate::anim::How> {
    let bad = |what: &str| mlua::Error::runtime(what.to_owned());
    let once = match t.get::<Value>("mode")? {
        Value::Nil => false,
        Value::String(s) if s.to_str()? == "loop" => false,
        Value::String(s) if s.to_str()? == "once" => true,
        _ => return Err(bad("mode: \"loop\" or \"once\"")),
    };
    let duration = match t.get::<Value>("duration")? {
        Value::Nil => None,
        Value::Integer(ms) => Some(u32::try_from(ms).map_err(|_| bad("duration: 1 to 600000 ms"))?),
        Value::Number(ms) if ms.fract() == 0. && (0. ..=f64::from(u32::MAX)).contains(&ms) => {
            Some(ms as u32)
        }
        _ => return Err(bad("duration: whole ms, 1 to 600000")),
    };
    let cancel_on_move = match t.get::<Value>("cancel_on_move")? {
        Value::Nil => false,
        Value::Boolean(b) => b,
        _ => return Err(bad("cancel_on_move: true or false")),
    };
    let prop = match t.get::<Value>("prop")? {
        Value::Nil => None,
        Value::Table(p) => {
            let model: String = p
                .get("model")
                .map_err(|_| bad("prop.model: a 64-bit model as hex"))?;
            let model = u64::from_str_radix(model.trim_start_matches("0x"), 16)
                .map_err(|_| bad("prop.model: a 64-bit model as hex"))?;
            let bone: i64 = p.get("bone").map_err(|_| bad("prop.bone: a bone number"))?;
            let bone = u16::try_from(bone).map_err(|_| bad("prop.bone: 0 to 4095"))?;
            Some(larp_net::proto::Prop {
                model,
                bone,
                offset: None,
                rotation: None,
            })
        }
        _ => return Err(bad("prop: {model = hex, bone = number}")),
    };
    Ok(crate::anim::How {
        duration,
        once,
        cancel_on_move,
        prop,
    })
}

#[cfg(test)]
mod car_tests;

#[cfg(test)]
mod input_tests {
    #[test]
    fn the_games_menu_counts_no_key_another_resource_holds() {
        let mut s = super::Shared::default();
        assert!(!s.others_hold("race"));
        s.capture.insert("race".into(), super::Claim::default());
        assert!(!s.others_hold("race"), "its own hold is no one else's");
        s.capture.insert("pedpicker".into(), super::Claim::default());
        assert!(s.others_hold("race"), "a panel over the menu has the keys");
        s.capture.clear();
        s.text.insert("chat".into(), super::Claim::default());
        assert!(s.others_hold("race"));
    }

    #[test]
    fn movement_never_crosses_lives_or_connections() {
        let mut rt = super::Runtime::default();
        let ped = larp_mod_api::Guid { low: 1, high: 0 };
        let arm = || Some((7,"42".to_owned(),std::time::Instant::now(),ped));
        let event = || vec![Json::from("bring"),"42".into(),1.into(),7.into(),serde_json::json!([[1050,30],[1000,29],[0,9]])];
        rt.intent = arm(); rt.change_server();
        assert!(rt.intent.is_none());
        for live in [None, Some(larp_mod_api::Guid { low: 2, high: 0 })] {
            rt.intent = arm(); rt.check_intent(live);
            rt.movement(event());
            assert!(rt.visit.is_none());
        }
        rt.intent = arm(); rt.check_intent(Some(ped));
        rt.movement(event());
        let (id,stamp,anchors,slot) = rt.visit.take().unwrap();
        assert_eq!(slot, None);
        assert_eq!((id,stamp),(7,1));
        assert!(anchors.contains(&Some((0,9))) && !anchors.contains(&Some((0,8))));
        rt.movement(event()); assert!(rt.visit.is_none());
        rt.intent = Some((7,String::new(),std::time::Instant::now(),ped));
        let mut go = event(); go[0] = "goto".into(); go[1] = "".into();
        rt.movement(go); assert_eq!(rt.visit.take(),Some((7,1,anchors,None)));
        // An admin's move needs no intent here; a visit or invitation still does.
        let mut summon = event();
        summon[0] = "summon".into();
        summon[1] = "".into();
        rt.movement(summon.clone());
        assert_eq!(rt.visit.take(), Some((7, 1, anchors, None)));
        let mut go = event();
        go[0] = "goto".into();
        go[1] = "".into();
        rt.movement(go);
        rt.movement(event());
        assert!(rt.visit.is_none());
        summon[1] = "42".into();
        rt.movement(summon);
        assert!(rt.visit.is_none());
    }

    #[test]
    fn switching_receivers_keeps_only_incoming_events() {
        use super::{Event, Runtime, Out};
        let mut rt = Runtime::default();
        rt.wanted.insert("chat".into(), "same".into());
        let (vm, _) = editor();
        rt.running.insert("chat".into(), super::Running { vm, hash: "same".into() });
        rt.queue.push(Event::Notice("old".into()));
        rt.shared.borrow_mut().out.push(Out::Command("old".into()));
        rt.change_server();
        rt.queue.push(Event::Resources(vec![]));
        rt.finish_change(|rt, name| {
            assert_eq!(rt.running.remove(name).unwrap().hash, "same");
            rt.shared.borrow_mut().out.push(Out::Command("stopping".into()));
        });
        assert!(rt.running.is_empty());
        assert!(matches!(rt.queue.as_slice(), [Event::Resources(_)]));
        assert!(rt.wanted.is_empty() && rt.shared.borrow().out.is_empty());
        rt.wanted.insert("chat".into(), "same".into());
        rt.finish_change(|_, _| unreachable!());
        assert_eq!(rt.wanted.len(), 1);
    }

    use super::{
        Change, HEALTH_LIMIT, Json, Limits, REVIVE_RANGE, Rc, RefCell, Shared, Vm, from_page,
        health_amount, input_claims, map_marks, revive_point, run_started,
    };
    use larp_mod_api::{Panel, Surface, Tone, Vector3};

    #[test]
    fn newest_editor_owns_enter_even_when_read_last() {
        let (a, shared) = editor();
        let b = Vm::new("second", Limits::CLIENT, |_| {}).unwrap();
        input_claims(&b, &shared).unwrap();
        a.load("open", "input.text(true)").unwrap();
        shared.borrow_mut().typed.push('\r');
        b.load("open", "input.text(true)").unwrap();
        a.load("repeat", "input.text(true)").unwrap();
        {
            let mut s = shared.borrow_mut();
            assert!(s.typed.is_empty());
            s.typed.push('\r');
            assert_eq!(s.read_text("editor"), "");
            assert_eq!(s.read_text("second"), "\r");
            assert_eq!(s.read_text("second"), "");
            s.typed.push('\r');
        }
        b.load("close", "input.text(false)").unwrap();
        let mut s = shared.borrow_mut();
        assert_eq!(s.read_text("editor"), "");
        s.typed.push('x');
        assert_eq!(s.read_text("editor"), "x");
    }

    #[test]
    fn host_sample_cannot_cross_expiry_or_callback_switch() {
        let (a, shared) = editor();
        a.load("open", "input.text(true)").unwrap();
        shared.borrow_mut().finish_input();
        let b = Vm::new("second", Limits::CLIENT, |_| {}).unwrap();
        input_claims(&b, &shared).unwrap();
        from_page(&shared, b.name(), Some(1), || b.load("open", "input.text(true)").unwrap());
        let mut s = shared.borrow_mut();
        s.feed_text(true, "\r", 1);
        assert!(s.text_switched && s.read_text("second").is_empty() && s.wheel == 0);
        s.finish_input();
        s.feed_text(true, "x", 1);
        assert_eq!(s.read_text("second"), "x");
        s.expire_pages(|_| None);
        s.feed_text(true, "\r", -1);
        assert!(s.text_switched && s.read_text("editor").is_empty() && s.wheel == 0);
        s.finish_input();
        s.feed_text(true, "y", 0);
        assert_eq!(s.read_text("editor"), "y");
        s.feed_text(false, "\r", 0);
        assert!(s.read_text("editor").is_empty());
    }

    fn editor() -> (Vm, Rc<RefCell<Shared>>) {
        let vm = Vm::new("editor", Limits::CLIENT, |_| {}).unwrap();
        let shared = Rc::new(RefCell::new(Shared::default()));
        input_claims(&vm, &shared).unwrap();
        (vm, shared)
    }

    #[test]
    fn a_clip_asked_for_while_stopping_or_before_a_failed_start_goes() {
        let _turn = crate::anim::OWN_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let (vm, shared) = editor();
        super::anim_api(&vm).unwrap();
        vm.load("handlers", r#"on("resource_stopping", function() anim.play("dict", "clip") end)"#).unwrap();
        assert!(super::end_scripts(&vm, "editor").is_empty());
        assert!(!crate::anim::playing_for("editor"), "asked while stopping, after the release");
        vm.load("loading", r#"anim.play("dict", "clip")"#).unwrap();
        assert!(crate::anim::playing_for("editor"));
        super::drop_claims(&shared, "editor");
        assert!(!crate::anim::playing_for("editor"), "a start that failed leaves no clip");
    }

    #[test]
    fn failed_start_rolls_back_before_the_next_sibling() {
        let (vm, shared) = editor();
        shared.borrow_mut().capture.insert("menu".into(), Default::default());
        let state = shared.clone();
        vm.function("", "captured", move |_, ()| Ok(state.borrow().capture.contains_key("editor"))).unwrap();
        vm.load("handlers", r#"
            on("resource_started", function() input.text(true) end)
            on("resource_started", function() input.capture(true); error("bad") end)
            on("resource_started", function() assert(not captured()) end)
        "#).unwrap();
        assert_eq!(run_started(&shared, &vm).len(), 1);
        let s = shared.borrow();
        assert!(s.capture.contains_key("menu"));
        assert!(!s.capture.contains_key("editor"));
        assert!(s.text.contains_key("editor"));
    }

    #[test]
    fn a_failed_start_takes_its_map_marks_off() {
        let vm = Vm::new("taxi", Limits::CLIENT, |_| {}).unwrap();
        let shared = Rc::new(RefCell::new(Shared::default()));
        map_marks(&vm, &shared, true).unwrap();
        let other = crate::race::mark(5.0, 6.0, 7.0, "after", Some("Stop")).unwrap();
        shared
            .borrow_mut()
            .map_marks
            .insert("bus".into(), vec![other]);
        // The first script puts a mark up; a later one fails to load.
        vm.load(
            "first",
            r#"assert(map.marks({{x=1, y=2, z=3, kind="next", label="Pickup"}}))"#,
        )
        .unwrap();
        assert!(vm.load("second", "error('bad')").is_err());
        assert!(shared.borrow().map_marks.contains_key("taxi"));
        shared.borrow_mut().release_failed_start("taxi");
        let s = shared.borrow();
        assert!(!s.map_marks.contains_key("taxi"));
        // Another resource's marks stay.
        let left = crate::race::merged(&s.map_marks);
        assert_eq!(
            left.iter().map(|w| w.label.as_str()).collect::<Vec<_>>(),
            ["Stop"]
        );
    }

    #[test]
    fn health_set_takes_whole_finite_numbers_in_range() {
        assert_eq!(health_amount(0.0), Ok(0));
        assert_eq!(health_amount(150.4), Ok(150));
        // Only 0 kills: a small number above 0 is at least 1.
        assert_eq!(health_amount(0.4), Ok(1));
        assert_eq!(health_amount(f64::MIN_POSITIVE), Ok(1));
        assert_eq!(health_amount(1.4), Ok(1));
        assert_eq!(health_amount(HEALTH_LIMIT), Ok(100_000));
        let bad = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0, -0.5];
        for v in bad.into_iter().chain([HEALTH_LIMIT + 1.0, 1e300]) {
            assert!(health_amount(v).is_err(), "{v}");
        }
    }

    #[test]
    fn health_revive_takes_a_whole_point_or_none() {
        assert_eq!(revive_point(None, None, None), Ok(None));
        assert_eq!(
            revive_point(Some(1.0), Some(-2.5), Some(3.0)),
            Ok(Some(Vector3::new(1.0, -2.5, 3.0)))
        );
        // Part of a point is a mistake, not a guess.
        assert!(revive_point(Some(1.0), None, None).is_err());
        assert!(revive_point(Some(1.0), Some(2.0), None).is_err());
        assert!(revive_point(None, Some(2.0), Some(3.0)).is_err());
        let bad = [f64::NAN, f64::INFINITY, REVIVE_RANGE + 1.0, -REVIVE_RANGE - 1.0];
        for v in bad {
            for at in [(v, 0.0, 0.0), (0.0, v, 0.0), (0.0, 0.0, v)] {
                let point = revive_point(Some(at.0), Some(at.1), Some(at.2));
                assert!(point.is_err(), "{at:?}");
            }
        }
    }

    #[test]
    fn a_failed_start_lets_go_of_its_respawn_hold() {
        // Holds are one list for the whole client, so the names are this
        // test's own: another test's resources cannot touch them.
        let ped = larp_mod_api::Guid { low: 9, high: 1 };
        let mut shared = Shared::default();
        crate::combat::hold_for_test("health-test-taxi", ped);
        crate::combat::hold_for_test("health-test-bus", ped);
        assert!(crate::combat::holding("health-test-taxi"));
        shared.release_failed_start("health-test-taxi");
        assert!(!crate::combat::holding("health-test-taxi"));
        // Another resource's hold stays.
        assert!(crate::combat::holding("health-test-bus"));
        crate::combat::release_hold("health-test-bus");
        assert!(!crate::combat::holding("health-test-bus"));
    }

    /// A host that answers nothing: enough for `Runtime::stop`, which only
    /// asks the game to take down what a resource showed.
    mod bare_host {
        use larp_mod_api::{Api, CommandFn, RawPad, RawRow, ScriptStartFn, TickFn, VERSION};
        use std::ffi::{c_char, c_void};

        extern "C" fn invoke(_: u64, _: *const u64, _: u32, _: *mut u64) -> bool {
            false
        }
        extern "C" fn log(_: *const c_char, _: *const c_char) {}
        extern "C" fn register(_: TickFn, _: *mut c_void) {}
        extern "C" fn key(_: u32) -> bool {
            false
        }
        extern "C" fn exists(_: u64) -> bool {
            false
        }
        extern "C" fn ticks() -> u64 {
            0
        }
        extern "C" fn command(_: *const c_char, _: CommandFn, _: *mut c_void) {}
        extern "C" fn reply(_: *const c_char) {}
        extern "C" fn panel(_: u32, _: u16, _: *const RawRow, _: u32) -> bool {
            false
        }
        extern "C" fn hide(_: u32) {}
        extern "C" fn notify(_: *const c_char, _: u32) {}
        extern "C" fn toggle(_: bool) {}
        extern "C" fn pad(_: *mut RawPad) -> bool {
            false
        }
        extern "C" fn data() -> *const c_char {
            c"".as_ptr()
        }
        extern "C" fn seconds() -> f64 {
            0.0
        }
        extern "C" fn script(_: ScriptStartFn, _: *mut c_void) {}
        extern "C" fn typed(_: *mut u32, _: u32) -> u32 {
            0
        }
        pub static API: Api = Api {
            size: std::mem::size_of::<Api>() as u32,
            version: VERSION,
            log,
            on_tick: register,
            invoke,
            key_pressed: key,
            key_down: key,
            native_exists: exists,
            tick_count: ticks,
            on_command: command,
            reply,
            show_panel: panel,
            hide_panel: hide,
            notify,
            capture_input: toggle,
            pad,
            pad_pressed: key,
            data_dir: data,
            on_unload: register,
            seconds,
            on_script_start: script,
            bare_content: toggle,
            want_text: toggle,
            typed,
        };
    }

    #[test]
    fn stopping_a_resource_lets_go_of_its_respawn_hold() {
        // Holds are one list for the whole client, so the names are this
        // test's own: another test's resources cannot touch them.
        let ped = larp_mod_api::Guid { low: 9, high: 2 };
        let m = larp_mod_api::Mod::new(&bare_host::API, "stop-hold-test").unwrap();
        use super::{Running, Runtime};
        let mut rt = Runtime::default();
        for name in ["health-stop-taxi", "health-stop-bus"] {
            let vm = Vm::new(name, Limits::CLIENT, |_| {}).unwrap();
            rt.running.insert(
                name.into(),
                Running {
                    vm,
                    hash: "same".into(),
                },
            );
            crate::combat::hold_for_test(name, ped);
        }
        assert!(crate::combat::holding("health-stop-taxi"));
        rt.stop(&m, "health-stop-taxi");
        assert!(!rt.running.contains_key("health-stop-taxi"));
        assert!(!crate::combat::holding("health-stop-taxi"));
        // Another resource's hold stays.
        assert!(crate::combat::holding("health-stop-bus"));
        rt.stop(&m, "health-stop-bus");
        assert!(!crate::combat::holding("health-stop-bus"));
    }

    #[test]
    fn map_marks_without_the_natives_keep_nothing() {
        let vm = Vm::new("taxi", Limits::CLIENT, |_| {}).unwrap();
        let shared = Rc::new(RefCell::new(Shared::default()));
        map_marks(&vm, &shared, false).unwrap();
        vm.load(
            "first",
            r#"assert(map.marks({{x=1, y=2, z=3, kind="next"}}) == false)"#,
        )
        .unwrap();
        assert!(shared.borrow().map_marks.is_empty());
    }

    #[test]
    fn failed_start_respects_releases_and_later_success() {
        let (vm, shared) = editor();
        vm.load("handlers", r#"
            input.capture(true)
            on("resource_started", function()
                input.capture(false); input.text(true); error("bad")
            end)
            on("resource_started", function() input.text(true) end)
        "#).unwrap();
        assert_eq!(run_started(&shared, &vm).len(), 1);
        let s = shared.borrow();
        assert!(s.text.contains_key("editor"));
        assert!(s.capture.is_empty());
    }

    #[test]
    fn a_release_then_reacquire_is_a_new_claim() {
        let (vm, shared) = editor();
        vm.load("handlers", r#"
            input.capture(true)
            input.text(true)
            on("resource_started", function()
                input.capture(false); input.capture(true)
                input.text(true); error("bad")
            end)
        "#).unwrap();
        assert_eq!(run_started(&shared, &vm).len(), 1);
        let s = shared.borrow();
        assert!(s.text.contains_key("editor"), "a repeated claim is not new");
        assert!(s.capture.is_empty());
    }

    #[test]
    fn a_dead_page_loses_its_claims_but_not_a_native_editor() {
        let (vm, shared) = editor();
        vm.enable_nui_callbacks().unwrap();
        vm.load("page", r#"
            input.capture(true)
            RegisterNUICallback("edit", function(_, cb)
                input.capture(true); input.text(true); cb({})
            end)
        "#).unwrap();
        from_page(&shared, vm.name(), Some(7), || {
            vm.dispatch_nui("edit", &Json::Null, |_| {}).unwrap();
        });
        let mut s = shared.borrow_mut();
        assert!(s.callback.is_none());
        s.expire_pages(|_| Some(7));
        assert_eq!(s.text["editor"].page, Some(7));
        s.typed.push('a');
        s.expire_pages(|_| None);
        assert!(s.text.is_empty() && s.typed.is_empty());
        assert_eq!(s.capture["editor"].page, None);
    }

    #[test]
    fn forced_release_needs_no_close_callback_or_unmount() {
        let (vm, shared) = editor();
        from_page(&shared, vm.name(), Some(1), || {
            vm.load("open", "input.text(true); input.capture(true)").unwrap();
        });
        let mut s = shared.borrow_mut();
        s.typed.push('a');
        s.capture.insert("native".into(), Default::default());
        s.text.insert("other".into(), super::Claim { page: Some(2), epoch: 0 });
        let mounted = |owner: &str| Some(if owner == "editor" { 3 } else { 2 });
        s.expire_pages(mounted);
        assert!(!s.capture.contains_key("editor") && !s.text.contains_key("editor"));
        assert!(s.capture.contains_key("native") && s.text.contains_key("other"));
        s.release_input("native");
        s.release_input("other");
        s.expire_pages(mounted);
        assert!(!s.holds_input());
        drop(s);
        from_page(&shared, vm.name(), Some(3), || {
            vm.load("reopen", "input.text(true)").unwrap();
        });
        assert_eq!(shared.borrow().text["editor"].page, Some(3));
    }

    #[test]
    fn a_new_page_claim_can_arrive_before_the_release_sweep() {
        let (vm, shared) = editor();
        for generation in [1, 3] {
            from_page(&shared, vm.name(), Some(generation), || {
                vm.load("edit", "input.text(true)").unwrap();
            });
        }
        let mut s = shared.borrow_mut();
        s.expire_pages(|_| Some(3));
        assert_eq!(s.text["editor"].page, Some(3));
    }

    #[test]
    fn a_replacement_page_does_not_inherit_either_claim() {
        let (vm, shared) = editor();
        from_page(&shared, vm.name(), Some(7), || {
            vm.load("open", "input.text(true); input.capture(true)").unwrap();
        });
        let mut s = shared.borrow_mut();
        assert!(s.holds_input());
        s.expire_pages(|_| Some(8));
        assert!(!s.holds_input());
    }

    #[test]
    fn text_alone_holds_the_keys_until_typing_ends() {
        let mut s = Shared::default();
        assert!(!s.holds_input());
        s.text.insert("editor".into(), Default::default());
        assert!(s.holds_input());
        s.capture.insert("editor".into(), Default::default());
        s.capture.remove("editor");
        assert!(s.holds_input(), "ending explicit capture does not end text");
        s.text.remove("editor");
        assert!(!s.holds_input());
    }

    #[test]
    fn failed_or_stopped_owner_releases_only_its_own_claims() {
        let mut s = Shared::default();
        s.capture.insert("menu".into(), Default::default());
        s.capture.insert("editor".into(), Default::default());
        s.text.insert("editor".into(), Default::default());
        s.release_input("editor");
        assert!(s.text.is_empty());
        assert!(s.holds_input(), "the other menu still holds the keys");
        s.release_input("menu");
        assert!(!s.holds_input());
    }

    /// `input.hide_pad` keeps buttons per resource until given back or the
    /// resource stops; an unknown name raises.
    #[test]
    fn hidden_pad_buttons_are_the_resources_until_it_stops() {
        let (vm, shared) = editor();
        vm.load("hide", "input.hide_pad('up', true); input.hide_pad('A', true)").unwrap();
        assert_eq!(shared.borrow().pad_hidden.get("editor"), Some(&(0x0040 | 0x0004)));
        vm.load("give", "input.hide_pad('a', false)").unwrap();
        assert_eq!(shared.borrow().pad_hidden.get("editor"), Some(&0x0040));
        assert!(vm.load("bad", "input.hide_pad('menu', true)").is_err());
        shared.borrow_mut().release_input("editor");
        assert!(shared.borrow().pad_hidden.is_empty());
    }

    /// A panel of `text`, as the chat (its lines or box) or the spawn menu
    /// draws on the left.
    fn panel_of(text: &str) -> Panel {
        let mut p = Panel::new(44);
        p.text(text, Tone::Text);
        p
    }

    const LEFT: u32 = Surface::Menu as u32;

    /// The chat and the spawn menu ("peds"), sharing the keys as in the game.
    fn chat_and_menu() -> (Vm, Vm, Rc<RefCell<Shared>>) {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let chat = Vm::new("chat", Limits::CLIENT, |_| {}).unwrap();
        let peds = Vm::new("peds", Limits::CLIENT, |_| {}).unwrap();
        input_claims(&chat, &shared).unwrap();
        input_claims(&peds, &shared).unwrap();
        (chat, peds, shared)
    }

    #[test]
    fn the_spawn_menu_opens_over_the_chats_lines() {
        let (_chat, peds, shared) = chat_and_menu();
        // The chat's lines are up (a message came in): no keys held.
        shared.borrow_mut().put(LEFT, "chat", panel_of("Ann: hi"));
        let mut s = shared.borrow_mut();
        assert_eq!(
            s.settle(LEFT, true),
            Some(Change::Show(panel_of("Ann: hi")))
        );
        drop(s);
        // F3: the spawn menu takes the keys and shows.
        peds.load("open", "input.capture(true)").unwrap();
        let mut s = shared.borrow_mut();
        s.put(LEFT, "peds", panel_of("Spawn"));
        assert_eq!(s.settle(LEFT, true), Some(Change::Show(panel_of("Spawn"))));
        // The next frame the chat draws its lines again. They used to cover
        // the menu, which stayed open unseen and holding the keys (F3 then
        // closed it) until the lines faded: now they wait under it.
        s.put(LEFT, "chat", panel_of("Ann: hi"));
        assert_eq!(s.top(LEFT).map(|(o, _)| o.as_str()), Some("peds"));
        assert_eq!(s.settle(LEFT, false), None);
        assert_eq!(s.settle_all(), vec![]);
        assert!(!s.covered("peds") && s.typist().is_none());
        // The lines fade; then the menu closes and the left empties.
        assert!(s.take(LEFT, "chat"));
        assert_eq!(s.settle(LEFT, false), None);
        drop(s);
        peds.load("close", "input.capture(false)").unwrap();
        let mut s = shared.borrow_mut();
        assert!(s.take(LEFT, "peds"));
        assert_eq!(s.settle(LEFT, false), Some(Change::Hide));
        assert!(!s.take(LEFT, "roster"), "hiding what it never showed");
    }

    #[test]
    fn the_spawn_menu_over_the_chat_box_has_the_keys_until_it_closes() {
        let (chat, peds, shared) = chat_and_menu();
        // The chat box is open: it holds the keys and takes the typing.
        chat.load("open", "input.capture(true); input.text(true)")
            .unwrap();
        shared.borrow_mut().finish_input();
        assert_eq!(shared.borrow().typist(), Some("chat"));
        // F3 (it types nothing, so it reaches the spawn menu): the menu takes
        // the keys over the box, which gets none, and types nothing, meanwhile.
        peds.load("open", "input.capture(true)").unwrap();
        {
            let s = shared.borrow();
            assert!(s.covered("chat") && !s.covered("peds"));
            assert_eq!(s.typist(), None);
            assert!(s.text_switched, "the key that opened it is nobody's text");
        }
        shared.borrow_mut().finish_input();
        // Holding the keys again is no new turn on top.
        peds.load("again", "input.capture(true)").unwrap();
        assert!(shared.borrow().covered("chat"));
        // The menu closes: the box has its keys and its typing back.
        peds.load("close", "input.capture(false)").unwrap();
        let s = shared.borrow();
        assert!(!s.covered("chat"));
        assert_eq!(s.typist(), Some("chat"));
    }

    #[test]
    fn the_chat_box_opened_over_the_spawn_menu_gives_it_back() {
        let (chat, peds, shared) = chat_and_menu();
        peds.load("open", "input.capture(true)").unwrap();
        shared.borrow_mut().put(LEFT, "peds", panel_of("Spawn"));
        // T opens the chat box over it.
        chat.load("open", "input.capture(true); input.text(true)")
            .unwrap();
        let mut s = shared.borrow_mut();
        s.put(LEFT, "chat", panel_of("> "));
        assert_eq!(s.settle(LEFT, true), Some(Change::Show(panel_of("> "))));
        assert!(s.covered("peds") && s.typing("chat"));
        drop(s);
        // Enter sends and closes the box; its lines stay up a while, under
        // the menu, which shows again with its keys.
        chat.load("close", "input.text(false); input.capture(false)")
            .unwrap();
        let mut s = shared.borrow_mut();
        s.put(LEFT, "chat", panel_of("Me: hello"));
        assert_eq!(s.settle(LEFT, false), Some(Change::Show(panel_of("Spawn"))));
        assert!(!s.covered("peds") && s.typist().is_none());
    }
}

fn read_marker(active: Option<i32>, read: impl FnOnce() -> Option<larp_mod_api::Vector3>) -> Option<larp_mod_api::Vector3> {
    if active != Some(1) { return None; }
    read().filter(|p| [p.x, p.y, p.z].iter().all(|v| v.abs() < 100_000.)
        && (p.x != 0. || p.y != 0. || p.z != 0.))
}

#[test]
fn only_read_an_active_marker() {
    use larp_mod_api::Vector3;
    for flag in [None, Some(0), Some(257)] {
        assert!(read_marker(flag, || panic!()).is_none());
    }
    let point = Vector3::new(-1731., -3975.8, 0.38);
    assert_eq!(read_marker(Some(1), || Some(point)), Some(point));
    assert!(read_marker(Some(1), || Some(Vector3::default())).is_none());
    assert!(read_marker(Some(1), || Some(Vector3::new(1., f32::NAN, 0.))).is_none());
}

#[test]
fn waypoint_event_preserves_native_precision() {
    for coordinate in [123.45_f32, -3975.8, 0.38, 0., 99999.99] {
        let original = f64::from(coordinate);
        let mut echo = original;
        for _ in 0..2 {
            let bytes = serde_json::to_vec(&[echo]).unwrap();
            echo = serde_json::from_slice::<Vec<f64>>(&bytes).unwrap()[0];
        }
        assert!((echo - original).abs() <= original.abs() * 1e-12);
        assert_eq!(echo as f32, coordinate);
    }
}

#[cfg(test)]
#[test]
fn only_the_oldest_bundles_go_when_they_take_too_much() {
    let dir = std::env::temp_dir().join(format!("sixm-prune-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("kept")).unwrap();
    let start = std::time::SystemTime::now() - std::time::Duration::from_secs(1000);
    let put = |name: String, age: u64| {
        let path = dir.join(name);
        std::fs::write(&path, [0; 100]).unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(start - std::time::Duration::from_secs(age)).unwrap();
        path
    };
    let bundle = |c: &str, age| put(format!("{}.json", c.repeat(64)), age);
    // The one just written counts as the newest, whatever the clock says.
    let (written, new, mid, old) = (bundle("d", 900), bundle("a", 1), bundle("b", 2), bundle("c", 3));
    let others = [put("notes.json".into(), 999), put(format!("{}.txt", "e".repeat(64)), 999), put("kept/radar.json".into(), 999)];
    prune(&dir, &written, 400);
    assert!([&written, &new, &mid, &old].iter().all(|p| p.exists()), "all of it fits");
    prune(&dir, &written, 250);
    assert!(written.exists() && new.exists() && !mid.exists() && !old.exists());
    prune(&dir, &written, 0);
    assert!(written.exists() && !new.exists());
    assert!(others.iter().all(|p| p.exists()), "nothing else is touched");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_group_spot_is_a_slot_and_a_centre() {
    assert_eq!(group_spot("5 1.5 -20 3.25"), Some((5, [1.5, -20.0, 3.25])));
    assert_eq!(group_spot("249 0 0 0"), Some((249, [0.; 3])));
    for bad in ["", "5", "250 1 2 3", "-1 1 2 3", "5 1 2", "5 1 2 3 4", "5 1 NaN 3", "5 1 inf 3"] {
        assert_eq!(group_spot(bad), None, "{bad}");
    }
}

#[test]
fn a_death_tells_the_player_and_the_killer_only_when_named() {
    let rt = Runtime::default();
    let (p, death) = rt.death_args(4, Some(9), 7);
    assert_eq!((p, death), (serde_json::json!({"id": 4, "name": null}), serde_json::json!({"weapon": 7, "killer": 9})));
    let (_, death) = rt.death_args(4, None, 0);
    assert_eq!(death, serde_json::json!({"weapon": 0}));
    assert!(matches!(&death, Json::Object(o) if !o.contains_key("killer")));
}
