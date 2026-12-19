// SPDX-License-Identifier: GPL-3.0-or-later
//! Built-in pages: a resource whose HTML page the bridge knows well enough to stand in for. The page's side of the talk
//! is done here: it says it is ready, takes the script's messages, draws them as pad panels, and answers with the
//! page's own callbacks, so the resource's scripts run unchanged. What each page is lives in its own file (XEL's:
//! xel_page.rs); this one has what they share. Pure logic, no Lua: `host.rs` carries the messages.
//! Everything in a message comes from a server: every text, list and number is bounded before it is kept or drawn.

use crate::canvas::El;
use crate::host::{Panel, Row, Tone};
use serde_json::Value as Json;

/// What a page asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// One of the page's callbacks, with its data.
    Post(&'static str, Json),
    /// The PS5's keyboard, for the field the cursor is on; `typed` gets the text.
    Type,
    Notify(String, u32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key { Up, Down, Left, Right, Accept, Back, Close, Secondary, Tertiary, PageUp, PageDown, Home, End }

pub trait Page {
    /// Callbacks the script must have registered; without them it isn't the script this page is for.
    fn needs(&self) -> &'static [&'static str];
    fn message(&mut self, m: &Json, now: f64) -> Vec<Act>;
    fn press(&mut self, key: Key, now: f64) -> Vec<Act>;
    fn typed(&mut self, _text: &str, _now: f64) -> Vec<Act> { vec![] }
    /// What became of a `Post`: None, or why it was refused.
    fn reply(&mut self, _route: &str, _error: Option<String>, _now: f64) -> Vec<Act> { vec![] }
    fn tick(&mut self, _now: f64) -> Vec<Act> { vec![] }
    /// The left panel and the one at the top right.
    fn left(&self, now: f64) -> Option<Panel>;
    fn right(&self, _now: f64) -> Option<Panel> { None }
    /// Its left panel is only something to read: any other resource's goes before it.
    fn quiet(&self) -> bool { false }
    /// `input.text(true)` from its script means the player is to type (the keyboard goes up). Otherwise the script only
    /// reads keys for its page, and the page asks for the keyboard itself.
    fn script_types(&self) -> bool { false }
}

/// The page for a resource, if there is one. `keys`: what each PC key is on the pad.
pub fn page_for(resource: &str, keys: &crate::keymap::Map) -> Option<Box<dyn Page>> {
    crate::xel_page::page_for(resource, keys)
}

pub const COLS: usize = 46;

/// The panel font has no letters outside ASCII: the nearest one, so that "Prénom" doesn't come out as "Pr?nom".
pub fn plain(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        let r = match c {
            ' '..='~' => { o.push(c); continue }
            'À'..='Å' | 'Ā' | 'Ă' | 'Ą' => "A", 'à'..='å' | 'ā' | 'ă' | 'ą' => "a", 'Æ' => "AE", 'æ' => "ae", 'Ç' | 'Ć' | 'Č' => "C", 'ç' | 'ć' | 'č' => "c",
            'È'..='Ë' | 'Ē' | 'Ę' | 'Ě' => "E", 'è'..='ë' | 'ē' | 'ę' | 'ě' => "e", 'Ì'..='Ï' | 'Ī' | 'İ' => "I", 'ì'..='ï' | 'ī' | 'ı' => "i",
            'Ñ' | 'Ń' | 'Ň' => "N", 'ñ' | 'ń' | 'ň' => "n", 'Ò'..='Ö' | 'Ø' | 'Ō' | 'Ő' => "O", 'ò'..='ö' | 'ø' | 'ō' | 'ő' => "o", 'Œ' => "OE", 'œ' => "oe",
            'Ù'..='Ü' | 'Ū' | 'Ů' | 'Ű' => "U", 'ù'..='ü' | 'ū' | 'ů' | 'ű' => "u", 'Ý' | 'Ÿ' => "Y", 'ý' | 'ÿ' => "y", 'ß' => "ss", 'Ł' => "L", 'ł' => "l",
            'Ś' | 'Š' | 'Ş' => "S", 'ś' | 'š' | 'ş' => "s", 'Ź' | 'Ż' | 'Ž' => "Z", 'ź' | 'ż' | 'ž' => "z", 'Ğ' => "G", 'ğ' => "g", 'Ř' => "R", 'ř' => "r",
            'Ď' | 'Đ' => "D", 'ď' | 'đ' => "d", 'Ť' | 'Ţ' => "T", 'ť' | 'ţ' => "t", '\u{2018}' | '\u{2019}' => "'", '\u{201c}' | '\u{201d}' | '«' | '»' => "\"",
            '\u{2013}' | '\u{2014}' | '\u{2212}' | '\u{2011}' => "-", '…' => "...", '×' => "x", '·' | '•' => "-", '€' => "EUR", '£' => "GBP", '¡' => "!", '¿' => "?", '°' => "deg",
            '←' => "Left", '→' => "Right", '↑' => "Up", '↓' => "Down", '\u{a0}' | '\u{202f}' | '\u{2009}' | '\n' | '\t' => " ",
            c if c.is_control() || ('\u{200b}'..='\u{200f}').contains(&c) || ('\u{202a}'..='\u{202e}').contains(&c) || c == '\u{feff}' => "",
            _ => "?",
        };
        o.push_str(r);
    }
    o
}

/// A value as text, as a page writes it: a thing by its label or name; at most `n` letters.
pub fn text(v: &Json, n: usize) -> String {
    let s = match v {
        Json::String(s) => s.chars().take(n).collect(),
        Json::Number(x) => x.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 1e15).map_or_else(|| x.to_string(), |f| format!("{f:.0}")),
        Json::Bool(b) => b.to_string(),
        Json::Object(o) => match o.get("label").or(o.get("name")) { Some(Json::String(s)) => s.chars().take(n).collect(), _ => String::new() },
        _ => String::new(),
    };
    s.chars().take(n).collect()
}
pub fn num(v: &Json, d: f64) -> f64 {
    match v { Json::String(s) => s.trim().parse().ok(), v => v.as_f64() }.filter(|x: &f64| x.is_finite()).unwrap_or(d)
}
pub fn list(v: &Json) -> &[Json] { v.as_array().map_or(&[], |a| a.as_slice()) }
pub fn is(v: &Json) -> bool { *v == Json::Bool(true) }
/// The same value (1 and 1.0 are).
pub fn same(a: &Json, b: &Json) -> bool { a == b || matches!((a.as_f64(), b.as_f64()), (Some(x), Some(y)) if x == y) }

/// Words broken into lines of `w` letters, at most `most` of them (the last one then ends in "..").
pub fn wrap(s: &str, w: usize, most: usize) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for word in plain(s).split_whitespace() {
        let mut word = word.to_owned();
        loop {
            let room = out.last().map_or(0, |l| w.saturating_sub(l.len() + 1));
            if word.len() <= room { let l = out.last_mut().unwrap(); if !l.is_empty() { l.push(' '); } l.push_str(&word); break; }
            if out.len() >= most { if let Some(l) = out.last_mut() { l.truncate(w.saturating_sub(2)); l.push_str(".."); } return out; }
            if word.len() <= w { out.push(word); break; }
            let rest = word.split_off(w); // `plain` left only ASCII
            out.push(word);
            word = rest;
        }
    }
    out
}
pub fn cut(s: &str, w: usize) -> String { cut_to(s, w, wide()) }

/// The PS5 shows panels as text of its HUD, whose letters are narrower than a column (Duo's report 0x66).
static WIDE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn set_wide(on: bool) { WIDE.store(on, std::sync::atomic::Ordering::Relaxed); }
pub fn wide() -> bool { WIDE.load(std::sync::atomic::Ordering::Relaxed) }
/// What the Duo keeps of one span (NP_SPANT).
pub const SPAN: usize = 48;
/// How wide a letter of the HUD text is, in tenths of a canvas unit: measured on the PS5 for 0 M W n i and whole lines
/// (2026-12-18), rounded up for the rest. A column is 292.
fn width(c: char) -> usize {
    match c {
        'i' | 'l' | 'j' | '.' | ',' | ':' | ';' | '\'' | '!' | '|' | 'I' => 100,
        ' ' | 'f' | 't' | 'r' | '(' | ')' | '[' | ']' | '-' | '/' | '"' => 140,
        'M' | 'W' | 'm' | 'w' | '@' | '%' | '#' => 290,
        'A'..='Z' => 250,
        '0'..='9' => 212,
        'a'..='z' => 200,
        _ => 292,
    }
}
/// `s` made to fit `w` columns: ".." at the end when it doesn't.
pub fn cut_to(s: &str, w: usize, wide: bool) -> String {
    let s = plain(s);
    if s.len() <= w { return s; }
    if !wide { return format!("{}..", &s[..w.saturating_sub(2)]); }
    let room = w * 292;
    if s.len() <= SPAN && s.chars().map(width).sum::<usize>() <= room { return s; }
    let (mut at, mut sum) = (0, 2 * width('.'));
    for c in s.chars() {
        sum += width(c);
        if sum > room || at + 2 >= SPAN { break; }
        at += 1;
    }
    format!("{}..", s[..at].trim_end())
}

/// "[#####.....]" for 0 to 1.
pub fn bar(share: f64, w: usize) -> String {
    let n = (share.clamp(0.0, 1.0) * w as f64).round() as usize;
    format!("[{}{}]", "#".repeat(n), ".".repeat(w - n))
}

pub const TEXT: Tone = Tone::Named(0);
pub const HEAD: Tone = Tone::Named(1);
pub const DIM: Tone = Tone::Named(2);
pub const VALUE: Tone = Tone::Named(3);
pub const GOOD: Tone = Tone::Named(4);
pub const WARN: Tone = Tone::Named(5);
pub const ACCENT: Tone = Tone::Named(6);
pub const RED: Tone = Tone::Named(7);

/// A panel put together line by line.
pub struct Draw { pub p: Panel, els: Vec<El>, pub place: crate::canvas::Place }
impl Draw {
    pub fn new(cols: usize) -> Draw { Draw { p: Panel { columns: cols as u16, rows: vec![], look: vec![] }, els: vec![], place: crate::canvas::Place::List } }
    fn w(&self) -> usize { self.p.columns as usize }
    pub fn row(&mut self, band: u8, spans: Vec<(usize, String, Tone)>) { self.els.push(El::Row(band, spans.clone())); self.line(band, spans); }
    fn line(&mut self, band: u8, spans: Vec<(usize, String, Tone)>) {
        // the last look at every text: only letters the panel has, and none past its edge
        let w = self.w();
        self.p.rows.push(Row { band, spans: spans.into_iter().filter(|s| s.0 < w).map(|(c, t, n)| { let mut t = plain(&t); t.truncate(if wide() { SPAN } else { w - c }); (c as u16, t, n) }).filter(|s| !s.1.is_empty()).take(6).collect() });
    }
    /// Left words, and others at the right edge; the left ones stop before them.
    pub fn pair(&mut self, band: u8, at: usize, left: &str, a: Tone, right: &str, b: Tone) { self.els.push(El::Pair(left.to_owned(), a, right.to_owned(), b)); self.two(band, at, left, a, right, b); }
    fn two(&mut self, band: u8, at: usize, left: &str, a: Tone, right: &str, b: Tone) {
        let r = cut(right, self.w() / 2);
        let to = self.w().saturating_sub(r.len() + 1);
        self.line(band, vec![(at, cut(left, to.saturating_sub(at + 1)), a), (to, r, b)]);
    }
    pub fn title(&mut self, t: &str, aside: &str) { self.els.push(El::Title(t.to_owned(), aside.to_owned())); self.two(1, 0, t, HEAD, aside, DIM); }
    pub fn say(&mut self, t: &str, tone: Tone, most: usize) { self.els.push(El::Say(t.to_owned(), tone, most)); for l in wrap(t, self.w() - 1, most) { self.line(0, vec![(0, l, tone)]); } }
    /// A part of a list, the chosen row in it; with how much is above and below.
    pub fn rows<T>(&mut self, all: &[T], at: usize, most: usize, mut each: impl FnMut(&T) -> (String, Tone, String, Tone)) {
        let first = at.saturating_sub(most / 2).min(all.len().saturating_sub(most));
        for (i, x) in all.iter().enumerate().skip(first).take(most) {
            let (l, a, r, b) = each(x);
            self.two(if i == at { 2 } else { 0 }, 1, &l, a, &r, b);
        }
        self.els.push(El::Rows(all.iter().map(each).collect(), at, most));
    }
    pub fn done(mut self) -> Option<Panel> {
        if crate::canvas::on() && self.p.look.is_empty() && self.p.columns as usize >= COLS {
            use crate::canvas::{page, page_at, Place};
            self.p.look = match self.place { Place::List => page(&self.els), Place::Middle => page_at(&self.els, 560.0, 480.0, self.place), Place::Low => page_at(&self.els, 573.0, 454.0, self.place) };
        }
        Some(self.p)
    }
}

/// One step through a list of `n`, past rows that can't be chosen; by one it goes round, by more it stops at the ends.
pub fn walk(at: usize, n: usize, by: i64, open: impl Fn(usize) -> bool) -> usize {
    if n == 0 { return 0; }
    let (n, at0) = (n as i64, at as i64);
    let mut i = at0 + by;
    if by.abs() > 1 { i = i.clamp(0, n - 1); }
    for _ in 0..n {
        let k = i.rem_euclid(n);
        if open(k as usize) { return k as usize; }
        // at an end, look back towards where we were
        i = if by.abs() > 1 { if by > 0 { k - 1 } else { k + 1 } } else { k + by.signum() };
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn words_are_folded_wrapped_and_bounded() {
        assert_eq!(plain("Prénom… Œuf × 2 →\u{202e}\u{0}x"), "Prenom... OEuf x 2 Rightx");
        assert_eq!(wrap("aa bb cc dd", 5, 2), ["aa bb", "cc dd"]);
        assert_eq!(wrap("aa bb cc dd ee", 5, 2), ["aa bb", "cc .."]);
        assert_eq!(wrap(&"x".repeat(1000), 10, 3).len(), 3);
        assert_eq!(wrap("", 10, 3).len(), 0);
        assert_eq!(cut_to("abcdefgh", 5, false), "abc..");
        // HUD text: more letters fit, never more than measured
        assert_eq!(cut_to("illicit", 5, true), "illicit");
        assert_eq!(cut_to("WWWWWWWW", 5, true), "WWWW..");
        let name = "Someone nearby says a whole line of words here";
        assert!(name.chars().map(width).sum::<usize>() >= 7424, "measured: 742.4");
        assert!(cut_to(name, 30, true).len() > 44 && cut_to(&name.repeat(3), 46, true).len() == SPAN);
        assert!(cut_to(&name.repeat(3), 20, true).len() < 40);
        assert_eq!(bar(f64::NAN.max(0.5), 4), "[##..]");
    }
    #[test]
    fn walking_skips_what_is_shut() {
        let open = |i: usize| i != 1 && i != 4;
        assert_eq!(walk(0, 5, 1, open), 2);
        assert_eq!(walk(3, 5, 1, open), 0);
        assert_eq!(walk(0, 5, -1, open), 3);
        assert_eq!(walk(0, 5, 8, open), 3);
        assert_eq!(walk(3, 5, -8, open), 0);
        assert_eq!(walk(2, 5, 1, |_| false), 2);
        assert_eq!(walk(0, 0, 1, |_| true), 0);
    }
}
