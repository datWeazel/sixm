//! `map.numbers`: numbers on the game's own map, for postals and the like.
//! Each is a blip whose icon is the number, drawn here.
//!
//! A blip's icon is a sprite, named by a 32-bit hash. The game looks the hash
//! up in one sorted list (`{hash, pad, record}`, 16 bytes an entry) and draws
//! the picture its record names: a key of the picture store, where
//! [`crate::game_picture`] puts pictures, and the texture's hash. So a number
//! needs a picture, a record and an entry in that list.
//!
//! The record's layout and the list are [VISE](https://github.com/letilav0/VISE)'s
//! findings for this build (MIT, `mods/sixm/VISE-LICENSE`; its `docs/ui/map.md`),
//! used here without its hook: the list's code stays as it is. The list is
//! copied once, with room for ours on its end, and the game is pointed at the
//! copy. Our hashes are above every one the game has, so it stays sorted and
//! its first part stays as it was: a search already running finds the same.
//! The game keeps pointers to the records and the list, so neither is freed:
//! a number used before finds its own again, and [`MOST_PICTURES`] bounds them.
//! They outlive this DLL too (it can be reloaded in the same game), and so do
//! the pictures in the game's store, so the bound is the game process's, not
//! this DLL's: our copy of the list carries a [`Note`] just before its first
//! entry, with its room and how many pictures were charged. A picture is
//! charged before it goes into the store, and the charge stays whatever
//! happens next (no sprite yet, a refusal, the DLL unloaded). A DLL loaded
//! later reads the note, adds to that copy and counts on from there.
//!
//! A map with every postal on it is unreadable from far out, so fewer show
//! the further it is zoomed out ([`ranks`], [`crate::map_zoom`]).

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use larp_mod_api::{Args, Mod, Vector3, natives as n};
use mlua::{Table, Value};

/// The most numbers on the map, all resources together. The game has 3,300
/// places for blips and uses several hundred itself; 2,018 of ours were seen
/// on its map at once.
pub(crate) const MOST: usize = 2000;
/// The most different numbers in a session: each keeps a picture of 16 KiB.
const MOST_PICTURES: usize = 4000;
/// How far apart, in metres, the numbers are on a map zoomed all the way out.
const SPREAD: f32 = 300.0;
const MOST_SPREAD: f32 = 5000.0;

/// The game's list of sprites: where it is, then how many (16 bits).
const TABLE: usize = 0x0999_A9C8;
const ENTRY: usize = 16;
/// The search in it, whole: it reads the count, then the list, every time.
const LOOKUP: (usize, &[u8]) = (
    0x01CC_3750,
    &[
        0x56, 0x0F, 0xB7, 0x15, 0x78, 0x72, 0xCD, 0x07, 0x48, 0x85, 0xD2, 0x74, 0x51, 0x4C, 0x8B,
        0x05, 0x64, 0x72, 0xCD, 0x07, 0x49, 0x89, 0xD1, 0x4C, 0x89, 0xC0, 0x4D, 0x89, 0xCA, 0x49,
        0xD1, 0xEA, 0x4D, 0x89, 0xD3, 0x4C, 0x89, 0xD6, 0x49, 0xC1, 0xE3, 0x04, 0x48, 0xF7, 0xD6,
        0x4E, 0x8D, 0x5C, 0x18, 0x10, 0x4C, 0x01, 0xCE, 0x41, 0x39, 0x4B, 0xF0, 0x49, 0x0F, 0x43,
        0xF2, 0x49, 0x0F, 0x42, 0xC3, 0x49, 0x89, 0xF1, 0x48, 0x85, 0xF6, 0x7F, 0xD1, 0xC1, 0xE2,
        0x04, 0x49, 0x01, 0xD0, 0x4C, 0x39, 0xC0, 0x74, 0x0A, 0x39, 0x08, 0x75, 0x06, 0x48, 0x8B,
        0x40, 0x08, 0xEB, 0x02, 0x31, 0xC0, 0x5E, 0xC3,
    ],
);
/// Where the game uses a record: its size, the setter that keeps it in the
/// blip, and the draws that read its picture, its plate and its second part.
const RECORD_USES: [(&str, usize, &[u8]); 6] = [
    (
        "record's size",
        0x00EE_35BC,
        &[0xBA, 0x70, 0x00, 0x00, 0x00],
    ),
    (
        "sprite setter",
        0x0130_17B8,
        &[
            0x89, 0x51, 0x40, 0x89, 0xD1, 0xE8, 0x8E, 0x1F, 0x9C, 0x00, 0x48, 0x89, 0x46, 0x20,
        ],
    ),
    (
        "record's picture",
        0x0151_7C68,
        &[0x44, 0x8B, 0x46, 0x40, 0x48, 0x8B, 0x56, 0x08],
    ),
    (
        "record's plate",
        0x0062_33B8,
        &[
            0x44, 0x8B, 0x7B, 0x54, 0x44, 0x89, 0xF9, 0xE8, 0x8C, 0x03, 0x6A, 0x01,
        ],
    ),
    (
        "record's second part",
        0x02A5_E200,
        &[0x45, 0x8B, 0x67, 0x5C, 0x4C, 0x89, 0xC3, 0x45, 0x85, 0xE4],
    ),
    (
        "second part's plate",
        0x02A5_E261,
        &[
            0x41, 0x8B, 0x6E, 0x54, 0x89, 0xE9, 0xE8, 0xE4, 0x54, 0x26, 0xFF,
        ],
    ),
];

/// A record: the picture's key, its texture's hash, the plate behind it and
/// the sprite drawn with it. The rest is copied from one of the game's.
#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct Record([u8; 0x70]);
const PICTURE_AT: usize = 0x08;
const TEXTURE_AT: usize = 0x40;
const PLATE_AT: usize = 0x54;
const SECOND_AT: usize = 0x5C;

/// The sprite whose record ours are copied from: the game's safehouse.
const MODEL: u32 = 0x9386_A142;
/// In a blip: where it shows on each of the four kinds of map (radar, big map
/// and two more), worked out from its styles and read each time one is drawn
/// (title+0x5266EF0): how far off in metres, or a word below 0. And its handle.
const BLIP_SHOWS_AT: usize = 0x8C;
const BLIP_HANDLE_AT: usize = 0x140;
/// The word for nowhere.
const NOWHERE: [i32; 4] = [-88; 4];

/// `blip_style_mission`. Most of the game's styles for places name what the map
/// makes of their icon when it is zoomed out: a plain square, then nothing
/// (title+0x2A5E3B0, +0x2A5E4B0). A mission's names none and keeps its icon.
const STYLE: u32 = 0x63B8_3205;
/// Two of the game's styles with one part each, so that on a blip they change
/// only that: where it shows (always on the map, on the minimap only when it is
/// inside), and all its colours to white, which leaves a picture its own.
const NOT_ON_THE_EDGE: u32 = 0xF629_9840;
const WHITE_ONLY: u32 = 0x3D9C_88B0;

// ---- what scripts ask for ---------------------------------------------------

/// A number and where it goes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Number {
    text: String,
    at: [f32; 2],
    /// What the map says when it is pointed at.
    label: String,
}

/// One resource's numbers.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Asked {
    numbers: Vec<Number>,
    /// Metres apart on a map zoomed all the way out; 0: all show at any zoom.
    spread: f32,
}

/// Every resource's, by its name.
#[derive(Default)]
pub(crate) struct Wanted {
    by_resource: BTreeMap<String, Asked>,
    /// Counts the changes.
    edits: u64,
}

impl Wanted {
    /// `asked` in place of what this resource had on the map.
    pub(crate) fn set(&mut self, owner: &str, asked: Asked) {
        if asked.numbers.is_empty() {
            self.release(owner);
        } else if self.by_resource.get(owner) != Some(&asked) {
            self.by_resource.insert(owner.to_owned(), asked);
            self.edits += 1;
        }
    }

    pub(crate) fn release(&mut self, owner: &str) {
        if self.by_resource.remove(owner).is_some() {
            self.edits += 1;
        }
    }

    #[cfg(test)]
    pub(crate) fn count(&self, owner: &str) -> usize {
        self.by_resource.get(owner).map_or(0, |a| a.numbers.len())
    }
}

/// `map.numbers(list, options)`: a list of `{x, y, number}`, and
/// `{label?, spread?}`.
pub(crate) fn parse(list: Option<Table>, options: Option<Table>) -> mlua::Result<Asked> {
    let wrong = |e: String| mlua::Error::runtime(e);
    let (mut word, mut spread) = (None, SPREAD);
    if let Some(o) = options {
        word = o.get::<Option<String>>("label")?;
        spread = o.get::<Option<f32>>("spread")?.unwrap_or(SPREAD);
        if !(0.0..=MOST_SPREAD).contains(&spread) {
            return Err(wrong(format!("spread is 0 to {MOST_SPREAD} metres")));
        }
    }
    let mut numbers = Vec::new();
    for entry in list.iter().flat_map(Table::sequence_values::<Table>) {
        let entry = entry?;
        if numbers.len() == MOST {
            return Err(wrong(format!("at most {MOST} numbers on the map")));
        }
        let text = match entry.get::<Value>("number")? {
            Value::Integer(i) => i.to_string(),
            Value::Number(f) if f.fract() == 0.0 && f.abs() < 1e6 => format!("{f:.0}"),
            Value::String(s) => s.to_str()?.to_owned(),
            _ => return Err(wrong("each entry needs a whole `number`".into())),
        };
        glyphs(&text).map_err(wrong)?;
        let at: [f32; 2] = [entry.get("x")?, entry.get("y")?];
        if !at.iter().all(|c| c.is_finite() && c.abs() < 100_000.0) {
            return Err(wrong("a number needs finite x and y below 100000".into()));
        }
        let label = match &word {
            Some(word) => format!("{word} {text}"),
            None => text.clone(),
        };
        numbers.push(Number {
            text,
            at,
            label: crate::playerblips::label_text(&label),
        });
    }
    Ok(Asked { numbers, spread })
}

/// The order in which numbers appear as the map comes closer: the first one
/// first, then always the one farthest from all before it. For each, how far
/// that is, in metres. At any distance `d`, those with `d` or more are that far
/// from each other, and every other one is nearer than `d` to one of them.
fn ranks(at: &[[f32; 2]]) -> Vec<f32> {
    let mut out = vec![f32::INFINITY; at.len()];
    let (mut xs, mut ys): (Vec<f32>, Vec<f32>) = at.iter().map(|p| (p[0], p[1])).unzip();
    let mut near = vec![f32::INFINITY; at.len()];
    let mut left: Vec<usize> = (0..at.len()).collect();
    let mut next = 0;
    while !left.is_empty() {
        let (x, y) = (xs[next], ys[next]);
        out[left[next]] = near[next].sqrt();
        left.swap_remove(next);
        xs.swap_remove(next);
        ys.swap_remove(next);
        near.swap_remove(next);
        for ((near, px), py) in near.iter_mut().zip(&xs).zip(&ys) {
            let d = (px - x) * (px - x) + (py - y) * (py - y);
            *near = near.min(d);
        }
        // Of equals the first in the list, so that it is the same every time.
        let best = (0..left.len())
            .max_by(|&a, &b| near[a].total_cmp(&near[b]).then(left[b].cmp(&left[a])));
        next = best.unwrap_or(0);
    }
    out
}

/// By how much the metres between numbers shrink: 1 all the way out, less the
/// closer the map. 0, and all of them show: it isn't open, its zoom isn't known,
/// or it is as close as it goes.
fn apart(open: bool, closer: Option<(f32, f32)>) -> f32 {
    match closer {
        Some((times, most)) if open && times < most * 0.95 => 1.0 / times,
        _ => 0.0,
    }
}

// ---- the picture ------------------------------------------------------------

/// `0` to `9` and `-`, 40 x 56 each, white on black. Barlow Condensed Bold
/// (The Barlow Project Authors, SIL Open Font License 1.1).
static DIGITS: &[u8] = &crate::map_digits::PNG;
const CELL: (usize, usize) = (40, 56);
const ADVANCE: [usize; 11] = [36, 23, 35, 35, 39, 35, 35, 33, 35, 35, 26];
const PAPER: [u8; 3] = [0xA9, 0xC3, 0xFF];
const INK: [u8; 3] = [0x10, 0x13, 0x1F];

fn digits() -> Result<Vec<u8>, String> {
    let (w, h, rgba) = crate::game_picture::decode_png(DIGITS)?;
    if (w as usize, h as usize) != (CELL.0 * ADVANCE.len(), CELL.1) {
        return Err("the digits' picture has another size".into());
    }
    Ok(rgba.chunks(4).map(|p| p[0]).collect())
}

fn glyphs(text: &str) -> Result<Vec<usize>, String> {
    if text.is_empty() || text.len() > 6 {
        return Err("a number has 1 to 6 digits".into());
    }
    text.bytes()
        .map(|b| match b {
            b'0'..=b'9' => Ok(usize::from(b - b'0')),
            b'-' => Ok(10),
            _ => Err("a number has digits and - only".to_owned()),
        })
        .collect()
}

/// `text` dark on a light plate with round corners, in the middle of a square
/// of `side` pixels, clear around it.
fn draw(text: &str, side: usize, digits: &[u8]) -> Result<Vec<u8>, String> {
    let glyphs = glyphs(text)?;
    let s = side as f32;
    let letters: usize = glyphs.iter().map(|&g| ADVANCE[g]).sum();
    // Four digits fill the width; fewer keep their height.
    let k = (0.84 * s / letters as f32).min(0.34 * s / CELL.1 as f32);
    let (text_w, text_h) = (letters as f32 * k, CELL.1 as f32 * k);
    let rim = s / 40.0;
    let (half_w, half_h) = (text_w / 2.0 + 0.065 * s, text_h / 2.0 + 0.075 * s);
    let round = 0.09 * s;
    let mid = s / 2.0;
    // How much of a pixel lies inside the plate, `inset` from its edge.
    let inside = |x: f32, y: f32, inset: f32| {
        let r = (round - inset).max(0.0);
        let dx = ((x - mid).abs() - (half_w - inset - r)).max(0.0);
        let dy = ((y - mid).abs() - (half_h - inset - r)).max(0.0);
        (r - dx.hypot(dy) + 0.5).clamp(0.0, 1.0)
    };
    let row = CELL.0 * ADVANCE.len();
    // The share of ink under a pixel: the average of the glyph's under it.
    let ink = |x: usize, y: usize| {
        let mut sum = 0.0;
        for i in 0..16 {
            let gx = ((x as f32 + ((i % 4) as f32 + 0.5) / 4.0) - (mid - text_w / 2.0)) / k;
            let gy = ((y as f32 + ((i / 4) as f32 + 0.5) / 4.0) - (mid - text_h / 2.0)) / k;
            if gx < 0.0 || gy < 0.0 || gy >= CELL.1 as f32 {
                continue;
            }
            let mut at = gx;
            for &g in &glyphs {
                let adv = ADVANCE[g] as f32;
                if at < adv {
                    let cx = at + (CELL.0 as f32 - adv) / 2.0;
                    if (0.0..CELL.0 as f32).contains(&cx) {
                        sum += f32::from(digits[gy as usize * row + g * CELL.0 + cx as usize]);
                    }
                    break;
                }
                at -= adv;
            }
        }
        sum / (16.0 * 255.0)
    };
    let mut out = Vec::with_capacity(side * side * 4);
    for y in 0..side {
        for x in 0..side {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let paper = inside(fx, fy, rim) * (1.0 - ink(x, y));
            for c in 0..3 {
                out.push(
                    (f32::from(INK[c]) + (f32::from(PAPER[c]) - f32::from(INK[c])) * paper).round()
                        as u8,
                );
            }
            out.push((inside(fx, fy, 0.0) * 255.0).round() as u8);
        }
    }
    Ok(out)
}

/// Pixels across a number's picture.
const SIDE: usize = 64;

/// The number's picture, in the game's store.
fn picture(digits: &mut Vec<u8>, text: &str) -> Result<(u64, u32), String> {
    if digits.is_empty() {
        *digits = self::digits()?;
    }
    let pixels = draw(text, SIDE, digits)?;
    crate::game_picture::put(
        &format!("sixm_number_{text}"),
        SIDE as u32,
        SIDE as u32,
        &pixels,
    )
}

// ---- the list ---------------------------------------------------------------

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct Entry([u8; ENTRY]);

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// The record a sprite's hash has in a copy of the list.
fn find(table: &[u8], hash: u32) -> Option<usize> {
    let (entries, _) = table.as_chunks::<ENTRY>();
    let i = entries.binary_search_by_key(&hash, |e| u32_at(e, 0)).ok()?;
    Some(u64::from_le_bytes(entries[i][8..].try_into().ok()?) as usize)
}

/// The first of `count` hashes above every one in the list.
fn first_hash(table: &[u8], count: usize) -> Result<u32, String> {
    let (entries, rest) = table.as_chunks::<ENTRY>();
    if entries.is_empty()
        || !rest.is_empty()
        || !entries.is_sorted_by(|a, b| u32_at(a, 0) < u32_at(b, 0))
    {
        return Err("the sprite list is not as expected".into());
    }
    let first = u32_at(&entries[entries.len() - 1], 0).checked_add(1);
    first
        .filter(|f| {
            f.checked_add(count as u32).is_some() && entries.len() + count <= usize::from(u16::MAX)
        })
        .ok_or_else(|| "no room at the end of the sprite list".into())
}

/// Where the list is, and a copy of it.
fn read_table(base: usize) -> Result<(usize, Vec<u8>), String> {
    let mut head = [0u8; 10];
    if !crate::pool::copy(base + TABLE, &mut head) {
        return Err("the sprite list is not readable".into());
    }
    let at = u64::from_le_bytes(head[..8].try_into().unwrap_or_default()) as usize;
    let count = usize::from(u16::from_le_bytes([head[8], head[9]]));
    if at == 0 || count == 0 {
        return Err("the sprite list is not there yet".into());
    }
    let mut table = vec![0u8; count * ENTRY];
    if !crate::pool::copy(at, &mut table) {
        return Err("the sprite list is not readable".into());
    }
    Ok((at, table))
}

fn read_record(table: &[u8], hash: u32) -> Result<Record, String> {
    let at = find(table, hash).ok_or_else(|| format!("the game has no sprite {hash:08X}"))?;
    let mut r = Record([0; 0x70]);
    if at == 0 || !crate::pool::copy(at, &mut r.0) {
        return Err(format!("sprite {hash:08X} is not readable"));
    }
    Ok(r)
}

fn with_picture(mut r: Record, picture: u64, texture: u32, second: u32) -> Record {
    r.0[PICTURE_AT..][..8].copy_from_slice(&picture.to_le_bytes());
    r.0[TEXTURE_AT..][..4].copy_from_slice(&texture.to_le_bytes());
    r.0[PLATE_AT..][..4].fill(0);
    r.0[SECOND_AT..][..4].copy_from_slice(&second.to_le_bytes());
    r
}

fn checks(base: usize) -> Result<(), String> {
    let uses = RECORD_USES
        .iter()
        .copied()
        .chain([("sprite search", LOOKUP.0, LOOKUP.1)]);
    for (what, rva, bytes) in uses {
        let mut now = vec![0u8; bytes.len()];
        if !crate::pool::copy(base + rva, &mut now) || now != bytes {
            return Err(format!(
                "the {what} is not as expected (another game build, or a mod such as VISE changed it)"
            ));
        }
    }
    Ok(())
}

/// The copy of the list the game was given: where it is, and for how many.
static LIST: Mutex<Option<(usize, usize)>> = Mutex::new(None);

/// What our copy of the list carries in the 16 bytes just before its first
/// entry: a mark, its room, and how many pictures were charged in this game
/// process (every load of this DLL together), each before it went into the
/// game's store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Note {
    room: u32,
    pictures: u32,
}

const NOTE_MARK: [u8; 8] = *b"sixm#num";

impl Note {
    fn entry(self) -> Entry {
        let mut e = [0u8; ENTRY];
        e[..8].copy_from_slice(&NOTE_MARK);
        e[8..12].copy_from_slice(&self.room.to_le_bytes());
        e[12..].copy_from_slice(&self.pictures.to_le_bytes());
        Entry(e)
    }

    fn read(e: &[u8; ENTRY]) -> Option<Note> {
        (e[..8] == NOTE_MARK).then(|| Note { room: u32_at(e, 8), pictures: u32_at(e, 12) })
    }
}

/// The note before the list at `at`, if that list is a copy of ours (made by
/// this load of the DLL or an earlier one). Read safely: before the game's own
/// list it finds no mark.
fn note_at(at: usize) -> Option<Note> {
    let mut b = [0u8; ENTRY];
    (at >= ENTRY && crate::pool::copy(at - ENTRY, &mut b)).then_some(())?;
    Note::read(&b)
}

/// Makes sure the game uses our copy of its list, with a note: the one this
/// load made, one an earlier load made (adopted, with its count), or a new
/// copy made now with room for `more` entries. The count carries over to a
/// new copy. The game is given the copy with the same entries, so nothing it
/// finds changes. Returns where it is, its room, and the table as it was read.
fn our_list(base: usize, more: usize) -> Result<(usize, usize, Vec<u8>), String> {
    let (at, table) = read_table(base)?;
    let had = table.len() / ENTRY;
    let mut list = LIST.lock().unwrap_or_else(|e| e.into_inner());
    if let (None, Some(note)) = (*list, note_at(at)) {
        *list = Some((at, note.room as usize));
    }
    if let Some((ours, room)) = *list
        && ours == at
        && had + more <= room
    {
        return Ok((ours, room, table));
    }
    let carried = note_at(at).or_else(|| list.and_then(|(ours, _)| note_at(ours))).map_or(0, |n| n.pictures);
    let room = (had + more).max(had + MOST_PICTURES * 2);
    let (entries, _) = table.as_chunks::<ENTRY>();
    // The note first, then the list: the game is given the list.
    let note = Note { room: room as u32, pictures: carried }.entry();
    let mut copy: Vec<Entry> = std::iter::once(note).chain(entries.iter().map(|e| Entry(*e))).collect();
    copy.resize(room + 1, Entry([0; ENTRY]));
    let copy = Vec::leak(copy).as_mut_ptr() as usize + ENTRY;
    publish(base, copy, had)?;
    *list = Some((copy, room));
    Ok((copy, room, table))
}

/// Points the game at the list at `to` with `count` entries: the place and the
/// count at once, every other thread stopped.
fn publish(base: usize, to: usize, count: usize) -> Result<(), String> {
    let mut head = [0u8; 10];
    head[..8].copy_from_slice(&(to as u64).to_le_bytes());
    head[8..].copy_from_slice(&(count as u16).to_le_bytes());
    crate::pool::patch(base + TABLE, &head);
    let mut now = [0u8; 10];
    if !crate::pool::copy(base + TABLE, &mut now) || now != head {
        return Err("the sprite list could not be changed".into());
    }
    Ok(())
}

/// Charges one picture to the game process's bound, before it goes into the
/// game's store. The charge is kept whatever happens to the picture after.
fn charge_picture() -> Result<(), String> {
    let base = crate::pool::title().ok_or("no title")?;
    checks(base)?;
    let (at, room, _) = our_list(base, 0)?;
    let charged = note_at(at).map_or(0, |n| n.pictures);
    if !pictures_fit(charged as usize, 0) {
        return Err(format!("{MOST_PICTURES} different numbers were drawn in this game already"));
    }
    let note = Note { room: room as u32, pictures: charged + 1 }.entry();
    // SAFETY: the 16 bytes before our copy are its note, ours since it was made.
    unsafe { ((at - ENTRY) as *mut Entry).write(note) };
    Ok(())
}

/// Whether `pending` more pictures fit the game process's bound, `used`
/// charged already.
fn pictures_fit(used: usize, pending: usize) -> bool {
    used + pending < MOST_PICTURES
}

/// Sprites for pictures in the store (key, texture's hash), in their order.
fn add_sprites(pictures: &[(u64, u32)]) -> Result<Vec<u32>, String> {
    if pictures.is_empty() {
        return Ok(Vec::new());
    }
    let base = crate::pool::title().ok_or("no title")?;
    checks(base)?;
    let more = pictures.len() * 2;
    // Our copy, with room: the pictures were charged to its note already.
    let (to, _, table) = our_list(base, more)?;
    let had = table.len() / ENTRY;
    let first = first_hash(&table, more)?;
    let model = read_record(&table, MODEL)?;
    let model_second = read_record(&table, u32_at(&model.0, SECOND_AT))?;
    let after = u32_at(&model_second.0, SECOND_AT);
    let mut records = Vec::with_capacity(more);
    for (i, &(key, texture)) in pictures.iter().enumerate() {
        let second = first + i as u32 * 2 + 1;
        records.push(with_picture(model, key, texture, second));
        records.push(with_picture(model_second, key, texture, after));
    }
    let records: &'static [Record] = Vec::leak(records);
    for (i, r) in records.iter().enumerate() {
        let mut e = Entry([0; ENTRY]);
        e.0[..4].copy_from_slice(&(first + i as u32).to_le_bytes());
        e.0[8..].copy_from_slice(&(std::ptr::from_ref(r) as u64).to_le_bytes());
        // SAFETY: our own copy has the room (our_list), and nothing reads past
        // its count until it is published below.
        unsafe { (to as *mut Entry).add(had + i).write(e) };
    }
    publish(base, to, had + more)?;
    Ok((0..pictures.len() as u32).map(|i| first + i * 2).collect())
}

// ---- on the map ---------------------------------------------------------------

/// The blips' list in the game: where it is, and a blip's size in it.
fn blips() -> Option<(usize, usize)> {
    let read = |at: usize| {
        let mut b = [0u8; 8];
        crate::pool::copy(at, &mut b).then(|| u64::from_le_bytes(b) as usize)
    };
    let pool = read(crate::pool::title()? + crate::race::BLIP_POOL)?;
    let (items, each) = (read(pool)?, read(pool + 8)? & 0xFFFF_FFFF);
    (items != 0 && (BLIP_HANDLE_AT + 4..=0x1000).contains(&each)).then_some((items, each))
}

/// Where a blip of ours shows: the four numbers' place, and what they are.
fn shows((items, each): (usize, usize), blip: i32) -> Option<(usize, [i32; 4])> {
    const LEN: usize = BLIP_HANDLE_AT + 4 - BLIP_SHOWS_AT;
    let at = items + (blip as u32 as usize >> 8) * each + BLIP_SHOWS_AT;
    let mut b = [0u8; LEN];
    (crate::pool::copy(at, &mut b) && u32_at(&b, BLIP_HANDLE_AT - BLIP_SHOWS_AT) == blip as u32)
        .then(|| (at, std::array::from_fn(|i| u32_at(&b, i * 4) as i32)))
}

fn set_shows(at: usize, to: [i32; 4]) {
    for (i, v) in to.into_iter().enumerate() {
        // SAFETY: four words, on four, of a blip of ours that [`shows`] has just
        // found live there, on the thread the game changes blips on.
        unsafe { ((at + i * 4) as *mut i32).write(v) };
    }
}

fn exists(m: &Mod, blip: i32) -> bool {
    m.call(n::DOES_BLIP_EXIST, &Args::new().int(blip))
        .is_some_and(|r| r.bool())
}

fn make(m: &Mod, number: &Number, sprite: u32) -> Option<i32> {
    // The map has no use for a height.
    let ([x, y], z) = (number.at, 5.0);
    let at = Args::new().int(STYLE as i32).vector(Vector3::new(x, y, z));
    let blip = m.call(n::BLIP_ADD_FOR_COORDS, &at)?.int();
    if blip == 0 || !exists(m, blip) {
        return None;
    }
    let _ = m.call(
        n::SET_BLIP_SPRITE,
        &Args::new().int(blip).int(sprite as i32).bool(true),
    );
    for style in [NOT_ON_THE_EDGE, WHITE_ONLY] {
        let _ = m.call(
            n::BLIP_ADD_MODIFIER,
            &Args::new().int(blip).int(style as i32),
        );
    }
    crate::playerblips::label(m, blip, &number.label);
    crate::markers::keep(blip, true);
    Some(blip)
}

fn remove(m: &Mod, mut blip: i32) {
    crate::markers::keep(blip, false);
    if exists(m, blip) {
        // The title dereferences and clears a writable 32-bit handle.
        let _ = m.call(n::REMOVE_BLIP, &Args::new().ptr(&mut blip));
    }
}

/// A number and its blip.
struct Placed {
    number: Number,
    spread: f32,
    /// Its [`ranks`].
    from: f32,
    blip: Option<i32>,
    /// While it is hidden: where it showed.
    hidden: Option<[i32; 4]>,
}

/// The numbers on the map, kept as the scripts ask: a little each frame.
#[derive(Default)]
pub(crate) struct Numbers {
    placed: Vec<Placed>,
    /// Blips to take off.
    leaving: Vec<i32>,
    /// The change last taken up, and when.
    seen: u64,
    took: Option<Instant>,
    /// Something is left to make; not before this, after a refusal.
    busy: bool,
    wait: Option<Instant>,
    /// The next one to look at again.
    again: usize,
    digits: Vec<u8>,
    /// Pictures that have no sprite yet, and the sprites, by their text.
    pictures: HashMap<String, (u64, u32)>,
    sprites: HashMap<String, u32>,
    /// A number charged whose picture the store refused as too early: not
    /// charged again when it is tried again.
    charged: Option<String>,
    /// Why no more pictures are made in this session.
    off: Option<String>,
    zoom: Option<Result<(), String>>,
    refused: u32,
    /// The longest a frame's work took, and what it was.
    slowest: (Duration, &'static str),
}

/// How long a frame goes on making pictures or blips: always one, then more
/// while there is time.
const A_FRAME: Duration = Duration::from_millis(2);
const REMOVED_A_FRAME: usize = 100;
const AGAIN_A_FRAME: usize = 60;
/// How often a changed list is taken up.
const CHANGES: Duration = Duration::from_millis(250);
/// How long after the game refused a picture or a blip it is asked again.
const RETRY: Duration = Duration::from_secs(5);

/// Whether this build draws numbers: the game's code is as expected, and no
/// other mod (VISE does) has changed how it finds a sprite.
pub(crate) fn supported(m: &Mod) -> bool {
    crate::playerblips::supported(m)
        && m.native_exists(n::SET_BLIP_SPRITE)
        && crate::pool::title().is_some_and(|base| checks(base).is_ok())
}

impl Numbers {
    /// What is wanted now, in the resources' order. A number that stays keeps
    /// its blip; the blips of those gone leave.
    fn take_up(&mut self, wanted: &Wanted) {
        type Key = (String, [u32; 2], String);
        let key = |n: &Number| -> Key { (n.text.clone(), n.at.map(f32::to_bits), n.label.clone()) };
        let mut had: HashMap<Key, Vec<Placed>> = HashMap::new();
        for p in self.placed.drain(..) {
            had.entry(key(&p.number)).or_default().push(p);
        }
        for asked in wanted.by_resource.values() {
            let numbers = &asked.numbers[..asked.numbers.len().min(MOST - self.placed.len())];
            let at: Vec<[f32; 2]> = numbers.iter().map(|n| n.at).collect();
            let ranks = if asked.spread > 0.0 {
                ranks(&at)
            } else {
                vec![f32::INFINITY; at.len()]
            };
            for (number, from) in numbers.iter().zip(ranks) {
                let old = had.get_mut(&key(number)).and_then(Vec::pop);
                let (blip, hidden) = old.map_or((None, None), |p| (p.blip, p.hidden));
                self.placed.push(Placed {
                    number: number.clone(),
                    spread: asked.spread,
                    from,
                    blip,
                    hidden,
                });
            }
        }
        self.leaving
            .extend(had.into_values().flatten().filter_map(|p| p.blip));
        self.seen = wanted.edits;
        self.busy = true;
        self.again = 0;
    }

    /// Takes them all off at once (leaving a server).
    pub(crate) fn clear(&mut self, m: &Mod) {
        for blip in self
            .placed
            .drain(..)
            .filter_map(|p| p.blip)
            .chain(self.leaving.drain(..))
        {
            remove(m, blip);
        }
    }

    /// Each frame: brings the map in line with what the scripts asked for, and
    /// with how far it is zoomed out.
    pub(crate) fn tick(&mut self, m: &Mod, wanted: &Wanted) {
        let start = Instant::now();
        let mut what = "keeping them";
        if self.seen != wanted.edits
            && self
                .took
                .is_none_or(|t| start.saturating_duration_since(t) >= CHANGES)
        {
            self.took = Some(start);
            self.take_up(wanted);
            what = "a new list";
        }
        if self.placed.is_empty() && self.leaving.is_empty() {
            return;
        }
        for blip in self
            .leaving
            .split_off(self.leaving.len().saturating_sub(REMOVED_A_FRAME))
        {
            remove(m, blip);
        }
        if self.busy && self.wait.is_none_or(|t| start >= t) {
            self.wait = None;
            let making = self.more(m, start);
            if what != "a new list" {
                what = making;
            }
        }
        self.thin();
        self.look_again(m);
        self.slowest = self.slowest.max((start.elapsed(), what));
    }

    /// Pictures first, then their sprites in one go, then the blips. Says which
    /// of them it was at.
    fn more(&mut self, m: &Mod, now: Instant) -> &'static str {
        if self.off.is_none() {
            let mut made = false;
            for i in 0..self.placed.len() {
                let text = &self.placed[i].number.text;
                if self.sprites.contains_key(text) || self.pictures.contains_key(text) {
                    continue;
                }
                if made && now.elapsed() >= A_FRAME {
                    return "pictures";
                }
                // Too early: the game has not built its picture store. Nothing
                // is charged for waiting.
                if !crate::game_picture::store_built() {
                    self.wait = Some(now + RETRY);
                    return "pictures";
                }
                // Charged to the game process's bound before it goes in, and
                // kept whatever happens after.
                if self.charged.as_deref() != Some(text.as_str()) {
                    if let Err(e) = charge_picture() {
                        self.give_up(m, e);
                        break;
                    }
                    self.charged = Some(text.clone());
                }
                match picture(&mut self.digits, text) {
                    Ok(p) => {
                        self.pictures.insert(text.clone(), p);
                        made = true;
                    }
                    // Too early: the game has not built its picture store.
                    Err(e) if e.contains("not built") => {
                        self.wait = Some(now + RETRY);
                        return "pictures";
                    }
                    Err(e) => {
                        self.give_up(m, e);
                        break;
                    }
                }
            }
            if made {
                return "pictures";
            }
        }
        if !self.pictures.is_empty() {
            let (texts, pictures): (Vec<String>, Vec<(u64, u32)>) = self.pictures.drain().unzip();
            match add_sprites(&pictures) {
                Ok(sprites) => self.sprites.extend(texts.into_iter().zip(sprites)),
                Err(e) => self.give_up(m, e),
            }
            return "the icons' list";
        }
        let mut made = false;
        for p in self.placed.iter_mut().filter(|p| p.blip.is_none()) {
            let Some(&sprite) = self.sprites.get(&p.number.text) else {
                continue;
            };
            if made && now.elapsed() >= A_FRAME {
                return "blips";
            }
            p.blip = make(m, &p.number, sprite);
            if p.blip.is_none() {
                self.refused += 1;
                self.wait = Some(now + RETRY);
                return "blips";
            }
            made = true;
        }
        self.busy = false;
        "blips"
    }

    /// No more pictures in this session; the numbers drawn already stay.
    fn give_up(&mut self, m: &Mod, why: String) {
        m.log(&format!("map numbers: some can't be shown: {why}"));
        self.off = Some(why);
    }

    /// Hides the numbers that are too close to others for how far the map is
    /// zoomed out, and shows them again.
    fn thin(&mut self) {
        if self.zoom.is_none() && self.placed.iter().any(|p| p.spread > 0.0) {
            self.zoom = Some(crate::map_zoom::start());
        }
        let apart = apart(crate::map_visibility::open(), crate::map_zoom::closer());
        let mut list = None;
        for p in &mut self.placed {
            let hide = p.from < p.spread * apart;
            let Some(blip) = p.blip.filter(|_| hide != p.hidden.is_some()) else {
                continue;
            };
            let Some((at, now)) = list.get_or_insert_with(blips).and_then(|l| shows(l, blip))
            else {
                continue;
            };
            match p.hidden.take() {
                None => {
                    set_shows(at, NOWHERE);
                    p.hidden = Some(now);
                }
                // Else the game has worked it out anew.
                Some(was) if now == NOWHERE => set_shows(at, was),
                Some(_) => {}
            }
        }
    }

    /// The game works out where a blip shows anew when its styles change, and
    /// can take one away: looks at a few each frame.
    fn look_again(&mut self, m: &Mod) {
        let Some(list) = blips() else { return };
        let from = std::mem::take(&mut self.again);
        if from + AGAIN_A_FRAME < self.placed.len() {
            self.again = from + AGAIN_A_FRAME;
        }
        for p in self.placed.iter_mut().skip(from).take(AGAIN_A_FRAME) {
            let Some(blip) = p.blip else { continue };
            match shows(list, blip) {
                Some((at, now)) if p.hidden.is_some() && now != NOWHERE => {
                    set_shows(at, NOWHERE);
                    p.hidden = Some(now);
                }
                Some(_) => {}
                None if exists(m, blip) => {}
                None => {
                    crate::markers::keep(blip, false);
                    (p.blip, p.hidden) = (None, None);
                    self.busy = true;
                }
            }
        }
    }

    pub(crate) fn report(&self) -> String {
        let on = self.placed.iter().filter(|p| p.blip.is_some()).count();
        let hidden = self.placed.iter().filter(|p| p.hidden.is_some()).count();
        format!(
            "Map numbers: {on} of {} on the map, {hidden} hidden{} | pictures {} | refused {} | slowest frame {:.1} ms ({}){}",
            self.placed.len(),
            match (&self.zoom, crate::map_zoom::closer()) {
                (Some(Err(e)), _) => format!(" (all at any zoom: {e})"),
                (_, Some((times, most))) => format!(" (zoom {times:.2} of {most:.1})"),
                _ => String::new(),
            },
            self.sprites.len(),
            self.refused,
            self.slowest.0.as_secs_f32() * 1000.0,
            self.slowest.1,
            self.off
                .as_ref()
                .map_or(String::new(), |e| format!(" | no more pictures: {e}"))
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_note_keeps_the_count_across_loads() {
        let n = Note { room: 8123, pictures: 1353 };
        let e = n.entry();
        assert_eq!(Note::read(&e.0), Some(n), "read back as written");
        assert_eq!(Note::read(&[0u8; ENTRY]), None, "the game's own list has no note");
        let mut other = e.0;
        other[0] ^= 1;
        assert_eq!(Note::read(&other), None, "anything else is not ours");
    }

    #[test]
    fn one_bound_for_the_process() {
        assert!(pictures_fit(0, 1));
        assert!(pictures_fit(1353, 0), "a second load after one list: room left");
        assert!(!pictures_fit(MOST_PICTURES, 0), "earlier loads charged it all: refused");
        assert!(pictures_fit(MOST_PICTURES - 1, 0), "one left");
        assert!(!pictures_fit(MOST_PICTURES, 0));
    }

    fn table(hashes: &[u32]) -> Vec<u8> {
        hashes
            .iter()
            .flat_map(|h| {
                [
                    &h.to_le_bytes()[..],
                    &[0; 4],
                    &(u64::from(*h) + 7).to_le_bytes(),
                ]
                .concat()
            })
            .collect()
    }

    #[test]
    fn new_hashes_go_above_the_games() {
        let t = table(&[5, 900, 0xFFF0_0000]);
        assert_eq!(first_hash(&t, 4036), Ok(0xFFF0_0001));
        assert_eq!(find(&t, 900), Some(907));
        assert_eq!(find(&t, 901), None);
        assert!(first_hash(&table(&[5, 4]), 1).is_err(), "not sorted");
        assert!(first_hash(&table(&[5, 5]), 1).is_err(), "twice the same");
        assert!(
            first_hash(&table(&[0xFFFF_FFF0]), 100).is_err(),
            "no room above"
        );
        assert!(
            first_hash(&table(&[1]), 70_000).is_err(),
            "more than its count holds"
        );
        assert!(first_hash(&[], 1).is_err());
    }

    #[test]
    fn a_number_is_a_plate_with_ink_on_it() {
        let d = digits().unwrap();
        for side in [64, 128] {
            let p = draw("3012", side, &d).unwrap();
            assert_eq!(p.len(), side * side * 4);
            let at = |x: usize, y: usize| &p[(y * side + x) * 4..][..4];
            assert_eq!(at(0, 0)[3], 0, "clear in the corner");
            assert_eq!(at(side / 2, 1)[3], 0, "and above");
            assert_eq!(at(side / 2, side / 2)[3], 255, "solid in the middle");
            let row: Vec<_> = (0..side).map(|x| at(x, side / 2)).collect();
            assert!(
                row.iter().any(|c| c[..3] == PAPER)
                    && row.iter().any(|c| c[0] < 0x30 && c[3] == 255)
            );
        }
        assert!(
            draw("", 64, &d).is_err()
                && draw("30A2", 64, &d).is_err()
                && draw("1234567", 64, &d).is_err()
        );
    }

    fn asked(code: &str) -> mlua::Result<Asked> {
        let lua = mlua::Lua::new();
        let (list, options) = lua.load(code).eval::<(Option<Table>, Option<Table>)>()?;
        parse(list, options)
    }

    #[test]
    fn a_script_gives_numbers_and_places() {
        let a = asked(r#"return {{x=1, y=2, number=3012}, {x=3.5, y=-4, z=9, number="0042"}}, {label="Postal"}"#).unwrap();
        assert_eq!(a.spread, SPREAD);
        assert_eq!(
            a.numbers[0],
            Number {
                text: "3012".into(),
                at: [1.0, 2.0],
                label: "Postal 3012".into()
            }
        );
        assert_eq!(
            a.numbers[1],
            Number {
                text: "0042".into(),
                at: [3.5, -4.0],
                label: "Postal 0042".into()
            }
        );
        let plain = asked("return {{x=1, y=2, number=-7}}, {spread=0}").unwrap();
        assert_eq!(
            (
                plain.numbers[0].text.as_str(),
                plain.numbers[0].label.as_str(),
                plain.spread
            ),
            ("-7", "-7", 0.0)
        );
        assert!(asked("return nil").unwrap().numbers.is_empty());
        for wrong in [
            "{{x=1, y=2}}",
            "{{x=1, y=2, number=1.5}}",
            "{{x=1, y=2, number=1234567}}",
            "{{x=1, y=2, number='A1'}}",
            "{{x=1, y=2, number=''}}",
            "{{y=2, number=1}}",
            "{{x=0/0, y=2, number=1}}",
            "{{x=1e6, y=2, number=1}}",
            "{{x=1, y=2, number=1}}, {spread=-1}",
            "{{x=1, y=2, number=1}}, {spread=0/0}",
        ] {
            assert!(asked(&format!("return {wrong}")).is_err(), "{wrong}");
        }
        let many = |n: usize| {
            asked(&format!(
                "local l = {{}} for i = 1, {n} do l[i] = {{x=i, y=0, number=i}} end return l"
            ))
        };
        assert_eq!(many(MOST).unwrap().numbers.len(), MOST);
        assert!(many(MOST + 1).is_err());
    }

    /// Scattered places, the same every time.
    fn scattered(n: usize) -> Vec<[f32; 2]> {
        let mut x = 7u32;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x % 8000) as f32
        };
        (0..n).map(|_| [next(), next()]).collect()
    }

    #[test]
    fn numbers_shown_are_apart_and_leave_no_gap() {
        let at = scattered(400);
        let from = ranks(&at);
        assert_eq!(from[0], f32::INFINITY, "the first shows at any zoom");
        let d = |a: usize, b: usize| (at[a][0] - at[b][0]).hypot(at[a][1] - at[b][1]);
        for apart in [100.0, 300.0, 900.0] {
            let (on, off): (Vec<usize>, Vec<usize>) =
                (0..at.len()).partition(|&i| from[i] >= apart);
            assert!(
                on.iter()
                    .all(|&a| on.iter().all(|&b| a == b || d(a, b) > apart - 0.1)),
                "{apart} m apart"
            );
            assert!(
                off.iter()
                    .all(|&a| on.iter().any(|&b| d(a, b) < apart + 0.1)),
                "one near each hidden"
            );
        }
        assert_eq!(
            ranks(&[[1.0, 1.0], [1.0, 1.0]]),
            [f32::INFINITY, 0.0],
            "in one place"
        );
        assert!(ranks(&[]).is_empty());
    }

    #[test]
    fn the_closer_the_map_the_more_numbers() {
        assert_eq!(apart(true, Some((1.0, 8.0))), 1.0);
        assert_eq!(apart(true, Some((4.0, 8.0))), 0.25);
        assert_eq!(
            apart(true, Some((8.0, 8.0))),
            0.0,
            "all as close as it goes"
        );
        assert_eq!(apart(false, Some((1.0, 8.0))), 0.0, "all on the minimap");
        assert_eq!(apart(true, None), 0.0, "all while there is no telling");
    }

    #[test]
    fn a_number_that_stays_keeps_its_blip() {
        let mut wanted = Wanted::default();
        wanted.set(
            "postal",
            asked("return {{x=1, y=1, number=1}, {x=900, y=1, number=2}, {x=5, y=5, number=3}}")
                .unwrap(),
        );
        let mut n = Numbers::default();
        n.take_up(&wanted);
        assert_eq!(
            n.placed.iter().map(|p| p.from).collect::<Vec<_>>()[0],
            f32::INFINITY
        );
        for (i, p) in n.placed.iter_mut().enumerate() {
            p.blip = Some(100 + i as i32);
        }
        // One moved, one gone, one new, and another resource before it.
        wanted.set("gates", asked("return {{x=1, y=1, number=1}}").unwrap());
        wanted.set(
            "postal",
            asked("return {{x=901, y=1, number=2}, {x=1, y=1, number=1}, {x=8, y=8, number=4}}")
                .unwrap(),
        );
        n.take_up(&wanted);
        // The two are alike: the blip goes to the first of them, and is used once.
        assert_eq!(
            n.placed
                .iter()
                .map(|p| (p.number.text.as_str(), p.blip))
                .collect::<Vec<_>>(),
            [("1", Some(100)), ("2", None), ("1", None), ("4", None)]
        );
        n.leaving.sort_unstable();
        assert_eq!(n.leaving, [101, 102]);
        let edits = wanted.edits;
        wanted.set("gates", asked("return {{x=1, y=1, number=1}}").unwrap());
        assert_eq!(wanted.edits, edits, "the same list again is no change");
        wanted.set("gates", asked("return {}").unwrap());
        wanted.release("postal");
        n.take_up(&wanted);
        assert!(n.placed.is_empty());
        assert_eq!(n.leaving.len(), 3);
    }

    #[test]
    fn all_resources_share_the_most() {
        let mut wanted = Wanted::default();
        let many = format!(
            "local l = {{}} for i = 1, {} do l[i] = {{x=i, y=0, number=i}} end return l, {{spread=0}}",
            MOST - 1
        );
        wanted.set("a", asked(&many).unwrap());
        wanted.set(
            "b",
            asked("return {{x=1, y=1, number=1}, {x=2, y=2, number=2}}").unwrap(),
        );
        let mut n = Numbers::default();
        n.take_up(&wanted);
        assert_eq!(n.placed.len(), MOST);
        assert!(
            n.placed[..MOST - 1].iter().all(|p| p.from == f32::INFINITY),
            "spread 0: all of them, always"
        );
    }

    #[test]
    fn the_style_is_the_missions() {
        assert_eq!(crate::script_markers::joaat("blip_style_mission"), STYLE);
    }

    #[test]
    fn a_record_keeps_the_rest_of_the_games() {
        let mut model = Record([0xAB; 0x70]);
        model.0[0] = 1;
        let r = with_picture(model, 0x1122_3344_5566_7788, 0x99AA_BBCC, 77);
        assert_eq!(&r.0[..8], &model.0[..8]);
        assert_eq!(
            u64::from_le_bytes(r.0[8..16].try_into().unwrap()),
            0x1122_3344_5566_7788
        );
        assert_eq!(
            (
                u32_at(&r.0, TEXTURE_AT),
                u32_at(&r.0, PLATE_AT),
                u32_at(&r.0, SECOND_AT)
            ),
            (0x99AA_BBCC, 0, 77)
        );
        assert_eq!(&r.0[0x10..0x40], &model.0[0x10..0x40]);
    }
}
