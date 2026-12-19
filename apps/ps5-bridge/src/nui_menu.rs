//! M15b50m: NUI fallback menus. A client resource whose HTML page (NUI) can't be drawn on the PS5 gets a
//! list menu on the left panel instead, worked with the pad. Three sources:
//! - SixM's own menu library (`SixMModMenu`, peds/menu.luau): its `sixm-mod-menu:show` message is drawn
//!   row by row (buttons, toggles, choices, sliders, submenus) and picks go back to `mod-menu-action`
//!   exactly as its page sends them;
//! - any other page: the lists of items in its messages. M15b65: which fields each of the page's actions reads is
//!   known from the resource's script (nui_keys.rs), so an action is offered only for rows it fits, gets every field
//!   it needs (asking for an amount or a person), and is never sent with one missing. Anything that destroys, sells
//!   or gives away asks first;
//! - XEL's inventory (`xel_core`), from the server event it can't show without its page;
//! - a resource's own adapter (`ps5menu.show`, e.g. from a shipped ps5_menu.luau).
//! Pure logic here (no Lua): parse, draw, and what a pad press means.

use crate::host::{Panel, Row, Tone};
use crate::nui_keys::Keys;
use serde_json::{Map, Value as Json, json};

pub const SHOW: &str = "sixm-mod-menu:show";
pub const HIDE: &str = "sixm-mod-menu:hide";
pub const MOD_CB: &str = "mod-menu-action";
const LIST: usize = 14; // rows shown at once
const COLS: u16 = 44;
const ROWS: usize = 160; // rows kept of a page's lists
const VALUE_AT: usize = 28; // the column a row's value starts at

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub id: Json,
    pub label: String,
    pub detail: String,
    pub kind: String, // button toggle choice submenu slider text section info; row (a page's, `value` is shown) act (an action of the page itself)
    pub value: Json,
    pub options: Vec<(String, String)>,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub disabled: bool,
    /// A page's row: its place in its own list, from 1.
    pub nth: usize,
}

/// One of a page's actions; `keys`: the fields its handler reads, None if that isn't known.
#[derive(Clone, Debug, PartialEq)]
pub struct Act {
    pub name: String,
    pub keys: Option<Keys>,
}

/// What a page's list needs to answer a pick.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub kind: String,
    pub acts: Vec<Act>,
    /// The message's own id (a menu's, a question's).
    id: Json,
    people: Vec<(Json, String)>,
    /// O: the page's close callback and its data.
    close: Option<(String, Json)>,
    /// Some row has an action whose fields are all known.
    fits: bool,
    /// XEL's inventory: picks go to the server as its events.
    xel: bool,
}

/// What an action still needs from the player.
#[derive(Clone, Debug, PartialEq)]
pub enum Need { Amount(String, i64), Person(String), Text(String), Sure }

#[derive(Clone, Debug, PartialEq)]
pub struct Ask { act: String, row: Json, data: Map<String, Json>, words: String, needs: Vec<Need> }

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// SixMModMenu: the revision its callback checks.
    Mod { revision: Json, can_back: bool },
    /// Any page's lists.
    Generic(Box<Page>),
    /// Which of the page's actions to do with this row; rows' ids are callback names. O goes back to the list.
    Action { row: Box<Item>, back: Box<Menu> },
    /// M15b65: an amount, a person or "are you sure" before the action goes out. O goes back to the list.
    Ask { ask: Box<Ask>, back: Box<Menu> },
    Adapter,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Menu {
    pub title: String,
    pub page: String,
    pub note: String,
    pub items: Vec<Item>,
    pub at: usize,
    pub source: Source,
}

/// What a press asks for: a callback with data (page sources), the adapter's pick, or closing (with the page's close
/// callback if one is known). `Emit`: a server event, and whether the menu closes with it.
#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    Callback(String, Json),
    /// The row's id, and its new value (null for a plain button).
    Adapter(Json, Json),
    /// A text row: the PS5's keyboard goes up; `typed` has the rest.
    Type,
    Close(Option<(String, Json)>),
    Emit(String, Vec<Json>, bool),
}

/// What a page's message does to its menu.
#[derive(Clone, Debug, PartialEq)]
pub enum Update { Keep, Off, Show(Menu) }

fn text(v: &Json, n: usize) -> String {
    let s = match v { Json::String(s) => s.clone(), Json::Number(x) => x.to_string(), _ => String::new() };
    crate::host::ps5_words(&s).chars().filter(|c| !c.is_control()).take(n).collect()
}
fn num(v: &Json, d: f64) -> f64 { v.as_f64().filter(|x| x.is_finite()).unwrap_or(d) }

/// Page callbacks that are plumbing, not something a player picks.
pub fn is_plumbing(name: &str) -> bool {
    let n: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
    ["ready", "loaded", "init", "initialized", "mounted", "nuiready", "uiready", "pageready", "nuiloaded", "uiloaded", "pageloaded", "modmenuaction"].contains(&n.as_str())
}

/// "buyItem", "shop:buy_item" -> "Buy item", "Shop buy item".
fn action_label(name: &str) -> String {
    let mut out = String::new();
    let mut low = false;
    for c in name.chars() {
        if !c.is_alphanumeric() { if !out.ends_with(' ') && !out.is_empty() { out.push(' '); } low = false; continue; }
        if c.is_uppercase() && low { out.push(' '); }
        low = c.is_lowercase() || c.is_ascii_digit();
        if out.is_empty() { out.extend(c.to_uppercase()); } else { out.extend(c.to_lowercase()); }
    }
    text(&Json::String(out.trim().to_owned()), 40)
}

/// The action a row names itself (`action`, `event` or `callback`), if the page has it.
fn own_action<'a>(item: &Json, acts: &'a [Act]) -> Option<&'a Act> {
    let n = ["action", "event", "callback"].iter().find_map(|k| item[*k].as_str())?;
    acts.iter().find(|a| a.name == n)
}

/// "inventoryClose", "shop:buy_item" -> its words in lower case.
fn words(name: &str) -> Vec<String> { action_label(name).to_lowercase().split(' ').filter(|w| !w.is_empty()).map(str::to_owned).collect() }

/// Takes something away for good, or hands it to someone: asked about first.
fn is_danger(name: &str) -> bool {
    const W: [&str; 23] = ["delete", "destroy", "drop", "sell", "give", "transfer", "pay", "remove", "discard", "trash", "erase", "wipe", "burn", "reset", "donate",
        "withdraw", "kick", "apagar", "vender", "pagar", "destruir", "transferir", "largar"];
    words(name).iter().any(|w| w == "dar" || w == "ban" || W.iter().any(|d| w.starts_with(d)))
}
fn is_amount(k: &str) -> bool { ["count", "amount", "qty", "quantity", "quantidade", "qtd"].contains(&k) }
fn is_place(k: &str) -> bool { ["index", "idx", "at", "row", "position"].contains(&k) }
fn is_person(k: &str) -> bool { ["target", "targetid", "player", "playerid", "receiver"].contains(&k) }

/// Something only the player can write.
fn is_text(k: &str) -> bool { ["text", "message", "reason", "note", "plate", "nickname", "newname"].contains(&k) }

/// How an action would go out for a row. `missing`: the field that can't be filled (then it must not be sent).
/// `fits`: the action is about this row.
#[derive(Default)]
struct Plan { data: Map<String, Json>, needs: Vec<Need>, missing: Option<String>, fits: bool, note: String }

/// `alone`: the page's only action, or the one the row names: worth sending as it is when its fields aren't known.
fn plan(act: &Act, row: &Item, page: &Page, alone: bool) -> Plan {
    let mut p = Plan { data: row.id.as_object().cloned().unwrap_or_default(), ..Default::default() };
    let Some(keys) = &act.keys else {
        if alone && row.id.is_object() { p.fits = true; } else { p.missing = Some("unknown data".into()); }
        return p;
    };
    let plain = row.id.as_str();
    let owned = ["count", "amount", "qty", "quantity", "stock"].iter().find_map(|k| row.id[*k].as_f64()).map(|n| n.clamp(0.0, 1e6) as i64);
    let by_place = keys.keys.keys().any(|k| is_place(&k.to_ascii_lowercase()));
    let mut placed = false;
    for (name, key) in &keys.keys {
        let k = name.to_ascii_lowercase();
        let own = p.data.get(name).filter(|v| !v.is_null()).cloned();
        if is_amount(&k) {
            let max = owned.unwrap_or(100).max(1);
            if owned.is_none() && !key.need { continue; }
            if max > 1 { p.needs.push(Need::Amount(name.clone(), max)); } else { p.data.insert(name.clone(), json!(1)); }
        } else if k == "id" && by_place && !page.id.is_null() {
            p.data.insert(name.clone(), page.id.clone());
        } else if let Some(v) = own {
            // on/off: what it is to become
            if let Json::Bool(b) = v { p.data.insert(name.clone(), Json::Bool(!b)); p.note = format!("{}: {}", action_label(name), if b { "off" } else { "on" }); }
            p.fits = true;
        } else if is_place(&k) {
            p.data.insert(name.clone(), json!(row.nth));
            placed = true;
        } else if is_person(&k) && !page.people.is_empty() {
            p.needs.push(Need::Person(name.clone()));
        } else if k == "id" && !page.id.is_null() {
            p.data.insert(name.clone(), page.id.clone());
        } else if key.table && row.id.is_object() {
            p.data.insert(name.clone(), row.id.clone());
            p.fits = true;
        } else if let Some(s) = plain.filter(|_| ["value", "text", "answer", "choice", "option", "label", "name"].contains(&k.as_str())) {
            p.data.insert(name.clone(), json!(s));
            p.fits = true;
        } else if key.need && is_text(&k) {
            p.needs.push(Need::Text(name.clone()));
        } else if key.need && p.missing.is_none() {
            p.missing = Some(if is_person(&k) { "nobody near".into() } else { format!("needs {name}") });
        }
    }
    p.fits |= placed && p.missing.is_none();
    if alone && keys.keys.is_empty() { p.fits = true; }
    p.needs.sort_by_key(|n| matches!(n, Need::Amount(..)) as u8); // who first, then how many
    p
}

/// The same for an action that is about the page, not a row: None if it needs a row's field.
fn page_plan(act: &Act, page: &Page) -> Option<Plan> {
    let keys = act.keys.as_ref()?;
    let mut p = Plan { fits: true, ..Default::default() };
    for (name, key) in &keys.keys {
        let k = name.to_ascii_lowercase();
        if is_amount(&k) { p.needs.push(Need::Amount(name.clone(), 1_000_000)); }
        else if is_person(&k) && !page.people.is_empty() { p.needs.push(Need::Person(name.clone())); }
        else if k == "id" && !page.id.is_null() { p.data.insert(name.clone(), page.id.clone()); }
        else if key.need && is_text(&k) { p.needs.push(Need::Text(name.clone())); }
        else if key.need { return None; }
    }
    Some(p)
}

/// An action with everything known goes out; otherwise the next question is put up.
fn begin(m: &mut Menu, act: &Act, row: &Item, mut p: Plan) -> Option<Pick> {
    if is_danger(&act.name) { p.needs.push(Need::Sure); }
    let words = format!("{} {}", action_label(&act.name), row.label).trim().to_owned();
    next(m, Ask { act: act.name.clone(), row: row.id.clone(), data: p.data, words, needs: p.needs })
}

/// `m`: the list. Sends, or shows the question in its place.
fn next(m: &mut Menu, ask: Ask) -> Option<Pick> {
    let Source::Generic(page) = &m.source else { return None };
    let button = |id: Json, label: String| Item { id, label, kind: "button".into(), ..Default::default() };
    let (note, items) = match ask.needs.first() {
        None => return Some(if page.xel { xel_emit(&ask.act, &ask.data) } else { Pick::Callback(ask.act, Json::Object(ask.data)) }),
        Some(Need::Sure) => ("are you sure?", vec![button(json!(false), "No".into()), button(json!(true), "Yes".into())]),
        Some(Need::Text(k)) => ("X to type", vec![Item { label: action_label(k), kind: "text".into(), max: 160.0, ..Default::default() }]),
        Some(Need::Person(_)) => ("to whom?", page.people.iter().map(|(id, n)| button(id.clone(), n.clone())).collect()),
        Some(Need::Amount(_, max)) => {
            let mut v = vec![Item { label: "How many?".into(), kind: "slider".into(), value: json!(1), min: 1.0, max: *max as f64, step: 1.0, ..Default::default() }, button(json!(0), "OK".into())];
            v.extend([10, 100, 1000, 10_000].iter().filter(|n| **n * 2 <= *max).map(|n| button(json!(n), format!("+{n}"))));
            if *max < 1_000_000 { v.push(button(json!(max), format!("All {max}"))); }
            ("left/right, then X", v)
        }
    };
    *m = Menu { title: m.title.clone(), page: text(&json!(ask.words), 60), note: note.into(), items, at: 0, source: Source::Ask { ask: Box::new(ask), back: Box::new(m.clone()) } };
    None
}

/// A press on a question.
fn answer(m: &mut Menu, i: &Item, dir: i32, cross: bool) -> Option<Pick> {
    let Source::Ask { ask, back } = &m.source else { return None };
    let (mut ask, mut list) = ((**ask).clone(), (**back).clone());
    if let Some(Need::Amount(_, max)) = ask.needs.first() {
        let (max, v) = (*max, num(&m.items[0].value, 1.0) as i64);
        let add = if i.kind == "slider" { if cross { None } else { Some(dir as i64) } } else if !cross { return None } else { i.id.as_i64().filter(|n| *n > 0).map(|n| if n == max { max } else if v == 1 { n - 1 } else { n }) };
        if let Some(add) = add { m.items[0].value = json!((v + add).clamp(1, max)); return None; }
        ask.words = format!("{} x{v}", ask.words);
    } else if !cross { return None; }
    if let Some(Need::Text(_)) = ask.needs.first() { return Some(Pick::Type); }
    match ask.needs.remove(0) {
        Need::Text(_) => {}
        Need::Sure => if i.id != json!(true) { *m = list; return None; },
        Need::Person(k) => { ask.words = format!("{} to {}", ask.words, i.label); ask.data.insert(k, i.id.clone()); }
        Need::Amount(k, _) => { let v = num(&m.items[0].value, 1.0) as i64; ask.data.insert(k, json!(v)); }
    }
    let pick = next(&mut list, ask);
    *m = list;
    pick
}

/// The page's actions for a row: those that are about it; one that lacks something is greyed out with the reason.
fn action_menu(list: &Menu, row: &Item, page: &Page) -> Option<Menu> {
    let items: Vec<Item> = page.acts.iter().filter_map(|a| {
        let p = plan(a, row, page, false);
        if !p.fits && a.keys.is_some() { return None; }
        Some(Item { id: Json::String(a.name.clone()), label: action_label(&a.name), kind: "row".into(), disabled: p.missing.is_some(), value: json!(p.missing.unwrap_or(p.note)), ..Default::default() })
    }).take(40).collect();
    if items.is_empty() { return None; }
    let note = if items.iter().all(|i| i.disabled) { "can't be done from the controller" } else { "what to do with it?" };
    Some(Menu { title: list.title.clone(), page: row.label.clone(), note: note.into(), at: first_selectable(&items, 0), items,
        source: Source::Action { row: Box::new(row.clone()), back: Box::new(list.clone()) } })
}

fn first_selectable(items: &[Item], from: usize) -> usize {
    (from..items.len()).chain(0..from).find(|&i| selectable(&items[i])).unwrap_or(0)
}
fn selectable(i: &Item) -> bool { !i.disabled && i.kind != "section" && i.kind != "info" }

/// A row as SixM's menu library sends it; the adapter takes the same ones.
fn row(r: &Json) -> Item {
    let kind = r["kind"].as_str().unwrap_or("button").to_owned();
    Item {
        id: r["id"].clone(),
        label: text(&r["label"], 60),
        detail: text(&r["detail"], 120),
        value: r["value"].clone(),
        options: r["options"].as_array().map(|o| o.iter().take(12).map(|o| (text(&o["id"], 48), text(&o["label"], 40))).collect()).unwrap_or_default(),
        min: num(&r["min"], 0.0),
        // a text row's longest text
        max: if kind == "text" { num(&r["maxLength"], 160.0).clamp(1.0, 160.0) } else { num(&r["max"], 0.0) },
        step: num(&r["step"], 1.0).max(1e-6),
        disabled: r["disabled"] == Json::Bool(true),
        nth: 0,
        kind,
    }
}

/// SixMModMenu's show message. `prev`: the menu shown before, to keep the cursor on the same row.
pub fn from_mod(m: &Json, prev: Option<&Menu>) -> Menu {
    let items: Vec<Item> = m["rows"].as_array().map(|r| r.iter().take(24).map(row).collect()).unwrap_or_default();
    let page = text(&m["page"], 60);
    let at = prev.filter(|p| p.page == page).and_then(|p| p.items.get(p.at)).and_then(|old| items.iter().position(|i| i.id == old.id));
    Menu {
        title: text(&m["title"], 60),
        note: text(&m["note"], 120),
        at: at.unwrap_or_else(|| first_selectable(&items, 0)),
        page,
        items,
        source: Source::Mod { revision: m["revision"].clone(), can_back: m["canBack"] == Json::Bool(true) },
    }
}

fn label(v: &Json) -> Option<&str> { ["label", "title", "name", "text", "fullname"].iter().find_map(|k| v[*k].as_str().filter(|s| !s.is_empty())) }

/// A list in a message: its key, its parent's name if it has one, and the list.
struct List<'a> { key: &'a str, name: Option<&'a str>, rows: &'a [Json] }

fn lists<'a>(v: &'a Json, depth: u8, out: &mut Vec<List<'a>>) {
    let Json::Object(o) = v else { return };
    for (k, x) in o {
        if out.len() >= 12 { return; }
        match x {
            Json::Array(a) if a.iter().any(|x| label(x).is_some() || x.as_str().is_some_and(|s| !s.is_empty())) => out.push(List { key: k, name: if depth > 0 { label(v) } else { None }, rows: a }),
            Json::Object(_) if depth < 3 => lists(x, depth + 1, out),
            _ => {}
        }
    }
}

/// What is shown beside a row: its own text for it, or the price and the count.
fn beside(x: &Json) -> Json {
    let t = text(&x["right"], 16);
    if !t.is_empty() { return json!(t); }
    let n = |k: &str| x[k].as_f64().filter(|v| v.is_finite());
    let mut v = Vec::new();
    if let Some(p) = n("price").or(n("cost")) { v.push(format!("${p}")); } else if let Some(p) = x["price"].as_str() { v.push(p.chars().take(10).collect()); }
    if let Some(c) = n("count").or(n("amount")).or(n("quantity")) { v.push(format!("x{c}")); }
    json!(v.join(" "))
}

/// The screen a message is about: its `action` or `type`, else the first key that holds something.
pub fn kind_of(m: &Json) -> String {
    m["action"].as_str().or(m["type"].as_str()).map(str::to_owned)
        .or_else(|| m.as_object()?.iter().find(|(_, v)| v.is_object() || v.is_array()).map(|(k, _)| k.clone())).unwrap_or_default()
}

/// Does this message take the menu of screen `kind` down?
fn takes_down(m: &Json, of: &str, kind: &str) -> bool {
    let no = |k: &str| m[k] == Json::Bool(false);
    if m["close"] == Json::Bool(true) || (!kind.is_empty() && no(kind)) { return true; }
    let w = words(of);
    if w.last().is_some_and(|l| ["close", "closed", "hide", "hidden", "exit"].contains(&l.as_str())) {
        let have = words(kind);
        return w.len() == 1 || w[..w.len() - 1].iter().any(|x| have.contains(x));
    }
    (of == kind || of.is_empty()) && ["open", "visible", "show", "display"].iter().any(|k| no(k))
}

/// Callbacks that close a page. "leave", "exit", "hide" and "cancel" only as a name's last word ("pageLeave") or before
/// "page", "menu" or "ui": "leaveJob" and "cancelOrder" do something else.
pub fn is_close(name: &str) -> bool {
    let w = words(name);
    if name.to_ascii_lowercase().contains("close") { return true; }
    let close = |x: &str| ["exit", "hide", "escape", "cancel", "leave", "fechar"].iter().any(|c| x == *c || ["page", "menu", "ui", "nui"].iter().any(|u| x.len() == c.len() + u.len() && x.starts_with(c) && x.ends_with(u)));
    match w.as_slice() {
        [] => false,
        [one] => close(one),
        [first, .., last] => close(last) || (close(first) && ["page", "menu", "ui", "nui", "window", "panel"].contains(&last.as_str())),
    }
}

/// The close callback for a screen: one that shares a word with it, then a plain "close", then the rest. One whose own
/// fields can't be filled is left out, unless it is the only one.
fn close_for(closers: &[Act], about: &[String], id: &Json) -> Option<(String, Json)> {
    closers.iter().filter_map(|c| {
        let mut d = Map::new();
        let mut whole = true;
        for (k, key) in c.keys.iter().flat_map(|k| &k.keys) {
            if k.eq_ignore_ascii_case("id") && !id.is_null() { d.insert(k.clone(), id.clone()); } else { whole &= !key.need; }
        }
        if !whole && closers.len() > 1 { return None; }
        let w = words(&c.name);
        let rank = if w.len() > 1 && w.iter().any(|x| about.contains(x) && !is_close(x)) { 0 } else if w.len() == 1 { 1 } else { 2 };
        Some((rank, c.name.clone(), Json::Object(d)))
    }).min_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1))).map(|(_, n, d)| (n, d))
}

/// Any other page's message. `callbacks`: all the page's callbacks. `prev`: the menu shown before; the same list sent
/// again keeps the cursor, and the open step while its row is still there. `focused`: the player is in it now.
pub fn from_generic(owner: &str, m: &Json, callbacks: Vec<Act>, prev: Option<&Menu>, focused: bool) -> Update {
    let kind = kind_of(m);
    let (list, step) = match prev { Some(Menu { source: Source::Action { back, .. } | Source::Ask { back, .. }, .. }) => (Some(&**back), prev), p => (p, None) };
    let old = list.and_then(|l| match &l.source { Source::Generic(p) => Some((l, &**p)), _ => None });
    if takes_down(m, &kind, old.map_or("", |o| &o.1.kind)) { return if old.is_some() { Update::Off } else { Update::Keep }; }
    if ["open", "visible", "show", "display"].iter().any(|k| m[*k] == Json::Bool(false)) { return Update::Keep; }
    let (closers, acts): (Vec<Act>, Vec<Act>) = callbacks.into_iter().filter(|c| !is_plumbing(&c.name)).partition(|c| is_close(&c.name));
    let mut found = Vec::new();
    lists(m, 0, &mut found);
    // the people an action can be for are asked about, not listed
    let wants_person = acts.iter().any(|a| a.keys.as_ref().is_some_and(|k| k.keys.keys().any(|k| is_person(&k.to_ascii_lowercase()))));
    let mut people = Vec::new();
    if wants_person {
        found.retain(|l| {
            if !["nearby", "players", "targets", "people"].contains(&l.key) { return true; }
            people.extend(l.rows.iter().filter_map(|p| Some((["id", "source", "value"].iter().map(|k| &p[*k]).find(|v| v.is_number() || v.is_string())?.clone(), text(&json!(label(p)?), 40)))).take(40));
            false
        });
    }
    let id = if m["id"].is_number() || m["id"].is_string() { m["id"].clone() } else { m[kind.as_str()]["id"].clone() };
    let mut page = Page { kind: kind.clone(), acts, id, people, close: None, fits: false, xel: false };
    let rows = |l: &List| -> Vec<Item> {
        l.rows.iter().enumerate().filter_map(|(n, x)| {
            let t = label(x).or(x.as_str()).filter(|s| !s.is_empty())?;
            Some(Item { id: x.clone(), label: text(&json!(t), 60), detail: text(&x["description"], 120), kind: "row".into(), value: beside(x), disabled: x["disabled"] == Json::Bool(true), nth: n + 1, ..Default::default() })
        }).take(60).collect()
    };
    // the lists some action is about; if none is, the longest of named things
    let mut shown: Vec<(&List, Vec<Item>)> = found.iter().map(|l| (l, rows(l))).filter(|(_, r)| r.iter().take(10).any(|i| page.acts.iter().any(|a| a.keys.as_ref().is_some_and(|k| !k.keys.is_empty()) && { let p = plan(a, i, &page, false); p.fits && p.missing.is_none() }))).collect();
    page.fits = !shown.is_empty();
    if shown.is_empty() { shown = found.iter().filter(|l| l.rows.iter().any(|x| label(x).is_some())).max_by_key(|l| l.rows.len()).map(|l| (l, rows(l))).into_iter().collect(); }
    if shown.is_empty() { return Update::Keep; }
    // a small message ("you received 1 Water") doesn't take the open list's place
    if let Some((_, o)) = old { if kind != o.kind && !page.fits && (focused || o.fits) { return Update::Keep; } }
    let several = shown.len() > 1;
    let mut about = words(&kind);
    let mut items = Vec::new();
    for (l, r) in shown {
        about.extend(words(l.key));
        if several { items.push(Item { label: l.name.map_or_else(|| action_label(l.key), |n| text(&json!(n), 40)), kind: "section".into(), ..Default::default() }); }
        items.extend(r);
    }
    items.truncate(ROWS);
    page.close = close_for(&closers, &about, &page.id);
    let mut note = String::new();
    if page.acts.is_empty() { note = "this page has no action: items shown only".into(); }
    if let [act] = page.acts.as_slice() {
        // nothing can be picked: say why
        let why: Vec<Option<String>> = items.iter().filter(|i| i.kind == "row").map(|i| plan(act, i, &page, own_action(&i.id, &page.acts).is_some() || i.id.is_object()).missing).collect();
        note = match why.iter().flatten().next() { Some(w) if why.iter().all(|w| w.is_some()) => format!("can't be picked here: {w}"), _ => format!("X: {}", action_label(&act.name)) };
    } else {
        // actions about the page itself, if they belong to this screen
        let few = page.acts.len() <= 4;
        let own: Vec<Item> = page.acts.iter().filter(|a| page_plan(a, &page).is_some() && !items.iter().any(|i| i.kind == "row" && own_action(&i.id, &page.acts) == Some(*a)) && (few || words(&a.name).iter().any(|w| about.contains(w))))
            .map(|a| Item { id: json!(a.name), label: action_label(&a.name), kind: "act".into(), ..Default::default() }).take(12).collect();
        if !own.is_empty() { items.push(Item { label: "This page".into(), kind: "section".into(), ..Default::default() }); items.extend(own); }
    }
    let title = ["title", "header", "heading"].iter().find_map(|k| m[*k].as_str().or(m[kind.as_str()][*k].as_str())).map_or_else(|| text(&json!(owner), 60), |s| text(&json!(s), 60));
    let same = old.filter(|(l, p)| p.kind == kind && l.title == title).map(|(l, _)| l);
    Update::Show(refreshed(Menu { title, page: String::new(), note, at: 0, items, source: Source::Generic(Box::new(page)) }, same, step))
}

/// The new list with the old one's cursor and open step, where they still make sense.
fn refreshed(mut menu: Menu, old: Option<&Menu>, step: Option<&Menu>) -> Menu {
    let was = old.and_then(|p| p.items.get(p.at));
    let at = was.and_then(|o| menu.items.iter().position(|i| i.id == o.id && i.kind == o.kind && i.label == o.label)
        .or_else(|| menu.items.iter().position(|i| i.label == o.label && i.kind == o.kind && i.nth == o.nth)).or_else(|| menu.items.iter().position(|i| i.label == o.label && i.kind == o.kind)));
    // its row went (used up): the cursor stays about where it was
    menu.at = at.unwrap_or_else(|| first_selectable(&menu.items, old.map_or(0, |o| o.at.min(menu.items.len().saturating_sub(1)))));
    let (Some(step), Some(at)) = (step, at) else { return menu };
    if !selectable(&menu.items[at]) { return menu; }
    match &step.source {
        Source::Action { .. } => {
            let Source::Generic(page) = &menu.source else { return menu };
            let Some(mut a) = action_menu(&menu, &menu.items[at], page) else { return menu };
            if let Some(k) = step.items.get(step.at).and_then(|o| a.items.iter().position(|i| i.id == o.id && selectable(i))) { a.at = k; }
            a
        }
        // a question stays only while the row it is about is exactly the same
        Source::Ask { ask, .. } if ask.row.is_null() || ask.row == menu.items[at].id => Menu { source: Source::Ask { ask: ask.clone(), back: Box::new(menu) }, ..step.clone() },
        _ => menu,
    }
}

/// XEL's inventory (`xel:client:inventory`), which it can't show without its page: the player's and the other side's
/// items, to use, give, destroy, take and put. Written from the message's shape.
pub fn xel_inventory(m: &Json, prev: Option<&Menu>) -> Update {
    if m["open"] != Json::Bool(true) { return Update::Off; }
    let other = m["other"].is_object();
    // the first empty place of a side
    let free = |s: &Json| { let used: Vec<u64> = s["items"].as_array().map(|a| a.iter().take(500).filter_map(|i| i["slot"].as_u64()).collect()).unwrap_or_default(); (1..=s["slots"].as_u64().unwrap_or(0).min(500)).find(|n| !used.contains(n)) };
    let (mine, theirs) = (free(&m["player"]), free(&m["other"]));
    let side = |s: &Json, me: bool| -> Vec<Json> {
        s["items"].as_array().map(|a| a.iter().filter(|i| i["slot"].is_u64()).map(|i| {
            let mut o = json!({"label": i["label"].as_str().or(i["name"].as_str()).unwrap_or("?"), "count": i["count"], "description": i["description"]});
            if me {
                o["slot"] = i["slot"].clone();
                if i["usable"] == Json::Bool(true) { o["useSlot"] = i["slot"].clone(); }
                if let Some(f) = theirs.filter(|_| other) { o["putSlot"] = i["slot"].clone(); o["putTo"] = json!(f); }
            } else if let Some(f) = mine { o["takeSlot"] = i["slot"].clone(); o["takeTo"] = json!(f); }
            o
        }).collect()).unwrap_or_default()
    };
    let name = |s: &Json, d: &str| s["label"].as_str().unwrap_or(d).to_owned();
    let mut msg = json!({"action": "inventory", "title": "Inventory", "a": {"label": name(&m["player"], "Yours"), "items": side(&m["player"], true)}, "nearby": m["nearby"]});
    if other { msg["b"] = json!({"label": name(&m["other"], "Other"), "items": side(&m["other"], false)}); }
    let act = |n: &str, k: &[&str]| Act { name: n.into(), keys: Some(Keys { keys: k.iter().map(|k| (k.to_string(), crate::nui_keys::Key { need: true, table: false })).collect(), whole: false }) };
    let acts = vec![act("use", &["useSlot"]), act("give", &["slot", "count", "target"]), act("put", &["putSlot", "count", "putTo"]), act("take", &["takeSlot", "count", "takeTo"]), act("destroy", &["slot", "count"])];
    let mut menu = match from_generic("Inventory", &msg, acts, prev, false) {
        Update::Show(m) => m,
        _ => Menu { title: "Inventory".into(), page: String::new(), note: "nothing in it".into(), items: vec![], at: 0, source: Source::Generic(Box::default()) },
    };
    let list = match &mut menu.source { Source::Action { back, .. } | Source::Ask { back, .. } => &mut back.source, s => s };
    if let Source::Generic(p) = list { p.xel = true; p.kind = "inventory".into(); }
    Update::Show(menu)
}

/// XEL's server event for a pick in its inventory.
fn xel_emit(act: &str, d: &Map<String, Json>) -> Pick {
    let g = |k: &str| d.get(k).cloned().unwrap_or_default();
    let (event, args) = match act {
        "use" => ("xel:inv:use", vec![g("useSlot")]),
        "give" => ("xel:inv:give", vec![g("slot"), g("count"), g("target")]),
        "destroy" => ("xel:inv:destroy", vec![g("slot"), g("count")]),
        "take" => ("xel:inv:move", vec![json!("other"), g("takeSlot"), json!("player"), g("takeTo"), g("count")]),
        _ => ("xel:inv:move", vec![json!("player"), g("putSlot"), json!("other"), g("putTo"), g("count")]),
    };
    Pick::Emit(event.into(), args, false)
}

/// The adapter's rows: `{id, label, detail?, disabled?, kind?}`, kind as in SixM's menu library (button, toggle, choice,
/// slider, text, section, info) with its fields. `prev`: shown before, to keep the cursor.
pub fn from_adapter(title: &str, rows: &Json, prev: Option<&Menu>) -> Menu {
    let items: Vec<Item> = rows.as_array().map(|r| r.iter().take(40).map(row).collect()).unwrap_or_default();
    let title = text(&Json::String(title.into()), 60);
    let at = prev.filter(|p| p.title == title && p.source == Source::Adapter).and_then(|p| p.items.get(p.at)).and_then(|o| items.iter().position(|i| i.id == o.id && selectable(i)));
    Menu { title, page: String::new(), note: String::new(), at: at.unwrap_or_else(|| first_selectable(&items, 0)), items, source: Source::Adapter }
}

/// The text row the cursor is on got its text: what to send.
pub fn typed(m: &mut Menu, t: &str) -> Option<Pick> {
    let i = m.items.get_mut(m.at).filter(|i| i.kind == "text" && !i.disabled)?;
    let t: String = t.chars().filter(|c| !c.is_control()).take(i.max as usize).collect();
    i.value = Json::String(t);
    let i = i.clone();
    match &m.source {
        Source::Mod { revision, .. } => Some(Pick::Callback(MOD_CB.into(), json!({"action": "select", "id": i.id, "revision": revision, "value": i.value}))),
        Source::Adapter => Some(Pick::Adapter(i.id, i.value)),
        Source::Ask { ask, back } => {
            let (mut ask, mut list) = ((**ask).clone(), (**back).clone());
            if i.value == json!("") || !matches!(ask.needs.first(), Some(Need::Text(_))) { return None; }
            if let Need::Text(k) = ask.needs.remove(0) { ask.data.insert(k, i.value); }
            let pick = next(&mut list, ask);
            *m = list;
            pick
        }
        _ => None,
    }
}

fn value_text(i: &Item) -> String {
    match i.kind.as_str() {
        "toggle" => if i.value == Json::Bool(true) { "[ON]".into() } else { "[off]".into() },
        "choice" => {
            let v = i.value.as_str().unwrap_or("");
            format!("< {} >", i.options.iter().find(|o| o.0 == v).map_or(v, |o| o.1.as_str()))
        }
        "slider" => format!("< {} >", num(&i.value, i.min)),
        "submenu" => ">".into(),
        "text" => { let t = text(&i.value, COLS as usize - VALUE_AT - 2); if t.is_empty() { "[type]".into() } else { format!("[{t}]") } }
        "info" => text(&i.value, 30),
        "row" => text(&i.value, COLS as usize - VALUE_AT),
        _ => String::new(),
    }
}

pub fn draw(m: &Menu) -> Panel {
    let span = |c: u16, t: String, n: u8| (c, t, Tone::Named(n));
    let mut rows = vec![Row { band: 1, spans: vec![span(0, m.title.clone(), 1)] }];
    if !m.page.is_empty() && m.page != m.title { rows.push(Row { band: 4, spans: vec![span(0, m.page.clone(), 1)] }); }
    let first = m.at.saturating_sub(LIST / 2).min(m.items.len().saturating_sub(LIST));
    if first > 0 { rows.push(Row { band: 0, spans: vec![span(0, "  ...".into(), 2)] }); }
    for (k, i) in m.items.iter().enumerate().skip(first).take(LIST) {
        let band = if k == m.at { 2 } else if i.kind == "section" { 4 } else { 0 };
        let tone = if i.disabled { 2 } else if i.kind == "section" { 1 } else { 0 };
        let v = value_text(i);
        // a long name stops before its value
        let label = if v.is_empty() || i.label.chars().count() < VALUE_AT - 1 { i.label.clone() } else { i.label.chars().take(VALUE_AT - 4).chain("..".chars()).collect() };
        let mut spans = vec![span(1, label, tone)];
        if !v.is_empty() { spans.push(span(VALUE_AT as u16, v, if i.value == Json::Bool(true) { 4 } else { 3 })); }
        rows.push(Row { band, spans });
    }
    if first + LIST < m.items.len() { rows.push(Row { band: 0, spans: vec![span(0, "  ...".into(), 2)] }); }
    if let Some(d) = m.items.get(m.at).map(|i| &i.detail).filter(|d| !d.is_empty()) { rows.push(Row { band: 0, spans: vec![span(0, d.clone(), 2)] }); }
    if !m.note.is_empty() { rows.push(Row { band: 0, spans: vec![span(0, m.note.clone(), 5)] }); }
    rows.push(Row { band: 0, spans: vec![span(0, "X pick  O back  arrows move/change".into(), 2)] });
    Panel { columns: COLS, rows, look: vec![] }
}

/// One tick's presses (pad bits): moves the cursor, and says what to send. Up/down move;
/// left/right change a toggle, choice or slider (sent at once, as the page does); X picks; O goes back.
pub fn press(m: &mut Menu, pressed: u32) -> Option<Pick> {
    use crate::host::pad::*;
    let n = m.items.len();
    if pressed & CIRCLE != 0 {
        return match &m.source {
            Source::Mod { revision, .. } => Some(Pick::Callback(MOD_CB.into(), json!({"action": "back", "revision": revision}))),
            Source::Action { back, .. } | Source::Ask { back, .. } => { let b = (**back).clone(); *m = b; None }
            Source::Generic(p) if p.xel => Some(Pick::Emit("xel:inv:close".into(), vec![], true)),
            Source::Generic(p) => Some(Pick::Close(p.close.clone())),
            Source::Adapter => Some(Pick::Close(None)),
        };
    }
    if n == 0 { return None; }
    for (bit, step) in [(UP, n - 1), (DOWN, 1)] {
        if pressed & bit != 0 {
            let mut k = m.at;
            for _ in 0..n { k = (k + step) % n; if selectable(&m.items[k]) { break; } }
            m.at = k;
            return None;
        }
    }
    let i = m.items.get(m.at)?.clone();
    if !selectable(&i) { return None; }
    let dir = if pressed & RIGHT != 0 { 1i32 } else if pressed & LEFT != 0 { -1 } else { 0 };
    let cross = pressed & CROSS != 0;
    if let Source::Ask { .. } = m.source { return answer(m, &i, dir, cross); }
    let value = match i.kind.as_str() {
        "toggle" if cross || dir != 0 => Some(Json::Bool(i.value != Json::Bool(true))),
        "choice" if (cross || dir != 0) && !i.options.is_empty() => {
            let at = i.options.iter().position(|o| Some(o.0.as_str()) == i.value.as_str()).unwrap_or(0) as i32;
            let k = (at + if dir == 0 { 1 } else { dir }).rem_euclid(i.options.len() as i32) as usize;
            Some(Json::String(i.options[k].0.clone()))
        }
        "slider" if dir != 0 => {
            let v = (num(&i.value, i.min) + dir as f64 * i.step).clamp(i.min, i.max);
            let ticks = ((v - i.min) / i.step).round();
            Some(json!(i.min + ticks * i.step))
        }
        "text" if cross => return Some(Pick::Type),
        "text" | "slider" | "toggle" | "choice" => return None,
        _ if cross => Some(Json::Null),
        _ => return None,
    };
    let v = value?;
    match &m.source {
        Source::Mod { revision, .. } => {
            let mut d = json!({"action": "select", "id": i.id, "revision": revision});
            if !v.is_null() { d["value"] = v.clone(); m.items[m.at].value = v; }
            Some(Pick::Callback(MOD_CB.into(), d))
        }
        Source::Generic(p) => {
            let p = p.clone();
            if i.kind == "act" {
                let act = p.acts.iter().find(|a| Json::String(a.name.clone()) == i.id)?;
                let plan = page_plan(act, &p)?;
                return begin(m, act, &Item { label: String::new(), ..Default::default() }, plan);
            }
            if let Some(act) = own_action(&i.id, &p.acts) {
                let plan = plan(act, &i, &p, true);
                if plan.missing.is_none() { return begin(m, act, &i, plan); }
            } else if let [act] = p.acts.as_slice() {
                let plan = plan(act, &i, &p, true);
                return if plan.missing.is_none() { begin(m, act, &i, plan) } else { None };
            }
            if let Some(step) = action_menu(m, &i, &p) { *m = step; }
            None
        }
        Source::Action { row, back } => {
            let (row, b) = (row.clone(), (**back).clone());
            let Source::Generic(p) = &b.source else { return None };
            let p = p.clone();
            *m = b;
            let act = p.acts.iter().find(|a| Json::String(a.name.clone()) == i.id)?;
            let plan = plan(act, &row, &p, false);
            if plan.missing.is_some() { None } else { begin(m, act, &row, plan) }
        }
        Source::Ask { .. } => None,
        Source::Adapter => {
            if !v.is_null() { m.items[m.at].value = v.clone(); }
            Some(Pick::Adapter(i.id, v))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::pad::*;

    fn modmsg() -> Json {
        json!({"action": SHOW, "revision": 7, "title": "Player menu", "page": "Main", "canBack": false, "rows": [
            {"id": "s", "label": "Cars", "kind": "section"},
            {"id": "car", "label": "Spawn car", "kind": "button"},
            {"id": "god", "label": "God", "kind": "toggle", "value": false},
            {"id": "wx", "label": "Weather", "kind": "choice", "value": "sun", "options": [{"id": "sun", "label": "Sunny"}, {"id": "rain", "label": "Rain"}]},
            {"id": "vol", "label": "Volume", "kind": "slider", "value": 5, "min": 0, "max": 10, "step": 5},
            {"id": "more", "label": "More", "kind": "submenu"}]})
    }

    #[test]
    fn mod_menu_navigation() {
        let mut m = from_mod(&modmsg(), None);
        assert_eq!(m.at, 1, "starts on the first selectable row, not the section");
        assert_eq!(press(&mut m, CROSS), Some(Pick::Callback(MOD_CB.into(), json!({"action": "select", "id": "car", "revision": 7}))));
        press(&mut m, DOWN);
        assert_eq!(press(&mut m, CROSS), Some(Pick::Callback(MOD_CB.into(), json!({"action": "select", "id": "god", "revision": 7, "value": true}))));
        press(&mut m, DOWN);
        assert_eq!(press(&mut m, RIGHT), Some(Pick::Callback(MOD_CB.into(), json!({"action": "select", "id": "wx", "revision": 7, "value": "rain"}))));
        press(&mut m, DOWN);
        assert_eq!(press(&mut m, RIGHT), Some(Pick::Callback(MOD_CB.into(), json!({"action": "select", "id": "vol", "revision": 7, "value": 10.0}))));
        assert_eq!(press(&mut m, RIGHT), Some(Pick::Callback(MOD_CB.into(), json!({"action": "select", "id": "vol", "revision": 7, "value": 10.0}))), "clamped");
        assert_eq!(press(&mut m, CROSS), None, "X on a slider does nothing");
        press(&mut m, DOWN);
        press(&mut m, DOWN);
        assert_eq!(m.at, 1, "wraps past the section");
        assert_eq!(press(&mut m, CIRCLE), Some(Pick::Callback(MOD_CB.into(), json!({"action": "back", "revision": 7}))));
        let p = draw(&m);
        assert!(p.rows.len() >= 8 && p.rows.iter().any(|r| r.band == 2));
        // a new revision of the same page keeps the cursor on the same row
        m.at = 4;
        let again = from_mod(&modmsg(), Some(&m));
        assert_eq!(again.at, 4);
    }

    fn act(n: &str, keys: &[&str]) -> Act {
        Act { name: n.into(), keys: Some(Keys { keys: keys.iter().map(|k| (k.trim_end_matches('?').to_string(), crate::nui_keys::Key { need: !k.ends_with('?'), table: false })).collect(), whole: false }) }
    }
    fn unknown(n: &str) -> Act { Act { name: n.into(), keys: None } }
    fn show(m: &Json, acts: Vec<Act>, prev: Option<&Menu>) -> Menu {
        match from_generic("shop", m, acts, prev, prev.is_some()) { Update::Show(m) => m, u => panic!("{u:?}") }
    }
    fn labels(m: &Menu) -> Vec<&str> { m.items.iter().map(|i| i.label.as_str()).collect() }
    fn sent(p: Option<Pick>) -> (String, Json) { match p { Some(Pick::Callback(n, d)) => (n, d), p => panic!("{p:?}") } }

    /// M15b63: a page with several actions: pick the item, then what to do with it.
    #[test]
    fn several_actions() {
        let cbs = || vec![act("buyItem", &["name"]), act("shop:pack_item", &["name"]), unknown("mystery"), act("rename", &["newName"])];
        let msg = json!({"title": "Shop", "items": [{"name": "Bread"}, {"name": "Milk", "price": 1}, {"name": "Lock", "action": "buyItem"}, {"name": "Odd", "action": "nope"}]});
        let mut m = show(&msg, cbs(), None);
        press(&mut m, DOWN);
        assert_eq!(press(&mut m, CROSS), None, "asks first");
        assert_eq!((m.page.as_str(), labels(&m)), ("Milk", vec!["Buy item", "Shop pack item", "Mystery"]), "rename isn't about a row");
        assert!(m.items[2].disabled && m.items[2].value == json!("unknown data"));
        press(&mut m, DOWN);
        // the page sends its list again (another order and price): the step and both cursors stay
        let again = json!({"title": "Shop", "items": [{"name": "Milk", "price": 2}, {"name": "Bread"}]});
        let mut n = show(&again, cbs(), Some(&m));
        assert_eq!((n.page.as_str(), n.at), ("Milk", 1));
        assert_eq!(press(&mut n, CROSS), Some(Pick::Callback("shop:pack_item".into(), json!({"name": "Milk", "price": 2}))), "the new data");
        assert!(matches!(n.source, Source::Generic { .. }) && n.at == 0, "back on the list");
        // its item gone: back to the list
        let gone = show(&json!({"title": "Shop", "items": [{"name": "Bread"}]}), cbs(), Some(&m));
        assert!(matches!(gone.source, Source::Generic { .. }));
        // O: one step back, then closes
        assert_eq!(press(&mut m, CIRCLE), None);
        assert_eq!((m.at, m.page.as_str()), (1, ""));
        // an item that names its action goes straight there; an unknown name is asked about
        press(&mut m, DOWN);
        assert_eq!(sent(press(&mut m, CROSS)).0, "buyItem");
        press(&mut m, DOWN);
        assert_eq!(press(&mut m, CROSS), None);
        press(&mut m, CIRCLE);
        assert_eq!(press(&mut m, CIRCLE), Some(Pick::Close(None)));
        // no action at all: shown only
        let mut none = show(&msg, vec![], None);
        assert_eq!(press(&mut none, CROSS), None);
        assert!(matches!(none.source, Source::Generic { .. }) && none.note.contains("no action"));
        assert!(is_plumbing("nui:ready") && is_plumbing("uiLoaded") && is_plumbing(MOD_CB) && !is_plumbing("readyUp") && !is_plumbing("buy"));
    }

    #[test]
    fn generic_and_adapter() {
        let msg = json!({"type": "open", "data": {"title": "Shop", "items": [{"name": "Bread", "price": 2}, {"name": "Milk"}]}});
        let mut m = show(&msg, vec![unknown("buy")], None);
        assert_eq!(m.items.len(), 2);
        press(&mut m, DOWN);
        assert_eq!(press(&mut m, CROSS), Some(Pick::Callback("buy".into(), json!({"name": "Milk"}))));
        assert_eq!(press(&mut m, CIRCLE), Some(Pick::Close(None)));
        assert_eq!(from_generic("x", &json!({"type": "hud", "hp": 3}), vec![], None, false), Update::Keep);
        let mut a = from_adapter("Garage", &json!([{"id": 1, "label": "Car A"}, {"id": "b", "label": "Car B", "disabled": true}, {"id": 3, "label": "Car C"}, {"id": "n", "label": "Name", "kind": "text", "maxLength": 3}, {"id": "t", "label": "On", "kind": "toggle", "value": false}]), None);
        press(&mut a, DOWN);
        assert_eq!(press(&mut a, CROSS), Some(Pick::Adapter(json!(3), Json::Null)), "skips the disabled row");
        press(&mut a, DOWN);
        assert_eq!(press(&mut a, CROSS), Some(Pick::Type));
        assert_eq!(typed(&mut a, "Jo\nhnny"), Some(Pick::Adapter(json!("n"), json!("Joh"))));
        press(&mut a, DOWN);
        assert_eq!(press(&mut a, RIGHT), Some(Pick::Adapter(json!("t"), json!(true))));
        assert_eq!(typed(&mut a, "x"), None, "not a text row");
        assert_eq!(from_adapter("Garage", &json!([{"id": "t", "label": "On"}, {"id": 1, "label": "z"}]), Some(&a)).at, 0);
    }

    /// M15b65: amounts, people, "are you sure", and never a call with a field missing.
    #[test]
    fn asks_for_what_it_needs() {
        let acts = || vec![act("invUse", &["slot"]), act("invGive", &["slot", "count", "target"]), act("respawn", &[]), act("dialogSubmit", &["id", "values"]), act("charDelete", &["citizenid"])];
        let msg = json!({"action": "inv", "items": [{"slot": 4, "label": "Water", "count": 30}, {"slot": 5, "label": "Key", "count": 1}], "nearby": [{"id": 7, "name": "Ann"}, {"id": 9, "name": "Bob"}]});
        let mut m = show(&msg, acts(), None);
        assert_eq!(labels(&m), ["Water", "Key"], "people aren't rows, respawn isn't this screen's");
        assert_eq!(m.items[0].value, json!("x30"));
        press(&mut m, CROSS);
        assert_eq!(labels(&m), ["Inv use", "Inv give"]);
        press(&mut m, DOWN); press(&mut m, CROSS);
        assert_eq!((m.note.as_str(), labels(&m)), ("to whom?", vec!["Ann", "Bob"]));
        press(&mut m, DOWN); press(&mut m, CROSS);
        assert_eq!(labels(&m), ["How many?", "OK", "+10", "All 30"]);
        press(&mut m, RIGHT); press(&mut m, RIGHT);
        assert_eq!(press(&mut m, LEFT), None);
        press(&mut m, DOWN); press(&mut m, DOWN); press(&mut m, CROSS);
        assert_eq!(m.items[0].value, json!(12));
        press(&mut m, UP); assert_eq!(press(&mut m, CROSS), None);
        assert_eq!((m.page.as_str(), m.note.as_str(), m.at, labels(&m)), ("Inv give Water to Bob x12", "are you sure?", 0, vec!["No", "Yes"]));
        // sent again unchanged: the question stays; the row changed: back to the list
        assert_eq!(show(&msg, acts(), Some(&m)).note, "are you sure?");
        let less = json!({"action": "inv", "items": [{"slot": 4, "label": "Water", "count": 3}], "nearby": [{"id": 9, "name": "Bob"}]});
        assert!(matches!(show(&less, acts(), Some(&m)).source, Source::Generic(_)));
        let mut no = m.clone();
        assert_eq!(press(&mut no, CROSS), None, "No");
        assert!(matches!(no.source, Source::Generic(_)) && no.at == 0);
        press(&mut m, DOWN);
        assert_eq!(sent(press(&mut m, CROSS)), ("invGive".into(), json!({"slot": 4, "label": "Water", "count": 12, "target": 9})));
        assert!(matches!(m.source, Source::Generic(_)));
        // "All", one of a thing, and nobody near
        press(&mut m, DOWN); press(&mut m, CROSS); press(&mut m, DOWN); press(&mut m, CROSS); press(&mut m, CROSS);
        assert_eq!(m.note, "are you sure?", "one key: no amount asked");
        let mut alone = msg.clone(); alone["nearby"] = json!([]);
        let mut m = show(&alone, acts(), None);
        press(&mut m, CROSS);
        assert!(m.items[1].disabled && m.items[1].value == json!("nobody near"));
        press(&mut m, DOWN);
        assert_eq!(m.at, 0, "greyed out: not reachable");
        assert!(is_danger("sellItem") && is_danger("inv_dar") && is_danger("Drop") && !is_danger("display") && !is_danger("bankOpen") && !is_danger("buy"));
    }

    /// M15b65: picks by place, plain text, on/off, several lists, page actions, what closes and what doesn't.
    #[test]
    fn shapes_of_real_pages() {
        // a question with plain answers
        let mut m = show(&json!({"question": {"id": 3, "text": "Speed limit?", "answers": ["30", "50"]}}), vec![act("answer", &["id", "at"]), act("leave", &[])], None);
        press(&mut m, DOWN);
        assert_eq!(sent(press(&mut m, CROSS)), ("answer".into(), json!({"id": 3, "at": 2})));
        assert_eq!(press(&mut m, CIRCLE), Some(Pick::Close(Some(("leave".into(), json!({}))))));
        // a menu by id and row number; its own close among several; the disabled row keeps its number
        let cbs = || vec![act("menuSelect", &["id", "index"]), act("menuClose", &["id"]), act("dialogClose", &["id"]), act("inventoryClose", &[]), act("inventoryUse", &["slot"]), act("characterSelect", &["citizenid"]), act("characterDelete", &["citizenid"])];
        let menu = json!({"action": "menu", "open": true, "id": "garage", "title": "Garage", "items": [{"label": "A", "disabled": true}, {"label": "B"}, {"label": "C", "right": "$5"}]});
        let mut m = show(&menu, cbs(), None);
        press(&mut m, DOWN); press(&mut m, CROSS);
        assert_eq!(labels(&m), ["Menu select"]);
        assert_eq!(sent(press(&mut m, CROSS)).1, json!({"label": "C", "right": "$5", "id": "garage", "index": 3}));
        assert_eq!(press(&mut m, CIRCLE), Some(Pick::Close(Some(("menuClose".into(), json!({"id": "garage"}))))));
        // a notice doesn't take its place; only its own "open = false" takes it down
        let up = |j: Json, m: &Menu| from_generic("x", &j, cbs(), Some(m), true);
        assert_eq!(up(json!({"action": "items", "list": [{"name": "water", "label": "Water", "by": 1}]}), &m), Update::Keep);
        assert_eq!(up(json!({"action": "prompt", "visible": false}), &m), Update::Keep);
        for off in [json!({"action": "menu", "open": false}), json!({"action": "close"}), json!({"close": true}), json!({"type": "menu:close"}), json!({"menu": false})] { assert_eq!(up(off.clone(), &m), Update::Off, "{off}"); }
        assert_eq!(from_generic("x", &json!({"action": "close"}), cbs(), None, false), Update::Keep);
        // characters, not the longer list of models; delete asks
        let m = match up(json!({"action": "characters", "list": [{"citizenid": "c1", "fullname": "Jo Doe"}], "models": {"m": [{"label": "x"}, {"label": "y"}, {"label": "z"}]}}), &m) { Update::Show(m) => m, u => panic!("{u:?}") };
        assert_eq!(labels(&m), ["Jo Doe"], "another screen that can be used does replace it");
        // two lists with something to do: sections
        let two = json!({"type": "bags", "mine": {"label": "Pockets", "items": [{"slot": 1, "name": "a"}]}, "boot": {"items": [{"slot": 1, "name": "b"}]}});
        assert_eq!(labels(&show(&two, vec![act("inventoryUse", &["slot"])], None)), ["Items", "b", "Pockets", "a"]);
        // on/off: what it becomes
        let mut m = show(&json!({"type": "roster", "rows": [{"id": 5, "name": "Ann", "muted": true}]}), vec![act("roster-mute", &["id", "muted"])], None);
        assert_eq!(sent(press(&mut m, CROSS)).1, json!({"id": 5, "name": "Ann", "muted": false}));
        // the only action lacks a field: said, never sent
        let mut m = show(&json!({"items": [{"name": "Gun"}]}), vec![act("buy", &["sku"])], None);
        assert_eq!((press(&mut m, CROSS), m.note.as_str()), (None, "can't be picked here: needs sku"));
        // the page's own actions, with an amount
        let mut m = show(&json!({"type": "bank", "log": [{"label": "Salary"}]}), vec![act("bank_deposit", &["amount"]), act("bank_list", &["page"])], None);
        assert_eq!(labels(&m), ["Salary", "This page", "Bank deposit"]);
        m.at = 2; press(&mut m, CROSS);
        press(&mut m, UP); // +10000
        press(&mut m, CROSS); press(&mut m, DOWN);
        assert_eq!(sent(press(&mut m, CROSS)), ("bank_deposit".into(), json!({"amount": 10_000})));
        for c in ["close", "closeMenu", "uiClose", "leave", "fechar", "roupas_fechar", "pageLeave", "leavePage", "hideui"] { assert!(is_close(c), "{c}"); }
        for c in ["leaveJob", "cancelOrder", "exitInterview", "believe", "buy"] { assert!(!is_close(c), "{c}"); }
    }

    #[test]
    fn text_is_asked_for() {
        let mut m = show(&json!({"type": "players", "list": [{"id": 4, "name": "Ann"}]}), vec![act("kickPlayer", &["id", "reason"])], None);
        assert_eq!(press(&mut m, CROSS), None);
        assert_eq!(press(&mut m, CROSS), Some(Pick::Type));
        assert_eq!(typed(&mut m, ""), None);
        assert_eq!(typed(&mut m, "spam"), None);
        assert_eq!(m.note, "are you sure?");
        press(&mut m, DOWN);
        assert_eq!(sent(press(&mut m, CROSS)).1, json!({"id": 4, "name": "Ann", "reason": "spam"}));
    }

    /// Whatever a server sends: bounded, no panic.
    #[test]
    fn hostile_pages() {
        let acts = || vec![act("a", &["id", "index", "count", "target"]), act("b", &["x?"]), unknown("c"), act("close", &["id"])];
        let mut deep = json!([{"label": "x"}]);
        for _ in 0..100 { deep = json!({"k": deep}); }
        let many: Vec<Json> = (0..3000).map(|i| json!({"label": format!("{i}\n\u{1}{}", "w".repeat(200)), "count": -1e300, "id": i, "right": "r".repeat(500)})).collect();
        let mut prev: Option<Menu> = None;
        for msg in [deep, json!({"items": many, "nearby": many, "other": {"items": many}}), json!([]), json!(null), json!(7), json!({"items": [1, null, "", {"label": 5}, [], "ok"]}), json!({"action": {}, "type": [], "id": {}, "open": "no", "x": [{"name": "n", "count": 1e308, "action": "a"}]})] {
            for focused in [false, true] {
                if let Update::Show(mut m) = from_generic("o", &msg, acts(), prev.as_ref(), focused) {
                    assert!(m.items.len() <= ROWS + 13);
                    for b in [CROSS, DOWN, CROSS, UP, CROSS, RIGHT, CROSS, LEFT, DOWN, CROSS, CROSS, CIRCLE, UP, CROSS] { press(&mut m, b); assert!(draw(&m).rows.len() < 24); }
                    prev = Some(m);
                }
                if let Update::Show(m) = xel_inventory(&json!({"open": true, "player": msg, "other": msg, "nearby": msg}), prev.as_ref()) { draw(&m); }
            }
        }
    }

    #[test]
    fn xel_inventory_on_the_pad() {
        let msg = json!({"open": true, "player": {"id": "p", "label": "Pockets", "slots": 5, "items": [{"slot": 1, "name": "water", "label": "Water", "count": 3, "usable": true}, {"slot": 2, "name": "key", "label": "Key", "count": 1, "usable": false}]},
            "other": {"id": "b", "label": "Boot", "slots": 9, "items": [{"slot": 6, "name": "rope", "label": "Rope", "count": 1}]}, "nearby": [{"id": 4, "name": "Ann"}]});
        let get = |m: &Json, p: Option<&Menu>| match xel_inventory(m, p) { Update::Show(m) => m, u => panic!("{u:?}") };
        let mut m = get(&msg, None);
        assert_eq!(labels(&m), ["Pockets", "Water", "Key", "Boot", "Rope"]);
        press(&mut m, CROSS);
        assert_eq!(labels(&m), ["Use", "Give", "Put", "Destroy"]);
        assert_eq!(press(&mut m, CROSS), Some(Pick::Emit("xel:inv:use".into(), vec![json!(1)], false)));
        press(&mut m, CROSS); press(&mut m, UP); press(&mut m, CROSS); press(&mut m, RIGHT); press(&mut m, CROSS); press(&mut m, DOWN);
        assert_eq!(press(&mut m, CROSS), Some(Pick::Emit("xel:inv:destroy".into(), vec![json!(1), json!(2)], false)));
        press(&mut m, DOWN); press(&mut m, CROSS);
        assert_eq!(labels(&m), ["Give", "Put", "Destroy"], "a key can't be used");
        press(&mut m, CROSS); press(&mut m, CROSS); press(&mut m, DOWN);
        assert_eq!(press(&mut m, CROSS), Some(Pick::Emit("xel:inv:give".into(), vec![json!(2), json!(1), json!(4)], false)));
        press(&mut m, DOWN); press(&mut m, CROSS);
        assert_eq!(press(&mut m, CROSS), Some(Pick::Emit("xel:inv:move".into(), ["other", "player"].iter().zip([6, 3]).flat_map(|(s, n)| [json!(s), json!(n)]).chain([json!(1)]).collect(), false)));
        assert_eq!(press(&mut m, CIRCLE), Some(Pick::Emit("xel:inv:close".into(), vec![], true)));
        assert_eq!(xel_inventory(&json!({"open": false}), Some(&m)), Update::Off);
        let mut e = get(&json!({"open": true, "player": {"slots": 5, "items": []}, "nearby": []}), Some(&m));
        assert_eq!(e.note, "nothing in it");
        assert_eq!(press(&mut e, CIRCLE), Some(Pick::Emit("xel:inv:close".into(), vec![], true)));
    }
}
