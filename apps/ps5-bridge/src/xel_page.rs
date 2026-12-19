// SPDX-License-Identifier: GPL-3.0-or-later
//! The pages of the XEL roleplay framework as pad panels: xel_core (money and needs, speedometer, menus, forms,
//! inventory, characters, the death screen), xel_id (papers), xel_school (the theory test) and xel_chat.
//! Derived from XEL (https://github.com/xel-framework/xel, LGPL-3.0-or-later): the words in `WORDS`, the messages and
//! callbacks, and the rules of its pages (ui/main.js, menus.js, inventory.js, characters.js, drive.js, school.js,
//! card.js, chat.js), written again in Rust for a controller and a text panel.

use crate::host::{Panel, Tone};
use crate::pages::*;
use serde_json::{Map, Value as Json, json};
use std::collections::BTreeMap;

pub fn page_for(resource: &str, keys: &crate::keymap::Map) -> Option<Box<dyn Page>> {
    Some(match resource {
        "xel_core" => Box::new(Core::new(keys)),
        "xel_id" => Box::new(Papers::default()),
        "xel_school" => Box::new(School::default()),
        "xel_chat" => Box::new(Chat::new()),
        _ => return None,
    })
}

const WORDS: &[(&str, &str)] = &[
    ("locale_code", "en-US"), ("dob_order", "mdy"), ("unit_g", "{n} g"), ("unit_kg", "{n} kg"),
    ("hud_cash", "Cash"), ("hud_bank", "Bank"), ("hud_dirty", "Marked cash"), ("hud_society", "Company money"), ("inventory_drawn", "Out"),
    ("hud_off_duty", "Off duty"), ("hud_id", "ID {id}"), ("hud_hunger", "Hunger"), ("hud_thirst", "Thirst"), ("hud_height", "Altitude"), ("progress_cancel", "Cancel"),
    ("death_title", "You are down"), ("death_wait", "Another player can still revive you."), ("death_ready", "Wait for help, or go to the hospital."),
    ("death_timer", "Time left"), ("death_respawn", "Go to the hospital"), ("death_respawn_fee", "Go to the hospital for {fee}"),
    ("characters_title", "Choose a character"), ("characters_count", "{used} of {max}"), ("characters_new", "New character"), ("characters_play", "Play"),
    ("characters_choose", "Select"), ("characters_loading", "Loading {name}"), ("characters_wait", "You can play again in {seconds} s"),
    ("characters_look", "Getting your character ready"), ("characters_look_wait", "Getting your character ready: {seconds} s"), ("characters_delete", "Delete"),
    ("characters_delete_title", "Delete {name}?"), ("characters_delete_text", "Money, items and job go too. This can't be undone."),
    ("characters_delete_confirm", "Delete"), ("characters_delete_keep", "Keep"), ("characters_deleting", "Deleting {name}"),
    ("characters_last_played", "Last played"), ("characters_never_played", "Never"),
    ("character_id", "Citizen ID"), ("character_firstname", "First name"), ("character_lastname", "Last name"), ("character_dob", "Date of birth"),
    ("character_sex", "Sex"), ("character_nationality", "Nationality"), ("character_look", "Style"), ("character_outfit", "Person"),
    ("outfit_n", "Person {n}"), ("outfit_picking", "Finding someone…"), ("outfit_none", "—"), ("outfit_random", "Another person"),
    ("person_coming", "Loading character…"), ("world_loading", "Entering the city…"), ("sex_m", "Male"), ("sex_f", "Female"),
    ("dob_day", "Day"), ("dob_month", "Month"), ("dob_year", "Year"),
    ("create_title", "New character"), ("create_submit", "Create character"), ("create_busy", "Creating character"), ("create_back", "Back"),
    ("create_need_firstname", "Enter a first name."), ("create_need_lastname", "Enter a last name."),
    ("create_need_dob", "Enter a real date of birth, with a four-digit year."), ("create_need_nationality", "Enter a nationality."),
    ("inventory_title", "Inventory"), ("inventory_weight", "{used} of {max}"), ("inventory_pick", "Pick an item to see what you can do with it."),
    ("inventory_slot_empty", "Empty slot"), ("inventory_count", "Amount"), ("inventory_use", "Use"), ("inventory_move", "Move"), ("inventory_place", "Put down"),
    ("inventory_moving", "Choose a slot for {label}."), ("inventory_put_in", "Put in {label}"), ("inventory_take", "Take"), ("inventory_split", "Split"),
    ("inventory_split_do", "Split off {n}"), ("inventory_put_in_n", "Put {n} in {label}"), ("inventory_take_n", "Take {n}"), ("inventory_give", "Give"),
    ("inventory_give_to", "Give {n} to"), ("inventory_give_nobody", "Nobody is close enough. Stand next to the player and try again."),
    ("inventory_destroy", "Destroy"), ("inventory_destroy_text", "Destroyed items are gone for good."), ("inventory_destroy_do", "Destroy {n}"),
    ("inventory_back", "Back"), ("inventory_all", "All"),
    ("kind_food", "Food"), ("kind_drink", "Drink"), ("kind_care", "Care"), ("kind_weapon", "Weapon"), ("kind_gear", "Gear"), ("kind_other", "Other"),
    ("meta_name", "Name"), ("meta_dob", "Date of birth"), ("meta_citizenid", "Citizen ID"), ("meta_serial", "Serial number"), ("meta_plate", "Plate"),
    ("inventory_close", "Close"), ("inventory_no_room", "There is no free slot in {label}."),
    ("menu_select", "Select"), ("menu_back", "Back"), ("menu_close", "Close"), ("menu_position", "{n} of {max}"), ("menu_empty", "Nothing to choose here."),
    ("dialog_confirm", "Confirm"), ("dialog_cancel", "Cancel"), ("dialog_yes", "Yes"), ("dialog_no", "No"), ("dialog_choose", "Choose one"),
    ("dialog_required", "Fill this in."), ("dialog_required_choice", "Pick an option to continue."), ("dialog_required_check", "Tick this to continue."),
    ("dialog_not_number", "Enter a number."), ("dialog_min", "Enter {min} or more."), ("dialog_max", "Enter {max} or less."),
    ("dialog_min_length", "Use at least {min} characters."), ("dialog_max_length", "Use {max} characters or fewer."),
    ("error_generic", "That didn't work. Try again."), ("error_no_answer", "The server didn't answer. Try again."),
];

/// The page's words and how it writes money, amounts and dates.
struct Words { own: BTreeMap<String, String>, currency: String }
impl Words {
    fn t(&self, key: &str) -> String {
        self.own.get(key).cloned().unwrap_or_else(|| WORDS.iter().find(|w| w.0 == key).map_or(key, |w| w.1).to_owned())
    }
    /// In one pass, so that a name with braces in it stays what it is.
    fn tv(&self, key: &str, vars: &[(&str, &str)]) -> String {
        let raw = self.t(key);
        let (mut out, mut rest) = (String::new(), raw.as_str());
        while let Some(i) = rest.find('{') {
            out.push_str(&rest[..i]);
            rest = &rest[i..];
            match vars.iter().find(|(k, _)| rest[1..].strip_prefix(k).is_some_and(|r| r.starts_with('}'))) {
                Some((k, v)) => { out.push_str(v); rest = &rest[k.len() + 2..]; }
                None => { out.push('{'); rest = &rest[1..]; }
            }
        }
        out + rest
    }
    fn has(&self, key: &str) -> bool { self.own.contains_key(key) || WORDS.iter().any(|w| w.0 == key) }
    fn money(&self, n: f64) -> String {
        let n = n.round().clamp(-1e15, 1e15);
        format!("{}{}{}", if n < 0.0 { "-" } else { "" }, self.currency, grouped(n.abs() as u64, ","))
    }
    fn count(&self, n: f64) -> String {
        let code = self.t("locale_code").to_lowercase();
        let (group, point) = match &code[..code.len().min(2)] { "en" | "ja" | "zh" | "ko" | "th" | "he" => (",", "."), "fr" | "pl" | "cs" | "ru" | "uk" | "sv" | "nb" | "fi" | "hu" | "sk" | "bg" => (" ", ","), _ => (".", ",") };
        let h = (n.abs().min(1e13) * 100.0).round() as u64;
        let mut s = format!("{}{}", if n < 0.0 { "-" } else { "" }, grouped(h / 100, group));
        if h % 100 != 0 { s.push_str(point); s.push_str(format!("{:02}", h % 100).trim_end_matches('0')); }
        s
    }
    fn weight(&self, g: f64) -> String {
        if g.abs() < 1000.0 { self.tv("unit_g", &[("n", &self.count(g.round()))]) } else { self.tv("unit_kg", &[("n", &self.count((g / 10.0).round() / 100.0))]) }
    }
    fn date(&self, v: &Json) -> String {
        let s = text(v, 40);
        let (y, m, d) = match v.as_f64().or_else(|| s.parse().ok()) {
            Some(n) if n.is_finite() => civil((if n > 1e11 { n / 1000.0 } else { n } / 86400.0).floor().clamp(-1e6, 1e7) as i64),
            _ => {
                let p: Vec<i64> = s.get(..10).unwrap_or("").split('-').filter_map(|x| x.parse().ok()).collect();
                let [y, m, d] = p[..] else { return s };
                (y, m, d)
            }
        };
        let code = self.t("locale_code").to_lowercase();
        match code.split('-').next().unwrap_or("") {
            "en" if !code.contains("us") && code != "en" => format!("{d:02}/{m:02}/{y}"),
            "en" => format!("{m:02}/{d:02}/{y}"),
            "de" | "pl" | "ru" | "tr" | "cs" | "fi" | "nb" | "uk" | "ro" => format!("{d:02}.{m:02}.{y}"),
            "nl" => format!("{d:02}-{m:02}-{y}"),
            "sv" | "lt" => format!("{y}-{m:02}-{d:02}"),
            _ => format!("{d:02}/{m:02}/{y}"),
        }
    }
}
fn grouped(n: u64, sep: &str) -> String {
    let s = n.to_string();
    let mut o = String::new();
    for (i, c) in s.chars().enumerate() { if i > 0 && (s.len() - i) % 3 == 0 { o.push_str(sep); } o.push(c); }
    o
}
/// Days since 1970 as a date.
fn civil(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, doy - (153 * mp + 2) / 5 + 1)
}
fn days_in(y: i64, m: i64) -> i64 {
    match m { 2 => if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 { 29 } else { 28 }, 4 | 6 | 9 | 11 => 30, 1..=12 => 31, _ => 0 }
}
fn today() -> (i64, i64, i64) {
    civil(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64 / 86400))
}
fn hex(v: &Json) -> Option<Tone> {
    let h = v.as_str()?.strip_prefix('#').filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let n = u32::from_str_radix(h, 16).ok()?;
    Some(Tone::Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8))
}
/// Light enough for the panel's dark ground.
fn readable(t: Tone) -> Tone {
    let Tone::Rgb(r, g, b) = t else { return t };
    let light = 0.3 * r as f64 + 0.59 * g as f64 + 0.11 * b as f64;
    if light >= 110.0 { return t; }
    let k = ((110.0 - light) / (255.0 - light)).clamp(0.0, 1.0);
    let up = |v: u8| (v as f64 + (255.0 - v as f64) * k) as u8;
    Tone::Rgb(up(r), up(g), up(b))
}

/// A key as the PS5 player presses it: XEL sends the controller's letters ("RB ↓") once the pad is in use, and the
/// keyboard's before that ("E"), which the bridge's key list has a chord for.
fn key_label(keys: &crate::keymap::Map, t: &str) -> String {
    let t = t.trim();
    if t.is_empty() { return String::new(); }
    let part = |p: &str| Some(match p { "A" => "X", "B" => "O", "X" => "Square", "Y" => "Triangle", "LB" => "L1", "RB" => "R1", "\u{2191}" => "Up", "\u{2193}" => "Down", "\u{2190}" => "Left", "\u{2192}" => "Right", _ => return None });
    let parts: Vec<Option<&str>> = t.split(' ').map(part).collect();
    if parts.iter().all(|p| p.is_some()) { return parts.into_iter().flatten().collect::<Vec<_>>().join("+"); }
    key_chord(keys, t)
}
/// A keyboard key's chord.
fn key_chord(keys: &crate::keymap::Map, t: &str) -> String {
    crate::keymap::canon(t).and_then(|k| keys.iter().find(|m| m.0 == k)).filter(|m| m.1 != 0)
        .map_or_else(|| text(&json!(t), 16), |m| crate::host::pad_label(m.1).replace(" + ", "+").replace("Cross", "X").replace("Circle", "O"))
}

const PATIENCE: f64 = 1.5; // then an answered menu closes by itself
const LIST: usize = 7;

struct MenuS { id: Json, title: String, subtitle: String, items: Vec<MItem>, at: usize, busy: Option<f64>, waiting: bool, back: bool, error: String }
struct MItem { label: String, about: String, right: String, off: bool }

enum Input { Text { value: String, number: bool, min: Option<f64>, max: Option<f64>, hint: String }, Select { options: Vec<(Json, String)>, at: Option<usize> }, Check(bool) }
struct Field { name: String, label: String, required: bool, input: Input, problem: String }
struct Form { id: Json, title: String, text: String, confirm: String, cancel: String, fields: Vec<Field>, at: usize, busy: Option<f64>, waiting: bool, error: String, pick: Option<usize> }

/// What kind of thing an item is when its script doesn't say: by the words in its name, the first line that fits (XEL's
/// `ITEM_WORDS` and `KINDS`, icons.js). "." ends a word there, "^" begins the name, "$" ends it.
const ITEM_KINDS: &[(&str, &str)] = &[
    ("ammo bullet shell round magazine clip rifle shotgun smg carbine flashbang flash_bang stungrenade stun_grenade pistol gun revolver taser machete knife blade dagger molotov sticky explosive c4. bomb grenade golf ^bat$ _bat$ baseball baton club", "weapon"),
    ("cuff binocular lockpick lock_pick picklock", "gear"), ("idcard id_card license licence passport badge card", "other"), ("fishingrod fishing_rod ^rod$", "gear"), ("key", "other"), ("phone tablet radio walkie", "gear"),
    ("cola soda water juice lemonade drink coffee tea. beer wine whisk vodka rum. tequila alcohol", "drink"),
    ("sandwich toast burger taco pizza hotdog hot_dog meal donut bread apple orange lime fruit mango banana fish shrimp crab", "food"),
    ("bandage gauze plaster defib medkit med_kit firstaid first_aid medic pill painkiller aspirin antibiotic", "care"),
    ("toolbox repair toolkit", "gear"), ("hammer crowbar", "weapon"), ("wrench tool screwdriver drill", "gear"),
    ("cash money bill marked dirty weed leaf seed plant cannabis coke cocaine meth powder heroin bag note paper document receipt map contract ticket flyer", "other"), ("fuel petrol gascan gas_can jerry", "gear"),
    ("lighter match cigar smoke joint watch ring jewel necklace diamond chain", "other"), ("shirt vest armor armour jacket clothes", "gear"), ("ore iron steel scrap metal gold copper stone", "other"),
    ("rope tape wire cable mask flashlight flash_light torch lamp", "gear"),
];
fn kind_of(name: &str) -> &'static str {
    let n = name.to_lowercase();
    let hit = |w: &str| {
        if let Some(w) = w.strip_suffix('.') { return n.match_indices(w).any(|(i, _)| !n[i + w.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')); }
        let (from, w) = w.strip_prefix('^').map_or((false, w), |w| (true, w));
        let (to, w) = w.strip_suffix('$').map_or((false, w), |w| (true, w));
        match (from, to) { (true, true) => n == w, (_, true) => n.ends_with(w), _ => n.contains(w) }
    };
    ITEM_KINDS.iter().find(|k| k.0.split(' ').any(hit)).map_or("other", |k| k.1)
}

#[derive(Clone, Debug, PartialEq)]
struct Thing { slot: i64, name: String, label: String, count: i64, weight: f64, usable: bool, drawn: bool, kind: String, about: String, meta: Json }
struct Tray { id: String, label: String, slots: i64, weight: f64, max: f64, items: Vec<Thing> }
#[derive(Clone, Copy, Debug, PartialEq)]
enum Card { None, Acts, Split, Give, Destroy }
#[derive(Clone, Copy, Debug, PartialEq)]
enum Do { Use, Give, Destroy, Send, Move, Split, Close, Amount, All, SplitOff, SendN, DestroyN, GiveTo(usize), Back }
struct Inv { player: Tray, other: Option<Tray>, nearby: Vec<(Json, String)>, side: bool, slot: i64, card: Card, at: usize, amount: i64, carry: Option<(bool, i64, i64)>, pending: bool, follow: Option<(bool, i64)>, error: String }

struct Person { id: Json, name: String, job: String, dob: Json, sex: String, cash: f64, bank: f64, last: Json, model: String, preset: Json, pieces: Json }
struct Model { id: Json, label: String, model: String }
#[derive(Default)]
struct Rolls { list: Vec<(u32, Option<String>)>, at: usize }
#[derive(Clone, Copy, PartialEq)]
enum See { Pick, Delete, Create }
struct Draft { first: String, last: String, dob: [String; 3], nation: String, female: bool, model: usize, at: usize, seen: BTreeMap<(bool, usize), Rolls> }
struct Chars { list: Vec<Person>, max: usize, can_delete: bool, models: [Vec<Model>; 2], see: See, current: usize, point: usize, play_at: f64, busy: Option<(String, f64)>, error: String, draft: Draft }

struct Down { until: f64, allowed: bool, key: String, fee: f64, asked: bool }

pub struct Core {
    w: Words,
    keymap: crate::keymap::Map,
    keys: BTreeMap<String, String>,
    accent: Tone,
    brand: String,
    always: bool,
    off: bool,
    dash: Json,
    hud: Map<String, Json>,
    drive: Map<String, Json>,
    /// Rows up for a moment, and the money that came and went meanwhile.
    up: BTreeMap<&'static str, f64>,
    sums: BTreeMap<&'static str, f64>,
    notes: Vec<(String, f64)>,
    waiting: Vec<(String, f64)>,
    prompt: Option<(String, String)>,
    progress: Option<(Json, String, f64, f64, bool)>,
    death: Option<Down>,
    menu: Option<MenuS>,
    form: Option<Form>,
    inv: Option<Inv>,
    chars: Option<Chars>,
    look: (bool, f64),
    outfits: bool,
    read: u32,
    rolls: u32,
    coming: Option<f64>,
    loading: Option<(bool, f64)>,
}

const PURSES: [&str; 4] = ["bank", "cash", "dirty", "society"];
const NEEDS: [&str; 2] = ["hunger", "thirst"];

#[derive(Clone, Copy, PartialEq)]
enum Front { Chars, Form, Menu, Death, Inv }

impl Core {
    fn new(keys: &crate::keymap::Map) -> Core {
        Core { w: Words { own: BTreeMap::new(), currency: "$".into() }, keymap: keys.clone(), keys: BTreeMap::new(), accent: ACCENT, brand: String::new(), always: false, off: false, dash: Json::Null,
            hud: Map::new(), drive: Map::new(), up: BTreeMap::new(), sums: BTreeMap::new(), notes: vec![], waiting: vec![], prompt: None, progress: None, death: None, menu: None, form: None,
            inv: None, chars: None, look: (true, 0.0), outfits: false, read: 0, rolls: 0, coming: None, loading: None }
    }
    /// The screen on top: the page's own order.
    fn front(&self) -> Option<Front> {
        if self.chars.is_some() { Some(Front::Chars) } else if self.form.is_some() { Some(Front::Form) } else if self.menu.is_some() { Some(Front::Menu) }
        else if self.death.is_some() { Some(Front::Death) } else if self.inv.is_some() { Some(Front::Inv) } else { None }
    }
    fn fail_words(&self, e: &str) -> String {
        // the script's own code for an error, if the page has words for it
        let k = format!("error_{e}");
        if self.w.has(&k) { self.w.t(&k) } else if e.is_empty() || !e.contains(' ') { self.w.t("error_generic") } else { text(&json!(e), 160) }
    }

    /// The button of "interact" (the prompt, the death screen): always its chord. XEL names the pad's button or the keyboard's
    /// key by what was pressed last, and a chord here counts as both, so its label would jump between the two.
    fn interact_key(&self, sent: &str) -> String {
        let chord = self.keys.get("interact").filter(|k| crate::keymap::canon(k).is_some_and(|k| self.keymap.iter().any(|m| m.0 == k && m.1 != 0)));
        chord.map_or_else(|| key_label(&self.keymap, sent), |k| key_chord(&self.keymap, k))
    }
    fn init(&mut self, m: &Json) {
        self.w.own = m["locale"].as_object().map(|o| o.iter().filter(|(k, _)| k.len() <= 64).take(600).filter_map(|(k, v)| Some((k.clone(), v.as_str()?.chars().take(400).collect()))).collect()).unwrap_or_default();
        if !m["currency"].is_null() { self.w.currency = text(&m["currency"], 8); }
        if let Some(k) = m["keys"].as_object() { self.keys.extend(k.iter().filter(|(k, _)| k.len() <= 32).take(16).map(|(k, v)| (k.clone(), text(v, 16)))); }
        self.accent = hex(&m["theme"]["accent"]).map_or(ACCENT, readable);
        self.brand = text(&m["theme"]["name"], 40);
        self.always = m["hudMode"] == "always";
        self.off = m["hudMode"] == "off";
        self.dash = m["drive"].clone();
    }

    fn on_hud(&mut self, m: &Json, now: f64) {
        let before = if self.hud.get("visible").is_some_and(is) { self.hud.clone() } else { Map::new() };
        for (k, v) in m.as_object().into_iter().flatten() { if k != "action" && (self.hud.len() < 64 || self.hud.contains_key(k)) { self.hud.insert(k.clone(), v.clone()); } }
        let n = |o: &Map<String, Json>, k: &str| o.get(k).and_then(Json::as_f64);
        for k in PURSES {
            let by = match (n(&before, k), n(&self.hud, k)) { (Some(a), Some(b)) => (b - a).round(), _ => 0.0 };
            if by != 0.0 { *self.sums.entry(k).or_insert(0.0) += by; self.up.insert(k, now + 6.0); }
        }
        let s = |o: &Map<String, Json>, k: &str| o.get(k).map(|v| text(v, 80));
        if ["job", "onDuty", "gang"].iter().any(|k| before.contains_key(*k) && s(&before, k) != s(&self.hud, k)) { self.up.insert("job", now + 6.0); }
        for k in NEEDS { if let (Some(a), Some(b)) = (n(&before, k), n(&self.hud, k)) { if b > a { self.up.insert(k, now + 4.0); } } }
    }

    fn notify(&mut self, m: &Json, now: f64) -> Vec<Act> {
        let (title, words) = (text(&m["title"], 80), text(&m["text"], 280));
        let t = if title.is_empty() { words } else { format!("{title}: {words}") };
        let t = match m["type"].as_str() { Some("error" | "warning") => format!("! {t}"), _ => t };
        // the same again while it is up says nothing new
        if self.waiting.len() >= 20 || self.notes.iter().chain(&self.waiting).any(|n| n.0 == t) { return vec![]; }
        self.waiting.push((t, num(&m["ms"], 5000.0).clamp(1000.0, 15_000.0) / 1000.0));
        self.next_note(now)
    }
    /// Three at once; the rest wait their turn.
    fn next_note(&mut self, now: f64) -> Vec<Act> {
        let mut out = vec![];
        self.notes.retain(|n| n.1 > now);
        while self.notes.len() < 3 && !self.waiting.is_empty() {
            let (t, s) = self.waiting.remove(0);
            out.push(Act::Notify(t.clone(), (s * 1000.0) as u32));
            self.notes.push((t, now + s));
        }
        out
    }

    // ---- the list menu

    /// While the character list is up nobody is there to ask: a shop's loop can ask its next thing just after a /logout
    /// closed the last one. Answered as closed, so it ends and nothing dead is left over after Play.
    fn no_questions(&mut self) -> Vec<Act> {
        if self.chars.is_none() { return vec![]; }
        let menu = self.menu.take().map(|m| Act::Post("menuClose", json!({"id": m.id})));
        let form = self.form.take().map(|f| Act::Post("dialogClose", json!({"id": f.id})));
        menu.into_iter().chain(form).collect()
    }
    fn on_menu(&mut self, m: &Json) {
        if !is(&m["open"]) { if self.menu.as_ref().is_some_and(|s| m["id"].is_null() || m["id"] == s.id) { self.menu = None; } return; }
        let items: Vec<MItem> = list(&m["items"]).iter().filter(|i| !i.is_null()).take(500).map(|i| MItem { label: format!("{}{}", match i["icon"].as_str() { Some("check") => "* ".to_owned(), Some("alert") => "! ".to_owned(), _ => String::new() }, text(&i["label"], 120)), about: text(&i["description"], 240), right: text(&i["right"], 40), off: is(&i["disabled"]) }).collect();
        let keep = self.menu.as_ref().filter(|s| s.id == m["id"]).map(|s| s.at);
        let at = [keep, (num(&m["at"], 0.0) >= 1.0).then(|| num(&m["at"], 0.0) as usize - 1)].into_iter().flatten().find(|&i| items.get(i).is_some_and(|x| !x.off)).or_else(|| items.iter().position(|i| !i.off)).unwrap_or(0);
        self.menu = Some(MenuS { id: m["id"].clone(), title: text(&m["title"], 80), subtitle: text(&m["subtitle"], 120), items, at, busy: None, waiting: false, back: is(&m["back"]), error: String::new() });
    }
    fn menu_key(&mut self, k: Key) -> Vec<Act> {
        let Some(m) = &mut self.menu else { return vec![] };
        if m.busy.is_some() || m.waiting { return vec![]; }
        let n = m.items.len();
        let id = m.id.clone();
        let by = match k {
            Key::Close => { self.menu = None; return vec![Act::Post("menuClose", json!({"id": id}))]; }
            Key::Back if !m.back => { self.menu = None; return vec![Act::Post("menuClose", json!({"id": id}))]; }
            // this one stays until the one before comes
            Key::Back => { m.waiting = true; return vec![Act::Post("menuBack", json!({"id": id}))]; }
            Key::Accept => {
                if m.items.get(m.at).is_none_or(|i| i.off) { return vec![]; }
                m.waiting = true;
                m.error.clear();
                return vec![Act::Post("menuSelect", json!({"id": id, "index": m.at + 1}))];
            }
            Key::Up => -1, Key::Down => 1, Key::PageUp => -8, Key::PageDown => 8, Key::Home => -(n as i64) - 1, Key::End => n as i64 + 1,
            _ => return vec![],
        };
        m.at = walk(m.at, n, by, |i| !m.items[i].off);
        vec![]
    }
    fn menu_panel(&self, m: &MenuS) -> Option<Panel> {
        let mut d = Draw::new(COLS);
        let n = m.items.len();
        d.title(&m.title, &if n > 0 { self.w.tv("menu_position", &[("n", &(m.at + 1).to_string()), ("max", &n.to_string())]) } else { String::new() });
        d.say(&m.subtitle, DIM, 3);
        if n == 0 { d.say(&self.w.t("menu_empty"), DIM, 2); }
        d.rows(&m.items, m.at, LIST, |i| (i.label.clone(), if i.off { DIM } else { TEXT }, i.right.clone(), if i.off { DIM } else { VALUE }));
        if let Some(i) = m.items.get(m.at) { if i.about.is_empty() && i.right.is_empty() && cut(&i.label, COLS - 3) != plain(&i.label) { d.say(&i.label, TEXT, 3); } else { d.say(&i.about, DIM, 2); } } // a long answer in full
        d.say(&m.error, RED, 2);
        d.say(&format!("X {}  O {}", self.w.t("menu_select"), self.w.t(if m.back { "menu_back" } else { "menu_close" })), DIM, 1);
        d.done()
    }

    // ---- the form

    fn on_dialog(&mut self, m: &Json) {
        if !is(&m["open"]) { if self.form.as_ref().is_some_and(|s| m["id"].is_null() || m["id"] == s.id) { self.form = None; } return; }
        let fields: Vec<Field> = list(&m["fields"]).iter().filter(|f| f.is_object()).take(40).map(|f| {
            let name = text(&f["name"], 64);
            let label = Some(text(&f["label"], 80)).filter(|l| !l.is_empty()).unwrap_or_else(|| name.clone());
            let lim = |k: &str| (!f[k].is_null()).then(|| num(&f[k], f64::NAN)).filter(|v| v.is_finite());
            let input = match f["type"].as_str() {
                Some("check") => Input::Check(is(&f["default"])),
                Some("select") => {
                    let options: Vec<(Json, String)> = list(&f["options"]).iter().filter(|o| o.is_object()).take(300).map(|o| (o["value"].clone(), text(&o["label"], 80))).collect();
                    let at = options.iter().position(|o| !f["default"].is_null() && same(&o.0, &f["default"]));
                    Input::Select { options, at }
                }
                t => Input::Text { value: text(&f["default"], 500), number: t == Some("number"), min: lim("min"), max: lim("max"), hint: text(&f["placeholder"], 80) },
            };
            Field { name, label, required: is(&f["required"]), input, problem: String::new() }
        }).collect();
        let or = |v: &Json, a: &str, b: &str| Some(text(v, 60)).filter(|s| !s.is_empty()).unwrap_or_else(|| self.w.t(if fields.is_empty() { b } else { a }));
        self.form = Some(Form { id: m["id"].clone(), title: text(&m["title"], 80), text: text(&m["text"], 600), confirm: or(&m["confirm"], "dialog_confirm", "dialog_yes"), cancel: or(&m["cancel"], "dialog_cancel", "dialog_no"),
            fields, at: 0, busy: None, waiting: false, error: String::new(), pick: None });
    }
    fn form_key(&mut self, k: Key) -> Vec<Act> {
        let Some(f) = &mut self.form else { return vec![] };
        if f.busy.is_some() || f.waiting { return vec![]; }
        let n = f.fields.len();
        // a choice opened into its list
        if let Some(mark) = f.pick {
            if let Some(Field { input: Input::Select { options, at }, problem, .. }) = f.fields.get_mut(f.at) {
                match k {
                    Key::Accept | Key::Secondary => { *at = Some(mark); problem.clear(); f.pick = None; }
                    Key::Back | Key::Close => f.pick = None,
                    _ => if let Some(by) = steps(k, options.len()) { f.pick = Some(walk(mark, options.len(), by, |_| true)); },
                }
            } else { f.pick = None; }
            return vec![];
        }
        match k {
            Key::Back | Key::Close => { let id = f.id.clone(); self.form = None; return vec![Act::Post("dialogClose", json!({"id": id}))]; }
            Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Home | Key::End => if let Some(by) = steps(k, n + 2) { f.at = walk(f.at, n + 2, by, |_| true); },
            Key::Accept if f.at == n + 1 => return self.form_key(Key::Back),
            Key::Accept if f.at == n => return self.submit(),
            Key::Left | Key::Right | Key::Accept | Key::Secondary => {
                let Some(x) = f.fields.get_mut(f.at) else { return vec![] };
                let dir = match k { Key::Left => -1, Key::Right => 1, _ => 0 };
                match &mut x.input {
                    Input::Check(on) => { *on = !*on; x.problem.clear(); }
                    Input::Text { .. } => if k == Key::Accept { return vec![Act::Type]; },
                    Input::Select { options, at } => {
                        if options.is_empty() { return vec![]; }
                        if dir == 0 && options.len() > 3 { f.pick = Some(at.unwrap_or(0)); return vec![]; }
                        *at = Some(at.map_or(0, |a| walk(a, options.len(), if dir == 0 { 1 } else { dir }, |_| true)));
                        x.problem.clear();
                    }
                }
            }
            _ => {}
        }
        vec![]
    }
    fn submit(&mut self) -> Vec<Act> {
        let Some(f) = &mut self.form else { return vec![] };
        let (mut values, mut first) = (Map::new(), None);
        for (i, x) in f.fields.iter_mut().enumerate() {
            let got: Result<Option<Json>, String> = match &x.input {
                Input::Check(on) => if x.required && !on { Err(self.w.t("dialog_required_check")) } else { Ok(Some(json!(on))) },
                Input::Select { options, at } => match at.and_then(|a| options.get(a)) { Some(o) => Ok(Some(o.0.clone())), None if x.required => Err(self.w.t("dialog_required_choice")), None => Ok(None) },
                Input::Text { value, number, min, max, .. } => {
                    let v = value.trim();
                    let (w, len) = (&self.w, v.chars().count() as f64);
                    if v.is_empty() { if x.required { Err(w.t("dialog_required")) } else { Ok((!number).then(|| json!(""))) } }
                    else if *number {
                        match v.replace(',', ".").parse::<f64>().ok().filter(|n| n.is_finite()) {
                            None => Err(w.t("dialog_not_number")),
                            Some(n) if min.is_some_and(|m| n < m) => Err(w.tv("dialog_min", &[("min", &w.count(min.unwrap_or(0.0)))])),
                            Some(n) if max.is_some_and(|m| n > m) => Err(w.tv("dialog_max", &[("max", &w.count(max.unwrap_or(0.0)))])),
                            Some(n) => Ok(Some(if n.fract() == 0.0 && n.abs() < 9e15 { json!(n as i64) } else { json!(n) })),
                        }
                    }
                    else if min.is_some_and(|m| len < m) { Err(w.tv("dialog_min_length", &[("min", &min.unwrap_or(0.0).to_string())])) }
                    else if max.is_some_and(|m| len > m) { Err(w.tv("dialog_max_length", &[("max", &max.unwrap_or(0.0).to_string())])) }
                    else { Ok(Some(json!(v))) }
                }
            };
            x.problem.clear();
            match got { Ok(Some(v)) => { values.insert(x.name.clone(), v); } Ok(None) => {} Err(e) => { x.problem = e; first.get_or_insert(i); } }
        }
        if let Some(i) = first { f.at = i; return vec![]; }
        f.waiting = true;
        f.error.clear();
        vec![Act::Post("dialogSubmit", json!({"id": f.id, "values": values}))]
    }
    fn form_panel(&self, f: &Form) -> Option<Panel> {
        let mut d = Draw::new(COLS);
        d.place = crate::canvas::Place::Middle;
        if let (Some(mark), Some(Field { label, input: Input::Select { options, .. }, .. })) = (f.pick, f.fields.get(f.at)) {
            d.title(label, &self.w.tv("menu_position", &[("n", &(mark + 1).to_string()), ("max", &options.len().to_string())]));
            d.rows(options, mark, LIST + 2, |o| (o.1.clone(), TEXT, String::new(), TEXT));
            d.say(&format!("X {}  O {}", self.w.t("menu_select"), self.w.t("menu_back")), DIM, 1);
            return d.done();
        }
        d.title(&f.title, "");
        d.say(&f.text, TEXT, if f.fields.is_empty() { 7 } else { 2 });
        let mut rows: Vec<(String, Tone, String, Tone)> = f.fields.iter().map(|x| {
            let (v, t) = match &x.input {
                Input::Check(on) => (if *on { "[x]" } else { "[ ]" }.to_owned(), if *on { GOOD } else { VALUE }),
                Input::Select { options, at } => (format!("< {} >", at.and_then(|a| options.get(a)).map_or_else(|| self.w.t("dialog_choose"), |o| cut(&o.1, 18))), if at.is_some() { VALUE } else { DIM }),
                Input::Text { value, hint, .. } => if value.is_empty() { (format!("[{}]", cut(if hint.is_empty() { "..." } else { hint }, 20)), DIM) } else { (format!("[{}]", cut(value, 20)), VALUE) },
            };
            (format!("{}{}", x.label, if x.required { " *" } else { "" }), if x.problem.is_empty() { TEXT } else { RED }, v, t)
        }).collect();
        rows.push((f.confirm.clone(), self.accent, String::new(), TEXT));
        rows.push((f.cancel.clone(), TEXT, String::new(), TEXT));
        d.rows(&rows, f.at, LIST, |r| r.clone());
        let problem = f.fields.get(f.at).map(|x| x.problem.as_str()).filter(|p| !p.is_empty()).unwrap_or(&f.error);
        d.say(problem, RED, 2);
        d.say(&format!("X {}  O {}", self.w.t("menu_select"), f.cancel), DIM, 1);
        d.done()
    }

    // ---- the inventory

    fn on_inventory(&mut self, m: &Json) {
        if !is(&m["open"]) { self.inv = None; return; }
        let Some(player) = tray(&m["player"]) else { return };
        let other = tray(&m["other"]);
        let nearby: Vec<(Json, String)> = list(&m["nearby"]).iter().filter(|p| p.is_object()).take(64).map(|p| (p["id"].clone(), text(&p["name"], 60))).collect();
        match &mut self.inv {
            Some(v) if v.other.as_ref().map(|o| &o.id) == other.as_ref().map(|o| &o.id) => {
                let before = v.chosen().map(|i| i.name.clone());
                (v.player, v.other, v.nearby) = (player, other, nearby);
                if let Some((side, slot, n)) = v.carry { v.carry = v.item(side, slot).map(|i| (side, slot, n.min(i.count))); }
                let now = v.chosen().map(|i| (i.name.clone(), i.count));
                if now.is_none() || now.as_ref().map(|n| &n.0) != before.as_ref() { v.card = Card::None; }
                if v.slot > v.tray(v.side).map_or(0, |t| t.slots) { v.slot = 1; }
                if let Some((_, n)) = now {
                    if v.card == Card::Split && n < 2 { v.card = Card::None; }
                    v.amount = v.amount.clamp(1, (n - i64::from(v.card == Card::Split)).max(1));
                }
                // the chosen thing went: the nearest one left
                if v.carry.is_none() && v.chosen().is_none() { v.nearest(); }
                let n = self.w_acts().len();
                if let Some(v) = &mut self.inv { if v.at >= n { v.at = 0; } }
            }
            _ => {
                let slot = player.items.iter().map(|i| i.slot).min().unwrap_or(1);
                self.inv = Some(Inv { player, other, nearby, side: false, slot, card: Card::None, at: 0, amount: 1, carry: None, pending: false, follow: None, error: String::new() });
            }
        }
    }
    /// The card's rows: what can be done with the chosen item, the main things first, or the step that is open.
    fn w_acts(&self) -> Vec<(Do, String)> {
        let Some(v) = &self.inv else { return vec![] };
        let Some(i) = v.chosen() else { return vec![] };
        let (w, n) = (&self.w, self.w.count(v.amount as f64));
        let there = v.tray(!v.side).map(|t| t.label.clone());
        let mut a = vec![];
        match v.card {
            Card::None => {}
            Card::Acts => {
                if v.side { a.push((Do::Send, w.t("inventory_take"))); }
                else {
                    if i.usable { a.push((Do::Use, w.t("inventory_use"))); }
                    a.push((Do::Give, w.t("inventory_give")));
                    a.push((Do::Destroy, w.t("inventory_destroy")));
                    if let Some(l) = &there { a.push((Do::Send, w.tv("inventory_put_in", &[("label", l)]))); }
                }
                a.push((Do::Move, w.t("inventory_move")));
                if i.count > 1 { a.push((Do::Split, w.t("inventory_split"))); }
                a.push((Do::Close, w.t("inventory_close")));
            }
            Card::Split | Card::Destroy | Card::Give => {
                let give = v.card == Card::Give;
                if i.count > 1 && !(give && v.nearby.is_empty()) { a.push((Do::Amount, w.t("inventory_count"))); a.push((Do::All, w.t("inventory_all"))); }
                match v.card {
                    Card::Split => {
                        if v.free(v.side).is_some() { a.push((Do::SplitOff, w.tv("inventory_split_do", &[("n", &n)]))); }
                        if let Some(l) = &there { a.push((Do::SendN, if v.side { w.tv("inventory_take_n", &[("n", &n)]) } else { w.tv("inventory_put_in_n", &[("n", &n), ("label", l)]) })); }
                    }
                    Card::Destroy => a.push((Do::DestroyN, w.tv("inventory_destroy_do", &[("n", &n)]))),
                    _ => a.extend(v.nearby.iter().enumerate().map(|(k, p)| (Do::GiveTo(k), format!("{}  {}", p.1, w.tv("hud_id", &[("id", &text(&p.0, 12))]))))),
                }
                a.push((Do::Back, w.t("inventory_back")));
            }
        }
        a
    }
    fn inv_key(&mut self, k: Key) -> Vec<Act> {
        let rows = self.w_acts();
        let no_room = |w: &Words, t: &Tray| w.tv("inventory_no_room", &[("label", &t.label)]);
        let Some(v) = &mut self.inv else { return vec![] };
        if k == Key::Close || (k == Key::Back && v.carry.is_none() && v.card == Card::None) { self.inv = None; return vec![Act::Post("inventoryClose", json!({}))]; }
        if v.pending { return vec![]; }
        let name = |s: bool| if s { "other" } else { "player" };
        // carrying: any slot of either side
        if let Some((side, slot, n)) = v.carry {
            match k {
                Key::Back => { (v.side, v.slot, v.carry) = (side, slot, None); }
                Key::Accept | Key::Secondary => {
                    v.carry = None;
                    if (side, slot) != (v.side, v.slot) {
                        (v.pending, v.follow) = (true, Some((v.side, v.slot)));
                        let body = json!({"from": name(side), "fromSlot": slot, "to": name(v.side), "toSlot": v.slot, "count": n});
                        (v.side, v.slot) = (side, slot);
                        return vec![Act::Post("inventoryMove", body)];
                    }
                }
                Key::Left | Key::Right | Key::Up | Key::Down if crate::canvas::on() => v.step(k),
                Key::Left | Key::Right => if v.other.is_some() { v.side = !v.side; v.slot = v.slot.min(v.tray(v.side).map_or(1, |t| t.slots)).max(1); },
                _ => { let n = v.tray(v.side).map_or(0, |t| t.slots) as usize; if let Some(by) = steps(k, n) { v.slot = walk((v.slot - 1).max(0) as usize, n, by, |_| true) as i64 + 1; } }
            }
            return vec![];
        }
        if v.card == Card::None {
            match k {
                Key::Left | Key::Right | Key::Up | Key::Down if crate::canvas::on() => { v.step(k); v.error.clear(); }
                Key::Left | Key::Right => if v.other.is_some() { v.side = !v.side; v.error.clear(); v.slot = v.tray(v.side).and_then(|t| t.items.iter().map(|i| i.slot).min()).unwrap_or(1); },
                Key::Accept => if v.chosen().is_some() { (v.card, v.at) = (Card::Acts, 0); v.error.clear(); },
                Key::Secondary => return self.inv_do(Do::Move),
                Key::Tertiary => return self.inv_do(Do::Use),
                _ => {
                    let slots: Vec<i64> = v.tray(v.side).map(|t| t.items.iter().map(|i| i.slot).collect()).unwrap_or_default();
                    let at = slots.iter().position(|s| *s == v.slot).unwrap_or(0);
                    if let (Some(by), false) = (steps(k, slots.len()), slots.is_empty()) { v.slot = slots[walk(at, slots.len(), by, |_| true)]; v.error.clear(); }
                }
            }
            return vec![];
        }
        let on = rows.get(v.at).map(|r| r.0);
        let most = v.chosen().map_or(1, |i| i.count - i64::from(v.card == Card::Split)).max(1);
        match k {
            Key::Back => { v.error.clear(); (v.card, v.at) = (if v.card == Card::Acts { Card::None } else { Card::Acts }, 0); }
            Key::Left if on == Some(Do::Amount) => v.amount = (v.amount - 1).max(1),
            Key::Right if on == Some(Do::Amount) => v.amount = (v.amount + 1).min(most),
            Key::PageDown if on == Some(Do::Amount) => v.amount = (v.amount - 10).max(1),
            Key::PageUp if on == Some(Do::Amount) => v.amount = (v.amount + 10).min(most),
            Key::Accept => match on {
                Some(Do::Amount) => return vec![Act::Type],
                Some(Do::All) => v.amount = most,
                Some(Do::SplitOff) => {
                    let Some(to) = v.free(v.side) else { return vec![] };
                    (v.pending, v.follow) = (true, Some((v.side, to)));
                    return vec![Act::Post("inventoryMove", json!({"from": name(v.side), "fromSlot": v.slot, "to": name(v.side), "toSlot": to, "count": v.amount}))];
                }
                Some(Do::DestroyN) => { v.pending = true; return vec![Act::Post("inventoryDestroy", json!({"slot": v.slot, "count": v.amount}))]; }
                Some(Do::GiveTo(p)) => { v.pending = true; return vec![Act::Post("inventoryGive", json!({"slot": v.slot, "count": v.amount, "target": v.nearby[p].0}))]; }
                Some(d @ (Do::Send | Do::SendN)) => {
                    let Some(i) = v.chosen().cloned() else { return vec![] };
                    let Some(t) = v.tray(!v.side) else { return vec![] };
                    // on the same thing if there is some, else in a free slot
                    let same = |a: &Json, b: &Json| { let e = |m: &Json| m.is_null() || m.as_object().is_some_and(|o| o.is_empty()) || m.as_array().is_some_and(|o| o.is_empty()); a == b || (e(a) && e(b)) };
                    let to = t.items.iter().find(|x| x.name == i.name && same(&x.meta, &i.meta)).map(|x| x.slot).or(v.free(!v.side));
                    let Some(to) = to else { v.error = no_room(&self.w, t); return vec![] };
                    v.pending = true;
                    let n = if d == Do::SendN { v.amount } else { i.count };
                    return vec![Act::Post("inventoryMove", json!({"from": name(v.side), "fromSlot": v.slot, "to": name(!v.side), "toSlot": to, "count": n}))];
                }
                Some(Do::Back) => return self.inv_key(Key::Back),
                Some(Do::Close) => return self.inv_key(Key::Close),
                Some(d) => return self.inv_do(d),
                None => {}
            },
            _ => if let Some(by) = steps(k, rows.len()) { v.at = walk(v.at, rows.len(), by, |_| true); },
        }
        vec![]
    }
    fn inv_do(&mut self, d: Do) -> Vec<Act> {
        let Some(v) = &mut self.inv else { return vec![] };
        let Some(i) = v.chosen().cloned() else { return vec![] };
        v.error.clear();
        match d {
            Do::Use if !v.side && i.usable => { v.pending = true; return vec![Act::Post("inventoryUse", json!({"slot": i.slot}))]; }
            Do::Move => (v.carry, v.card) = (Some((v.side, v.slot, i.count)), Card::None),
            Do::Split if i.count > 1 => (v.card, v.at, v.amount) = (Card::Split, 0, i.count / 2),
            Do::Give => (v.card, v.at, v.amount) = (Card::Give, 0, 1),
            Do::Destroy => (v.card, v.at, v.amount) = (Card::Destroy, 0, i.count),
            _ => {}
        }
        vec![]
    }
    fn inv_panel(&self, v: &Inv) -> Option<Panel> {
        let mut p = self.inv_text(v)?;
        if crate::canvas::on() { p.look = self.inv_look(v); }
        Some(p)
    }
    /// The two bags as XEL's grid, the card of the chosen thing (or the step that is open) between them.
    fn inv_look(&self, v: &Inv) -> crate::canvas::Look {
        use crate::canvas::{self as cv, At, Pen};
        let (w, mut p) = (&self.w, Pen::new());
        let (bw, bh, y0, tw, th) = (498.0f32, 651.0f32, 98.0f32, 88.0f32, 87.0f32);
        for side in [false, true] {
            let Some(t) = v.tray(side) else { continue };
            let base = if side { 33u8 } else { 0 }; // each bag has 27 slots of the canvas, the card 7, the buttons 5
            let x0 = if side { 1049.0 } else { 53.0 };
            let at = |s: i64| -> (f32, f32) { let k = s - 1; (x0 + 15.0 + (k % 5) as f32 * 95.0, y0 + 83.0 + (k / 5) as f32 * 93.3) };
            // six rows are seen; the chosen one among them
            let rows = ((t.slots + 4) / 5).clamp(1, 200);
            let first = if v.side == side { ((v.slot - 1) / 5 - 3).clamp(0, (rows - 6).max(0)) } else { 0 };
            let seen = first * 5 + 1..=((first + 6) * 5).min(t.slots);
            p.to(base, 1);
            p.rect(x0 + 3.0, y0 + 5.0, bw + 3.0, bh + 2.0, (0, 0, 0, 40));
            p.rect(x0, y0, bw, 48.0, cv::SURFACE);
            p.rect(x0, y0 + 48.0, bw, bh - 48.0, cv::GLASS);
            let part = if t.max > 0.0 { (t.weight / t.max) as f32 } else { 0.0 };
            p.gauge(x0 + 15.0, y0 + 60.0, bw - 30.0, 10.0, part, if part > 0.85 { cv::AMBER } else { cv::PINK });
            for s in seen.clone() {
                let (x, y) = at(s - first * 5);
                let full = t.items.iter().any(|i| i.slot == s);
                p.rect(x, y, tw, th, if full { cv::TILE } else { cv::EMPTY });
            }
            p.to(base + 1, 2);
            let r = p.text(x0 + bw - 15.0, y0 + 24.5, 17.0, 1, cv::WHITE, At::Right, &w.tv("inventory_weight", &[("used", &w.weight(t.weight)), ("max", &w.weight(t.max))]).to_uppercase(), bw * 0.6);
            p.text(x0 + 15.0, y0 + 24.5, 25.0, 1, cv::WHITE, At::Left, &(if t.label.is_empty() { w.t("inventory_title") } else { t.label.clone() }).to_uppercase(), bw - 50.0 - r);
            p.to(base + 3, 24);
            for i in t.items.iter().filter(|i| seen.contains(&i.slot)) {
                let (x, y) = at(i.slot - first * 5);
                let k = cv::kind_colour(&i.kind);
                for (n, a) in [12u8, 26, 44, 66].into_iter().enumerate() { p.rect(x, y + 41.0 + n as f32 * 6.0, tw, 6.0, (k.0, k.1, k.2, a)); }
                p.rect(x, y + th - 22.0, tw, 22.0, cv::SURFACE);
                let gone = v.carry.is_some_and(|c| (c.0, c.1) == (side, i.slot) && c.2 >= i.count);
                if !gone { p.icon(&cv::item_icon(&i.name), x + tw / 2.0, y + 32.0, 46.0, cv::WHITE); }
                let name = i.label.to_uppercase();
                let size = (14.5f32).min(14.5 * (tw - 6.0) / cv::text_width(&name, 14.5, 1).max(1.0)).max(11.0);
                p.text(x + tw / 2.0, y + th - 10.5, size, 1, cv::WHITE, At::Mid, &name, tw - 4.0);
                let n = match v.carry { Some(c) if (c.0, c.1) == (side, i.slot) => i.count - c.2, _ => i.count };
                if n > 1 {
                    let n = w.count(n as f64);
                    let pw = (cv::text_width(&n, 13.5, 1) + 12.0).max(19.0);
                    p.round(x + tw + 1.0 - pw, y + 4.5, pw, 19.0, 9.5, cv::WHITE);
                    p.text(x + tw + 1.0 - pw / 2.0, y + 14.0, 13.5, 1, cv::INK, At::Mid, &n, 60.0);
                }
                if i.drawn { p.rect(x + 5.0, y + 5.0, 34.0, 15.0, cv::PINK); p.text(x + 22.0, y + 12.5, 11.5, 1, cv::INK, At::Mid, &w.t("inventory_drawn").to_uppercase(), 32.0); }
            }
            if v.side == side && seen.contains(&v.slot) {
                let (x, y) = at(v.slot - first * 5);
                p.to(base + 27, 1);
                p.rect(x, y, tw, th, (255, 255, 255, 40));
                p.frame(x - 1.0, y - 1.0, tw + 2.0, th + 2.0, 2.2, if v.carry.is_some() { cv::PINK } else { cv::WHITE });
            }
        }
        // the card
        let mut foot: Vec<(&str, String)> = vec![];
        let (cx, cw) = (600.0f32, 400.0f32);
        let acts = self.w_acts();
        if let Some(i) = v.carry.and_then(|c| v.item(c.0, c.1)).or(v.chosen()) {
            let about = if v.card == Card::None && v.carry.is_none() || v.card == Card::Acts { cv::lines(&i.about, 18.0, 0, cw - 30.0, 2) } else {
                let t = match v.card { _ if v.carry.is_some() => w.tv("inventory_moving", &[("label", &i.label)]), Card::Destroy => w.t("inventory_destroy_text"), Card::Give if v.nearby.is_empty() => w.t("inventory_give_nobody"), Card::Give => w.tv("inventory_give_to", &[("n", &w.count(v.amount as f64))]), _ => String::new() };
                cv::lines(&t, 18.0, 0, cw - 30.0, 2)
            };
            let first = v.at.saturating_sub(3).min(acts.len().saturating_sub(7));
            let shown = acts.len().min(7);
            let err = if v.error.is_empty() { vec![] } else { cv::lines(&v.error, 18.0, 0, cw - 30.0, 2) };
            let h = 66.0 + 12.0 + about.len() as f32 * 24.0 + err.len() as f32 * 24.0 + 34.0 + shown as f32 * 38.0 + 8.0;
            let y = 808.0 - h;
            p.to(28, 5);
            p.rect(cx + 3.0, y + 5.0, cw + 2.0, h + 2.0, (0, 0, 0, 46));
            p.rect(cx, y, cw, 66.0, cv::SURFACE);
            p.rect(cx, y + 66.0, cw, h - 66.0, (100, 88, 102, 225));
            p.icon(&cv::item_icon(&i.name), cx + cw - 37.0, y + 33.0, 42.0, cv::WHITE);
            p.text(cx + 15.0, y + 24.0, 23.0, 1, cv::kind_colour(&i.kind), At::Left, &i.label.to_uppercase(), cw - 90.0);
            p.text(cx + 15.0, y + 48.0, 16.5, 1, cv::SOFT, At::Left, &w.t(&format!("kind_{}", i.kind)).to_uppercase(), cw - 90.0);
            let mut yy = y + 66.0 + 12.0;
            for l in &about { p.text(cx + 15.0, yy + 11.0, 18.0, 0, cv::WHITE, At::Left, l, cw - 30.0); yy += 24.0; }
            for l in &err { p.text(cx + 15.0, yy + 11.0, 18.0, 1, cv::tone(RED), At::Left, l, cw - 30.0); yy += 24.0; }
            p.text(cx + 15.0, yy + 14.0, 17.5, 1, cv::WHITE, At::Left, &format!("{} {}", w.t("inventory_count"), w.count(i.count as f64)).to_uppercase(), 200.0);
            if i.weight > 0.0 { p.tag(cx + cw - 16.0, yy + 14.0, &w.weight(i.weight).to_uppercase(), 17.5, cv::WHITE); }
            yy += 34.0;
            p.to(61, 5);
            for (k, (a, l)) in acts.iter().enumerate().skip(first).take(shown) {
                let on = k == v.at;
                p.rect(cx + 9.0, yy, cw - 18.0, 34.0, if on { cv::CHOSEN } else { cv::TILE });
                let c = if on { cv::INK } else if *a == Do::DestroyN { cv::tone(RED) } else { cv::WHITE };
                p.text(cx + 20.0, yy + 17.5, 18.5, 1, c, At::Left, &l.to_uppercase(), cw - 130.0);
                if *a == Do::Amount { p.text(cx + cw - 20.0, yy + 17.5, 18.5, 1, c, At::Right, &format!("< {} >", w.count(v.amount as f64)), 110.0); }
                yy += 38.0;
            }
        }
        if v.carry.is_some() { foot.extend([("X", w.t("inventory_place")), ("O", w.t("inventory_back"))]); }
        else if v.card != Card::None { foot.extend([("X", w.t("menu_select")), ("O", w.t("inventory_back"))]); }
        else {
            if v.chosen().is_some() { foot.push(("X", w.t("menu_select"))); if !v.side && v.chosen().is_some_and(|i| i.usable) { foot.push(("Triangle", w.t("inventory_use"))); } foot.push(("Square", w.t("inventory_move"))); }
            foot.push(("O", w.t("inventory_close")));
        }
        p.to(66, 4);
        p.hints(800.0, 843.0, &foot.into_iter().map(|(a, b)| (a.to_owned(), b)).collect::<Vec<_>>(), true);
        p.done()
    }
    fn inv_text(&self, v: &Inv) -> Option<Panel> {
        let (w, mut d) = (&self.w, Draw::new(COLS));
        let t = v.tray(v.side)?;
        d.title(&if t.label.is_empty() { w.t("inventory_title") } else { t.label.clone() }, &w.tv("inventory_weight", &[("used", &w.weight(t.weight)), ("max", &w.weight(t.max))]));
        let sides = v.tray(!v.side).map(|o| format!("< {} >", cut(&o.label, 30)));
        let tail = |i: &Thing, n: i64| format!("{}x{}", if i.drawn { format!("{} ", w.t("inventory_drawn")) } else { String::new() }, w.count(n as f64));
        if let Some((side, slot, n)) = v.carry {
            let held = v.item(side, slot)?;
            let slots: Vec<i64> = (1..=t.slots).collect();
            d.rows(&slots, (v.slot - 1).max(0) as usize, LIST, |s| match t.items.iter().find(|i| i.slot == *s) {
                Some(i) if (v.side, *s) == (side, slot) => (format!("{s}  ({})", i.label), DIM, tail(i, i.count - n), DIM),
                Some(i) => (format!("{s}  {}", i.label), TEXT, tail(i, i.count), VALUE),
                None => (format!("{s}  {}", w.t("inventory_slot_empty")), DIM, String::new(), DIM),
            });
            d.say(&w.tv("inventory_moving", &[("label", &held.label)]), self.accent, 1);
            if let Some(s) = &sides { d.say(s, DIM, 1); }
            d.say(&format!("X {}  O {}", w.t("inventory_place"), w.t("inventory_back")), DIM, 1);
            return d.done();
        }
        let about = |d: &mut Draw, i: &Thing, most: usize| {
            d.pair(0, 0, &format!("{}  {}", w.t(&format!("kind_{}", i.kind)), if i.weight > 0.0 { w.weight(i.weight) } else { String::new() }), DIM, "", DIM);
            d.say(&i.about, DIM, most);
        };
        if let (true, Some(i)) = (v.card != Card::None, v.chosen()) {
            let mut d = Draw::new(COLS);
            d.title(&i.label, &tail(i, i.count));
            if v.card == Card::Acts {
                about(&mut d, i, 1);
                // data a script put there, such as a serial number: only what the page has a word for
                for (k, x) in i.meta.as_object().into_iter().flatten().filter(|(k, x)| k.len() <= 40 && w.has(&format!("meta_{k}")) && (x.is_string() || x.is_number())).take(6).take(2) { d.pair(0, 0, &w.t(&format!("meta_{k}")), DIM, &text(x, 40), VALUE); }
            }
            match v.card {
                Card::Destroy => d.say(&w.t("inventory_destroy_text"), WARN, 1),
                Card::Give if v.nearby.is_empty() => d.say(&w.t("inventory_give_nobody"), TEXT, 2),
                Card::Give => d.say(&w.tv("inventory_give_to", &[("n", &w.count(v.amount as f64))]), TEXT, 1),
                Card::Split if v.free(v.side).is_none() => d.say(&w.tv("inventory_no_room", &[("label", &t.label)]), WARN, 2),
                _ => {}
            }
            d.rows(&self.w_acts(), v.at, LIST - 1, |(a, l)| (l.clone(), match a { Do::DestroyN => RED, Do::Use | Do::Send | Do::SplitOff => self.accent, _ => TEXT }, if *a == Do::Amount { format!("< {} >", w.count(v.amount as f64)) } else { String::new() }, VALUE));
            d.say(&v.error, RED, 2);
            d.say(&format!("X {}  O {}", w.t("menu_select"), w.t("inventory_back")), DIM, 1);
            return d.done();
        }
        let at = t.items.iter().position(|i| i.slot == v.slot).unwrap_or(0);
        if t.items.is_empty() { d.say(&w.t("inventory_slot_empty"), DIM, 1); }
        d.rows(&t.items, at, LIST, |i| (i.label.clone(), TEXT, tail(i, i.count), VALUE));
        if let Some(i) = v.chosen() { about(&mut d, i, 1); } else { d.say(&w.t("inventory_pick"), DIM, 1); }
        d.say(&v.error, RED, 2);
        if let Some(s) = &sides { d.say(s, DIM, 1); }
        d.say(&format!("X {}  Square {}  O {}", w.t("menu_select"), w.t("inventory_move"), w.t("inventory_close")), DIM, 1);
        d.done()
    }

    // ---- choosing and making a character

    fn on_characters(&mut self, m: &Json, now: f64) -> Vec<Act> {
        if !is(&m["open"]) { (self.chars, self.coming) = (None, None); return vec![]; }
        let people: Vec<Person> = list(&m["list"]).iter().filter(|p| p.is_object()).take(64).map(|p| Person { id: p["citizenid"].clone(), name: text(&p["fullname"], 60), job: text(&p["job"], 40), dob: p["dob"].clone(), sex: text(&p["sex"], 2),
            cash: num(&p["cash"], 0.0), bank: num(&p["bank"], 0.0), last: p["lastPlayed"].clone(), model: text(&p["model"], 16), preset: p["preset"].clone(), pieces: p["pieces"].clone() }).collect();
        let models = |s: &str| list(&m["models"][s]).iter().filter(|x| x.is_object()).take(64).map(|x| Model { id: x["id"].clone(), label: Some(text(&x["label"], 60)).filter(|l| !l.is_empty()).unwrap_or_else(|| text(&x["id"], 60)), model: text(&x["model"], 16) }).collect();
        let old = self.chars.take();
        let making = old.as_ref().is_some_and(|c| c.see == See::Create && c.busy.is_none());
        let empty = people.is_empty();
        let current = old.as_ref().map_or(0, |c| c.current).min(people.len().saturating_sub(1));
        let see = if making || empty { See::Create } else { See::Pick };
        // a refresh doesn't wipe a half-filled form
        let draft = old.filter(|_| making).map(|c| c.draft).unwrap_or(Draft { first: String::new(), last: String::new(), dob: Default::default(), nation: String::new(), female: false, model: 0, at: 0, seen: BTreeMap::new() });
        self.chars = Some(Chars { list: people, max: num(&m["max"], 1.0).clamp(0.0, 64.0) as usize, can_delete: is(&m["canDelete"]), models: [models("m"), models("f")], see, current, point: current,
            play_at: now + num(&m["wait"], 0.0).clamp(0.0, 86_400.0), busy: None, error: String::new(), draft });
        if making { vec![] } else if empty { self.dress() } else { self.preview_person() }
    }
    fn preview_person(&self) -> Vec<Act> {
        let Some(p) = self.chars.as_ref().and_then(|c| c.list.get(c.current)).filter(|p| !p.model.is_empty()) else { return vec![] };
        let mut b = json!({"model": p.model});
        if p.preset.as_str().is_some_and(|s| !s.is_empty()) { b["preset"] = p.preset.clone(); }
        if p.pieces.is_array() { b["pieces"] = p.pieces.clone(); }
        vec![Act::Post("characterLook", b)]
    }
    /// The style chosen for a new character, with the person in it that was last shown.
    fn dress(&mut self) -> Vec<Act> {
        let Some(c) = &mut self.chars else { return vec![] };
        let key = (c.draft.female, c.draft.model);
        let Some(m) = c.models[c.draft.female as usize].get(c.draft.model).filter(|m| !m.model.is_empty()) else { return vec![] };
        let mut b = json!({"model": m.model});
        if self.outfits {
            let r = c.draft.seen.entry(key).or_default();
            if r.list.is_empty() { self.rolls += 1; r.list.push((self.rolls, None)); r.at = 0; }
            match &r.list[r.at] { (_, Some(p)) => b["preset"] = json!(p), (n, None) => b["roll"] = json!(n) }
        }
        vec![Act::Post("characterLook", b)]
    }
    /// Another person in the same style: one step through those seen, or a new one past the newest.
    fn outfit(&mut self, by: i64, new: bool) -> Vec<Act> {
        let Some(c) = &mut self.chars else { return vec![] };
        let r = c.draft.seen.entry((c.draft.female, c.draft.model)).or_default();
        let to = r.at as i64 + by;
        if to < 0 { return vec![]; }
        if new || to as usize >= r.list.len() {
            if r.list.len() >= 500 { r.list.remove(0); }
            self.rolls += 1;
            r.list.push((self.rolls, None));
            r.at = r.list.len() - 1;
        } else { r.at = to as usize; }
        self.dress()
    }
    fn on_state(&mut self, m: &Json, now: f64) -> Vec<Act> {
        self.coming = if is(&m["coming"]) { self.coming.or(Some(now)) } else { None };
        self.look = (m["ready"] != Json::Bool(false), num(&m["wait"], 0.0).clamp(0.0, 600.0));
        let could = std::mem::replace(&mut self.outfits, is(&m["outfits"]));
        let making = self.chars.as_ref().is_some_and(|c| c.see == See::Create);
        let roll = num(&m["read"]["roll"], 0.0) as u32;
        if roll != 0 && roll != self.read {
            self.read = roll;
            if let Some(c) = &mut self.chars { for e in c.draft.seen.values_mut().flat_map(|r| &mut r.list) { if e.0 == roll && e.1.is_none() { e.1 = Some(text(&m["read"]["preset"], 8)); } } }
        }
        if making && self.outfits && !could { self.dress() } else { vec![] }
    }
    /// Why Play can't be pressed yet.
    fn not_yet(&self, now: f64) -> Option<String> {
        let c = self.chars.as_ref()?;
        let left = (c.play_at - now).ceil();
        if left > 0.0 { Some(self.w.tv("characters_wait", &[("seconds", &format!("{left:.0}"))])) } else if !self.look.0 { Some(self.w.t("characters_look")) } else { None }
    }
    fn make_rows(&self, c: &Chars) -> Vec<Make> {
        let mut r = vec![Make::First, Make::Last];
        let o = self.w.t("dob_order");
        let mut order: Vec<Make> = o.chars().filter_map(|x| match x { 'd' => Some(Make::Dob(0)), 'm' => Some(Make::Dob(1)), 'y' => Some(Make::Dob(2)), _ => None }).collect();
        if order.len() != 3 || (0..3).any(|k| !order.contains(&Make::Dob(k))) { order = vec![Make::Dob(1), Make::Dob(0), Make::Dob(2)]; }
        r.extend(order);
        r.extend([Make::Sex, Make::Nation]);
        let m = &c.models[c.draft.female as usize];
        if m.len() > 1 { r.push(Make::Style); }
        if self.outfits && !m.is_empty() { r.push(Make::Person); }
        r.extend([Make::Create, Make::Back]);
        r
    }
    fn chars_key(&mut self, k: Key, now: f64) -> Vec<Act> {
        let wait = self.not_yet(now);
        let locked = !self.look.0 || self.look.1 > 0.0;
        let rows = self.chars.as_ref().map(|c| self.make_rows(c)).unwrap_or_default();
        let Some(c) = &mut self.chars else { return vec![] };
        if c.busy.is_some() { return vec![]; }
        let room = c.list.len() < c.max;
        let n = c.list.len() + room as usize;
        let name = c.list.get(c.current).map(|p| p.name.clone()).unwrap_or_default();
        match c.see {
            See::Pick => match k {
                Key::Accept if c.point == c.list.len() && room => { c.see = See::Create; c.error.clear(); c.draft.at = 0; return self.dress(); }
                Key::Accept if c.point == c.current => {
                    if wait.is_some() { return vec![]; }
                    let Some(p) = c.list.get(c.current) else { return vec![] };
                    c.error.clear();
                    c.busy = Some((self.w.tv("characters_loading", &[("name", &name)]), now + 20.0));
                    return vec![Act::Post("characterSelect", json!({"citizenid": p.id}))];
                }
                Key::Accept => if !locked && c.point < c.list.len() { c.current = c.point; c.error.clear(); return self.preview_person(); },
                Key::Secondary => if c.can_delete && c.point == c.current && c.point < c.list.len() { c.see = See::Delete; c.point = 0; c.error.clear(); },
                _ => if let Some(by) = steps(k, n) {
                    c.point = walk(c.point, n, by, |_| true);
                    // choosing as they go, once the game can put another look on
                    if c.point < c.list.len() && c.point != c.current && !locked { c.current = c.point; c.error.clear(); return self.preview_person(); }
                },
            },
            See::Delete => match k {
                Key::Accept if c.point == 1 => {
                    (c.see, c.point) = (See::Pick, c.current);
                    c.busy = Some((self.w.tv("characters_deleting", &[("name", &name)]), now + 20.0));
                    return c.list.get(c.current).map(|p| Act::Post("characterDelete", json!({"citizenid": p.id}))).into_iter().collect();
                }
                Key::Accept | Key::Back | Key::Close => (c.see, c.point) = (See::Pick, c.current),
                _ => if steps(k, 2).is_some() { c.point = 1 - c.point.min(1); },
            },
            See::Create => {
                let on = rows.get(c.draft.at).copied().unwrap_or(Make::Create);
                let dir = match k { Key::Left => -1, _ => 1 };
                match (k, on) {
                    (Key::Back | Key::Close, _) | (Key::Accept, Make::Back) => if !c.list.is_empty() || k == Key::Accept {
                        // with nobody to choose, the list still has its "new character" row
                        (c.see, c.point) = (See::Pick, c.current.min(n.saturating_sub(1)));
                        c.error.clear();
                        return self.preview_person();
                    },
                    (Key::Accept, Make::First | Make::Last | Make::Dob(_) | Make::Nation) => return vec![Act::Type],
                    (Key::Accept, Make::Create) => return self.create(now),
                    (Key::Left | Key::Right | Key::Accept, Make::Sex) => { c.draft.female = !c.draft.female; c.draft.model = 0; return self.dress(); }
                    (Key::Left | Key::Right | Key::Accept, Make::Style) => { let l = c.models[c.draft.female as usize].len(); c.draft.model = walk(c.draft.model, l, dir, |_| true); return self.dress(); }
                    (Key::Left | Key::Right, Make::Person) => return self.outfit(dir, false),
                    (Key::Accept, Make::Person) | (Key::Secondary, _) if self.outfits => return self.outfit(0, true),
                    _ => if let Some(by) = steps(k, rows.len()) { c.draft.at = walk(c.draft.at, rows.len(), by, |_| true); },
                }
            }
        }
        vec![]
    }
    fn create(&mut self, now: f64) -> Vec<Act> {
        let wait = self.not_yet(now).filter(|_| self.chars.as_ref().is_some_and(|c| c.play_at > now));
        let rows = self.chars.as_ref().map(|c| self.make_rows(c)).unwrap_or_default();
        let Some(c) = &mut self.chars else { return vec![] };
        let d = &mut c.draft;
        let tidy = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let (first, last, nation) = (tidy(&d.first), tidy(&d.last), tidy(&d.nation));
        let [day, month, year] = [0, 1, 2].map(|k| d.dob[k].parse::<i64>().unwrap_or(0));
        let real = year >= 1900 && (1..=12).contains(&month) && day >= 1 && day <= days_in(year, month) && (year, month, day) <= today();
        let bad = if first.is_empty() { Some(("firstname", Make::First)) } else if last.is_empty() { Some(("lastname", Make::Last)) }
            else if !real { Some(("dob", (0..3).map(Make::Dob).find(|m| matches!(m, Make::Dob(k) if d.dob[*k].is_empty())).unwrap_or(rows[2]))) }
            else if nation.is_empty() { Some(("nationality", Make::Nation)) } else { None };
        if let Some((k, at)) = bad {
            c.error = self.w.t(&format!("create_need_{k}"));
            d.at = rows.iter().position(|r| *r == at).unwrap_or(0);
            return vec![];
        }
        if let Some(t) = wait { c.error = t; return vec![]; }
        let mut b = json!({"firstname": first, "lastname": last, "dob": format!("{year}-{month:02}-{day:02}"), "sex": if d.female { "f" } else { "m" }, "nationality": nation});
        if let Some(m) = c.models[d.female as usize].get(d.model) { b["model"] = m.id.clone(); }
        if let Some((_, Some(p))) = d.seen.get(&(d.female, d.model)).filter(|_| self.outfits).and_then(|r| r.list.get(r.at)) { b["preset"] = json!(p); }
        c.error.clear();
        c.busy = Some((self.w.t("create_busy"), now + 20.0));
        vec![Act::Post("characterCreate", b)]
    }
    fn chars_panel(&self, c: &Chars, now: f64) -> Option<Panel> {
        let (w, mut d) = (&self.w, Draw::new(COLS));
        let tail = |d: &mut Draw| { d.say(&c.error, RED, 2); if let Some((b, _)) = &c.busy { d.say(b, self.accent, 1); } };
        match c.see {
            See::Pick => {
                d.title(&if self.brand.is_empty() { w.t("characters_title") } else { format!("{} - {}", self.brand, w.t("characters_title")) }, &w.tv("characters_count", &[("used", &c.list.len().to_string()), ("max", &c.max.to_string())]));
                let mut rows: Vec<(String, Tone, String, Tone)> = c.list.iter().enumerate().map(|(i, p)| (p.name.clone(), if i == c.current { self.accent } else { TEXT }, p.job.clone(), DIM)).collect();
                if c.list.len() < c.max { rows.push((w.t("characters_new"), TEXT, "+".into(), VALUE)); }
                d.rows(&rows, c.point, 4, |r| r.clone());
                if let Some(p) = c.list.get(c.point).or(c.list.get(c.current)) {
                    if crate::canvas::on() {
                        let never = p.last.is_null() || p.last == Json::Bool(false) || p.last == json!(0);
                        for (k, v) in [("character_dob", w.date(&p.dob)), ("character_sex", w.t(if p.sex == "f" { "sex_f" } else { "sex_m" })), ("hud_cash", w.money(p.cash)), ("hud_bank", w.money(p.bank)), ("characters_last_played", if never { w.t("characters_never_played") } else { w.date(&p.last) }), ("character_id", text(&p.id, 20))] { d.pair(0, 0, &w.t(k), TEXT, &v, VALUE); }
                    } else {
                    d.pair(0, 0, &format!("{} {}", w.date(&p.dob), w.t(if p.sex == "f" { "sex_f" } else { "sex_m" })), DIM, &text(&p.id, 20), DIM);
                    d.pair(0, 0, &format!("{} {}", w.t("hud_cash"), w.money(p.cash)), DIM, &format!("{} {}", w.t("hud_bank"), w.money(p.bank)), DIM);
                    let never = p.last.is_null() || p.last == Json::Bool(false) || p.last == json!(0);
                    d.pair(0, 0, &w.t("characters_last_played"), DIM, &if never { w.t("characters_never_played") } else { w.date(&p.last) }, DIM);
                    }
                }
                if c.busy.is_none() {
                    let left = (c.play_at - now).ceil();
                    if left > 0.0 { d.say(&w.tv("characters_wait", &[("seconds", &format!("{left:.0}"))]), WARN, 1); }
                    if !self.look.0 { d.say(&if self.look.1 > 0.0 { w.tv("characters_look_wait", &[("seconds", &format!("{:.0}", self.look.1))]) } else { w.t("characters_look") }, WARN, 1); }
                    else if self.coming.is_some_and(|t| now - t > 0.3 && now - t < 10.3) { d.say(&w.t("person_coming"), DIM, 1); }
                }
                tail(&mut d);
                let x = if c.point == c.list.len() { "characters_new" } else if c.point == c.current { "characters_play" } else { "characters_choose" };
                d.say(&format!("X {}{}", w.t(x), if c.can_delete && c.point == c.current && c.point < c.list.len() { format!("  Square {}", w.t("characters_delete")) } else { String::new() }), DIM, 1);
            }
            See::Delete => {
                d.title(&w.tv("characters_delete_title", &[("name", &c.list.get(c.current)?.name)]), "");
                d.say(&w.t("characters_delete_text"), WARN, 3);
                d.rows(&[(w.t("characters_delete_keep"), TEXT), (w.t("characters_delete_confirm"), RED)], c.point.min(1), 2, |r| (r.0.clone(), r.1, String::new(), TEXT));
                d.say(&format!("X {}  O {}", w.t("menu_select"), w.t("characters_delete_keep")), DIM, 1);
            }
            See::Create => {
                d.title(&w.t("create_title"), &self.brand);
                let f = &c.draft;
                let model = &c.models[f.female as usize];
                let typed = |v: &str, h: String| if v.is_empty() { (format!("[{}]", cut(&h, 18)), DIM) } else { (format!("[{}]", cut(v, 18)), VALUE) };
                let rows: Vec<(String, Tone, String, Tone)> = self.make_rows(c).into_iter().map(|r| {
                    let (l, (v, t)) = match r {
                        Make::First => (w.t("character_firstname"), typed(&f.first, "...".into())),
                        Make::Last => (w.t("character_lastname"), typed(&f.last, "...".into())),
                        Make::Dob(k) => { let part = w.t(["dob_day", "dob_month", "dob_year"][k]); (format!("{}: {part}", w.t("character_dob")), typed(&f.dob[k], "...".into())) }
                        Make::Sex => (w.t("character_sex"), (format!("< {} >", w.t(if f.female { "sex_f" } else { "sex_m" })), VALUE)),
                        Make::Nation => (w.t("character_nationality"), typed(&f.nation, "...".into())),
                        Make::Style => (w.t("character_look"), (format!("< {} >", model.get(f.model).map_or("", |m| m.label.as_str())), VALUE)),
                        Make::Person => { let r = f.seen.get(&(f.female, f.model)); (w.t("character_outfit"), (format!("< {} >", match r.and_then(|r| r.list.get(r.at).map(|e| (r.at, e))) {
                            None => w.t("outfit_none"), Some((at, (_, Some(_)))) => w.tv("outfit_n", &[("n", &(at + 1).to_string())]), Some(_) => w.t("outfit_picking") }), VALUE)) }
                        Make::Create => return (w.t("create_submit"), self.accent, String::new(), TEXT),
                        Make::Back => return (w.t("create_back"), TEXT, String::new(), TEXT),
                    };
                    (l, TEXT, v, t)
                }).collect();
                d.rows(&rows, f.at, LIST + 1, |r| r.clone());
                tail(&mut d);
                d.say(&format!("X {}{}", w.t("menu_select"), if self.outfits { format!("  Square {}", w.t("outfit_random")) } else { String::new() }), DIM, 1);
            }
        }
        d.done()
    }

    /// The HUD where PC has it: needs at the top left, money and job at the top right, the speed beside the mini-map, the
    /// prompt at the bottom right, a bar of progress in the middle.
    fn hud_look(&self, now: f64) -> crate::canvas::Look {
        use crate::canvas::{self as cv, At, Pen, RIGHT};
        const U: f32 = 900.0 / 1080.0;
        let (w, mut p) = (&self.w, Pen::new());
        let g = |k: &str| self.hud.get(k).unwrap_or(&Json::Null);
        const DIRTY: cv::Rgba = (242, 122, 122, 255);
        const CASH: cv::Rgba = (127, 217, 122, 255);
        if is(g("visible")) && !self.off {
            let peek = is(g("peek"));
            let all = peek || self.always;
            p.to(RIGHT, 2);
            for (i, k) in NEEDS.iter().enumerate() {
                if g(k).is_null() { continue; }
                let v = num(g(k), 100.0).clamp(0.0, 100.0);
                if !(all || self.up.contains_key(k) || v < 25.0) { continue; }
                let c = if i == 0 { (240, 187, 124, 255) } else { (132, 189, 240, 255) };
                let y = (138.0 + i as f32 * 31.0) * U;
                cv::disc(&mut p, 46.0 * U, y, 24.0 * U, if i == 0 { "food" } else { "drop" }, c);
                p.gauge(65.0 * U, y - 7.0 * U, 224.0 * U, 14.0 * U, v as f32 / 100.0, if v < 25.0 { DIRTY } else { c });
            }
            // under the game's own weapon picture
            let (x1, mut y) = (1600.0 - 29.5 * U, 147.0 * U);
            p.to(RIGHT + 2, 5);
            for k in PURSES {
                let Some(v) = g(k).as_f64() else { continue };
                if !(self.up.contains_key(k) || (all && (k != "dirty" || v > 0.0 || peek))) { continue; }
                let (icon, c) = match k { "bank" => ("bank", (168, 120, 224, 255)), "dirty" => ("cash", DIRTY), "society" => ("bank", (232, 162, 191, 255)), _ => ("wallet", CASH) };
                cv::disc(&mut p, x1 - 16.5 * U, y, 33.0 * U, icon, c);
                p.shaded(x1 - 43.0 * U, y, 25.0, 2, cv::WHITE, At::Right, &w.money(v), 400.0);
                y += 38.0 * U;
                let sum = self.sums.get(k).copied().unwrap_or(0.0);
                if sum != 0.0 { p.shaded(x1 - 43.0 * U, y - 4.0, 19.0, 2, if sum > 0.0 { CASH } else { DIRTY }, At::Right, &format!("{}{}", if sum > 0.0 { "+" } else { "" }, w.money(sum)), 300.0); y += 30.0 * U; }
            }
            let (job, gang) = (text(g("job"), 60), text(g("gang"), 60));
            if all || self.up.contains_key("job") {
                let off = *g("onDuty") == Json::Bool(false);
                for (k, t) in [job, gang].iter().enumerate().filter(|t| !t.1.is_empty()) {
                    if k == 0 { cv::disc(&mut p, x1 - 16.5 * U, y, 33.0 * U, "id", (232, 162, 191, 255)); }
                    p.shaded(x1 - 43.0 * U, y, 21.7, 1, if off && k == 0 { (190, 188, 204, 255) } else { cv::WHITE }, At::Right, &t.to_uppercase(), 420.0);
                    y += 38.0 * U;
                }
            }
            if peek && !g("id").is_null() { p.shaded(x1 - 43.0 * U, y - 4.0, 16.0, 0, cv::WHITE, At::Right, &w.tv("hud_id", &[("id", &text(g("id"), 12))]).to_uppercase(), 200.0); }
            let v = |k: &str| self.drive.get(k).unwrap_or(&Json::Null);
            if is(v("open")) && self.dash["enabled"] != Json::Bool(false) {
                let kind = v("kind").as_str().unwrap_or("car");
                let (by, unit) = match if matches!(kind, "boat" | "air") { "kn" } else { self.dash["unit"].as_str().unwrap_or("kmh") } { "mph" => (0.621371, "MPH"), "kn" => (0.539957, "KN"), _ => (1.0, "KM/H") };
                let revs = v("rpm").as_f64();
                let part = revs.unwrap_or_else(|| num(v("speed"), 0.0) / num(&self.dash["full"][kind], 260.0).max(1.0)) as f32;
                let (x, y1) = (377.0 * U, 1050.0 * U);
                p.to(RIGHT + 7, 5);
                let n = format!("{:.0}", (num(v("speed"), 0.0) * by).round().clamp(0.0, 999.0));
                let k = p.shaded(x, y1 - 62.0 * U, 52.0, 2, cv::WHITE, At::Left, &n, 200.0);
                p.shaded(x + k + 6.0, y1 - 46.0 * U, 17.0, 1, cv::WHITE, At::Left, unit, 80.0);
                let gear = match v("gear") { Json::Number(n) => { let n = n.as_f64().unwrap_or(0.0); if n < 0.0 { "R".into() } else if n == 0.0 { "N".into() } else { format!("{n:.0}") } } Json::String(s) => s.chars().take(2).collect(), _ => String::new() };
                if !gear.is_empty() { let (gx, gy) = (x + 208.0 * U, y1 - 64.0 * U); p.round(gx - 16.0, gy - 16.0, 32.0, 32.0, 16.0, (30, 29, 40, 205)); p.text(gx, gy, 17.0, 2, cv::WHITE, At::Mid, &gear.to_uppercase(), 30.0); }
                p.gauge(x, y1 - 26.0 * U, 224.0 * U, 14.0 * U, part, if revs.is_some_and(|r| r >= 0.85) { DIRTY } else { (142, 238, 245, 255) });
                if let Some(f) = v("fuel").as_f64() { p.icon("fuel", x + 8.0, y1 - 1.0 * U, 14.0, (240, 187, 124, 255)); p.gauge(x + 22.0, y1 - 7.0 * U, 70.0, 10.0, f as f32 / 100.0, if f <= 15.0 { DIRTY } else { (240, 187, 124, 255) }); }
                if let Some(b) = v("body").as_f64() { if b < 70.0 || is(v("peek")) { p.icon("tool", x + 108.0, y1 - 1.0 * U, 14.0, (232, 162, 191, 255)); p.gauge(x + 122.0, y1 - 7.0 * U, 64.0, 10.0, b as f32 / 100.0, if b < 30.0 { DIRTY } else { (232, 162, 191, 255) }); } }
                let mut l = vec![];
                let turn = v("indicators").as_str().unwrap_or("");
                if matches!(turn, "left" | "hazard") { l.push(("<", CASH)); }
                if is(v("beams")) { l.push(("HIGH", (132, 189, 240, 255))); } else if is(v("headlights")) { l.push(("LIGHTS", CASH)); }
                if *v("engine") == Json::Bool(false) { l.push(("ENGINE", DIRTY)); }
                if is(v("locked")) { l.push(("LOCKED", DIRTY)); }
                if *v("belt") == Json::Bool(false) { l.push(("BELT", DIRTY)); }
                if matches!(turn, "right" | "hazard") { l.push((">", CASH)); }
                let mut lx = x;
                for (t, c) in l { lx += p.shaded(lx, y1 - 106.0 * U, 14.0, 1, c, At::Left, t, 80.0) + 9.0; }
            }
        }
        if let Some((k, t)) = &self.prompt {
            p.to(cv::PROMPT, 3);
            // beside the buttons of the chord; the words to their left
            let (mid, h) = (934.0 * U, 31.0 * U);
            let keys: Vec<&str> = k.split('+').collect();
            let wide: f32 = keys.iter().map(|b| if matches!(*b, "X" | "O" | "Square" | "Triangle") { h } else { (cv::text_width(b, h * 0.56, 1) + h * 0.62).max(h) } + 5.0).sum();
            let mut x = 1600.0 - 39.5 * U - wide + 5.0;
            p.shaded(x - 10.0, mid, 21.7, 1, cv::WHITE, At::Right, &t.to_uppercase(), 800.0);
            for b in keys { x += p.button(x, mid, b, h) + 5.0; }
        }
        if let Some((_, l, from, s, cancel)) = &self.progress {
            p.to(RIGHT + 15, 3);
            let (x, y, wide) = (800.0 - 160.0, 705.0, 320.0);
            p.shaded(x, y - 16.0, 20.0, 1, cv::WHITE, At::Left, &l.to_uppercase(), wide);
            p.gauge(x, y, wide, 12.5, if *s > 0.0 { ((now - from) / s) as f32 } else { 1.0 }, cv::WHITE);
            if *cancel { if let Some(k) = self.keys.get("cancel") { p.hints(800.0, y + 34.0, &[(key_chord(&self.keymap, k), w.t("progress_cancel"))], true); } }
        }
        p.done()
    }
    fn hud_text(&self, now: f64) -> Option<Panel> {
        let (w, mut d) = (&self.w, Draw::new(34));
        let g = |k: &str| self.hud.get(k).unwrap_or(&Json::Null);
        if is(g("visible")) && !self.off {
            let peek = is(g("peek"));
            let all = peek || self.always;
            for k in PURSES {
                let Some(v) = g(k).as_f64() else { continue };
                if !(self.up.contains_key(k) || (all && (k != "dirty" || v > 0.0 || peek))) { continue; }
                let sum = self.sums.get(k).copied().unwrap_or(0.0);
                let diff = if sum == 0.0 { String::new() } else { format!("{}{}  ", if sum > 0.0 { "+" } else { "" }, w.money(sum)) };
                let (m, n) = (w.money(v), 33);
                let at = n - m.len().min(n);
                let mut s = vec![(0, cut(&w.t(&format!("hud_{k}")), at.saturating_sub(diff.len() + 1)), DIM)];
                s.push((at.saturating_sub(diff.len()), diff, if sum > 0.0 { GOOD } else { RED }));
                s.push((at, m, VALUE));
                d.row(0, s);
            }
            let (job, gang) = (text(g("job"), 60), text(g("gang"), 60));
            if all || self.up.contains_key("job") {
                if !job.is_empty() { let off = *g("onDuty") == Json::Bool(false); d.pair(0, 0, &job, if off { DIM } else { TEXT }, &if off { w.t("hud_off_duty") } else { String::new() }, DIM); }
                d.say(&gang, TEXT, 1);
            }
            if peek && !g("id").is_null() { d.say(&w.tv("hud_id", &[("id", &text(g("id"), 12))]), DIM, 1); }
            let mut s = vec![];
            for (i, k) in NEEDS.iter().enumerate() {
                if g(k).is_null() { continue; }
                let v = num(g(k), 100.0).clamp(0.0, 100.0);
                if all || self.up.contains_key(k) || v < 25.0 { s.push((i * 17, format!("{} {}", cut(&w.t(&format!("hud_{k}")), 8), bar(v / 100.0, 5)), if v < 25.0 { RED } else { GOOD })); }
            }
            if !s.is_empty() { d.row(0, s); }
            let v = |k: &str| self.drive.get(k).unwrap_or(&Json::Null);
            if is(v("open")) && self.dash["enabled"] != Json::Bool(false) {
                let kind = v("kind").as_str().unwrap_or("car");
                let (by, unit, far, len) = match if matches!(kind, "boat" | "air") { "kn" } else { self.dash["unit"].as_str().unwrap_or("kmh") } { "mph" => (0.621371, "mph", 0.621371, "mi"), "kn" => (0.539957, "kn", 1.0, "km"), _ => (1.0, "km/h", 1.0, "km") };
                let gear = match v("gear") { Json::Number(n) => { let n = n.as_f64().unwrap_or(0.0); if n < 0.0 { "R".into() } else if n == 0.0 { "N".into() } else { format!("{n:.0}") } } Json::String(s) => s.chars().take(2).collect(), _ => String::new() };
                let revs = v("rpm").as_f64();
                let part = revs.unwrap_or_else(|| num(v("speed"), 0.0) / num(&self.dash["full"][kind], 260.0).max(1.0));
                d.row(0, vec![(0, format!("{:.0} {unit}", (num(v("speed"), 0.0) * by).round().clamp(0.0, 999.0)), HEAD), (10, gear, VALUE), (13, bar(part, 12), if revs.is_some_and(|r| r >= 0.85) { RED } else { self.accent })]);
                let mut s = vec![];
                if let Some(f) = v("fuel").as_f64() { s.push((0, format!("Fuel {}", bar(f / 100.0, 5)), if f <= 15.0 { RED } else { DIM })); }
                if let Some(b) = v("body").as_f64() { if b < 70.0 || is(v("peek")) { s.push((14, format!("Body {}", bar(b / 100.0, 5)), if b < 30.0 { RED } else { DIM })); } }
                if !s.is_empty() { d.row(0, s); }
                let mut lamps = vec![];
                let turn = v("indicators").as_str().unwrap_or("");
                if matches!(turn, "left" | "hazard") { lamps.push("<"); }
                if is(v("beams")) { lamps.push("high beam"); } else if is(v("headlights")) { lamps.push("lights"); }
                if *v("engine") == Json::Bool(false) { lamps.push("engine off"); }
                if is(v("locked")) { lamps.push("locked"); }
                if *v("belt") == Json::Bool(false) { lamps.push("no belt"); }
                if matches!(turn, "right" | "hazard") { lamps.push(">"); }
                d.say(&lamps.join("  "), WARN, 1);
                let mut far_ = vec![];
                if let Some(o) = v("odometer").as_f64() { far_.push(format!("{:.1} {len}", o * far)); }
                if let Some(h) = v("height").as_f64() { far_.push(format!("{} {h:.0} m", w.t("hud_height"))); }
                d.say(&far_.join("  "), DIM, 1);
            }
        }
        if let Some((k, t)) = &self.prompt { let l = cut(t, 33 - k.len().min(14) - 1); d.row(0, vec![(0, k.clone(), self.accent), (k.len() + 1, l, TEXT)]); }
        if let Some((_, l, from, s, cancel)) = &self.progress {
            let stop = if *cancel { self.keys.get("cancel").map_or(String::new(), |k| format!("{} {}", key_chord(&self.keymap, k), w.t("progress_cancel"))) } else { String::new() };
            d.say(l, TEXT, 1);
            d.row(0, vec![(0, bar(if *s > 0.0 { (now - from) / s } else { 1.0 }, 14), self.accent), (17, cut(&stop, 16), DIM)]);
        }
        if d.p.rows.is_empty() { None } else { d.done() }
    }
    fn death_panel(&self, x: &Down, now: f64) -> Option<Panel> {
        let (w, mut d) = (&self.w, Draw::new(COLS));
        d.place = crate::canvas::Place::Low;
        let left = (x.until - now).ceil().max(0.0) as i64;
        d.title(&w.t("death_title"), "");
        let ready = x.allowed && left == 0;
        d.say(&w.t(if ready { "death_ready" } else { "death_wait" }), TEXT, 2);
        if left > 0 { d.pair(0, 0, &w.t("death_timer"), DIM, &format!("{}:{:02}", left / 60, left % 60), VALUE); }
        if ready {
            let go = if x.fee > 0.0 { w.tv("death_respawn_fee", &[("fee", &w.money(x.fee))]) } else { w.t("death_respawn") };
            d.row(2, vec![(1, cut(&format!("{}  {go}", x.key), COLS - 2), self.accent)]);
        }
        d.done()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Make { First, Last, Dob(usize), Sex, Nation, Style, Person, Create, Back }

/// How far a key goes in a list of `n`.
fn steps(k: Key, n: usize) -> Option<i64> {
    Some(match k { Key::Up => -1, Key::Down => 1, Key::PageUp => -8, Key::PageDown => 8, Key::Home => -(n as i64) - 1, Key::End => n as i64 + 1, _ => return None })
}

fn tray(b: &Json) -> Option<Tray> {
    if !b.is_object() { return None; }
    let slots = num(&b["slots"], 0.0).round().clamp(0.0, 500.0) as i64;
    let mut items: Vec<Thing> = list(&b["items"]).iter().filter(|i| i.is_object()).take(500).map(|i| {
        let (name, kind) = (text(&i["name"], 64), text(&i["kind"], 16));
        Thing { slot: num(&i["slot"], 0.0) as i64, label: Some(text(&i["label"], 60)).filter(|l| !l.is_empty()).unwrap_or_else(|| name.clone()), name, count: num(&i["count"], 1.0).clamp(0.0, 1e9) as i64, weight: num(&i["weight"], 0.0),
            usable: is(&i["usable"]), drawn: is(&i["drawn"]), kind: if ["food", "drink", "care", "weapon", "gear", "other"].contains(&kind.as_str()) { kind } else { kind_of(&i["name"].as_str().unwrap_or("").chars().take(64).collect::<String>()).into() }, about: text(&i["description"], 240), meta: i["metadata"].clone() }
    }).filter(|i| (1..=slots).contains(&i.slot)).collect();
    items.sort_by_key(|i| i.slot);
    items.dedup_by_key(|i| i.slot);
    Some(Tray { id: text(&b["id"], 80), label: text(&b["label"], 60), slots, weight: num(&b["weight"], 0.0), max: num(&b["maxWeight"], 0.0), items })
}
impl Inv {
    fn tray(&self, side: bool) -> Option<&Tray> { if side { self.other.as_ref() } else { Some(&self.player) } }
    fn item(&self, side: bool, slot: i64) -> Option<&Thing> { self.tray(side)?.items.iter().find(|i| i.slot == slot) }
    /// One step in the grid of five columns; over the inner edge it goes to the other bag.
    fn step(&mut self, k: Key) {
        let n = self.tray(self.side).map_or(0, |t| t.slots).max(1);
        let (s, col) = (self.slot - 1, (self.slot - 1) % 5);
        let cross = self.other.is_some() && match k { Key::Right => !self.side && (col == 4 || s + 1 >= n), Key::Left => self.side && col == 0, _ => false };
        if cross {
            self.side = !self.side;
            let m = self.tray(self.side).map_or(1, |t| t.slots).max(1);
            let row = (s / 5).min((m - 1) / 5);
            self.slot = (row * 5 + if self.side { 0 } else { 4 }).min(m - 1) + 1;
            return;
        }
        self.slot = match k {
            Key::Left if col > 0 => s - 1, Key::Right if col < 4 && s + 1 < n => s + 1,
            Key::Up if s >= 5 => s - 5, Key::Down if s + 5 < n => s + 5, Key::Down if s / 5 < (n - 1) / 5 => n - 1,
            _ => s,
        } + 1;
    }
    fn chosen(&self) -> Option<&Thing> { self.item(self.side, self.slot) }
    fn free(&self, side: bool) -> Option<i64> { let t = self.tray(side)?; (1..=t.slots).find(|s| !t.items.iter().any(|i| i.slot == *s)) }
    fn nearest(&mut self) { if let Some(s) = self.tray(self.side).and_then(|t| t.items.iter().map(|i| i.slot).min_by_key(|s| (s - self.slot).abs())) { self.slot = s; } }
}

impl Page for Core {
    fn needs(&self) -> &'static [&'static str] {
        &["ready", "menuSelect", "menuBack", "menuClose", "dialogSubmit", "dialogClose", "inventoryMove", "inventoryUse", "inventoryGive", "inventoryDestroy", "inventoryClose", "characterSelect", "characterCreate", "characterDelete", "characterLook", "progressCancel", "respawn"]
    }
    fn message(&mut self, m: &Json, now: f64) -> Vec<Act> {
        match m["action"].as_str().unwrap_or("") {
            "init" => self.init(m),
            "hud" => self.on_hud(m, now),
            "drive" => for (k, v) in m.as_object().into_iter().flatten() { if k != "action" && (self.drive.len() < 64 || self.drive.contains_key(k)) { self.drive.insert(k.clone(), v.clone()); } },
            "loading" => self.loading = is(&m["on"]).then(|| (is(&m["clear"]), now + 60.0)),
            "notify" => return self.notify(m, now),
            "items" => return list(&m["list"]).iter().take(6).filter_map(|i| {
                let by = num(&i["by"], 0.0).trunc();
                (by != 0.0).then(|| Act::Notify(format!("{by:+} {}", Some(text(&i["label"], 60)).filter(|l| !l.is_empty()).unwrap_or_else(|| text(&i["name"], 60))), 3200))
            }).collect(),
            "prompt" => self.prompt = is(&m["visible"]).then(|| {
                let k = text(&m["key"], 16);
                (self.interact_key(&k), text(&m["text"], 120))
            }),
            "progress" => if is(&m["open"]) {
                let s = num(&m["ms"], 0.0).clamp(0.0, 3_600_000.0) / 1000.0;
                self.progress = Some((m["id"].clone(), text(&m["label"], 80), now, s, is(&m["cancel"])));
            } else if self.progress.as_ref().is_some_and(|p| m["id"].is_null() || m["id"] == p.0) { self.progress = None; },
            "death" => self.death = is(&m["visible"]).then(|| {
                let k = text(&m["key"], 16);
                Down { until: now + num(&m["seconds"], 0.0).clamp(0.0, 86_400.0), allowed: is(&m["canRespawn"]), fee: num(&m["fee"], 0.0), asked: false,
                    key: self.interact_key(&k) }
            }),
            "menu" => { self.on_menu(m); return self.no_questions(); }
            "dialog" => { self.on_dialog(m); return self.no_questions(); }
            "inventory" => self.on_inventory(m),
            "characters" => { let mut out = self.on_characters(m, now); out.extend(self.no_questions()); return out; }
            "charactersError" => { let e = Some(text(&m["text"], 240)).filter(|t| !t.is_empty()).unwrap_or_else(|| self.w.t("error_generic")); if let Some(c) = &mut self.chars { (c.busy, c.error) = (None, e); } }
            "characterState" => return self.on_state(m, now),
            // the keys the script read for a menu that leaves the player free
            "typed" if is(&m["free"]) => {
                let mut out = vec![];
                for k in list(&m["keys"]).iter().take(16) {
                    let k = match k.as_str().unwrap_or("") { "up" => Key::Up, "down" => Key::Down, "left" => Key::Left, "right" => Key::Right, "home" => Key::Home, "end" => Key::End, "page_up" => Key::PageUp, "page_down" => Key::PageDown,
                        "accept" => Key::Accept, "back" => Key::Back, "close" => Key::Close, _ => continue };
                    if self.front() == Some(Front::Menu) { out.extend(self.menu_key(k)); }
                }
                return out;
            }
            _ => {}
        }
        vec![]
    }
    fn press(&mut self, k: Key, now: f64) -> Vec<Act> {
        match self.front() {
            Some(Front::Chars) => if self.loading.is_some() { vec![] } else { self.chars_key(k, now) },
            Some(Front::Form) => self.form_key(k),
            Some(Front::Menu) => self.menu_key(k),
            Some(Front::Inv) => self.inv_key(k),
            Some(Front::Death) => match &mut self.death {
                Some(x) if k == Key::Accept && x.allowed && x.until <= now && !x.asked => { x.asked = true; vec![Act::Post("respawn", json!({}))] }
                _ => vec![],
            },
            None => vec![],
        }
    }
    fn typed(&mut self, t: &str, _now: f64) -> Vec<Act> {
        let t: String = t.chars().filter(|c| !c.is_control()).take(500).collect();
        match self.front() {
            Some(Front::Form) => if let Some(Field { input: Input::Text { value, number, max, .. }, problem, .. }) = self.form.as_mut().and_then(|f| f.fields.get_mut(f.at)) {
                let most = max.filter(|m| !*number && *m > 0.0).map_or(500, |m| m.min(500.0) as usize);
                *value = t.chars().take(most).collect();
                problem.clear();
            },
            Some(Front::Inv) => if let (Some(n), Some(v)) = (t.trim().parse::<i64>().ok(), &mut self.inv) {
                if let Some(c) = v.chosen().map(|i| i.count) { v.amount = n.clamp(1, (c - i64::from(v.card == Card::Split)).max(1)); }
            },
            Some(Front::Chars) => {
                let rows = self.chars.as_ref().map(|c| self.make_rows(c)).unwrap_or_default();
                let Some(c) = self.chars.as_mut().filter(|c| c.see == See::Create && c.busy.is_none()) else { return vec![] };
                let take = |n: usize| t.chars().take(n).collect::<String>();
                match rows.get(c.draft.at) {
                    Some(Make::First) => c.draft.first = take(24),
                    Some(Make::Last) => c.draft.last = take(24),
                    Some(Make::Nation) => c.draft.nation = take(32),
                    Some(Make::Dob(k)) => c.draft.dob[*k] = t.chars().filter(|c| c.is_ascii_digit()).take(if *k == 2 { 4 } else { 2 }).collect(),
                    _ => return vec![],
                }
                c.error.clear();
                c.draft.at += 1;
            }
            _ => {}
        }
        vec![]
    }
    fn reply(&mut self, route: &str, error: Option<String>, now: f64) -> Vec<Act> {
        let words = error.map(|e| self.fail_words(&e));
        match route {
            "menuSelect" | "menuBack" => if let Some(m) = self.menu.as_mut().filter(|m| m.waiting) { m.waiting = false; match words { None => m.busy = Some(now + PATIENCE), Some(e) => m.error = e } },
            "dialogSubmit" => if let Some(f) = self.form.as_mut().filter(|f| f.waiting) { f.waiting = false; match words { None => f.busy = Some(now + PATIENCE), Some(e) => f.error = e } },
            "inventoryMove" | "inventoryUse" | "inventoryGive" | "inventoryDestroy" => if let Some(v) = &mut self.inv {
                v.pending = false;
                let to = v.follow.take();
                match words { Some(e) => v.error = e, None => { v.card = Card::None; if let Some((s, n)) = to { if v.tray(s).is_some() { (v.side, v.slot) = (s, n); } } } }
            },
            "characterSelect" | "characterCreate" | "characterDelete" => if let (Some(e), Some(c)) = (words, &mut self.chars) { (c.busy, c.error) = (None, e); },
            "respawn" => if let Some(e) = words { if let Some(x) = &mut self.death { x.asked = false; } return self.notify(&json!({"type": "error", "text": e}), now); },
            _ => {}
        }
        vec![]
    }
    fn tick(&mut self, now: f64) -> Vec<Act> {
        if self.menu.as_ref().is_some_and(|m| m.busy.is_some_and(|t| now > t)) { self.menu = None; }
        if self.form.as_ref().is_some_and(|f| f.busy.is_some_and(|t| now > t)) { self.form = None; }
        if self.loading.is_some_and(|l| now > l.1) { self.loading = None; }
        // the script closes it; this is for a close that never comes
        if self.progress.as_ref().is_some_and(|p| now > p.2 + p.3 + 0.5) { self.progress = None; }
        let e = self.w.t("error_no_answer");
        if let Some(c) = self.chars.as_mut().filter(|c| c.busy.as_ref().is_some_and(|b| now > b.1)) { (c.busy, c.error) = (None, e); }
        let gone: Vec<&'static str> = self.up.iter().filter(|u| now > *u.1).map(|u| *u.0).collect();
        for k in gone { self.up.remove(k); self.sums.remove(k); }
        self.next_note(now)
    }
    fn left(&self, now: f64) -> Option<Panel> {
        if let Some((clear, _)) = self.loading {
            if !clear { let mut d = Draw::new(COLS); d.title(if self.brand.is_empty() { "..." } else { &self.brand }, ""); d.say(&self.w.t("world_loading"), TEXT, 1); return d.done(); }
            if self.chars.is_some() { return None; }
        }
        match self.front()? {
            Front::Chars => self.chars_panel(self.chars.as_ref()?, now),
            Front::Form => self.form_panel(self.form.as_ref()?),
            Front::Menu => self.menu_panel(self.menu.as_ref()?),
            Front::Inv => self.inv_panel(self.inv.as_ref()?),
            Front::Death => self.death_panel(self.death.as_ref()?, now),
        }
    }
    fn right(&self, now: f64) -> Option<Panel> {
        let mut p = self.hud_text(now)?;
        if crate::canvas::on() { p.look = self.hud_look(now); }
        Some(p)
    }
}

// ---------------------------------------------------------------- xel_id: the papers

#[derive(Default)]
struct Papers { card: Option<Json>, mine: bool, hints: Vec<String>, front: usize }
impl Page for Papers {
    fn needs(&self) -> &'static [&'static str] { &["ready", "close"] }
    fn message(&mut self, m: &Json, _now: f64) -> Vec<Act> {
        if let Some(c) = m.get("card") {
            self.card = c.is_object().then(|| c.clone());
            (self.mine, self.front) = (is(&m["mine"]), 0);
            self.hints = list(&m["hints"]).iter().take(4).map(|h| text(&h[1], 30)).collect();
        }
        vec![]
    }
    fn press(&mut self, k: Key, _now: f64) -> Vec<Act> {
        let Some(c) = self.card.as_ref().filter(|_| self.mine) else { return vec![] };
        let n = list(&c["papers"]).len().min(4);
        match k {
            Key::Left => self.front = walk(self.front, n, -1, |_| true),
            Key::Right => self.front = walk(self.front, n, 1, |_| true),
            Key::Back | Key::Accept | Key::Close => return vec![Act::Post("close", json!({}))],
            _ => {}
        }
        vec![]
    }
    fn left(&self, now: f64) -> Option<Panel> {
        let mut p = self.words(now)?;
        if crate::canvas::on() { p.look = self.look(); }
        Some(p)
    }
}
impl Papers {
    /// The card itself, at the bottom right as on PC; the photo is a plain figure, the others' edges stand above it.
    fn look(&self) -> crate::canvas::Look {
        use crate::canvas::{At, Pen, WHITE};
        const R: f32 = 40.0 / 3.0; // XEL's rem
        let mut d = Pen::new();
        let Some(c) = self.card.as_ref() else { return vec![] };
        let papers = &list(&c["papers"])[..list(&c["papers"]).len().min(4)];
        let colours = |p: &Json| match p["kind"].as_str() { Some("driver") => ([0xec, 0xdc, 0xc0], [0xc7, 0x9f, 0x62], [0x4a, 0x2f, 0x14], [0x7a, 0x4a, 0x1c]), Some("weapon") => ([0xd3, 0xdb, 0xd2], [0x8f, 0xa5, 0x93], [0x23, 0x33, 0x2a], [0x2f, 0x46, 0x38]), _ => ([0xcd, 0xd6, 0xec], [0x8d, 0x9c, 0xc9], [0x23, 0x2a, 0x52], [0x2a, 0x2f, 0x5c]) };
        let full = |c: [u8; 3], a: u8| (c[0], c[1], c[2], a);
        let foot = if self.mine && !self.hints.is_empty() { 34.0 } else { 0.0 };
        let (x, w, h) = (1000.0, 42.0 * R, 26.5 * R);
        let y = 860.0 - foot - h;
        let front = self.front.min(papers.len().saturating_sub(1));
        for (k, (_, p)) in papers.iter().enumerate().filter(|(i, _)| *i != front).enumerate().map(|(k, (i, p))| (k, (i, p))) {
            let (paper, _, _, band) = colours(p);
            let (sw, sh) = (14.7 * R, 9.275 * R);
            let sx = x + w - sw - k as f32 * (sw + 10.0);
            let sy = y - sh - 13.0;
            d.to(40 + k as u8 * 3, 3);
            d.round(sx, sy, sw, sh, 6.0, full(paper, 255));
            d.round(sx, sy, sw, 22.0, 6.0, full(band, 255));
            d.over();
            d.rect(sx, sy + 10.0, sw, 12.0, full(band, 255));
            d.text(sx + 8.0, sy + 13.5, 11.0, 1, WHITE, At::Left, &text(&p["title"], 60).to_uppercase(), sw - 14.0);
            d.rect(sx + 8.0, sy + 30.0, 48.0, 56.0, full(band, 90));
        }
        let Some(p) = papers.get(front) else { return d.done() };
        let (paper, line, ink, band) = colours(p);
        d.to(0, 4);
        d.round(x + 3.0, y + 5.0, w + 2.0, h + 2.0, 17.0, (0, 0, 0, 60));
        d.round(x, y, w, h, 17.0, full(paper, 255));
        for k in 0..11 {
            let pts: Vec<(f32, f32)> = (0..=26).map(|i| { let q = i as f32 * 672.0 / 26.0; (x + 4.0 + q * (w - 8.0) / 672.0, y + (92.0 + k as f32 * 29.0 + (q / 46.0 + k as f32 * 0.84).sin() * 13.0 + (q / 19.0 - k as f32 * 1.4).sin() * 4.0) * 0.8333) }).collect();
            d.wave(&pts, 0.6, full([((line[0] as u16 + paper[0] as u16) / 2) as u8, ((line[1] as u16 + paper[1] as u16) / 2) as u8, ((line[2] as u16 + paper[2] as u16) / 2) as u8], 255));
        }
        // the band keeps the paper's round corners at its top
        d.round(x, y, w, 40.0, 17.0, full(band, 255));
        d.over();
        d.rect(x, y + 20.0, w, 4.75 * R - 20.0, full(band, 255));
        let (cx, cy) = (x + 41.0, y + 2.4 * R);
        for (r, c) in [(20.0f32, WHITE), (18.6, full(band, 255)), (12.5, WHITE), (11.1, full(band, 255)), (5.5, WHITE)] { d.round(cx - r, cy - r, 2.0 * r, 2.0 * r, r, c); }
        d.to(4, 5);
        let iw = d.text(x + w - 20.0, cy, 15.0, 0, (255, 255, 255, 205), At::Right, &text(&p["issuer"], 80), w * 0.45);
        d.text(x + 76.0, cy, 26.6, 1, WHITE, At::Left, &text(&p["title"], 60), w - 110.0 - iw);
        let (px, py, pw, ph) = (x + 1.5 * R, y + 6.25 * R, 10.5 * R, 12.17 * R);
        d.to(9, 2);
        d.round(px - 2.5, py - 2.5, pw + 5.0, ph + 5.0, 8.0, (255, 255, 255, 190));
        d.round(px, py, pw, ph, 6.5, full([line[0] / 2 + 100, line[1] / 2 + 100, line[2] / 2 + 100], 255));
        let grey = full(ink, 95);
        d.round(px + pw / 2.0 - 30.0, py + 30.0, 60.0, 66.0, 30.0, grey);
        d.round(px + pw * 0.08, py + ph * 0.65, pw * 0.84, ph * 0.35 - 2.0, 42.0, grey);
        let fields = list(&p["fields"]);
        let x1 = x + 14.0 * R;
        let cw = (w - 15.5 * R - 17.0) / 2.0;
        let mut fy = y + 6.0 * R;
        for (i, f) in fields.iter().take(7).enumerate() {
            let wide = i == 0;
            let fx = if wide || i % 2 == 1 { x1 } else { x1 + cw + 17.0 };
            d.to(11 + i as u8 * 3, 3);
            d.text(fx, fy + 7.0, 13.5, 0, full(ink, 175), At::Left, &text(&f[0], 40), cw);
            let s = if wide { 30.0 } else { 20.0 };
            d.text(fx, fy + 17.0 + s * 0.55, s, 1, full(ink, 255), At::Left, &text(&f[1], 60), if wide { cw * 2.0 + 17.0 } else { cw });
            if wide { fy += 17.0 + 34.0 + 11.0; } else if i % 2 == 0 { fy += 17.0 + 22.0 + 11.0; }
        }
        d.to(34, 5);
        d.text(px + pw / 2.0, y + 20.3 * R, 20.0, 0, full(ink, 230), At::Mid, &text(&c["sign"], 40), pw);
        d.text(px, y + h - 20.0, 16.0, 0, full(ink, 255), At::Left, &text(&p["code"], 60).chars().flat_map(|c| [c, ' ']).collect::<String>(), w - 3.0 * R);
        d.to(crate::canvas::CARD, 1);
        d.rect(px, y + h - 38.0, w - 3.0 * R, 1.0, full(line, 255));
        if foot > 0.0 {
            // the page says: put it back, then the next one
            let all: Vec<(String, String)> = ["O", "Left/Right"].iter().zip(&self.hints).filter(|h| !h.1.is_empty()).map(|(b, h)| (b.to_string(), h.clone())).collect();
            d.to(52, 4);
            d.hints(x + w / 2.0, 860.0 - 14.0, &all, true);
        }
        d.done()
    }
    fn words(&self, _now: f64) -> Option<Panel> {
        let c = self.card.as_ref()?;
        let papers = list(&c["papers"]);
        let p = papers.get(self.front.min(3))?;
        let mut d = Draw::new(COLS);
        let n = papers.len().min(4);
        d.title(&text(&p["title"], 60), &if n > 1 { format!("{}/{n}", self.front + 1) } else { String::new() });
        d.say(&text(&p["issuer"], 80), DIM, 1);
        for f in list(&p["fields"]).iter().take(7) { d.pair(0, 0, &text(&f[0], 40), DIM, &text(&f[1], 60), TEXT); }
        d.pair(0, 0, &text(&c["sign"], 40), ACCENT, &text(&p["code"], 60), DIM);
        // the server's words for the keys, with the PS5's buttons: turn, put away
        if self.mine { let h = |i: usize, b: &str| self.hints.get(i).filter(|h| !h.is_empty()).map(|h| format!("{b} {h}  ")).unwrap_or_default(); d.say(&match self.hints.len() { 0 => String::new(), 1 => h(0, "O"), _ => h(0, "Left/Right") + &h(1, "O") }, DIM, 1); }
        d.done()
    }
}

// ---------------------------------------------------------------- xel_school: the theory test

/// What the picture beside a question shows: some questions lean on it.
const SIGNS: &[(&str, &str)] = &[("light", "traffic light"), ("stop", "stop sign"), ("ambulance", "ambulance"), ("crossing", "pedestrian crossing"), ("rain", "rain"), ("parked", "parked cars"), ("distance", "distance between cars"),
    ("drink", "a drink"), ("left", "turning left"), ("phone", "a phone"), ("indicator", "indicator"), ("line", "solid line"), ("bus", "a bus"), ("four", "four-way stop"), ("brakes", "brakes"), ("tired", "a tired driver"),
    ("helmet", "a helmet"), ("hill", "a hill"), ("load", "a load"), ("overtake", "overtaking"), ("fog", "fog"), ("merge", "merging"), ("bend", "a bend")];

#[derive(Default)]
struct School { q: Option<Json>, verdict: Option<(i64, i64)>, result: Option<Json>, marks: Vec<Option<bool>>, answered: bool, at: usize, from: f64 }
impl School {
    fn answers(&self) -> &[Json] { let a = self.q.as_ref().map_or(&[][..], |q| list(&q["answers"])); &a[..a.len().min(5)] }
    fn n(&self) -> usize { self.q.as_ref().map_or(1.0, |q| num(&q["n"], 1.0)).clamp(1.0, 100.0) as usize }
    fn road(&self, d: &mut Draw, count: &Json) {
        let n = num(count, 0.0).clamp(0.0, 40.0) as usize;
        let s = (0..n).map(|i| match self.marks.get(i).copied().flatten() { Some(true) => '+', Some(false) => 'x', None => '.' }).collect::<String>();
        d.row(0, vec![(0, s, VALUE)]);
    }
}
impl Page for School {
    fn needs(&self) -> &'static [&'static str] { &["ready", "answer", "leave"] }
    fn message(&mut self, m: &Json, now: f64) -> Vec<Act> {
        if m["question"].is_object() {
            let q = m["question"].clone();
            if same(&q["n"], &json!(1)) { self.marks.clear(); }
            (self.q, self.verdict, self.result, self.answered, self.at, self.from) = (Some(q), None, None, false, 0, now);
        } else if m["verdict"].is_object() && self.q.is_some() {
            let v = (num(&m["verdict"]["right"], 0.0) as i64, num(&m["verdict"]["chosen"], 0.0) as i64);
            let n = self.n();
            if self.marks.len() < n { self.marks.resize(n, None); }
            self.marks[n - 1] = Some(v.0 == v.1);
            (self.verdict, self.answered) = (Some(v), true);
        } else if m["result"].is_object() { (self.result, self.q, self.at) = (Some(m["result"].clone()), None, 0); }
        else if is(&m["close"]) { (self.q, self.verdict, self.result) = (None, None, None); }
        vec![]
    }
    fn press(&mut self, k: Key, _now: f64) -> Vec<Act> {
        if let Some(r) = &self.result {
            match k { Key::Accept | Key::Back | Key::Close => return vec![Act::Post("leave", json!({}))], _ => {} }
            let n = list(&r["wrong"]).len().min(100);
            if let Some(by) = steps(k, n) { self.at = walk(self.at, n, by, |_| true); }
            return vec![];
        }
        // the last row leaves the test
        let n = self.answers().len();
        let Some(q) = &self.q else { return vec![] };
        if k == Key::Accept && self.at == n { return vec![Act::Post("leave", json!({}))]; }
        if k == Key::Accept && !self.answered { self.answered = true; return vec![Act::Post("answer", json!({"id": q["id"], "at": self.at + 1}))]; }
        if let Some(by) = steps(k, n + 1) { self.at = walk(self.at, n + 1, by, |_| true); }
        vec![]
    }
    fn reply(&mut self, route: &str, error: Option<String>, _now: f64) -> Vec<Act> { if route == "answer" && error.is_some() { self.answered = false; } vec![] }
    fn left(&self, now: f64) -> Option<Panel> {
        let mut p = self.words(now)?;
        if crate::canvas::on() { p.look = self.look(now); }
        Some(p)
    }
}
impl School {
    /// The tablet, as on PC.
    fn look(&self, now: f64) -> crate::canvas::Look {
        use crate::canvas::{lines, At, Pen, Rgba, WHITE};
        const R: f32 = 40.0 / 3.0;
        const GREEN: Rgba = (0x0f, 0x5f, 0x43, 255);
        const YELLOW: Rgba = (0xf6, 0xc3, 0x28, 255);
        const INK: Rgba = (0x1c, 0x21, 0x26, 255);
        const FINE: Rgba = (0x1f, 0x8a, 0x4c, 255);
        const BAD: Rgba = (0xc2, 0x35, 0x2b, 255);
        let mut d = Pen::new();
        let (w, h) = (72.0 * R, 50.0 * R);
        let (x, y) = (800.0 - w / 2.0, 450.0 - h / 2.0);
        d.to(0, 1);
        d.round(x - 6.0, y + 8.0, w + 12.0, h + 12.0, 40.0, (0, 0, 0, 80));
        d.round(x, y, w, h, 36.0, (0x4a, 0x50, 0x57, 255));
        d.round(x + 1.7, y + 1.7, w - 3.4, h - 3.4, 35.0, (0x1a, 0x1e, 0x21, 255));
        let (sx, sy, sw, sh) = (x + 1.75 * R, y + 1.75 * R, w - 3.5 * R, h - 3.5 * R);
        d.round(sx, sy, sw, sh, 16.0, (0xec, 0xef, 0xf0, 255));
        let hh = 5.0 * R;
        d.round(sx, sy, sw, 40.0, 16.0, GREEN);
        d.over();
        d.rect(sx, sy + 20.0, sw, hh - 20.0, GREEN);
        d.frame(sx + 8.0, sy + 5.0, sw - 16.0, hh - 10.0, 1.4, (255, 255, 255, 190));
        let mid = sy + hh / 2.0 + 1.0;
        let (words, count) = match (&self.result, &self.q) { (Some(r), _) => (&r["words"], &r["count"]), (_, Some(q)) => (&q["words"], &q["count"]), _ => return vec![] };
        let left = x + 4.0 * R;
        let mut foot = vec![("X".to_owned(), if self.result.is_some() { text(&words["done"], 40) } else { text(&words["answer_hint"], 30) })];
        if let Some(r) = &self.result {
            d.to(1, 2);
            d.text(sx + 23.0, mid, 28.0, 1, WHITE, At::Left, &text(&words["title"], 60), sw - 60.0);
            let wrong = list(&r["wrong"]);
            let good = is(&r["passed"]);
            let (bx, by, bw, bh) = (left, sy + hh + 2.0 * R, 22.0 * R, sh - hh - 4.0 * R);
            d.to(3, 4);
            d.round(bx, by, bw, bh, 13.0, if good { GREEN } else { BAD });
            d.frame(bx + 7.0, by + 7.0, bw - 14.0, bh - 14.0, 2.4, (255, 255, 255, 205));
            d.text(bx + bw / 2.0, by + bh / 2.0 - 26.0, 93.0, 1, WHITE, At::Mid, &format!("{:.0}/{:.0}", num(&r["right"], 0.0), num(&r["count"], 0.0)), bw - 20.0);
            for (i, l) in lines(&text(&words["verdict"], 120), 21.6, 0, 17.0 * R, 4).iter().enumerate() { d.text(bx + bw / 2.0, by + bh / 2.0 + 42.0 + i as f32 * 26.0, 21.6, 0, WHITE, At::Mid, l, bw - 20.0); }
            let (tx, tw) = (bx + bw + 2.5 * R, sx + sw - 2.25 * R - (bx + bw + 2.5 * R));
            let mut ty = by + 8.0;
            d.to(7, 5);
            for l in lines(&text(&words[if wrong.is_empty() { "perfect" } else { "review" }], 160), 30.0, 1, tw, 2) { d.text(tx, ty + 10.0, 30.0, 1, INK, At::Left, &l, tw); ty += 34.0; }
            ty += 12.0;
            let from = self.at.min(wrong.len().saturating_sub(1));
            for (k, q) in wrong.iter().enumerate().skip(from).take(6) {
                let (a, b) = (lines(&text(&q[0], 240), 18.5, 0, tw - 20.0, 3), lines(&text(&q[1], 240), 20.0, 1, tw - 20.0, 2));
                let hq = a.len() as f32 * 22.0 + b.len() as f32 * 24.0;
                if ty + hq > by + bh { break; }
                d.to(12 + (k - from) as u8 * 7, 7);
                d.rect(tx, ty, 4.2, hq, YELLOW);
                let mut yy = ty + 11.0;
                for l in &a { d.text(tx + 15.0, yy, 18.5, 0, (INK.0, INK.1, INK.2, 190), At::Left, l, tw); yy += 22.0; }
                for l in &b { d.text(tx + 15.0, yy, 20.0, 1, INK, At::Left, l, tw); yy += 24.0; }
                ty += hq + 12.0;
            }
            if wrong.len() > 1 { foot.push(("Up/Down".into(), format!("{}/{}", self.at + 1, wrong.len()))); }
        } else if let Some(q) = &self.q {
            d.to(1, 4);
            let lw = text(&words["leave"], 40);
            let on = self.at == self.answers().len();
            let k = crate::canvas::text_width(&lw, 16.6, 1) + 27.0;
            d.round(sx + sw - 23.0 - k, mid - 16.0, k, 32.0, 6.6, if on { WHITE } else { (255, 255, 255, 41) });
            d.text(sx + sw - 23.0 - k / 2.0, mid, 16.6, 1, if on { GREEN } else { WHITE }, At::Mid, &lw, k);
            let cw = d.text(sx + sw - 40.0 - k, mid, 21.6, 0, WHITE, At::Right, &text(&words["count"], 24), 200.0);
            d.text(sx + 23.0, mid, 28.0, 1, WHITE, At::Left, &text(&words["title"], 60), sw - 110.0 - k - cw);
            // the time left, in steps of a fiftieth: a slot is sent again for each
            let s = num(&q["seconds"], 30.0).max(1.0);
            let part = ((1.0 - (now - self.from) / s).clamp(0.0, 1.0) * 50.0).ceil() as f32 / 50.0;
            d.to(5, 1);
            d.rect(sx, sy + hh, sw, 6.6, (0xd3, 0xd8, 0xda, 255));
            d.rect(sx, sy + hh, sw * part, 6.6, YELLOW);
            let road = 5.5 * R;
            let (ay, ah) = (sy + hh + 6.6, sh - hh - 6.6 - road);
            let (cx, cy) = (left + 11.0 * R, ay + ah / 2.0);
            d.to(6, 4);
            let g = 11.0 * R * 0.98;
            let dia = |g: f32| [(cx, cy - g), (cx + g, cy), (cx, cy + g), (cx - g, cy)];
            d.poly(&dia(g), YELLOW); d.poly(&dia(g - 9.0), INK); d.poly(&dia(g - 15.0), YELLOW);
            d.sign(q["picture"].as_str().unwrap_or(""), cx, cy, 10.75 * R);
            let (tx, tw) = (left + 24.5 * R, sx + sw - 2.25 * R - (left + 24.5 * R));
            let ask = lines(&text(&q["text"], 300), 30.0, 1, tw, 4);
            let rows: Vec<Vec<String>> = self.answers().iter().map(|a| lines(&text(a, 200), 20.5, 0, tw - 72.0, 3)).collect();
            let high = |r: &Vec<String>| (r.len() as f32 * 24.0 + 17.0).max(4.25 * R);
            let all = ask.len() as f32 * 33.0 + 20.0 + rows.iter().map(|r| high(r) + 11.6).sum::<f32>();
            let mut yy = ay + ((ah - all) / 2.0).max(6.0);
            d.to(10, 10);
            for l in &ask { d.text(tx, yy + 16.0, 30.0, 1, INK, At::Left, l, tw); yy += 33.0; }
            yy += 20.0;
            for (i, r) in rows.iter().enumerate() {
                let (hr, n) = (high(r), i as i64 + 1);
                let (back, ink) = match self.verdict { Some((g, _)) if g == n => (FINE, WHITE), Some((_, c)) if c == n => (BAD, WHITE), _ => (WHITE, INK) };
                d.to(20 + i as u8 * 8, 8);
                if i == self.at { d.round(tx - 3.5, yy - 3.5, tw + 7.0, hr + 7.0, 11.0, YELLOW); }
                d.round(tx, yy, tw, hr, 8.3, (0xc6, 0xcc, 0xcf, 255));
                d.round(tx + 1.6, yy + 1.6, tw - 3.2, hr - 3.2, 7.0, back);
                d.round(tx + 10.0, yy + hr / 2.0 - 19.0, 38.0, 38.0, 6.6, if back == WHITE { GREEN } else { WHITE });
                d.text(tx + 29.0, yy + hr / 2.0, 21.6, 1, if back == WHITE { WHITE } else { back }, At::Mid, &((b'A' + i as u8) as char).to_string(), 30.0);
                for (j, l) in r.iter().enumerate() { d.text(tx + 63.0, yy + hr / 2.0 + (j as f32 - (r.len() as f32 - 1.0) / 2.0) * 24.0, 20.5, 0, ink, At::Left, l, tw - 66.0); }
                yy += hr + 11.6;
            }
            // the road of the questions, our car at this one
            let ry = sy + sh - road;
            d.to(60, 2);
            d.rect(sx, ry, sw, road - 16.0, (0x3b, 0x41, 0x47, 255));
            d.over();
            d.round(sx, ry + road - 40.0, sw, 40.0, 16.0, (0x3b, 0x41, 0x47, 255));
            d.rect(sx, ry, sw, 3.3, (255, 255, 255, 51));
            let n = num(count, 0.0).clamp(0.0, 40.0) as usize;
            let (rx, rw) = (sx + 30.0, sw - 60.0);
            let each = rw / n.max(1) as f32;
            for i in 0..n { d.rect(rx + i as f32 * each, ry + road / 2.0 - 3.3, each - 10.0, 6.6, match self.marks.get(i).copied().flatten() { Some(true) => (0x59, 0xd3, 0x8a, 255), Some(false) => (0xff, 0x7a, 0x6e, 255), None => (255, 255, 255, 230) }); }
            let bx = rx + (self.n() as f32 - 0.5) * each - 5.0;
            let by = ry + road / 2.0;
            d.round(bx - 40.0, by - 7.0, 80.0, 20.0, 9.0, YELLOW);
            d.poly(&[(bx - 24.0, by - 5.0), (bx - 14.0, by - 20.0), (bx + 12.0, by - 20.0), (bx + 26.0, by - 5.0)], YELLOW);
            d.poly(&[(bx - 17.0, by - 6.0), (bx - 10.5, by - 16.0), (bx + 10.0, by - 16.0), (bx + 19.0, by - 6.0)], INK);
            for q in [-22.0, 22.0] { d.round(bx + q - 9.0, by + 5.0, 18.0, 18.0, 9.0, INK); d.round(bx + q - 4.0, by + 10.0, 8.0, 8.0, 4.0, WHITE); }
        }
        foot.retain(|f| !f.1.is_empty());
        if !foot.is_empty() { d.to(64, 4); d.hints(800.0, 450.0 + h / 2.0 + 24.0, &foot, true); }
        d.done()
    }
    fn words(&self, now: f64) -> Option<Panel> {
        let mut d = Draw::new(COLS);
        if let Some(r) = &self.result {
            let (w, wrong) = (&r["words"], list(&r["wrong"]));
            d.title(&text(&w["title"], 60), &format!("{:.0}/{:.0}", num(&r["right"], 0.0), num(&r["count"], 0.0)));
            d.say(&text(&w["verdict"], 120), if is(&r["passed"]) { GOOD } else { RED }, 3);
            d.say(&text(&w[if wrong.is_empty() { "perfect" } else { "review" }], 160), HEAD, 1);
            if let Some(x) = wrong.get(self.at) { d.say(&text(&x[0], 240), TEXT, 3); d.say(&text(&x[1], 240), GOOD, 2); }
            if wrong.len() > 1 { d.say(&format!("Up/Down {}/{}", self.at + 1, wrong.len()), DIM, 1); }
            self.road(&mut d, &r["count"]);
            d.say(&format!("X {}", text(&w["done"], 40)), self_tone(is(&r["passed"])), 1);
            return d.done();
        }
        let q = self.q.as_ref()?;
        let w = &q["words"];
        d.title(&text(&w["title"], 60), &text(&w["count"], 24));
        let s = num(&q["seconds"], 30.0).max(1.0);
        let sign = SIGNS.iter().find(|s| Some(s.0) == q["picture"].as_str()).map_or("", |s| s.1);
        d.row(0, vec![(0, bar(1.0 - (now - self.from) / s, 15), VALUE), (20, if sign.is_empty() { String::new() } else { format!("({sign})") }, DIM)]);
        d.say(&text(&q["text"], 300), HEAD, 3);
        // the answer the cursor is on in full, the others on one line, so that all of them fit
        for (i, a) in self.answers().iter().enumerate() {
            let k = i as i64 + 1;
            let tone = match self.verdict { Some((r, _)) if r == k => GOOD, Some((_, c)) if c == k => RED, _ if self.answered => DIM, _ => TEXT };
            let t = format!("{} {}", b"ABCDE"[i] as char, text(a, 200));
            let on = i == self.at;
            for (j, l) in (if on { wrap(&t, COLS - 2, 2) } else { vec![cut(&t, COLS - 2)] }).into_iter().enumerate() { d.row(if on { 2 } else { 0 }, vec![(if j > 0 { 3 } else { 1 }, l, tone)]); }
        }
        d.row(if self.at == self.answers().len() { 2 } else { 0 }, vec![(1, cut(&text(&w["leave"], 40), 40), DIM)]);
        self.road(&mut d, &q["count"]);
        d.done()
    }
}
fn self_tone(good: bool) -> Tone { if good { GOOD } else { DIM } }

// ---------------------------------------------------------------- xel_chat

const CHAT_WORDS: &[(&str, &str)] = &[("ooc", "OOC"), ("server", "Server"), ("whisper_to", "To {name}:"), ("whisper_from", "From {name}:")];
struct Chat { w: Words, lines: Vec<(Json, f64)>, fade: f64, open: bool, command: bool, back: usize, typed: String, suggest: Vec<(String, String)>, at: usize }
impl Chat {
    fn new() -> Chat {
        Chat { w: Words { own: CHAT_WORDS.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), currency: String::new() }, lines: vec![], fade: 8.0, open: false, command: false, back: 0, typed: String::new(), suggest: vec![], at: 0 }
    }
    /// A line as the page writes it: its parts, the author's in their own colour.
    fn line(&self, m: &Json) -> Vec<(String, Tone)> {
        let words = text(&m["text"], 1000);
        let (author, to) = (text(&m["author"], 60), text(&m["to"], 60));
        let rgb = |v: &Json| { let c: Vec<u8> = list(v).iter().filter_map(Json::as_f64).map(|x| x.clamp(0.0, 255.0) as u8).collect(); if let [r, g, b] = c[..] { Some(readable(Tone::Rgb(r, g, b))) } else { None } };
        let own = rgb(&m["color"]);
        let name = own.unwrap_or(HEAD);
        let mut out = vec![];
        let tag = text(&m["tag"]["text"], 24);
        if !tag.is_empty() { out.push((format!("[{tag}] "), rgb(&m["tag"]["color"]).unwrap_or(ACCENT))); }
        let kind = m["kind"].as_str().unwrap_or("system");
        match kind {
            "say" => out.push((format!("{} ", self.w.t("ooc")), DIM)),
            "server" => out.push((format!("{} ", self.w.t("server")), WARN)),
            _ => {}
        }
        match kind {
            "me" => { if !author.is_empty() { out.push((format!("{author} "), name)); } out.push((words, ACCENT)); }
            "do" => { out.push((words, ACCENT)); if !author.is_empty() { out.push((format!(" ({author})"), DIM)); } }
            "whisper" => {
                if !to.is_empty() { out.push((format!("{} ", self.w.tv("whisper_to", &[("name", &to)])), name)); } else if !author.is_empty() { out.push((format!("{} ", self.w.tv("whisper_from", &[("name", &author)])), name)); }
                out.push((words, VALUE));
            }
            k => {
                if !author.is_empty() { out.push((format!("{author} "), name)); }
                out.push((words, if author.is_empty() { own.unwrap_or(if k == "system" { DIM } else { TEXT }) } else { TEXT }));
            }
        }
        out
    }
}
/// Coloured words broken into panel lines.
fn flow(parts: &[(String, Tone)], w: usize, most: usize) -> Vec<Vec<(usize, String, Tone)>> {
    let (mut rows, mut at) = (vec![vec![]], 0);
    for (t, tone) in parts {
        for word in plain(t).split_inclusive(' ') {
            for piece in word.as_bytes().chunks(w) {
                let piece = String::from_utf8_lossy(piece).into_owned();
                if at + piece.trim_end().len() > w { if rows.len() >= most { return rows; } rows.push(vec![]); at = 0; }
                let n = piece.len();
                match rows.last_mut().and_then(|r: &mut Vec<(usize, String, Tone)>| r.last_mut()) { Some(l) if l.2 == *tone => l.1.push_str(&piece), _ => rows.last_mut().unwrap().push((at, piece, *tone)) }
                at += n;
            }
        }
    }
    rows
}
impl Chat {
    /// The page's place and size: 33 and 196 of 1080 lines, 470 wide, every line on its own dark strip.
    fn look(&self, now: f64) -> crate::canvas::Look {
        use crate::canvas::{fit, text_width, tone, At, Pen, Rgba};
        const U: f32 = 900.0 / 1080.0;
        const X: f32 = 33.0 * U;
        const W: f32 = 470.0 * U;
        const F: f32 = 21.0 * U;
        const ROW: f32 = 25.2 * U;
        const BACK: Rgba = (18, 16, 26, 153);
        const PAPER: Rgba = (248, 246, 246, 242);
        const DARK: Rgba = (35, 35, 44, 255);
        const BAR: Rgba = (42, 43, 66, 230);
        type Run = (String, usize, Rgba);
        struct Line { marks: Vec<(String, Rgba, Rgba)>, rows: Vec<Vec<Run>>, high: f32, bar: bool }
        let lines_high = (if self.open { 584.0 - 46.0 - self.suggest.iter().take(6).map(|r| if r.1.is_empty() { 33.0 } else { 54.0 }).sum::<f32>() } else { 584.0 }) * U;
        let (mut all, mut used, mut slots): (Vec<Line>, f32, usize) = (vec![], 0.0, 0);
        for (m, at) in self.lines.iter().rev().skip(self.back) {
            if !self.open && now - at >= self.fade { break; }
            let kind = m["kind"].as_str().unwrap_or("system");
            let mut parts = self.line(m);
            let mut marks = vec![];
            if !text(&m["tag"]["text"], 24).is_empty() {
                let (t, c) = parts.remove(0);
                let c = tone(c);
                let light = c.0 as u32 * 3 + c.1 as u32 * 6 + c.2 as u32 > 1400;
                marks.push((t.trim().trim_matches(|c| c == '[' || c == ']').to_uppercase(), c, if light { DARK } else { (255, 255, 255, 255) }));
            }
            if kind == "say" { marks.push((parts.remove(0).0.trim().to_uppercase(), (255, 255, 255, 51), (255, 255, 255, 255))); }
            if kind == "server" { marks.push((parts.remove(0).0.trim().to_uppercase(), tone(ACCENT), DARK)); }
            let body = match kind { "say" => (255, 255, 255, 199), "me" => (0xf0, 0xad, 0xc9, 255), "do" => (0x94, 0xc8, 0xf5, 255), "whisper" => (0xc8, 0xaa, 0xf6, 255), "system" => (0xcd, 0xcc, 0xd4, 255), _ => (255, 255, 255, 255) };
            let (said, bare) = (if kind == "do" { 0 } else { parts.len() - 1 }, text(&m["author"], 60).is_empty());
            let wide = W - 18.0 * U;
            let mut x: f32 = marks.iter().map(|k| text_width(&k.0, F * 0.81, 1) + 24.0 * U).sum();
            let mut rows: Vec<Vec<Run>> = vec![vec![]];
            for (i, (t, c)) in parts.into_iter().enumerate() {
                let bold = usize::from(kind == "server" || (i != said && kind != "do"));
                let c = if i != said && kind != "do" { tone(c) } else if bare && i == said && m["color"].is_array() && !matches!(kind, "me" | "do" | "whisper") { tone(c) } else { body };
                for w in t.split_inclusive(' ') {
                    let k = text_width(w, F, bold);
                    if x + text_width(w.trim_end(), F, bold) > wide && x > 0.0 { rows.push(vec![]); x = 0.0; }
                    let w = if k > wide { fit(w, F, bold, wide) } else { w.to_owned() };
                    x += k.min(wide);
                    let last = rows.last_mut().unwrap();
                    if let Some(p) = last.last_mut().filter(|p| p.1 == bold && p.2 == c) { p.0.push_str(&w); } else { last.push((w, bold, c)); }
                }
            }
            rows.truncate(14);
            let bar = kind == "server";
            let high = rows.len() as f32 * ROW + if bar { 15.0 } else { 7.0 } * U;
            let k = rows.len() * 3;
            if !all.is_empty() && (used + high > lines_high || slots + k > if self.open { 45 } else { 66 }) { break; }
            used += high + 3.0 * U;
            slots += k;
            all.push(Line { marks, rows, high, bar });
        }
        let mut d = Pen::new();
        let (mut y, mut slot) = (196.0 * U, 0u8);
        for l in all.iter().rev() {
            let k = l.rows.len() as u8 * 3;
            d.to(slot, k);
            slot += k;
            let before: f32 = l.marks.iter().map(|k| text_width(&k.0, F * 0.81, 1) + 24.0 * U).sum();
            let w = l.rows.iter().enumerate().map(|(i, r)| r.iter().map(|p| text_width(&p.0, F, p.1)).sum::<f32>() + if i == 0 { before } else { 0.0 }).fold(0.0, f32::max);
            d.rect(X, y, if l.bar { W } else { (w + 18.0 * U).min(W) }, l.high, if l.bar { BAR } else { BACK });
            let mut mid = y + if l.bar { 7.0 } else { 3.0 } * U + ROW / 2.0;
            let mut x = X + 9.0 * U;
            for (t, back, ink) in &l.marks {
                let (w, h) = (text_width(t, F * 0.81, 1) + 17.0 * U, F * 0.81 * 1.3);
                d.poly(&[(x + 5.0 * U, mid - h / 2.0), (x + w, mid - h / 2.0), (x + w, mid + h / 2.0), (x, mid + h / 2.0)], *back);
                d.text(x + 10.0 * U, mid, F * 0.81, 1, *ink, At::Left, t, w);
                x += w + 7.0 * U;
            }
            for r in &l.rows {
                for (t, bold, c) in r { d.text(x, mid, F, *bold, *c, At::Left, t, W); x += text_width(t, F, *bold); }
                mid += ROW;
                x = X + 9.0 * U;
            }
            y += l.high + 3.0 * U;
        }
        if self.open {
            y += 4.0 * U;
            let size = F * 1.05;
            let mid = y + 21.0 * U;
            d.to(45, 3);
            d.rect(X, y, W, 42.0 * U, PAPER);
            let t = plain(&self.typed);
            let mut from = 0;
            while from < t.len() && text_width(t.get(from..).unwrap_or(""), size, 0) > W - 26.0 * U { from += 1; }
            let end = X + 12.0 * U;
            let end = if t.is_empty() {
                d.text(X + 18.0 * U, mid, size, 0, (0x6f, 0x6e, 0x78, 255), At::Left, self.w.own.get(if self.command { "placeholder_command" } else { "placeholder_chat" }).map_or("", |s| s), W - 30.0 * U);
                end
            } else { end + d.text(end, mid, size, 0, DARK, At::Left, t.get(from..).unwrap_or(""), W) };
            d.rect(end, mid - 12.0 * U, 2.0 * U, 24.0 * U, DARK);
            y += 45.0 * U;
            for (i, (a, h)) in self.suggest.iter().take(6).enumerate() {
                d.to(48 + i as u8 * 3, 3);
                let on = i + 1 == self.at;
                let high = if h.is_empty() { 33.0 } else { 54.0 } * U;
                d.rect(X, y, W, high, if on { PAPER } else { BAR });
                let ink: Rgba = if on { DARK } else { (255, 255, 255, 255) };
                let (name, usage) = a.split_once(' ').unwrap_or((a, ""));
                let k = d.text(X + 12.0 * U, y + 16.0 * U, F, 1, ink, At::Left, name, W * 0.6);
                d.text(X + 17.0 * U + k, y + 16.0 * U, F, 0, (ink.0, ink.1, ink.2, 184), At::Left, usage, W - k - 34.0 * U);
                d.text(X + 12.0 * U, y + 38.0 * U, F * 0.84, 0, (ink.0, ink.1, ink.2, 217), At::Left, h, W - 24.0 * U);
                y += high;
            }
        }
        d.done()
    }
    fn words(&self, now: f64) -> Option<Panel> {
        let mut d = Draw::new(COLS);
        let room = if self.open { 11 - self.suggest.len().min(4) } else { 10 };
        let mut rows = vec![];
        for (m, at) in self.lines.iter().rev().skip(self.back) {
            if !self.open && now - at >= self.fade { break; }
            let l = flow(&self.line(m), COLS - 1, room);
            if rows.len() + l.len() > room && !rows.is_empty() { break; }
            rows.splice(0..0, l);
        }
        for r in rows { d.row(0, r); }
        if self.open {
            for (i, (a, h)) in self.suggest.iter().take(4).enumerate() { d.pair(0, 1, a, if i + 1 == self.at { ACCENT } else { TEXT }, h, DIM); }
            let t = plain(&self.typed);
            let from = t.len().saturating_sub(COLS - 3);
            d.row(2, vec![(1, if t.is_empty() { self.w.own.get(if self.command { "placeholder_command" } else { "placeholder_chat" }).map(|p| cut(p, COLS - 3)).unwrap_or_default() } else { String::new() }, DIM), (1, if t.is_empty() { String::new() } else { format!("{}_", &t[from..]) }, VALUE)]);
        }
        if d.p.rows.is_empty() { None } else { d.done() }
    }
}
impl Page for Chat {
    fn needs(&self) -> &'static [&'static str] { &["ready"] }
    fn message(&mut self, m: &Json, now: f64) -> Vec<Act> {
        match m["action"].as_str().unwrap_or("") {
            "init" => {
                for (k, v) in m["locale"].as_object().into_iter().flatten().take(64) { if k.len() <= 64 { if let Some(v) = v.as_str() { self.w.own.insert(k.clone(), v.chars().take(200).collect()); } } }
                self.fade = num(&m["fadeSeconds"], 8.0).clamp(1.0, 600.0);
            }
            "line" => { self.lines.push((m.clone(), now)); if self.lines.len() > 100 { self.lines.remove(0); } if self.open && self.back > 0 { self.back += 1; } }
            "open" => {
                (self.open, self.command) = (is(&m["open"]), is(&m["command"]));
                (self.back, self.typed) = (0, String::new());
                self.suggest.clear();
                // closed, the lines stay their time again
                if !self.open { let f = self.fade; for l in &mut self.lines { l.1 = l.1.max(now - f); } }
            }
            "typing" => self.typed = text(&m["text"], 400),
            "suggest" => { self.suggest = list(&m["items"]).iter().take(6).map(|i| (format!("{} {}", text(&i["name"], 40), text(&i["usage"], 60)), text(&i["help"], 120))).collect(); self.at = num(&m["at"], 0.0).clamp(0.0, 6.0) as usize; }
            "scroll" => if self.open { self.back = (self.back as f64 + num(&m["by"], 0.0).clamp(-100.0, 100.0)).clamp(0.0, self.lines.len().saturating_sub(1) as f64) as usize; },
            "clear" => { self.lines.clear(); self.back = 0; }
            _ => {}
        }
        vec![]
    }
    fn press(&mut self, _k: Key, _now: f64) -> Vec<Act> { vec![] }
    fn left(&self, now: f64) -> Option<Panel> {
        let mut p = self.words(now)?;
        if crate::canvas::on() { p.look = self.look(now); }
        Some(p)
    }
    fn quiet(&self) -> bool { !self.open }
    fn script_types(&self) -> bool { true }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn core() -> Core { Core::new(&crate::keymap::defaults()) }
    pub fn shown(p: Option<Panel>) -> String {
        p.map(|p| p.rows.iter().map(|r| { let mut l = String::new(); for (c, t, _) in &r.spans { while l.len() < *c as usize { l.push(' '); } l.push_str(t); } format!("{}{}", if r.band == 2 { ">" } else { " " }, l.trim_end()) }).collect::<Vec<_>>().join("\n")).unwrap_or_default()
    }
    /// Presses, and what they ask for.
    fn go(p: &mut dyn Page, now: f64, keys: &[Key]) -> Vec<Act> { keys.iter().flat_map(|k| p.press(*k, now)).collect() }
    use Key::*;

    #[test]
    fn money_dates_and_words() {
        let mut w = Words { own: BTreeMap::new(), currency: "$".into() };
        assert_eq!((w.money(334580.4), w.money(-1200.0), w.money(0.0)), ("$334,580".into(), "-$1,200".into(), "$0".into()));
        assert_eq!((w.weight(250.0), w.weight(1530.0), w.weight(2000.0)), ("250 g".into(), "1.53 kg".into(), "2 kg".into()));
        assert_eq!((w.date(&json!("1990-05-17")), w.date(&json!(1766016000)), w.date(&json!(1766016000000i64)), w.date(&json!("2025-12-18 10:00:00"))), ("05/17/1990".into(), "12/18/2025".into(), "12/18/2025".into(), "12/18/2025".into()));
        assert_eq!(w.date(&json!("soon")), "soon");
        assert_eq!(w.tv("characters_count", &[("used", "{max}"), ("max", "3")]), "{max} of 3");
        w.own.insert("locale_code".into(), "fr-FR".into());
        assert_eq!((w.count(12345.5), w.date(&json!("1990-05-17"))), ("12 345,5".into(), "17/05/1990".into()));
        assert_eq!((civil(0), civil(-1), civil(19_782)), ((1970, 1, 1), (1969, 12, 31), (2024, 2, 29)));
    }

    #[test]
    fn items_have_the_pages_kinds() {
        for (n, k) in [("water", "drink"), ("bread", "food"), ("phone", "gear"), ("id_card", "other"), ("steak", "other"), ("iced_tea", "drink"), ("teapot", "other"), ("cricket_bat", "weapon"), ("battery", "other"), ("fishing_rod", "gear"), ("hammer", "weapon"), ("bandage", "care"), ("", "other")] { assert_eq!(kind_of(n), k, "{n}"); }
    }

    #[test]
    fn keys_are_named_as_on_the_pad() {
        let m = crate::keymap::defaults();
        assert_eq!((key_label(&m, "E"), key_label(&m, "RB \u{2193}"), key_label(&m, "\u{2192}"), key_chord(&m, "x")), ("L1+X".into(), "R1+Down".into(), "Right".into(), "R1+X".into()));
        assert_eq!(key_label(&m, "<odd>"), "<odd>");
    }

    #[test]
    fn a_menu_held_and_one_walked_with() {
        let mut c = core();
        let items = json!([{"label": "Shut", "disabled": true}, {"label": "Water", "right": "$5", "description": "Cold"}, {"label": "Bread"}]);
        c.message(&json!({"action": "menu", "open": true, "id": "a", "title": "Shop", "back": true, "items": items}), 0.0);
        let s = shown(c.left(0.0));
        assert!(s.contains("Shop") && s.contains("2 of 3") && s.contains(">") && s.contains("$5") && s.contains("Cold") && s.contains("O Back"), "{s}");
        assert_eq!(go(&mut c, 0.0, &[Down, Down]), vec![]); // round, past the shut one
        assert_eq!(go(&mut c, 0.0, &[Accept, Accept]), vec![Act::Post("menuSelect", json!({"id": "a", "index": 2}))], "answered once");
        c.reply("menuSelect", None, 0.0);
        c.tick(1.0);
        assert!(c.left(1.0).is_some());
        c.tick(2.0);
        assert!(c.left(2.0).is_none(), "nobody closed it");
        c.message(&json!({"action": "menu", "open": true, "id": "b", "at": 3, "items": items}), 3.0);
        assert_eq!(go(&mut c, 3.0, &[Accept]), vec![Act::Post("menuSelect", json!({"id": "b", "index": 3}))]);
        c.reply("menuSelect", Some("".into()), 3.0);
        assert!(shown(c.left(3.0)).contains("That didn't work"));
        // one that leaves the player free: the script hands the keys over
        assert_eq!(c.message(&json!({"action": "typed", "free": true, "keys": ["up", "accept", "nope", 4]}), 3.0), vec![Act::Post("menuSelect", json!({"id": "b", "index": 2}))]);
        c.message(&json!({"action": "menu", "open": false, "id": "other"}), 3.0);
        assert!(c.left(3.0).is_some());
        c.reply("menuSelect", Some("x".into()), 3.0);
        assert_eq!(go(&mut c, 3.0, &[Back]), vec![Act::Post("menuClose", json!({"id": "b"}))]);
        assert!(c.left(3.0).is_none());
        c.message(&json!({"action": "menu", "open": true, "id": "c", "items": {}}), 3.0);
        assert!(shown(c.left(3.0)).contains("Nothing to choose here") && go(&mut c, 3.0, &[Accept, Up, PageDown]).is_empty());
    }

    #[test]
    fn a_form_checks_as_the_page_does() {
        let mut c = core();
        c.message(&json!({"action": "dialog", "open": true, "id": 7, "title": "Transfer", "fields": [
            {"name": "amount", "label": "Amount", "type": "number", "required": true, "min": 1, "max": 5000},
            {"name": "note", "label": "Note", "type": "text", "max": 5},
            {"name": "to", "label": "To", "type": "select", "required": true, "options": [{"value": 1, "label": "A"}, {"value": 2, "label": "B"}, {"value": 3, "label": "C"}, {"value": 4, "label": "D"}]},
            {"name": "sure", "label": "Sure", "type": "check", "required": true}]}), 0.0);
        assert_eq!(go(&mut c, 0.0, &[End, Up, Accept]), vec![]);
        assert!(shown(c.left(0.0)).contains("Fill this in."), "{}", shown(c.left(0.0)));
        assert_eq!(go(&mut c, 0.0, &[Accept]), vec![Act::Type]);
        c.typed("9000", 0.0);
        go(&mut c, 0.0, &[Up, Up, Accept]);
        assert!(shown(c.left(0.0)).contains("Enter 5,000 or less."), "{}", shown(c.left(0.0)));
        c.typed("12,5", 0.0);
        go(&mut c, 0.0, &[Down]); c.typed("too long for it", 0.0);
        go(&mut c, 0.0, &[Down, Accept]);
        assert!(shown(c.left(0.0)).contains("1 of 4"));
        go(&mut c, 0.0, &[Down, Down, Accept, Down, Accept]);
        assert_eq!(go(&mut c, 0.0, &[Down, Accept]), vec![Act::Post("dialogSubmit", json!({"id": 7, "values": {"amount": 12.5, "note": "too l", "to": 3, "sure": true}}))]);
        c.message(&json!({"action": "dialog", "open": true, "id": 8, "title": "Sell?", "text": "Really?"}), 1.0);
        let s = shown(c.left(1.0));
        assert!(s.contains("Yes") && s.contains("No"), "{s}");
        assert_eq!(go(&mut c, 1.0, &[Accept]), vec![Act::Post("dialogSubmit", json!({"id": 8, "values": {}}))]);
        c.message(&json!({"action": "dialog", "open": true, "id": 9, "title": "Sell?"}), 1.0);
        assert_eq!(go(&mut c, 1.0, &[Back, Back]), vec![Act::Post("dialogClose", json!({"id": 9}))]);
    }

    fn pockets(open: bool) -> Json {
        json!({"action": "inventory", "open": open, "nearby": [{"id": 4, "name": "Ann"}],
            "player": {"id": "p", "label": "Pockets", "slots": 10, "weight": 1500, "maxWeight": 30000, "items": [
                {"slot": 2, "name": "water", "label": "Water", "count": 5, "weight": 100, "usable": true, "kind": "drink", "description": "Cold"}, {"slot": 4, "name": "gun", "label": "Pistol", "count": 1, "weight": 1000, "drawn": true, "kind": "weapon", "metadata": {"serial": "AB12", "secret": "x"}}]},
            "other": {"id": "trunk", "label": "Trunk", "slots": 3, "weight": 0, "maxWeight": 50000, "items": [{"slot": 1, "name": "water", "label": "Water", "count": 2, "weight": 100}]}})
    }
    #[test]
    fn the_inventory_does_all_the_page_does() {
        let mut c = core();
        c.message(&pockets(true), 0.0);
        let s = shown(c.left(0.0));
        assert!(s.contains("Pockets") && s.contains("1.5 kg of 30 kg") && s.contains("Water") && s.contains("x5") && s.contains("Out x1"), "{s}");
        assert_eq!(go(&mut c, 0.0, &[Tertiary, Tertiary]), vec![Act::Post("inventoryUse", json!({"slot": 2}))], "one at a time");
        c.reply("inventoryUse", None, 0.0);
        // use, give, destroy, put in, move, split, close
        assert_eq!(go(&mut c, 0.0, &[Accept, Accept]), vec![Act::Post("inventoryUse", json!({"slot": 2}))]);
        c.reply("inventoryUse", None, 0.0);
        assert_eq!(go(&mut c, 0.0, &[Accept, Down, Accept, Right, Right, Down, Down, Accept]), vec![Act::Post("inventoryGive", json!({"slot": 2, "count": 3, "target": 4}))]);
        c.reply("inventoryGive", None, 0.0);
        assert_eq!(go(&mut c, 0.0, &[Accept, Down, Down, Accept, Left, Down, Down, Accept]), vec![Act::Post("inventoryDestroy", json!({"slot": 2, "count": 4}))]);
        c.reply("inventoryDestroy", Some(String::new()), 0.0);
        assert!(shown(c.left(0.0)).contains("That didn't work"));
        go(&mut c, 0.0, &[Back]);
        assert_eq!(go(&mut c, 0.0, &[Down, Down, Down, Accept]), vec![Act::Post("inventoryMove", json!({"from": "player", "fromSlot": 2, "to": "other", "toSlot": 1, "count": 5}))], "on the same thing");
        c.reply("inventoryMove", None, 0.0);
        // split off two of five into the first free slot, typed
        go(&mut c, 0.0, &[Accept, Down, Down, Down, Down, Down, Accept]);
        assert_eq!(go(&mut c, 0.0, &[Accept]), vec![Act::Type]);
        c.typed("99", 0.0);
        assert!(shown(c.left(0.0)).contains("Split off 4"));
        assert_eq!(go(&mut c, 0.0, &[Down, Down, Accept]), vec![Act::Post("inventoryMove", json!({"from": "player", "fromSlot": 2, "to": "player", "toSlot": 1, "count": 4}))]);
        c.reply("inventoryMove", None, 0.0);
        c.message(&pockets(true), 0.0);
        // carried to a chosen slot of the trunk
        assert_eq!(c.inv.as_ref().unwrap().slot, 2, "the nearest thing left");
        go(&mut c, 0.0, &[Down]);
        let s = shown(c.left(0.0));
        assert!(s.contains("Weapon") && !s.contains("secret"), "{s}");
        go(&mut c, 0.0, &[Accept]);
        assert!(shown(c.left(0.0)).contains("AB12"));
        go(&mut c, 0.0, &[Back]);
        assert_eq!(go(&mut c, 0.0, &[Secondary, Right, Accept]), vec![Act::Post("inventoryMove", json!({"from": "player", "fromSlot": 4, "to": "other", "toSlot": 3, "count": 1}))]);
        c.reply("inventoryMove", None, 0.0);
        assert_eq!(go(&mut c, 0.0, &[Back, Back]), vec![Act::Post("inventoryClose", json!({}))]);
        assert!(c.left(0.0).is_none());
    }

    /// Writes what the pages look like, for view.py: `CANVAS_OUT=dir cargo test looks -- --ignored`
    #[test]
    #[ignore]
    fn looks() {
        let out = std::env::var("CANVAS_OUT").unwrap();
        let save = |n: &str, l: Vec<(u8, Vec<u8>)>| { let t: String = l.iter().map(|(s, b)| format!("{s} {}\n", b.iter().map(|x| format!("{x:02x}")).collect::<String>())).collect(); std::fs::write(format!("{out}/{n}.hex"), t).unwrap(); eprintln!("{n}: {} slots, {} bytes", l.len(), l.iter().map(|x| x.1.len()).sum::<usize>()); };
        crate::canvas::set_on(true);
        let mut c = core();
        c.message(&people(3, json!([])), 0.0);
        save("chars", c.left(9.0).unwrap().look);
        let mut c = core();
        c.message(&json!({"action": "menu", "open": true, "id": "m", "title": "Garage", "subtitle": "Bayside, level 2. Bring it back in one piece, or it costs you.", "back": true, "items": [{"label": "Vapid Dominator", "right": "Ready", "about": "Fuel 80 %, body 95 %"}, {"label": "Karin Sultan", "right": "Out"}, {"label": "Impounded", "right": "$500", "disabled": true}]}), 0.0);
        save("menu", c.left(9.0).unwrap().look);
        let mut c = core();
        c.message(&pockets(true), 0.0);
        save("inv", c.left(9.0).unwrap().look);
        let mut c = core();
        c.message(&json!({"action": "hud", "visible": true, "peek": true, "cash": 3570, "bank": 1100, "dirty": 20, "job": "Paramedic", "onDuty": false, "id": 1, "hunger": 80, "thirst": 18}), 0.0);
        c.message(&json!({"action": "drive", "open": true, "kind": "car", "speed": 87, "rpm": 0.6, "gear": 3, "fuel": 12, "body": 60, "headlights": true, "belt": false}), 0.0);
        c.message(&json!({"action": "prompt", "visible": true, "key": "E", "text": "Driving school"}), 0.0);
        c.message(&json!({"action": "progress", "open": true, "id": 1, "label": "Repairing", "ms": 4000, "canCancel": true}), 0.0);
        save("hud", c.right(2.0).unwrap().look);
        let mut c = core();
        c.message(&json!({"action": "dialog", "open": true, "id": 7, "title": "Transfer", "fields": [{"name": "to", "type": "number", "label": "Account"}, {"name": "sum", "type": "number", "label": "Amount", "value": 250}, {"name": "note", "type": "text", "label": "Note"}]}), 0.0);
        if let Some(p) = c.left(9.0) { save("form", p.look); }
        let mut c = core();
        c.message(&json!({"action": "death", "visible": true, "seconds": 65, "fee": 500, "canRespawn": true, "key": "E"}), 0.0);
        save("death", c.left(9.0).unwrap().look);
        c.message(&json!({"action": "death", "visible": true, "seconds": 0, "fee": 500, "canRespawn": true, "key": "E"}), 10.0);
        save("death2", c.left(19.0).unwrap().look);
        let mut p = Papers::default();
        p.message(&json!({"mine": true, "hints": [["esc", "Put it back"], ["arrows", "The next one"]], "card": {"sign": "Ann Lee", "papers": [{"kind": "id", "title": "Identity card", "issuer": "State of Leonida", "code": "LEO-4471-0093", "fields": [["Name", "Ann Maria O'Neil"], ["Date of birth", "05/17/1990"], ["Sex", "Female"], ["Nationality", "Dutch"], ["Number", "C0482"]]}, {"kind": "driver", "title": "Driver licence", "fields": []}, {"kind": "weapon", "title": "Weapon licence", "fields": []}]}}), 0.0);
        save("id", p.left(0.0).unwrap().look);
        let words = json!({"title": "Theory test", "count": "Question 3 of 10", "leave": "Leave", "answer_hint": "Answer", "review": "Look at these again", "perfect": "No mistakes", "verdict": "Passed. The practical test is next.", "done": "Done"});
        let mut t = School::default();
        t.marks = vec![Some(true), Some(false)];
        t.message(&json!({"question": {"id": 1, "n": 3, "count": 10, "seconds": 30, "picture": "stop", "text": "What do you do at this sign when the road is empty?", "answers": ["Stop fully, look, then go", "Slow down and roll through", "Sound the horn and keep your speed, since nobody else is there to be in your way"], "words": words}}), 0.0);
        save("school", t.left(8.0).unwrap().look);
        t.message(&json!({"verdict": {"right": 1, "chosen": 2}}), 9.0);
        save("verdict", t.left(9.0).unwrap().look);
        t.message(&json!({"result": {"passed": true, "right": 8, "count": 10, "words": words, "wrong": [["What do you do at this sign when the road is empty?", "Stop fully, look, then go"], ["How fast may you drive in town?", "50 km/h"]]}}), 10.0);
        save("result", t.left(10.0).unwrap().look);
        let mut h = Chat::new();
        h.fade = 8.0;
        h.message(&json!({"action": "open", "open": true, "command": true}), 0.0);
        for l in [json!({"action": "line", "kind": "say", "author": "Ann Lee", "text": "Anyone near the garage? My car ran out of fuel again and the tow truck is nowhere to be seen", "color": [120, 200, 255]}), json!({"action": "line", "kind": "me", "author": "Ann Lee", "text": "kicks the tyre"}), json!({"action": "line", "kind": "server", "text": "Restart in ten minutes"}), json!({"action": "line", "kind": "whisper", "author": "Bob", "text": "on my way"})] { h.message(&l, 0.0); }
        h.message(&json!({"action": "typing", "text": "/he"}), 0.0);
        h.message(&json!({"action": "suggest", "at": 1, "items": [{"name": "/help", "usage": "[command]", "help": "Lists the commands"}, {"name": "/heal", "usage": "", "help": "Heals you"}]}), 0.0);
        save("chat", h.left(1.0).unwrap().look);
        crate::canvas::set_on(false);
    }
    fn people(n: usize, models: Json) -> Json {
        let l: Vec<Json> = (0..n).map(|i| json!({"citizenid": format!("C{i}"), "fullname": format!("Person {i}"), "dob": "1990-05-17", "sex": "m", "job": "Police", "cash": 5, "bank": 1000, "lastPlayed": 0, "model": "aabb", "preset": "0011aabb"})).collect();
        json!({"action": "characters", "open": true, "max": 3, "canDelete": true, "list": l, "models": models})
    }
    #[test]
    fn choosing_and_deleting_a_character() {
        let mut c = core();
        assert_eq!(c.message(&people(2, json!({})), 0.0), vec![Act::Post("characterLook", json!({"model": "aabb", "preset": "0011aabb"}))]);
        let s = shown(c.left(0.0));
        assert!(s.contains("2 of 3") && s.contains("New character") && s.contains("05/17/1990 Male") && s.contains("Bank $1,000") && s.contains("Never"), "{s}");
        assert_eq!(go(&mut c, 0.0, &[Back]), vec![], "no way out");
        assert_eq!(go(&mut c, 0.0, &[Down]).len(), 1, "shown as they go");
        c.message(&json!({"action": "characterState", "ready": false, "wait": 3}), 0.0);
        assert!(shown(c.left(0.0)).contains("Getting your character ready: 3 s") && go(&mut c, 0.0, &[Accept]).is_empty());
        assert!(go(&mut c, 0.0, &[Up]).is_empty(), "locked");
        c.message(&json!({"action": "characterState", "ready": true, "wait": 0}), 0.0);
        assert_eq!(go(&mut c, 0.0, &[Down, Accept, Accept]), vec![Act::Post("characterSelect", json!({"citizenid": "C1"}))]);
        c.message(&json!({"action": "charactersError", "text": "No."}), 0.0);
        assert!(shown(c.left(0.0)).contains("No."));
        assert_eq!(go(&mut c, 0.0, &[Secondary, Accept, Secondary, Down, Accept]), vec![Act::Post("characterDelete", json!({"citizenid": "C1"}))]);
        c.tick(30.0);
        assert!(shown(c.left(30.0)).contains("didn't answer"));
        c.message(&json!({"action": "loading", "on": true, "clear": false}), 30.0);
        assert!(shown(c.left(30.0)).contains("Entering the city...") && go(&mut c, 30.0, &[Accept]).is_empty());
        c.tick(95.0);
        assert!(shown(c.left(95.0)).contains("Person 1"));
        let shop = json!({"action": "menu", "open": true, "id": "z", "items": [{"label": "a"}]});
        assert_eq!(c.message(&shop, 94.0), vec![Act::Post("menuClose", json!({"id": "z"}))], "nobody is there to ask");
        c.message(&json!({"action": "characters", "open": false}), 95.0);
        assert!(c.left(95.0).is_none());
    }
    #[test]
    fn making_a_character() {
        let mut c = core();
        let models = json!({"m": [{"id": "casual", "label": "Casual", "model": "aa"}, {"id": "smart", "label": "Smart", "model": "ab"}], "f": [{"id": "f1", "label": "F", "model": "ac"}]});
        assert_eq!(c.message(&people(0, models.clone()), 0.0), vec![Act::Post("characterLook", json!({"model": "aa"}))]);
        let create = [End, Up, Accept];
        assert!(go(&mut c, 0.0, &create).is_empty() && shown(c.left(0.0)).contains("Enter a first name."));
        assert_eq!(go(&mut c, 0.0, &[Accept]), vec![Act::Type]);
        for t in ["  Ann   Lee ", "O'Neil", "2", "30", "1990", "Dutch"] { if t == "Dutch" { go(&mut c, 0.0, &[Down]); } c.typed(t, 0.0); }
        assert!(go(&mut c, 0.0, &create).is_empty() && shown(c.left(0.0)).contains("real date"), "{}", shown(c.left(0.0)));
        c.typed("12", 0.0);
        c.message(&people(0, models), 0.0); // a refresh keeps the form
        let acts = c.message(&json!({"action": "characterState", "ready": true, "outfits": true}), 0.0);
        assert_eq!(acts, vec![Act::Post("characterLook", json!({"model": "aa", "roll": 1}))]);
        c.message(&json!({"action": "characterState", "ready": true, "outfits": true, "read": {"roll": 1, "preset": "deadbeef"}}), 0.0);
        assert!(shown(c.left(0.0)).contains("Person 1") || { go(&mut c, 0.0, &[End]); shown(c.left(0.0)).contains("Person 1") }, "{}", shown(c.left(0.0)));
        assert_eq!(go(&mut c, 0.0, &create), vec![Act::Post("characterCreate", json!({"firstname": "Ann Lee", "lastname": "O'Neil", "dob": "1990-12-30", "sex": "m", "nationality": "Dutch", "model": "casual", "preset": "deadbeef"}))].into_iter().filter(|_| true).collect::<Vec<_>>());
        c.message(&json!({"action": "charactersError", "text": "Taken"}), 0.0);
        assert!(shown(c.left(0.0)).contains("Taken"));
    }

    #[test]
    fn the_hud_shows_news_and_needs() {
        let mut c = core();
        c.message(&json!({"action": "init", "currency": "$", "keys": {"interact": "e", "cancel": "x"}, "hudMode": "auto", "theme": {"accent": "#00ff88"}, "drive": {"unit": "mph"}}), 0.0);
        c.message(&json!({"action": "hud", "visible": true, "cash": 100, "bank": 5000, "job": "Police", "onDuty": true, "hunger": 80, "thirst": 80, "id": 3}), 0.0);
        assert_eq!(shown(c.right(0.0)), "", "nothing new, nothing low");
        c.message(&json!({"action": "hud", "cash": 350}), 1.0);
        let s = shown(c.right(1.0));
        assert!(s.contains("+$250") && s.contains("$350") && !s.contains("Bank"), "{s}");
        c.tick(8.0);
        assert_eq!(shown(c.right(8.0)), "");
        c.message(&json!({"action": "hud", "thirst": 20}), 8.0);
        assert!(shown(c.right(8.0)).contains("Thirst") && !shown(c.right(8.0)).contains("Hunger"));
        c.message(&json!({"action": "hud", "peek": true}), 8.0);
        let s = shown(c.right(8.0));
        assert!(s.contains("$5,000") && s.contains("Police") && s.contains("ID 3"), "{s}");
        c.message(&json!({"action": "hud", "peek": false}), 8.0);
        c.message(&json!({"action": "drive", "open": true, "speed": 100, "fuel": 10, "gear": 3, "belt": false, "indicators": "left"}), 8.0);
        c.message(&json!({"action": "prompt", "visible": true, "text": "Open the shop"}), 8.0);
        c.message(&json!({"action": "progress", "open": true, "id": 1, "label": "Eating", "ms": 4000, "cancel": true}), 8.0);
        let s = shown(c.right(10.0));
        for w in ["62 mph", "Fuel", "no belt", "<", "L1+X Open the shop", "Eating", "[#######.......]", "R1+X Cancel"] { assert!(s.contains(w), "{w}: {s}"); }
        c.tick(13.0);
        assert!(!shown(c.right(13.0)).contains("Eating"));
        assert!(c.right(10.0).unwrap().rows.len() <= 12);
    }
    #[test]
    fn notes_wait_their_turn() {
        let mut c = core();
        let n = |t: &str| json!({"action": "notify", "type": "error", "title": "Shop", "text": t, "ms": 2000});
        let got: usize = ["a", "a", "b", "c", "d"].iter().map(|t| c.message(&n(t), 0.0).len()).sum();
        assert_eq!(got, 3);
        assert_eq!(c.tick(1.0), vec![]);
        assert_eq!(c.tick(2.5), vec![Act::Notify("! Shop: d".into(), 2000)]);
        assert_eq!(c.message(&json!({"action": "items", "list": [{"name": "water", "label": "Water", "by": 2}, {"name": "x", "by": -1}, {"by": 0}]}), 3.0), vec![Act::Notify("+2 Water".into(), 3200), Act::Notify("-1 x".into(), 3200)]);
    }
    #[test]
    fn down_and_back_up() {
        let mut c = core();
        c.message(&json!({"action": "init", "keys": {"interact": "e"}}), 0.0);
        c.message(&json!({"action": "death", "visible": true, "seconds": 65, "fee": 500, "canRespawn": true, "key": "\u{2192}"}), 0.0);
        let s = shown(c.left(0.0));
        assert!(s.contains("You are down") && s.contains("1:05") && !s.contains("hospital for"), "{s}");
        assert!(shown(c.left(65.0)).contains("L1+X  Go to the hospital for $500"));
        assert_eq!(go(&mut c, 65.0, &[Accept, Accept]), vec![Act::Post("respawn", json!({}))]);
        c.message(&json!({"action": "death", "visible": false}), 70.0);
        assert!(c.left(70.0).is_none());
    }

    #[test]
    fn papers_and_the_theory_test() {
        let mut p = Papers::default();
        let card = json!({"name": "Ann", "sign": "Ann", "papers": [{"title": "Identity card", "issuer": "State", "fields": [["Name", "Ann Lee"]], "code": "C1"}, {"title": "Licence", "fields": []}]});
        p.message(&json!({"card": card, "mine": true, "hints": [["←→", "Turn"], ["Esc", "Put away"]]}), 0.0);
        let s = shown(p.left(0.0));
        assert!(s.contains("Identity card") && s.contains("1/2") && s.contains("Ann Lee") && s.contains("Left/Right Turn O Put away"), "{s}");
        p.press(Right, 0.0);
        assert!(shown(p.left(0.0)).contains("Licence"));
        assert_eq!(p.press(Back, 0.0), vec![Act::Post("close", json!({}))]);
        p.message(&json!({"card": card, "mine": false}), 0.0);
        assert_eq!(p.press(Back, 0.0), vec![], "someone else's");
        p.message(&json!({"card": false}), 0.0);
        assert!(p.left(0.0).is_none());

        let mut s = School::default();
        s.message(&json!({"question": {"id": "q1", "n": 1, "count": 3, "seconds": 20, "picture": "light", "text": "The light turns yellow?", "answers": ["You stop", "You speed up"], "words": {"title": "Theory", "count": "1 of 3", "leave": "Leave"}}}), 0.0);
        let t = shown(s.left(10.0));
        assert!(t.contains("traffic light") && t.contains("A You stop") && t.contains("B You speed up") && t.contains("Leave"), "{t}");
        assert_eq!(go(&mut s, 0.0, &[Down, Accept, Accept]), vec![Act::Post("answer", json!({"id": "q1", "at": 2}))]);
        s.message(&json!({"verdict": {"right": 1, "chosen": 2}}), 0.0);
        assert!(shown(s.left(0.0)).contains("x.."));
        assert_eq!(go(&mut s, 0.0, &[Down, Accept]), vec![Act::Post("leave", json!({}))]);
        s.message(&json!({"result": {"passed": false, "right": 2, "count": 3, "wrong": [["The light?", "You stop"]], "words": {"title": "Theory", "verdict": "Failed", "review": "Look at these", "done": "Done"}}}), 0.0);
        let t = shown(s.left(0.0));
        assert!(t.contains("2/3") && t.contains("Failed") && t.contains("You stop"), "{t}");
        s.message(&json!({"close": true}), 0.0);
        assert!(s.left(0.0).is_none());
    }
    #[test]
    fn chat_lines_by_kind_and_fading() {
        let mut c = Chat::new();
        c.message(&json!({"action": "init", "fadeSeconds": 5, "locale": {"ooc": "HRP"}}), 0.0);
        for m in [json!({"kind": "say", "author": "Ann", "text": "hi", "tag": {"text": "Admin"}}), json!({"kind": "me", "author": "Bob", "text": "waves"}), json!({"kind": "whisper", "to": "Cy", "text": "psst"}), json!({"kind": "system", "text": "x".repeat(5000)})] {
            let mut m = m; m["action"] = json!("line"); c.message(&m, 0.0);
        }
        let s = shown(c.left(1.0));
        assert!(c.quiet() && s.lines().count() <= 10 && s.lines().all(|l| l.len() <= COLS + 1), "{s}");
        c.message(&json!({"action": "clear"}), 1.0);
        c.message(&json!({"action": "line", "kind": "say", "author": "Ann", "text": "hi", "tag": {"text": "Admin"}}), 1.0);
        assert_eq!(shown(c.left(1.0)).trim(), "[Admin] HRP Ann hi");
        assert!(c.left(7.0).is_none());
        c.message(&json!({"action": "open", "open": true}), 7.0);
        c.message(&json!({"action": "typing", "text": "/he"}), 7.0);
        c.message(&json!({"action": "suggest", "at": 1, "items": [{"name": "/help", "usage": "[command]", "help": "The commands"}]}), 7.0);
        let s = shown(c.left(7.0));
        assert!(!c.quiet() && s.contains("Ann hi") && s.contains("/help [command]") && s.contains("/he_"), "{s}");
    }

    /// Anything a server may send, in any order, with any key: no panic, and panels stay within bounds.
    #[test]
    fn rubbish_is_survived() {
        let mut seed = 0x1234_5678_u64;
        let mut rnd = move |n: u64| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; seed % n };
        let odd = [json!(null), json!(-1), json!(1e308), json!(0.5), json!("é\u{202e}\u{0}…"), json!("{max}"), json!([]), json!({}), json!([null, {}, 3, "x"]), json!(true), json!(false), json!("9999-99-99"), json!(i64::MIN), json!("x".repeat(3000)), json!("#12"), json!({"label": {"label": {}}})];
        let keys = [Up, Down, Left, Right, Accept, Back, Close, Secondary, Tertiary, PageUp, PageDown, Home, End];
        let actions = ["init", "hud", "drive", "loading", "notify", "items", "prompt", "progress", "death", "menu", "dialog", "inventory", "characters", "charactersError", "characterState", "typed", "line", "open", "typing", "suggest", "scroll", "clear"];
        let fields = ["open", "id", "items", "list", "fields", "player", "other", "nearby", "at", "ms", "text", "title", "card", "question", "verdict", "result", "models", "max", "wait", "key", "keys", "locale", "theme", "currency", "drive", "read", "visible", "free", "back", "seconds", "cash", "hunger", "speed", "rpm", "gear"];
        let good = [pockets(true), people(3, json!({"m": [{"id": 1, "model": "a"}]})), people(0, json!({})), json!({"action": "menu", "open": true, "id": 1, "items": [{"label": "a"}, {"label": "b", "disabled": true}]}),
            json!({"action": "dialog", "open": true, "id": 1, "fields": [{"name": "a", "type": "number", "min": "x"}, {"name": "b", "type": "select", "options": []}, {"name": "c", "type": "check"}, {"name": "d", "max": -4}]}),
            json!({"question": {"n": 1, "count": 1e9, "answers": ["a", null, 3, "b", "c", "d"], "text": "t"}}), json!({"card": {"papers": [{"fields": [[], [1], "x"]}, 4]}, "mine": true}), json!({"action": "characterState", "outfits": true, "ready": true})];
        let m = crate::keymap::defaults();
        for who in ["xel_core", "xel_id", "xel_school", "xel_chat"] {
            let mut p = page_for(who, &m).unwrap();
            let mut now = 0.0;
            for _ in 0..40_000 {
                now += rnd(100) as f64 / 50.0;
                match rnd(10) {
                    0 => { let mut g = good[rnd(good.len() as u64) as usize].clone(); if rnd(2) == 0 { let v = odd[rnd(odd.len() as u64) as usize].clone(); g[fields[rnd(fields.len() as u64) as usize]] = v; } p.message(&g, now); }
                    1 => { let mut g = json!({"action": actions[rnd(actions.len() as u64) as usize], "open": true, "visible": true}); for _ in 0..4 { g[fields[rnd(fields.len() as u64) as usize]] = odd[rnd(odd.len() as u64) as usize].clone(); } p.message(&g, now); }
                    2 => { p.typed(["", "5", "-3", "99999999999999999999", "é…", "1990"][rnd(6) as usize], now); }
                    3 => { let r = *p.needs().get(rnd(p.needs().len() as u64) as usize).unwrap(); p.reply(r, if rnd(2) == 0 { None } else { Some("odd {max}".into()) }, now); p.tick(now); }
                    _ => { p.press(keys[rnd(keys.len() as u64) as usize], now); }
                }
                for p in [p.left(now), p.right(now)].into_iter().flatten() {
                    assert!(p.rows.len() <= 16 && p.rows.iter().all(|r| r.spans.len() <= 8 && r.spans.iter().all(|s| s.1.is_ascii() && s.0 as usize + s.1.len() <= 46)), "{who}: {:?}", p.rows.iter().filter(|r| r.spans.len() > 8 || r.spans.iter().any(|s| !s.1.is_ascii() || s.0 as usize + s.1.len() > 48)).collect::<Vec<_>>());
                }
            }
        }
    }
}
