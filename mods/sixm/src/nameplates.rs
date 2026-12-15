//! Frame-local in-game nameplates. No host ABI changes or desktop overlay.
use larp_mod_api::{Args, Guid, Mod, Vector3, game, natives as n, script};
use larp_net::View;
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// Other players' names are hidden (the settings): `no-nameplates.txt`.
const OFF_FILE: &str = "no-nameplates.txt";
static OFF: AtomicBool = AtomicBool::new(false);

/// How far away other players' names show, in metres (the settings):
/// `nameplate-range.txt`. Chosen in steps of `RANGE_STEP` within `RANGES`.
const RANGE_FILE: &str = "nameplate-range.txt";
pub const RANGES: RangeInclusive<u32> = 10..=500;
pub const RANGE_STEP: u32 = 10;
pub const DEFAULT_RANGE: u32 = 120;
static RANGE: AtomicU32 = AtomicU32::new(DEFAULT_RANGE);

/// Admins' tags, from the server's chat (`chat.set_tags`): each with the
/// player's ID and name, so a tag never lands on someone else after they
/// leave. Emptied when not on a server.
static TAGS: Mutex<Vec<(u32, String, crate::ui::plates::Tag)>> = Mutex::new(Vec::new());
/// The most tags kept, and the longest a tag's text, in characters.
const MAX_ADMIN_TAGS: usize = 64;
const MAX_TAG_CHARS: usize = 24;

/// Takes the chat's list of tags: `{{id, name, text, color = {r, g, b},
/// bold}, ...}`. An entry that isn't right is left out.
pub fn set_tags(list: &mlua::Table) {
    let one = |t: mlua::Table| -> Option<(u32, String, crate::ui::plates::Tag)> {
        let text: String = t.get("text").ok()?;
        let text = text.trim();
        let letters = text.chars().count();
        if letters == 0 || letters > MAX_TAG_CHARS || text.chars().any(char::is_control) {
            return None;
        }
        let c: mlua::Table = t.get("color").ok()?;
        let part = |i: i64| {
            c.get::<f64>(i)
                .ok()
                .filter(|v| v.is_finite())
                .map(|v| v.clamp(0.0, 255.0).round() as u8)
        };
        let tag = crate::ui::plates::Tag {
            text: text.to_owned(),
            color: [part(1)?, part(2)?, part(3)?],
            bold: t.get("bold").unwrap_or(false),
        };
        Some((t.get("id").ok()?, t.get("name").ok()?, tag))
    };
    let tags = list
        .sequence_values::<mlua::Table>()
        .flatten()
        .filter_map(one)
        .take(MAX_ADMIN_TAGS)
        .collect();
    *TAGS.lock().unwrap_or_else(|e| e.into_inner()) = tags;
}

/// Forgets every tag: the chat stopped or the connection ended, so none is
/// left for a former admin or for someone on another server.
pub fn clear_tags() {
    TAGS.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// Player `id`'s tag, if the chat gave one for them by this `name`.
fn tag_of(id: u32, name: &str) -> Option<crate::ui::plates::Tag> {
    let tags = TAGS.lock().unwrap_or_else(|e| e.into_inner());
    tags.iter()
        .find(|(i, n, _)| *i == id && n == name)
        .map(|(_, _, t)| t.clone())
}

/// Reads whether names are shown, and how far; once, at load.
pub fn load(m: &Mod) {
    let dir = m.data_dir();
    OFF.store(dir.join(OFF_FILE).exists(), Ordering::Relaxed);
    let kept = std::fs::read_to_string(dir.join(RANGE_FILE)).ok();
    RANGE.store(read_range(kept.as_deref()), Ordering::Relaxed);
}

/// The range kept in the file, kept within `RANGES`; the default if none.
fn read_range(kept: Option<&str>) -> u32 {
    kept.and_then(|s| s.trim().parse::<u32>().ok())
        .map_or(DEFAULT_RANGE, |r| r.clamp(*RANGES.start(), *RANGES.end()))
}

/// How far away other players' names show, in metres.
pub fn range() -> u32 {
    RANGE.load(Ordering::Relaxed)
}

/// Sets how far away other players' names show, and keeps the choice.
pub fn set_range(m: &Mod, metres: u32) -> Result<String, String> {
    let metres = metres.clamp(*RANGES.start(), *RANGES.end());
    let dir = m.data_dir();
    std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(dir.join(RANGE_FILE), format!("{metres}\n")))
        .map_err(|e| format!("couldn't save that: {e}"))?;
    RANGE.store(metres, Ordering::Relaxed);
    Ok(format!("Other players' names show up to {metres} m away."))
}

/// Whether other players' names are drawn.
pub fn shown() -> bool {
    !OFF.load(Ordering::Relaxed)
}

/// Shows or hides other players' names, and keeps the choice.
pub fn set_shown(m: &Mod, on: bool) -> Result<String, String> {
    keep(&m.data_dir(), on).map_err(|e| format!("couldn't save that: {e}"))?;
    OFF.store(!on, Ordering::Relaxed);
    Ok(if on {
        "Other players' names are shown."
    } else {
        "Other players' names are hidden."
    }
    .into())
}

fn keep(dir: &std::path::Path, on: bool) -> std::io::Result<()> {
    let file = dir.join(OFF_FILE);
    if on {
        match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    } else {
        std::fs::create_dir_all(dir)?;
        std::fs::write(
            file,
            "Other players' names turned off in SixM's settings.\n",
        )
    }
}

const MAX_TAGS: usize = 4;
const MAX_CANDIDATES: usize = 8;
const MAX_NAME_CHARS: usize = 16;
/// The game's rectangles a frame, at most: enough for [`MAX_FALLBACK`] plates.
const MAX_DRAW_RECTS: usize = 160;
// This is the title-verified tag, not the GTA V/FiveM head tag (31086).
pub(crate) const HEAD_BONE: i32 = 21030;

fn remote(local: Option<u32>, id: u32, loopback: bool) -> bool {
    local.is_some_and(|me| me != id) && id != 0 && !loopback
}
fn projected(x: f32, y: f32) -> bool {
    (0.04..=0.96).contains(&x) && (0.08..=0.96).contains(&y)
}

// Small bitmap font for nameplates. Each number is one 3-bit row.
fn glyph(c: u8) -> [u8; 5] {
    match c {
        b'P' => [6, 5, 6, 4, 4],
        b'l' => [4, 4, 4, 4, 3],
        b'a' => [0, 6, 1, 7, 7],
        b'y' => [0, 5, 7, 1, 6],
        b'e' => [0, 2, 7, 4, 3],
        b'r' => [0, 0, 6, 5, 4],
        b'[' => [6, 4, 4, 4, 6],
        b']' => [3, 1, 1, 1, 3],
        b'0' => [7, 5, 5, 5, 7],
        b'1' => [2, 6, 2, 2, 7],
        b'2' => [7, 1, 7, 4, 7],
        b'3' => [7, 1, 3, 1, 7],
        b'4' => [5, 5, 7, 1, 1],
        b'5' => [7, 4, 7, 1, 7],
        b'6' => [7, 4, 7, 5, 7],
        b'7' => [7, 1, 1, 1, 1],
        b'8' => [7, 5, 7, 5, 7],
        b'9' => [7, 5, 7, 1, 7],
        b'A' => [2, 5, 7, 5, 5],
        b'B' => [6, 5, 6, 5, 6],
        b'C' => [3, 4, 4, 4, 3],
        b'D' => [6, 5, 5, 5, 6],
        b'E' => [7, 4, 6, 4, 7],
        b'F' => [7, 4, 6, 4, 4],
        b'G' => [3, 4, 5, 5, 3],
        b'H' => [5, 5, 7, 5, 5],
        b'I' => [7, 2, 2, 2, 7],
        b'J' => [1, 1, 1, 5, 2],
        b'K' => [5, 5, 6, 5, 5],
        b'L' => [4, 4, 4, 4, 7],
        b'M' => [5, 7, 7, 5, 5],
        b'N' => [5, 7, 7, 7, 5],
        b'O' => [2, 5, 5, 5, 2],
        b'Q' => [2, 5, 5, 3, 1],
        b'R' => [6, 5, 6, 5, 5],
        b'S' => [3, 4, 2, 1, 6],
        b'T' => [7, 2, 2, 2, 2],
        b'U' => [5, 5, 5, 5, 7],
        b'V' => [5, 5, 5, 5, 2],
        b'W' => [5, 5, 7, 7, 5],
        b'X' => [5, 5, 2, 5, 5],
        b'Y' => [5, 5, 2, 2, 2],
        b'Z' => [7, 1, 2, 4, 7],
        b'b' => [4, 4, 6, 5, 6],
        b'c' => [0, 0, 3, 4, 3],
        b'd' => [1, 1, 3, 5, 3],
        b'f' => [3, 2, 7, 2, 2],
        b'g' => [0, 3, 5, 3, 6],
        b'h' => [4, 4, 6, 5, 5],
        b'i' => [2, 0, 2, 2, 2],
        b'j' => [1, 0, 1, 5, 2],
        b'k' => [4, 4, 5, 6, 5],
        b'm' => [0, 0, 7, 7, 5],
        b'n' => [0, 0, 6, 5, 5],
        b'o' => [0, 0, 2, 5, 2],
        b'p' => [0, 0, 6, 5, 6],
        b'q' => [0, 0, 3, 5, 3],
        b's' => [0, 0, 3, 2, 6],
        b't' => [2, 7, 2, 2, 1],
        b'u' => [0, 0, 5, 5, 3],
        b'v' => [0, 0, 5, 5, 2],
        b'w' => [0, 0, 5, 7, 7],
        b'x' => [0, 0, 5, 2, 5],
        b'z' => [0, 0, 7, 2, 7],
        b'-' => [0, 0, 7, 0, 0],
        b'_' => [0, 0, 0, 0, 7],
        b'.' => [0, 0, 0, 0, 2],
        b'?' => [6, 1, 2, 0, 2],
        b' ' => [0, 0, 0, 0, 0],
        _ => [6, 1, 2, 0, 2],
    }
}

// Merge adjacent pixels into a single horizontal or vertical stroke.
fn strokes(mut rows: [u8; 5], mut rect: impl FnMut(usize, usize, usize, usize)) {
    for y in 0..5 {
        for x in 0..3 {
            let bit = 4 >> x;
            if rows[y] & bit == 0 {
                continue;
            }
            let w = (x..3).take_while(|c| rows[y] & (4 >> c) != 0).count();
            let h = (y..5).take_while(|r| rows[*r] & bit != 0).count();
            let (w, h) = if w >= h { (w, 1) } else { (1, h) };
            for row in &mut rows[y..y + h] {
                for c in x..x + w {
                    *row &= !(4 >> c);
                }
            }
            rect(x, y, w, h);
        }
    }
}

fn plate_name(name: &str) -> String {
    let mut label: String = name
        .trim()
        .chars()
        .take(MAX_NAME_CHARS)
        .map(|c| match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | ' ' | '_' | '-' | '.' => c,
            _ if c.is_whitespace() => ' ',
            _ => '?',
        })
        .collect();
    while label.ends_with(' ') {
        label.pop();
    }
    if label.is_empty() {
        label.push_str("Player");
    }
    label
}

/// A tag in the letters this font has (brackets too), the rest as `?`.
fn plate_tag(text: &str) -> String {
    text.trim()
        .chars()
        .take(MAX_TAG_CHARS)
        .map(|c| match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | ' ' | '_' | '-' | '.' | '[' | ']' => c,
            _ => '?',
        })
        .collect()
}

/// The name as egui shows it: any letters, no control characters.
fn shown_name(name: &str) -> String {
    let label: String = name
        .trim()
        .chars()
        // Nor the marks that turn text around or hide in it.
        .filter(|c| !c.is_control() && !matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'))
        .take(MAX_NAME_CHARS)
        .collect();
    match label.trim_end() {
        "" => "Player".to_owned(),
        trimmed => trimmed.to_owned(),
    }
}

#[derive(Clone, Copy)]
enum Ink {
    Shadow,
    Card,
    Badge,
    Accent,
    Text,
    Id,
    /// An admin's tag, in its colour.
    Tag([u8; 3]),
}
type Bounds = [f32; 4];

/// Scale gently with distance and fade before the `range` cutoff (metres).
fn style(distance: f32, range: f32) -> (f32, f32) {
    let scale = 1.0 - 0.28 * ((distance - 4.0) / (range - 4.0)).clamp(0.0, 1.0);
    let t = ((range - distance) / 7.0).clamp(0.0, 1.0);
    (scale, t * t * (3.0 - 2.0 * t))
}

/// Prefer the title's known head tag, but don't project an unknown bone's
/// origin, an invalid result, or a coordinate far outside the local ped.
pub(crate) fn anchor(at: Vector3, head: Option<Vector3>) -> Vector3 {
    if let Some(h) = head
        && (h.x - at.x).abs() <= 1.25
        && (h.y - at.y).abs() <= 1.25
        && (0.25..=2.6).contains(&(h.z - at.z))
    {
        return Vector3::new(h.x, h.y, h.z + 0.22);
    }
    Vector3::new(at.x, at.y, at.z + 1.12)
}

fn rect_count(name: &str, badge: &str) -> usize {
    static COUNTS: std::sync::OnceLock<[u8; 256]> = std::sync::OnceLock::new();
    let counts = COUNTS.get_or_init(|| std::array::from_fn(|byte| {
        let mut count = 0u8;
        // Each stroke consumes at least one of fifteen pixels.
        strokes(glyph(byte as u8), |_, _, _, _| count += 1);
        count
    }));
    4 + name.bytes().chain(badge.bytes()).map(|b| usize::from(counts[b as usize])).sum::<usize>()
}

struct Plate {
    x: f32,
    y: f32,
    dx: f32,
    dy: f32,
    badge: f32,
    width: f32,
    /// How many of the label's first letters are an admin's tag, and its colour.
    tag: (usize, [u8; 3]),
}
impl Plate {
    /// The first `letters` of the label drawn in `color`: an admin's tag.
    fn tagged(self, letters: usize, color: [u8; 3]) -> Self {
        Self {
            tag: (letters, color),
            ..self
        }
    }
    fn new(name: &str, id: &str, x: f32, y: f32, aspect: f32, scale: f32) -> Self {
        let dy = 0.00295 * scale;
        let dx = dy / aspect;
        let badge = (id.len() * 4 + 3) as f32;
        let width = (name.len() * 4 + 6) as f32 + badge;
        let half = width * dx / 2.0;
        Self {
            x: x.clamp(0.012 + half, 0.988 - half),
            y,
            dx,
            dy,
            badge,
            width,
            tag: (0, [0, 0, 0]),
        }
    }
    fn bounds(&self) -> Bounds {
        let half = self.width * self.dx / 2.0;
        [
            self.x - half,
            self.y - 12.0 * self.dy,
            self.x + half,
            self.y - 1.0 * self.dy,
        ]
    }
    fn draw(&self, name: &str, id: &str, mut rect: impl FnMut(f32, f32, f32, f32, Ink)) {
        let Self {
            x,
            y,
            dx,
            dy,
            badge,
            width,
            tag: (tag_letters, tag_color),
        } = *self;
        let left = x - width * dx / 2.0;
        let top = y - 11.0 * dy;
        rect(x, top + 5.5 * dy, width * dx, 9.0 * dy, Ink::Shadow);
        rect(x, top + 4.5 * dy, width * dx, 9.0 * dy, Ink::Card);
        rect(
            left + (width - badge / 2.0) * dx,
            top + 4.5 * dy,
            badge * dx,
            9.0 * dy,
            Ink::Badge,
        );
        rect(left + 0.5 * dx, top + 4.5 * dy, dx, 9.0 * dy, Ink::Accent);
        for (text, start, ink) in [(name, 4.0, Ink::Text), (id, width - badge + 2.0, Ink::Id)] {
            for (i, c) in text.bytes().enumerate() {
                let ink = match ink {
                    Ink::Text if i < tag_letters => Ink::Tag(tag_color),
                    ink => ink,
                };
                strokes(glyph(c), |col, row, w, h| {
                    let xx = left + (start + (i * 4 + col) as f32) * dx;
                    let yy = top + (2 + row) as f32 * dy;
                    rect(
                        xx + w as f32 * dx / 2.0,
                        yy + h as f32 * dy / 2.0,
                        w as f32 * dx,
                        h as f32 * dy,
                        ink,
                    );
                });
            }
        }
    }
}

fn overlaps(a: Bounds, b: Bounds) -> bool {
    a[0] < b[2] + 0.004 && a[2] + 0.004 > b[0] && a[1] < b[3] + 0.004 && a[3] + 0.004 > b[1]
}

fn color(ink: Ink, opacity: f32) -> [i32; 4] {
    let [r, g, b, a] = match ink {
        Ink::Shadow => [5, 6, 11, 155],
        Ink::Card => [23, 21, 32, 232],
        Ink::Badge => [50, 41, 56, 254],
        Ink::Accent => [235, 144, 154, 247],
        Ink::Text => [255, 246, 236, 255],
        Ink::Id => [255, 205, 188, 255],
        Ink::Tag([r, g, b]) => [r.into(), g.into(), b.into(), 255],
    };
    [r, g, b, (a as f32 * opacity).round() as i32]
}

/// The game's frame the tags were last drawn in.
static DRAWN: Mutex<Option<u32>> = Mutex::new(None);

/// Whether this frame has no tags yet. The scripts run 60 times a second
/// whatever the frame rate, and what every run draws lands in the frame being
/// made: below 60 fps a frame got each tag twice, from two moments, and a
/// moving player's showed double. An unreadable count always draws.
fn new_frame(drawn: &mut Option<u32>, frame: Option<u32>) -> bool {
    let new = frame.is_none() || *drawn != frame;
    *drawn = frame;
    new
}

fn nearest<T>(rows: &mut Vec<T>, order: impl Fn(&T, &T) -> std::cmp::Ordering) {
    // No two candidates share an id; distance then id is a total order.
    if rows.len() > MAX_CANDIDATES {
        rows.select_nth_unstable_by(MAX_CANDIDATES, &order);
        rows.truncate(MAX_CANDIDATES);
    }
    rows.sort_unstable_by(order);
}

/// Who could get a plate, as the network's tick last saw them.
struct Candidate {
    id: u32,
    guid: Guid,
    name: String,
    at: Vector3,
    /// When their state last came.
    heard: Instant,
    /// Their health as they last sent it: 0 when dead.
    health: i16,
    /// Their armour as they last sent it; `None` from an older build.
    armour: Option<f32>,
}

/// The players picked by [`pick`], and when.
static PICKED: Mutex<(Vec<Candidate>, Option<Instant>)> = Mutex::new((Vec::new(), None));
/// Picked longer ago than this, nobody is shown: the network's tick stopped
/// picking (off a server, or a teleport under way).
const PICKED_FOR: Duration = Duration::from_millis(250);

/// In the network's tick, with no call into the game: the other players
/// whose replicas are here and whose state came lately. [`draw`] does the rest.
pub(crate) fn pick(view: &View) {
    let began = Instant::now();
    let mut picked = PICKED.lock().unwrap_or_else(|e| e.into_inner());
    let (list, at) = &mut *picked;
    list.clear();
    *at = Some(began);
    // Off a server no tag is kept, names shown or not.
    if view.id.is_none() {
        clear_tags();
    }
    // Hidden, nobody is picked: names then cost nothing.
    if !shown() {
        return;
    }
    if view.id.is_some() {
        list.extend(
            crate::puppets::plate_guids()
                .into_iter()
                .filter_map(|(id, guid)| {
                    let peer = view.players.get(&id)?;
                    if !remote(view.id, id, id == 99 && peer.key == "00000000") {
                        return None;
                    }
                    let (state, heard) = view.states.get(&id)?;
                    let [x, y, z] = state.pos;
                    Some(Candidate {
                        id,
                        guid,
                        name: peer.name.clone(),
                        at: Vector3::new(x, y, z),
                        heard: *heard,
                        health: if state.flags & larp_net::proto::flags::DEAD != 0 {
                            0
                        } else {
                            state.health
                        },
                        armour: state.armour,
                    })
                }),
        );
    }
    drop(picked);
    perf::picked(began.elapsed());
}

/// What was last seen of a player: on the screen, not behind anything, and
/// not hidden; and when it was looked at.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Seen {
    guid: Guid,
    shown: bool,
    at: Instant,
}

/// Looked at again a frame, at most: each look is three calls into the game.
/// With [`MAX_CANDIDATES`] players near, each is looked at every fourth frame;
/// with players coming all the time, still every eighth (see [`due`]).
const LOOKS: usize = 2;
/// Seen longer ago than this, a player gets no plate until looked at again:
/// after a pause, or the map, or many players coming at once.
const STALE: Duration = Duration::from_millis(500);
/// Nearer than this, the plate goes over the head bone; farther, over the
/// ped's middle (a call fewer, and the difference cannot be seen).
const HEAD_NEAR: f32 = 30.0;
/// Where the game's rectangles draw the plates (egui failed): fewer.
const MAX_FALLBACK: usize = 2;

static SEEN: Mutex<BTreeMap<u32, Seen>> = Mutex::new(BTreeMap::new());

/// Which of `nearby` (nearest first) to look at again this frame, at most
/// `n`: those not seen yet first, nearest first, then those seen longest
/// ago. But one seen half of [`STALE`] ago or more goes before them all, so
/// players coming all the time cannot keep an old answer from being looked at.
fn due(nearby: &[(u32, Guid)], seen: &BTreeMap<u32, Seen>, n: usize, now: Instant) -> Vec<usize> {
    let mut known: Vec<(Instant, usize)> = Vec::new();
    let mut new: Vec<usize> = Vec::new();
    for (i, (id, guid)) in nearby.iter().enumerate() {
        match seen.get(id).filter(|s| s.guid == *guid) {
            Some(s) => known.push((s.at, i)),
            None => new.push(i),
        }
    }
    known.sort_by_key(|&(at, i)| (at, i));
    let (old, known): (Vec<_>, Vec<_>) = known
        .into_iter()
        .partition(|&(at, _)| now.saturating_duration_since(at) >= STALE / 2);
    let mut old = old.into_iter().map(|(_, i)| i);
    let known = known.into_iter().map(|(_, i)| i);
    let first = old.next();
    first
        .into_iter()
        .chain(new)
        .chain(old)
        .chain(known)
        .take(n)
        .collect()
}

/// Whether `seen` still says a plate shows for `guid` at `now`.
fn still_shown(seen: Option<&Seen>, guid: Guid, now: Instant) -> bool {
    seen.is_some_and(|s| s.guid == guid && s.shown && now.saturating_duration_since(s.at) <= STALE)
}

pub(crate) fn draw(m: &Mod) {
    if !shown() || crate::map_visibility::open() {
        return;
    }
    let picked = PICKED.lock().unwrap_or_else(|e| e.into_inner());
    if !picked.1.is_some_and(|at| at.elapsed() <= PICKED_FOR) || picked.0.is_empty() {
        return;
    }
    let frame = m.call(n::GET_FRAME_COUNT, &Args::new()).map(|r| r.uint());
    if !new_frame(&mut DRAWN.lock().unwrap_or_else(|e| e.into_inner()), frame) {
        return;
    }
    let began = Instant::now();
    perf::frame();
    let Some(me) = game::player_ped(m) else {
        return;
    };
    let Some(here) = game::coords(m, me) else {
        return;
    };
    // The plates are projected through the view the game shows; with the
    // killer camera on, that is far from our ped, so their distance (range,
    // size and fade) is measured from the camera.
    let here = crate::killer_cam::eye().unwrap_or(here);
    if !crate::world::screen_faded_in(m) {
        return;
    }
    // The frame's number, our ped, where it is, and the fade.
    let mut calls = 4;
    let now = Instant::now();
    let range = range() as f32;
    let mut nearby: Vec<_> = picked
        .0
        .iter()
        .filter_map(|c| {
            let distance = here.distance(c.at);
            (c.guid != me
                && distance <= range
                && now.saturating_duration_since(c.heard) <= Duration::from_secs(2))
            .then_some((distance, c.id, c.guid, c.name.as_str()))
        })
        .collect();
    nearest(&mut nearby, |a, b| {
        a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1))
    });
    nearby.truncate(MAX_CANDIDATES);
    // Looked at a few a frame, in turn: the rest as last seen.
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    seen.retain(|id, _| nearby.iter().any(|n| n.1 == *id));
    let ids: Vec<_> = nearby.iter().map(|n| (n.1, n.2)).collect();
    for i in due(&ids, &seen, LOOKS, now) {
        let (id, guid) = ids[i];
        let on = |native| m.call(native, &Args::new().guid(guid)).map(|r| r.bool());
        calls += 1;
        let mut shown = on(n::IS_ENTITY_ON_SCREEN) == Some(true);
        if shown {
            calls += 2;
            shown = on(n::IS_ENTITY_OCCLUDED) == Some(false)
                && script::entity::is_entity_visible(m, guid) != Some(false);
        }
        seen.insert(
            id,
            Seen {
                guid,
                shown,
                at: now,
            },
        );
    }
    let mut tags = Vec::with_capacity(MAX_TAGS);
    for &(distance, id, guid, name) in &nearby {
        if tags.len() == MAX_TAGS {
            break;
        }
        let (_, opacity) = style(distance, range);
        if opacity <= 0.03 || !still_shown(seen.get(&id), guid, now) {
            continue;
        }
        calls += 1;
        let Some(at) = game::coords(m, guid) else {
            continue;
        };
        let head = (distance <= HEAD_NEAR).then(|| {
            calls += 1;
            script::ped::get_ped_bone_coords(m, guid, HEAD_BONE, Vector3::new(0.0, 0.0, 0.0))
        });
        let head = anchor(at, head.flatten());
        let (mut x, mut y) = (f32::NAN, f32::NAN);
        calls += 1;
        let visible = m
            .call(
                n::GET_SCREEN_COORD_FROM_WORLD_COORD,
                &Args::new().vector(head).ptr(&mut x).ptr(&mut y),
            )
            .is_some_and(|r| r.bool());
        if visible && projected(x, y) {
            tags.push((distance, id, x, y, name));
        }
    }
    drop(seen);
    // Another player is the same kind of character as ours, with our most
    // health (as their copies here are given).
    calls += 1;
    let most = crate::world::max_health(m, me)
        .filter(|h| *h > 0)
        .unwrap_or(200) as f32;
    perf::looked(began.elapsed(), calls);
    // Drawn with egui in the browser's look where it draws.
    let plates = tags
        .iter()
        .map(|&(distance, id, x, y, name)| {
            let (scale, opacity) = style(distance, range);
            let them = picked.0.iter().find(|c| c.id == id);
            let health = them.map(|c| health_share(c.health, most));
            crate::ui::plates::Plate {
                x,
                y,
                name: shown_name(name),
                id,
                scale,
                opacity,
                health,
                armour: them.and_then(|c| c.armour).map(armour_share),
                voice: voice_of(id),
                tag: tag_of(id, name),
            }
        })
        .collect();
    if crate::ui::show_plates(m, plates) || tags.is_empty() {
        return;
    }
    let began = Instant::now();
    fallback(m, &tags, range);
    perf::drawn(began.elapsed(), perf::Drawn::Rects);
}

/// `health` as a share of `most`, from 0 to 1.
fn health_share(health: i16, most: f32) -> f32 {
    (f32::from(health) / most.max(1.0)).clamp(0.0, 1.0)
}

/// Full armour, in the game's own number.
const FULL_ARMOUR: f32 = 100.0;

/// `armour` as a share of full armour, from 0 to 1.
fn armour_share(armour: f32) -> f32 {
    (armour / FULL_ARMOUR).clamp(0.0, 1.0)
}

/// What player `id`'s plate shows of their voice.
fn voice_of(id: u32) -> crate::ui::plates::Voice {
    use crate::ui::plates::Voice;
    if crate::voice::muted(id) {
        Voice::Muted
    } else if crate::voice::talking(Some(id)) {
        Voice::Talking
    } else {
        Voice::Quiet
    }
}

/// The fallback's plate for `name`, its label and cost: with the admin's
/// `tag` before it if that fits in `rects_left` and misses the `placed`
/// plates, else the name and ID alone, so a long tag never hides the name.
fn fit_plate(
    name: &str,
    tag: Option<(String, [u8; 3])>,
    badge: &str,
    rects_left: usize,
    placed: &[Bounds],
    make: impl Fn(&str) -> Plate,
) -> Option<(String, Plate, usize)> {
    let tagged = tag.map(|(text, color)| (format!("{text} {name}"), Some((text.len(), color))));
    tagged
        .into_iter()
        .chain([(name.to_owned(), None)])
        .find_map(|(label, tag)| {
            let mut plate = make(&label);
            if let Some((letters, color)) = tag {
                plate = plate.tagged(letters, color);
            }
            let needed = rect_count(&label, badge);
            let free = !placed.iter().any(|&p| overlaps(plate.bounds(), p));
            (needed <= rects_left && free).then_some((label, plate, needed))
        })
}

/// The nearest plates in the game's own rectangles, where egui does not draw.
fn fallback(m: &Mod, tags: &[(f32, u32, f32, f32, &str)], range: f32) {
    let aspect = m
        .call(n::GET_ASPECT_RATIO, &Args::new())
        .map(|r| r.float())
        .filter(|a| (1.0..=5.0).contains(a))
        .unwrap_or(16.0 / 9.0);
    let mut rects_left = MAX_DRAW_RECTS;
    let mut placed = Vec::with_capacity(MAX_FALLBACK);
    for &(distance, id, x, y, name) in tags {
        // An admin's tag goes before the name, in the letters this font has.
        let tag = tag_of(id, name).map(|t| (plate_tag(&t.text), t.color));
        let badge = format!("{id:02}");
        let (scale, opacity) = style(distance, range);
        let fit = fit_plate(&plate_name(name), tag, &badge, rects_left, &placed, |label| {
            Plate::new(label, &badge, x, y, aspect, scale)
        });
        let Some((label, plate, needed)) = fit else {
            continue;
        };
        let bounds = plate.bounds();
        rects_left -= needed;
        let mut available = true;
        crate::low_fps::span("plate_fallback", || {
            plate.draw(&label, &badge, |x, y, w, h, ink| {
                if available {
                    let [r, g, b, a] = color(ink, opacity);
                    available =
                        script::draw::draw_rect_rt(m, -1, x, y, w, h, 0.0, r, g, b, a).is_some();
                }
            })
        });
        if !available {
            break;
        }
        placed.push(bounds);
        if placed.len() == MAX_FALLBACK {
            break;
        }
    }
}

/// `nameplates` in F9.
pub(crate) fn command(arg: Option<&str>) -> String {
    match arg {
        Some("perf") => perf::report(shown(), range()),
        _ => format!(
            "names are {}, within {} m (Settings > General > Interface): `nameplates perf` says what they cost",
            if shown() { "shown" } else { "hidden" },
            range()
        ),
    }
}

/// What the plates cost, over 5 s windows: `nameplates perf` in F9.
pub(crate) mod perf {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    const WINDOW: Duration = Duration::from_secs(5);

    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub(super) struct Totals {
        pub pick: Duration,
        pub look: Duration,
        pub draw: Duration,
        /// Drawing with the game's rectangles, where egui does not draw.
        pub rects: Duration,
        pub calls: u64,
        pub frames: u64,
        pub quick: u64,
        pub full: u64,
        pub rect_frames: u64,
    }

    /// How the plates were drawn.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Drawn {
        /// Their pictures handed to the painter, without a frame of egui's.
        Quick,
        /// With a frame of egui's (for the menus, or the painter was not ready).
        Egui,
        /// With the game's rectangles (egui does not draw).
        Rects,
    }

    /// What the painter and the name pictures had done when a window began.
    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub(super) struct Overlay {
        pub painter: sixm_egui::Stats,
        pub pictures: u64,
    }

    impl Overlay {
        fn now() -> Self {
            Self {
                painter: sixm_egui::stats(),
                pictures: crate::ui::plates::made(),
            }
        }
        fn since(self, before: Overlay) -> Overlay {
            Overlay {
                painter: self.painter.since(before.painter),
                pictures: self.pictures.saturating_sub(before.pictures),
            }
        }
    }

    struct Windows {
        now: Totals,
        since: Option<Instant>,
        last: Option<(Totals, Duration)>,
        /// The overlay when this window began, and over the last one.
        overlay: Option<Overlay>,
        last_overlay: Option<Overlay>,
        /// When names were last sampled: a window and more ago, the last
        /// window's numbers are old and not shown.
        seen: Option<Instant>,
    }

    static WINDOWS: Mutex<Windows> = Mutex::new(Windows {
        now: Totals {
            pick: Duration::ZERO,
            look: Duration::ZERO,
            draw: Duration::ZERO,
            rects: Duration::ZERO,
            calls: 0,
            frames: 0,
            quick: 0,
            full: 0,
            rect_frames: 0,
        },
        since: None,
        last: None,
        overlay: None,
        last_overlay: None,
        seen: None,
    });

    fn with(f: impl FnOnce(&mut Totals)) {
        let mut w = WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        w.seen = Some(now);
        let since = *w.since.get_or_insert(now);
        let began = *w.overlay.get_or_insert_with(Overlay::now);
        if now.duration_since(since) >= WINDOW {
            w.last = Some((std::mem::take(&mut w.now), now.duration_since(since)));
            w.since = Some(now);
            let overlay = Overlay::now();
            w.last_overlay = Some(overlay.since(began));
            w.overlay = Some(overlay);
        }
        f(&mut w.now);
    }

    pub fn picked(took: Duration) {
        with(|t| t.pick += took)
    }
    pub fn frame() {
        with(|t| t.frames += 1)
    }
    pub fn looked(took: Duration, calls: u64) {
        with(|t| {
            t.look += took;
            t.calls += calls;
        })
    }
    /// The plates drawn, and how.
    pub fn drawn(took: Duration, how: Drawn) {
        with(|t| match how {
            Drawn::Quick | Drawn::Egui => {
                t.draw += took;
                if how == Drawn::Quick {
                    t.quick += 1;
                } else {
                    t.full += 1;
                }
            }
            Drawn::Rects => {
                t.rects += took;
                t.rect_frames += 1;
            }
        })
    }

    pub(super) fn said(t: &Totals, over: Duration, shown: bool, range: u32) -> String {
        if !shown {
            return "names are hidden: they cost nothing".into();
        }
        if t.frames == 0 {
            return format!(
                "no names were drawn in the last {:.0} s (nobody within {range} m, or not on a server)",
                over.as_secs_f32()
            );
        }
        let frames = t.frames as f64;
        let ms = |d: Duration| d.as_secs_f64() * 1000.0 / frames;
        format!(
            "names over the last {:.1} s, {:.0} fps, within {range} m: picking {:.3} ms a frame, looking {:.3} ms ({:.1} calls into the game), drawing {:.3} ms ({} alone, {} with the menus' egui), the game's rectangles {:.3} ms ({} frames)",
            over.as_secs_f32(),
            frames / over.as_secs_f64().max(0.001),
            ms(t.pick),
            ms(t.look),
            t.calls as f64 / frames,
            ms(t.draw),
            t.quick,
            t.full,
            ms(t.rects),
            t.rect_frames,
        )
    }

    /// What the overlay did over a window: every interface it drew, the
    /// names' and the menus'.
    pub(super) fn overlay_said(o: &Overlay) -> String {
        let p = &o.painter;
        let each = if p.frames == 0 {
            0.0
        } else {
            p.nanos as f64 / 1e6 / p.frames as f64
        };
        format!(
            "overlay: {} frames drawn, {each:.3} ms each in the game's present; {} textures sent ({:.2} MB); {} name pictures made",
            p.frames,
            p.sent,
            p.sent_bytes as f64 / 1e6,
            o.pictures,
        )
    }

    /// The names' numbers to show at `now`: the last whole window, or the one
    /// under way if none is whole yet; nothing, over the time since, once
    /// names were last sampled a window and more ago.
    fn shown_window(w: &Windows, now: Instant) -> (Totals, Duration) {
        match w.seen.map(|at| now.saturating_duration_since(at)) {
            Some(quiet) if quiet >= WINDOW => (Totals::default(), quiet),
            _ => match (w.last, w.since) {
                (Some(last), _) => last,
                (None, Some(since)) => (w.now, now.saturating_duration_since(since)),
                (None, None) => (Totals::default(), WINDOW),
            },
        }
    }

    pub fn report(shown: bool, range: u32) -> String {
        let w = WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let (totals, over) = shown_window(&w, now);
        let names = said(&totals, over, shown, range);
        // The overlay keeps drawing when names stop: once their windows are
        // old, it is shown from when the last one began.
        let quiet = w
            .seen
            .is_some_and(|at| now.saturating_duration_since(at) >= WINDOW);
        let overlay = w
            .last_overlay
            .filter(|_| !quiet)
            .or_else(|| w.overlay.map(|began| Overlay::now().since(began)))
            .unwrap_or_else(|| Overlay::now().since(Overlay::default()));
        format!("{names}\n{}", overlay_said(&overlay))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn an_old_window_is_not_shown_once_names_stop() {
            let start = Instant::now();
            let busy = Totals {
                frames: 300,
                ..Totals::default()
            };
            let mut w = Windows {
                now: Totals {
                    frames: 12,
                    ..Totals::default()
                },
                since: Some(start + WINDOW),
                last: Some((busy, WINDOW)),
                overlay: None,
                last_overlay: None,
                seen: Some(start + WINDOW + Duration::from_secs(1)),
            };
            // Names still coming: the last whole window.
            let soon = start + WINDOW + Duration::from_secs(2);
            assert_eq!(shown_window(&w, soon), (busy, WINDOW));
            // A window and more since names were last sampled: nothing.
            let later = start + 3 * WINDOW;
            let (t, over) = shown_window(&w, later);
            assert_eq!(t.frames, 0);
            assert_eq!(over, later - (start + WINDOW + Duration::from_secs(1)));
            // No whole window yet: the one under way.
            w.last = None;
            assert_eq!(shown_window(&w, soon), (w.now, Duration::from_secs(2)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chats_tags_are_taken_for_the_right_player_and_bad_ones_left_out() {
        let lua = mlua::Lua::new();
        let list: mlua::Table = lua
            .load(
                r#"return {
                    {id = 5, name = "Ann", text = "[Admin]", color = {230, 60, 60}, bold = true},
                    {id = 6, name = "Bo", text = "", color = {1, 2, 3}},
                    {id = 7, name = "Cy", text = "[Dev]", color = {1, 2}},
                    {id = 8, name = "Di", text = "[Dev]", color = {300, -4, 0.4}},
                    "not a tag",
                }"#,
            )
            .eval()
            .unwrap();
        set_tags(&list);
        let red = crate::ui::plates::Tag {
            text: "[Admin]".into(),
            color: [230, 60, 60],
            bold: true,
        };
        assert_eq!(tag_of(5, "Ann"), Some(red));
        assert_eq!(tag_of(5, "Someone else"), None, "not after they leave");
        assert_eq!(tag_of(6, "Bo"), None);
        assert_eq!(tag_of(7, "Cy"), None);
        assert_eq!(tag_of(8, "Di").map(|t| t.color), Some([255, 0, 0]));
        set_tags(&lua.create_table().unwrap());
        assert_eq!(tag_of(5, "Ann"), None);
        set_tags(&list);
        clear_tags();
        assert_eq!(tag_of(5, "Ann"), None, "cleared");
        // Off a server the tags go even with names hidden (nobody is picked).
        set_tags(&list);
        OFF.store(true, Ordering::Relaxed);
        pick(&larp_net::View::default());
        OFF.store(false, Ordering::Relaxed);
        assert_eq!(tag_of(5, "Ann"), None, "cleared off a server, hidden");
    }

    #[test]
    fn the_fallback_plate_draws_the_tag_in_its_colour() {
        assert_eq!(plate_tag(" [Admin] "), "[Admin]");
        assert_eq!(plate_tag("Dév"), "D?v");
        let label = "[Admin] Ann";
        let plate = Plate::new(label, "05", 0.5, 0.5, 1.0, 1.0).tagged(7, [230, 60, 60]);
        let (mut tag, mut text) = (0, 0);
        plate.draw(label, "05", |_, _, _, _, ink| match ink {
            Ink::Tag([230, 60, 60]) => tag += 1,
            Ink::Text => text += 1,
            _ => {}
        });
        assert!(tag > 10 && text > 3, "{tag} {text}");
    }

    #[test]
    fn armour_is_a_share_of_full_armour() {
        assert_eq!(armour_share(0.0), 0.0);
        assert_eq!(armour_share(FULL_ARMOUR / 2.0), 0.5);
        assert_eq!(armour_share(FULL_ARMOUR * 3.0), 1.0);
    }

    #[test]
    fn health_is_a_share_of_the_most() {
        assert_eq!(health_share(200, 200.0), 1.0);
        assert_eq!(health_share(100, 200.0), 0.5);
        assert_eq!(health_share(0, 200.0), 0.0);
        assert_eq!(health_share(-3, 200.0), 0.0);
        assert_eq!(health_share(456, 200.0), 1.0, "never past full");
        assert_eq!(health_share(5, 0.0), 1.0);
    }

    #[test]
    fn hiding_names_is_kept_in_a_file() {
        let dir = std::env::temp_dir().join(format!("sixm-nameplates-{}", std::process::id()));
        keep(&dir, false).unwrap();
        assert!(dir.join(OFF_FILE).exists());
        keep(&dir, true).unwrap();
        assert!(!dir.join(OFF_FILE).exists());
        // Shown twice over is no error.
        keep(&dir, true).unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_range_defaults_to_120_m_and_is_kept_within_bounds() {
        assert_eq!(DEFAULT_RANGE, 120);
        assert!(RANGES.contains(&DEFAULT_RANGE));
        assert_eq!(DEFAULT_RANGE % RANGE_STEP, 0, "the default is on a slider step");
        assert_eq!(read_range(None), DEFAULT_RANGE);
        assert_eq!(read_range(Some("not a number")), DEFAULT_RANGE);
        assert_eq!(read_range(Some(" 90\n")), 90);
        assert_eq!(read_range(Some("1")), *RANGES.start());
        assert_eq!(read_range(Some("100000")), *RANGES.end());
        assert_eq!(*RANGES.start() % RANGE_STEP + *RANGES.end() % RANGE_STEP, 0);
    }

    #[test]
    fn only_connected_remote_players() {
        assert!(remote(Some(2), 3, false));
        assert!(!remote(Some(2), 2, false));
        assert!(!remote(Some(2), 99, true));
        assert!(!remote(None, 3, false));
        assert!(!remote(Some(2), 0, false));
    }
    #[test]
    fn selection_keeps_the_same_ties_and_order() {
        for n in 0..=40 {
            let mut rows: Vec<_> = (0..n).rev().map(|id| (id % 3, id)).collect();
            let mut expected = rows.clone();
            expected.sort_unstable();
            expected.truncate(MAX_CANDIDATES);
            nearest(&mut rows, Ord::cmp);
            assert_eq!(rows, expected);
        }
    }
    #[test]
    fn cached_budget_matches_draw_strokes() {
        for b in 0u8..=127 {
            let mut expected = 4;
            strokes(glyph(b), |_, _, _, _| expected += 1);
            assert_eq!(rect_count(std::str::from_utf8(&[b]).unwrap(), ""), expected);
        }
    }
    #[test]
    fn players_are_looked_at_in_turn_a_few_a_frame() {
        let guid = |n| Guid { low: n, high: 0 };
        let nearby: Vec<_> = (1..=MAX_CANDIDATES as u32)
            .map(|id| (id, guid(u64::from(id))))
            .collect();
        let mut seen = BTreeMap::new();
        let start = Instant::now();
        let mut last = BTreeMap::new();
        for frame in 0..40u32 {
            let now = start + Duration::from_millis(u64::from(frame) * 16);
            let due = due(&nearby, &seen, LOOKS, now);
            assert!(due.len() <= LOOKS);
            if frame == 0 {
                assert_eq!(due, [0, 1], "the nearest first, when nobody was seen yet");
            }
            for i in due {
                let (id, guid) = nearby[i];
                seen.insert(
                    id,
                    Seen {
                        guid,
                        shown: true,
                        at: now,
                    },
                );
                if let Some(before) = last.insert(id, frame) {
                    assert_eq!(
                        frame - before,
                        (MAX_CANDIDATES / LOOKS) as u32,
                        "every fourth frame"
                    );
                }
            }
        }
        assert_eq!(last.len(), MAX_CANDIDATES);
        // Another replica for the same player is looked at at once.
        let mut moved = nearby.clone();
        moved[5].1 = guid(99);
        assert_eq!(due(&moved, &seen, LOOKS, start)[0], 5);
    }

    #[test]
    fn players_coming_all_the_time_cannot_keep_an_old_answer() {
        let guid = |n: u32| Guid {
            low: u64::from(n),
            high: 0,
        };
        let start = Instant::now();
        let mut seen: BTreeMap<u32, Seen> = BTreeMap::new();
        let stay: Vec<(u32, Guid)> = (1..=6).map(|id| (id, guid(id))).collect();
        let mut next = 100;
        for frame in 0..300u64 {
            let now = start + Duration::from_millis(frame * 33);
            // Six stay near; the two farther places are new players every
            // frame, as many as are looked at a frame.
            let mut nearby = stay.clone();
            for _ in 0..LOOKS {
                nearby.push((next, guid(next)));
                next += 1;
            }
            seen.retain(|id, _| nearby.iter().any(|n| n.0 == *id));
            for i in due(&nearby, &seen, LOOKS, now) {
                let (id, guid) = nearby[i];
                seen.insert(
                    id,
                    Seen {
                        guid,
                        shown: true,
                        at: now,
                    },
                );
            }
            if frame >= 3 {
                for &(id, guid) in &stay {
                    assert!(
                        still_shown(seen.get(&id), guid, now),
                        "#{id} not looked at for {} ms at frame {frame}",
                        now.duration_since(seen[&id].at).as_millis()
                    );
                }
            }
        }
    }

    #[test]
    fn after_a_pause_nobody_shows_until_looked_at_again() {
        let guid = Guid { low: 7, high: 0 };
        let at = Instant::now();
        let seen = Seen {
            guid,
            shown: true,
            at,
        };
        assert!(still_shown(
            Some(&seen),
            guid,
            at + Duration::from_millis(100)
        ));
        assert!(still_shown(Some(&seen), guid, at + STALE));
        // Paused, or the map open: the answer is old on the way back.
        assert!(!still_shown(Some(&seen), guid, at + Duration::from_secs(3)));
        // Another replica, or never seen, or seen hidden.
        assert!(!still_shown(Some(&seen), Guid { low: 8, high: 0 }, at));
        assert!(!still_shown(None, guid, at));
        assert!(!still_shown(
            Some(&Seen {
                shown: false,
                ..seen
            }),
            guid,
            at
        ));
        // The oldest is looked at first on the way back.
        let mut all = BTreeMap::new();
        all.insert(
            1,
            Seen {
                at: at + Duration::from_millis(50),
                ..seen
            },
        );
        all.insert(2, Seen { at, ..seen });
        all.insert(
            3,
            Seen {
                at: at + Duration::from_millis(20),
                ..seen
            },
        );
        let nearby = [(1, guid), (2, guid), (3, guid)];
        assert_eq!(
            due(&nearby, &all, LOOKS, at + Duration::from_secs(3)),
            [1, 2]
        );
        // Hidden names are not picked: they cost nothing.
        assert!(perf::said(&perf::Totals::default(), STALE, false, 120).contains("nothing"));
    }

    #[test]
    fn perf_says_the_cost_a_frame() {
        let t = perf::Totals {
            pick: Duration::from_millis(30),
            look: Duration::from_millis(150),
            draw: Duration::from_millis(60),
            calls: 3000,
            frames: 300,
            quick: 297,
            full: 3,
            ..Default::default()
        };
        let said = perf::said(&t, Duration::from_secs(5), true, 120);
        assert!(said.contains("60 fps"), "{said}");
        assert!(
            said.contains("picking 0.100 ms") && said.contains("looking 0.500 ms (10.0 calls"),
            "{said}"
        );
        assert!(
            said.contains("drawing 0.200 ms (297 alone, 3 with the menus' egui)"),
            "{said}"
        );
        assert!(
            said.contains("the game's rectangles 0.000 ms (0 frames)"),
            "{said}"
        );
        let rects = perf::Totals {
            rects: Duration::from_millis(90),
            rect_frames: 300,
            ..t
        };
        let said = perf::said(&rects, Duration::from_secs(5), true, 120);
        assert!(
            said.contains("drawing 0.200 ms") && said.contains("rectangles 0.300 ms (300 frames)"),
            "{said}"
        );
        assert!(perf::said(&t, Duration::from_secs(5), false, 120).contains("hidden"));
        let overlay = perf::Overlay {
            painter: sixm_egui::Stats {
                frames: 300,
                nanos: 30_000_000,
                sent: 2,
                sent_bytes: 64_000,
            },
            pictures: 2,
        };
        let said = perf::overlay_said(&overlay);
        assert!(
            said.contains("300 frames drawn, 0.100 ms each")
                && said.contains("2 textures sent (0.06 MB); 2 name pictures made"),
            "{said}"
        );
        assert!(
            perf::said(&perf::Totals::default(), Duration::from_secs(5), true, 120)
                .contains("no names")
        );
    }

    #[test]
    fn one_frame_gets_its_tags_once() {
        let mut drawn = None;
        let frames = [7, 7, 8, 9, 9, 9, 10].map(Some);
        let drew = frames.map(|f| new_frame(&mut drawn, f));
        assert_eq!(drew, [true, false, true, true, false, false, true]);
        assert!(new_frame(&mut drawn, None) && new_frame(&mut drawn, None));
        assert!(new_frame(&mut drawn, Some(10)));
    }
    #[test]
    fn projection_rejects_edges_and_invalid_returns() {
        assert!(projected(0.5, 0.5));
        assert!(!projected(f32::NAN, 0.5));
        assert!(!projected(0.5, f32::INFINITY));
        assert!(!projected(1.1, 0.5));
        assert!(!projected(0.5, 0.02));
    }
    #[test]
    fn strokes_reproduce_every_supported_glyph_without_overlap() {
        for c in b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz[]0123456789_-.?" {
            let mut actual = [0; 5];
            let bitmap = glyph(*c);
            assert_ne!(bitmap, [0; 5]);
            strokes(bitmap, |x, y, w, h| {
                for row in &mut actual[y..y + h] {
                    for col in x..x + w {
                        let bit = 4 >> col;
                        assert_eq!(*row & bit, 0);
                        *row |= bit;
                    }
                }
            });
            assert_eq!(actual, bitmap);
        }
    }
    #[test]
    fn names_keep_case_and_safe_fallbacks() {
        assert_eq!(plate_name("troid"), "troid");
        assert_eq!(plate_name("  Bobby_Boi-2.  "), "Bobby_Boi-2.");
        assert_eq!(plate_name("  "), "Player");
        assert_eq!(plate_name("a\u{202e}b"), "a?b");
        assert_eq!(plate_name("abcdefghijklmnopq"), "abcdefghijklmnop");
    }
    #[test]
    fn egui_names_keep_letters_and_drop_hidden_marks() {
        assert_eq!(shown_name("  Zoë Ñ  "), "Zoë Ñ");
        assert_eq!(shown_name("a\u{202e}b\tc"), "abc");
        assert_eq!(shown_name(" \u{200b} "), "Player");
        assert_eq!(shown_name("abcdefghijklmnopq"), "abcdefghijklmnop");
    }
    #[test]
    fn name_and_badge_fit_with_a_bounded_draw_budget() {
        let widest = plate_name("m".repeat(MAX_NAME_CHARS).as_str());
        let id = u32::MAX.to_string();
        assert!(rect_count(&widest, &id) <= MAX_DRAW_RECTS);
        assert!(MAX_FALLBACK * rect_count("troid", "02") <= MAX_DRAW_RECTS);
        for (x, y) in [(0.04, 0.08), (0.5, 0.5), (0.96, 0.96)] {
            let mut drawn = 0;
            Plate::new(&widest, &id, x, y, 1.0, 1.0).draw(&widest, &id, |cx, cy, w, h, _| {
                drawn += 1;
                assert!(cx - w / 2.0 > 0.0 && cx + w / 2.0 < 1.0);
                assert!(cy - h / 2.0 > 0.0 && cy + h / 2.0 < y);
            });
            assert_eq!(drawn, rect_count(&widest, &id));
        }
        // A tag too costly with the name: the name and ID are still drawn.
        let name = plate_name(&"B".repeat(MAX_NAME_CHARS));
        let tag = plate_tag(&"B".repeat(MAX_NAME_CHARS));
        let make = |label: &str| Plate::new(label, &id, 0.5, 0.5, 16.0 / 9.0, 1.0);
        assert!(rect_count(&format!("{tag} {name}"), &id) > MAX_DRAW_RECTS);
        let (label, plate, needed) =
            fit_plate(&name, Some((tag, [255, 0, 0])), &id, MAX_DRAW_RECTS, &[], make).unwrap();
        assert_eq!((label.as_str(), plate.tag.0), (name.as_str(), 0));
        assert_eq!(needed, rect_count(&name, &id));
        let mut drawn = 0;
        plate.draw(&label, &id, |_, _, _, _, _| drawn += 1);
        assert_eq!(drawn, needed);
        // A short one fits and is drawn before the name, within the cap.
        let (label, plate, needed) =
            fit_plate("Ann", Some(("[Admin]".into(), [255, 0, 0])), "02", MAX_DRAW_RECTS, &[], make)
                .unwrap();
        assert_eq!((label.as_str(), plate.tag.0), ("[Admin] Ann", 7));
        assert!(MAX_FALLBACK * needed <= MAX_DRAW_RECTS);
        // Nothing left: no plate at all.
        assert!(fit_plate(&name, None, &id, rect_count(&name, &id) - 1, &[], make).is_none());
    }

    #[test]
    fn falling_back_on_invalid_native_head_positions() {
        let at = Vector3::new(10.0, -4.0, 12.0);
        let head = Vector3::new(10.2, -4.2, 12.9);
        let good = anchor(at, Some(head));
        assert_eq!(good.x, head.x);
        assert_eq!(good.z, head.z + 0.22);
        for bad in [
            None,
            Some(at),
            Some(Vector3::new(f32::NAN, at.y, at.z + 1.0)),
            Some(Vector3::new(at.x + 2.0, at.y, at.z + 1.0)),
        ] {
            let p = anchor(at, bad);
            assert_eq!([p.x, p.y, p.z], [at.x, at.y, at.z + 1.12]);
        }
    }

    #[test]
    fn farther_plates_shrink_fade_and_cannot_cover_nearer_plates() {
        let range = DEFAULT_RANGE as f32;
        let (near_scale, near_alpha) = style(3.0, range);
        let (far_scale, far_alpha) = style(range - 2.0, range);
        assert!(near_scale > far_scale && near_alpha > far_alpha);
        for range in [*RANGES.start(), DEFAULT_RANGE, *RANGES.end()].map(|r| r as f32) {
            assert_eq!(style(range, range).1, 0.0);
            assert!(style(range - 8.0, range).1 > 0.9, "fully shown until near the cutoff");
        }
        let a = Plate::new("Troid", "02", 0.50, 0.50, 16.0 / 9.0, near_scale).bounds();
        let b = Plate::new("Bobby", "17", 0.51, 0.51, 16.0 / 9.0, far_scale).bounds();
        let c = Plate::new("Bobby", "17", 0.61, 0.61, 16.0 / 9.0, far_scale).bounds();
        assert!(overlaps(a, b));
        assert!(!overlaps(a, c));
    }
}
