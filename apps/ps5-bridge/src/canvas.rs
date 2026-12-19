// SPDX-License-Identifier: GPL-3.0-or-later
//! The PC look for the built-in pages: boxes, XEL's own font (Barlow Condensed, OFL) and its item drawings as vector
//! shapes, which the game side draws in the HUD's movie (CMD 68/69, np_canvas.h). No pictures and no textures.
//! art/font.bin and art/icons.bin are made from XEL's files by tools (fontgen.py, icongen.py). Lengths here are those of
//! a 1600 x 900 screen; what goes out is 3840 x 2160.

use crate::host::Tone;
use std::collections::BTreeMap;
#[cfg(not(test))]
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

pub const CMD_SLOT: u8 = 68;
pub const CMD_SEE: u8 = 69;
/// PS5 -> bridge: u8 state (1 ready, 255 can't), u8 slots, u8 0, then u16 hash of what stands in each slot.
pub const T_CANVAS: u8 = 0x6c;
pub const SLOTS: usize = 88;
const FULL: usize = 1190; // of a slot's stream; np_canvas.h: NPC_MAX 1200
/// The right surface's first slot; the left one has those before it.
pub const RIGHT: u8 = 70;
/// A card at the bottom right has its last piece here: it lies over the prompt, which is then not drawn (right surface on top).
pub const CARD: u8 = RIGHT - 1;
pub const PROMPT: u8 = RIGHT + 12;
/// A drawing: slot and stream, in order.
pub type Look = Vec<(u8, Vec<u8>)>;

#[cfg(not(test))]
static ON: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
thread_local! { static ON_T: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
/// Whether the PS5 in use can draw this: then the pages make it.
#[cfg(not(test))]
pub fn on() -> bool { ON.load(Relaxed) }
#[cfg(not(test))]
pub fn set_on(v: bool) { ON.store(v, Relaxed); }
#[cfg(test)]
pub fn on() -> bool { ON_T.with(|o| o.get()) }
#[cfg(test)]
pub fn set_on(v: bool) { ON_T.with(|o| o.set(v)); }

pub type Rgba = (u8, u8, u8, u8);
pub const WHITE: Rgba = (255, 255, 255, 255);
pub const INK: Rgba = (42, 43, 66, 255); // --surface of the game skin
pub const SURFACE: Rgba = (42, 43, 66, 250);
pub const GLASS: Rgba = (92, 82, 98, 196);
pub const TILE: Rgba = (255, 255, 255, 30);
pub const EMPTY: Rgba = (255, 255, 255, 14);
pub const CHOSEN: Rgba = (248, 246, 249, 255);
pub const SOFT: Rgba = (206, 202, 214, 255);
pub const PINK: Rgba = (242, 156, 189, 255);
pub const AMBER: Rgba = (255, 177, 92, 255);

struct Glyph { wide: f32, ops: &'static [u8] }
struct Sign { fill: Rgba, width: u8, line: [u8; 3], ops: &'static [u8] }
struct Art { signs: BTreeMap<&'static str, Vec<Sign>>, font: [BTreeMap<u32, Glyph>; 3], icons: BTreeMap<&'static str, Vec<([u8; 3], &'static [u8])>> }
fn art() -> &'static Art {
    static A: OnceLock<Art> = OnceLock::new();
    A.get_or_init(|| {
        let u = |b: &[u8], p: usize| u16::from_le_bytes([b[p], b[p + 1]]) as usize;
        let (b, mut p): (&'static [u8], usize) = (include_bytes!("art/font.bin"), 0);
        let mut face = || {
            let n = u(b, p);
            p += 2;
            (0..n).map(|_| { let (c, w, l) = (u(b, p), u(b, p + 2), u(b, p + 4)); p += 6 + l; (c as u32, Glyph { wide: w as f32 / 8000.0, ops: &b[p - l..p] }) }).collect()
        };
        let font = [face(), face(), face()];
        let (b, mut p): (&'static [u8], usize) = (include_bytes!("art/icons.bin"), 0);
        let mut icons = BTreeMap::new();
        while p < b.len() {
            let n = b[p] as usize;
            let name = std::str::from_utf8(&b[p + 1..p + 1 + n]).unwrap_or("");
            let layers = b[p + 1 + n];
            p += 2 + n;
            icons.insert(name, (0..layers).map(|_| { let l = u(b, p + 3); let c = [b[p], b[p + 1], b[p + 2]]; p += 5 + l; (c, &b[p - l..p]) }).collect());
        }
        let (b, mut p): (&'static [u8], usize) = (include_bytes!("art/signs.bin"), 0);
        let mut signs = BTreeMap::new();
        while p < b.len() {
            let n = b[p] as usize;
            let name = std::str::from_utf8(&b[p + 1..p + 1 + n]).unwrap_or("");
            let layers = b[p + 1 + n];
            p += 2 + n;
            signs.insert(name, (0..layers).map(|_| { let l = u(b, p + 8); let s = Sign { fill: (b[p], b[p + 1], b[p + 2], b[p + 3]), width: b[p + 4], line: [b[p + 5], b[p + 6], b[p + 7]], ops: &b[p + 10..p + 10 + l] }; p += 10 + l; s }).collect());
        }
        Art { font, icons, signs }
    })
}

/// XEL's drawing for an item (icons.js: ITEM_WORDS), "*" before a coloured one.
pub fn item_icon(name: &str) -> String {
    const W: &[(&str, &str)] = &[
        ("ammo bullet shell round magazine clip", "*ammo"), ("rifle shotgun smg carbine", "*rifle"), ("flashbang flash_bang stungrenade stun_grenade", "*flashbang"), ("pistol gun revolver taser", "*gun"), ("machete", "*machete"),
        ("knife blade dagger", "*knife"), ("molotov", "*molotov"), ("sticky explosive c4", "*charge"), ("bomb grenade", "*bomb"), ("golf", "*golfclub"), ("^bat$ _bat$ baseball baton club", "*club"), ("cuff", "*cuffs"), ("binocular", "*binoculars"),
        ("lockpick lock_pick picklock", "*pick"), ("idcard id_card license licence passport badge", "*id"), ("card", "*card"), ("fishingrod fishing_rod ^rod$", "*rod"), ("key", "*key"), ("phone tablet", "*phone"), ("radio walkie", "*radio"),
        ("cola soda", "*cola"), ("water juice lemonade drink", "*water"), ("coffee tea", "*coffee"), ("beer wine whisk vodka rum tequila alcohol", "*beer"), ("sandwich toast", "*sandwich"), ("burger taco pizza hotdog hot_dog meal donut", "*food"),
        ("bread", "*bread"), ("apple orange lime fruit mango banana", "*fruit"), ("fish shrimp crab", "*fish"), ("bandage gauze plaster", "*bandage"), ("defib", "*defib"), ("medkit med_kit firstaid first_aid medic", "*medkit"),
        ("pill painkiller aspirin antibiotic", "*pills"), ("toolbox repair toolkit", "*toolbox"), ("hammer", "*hammer"), ("crowbar", "*crowbar"), ("wrench tool screwdriver drill", "*tool"), ("cash money bill marked dirty", "*cash"),
        ("weed leaf seed plant cannabis", "*leaf"), ("coke cocaine meth powder heroin", "*powder"), ("bag", "*bag"), ("note paper document receipt map contract ticket flyer", "*paper"), ("fuel petrol gascan gas_can jerry", "fuel"), ("lighter match", "*flame"),
        ("cigar smoke joint", "smoke"), ("watch", "*watch"), ("ring jewel necklace diamond chain", "ring"), ("shirt vest armor armour jacket clothes", "shirt"), ("ore iron steel scrap metal gold copper stone", "*ore"), ("rope tape wire cable", "*rope"),
        ("mask", "mask"), ("flashlight flash_light torch lamp", "*light"),
    ];
    let n = name.to_lowercase();
    let hit = |w: &str| match (w.strip_prefix('^'), w.strip_suffix('$')) { (Some(a), Some(_)) => n == a.trim_end_matches('$'), (None, Some(b)) => n.ends_with(b), _ => n.contains(w) };
    W.iter().find(|x| x.0.split(' ').any(hit)).map_or("parcel", |x| x.1).to_owned()
}
/// The light at the bottom of a tile, by kind of item.
pub fn kind_colour(kind: &str) -> Rgba {
    match kind { "food" => (240, 187, 124, 255), "drink" => (111, 220, 214, 255), "care" => (242, 156, 189, 255), "weapon" => (240, 138, 126, 255), "gear" => (169, 155, 245, 255), _ => (240, 210, 122, 255) }
}

fn px(v: f32) -> [u8; 2] { ((v * 2.4).round().clamp(-32000.0, 32000.0) as i16).to_le_bytes() }
/// A letter our font has: itself, or the plain one it stands for.
fn letters(s: &str) -> Vec<(char, &'static str)> { s.chars().map(|c| (c, "")).collect() }

#[derive(Clone, Copy, PartialEq)]
pub enum At { Left, Mid, Right }

/// Puts a drawing together, slot by slot: `to` says where the next things go and how far they may spill.
pub struct Pen { out: BTreeMap<u8, Vec<u8>>, slot: u8, end: u8, fill: Option<Rgba> }
impl Pen {
    pub fn new() -> Pen { Pen { out: BTreeMap::new(), slot: 0, end: 1, fill: None } }
    pub fn to(&mut self, slot: u8, slots: u8) { (self.slot, self.end, self.fill) = (slot, (slot + slots).min(SLOTS as u8), None); }
    fn put(&mut self, c: Rgba, ops: &[u8]) {
        let have = self.out.get(&self.slot).map_or(0, |b| b.len());
        if have + ops.len() + 5 > FULL { if self.slot + 1 >= self.end { return; } self.slot += 1; self.fill = None; }
        let b = self.out.entry(self.slot).or_default();
        if self.fill != Some(c) { b.extend_from_slice(&[1, c.0, c.1, c.2, c.3]); self.fill = Some(c); }
        b.extend_from_slice(ops);
    }
    /// The next shape lies over the last in the same colour: one fill would leave a hole where they cross.
    pub fn over(&mut self) { self.fill = None; }
    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: Rgba) {
        if w <= 0.2 || h <= 0.2 || c.3 == 0 { return; }
        let mut b = vec![3];
        // both edges rounded, so that neighbours meet
        let (x1, y1) = (x + w, y + h);
        let d = |a: f32, b: f32| (((b * 2.4).round() - (a * 2.4).round()).max(1.0) as i16).to_le_bytes();
        for v in [px(x), px(y), d(x, x1), d(y, y1)] { b.extend_from_slice(&v); }
        self.put(c, &b);
    }
    pub fn round(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgba) {
        let mut b = vec![4];
        for v in [px(x), px(y), px(w.max(0.5)), px(h.max(0.5)), px(r * 2.0)] { b.extend_from_slice(&v); }
        self.put(c, &b);
    }
    pub fn frame(&mut self, x: f32, y: f32, w: f32, h: f32, t: f32, c: Rgba) {
        self.rect(x, y, w, t, c); self.rect(x, y + h - t, w, t, c); self.rect(x, y + t, t, h - 2.0 * t, c); self.rect(x + w - t, y + t, t, h - 2.0 * t, c);
    }
    /// Straight-edged shape.
    pub fn poly(&mut self, p: &[(f32, f32)], c: Rgba) {
        let Some(o) = p.first() else { return };
        let most = p.iter().flat_map(|q| [(q.0 - o.0).abs(), (q.1 - o.1).abs()]).fold(0.1f32, f32::max);
        let s = most * 2.4 / 126.0;
        let mut b = vec![2];
        b.extend_from_slice(&px(o.0)); b.extend_from_slice(&px(o.1)); b.extend_from_slice(&((s * 256.0).ceil() as u16).to_le_bytes());
        let s = (s * 256.0).ceil() / 256.0;
        b.extend_from_slice(&[0x40, 0, 0, 0x80 | p.len().min(60) as u8]);
        for q in p.iter().skip(1).take(59).chain([o]) { b.push(((q.0 - o.0) * 2.4 / s).round() as i8 as u8); b.push(((q.1 - o.1) * 2.4 / s).round() as i8 as u8); }
        self.put(c, &b);
    }
    /// The dark tag with a slanted left edge that values stand in; `x1` is its right edge.
    pub fn tag(&mut self, x1: f32, mid: f32, t: &str, size: f32, c: Rgba) {
        let (w, h) = (text_width(t, size, 1) + 16.0, size * 1.42);
        let (x0, y0, y1) = (x1 - w, mid - h / 2.0, mid + h / 2.0);
        self.poly(&[(x0, y0), (x1, y0), (x1, y1), (x0 - 7.0, y1)], SURFACE);
        self.text(x1 - 8.0, mid, size, 1, c, At::Right, t, w);
    }
    fn path(&mut self, x: f32, y: f32, s: f32, ops: &[u8], c: Rgba) {
        let mut b = vec![2];
        b.extend_from_slice(&px(x)); b.extend_from_slice(&px(y)); b.extend_from_slice(&((s * 2.4 * 256.0).round().clamp(1.0, 65535.0) as u16).to_le_bytes());
        b.extend_from_slice(ops);
        self.put(c, &b);
    }
    /// One line, its capitals centred on `mid`; what is wider than `most` is cut. Gives the width.
    #[allow(clippy::too_many_arguments)]
    pub fn text(&mut self, x: f32, mid: f32, size: f32, bold: usize, c: Rgba, at: At, t: &str, most: f32) -> f32 {
        let t = fit(t, size, bold, most);
        let w = text_width(&t, size, bold);
        let mut x = match at { At::Left => x, At::Mid => x - w / 2.0, At::Right => x - w };
        let base = mid + size * 0.35;
        for (ch, _) in letters(&t) {
            let g = glyph(ch, bold);
            if !g.ops.is_empty() { self.path(x, base, size / 125.0, g.ops, c); }
            x += g.wide * size;
        }
        w
    }
    /// The same with a dark line under it, for words that stand on the game itself.
    #[allow(clippy::too_many_arguments)]
    pub fn shaded(&mut self, x: f32, mid: f32, size: f32, bold: usize, c: Rgba, at: At, t: &str, most: f32) -> f32 {
        self.text(x + size * 0.055, mid + size * 0.065, size, bold, (INK.0, INK.1, INK.2, 235), at, t, most);
        self.text(x, mid, size, bold, c, at, t, most)
    }
    /// One of XEL's pictures, its middle at x, y; `c` colours the plain ones.
    pub fn icon(&mut self, name: &str, x: f32, y: f32, size: f32, c: Rgba) {
        let a = art();
        let plain = !name.starts_with('*');
        let Some(l) = a.icons.get(name).or_else(|| a.icons.get("parcel")) else { return };
        for (rgb, ops) in l { self.path(x, y, size / 240.0, ops, if plain { c } else { (rgb[0], rgb[1], rgb[2], 255) }); }
    }
    /// A picture of the driving school's signs, `size` wide; false: there is none of that name.
    pub fn sign(&mut self, name: &str, x: f32, y: f32, size: f32) -> bool {
        let Some(l) = art().signs.get(name) else { return false };
        for s in l {
            // the line belongs to one shape: both go into one piece, and off again after it
            let mut b = vec![5, (s.width as f32 / 1000.0 * size * 2.4 * 4.0).round().min(255.0) as u8, s.line[0], s.line[1], s.line[2], 2];
            b.extend_from_slice(&px(x)); b.extend_from_slice(&px(y)); b.extend_from_slice(&((size * 2.4 / 200.0 * 256.0).round() as u16).to_le_bytes());
            b.extend_from_slice(s.ops);
            b.extend_from_slice(&[5, 0, 0, 0, 0]);
            self.fill = None;
            self.put(s.fill, &b);
            self.fill = None;
        }
        if name == "stop" { self.text(x, y - size * 0.06, size * 0.26, 1, WHITE, At::Mid, "STOP", size); }
        true
    }
    /// A thin line through points.
    pub fn wave(&mut self, pts: &[(f32, f32)], width: f32, c: Rgba) {
        let (Some(a), Some(z)) = (pts.first(), pts.last()) else { return };
        let (ox, s) = ((a.0 + z.0) / 2.0, (z.0 - a.0).abs().max(1.0) * 2.4 / 250.0);
        let mut b = vec![5, (width * 9.6).round().clamp(1.0, 255.0) as u8, c.0, c.1, c.2, 2];
        b.extend_from_slice(&px(ox)); b.extend_from_slice(&px(a.1)); b.extend_from_slice(&((s * 256.0).round() as u16).to_le_bytes());
        for (i, q) in pts.iter().take(60).enumerate() { if i < 2 { b.push(if i == 0 { 0x40 } else { 0x80 | (pts.len().min(60) - 1) as u8 }); } b.push(((q.0 - ox) * 2.4 / s).round() as i8 as u8); b.push(((q.1 - a.1) * 2.4 / s).round() as i8 as u8); }
        b.extend_from_slice(&[5, 0, 0, 0, 0]);
        self.fill = None;
        self.put((0, 0, 0, 0), &b);
        self.fill = None;
    }
    /// A pad button as XEL shows keys: a white pill; the PS5's four signs are drawn.
    pub fn button(&mut self, x: f32, mid: f32, name: &str, h: f32) -> f32 {
        let sign = matches!(name, "X" | "O" | "Square" | "Triangle");
        let w = if sign { h } else { (text_width(name, h * 0.56, 1) + h * 0.62).max(h) };
        self.round(x - 1.0, mid - h / 2.0 - 1.0, w + 2.0, h + 2.0, h / 2.0 + 1.0, INK);
        self.round(x, mid - h / 2.0, w, h, h / 2.0, WHITE);
        let (c, r, t) = (x + w / 2.0, h * 0.26, h * 0.1);
        match name {
            "X" => for s in [1.0f32, -1.0] { let k = t * 0.7; self.poly(&[(c - r, mid - s * r - s * k), (c + r, mid + s * r - s * k), (c + r, mid + s * r + s * k), (c - r, mid - s * r + s * k)], INK); },
            "O" => { self.round(c - r, mid - r, 2.0 * r, 2.0 * r, r, INK); let q = r - t; self.round(c - q, mid - q, 2.0 * q, 2.0 * q, q, WHITE); }
            "Square" => { self.rect(c - r, mid - r, 2.0 * r, 2.0 * r, INK); let q = r - t; self.rect(c - q, mid - q, 2.0 * q, 2.0 * q, WHITE); }
            "Triangle" => { self.poly(&[(c, mid - r * 1.15), (c + r * 1.15, mid + r * 0.85), (c - r * 1.15, mid + r * 0.85)], INK); self.poly(&[(c, mid - r * 0.55), (c + r * 0.62, mid + r * 0.5), (c - r * 0.62, mid + r * 0.5)], WHITE); }
            t => { self.text(c, mid, h * 0.56, 1, INK, At::Mid, t, 200.0); }
        }
        w
    }
    /// "Play (X)   Delete (Square)": the words, each with its button, from `x` on.
    pub fn hints(&mut self, mut x: f32, mid: f32, all: &[(String, String)], centred: bool) {
        let size = 20.0;
        if centred { x -= all.iter().map(|(b, w)| text_width(&w.to_uppercase(), size, 1) + 9.0 + if b.len() < 2 || b == "Square" || b == "Triangle" { 27.0 } else { text_width(b, 15.0, 1) + 17.0 } + 24.0).sum::<f32>() / 2.0 - 12.0; }
        for (b, w) in all {
            x += self.shaded(x, mid, size, 1, WHITE, At::Left, &w.to_uppercase(), 260.0) + 9.0;
            x += self.button(x, mid, b, 27.0) + 24.0;
        }
    }
    pub fn gauge(&mut self, x: f32, y: f32, w: f32, h: f32, part: f32, c: Rgba) {
        self.rect(x, y, w, h, (24, 24, 36, 190));
        self.rect(x + 1.0, y + 1.0, w - 2.0, h - 2.0, (170, 168, 182, 170));
        self.rect(x + 1.0, y + 1.0, (w - 2.0) * part.clamp(0.0, 1.0), h - 2.0, c);
    }
    pub fn done(self) -> Look { self.out.into_iter().collect() }
}
fn glyph(c: char, bold: usize) -> &'static Glyph {
    static NONE: Glyph = Glyph { wide: 0.3, ops: &[] };
    let a = art();
    let plain = crate::pages::plain(&c.to_string()).chars().next().unwrap_or('?');
    // the money font (2) has few letters: the rest come from the bold one
    let faces: &[usize] = match bold { 0 => &[0], 1 => &[1], _ => &[2, 1] };
    [c, plain, '?'].iter().find_map(|c| faces.iter().find_map(|f| a.font[*f].get(&(*c as u32)))).unwrap_or(&NONE)
}
pub fn text_width(t: &str, size: f32, bold: usize) -> f32 { t.chars().map(|c| glyph(c, bold).wide).sum::<f32>() * size }
pub fn fit(t: &str, size: f32, bold: usize, most: f32) -> String {
    if text_width(t, size, bold) <= most { return t.to_owned(); }
    let mut s = t.to_owned();
    while s.pop().is_some() { let x = format!("{}…", s.trim_end()); if text_width(&x, size, bold) <= most { return x; } }
    s
}
/// Words over lines of `most`; the last one ends in "…" when there is more.
pub fn lines(t: &str, size: f32, bold: usize, most: f32, n: usize) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for part in t.split('\n') {
        let mut l = String::new();
        for w in part.split_whitespace() {
            let x = if l.is_empty() { w.to_owned() } else { format!("{l} {w}") };
            if l.is_empty() || text_width(&x, size, bold) <= most { l = x; } else { out.push(std::mem::replace(&mut l, w.to_owned())); }
        }
        if !l.is_empty() { out.push(l); }
    }
    if out.len() > n { out.truncate(n); if let Some(l) = out.last_mut() { l.push('…'); if text_width(l, size, bold) > most { let t = l.trim_end_matches('…').to_owned(); *l = fit(&format!("{t} ………"), size, bold, most); } } }
    out
}
pub fn tone(t: Tone) -> Rgba {
    match t {
        Tone::Named(2) => SOFT, Tone::Named(4) => (127, 217, 122, 255), Tone::Named(5) => AMBER, Tone::Named(6) => PINK, Tone::Named(7) => (255, 143, 160, 255), Tone::Named(_) => WHITE,
        Tone::Rgb(r, g, b) => (r, g, b, 255),
    }
}

// ---- a whole page from what it says

/// XEL's money disc: a ring with its picture.
pub fn disc(p: &mut Pen, x: f32, y: f32, d: f32, icon: &str, c: Rgba) {
    let r = d / 2.0;
    if d > 24.0 { p.round(x - r, y - r, d, d, r, (30, 29, 40, 205)); let q = r - 4.0; p.round(x - q, y - q, 2.0 * q, 2.0 * q, q, (84, 80, 92, 160)); }
    else { p.round(x - r, y - r, d, d, r, (64, 64, 70, 210)); }
    p.icon(icon, x, y, 14.0, c);
}

/// One thing of a page, in the order it was said (pages.rs: `Draw`).
#[derive(Clone, Debug)]
pub enum El {
    Title(String, String),
    Say(String, Tone, usize),
    Pair(String, Tone, String, Tone),
    /// A list: every row's words and value, the chosen one, how many fit.
    Rows(Vec<(String, Tone, String, Tone)>, usize, usize),
    Row(u8, Vec<(usize, String, Tone)>),
}
/// "X Select  O Close" as buttons and words; None: it is something else.
fn buttons(t: &str) -> Option<Vec<(String, String)>> {
    const B: [&str; 8] = ["X", "O", "Square", "Triangle", "L1", "R1", "Left/Right", "Up/Down"];
    if !B.iter().any(|b| t.starts_with(&format!("{b} "))) { return None; }
    let all: Vec<_> = t.split("  ").filter(|p| !p.trim().is_empty()).map(|p| p.trim().split_once(' ').map(|(b, w)| (b.to_owned(), w.to_owned()))).collect::<Option<_>>()?;
    all.iter().all(|(b, _)| B.contains(&b.as_str())).then_some(all)
}
fn is_bar(t: &str) -> Option<f32> {
    let i = t.strip_prefix('[')?.strip_suffix(']')?;
    if i.is_empty() || !i.bytes().all(|b| b == b'#' || b == b'.') || i == "..." { return None; }
    Some(i.bytes().filter(|b| *b == b'#').count() as f32 / i.len() as f32)
}
const LEFT_X: f32 = 53.0;
/// The panel on the left: XEL's list menu. Header, rows with a gap, the chosen one white, buttons under it.
pub fn page(els: &[El]) -> Look { page_at(els, LEFT_X, 400.0, Place::List) }
#[derive(Clone, Copy, PartialEq)]
pub enum Place { List, Middle, Low }
/// The same box elsewhere: a question in the middle, the words for who is down above 860 of 1080 lines.
pub fn page_at(els: &[El], x: f32, w: f32, place: Place) -> Look {
    let mut p = Pen::new();
    enum L<'a> { Row(&'a (String, Tone, String, Tone), bool), Text(String, Tone, f32), Pair(&'a str, Tone, &'a str, Tone), Spans(u8, &'a [(usize, String, Tone)]), Gap }
    let (mut title, mut body, mut foot): (Option<(&str, &str)>, Vec<L>, Vec<(String, String)>) = (None, vec![], vec![]);
    for e in els {
        match e {
            El::Title(t, a) => title = Some((t, a)),
            El::Say(t, c, most) => if t.is_empty() {} else if let Some(b) = buttons(t) { foot.extend(b); } else { body.extend(lines(t, 18.0, 0, w - 34.0, *most + 1).into_iter().map(|l| L::Text(l, *c, 24.0))); },
            El::Pair(a, c, b, d) => if !(a.is_empty() && b.is_empty()) { body.push(L::Pair(a, *c, b, *d)); },
            El::Rows(all, at, most) => {
                let most = (*most + 2).min(10);
                let first = at.saturating_sub(most / 2).min(all.len().saturating_sub(most));
                if !body.is_empty() && !all.is_empty() { body.push(L::Gap); }
                body.extend(all.iter().enumerate().skip(first).take(most).map(|(i, r)| L::Row(r, i == *at)));
                if !all.is_empty() { body.push(L::Gap); }
            }
            El::Row(band, s) => if s.iter().any(|s| !s.1.is_empty()) { body.push(L::Spans(*band, s)); },
        }
    }
    let high = |l: &L| match l { L::Row(..) => 45.0, L::Text(_, _, h) => *h, L::Pair(..) => 30.5, L::Spans(2, _) => 38.0, L::Spans(..) => 26.0, L::Gap => 7.0 };
    let body_h: f32 = body.iter().map(high).sum::<f32>() + 18.0;
    let head = if title.is_some() { 46.0 } else { 0.0 };
    let whole = head + if body.is_empty() { 0.0 } else { body_h };
    let y0 = match place { Place::List => (430.0 - whole / 2.0).clamp(110.0, 213.0).min((800.0 - whole).max(60.0)), Place::Middle => (440.0 - whole / 2.0).max(60.0), Place::Low => (717.0 - whole).max(60.0) };
    p.to(0, 1);
    p.rect(x + 3.0, y0 + 5.0, w + 3.0, whole + 2.0, (0, 0, 0, 46)); // its shadow
    if title.is_some() { p.rect(x, y0, w, head, SURFACE); }
    p.rect(x, y0 + head, w, whole - head, GLASS);
    let mut y = y0 + head + 9.0;
    for l in &body { // what stands behind the rows
        if let L::Row(_, on) = l { p.rect(x + 9.0, y, w - 18.0, 41.0, if *on { CHOSEN } else { TILE }); }
        if let L::Spans(2, _) = l { p.rect(x + 9.0, y, w - 18.0, 34.0, CHOSEN); }
        y += high(l);
    }
    if let Some((t, a)) = title {
        p.to(1, 4);
        let a = a.to_uppercase();
        let r = p.text(x + w - 17.0, y0 + 23.5, 16.5, 1, SOFT, At::Right, &a, w * 0.5);
        p.text(x + 17.0, y0 + 23.0, 25.0, 1, WHITE, At::Left, &t.to_uppercase(), w - 44.0 - r);
    }
    let (mut y, mut slot) = (y0 + head + 9.0, 5u8);
    let n = body.iter().filter(|l| !matches!(l, L::Gap)).count().max(1) as u8;
    let each = ((RIGHT - 4 - 5) / n).clamp(1, 4);
    for l in &body {
        if slot + each > RIGHT - 4 { break; }
        if !matches!(l, L::Gap) { p.to(slot, each); slot += each; }
        let value = |p: &mut Pen, t: &str, mid: f32, c: Rgba, x1: f32| -> f32 {
            if let Some(v) = is_bar(t) { p.gauge(x1 - 130.0, mid - 6.0, 130.0, 12.0, v, if c == WHITE { PINK } else { c }); return 130.0; }
            match t { "[x]" => { p.frame(x1 - 20.0, mid - 10.0, 20.0, 20.0, 2.0, c); p.rect(x1 - 15.0, mid - 5.0, 10.0, 10.0, c); 20.0 } "[ ]" => { p.frame(x1 - 20.0, mid - 10.0, 20.0, 20.0, 2.0, c); 20.0 } _ => p.text(x1, mid, 16.5, 1, c, At::Right, t, w * 0.55) }
        };
        match l {
            L::Row(r, on) => {
                let mid = y + 21.0;
                let ink = |c: Tone| if *on { INK } else { tone(c) };
                let used = if r.2.is_empty() { 0.0 } else { value(&mut p, &r.2, mid, ink(r.3), x + w - 20.0) + 10.0 };
                p.text(x + 20.0, mid, 21.0, 1, ink(r.1), At::Left, &r.0.to_uppercase(), w - 42.0 - used);
            }
            L::Text(t, c, h) => { p.text(x + 17.0, y + h / 2.0, 18.0, 0, tone(*c), At::Left, t, w - 30.0); }
            L::Pair(a, c, b, d) => {
                let mid = y + 14.0;
                let used = if b.is_empty() { 0.0 } else if is_bar(b).is_some() { value(&mut p, b, mid, tone(*d), x + w - 17.0) } else { let b = fit(&b.to_uppercase(), 17.0, 1, w * 0.6); p.tag(x + w - 17.0, mid, &b, 17.0, if *d == Tone::Named(2) { WHITE } else { tone(*d) }); text_width(&b, 17.0, 1) + 30.0 };
                p.text(x + 17.0, mid, 17.0, 1, tone(*c), At::Left, &a.to_uppercase(), w - 40.0 - used);
            }
            L::Spans(band, s) => {
                let (mid, mut at) = (y + high(l) / 2.0 - 2.0, 0.0f32);
                for (col, t, c) in s.iter().filter(|s| !s.1.is_empty()) {
                    // its column, or right after what stands before it
                    let want = if *col <= 1 { x + 17.0 } else if at > 0.0 { at + 5.0 } else { x + 17.0 + *col as f32 * 8.0 };
                    let c = if *band == 2 { INK } else { tone(*c) };
                    at = if let Some(v) = is_bar(t) { p.gauge(want, mid - 6.0, 150.0, 12.0, v, if c == WHITE { PINK } else { c }); want + 150.0 } else { want + p.text(want, mid, 17.5, if *band == 2 { 1 } else { 0 }, c, At::Left, t, x + w - 12.0 - want) };
                }
            }
            L::Gap => {}
        }
        y += high(l);
    }
    if !foot.is_empty() { p.to(RIGHT - 4, 4); p.hints(x, y0 + whole + 30.0, &foot, false); }
    p.done()
}

// ---- to the PS5

/// What stands on the PS5 and what should: sends the slots that differ, again until the PS5 says their hash.
pub struct Link { want: [Look; 2], have: Vec<u16>, sent: Vec<Option<(u16, Instant)>>, saw: Option<Instant>, see_at: Option<Instant>, see: (u8, [u32; 3]), ready: bool }
pub fn hash(b: &[u8]) -> u16 {
    let mut h = b.iter().fold(2166136261u32, |h, b| (h ^ *b as u32).wrapping_mul(16777619));
    h ^= h >> 16;
    if h & 0xffff == 0 { 1 } else { h as u16 }
}
impl Link {
    pub fn new() -> Link { Link { want: [vec![], vec![]], have: vec![0; SLOTS], sent: vec![None; SLOTS], saw: None, see_at: None, see: (0, [0; 3]), ready: false } }
    /// Another PS5 session: nothing of ours stands there.
    pub fn forget(&mut self) { *self = Link { want: std::mem::take(&mut self.want), ..Link::new() }; set_on(false); }
    /// 0x6C; true when it became able to draw, or stopped being.
    pub fn report(&mut self, b: &[u8]) -> bool {
        if b.len() < 3 + 2 * SLOTS || b[1] as usize != SLOTS { return false; }
        for (i, h) in self.have.iter_mut().enumerate() { *h = u16::from_le_bytes([b[3 + 2 * i], b[4 + 2 * i]]); }
        let was = self.ready;
        self.ready = b[0] == 1;
        self.saw = Some(Instant::now());
        set_on(self.ready);
        was != self.ready
    }
    /// Takes a surface's drawing; true: the canvas shows it, so the text panel stays away.
    pub fn show(&mut self, surface: usize, look: Option<&Look>) -> bool {
        let look = look.filter(|l| self.ready && !l.is_empty());
        self.want[surface.min(1)] = look.cloned().unwrap_or_default();
        look.is_some()
    }
    /// What to send now. `on`: the server has pages with this look.
    pub fn tick(&mut self, on: bool, now: Instant) -> Vec<Vec<u8>> {
        let head = |k: u8| { let mut b = b"SXB1".to_vec(); b.extend_from_slice(&[9, k]); b };
        let mut out = vec![];
        if !on && self.see.0 == 0 { return out; }
        if self.saw.is_some_and(|t| now.duration_since(t) > Duration::from_secs(4)) { self.ready = false; self.saw = None; set_on(false); }
        let mut see = [0u32; 3];
        let mut busy = self.sent.iter().flatten().filter(|s| now.duration_since(s.1) < Duration::from_millis(250)).count();
        let card = self.want[0].last().is_some_and(|l| l.0 == CARD) && !self.want[0].iter().any(|l| l.0 == CARD - 1);
        for (slot, b) in self.want.iter().flatten().filter(|l| !(card && (PROMPT..PROMPT + 3).contains(&l.0))) {
            let i = *slot as usize;
            if i >= SLOTS { continue; }
            let h = hash(b);
            if self.have[i] == h { self.sent[i] = None; see[i / 32] |= 1 << (i % 32); continue; }
            // an old drawing stays until the new one is there; a slot that showed nothing waits
            if self.see.1[i / 32] >> (i % 32) & 1 != 0 { see[i / 32] |= 1 << (i % 32); }
            if !self.ready || busy >= 4 || self.sent[i].is_some_and(|s| s.0 == h && now.duration_since(s.1) < Duration::from_millis(250)) { continue; }
            let mut m = head(CMD_SLOT);
            m.push(*slot);
            m.extend_from_slice(b);
            out.push(m);
            self.sent[i] = Some((h, now));
            busy += 1;
        }
        let want = (if !on { 0 } else if self.want.iter().all(|w| w.is_empty()) { 1 } else { 2 }, see);
        if want != self.see || self.see_at.is_none_or(|t| now.duration_since(t) > Duration::from_millis(700)) {
            (self.see, self.see_at) = (want, Some(now));
            let mut m = head(CMD_SEE);
            m.push(want.0);
            for v in want.1 { m.extend_from_slice(&v.to_le_bytes()); }
            out.push(m);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// As np_canvas.h reads it.
    pub fn whole(b: &[u8]) -> bool {
        let (mut p, mut fill, mut pen) = (0, false, false);
        while p < b.len() {
            let op = b[p];
            p += 1;
            match op {
                1 => { fill = true; pen = false; p += 4 } 2 => { pen = false; p += 6 } 3 if fill => p += 8, 4 if fill => p += 10, 5 => p += 4, 0x40 if fill => { pen = true; p += 2 }
                0x81..=0xbf if pen => p += (op & 63) as usize * 2, 0xc1..=0xff if pen => p += (op & 63) as usize * 4, _ => return false,
            }
        }
        p == b.len() && b.len() <= 1200
    }
    #[test]
    fn a_page_is_whole_and_in_its_slots() {
        let r = |a: &str, b: &str| (a.to_owned(), Tone::Named(0), b.to_owned(), Tone::Named(3));
        let l = page(&[El::Title("Choose a character".into(), "3 of 4".into()), El::Rows(vec![r("Rosa Delgado", "Paramedic"), r("Marcus Webb", "Mechanic"), r("A very long name that does not fit at all in here", "[x]"), r("Hunger", "[###..]")], 0, 7),
            El::Pair("Cash".into(), Tone::Named(2), "$1,240".into(), Tone::Named(3)), El::Say("Ein längerer Text mit Ümlauten und 日本, der umbrochen wird, weil er nicht auf eine Zeile passt.".into(), Tone::Named(2), 2), El::Say("X Play  Square Delete".into(), Tone::Named(2), 1)]);
        assert!(l.len() > 8 && l.iter().all(|(s, b)| *s < RIGHT && whole(b)));
        let mut seen = std::collections::BTreeSet::new();
        assert!(l.iter().all(|s| seen.insert(s.0)), "one drawing a slot");
        for b in 0..4 { assert!(text_width("a?€日\u{0}Zz$", 10.0, b) > 0.0); }
        assert_eq!(buttons("X Select  O Close").unwrap().len(), 2);
        assert!(buttons("Xavier is here").is_none() && is_bar("[...]").is_none() && is_bar("[#.]") == Some(0.5));
        assert!(item_icon("bat") == "*club" && item_icon("water_bottle") == "*water" && item_icon("combat_thing") == "parcel");
    }
    #[test]
    fn slots_are_sent_until_they_stand() {
        let (mut k, t) = (Link::new(), Instant::now());
        assert!(k.tick(false, t).is_empty());
        assert!(k.tick(true, t).len() == 1 && !k.show(0, Some(&vec![(3, vec![1, 2, 3, 4, 5])])));
        let mut rep = vec![1u8, SLOTS as u8, 0];
        rep.extend(vec![0u8; 2 * SLOTS]);
        assert!(k.report(&rep) && k.show(0, Some(&vec![(3, vec![1, 2, 3, 4, 5])])));
        let o = k.tick(true, t);
        assert!(o.len() == 2 && o[0][5] == CMD_SLOT && o[0][6] == 3 && o[1][6] == 2 && o[1][7] == 0, "not seen before it stands");
        assert!(k.tick(true, t).is_empty());
        let h = hash(&[1, 2, 3, 4, 5]).to_le_bytes();
        rep[3 + 6..5 + 6].copy_from_slice(&h);
        assert!(!k.report(&rep));
        let o = k.tick(true, t);
        assert!(o.len() == 1 && o[0][7] == 1 << 3);
        assert!(k.tick(false, t).len() == 1 && k.tick(false, t).is_empty());
    }
}
