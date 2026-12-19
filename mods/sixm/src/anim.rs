//! Clip sync: the animation clips a player runs, and where in them, sent
//! with the pose and played on their puppet at the same point.
//!
//! A ped's animation runs in networks (class title+0x633D070) under the
//! components at its entity +0xd8/+0x1d8/+0x7d8 (network+0x98 = its
//! component; the main ones at *(*(component+0x18)+0x78) and under
//! component+0x538). A clip node's instance I (classes title+0x6677CB0 and
//! +0x668BB60) holds its network at I+0x38 and its record R at I+0x40:
//! R+0 the node's definition (whose +0x58 is the clip's key: dict id << 32
//! | clip hash, what PLAY_ENTITY_SCRIPTED_ANIM takes), R+0x30 the clip's
//! length and R+0x38/+0x3C/+0x40 the time in it. The title evaluates each
//! instance every frame through its vtable's +0x28 (title+0x4FBAE10); we
//! take that entry to see our own ped's records, and to write a puppet's
//! time right before the title uses it. A clip played on a puppet with
//! PLAY_ENTITY_SCRIPTED_ANIM runs in a network of its own under the
//! puppet's +0xd8 component and stays where its time is written, so the
//! puppet follows the sender's clock frame by frame (2026-12-12, live).
//!
//! The addresses are one build's; nothing is changed unless the vtables
//! hold what they were read from.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::Instant;

use larp_mod_api::{Args, Guid, Mod, natives};

use crate::pool;

/// The vtable entries (+0x28) of the two clip instance classes.
const SLOTS: [usize; 2] = [0x667_7CD8, 0x668_BB88];
const EVALUATE: usize = 0x4FB_AE10;
const NETWORK: usize = 0x633_D070;
/// The entity's animation components.
const COMPONENTS: [usize; 3] = [0xd8, 0x1d8, 0x7d8];
/// At most this many clips go with a pose.
pub const MOST: usize = 3;
/// A record not evaluated for this long is gone (ms).
const GONE_MS: u128 = 250;

static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static HOOKED: AtomicBool = AtomicBool::new(false);
/// Off until turned on (`mod sixm clips on`): a played clip may hold a
/// walking puppet back (2026-12-12), so it is tried before it is the rule.
static OFF: AtomicBool = AtomicBool::new(true);
/// Our own ped's networks: their records are kept.
static OWN: RwLock<Vec<usize>> = RwLock::new(Vec::new());
/// Our records: (record, last evaluated).
static SEEN: Mutex<Vec<(usize, Instant)>> = Mutex::new(Vec::new());

/// A puppet's clip held to its sender's time.
#[derive(Clone, Copy)]
struct Drive {
    component: usize,
    key: u64,
    time: f32,
    length: f32,
    at: Instant,
}

// A clip is part of a pose. Match its inclusive whole-millisecond lifetime.
const DRIVE_WINDOW_MS: u128 = 501;

fn driving(at: Instant, now: Instant) -> bool {
    now.saturating_duration_since(at).as_millis() < DRIVE_WINDOW_MS
}

static DRIVE: RwLock<Vec<Drive>> = RwLock::new(Vec::new());
/// When each driven component's clip was last written (it still runs).
static WRITTEN: Mutex<Vec<(usize, Instant)>> = Mutex::new(Vec::new());

/// A clip as sent: its key, the time in it and its length (s).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clip {
    pub key: u64,
    pub time: f32,
    pub length: f32,
}

extern "system" fn evaluated(i: usize, b: usize, c: usize, d: usize) -> usize {
    // SAFETY: the title's own instance, which it is about to evaluate; its
    // network and definition are the title's and live as long as it.
    unsafe {
        let network = *((i + 0x38) as *const usize);
        let r = i + 0x40;
        if OWN.read().is_ok_and(|o| o.contains(&network))
            && let Ok(mut s) = SEEN.try_lock()
        {
            if let Some(k) = s.iter().position(|e| e.0 == r) {
                s[k].1 = Instant::now();
            } else if s.len() < 256 {
                s.push((r, Instant::now()));
            }
        }
        if let Ok(drive) = DRIVE.read()
            && !drive.is_empty()
            && network != 0
        {
            let component = *((network + 0x98) as *const usize);
            if let Some(d) = drive.iter().find(|d| d.component == component && driving(d.at, Instant::now())) {
                let def = *(r as *const usize);
                if def != 0 && *((def + 0x58) as *const u64) == d.key {
                    let mut t = d.time + d.at.elapsed().as_secs_f32();
                    if d.length > 0. {
                        t %= d.length;
                    }
                    for o in [0x38, 0x3C, 0x40] {
                        *((r + o) as *mut f32) = t;
                    }
                    if let Ok(mut w) = WRITTEN.try_lock() {
                        match w.iter_mut().find(|e| e.0 == component) {
                            Some(e) => e.1 = Instant::now(),
                            None => w.push((component, Instant::now())),
                        }
                    }
                }
            }
        }
        let f: extern "system" fn(usize, usize, usize, usize) -> usize = std::mem::transmute(ORIGINAL.load(Ordering::Acquire));
        f(i, b, c, d)
    }
}

fn hook() -> bool {
    if HOOKED.load(Ordering::Acquire) {
        return true;
    }
    let Some(base) = pool::title() else { return false };
    // SAFETY: the title's vtables, compared before they are changed.
    let ours = SLOTS.iter().all(|s| unsafe { *((base + s) as *const usize) } == base + EVALUATE);
    if !ours {
        return false;
    }
    ORIGINAL.store(base + EVALUATE, Ordering::Release);
    let to = (evaluated as *const () as usize).to_le_bytes();
    for s in SLOTS {
        pool::patch(base + s, &to);
    }
    HOOKED.store(true, Ordering::Release);
    true
}

/// Puts the vtables back (before the mod unloads).
pub fn unhook() {
    if let Ok(mut d) = DRIVE.write() {
        d.clear();
    }
    if HOOKED.swap(false, Ordering::AcqRel)
        && let Some(base) = pool::title()
    {
        let to = (base + EVALUATE).to_le_bytes();
        for s in SLOTS {
            pool::patch(base + s, &to);
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

pub fn set_on(on: bool) -> String {
    OFF.store(!on, Ordering::Release);
    if !on {
        unhook();
    }
    format!("clip sync {}", if on { "on" } else { "off" })
}

pub fn on() -> bool {
    !OFF.load(Ordering::Acquire)
}

fn read(at: usize) -> usize {
    // SAFETY: checked readable.
    if pool::readable(at, 8) { unsafe { *(at as *const usize) } } else { 0 }
}

/// `ped`'s animation networks.
fn networks(ped: Guid) -> Vec<usize> {
    let Some(base) = pool::title() else { return Vec::new() };
    pool::with_item(ped, |item| {
        let mut out = Vec::new();
        for slot in COMPONENTS {
            let component = read(item + slot);
            if component == 0 {
                continue;
            }
            let a = read(component + 0x18);
            let b = read(component + 0x538);
            for n in [read(a + 0x78), read(b + 0x78), read(b + 0xd0)] {
                if n != 0 && read(n) == base + NETWORK && read(n + 0x98) == component && !out.contains(&n) {
                    out.push(n);
                }
            }
        }
        out
    })
    .unwrap_or_default()
}

/// The component a played clip runs under (entity +0xd8).
fn main_component(ped: Guid) -> Option<usize> {
    pool::with_item(ped, |item| read(item + COMPONENTS[0])).filter(|&c| c != 0)
}

/// The clips our ped runs, the latest started first (at most `MOST`).
/// Networks are made anew often, so they are looked up each time.
pub fn own(me: Guid) -> Vec<Clip> {
    if !on() {
        return Vec::new();
    }
    capture(me)
}

/// The clips our ped runs, whether clip sync is on or not.
fn capture(me: Guid) -> Vec<Clip> {
    if !hook() {
        return Vec::new();
    }
    let nets = networks(me);
    if let Ok(mut o) = OWN.write() {
        *o = nets;
    }
    let records: Vec<usize> = SEEN
        .lock()
        .map(|mut s| {
            s.retain(|e| e.1.elapsed().as_millis() < GONE_MS);
            s.iter().map(|e| e.0).collect()
        })
        .unwrap_or_default();
    let mut clips: Vec<Clip> = Vec::new();
    for r in records {
        if !pool::readable(r, 0x48) {
            continue;
        }
        // SAFETY: checked readable.
        let (def, length, time) = unsafe { (*(r as *const usize), *((r + 0x30) as *const f32), *((r + 0x38) as *const f32)) };
        if !pool::readable(def, 0x60) {
            continue;
        }
        // SAFETY: checked readable.
        let key = unsafe { *((def + 0x58) as *const u64) };
        if key == 0 || !(length > 0. && length < 3600.) || !(time >= 0. && time <= length + 1.) || clips.iter().any(|c| c.key == key) {
            continue;
        }
        clips.push(Clip { key, time, length });
    }
    clips.sort_by(|a, b| a.time.total_cmp(&b.time));
    clips.truncate(MOST);
    clips
}

/// The clips on the wire: after a pose, `[key u64, time f32, length f32]`
/// each, then their count and the tag.
pub const TAG: [u8; 2] = [0x5C, 0x1C];

pub fn encode(clips: &[Clip]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 * clips.len() + 3);
    for c in clips.iter().take(MOST) {
        out.extend_from_slice(&c.key.to_le_bytes());
        out.extend_from_slice(&c.time.to_le_bytes());
        out.extend_from_slice(&c.length.to_le_bytes());
    }
    out.push(clips.len().min(MOST) as u8);
    out.extend_from_slice(&TAG);
    out
}

/// Splits `b` into what goes before the clips, and the clips.
pub fn decode(b: &[u8]) -> Option<(&[u8], Vec<Clip>)> {
    let n = b.len().checked_sub(3)?;
    if b[n + 1..] != TAG {
        return None;
    }
    let count = usize::from(b[n]);
    if count > MOST || n < 16 * count {
        return None;
    }
    let start = n - 16 * count;
    let clips = b[start..n]
        .chunks_exact(16)
        .map(|e| Clip {
            key: u64::from_le_bytes(e[..8].try_into().unwrap_or_default()),
            time: f32::from_le_bytes(e[8..12].try_into().unwrap_or_default()),
            length: f32::from_le_bytes(e[12..16].try_into().unwrap_or_default()),
        })
        .filter(|c| c.key != 0 && c.length.is_finite() && c.time.is_finite() && c.length > 0. && c.length < 3600.)
        .collect();
    Some((&b[..start], clips))
}

/// What each puppet plays: its clip's key, when it was asked to play, the
/// blocks the title may still read.
struct Playing {
    key: u64,
    at: Instant,
    blocks: Vec<Box<[u8; 0x200]>>,
    puppet: Guid,
    /// The last time the sender's clips came.
    fed: Instant,
}

static PLAYING: Mutex<Option<HashMap<u32, Playing>>> = Mutex::new(None);

/// Plays `clips[0]` on `puppet` (player `id`) and holds it to the sender's
/// time, from when the pose came (`at`). No clips: the puppet's own again.
pub fn drive(m: &Mod, id: u32, puppet: Guid, clips: &[Clip], at: Instant) {
    // Off with nothing left to end: no lookups at all.
    if !on() && PLAYING.lock().map(|p| p.as_ref().is_none_or(|p| p.is_empty())).unwrap_or(true) {
        return;
    }
    let Some(component) = main_component(puppet) else { return };
    let mut playing = PLAYING.lock().unwrap_or_else(|e| e.into_inner());
    let playing = playing.get_or_insert_with(HashMap::new);
    let Some(c) = clips.first().copied().filter(|_| on()) else {
        if let Ok(mut d) = DRIVE.write() {
            d.retain(|d| d.component != component);
        }
        // What we played ends; the puppet's own animation comes back.
        if let Some(p) = playing.remove(&id)
            && p.key != 0
        {
            crate::world::end_tasks(m, puppet);
        }
        return;
    };
    if !hook() {
        return;
    }
    let p = playing.entry(id).or_insert(Playing { key: 0, at: Instant::now(), blocks: Vec::new(), puppet, fed: Instant::now() });
    p.puppet = puppet;
    p.fed = Instant::now();
    // The title gave the clip up (the puppet was tasked anew): play again.
    let running = WRITTEN.lock().ok().and_then(|w| w.iter().find(|e| e.0 == component).map(|e| e.1.elapsed().as_millis() < 500)).unwrap_or(false);
    if p.key != c.key || (!running && p.at.elapsed().as_millis() > 1000) {
        let dict = (c.key >> 32) as u32;
        let clip = c.key as u32;
        m.call(natives::REQUEST_ANIM_DICT, &Args::new().hash(dict));
        if m.call(natives::HAS_ANIM_DICT_LOADED, &Args::new().hash(dict)).is_some_and(|r| r.bool()) {
            let mut block = Box::new([0u8; 0x200]);
            block[8..12].copy_from_slice(&dict.to_le_bytes());
            block[12..16].copy_from_slice(&clip.to_le_bytes());
            block[0x18..0x1C].copy_from_slice(&1f32.to_le_bytes());
            block[0x1C..0x20].copy_from_slice(&1f32.to_le_bytes());
            block[0x28..0x2C].copy_from_slice(&u32::MAX.to_le_bytes());
            block[0x38..0x3C].copy_from_slice(&0x4000u32.to_le_bytes());
            m.call(natives::PLAY_ENTITY_SCRIPTED_ANIM, &Args::new().guid(puppet).u64(block.as_ptr() as u64));
            // Kept a while: the task may read the block after the call.
            p.blocks.push(block);
            if p.blocks.len() > 4 {
                p.blocks.remove(0);
            }
            p.key = c.key;
            p.at = Instant::now();
        }
    }
    if let Ok(mut d) = DRIVE.write() {
        d.retain(|d| d.component != component);
        d.push(Drive { component, key: c.key, time: c.time, length: c.length, at });
    }
}

// Mirror the lookup windows. Old component addresses otherwise survive
// every departure and are scanned again on each later clip.
fn expire<T>(items: &mut Vec<T>, now: Instant, ms: u128, at: impl Fn(&T) -> Instant) {
    items.retain(|entry| now.saturating_duration_since(at(entry)).as_millis() < ms);
}

/// Ends the clips of puppets whose sender's clips stopped coming.
pub fn tidy(m: &Mod) {
    // Do not hold either lock while taking the other.
    let now = Instant::now();
    if let Ok(mut d) = DRIVE.try_write() {
        expire(&mut d, now, DRIVE_WINDOW_MS, |d| d.at);
    }
    if let Ok(mut w) = WRITTEN.try_lock() {
        expire(&mut w, now, 500, |w| w.1);
    }
    let ended: Vec<Playing> = {
        let mut playing = PLAYING.lock().unwrap_or_else(|e| e.into_inner());
        let Some(playing) = playing.as_mut() else { return };
        let gone: Vec<u32> = playing.iter().filter(|(_, p)| p.fed.elapsed().as_millis() > 1000).map(|(id, _)| *id).collect();
        gone.into_iter().filter_map(|id| playing.remove(&id)).collect()
    };
    for p in ended {
        if p.key != 0 {
            crate::world::end_tasks(m, p.puppet);
        }
    }
}

pub fn report() -> String {
    let drive = DRIVE.read().map(|d| d.iter().filter(|d| driving(d.at, Instant::now())).count()).unwrap_or(0);
    let own = SEEN.lock().map(|s| s.iter().filter(|e| e.1.elapsed().as_millis() < GONE_MS).count()).unwrap_or(0);
    format!("clip sync {}; hooked {}; {own} own clip records; {drive} puppets driven", if on() { "on" } else { "off" }, HOOKED.load(Ordering::Acquire))
}

// ---- Our own ped: a clip played on it (the others see it through the pose).

/// How long a dictionary may take to load before a play is given up.
const LOAD_WITHIN_MS: u128 = 5000;
/// While asked for our keys, our networks are looked up each tick this long.
const WATCH_MS: u128 = 10_000;
/// The longest a resource's clip may be asked to run (ms); none: until stopped.
pub const LONGEST_MS: u32 = 600_000;
/// A started clip is not counted as ended before this (ms): the game takes
/// a moment to report it playing.
const SETTLE_MS: u128 = 500;
/// The longest dictionary or clip name.
const LONGEST_NAME: usize = 200;
/// The play block's duration (ms, all ones: until stopped). Seen 2026-12-14:
/// 0x30 there ends the clip at once, and all ones holds it.
const DURATION_AT: usize = 0x28;

/// A clip to start on our own ped once its dictionary is in.
#[derive(Clone, Debug, PartialEq)]
struct OwnPlay {
    dict: u32,
    clip: u32,
    flags: u32,
    duration: Option<u32>,
    /// Walking (keys or the left stick) ends it.
    cancel_on_move: bool,
    prop: Option<larp_net::proto::Prop>,
    /// The resource that asked (none: the console).
    owner: Option<String>,
    asked: Instant,
}

/// The clip meant to run on our ped.
#[derive(Clone, Debug, PartialEq)]
struct Current {
    dict: u32,
    clip: u32,
    cancel_on_move: bool,
    prop: Option<larp_net::proto::Prop>,
    owner: Option<String>,
    /// The body it plays on: a stop goes there even after a change of character.
    ped: Guid,
    at: Instant,
}

/// What was asked, what runs, and the blocks the game may still read.
struct Own {
    pending: Option<OwnPlay>,
    current: Option<Current>,
    /// A stop to do on the next tick: its blend.
    stop: Option<f32>,
    /// Whether the game said the current clip plays (each tick).
    playing: bool,
    blocks: Vec<Box<[u8; 0x200]>>,
    watch: Option<Instant>,
    note: String,
    /// What held was last told to put in our hand.
    given: Option<larp_net::proto::Prop>,
}

impl Own {
    const fn new() -> Own {
        Own {
            pending: None,
            current: None,
            stop: None,
            playing: false,
            blocks: Vec::new(),
            watch: None,
            note: String::new(),
            given: None,
        }
    }
}

static OWN_PLAY: Mutex<Own> = Mutex::new(Own::new());

/// Tests that use our one clip state take turns.
#[cfg(test)]
pub(crate) static OWN_TESTS: Mutex<()> = Mutex::new(());

fn own_play() -> std::sync::MutexGuard<'static, Own> {
    OWN_PLAY.lock().unwrap_or_else(|e| e.into_inner())
}

/// The play block the puppets' clips use (2026-12-12, live), with `flags`
/// at +0x38: dictionary +8, clip +12, the speed at +0x14, two 1.0 at
/// +0x18/+0x1C, the duration at +0x28. At speed 0 the body takes the clip's
/// first frame and stays in it (bones and clip time read live, 2026-12-17):
/// right for a puppet, whose clip time [`DRIVE`] sets, not for us.
fn play_block(dict: u32, clip: u32, flags: u32, duration: Option<u32>) -> Box<[u8; 0x200]> {
    let mut block = Box::new([0u8; 0x200]);
    block[8..12].copy_from_slice(&dict.to_le_bytes());
    block[12..16].copy_from_slice(&clip.to_le_bytes());
    block[0x14..0x18].copy_from_slice(&1f32.to_le_bytes());
    block[0x18..0x1C].copy_from_slice(&1f32.to_le_bytes());
    block[0x1C..0x20].copy_from_slice(&1f32.to_le_bytes());
    block[DURATION_AT..DURATION_AT + 4]
        .copy_from_slice(&duration.unwrap_or(u32::MAX).to_le_bytes());
    block[0x38..0x3C].copy_from_slice(&flags.to_le_bytes());
    block
}

/// The flags of a clip of ours. Seen 2026-12-17: 1 starts it again at its end;
/// without it the clip ends there and the body goes back to standing.
fn own_flags(once: bool) -> u32 {
    if once { 0x4000 } else { 0x4001 }
}

/// A name or `0x…` number as the title's hash.
fn hash_of(word: &str) -> Option<u32> {
    match word.strip_prefix("0x").or_else(|| word.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None if !word.is_empty() && word.len() <= LONGEST_NAME => {
            Some(crate::script_markers::joaat(word))
        }
        None => None,
    }
}

/// A resource's dictionary or clip name: printable ASCII, no spaces.
fn resource_name_hash(word: &str) -> Option<u32> {
    let ok = !word.is_empty()
        && word.len() <= LONGEST_NAME
        && word.bytes().all(|b| b.is_ascii_graphic());
    ok.then(|| crate::script_markers::joaat(word))
}

/// How a resource's clip runs.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct How {
    /// Ms it runs at most (none: a one-shot to its end, a loop until stopped).
    pub duration: Option<u32>,
    /// A one-shot: it ends by itself at the clip's end.
    pub once: bool,
    /// Walking ends it.
    pub cancel_on_move: bool,
    /// Held in the hand while it plays (shown to the others when held items are on).
    pub prop: Option<larp_net::proto::Prop>,
}

/// The blend when walking ends a clip.
const MOVE_BLEND: f32 = 4.;
/// Past this the left stick counts as walking.
const STICK_MOVES: f32 = 0.35;

/// Where W, A, S and D are on a US keyboard (scan codes), and those letters.
/// The walking keys are in these places on every keyboard: Z, Q, S and D on a
/// French one, where W does something else.
const WASD: [(u32, u32); 4] = [(0x11, 0x57), (0x1E, 0x41), (0x1F, 0x53), (0x20, 0x44)];

/// The key in that place, or the letter where the system can't tell.
fn key_at((place, letter): (u32, u32), vk_at: impl Fn(u32) -> u32) -> u32 {
    match vk_at(place) {
        0 => letter,
        key => key,
    }
}

/// The virtual key in a place of the keyboard, in the player's layout.
fn vk_at(scan: u32) -> u32 {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VSC_TO_VK, MapVirtualKeyW};
        // SAFETY: a lookup without pointers.
        unsafe { MapVirtualKeyW(scan, MAPVK_VSC_TO_VK) }
    }
    #[cfg(not(windows))]
    {
        let _ = scan;
        0
    }
}

/// Whether the player asks to walk: W, A, S or D, or the left stick.
pub(crate) fn moving_input(m: &Mod) -> bool {
    WASD.iter().any(|&key| m.key_down(key_at(key, vk_at)))
        || crate::pad_source::sample(m).is_some_and(|p| p.left_x.hypot(p.left_y) > STICK_MOVES)
}

/// `anim.play(dict, clip, {mode, duration, cancel_on_move})` from resource `owner`: replaces
/// whatever was asked or plays on our ped.
pub fn request(owner: &str, dict: &str, clip: &str, how: How) -> Result<(), &'static str> {
    let duration = how.duration;
    let dict =
        resource_name_hash(dict).ok_or("dictionary: a name of 1 to 200 printable characters")?;
    let clip = resource_name_hash(clip).ok_or("clip: a name of 1 to 200 printable characters")?;
    if duration.is_some_and(|d| d == 0 || d > LONGEST_MS) {
        return Err("duration: 1 to 600000 ms");
    }
    if how.prop.is_some_and(|p| !p.bounded()) {
        return Err("prop: a model and a bone below 4096");
    }
    let mut own = own_play();
    // A stop asked before stays: it ends the clip running now, whether or
    // not this one ever loads.
    own.pending = Some(OwnPlay {
        dict,
        clip,
        flags: own_flags(how.once),
        duration,
        cancel_on_move: how.cancel_on_move,
        prop: how.prop,
        owner: Some(owner.to_owned()),
        asked: Instant::now(),
    });
    Ok(())
}

/// `anim.stop([blend])` from `owner`: only what it asked is stopped.
pub fn request_stop(owner: &str, blend: f32) -> bool {
    stop_where(&mut own_play(), owner, blend, None)
}

/// `anim.stop(blend, dict, clip)` from `owner`: only that clip of its own,
/// asked for (dropped before it plays) or running (stopped). False for a
/// name `anim.play` would refuse.
pub fn request_stop_named(owner: &str, blend: f32, dict: &str, clip: &str) -> bool {
    let (Some(dict), Some(clip)) = (resource_name_hash(dict), resource_name_hash(clip)) else {
        return false;
    };
    stop_where(&mut own_play(), owner, blend, Some((dict, clip)))
}

/// Stops `owner`'s clip, asked or running, or only the one that is `named`.
fn stop_where(own: &mut Own, owner: &str, blend: f32, named: Option<(u32, u32)>) -> bool {
    let mine = |o: &Option<String>| o.as_deref() == Some(owner);
    let is = |dict: u32, clip: u32| named.is_none_or(|n| n == (dict, clip));
    let pending = own
        .pending
        .as_ref()
        .is_some_and(|p| mine(&p.owner) && is(p.dict, p.clip));
    if pending {
        own.pending = None;
    }
    let running = own
        .current
        .as_ref()
        .is_some_and(|c| mine(&c.owner) && is(c.dict, c.clip));
    if running {
        own.stop = Some(if blend.is_finite() {
            blend.clamp(0., 10.)
        } else {
            1.
        });
    }
    pending || running
}

/// `anim.playing()` for `owner`: its clip is asked for or runs.
pub fn playing_for(owner: &str) -> bool {
    let own = own_play();
    let mine = |o: &Option<String>| o.as_deref() == Some(owner);
    own.pending.as_ref().is_some_and(|p| mine(&p.owner))
        || (own.playing && own.current.as_ref().is_some_and(|c| mine(&c.owner)))
}

/// `anim.is(dict, clip)` for `owner`: `"playing"` when that clip of its own
/// runs on our ped as the game says, `"asked"` while it waits to start,
/// else none (also for a name `anim.play` would refuse).
pub fn is_for(owner: &str, dict: &str, clip: &str) -> Option<&'static str> {
    let named = (resource_name_hash(dict)?, resource_name_hash(clip)?);
    which(&own_play(), owner, named)
}

fn which(own: &Own, owner: &str, named: (u32, u32)) -> Option<&'static str> {
    let mine = |o: &Option<String>| o.as_deref() == Some(owner);
    if own.playing
        && own
            .current
            .as_ref()
            .is_some_and(|c| mine(&c.owner) && (c.dict, c.clip) == named && own.stop.is_none())
    {
        return Some("playing");
    }
    own.pending
        .as_ref()
        .is_some_and(|p| mine(&p.owner) && (p.dict, p.clip) == named)
        .then_some("asked")
}

/// A resource stops: what it played on our ped ends with it.
pub fn release(owner: &str) {
    request_stop(owner, 1.);
}

/// A native call `step` decides on; `tick_play` makes it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    Stop {
        ped: Guid,
        dict: u32,
        clip: u32,
        blend: f32,
    },
    Load(u32),
    Play {
        ped: Guid,
    },
}

/// What the game said this tick, for `step`.
struct Seen<'a> {
    /// Our ped now (none: loading or dead).
    me: Option<Guid>,
    loaded: &'a dyn Fn(u32) -> bool,
    plays: &'a dyn Fn(Guid, u32, u32) -> bool,
    moving: bool,
}

/// One tick of our own clip, without the game: what was asked to stop
/// stops on the body it plays on, a request too old is dropped before it
/// can play, a clip on a body we no longer have is stopped there, walking
/// ends a clip that asks for it, and a request plays once its dictionary is
/// in. Returns the calls to make, in order.
fn step(own: &mut Own, seen: &Seen, now: Instant) -> Vec<Act> {
    let mut acts = Vec::new();
    let since = |at: Instant| now.saturating_duration_since(at).as_millis();
    if own
        .pending
        .as_ref()
        .is_some_and(|p| since(p.asked) > LOAD_WITHIN_MS)
    {
        let p = own.pending.take().expect("checked");
        own.note = format!(
            "{:08X}/{:08X} not started within {} s",
            p.dict,
            p.clip,
            LOAD_WITHIN_MS / 1000
        );
    }
    let end = |own: &mut Own, acts: &mut Vec<Act>, blend: f32, why: &str| {
        if let Some(c) = own.current.take() {
            acts.push(Act::Stop {
                ped: c.ped,
                dict: c.dict,
                clip: c.clip,
                blend,
            });
            own.note = format!("{why} {:08X}/{:08X}", c.dict, c.clip);
        }
        own.playing = false;
    };
    if let Some(blend) = own.stop.take() {
        end(own, &mut acts, blend, "stopped");
    }
    let Some(me) = seen.me else { return acts };
    if own.current.as_ref().is_some_and(|c| c.ped != me) {
        end(own, &mut acts, 1., "left with the old body:");
    }
    if own
        .current
        .as_ref()
        .is_some_and(|c| c.cancel_on_move && since(c.at) > SETTLE_MS)
        && seen.moving
    {
        end(own, &mut acts, MOVE_BLEND, "walked out of");
    }
    if let Some(c) = &own.current {
        let on = (seen.plays)(c.ped, c.dict, c.clip);
        own.playing = on;
        if !on && since(c.at) > SETTLE_MS {
            own.note = format!("ended {:08X}/{:08X}", c.dict, c.clip);
            own.current = None;
        }
    }
    let Some(p) = own.pending.clone() else {
        return acts;
    };
    acts.push(Act::Load(p.dict));
    if !(seen.loaded)(p.dict) {
        return acts;
    }
    acts.push(Act::Play { ped: me });
    own.pending = None;
    own.playing = false;
    own.current = Some(Current {
        dict: p.dict,
        clip: p.clip,
        cancel_on_move: p.cancel_on_move,
        prop: p.prop,
        owner: p.owner.clone(),
        ped: me,
        at: now,
    });
    own.note = format!(
        "started {:08X}/{:08X} for {} flags {:X} after {} ms",
        p.dict,
        p.clip,
        p.owner.as_deref().unwrap_or("the console"),
        p.flags,
        since(p.asked)
    );
    acts
}

/// Stops, starts what was asked once its dictionary is in, notes whether
/// the current clip still plays, and keeps our networks looked up while our
/// keys are watched.
pub fn tick_own(m: &Mod) {
    tick_play(m);
    // What the clip holds goes with it.
    if let Ok(mut own) = OWN_PLAY.try_lock() {
        let want = own.current.as_ref().and_then(|c| c.prop);
        if want != own.given {
            crate::held::give(want);
            own.given = want;
        }
    }
}

fn tick_play(m: &Mod) {
    let Ok(mut own) = OWN_PLAY.try_lock() else {
        return;
    };
    if own.pending.is_none() && own.watch.is_none() && own.current.is_none() && own.stop.is_none() {
        return;
    }
    let me = larp_mod_api::game::player_ped(m);
    if let Some(me) = me
        && let Some(at) = own.watch
    {
        if at.elapsed().as_millis() > WATCH_MS {
            own.watch = None;
        } else if hook()
            && let Ok(mut o) = OWN.write()
        {
            *o = networks(me);
        }
    }
    let loaded = |dict: u32| {
        m.call(natives::HAS_ANIM_DICT_LOADED, &Args::new().hash(dict))
            .is_some_and(|r| r.bool())
    };
    let plays = |ped: Guid, dict: u32, clip: u32| playing(m, ped, dict, clip).0;
    let wants_move = own.current.as_ref().is_some_and(|c| c.cancel_on_move);
    let seen = Seen {
        me,
        loaded: &loaded,
        plays: &plays,
        moving: wants_move && moving_input(m),
    };
    let pending = own.pending.clone();
    let note = own.note.clone();
    for act in step(&mut own, &seen, Instant::now()) {
        match act {
            Act::Stop {
                ped,
                dict,
                clip,
                blend,
            } => {
                m.call(
                    natives::STOP_ANIM_TASK,
                    &Args::new().guid(ped).hash(dict).hash(clip).float(blend),
                );
            }
            Act::Load(dict) => {
                m.call(natives::REQUEST_ANIM_DICT, &Args::new().hash(dict));
            }
            Act::Play { ped } => {
                let Some(p) = &pending else { continue };
                let block = play_block(p.dict, p.clip, p.flags, p.duration);
                m.call(
                    natives::PLAY_ENTITY_SCRIPTED_ANIM,
                    &Args::new().guid(ped).u64(block.as_ptr() as u64),
                );
                // The game may read the block after this call returns.
                own.blocks.push(block);
                if own.blocks.len() > 4 {
                    own.blocks.remove(0);
                }
            }
        }
    }
    if own.note != note {
        m.log(&format!("anim: {}", own.note));
    }
}

/// The mod goes: our clip stops now, on the body it plays on, as no tick
/// comes after this; what was asked is dropped and the prop goes.
pub fn unload(m: &Mod) {
    let mut own = own_play();
    own.pending = None;
    own.stop = None;
    own.playing = false;
    if let Some(c) = own.current.take() {
        m.call(
            natives::STOP_ANIM_TASK,
            &Args::new().guid(c.ped).hash(c.dict).hash(c.clip).float(1.),
        );
    }
    if own.given.take().is_some() {
        crate::held::give(None);
    }
}

fn playing(m: &Mod, me: Guid, dict: u32, clip: u32) -> (bool, f32) {
    let on = m
        .call(
            natives::IS_ENTITY_PLAYING_ANIM,
            &Args::new().guid(me).hash(dict).hash(clip).uint(1),
        )
        .is_some_and(|r| r.bool());
    let time = if on {
        m.call(
            natives::_GET_ENTITY_ANIM_CURRENT_TIME,
            &Args::new().guid(me).hash(dict).hash(clip),
        )
        .map_or(-1., |r| r.float())
    } else {
        -1.
    };
    (on, time)
}

/// `anim play <dict> <clip> [flags hex] [ms <duration>] [move] |
/// stop [blend] | clear | state | keys`: a clip on our own ped, for trying
/// out what plays and how.
pub fn command(m: &Mod, args: &[&str]) -> Result<String, String> {
    const USE: &str = "anim play <dict> <clip> [flags hex, default 4000] [ms <duration>] [move] | stop [blend] | clear | state | keys";
    let me = larp_mod_api::game::player_ped(m).ok_or("no player")?;
    let mut own = own_play();
    match args.first().copied() {
        Some("play") => {
            let (Some(dict), Some(clip)) = (
                args.get(1).and_then(|w| hash_of(w)),
                args.get(2).and_then(|w| hash_of(w)),
            ) else {
                return Err(USE.into());
            };
            let mut flags = 0x4000;
            let mut duration = None;
            let mut cancel_on_move = false;
            let mut words = args.iter().skip(3);
            while let Some(word) = words.next() {
                if *word == "move" {
                    cancel_on_move = true;
                    continue;
                }
                if *word == "ms" {
                    let ms = words
                        .next()
                        .and_then(|w| w.parse::<u32>().ok())
                        .filter(|&d| d > 0 && d <= LONGEST_MS);
                    duration = Some(ms.ok_or("ms: 1 to 600000")?);
                    continue;
                }
                flags = u32::from_str_radix(word.trim_start_matches("0x"), 16)
                    .map_err(|_| "flags: a hex number")?;
            }
            own.pending = Some(OwnPlay {
                dict,
                clip,
                flags,
                duration,
                cancel_on_move,
                prop: None,
                owner: None,
                asked: Instant::now(),
            });
            Ok(format!(
                "asked: dictionary {dict:08X}, clip {clip:08X}, flags {flags:X}, duration {duration:?} ms (starts once loaded)"
            ))
        }
        Some("stop") => {
            let c = own.current.clone().ok_or("nothing played")?;
            let blend = args
                .get(1)
                .and_then(|b| b.parse::<f32>().ok())
                .filter(|b| b.is_finite())
                .unwrap_or(1.0);
            own.pending = None;
            own.stop = Some(blend);
            Ok(format!("stop {:08X}/{:08X} blend {blend}", c.dict, c.clip))
        }
        Some("clear") => {
            crate::world::end_tasks(m, me);
            own.pending = None;
            own.current = None;
            own.stop = None;
            own.playing = false;
            Ok("tasks cleared".into())
        }
        Some("state") => {
            let mut out = format!(
                "asked {:?}; last: {}",
                own.pending.as_ref().map(|p| (p.dict, p.clip)),
                own.note
            );
            if let Some(at) = larp_mod_api::game::coords(m, me) {
                out += &format!("; at ({:.2}, {:.2}, {:.2})", at.x, at.y, at.z);
            }
            if let Some(c) = &own.current {
                let (on, time) = playing(m, c.ped, c.dict, c.clip);
                out += &format!("; {:08X}/{:08X} playing {on}, time {time}", c.dict, c.clip);
            }
            Ok(out)
        }
        Some("keys") => {
            if !hook() {
                return Err("clip records cannot be read in this build".into());
            }
            own.watch = Some(Instant::now());
            if let Ok(mut o) = OWN.write() {
                *o = networks(me);
            }
            drop(own);
            let clips = capture(me);
            if clips.is_empty() {
                return Ok("no clips seen yet: watching for 10 s, ask again".into());
            }
            Ok(clips
                .iter()
                .map(|c| {
                    format!(
                        "dict {:08X} clip {:08X} time {:.2}/{:.2}",
                        (c.key >> 32) as u32,
                        c.key as u32,
                        c.time,
                        c.length
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"))
        }
        _ => Err(USE.into()),
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_play_names_and_numbers_are_hashes() {
        assert_eq!(hash_of("tmcenter"), Some(0xB588_281F));
        assert_eq!(hash_of("AMB_APPROACH"), Some(0x5B0F_4B97));
        assert_eq!(hash_of("0x12A48AC7"), Some(0x12A4_8AC7));
        assert_eq!(hash_of("0xnothex"), None);
        assert_eq!(hash_of(""), None);
    }

    #[test]
    fn walking_keys_are_places_not_letters() {
        let french = |place| [(0x11, 0x5A), (0x1E, 0x51), (0x1F, 0x53), (0x20, 0x44)].iter().find(|k| k.0 == place).unwrap().1;
        assert_eq!(WASD.map(|k| key_at(k, french)), [0x5A, 0x51, 0x53, 0x44], "Z, Q, S, D");
        assert_eq!(WASD.map(|k| key_at(k, |_| 0)), [0x57, 0x41, 0x53, 0x44], "the letters where nothing tells");
    }

    #[test]
    fn a_loop_starts_again_and_a_one_shot_needs_no_length() {
        let _turn = OWN_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let flags = |how| {
            request("rp-anim", "dict", "clip", how).unwrap();
            own_play().pending.take().unwrap().flags
        };
        assert_eq!(flags(How::default()) & 1, 1);
        assert_eq!(flags(How { once: true, ..How::default() }) & 1, 0);
    }

    #[test]
    fn a_duration_goes_where_all_ones_hold_the_clip() {
        assert_eq!(&play_block(1, 2, 0x4000, Some(4_500))[0x28..0x2C], &4_500u32.to_le_bytes());
    }

    #[test]
    fn resources_play_and_stop_only_their_own_clip() {
        let _turn = OWN_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        assert!(request("rp-anim", "", "clip", How::default()).is_err());
        assert!(request("rp-anim", "dict with space", "clip", How::default()).is_err());
        assert!(request("rp-anim", "dict", "clip", How { duration: Some(0), ..How::default() }).is_err());
        assert!(request("rp-anim", "dict", "clip", How { duration: Some(LONGEST_MS + 1), ..How::default() }).is_err());
        request("rp-anim", "ambient@iteminteraction@cellphone@lh@portrait@hud", "texting_portrait", How { duration: Some(3_000), cancel_on_move: true, ..How::default() }).unwrap();
        assert!(request("rp-anim", "d", "c", How { prop: Some(larp_net::proto::Prop { model: 1, bone: 4096, offset: None, rotation: None }), ..How::default() }).is_err());
        {
            let own = own_play();
            let p = own.pending.as_ref().unwrap();
            assert_eq!((p.dict, p.clip, p.duration, p.cancel_on_move), (0x4445_0408, 0x292E_B66D, Some(3_000), true));
        }
        assert!(playing_for("rp-anim"));
        assert!(!playing_for("other"));
        assert!(!request_stop("other", 1.));
        assert!(playing_for("rp-anim"));
        assert!(request_stop("rp-anim", 1.));
        assert!(!playing_for("rp-anim"));
        own_play().current = Some(Current { dict: 1, clip: 2, cancel_on_move: false, prop: None, owner: Some("rp-anim".into()), ped: Guid { low: 1, high: 0 }, at: Instant::now() });
        release("rp-anim");
        assert_eq!(own_play().stop, Some(1.));
        let mut own = own_play();
        own.stop = None;
        own.current = None;
    }

    #[test]
    fn own_play_block_is_the_puppets_block() {
        let b = play_block(0x1122_3344, 0x5566_7788, 0x4000, None);
        assert_eq!(&b[8..16], &[0x44, 0x33, 0x22, 0x11, 0x88, 0x77, 0x66, 0x55]);
        assert_eq!(&b[0x14..0x18], &[0, 0, 0x80, 0x3F], "at speed 0 the clip never leaves its first frame");
        assert_eq!(&b[0x18..0x20], &[0, 0, 0x80, 0x3F, 0, 0, 0x80, 0x3F]);
        assert_eq!(&b[0x28..0x2C], &[0xFF; 4]);
        assert_eq!(&b[0x38..0x3C], &[0, 0x40, 0, 0]);
        assert!(b[0x3C..].iter().all(|&x| x == 0));
    }

    #[test]
    fn clip_time_stops_with_the_pose() {
        let at = Instant::now();
        assert!(driving(at, at + std::time::Duration::from_millis(500)));
        assert!(!driving(at, at + std::time::Duration::from_millis(501)));
    }

    #[test]
    fn component_history_stops_at_each_lookup_boundary() {
        use std::time::Duration;
        let at = Instant::now();
        for ms in [500_u64, DRIVE_WINDOW_MS as u64] {
            let mut entries = vec![(1, at), (2, at + Duration::from_millis(1))];
            expire(&mut entries, at + Duration::from_millis(ms), ms.into(), |e| e.1);
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].0, 2);
        }
    }

    #[test]
    fn clips_round_trip_after_a_body() {
        let clips = [Clip { key: 0x72a8_1d99_1e52_b99a, time: 1.5, length: 46.3 }, Clip { key: 7, time: 0., length: 1. }];
        let mut b = vec![9u8, 8, 7];
        b.extend(encode(&clips));
        let (body, got) = decode(&b).unwrap();
        assert_eq!(body, &[9, 8, 7]);
        assert_eq!(got, clips);
    }

    #[test]
    fn a_body_without_clips_is_not_split() {
        assert!(decode(&[1, 2, 3, 4]).is_none());
        assert!(decode(&[0x5C, 0x1C]).is_none());
        // A tag with a count the body cannot hold.
        assert!(decode(&[2, 0x5C, 0x1C]).is_none());
    }

    mod lifecycle {
        use super::super::*;
        use std::time::Duration;

        const ONE: Guid = Guid { low: 1, high: 0 };
        const TWO: Guid = Guid { low: 2, high: 0 };

        fn asked(dict: u32, at: Instant) -> OwnPlay {
            OwnPlay {
                dict,
                clip: 2,
                flags: 0x4000,
                duration: None,
                cancel_on_move: false,
                prop: None,
                owner: Some("r".into()),
                asked: at,
            }
        }

        fn running(dict: u32, ped: Guid, at: Instant, cancel_on_move: bool) -> Current {
            Current { dict, clip: 2, cancel_on_move, prop: None, owner: Some("r".into()), ped, at }
        }

        fn tick(own: &mut Own, me: Option<Guid>, loaded: bool, moving: bool, now: Instant) -> Vec<Act> {
            let is_loaded = move |_: u32| loaded;
            let plays = |_: Guid, _: u32, _: u32| true;
            step(own, &Seen { me, loaded: &is_loaded, plays: &plays, moving }, now)
        }

        #[test]
        fn a_stop_holds_when_a_replacement_never_loads() {
            let t = Instant::now();
            let mut own = Own::new();
            own.current = Some(running(0xA, ONE, t, false));
            own.stop = Some(1.);
            own.pending = Some(asked(0xB, t));
            let acts = tick(&mut own, Some(ONE), false, false, t);
            assert_eq!(acts, [Act::Stop { ped: ONE, dict: 0xA, clip: 2, blend: 1. }, Act::Load(0xB)]);
            assert!(own.current.is_none());
            // The replacement never loads: it goes, and nothing plays.
            let late = t + Duration::from_millis(LOAD_WITHIN_MS as u64 + 1);
            assert!(tick(&mut own, Some(ONE), true, false, late).is_empty());
            assert!(own.pending.is_none() && own.current.is_none());
        }

        /// A loop plays while its replacement's dictionary never loads: each
        /// is asked about and stopped by its own names.
        #[test]
        fn a_clip_is_told_from_the_one_waiting_to_replace_it() {
            let t = Instant::now();
            let mut own = Own::new();
            own.current = Some(running(0xA, ONE, t, false));
            own.pending = Some(asked(0xB, t));
            assert!(tick(&mut own, Some(ONE), false, false, t).contains(&Act::Load(0xB)));
            assert_eq!(which(&own, "r", (0xA, 2)), Some("playing"));
            assert_eq!(which(&own, "r", (0xB, 2)), Some("asked"));
            assert_eq!(which(&own, "other", (0xA, 2)), None, "another resource's clip");
            // Stopping the one that never came leaves the loop playing.
            assert!(stop_where(&mut own, "r", 1., Some((0xB, 2))));
            assert!(own.pending.is_none() && own.stop.is_none());
            assert_eq!(which(&own, "r", (0xA, 2)), Some("playing"));
            assert!(!stop_where(&mut own, "r", 1., Some((0xC, 2))), "a clip that is neither");
            // Asked again, it never loads and goes: the loop still plays.
            own.pending = Some(asked(0xB, t));
            let late = t + Duration::from_millis(LOAD_WITHIN_MS as u64 + 1);
            tick(&mut own, Some(ONE), false, false, late);
            assert_eq!(which(&own, "r", (0xB, 2)), None);
            assert_eq!(which(&own, "r", (0xA, 2)), Some("playing"));
            // Stopping the loop by its names: no longer playing from that call.
            assert!(stop_where(&mut own, "r", 0.5, Some((0xA, 2))));
            assert_eq!(own.stop, Some(0.5));
            assert_eq!(which(&own, "r", (0xA, 2)), None);
        }

        #[test]
        fn a_stale_request_is_dropped_before_the_player_is_back() {
            let t = Instant::now();
            let mut own = Own::new();
            own.pending = Some(asked(0xB, t));
            assert!(tick(&mut own, None, true, false, t + Duration::from_secs(1)).is_empty());
            assert!(own.pending.is_some(), "still in time");
            let late = t + Duration::from_millis(LOAD_WITHIN_MS as u64 + 1);
            assert!(tick(&mut own, Some(ONE), true, false, late).is_empty());
            assert!(own.pending.is_none() && own.current.is_none());
        }

        #[test]
        fn a_clip_ends_on_the_body_that_played_it() {
            let t = Instant::now();
            let mut own = Own::new();
            own.current = Some(running(0xA, ONE, t, false));
            // A change of character: the old body's clip is stopped there.
            assert_eq!(
                tick(&mut own, Some(TWO), true, false, t),
                [Act::Stop { ped: ONE, dict: 0xA, clip: 2, blend: 1. }]
            );
            assert!(own.current.is_none());
            // A stop while no player is there still reaches the clip's body.
            own.current = Some(running(0xA, ONE, t, false));
            own.stop = Some(2.);
            assert_eq!(tick(&mut own, None, true, false, t), [Act::Stop { ped: ONE, dict: 0xA, clip: 2, blend: 2. }]);
        }

        #[test]
        fn a_request_plays_on_the_body_we_have_and_walking_ends_only_what_asks() {
            let t = Instant::now();
            let mut own = Own::new();
            own.pending = Some(asked(0xB, t));
            assert_eq!(tick(&mut own, Some(TWO), true, false, t), [Act::Load(0xB), Act::Play { ped: TWO }]);
            assert_eq!(own.current.as_ref().map(|c| (c.dict, c.ped)), Some((0xB, TWO)));
            let later = t + Duration::from_millis(SETTLE_MS as u64 + 1);
            assert!(tick(&mut own, Some(TWO), true, true, later).is_empty(), "it doesn't ask to end by walking");
            own.current = Some(running(0xC, TWO, t, true));
            assert!(tick(&mut own, Some(TWO), true, true, t).is_empty(), "not right after it started");
            assert_eq!(
                tick(&mut own, Some(TWO), true, true, later),
                [Act::Stop { ped: TWO, dict: 0xC, clip: 2, blend: MOVE_BLEND }]
            );
        }
    }
}
