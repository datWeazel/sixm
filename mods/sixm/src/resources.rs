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
//!   again; `skin.make(hex, pieces)` and `skin.made()`: be made again in a look made to measure; `skin.outfit(look?)` and `skin.outfit_done()`: read what your character wears, and put clothes on it (the
//!   ones it had go back when the resource lets go); `teleport.player(who)`: go to a player, as `/tp who` does. A
//!   resource that registers `tp` gets every `/tp`, the console's too;
//! - `files.read(path)`: a file the resource sent;
//! - `station.name()`, `station.tuned()`, `station.tune(on)`: the server's
//!   own radio station in the car we drive (`server_radio`);
//! - events `tick` (each frame), `player_joined(p)`, `player_left(p)`,
//!   `player_died(p, death)`, `player_respawned(p)` (other players'),
//!   `own_died(death)`, `own_respawned()` (our own player's),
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

// The list of interactions shares the input gate with the other menus.
// Keep its ownership through the release of the key that closed it.
static GESTURE_INPUT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn gesture_input() -> bool {
    GESTURE_INPUT.load(std::sync::atomic::Ordering::Relaxed)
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
    local_server: bool,
    menu: MenuPages,
    /// This tick's typed text, for the resource that wants text.
    typed: String,
    capture: BTreeMap<String, Claim>,
    text: BTreeMap<String, Claim>,
    /// `input.hide_pad`: the gamepad buttons (GameInput's bits) each
    /// resource keeps from the game, until it gives them back or stops.
    pad_hidden: BTreeMap<String, u32>,
    /// `input.block`: the game's control actions each resource keeps from
    /// the game, until it gives them back or stops.
    blocked: BTreeMap<String, std::collections::BTreeSet<u32>>,
    /// The named claims behind each resource's blocks (`input.block`'s
    /// `claim`, "" when none is given): an action stays in `blocked` until
    /// the resource's last claim on it ends.
    block_claims: BTreeMap<String, BTreeMap<u32, std::collections::BTreeSet<String>>>,
    /// `screen.fade`: each resource's fade of the screen.
    fades: crate::ui::fade::Fades,
    /// `screen.effect` and `screen.filter`: each resource's effects and filter.
    fx: crate::screen_fx::Claims,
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
    view: Option<std::sync::Arc<View>>,
    me: Option<(u32, String)>,
    /// The saved name's change count `me` was read at ([`crate::net::name_changes`]).
    me_name: u32,
    player_blips: bool,
    /// What the race resource asked the map to show (`race.marks`).
    race_marks: Vec<crate::race::Mark>,
    /// What each other resource asked the map to show (`map.marks`), by
    /// resource name.
    map_marks: std::collections::BTreeMap<String, Vec<crate::race::Mark>>,
    /// The numbers each resource put on the map (`map.numbers`).
    map_numbers: crate::map_numbers::Wanted,
    /// The ground markers each resource asked for (`marker.set`).
    markers: crate::world_markers::Wanted,
    /// The lights each resource keeps (`light.set`).
    lights: crate::script_lights::Lights,
    /// The organizers the race resource asked for (`race.organizers`).
    race_organizers: Vec<crate::race_organizers::Want>,
    /// The words of the game's interaction on each organizer
    /// (`race.organizer_prompt`), and the organizer (from 1) whose
    /// interaction was pressed since the script last looked.
    race_organizer_words: Option<String>,
    race_organizer_pressed: Option<usize>,
    race_organizer_states: Vec<&'static str>,
    /// The people each other resource placed (`peds.place`), by resource
    /// name, and when each last changed them.
    placed_peds: BTreeMap<String, Vec<crate::race_organizers::Want>>,
    /// The look of each person a resource placed, in its order (`peds.presets`).
    placed_looks: BTreeMap<String, Vec<Option<u32>>>,
    /// How each of them is doing (`peds.states`).
    placed_states: BTreeMap<String, Vec<crate::race_organizers::PlacedState>>,
    /// The clothes of each person a resource placed, in its order (`items`).
    placed_clothes: BTreeMap<String, Vec<Option<crate::outfit::Look>>>,
    placed_dressed: BTreeMap<String, std::time::Instant>,
    placed_changed: BTreeMap<String, std::time::Instant>,
    /// `race.seat` and `race.ghost` since the last frame.
    race_seat: Option<Option<u32>>,
    race_ghost: Option<bool>,
    /// `race.ghost_only` since the last frame: Some(None) clears it.
    race_ghost_only: Option<Option<Vec<u32>>>,
    race_hold: Option<bool>,
    /// `seat.put`'s request, and whether the race had the player's seat
    /// (`race.seat`) as of the last frame.
    seat: crate::seat::Put,
    race_seated: bool,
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
    /// `ped.set`: what each resource asks of the player's own character,
    /// until it gives it back or stops.
    ped_asks: crate::ped_flags::Asks,
    /// The running resources' own commands, with the resource each is from,
    /// for `commands()`.
    commands: Vec<(sixm_script::CommandInfo, String)>,
    /// What the server's scripts keep on players, as far as this game may see.
    player_data: crate::player_data::Known,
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
        self.blocked.remove(owner);
        self.block_claims.remove(owner);
        self.route_text(None);
        self.retyped(before);
    }

    /// What a resource whose start failed may still hold: a script can ask
    /// for input, map marks, labels, people, the respawn hold or a wanted cap before a later
    /// load fails, and with no running VM stop() never releases them.
    fn release_failed_start(&mut self, owner: &str) {
        self.release_input(owner);
        end_route(owner);
        self.map_marks.remove(owner);
        self.map_numbers.release(owner);
        crate::map_icons::release(owner);
        self.release_peds(owner);

        crate::labels::release(owner);

        self.markers.release(owner);
        self.lights.release(owner);
        crate::combat::release_hold(owner);
        crate::combat::release_wanted_cap(owner);
        crate::outfit::script_release(owner);
        self.seat.forget(owner);
        self.fades.release(owner);
        self.ped_asks.forget(owner);
        self.fx.release(owner);
    }

    /// Whether the race has the player's seat: a `race.seat` this frame, or
    /// the last frame's, unless this frame's forgets it. `seat.put` is
    /// refused then, and what it kept is dropped.
    fn race_holds(&self) -> bool {
        self.race_seat.map_or(self.race_seated, |car| car.is_some())
    }

    /// The people `owner` placed are no longer asked for; the next turn
    /// takes them away.
    fn release_peds(&mut self, owner: &str) {
        self.placed_peds.remove(owner);
        self.placed_changed.remove(owner);
        self.placed_clothes.remove(owner);
        self.placed_dressed.remove(owner);
        self.placed_states.remove(owner);
    }

    /// How many people the resources other than `owner` ask for.
    fn peds_placed_besides(&self, owner: &str) -> usize {
        self.placed_peds.iter().filter(|(o, _)| o.as_str() != owner).map(|(_, l)| l.len()).sum()
    }

    /// How many of the game's 64 the race's own list may use: what the
    /// resources' people leave.
    fn race_room(&self) -> usize {
        crate::race_organizers::MOST.saturating_sub(self.peds_placed_besides(""))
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
    let (hide_shared, owner) = (shared.clone(), vm.name().to_owned());
    vm.function("input", "hide_pad", move |_, (name, on): (String, bool)| {
        let bit = pad_button(&name).ok_or_else(|| mlua::Error::runtime(format!("no pad button `{name}`")))?;
        let mut s = hide_shared.borrow_mut();
        let hidden = s.pad_hidden.entry(owner.clone()).or_insert(0);
        if on { *hidden |= bit } else { *hidden &= !bit }
        if *hidden == 0 {
            s.pad_hidden.remove(&owner);
        }
        Ok(())
    })?;
    let (shared, owner) = (shared.clone(), vm.name().to_owned());
    vm.function("input", "block", move |_, (name, on, claim): (Value, bool, Option<String>)| {
        use crate::control_actions as control;
        let action = match name {
            Value::String(name) => name.to_str().ok().and_then(|n| control::action(&n)),
            Value::Integer(n) => control::hash(n as f64),
            Value::Number(n) => control::hash(n),
            _ => None,
        }.ok_or_else(|| mlua::Error::runtime("expected an INPUT_* name or a non-zero 32-bit action hash"))?;
        let claim = claim.unwrap_or_default();
        if claim.len() > 32 {
            return Err(mlua::Error::runtime("a claim name is at most 32 bytes"));
        }
        let mut s = shared.borrow_mut();
        let has = |s: &Shared| s.block_claims.get(&owner).and_then(|a| a.get(&action)).is_some_and(|c| c.contains(&claim));
        if on == has(&s) {
            // This claim already holds it, or never did: nothing changes.
            return Ok(false);
        }
        let claims_held = s.block_claims.get(&owner).map_or(0, |a| a.values().map(|c| c.len()).sum::<usize>());
        if on && claims_held >= control::CLAIMS_PER_RESOURCE {
            return Err(mlua::Error::runtime("too many block claims for this resource"));
        }
        if on && !s.blocked.get(&owner).is_some_and(|held| held.contains(&action)) {
            if s.blocked.get(&owner).is_some_and(|held| held.len() >= control::PER_RESOURCE) {
                return Err(mlua::Error::runtime("too many blocked controls for this resource"));
            }
            if !s.blocked.values().any(|held| held.contains(&action))
                && blocked_actions(&s).len() >= control::ALL
            {
                return Err(mlua::Error::runtime("too many blocked controls across resources"));
            }
        }
        let actions = s.block_claims.entry(owner.clone()).or_default();
        let claims = actions.entry(action).or_default();
        if on { claims.insert(claim); } else { claims.remove(&claim); }
        let last_gone = claims.is_empty();
        if last_gone {
            actions.remove(&action);
            if actions.is_empty() {
                s.block_claims.remove(&owner);
            }
        }
        let held = s.blocked.entry(owner.clone()).or_default();
        if on { held.insert(action); } else if last_gone { held.remove(&action); }
        if held.is_empty() {
            s.blocked.remove(&owner);
        }
        // This claim took the block, or gave it up.
        Ok(true)
    })?;
    Ok(())
}

/// What Ctrl+V types: Windows sends it as this character.
const CTRL_V: char = '\u{16}';

/// What was typed for a script's box, with each Ctrl+V made the clipboard's
/// text. The clipboard is read for that key and at no other time: a script
/// has no way to ask for it.
fn with_paste(typed: String, clipboard: impl Fn() -> Option<String>) -> String {
    if !typed.contains(CTRL_V) {
        return typed;
    }
    typed.replace(CTRL_V, &clipboard().unwrap_or_default())
}

#[test]
fn ctrl_v_types_the_clipboard_and_nothing_else_reads_it() {
    let unread = || -> Option<String> { panic!("the clipboard was read without Ctrl+V") };
    assert_eq!(with_paste("hello\r".into(), unread), "hello\r");
    assert_eq!(with_paste(String::new(), unread), "");
    let clip = |text: &'static str| move || Some(text.to_owned());
    assert_eq!(with_paste("a\u{16}b".into(), clip("é ok")), "aé okb", "in its place");
    assert_eq!(with_paste("\u{16}\u{16}".into(), clip("x")), "xx", "twice");
    assert_eq!(with_paste("a\u{16}".into(), || None), "a", "no text there");
}

/// Register a PNG declared in this resource's files. Returns a sprite for
/// map.marks, or nil and a reason so the caller can use a built-in sprite.
fn map_icon(vm: &Vm, files: std::collections::BTreeMap<String, String>, supported: bool) -> Result<(), String> {
    let owner = vm.name().to_owned();
    vm.function("map", "icon", move |_, (name, path): (String, Option<String>)| {
        use base64::Engine as _;
        let Some(path) = path else {
            crate::map_icons::remove(&owner, &name);
            return Ok((None, None));
        };
        if !supported { return Ok((None, Some("map icons are unavailable".to_owned()))); }
        if !path.to_ascii_lowercase().ends_with(".png") || path.contains("..") || path.contains(':') || path.starts_with('/') || path.contains('\\') {
            return Ok((None, Some("use a declared resource PNG path".to_owned())));
        }
        let Some(data) = files.get(&path) else { return Ok((None, Some("PNG is not in this resource's files".to_owned()))); };
        if data.len() > 409_600 { return Ok((None, Some("PNG exceeds 300 KiB".to_owned()))); }
        let bytes = match base64::engine::general_purpose::STANDARD.decode(data) {
            Ok(bytes) => bytes,
            Err(_) => return Ok((None, Some("invalid PNG encoding".to_owned()))),
        };
        match crate::map_icons::set(&owner, &name, &bytes) {
            Ok(sprite) => Ok((Some(sprite), None)),
            Err(why) => Ok((None, Some(why))),
        }
    })
}

/// `map.marks(list)`: this resource's marks on the map, a list of
/// `{x, y, z, kind, label?}` as `race.marks` takes them (`next` and `finish`
/// also stand as the game's checkpoint beam). Nil or an empty list takes them
/// off. All resources share [`crate::race::MAX_MARKS`] (100). True when this build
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

/// `map.numbers(list, options)`: this resource's numbers on the map
/// ([`crate::map_numbers`]), in place of the last list. Nil or an empty list
/// takes them off. False when this build can't draw them.
fn map_numbers(vm: &Vm, shared: &Rc<RefCell<Shared>>, supported: bool) -> Result<(), String> {
    let (shared, owner) = (shared.clone(), vm.name().to_owned());
    vm.function("map", "numbers", move |_, (list, options): (Option<Table>, Option<Table>)| {
        let asked = crate::map_numbers::parse(list, options)?;
        if supported {
            shared.borrow_mut().map_numbers.set(&owner, asked);
        }
        Ok(supported)
    })
}

/// `peds.place(list)` and `peds.clear()`: standing people for this resource,
/// as the race has for its organizers. `list` is up to
/// [`PER_RESOURCE`](crate::race_organizers::PER_RESOURCE) of
/// `{x, y, z, heading?, model}` (a hex hash); it replaces the last list, and
/// the same list again does nothing. Each game makes its own people within
/// 120 m of its player. Returns true, or false and why: the build cannot
/// make them, the game's 64 are used up by the race and other resources, or
/// the list changed less than a second ago. `peds.clear()` takes them all
/// away, and is never refused.
fn placed_peds(vm: &Vm, shared: &Rc<RefCell<Shared>>, supported: bool) -> Result<(), String> {
    use crate::race_organizers as org;
    let (place_shared, owner) = (shared.clone(), vm.name().to_owned());
    vm.function("peds", "place", move |_, list: Table| {
        let want = org::parse_placed(&list)?;
        let clothes = placed_clothes(&list)?;
        if !supported {
            return Ok((false, Some("this build cannot place people")));
        }
        let mut sh = place_shared.borrow_mut();
        let now = std::time::Instant::now();
        let same = |old: &Vec<org::Want>| org::same_people(old, &want);
        if sh.placed_peds.get(&owner).map_or(want.is_empty(), same) {
            // Facing another way: turned where they stand, as often as asked.
            if let Some(old) = sh.placed_peds.get_mut(&owner) {
                *old = want;
            }
            // The same people: only what they wear may have changed. They
            // are dressed again, not made again, a few times a second at most.
            if sh.placed_clothes.get(&owner).map_or(true, |old| *old == clothes) {
                return Ok((true, None));
            }
            if sh.placed_dressed.get(&owner).is_some_and(|at| now.saturating_duration_since(*at) < org::DRESS_EVERY) {
                return Ok((false, Some("dressed less than a quarter of a second ago")));
            }
            sh.placed_dressed.insert(owner.clone(), now);
            sh.placed_clothes.insert(owner.clone(), clothes);
            return Ok((true, None));
        }
        if !org::fits(sh.race_organizers.len(), sh.peds_placed_besides(&owner), want.len()) {
            return Ok((
                false,
                Some("the game's 64 people are used up by the race and other resources"),
            ));
        }
        if !org::may_change(sh.placed_changed.get(&owner).copied(), now) {
            return Ok((false, Some("changed less than a second ago")));
        }
        sh.placed_changed.insert(owner.clone(), now);
        // What is known is of the people before.
        sh.placed_states.remove(&owner);
        if want.is_empty() {
            sh.placed_peds.remove(&owner);
            sh.placed_clothes.remove(&owner);
        } else {
            sh.placed_peds.insert(owner.clone(), want);
            sh.placed_clothes.insert(owner.clone(), clothes);
        }
        Ok((true, None))
    })?;
    let (looks_shared, owner) = (shared.clone(), vm.name().to_owned());
    vm.function("peds", "presets", move |lua, ()| {
        let t = lua.create_table()?;
        if let Some(looks) = looks_shared.borrow().placed_looks.get(&owner) {
            for (i, look) in looks.iter().enumerate() {
                match look {
                    Some(key) => t.raw_set(i + 1, format!("{key:08x}"))?,
                    None => t.raw_set(i + 1, false)?,
                }
            }
        }
        Ok(t)
    })?;
    let (states_shared, owner) = (shared.clone(), vm.name().to_owned());
    vm.function("peds", "states", move |lua, ()| {
        let (states, missing) = (lua.create_table()?, lua.create_table()?);
        let sh = states_shared.borrow();
        // Those just asked for have no state before the next frame.
        let asked = sh.placed_peds.get(&owner).map_or(0, Vec::len);
        let known = sh.placed_states.get(&owner).map(Vec::as_slice).unwrap_or(&[]);
        for i in 0..asked {
            let (state, unknown) = match known.get(i) {
                Some(org::PlacedState::Here) => ("here", None),
                Some(org::PlacedState::Failed(look)) => ("failed", look.as_ref().map(|l| &l.unknown)),
                Some(org::PlacedState::Waiting) | None => ("waiting", None),
            };
            states.raw_set(i + 1, state)?;
            match unknown {
                Some(u) => missing.raw_set(i + 1, u.iter().map(|p| format!("{p:08x}")).collect::<Vec<_>>())?,
                None => missing.raw_set(i + 1, false)?,
            }
        }
        Ok((states, missing))
    })?;
    let (shared, owner) = (shared.clone(), vm.name().to_owned());
    vm.function("peds", "clear", move |_, ()| {
        let mut sh = shared.borrow_mut();
        sh.placed_peds.remove(&owner);
        sh.placed_clothes.remove(&owner);
        Ok(true)
    })
}

/// The clothes of each person in a `peds.place` list, in its order: none for
/// a person without `items`. Checked as `skin.outfit` checks a look.
fn placed_clothes(list: &Table) -> mlua::Result<Vec<Option<crate::outfit::Look>>> {
    let mut out = Vec::new();
    for person in list.sequence_values::<Table>() {
        let person = person?;
        if matches!(person.get::<Value>("items")?, Value::Nil) {
            out.push(None);
            continue;
        }
        let (items, variants) = look_of(&person).map_err(|why| mlua::Error::runtime(why.replace("skin.outfit", "peds.place")))?;
        let look = crate::outfit::Look::asked(items, variants)
            .map_err(|why| mlua::Error::runtime(format!("peds.place: {why}")))?;
        out.push(Some(look));
        if out.len() > crate::race_organizers::PER_RESOURCE {
            break;
        }
    }
    Ok(out)
}

/// A label's id as a script gave it: a string, or a whole number.
fn label_id<R>(
    id: &Value,
    then: impl FnOnce(crate::labels::IdRef) -> mlua::Result<R>,
) -> mlua::Result<R> {
    use crate::labels::IdRef;
    match id {
        Value::String(s) => {
            let text = s.to_str()?;
            then(IdRef::Text(&text))
        }
        Value::Integer(n) => then(IdRef::Number(i64::from(*n))),
        // A whole number the script wrote as a float, within what a float keeps exactly.
        Value::Number(n) if n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_992.0 => {
            then(IdRef::Number(*n as i64))
        }
        _ => Err(mlua::Error::runtime(
            "label: an id is a string or a whole number",
        )),
    }
}

/// `label.set(id, {x, y, z, text, range?})` and `label.clear(id)`: text this
/// resource has at a place in the world, drawn by the nameplates' painter
/// after the names, nearest first, while the player is within `range`
/// metres (10 by default, 50 at most). Setting an id to the values it has
/// does nothing. Up to 32 for a resource and 128 in all. They go when the
/// resource stops or fails to start, and when the player leaves.
fn label_calls(vm: &Vm) -> Result<(), String> {
    let owner = vm.name().to_owned();
    vm.function("label", "set", move |_, (id, spec): (Value, Table)| {
        let coord = |k: &str| spec.get::<f32>(k);
        let at = [coord("x")?, coord("y")?, coord("z")?];
        let text: mlua::String = spec.get("text")?;
        let text = text.to_str()?;
        let range: Option<f32> = spec.get("range")?;
        let colour = spec.get::<Option<Table>>("colour")?.or(spec.get::<Option<Table>>("color")?);
        let colour = colour.map(|c| -> mlua::Result<[u8; 3]> {
            let read = |i| {
                let n = c.get::<f32>(i)?;
                if !(0.0..=255.0).contains(&n) {
                    return Err(mlua::Error::runtime("label.set: colour components are 0 to 255"));
                }
                Ok(n.round() as u8)
            };
            Ok([read(1)?, read(2)?, read(3)?])
        }).transpose()?;
        let style = crate::labels::Style {
            colour,
            size: spec.get::<Option<f32>>("size")?.unwrap_or(1.0),
            height: spec.get::<Option<f32>>("height")?.unwrap_or(0.0),
        };
        label_id(&id, |id| {
            crate::labels::set(&owner, id, at, &text, range, style).map_err(mlua::Error::runtime)
        })
    })?;
    let owner = vm.name().to_owned();
    vm.function("label", "clear", move |_, id: Value| {
        label_id(&id, |id| Ok(crate::labels::clear(&owner, id)))
    })
}

/// What `marker.set` has already read out of the strings a script passes it.
/// A script calls it with the same few strings (an id, a kind, a colour) every
/// frame, and Lua keeps one copy of each, so the same string seen again is
/// found by its address, and reading its bytes (which costs the heap a small
/// allocation each time) is skipped. A row holds its string, so the address
/// cannot be given to another string meanwhile.
struct Seen<T> {
    rows: Vec<(mlua::String, T)>,
    most: usize,
    next: usize,
}

impl<T: Clone> Seen<T> {
    fn new(most: usize) -> Self {
        Self {
            rows: Vec::with_capacity(most),
            most,
            next: 0,
        }
    }
    fn find(&self, s: &mlua::String) -> Option<&T> {
        let at = s.to_pointer();
        self.rows
            .iter()
            .find(|(r, _)| r.to_pointer() == at)
            .map(|(_, v)| v)
    }
    /// Keeps `s` and what it means; the oldest row goes when all are in use.
    fn keep(&mut self, s: mlua::String, v: T) -> &T {
        let at = if self.rows.len() < self.most {
            self.rows.push((s, v));
            self.rows.len() - 1
        } else {
            let at = self.next;
            self.next = (self.next + 1) % self.most;
            self.rows[at] = (s, v);
            at
        };
        &self.rows[at].1
    }
}

/// The marker ids a script has used, and the words (`kind`, `colour`).
/// Each is borrowed only while no script runs: reading a table can run its
/// `__index`, which may call `marker.set` again.
struct MarkerWords {
    ids: RefCell<Seen<crate::world_markers::Id>>,
    kinds: RefCell<Seen<crate::world_markers::Shape>>,
    colours: RefCell<Seen<crate::world_markers::Colour>>,
}

/// Runs `f` with the marker id a script gave: a text of 1 to 32 bytes or a
/// whole number.
fn with_marker_id<R>(
    call: &str,
    id: &Value,
    seen: &RefCell<Seen<crate::world_markers::Id>>,
    f: impl FnOnce(crate::world_markers::IdRef) -> mlua::Result<R>,
) -> mlua::Result<R> {
    use crate::world_markers::{ID_LEN, Id, IdRef, whole};
    let bad = || {
        mlua::Error::runtime(format!(
            "{call}: id is a text of 1 to {ID_LEN} bytes or a whole number"
        ))
    };
    match id {
        Value::String(s) => {
            let mut seen = seen.borrow_mut();
            if let Some(id) = seen.find(s) {
                return f(id.by_ref());
            }
            let text = s.to_str().map_err(|_| bad())?;
            if text.is_empty() || text.len() > ID_LEN {
                return Err(bad());
            }
            let id = Id::Name(text.as_ref().into());
            drop(text);
            f(seen.keep(s.clone(), id).by_ref())
        }
        Value::Integer(n) => f(IdRef::Num(*n as i64)),
        Value::Number(n) => f(IdRef::Num(whole(*n).ok_or_else(bad)?)),
        _ => Err(bad()),
    }
}

/// A word from a script's table (`kind`, `colour`): absent is `none`, and
/// anything but one of the words `parse` knows is refused.
fn marker_word<T: Clone + Copy>(
    t: &Table,
    key: &str,
    seen: &RefCell<Seen<T>>,
    parse: fn(&str) -> Option<T>,
    none: T,
    words: &str,
) -> mlua::Result<T> {
    let bad = || mlua::Error::runtime(format!("marker.set: {key} is {words}"));
    match t.get::<Value>(key)? {
        Value::Nil => Ok(none),
        Value::String(s) => {
            if let Some(word) = seen.borrow().find(&s) {
                return Ok(*word);
            }
            let word = s.to_str().ok().and_then(|w| parse(&w)).ok_or_else(bad)?;
            Ok(*seen.borrow_mut().keep(s, word))
        }
        _ => Err(bad()),
    }
}

/// `marker.set(id, {x, y, z, kind?, colour?, scale?})` and `marker.clear(id)`:
/// a ground marker this resource keeps at a place, drawn on this player's game
/// only. `id` is a text or a whole number, this resource's own; `kind` is
/// `"cylinder"` (the default) or `"chevron"`, `colour` one of `"red"` (the
/// default), `"blue"`, `"green"`, `"yellow"` or `"white"`, `scale` from 0.1
/// to 10 (default 1). Setting an id again with the same values does nothing,
/// so a script may call it every frame. A marker stands only while the player
/// is near, and not over the game's map or menus; it goes when the resource
/// stops. `set` is true when the marker is kept, false when this build cannot
/// draw them (nothing is kept), and raises for a bad argument or past 32 for
/// this resource or 128 in all.
fn ground_markers(vm: &Vm, shared: &Rc<RefCell<Shared>>, supported: bool) -> Result<(), String> {
    use crate::world_markers::{Colour, PER_RESOURCE, Shape, Spec};
    // The words this resource has used: at most its ids, and a few of each.
    let words = Rc::new(MarkerWords {
        ids: RefCell::new(Seen::new(PER_RESOURCE)),
        kinds: RefCell::new(Seen::new(4)),
        colours: RefCell::new(Seen::new(8)),
    });
    let (shared_set, owner, words_set) = (shared.clone(), vm.name().to_owned(), words.clone());
    vm.function("marker", "set", move |_, (id, t): (Value, Table)| {
        let num = |key: &str| -> mlua::Result<f64> {
            t.get::<Option<f64>>(key)?
                .ok_or_else(|| mlua::Error::runtime("marker.set: x, y and z are numbers"))
        };
        let at = [num("x")?, num("y")?, num("z")?];
        let shape = marker_word(
            &t,
            "kind",
            &words_set.kinds,
            Shape::parse,
            Shape::Cylinder,
            "\"cylinder\", \"chevron\" or \"pink_cylinder\"",
        )?;
        let colour_key = if !matches!(t.get::<Value>("colour")?, Value::Nil) { "colour" } else { "color" };
        let colour = marker_word(
            &t,
            colour_key,
            &words_set.colours,
            Colour::parse,
            Colour::Red,
            "a colour name (letters, digits and underscores)",
        )?;
        let scale = t.get::<Option<f64>>("scale")?.unwrap_or(1.0);
        let rotation = [
            t.get::<Option<f64>>("rx")?.unwrap_or(0.0),
            t.get::<Option<f64>>("ry")?.unwrap_or(0.0),
            t.get::<Option<f64>>("rz")?.unwrap_or(0.0),
        ];
        let alpha = t.get::<Option<f64>>("alpha")?.unwrap_or(1.0);
        let spec = Spec::new(at, shape, colour, scale)
            .and_then(|s| s.styling(rotation, alpha)).map_err(mlua::Error::runtime)?;
        with_marker_id("marker.set", &id, &words_set.ids, |id| {
            if !supported {
                return Ok(false);
            }
            let kept = shared_set.borrow_mut().markers.set(&owner, id, spec);
            kept.map(|_| true).map_err(mlua::Error::runtime)
        })
    })?;
    let (shared, owner) = (shared.clone(), vm.name().to_owned());
    vm.function("marker", "clear", move |_, id: Value| {
        with_marker_id("marker.clear", &id, &words.ids, |id| {
            Ok(shared.borrow_mut().markers.clear(&owner, id))
        })
    })
}

/// A light's id as a script gave it: a string, or a whole number.
fn light_id<R>(
    id: &Value,
    then: impl FnOnce(crate::labels::IdRef) -> mlua::Result<R>,
) -> mlua::Result<R> {
    use crate::labels::{IdRef, MAX_ID_BYTES};
    let bad = || {
        mlua::Error::runtime(format!(
            "light: an id is a string of 1 to {MAX_ID_BYTES} bytes or a whole number"
        ))
    };
    match id {
        Value::String(s) => {
            let text = s.to_str()?;
            if text.is_empty() || text.len() > MAX_ID_BYTES {
                return Err(bad());
            }
            then(IdRef::Text(&text))
        }
        Value::Integer(n) => then(IdRef::Number(i64::from(*n))),
        Value::Number(n) => then(IdRef::Number(
            crate::world_markers::whole(*n).ok_or_else(bad)?,
        )),
        _ => Err(bad()),
    }
}

/// A number from a script's table: absent is `none` (None when there is no
/// default, so the caller says it is missing), anything else but a number is
/// refused.
fn light_number(t: &Table, key: &str, what: &str, none: Option<f32>) -> mlua::Result<f32> {
    match t.get::<Value>(key)? {
        Value::Integer(n) => Ok(n as f32),
        Value::Number(n) => Ok(n as f32),
        Value::Nil => {
            none.ok_or_else(|| mlua::Error::runtime(format!("light.set: {what} is missing")))
        }
        _ => Err(mlua::Error::runtime(format!(
            "light.set: {what} is a number"
        ))),
    }
}

/// What a `light.set` table asks for. A place is `{x, y, z}`; a point on a car
/// is `{car, offset = {x, y, z}}` and a bone of it `{car, bone}`; either way
/// `colour = {r, g, b}` (0 to 255) is needed, `range` and `intensity` not.
fn light_spot(t: &Table) -> mlua::Result<crate::script_lights::Spot> {
    use crate::script_lights::{Anchor, DEFAULT_INTENSITY, DEFAULT_RANGE, Spot};
    let err = |why: &str| mlua::Error::runtime(format!("light.set: {why}"));
    let xyz = |t: &Table, what: &str| -> mlua::Result<[f32; 3]> {
        let part = |k: &str| light_number(t, k, &format!("{what}{k}"), None);
        Ok([part("x")?, part("y")?, part("z")?])
    };
    let (car, offset, bone) = (
        t.get::<Value>("car")?,
        t.get::<Value>("offset")?,
        t.get::<Value>("bone")?,
    );
    let anchor = if matches!(car, Value::Nil) {
        if !matches!(offset, Value::Nil) || !matches!(bone, Value::Nil) {
            return Err(err("offset and bone need a car"));
        }
        Anchor::Place(xyz(t, "")?)
    } else {
        let car = match car {
            Value::Integer(n) => u32::try_from(n).ok(),
            Value::Number(n) => crate::world_markers::whole(n).and_then(|n| u32::try_from(n).ok()),
            _ => None,
        }
        .ok_or_else(|| err("car is a shared car's id"))?;
        if ["x", "y", "z"]
            .iter()
            .any(|k| !matches!(t.get::<Value>(*k), Ok(Value::Nil)))
        {
            return Err(err(
                "a light is at a place (x, y, z) or on a car (car with offset or bone), not both",
            ));
        }
        match (offset, bone) {
            (Value::Table(o), Value::Nil) => Anchor::Offset {
                car,
                at: xyz(&o, "offset ")?,
            },
            (Value::Nil, Value::String(name)) => {
                let name = name.to_str().map_err(|_| err("bone is a name"))?;
                Anchor::Bone {
                    car,
                    bone: crate::script_markers::joaat(&name) as i32,
                }
            }
            (Value::Nil, Value::Nil) => {
                return Err(err("a light on a car needs an offset or a bone"));
            }
            (Value::Nil, _) => return Err(err("bone is a name")),
            (_, Value::Nil) => return Err(err("offset is {x, y, z}")),
            _ => return Err(err("a light on a car has an offset or a bone, not both")),
        }
    };
    let colour = match (t.get::<Value>("colour")?, t.get::<Value>("color")?) {
        (Value::Table(c), _) | (Value::Nil, Value::Table(c)) => c,
        (Value::Nil, Value::Nil) => return Err(err("colour is missing: {r, g, b}, each 0 to 255")),
        _ => return Err(err("colour is {r, g, b}, each 0 to 255")),
    };
    let mut rgb = [0u8; 3];
    for (i, part) in rgb.iter_mut().enumerate() {
        *part = colour_part(&colour, i + 1)?
            .ok_or_else(|| err("colour is {r, g, b}, each 0 to 255"))?;
    }
    let range = light_number(t, "range", "range", Some(DEFAULT_RANGE))?;
    let intensity = light_number(t, "intensity", "intensity", Some(DEFAULT_INTENSITY))?;
    Spot::new(anchor, rgb, range, intensity).map_err(mlua::Error::runtime)
}

/// One colour component: a whole number from 0 to 255.
fn colour_part(c: &Table, i: usize) -> mlua::Result<Option<u8>> {
    let n = match c.get::<Value>(i)? {
        Value::Integer(n) => n as f64,
        Value::Number(n) => n,
        _ => return Ok(None),
    };
    Ok((n.fract() == 0.0 && (0.0..=255.0).contains(&n)).then_some(n as u8))
}

/// `light.set(id, spot)` and `light.clear(id)`: a light this resource keeps at
/// a point on a car or at a place, drawn every frame by this player's game
/// only (see [`crate::script_lights`]). Setting an id again with the same values
/// does nothing, so a script may call it every frame. `set` is true when the
/// light is kept, false when this build cannot draw lights (nothing is kept),
/// and raises for a bad argument or past 128 for this resource or 256 in all.
/// A light on a car that is not here, or has no such bone, is not drawn until
/// it is. All go when the resource stops or fails to start.
fn light_calls(vm: &Vm, shared: &Rc<RefCell<Shared>>, supported: bool) -> Result<(), String> {
    let (set, owner) = (shared.clone(), vm.name().to_owned());
    vm.function("light", "set", move |_, (id, t): (Value, Table)| {
        let spot = light_spot(&t)?;
        light_id(&id, |id| {
            if !supported {
                return Ok(false);
            }
            let kept = set.borrow_mut().lights.set(&owner, id, spot);
            kept.map(|()| true).map_err(mlua::Error::runtime)
        })
    })?;
    let (shared, owner) = (shared.clone(), vm.name().to_owned());
    vm.function("light", "clear", move |_, id: Value| {
        light_id(&id, |id| Ok(shared.borrow_mut().lights.clear(&owner, id)))
    })
}
/// `screen.fade`'s numbers: how dark (0 clear to 1 black) and how long.
fn fade_args(to: f64, ms: f64) -> Result<(f32, f64), String> {
    use crate::ui::fade::MAX_MS;
    if !to.is_finite() || !(0.0..=1.0).contains(&to) {
        return Err("screen.fade: `to` is a number from 0 (clear) to 1 (black)".into());
    }
    if !ms.is_finite() || !(0.0..=MAX_MS).contains(&ms) {
        return Err(format!("screen.fade: `ms` is a number from 0 to {MAX_MS}"));
    }
    Ok((to as f32, ms))
}

/// `screen.fade(to, ms)`: this resource's cover over the screen, from where
/// it is now to `to` (0 clear, 1 black) over `ms` milliseconds (0 to 10000).
/// Drawn by sixm, not the game's fade, so the game and other players carry
/// on behind it; menus and the console draw over it. True when this build
/// can draw it; false: egui is not drawing, nothing is asked. Asking again
/// for the same `to` changes nothing, so it is safe every frame. It goes when
/// the resource stops, fails to start or the player leaves the server, and a
/// black screen not asked clear lifts itself after a minute.
fn screen_fade(
    vm: &Vm,
    shared: &Rc<RefCell<Shared>>,
    now: Rc<dyn Fn() -> f64>,
    can_draw: fn() -> bool,
    shown: fn() -> bool,
) -> Result<(), String> {
    // `screen.faded()`: this resource's own cover as it is drawn now, how
    // dark (0 to 1) and where it is going. Nothing while nothing is drawn:
    // before the first frame, or once drawing failed.
    let (faded, owner, clock) = (shared.clone(), vm.name().to_owned(), now.clone());
    vm.function("screen", "faded", move |_, ()| {
        Ok(if shown() { faded.borrow().fades.state(&owner, clock()) } else { (0.0, 0.0) })
    })?;
    let (shared, owner) = (shared.clone(), vm.name().to_owned());
    vm.function("screen", "fade", move |_, (to, ms): (f64, f64)| {
        let (to, ms) = fade_args(to, ms).map_err(mlua::Error::runtime)?;
        if !can_draw() {
            return Ok(false);
        }
        let mut s = shared.borrow_mut();
        let epoch = s.start_epoch;
        s.fades.ask(&owner, to, ms, now(), epoch);
        Ok(true)
    })
}

/// The hash `screen.effect` was given: a name, hashed the way the game does,
/// or the hash as a number.
fn effect_arg(v: &Value) -> Result<u32, String> {
    let bad = || "screen.effect: the effect is a name or a hash".to_string();
    match v {
        Value::String(name) => Ok(crate::script_markers::joaat(&name.to_str().map_err(|_| bad())?)),
        Value::Integer(n) => u32::try_from(*n).map_err(|_| bad()),
        Value::Number(n) if n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(n) => Ok(*n as u32),
        _ => Err(bad()),
    }
}

/// `screen.filter`'s numbers: how strong (0 to 1, 1 when not given) and how
/// long the change takes (0 to 10000 ms, at once when not given).
fn filter_args(strength: Option<f64>, ms: Option<f64>) -> Result<(f32, u32), String> {
    let strength = strength.unwrap_or(1.0);
    if !strength.is_finite() || !(0.0..=1.0).contains(&strength) {
        return Err("screen.filter: `strength` is a number from 0 to 1".into());
    }
    let ms = ms.unwrap_or(0.0);
    if !ms.is_finite() || !(0.0..=crate::screen_fx::MAX_MS).contains(&ms) {
        return Err(format!("screen.filter: `ms` is a number from 0 to {}", crate::screen_fx::MAX_MS));
    }
    Ok((strength as f32, ms as u32))
}

/// `screen.effect(name)`, `screen.effect_stop(name?)` and
/// `screen.filter(name?, {strength?, ms?})`: the game's screen effects and
/// colour filters (see [`crate::screen_fx`]). `effect` and `filter` give true,
/// or false and why: "no native" (this game build has no such calls),
/// "unknown" (not a name seen working in the game) or "too many" (eight
/// effects held already). Asking again for what is held changes nothing, so
/// all are safe every frame. What a resource asked for ends when it stops,
/// fails to start or the player leaves the server.
fn screen_effects(vm: &Vm, shared: &Rc<RefCell<Shared>>, supported: bool) -> Result<(), String> {
    use crate::screen_fx::{self, Refused};
    let (s, owner) = (shared.clone(), vm.name().to_owned());
    vm.function("screen", "effect", move |_, name: Value| {
        let hash = effect_arg(&name).map_err(mlua::Error::runtime)?;
        if !supported {
            return Ok((false, Some("no native")));
        }
        let mut s = s.borrow_mut();
        let epoch = s.start_epoch;
        Ok(match s.fx.effect(&owner, hash, epoch) {
            Ok(()) => (true, None),
            Err(why) => (false, Some(Refused::why(why))),
        })
    })?;
    let (s, owner) = (shared.clone(), vm.name().to_owned());
    vm.function("screen", "effect_stop", move |_, name: Option<Value>| {
        let hash = name.map(|n| effect_arg(&n)).transpose().map_err(mlua::Error::runtime)?;
        s.borrow_mut().fx.effect_stop(&owner, hash);
        Ok(())
    })?;
    let (s, owner) = (shared.clone(), vm.name().to_owned());
    vm.function("screen", "filter", move |_, (name, opts): (Option<String>, Option<Table>)| {
        let Some(name) = name else {
            s.borrow_mut().fx.filter_release(&owner);
            return Ok((true, None));
        };
        let (strength, ms) = match &opts {
            Some(t) => filter_args(t.get("strength")?, t.get("ms")?),
            None => filter_args(None, None),
        }
        .map_err(mlua::Error::runtime)?;
        if !supported {
            return Ok((false, Some("no native")));
        }
        let Ok(hash) = screen_fx::filter_hash(&name) else {
            return Ok((false, Some(Refused::Unknown.why())));
        };
        let mut s = s.borrow_mut();
        let epoch = s.start_epoch;
        s.fx.filter(&owner, screen_fx::Shown { hash, strength, ms }, epoch);
        Ok((true, None))
    })
}

/// The most `health.set` takes before the ped's own maximum caps it.
const HEALTH_LIMIT: f64 = 100_000.0;
/// The farthest from the origin on any axis `health.revive` takes a point.
const REVIVE_RANGE: f64 = 100_000.0;
/// The most ammo `ammo.fill` takes; the game cuts it to the weapon's own limit.
const AMMO_MOST: i64 = 9999;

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

/// A map part's key: the game keys them by the 64-bit hash of the part's
/// name (the same MurmurHash3 as game pictures), so a name is hashed and 16
/// hex digits are taken as the key itself.
fn map_part(what: &str, name: &str) -> Result<u64, String> {
    let hex = name.strip_prefix("0x").unwrap_or(name);
    if hex.len() == 16 && hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return u64::from_str_radix(hex, 16).map_err(|e| format!("{what}: {e}"));
    }
    if name.is_empty() || name.len() > 128 || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
        return Err(format!("{what}: not a map part name or 16 hex digits"));
    }
    Ok(crate::game_picture::key_for(name))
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

/// A hash a script gives: a whole number from 1, or hex text (`"0x"` first or
/// not) of up to 8 digits.
fn hash_of(v: &Value) -> Result<u32, String> {
    let n = match v {
        Value::Integer(n) => u32::try_from(*n).ok(),
        Value::String(s) => {
            let s = s.to_string_lossy();
            let digits = s.trim_start_matches("0x");
            (digits.len() <= 8)
                .then(|| u32::from_str_radix(digits, 16).ok())
                .flatten()
        }
        _ => None,
    };
    n.filter(|&n| n != 0)
        .ok_or_else(|| "skin.outfit: an item is a whole number or hex text, not 0".to_owned())
}

/// `skin.outfit`'s argument, `{items = {...}, variants = {{item, variant}...}}`,
/// as the items and the pairs. A wrong kind of value is an error; how many
/// there may be is for `Look::asked`.
fn look_of(t: &Table) -> Result<(Vec<u32>, Vec<(u32, u32)>), String> {
    let cap = crate::outfit::MOST_ITEMS + 1;
    let list = |name: &str| -> Result<Vec<Value>, String> {
        match t.get::<Value>(name).map_err(|e| e.to_string())? {
            Value::Nil => Ok(Vec::new()),
            Value::Table(list) => list
                .sequence_values::<Value>()
                .take(cap)
                .collect::<mlua::Result<_>>()
                .map_err(|e| e.to_string()),
            _ => Err(format!("skin.outfit: {name} is a list")),
        }
    };
    let items = list("items")?
        .iter()
        .map(hash_of)
        .collect::<Result<Vec<_>, _>>()?;
    let mut variants = Vec::new();
    for pair in list("variants")? {
        let Value::Table(pair) = pair else {
            return Err("skin.outfit: a variant is {item, variant}".into());
        };
        let (item, variant): (Value, Value) = (
            pair.get(1).map_err(|e| e.to_string())?,
            pair.get(2).map_err(|e| e.to_string())?,
        );
        variants.push((hash_of(&item)?, hash_of(&variant)?));
    }
    Ok((items, variants))
}

/// A look as a script reads it: hex text, as `skin.current` gives a model.
fn look_table(lua: &Lua, look: &crate::outfit::Look) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    let items = lua.create_table()?;
    for &item in &look.items {
        items.push(format!("{item:08x}"))?;
    }
    let variants = lua.create_table()?;
    for &(item, variant) in &look.variants {
        variants
            .push(lua.create_sequence_from([format!("{item:08x}"), format!("{variant:08x}")])?)?;
    }
    t.set("items", items)?;
    t.set("variants", variants)?;
    Ok(t)
}

/// `skin.make(model, pieces)` and `skin.made()`: our own player made again
/// in a look made to measure, as `peds.place` takes `pieces` (the tailor's
/// looks, worn from the moment the ped is made), and how that went.
fn make_calls(vm: &Vm) -> Result<(), String> {
    vm.function("skin", "make", move |_, (model, pieces): (String, Table)| {
        let model = u64::from_str_radix(model.trim_start_matches("0x"), 16).map_err(|_| mlua::Error::runtime("not a model hash"))?;
        let pieces = crate::outfit::made::pieces_of(&pieces).map_err(|e| mlua::Error::runtime(format!("skin.make: {e}")))?;
        Ok(match crate::skin::make(model, crate::tailor::order(model, pieces)) {
            Ok(()) => (true, None),
            Err(why) => (false, Some(why)),
        })
    })?;
    vm.function("skin", "made", move |_, ()| {
        use crate::skin::Making;
        Ok(match crate::skin::making() {
            None => (None, None, None),
            Some(Making::UnderWay) => (Some("making"), None, None),
            Some(Making::Made) => (Some("made"), None, None),
            Some(Making::Failed { why, unknown }) => (
                Some("failed"),
                Some(why),
                (!unknown.is_empty()).then(|| unknown.iter().map(|p| format!("{p:08x}")).collect::<Vec<_>>()),
            ),
        })
    })?;
    Ok(())
}

/// `skin.outfit()`, `skin.outfit(look)` and `skin.outfit_done()`: a script
/// putting clothes on the player's own character. The first reads what the
/// player wears; the second puts the look on (items are put on, never taken
/// off, and only clothing) and returns true, or false and why; the third
/// says how many are on and how many were asked for. The player's own clothes
/// go back when the resource stops, fails to start or the connection ends.
fn outfit_calls(vm: &Vm, m: &Mod) -> Result<(), String> {
    use mlua::IntoLuaMulti;
    let mm = m.clone();
    let owner = vm.name().to_owned();
    vm.function("skin", "outfit", move |lua: &Lua, look: Option<Table>| {
        let Some(look) = look else {
            return match crate::outfit::script_read(&mm) {
                Ok(read) => (look_table(lua, &read)?,).into_lua_multi(lua),
                Err(why) => (Value::Nil, why).into_lua_multi(lua),
            };
        };
        let (items, variants) = look_of(&look).map_err(mlua::Error::runtime)?;
        let replace = match look.get::<Value>("replace")? {
            Value::Nil => false,
            Value::Boolean(b) => b,
            _ => return Err(mlua::Error::runtime("skin.outfit: replace is true or false")),
        };
        let asked = crate::outfit::Look::asked(items, variants)
            .and_then(|look| crate::outfit::script_ask(&mm, &owner, look, replace));
        match asked {
            Ok(()) => (true,).into_lua_multi(lua),
            Err(why) => (false, why).into_lua_multi(lua),
        }
    })?;
    vm.function("skin", "outfit_done", move |_, ()| {
        let (on, asked) = crate::outfit::script_done();
        Ok((on as i64, asked as i64))
    })
}

/// `seat.put(car, seat?)`: the player in a seat of a shared car, once it is
/// here. `seat` is -1 for the driver's, 0 and up for the passengers' (as
/// FiveM numbers them); none asks for the first free passenger seat. True when
/// the request is kept, or false and why (a race has the player's seat, or
/// another resource is seating them). `seat.put(nil)` forgets this resource's
/// request. One request is kept for the player, never a list, so asking again
/// every frame costs nothing more.
fn seat_api(vm: &Vm, shared: &Rc<RefCell<Shared>>) -> Result<(), String> {
    let (shared, owner) = (shared.clone(), vm.name().to_owned());
    vm.function(
        "seat",
        "put",
        move |_, (car, seat, seconds): (Option<u32>, Option<i32>, Option<f64>)| {
            let mut s = shared.borrow_mut();
            let Some(car) = car else {
                s.seat.forget(&owner);
                return Ok((true, None));
            };
            if seat.is_some_and(|n| !(-1..=crate::seat::LAST_SEAT).contains(&n)) {
                return Err(mlua::Error::runtime(format!(
                    "seat.put: seat is -1 (the driver) or 0 to {}",
                    crate::seat::LAST_SEAT
                )));
            }
            let seconds = seconds.unwrap_or(crate::seat::TRY_FOR.as_secs_f64());
            if !(1.0..=60.0).contains(&seconds) {
                return Err(mlua::Error::runtime("seat.put: retry window is 1 to 60 seconds"));
            }
            let race_has = s.race_holds();
            let now = std::time::Instant::now();
            Ok(match s.seat.ask_for(&owner, car, seat, race_has, now, std::time::Duration::from_secs_f64(seconds)) {
                Ok(()) => (true, None),
                Err(why) => (false, Some(why)),
            })
        },
    )
}

/// A weapon hash as `weapon.current` gives it: lower-case hex, no prefix, the
/// form the weapons resource names them in. 0 is none known: nil.
fn weapon_hex(hash: u64) -> Option<String> {
    (hash != 0).then(|| format!("{hash:08x}"))
}

/// Bare hands, as the game names them: not a weapon one can take away.
const UNARMED: u64 = 0x5595_784f;

/// `weapon.remove`'s weapon: up to 8 hex digits, as `weapon.current` gives it
/// (bare hands included: refused with a reason, not raised).
fn weapon_hash(hex: &str) -> Option<u64> {
    let hash = (1..=8).contains(&hex.len()).then(|| u64::from_str_radix(hex, 16).ok())??;
    (hash != 0 && !hex.starts_with('+')).then_some(hash)
}

#[test]
fn a_weapon_to_remove_is_a_hash_and_not_bare_hands() {
    assert_eq!(weapon_hash("362c337e"), Some(0x362c_337e));
    assert_eq!(weapon_hash("0208AC5F"), Some(0x0208_ac5f));
    // Bare hands, as `weapon.current` names them: a reason, not an error.
    assert_eq!(weapon_hash("5595784f"), Some(UNARMED));
    for bad in ["", "pistol", "0", "0x362c33", "+62c337e", "1362c337e", "-1"] {
        assert_eq!(weapon_hash(bad), None, "{bad:?}");
    }
}

/// Checks a wanted level argument (`0..=larp_net::MAX_WANTED_LEVEL`) for
/// `wanted.set` and `wanted.set_max`.
fn wanted_level_arg(fn_name: &str, level: i64) -> Result<u8, String> {
    let max = i64::from(larp_net::MAX_WANTED_LEVEL);
    if !(0..=max).contains(&level) {
        return Err(format!(
            "{fn_name}: wanted level must be between 0 and {max}"
        ));
    }
    Ok(level as u8)
}

/// `wanted.get()`, `wanted.set(level)`, `wanted.clear()` and
/// `wanted.set_max(level?)`: the local player's wanted level when the server
/// enables wanted levels. `set` and `clear` return false in story mode, in a
/// race, or (for `set`) when wanted is off or capped at 0; `set_max`
/// caps this resource's maximum wanted level until cleared with `nil` or the
/// resource stops.
fn wanted_calls(vm: &Vm, shared: &Rc<RefCell<Shared>>, m: &Mod) -> Result<(), String> {
    let mm = m.clone();
    vm.function("wanted", "get", move |_, ()| {
        Ok(crate::combat::wanted_get(&mm))
    })?;
    let (mm, sh) = (m.clone(), shared.clone());
    vm.function("wanted", "set", move |_, level: i64| {
        let level = wanted_level_arg("wanted.set", level).map_err(mlua::Error::runtime)?;
        let view = sh.borrow().view.clone();
        Ok(crate::combat::wanted_set(&mm, view.as_deref(), level))
    })?;
    let mm = m.clone();
    vm.function("wanted", "clear", move |_, ()| {
        Ok(crate::combat::wanted_clear(&mm))
    })?;
    let (owner, mm, sh) = (vm.name().to_owned(), m.clone(), shared.clone());
    vm.function("wanted", "set_max", move |_, level: Option<i64>| {
        let cap = match level {
            Some(n) => Some(wanted_level_arg("wanted.set_max", n).map_err(mlua::Error::runtime)?),
            None => None,
        };
        crate::combat::set_wanted_cap(&owner, cap);
        let view = sh.borrow().view.clone();
        crate::combat::sync_wanted_cap(&mm, view.as_deref());
        Ok(())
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

/// Why our own player is not asked out of a car now, if anything holds them.
/// `in_car` is what the game reads (none: no answer); `task` is why the ped
/// takes no task now ([`crate::world::task_block`]).
fn leave_refusal(
    in_car: Option<bool>,
    moving: bool,
    racing: bool,
    task: Option<&str>,
) -> Option<&str> {
    match in_car {
        None => Some("no native"),
        Some(false) => Some("not in a vehicle"),
        Some(true) if moving => Some("moving"),
        Some(true) if racing => Some("racing"),
        Some(true) => task,
    }
}

/// `seat.leave()`: our own player gets out of the car they sit in, the
/// way the game does it (`TASK_LEAVE_VEHICLE`, as rides take a passenger out), and
/// the car stays where it is. True once the game took the task, or false and
/// why. Nothing is kept: the script reads `car.health()` (nil on foot) to see
/// them out, which takes a moment.
fn seat_leave(vm: &Vm, m: &Mod) -> Result<(), String> {
    use larp_mod_api::{Args, Guid, natives as n};
    let m = m.clone();
    vm.function("seat", "leave", move |_, ()| {
        let Some(me) = game::player_ped(&m) else {
            return Ok((false, Some("no player")));
        };
        let in_car = game::in_any_vehicle(&m, me);
        let task = if in_car == Some(true) { crate::world::task_block(&m, me) } else { None };
        let racing = crate::race::current_lock().is_some();
        if let Some(why) = leave_refusal(in_car, crate::tp::pending(), racing, task) {
            return Ok((false, Some(why)));
        }
        let Some(car) = crate::world::vehicle_of(&m, me) else {
            return Ok((false, Some("not in a vehicle")));
        };
        let args = Args::new().guid(me).guid(car).int(0).guid(Guid::NONE).u64(0).int(0);
        Ok(match m.call(n::TASK_LEAVE_VEHICLE, &args) {
            Some(_) => (true, None),
            None => (false, Some("no native")),
        })
    })
}

/// `ped.set({frozen?, invincible?, move?})`: what this resource asks of our
/// own player ([`crate::ped_flags`]). It only keeps the request, so a call
/// costs nothing however often it is made; the tick does the rest and gives
/// it back when the resource stops or fails to start. `ped.set(nil)` gives
/// back everything this resource asked.
fn ped_set(vm: &Vm, shared: &Rc<RefCell<Shared>>) -> Result<(), String> {
    const USAGE: &str =
        "ped.set: {frozen = true|false, invincible = true|false, move = 0.5 to 1.15}, or nil";
    let (shared, owner) = (shared.clone(), vm.name().to_owned());
    const PACE_UNSEEN: &str = "move: no effect on your own character seen in the game yet";
    vm.function("ped", "set", move |_, opts: Option<Table>| {
        let Some(t) = opts else {
            shared.borrow_mut().ped_asks.forget(&owner);
            return Ok((true, None));
        };
        let bad = || mlua::Error::runtime(USAGE);
        let mut change = crate::ped_flags::Change::default();
        for pair in t.pairs::<Value, Value>() {
            let (key, value) = pair?;
            let Value::String(key) = key else {
                return Err(bad());
            };
            match (&*key.to_str()?, value) {
                ("frozen", Value::Boolean(on)) => change.frozen = Some(on),
                ("invincible", Value::Boolean(on)) => change.invincible = Some(on),
                ("move", Value::Number(n)) => {
                    change.pace = Some(crate::ped_flags::pace(n).ok_or_else(bad)?)
                }
                ("move", Value::Integer(n)) => {
                    change.pace = Some(crate::ped_flags::pace(n as f64).ok_or_else(bad)?)
                }
                _ => return Err(bad()),
            }
        }
        shared.borrow_mut().ped_asks.set(&owner, change);
        // The game check of PR 432 measured no change in the player's own
        // speed from the pace (walk or jog, 0.6 to 1.15): it is kept and set,
        // and the script is told, until a way the game takes is found.
        Ok((true, change.pace.filter(|p| *p != 1.0).map(|_| PACE_UNSEEN)))
    })
}

/// `ped.ragdoll(ms, {push = {x, y, z}}?)`: knocks our own player over for
/// `ms`, with a push. True, or false and why. It starts a fall and nothing
/// else: no request is kept, so there is nothing to give back when the
/// resource stops or fails to start. The numbers and the refusals are
/// [`crate::ragdoll`]'s.
fn ped_calls(vm: &Vm, m: &Mod) -> Result<(), String> {
    // `ped.face(heading)`: our own player on foot turns to `heading`, in
    // degrees as `player(id).heading` gives it. True, or false and why.
    let mm = m.clone();
    vm.function("ped", "face", move |_, heading: f64| {
        if !heading.is_finite() {
            return Err(mlua::Error::runtime("ped.face: a heading in degrees"));
        }
        let Some(me) = game::player_ped(&mm) else { return Ok((false, Some("no player"))) };
        if game::in_any_vehicle(&mm, me) != Some(false) {
            return Ok((false, Some("in a vehicle")));
        }
        if crate::tp::pending() {
            return Ok((false, Some("moving")));
        }
        let radians = (heading.rem_euclid(360.0) as f32).to_radians();
        Ok(match larp_mod_api::script::entity::set_entity_heading(&mm, me, radians) {
            Some(()) => (true, None),
            None => (false, Some("the game did not take it")),
        })
    })?;
    // `ped.hide(on)`: our own player out of sight on this screen, held still,
    // for a script that shows someone else in their place. Ends with the resource.
    let owner = vm.name().to_owned();
    vm.function("ped", "hide", move |_, on: bool| {
        crate::ped_hide::ask(&owner, on);
        Ok(())
    })?;
    camera_calls(vm, m)?;
    let m = m.clone();
    vm.function(
        "ped",
        "ragdoll",
        move |_, (ms, opts): (f64, Option<Table>)| {
            let push = match opts {
                None => None,
                Some(t) => match t.get::<Value>("push")? {
                    Value::Nil => None,
                    Value::Table(p) => Some((p.get("x")?, p.get("y")?, p.get("z")?)),
                    _ => {
                        return Err(mlua::Error::runtime(
                            "ped.ragdoll: push is {x = , y = , z = }",
                        ));
                    }
                },
            };
            let req = crate::ragdoll::request(ms, push).map_err(mlua::Error::runtime)?;
            Ok(match crate::ragdoll::call_game(&m, &req) {
                Ok(()) => (true, None),
                Err(why) => (false, Some(why)),
            })
        },
    )
}

/// `camera.set(at, look, fov?, ms?)`, `camera.clear(ms?)`, `camera.held()`:
/// a still camera for this resource ([`crate::script_cam`]); and
/// `camera.get()`, where the rendered camera is and which way it looks.
fn camera_calls(vm: &Vm, m: &Mod) -> Result<(), String> {
    fn point(t: &Table, what: &str) -> mlua::Result<[f32; 3]> {
        let get = |k: &str| t.get::<Option<f32>>(k).ok().flatten();
        match (get("x"), get("y"), get("z")) {
            (Some(x), Some(y), Some(z)) => Ok([x, y, z]),
            _ => Err(mlua::Error::runtime(format!("camera.set: {what} is {{x = , y = , z = }}"))),
        }
    }
    fn ease(ms: Option<f64>) -> mlua::Result<std::time::Duration> {
        let ms = ms.unwrap_or(0.0);
        if !ms.is_finite() || !(0.0..=crate::script_cam::LONGEST_EASE_MS as f64).contains(&ms) {
            return Err(mlua::Error::runtime("camera: ms is 0 to 10000"));
        }
        Ok(std::time::Duration::from_millis(ms as u64))
    }
    let mm = m.clone();
    let owner = vm.name().to_owned();
    vm.function("camera", "set", move |_, (at, look, fov, ms): (Table, Table, Option<f64>, Option<f64>)| {
        let (at, look) = (point(&at, "the place")?, point(&look, "what it looks at")?);
        let fov = fov.filter(|f| f.is_finite()).map(|f| f as f32);
        Ok(match crate::script_cam::set(&mm, &owner, at, look, fov, ease(ms)?) {
            Ok(()) => (true, None),
            Err(why) => (false, Some(why)),
        })
    })?;
    let owner = vm.name().to_owned();
    vm.function("camera", "clear", move |_, ms: Option<f64>| Ok(crate::script_cam::clear(&owner, ease(ms)?)))?;
    let owner = vm.name().to_owned();
    vm.function("camera", "held", move |_, ()| Ok(crate::script_cam::owner().is_some_and(|o| o == owner)))?;
    // Three native reads (place, rotation, field of view) and a table: cheap, and safe to call every frame.
    let mm = m.clone();
    vm.function("camera", "get", move |lua: &Lua, ()| match crate::world::camera(&mm) {
        Some(c) => to_lua(lua, &camera_json(&c)),
        None => Ok(Value::Nil),
    })?;
    Ok(())
}

/// What `camera.get()` gives: the place, then pitch and heading in degrees
/// (heading 0 to 360, as `player(me).heading`) and the field of view.
fn camera_json(c: &crate::world::Camera) -> Json {
    serde_json::json!({
        "x": c.at.x, "y": c.at.y, "z": c.at.z,
        "pitch": c.pitch.to_degrees(),
        "heading": c.heading.to_degrees().rem_euclid(360.0),
        "fov": c.fov,
    })
}

/// A resource's scripts end: `resource_stopping` runs first, then the clip
/// they played on our ped and what they held of our car go, so nothing asked
/// for while stopping is left.
fn end_scripts(vm: &Vm, name: &str) -> Vec<String> {
    let errors = vm.fire("resource_stopping", &[]);
    crate::anim::release(name);
    crate::noclip::release(name);
    crate::car_lights::release(name);
    crate::car_keys::release(name);
    crate::game_phone::release(name);
    crate::game_home::release(name);
    crate::game_text::release(name);
    crate::script_cam::release(name);
    crate::ped_hide::release(name);
    end_route(name);
    errors
}

/// Every action any resource keeps from the game now: one resource giving
/// an action back must not free it while another still blocks it.
fn blocked_actions(shared: &Shared) -> std::collections::BTreeSet<u32> {
    shared.blocked.values().flatten().copied().collect()
}

/// Hands the overlay the darkness of the fades still held at `now` (clear when
/// none are). The client's tick and `stop_all` both end here, so a player is
/// not left on a black screen once the fades are gone.
fn show_fades(shared: &RefCell<Shared>, now: f64, set: impl FnOnce(f32)) {
    let dark = shared.borrow_mut().fades.alpha(now);
    set(dark);
}

/// A resource that never ran: what its scripts asked for while loading goes.
fn drop_claims(shared: &RefCell<Shared>, name: &str) {
    // input claims and map marks
    shared.borrow_mut().release_failed_start(name);
    crate::anim::release(name);
    crate::noclip::release(name);
    crate::car_lights::release(name);
    crate::car_keys::release(name);
    crate::game_phone::release(name);
    crate::game_home::release(name);
    crate::game_text::release(name);
    crate::script_cam::release(name);
    crate::ped_hide::release(name);
    crate::car_tune::release(name);
    crate::map_objects::release(name);
    crate::stream_sounds::release(name);
    #[cfg(windows)]
    crate::own_models::release(Some(name));
}

/// Whether `players.me()`'s copy of the saved name must be read again: a
/// new id (joined, or left), or a name saved since it was read.
fn me_stale(me: Option<&(u32, String)>, id: Option<u32>, read_at: u32, changes: u32) -> bool {
    me.map(|(id, _)| *id) != id || read_at != changes
}

#[test]
fn the_saved_name_is_read_on_a_new_id_or_a_new_name_only() {
    let me = (7, "Ada".to_string());
    // The same id, no name saved since: every frame after the first.
    assert!(!me_stale(Some(&me), Some(7), 3, 3));
    assert!(me_stale(None, Some(7), 3, 3), "joined");
    assert!(me_stale(Some(&me), Some(8), 3, 3), "another id");
    assert!(me_stale(Some(&me), None, 3, 3), "left");
    assert!(me_stale(Some(&me), Some(7), 3, 4), "a name saved");
    assert!(!me_stale(None, None, 0, 0), "not joined: nothing to read");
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
            s.fades.roll_back(owner, epoch);
            s.fx.roll_back(owner, epoch);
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
    Others(String, Option<String>, String, Vec<Json>),
}

struct Running {
    vm: Rc<Vm>,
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
    /// The running resources, for `call` between them.
    calls: sixm_script::Calls,
    /// Resources asked for: name -> the hash expected.
    wanted: BTreeMap<String, String>,
    /// The network's events for resources, until the next tick.
    queue: Vec<Event>,
    /// The server the resources came from: its certificate fingerprint,
    /// taken at its welcome (which names them all before any can start).
    server: Option<String>,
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
    /// The game's blips for `map.numbers`, all resources together.
    map_numbers: crate::map_numbers::Numbers,
    /// The game's ground markers for `marker.set`, all resources together.
    markers: crate::world_markers::Markers,
    race_organizers: crate::race_organizers::Organizers,
    /// The people the other resources placed, a set for each.
    placed_peds: crate::race_organizers::Placed,
    /// Whether the looks the FasterMP before this one left were taken over.
    looks_adopted: bool,
    /// The game prompt shown for the race resource (handle, words), and how
    /// the focused organizer was last seen.
    race_prompt: Option<(i32, (String, u32))>,
    race_focus_how: Option<&'static str>,
    race_car: crate::race::RaceCar,
    god: crate::god::God,
    /// The character held still or at another pace for `ped.set`.
    ped_flags: crate::ped_flags::Flags,
    /// The last game notice each resource posted of each kind: a new one
    /// takes its place.
    notice_ids: BTreeMap<(String, &'static str), u32>,
    /// Frames the keys have waited to go back to the game for a key to be up.
    releasing: crate::focus_release::Release,
    /// The gamepad buttons kept from the game now (`input.hide_pad`).
    pad_hidden: u32,
    /// Whether the last `input.block` call to the game was taken (logged once
    /// per change, not each frame).
    block_taken: Option<bool>,
    /// The game's own HUD as the scripts last heard of it (`hud_changed`).
    hud_visible: Option<bool>,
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

pub(crate) fn race_grid_busy() -> bool {
    RT.try_lock().map_or(true, |rt| rt.0.race_car.grid_held())
}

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

/// Local wanted/busted transitions queued from `combat::tick` and delivered
/// to running client resource VMs on `resources::tick` (never while holding
/// `COMBAT`).
enum LocalWantedEvent {
    Changed { level: u8, previous: u8 },
    Busted { pos: [f32; 3], wanted: u8 },
    /// Our own player died: killed by player `killer`, if one, where they lie.
    Died { killer: Option<u32>, weapon: u64, pos: Option<[f32; 3]> },
    /// Our own player is back on their feet.
    Respawned,
}

const MAX_LOCAL_WANTED_EVENTS: usize = 64;
static LOCAL_WANTED: std::sync::Mutex<Vec<LocalWantedEvent>> = std::sync::Mutex::new(Vec::new());

fn push_local_wanted(ev: LocalWantedEvent) {
    let mut q = LOCAL_WANTED.lock().unwrap_or_else(|e| e.into_inner());
    if q.len() >= MAX_LOCAL_WANTED_EVENTS {
        q.remove(0);
    }
    q.push(ev);
}

fn drain_local_wanted() -> Vec<LocalWantedEvent> {
    std::mem::take(&mut *LOCAL_WANTED.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Queues a local `"wanted_changed"` event (`{ level, previous }`) for
/// running client resource scripts.
pub fn wanted_changed(level: u8, previous: u8) {
    push_local_wanted(LocalWantedEvent::Changed { level, previous });
}

/// Queues a local `"player_busted"` event (`{ x, y, z, wanted }`) for
/// running client resource scripts.
pub fn player_busted(pos: [f32; 3], wanted: u8) {
    push_local_wanted(LocalWantedEvent::Busted { pos, wanted });
}

/// Queues a local `"own_died"` event for running client resource scripts:
/// this player's own death, as their game tells the server.
pub fn own_died(killer: Option<u32>, weapon: u64, pos: Option<[f32; 3]>) {
    push_local_wanted(LocalWantedEvent::Died { killer, weapon, pos });
}

/// Queues a local `"own_respawned"` event: this player is back on their feet.
pub fn own_respawned() {
    push_local_wanted(LocalWantedEvent::Respawned);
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

/// Where a FiveM resource keeps its values (`SetResourceKvp`): a folder for
/// each server, named by its certificate, so another server with a resource
/// of the same name can't read or change them (as in FiveM). Both names are
/// the server's, so only plain ones name a file.
fn kept_file(data: &std::path::Path, server: Option<&str>, name: &str) -> Result<std::path::PathBuf, String> {
    let server = server.filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())).ok_or(
        // Not the server's doing: sixm missed its certificate. Better no
        // start than values another server could read.
        "sixm didn't learn which server this is, so it can't keep the resource's saved values apart from other servers'. This is a fault in sixm: please report it",
    )?;
    if name.is_empty() || name.len() > 64 || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') {
        return Err("its name is no plain word".into());
    }
    Ok(data.join("resources").join("kept").join(server.to_ascii_lowercase()).join(format!("{}.json", name.to_ascii_lowercase())))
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

struct StaminaDrain(f32);

#[test]
fn stamina_override_is_local_to_the_vm_and_releasable() {
    let vm = Vm::new("stamina", sixm_script::Limits::CLIENT, |_| {}).unwrap();
    register_stamina(&vm).unwrap();
    let lua = vm.lua();
    vm.load("set", "SetStaminaDrainMultiplier(0.5)").unwrap();
    assert!(vm.load("invalid", "SetStaminaDrainMultiplier(-1)").is_err());
    assert_eq!(lua.app_data_ref::<StaminaDrain>().unwrap().0, 0.5);
    vm.load("clear", "SetStaminaDrainMultiplier(nil)").unwrap();
    assert!(lua.app_data_ref::<StaminaDrain>().is_none());
}

// Only live VMs participate. Stopping a script releases its override.
pub(crate) fn stamina_drain() -> f32 {
    with_rt(|rt| {
        rt.running
            .values()
            .find_map(|running| {
                running
                    .vm
                    .lua()
                    .app_data_ref::<StaminaDrain>()
                    .map(|rate| rate.0)
            })
            .unwrap_or(0.0)
    })
}

fn register_stamina(vm: &Vm) -> Result<(), String> {
    vm.function("", "SetStaminaDrainMultiplier", |lua, rate: Option<f32>| {
        match rate {
            Some(value) if value.is_finite() && value >= 0.0 => {
                lua.set_app_data(StaminaDrain(value));
            }
            None => {
                lua.remove_app_data::<StaminaDrain>();
            }
            _ => {
                return Err(mlua::Error::runtime(
                    "expected a finite non-negative stamina multiplier or nil",
                ));
            }
        }
        Ok(())
    })
}

/// Once a tick, after the network's: takes the queued events, the keys and
/// the typed text, runs the scripts, sends what they asked to.
pub fn tick(m: &Mod, client: Option<&Client>, view: Option<std::sync::Arc<View>>, local_server: bool) {
    // Clothes a script put on go on, or back, with or without a connection.
    crate::outfit::script_tick(m, client.is_some());
    with_rt(|rt| {
        rt.finish_change(|rt, name| rt.stop(m, name));
        {
            let mut s = rt.shared.borrow_mut();
            // The saved name is a file: read it on a new id or a new name,
            // not every frame (it was most of the resources' time a frame).
            let id = view.as_ref().and_then(|v| v.id);
            let changes = crate::net::name_changes();
            if me_stale(s.me.as_ref(), id, s.me_name, changes) {
                s.me = id.map(|id| (id, crate::net::name(m)));
                s.me_name = changes;
            }
            crate::script_map::refresh(client.and(view.as_deref()).filter(|v| v.id.is_some()));
            s.view = view;
            s.local_server = local_server;
        }
        if rt.intent.is_some() {
            rt.check_intent(client.is_some_and(Client::joined).then(|| live_ped(m)).flatten());
        }
        for e in std::mem::take(&mut rt.queue) {
            rt.event(m, client, e);
        }
        // The game's own HUD came or went: `hud_changed(visible)`. Hidden until
        // it is first seen, and a moment it can't be read changes nothing.
        if let Some(visible) = crate::money_hud::hud_visible() {
            if visible != rt.hud_visible.unwrap_or(false) {
                rt.fire_all(m, "hud_changed", &[Json::from(visible)]);
            }
            rt.hud_visible = Some(visible);
        }
        // No connection (disconnected, joining another): nothing of the last
        // server's runs.
        if client.is_none() && !rt.running.is_empty() {
            let names: Vec<String> = rt.running.keys().cloned().collect();
            for n in names {
                rt.stop(m, &n);
            }
            rt.wanted.clear();
            // Withdraw the map now; the placement tick keeps confirming deletes after disconnect.
            crate::map_objects::clear(m);
        crate::map_parts::clear(m);
        #[cfg(windows)]
        crate::own_models::release(None);
        }
        take_off_ended_routes(m);
        let local_wanted = drain_local_wanted();
        if client.is_some() {
            for ev in local_wanted {
                rt.fire_local_wanted(m, ev);
            }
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
        // The phone in the player's hand changed state (phone_held reads it
        // each tick): told before the frame's tick.
        if let Some(state) = crate::phone_held::take_change() {
            rt.fire_all(m, "phone_state", &[Json::from(state), Json::from(crate::phone_held::name(state))]);
        }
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
        // The screen's darkness from the fades still held; none once their
        // resources are gone, so it is clear on the tick after a stop.
        show_fades(&rt.shared, m.seconds(), crate::ui::set_fade);
        rt.shared.borrow_mut().fx.apply(m);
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
        let asked = shared.ped_asks.want();
        drop(shared);
        rt.god.also(asked.invincible);
        rt.god.tick(m);
        crate::car_tune::tick(m, rt.shared.borrow().view.as_deref(), std::time::Instant::now());
        crate::map_objects::tick(m, std::time::Instant::now());
        rt.ped_flags.tick(m, &asked);
        // The keys changed hands: the left shows the panel of the one on top.
        apply_all(m, &mut rt.shared.borrow_mut());
        {
            let s = rt.shared.borrow();
            let enabled = s.player_blips && rt.running.contains_key(crate::playerblips::RESOURCE);
            crate::low_fps::span("blips", || rt.player_blips.tick(m, enabled, s.view.as_deref()));
            crate::map_icons::tick(m);
            let race_on = rt.running.contains_key(crate::race::RESOURCE);
            let mut race_marks = if race_on { s.race_marks.clone() } else { Vec::new() };
            crate::map_icons::resolve(crate::race::RESOURCE, &mut race_marks);
            let mut by_resource = s.map_marks.clone();
            for (owner, marks) in &mut by_resource {
                crate::map_icons::resolve(owner, marks);
            }
            let mut mine = crate::race::merged(&by_resource);
            // One count of the map's Personal list for all who put blips in it.
            let companions = rt.player_blips.shown() + crate::fivem::companion_blips();
            crate::race::share_rows(companions, &mut race_marks, &mut mine);
            rt.race_marks.tick(m, race_on, &race_marks);
            rt.map_marks.tick(m, !mine.is_empty(), &mine);
            rt.map_numbers.tick(m, &s.map_numbers);
            if !std::mem::replace(&mut rt.looks_adopted, true) {
                crate::tailor::adopt(m);
            }
            rt.race_organizers.see(rt.placed_peds.others());
            let placed = || s.placed_peds.values().flatten().chain(&s.race_organizers);
            crate::tailor::tick(m, |key| placed().any(|w| w.look == Some(key)) || crate::skin::wants_look(key));

            rt.markers.step(m, &s.markers);
            crate::script_lights::step(m, s.view.as_deref(), &s.lights);
            rt.race_organizers.tick(m, rt.running.contains_key(crate::race::RESOURCE), &s.race_organizers, s.race_organizer_words.as_deref());
            let running = |owner: &str| rt.running.contains_key(owner);
            rt.placed_peds.tick(m, &rt.race_organizers, &s.placed_peds, &s.placed_clothes, running);
            crate::skin::people_asking(rt.race_organizers.asking() || rt.placed_peds.asking());
        }
        let looks = rt.placed_peds.looks(crate::outfit::preset_of);
        let states = rt.placed_peds.states();
        {
            let mut s = rt.shared.borrow_mut();
            s.placed_looks = looks;
            s.placed_states = states;
            if let Some(car) = s.race_seat.take() {
                // Out of the race (left, finished): a move to its grid not
                // yet started never comes.
                if car.is_none() { crate::tp::drop_asked(crate::race::RESOURCE); }
                rt.race_car.seat(car);
            }
            s.race_seated = rt.race_car.has_car();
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
            rt.race_car.tick(m, s.view.as_deref());
            let sh = &mut *s;
            crate::seat::tick(m, &mut sh.seat, sh.view.as_deref(), sh.race_seated);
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

/// Final stop: unlike a disconnect, nothing is left for another mod tick.
fn stop_all(m: &Mod) {
    crate::script_map::refresh(None);
    with_rt(|rt| {
        let names: Vec<String> = rt.running.keys().cloned().collect();
        for n in names {
            rt.stop(m, &n);
        }
        // No tick comes after this: the routes of the resources just
        // stopped go now, with the same checks.
        take_off_ended_routes(m);
        rt.shared.borrow_mut().player_data.clear();
        rt.player_blips.clear(m);
        rt.race_marks.clear(m);
        rt.map_marks.clear(m);
        rt.map_numbers.clear(m);
        crate::map_icons::release_all();
        crate::labels::release_all();

        rt.shared.borrow_mut().markers.release_all();
        rt.shared.borrow_mut().lights.release_all();
        rt.markers.clear(m);
        rt.race_organizers.clear(m);
        rt.placed_peds.clear(m);
        rt.race_car.clear(m);
        rt.shared.borrow_mut().seat.clear();
        rt.shared.borrow_mut().ped_asks.clear();
        rt.ped_flags.clear(m);
        rt.god.clear_all(m);
        crate::wanted::cancel();
        crate::car_tune::clear(m);
        crate::map_objects::finish(m);
        crate::map_parts::clear(m);
        #[cfg(windows)]
        crate::own_models::release(None);
        crate::list_menu::close(m);
        if let Some((h, _)) = rt.race_prompt.take() {
            crate::game_prompt::delete(m, h);
        }
        crate::ui::show_race_hud(m, None);
        crate::race::set_lock(None);
        rt.shared.borrow_mut().fades.clear();
        show_fades(&rt.shared, m.seconds(), crate::ui::set_fade);
        {
            let mut s = rt.shared.borrow_mut();
            s.fx.clear();
            s.fx.apply(m);
        }
        rt.wanted.clear();
        rt.queue.clear();
        let _ = drain_local_wanted();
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

/// FasterMP unloading: every resource stopped, and nothing left for a next tick.
pub fn unload(m: &Mod) {
    stop_all(m);
    crate::map_icons::finish(m);
    with_rt(|rt| {
        rt.race_organizers.unload(m);
        rt.placed_peds.unload(m);
        crate::tailor::unload(m);
        crate::ped_hide::unload(m);
    });
    crate::hide_nudity::unload(m);
}

/// What runs, for `mod sixm resources`.
pub fn player_blips_report(m: &Mod) -> String {
    with_rt(|rt| format!("{} | {} | {} | {} | {} | {} | {}", rt.player_blips.report(m, rt.shared.borrow().player_blips), rt.race_marks.report(m), rt.markers.report(m, &rt.shared.borrow().markers), rt.race_organizers.report(), rt.placed_peds.report(), rt.race_car.report(), rt.map_numbers.report()))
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
        let _ = drain_local_wanted();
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
        // The previous server's player data, private values included: the
        // next server's resources must never read it. The old receiver's
        // disconnect event is dropped on a switch, so it can't do this.
        s.player_data.clear();
    }

    fn event(&mut self, m: &Mod, client: Option<&Client>, e: Event) {
        match e {
            Event::Connected { .. } => self.check_intent(None),
            Event::Disconnected(_) | Event::Refused(_) => {
                self.check_intent(None);
                self.server = None;
                self.shared.borrow_mut().player_data.clear();
                // An ended connection ends its resources.
                let names: Vec<String> = self.running.keys().cloned().collect();
                for n in names {
                    self.stop(m, &n);
                }
                self.wanted.clear();
                let _ = drain_local_wanted();
                crate::map_objects::clear(m);
                crate::map_parts::clear(m);
                #[cfg(windows)]
                crate::own_models::release(None);
            }
            // A welcome names every resource that runs; it comes before the
            // client's Connected, so that one changes nothing here.
            Event::Resources(list) => {
                self.server = client.and_then(|c| c.with_view(|v| v.server.clone()));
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
            // The server's own: resources read it with `player_data.get`.
            Event::Script { name, args } if name == crate::player_data::EVENT => {
                let changes = self.shared.borrow_mut().player_data.apply(&args);
                for (id, key, value) in changes {
                    self.fire_all(m, "player_data", &[Json::from(id), Json::from(key), value]);
                }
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

    fn fire_local_wanted(&self, m: &Mod, ev: LocalWantedEvent) {
        match ev {
            LocalWantedEvent::Changed { level, previous } => {
                self.fire_all(
                    m,
                    "wanted_changed",
                    &[serde_json::json!({ "level": level, "previous": previous })],
                );
            }
            LocalWantedEvent::Busted { pos, wanted } => {
                self.fire_all(
                    m,
                    "player_busted",
                    &[serde_json::json!({
                        "x": pos[0],
                        "y": pos[1],
                        "z": pos[2],
                        "wanted": wanted,
                    })],
                );
            }
            LocalWantedEvent::Died { killer, weapon, pos } => {
                let mut death = serde_json::json!({ "weapon": weapon });
                if let Some(k) = killer {
                    death["killer"] = Json::from(k);
                }
                if let Some([x, y, z]) = pos {
                    death["x"] = Json::from(x);
                    death["y"] = Json::from(y);
                    death["z"] = Json::from(z);
                }
                self.fire_all(m, "own_died", &[death]);
            }
            LocalWantedEvent::Respawned => self.fire_all(m, "own_respawned", &[]),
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
        // Its map objects and hides go at the next looks, even for a resource with only map files.
        crate::map_objects::release(name);
        crate::stream_sounds::release(name);
        #[cfg(windows)]
        crate::own_models::release(Some(name));
        if name == "moderation" { self.check_intent(None); }
        let Some(r) = self.running.remove(name) else { return };
        // Not called from here on, not even by its own `resource_stopping`.
        self.calls.withdraw(name);
        self.refresh_commands();
        if name == larp_net::server::VOICE_RESOURCE {
            VOICE_RUNNING.store(false, std::sync::atomic::Ordering::Release);
            VOICE_WIDEBAND.store(false, std::sync::atomic::Ordering::Release);
        }
        for e in end_scripts(&r.vm, name) {
            say(m, &format!("[{name}] {e}"), Tone::Warn);
        }
        // Its Discord words go with it (after its last handlers ran).
        crate::discord::forget(name);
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
        s.map_numbers.release(name);
        crate::map_icons::release(name);
        // So do the people it placed: those that have stood their time at
        // once, the rest as they come.
        s.release_peds(name);
        self.placed_peds.clear_owner(m, name);

        // So do its labels.
        crate::labels::release(name);

        // And its ground markers: the next tick takes them down.
        s.markers.release(name);
        // And its lights: none is drawn from the next frame.
        s.lights.release(name);
        // So does its hold on the respawn and any wanted cap it held.
        crate::combat::release_hold(name);
        crate::combat::release_wanted_cap(name);
        // And the clothes it put on the player: their own go back.
        crate::outfit::script_release(name);
        // And a seat it asked for that has not landed.
        s.seat.forget(name);

        // And its fade of the screen: after `resource_stopping`, so one asked
        // for there goes too.
        s.fades.release(name);
        // And its car tune: the next tick puts the car's own values back.
        crate::car_tune::release(name);
        // As are its screen effects and filter.
        s.fx.release(name);
        if name == crate::race::RESOURCE {
            s.race_marks.clear();
            s.race_organizers.clear();
            s.race_organizer_words = None;
            s.race_organizer_pressed = None;
            s.race_organizer_states.clear();
            s.race_menu_pressed = None;
            s.race_seat = None;
            s.race_seated = false;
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
        if name == crate::god::RESOURCE { s.god = None; self.god.clear(m); crate::wanted::cancel(); }
        // What it asked of the character is given back by the next tick.
        s.ped_asks.forget(name);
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
            vm.join(&self.calls);
            self.api(m, &vm, &b)?;
            if name.eq_ignore_ascii_case(crate::directory::OWNER) || name.eq_ignore_ascii_case(crate::console_ui::OWNER) {
                return Err("Reserved FasterMP system UI resource name".into());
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
                // Only now: a resource that failed to start was never callable.
                let vm = Rc::new(vm);
                self.calls.publish(&vm);
                let errors = run_started(&self.shared, &vm);
                for e in errors {
                    say(m, &format!("[{name}] {e}"), Tone::Warn);
                }
                say(m, &format!("resource {name} running ({} scripts)", b.scripts.len()), Tone::Dim);
                // Maps and models: only the files the server's content list names.
                let (maps, models) = sixm_script::content::declared(&b.files).unwrap_or_else(|e| {
                    say(m, &format!("[{name}] maps and models not used: {e}"), Tone::Warn);
                    Default::default()
                });
                #[cfg(windows)]
                crate::own_models::serve(m, &name, &models, &b.files);
                #[cfg(not(windows))]
                let _ = models;
                crate::map_objects::load(m, &name, maps);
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

    /// `input.block`: the game forgets a disabled action at the end of the
    /// frame, so every action any resource blocks is disabled again each
    /// frame; nothing is left to undo when the last resource lets go.
    fn block_controls(&mut self, m: &Mod) {
        let blocked = blocked_actions(&self.shared.borrow());
        if blocked.is_empty() {
            self.block_taken = None;
            return;
        }
        let mut taken = true;
        for action in blocked {
            let args = larp_mod_api::Args::new().int(crate::control_actions::PLAYER).int(action as i32).bool(false);
            taken &= m.call(larp_mod_api::natives::DISABLE_CONTROL_ACTION, &args).is_some();
        }
        if self.block_taken != Some(taken) {
            m.log(if taken { "input: game controls kept from the game" } else { "input: cannot keep game controls from the game" });
            self.block_taken = Some(taken);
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
        let (other, text) = {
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
        let gesture = !other && crate::gestures::choosing();
        let capture = other || gesture;
        let keep = if capture || !self.capturing {
            self.releasing.reset();
            capture
        } else {
            self.releasing.hold(std::time::Instant::now(), held_controls(m))
        };
        let owns_input = !other && (gesture || (keep && gesture_input()));
        GESTURE_INPUT.store(owns_input, std::sync::atomic::Ordering::Relaxed);
        self.capture(m, keep);
        let hidden = self.shared.borrow().pad_hidden.values().fold(0, |all, b| all | b);
        if hidden != self.pad_hidden {
            self.pad_hidden = hidden;
            match crate::rig::title_hook::hide(hidden) {
                Ok(()) => m.log(&format!("input: gamepad buttons kept from the game: {hidden:#06x}")),
                Err(e) => m.log(&format!("input: cannot keep gamepad buttons from the game: {e}")),
            }
        }
        self.block_controls(m);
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
        let typed = if resource_typing() { with_paste(typed, crate::ui::clipboard) } else { typed };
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
                    Out::Others(from, except, event, args) => {
                        for (name, r) in self.running.iter().filter(|(n, _)| **n != from && Some(n.as_str()) != except.as_deref()) {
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
            shared.borrow_mut().out.push(Out::Others(owner.clone(), None, event, to_json(lua, args)?));
            Ok(())
        })?;
        let (shared, owner) = (self.shared.clone(), b.name.clone());
        vm.function("__fivem", "others_except", move |lua, (except, event, args): (String, String, Variadic<Value>)| {
            shared.borrow_mut().out.push(Out::Others(owner.clone(), Some(except), event, to_json(lua, args)?));
            Ok(())
        })?;
        vm.fivem_kvp(kept_file(&m.data_dir(), self.server.as_deref(), &b.name)?)?;
        let shared = self.shared.clone();
        crate::fivem::enable(m, vm, &info, move || shared.borrow().me.as_ref().map(|(id, _)| *id))?;
        Ok(true)
    }

    /// The game's functions for a resource's scripts.
    fn api(&self, m: &Mod, vm: &Vm, b: &Bundle) -> Result<(), String> {
        register_stamina(vm)?;
        if b.name == "sixm-ipl" {
            let shared = self.shared.clone();
            let connection = shared.clone();
            let game = m.clone();
            crate::ipl_test::bind(
                vm,
                m,
                move || shared.borrow().view.as_deref().is_some_and(crate::net::empty_world)
                    && crate::story::free(&game),
                move || connection.borrow().local_server,
            )?;
        }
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
        // Which families of the F9 console's tools this player may use here
        // (the server's `[console]`): all, from a server that didn't say.
        vm.function("", "console_access", |lua, ()| {
            let bits = crate::net::view().and_then(|v| v.console).unwrap_or(larp_net::proto::console::ALL);
            sixm_script::to_lua(lua, &larp_net::proto::ConsoleAccess::table(bits))
        })?;
        // What the player's Discord shows while here, when the server has its
        // own Discord application (`[discord] app`): words, or nil for ours.
        // The view the tick handed over: never NET, which the tick holds.
        let shared = self.shared.clone();
        let owner = name.clone();
        vm.function("discord", "presence", move |_, words: Value| {
            // Read field by field, within the limits, before anything is
            // converted: a script can't make the game's thread walk a big table.
            let words = match words {
                Value::Nil => None,
                Value::Table(t) => {
                    let mut fields = serde_json::Map::new();
                    for pair in t.pairs::<Value, Value>() {
                        let (k, v) = pair?;
                        if fields.len() == crate::discord::FIELDS {
                            return Err(mlua::Error::runtime(format!(
                                "discord.presence: at most {} fields", crate::discord::FIELDS
                            )));
                        }
                        let (Value::String(k), Value::String(v)) = (k, v) else {
                            return Err(mlua::Error::runtime("discord.presence: names and words are text"));
                        };
                        if k.as_bytes().len() > 16 || v.as_bytes().len() > crate::discord::FIELD_BYTES {
                            return Err(mlua::Error::runtime("discord.presence: a field is too long"));
                        }
                        fields.insert(k.to_str()?.to_string(), Json::String(v.to_str()?.to_string()));
                    }
                    Some(crate::discord::words(&fields).map_err(mlua::Error::runtime)?)
                }
                _ => return Err(mlua::Error::runtime("discord.presence: a table of words, or nil")),
            };
            let app = shared.borrow().view.as_ref().and_then(|v| v.discord);
            Ok(crate::discord::presence(app, &owner, words))
        })?;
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
            // Who talked a moment ago: player `id`, or this one with none. Kept
            // for voice scripts after the range map went (documented API). Only
            // what the Players list already shows; someone muted is not lit.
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
            // Whether this player wants swearing starred out, and a line
            // with it starred out.
            vm.function("chat", "filter_swearing", |_, ()| {
                Ok(crate::chat_filter::on())
            })?;
            vm.function("chat", "masked", |_, text: String| {
                Ok(larp_net::names::masked(&text).into_owned())
            })?;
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
                // The game's 64 are shared with the people other resources placed.
                use crate::race_organizers as org;
                let room = shared.borrow().race_room();
                let want = org::parse(&list, room)?;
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
        map_numbers(vm, &self.shared, crate::map_numbers::supported(m))?;
        // Only the PNGs: a bundle can also carry megabytes of models.
        let pngs = b.files.iter().filter(|(p, _)| p.to_ascii_lowercase().ends_with(".png")).map(|(p, d)| (p.clone(), d.clone())).collect();
        map_icon(vm, pngs, crate::race::supported(m)
            && crate::MAP_ICON_HOST_SUPPORTED.load(std::sync::atomic::Ordering::Acquire))?;
        placed_peds(vm, &self.shared, crate::race::supported(m))?;

        label_calls(vm)?;

        ground_markers(vm, &self.shared, crate::script_markers::supported(m))?;
        light_calls(vm, &self.shared, crate::script_lights::supported(m))?;
        health_calls(vm, m)?;
        outfit_calls(vm, m)?;
        ped_calls(vm, m)?;
        ped_set(vm, &self.shared)?;
        wanted_calls(vm, &self.shared, m)?;

        seat_api(vm, &self.shared)?;
        seat_leave(vm, m)?;

        let clock = m.clone();
        screen_fade(vm, &self.shared, Rc::new(move || clock.seconds()), crate::ui::can_fade, crate::ui::fade_shown)?;
        screen_effects(vm, &self.shared, crate::screen_fx::supported(m))?;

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
        vm.function("hud", "visible", |_, ()| Ok(crate::money_hud::hud_visible()))?;
        vm.function("input", "overlay_busy", |_, ()| {
            Ok(holding_input() || console::is_open() || crate::menu::is_open()
                || crate::nui::captures_game_input())
        })?;
        let (busy, turned, under) = (others_typing.clone(), wheel, covered.clone());
        vm.function("input", "pressed", move |_, k: String| {
            let vk = key(&k).ok_or_else(|| mlua::Error::runtime(format!("no key `{k}`")))?;
            Ok(!console::is_open() && !crate::menu::is_open() && !crate::nui::captures_game_input() && !busy() && !under()
                && (mm.key_pressed(crate::keys::on_layout(vk)) || turned(&k)))
        })?;
        let (mm, busy, under) = (m.clone(), others_typing, covered);
        vm.function("input", "down", move |_, k: String| {
            let vk = key(&k).ok_or_else(|| mlua::Error::runtime(format!("no key `{k}`")))?;
            Ok(!console::is_open()
                && !crate::menu::is_open()
                && !crate::nui::captures_game_input()
                && !busy()
                && !under()
                && mm.key_down(crate::keys::on_layout(vk)))
        })?;

        let shared = self.shared.clone();
        let session = self.shared.clone();
        let mode = if crate::story::active(m) { "story" } else { "free" };
        vm.function("", "roster_session", move |lua, ()| {
            let s = session.borrow();
            let latency = s.view.as_ref().and_then(|v| v.server_rtt)
                .map(|r| r.as_millis().min(99_999) as u32);
            let server = crate::browse::current_name();
            to_lua(lua, &serde_json::json!({ "mode": mode, "latency": latency, "server": server }))
        })?;
        let data = self.shared.clone();
        vm.function("player_data", "get", move |lua, (id, key): (u32, String)| {
            match data.borrow().player_data.get(id, &key) {
                Some(v) => to_lua(lua, v),
                None => Ok(Value::Nil),
            }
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
        vm.function("skin", "set", move |_, (model, preset): (String, Option<String>)| {
            let model = u64::from_str_radix(model.trim_start_matches("0x"), 16).map_err(|_| mlua::Error::runtime("not a model hash"))?;
            let preset = preset.map(|p| parse_preset(&p).ok_or_else(|| mlua::Error::runtime("not a preset key"))).transpose()?;
            crate::skin::become_model(model, preset);
            Ok(())
        })?;
        // The preset key of the look the player has now, to give back to `skin.set` later.
        let mm = m.clone();
        vm.function("skin", "preset", move |_, ()| {
            Ok(crate::skin::preset(&mm).flatten().map(|key| format!("{key:08x}")))
        })?;
        make_calls(vm)?;
        vm.function("skin", "reset", move |_, ()| {
            crate::skin::back();
            Ok(())
        })?;
        vm.function("skin", "current", move |_, ()| Ok(crate::skin::current().map(|model| format!("{model:016x}"))))?;
        // Ammo is the server's to hand out: a weapon arrives as the game gives
        // it, and a script fills the one in the player's hands when it wants
        // (a free-roam menu at once, a roleplay shop when ammo is bought).
        let mm = m.clone();
        vm.function("ammo", "fill", move |_, amount: Option<i64>| {
            let amount = match amount {
                None => None,
                Some(a) if (0..=AMMO_MOST).contains(&a) => Some(a as i32),
                Some(_) => return Err(mlua::Error::runtime("ammo is 0 to 9999")),
            };
            let Some(ped) = game::player_ped(&mm) else { return Ok(false) };
            let held = crate::world::weapon(&mm, ped);
            Ok(held != 0 && crate::world::fill_ammo(&mm, ped, held as u32, amount))
        })?;
        let mm = m.clone();
        vm.function("ammo", "count", move |_, ()| {
            let ammo = game::player_ped(&mm).and_then(|ped| {
                let held = crate::world::weapon(&mm, ped);
                (held != 0).then(|| crate::world::ammo_of(&mm, ped, held as u32))?
            });
            Ok(ammo.map_or((None, None), |(count, most)| (Some(count), most)))
        })?;

        // What this player holds. Read from the game each call; nothing is kept.
        let mm = m.clone();
        vm.function("weapon", "current", move |_, ()| {
            Ok(game::player_ped(&mm).and_then(|ped| weapon_hex(crate::world::weapon(&mm, ped))))
        })?;
        // Takes a weapon from this player only: true, or false and why.
        let mm = m.clone();
        vm.function("weapon", "remove", move |_, weapon: String| {
            let hash = weapon_hash(&weapon)
                .ok_or_else(|| mlua::Error::runtime("weapon.remove: a weapon's hash, as weapon.current gives it"))?;
            if hash == UNARMED {
                return Ok((false, Some("bare hands")));
            }
            if !crate::story::free(&mm) {
                return Ok((false, Some("not in free roam")));
            }
            let Some(ped) = game::player_ped(&mm) else { return Ok((false, Some("no player"))) };
            // Not seen in the game yet: a weapon taken from the dead or from
            // a ped in a car (drawn for a drive-by). Refused until it is.
            if crate::combat::dead() || crate::world::is_dead(&mm, ped) {
                return Ok((false, Some("dead")));
            }
            if game::in_any_vehicle(&mm, ped) != Some(false) {
                return Ok((false, Some("in car")));
            }
            Ok(match crate::world::remove_weapon(&mm, ped, hash) {
                Some(true) => (true, None),
                Some(false) => (false, Some("the game would not take it")),
                None => (false, Some("not carried")),
            })
        })?;
        map_api(vm, &m)?;
        anim_api(vm)?;
        car_api(vm, m)?;
        phone_api(vm)?;
        text_api(vm)?;
        #[cfg(windows)]
        radio_api(vm)?;
        sound_api(vm, m)?;
        let mm = m.clone();
        vm.function("", "waypoint", move |lua, ()| {
            use mlua::IntoLuaMulti;
            if let Some(point) = current_waypoint(&mm) {
                return (point.x, point.y, point.z).into_lua_multi(lua);
            }
            Value::Nil.into_lua_multi(lua)
        })?;
        // Going to a place (`crate::tp`, in stages when it is far).
        let from = b.name.clone();
        type To = (f32, f32, f32, Option<bool>, Option<Table>);
        let tm = m.clone();
        vm.function("teleport", "to", move |_, (x, y, z, ground, opts): To| {
            if ![x, y, z].iter().all(|v| v.is_finite() && v.abs() < 100_000.0) {
                return Err(mlua::Error::runtime("not a place"));
            }
            // No sky camera, and no longer than finding the ground takes.
            let direct = match &opts {
                Some(o) => o.get::<Option<bool>>("direct")?.unwrap_or(false),
                None => false,
            };
            // Exactly there at once: no trip at all (`/tp x y z`).
            let exact = match &opts {
                Some(o) => o.get::<Option<bool>>("exact")?.unwrap_or(false),
                None => false,
            };
            if exact {
                crate::tp::ask_exact(&tm, x, y, z, &from);
            } else if ground == Some(true) {
                crate::tp::ask_ground(x, y, direct, &from);
            } else {
                crate::tp::ask_at(x, y, z, direct, &from);
            }
            Ok(())
        })?;
        vm.function("teleport", "busy", move |_, ()| Ok(crate::tp::pending()))?;
        let owner = vm.name().to_owned();
        vm.function("noclip", "set", move |_, on: bool| {
            crate::noclip::set(&owner, on);
            Ok(())
        })?;
        vm.function("noclip", "on", move |_, ()| Ok(crate::noclip::on()))?;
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
        // The server's own radio station (`server_radio`): its name (nil with
        // none on the air, or with server radio switched off here), whether
        // the car is tuned to it, and tuning the car we drive.
        vm.function("station", "name", |_, ()| Ok(crate::server_radio::name()))?;
        vm.function("station", "tuned", |_, ()| Ok(crate::server_radio::tuned()))?;
        {
            let m = m.clone();
            vm.function("station", "tune", move |_, on: bool| {
                Ok(match crate::server_radio::tune(&m, on) {
                    Ok(()) => (true, None),
                    Err(why) => (false, Some(why)),
                })
            })?;
        }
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
            // `/clearwanted`: our stars and the chase, on the next tick;
            // false outside free roam or without a character.
            let m = m.clone();
            vm.function("", "clear_wanted", move |_, ()| Ok(crate::wanted::ask_clear(&m)))?;
            // `/neverwanted`: stars held at 0 in free roam until it is off.
            vm.function("", "never_wanted", |_, on: bool| {
                crate::wanted::set_never(on);
                Ok(true)
            })?;
        }
        let files = b.files.clone();
        vm.function("files", "read", move |_, path: String| Ok(files.get(&path).cloned()))?;
        vm.set("CLIENT", true)?;
        Ok(())
    }
}

/// The widest circle `car.clear_street` clears (m).
const STREET_REACH: f64 = 100.0;

/// `car.repair()` and `car.flip()` for the car you drive, and `car.health()`
/// and `car.handling()` for the car you are in. A call that cannot be done
/// answers false and why.
/// No request is kept, so nothing is given back when the resource stops or
/// fails to start. `car.unlock_keys()` and `car.lock_keys()` too, by the same
/// rules (see `car_keys`): they keep only the clears after an unlock, which
/// go when the resource stops.
fn car_functions(vm: &Vm, shared: &Rc<RefCell<Shared>>, m: &Mod) -> Result<(), String> {
    let act = |action: &'static str| {
        let (shared, m) = (shared.clone(), m.clone());
        move |_: &mlua::Lua, ()| {
            let sh = shared.borrow();
            Ok(
                match crate::damage::tools::act(&m, sh.view.as_deref(), action) {
                    Ok(()) => (true, None),
                    Err(why) => (false, Some(why)),
                },
            )
        }
    };
    vm.function("car", "repair", act("fix"))?;
    vm.function("car", "flip", act("flip"))?;
    // The game's key lock on the car we drive, by `car.repair`'s rules for
    // whose car it is. Nothing is held but the two clears after an unlock,
    // which go when the resource stops.
    {
        let (shared, m, owner) = (shared.clone(), m.clone(), vm.name().to_owned());
        vm.function("car", "unlock_keys", move |_, ()| {
            let sh = shared.borrow();
            Ok(match crate::car_keys::unlock_keys(&m, sh.view.as_deref(), &owner) {
                Ok(()) => (true, None),
                Err(why) => (false, Some(why)),
            })
        })?;
    }
    {
        let (shared, m) = (shared.clone(), m.clone());
        vm.function("car", "lock_keys", move |_, ()| {
            let sh = shared.borrow();
            Ok(match crate::car_keys::lock_keys(&m, sh.view.as_deref()) {
                Ok(()) => (true, None),
                Err(why) => (false, Some(why)),
            })
        })?;
    }
    let mm = m.clone();
    vm.function("car", "clear_street", move |_, (radius, at): (f64, Option<Table>)| {
        if !(1.0..=STREET_REACH).contains(&radius) {
            return Err(mlua::Error::runtime("car.clear_street: the radius is 1 to 100 metres"));
        }
        let at = at
            .map(|t| {
                let part = |k: &str| {
                    let v = t.get::<f64>(k).ok().filter(|v| v.is_finite());
                    v.map(|v| v as f32).ok_or_else(|| mlua::Error::runtime("car.clear_street: at is {x = , y = , z = }"))
                };
                Ok::<_, mlua::Error>(larp_mod_api::Vector3::new(part("x")?, part("y")?, part("z")?))
            })
            .transpose()?;
        Ok(match crate::race::clear_street(&mm, at, radius as f32) {
            Ok(cleared) => (Value::Integer(cleared as i64), None),
            Err(why) => (Value::Boolean(false), Some(why)),
        })
    })?;
    car_door_functions(vm, shared, m)?;
    car_tune_functions(vm, shared, m)?;
    let handling_m = m.clone();
    {
        let (shared, m) = (shared.clone(), m.clone());
        // `car.fit(looks [, remove])`: true and how many items (removals and
        // additions) were sent to the game, or false and why. `looks` is a list of parts, or `{kit?, parts}` as
        // `car.looks()` and the server's `car_looks` give it.
        vm.function("car", "fit", move |lua, (looks, remove): (mlua::Table, Option<mlua::Table>)| {
            let answer = fit_args(&looks, remove.as_ref()).and_then(|(kit, add, remove)| {
                let sh = shared.borrow();
                crate::damage::tools::fit(&m, sh.view.as_deref(), kit, &add, &remove)
            });
            fit_answer(lua, answer)
        })?;
    }
    {
        let m = m.clone();
        // `car.looks()`: `{kit, parts = {{slot, item}, ...}}` in hex, the shape
        // `set_car_looks` takes, or nil.
        vm.function("car", "looks", move |lua, ()| {
            let Some((kit, parts)) = crate::damage::tools::looks(&m) else {
                return Ok(mlua::Value::Nil);
            };
            let t = lua.create_table()?;
            t.set("kit", format!("{kit:x}"))?;
            let list = lua.create_table()?;
            for (slot, item) in parts {
                list.push(lua.create_sequence_from([format!("{slot:x}"), format!("{item:x}")])?)?;
            }
            t.set("parts", list)?;
            Ok(mlua::Value::Table(t))
        })?;
    }
    {
        let m = m.clone();
        vm.function("car", "model", move |_, ()| Ok(crate::damage::tools::model(&m)))?;
    }
    let m = m.clone();
    vm.function("car", "health", move |lua, ()| {
        let Some((body, parts)) = crate::damage::tools::health(&m) else {
            return Ok(None);
        };
        let t = lua.create_table()?;
        t.set("body", body)?;
        t.set("parts", parts)?;
        Ok(Some(t))
    })?;
    vm.function("car", "handling", move |lua, ()| {
        Ok(match crate::car_handling_read::current(&handling_m) {
            Ok((reading, model)) => (
                mlua::Value::Table(handling_table(lua, &reading, model)?),
                None,
            ),
            Err(why) => (mlua::Value::Boolean(false), Some(why)),
        })
    })
}

/// `car.door([car,] door, open)` and `car.doors([car])`: a door of a car whose
/// state our game sends, and which doors are open (see `car_doors`). The
/// first answers true, or false and why. Nothing is held, and a call for a
/// door that is as asked costs the game nothing, so every frame is safe.
fn car_door_functions(vm: &Vm, shared: &Rc<RefCell<Shared>>, m: &Mod) -> Result<(), String> {
    let (sh, mm) = (shared.clone(), m.clone());
    vm.function("car", "door", move |_, (a, b, c): (Value, Value, Value)| {
        let (obj, door, open) =
            crate::car_doors::parse_door(&a, &b, &c).map_err(mlua::Error::runtime)?;
        let (view, now) = (sh.borrow(), std::time::Instant::now());
        let done = crate::car_doors::set(&mm, view.view.as_deref(), obj, door, open, now);
        Ok(match done {
            Ok(()) => (true, None),
            Err(why) => (false, Some(why.why())),
        })
    })?;
    let (sh, mm) = (shared.clone(), m.clone());
    vm.function("car", "doors", move |lua, obj: Value| {
        let obj = crate::car_doors::obj_id(&obj).map_err(mlua::Error::runtime)?;
        let view = sh.borrow();
        let Some(open) = crate::car_doors::read(&mm, view.view.as_deref(), obj) else {
            return Ok(None);
        };
        let t = lua.create_table()?;
        for (i, name) in crate::car_doors::names(open).into_iter().enumerate() {
            t.set(i + 1, name)?;
        }
        Ok(Some(t))
    })
}

/// `car.tune({power?, top?, grip?})` and `car.tuned()`: the power, the top
/// speed and the grip of the car you drive (see `car_tune`; `grip` corrects the
/// car's path every frame and is not tyre grip). The tune is kept while the
/// resource runs and goes with it, so a resource that stops or fails to start
/// leaves no car tuned (`Rt::stop`, `drop_claims`). `car.tune` answers true,
/// and why as a second value when part of it does not go on the vehicle driven
/// now: a `grip` (other than 1.0) out of a road car is dropped and the rest set,
/// and power and top speed out of a road car or motorbike are kept for the next.
fn car_tune_functions(vm: &Vm, shared: &Rc<RefCell<Shared>>, m: &Mod) -> Result<(), String> {
    let owner = vm.name().to_owned();
    let (shared, m) = (shared.clone(), m.clone());
    vm.function("car", "tune", move |_, v: Value| {
        let tune = crate::car_tune::parse(&v).map_err(mlua::Error::runtime)?;
        let (tune, why) = crate::car_tune::check(&m, shared.borrow().view.as_deref(), tune);
        crate::car_tune::set(&owner, tune);
        Ok((true, why))
    })?;
    vm.function("car", "tuned", |lua, ()| {
        let t = crate::car_tune::wanted();
        if t.is_empty() {
            return Ok(None);
        }
        let out = lua.create_table()?;
        out.set("power", t.power)?;
        out.set("top", t.top)?;
        out.set("grip", t.grip)?;
        Ok(Some(out))
    })
}

/// What `car.handling()` gives for one read: a table per section, each field a
/// plain number (a vector is `{x, y, z}`). `missing` lists sections this car's
/// map did not give, only when there are some. `probe` (addresses, as hex
/// strings) is there only when `SIXM_HANDLING_TRACE=1` was set at game start.
fn handling_table(
    lua: &mlua::Lua,
    r: &crate::car_handling_read::Reading,
    model: Option<u64>,
) -> mlua::Result<Table> {
    use crate::car_handling_read::Val;
    let out = lua.create_table()?;
    for (name, fields) in &r.sections {
        let section = lua.create_table()?;
        for (field, v) in fields {
            match v {
                Val::Num(n) => section.set(*field, f64::from(*n))?,
                Val::Whole(n) => section.set(*field, i64::from(*n))?,
                Val::Vec3([x, y, z]) => {
                    let t = lua.create_table()?;
                    t.set("x", f64::from(*x))?;
                    t.set("y", f64::from(*y))?;
                    t.set("z", f64::from(*z))?;
                    section.set(*field, t)?;
                }
            }
        }
        out.set(*name, section)?;
    }
    if !r.missing.is_empty() {
        out.set("missing", lua.create_sequence_from(r.missing.iter().copied())?)?;
    }
    if crate::car_handling_read::trace_on() {
        let p = &r.probe;
        let probe = lua.create_table()?;
        probe.set("model", model.map(|m| format!("{m:#x}")))?;
        probe.set("c17", format!("{:#x}", p.c17))?;
        probe.set("list", format!("{:#x}", p.list))?;
        probe.set("c10_is_drivetrain", p.c10_is_drivetrain)?;
        if let Some(words) = p.gear_words {
            probe.set("gear_words", lua.create_sequence_from(words.map(|w| format!("{w:#x}")))?)?;
        }
        probe.set("suspension_box", p.box_slot.map(|a| format!("{a:#x}")))?;
        if let Some(words) = p.box_array_words {
            let words = words.map(|w| format!("{w:#x}"));
            probe.set("box_array_words", lua.create_sequence_from(words)?)?;
        }
        probe.set("axle_word", p.axle_word.map(|w| format!("{w:#x}")))?;
        let slots = lua.create_table()?;
        for (name, at) in &p.slots {
            slots.set(*name, format!("{at:#x}"))?;
        }
        probe.set("slots", slots)?;
        out.set("probe", probe)?;
    }
    Ok(out)
}

/// What a script receives from `car.fit`: `true` and how many items were sent,
/// or `false` and why (nothing at all could be sent is a why, not `true, 0`).
fn fit_answer(lua: &mlua::Lua, answer: Result<usize, &'static str>) -> mlua::Result<(bool, mlua::Value)> {
    Ok(match answer {
        Ok(n) => (true, mlua::Value::Integer(n as i64)),
        Err(why) => (false, mlua::Value::String(lua.create_string(why)?)),
    })
}

/// `car.fit`'s arguments: an optional kit and the items to add and remove.
/// A list entry is a hex string (an item) or a `{slot, item}` pair.
fn fit_args(looks: &mlua::Table, remove: Option<&mlua::Table>) -> Result<(Option<u32>, Vec<u32>, Vec<u32>), &'static str> {
    let entries = |list: &mlua::Table| -> Result<Vec<Vec<String>>, &'static str> {
        let bad = "Each part is a hex string or a {slot, item} pair of hex strings.";
        // Length first: a table can hold one huge string 256 times over.
        let hash = |s: &mlua::String| -> Result<String, &'static str> {
            if s.as_bytes().len() > "0x00000000".len() {
                return Err(bad);
            }
            Ok(s.to_str().map_err(|_| bad)?.to_string())
        };
        if list.raw_len() > crate::damage::tools::MAX_FIT_ITEMS {
            return Err("Too many items.");
        }
        let mut out = Vec::new();
        for v in list.clone().sequence_values::<mlua::Value>() {
            if out.len() == crate::damage::tools::MAX_FIT_ITEMS {
                return Err("Too many items.");
            }
            out.push(match v.map_err(|_| bad)? {
                mlua::Value::String(s) => vec![hash(&s)?],
                mlua::Value::Table(t) => {
                    let mut part = Vec::with_capacity(2);
                    for v in t.sequence_values::<mlua::Value>() {
                        match v {
                            Ok(mlua::Value::String(s)) if part.len() < 2 => part.push(hash(&s)?),
                            _ => return Err(bad),
                        }
                    }
                    if part.is_empty() {
                        return Err(bad);
                    }
                    part
                }
                _ => return Err(bad),
            });
        }
        Ok(out)
    };
    let (kit, add) = match looks.raw_get::<mlua::Value>("parts").map_err(|_| "Give a list of parts.")? {
        mlua::Value::Table(parts) => {
            let kit = match looks.raw_get::<mlua::Value>("kit").map_err(|_| "The kit is a hex string.")? {
                mlua::Value::String(k) => Some(
                    (k.as_bytes().len() <= "0x00000000".len())
                        .then(|| k.to_str().ok().and_then(|k| crate::damage::tools::hex_hash(&k)))
                        .flatten()
                        .ok_or("The kit is not up to 8 hex digits.")?,
                ),
                mlua::Value::Nil => None,
                _ => return Err("The kit is a hex string."),
            };
            (kit, entries(&parts)?)
        }
        mlua::Value::Nil => {
            // A kit that is not checked would let the items go on any car.
            if !matches!(looks.raw_get::<mlua::Value>("kit"), Ok(mlua::Value::Nil)) {
                return Err("A kit goes with parts: {kit = ..., parts = {...}}.");
            }
            (None, entries(looks)?)
        }
        _ => return Err("Give a list of parts."),
    };
    let add = crate::damage::tools::fit_items(&add)?;
    let remove = match remove { Some(r) => crate::damage::tools::fit_items(&entries(r)?)?, None => Vec::new() };
    Ok((kit, add, remove))
}

#[test]
fn car_fit_takes_what_car_looks_and_car_looks_give() {
    let lua = mlua::Lua::new();
    let t = |code: &str| lua.load(code).eval::<mlua::Table>().unwrap();
    // A plain list of items, and a list to remove first.
    assert_eq!(fit_args(&t(r#"{"5945925", "0x2345c806"}"#), Some(&t(r#"{"888559ca"}"#))),
        Ok((None, vec![0x05945925, 0x2345c806], vec![0x888559ca])));
    // `car_looks` / `car.looks()` shape: kit and {slot, item} pairs, hex as `{:x}` writes it.
    assert_eq!(fit_args(&t(r#"{kit = "b15d46ff", parts = {{"805d8f10", "5945925"}, {"fdb508cb", "c3a1"}}}"#), None),
        Ok((Some(0xb15d46ff), vec![0x05945925, 0xc3a1], vec![])));
    assert!(fit_args(&t(r#"{1234}"#), None).is_err(), "numbers are not hex strings");
    assert!(fit_args(&t(r#"{kit = 5, parts = {}}"#), None).is_err(), "a kit as a number");
    assert!(fit_args(&t(r#"{kit = "zz", parts = {}}"#), None).is_err(), "a kit that is not hex");
    assert_eq!(fit_args(&t(r#"{kit = string.rep("a", 1000000), parts = {"5945925"}}"#), None),
        Err("The kit is not up to 8 hex digits."), "a kit over 10 bytes");
    assert!(fit_args(&t(r#"{parts = "5945925"}"#), None).is_err(), "parts that are not a list");
    assert!(fit_args(&t(r#"{kit = "b15d46ff", "5945925"}"#), None).is_err(), "a kit beside a plain list");
    assert!(fit_args(&t(r#"{kit = "b15d46ff"}"#), Some(&t(r#"{"888559ca"}"#))).is_err(), "a kit and only removals");
    assert!(fit_args(&t(r#"{{"1", "2", "3"}}"#), None).is_err(), "three hashes in one part");
    assert!(fit_args(&t(r#"{{"805d8f10", 5945925}}"#), None).is_err(), "a number in a pair");
    assert!(fit_args(&t(r#"{{}}"#), None).is_err(), "an empty part");
    let long = "Each part is a hex string or a {slot, item} pair of hex strings.";
    assert_eq!(fit_args(&t(r#"{"0x123456789"}"#), None), Err(long), "an item over 10 bytes");
    assert_eq!(fit_args(&t(r#"{{string.rep("a", 1000000), "5945925"}}"#), None), Err(long), "a slot over 10 bytes");
    assert_eq!(fit_args(&t(r#"{"5945925"}"#), Some(&t(r#"{string.rep("a", 1000000)}"#))), Err(long), "a removal over 10 bytes");
    assert!(fit_args(&t(r#"(function() local l = {} for i = 1, 257 do l[i] = "1" end return l end)()"#), None).is_err(), "more than 256 parts");
}

#[test]
fn a_script_gets_false_and_why_when_car_fit_could_send_nothing() {
    // `car.fit`'s own path after the car checks: its arguments, the calls (here
    // refused or let through as `sent` says), and the answer handed to Lua.
    let lua = mlua::Lua::new();
    let fit = lua.create_function(|lua, (looks, remove, sent): (mlua::Table, Option<mlua::Table>, String)| {
        let answer = fit_args(&looks, remove.as_ref()).and_then(|(_, add, remove)| {
            crate::damage::tools::send_items(&add, &remove, |_, item| match sent.as_str() {
                "all" => true,
                "none" => false,
                _ => item == 0x05945925,
            })
        });
        fit_answer(lua, answer)
    }).unwrap();
    lua.globals().set("fit", fit).unwrap();
    lua.load(r#"
        local ok, why = fit({"5945925", "c3a1"}, {"888559ca"}, "none")
        assert(ok == false and why == "Nothing could be sent.", "every call refused: " .. tostring(ok) .. " " .. tostring(why))
        ok, why = fit({"5945925"}, nil, "none")
        assert(ok == false and why == "Nothing could be sent.", "one item, refused")
        local n
        ok, n = fit({"5945925", "c3a1"}, {"888559ca"}, "all")
        assert(ok == true and n == 3, "all sent: " .. tostring(n))
        ok, n = fit({"5945925", "c3a1"}, nil, "some")
        assert(ok == true and n == 1, "one of two sent: " .. tostring(n))
        ok, why = fit({"zz"}, nil, "all")
        assert(ok == false and type(why) == "string", "bad looks are still false and why")
    "#).exec().unwrap();
}

/// `map.load(name)`, `map.unload(name)` and `map.loaded(name)`: map parts
/// the game ships but keeps hidden until a mission asks for them. The game
/// looks them up by a 64-bit key (REQUEST_IPL_HASH and IS_IPL_ACTIVE_HASH
/// take a qword), not by a 32-bit name hash. A part stays as it is after the
/// resource stops: unload it yourself.
fn map_api(vm: &Vm, m: &Mod) -> Result<(), String> {
    use larp_mod_api::{Args, natives as n};
    let key = |what: &'static str, s: String| map_part(what, &s).map_err(mlua::Error::runtime);
    let mm = m.clone();
    vm.function("map", "load", move |_, part: String| {
        let k = key("map.load", part)?;
        Ok(mm.call(n::REQUEST_IPL_HASH, &Args::new().u64(k)).is_some())
    })?;
    let mm = m.clone();
    vm.function("map", "unload", move |_, part: String| {
        let k = key("map.unload", part)?;
        Ok(mm.call(n::REMOVE_IPL_HASH, &Args::new().u64(k)).is_some())
    })?;
    let mm = m.clone();
    vm.function("map", "loaded", move |_, part: String| {
        let k = key("map.loaded", part)?;
        Ok(mm.call(n::IS_IPL_ACTIVE_HASH, &Args::new().u64(k)).is_some_and(|r| r.bool()))
    })?;
    let (mm, owner) = (m.clone(), vm.name().to_owned());
    vm.function("map", "waypoint", waypoint_fn(move |place| {
        let ok = match place {
            Some((x, y, z)) => larp_mod_api::script::map::set_new_waypoint_at_coord(&mm, x, y, z, 0).is_some(),
            None => larp_mod_api::script::map::set_waypoint_off(&mm).is_some(),
        };
        if !ok {
            return (false, None);
        }
        let mut set = waypoint_set();
        let token = next_waypoint_token();
        *set = place.map(|(x, y, _)| Waypoint { owner: owner.clone(), at: [x, y], token, route: false });
        (true, place.map(|_| token))
    }))?;
    // `map.waypoint(x, y, z)` that lasts as long as the resource: when it
    // stops, the waypoint goes too, if it is still the one it set.
    let (mm, owner) = (m.clone(), vm.name().to_owned());
    vm.function("map", "route", move |_, (x, y, z): (f64, f64, f64)| {
        let Some((x, y, z)) = waypoint_place(&[Value::Number(x), Value::Number(y), Value::Number(z)]).map_err(mlua::Error::runtime)? else {
            return Ok((false, None));
        };
        if larp_mod_api::script::map::set_new_waypoint_at_coord(&mm, x, y, z, 0).is_none() {
            return Ok((false, None));
        }
        let token = next_waypoint_token();
        *waypoint_set() = Some(Waypoint { owner: owner.clone(), at: [x, y], token, route: true });
        Ok((true, Some(token)))
    })?;
    // Takes off the waypoint this resource set, only while it is still the
    // one the player has: not one the player or another resource set since.
    let (mm, owner) = (m.clone(), vm.name().to_owned());
    vm.function("map", "waypoint_release", move |_, token: Option<u64>| {
        let now = current_waypoint(&mm).map(|p| [p.x, p.y]);
        let mut set = waypoint_set();
        let mine = waypoint_still_mine(set.as_ref(), &owner, token, now);
        if set.as_ref().is_some_and(|w| w.owner == owner && token.is_none_or(|t| t == w.token)) {
            *set = None;
        }
        drop(set);
        Ok(mine && larp_mod_api::script::map::set_waypoint_off(&mm).is_some())
    })?;
    Ok(())
}

/// The waypoint a resource set last with `map.waypoint`, where, and the
/// number that call returned: which resource, and which of its calls, may
/// take it off again with `map.waypoint_release`.
struct Waypoint {
    owner: String,
    at: [f32; 2],
    token: u64,
    /// Set by `map.route`: it goes when its resource stops.
    route: bool,
}

/// The routes of stopped resources, by number, to take off at the next
/// tick (stopping has no game to call).
static ROUTES_ENDED: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());

/// Resource `owner` stops: the route it set with `map.route`, if it is
/// still the waypoint it set, goes at the next tick. A waypoint it set
/// with `map.waypoint` stays, as the player's.
fn end_route(owner: &str) {
    if let Some(w) = waypoint_set().as_ref().filter(|w| w.owner == owner && w.route) {
        ROUTES_ENDED.lock().unwrap_or_else(|e| e.into_inner()).push(w.token);
    }
}

/// Takes off the routes of resources that stopped, each only while it is
/// still the waypoint that resource set.
fn take_off_ended_routes(m: &Mod) {
    take_off_ended_routes_with(|| current_waypoint(m).map(|p| [p.x, p.y]), || {
        larp_mod_api::script::map::set_waypoint_off(m);
    });
}

/// `take_off_ended_routes` with the game's waypoint read by `now` and
/// taken off by `off`.
fn take_off_ended_routes_with(now: impl Fn() -> Option<[f32; 2]>, off: impl Fn()) {
    let ended = std::mem::take(&mut *ROUTES_ENDED.lock().unwrap_or_else(|e| e.into_inner()));
    for token in ended {
        let now = now();
        let mut set = waypoint_set();
        let Some(owner) = set.as_ref().filter(|w| w.token == token).map(|w| w.owner.clone()) else { continue };
        let still = waypoint_still_mine(set.as_ref(), &owner, Some(token), now);
        *set = None;
        drop(set);
        if still {
            off();
        }
    }
}

/// The number of the next waypoint set: it only goes up, whatever is
/// cleared, so an old route's number never names a newer waypoint.
fn next_waypoint_token() -> u64 {
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

/// A route goes with its resource, only while it is still that route's
/// waypoint; a waypoint set with `map.waypoint` stays.
#[test]
fn a_stopped_resources_route_is_marked_to_go_only_while_it_is_its_own() {
    let _one = WAYPOINT_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    let ended = || std::mem::take(&mut *ROUTES_ENDED.lock().unwrap_or_else(|e| e.into_inner()));
    ended();
    *waypoint_set() = Some(Waypoint { owner: "routes-a".into(), at: [1.0, 2.0], token: 900, route: true });
    end_route("routes-b");
    assert!(ended().is_empty(), "another resource's");
    end_route("routes-a");
    assert_eq!(ended(), vec![900]);
    *waypoint_set() = Some(Waypoint { owner: "routes-a".into(), at: [1.0, 2.0], token: 901, route: false });
    end_route("routes-a");
    assert!(ended().is_empty(), "map.waypoint's stays");
    *waypoint_set() = None;
}

/// The waypoint tests share the one waypoint record: one at a time.
#[cfg_attr(not(test), allow(dead_code))]
static WAYPOINT_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// An ended route goes at once when asked: the final stop asks right
/// after stopping every resource, with no tick to come. A waypoint set
/// between the stop and that call stays.
#[test]
fn ended_routes_go_when_taken_off_and_a_newer_waypoint_stays() {
    use std::cell::Cell;
    let _one = WAYPOINT_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    let _ = std::mem::take(&mut *ROUTES_ENDED.lock().unwrap_or_else(|e| e.into_inner()));
    let offs = Cell::new(0);
    *waypoint_set() = Some(Waypoint { owner: "routes-c".into(), at: [5.0, 6.0], token: 950, route: true });
    end_route("routes-c");
    take_off_ended_routes_with(|| Some([5.0, 6.0]), || offs.set(offs.get() + 1));
    assert_eq!(offs.get(), 1);
    assert!(waypoint_set().is_none());
    // Stopped, then another waypoint set before the route was taken off.
    *waypoint_set() = Some(Waypoint { owner: "routes-c".into(), at: [5.0, 6.0], token: 951, route: true });
    end_route("routes-c");
    *waypoint_set() = Some(Waypoint { owner: "routes-d".into(), at: [9.0, 9.0], token: 952, route: false });
    take_off_ended_routes_with(|| Some([9.0, 9.0]), || offs.set(offs.get() + 1));
    assert_eq!(offs.get(), 1, "the newer one stays");
    assert!(waypoint_set().is_some());
    *waypoint_set() = None;
}

#[test]
fn a_waypoint_number_is_never_given_twice() {
    let _one = WAYPOINT_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    let a = next_waypoint_token();
    // A clear in between changes nothing: the next is still newer.
    *waypoint_set() = None;
    let b = next_waypoint_token();
    assert!(b > a);
}

fn waypoint_set() -> std::sync::MutexGuard<'static, Option<Waypoint>> {
    static SET: std::sync::Mutex<Option<Waypoint>> = std::sync::Mutex::new(None);
    SET.lock().unwrap_or_else(|e| e.into_inner())
}

/// The player's waypoint now, as `waypoint()` reads it.
fn current_waypoint(m: &Mod) -> Option<larp_mod_api::Vector3> {
    let active = m.call(larp_mod_api::natives::IS_WAYPOINT_ACTIVE, &larp_mod_api::Args::new()).map(|r| r.int());
    read_marker(active, || larp_mod_api::script::map::get_waypoint_coords(m))
}

/// Whether the player's waypoint `now` is still the one `owner` set: no
/// other resource set one since, and it is where they put it (within a
/// metre; the game may move its height). Taken off or moved by the player:
/// not theirs any more. With `token`, only the waypoint of the call that
/// returned it: not a later one the same resource set.
fn waypoint_still_mine(set: Option<&Waypoint>, owner: &str, token: Option<u64>, now: Option<[f32; 2]>) -> bool {
    match (set, now) {
        (Some(w), Some(now)) => {
            w.owner == owner && token.is_none_or(|t| t == w.token) && (w.at[0] - now[0]).hypot(w.at[1] - now[1]) <= 1.0
        }
        _ => false,
    }
}

#[test]
fn a_resource_takes_off_only_the_waypoint_it_still_has() {
    let mine = Some(Waypoint { owner: "police".to_string(), at: [100.0, -50.0], token: 7, route: false });
    assert!(waypoint_still_mine(mine.as_ref(), "police", None, Some([100.4, -50.2])));
    assert!(waypoint_still_mine(mine.as_ref(), "police", Some(7), Some([100.0, -50.0])));
    // An older call's number: the resource set this one since (a blip's
    // route, then a waypoint of its own), and the old route leaves it.
    assert!(!waypoint_still_mine(mine.as_ref(), "police", Some(6), Some([100.0, -50.0])));
    // Another resource set the last one, or none was set.
    assert!(!waypoint_still_mine(mine.as_ref(), "taxi", None, Some([100.0, -50.0])));
    assert!(!waypoint_still_mine(None, "police", None, Some([100.0, -50.0])));
    // The player moved it or took it off.
    assert!(!waypoint_still_mine(mine.as_ref(), "police", None, Some([300.0, 20.0])));
    assert!(!waypoint_still_mine(mine.as_ref(), "police", None, None));
}

/// `map.waypoint` as Lua calls it: the arguments are checked as they came,
/// before `set` touches the waypoint, so a stray nil or extra argument
/// raises instead of clearing or moving the player's waypoint.
fn waypoint_fn(set: impl Fn(Option<(f32, f32, f32)>) -> (bool, Option<u64>)) -> impl Fn(&Lua, Variadic<Value>) -> mlua::Result<(bool, Option<u64>)> {
    move |_, args| Ok(set(waypoint_place(&args).map_err(mlua::Error::runtime)?))
}

/// `map.waypoint(x, y, z)` sets the player's waypoint, as a click on the
/// pause map does, so the game draws its GPS route there; `map.waypoint()`
/// takes it away. Exactly three numbers or nothing: no nil, string or extra.
fn waypoint_place(args: &[Value]) -> Result<Option<(f32, f32, f32)>, &'static str> {
    let num = |v: &Value| match *v {
        Value::Integer(i) => Some(i as f64),
        Value::Number(n) => Some(n),
        _ => None,
    }.filter(|n| n.is_finite() && n.abs() < 100_000.0);
    match args {
        [] => Ok(None),
        [x, y, z] => match (num(x), num(y), num(z)) {
            (Some(x), Some(y), Some(z)) => Ok(Some((x as f32, y as f32, z as f32))),
            _ => Err("map.waypoint: x, y and z, or nothing"),
        },
        _ => Err("map.waypoint: x, y and z, or nothing"),
    }
}

#[test]
fn map_waypoint_leaves_the_waypoint_alone_on_a_bad_call() {
    // The registered function itself, with `set` recording what the game would get.
    use std::{cell::RefCell, rc::Rc};
    let lua = Lua::new();
    let waypoint = Rc::new(RefCell::new(Some((1., 2., 3.))));
    let w = waypoint.clone();
    let f = lua.create_function(waypoint_fn(move |place| { *w.borrow_mut() = place; (true, None) })).unwrap();
    lua.globals().set("waypoint", f).unwrap();
    let call = |src: &str| lua.load(src).eval::<bool>();
    assert_eq!(call("return waypoint(-1731, -3975.8, 0.4)").unwrap(), true);
    assert_eq!(*waypoint.borrow(), Some((-1731., -3975.8, 0.4)));
    for bad in [
        "waypoint(nil)", "waypoint(nil, nil, nil)", "waypoint(1, 2, nil)", "waypoint(1, nil, 3)",
        "waypoint(1, 2, 3, 4)", "waypoint(1, 2, 3, nil)", "waypoint(nil, nil, nil, nil)", "waypoint(1, 2)", "waypoint(1)",
        "waypoint('1', 2, 3)", "waypoint(1, 2, '3')", "waypoint(true, 2, 3)", "waypoint({}, 2, 3)",
        "waypoint(0/0, 2, 3)", "waypoint(1, math.huge, 3)", "waypoint(1, 2, -100000)",
    ] {
        assert!(lua.load(bad).exec().is_err(), "{bad} should raise");
        assert_eq!(*waypoint.borrow(), Some((-1731., -3975.8, 0.4)), "{bad} changed the waypoint");
    }
    assert_eq!(call("return waypoint()").unwrap(), true);
    assert_eq!(*waypoint.borrow(), None);
}

/// `anim.play(dict, clip, {mode, duration, cancel_on_move})`,
/// `anim.stop([blend, dict, clip])`, `anim.playing()` and `anim.is(dict, clip)`: a clip on our own ped only, by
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
    vm.function(
        "anim",
        "stop",
        move |_, (blend, dict, clip): (Option<f32>, Option<String>, Option<String>)| {
            let blend = blend.unwrap_or(1.);
            Ok(match (dict, clip) {
                (None, None) => crate::anim::request_stop(&owner, blend),
                (Some(dict), Some(clip)) => {
                    crate::anim::request_stop_named(&owner, blend, &dict, &clip)
                }
                _ => {
                    return Err(mlua::Error::runtime(
                        "anim.stop: a dictionary and a clip, or neither",
                    ));
                }
            })
        },
    )?;
    let owner = vm.name().to_owned();
    vm.function("anim", "playing", move |_, ()| {
        Ok(crate::anim::playing_for(&owner))
    })?;
    let owner = vm.name().to_owned();
    vm.function("anim", "is", move |_, (dict, clip): (String, String)| {
        Ok(crate::anim::is_for(&owner, &dict, &clip))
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

/// `car.lights(opts)`, `car.lights()` and `car.engine(on)`: the lights, the
/// emergency light pattern and the engine of the car our player drives.
/// `opts` takes `headlights` (true or false), `indicators` ("off", "left",
/// "right" or "hazard") and `siren` (the pattern, 0 to 5: the lights only,
/// the sound is the driver's own siren button). A part left out is not this
/// resource's, and `car.lights({})` lets go of all of them. True when held,
/// false when we do not drive a car or a race has it. A resource's hold goes
/// when it stops, and when we leave the driver's seat. `car.lights()` reads
/// the car's lights, or nil. Both are cheap to call every frame.
/// `car.key_locked()` reads the game's key lock on the car we are in (see
/// `car_keys`); `car_functions` has the calls that change it.
fn car_api(vm: &Vm, m: &Mod) -> Result<(), String> {
    let (mm, owner) = (m.clone(), vm.name().to_owned());
    vm.function("car", "lights", move |lua, opts: Option<Table>| {
        let Some(opts) = opts else {
            let Some(now) = crate::car_lights::read(&mm) else {
                return Ok(Value::Nil);
            };
            let t = lua.create_table()?;
            if let Some(on) = now.headlights {
                t.set("headlights", on)?;
            }
            if let Some(mode) = now.indicators {
                t.set("indicators", indicator_name(mode))?;
            }
            if let Some(high) = now.high_beams { t.set("high_beams", high)?; }
            if let Some(level) = now.siren {
                t.set("siren", level)?;
            }
            return Ok(Value::Table(t));
        };
        let want = car_lights_from(&opts).map_err(mlua::Error::runtime)?;
        Ok(Value::Boolean(crate::car_lights::ask_lights(
            &mm, &owner, want,
        )))
    })?;
    let owner = vm.name().to_owned();
    // What this resource holds now, as `car.lights` takes it: one call can
    // change one part and keep the rest, for as long as the hold lasts.
    vm.function("car", "lights_held", move |lua, ()| {
        let held = crate::car_lights::held(&owner);
        let t = lua.create_table()?;
        if let Some(on) = held.headlights { t.set("headlights", on)?; }
        if let Some(high) = held.high_beams { t.set("high_beams", high)?; }
        if let Some(mode) = held.indicators { t.set("indicators", indicator_name(mode))?; }
        if let Some(level) = held.siren { t.set("siren", level)?; }
        Ok(t)
    })?;
    let (mm, owner) = (m.clone(), vm.name().to_owned());
    // A real boolean holds the engine; nil releases it without starting.
    vm.function("car", "engine", move |_, on: Value| {
        let on = match on {
            Value::Nil => None,
            Value::Boolean(on) => Some(on),
            _ => return Err(mlua::Error::runtime("car.engine: true, false, or nil to release")),
        };
        Ok(crate::car_lights::ask_engine(&mm, &owner, on))
    })?;
    // The game's key lock on the car we are in, read from any seat.
    let mm = m.clone();
    vm.function("car", "key_locked", move |_, ()| Ok(crate::car_keys::locked(&mm)))?;
    // Whether the local driver is pressing the horn (keyboard or controller).
    let mm = m.clone();
    vm.function("car", "horn", move |_, ()| Ok(crate::car_lights::horn(&mm)))
}

fn indicator_name(mode: crate::vehicle_lights::IndicatorMode) -> &'static str {
    use crate::vehicle_lights::IndicatorMode;
    match mode {
        IndicatorMode::Off => "off",
        IndicatorMode::Left => "left",
        IndicatorMode::Right => "right",
        IndicatorMode::Hazard => "hazard",
    }
}

/// `car.lights`'s options. Anything else is a mistake, not a guess.
fn car_lights_from(t: &Table) -> Result<crate::car_lights::Lights, String> {
    use crate::vehicle_lights::IndicatorMode;
    let mut lights = crate::car_lights::Lights::default();
    for pair in t.pairs::<Value, Value>() {
        let (key, value) = pair.map_err(|e| e.to_string())?;
        let Value::String(key) = key else {
            return Err("car.lights: options are headlights, high_beams, indicators and siren".into());
        };
        match (&*key.to_str().map_err(|e| e.to_string())?, value) {
            ("headlights", Value::Boolean(on)) => lights.headlights = Some(on),
            ("headlights", _) => return Err("car.lights: headlights is true or false".into()),
            ("high_beams", Value::Boolean(on)) => lights.high_beams = Some(on),
            ("high_beams", _) => return Err("car.lights: high_beams is true or false".into()),
            ("indicators", Value::String(s)) => {
                lights.indicators = Some(match &*s.to_str().map_err(|e| e.to_string())? {
                    "off" => IndicatorMode::Off,
                    "left" => IndicatorMode::Left,
                    "right" => IndicatorMode::Right,
                    "hazard" => IndicatorMode::Hazard,
                    _ => return Err(INDICATORS.into()),
                });
            }
            ("indicators", _) => return Err(INDICATORS.into()),
            ("siren", Value::Integer(n)) if (0..=5).contains(&n) => lights.siren = Some(n as u8),
            ("siren", Value::Number(n)) if n.fract() == 0. && (0. ..=5.).contains(&n) => {
                lights.siren = Some(n as u8);
            }
            ("siren", _) => return Err("car.lights: siren is a whole number from 0 to 5".into()),
            _ => return Err("car.lights: options are headlights, high_beams, indicators and siren".into()),
        }
    }
    Ok(lights)
}

const INDICATORS: &str = "car.lights: indicators is \"off\", \"left\", \"right\" or \"hazard\"";

/// `voice.radio_held()`, for every resource: true while this player talks on
/// the radio, that is while the frames being taken go out as radio, with either
/// Radio key; then a second value says which, `"radio"` or `"radio2"`. A read
/// only: it takes no input and cannot open the microphone, which only a held
/// Radio key does. False with voice off or no `voice` resource, and with a
/// server that never armed the key.
#[cfg(windows)]
fn radio_api(vm: &Vm) -> Result<(), String> {
    vm.function("voice", "radio_held", |_, ()| {
        Ok(radio_read(voice_running(), crate::voice::radio_key()))
    })
}

/// What `voice.radio_held()` returns: whether the player talks on the radio, then with which key.
/// Only `true` comes with a key; `false` has none.
#[cfg(windows)]
fn radio_read(running: bool, key: Option<&'static str>) -> (bool, Option<&'static str>) {
    let key = key.filter(|_| running);
    (key.is_some(), key)
}

/// `sound.play(file, opts?)`, `sound.stop(id)`, `sound.move(id, at)` and
/// `sound.playing(id)`: the resource's own `.opus` files from its `stream/`
/// folder ([`crate::stream_sounds`]), heard by this player only. Nothing goes
/// to other players: each player's own copy of the script plays its own.
fn sound_api(vm: &Vm, m: &Mod) -> Result<(), String> {
    fn point(t: &Table, what: &str) -> mlua::Result<[f32; 3]> {
        let get = |k: &str| t.get::<Option<f64>>(k).ok().flatten().filter(|v| v.is_finite());
        match (get("x"), get("y"), get("z")) {
            (Some(x), Some(y), Some(z)) => Ok([x as f32, y as f32, z as f32]),
            _ => Err(mlua::Error::runtime(format!("{what}: at is {{x = , y = , z = }}"))),
        }
    }
    let mm = m.clone();
    let owner = vm.name().to_owned();
    vm.function("sound", "play", move |_, (file, opts): (String, Option<Table>)| {
        let mut o = crate::stream_sounds::Options::default();
        if let Some(t) = opts {
            if let Some(at) = t.get::<Option<Table>>("at")? {
                o.at = Some(point(&at, "sound.play")?);
            }
            if let Some(r) = t.get::<Option<f64>>("range")? {
                let max = f64::from(crate::stream_sounds::RANGE_MAX);
                if !(1.0..=max).contains(&r) {
                    return Err(mlua::Error::runtime(format!("sound.play: range is 1 to {max} metres")));
                }
                o.range = r as f32;
            }
            if let Some(v) = t.get::<Option<f64>>("volume")? {
                if !(0.0..=1.0).contains(&v) {
                    return Err(mlua::Error::runtime("sound.play: volume is 0 to 1"));
                }
                o.volume = v as f32;
            }
            o.looped = t.get::<Option<bool>>("loop")?.unwrap_or(false);
        }
        Ok(match crate::stream_sounds::play(&mm, &owner, &file, o) {
            Ok(id) => (Value::Integer(i64::from(id)), None),
            Err(why) => (Value::Boolean(false), Some(why)),
        })
    })?;
    let owner = vm.name().to_owned();
    vm.function("sound", "stop", move |_, id: i64| {
        Ok(u32::try_from(id).is_ok_and(|id| crate::stream_sounds::stop(&owner, id)))
    })?;
    let owner = vm.name().to_owned();
    vm.function("sound", "move", move |_, (id, at): (i64, Table)| {
        let at = point(&at, "sound.move")?;
        Ok(u32::try_from(id).is_ok_and(|id| crate::stream_sounds::place(&owner, id, at)))
    })?;
    let owner = vm.name().to_owned();
    vm.function("sound", "playing", move |_, id: i64| {
        Ok(u32::try_from(id).is_ok_and(|id| crate::stream_sounds::playing(&owner, id)))
    })
}

/// `phone.available()`, `phone.take(app, on)` and `phone.events()`: the
/// game's own phone. A resource takes a stock app (its tile id as 8 hex
/// digits): launching it opens nothing in the game and comes to the
/// resource as a `taken` event, so it can show its own app in its place.
/// Purely local; what an app does is still the server's to decide.
fn phone_api(vm: &Vm) -> Result<(), String> {
    vm.function("phone", "available", |_, ()| Ok(crate::game_phone::available()))?;
    // The phone in the player's hand: its state number (-1 away) and the
    // state's name, nil for a number not seen yet; nil, nil before the game
    // has been read.
    vm.function("phone", "state", |_, ()| {
        Ok(crate::phone_held::state().map_or((None, None), |s| (Some(s), crate::phone_held::name(s))))
    })?;
    let owner = vm.name().to_owned();
    vm.function("phone", "take", move |_, (app, on): (String, Option<bool>)| {
        let app = crate::game_phone::parse_app(&app)
            .ok_or_else(|| mlua::Error::runtime("app: the tile id as 8 hex digits"))?;
        crate::game_phone::take(&owner, app, on.unwrap_or(true)).map_err(mlua::Error::runtime)
    })?;
    // An app of the resource's in the game phone's home grid: `name` its key,
    // `words` the tile's name, `icon` a stock app whose icon it shows. Its
    // launch comes as a `taken` event with the returned id. With `screen` (a
    // stock app's id) the tile opens that app's screen instead: its rows come
    // as `row`/`select` events of the returned id, and `phone.screen_texts`
    // gives it its words while it is open.
    let owner = vm.name().to_owned();
    vm.function(
        "phone",
        "app_add",
        move |_, (name, words, icon, screen): (String, String, Option<String>, Option<String>)| {
            let stock = |v: Option<String>, what: &str| match v {
                Some(i) => crate::game_phone::parse_app(&i)
                    .filter(|a| crate::game_phone::known_stock(*a))
                    .ok_or_else(|| mlua::Error::runtime(format!("{what}: a stock app's id as 8 hex digits"))),
                None => Ok(0),
            };
            let screen = stock(screen, "screen")?;
            let icon = match stock(icon, "icon")? {
                0 => screen,
                i => i,
            };
            crate::game_home::app_add(&owner, &name, &words, icon, false, screen)
                .map(|id| format!("{id:08x}"))
                .map_err(mlua::Error::runtime)
        },
    )?;
    // A picture from a PNG the resource sent as base64 text (bundles carry
    // text): its key, for `phone.app_icon`. Local to this game only.
    let owner = vm.name().to_owned();
    vm.function("phone", "picture", move |_, (name, data): (String, String)| {
        use base64::Engine as _;
        if data.len() > 1_400_000 {
            return Err(mlua::Error::runtime("picture: at most 1 MB of PNG"));
        }
        let clean: String = data.chars().filter(|c| !c.is_ascii_whitespace()).collect();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(clean.as_bytes())
            .map_err(|e| mlua::Error::runtime(format!("picture: not base64: {e}")))?;
        crate::game_picture::load(&owner, &name, &bytes)
            .map(|key| format!("{key:016x}"))
            .map_err(mlua::Error::runtime)
    })?;
    let owner = vm.name().to_owned();
    vm.function("phone", "app_icon", move |_, (name, key): (String, String)| {
        let key = u64::from_str_radix(key.trim_start_matches("0x"), 16)
            .ok()
            .filter(|k| *k != 0)
            .ok_or_else(|| mlua::Error::runtime("key: a picture's key from phone.picture"))?;
        crate::game_home::app_icon(&owner, &name, key).map_err(mlua::Error::runtime)
    })?;
    // A picture of the borrowed screen (the title's key) shown as one of ours
    // (a key from phone.picture) while the app is open; nil: the title's again.
    let owner = vm.name().to_owned();
    vm.function("phone", "screen_picture", move |_, (name, from, to): (String, String, Option<String>)| {
        let key = |k: &str| u64::from_str_radix(k.trim_start_matches("0x"), 16).ok().filter(|k| *k != 0);
        let from = key(&from).ok_or_else(|| mlua::Error::runtime("from: the screen's picture key, 16 hex digits"))?;
        let to = match to {
            Some(t) => key(&t).ok_or_else(|| mlua::Error::runtime("to: a picture's key from phone.picture"))?,
            None => 0,
        };
        crate::game_home::screen_picture(&owner, &name, from, to).map_err(mlua::Error::runtime)
    })?;
    // The albums an app borrowing the Gallery shows, and nothing else: a list
    // of { title = words, cover = key?, photos = { key, ... } } (keys from
    // phone.picture; no cover: the first photo).
    let owner = vm.name().to_owned();
    vm.function("phone", "screen_gallery", move |_, (name, albums): (String, mlua::Table)| {
        let key = |k: &str| u64::from_str_radix(k.trim_start_matches("0x"), 16).ok().filter(|k| *k != 0);
        let mut list = Vec::new();
        for album in albums.sequence_values::<mlua::Table>() {
            let album = album?;
            let title: String = album.get("title")?;
            let cover = match album.get::<Option<String>>("cover")? {
                Some(c) => key(&c).ok_or_else(|| mlua::Error::runtime("cover: a picture's key from phone.picture"))?,
                None => 0,
            };
            let mut photos = Vec::new();
            if let Some(t) = album.get::<Option<mlua::Table>>("photos")? {
                for p in t.sequence_values::<String>() {
                    photos.push(key(&p?).ok_or_else(|| mlua::Error::runtime("photos: keys from phone.picture"))?);
                }
            }
            list.push((title, cover, photos));
        }
        crate::game_home::screen_gallery(&owner, &name, list).map_err(mlua::Error::runtime)
    })?;
    // Extra rows (0 to 2) the app's borrowed Settings screen shows.
    let owner = vm.name().to_owned();
    vm.function("phone", "screen_rows", move |_, (name, extra): (String, u8)| {
        crate::game_home::screen_rows(&owner, &name, extra).map_err(mlua::Error::runtime)
    })?;
    // The rows of an app's list page (its row 1 opens it): up to 11 words,
    // an empty table for no list.
    let owner = vm.name().to_owned();
    vm.function("phone", "screen_list", move |_, (name, rows): (String, mlua::Table)| {
        let mut list = Vec::new();
        for words in rows.sequence_values::<String>() {
            let words = words?;
            if words.len() > 256 {
                return Err(mlua::Error::runtime("rows: at most 256 bytes each"));
            }
            list.push(words);
        }
        crate::game_home::screen_list(&owner, &name, list).map_err(mlua::Error::runtime)
    })?;
    // The words an app's borrowed screen shows while it is open: a table of
    // label (8 hex digits or a name) = words.
    let owner = vm.name().to_owned();
    vm.function("phone", "screen_texts", move |_, (name, texts): (String, mlua::Table)| {
        let mut list = Vec::new();
        for pair in texts.pairs::<String, String>() {
            let (label, words) = pair?;
            let label = crate::game_text::parse_label(&label).ok_or_else(|| mlua::Error::runtime("label: 8 hex digits or a label name"))?;
            if words.len() > 256 {
                return Err(mlua::Error::runtime("words: at most 256 bytes"));
            }
            list.push((label, words));
        }
        crate::game_home::screen_texts(&owner, &name, list).map_err(mlua::Error::runtime)
    })?;
    let owner = vm.name().to_owned();
    vm.function("phone", "app_remove", move |_, name: String| Ok(crate::game_home::app_remove(&owner, &name)))?;
    let owner = vm.name().to_owned();
    vm.function("phone", "hide", move |_, (app, on): (String, Option<bool>)| {
        let app = crate::game_phone::parse_app(&app)
            .filter(|a| crate::game_phone::known_stock(*a))
            .ok_or_else(|| mlua::Error::runtime("app: a stock app's id as 8 hex digits"))?;
        crate::game_home::hide(&owner, app, on.unwrap_or(true)).map_err(mlua::Error::runtime)
    })?;
    // The choices made in `app` (a stock app id or one of the resource's
    // own tiles' ids) stop reaching the game and come as `select` events.
    let owner = vm.name().to_owned();
    vm.function("phone", "capture", move |_, (app, on): (String, Option<bool>)| {
        let app = crate::game_phone::parse_app(&app).ok_or_else(|| mlua::Error::runtime("app: 8 hex digits"))?;
        crate::game_phone::capture(&owner, app, on.unwrap_or(true)).map_err(mlua::Error::runtime)
    })?;
    let owner = vm.name().to_owned();
    vm.function("phone", "events", move |lua, ()| {
        let list = lua.create_table()?;
        for (i, e) in crate::game_phone::events_for(&owner).into_iter().enumerate() {
            let t = lua.create_table()?;
            t.set("kind", e.kind.name())?;
            t.set("app", format!("{:08x}", e.app))?;
            t.set("index", e.raw[1])?;
            t.set("id", format!("{:08x}", e.raw[2]))?;
            t.set("list", e.list)?;
            list.set(i + 1, t)?;
        }
        Ok(list)
    })
}

/// `text.set(label, words)`, `text.clear(label)` and `text.get(label)`: the
/// game's own texts with other words (an app's name in the game's phone, the
/// rows of a screen it borrows). A label is 8 hex digits or its name. Each
/// label is one resource's at a time; all go back when it stops. Local only.
fn text_api(vm: &Vm) -> Result<(), String> {
    let bad = || mlua::Error::runtime("label: 8 hex digits or a label name");
    let owner = vm.name().to_owned();
    vm.function("text", "set", move |_, (label, words): (String, String)| {
        let label = crate::game_text::parse_label(&label).ok_or_else(bad)?;
        crate::game_text::set(&owner, label, &words).map_err(mlua::Error::runtime)
    })?;
    let owner = vm.name().to_owned();
    vm.function("text", "clear", move |_, label: String| {
        let label = crate::game_text::parse_label(&label).ok_or_else(bad)?;
        Ok(crate::game_text::clear(&owner, label))
    })?;
    vm.function("text", "get", move |_, label: String| {
        let label = crate::game_text::parse_label(&label).ok_or_else(bad)?;
        Ok(crate::game_text::get(label))
    })?;
    vm.function("text", "label", |_, words: String| {
        crate::game_text::label(&words).map(|h| format!("{h:08x}")).map_err(mlua::Error::runtime)
    })?;
    vm.function("text", "hash", |_, name: String| {
        Ok(crate::game_text::parse_label(&name).map(|h| format!("{h:08x}")))
    })
}

#[cfg(test)]
mod car_tests;

#[cfg(test)]
mod ragdoll_tests;

#[cfg(test)]
mod seat_leave_tests {
    use super::leave_refusal;

    #[test]
    fn only_a_seated_player_free_to_move_is_asked_out() {
        assert_eq!(leave_refusal(Some(true), false, false, None), None);
        assert_eq!(leave_refusal(Some(false), false, false, None), Some("not in a vehicle"));
        assert_eq!(leave_refusal(None, false, false, None), Some("no native"));
        assert_eq!(leave_refusal(Some(true), true, false, None), Some("moving"));
        assert_eq!(leave_refusal(Some(true), false, true, None), Some("racing"));
        assert_eq!(leave_refusal(Some(true), false, false, Some("dead")), Some("dead"));
        // On foot says so, whatever else holds.
        assert_eq!(leave_refusal(Some(false), true, true, Some("dead")), Some("not in a vehicle"));
    }
}

#[cfg(test)]
mod door_tests;

#[cfg(test)]
mod tune_tests;
#[cfg(test)]
mod key_tests;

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
        rt.running.insert(
            "chat".into(),
            super::Running {
                vm: Rc::new(vm),
                hash: "same".into(),
            },
        );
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

    #[test]
    fn a_server_change_forgets_the_old_servers_player_data() {
        use super::Runtime;
        use serde_json::json;
        let mut rt = Runtime::default();
        let set = [json!("set"), json!(4), json!("salary"), json!(4200)];
        rt.shared.borrow_mut().player_data.apply(&set);
        assert!(rt.shared.borrow().player_data.get(4, "salary").is_some());
        // Switching servers: the old receiver's disconnect never arrives.
        rt.change_server();
        rt.finish_change(|_, _| {});
        assert!(rt.shared.borrow().player_data.get(4, "salary").is_none(),
            "the next server's resources must not read the previous server's values");
        // What the new server sends after the switch is kept.
        rt.shared.borrow_mut().player_data.apply(&[json!("set"), json!(4), json!("job"), json!("taxi")]);
        rt.finish_change(|_, _| unreachable!());
        assert!(rt.shared.borrow().player_data.get(4, "job").is_some());
    }

    use super::{
        Change, HEALTH_LIMIT, Json, Limits, LocalWantedEvent, REVIVE_RANGE, Rc, RefCell, Shared,
        Vm, from_page, health_amount, input_claims, label_calls, map_marks, map_numbers, map_part, ped_set,
        placed_peds, revive_point, run_started, wanted_calls, wanted_level_arg, weapon_hex,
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

    #[test]
    fn phone_state_gives_the_number_and_the_name_of_a_state_seen() {
        let vm = Vm::new("phone", Limits::CLIENT, |_| {}).unwrap();
        super::phone_api(&vm).unwrap();
        let read = |state| {
            crate::phone_held::set_read(state);
            vm.eval("local n, name = phone.state() return tostring(n) .. ' ' .. tostring(name)").unwrap()
        };
        assert_eq!(read(None), "nil nil");
        assert_eq!(read(Some(13)), "13 camera");
        assert_eq!(read(Some(-1)), "-1 away");
        assert_eq!(read(Some(7)), "7 nil");
        crate::phone_held::set_read(None);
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
        let other = crate::race::mark(5.0, 6.0, 7.0, "after", Some("Stop"), None).unwrap();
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

    fn ped_set_script(name: &str, shared: &Rc<RefCell<Shared>>) -> Vm {
        let vm = Vm::new(name, Limits::CLIENT, |_| {}).unwrap();
        ped_set(&vm, shared).unwrap();
        vm
    }

    fn want(frozen: bool, invincible: bool, pace: Option<f32>) -> crate::ped_flags::Want {
        crate::ped_flags::Want {
            frozen,
            invincible,
            pace,
        }
    }

    #[test]
    fn ped_set_keeps_what_a_resource_asks_and_nil_gives_it_all_back() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let asked = || shared.borrow().ped_asks.want();
        let cuffs = ped_set_script("cuffs", &shared);
        let zone = ped_set_script("zone", &shared);
        let ok = |vm: &Vm, code| assert_eq!(vm.eval(code).unwrap(), true, "{code}");
        ok(&cuffs, "ped.set({frozen = true, move = 0.6})");
        ok(&zone, "ped.set({invincible = true})");
        assert_eq!(asked(), want(true, true, Some(0.6)));
        // A call changes what it names: the rest stays as it was asked.
        ok(&cuffs, "ped.set({frozen = false})");
        assert_eq!(asked(), want(false, true, Some(0.6)));
        // An integer pace is a number too, and 1 is the game's own.
        ok(&cuffs, "ped.set({move = 1})");
        assert_eq!(asked().pace, None);
        // nil gives back what this resource asked, and only that.
        ok(&cuffs, "ped.set({frozen = true})");
        ok(&cuffs, "ped.set(nil)");
        assert_eq!(asked(), want(false, true, None));
    }

    #[test]
    fn ped_set_says_the_pace_has_no_effect_yet_and_nothing_else() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let vm = ped_set_script("cuffs", &shared);
        let said = |code: &str| vm.eval(&format!("local ok, why = {code} return tostring(ok) .. ' ' .. tostring(why)")).unwrap();
        assert_eq!(said("ped.set({move = 0.6})"), format!("true {PACE_UNSEEN_TEST}"));
        assert_eq!(said("ped.set({frozen = true, move = 1.15})"), format!("true {PACE_UNSEEN_TEST}"));
        // The game's own pace, and the asks that were seen working, say nothing more.
        assert_eq!(said("ped.set({move = 1})"), "true nil");
        assert_eq!(said("ped.set({frozen = true, invincible = true})"), "true nil");
        assert_eq!(said("ped.set(nil)"), "true nil");
        // The pace is still kept.
        vm.eval("ped.set({move = 0.8})").unwrap();
        assert_eq!(shared.borrow().ped_asks.want().pace, Some(0.8));
    }

    const PACE_UNSEEN_TEST: &str = "move: no effect on your own character seen in the game yet";

    #[test]
    fn ped_set_raises_on_what_it_does_not_take_and_keeps_nothing() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let vm = ped_set_script("cuffs", &shared);
        for code in [
            "ped.set({invisible = true})",
            "ped.set({frozen = 1})",
            "ped.set({invincible = 'yes'})",
            "ped.set({move = 0.49})",
            "ped.set({move = 1.16})",
            "ped.set({move = 0})",
            "ped.set({move = 0/0})",
            "ped.set({move = 1/0})",
            "ped.set({move = '1'})",
            "ped.set({1})",
            "ped.set({frozen = true, move = 2})",
            "ped.set(true)",
        ] {
            assert!(vm.eval(code).is_err(), "{code}");
            assert_eq!(
                shared.borrow().ped_asks.want(),
                want(false, false, None),
                "{code}"
            );
        }
        assert_eq!(vm.eval("ped.set({})").unwrap(), true);
    }

    #[test]
    fn what_a_resource_asked_of_the_player_goes_when_its_start_fails() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let vm = ped_set_script("cuffs", &shared);
        let other = ped_set_script("zone", &shared);
        other.eval("ped.set({move = 1.1})").unwrap();
        // The first script asks; a later one fails to load.
        let asks = "ped.set({frozen = true, invincible = true, move = 0.7})";
        vm.load("first", asks).unwrap();
        assert!(vm.load("second", "error('bad')").is_err());
        assert_eq!(shared.borrow().ped_asks.want(), want(true, true, Some(0.7)));
        shared.borrow_mut().release_failed_start("cuffs");
        // Another resource's stays.
        assert_eq!(
            shared.borrow().ped_asks.want(),
            want(false, false, Some(1.1))
        );
    }

    #[test]
    fn a_weapon_is_given_as_bare_hex_and_zero_is_nothing() {
        assert_eq!(weapon_hex(0x362c_337e).as_deref(), Some("362c337e"));
        assert_eq!(weapon_hex(0x0208_ac5f).as_deref(), Some("0208ac5f"), "padded as the weapons resource's names");
        assert_eq!(weapon_hex(0), None);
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
    fn map_parts_are_named_or_keyed() {
        assert_eq!(map_part("map.load", "d2ac78ddcc22801d"), Ok(0xd2ac_78dd_cc22_801d));
        assert_eq!(map_part("map.load", "0xD2AC78DDCC22801D"), Ok(0xd2ac_78dd_cc22_801d));
        assert_eq!(map_part("map.load", "int_ufo_1"), Ok(crate::game_picture::key_for("int_ufo_1")));
        for bad in ["", "two words", "x".repeat(129).as_str()] {
            assert!(map_part("map.unload", bad).is_err(), "{bad:?}");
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

    /// `camera.get()` gives degrees, with the heading turned into 0 to 360.
    #[test]
    fn the_camera_is_given_in_degrees() {
        use crate::world::Camera;
        let j = super::camera_json(&Camera {
            at: larp_mod_api::Vector3::new(1.0, 2.0, 3.0),
            pitch: -std::f32::consts::FRAC_PI_4,
            heading: -std::f32::consts::FRAC_PI_2,
            fov: 50.0,
        });
        let near = |k: &str, want: f64| assert!((j[k].as_f64().unwrap() - want).abs() < 1e-4, "{k}: {j}");
        near("x", 1.0);
        near("y", 2.0);
        near("z", 3.0);
        near("pitch", -45.0);
        near("heading", 270.0);
        near("fov", 50.0);
    }

    /// With no game to ask, `camera.get()` is nil and does not error.
    #[test]
    fn camera_get_is_nil_without_a_game() {
        use super::Runtime;
        let m = larp_mod_api::Mod::new(&bare_host::API, "camera-get-test").unwrap();
        let mut rt = Runtime::default();
        let bundle = larp_net::Bundle::new(
            "camera-get",
            vec!["main.luau".into()],
            [("main.luau".to_owned(), "seen = camera.get() == nil".to_owned())].into(),
        );
        rt.start(&m, bundle);
        assert_eq!(rt.running["camera-get"].vm.eval("return { seen }").unwrap(), serde_json::json!([true]));
    }

    /// Resources in the game call each other's functions once they run, and
    /// not before they have started well or after they stop.
    #[test]
    fn resources_call_each_other_while_they_run() {
        use super::Runtime;
        use serde_json::json;
        let m = larp_mod_api::Mod::new(&bare_host::API, "calls-test").unwrap();
        let mut rt = Runtime::default();
        let bundle = |name: &str, script: &str| {
            larp_net::Bundle::new(
                name,
                vec!["main.luau".into()],
                [("main.luau".to_owned(), script.to_owned())].into(),
            )
        };
        let ask = |rt: &Runtime, who: &str, what: &str| {
            rt.running[who]
                .vm
                .eval(&format!("local r, why = {what} return {{ r, why }}"))
                .unwrap()
        };
        rt.start(
            &m,
            bundle(
                "calls-bank",
                "provide('balance', function(who) return 40 end)",
            ),
        );
        rt.start(
            &m,
            bundle("calls-shop", "provide('hello', function() return 'hi' end)"),
        );
        assert_eq!(
            ask(&rt, "calls-shop", "call('calls-bank', 'balance')"),
            json!([40])
        );
        assert_eq!(
            ask(&rt, "calls-bank", "call('calls-shop', 'hello')"),
            json!(["hi"])
        );
        // A resource that provided before its start failed is not reachable.
        rt.start(
            &m,
            bundle(
                "calls-late",
                "provide('hi', function() return 1 end)\nerror('not today')",
            ),
        );
        assert!(!rt.running.contains_key("calls-late"));
        assert_eq!(
            ask(&rt, "calls-shop", "call('calls-late', 'hi')"),
            json!([null, "calls-late is not running"])
        );
        // Stopped: not reachable. Started again: reachable.
        rt.stop(&m, "calls-bank");
        assert_eq!(
            ask(&rt, "calls-shop", "call('calls-bank', 'balance')"),
            json!([null, "calls-bank is not running"])
        );
        rt.start(
            &m,
            bundle(
                "calls-bank",
                "provide('balance', function(who) return 40 end)",
            ),
        );
        assert_eq!(
            ask(&rt, "calls-shop", "call('calls-bank', 'balance')"),
            json!([40])
        );
        // A restart is the new code. A restart that fails leaves nothing running in the game (it stops the old first).
        rt.start(
            &m,
            bundle(
                "calls-bank",
                "provide('balance', function(who) return 41 end)",
            ),
        );
        assert_eq!(
            ask(&rt, "calls-shop", "call('calls-bank', 'balance')"),
            json!([41])
        );
        rt.start(&m, bundle("calls-bank", "this is not a script"));
        assert_eq!(
            ask(&rt, "calls-shop", "call('calls-bank', 'balance')"),
            json!([null, "calls-bank is not running"])
        );
        // Every resource stopping, as when the game leaves a server.
        for name in ["calls-shop"] {
            rt.stop(&m, name);
        }
        assert!(rt.running.is_empty());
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
                    vm: Rc::new(vm),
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
    fn stopping_a_resource_gives_back_what_it_asked_of_the_player() {
        use super::{Running, Runtime};
        let m = larp_mod_api::Mod::new(&bare_host::API, "ped-set-stop-test").unwrap();
        let mut rt = Runtime::default();
        for name in ["cuffs", "zone"] {
            let vm = ped_set_script(name, &rt.shared);
            vm.eval("ped.set({frozen = true, invincible = true, move = 0.8})")
                .unwrap();
            let hash = "same".into();
            rt.running.insert(
                name.into(),
                Running {
                    vm: Rc::new(vm),
                    hash,
                },
            );
        }
        rt.stop(&m, "cuffs");
        // The other still asks; the one that stopped asks nothing.
        assert!(rt.shared.borrow().ped_asks.want().frozen);
        rt.stop(&m, "zone");
        assert_eq!(rt.shared.borrow().ped_asks.want(), want(false, false, None));
    }

    /// The one look a client may want is global, so the tests that use it
    /// take turns.
    fn dressing_resource(owner: &str) -> std::sync::MutexGuard<'static, ()> {
        let turn = crate::outfit::OWN_TESTS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::outfit::script_reset_for_test();
        crate::outfit::script_want_for_test(owner);
        assert!(crate::outfit::script_wants(owner));
        turn
    }

    fn running(rt: &mut super::Runtime, name: &str) {
        let vm = Vm::new(name, Limits::CLIENT, |_| {}).unwrap();
        rt.running.insert(
            name.into(),
            super::Running {
                vm: vm.into(),
                hash: "same".into(),
            },
        );
    }

    #[test]
    fn stopping_a_resource_lets_go_of_the_look_it_dressed_the_player_in() {
        let m = larp_mod_api::Mod::new(&bare_host::API, "outfit-stop-test").unwrap();
        let mut rt = super::Runtime::default();
        let _turn = dressing_resource("outfit-shop");
        running(&mut rt, "outfit-shop");
        running(&mut rt, "outfit-other");
        // Another resource stopping leaves it alone.
        rt.stop(&m, "outfit-other");
        assert!(crate::outfit::script_wants("outfit-shop"));
        rt.stop(&m, "outfit-shop");
        assert!(!crate::outfit::script_wants("outfit-shop"));
        assert!(crate::outfit::script_putting_back());
        crate::outfit::script_reset_for_test();
    }

    #[test]
    fn a_start_that_failed_after_dressing_the_player_lets_go_of_the_look() {
        let _turn = dressing_resource("outfit-failed");
        let shared = Rc::new(RefCell::new(Shared::default()));
        super::drop_claims(&shared, "outfit-other");
        assert!(crate::outfit::script_wants("outfit-failed"));
        super::drop_claims(&shared, "outfit-failed");
        assert!(!crate::outfit::script_wants("outfit-failed"));
        assert!(crate::outfit::script_putting_back());
        crate::outfit::script_reset_for_test();
    }

    #[test]
    fn ending_the_connection_lets_go_of_every_look_a_resource_dressed() {
        let m = larp_mod_api::Mod::new(&bare_host::API, "outfit-leave-test").unwrap();
        let mut rt = super::Runtime::default();
        let _turn = dressing_resource("outfit-leave");
        running(&mut rt, "outfit-leave");
        rt.event(&m, None, super::Event::Disconnected("left".into()));
        assert!(rt.running.is_empty());
        assert!(!crate::outfit::script_wants("outfit-leave"));
        assert!(crate::outfit::script_putting_back());
        crate::outfit::script_reset_for_test();
    }

    #[test]
    fn a_script_that_errors_after_asking_keeps_its_look_only_until_the_resource_stops() {
        let m = larp_mod_api::Mod::new(&bare_host::API, "outfit-error-test").unwrap();
        let mut rt = super::Runtime::default();
        let _turn = dressing_resource("outfit-crashy");
        running(&mut rt, "outfit-crashy");
        // A handler that raises does not stop the resource, and does not
        // leave a look behind that nothing can end.
        assert!(
            rt.running["outfit-crashy"]
                .vm
                .load("boom", "error('boom')")
                .is_err()
        );
        assert!(crate::outfit::script_wants("outfit-crashy"));
        rt.stop(&m, "outfit-crashy");
        assert!(!crate::outfit::script_wants("outfit-crashy"));
        crate::outfit::script_reset_for_test();
    }

    #[test]
    fn skin_make_takes_pieces_as_peds_place_does_and_one_change_at_a_time() {
        let vm = Vm::new("make-lua", Limits::CLIENT, |_| {}).unwrap();
        super::make_calls(&vm).unwrap();
        crate::skin::reset_for_test();
        vm.load(
            "make",
            r#"
            assert(skin.made() == nil)
            for _, bad in {{'xyz'}, {}, 'c83bab95', {''}} do
                assert(not pcall(skin.make, '0c5b4035', bad))
            end
            assert(not pcall(skin.make, 'not hex', {'c83bab95'}))
            assert(skin.made() == nil, "nothing asked")
            assert(skin.make('0x0c5b4035', {'c83bab95', '5f119040:1e2f0834'}))
            assert(skin.made() == "making")
            local ok, why = skin.make('0c5b4035', {'c83bab95'})
            assert(not ok and why == "changing already")
            "#,
        )
        .unwrap();
        // The look is kept for it while it is wanted.
        let pieces = crate::outfit::made::pieces(&["c83bab95".into(), "5f119040:1e2f0834".into()]).unwrap();
        let key = crate::tailor::order(0x0c5b_4035, pieces);
        assert!(crate::skin::wants_look(key));
        crate::skin::reset_for_test();
    }

    #[test]
    fn skin_outfit_answers_false_with_a_reason_and_raises_on_the_wrong_kind_of_value() {
        let m = larp_mod_api::Mod::new(&bare_host::API, "outfit-lua-test").unwrap();
        let vm = Vm::new("outfit-lua", Limits::CLIENT, |_| {}).unwrap();
        super::outfit_calls(&vm, &m).unwrap();
        let _turn = crate::outfit::OWN_TESTS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::outfit::script_reset_for_test();
        vm.load(
            "looks",
            r#"
            local big = {}
            for i = 1, 40 do big[i] = i end
            local ok, why = skin.outfit({items = big})
            assert(ok == false and why:find("at most 32"), why)
            ok, why = skin.outfit({items = {}})
            assert(ok == false and why:find("no items"), why)
            ok, why = skin.outfit({items = {"0x11"}, variants = {{"0x12", 5}}})
            assert(ok == false and why:find("not in the items"), why)
            -- Fine to ask, nothing to dress on a game with no player.
            ok, why = skin.outfit({items = {"0x11", 18, "00000013"}, variants = {{"0x11", "0x5"}}})
            assert(ok == false and type(why) == "string", why)
            local look, again = skin.outfit()
            assert(look == nil and type(again) == "string")
            local on, asked = skin.outfit_done()
            assert(on == 0 and asked == 0)
            for _, bad in ipairs({"x", 5, {items = {0}}, {items = {{}}}, {items = {"zz"}},
                    {items = {"123456789"}}, {items = {-1}}, {items = 5}, {items = {1.5}},
                    {items = {1}, variants = {{1}}}, {items = {1}, variants = {5}}}) do
                assert(not pcall(skin.outfit, bad), tostring(bad))
            end
        "#,
        )
        .unwrap();
        crate::outfit::script_reset_for_test();
    }

    fn people_vm(name: &str, supported: bool) -> (Vm, Rc<RefCell<Shared>>) {
        let vm = Vm::new(name, Limits::CLIENT, |_| {}).unwrap();
        let shared = Rc::new(RefCell::new(Shared::default()));
        placed_peds(&vm, &shared, supported).unwrap();
        (vm, shared)
    }

    /// `n` people at `x`, 0, 0 as a Lua list.
    fn people(n: usize, x: usize) -> String {
        format!(
            "(function() local t = {{}} for i = 1, {n} do t[i] = {{x={x} + i, y=0, z=0, model='0c5b4035'}} end return t end)()"
        )
    }

    #[test]
    fn peds_place_takes_a_look_made_to_measure_and_turns_without_making_again() {
        let (vm, shared) = people_vm("shop", true);
        vm.load(
            "made",
            r#"
            function who(heading, face)
                return {{x=1, y=2, z=3, heading=heading, model='0c5b4035', pieces={face or 'c83bab95', '5f119040:1e2f0834'}}}
            end
            assert(peds.place(who(0)))
            local states, missing = peds.states()
            assert(#states == 1 and states[1] == "waiting" and missing[1] == false)
            for _, bad in {{'xyz'}, {}, {'1', '1:2'}, 'c83bab95', {''}} do
                assert(not pcall(peds.place, {{x=1, y=2, z=3, model='0c5b4035', pieces=bad}}))
            end
            assert(not pcall(peds.place, {{x=1, y=2, z=3, model='0c5b4035', preset='00000001', pieces={'1'}}}))
            "#,
        )
        .unwrap();
        let stamp = shared.borrow().placed_changed["shop"];
        // Turned as often as a mouse moves: the same person.
        vm.load("turn", "for i = 1, 90 do assert(peds.place(who(i))) end").unwrap();
        assert_eq!(shared.borrow().placed_peds["shop"][0].heading, 90.0);
        assert_eq!(shared.borrow().placed_changed["shop"], stamp);
        // Another face is another person, within the limit.
        vm.load("face", "assert(not peds.place(who(90, '00000001')))").unwrap();
        // The list read back says who can't be made, and what is missing.
        shared.borrow_mut().placed_states.insert(
            "shop".into(),
            vec![crate::race_organizers::PlacedState::Failed(Some(crate::tailor::Failed { why: "", unknown: vec![0xab] }))],
        );
        vm.load("failed", "local s, m = peds.states() assert(s[1] == 'failed' and m[1][1] == '000000ab')").unwrap();
    }

    #[test]
    fn peds_place_keeps_a_list_and_the_same_list_again_does_nothing() {
        let (vm, shared) = people_vm("shop", true);
        vm.load(
            "first",
            "assert(peds.place({{x=1, y=2, z=3, heading=90, model='0c5b4035'}}))",
        )
        .unwrap();
        assert_eq!(shared.borrow().placed_peds["shop"].len(), 1);
        let stamp = shared.borrow().placed_changed["shop"];
        // A script that says the same thing every frame costs the game
        // nothing: no new list, no new stamp, and no refusal.
        vm.load(
            "again",
            "for i = 1, 1000 do assert(peds.place({{x=1, y=2, z=3, heading=90, model='0c5b4035'}})) end",
        )
        .unwrap();
        assert_eq!(shared.borrow().placed_changed["shop"], stamp);
        assert_eq!(shared.borrow().placed_peds["shop"].len(), 1);
        // Clearing when nothing is placed is fine too.
        let (other, other_shared) = people_vm("bus", true);
        other.load("clear", "assert(peds.clear()); assert(peds.place({}))").unwrap();
        assert!(other_shared.borrow().placed_peds.is_empty());
        assert!(other_shared.borrow().placed_changed.is_empty());
    }

    #[test]
    fn peds_place_refuses_a_change_made_again_within_a_second() {
        let (vm, shared) = people_vm("shop", true);
        vm.load("first", &format!("assert(peds.place({}))", people(2, 0))).unwrap();
        // A different list a moment later: false, and why; the old list stays.
        vm.load(
            "second",
            &format!(
                "local ok, why = peds.place({}) assert(ok == false and why:find('second')) \
                 local ok2 = peds.place({{}}) assert(ok2 == false)",
                people(3, 10)
            ),
        )
        .unwrap();
        assert_eq!(shared.borrow().placed_peds["shop"].len(), 2);
        // Once it has aged a second, the change goes through.
        let aged = std::time::Instant::now() - crate::race_organizers::CHANGE_EVERY;
        shared.borrow_mut().placed_changed.insert("shop".into(), aged);
        vm.load("third", &format!("assert(peds.place({}))", people(3, 10))).unwrap();
        assert_eq!(shared.borrow().placed_peds["shop"].len(), 3);
        // Taking them away is never refused, however soon it comes.
        vm.load("clear", "assert(peds.clear())").unwrap();
        assert!(!shared.borrow().placed_peds.contains_key("shop"));
    }

    #[test]
    fn peds_place_dresses_its_people_and_new_clothes_dont_make_them_again() {
        let (vm, shared) = people_vm("shop", true);
        let one = |items: &str| format!("{{{{x=1, y=2, z=3, model='0c5b4035', items={{{items}}}, variants={{{{'0000001a', '000000c1'}}}}}}}}");
        vm.load("first", &format!("assert(peds.place({}))", one("'0000001a', '0000002b'"))).unwrap();
        {
            let sh = shared.borrow();
            assert!(sh.placed_peds["shop"][0].dressed);
            let look = sh.placed_clothes["shop"][0].as_ref().unwrap();
            assert_eq!(look.items, vec![0x1a, 0x2b]);
            assert_eq!(look.variants, vec![(0x1a, 0xc1)]);
        }
        let stamp = shared.borrow().placed_changed["shop"];
        // Other clothes at once: the person stays, refused only within a quarter of a second.
        let aged = std::time::Instant::now() - crate::race_organizers::DRESS_EVERY;
        shared.borrow_mut().placed_dressed.insert("shop".into(), aged);
        vm.load("other", &format!("assert(peds.place({}))", one("'0000001a', '0000003c'"))).unwrap();
        assert_eq!(shared.borrow().placed_changed["shop"], stamp, "not made again");
        assert_eq!(shared.borrow().placed_clothes["shop"][0].as_ref().unwrap().items, vec![0x1a, 0x3c]);
        vm.load(
            "soon",
            &format!("local ok, why = peds.place({}) assert(ok == false and why:find('quarter'))", one("'0000001a'")),
        )
        .unwrap();
        assert_eq!(shared.borrow().placed_clothes["shop"][0].as_ref().unwrap().items, vec![0x1a, 0x3c]);
        // The same clothes again every frame: nothing changes, nothing is refused.
        vm.load("again", &format!("for i = 1, 100 do assert(peds.place({})) end", one("'0000001a', '0000003c'"))).unwrap();
        // Without clothes it is another person: its own clothes don't come back.
        let aged = std::time::Instant::now() - crate::race_organizers::CHANGE_EVERY;
        shared.borrow_mut().placed_changed.insert("shop".into(), aged);
        vm.load("bare", "assert(peds.place({{x=1, y=2, z=3, model='0c5b4035'}}))").unwrap();
        assert!(!shared.borrow().placed_peds["shop"][0].dressed);
        assert_ne!(shared.borrow().placed_changed["shop"], aged);
        assert!(shared.borrow().placed_clothes["shop"][0].is_none());
        vm.load("clear", "assert(peds.clear())").unwrap();
        assert!(!shared.borrow().placed_clothes.contains_key("shop"));
    }

    #[test]
    fn peds_place_refuses_clothes_skin_outfit_would() {
        let (vm, shared) = people_vm("shop", true);
        let err = |code: &str| vm.load("bad", code).unwrap_err().to_string();
        assert!(err("peds.place({{x=1, y=2, z=3, model='0c5b4035', items={}}})").contains("no items"));
        assert!(err("peds.place({{x=1, y=2, z=3, model='0c5b4035', items={'0000001a'}, variants={{'0000002b', '00000001'}}}})")
            .contains("not in the items"));
        assert!(err("peds.place({{x=1, y=2, z=3, model='0c5b4035', items='0000001a'}})").contains("list"));
        assert!(!shared.borrow().placed_peds.contains_key("shop"));
    }

    #[test]
    fn peds_place_refuses_a_bad_list_and_keeps_the_old_one() {
        let (vm, shared) = people_vm("shop", true);
        vm.load("first", &format!("assert(peds.place({}))", people(1, 0))).unwrap();
        let err = |code: &str| vm.load("bad", code).unwrap_err().to_string();
        assert!(err(&format!("peds.place({})", people(17, 0))).contains("at most 16"));
        assert!(err("peds.place({{x=1, y=2, z=3}})").contains("model"));
        assert!(err("peds.place({{x=1, y=2, z=3, model='zz'}})").contains("hex"));
        assert!(!err("peds.place('x')").is_empty());
        assert_eq!(shared.borrow().placed_peds["shop"].len(), 1);
    }

    #[test]
    fn peds_place_shares_the_games_sixty_four_with_the_race_and_other_resources() {
        let (vm, shared) = people_vm("shop", true);
        let one = crate::race_organizers::Want { at: [0.0; 3], heading: 0.0, model: 1, preset: None, dressed: false, look: None };
        let want = |n: usize| vec![one; n];
        {
            let mut s = shared.borrow_mut();
            s.race_organizers = want(40);
            s.placed_peds.insert("bus".into(), want(8));
        }
        // 40 + 8 + 16 is the 64: it fits.
        vm.load("fits", &format!("assert(peds.place({}))", people(16, 0))).unwrap();
        // Another resource, one more: refused, and why; nothing of its is kept.
        let cab = Vm::new("cab", Limits::CLIENT, |_| {}).unwrap();
        placed_peds(&cab, &shared, true).unwrap();
        cab.load("full", &format!("local ok, why = peds.place({}) assert(ok == false and why:find('64'))", people(1, 100)))
            .unwrap();
        assert!(!shared.borrow().placed_peds.contains_key("cab"));
        assert!(!shared.borrow().placed_changed.contains_key("cab"), "a refusal does not count as a change");
        // The shop gives a person back: that one fits, and the one after not.
        shared.borrow_mut().placed_changed.clear();
        vm.load("fewer", &format!("assert(peds.place({}))", people(15, 0))).unwrap();
        cab.load("one", &format!("assert(peds.place({}))", people(1, 100))).unwrap();
        shared.borrow_mut().placed_changed.remove("cab");
        cab.load("two", &format!("local ok = peds.place({}) assert(ok == false)", people(2, 100))).unwrap();
        // The race's own list is cut to what is left, never the other way.
        assert_eq!(shared.borrow().race_room(), 64 - 15 - 1 - 8);
    }

    #[test]
    fn the_race_has_the_games_sixty_four_less_what_resources_placed() {
        let mut shared = Shared::default();
        assert_eq!(shared.race_room(), 64);
        let one = crate::race_organizers::Want { at: [0.0; 3], heading: 0.0, model: 1, preset: None, dressed: false, look: None };
        shared.placed_peds.insert("shop".into(), vec![one; 30]);
        assert_eq!(shared.race_room(), 34);
        shared.placed_peds.insert("bus".into(), vec![one; 16]);
        assert_eq!(shared.race_room(), 18);
        // More than the game has (never placed, as `fits` refuses it) is no room, not a wrap.
        shared.placed_peds.insert("cab".into(), vec![one; 60]);
        assert_eq!(shared.race_room(), 0);
    }

    #[test]
    fn peds_place_without_the_natives_keeps_nothing() {
        let (vm, shared) = people_vm("shop", false);
        vm.load("first", &format!("local ok, why = peds.place({}) assert(ok == false and why)", people(2, 0))).unwrap();
        assert!(shared.borrow().placed_peds.is_empty());
        assert!(shared.borrow().placed_changed.is_empty());
    }

    #[test]
    fn a_failed_start_takes_its_people_away_and_leaves_the_others() {
        let (vm, shared) = people_vm("taxi", true);
        let other = crate::race_organizers::Want { at: [1.0; 3], heading: 0.0, model: 2, preset: None, dressed: false, look: None };
        shared.borrow_mut().placed_peds.insert("bus".into(), vec![other]);
        // The first script places people; a later one fails to load.
        vm.load("first", &format!("assert(peds.place({}))", people(2, 0))).unwrap();
        assert!(vm.load("second", "error('bad')").is_err());
        assert!(shared.borrow().placed_peds.contains_key("taxi"));
        shared.borrow_mut().release_failed_start("taxi");
        let s = shared.borrow();
        assert!(!s.placed_peds.contains_key("taxi") && !s.placed_changed.contains_key("taxi"));
        assert_eq!(s.placed_peds["bus"], [other]);
    }

    #[test]
    fn stopping_a_resource_takes_its_people_away_and_leaves_the_others() {
        use super::{Running, Runtime};
        use crate::race_organizers::Want;
        let m = larp_mod_api::Mod::new(&bare_host::API, "stop-people-test").unwrap();
        let mut rt = Runtime::default();
        let taxi = larp_mod_api::Guid { low: 7, high: 1 };
        let bus = larp_mod_api::Guid { low: 8, high: 1 };
        let want = Want { at: [0.0; 3], heading: 0.0, model: 1, preset: None, dressed: false, look: None };
        for (name, ped) in [("people-stop-taxi", taxi), ("people-stop-bus", bus)] {
            let vm = Vm::new(name, Limits::CLIENT, |_| {}).unwrap();
            placed_peds(&vm, &rt.shared, true).unwrap();
            vm.load("place", &format!("assert(peds.place({}))", people(1, 0))).unwrap();
            rt.running.insert(name.into(), Running { vm: vm.into(), hash: "same".into() });
            rt.placed_peds.stand(name, want, ped);
        }
        assert_eq!(rt.shared.borrow().placed_peds.len(), 2);
        rt.stop(&m, "people-stop-taxi");
        assert!(!rt.running.contains_key("people-stop-taxi"));
        {
            let s = rt.shared.borrow();
            assert!(!s.placed_peds.contains_key("people-stop-taxi"));
            assert!(!s.placed_changed.contains_key("people-stop-taxi"));
            assert!(s.placed_peds.contains_key("people-stop-bus"));
        }
        // Its person no longer stands for it: waiting to be removed, which
        // only happens to one that nothing else of sixm has.
        assert_eq!(rt.placed_peds.counts("people-stop-taxi"), (0, 1));
        assert_eq!(rt.placed_peds.counts("people-stop-bus"), (1, 0));
        // Leaving the server: every set is given up.
        rt.stop(&m, "people-stop-bus");
        rt.placed_peds.clear(&m);
        assert_eq!(rt.placed_peds.counts("people-stop-bus"), (0, 1));
        assert!(rt.shared.borrow().placed_peds.is_empty());
        // FasterMP unloading: nothing is left for a next turn.
        rt.placed_peds.unload(&m);
        assert_eq!(rt.placed_peds.counts("people-stop-taxi"), (0, 0));
    }

    #[test]
    fn turning_people_doesnt_keep_the_ones_before_them_longer() {
        use crate::race_organizers::{Organizers, Placed, Want};
        use std::collections::BTreeMap;
        let m = larp_mod_api::Mod::new(&bare_host::API, "turn-test").unwrap();
        let want = |x, heading| Want { at: [x, 0.0, 0.0], heading, model: 5, preset: None, dressed: false, look: Some(1) };
        let race = Organizers::default();
        let mut placed = Placed::default();
        let mut turn = |placed: &mut Placed, w| {
            placed.tick(&m, &race, &BTreeMap::from([("shop".to_owned(), vec![w])]), &BTreeMap::new(), |_| true);
            placed.waiting_until("shop")
        };
        placed.stand("shop", want(0.0, 0.0), larp_mod_api::Guid { low: 41, high: 1 });
        let first = turn(&mut placed, want(1.0, 0.0));
        assert_eq!(first.len(), 1, "in sight until the next one is");
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert_eq!(turn(&mut placed, want(1.0, 90.0)), first, "only turned");
        assert!(turn(&mut placed, want(2.0, 90.0)) > first, "someone else is asked for");
    }

    #[test]
    fn each_set_is_told_of_the_races_people_and_request_every_turn() {
        use crate::race_organizers::{Organizers, Placed, Want};
        use std::collections::BTreeMap;
        let m = larp_mod_api::Mod::new(&bare_host::API, "tick-told-test").unwrap();
        let (race_ped, shop_ped) = (larp_mod_api::Guid { low: 21, high: 1 }, larp_mod_api::Guid { low: 22, high: 1 });
        let want = Want { at: [0.0; 3], heading: 0.0, model: 1, preset: None, dressed: false, look: None };
        let mut placed = Placed::default();
        placed.stand("shop", want, shop_ped);
        let wants = BTreeMap::from([("shop".to_owned(), vec![want])]);
        let mut race = Organizers::default();
        race.stand(want, race_ped);
        placed.tick(&m, &race, &wants, &BTreeMap::new(), |_| true);
        let (held, asking) = placed.told_of("shop").unwrap();
        assert_eq!(held, std::collections::HashSet::from([race_ped]), "the race's person, not its own");
        assert!(!asking);
        // The race waiting on the game for a person holds the set back.
        race.ask_for_test(Want { at: [5.0; 3], ..want });
        placed.tick(&m, &race, &wants, &BTreeMap::new(), |_| true);
        assert!(placed.told_of("shop").unwrap().1, "the race's request in flight");
        // Both stay as they were: the set's person is still standing.
        assert_eq!(placed.counts("shop"), (1, 0));
    }

    #[test]
    fn a_resource_that_is_not_running_has_no_set_and_its_people_are_taken_down() {
        use crate::race_organizers::{Organizers, Placed, Want};
        use std::collections::BTreeMap;
        let m = larp_mod_api::Mod::new(&bare_host::API, "tick-running-test").unwrap();
        let ped = larp_mod_api::Guid { low: 23, high: 1 };
        let want = Want { at: [0.0; 3], heading: 0.0, model: 1, preset: None, dressed: false, look: None };
        let race = Organizers::default();
        let mut placed = Placed::default();
        // A list left behind by a resource that is not running makes no set.
        let wants = BTreeMap::from([("ghost".to_owned(), vec![want])]);
        placed.tick(&m, &race, &wants, &BTreeMap::new(), |_| false);
        assert!(!placed.has_set("ghost"));
        // A running resource gets one, and keeps its person while it runs.
        placed.stand("shop", want, ped);
        let wants = BTreeMap::from([("shop".to_owned(), vec![want])]);
        placed.tick(&m, &race, &wants, &BTreeMap::new(), |_| true);
        assert_eq!(placed.counts("shop"), (1, 0));
        // It stops with its list still there: its person is let go of, not kept.
        placed.tick(&m, &race, &wants, &BTreeMap::new(), |_| false);
        assert_eq!(placed.counts("shop"), (0, 1));
    }

    /// A VM named `name` with `label.*`, as a resource has them.
    fn labeller(name: &str) -> Vm {
        let vm = Vm::new(name, Limits::CLIENT, |_| {}).unwrap();
        label_calls(&vm).unwrap();
        vm
    }

    #[test]
    fn label_set_and_clear_take_a_string_or_a_whole_number() {
        let vm = labeller("label-test-calls");
        vm.load(
            "first",
            r#"
            label.set("door", {x=1, y=2, z=3, text="Open"})
            label.set("door", {x=1, y=2, z=3, text="Open"})
            assert(not pcall(label.set, 7, {x=1, y=2, z=3, text="Seven", range=500}))
            label.set(7, {x=1, y=2, z=3, text="Seven", range=50, color={0, 100, 255}, size=1.5, height=2})
            label.set(8.0, {x=1, y=2, z=3, text="Eight"})
            assert(label.clear("nothing") == false)
            "#,
        )
        .unwrap();
        // "door" twice is one; 8.0 is the whole number 8.
        assert_eq!(crate::labels::count("label-test-calls"), 3);
        vm.load(
            "second",
            r#"
            assert(label.clear("door") == true)
            assert(label.clear("door") == false)
            assert(label.clear(7) == true)
            assert(label.clear(8) == true)
            "#,
        )
        .unwrap();
        assert_eq!(crate::labels::count("label-test-calls"), 0);
    }

    #[test]
    fn label_set_refuses_what_it_cannot_draw() {
        let vm = labeller("label-test-refused");
        vm.load(
            "bad",
            r#"
            local ok = {x=1, y=2, z=3, text="Hi"}
            local function bad(id, t) assert(not pcall(label.set, id, t)) end
            bad(true, ok)
            bad(1.5, ok)
            bad(0/0, ok)
            bad("", ok)
            bad(string.rep("i", 65), ok)
            bad("a", {x=1, y=2, z=3})
            bad("a", {x=1, y=2, z=3, text=""})
            bad("a", {x=1, y=2, z=3, text=string.rep("t", 65)})
            bad("a", {x=1, y=2, text="Hi"})
            bad("a", {x=1/0, y=2, z=3, text="Hi"})
            bad("a", {x=1, y=2, z=3, text="Hi", range=0})
            bad("a", {x=1, y=2, z=3, text="Hi", range=-1})
            assert(not pcall(label.set, "a"))
            "#,
        )
        .unwrap();
        assert_eq!(crate::labels::count("label-test-refused"), 0);
    }

    #[test]
    fn a_resource_has_32_labels_and_the_33rd_is_refused() {
        let vm = labeller("label-test-limit");
        vm.load(
            "fill",
            r#"
            for i = 1, 32 do label.set(i, {x=i, y=0, z=0, text="x"}) end
            assert(not pcall(label.set, 33, {x=0, y=0, z=0, text="x"}))
            -- One that is there can change, and room opens when one goes.
            label.set(1, {x=9, y=0, z=0, text="y"})
            label.clear(2)
            label.set(33, {x=0, y=0, z=0, text="x"})
            "#,
        )
        .unwrap();
        assert_eq!(crate::labels::count("label-test-limit"), 32);
        crate::labels::release("label-test-limit");
    }

    #[test]
    fn two_resources_can_both_use_the_id_shop() {
        let (a, b) = (labeller("label-test-a"), labeller("label-test-b"));
        a.load("a", r#"label.set("shop", {x=1, y=2, z=3, text="A"})"#)
            .unwrap();
        b.load("b", r#"label.set("shop", {x=4, y=5, z=6, text="B"})"#)
            .unwrap();
        assert_eq!(crate::labels::count("label-test-a"), 1);
        assert_eq!(crate::labels::count("label-test-b"), 1);
        // One's clear leaves the other's.
        a.load("a2", r#"assert(label.clear("shop"))"#).unwrap();
        assert_eq!(crate::labels::count("label-test-a"), 0);
        assert_eq!(crate::labels::count("label-test-b"), 1);
        crate::labels::release("label-test-b");
    }

    #[test]
    fn a_failed_start_takes_its_labels_away_and_leaves_the_others() {
        let (taxi, bus) = (labeller("label-test-taxi"), labeller("label-test-bus"));
        bus.load("bus", r#"label.set(1, {x=1, y=2, z=3, text="Stop"})"#)
            .unwrap();
        taxi.load("first", r#"label.set(1, {x=1, y=2, z=3, text="Rank"})"#)
            .unwrap();
        assert!(taxi.load("second", "error('bad')").is_err());
        assert_eq!(crate::labels::count("label-test-taxi"), 1);
        let shared = Rc::new(RefCell::new(Shared::default()));
        shared.borrow_mut().release_failed_start("label-test-taxi");
        assert_eq!(crate::labels::count("label-test-taxi"), 0);
        assert_eq!(crate::labels::count("label-test-bus"), 1);
        crate::labels::release("label-test-bus");
    }

    #[test]
    fn stopping_or_disconnecting_takes_a_resources_labels_away() {
        let m = larp_mod_api::Mod::new(&bare_host::API, "label-stop-test").unwrap();
        use super::{Running, Runtime};
        let mut rt = Runtime::default();
        for name in [
            "label-test-stop-a",
            "label-test-stop-b",
            "label-test-stop-c",
        ] {
            let vm = labeller(name);
            vm.load("l", r#"label.set(1, {x=1, y=2, z=3, text="Here"})"#)
                .unwrap();
            rt.running.insert(
                name.into(),
                Running {
                    vm: vm.into(),
                    hash: "same".into(),
                },
            );
        }
        rt.stop(&m, "label-test-stop-a");
        assert_eq!(crate::labels::count("label-test-stop-a"), 0);
        assert_eq!(crate::labels::count("label-test-stop-b"), 1);
        // The player leaves the server: what is running stops.
        rt.event(&m, None, larp_net::Event::Disconnected("gone".into()));
        assert_eq!(crate::labels::count("label-test-stop-b"), 0);
        assert_eq!(crate::labels::count("label-test-stop-c"), 0);
        assert!(rt.running.is_empty());
    }

    fn seat_vm(name: &str, shared: &Rc<RefCell<Shared>>) -> Vm {
        let vm = Vm::new(name, Limits::CLIENT, |_| {}).unwrap();
        super::seat_api(&vm, shared).unwrap();
        vm
    }

    /// What `seat.put(args)` answers, as "true/nil" or "false/why".
    fn seat_put(vm: &Vm, args: &str) -> String {
        let lua = "(function() local ok, why = seat.put(ARGS) return tostring(ok) .. '/' .. tostring(why) end)()";
        let said = vm.eval(&lua.replace("ARGS", args)).unwrap();
        said.as_str().unwrap().to_owned()
    }

    #[test]
    fn seat_put_keeps_one_request_and_refuses_what_it_must() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let taxi = seat_vm("taxi", &shared);
        let bus = seat_vm("bus", &shared);
        assert_eq!(seat_put(&taxi, "7"), "true/nil");
        // A new request from the same resource replaces the first.
        assert_eq!(seat_put(&taxi, "7, -1"), "true/nil");
        assert!(shared.borrow().seat.pending());
        // Another resource is refused while this one's is kept.
        let refused = "false/another resource is seating the player";
        assert_eq!(seat_put(&bus, "8"), refused);
        // Nil forgets only the asker's own.
        assert_eq!(seat_put(&bus, "nil"), "true/nil");
        assert!(shared.borrow().seat.pending());
        assert_eq!(seat_put(&taxi, "nil"), "true/nil");
        assert!(!shared.borrow().seat.pending());
        // The seat is -1 (the driver's) to the last passenger seat, a whole number.
        assert_eq!(seat_put(&taxi, "7, 14"), "true/nil");
        for bad in ["7, 15", "7, -2", "7, 1.5", "7, 'front'", "-1", "'car'"] {
            let code = format!("seat.put({bad})");
            assert!(taxi.load("bad", &code).is_err(), "{bad}");
        }
        assert!(shared.borrow().seat.pending(), "a bad call changes nothing");
    }

    #[test]
    fn seat_put_is_refused_while_the_race_has_the_seat_and_dropped_when_it_takes_it() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let taxi = seat_vm("taxi", &shared);
        // `race.seat(7)` called this frame, not yet seen by the tick.
        shared.borrow_mut().race_seat = Some(Some(7));
        assert_eq!(seat_put(&taxi, "5"), "false/a race has the player's seat");
        assert!(!shared.borrow().seat.pending());
        // `race.seat(nil)` this frame frees it, whatever the last frame said.
        {
            let mut s = shared.borrow_mut();
            s.race_seated = true;
            s.race_seat = Some(None);
        }
        assert_eq!(seat_put(&taxi, "5"), "true/nil");
        // Seen by the last frame's tick, nothing new this frame.
        {
            let mut s = shared.borrow_mut();
            s.seat.clear();
            s.race_seat = None;
        }
        assert_eq!(seat_put(&taxi, "5"), "false/a race has the player's seat");
        // The race lets go: it can ask again.
        shared.borrow_mut().race_seated = false;
        assert_eq!(seat_put(&taxi, "5"), "true/nil");
        // `race.seat(7)` this frame takes the request away on the tick, with no try.
        let mut s = shared.borrow_mut();
        s.race_seat = Some(Some(7));
        let race = s.race_holds();
        assert!(race);
        let now = std::time::Instant::now();
        let no_look = |_, _| unreachable!("no look while the race has it");
        let act = s.seat.step(now, race, false, no_look);
        assert_eq!(act, crate::seat::Act::Nothing);
        assert!(!s.seat.pending());
    }

    #[test]
    fn a_failed_start_or_a_stop_forgets_only_that_resources_seat() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let taxi = seat_vm("taxi", &shared);
        assert_eq!(seat_put(&taxi, "7"), "true/nil");
        shared.borrow_mut().release_failed_start("bus");
        // Another resource's failed start leaves it.
        assert!(shared.borrow().seat.pending());
        shared.borrow_mut().release_failed_start("taxi");
        assert!(!shared.borrow().seat.pending());
        // A stop: the same, through the runtime.
        let m = larp_mod_api::Mod::new(&bare_host::API, "seat-stop-test").unwrap();
        use super::{Running, Runtime};
        let mut rt = Runtime::default();
        let mut asked = Vec::new();
        for (name, car) in [("seat-stop-taxi", "7"), ("seat-stop-bus", "8")] {
            let vm = seat_vm(name, &rt.shared);
            asked.push(seat_put(&vm, car));
            let hash = "same".into();
            rt.running.insert(name.into(), Running { vm: vm.into(), hash });
        }
        // The first is kept; the second is refused while it is.
        let refused = "false/another resource is seating the player";
        assert_eq!(asked, ["true/nil", refused]);
        // Stopping the one that did not ask leaves the request.
        rt.stop(&m, "seat-stop-bus");
        assert!(rt.shared.borrow().seat.pending());
        rt.stop(&m, "seat-stop-taxi");
        assert!(!rt.shared.borrow().seat.pending());
    }

    /// A resource's VM with `screen.fade`, a clock the test sets and egui
    /// able to draw (or not).
    fn fader(
        name: &str,
        shared: &Rc<RefCell<Shared>>,
        can: fn() -> bool,
    ) -> (Vm, Rc<std::cell::Cell<f64>>) {
        let vm = Vm::new(name, Limits::CLIENT, |_| {}).unwrap();
        let clock = Rc::new(std::cell::Cell::new(0.0));
        let now = clock.clone();
        super::screen_fade(&vm, shared, Rc::new(move || now.get()), can, || SHOWN.with(|s| s.get())).unwrap();
        (vm, clock)
    }

    thread_local! {
        /// Whether the test's egui draws frames now.
        static SHOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    }

    fn dark(shared: &Rc<RefCell<Shared>>, now: f64) -> f32 {
        shared.borrow_mut().fades.alpha(now)
    }

    #[test]
    fn screen_fade_refuses_what_is_not_a_fade() {
        assert_eq!(super::fade_args(0.0, 0.0), Ok((0.0, 0.0)));
        assert_eq!(super::fade_args(1.0, 10_000.0), Ok((1.0, 10_000.0)));
        for to in [-0.1, 1.1, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(super::fade_args(to, 100.0).is_err(), "to {to}");
        }
        for ms in [-1.0, 10_000.5, f64::NAN, f64::INFINITY] {
            assert!(super::fade_args(0.5, ms).is_err(), "ms {ms}");
        }
        // From a script: it raises, and nothing is kept.
        let shared = Rc::new(RefCell::new(Shared::default()));
        let (vm, _) = fader("scene", &shared, || true);
        let bad = [
            "2, 100", "-1, 100", "0.5, -5", "0.5, 60000", "0/0, 100", "0.5, 1/0", "'a', 100", "0.5", "",
        ];
        for args in bad {
            let args = if args.is_empty() { String::new() } else { format!(", {args}") };
            let code = format!("assert(not pcall(screen.fade{args}))");
            vm.load("bad", &code).unwrap_or_else(|e| panic!("{args}: {e}"));
        }
        assert!(shared.borrow().fades.is_empty());
    }

    #[test]
    fn screen_fade_is_asked_for_and_gives_the_cover_over_time() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let (vm, clock) = fader("scene", &shared, || true);
        clock.set(5.0);
        vm.load("a", "assert(screen.fade(1, 1000) == true)").unwrap();
        assert!(shared.borrow().fades.has("scene"));
        assert_eq!(dark(&shared, 5.0), 0.0);
        assert!((dark(&shared, 5.5) - 0.5).abs() < 1e-4);
        assert_eq!(dark(&shared, 6.0), 1.0);
        // Back to clear from black.
        clock.set(7.0);
        vm.load("b", "assert(screen.fade(0, 2000))").unwrap();
        assert!((dark(&shared, 8.0) - 0.5).abs() < 1e-4);
        assert_eq!(dark(&shared, 9.0), 0.0);
        assert!(shared.borrow().fades.is_empty(), "clear again keeps nothing");
    }

    /// `screen.faded()` is the cover as drawn: none when it could not be
    /// drawn, the same after a repeated ask, and clear once it lifts itself.
    #[test]
    fn screen_faded_is_the_cover_as_it_is_drawn() {
        let read = |vm: &Vm| -> (f64, f64) {
            let v = vm.eval("return { screen.faded() }").unwrap();
            (v[0].as_f64().unwrap(), v[1].as_f64().unwrap())
        };
        let shared = Rc::new(RefCell::new(Shared::default()));
        let (vm, clock) = fader("scene", &shared, || true);
        assert_eq!(read(&vm), (0.0, 0.0));
        vm.load("a", "screen.fade(1, 1000)").unwrap();
        clock.set(0.5);
        assert_eq!(read(&vm), (0.5, 1.0));
        // Asked again, the cover goes on as it was.
        vm.load("b", "screen.fade(1, 1000)").unwrap();
        clock.set(1.0);
        assert_eq!(read(&vm), (1.0, 1.0));
        // Held past the safety bound, it lifts: clearing, and going clear.
        clock.set(1.0 + crate::ui::fade::HOLD + 0.5);
        let (a, to) = read(&vm);
        assert!(a > 0.0 && a < 1.0 && to == 0.0, "lifting: {a} {to}");
        clock.set(1.0 + crate::ui::fade::HOLD + 2.0);
        assert_eq!(read(&vm), (0.0, 0.0));
        // Another resource's cover is not this one's.
        let (other, _) = fader("other", &shared, || true);
        assert_eq!(read(&other), (0.0, 0.0));
        // Where egui does not draw, nothing is asked and nothing shows.
        let shared = Rc::new(RefCell::new(Shared::default()));
        let (blind, _) = fader("scene", &shared, || false);
        assert_eq!(blind.eval("return screen.fade(1, 0)").unwrap(), serde_json::json!(false));
        assert_eq!(read(&blind), (0.0, 0.0));
        // Taken before the first frame, and drawing then fails: never black.
        let shared = Rc::new(RefCell::new(Shared::default()));
        let (early, _) = fader("scene", &shared, || true);
        SHOWN.with(|s| s.set(false));
        assert_eq!(early.eval("return screen.fade(1, 0)").unwrap(), serde_json::json!(true));
        assert_eq!(read(&early), (0.0, 0.0), "taken is not drawn");
        SHOWN.with(|s| s.set(true));
        assert_eq!(read(&early), (1.0, 1.0), "drawn from the first frame");
        SHOWN.with(|s| s.set(false));
        assert_eq!(read(&early), (0.0, 0.0), "drawing failed: not black");
        SHOWN.with(|s| s.set(true));
    }

    #[test]
    fn screen_fade_where_egui_does_not_draw_says_so_and_keeps_nothing() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let (vm, _) = fader("scene", &shared, || false);
        vm.load("a", "assert(screen.fade(1, 500) == false)").unwrap();
        assert!(shared.borrow().fades.is_empty());
        // A bad number still raises there, as everywhere.
        vm.load("b", "assert(not pcall(screen.fade, 5, 500))").unwrap();
    }

    #[test]
    fn a_script_may_ask_every_frame_for_hours() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let (vm, clock) = fader("scene", &shared, || true);
        vm.load("loop", "function frame() screen.fade(1, 1000) screen.fade(1, 1000) end").unwrap();
        // Three hours of frames at 60 a second, by the clock the script is
        // given. A resource's fade is one entry that is replaced, never added
        // to, so there is nothing to grow; and the screen never stays black
        // past the hold on the strength of the calls alone.
        let mut longest_black = 0.0f64;
        let mut black_since = None;
        let mut covered_frames = 0;
        for frame in 0..(60 * 60 * 3) {
            let now = f64::from(frame) / 60.0;
            clock.set(now);
            vm.load("tick", "frame()").unwrap();
            let alpha = dark(&shared, now);
            if alpha > 0.0 {
                covered_frames += 1;
            }
            if alpha >= 1.0 {
                let since = *black_since.get_or_insert(now);
                longest_black = longest_black.max(now - since);
            } else {
                black_since = None;
            }
        }
        assert!(shared.borrow().fades.has("scene"));
        assert!(longest_black <= crate::ui::fade::HOLD + 0.1, "black for {longest_black} s on end");
        assert!(covered_frames <= 62 * 60, "cover returned without a clear request");
        // And a script that asks for clear each frame keeps nothing.
        let clear = Rc::new(RefCell::new(Shared::default()));
        let (vm, _) = fader("scene", &clear, || true);
        vm.load("loop", "for _ = 1, 10000 do screen.fade(0, 1000) end").unwrap();
        assert!(clear.borrow().fades.is_empty());
    }

    /// What the overlay is given by `show_fades` at `now`.
    fn shown(shared: &Rc<RefCell<Shared>>, now: f64) -> f32 {
        let mut got = None;
        super::show_fades(shared, now, |a| got = Some(a));
        got.expect("the overlay is always told")
    }

    #[test]
    fn the_overlay_is_told_to_clear_after_a_release_and_after_the_hold_lifts() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let (vm, _) = fader("scene", &shared, || true);
        assert_eq!(shown(&shared, 0.0), 0.0, "nothing asked");
        vm.load("a", "screen.fade(1, 0)").unwrap();
        assert_eq!(shown(&shared, 1.0), 1.0, "black while held");
        // A release: the next tick must hand the overlay 0.0, not leave 1.0.
        super::drop_claims(&shared, "scene");
        assert_eq!(shown(&shared, 2.0), 0.0, "after a release");
        // The hold: black never faded back lifts by itself.
        vm.load("b", "screen.fade(1, 0)").unwrap();
        assert_eq!(shown(&shared, 3.0), 1.0);
        let after = 3.0 + crate::ui::fade::HOLD + 2.0;
        assert_eq!(shown(&shared, after), 0.0, "after the 60 s lift");
        assert!(shared.borrow().fades.has("scene"), "one entry remembers the automatic lift");
    }

    #[test]
    fn a_failed_start_takes_its_fade_off_and_leaves_the_others() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let (scene, _) = fader("scene", &shared, || true);
        let (other, _) = fader("other", &shared, || true);
        other.load("o", "screen.fade(0.3, 0)").unwrap();
        scene.load("first", "screen.fade(1, 0)").unwrap();
        assert!(scene.load("second", "error('bad')").is_err());
        assert!(shared.borrow().fades.has("scene"));
        super::drop_claims(&shared, "scene");
        assert!(!shared.borrow().fades.has("scene"));
        assert!(shared.borrow().fades.has("other"));
        assert!((dark(&shared, 0.0) - 0.3).abs() < 1e-4);
    }

    #[test]
    fn a_start_handler_that_fails_takes_back_its_fade() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let (vm, _) = fader("scene", &shared, || true);
        vm.load("handlers", r#"
            on("resource_started", function() screen.fade(1, 0) error("bad") end)
        "#).unwrap();
        assert_eq!(run_started(&shared, &vm).len(), 1);
        assert!(shared.borrow().fades.is_empty(), "a black screen from a handler that failed");
        // A handler that went well keeps its fade, and a later one that fails
        // without touching it takes nothing of it.
        let kept = Rc::new(RefCell::new(Shared::default()));
        let (vm, _) = fader("scene", &kept, || true);
        vm.load("handlers", r#"
            on("resource_started", function() screen.fade(1, 0) end)
            on("resource_started", function() error("bad") end)
        "#).unwrap();
        assert_eq!(run_started(&kept, &vm).len(), 1);
        assert!(kept.borrow().fades.has("scene"));
    }

    #[test]
    fn stopping_a_resource_clears_its_fade_even_one_asked_while_stopping() {
        let m = larp_mod_api::Mod::new(&bare_host::API, "stop-fade-test").unwrap();
        use super::{Running, Runtime};
        let mut rt = Runtime::default();
        for name in ["fade-scene", "fade-other"] {
            let (vm, _) = fader(name, &rt.shared, || true);
            vm.load("on", r#"on("resource_stopping", function() screen.fade(1, 0) end)"#).unwrap();
            if name == "fade-other" {
                vm.load("held", "screen.fade(0.4, 0)").unwrap();
            }
            rt.running.insert(name.into(), Running { vm: vm.into(), hash: "same".into() });
        }
        rt.shared.borrow_mut().fades.ask("fade-scene", 1.0, 0.0, 0.0, 0);
        assert_eq!(dark(&rt.shared, 0.0), 1.0);
        rt.stop(&m, "fade-scene");
        assert!(!rt.shared.borrow().fades.has("fade-scene"), "after its own stopping handler asked again");
        assert!((dark(&rt.shared, 0.0) - 0.4).abs() < 1e-4, "another resource's stays");
        // Every resource gone, as when the player leaves the server: clear.
        rt.stop(&m, "fade-other");
        assert_eq!(dark(&rt.shared, 0.0), 0.0);
        assert!(rt.shared.borrow().fades.is_empty());
    }

    /// A resource's VM with `screen.effect` and `screen.filter`.
    fn effects_vm(name: &str, shared: &Rc<RefCell<Shared>>, supported: bool) -> Vm {
        let vm = Vm::new(name, Limits::CLIENT, |_| {}).unwrap();
        super::screen_effects(&vm, shared, supported).unwrap();
        vm
    }

    /// Two effects the game was seen to change the screen with, as a script writes them.
    const FX_A: &str = "0x9FCA3277";
    const FX_B: &str = "0xBE516F85";

    #[test]
    fn screen_effects_take_only_names_seen_working_and_say_why_not() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let vm = effects_vm("scene", &shared, true);
        vm.load("ok", &format!(
            r#"
            assert(screen.effect({FX_A}) == true)
            assert(screen.effect({FX_A}) == true)
            local ok, why = screen.effect(0xC3BA4E4A)
            assert(ok == false and why == "unknown")
            local ok, why = screen.effect("no such effect")
            assert(ok == false and why == "unknown")
            assert(screen.filter("MKU_drugtrip_intro", {{strength = 0.5, ms = 500}}) == true)
            local ok, why = screen.filter("POSTFX_ScubaMask")
            assert(ok == false and why == "unknown")
            local ok, why = screen.filter("TonemappingCurve_Night_01")
            assert(ok == false and why == "unknown")
            "#
        )).unwrap();
        assert_eq!(shared.borrow().fx.held_by("scene"), 1);
        assert!(shared.borrow().fx.wanted_filter().is_some_and(|f| f.ms == 500 && f.strength == 0.5));
    }

    #[test]
    fn screen_effects_refuse_what_is_not_an_effect_or_a_number_in_range() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let vm = effects_vm("scene", &shared, true);
        for call in [
            "screen.effect()", "screen.effect(nil)", "screen.effect({})", "screen.effect(true)", "screen.effect(-1)",
            "screen.effect(1.5)", "screen.effect(2^40)", "screen.effect_stop({})",
            "screen.filter('MKU_drugtrip_intro', {strength = 2})", "screen.filter('MKU_drugtrip_intro', {strength = -0.1})",
            "screen.filter('MKU_drugtrip_intro', {strength = 0/0})", "screen.filter('MKU_drugtrip_intro', {ms = -1})",
            "screen.filter('MKU_drugtrip_intro', {ms = 10001})", "screen.filter('MKU_drugtrip_intro', {ms = 1/0})",
            "screen.filter({})",
        ] {
            vm.load("bad", &format!("assert(not pcall(function() return {call} end), [[{call}]])")).unwrap();
        }
        assert_eq!(shared.borrow().fx.held_by("scene"), 0);
        assert_eq!(shared.borrow().fx.wanted_filter(), None);
    }

    #[test]
    fn screen_effects_where_the_game_has_no_such_calls_say_so_and_keep_nothing() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let vm = effects_vm("scene", &shared, false);
        vm.load("a", &format!(
            r#"
            local ok, why = screen.effect({FX_A})
            assert(ok == false and why == "no native")
            local ok, why = screen.filter("MKU_drugtrip_intro")
            assert(ok == false and why == "no native")
            assert(screen.filter(nil) == true)
            assert(not pcall(screen.effect, {{}}))
            "#
        )).unwrap();
        assert!(shared.borrow().fx.is_idle());
    }

    #[test]
    fn a_resource_holds_eight_effects_and_stop_all_stops_only_its_own() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let (a, b) = (effects_vm("a", &shared, true), effects_vm("b", &shared, true));
        a.load("many", r#"
            local all = { 0x9FCA3277, 0xBE516F85, 0x83B67A50, 0x712C553C, 0x1B9F0455, 0x6BE3A4F1, 0x0A3A61A0, 0x06705A0C }
            for _, h in ipairs(all) do assert(screen.effect(h) == true) end
            local ok, why = screen.effect(0x8DAA5A90)
            assert(ok == false and why == "too many")
            screen.effect_stop(0x9FCA3277)
            assert(screen.effect(0x8DAA5A90) == true)
        "#).unwrap();
        b.load("one", &format!("assert(screen.effect({FX_A}))")).unwrap();
        assert_eq!(shared.borrow().fx.held_by("a"), 8);
        a.load("stop", "screen.effect_stop()").unwrap();
        assert_eq!(shared.borrow().fx.held_by("a"), 0);
        assert_eq!(shared.borrow().fx.held_by("b"), 1, "b's own is not touched");
    }

    #[test]
    fn the_newest_screen_filter_shows_and_the_older_one_comes_back() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let (a, b) = (effects_vm("a", &shared, true), effects_vm("b", &shared, true));
        a.load("a", "screen.filter('MKU_drugtrip_intro', {strength = 0.4})").unwrap();
        b.load("b", "screen.filter('Drug_Mandy_Spangled')").unwrap();
        let hash = |name| crate::screen_fx::filter_hash(name).unwrap();
        assert_eq!(shared.borrow().fx.wanted_filter().unwrap().hash, hash("Drug_Mandy_Spangled"));
        b.load("b", "assert(screen.filter(nil) == true)").unwrap();
        let back = shared.borrow().fx.wanted_filter().unwrap();
        assert_eq!((back.hash, back.strength), (hash("MKU_drugtrip_intro"), 0.4));
        a.load("a", "screen.filter(nil) screen.filter(nil)").unwrap();
        assert_eq!(shared.borrow().fx.wanted_filter(), None);
    }

    #[test]
    fn a_script_may_ask_for_screen_effects_every_frame_for_hours() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let vm = effects_vm("scene", &shared, true);
        vm.load("loop", &format!(
            "function frame() screen.effect({FX_A}) screen.effect({FX_B}) screen.filter('MKU_drugtrip_intro', {{strength = 0.5}}) end"
        )).unwrap();
        let mut asked = 0;
        for _ in 0..(60 * 60 * 3) {
            vm.load("tick", "frame()").unwrap();
            let mut s = shared.borrow_mut();
            let ops = s.fx.plan();
            asked += ops.len();
            for op in ops {
                s.fx.done(op);
            }
        }
        // Two plays and one filter, once; nothing grew.
        assert_eq!(asked, 3);
        assert_eq!(shared.borrow().fx.held_by("scene"), 2);
    }

    #[test]
    fn stopping_a_resource_ends_its_effects_and_filter_even_one_asked_while_stopping() {
        let m = larp_mod_api::Mod::new(&bare_host::API, "stop-fx-test").unwrap();
        use super::{Running, Runtime};
        let mut rt = Runtime::default();
        for name in ["fx-scene", "fx-other"] {
            let vm = effects_vm(name, &rt.shared, true);
            vm.load("on", &format!(r#"on("resource_stopping", function() screen.effect({FX_B}) screen.filter("MKU_drugtrip_intro") end)"#)).unwrap();
            if name == "fx-other" {
                vm.load("held", &format!("screen.effect({FX_A})")).unwrap();
            }
            rt.running.insert(name.into(), Running { vm: vm.into(), hash: "same".into() });
        }
        rt.shared.borrow_mut().fx.effect("fx-scene", crate::screen_fx::EFFECTS[0], 0).unwrap();
        rt.stop(&m, "fx-scene");
        {
            let s = rt.shared.borrow();
            assert_eq!(s.fx.held_by("fx-scene"), 0);
            assert_eq!(s.fx.wanted_filter(), None, "a filter asked while stopping goes too");
            assert_eq!(s.fx.held_by("fx-other"), 1, "another resource's stays");
        }
        rt.stop(&m, "fx-other");
        assert!(rt.shared.borrow().fx.wanted_effects().is_empty());
    }

    #[test]
    fn a_failed_start_and_a_leaving_player_end_screen_effects() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let (scene, other) = (effects_vm("scene", &shared, true), effects_vm("other", &shared, true));
        other.load("o", &format!("screen.effect({FX_B})")).unwrap();
        scene.load("first", &format!("screen.effect({FX_A}) screen.filter('MKU_drugtrip_intro')")).unwrap();
        assert!(scene.load("second", "error('bad')").is_err());
        super::drop_claims(&shared, "scene");
        assert_eq!(shared.borrow().fx.held_by("scene"), 0);
        assert_eq!(shared.borrow().fx.wanted_filter(), None);
        assert_eq!(shared.borrow().fx.held_by("other"), 1);
        // A start handler that fails takes back what it asked.
        let vm = effects_vm("late", &shared, true);
        vm.load("handlers", &format!(r#"on("resource_started", function() screen.effect({FX_A}) error("bad") end)"#)).unwrap();
        assert_eq!(run_started(&shared, &vm).len(), 1);
        assert_eq!(shared.borrow().fx.held_by("late"), 0);
        // The player leaves: everything goes.
        shared.borrow_mut().fx.clear();
        assert!(shared.borrow().fx.wanted_effects().is_empty());
    }

    #[test]
    fn a_car_held_while_stopping_or_before_a_failed_start_goes() {
        let _serial = crate::car_lights::serial_for_test();
        // The holds are one list for the whole client: these names are this test's own.
        let vm = Vm::new("car-test-stopping", Limits::CLIENT, |_| {}).unwrap();
        // Different parts, so the second cannot displace the first: only the
        // release in `end_scripts` can take the pattern away.
        crate::car_lights::hold_for_test("car-test-stopping");
        crate::car_lights::hold_engine_for_test("car-test-other");
        assert!(crate::car_lights::holding("car-test-stopping"));
        assert!(crate::car_lights::holding("car-test-other"));
        assert!(super::end_scripts(&vm, "car-test-stopping").is_empty());
        assert!(!crate::car_lights::holding("car-test-stopping"));
        // Another resource's hold stays.
        assert!(crate::car_lights::holding("car-test-other"));
        let shared = Rc::new(RefCell::new(Shared::default()));
        crate::car_lights::hold_for_test("car-test-failing");
        assert!(crate::car_lights::holding("car-test-failing"));
        super::drop_claims(&shared, "car-test-failing");
        assert!(!crate::car_lights::holding("car-test-failing"));
        assert!(crate::car_lights::holding("car-test-other"));
        crate::car_lights::release("car-test-other");
    }

    #[test]
    fn a_race_refuses_the_car_calls_while_a_car_is_driven() {
        use crate::car_lights::{ask_engine, ask_lights, drive_for_test, holding, Lights};
        let _serial = crate::car_lights::serial_for_test();
        // Put the race lock and the cached seat back, even if an assert fails.
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                crate::race::set_lock(None);
                drive_for_test(false);
                crate::car_lights::release("car-race-test");
            }
        }
        let _reset = Reset;
        let m = larp_mod_api::Mod::new(&bare_host::API, "car-race-test").unwrap();
        let pattern = Lights { siren: Some(2), ..Lights::default() };
        // Outside a race the same calls are held, so the refusal below is the race's.
        drive_for_test(true);
        assert!(ask_lights(&m, "car-race-test", pattern));
        assert!(ask_engine(&m, "car-race-test", Some(false)));
        assert!(holding("car-race-test"));
        assert!(ask_engine(&m, "car-race-test", None));
        assert!(holding("car-race-test"), "the separate siren hold stays");
        crate::car_lights::release("car-race-test");
        assert!(!holding("car-race-test"));
        crate::race::set_lock(Some(crate::race::Lock { hour: 12, minute: 0, weather: 0, traffic: true }));
        drive_for_test(true);
        assert!(!ask_lights(&m, "car-race-test", pattern));
        assert!(!ask_engine(&m, "car-race-test", Some(false)));
        assert!(!holding("car-race-test"));
    }

    #[test]
    fn car_horn_is_exposed_and_false_without_driving() {
        let _serial = crate::car_lights::serial_for_test();
        crate::car_lights::drive_for_test(false);
        let m = larp_mod_api::Mod::new(&bare_host::API, "car-horn-test").unwrap();
        let vm = Vm::new("car-horn-test", Limits::CLIENT, |_| {}).unwrap();
        super::car_api(&vm, &m).unwrap();
        vm.load(
            "horn",
            r#"
            assert(type(car.horn) == "function")
            assert(car.horn() == false)
            "#,
        )
        .unwrap();
    }

    /// `sound.*` checks what a script asks for, and plays only what the
    /// resource's own downloads hold.
    #[test]
    fn a_script_plays_only_its_own_downloaded_sounds() {
        let vm = Vm::new("sound-check", Limits::CLIENT, |_| {}).unwrap();
        let m = larp_mod_api::Mod::new(&bare_host::API, "sound-check").unwrap();
        super::sound_api(&vm, &m).unwrap();
        vm.load("sound", r#"
            local ok, why = sound.play("none.opus")
            assert(ok == false and type(why) == "string", "nothing has downloaded")
            assert(not pcall(sound.play, "a.opus", { range = 0 }), "range is 1 to 200")
            assert(not pcall(sound.play, "a.opus", { volume = 2 }), "volume is 0 to 1")
            assert(not pcall(sound.play, "a.opus", { at = { x = 1 } }), "at needs x, y and z")
            assert(sound.stop(5) == false and sound.playing(5) == false)
            assert(sound.move(5, { x = 0, y = 0, z = 0 }) == false)
        "#).unwrap();
    }

    /// `voice.radio_held` is a client function for any resource, not only
    /// `voice`, and reads false while nothing is on the radio.
    #[cfg(windows)]
    #[test]
    fn the_radio_read_exists_for_any_resource_and_is_false_without_voice() {
        let vm = Vm::new("radio-read", Limits::CLIENT, |_| {}).unwrap();
        super::radio_api(&vm).unwrap();
        vm.load("radio", r#"
            assert(type(voice.radio_held) == "function")
            assert(voice.radio_held() == false)
            assert(voice.radio_held(true) == false, "extra arguments are ignored")
            local held, key = voice.radio_held()
            assert(held == false and key == nil, "no key is named while nothing is on the radio")
        "#).unwrap();
    }

    /// `voice.radio_held()` is `true` for either Radio key, as it was for the one, and its second
    /// value says which: a script that reads only the first value (#433's) works as it did.
    #[cfg(windows)]
    #[test]
    fn the_radio_read_is_true_for_either_key_and_names_it() {
        assert_eq!(
            super::radio_read(true, Some("radio")),
            (true, Some("radio"))
        );
        assert_eq!(
            super::radio_read(true, Some("radio2")),
            (true, Some("radio2"))
        );
        assert_eq!(super::radio_read(true, None), (false, None));
        assert_eq!(
            super::radio_read(false, Some("radio")),
            (false, None),
            "no voice resource: no radio"
        );
        assert_eq!(super::radio_read(false, Some("radio2")), (false, None));
        assert_eq!(super::radio_read(false, None), (false, None));
    }

    #[test]
    fn car_calls_refuse_off_the_driver_seat_and_raise_on_bad_options() {
        let _serial = crate::car_lights::serial_for_test();
        crate::car_lights::drive_for_test(false);
        // The bare host reads nothing, so no car is driven: every hold is refused.
        let m = larp_mod_api::Mod::new(&bare_host::API, "car-api-test").unwrap();
        let vm = Vm::new("car-test-calls", Limits::CLIENT, |_| {}).unwrap();
        super::car_api(&vm, &m).unwrap();
        vm.load("refused", r#"
            assert(car.lights({siren = 2}) == false)
            assert(car.lights({headlights = true, indicators = "hazard", siren = 5}) == false)
            assert(car.lights({siren = 0}) == false)
            assert(car.engine(false) == false)
            assert(car.engine(true) == false)
            assert(car.lights() == nil)
            -- letting go is never refused
            assert(car.lights({}) == true)
            assert(car.engine() == true)
        "#).unwrap();
        assert!(!crate::car_lights::holding("car-test-calls"));
        for bad in [
            "car.lights({siren = 6})",
            "car.lights({siren = -1})",
            "car.lights({siren = 1.5})",
            "car.lights({siren = 0/0})",
            "car.lights({siren = '2'})",
            "car.lights({siren = true})",
            "car.lights({headlights = 1})",
            "car.lights({headlights = 'on'})",
            "car.lights({indicators = 'up'})",
            "car.lights({indicators = true})",
            "car.lights({sound = true})",
            "car.lights({siren_sound = 1})",
            "car.lights({'left'})",
            "car.lights('left')",
            "car.engine('off')",
            "car.lights({high_beams = 1})",
        ] {
            assert!(vm.load("bad", bad).is_err(), "{bad} should raise");
        }
    }

    #[test]
    fn car_lights_options_read_as_written() {
        use crate::car_lights::Lights;
        use crate::vehicle_lights::IndicatorMode;
        let vm = Vm::new("car-test-parse", Limits::CLIENT, |_| {}).unwrap();
        let parse = |lua: &str| {
            let t: mlua::Table = vm.lua().load(lua).eval().unwrap();
            super::car_lights_from(&t)
        };
        assert_eq!(parse("return {}"), Ok(Lights::default()));
        assert_eq!(
            parse("return {headlights = false, indicators = 'left', siren = 3}"),
            Ok(Lights {
                headlights: Some(false),
                high_beams: None,
                indicators: Some(IndicatorMode::Left),
                siren: Some(3)
            })
        );
        assert_eq!(parse("return {siren = 5.0}").unwrap().siren, Some(5));
        assert_eq!(parse("return {siren = 0}").unwrap().siren, Some(0));
        for (name, mode) in [("off", IndicatorMode::Off), ("right", IndicatorMode::Right), ("hazard", IndicatorMode::Hazard)] {
            assert_eq!(parse(&format!("return {{indicators = '{name}'}}")).unwrap().indicators, Some(mode));
        }
    }

    #[test]
    fn stopping_a_resource_lets_go_of_its_ground_markers() {
        use super::{Running, Runtime};
        use crate::world_markers::{Colour, IdRef, Shape, Spec};
        let m = larp_mod_api::Mod::new(&bare_host::API, "stop-markers-test").unwrap();
        let mut rt = Runtime::default();
        let spec = Spec::new([1.0, 2.0, 3.0], Shape::Cylinder, Colour::Red, 1.0).unwrap();
        for name in ["marker-stop-shop", "marker-stop-garage"] {
            let vm = Vm::new(name, Limits::CLIENT, |_| {}).unwrap();
            rt.running.insert(name.into(), Running { vm: vm.into(), hash: "same".into() });
            rt.shared.borrow_mut().markers.set(name, IdRef::Name("door"), spec).unwrap();
        }
        rt.stop(&m, "marker-stop-shop");
        let s = rt.shared.borrow();
        assert_eq!(s.markers.count("marker-stop-shop"), 0);
        // Another resource's markers stay.
        assert_eq!(s.markers.count("marker-stop-garage"), 1);
        assert_eq!(s.markers.len(), 1);
    }

    #[test]
    fn stopping_a_resource_or_a_failed_start_lets_go_of_its_lights() {
        use super::{Running, Runtime};
        use crate::labels::IdRef;
        use crate::script_lights::{Anchor, Spot};
        let m = larp_mod_api::Mod::new(&bare_host::API, "stop-lights-test").unwrap();
        let mut rt = Runtime::default();
        let spot = Spot::new(Anchor::Place([1.0, 2.0, 3.0]), [0, 0, 255], 10.0, 5.0).unwrap();
        for name in ["light-stop-bar", "light-stop-lamp", "light-stop-failed"] {
            let vm = Vm::new(name, Limits::CLIENT, |_| {}).unwrap();
            rt.running.insert(
                name.into(),
                Running {
                    vm: vm.into(),
                    hash: "same".into(),
                },
            );
            rt.shared
                .borrow_mut()
                .lights
                .set(name, IdRef::Text("a"), spot)
                .unwrap();
        }
        rt.stop(&m, "light-stop-bar");
        assert_eq!(rt.shared.borrow().lights.count("light-stop-bar"), 0);
        // A start that failed leaves nothing either.
        rt.shared
            .borrow_mut()
            .release_failed_start("light-stop-failed");
        let s = rt.shared.borrow();
        assert_eq!(s.lights.count("light-stop-failed"), 0);
        // Another resource's light stays.
        assert_eq!((s.lights.count("light-stop-lamp"), s.lights.len()), (1, 1));
    }

    fn light_vm(name: &str, shared: &Rc<RefCell<Shared>>, supported: bool) -> Vm {
        let vm = Vm::new(name, Limits::CLIENT, |_| {}).unwrap();
        super::light_calls(&vm, shared, supported).unwrap();
        vm
    }

    #[test]
    fn light_set_takes_a_place_a_point_on_a_car_or_a_bone() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let vm = light_vm("bar", &shared, true);
        vm.load(
            "kinds",
            r#"
            assert(light.set("place", {x=1, y=2, z=3, colour={255, 0, 0}}) == true)
            assert(light.set("front-left", {car=7, offset={x=-0.8, y=2, z=0.5}, colour={0, 0, 255}, range=12, intensity=8}))
            assert(light.set("bar", {car=7, bone="chassis", color={0, 0, 255.0}}))
            assert(light.set(1, {car=7.0, offset={x=0, y=0, z=1}, colour={1, 2, 3}}))
            assert(light.set(1.0, {car=7, offset={x=0, y=0, z=1}, colour={1, 2, 3}}))
            "#,
        )
        .unwrap();
        // 1 and 1.0 are one id.
        assert_eq!(shared.borrow().lights.count("bar"), 4);
        vm.load(
            "clear",
            r#"
            assert(light.clear("place") == true)
            assert(light.clear("place") == false)
            assert(light.clear(1) == true)
            assert(light.clear("nothing") == false)
            "#,
        )
        .unwrap();
        assert_eq!(shared.borrow().lights.count("bar"), 2);
    }

    #[test]
    fn light_set_names_what_is_wrong_and_keeps_nothing() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let vm = light_vm("bar", &shared, true);
        let red = "colour={255, 0, 0}";
        for (code, why) in [
            (
                "light.set(true, {x=1, y=2, z=3, COLOUR})",
                "an id is a string of 1 to 64 bytes or a whole number",
            ),
            ("light.set(1.5, {x=1, y=2, z=3, COLOUR})", "an id is"),
            ("light.set('', {x=1, y=2, z=3, COLOUR})", "an id is"),
            (
                "light.set(string.rep('x', 65), {x=1, y=2, z=3, COLOUR})",
                "an id is",
            ),
            ("light.set(1, {y=2, z=3, COLOUR})", "x is missing"),
            ("light.set(1, {x=1, y=2, z='a', COLOUR})", "z is a number"),
            (
                "light.set(1, {x=1/0, y=2, z=3, COLOUR})",
                "x, y and z are finite numbers below 100000",
            ),
            (
                "light.set(1, {x=1, y=2, z=100000, COLOUR})",
                "x, y and z are finite numbers below 100000",
            ),
            ("light.set(1, {x=1, y=2, z=3})", "colour is missing"),
            (
                "light.set(1, {x=1, y=2, z=3, colour={255, 0}})",
                "colour is {r, g, b}, each 0 to 255",
            ),
            (
                "light.set(1, {x=1, y=2, z=3, colour={256, 0, 0}})",
                "each 0 to 255",
            ),
            (
                "light.set(1, {x=1, y=2, z=3, colour={-1, 0, 0}})",
                "each 0 to 255",
            ),
            (
                "light.set(1, {x=1, y=2, z=3, colour={1.5, 0, 0}})",
                "each 0 to 255",
            ),
            (
                "light.set(1, {x=1, y=2, z=3, colour='red'})",
                "colour is {r, g, b}",
            ),
            (
                "light.set(1, {x=1, y=2, z=3, COLOUR, range=0})",
                "range is a number of metres above 0 and at most 50",
            ),
            (
                "light.set(1, {x=1, y=2, z=3, COLOUR, range=50.5})",
                "at most 50",
            ),
            (
                "light.set(1, {x=1, y=2, z=3, COLOUR, range='far'})",
                "range is a number",
            ),
            (
                "light.set(1, {x=1, y=2, z=3, COLOUR, intensity=0})",
                "intensity is a number above 0 and at most 20",
            ),
            (
                "light.set(1, {x=1, y=2, z=3, COLOUR, intensity=21})",
                "at most 20",
            ),
            ("light.set(1, {car=7, COLOUR})", "needs an offset or a bone"),
            (
                "light.set(1, {car='a', offset={x=0, y=0, z=0}, COLOUR})",
                "car is a shared car's id",
            ),
            (
                "light.set(1, {car=-1, offset={x=0, y=0, z=0}, COLOUR})",
                "car is a shared car's id",
            ),
            (
                "light.set(1, {car=7, offset={x=0, y=0}, COLOUR})",
                "offset z is missing",
            ),
            (
                "light.set(1, {car=7, offset={x=100, y=0, z=0}, COLOUR})",
                "the offset's x, y and z are finite numbers below 100",
            ),
            (
                "light.set(1, {car=7, offset=1, COLOUR})",
                "offset is {x, y, z}",
            ),
            ("light.set(1, {car=7, bone=5, COLOUR})", "bone is a name"),
            (
                "light.set(1, {car=7, offset={x=0, y=0, z=0}, bone='door', COLOUR})",
                "not both",
            ),
            (
                "light.set(1, {car=7, x=1, y=2, z=3, bone='door', COLOUR})",
                "at a place (x, y, z) or on a car",
            ),
            (
                "light.set(1, {x=1, y=2, z=3, bone='door', COLOUR})",
                "offset and bone need a car",
            ),
            (
                "light.set(1, {x=1, y=2, z=3, offset={x=0, y=0, z=0}, COLOUR})",
                "offset and bone need a car",
            ),
            ("light.clear({})", "an id is"),
        ] {
            let code = code.replace("COLOUR", red);
            let e = fails(&vm, &code);
            assert!(e.contains(why), "{code}: {e}");
            assert!(e.contains("light"), "{code}: {e}");
        }
        assert!(vm.load("t", "light.set(1)").is_err());
        assert_eq!(shared.borrow().lights.len(), 0);
    }

    #[test]
    fn light_set_with_the_same_values_costs_nothing_and_a_new_value_replaces() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let vm = light_vm("bar", &shared, true);
        vm.load(
            "ask",
            r#"
            function ask(i)
                return light.set("front", {car=7, offset={x=-0.8, y=2, z=0.5}, colour={0, 0, 255}, range=12})
            end
            assert(ask(0))
            "#,
        )
        .unwrap();
        let before = shared.borrow().lights.len();
        // The Lua call itself allocates a little (reading a table); what sixm keeps does not grow.
        for _ in 0..2000 {
            vm.load("again", "assert(ask())").unwrap();
        }
        assert_eq!(
            (
                before,
                shared.borrow().lights.len(),
                shared.borrow().lights.count("bar")
            ),
            (1, 1, 1)
        );
        vm.load("change", r#"assert(light.set("front", {car=7, offset={x=0.8, y=2, z=0.5}, colour={0, 0, 255}, range=12}))"#)
            .unwrap();
        assert_eq!(shared.borrow().lights.len(), 1);
    }

    #[test]
    fn light_set_stops_at_128_for_a_resource_and_256_in_all() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let (bar, lamp, third) = (
            light_vm("bar", &shared, true),
            light_vm("lamp", &shared, true),
            light_vm("third", &shared, true),
        );
        let fill = "for i = 1, 128 do assert(light.set(i, {x=i, y=0, z=0, colour={1, 2, 3}})) end";
        bar.load("fill", fill).unwrap();
        let e = fails(&bar, "light.set(129, {x=0, y=0, z=0, colour={1, 2, 3}})");
        assert!(e.contains("at most 128 lights per resource"), "{e}");
        // A kept id still changes.
        bar.load(
            "again",
            "assert(light.set(1, {x=9, y=0, z=0, colour={1, 2, 3}}))",
        )
        .unwrap();
        lamp.load("fill", fill).unwrap();
        let e = fails(&third, "light.set(1, {x=0, y=0, z=0, colour={1, 2, 3}})");
        assert!(e.contains("at most 256 lights in all"), "{e}");
        assert_eq!(shared.borrow().lights.len(), 256);
        // Room opens when one goes.
        bar.load(
            "room",
            "assert(light.clear(5)); assert(light.set('new', {x=0, y=0, z=0, colour={1, 2, 3}}))",
        )
        .unwrap();
        assert_eq!(shared.borrow().lights.count("bar"), 128);
    }

    #[test]
    fn light_set_without_the_game_call_keeps_nothing() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let vm = light_vm("bar", &shared, false);
        vm.load(
            "t",
            r#"assert(light.set("a", {x=1, y=2, z=3, colour={1, 2, 3}}) == false)"#,
        )
        .unwrap();
        assert_eq!(shared.borrow().lights.len(), 0);
        // A bad call is still refused.
        assert!(vm.load("t", "light.set('a', {x=1})").is_err());
    }
    #[test]
    fn stopping_a_resource_lets_go_of_its_car_tune() {
        // The tune list is one for the whole client: the names are this
        // test's own.
        let m = larp_mod_api::Mod::new(&bare_host::API, "stop-tune-test").unwrap();
        use super::{Running, Runtime};
        let mut rt = Runtime::default();
        for name in ["tune-stop-taxi", "tune-stop-bus"] {
            let vm = Vm::new(name, Limits::CLIENT, |_| {}).unwrap();
            rt.running.insert(name.into(), Running { vm: vm.into(), hash: "same".into() });
            crate::car_tune::set(name, crate::car_tune::Tune { power: Some(2.0), top: None, grip: None });
        }
        rt.stop(&m, "tune-stop-taxi");
        assert_eq!(crate::car_tune::wanted().power, Some(2.0), "the other one's stays");
        rt.stop(&m, "tune-stop-bus");
        assert!(crate::car_tune::wanted().is_empty());
    }

    #[test]
    fn wanted_set_and_set_max_check_bounds_and_release_cap() {
        assert_eq!(wanted_level_arg("wanted.set", 0), Ok(0));
        assert_eq!(wanted_level_arg("wanted.set", 6), Ok(6));
        assert!(wanted_level_arg("wanted.set", -1).is_err());
        assert!(wanted_level_arg("wanted.set", 7).is_err());

        let owner = "wanted-bounds-test";
        let m = larp_mod_api::Mod::new(&bare_host::API, owner).unwrap();
        let vm = Vm::new(owner, Limits::CLIENT, |_| {}).unwrap();
        let shared = Rc::new(RefCell::new(Shared::default()));
        wanted_calls(&vm, &shared, &m).unwrap();

        vm.load(
            "valid",
            r#"
            assert(wanted.get() == 0)
            assert(wanted.set(0) == false)
            assert(wanted.set(6) == false)
            assert(wanted.clear() == false)
            "#,
        )
        .unwrap();
        assert!(vm.load("set_low", "wanted.set(-1)").is_err());
        assert!(vm.load("set_high", "wanted.set(7)").is_err());
        assert!(vm.load("max_low", "wanted.set_max(-1)").is_err());
        assert!(vm.load("max_high", "wanted.set_max(7)").is_err());

        vm.load("cap_six", "wanted.set_max(6)").unwrap();
        assert_eq!(crate::combat::wanted_cap_of(owner), Some(6));
        vm.load("cap_on", "wanted.set_max(3)").unwrap();
        assert_eq!(crate::combat::wanted_cap_of(owner), Some(3));
        vm.load("cap_zero", "wanted.set_max(0)").unwrap();
        assert_eq!(crate::combat::wanted_cap_of(owner), Some(0));
        vm.load("cap_clear", "wanted.set_max(nil)").unwrap();
        assert_eq!(crate::combat::wanted_cap_of(owner), None);
    }

    #[test]
    fn a_failed_start_lets_go_of_its_wanted_cap() {
        let mut shared = Shared::default();
        crate::combat::set_wanted_cap("wanted-fail-taxi", Some(2));
        crate::combat::set_wanted_cap("wanted-fail-bus", Some(4));
        assert_eq!(crate::combat::wanted_cap_of("wanted-fail-taxi"), Some(2));
        shared.release_failed_start("wanted-fail-taxi");
        assert_eq!(crate::combat::wanted_cap_of("wanted-fail-taxi"), None);
        // Another resource's cap stays.
        assert_eq!(crate::combat::wanted_cap_of("wanted-fail-bus"), Some(4));
        crate::combat::release_wanted_cap("wanted-fail-bus");
        assert_eq!(crate::combat::wanted_cap_of("wanted-fail-bus"), None);
    }

    #[test]
    fn stopping_a_resource_lets_go_of_its_wanted_cap() {
        let m = larp_mod_api::Mod::new(&bare_host::API, "stop-wanted-test").unwrap();
        use super::{Running, Runtime};
        let mut rt = Runtime::default();
        for (name, cap) in [("wanted-stop-taxi", 1), ("wanted-stop-bus", 3)] {
            let vm = Vm::new(name, Limits::CLIENT, |_| {}).unwrap();
            rt.running.insert(
                name.into(),
                Running {
                    vm: Rc::new(vm),
                    hash: "same".into(),
                },
            );
            crate::combat::set_wanted_cap(name, Some(cap));
        }
        assert_eq!(crate::combat::wanted_cap_of("wanted-stop-taxi"), Some(1));
        rt.stop(&m, "wanted-stop-taxi");
        assert!(!rt.running.contains_key("wanted-stop-taxi"));
        assert_eq!(crate::combat::wanted_cap_of("wanted-stop-taxi"), None);
        // Another resource's cap stays.
        assert_eq!(crate::combat::wanted_cap_of("wanted-stop-bus"), Some(3));
        rt.stop(&m, "wanted-stop-bus");
        assert_eq!(crate::combat::wanted_cap_of("wanted-stop-bus"), None);
    }

    /// The player's own death and respawn reach every client resource, with
    /// the killer only when the game named one and the place when it was read.
    #[test]
    fn own_death_and_respawn_reach_client_scripts() {
        let m = larp_mod_api::Mod::new(&bare_host::API, "own-death-test").unwrap();
        use super::{Running, Runtime};
        let mut rt = Runtime::default();
        let vm = Vm::new("hud", Limits::CLIENT, |_| {}).unwrap();
        vm.load("h", r#"
            seen = {}
            on("own_died", function(d) table.insert(seen, d) end)
            on("own_respawned", function(...) table.insert(seen, select('#', ...)) end)
        "#).unwrap();
        rt.running.insert("hud".into(), Running { vm: Rc::new(vm), hash: "same".into() });
        rt.fire_local_wanted(&m, LocalWantedEvent::Died { killer: Some(7), weapon: 0x1b06d571, pos: Some([1.5, -2.0, 30.0]) });
        rt.fire_local_wanted(&m, LocalWantedEvent::Respawned);
        rt.fire_local_wanted(&m, LocalWantedEvent::Died { killer: None, weapon: 0, pos: None });
        assert_eq!(
            rt.running["hud"].vm.eval("seen").unwrap(),
            serde_json::json!([
                {"killer": 7, "weapon": 0x1b06d571, "x": 1.5, "y": -2, "z": 30},
                0,
                {"weapon": 0},
            ])
        );
    }

    #[test]
    fn local_wanted_events_deliver_expected_payloads_to_client_scripts() {
        let m = larp_mod_api::Mod::new(&bare_host::API, "wanted-events-test").unwrap();
        use super::{Running, Runtime};
        let mut rt = Runtime::default();
        let vm = Vm::new("police-ui", Limits::CLIENT, |_| {}).unwrap();
        vm.load(
            "handlers",
            r#"
            seen_changed = nil
            seen_busted = nil
            on("wanted_changed", function(ev)
                seen_changed = tostring(ev.previous) .. "->" .. tostring(ev.level)
            end)
            on("player_busted", function(ev)
                seen_busted = string.format("%.1f,%.1f,%.1f:%d", ev.x, ev.y, ev.z, ev.wanted)
            end)
            "#,
        )
        .unwrap();
        rt.running.insert(
            "police-ui".into(),
            Running {
                vm: Rc::new(vm),
                hash: "same".into(),
            },
        );
        rt.fire_local_wanted(
            &m,
            LocalWantedEvent::Changed {
                level: 3,
                previous: 1,
            },
        );
        rt.fire_local_wanted(
            &m,
            LocalWantedEvent::Busted {
                pos: [10.0, -20.5, 4.0],
                wanted: 3,
            },
        );
        let vm = &rt.running["police-ui"].vm;
        assert_eq!(vm.eval("seen_changed").unwrap(), serde_json::json!("1->3"));
        assert_eq!(
            vm.eval("seen_busted").unwrap(),
            serde_json::json!("10.0,-20.5,4.0:3")
        );
    }

    #[test]
    fn map_numbers_belong_to_their_resource() {
        let vm = Vm::new("postal", Limits::CLIENT, |_| {}).unwrap();
        let shared = Rc::new(RefCell::new(Shared::default()));
        map_numbers(&vm, &shared, true).unwrap();
        let on = |owner: &str| shared.borrow().map_numbers.count(owner);
        // A failed start takes off what it put up.
        vm.load(
            "first",
            r#"assert(map.numbers({{x=1, y=2, number=3012}, {x=9, y=2, number=3013}}, {label="Postal"}))"#,
        )
        .unwrap();
        assert!(vm.load("second", "error('bad')").is_err());
        assert_eq!(on("postal"), 2);
        shared.borrow_mut().release_failed_start("postal");
        assert_eq!(on("postal"), 0);
        // A wrong list changes nothing; nil takes them off.
        vm.load("third", r#"assert(map.numbers({{x=1, y=2, number="0042"}}))"#).unwrap();
        assert!(vm.load("fourth", r#"map.numbers({{x=1, y=2, number="B12"}})"#).is_err());
        assert_eq!(on("postal"), 1);
        vm.load("fifth", "assert(map.numbers(nil))").unwrap();
        assert_eq!(on("postal"), 0);
        // A build that can't draw them says so.
        let old = Vm::new("old", Limits::CLIENT, |_| {}).unwrap();
        map_numbers(&old, &shared, false).unwrap();
        old.load("first", "assert(map.numbers({{x=1, y=2, number=1}}) == false)").unwrap();
        assert_eq!(on("old"), 0);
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

    fn marker_vm(name: &str, shared: &Rc<RefCell<Shared>>, supported: bool) -> Vm {
        let vm = Vm::new(name, Limits::CLIENT, |_| {}).unwrap();
        super::ground_markers(&vm, shared, supported).unwrap();
        vm
    }

    fn fails(vm: &Vm, code: &str) -> String {
        vm.load("t", code).expect_err(code)
    }

    #[test]
    fn markers_take_a_text_or_a_whole_number_as_an_id_per_resource() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let (shop, job) = (
            marker_vm("shop", &shared, true),
            marker_vm("job", &shared, true),
        );
        for vm in [&shop, &job] {
            vm.load(
                "a",
                r#"assert(marker.set("shop", {x=1, y=2, z=3}) == true)"#,
            )
            .unwrap();
            vm.load("b", "assert(marker.set(7, {x=1, y=2, z=3}))")
                .unwrap();
            vm.load("c", "assert(marker.set(7.0, {x=1, y=2, z=3}))")
                .unwrap();
        }
        // Two resources use "shop" and 7 without meeting: 2 ids each.
        let s = shared.borrow();
        assert_eq!(
            (
                s.markers.len(),
                s.markers.count("shop"),
                s.markers.count("job")
            ),
            (4, 2, 2)
        );
        drop(s);
        shop.load(
            "d",
            r#"assert(marker.clear("shop") == true and marker.clear("shop") == false)"#,
        )
        .unwrap();
        assert_eq!(
            (
                shared.borrow().markers.count("shop"),
                shared.borrow().markers.count("job")
            ),
            (1, 2)
        );
    }

    #[test]
    fn a_bad_marker_id_or_value_raises_and_keeps_nothing() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let vm = marker_vm("shop", &shared, true);
        let long = "x".repeat(33);
        for id in [
            "\"\"",
            &format!("\"{long}\""),
            "1.5",
            "0/0",
            "true",
            "{}",
            "nil",
            "1e300",
        ] {
            let e = fails(&vm, &format!("marker.set({id}, {{x=1, y=2, z=3}})"));
            assert!(
                e.contains("marker.set: id is a text of 1 to 32 bytes or a whole number"),
                "{id}: {e}"
            );
            let e = fails(&vm, &format!("marker.clear({id})"));
            assert!(e.contains("marker.clear: id is a text"), "{id}: {e}");
        }
        for (t, want) in [
            ("{y=2, z=3}", "x, y and z are numbers"),
            ("{x=1, y=2, z='a'}", "expected number"),
            ("{x=0/0, y=2, z=3}", "within"),
            ("{x=1e9, y=2, z=3}", "within"),
            ("{x=1, y=2, z=3, kind='ring'}", "kind is"),
            ("{x=1, y=2, z=3, kind=1}", "kind is"),
            ("{x=1, y=2, z=3, colour='bad colour!'}", "colour is"),
            ("{x=1, y=2, z=3, colour=true}", "colour is"),
            ("{x=1, y=2, z=3, scale=0}", "scale is a number"),
            ("{x=1, y=2, z=3, scale=11}", "scale is a number"),
            ("{x=1, y=2, z=3, scale='big'}", "expected number"),
        ] {
            let e = fails(&vm, &format!("marker.set('a', {t})"));
            assert!(e.contains(want), "{t}: {e}");
        }
        assert!(
            vm.load("t", "marker.set('a')").is_err(),
            "a table is needed"
        );
        assert_eq!(shared.borrow().markers.len(), 0);
    }

    #[test]
    fn marker_kinds_and_colours_are_the_checked_words() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let vm = marker_vm("shop", &shared, true);
        vm.load(
            "t",
            r#"
            for _, k in {"cylinder", "chevron"} do
                for _, c in {"red", "blue", "green", "yellow", "white"} do
                    assert(marker.set(k .. c, {x=1, y=2, z=3, kind=k, colour=c, scale=2}))
                end
            end
            assert(marker.set("plain", {x=1, y=2, z=3}))
            "#,
        )
        .unwrap();
        assert_eq!(shared.borrow().markers.len(), 11);
    }

    #[test]
    fn marker_limits_raise_at_the_33rd_for_a_resource_and_the_129th_in_all() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let vm = marker_vm("shop", &shared, true);
        vm.load(
            "t",
            "for i = 1, 32 do assert(marker.set(i, {x=i, y=0, z=0})) end",
        )
        .unwrap();
        let e = fails(&vm, "marker.set(33, {x=1, y=0, z=0})");
        assert!(e.contains("at most 32 markers per resource"), "{e}");
        vm.load("t", "assert(marker.set(1, {x=9, y=0, z=0}))")
            .expect("a set one still changes");
        for r in ["a", "b", "c"] {
            marker_vm(r, &shared, true)
                .load(
                    "t",
                    "for i = 1, 32 do assert(marker.set(i, {x=i, y=0, z=0})) end",
                )
                .unwrap();
        }
        assert_eq!(shared.borrow().markers.len(), 128);
        let e = fails(
            &marker_vm("d", &shared, true),
            "marker.set('x', {x=1, y=0, z=0})",
        );
        assert!(e.contains("at most 128 markers in all"), "{e}");
    }

    #[test]
    fn without_the_natives_markers_return_false_and_keep_nothing() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let vm = marker_vm("shop", &shared, false);
        vm.load("t", "assert(marker.set('a', {x=1, y=2, z=3}) == false)")
            .unwrap();
        assert!(
            vm.load("t", "marker.set('a', {x=1, y=2, z='no'})").is_err(),
            "still checked"
        );
        assert_eq!(shared.borrow().markers.len(), 0);
    }

    #[test]
    fn a_failed_start_takes_its_ground_markers_off_and_leaves_the_others() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let (taxi, bus) = (
            marker_vm("taxi", &shared, true),
            marker_vm("bus", &shared, true),
        );
        bus.load("t", "assert(marker.set('stop', {x=1, y=2, z=3}))")
            .unwrap();
        taxi.load("first", "assert(marker.set('fare', {x=1, y=2, z=3}))")
            .unwrap();
        assert!(taxi.load("second", "error('bad')").is_err());
        assert_eq!(shared.borrow().markers.count("taxi"), 1);
        shared.borrow_mut().release_failed_start("taxi");
        let s = shared.borrow();
        assert_eq!((s.markers.count("taxi"), s.markers.count("bus")), (0, 1));
    }

    #[test]
    fn a_changed_word_or_a_new_id_is_read_again_however_many_strings_went_before() {
        use crate::world_markers::{Colour, IdRef, Shape};
        let shared = Rc::new(RefCell::new(Shared::default()));
        let vm = marker_vm("shop", &shared, true);
        vm.load(
            "t",
            r#"
            marker.set("a", {x=1, y=2, z=3, kind="chevron", colour="blue"})
            -- Far more ids and words than the memory of strings holds.
            for i = 1, 200 do
                local id = "n" .. i
                marker.set(id, {x=i, y=0, z=0, kind="chevron", colour="yellow"})
                marker.clear(id)
            end
            marker.set("a", {x=1, y=2, z=3, kind="cylinder", colour="white"})
            marker.set("b", {x=1, y=2, z=3, kind="chevron", colour="green"})
            "#,
        )
        .unwrap();
        let s = shared.borrow();
        let (a, b) = (
            s.markers.spec("shop", IdRef::Name("a")),
            s.markers.spec("shop", IdRef::Name("b")),
        );
        assert_eq!(
            a.map(|a| (a.shape, a.colour)),
            Some((Shape::Cylinder, Colour::White))
        );
        assert_eq!(
            b.map(|b| (b.shape, b.colour)),
            Some((Shape::Chevron, Colour::Green))
        );
        assert_eq!(s.markers.len(), 2);
    }

    #[test]
    fn a_table_that_calls_marker_set_while_it_is_read_does_no_harm() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let vm = marker_vm("shop", &shared, true);
        vm.load(
            "t",
            r#"
            local spot = setmetatable({x = 1, y = 2, z = 3}, {__index = function(_, key)
                if key == "kind" then marker.set("inner", {x = 4, y = 5, z = 6, kind = "chevron"}) end
                if key == "colour" then marker.clear("inner") marker.set(7, {x = 7, y = 7, z = 7}) end
            end})
            for _ = 1, 3 do
                assert(marker.set("outer", spot))
            end
            "#,
        )
        .unwrap();
        let s = shared.borrow();
        assert_eq!(s.markers.len(), 2, "outer and 7");
    }

    #[test]
    fn a_word_that_was_refused_is_refused_again() {
        let shared = Rc::new(RefCell::new(Shared::default()));
        let vm = marker_vm("shop", &shared, true);
        for _ in 0..3 {
            let e = fails(&vm, "marker.set('a', {x=1, y=2, z=3, colour='bad colour!'})");
            assert!(e.contains("colour is"), "{e}");
            let e = fails(&vm, "marker.set('', {x=1, y=2, z=3})");
            assert!(e.contains("id is a text"), "{e}");
        }
        assert_eq!(shared.borrow().markers.len(), 0);
    }

    #[test]
    fn a_script_calling_marker_set_every_frame_keeps_no_memory() {
        use mlua::Function;
        let shared = Rc::new(RefCell::new(Shared::default()));
        let vm = marker_vm("shop", &shared, true);
        // As a script calls it: from Lua, the same table and ids every time.
        vm.load(
            "t",
            r#"
            local spot = {x = 1.5, y = 2.5, z = 3.5, kind = "chevron", colour = "blue", scale = 2}
            function marker.every_frame(n)
                for _ = 1, n do
                    marker.set("door", spot)
                    marker.set(7, spot)
                end
            end
            "#,
        )
        .unwrap();
        let run: Function = vm.api("marker").get("every_frame").unwrap();
        let lua = vm.lua();
        run.call::<()>(2).unwrap();
        lua.gc_collect().unwrap();
        lua.gc_collect().unwrap();
        let before = lua.used_memory();
        run.call::<()>(50_000).unwrap();
        lua.gc_collect().unwrap();
        lua.gc_collect().unwrap();
        let grown = lua.used_memory().saturating_sub(before);
        assert!(grown < 4096, "100000 calls left {grown} bytes behind");
        assert_eq!(shared.borrow().markers.len(), 2);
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

    /// `input.block` keeps actions per resource until given back or the
    /// resource stops (or fails to start); an unknown name raises and
    /// changes nothing.
    #[test]
    fn blocked_controls_are_the_resources_until_it_stops() {
        let (vm, shared) = editor();
        let attack = crate::control_actions::action("attack").unwrap();
        vm.load("block", "input.block('attack', true); input.block('Aim', true); input.block('aim', true)").unwrap();
        assert_eq!(shared.borrow().blocked.get("editor").map(|b| b.len()), Some(2));
        vm.load("give", "input.block('aim', false)").unwrap();
        assert_eq!(shared.borrow().blocked.get("editor").unwrap().iter().copied().collect::<Vec<_>>(), vec![attack]);
        assert!(vm.load("bad", "input.block('menu', true)").is_err());
        assert!(shared.borrow().blocked.get("editor").unwrap().contains(&attack), "a refused name changes nothing");
        shared.borrow_mut().release_input("editor");
        assert!(shared.borrow().blocked.is_empty());
        // Giving back what was never taken leaves nothing behind.
        vm.load("none", "input.block('jump', false)").unwrap();
        assert!(shared.borrow().blocked.is_empty());
    }

    #[test]
    fn input_block_accepts_open_names_and_hashes_without_growing_past_its_budget() {
        let (vm, shared) = editor();
        vm.load("block", r#"
            for i = 1, 16 do input.block(i, true) end
            input.block(1, true)
            assert(not pcall(input.block, 17, true))
            input.block(1, false)
            input.block("INPUT_DUCK", true)
        "#).unwrap();
        let actions = super::blocked_actions(&shared.borrow());
        assert_eq!(actions.len(), 16);
        assert!(actions.contains(&crate::control_actions::action("INPUT_DUCK").unwrap()));
        for i in 0..3 {
            let other = Vm::new(&format!("other{i}"), Limits::CLIENT, |_| {}).unwrap();
            input_claims(&other, &shared).unwrap();
            other.load("block", &format!("for i = 1, 16 do input.block({} + i, true) end", (i + 1) * 100)).unwrap();
        }
        let other = Vm::new("last", Limits::CLIENT, |_| {}).unwrap();
        input_claims(&other, &shared).unwrap();
        other.load("limit", "input.block(2, true); assert(not pcall(input.block, 999, true))").unwrap();
        assert_eq!(super::blocked_actions(&shared.borrow()).len(), 64);
    }

    /// FiveM's `SetPlayerControl` against the real block limit: all its
    /// blocks or none. Refused partway, it gives back what it took, keeps
    /// the resource's other blocks, says control is on, and a later call
    /// tries again.
    #[test]
    fn fivem_player_control_takes_all_its_blocks_or_none() {
        let (vm, shared) = editor();
        vm.function("", "me", |lua, ()| sixm_script::to_lua(lua, &serde_json::json!({"id": 3}))).unwrap();
        for f in ["has_key", "pressed", "down"] {
            vm.function("input", f, |_, _: mlua::Value| Ok(false)).unwrap();
        }
        vm.function("input", "overlay_busy", |_, ()| Ok(false)).unwrap();
        vm.set("CLIENT", true).unwrap();
        vm.enable_fivem(&sixm_script::fivem::Info::default()).unwrap();
        let held = |vm: &Vm| shared.borrow().blocked.get(vm.name()).map_or(0, |b| b.len());
        let jump = crate::control_actions::action("jump").unwrap();
        let has_jump = || shared.borrow().blocked.get("editor").is_some_and(|b| b.contains(&jump));
        let off = |vm: &Vm| vm.load_fivem("off", "SetPlayerControl(PlayerId(), false)").unwrap();
        let on = |vm: &Vm| vm.load_fivem("on", "SetPlayerControl(PlayerId(), true)").unwrap();
        let control_on = |vm: &Vm| vm.eval("return IsPlayerControlOn(PlayerId())").unwrap();
        // Ten of the sixteen taken, one of them a control SetPlayerControl
        // locks too: its other seven don't fit, and it takes none.
        vm.load("fill", "input.block('jump', true) for i = 1, 9 do input.block(i, true) end").unwrap();
        off(&vm);
        assert_eq!(held(&vm), 10, "nothing of the refused set is left");
        assert!(has_jump(), "the resource's own jump block stays");
        assert_eq!(control_on(&vm), Json::Bool(true));
        // Room made: the same call takes all eight claims.
        vm.load("free", "for i = 1, 3 do input.block(i, false) end").unwrap();
        off(&vm);
        assert_eq!(held(&vm), 14);
        assert_eq!(control_on(&vm), Json::Bool(false));
        // The script's own jump block ends while control is off (a menu
        // closing): the lock still holds jump.
        vm.load("menu", "input.block('jump', false)").unwrap();
        assert!(has_jump(), "the lock's own claim on jump");
        // A per-frame block of jump that stops doesn't end the lock's.
        vm.load_fivem("frame", "DisableControlAction(0, 22, true)").unwrap();
        assert!(vm.fire("tick", &[]).is_empty());
        assert!(vm.fire("tick", &[]).is_empty());
        assert!(has_jump());
        on(&vm);
        assert!(!has_jump(), "no claim on jump is left");
        assert_eq!(held(&vm), 6, "the resource's other blocks stay");
        // The other order: locked first, then the script blocks jump its own
        // way; control coming back leaves that block, and ending it frees jump.
        off(&vm);
        vm.load("menu", "input.block('jump', true)").unwrap();
        on(&vm);
        assert!(has_jump(), "the script's own claim on jump");
        assert_eq!(held(&vm), 7);
        vm.load("menu", "input.block('jump', false)").unwrap();
        assert!(!has_jump());
    }

    /// A per-frame block refused for room is asked again once there is
    /// room; and two resources blocking the same action each keep theirs.
    #[test]
    fn a_refused_frame_block_is_asked_again_and_resources_keep_their_own() {
        let (vm, shared) = editor();
        vm.function("", "me", |lua, ()| sixm_script::to_lua(lua, &serde_json::json!({"id": 3}))).unwrap();
        for f in ["has_key", "pressed", "down"] {
            vm.function("input", f, |_, _: mlua::Value| Ok(false)).unwrap();
        }
        vm.function("input", "overlay_busy", |_, ()| Ok(false)).unwrap();
        vm.set("CLIENT", true).unwrap();
        vm.enable_fivem(&sixm_script::fivem::Info::default()).unwrap();
        let jump = crate::control_actions::action("jump").unwrap();
        let holds_jump = |who: &str| shared.borrow().blocked.get(who).is_some_and(|b| b.contains(&jump));
        vm.load("fill", "for i = 1, 16 do input.block(i, true) end").unwrap();
        vm.load_fivem("frame", "ok = pcall(DisableControlAction, 0, 22, true)").unwrap();
        assert_eq!(vm.eval("return ok").unwrap(), Json::Bool(false));
        assert!(!holds_jump("editor"));
        vm.load("free", "input.block(1, false)").unwrap();
        vm.load_fivem("frame", "DisableControlAction(0, 22, true)").unwrap();
        assert!(holds_jump("editor"), "taken once there is room");
        // Another resource's own block of jump outlives this one's frame block.
        shared.borrow_mut().blocked.entry("other".into()).or_default().insert(jump);
        assert!(vm.fire("tick", &[]).is_empty());
        assert!(vm.fire("tick", &[]).is_empty());
        assert!(!holds_jump("editor") && holds_jump("other"));
        assert!(super::blocked_actions(&shared.borrow()).contains(&jump));
    }

    /// Claim names are bounded: a resource holds at most 64 claims, a 65th
    /// on an action it already blocks is refused before anything is kept,
    /// and giving claims back makes room again without touching the others.
    #[test]
    fn a_resource_holds_a_bounded_number_of_block_claims() {
        let (vm, shared) = editor();
        let claims = |vm: &Vm| shared.borrow().block_claims.get(vm.name()).map_or(0, |a| a.values().map(|c| c.len()).sum::<usize>());
        let jump = crate::control_actions::action("jump").unwrap();
        vm.load("many", "for i = 1, 64 do input.block('jump', true, 'c' .. i) end").unwrap();
        assert_eq!(claims(&vm), 64);
        let err = vm.load("one more", "input.block('jump', true, 'c65')").unwrap_err().to_string();
        assert!(err.contains("too many block claims"), "{err}");
        assert_eq!(claims(&vm), 64, "nothing kept of the refused claim");
        // Giving back is never refused, and frees room for one more.
        assert_eq!(vm.eval("return input.block('jump', false, 'c1')").unwrap(), Json::Bool(true));
        vm.load("again", "input.block('jump', true, 'c65')").unwrap();
        assert_eq!(claims(&vm), 64);
        // Over and over: taking and giving back the same claim keeps one record.
        vm.load("churn", "for _ = 1, 100 do input.block('jump', false, 'c65') input.block('jump', true, 'c65') end").unwrap();
        assert_eq!(claims(&vm), 64);
        // Every claim given back: the action is free and nothing is kept.
        vm.load("all", "for i = 2, 65 do input.block('jump', false, 'c' .. i) end").unwrap();
        assert_eq!(claims(&vm), 0);
        assert!(shared.borrow().block_claims.get(vm.name()).is_none());
        assert!(!shared.borrow().blocked.get(vm.name()).is_some_and(|b| b.contains(&jump)));
    }

    /// Two resources block apart: one stopping keeps the other's.
    #[test]
    fn one_resource_stopping_keeps_anothers_blocks() {
        let (vm, shared) = editor();
        let other = Vm::new("other", Limits::CLIENT, |_| {}).unwrap();
        input_claims(&other, &shared).unwrap();
        vm.load("a", "input.block('jump', true)").unwrap();
        other.load("b", "input.block('jump', true); input.block('wheel', true)").unwrap();
        shared.borrow_mut().release_failed_start("editor");
        let s = shared.borrow();
        assert!(s.blocked.get("editor").is_none());
        assert_eq!(s.blocked.get("other").map(|b| b.len()), Some(2));
    }

    /// The union of every resource's blocks: an action stays blocked while
    /// any resource still holds it.
    #[test]
    fn the_blocked_actions_are_the_union_of_every_resource() {
        let (vm, shared) = editor();
        let other = Vm::new("other", Limits::CLIENT, |_| {}).unwrap();
        input_claims(&other, &shared).unwrap();
        let id = |n: &str| crate::control_actions::action(n).unwrap();
        assert!(super::blocked_actions(&shared.borrow()).is_empty());
        vm.load("a", "input.block('jump', true); input.block('aim', true)").unwrap();
        other.load("b", "input.block('jump', true); input.block('wheel', true)").unwrap();
        let both: std::collections::BTreeSet<u32> = [id("jump"), id("aim"), id("wheel")].into();
        assert_eq!(super::blocked_actions(&shared.borrow()), both);
        // One lets go of `jump`: the other still has it.
        vm.load("give", "input.block('jump', false)").unwrap();
        assert!(super::blocked_actions(&shared.borrow()).contains(&id("jump")));
        // The one that stops takes only its own.
        shared.borrow_mut().release_input("other");
        assert_eq!(super::blocked_actions(&shared.borrow()), [id("aim")].into());
        shared.borrow_mut().release_input("editor");
        assert!(super::blocked_actions(&shared.borrow()).is_empty());
    }

    /// A host that writes down every native it is asked for and every log
    /// line, per thread (each test runs on its own), and answers as told.
    mod recording_host {
        use larp_mod_api::{Api, CommandFn, RawPad, RawRow, ScriptStartFn, TickFn, VERSION};
        use std::cell::{Cell, RefCell};
        use std::ffi::{c_char, c_void, CStr};

        thread_local! {
            /// `(native hash, argument slots)` in call order.
            pub static CALLS: RefCell<Vec<(u64, Vec<u64>)>> = const { RefCell::new(Vec::new()) };
            pub static LOGS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
            /// Whether the game knows the native.
            pub static KNOWN: Cell<bool> = const { Cell::new(true) };
        }

        pub fn calls() -> Vec<(u64, Vec<u64>)> {
            CALLS.with(|c| std::mem::take(&mut *c.borrow_mut()))
        }
        pub fn logs() -> Vec<String> {
            LOGS.with(|l| std::mem::take(&mut *l.borrow_mut()))
        }

        extern "C" fn invoke(hash: u64, args: *const u64, n: u32, _: *mut u64) -> bool {
            // SAFETY: `Mod::call` passes a slice of `n` slots.
            let slots = if n == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(args, n as usize) }.to_vec() };
            CALLS.with(|c| c.borrow_mut().push((hash, slots)));
            KNOWN.with(Cell::get)
        }
        extern "C" fn log(_: *const c_char, text: *const c_char) {
            // SAFETY: `Mod::log` passes a NUL-ended string.
            let text = unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned();
            LOGS.with(|l| l.borrow_mut().push(text));
        }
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

    /// What the tick asks the game: `DISABLE_CONTROL_ACTION(0, id, false)`
    /// once per blocked action, nothing when none is blocked, and the log
    /// line once per change.
    #[test]
    fn each_tick_disables_every_blocked_action_once_in_control_group_0() {
        use super::Runtime;
        let m = larp_mod_api::Mod::new(&recording_host::API, "block-tick-test").unwrap();
        let mut rt = Runtime::default();
        let id = |n: &str| crate::control_actions::action(n).unwrap();
        let native = larp_mod_api::natives::DISABLE_CONTROL_ACTION;
        // Nothing blocked: the game is not asked.
        rt.block_controls(&m);
        assert!(recording_host::calls().is_empty());
        assert!(recording_host::logs().is_empty());

        // Two resources, `jump` in both: one call each, control 0, not "related".
        rt.shared.borrow_mut().blocked.insert("a".into(), [id("jump"), id("aim")].into());
        rt.shared.borrow_mut().blocked.insert("b".into(), [id("jump")].into());
        rt.block_controls(&m);
        let mut want = vec![(native, vec![0, u64::from(id("aim")), 0]), (native, vec![0, u64::from(id("jump")), 0])];
        want.sort();
        let mut got = recording_host::calls();
        got.sort();
        assert_eq!(got, want);
        assert_eq!(recording_host::logs(), ["input: game controls kept from the game"]);
        // The next tick asks again (the game forgets at the frame's end) but
        // does not log again.
        rt.block_controls(&m);
        assert_eq!(recording_host::calls().len(), 2);
        assert!(recording_host::logs().is_empty());

        // All given back: no call, and a later block logs again.
        rt.shared.borrow_mut().blocked.clear();
        rt.block_controls(&m);
        assert!(recording_host::calls().is_empty());
        rt.shared.borrow_mut().blocked.insert("a".into(), [id("attack")].into());
        recording_host::KNOWN.with(|k| k.set(false));
        rt.block_controls(&m);
        assert_eq!(recording_host::calls(), [(native, vec![0, u64::from(id("attack")), 0])]);
        assert_eq!(recording_host::logs(), ["input: cannot keep game controls from the game"]);
        rt.block_controls(&m);
        assert!(recording_host::logs().is_empty(), "once per change");
    }

    /// `Runtime::start` reads the game's mode (`story::active`), which is kept
    /// in statics the car tests share: hold their lock, and make the mode be
    /// read again on the way in and out.
    struct ModeTurn(#[allow(dead_code)] std::sync::MutexGuard<'static, ()>);
    impl ModeTurn {
        fn take() -> ModeTurn {
            let turn = crate::story::MODE_TEST.lock().unwrap_or_else(|e| e.into_inner());
            crate::story::read_again();
            ModeTurn(turn)
        }
    }
    impl Drop for ModeTurn {
        fn drop(&mut self) {
            crate::story::read_again();
        }
    }

    fn block_bundle(name: &str, script: &str) -> larp_net::Bundle {
        let files = [("main.luau".to_owned(), script.to_owned())].into();
        larp_net::Bundle::new(name, vec!["main.luau".into()], files)
    }

    /// The wiring, not the sets: a resource started the real way, then
    /// stopped through `Runtime::stop`, leaves nothing blocked, and the next
    /// tick does not ask the game.
    #[test]
    fn stopping_a_resource_ends_its_blocks_and_the_next_tick_asks_nothing() {
        use super::Runtime;
        let _mode = ModeTurn::take();
        let m = larp_mod_api::Mod::new(&recording_host::API, "block-stop-test").unwrap();
        let mut rt = Runtime::default();
        rt.start(&m, block_bundle("block-stop", "input.block('attack', true); input.block('jump', true)"));
        assert!(rt.running.contains_key("block-stop"));
        assert_eq!(rt.shared.borrow().blocked.get("block-stop").map(|b| b.len()), Some(2));
        rt.block_controls(&m);
        assert_eq!(recording_host::calls().len(), 2);
        recording_host::logs();
        rt.stop(&m, "block-stop");
        assert!(rt.shared.borrow().blocked.is_empty());
        rt.block_controls(&m);
        assert!(recording_host::calls().is_empty(), "after the stop the game is not asked");
    }

    /// A script that blocks and then fails to load never runs, so `stop`
    /// never sees it: `start`'s failure path has to give the blocks back.
    #[test]
    fn a_failed_start_ends_its_blocks() {
        use super::Runtime;
        let _mode = ModeTurn::take();
        let m = larp_mod_api::Mod::new(&recording_host::API, "block-fail-test").unwrap();
        let mut rt = Runtime::default();
        // Another resource's block stays through the failure.
        rt.start(&m, block_bundle("block-keeps", "input.block('wheel', true)"));
        rt.start(&m, block_bundle("block-fails", "input.block('attack', true); error('does not load')"));
        assert!(!rt.running.contains_key("block-fails"));
        let s = rt.shared.borrow();
        assert!(s.blocked.get("block-fails").is_none());
        assert_eq!(s.blocked.get("block-keeps").map(|b| b.len()), Some(1));
        drop(s);
        rt.block_controls(&m);
        assert_eq!(recording_host::calls().len(), 1);
        rt.stop(&m, "block-keeps");
        assert!(rt.shared.borrow().blocked.is_empty());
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

/// A preset key as `skin.preset` gives it: up to 8 hex digits, `0x` allowed, not zero.
fn parse_preset(text: &str) -> Option<u32> {
    let digits = text.trim_start_matches("0x");
    if digits.is_empty() || digits.len() > 8 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) { return None; }
    u32::from_str_radix(digits, 16).ok().filter(|&k| k != 0)
}

#[cfg(test)]
mod preset_key_tests {
    use super::parse_preset;

    #[test]
    fn takes_what_skin_preset_gives_and_nothing_else() {
        assert_eq!(parse_preset("c3cf4581"), Some(0xc3cf_4581));
        assert_eq!(parse_preset("0xbfbdbc96"), Some(0xbfbd_bc96));
        assert_eq!(parse_preset("7"), Some(7));
        for bad in ["", "0x", "0", "00000000", "123456789", "+1", "c3cf458g", " c3cf4581"] {
            assert_eq!(parse_preset(bad), None, "{bad:?}");
        }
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
fn each_server_keeps_its_own_resource_values() {
    let data = std::path::Path::new("data");
    let (a, b) = ("A".repeat(64), "b".repeat(64));
    let at_a = kept_file(data, Some(&a), "qb-phone").unwrap();
    let at_b = kept_file(data, Some(&b), "qb-phone").unwrap();
    assert_ne!(at_a, at_b, "a resource of the same name on another server has its own file");
    assert_eq!(at_a, data.join("resources").join("kept").join("a".repeat(64)).join("qb-phone.json"));
    assert_eq!(kept_file(data, Some(&a), "QB-Phone").unwrap(), at_a);
    // Only a plain server and a plain name make a file.
    for server in [None, Some("../x"), Some(&*"a".repeat(63)), Some(&*format!("{}:", "a".repeat(63)))] {
        assert!(kept_file(data, server, "radar").is_err(), "{server:?}");
    }
    for name in ["", "../radar", "a/b", "a.b", "radar:x", &"r".repeat(65)] {
        assert!(kept_file(data, Some(&a), name).is_err(), "{name:?}");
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

#[cfg(test)]
mod map_icon_api_tests {
    use super::{map_icon, Limits, Vm};
    use base64::Engine as _;
    use std::collections::BTreeMap;

    #[test]
    fn resource_files_are_required_and_bad_images_fail() {
        let files = BTreeMap::from([
            ("bad.png".into(), "bm90IGEgcG5n".into()),
            ("large.png".into(), "A".repeat(409_601)),
        ]);
        let vm = Vm::new("map-api-validation-test", Limits::CLIENT, |_| {}).unwrap();
        map_icon(&vm, files, true).unwrap();
        vm.load("test", r#"
            local function rejected(path)
                local sprite, why = map.icon("test", path)
                assert(sprite == nil and type(why) == "string")
            end
            rejected("https://example.invalid/icon.png")
            rejected("../icon.png")
            rejected("missing.png")
            rejected("bad.png")
            rejected("large.png")
        "#).unwrap();
    }

    #[test]
    fn declared_png_registers_and_can_be_removed() {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 2, 2);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header().unwrap().write_image_data(&[255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255]).unwrap();
        }
        let files = BTreeMap::from([("icons/test.png".into(), base64::engine::general_purpose::STANDARD.encode(bytes))]);
        let _turn = crate::map_icons::TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
        let vm = Vm::new("map-api-register-test", Limits::CLIENT, |_| {}).unwrap();
        map_icon(&vm, files, true).unwrap();
        vm.load("test", r#"
            local icon, why = map.icon("test", "icons/test.png")
            assert(type(icon) == "string" and why == nil)
            assert(map.icon("test", "icons/test.png") == icon)
            assert(map.icon("test", nil) == nil)
        "#).unwrap();
        crate::map_icons::wait_made("map-api-register-test");
        crate::map_icons::release("map-api-register-test");
    }

    #[test]
    fn guarded_example_uses_native_sprite_on_old_clients() {
        let vm = Vm::new("map-api-legacy-test", Limits::CLIENT, |_| {}).unwrap();
        vm.load("old client", r#"
            map = {}
            local icon = map.icon and map.icon("meet", "icons/meet.png")
            assert((icon or "blip_race") == "blip_race")
        "#).unwrap();
    }

    #[test]
    fn unavailable_api_returns_a_reason() {
        let vm = Vm::new("map-api-old-test", Limits::CLIENT, |_| {}).unwrap();
        map_icon(&vm, BTreeMap::new(), false).unwrap();
        vm.load("test", r#"local icon, why = map.icon("test", "test.png"); assert(icon == nil and why)"#).unwrap();
    }
}
