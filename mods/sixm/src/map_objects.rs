//! The objects of a server's map files (`maps` in resource.toml), placed in
//! this game.
//!
//! A resource's map files come with its bundle, already checked by the server;
//! they are read again here and nothing in them is trusted. Each object is made
//! when the player comes within its `distance` and removed again beyond it (a
//! little farther, so that walking along the edge does not make and remove it
//! over and over). One the game takes away by itself is made again. The objects
//! of a resource go when it stops or restarts, and all of them when the player
//! leaves the server.
//!
//! Creation is asynchronous. The returned box is not a handle we can retain.
//! Check soon after dispatch. Do not issue a second create at an unresolved site.
//! Sites that are no longer wanted keep a separate search for cleanup.
//!
//! A hide entry takes the game's own parts of that model out of a sphere. The
//! game's hide acts only on the parts loaded when it is made (one made far away,
//! or before the place streams out and in again, takes nothing: tested
//! 2026-12-17), so while the player is within [`HIDE_RANGE`] of it it is made
//! again every [`HIDE_REFRESH`] (taken back and made in the same tick: nothing
//! shows in between), and beyond that it is taken back. It never takes objects
//! that scripts made (map files' objects included), so a map can swap a stock
//! part for its own at the same place.

use crate::world;
use larp_mod_api::natives as n;
use larp_mod_api::{Args, Guid, Mod, Vector3, game};
use std::collections::{HashSet, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The most entries of one resource, as the server allows them, and of all resources.
const PER_RESOURCE: usize = sixm_script::content::MAX_MAP_ENTRIES;
const ALL: usize = 131_072;
/// The side of a cell of the entries' grid (m): a look only goes through the cells within reach
/// of the player and the entries in play, however many a map has.
const CELL: f32 = 128.0;
/// The most objects of map files in this game at once: the nearest ones.
const SHOWN_MAX: usize = 400;
/// When the shared tracker is unavailable, bound our own outstanding and live objects.
const FALLBACK_MAX: usize = 128;
const DELETE_CHECKS_A_LOOK: usize = 32;
const DELETE_ASKS_A_LOOK: usize = 8;
/// Longer than the shared DeleteLedger guard.
const DELETE_RETRY: Duration = Duration::from_secs(11);
/// The most objects asked for in one look (a frame's worth of work).
const ASK_A_LOOK: usize = 4;
const CANDIDATES_A_LOOK: usize = 32;
/// How often the entries are looked at.
const LOOK_EVERY: Duration = Duration::from_millis(200);
/// An object goes this much beyond its distance (m).
const KEEP_BEYOND: f32 = 25.0;
/// How long the game may take to load a model, or to make an object, before
/// it is asked again (after [`RETRY_AFTER`]).
const LOAD_FOR: Duration = Duration::from_secs(10);
const MAKE_FOR: Duration = Duration::from_secs(6);
const RETRY_AFTER: Duration = Duration::from_secs(5);
/// How far from its place a new object is looked for (m): the game may put
/// a tall model's origin off the place it was asked for.
const FIND_WITHIN: f32 = 2.0;
/// Verified model bounds must be finite and their height sane.
const MAX_MATCH_HEIGHT: f32 = 512.0;
const EARLY_FOR: Duration = Duration::from_millis(800);
const EARLY_EVERY: Duration = Duration::from_millis(35);
const LOST_AFTER: Duration = Duration::from_secs(30);
/// Only after a closest hit was rejected; rotate through two offsets per probe.
const OFFSET_PROBES: u8 = 2;
const EARLY_A_FRAME: usize = 8;
const LATE_A_LOOK: usize = 8;
const ACTIVE_A_LOOK: usize = 16;
/// How many shown objects are checked for still being there in one look.
const CHECK_A_LOOK: usize = 32;

/// The most hide entries in this game at once.
const HIDES_MAX: usize = 1024;
/// The most hides applied or taken back in one look.
const HIDE_A_LOOK: usize = 64;
/// A hide is kept while the player is this far beyond its sphere (m).
const HIDE_RANGE: f32 = 500.0;
/// How often a kept hide is made again, for parts that streamed in since.
const HIDE_REFRESH: Duration = Duration::from_secs(2);

/// What a hide needs now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum HideStep {
    Nothing,
    /// Make it (it is not in the game).
    Apply,
    /// Take it back and make it again (parts may have streamed in).
    Refresh,
    /// Take it back (the player is out of range).
    Withdraw,
}

/// `made`: when it was last made, if it is in the game; `near`: the player is
/// within range of it.
pub(crate) fn hide_step(made: Option<Instant>, near: bool, now: Instant) -> HideStep {
    match (made, near) {
        (None, true) => HideStep::Apply,
        (Some(at), true) if now.duration_since(at) >= HIDE_REFRESH => HideStep::Refresh,
        (Some(_), false) => HideStep::Withdraw,
        _ => HideStep::Nothing,
    }
}

/// One hide entry of a map file: the game's parts of `model` in the sphere.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct HideSpec {
    pub model: u64,
    pub pos: [f32; 3],
    pub radius: f32,
}

struct Hide {
    owner: String,
    generation: u64,
    spec: HideSpec,
    /// When it was last made, while it is in the game.
    made: Option<Instant>,
}

/// One object of a map file, as a server may give it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Spec {
    pub model: u64,
    pub pos: [f32; 3],
    /// Degrees about X, Y and Z.
    pub rotation: [f32; 3],
    pub solid: bool,
    pub frozen: bool,
    pub distance: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    /// Not in this game.
    Away,
    /// Not in this game; not asked for again before then.
    Wait(Instant),
    Loading(Instant),
    Asked(Pending),
    Shown(Guid),
    Leaving(Guid),
    /// No handle after the deadline. Do not dispatch a duplicate for this entry.
    Lost,
    /// The game has no such model: never asked for.
    Refused,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Pending {
    since: Instant,
    model_held: bool,
    height: f32,
    offset: u8,
}

impl Pending {
    fn expired(self, now: Instant) -> bool {
        now.saturating_duration_since(self.since) >= LOST_AFTER
    }
}

#[derive(Clone, Copy)]
struct Late {
    spec: Spec,
    pending: Pending,
}

#[derive(Default)]
struct Lifecycle {
    sent: u64,
    uncertain: u64,
    found: u64,
    height_found: u64,
    late_found: u64,
    gone: u64,
    disappeared: u64,
    lost: u64,
    late_expired: u64,
}

struct Entry {
    owner: String,
    /// Which start of its resource it came with.
    generation: u64,
    spec: Spec,
    state: State,
}

#[derive(Clone, Copy)]
struct Deletion {
    guid: Guid,
    retry_at: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeleteStep { Gone, Ask, Keep }

fn deletion_step(d: Deletion, now: Instant, exists: Option<bool>, can_ask: bool) -> DeleteStep {
    if d.guid == Guid::NONE || exists == Some(false) {
        DeleteStep::Gone
    } else if exists == Some(true) && can_ask && now >= d.retry_at {
        DeleteStep::Ask
    } else {
        DeleteStep::Keep
    }
}

/// Round-robin confirmation even without a player ped. The delete return
/// clears its argument on refusal too; a failed existence probe is not proof.
fn drain_deletes(
    queue: &mut VecDeque<Deletion>, now: Instant,
    mut exists: impl FnMut(Guid) -> Option<bool>, mut ask: impl FnMut(Guid),
) -> HashSet<Guid> {
    let mut done = HashSet::new();
    let mut asks = DELETE_ASKS_A_LOOK;
    for _ in 0..queue.len().min(DELETE_CHECKS_A_LOOK) {
        let mut d = queue.pop_front().unwrap();
        match deletion_step(d, now, exists(d.guid), asks != 0) {
            DeleteStep::Gone => { done.insert(d.guid); continue; }
            DeleteStep::Ask => {
                ask(d.guid);
                d.retry_at = now + DELETE_RETRY;
                asks -= 1;
            }
            DeleteStep::Keep => {}
        }
        queue.push_back(d);
    }
    done
}

fn begin_delete(queue: &mut VecDeque<Deletion>, guid: Guid, now: Instant) {
    queue.push_back(Deletion { guid, retry_at: now });
}

fn remove_confirmed(e: &mut Entry, gone: &HashSet<Guid>) {
    if matches!(e.state, State::Leaving(g) if gone.contains(&g)) {
        e.state = State::Away;
    }
}

#[derive(Default)]
struct Placer {
    entries: Vec<Entry>,
    hides: Vec<Hide>,
    /// The (owner, generation) pairs whose entries and hides go at the next looks.
    leaving: Vec<(String, u64)>,
    /// A retire or range exit transfers identity tracking here. Never age out
    /// an unconfirmed dispatch: it may have built an object we haven't seen.
    late: VecDeque<Late>,
    early_from: usize,
    early_at: Option<Instant>,
    active_from: usize,
    lifecycle: Lifecycle,
    // Outlives disconnect and holds the handles of ordinary, retired and late placements.
    deletions: VecDeque<Deletion>,
    shown: usize,
    waiting_rows: usize,
    generations: u64,
    looked: Option<Instant>,
    /// Where the existence check goes on from.
    check_from: usize,
    /// Where the hides' look goes on from.
    hide_from: usize,
    /// Entry indices by cell ([`CELL`]), and the farthest any entry is wanted from (m).
    grid: std::collections::HashMap<(i32, i32), Vec<u32>>,
    reach: f32,
    /// Entries in play: asked for, loading, shown, leaving or waiting.
    live: Vec<usize>,
    /// The entries changed (added or removed): the grid and the live list are made again.
    dirty: bool,
}

fn cell_of(pos: [f32; 3]) -> (i32, i32) {
    ((pos[0] / CELL).floor() as i32, (pos[1] / CELL).floor() as i32)
}

/// The grid and the live list made again from the entries.
fn index(p: &mut Placer) {
    p.grid.clear();
    p.reach = 0.0;
    p.live.clear();
    for (i, e) in p.entries.iter().enumerate() {
        p.grid.entry(cell_of(e.spec.pos)).or_default().push(i as u32);
        p.reach = p.reach.max(e.spec.distance + KEEP_BEYOND);
        if in_play(e.state) {
            p.live.push(i);
        }
    }
    p.dirty = false;
}

fn in_play(s: State) -> bool {
    !matches!(s, State::Away | State::Lost | State::Refused)
}

/// The entries a look goes through: those in play and those in the cells within reach of `me`,
/// in order, once each.
fn near(p: &Placer, me: Vector3) -> Vec<usize> {
    let mut out = p.live.clone();
    let r = (p.reach / CELL).ceil() as i32 + 1;
    let (cx, cy) = cell_of([me.x, me.y, 0.0]);
    for x in cx - r..=cx + r {
        for y in cy - r..=cy + r {
            if let Some(list) = p.grid.get(&(x, y)) {
                out.extend(list.iter().map(|&i| i as usize));
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

static PLACER: Mutex<Option<Placer>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Placer) -> R) -> R {
    let mut p = PLACER.lock().unwrap_or_else(|e| e.into_inner());
    f(p.get_or_insert_with(Placer::default))
}

/// Reads one map file: its objects and hides. `None` for a file that breaks
/// the server's rules.
pub(crate) fn parse(text: &str) -> Option<(Vec<Spec>, Vec<HideSpec>)> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    if v.get("version")?.as_u64()? != 1 {
        return None;
    }
    let num = |v: &serde_json::Value| v.as_f64().filter(|x| x.is_finite());
    let three = |v: Option<&serde_json::Value>, max: f64| -> Option<[f32; 3]> {
        let a = v?.as_array()?;
        if a.len() != 3 {
            return None;
        }
        let mut out = [0.0; 3];
        for (o, x) in out.iter_mut().zip(a) {
            let x = num(x).filter(|x| x.abs() <= max)?;
            *o = x as f32;
        }
        Some(out)
    };
    let none = Vec::new();
    let list = |key: &str| match v.get(key) {
        Some(o) => o.as_array(),
        None => Some(&none),
    };
    let model = |o: &serde_json::Value| {
        let m = o.get("model")?.as_str()?.strip_prefix("0x").filter(|s| s.len() == 16)?;
        u64::from_str_radix(m, 16).ok().filter(|&m| m != 0)
    };
    let objects = list("objects")?;
    let mut out = Vec::new();
    for o in objects {
        let model = model(o)?;
        let distance = num(o.get("distance")?).filter(|d| (1.0..=1000.0).contains(d))? as f32;
        out.push(Spec {
            model,
            pos: three(o.get("pos"), 100_000.0)?,
            rotation: three(o.get("rotation"), 360.0)?,
            solid: o.get("solid")?.as_bool()?,
            frozen: o.get("frozen")?.as_bool()?,
            distance,
        });
    }
    let mut hides = Vec::new();
    for h in list("hide")? {
        hides.push(HideSpec {
            model: model(h)?,
            pos: three(h.get("pos"), 100_000.0)?,
            radius: num(h.get("radius")?).filter(|r| (0.1..=25.0).contains(r))? as f32,
        });
    }
    Some((out, hides))
}

/// The map files of a resource that starts: its objects from now on, in
/// place of any it had (`files`: the declared map files, path to text).
pub fn load<'a>(m: &Mod, owner: &str, files: impl IntoIterator<Item = (&'a String, &'a String)>) {
    let mut specs = Vec::new();
    let mut hides = Vec::new();
    for (path, text) in files {
        match parse(text) {
            Some((s, h)) => {
                specs.extend(s);
                hides.extend(h);
            }
            None => m.log(&format!("map objects: [{owner}] {path} is not a map file this game takes")),
        }
    }
    specs.truncate(PER_RESOURCE);
    with(|p| {
        // A restart: the old objects go over the next looks, the new come in.
        retire(p, owner);
        p.generations += 1;
        let generation = p.generations;
        let hide_room = HIDES_MAX.saturating_sub(p.hides.iter().filter(|h| !leaves(&p.leaving, &h.owner, h.generation)).count());
        if hides.len() > hide_room {
            m.log(&format!("map objects: [{owner}] {} hides over this game's limit are left out", hides.len() - hide_room));
            hides.truncate(hide_room);
        }
        if !hides.is_empty() {
            m.log(&format!("map objects: [{owner}] {} hides", hides.len()));
        }
        p.hides.extend(hides.into_iter().map(|spec| Hide { owner: owner.to_owned(), generation, spec, made: None }));
        let room = ALL.saturating_sub(p.entries.iter().filter(|e| !leaves(&p.leaving, &e.owner, e.generation)).count());
        if specs.len() > room {
            m.log(&format!("map objects: [{owner}] {} entries over this game's limit are left out", specs.len() - room));
            specs.truncate(room);
        }
        if !specs.is_empty() {
            m.log(&format!("map objects: [{owner}] {} objects", specs.len()));
        }
        p.entries.extend(specs.into_iter().map(|spec| Entry { owner: owner.to_owned(), generation, spec, state: State::Away }));
        p.dirty = true;
    });
}

/// Whether what `owner` brought with `generation` is on its way out.
fn leaves(leaving: &[(String, u64)], owner: &str, generation: u64) -> bool {
    leaving.iter().any(|(o, g)| o == owner && *g == generation)
}

/// Every generation of `owner`'s entries and hides now: what a stop or a restart retires, and
/// nothing that comes after.
fn retire(p: &mut Placer, owner: &str) {
    let mut gens: Vec<u64> = p.entries.iter().filter(|e| e.owner == owner).map(|e| e.generation)
        .chain(p.hides.iter().filter(|h| h.owner == owner).map(|h| h.generation))
        .collect();
    gens.sort_unstable();
    gens.dedup();
    for g in gens {
        if !p.leaving.iter().any(|(o, x)| o == owner && *x == g) {
            p.leaving.push((owner.to_owned(), g));
        }
    }
}

/// A resource stops or fails to start: its objects go at the next look.
pub fn release(owner: &str) {
    with(|p| retire(p, owner));
}

#[derive(Debug, Default, PartialEq, Eq)]
struct FinalDeletes {
    unconfirmed: usize,
    sent: usize,
    awaiting_prior: usize,
    no_reply: usize,
}

/// Final callback: address every known handle once without querying the
/// game for existence. The native adapter keeps its recent-delete guard,
/// so a handle already submitted this window is not sent a second time.
fn dispatch_final_deletes(
    entries: &[Entry], pending: VecDeque<Deletion>,
    mut request: impl FnMut(Guid) -> world::ObjectDeleteRequest,
) -> FinalDeletes {
    use world::ObjectDeleteRequest::*;
    let mut seen = HashSet::new();
    let mut out = FinalDeletes::default();
    let live = entries.iter().filter_map(|e| match e.state {
        State::Shown(g) | State::Leaving(g) => Some(g),
        _ => None, // An asynchronous create with no handle cannot be deleted here.
    });
    for g in live.chain(pending.into_iter().map(|d| d.guid)) {
        if g == Guid::NONE || !seen.insert(g) { continue; }
        out.unconfirmed += 1;
        match request(g) {
            Sent => out.sent += 1,
            AwaitingPrior => out.awaiting_prior += 1,
            NoReply => out.no_reply += 1,
        }
    }
    out
}

/// Disconnect: make one bounded pass and keep the remaining work for ticks.
pub fn clear(m: &Mod) { clear_map(m, false); }

/// DLL unload: there will be no next tick to send the rest.
pub fn finish(m: &Mod) { clear_map(m, true); }

fn clear_map(m: &Mod, final_unload: bool) {
    let now = Instant::now();
    let (hidden, models, left, unanswered, final_counts) = with(|p| {
        let h: Vec<_> = p.hides.iter().filter(|h| h.made.is_some()).map(|h| h.spec).collect();
        let mut models = Vec::new();
        for e in &p.entries {
            match e.state {
                State::Shown(g) if !final_unload => begin_delete(&mut p.deletions, g, now),
                State::Asked(mut pending) => {
                    if pending.model_held { models.push(e.spec.model); }
                    pending.model_held = false;
                    p.late.push_back(Late { spec: e.spec, pending });
                }
                State::Loading(_) => models.push(e.spec.model),
                _ => {}
            }
        }
        let mut deletions = std::mem::take(&mut p.deletions);
        let late = std::mem::take(&mut p.late);
        let mut lifecycle = std::mem::take(&mut p.lifecycle);
        if final_unload {
            let counts = dispatch_final_deletes(&p.entries, deletions, |g| world::request_object_delete(m, g));
            *p = Placer::default();
            (h, models, counts.unconfirmed, late.len(), Some(counts))
        } else {
            let gone = drain_deletes(&mut deletions, now, |g| world::existence(m, g), |g| world::delete_object(m, g));
            lifecycle.gone = lifecycle.gone.saturating_add(gone.len() as u64);
            let (left, unanswered) = (deletions.len(), late.len());
            *p = Placer { late, deletions, lifecycle, looked: Some(now), ..Placer::default() };
            (h, models, left, unanswered, None)
        }
    });
    if let Some(c) = final_counts {
        m.log(&format!("map objects: final unload sent {} deletes, {} already requested, {} without native reply; {left} handles unconfirmed, {unanswered} creates without a handle (lost at unload={unanswered})",
            c.sent, c.awaiting_prior, c.no_reply));
    } else if left != 0 || unanswered != 0 {
        m.log(&format!("map objects: cleanup has {left} unconfirmed deletes, {unanswered} outstanding creates"));
    }
    for h in hidden {
        unhide(m, &h);
    }
    for model in models {
        unload(m, model);
    }
}

/// The game's call takes the hide's sphere as (place, radius) and a last flag
/// that is read as "apply now" when 0 (title+0x3C06B50, 0x3C35A10).
fn hide(m: &Mod, h: &HideSpec) {
    m.call(n::CREATE_MODEL_HIDE_EXCLUDING_SCRIPT_OBJECTS, &Args::new().vector(v3(h.pos)).float(h.radius).u64(h.model).int(0));
}

fn unhide(m: &Mod, h: &HideSpec) {
    m.call(n::REMOVE_MODEL_HIDE, &Args::new().vector(v3(h.pos)).float(h.radius).u64(h.model).int(0));
}

/// Which entries to ask for now: the nearest of those wanted, as many as
/// there is room for and at most `budget`. `wanted` is (index, distance).
pub(crate) fn pick(mut wanted: Vec<(usize, f32)>, room: usize, budget: usize) -> Vec<usize> {
    wanted.sort_unstable_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
    wanted.into_iter().take(room.min(budget)).map(|(i, _)| i).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TrackerCount {
    pub(crate) used: usize,
    pub(crate) size: usize,
    pub(crate) free_empty: bool,
}

fn tracker_count() -> Option<TrackerCount> {
    #[cfg(windows)]
    { crate::own_models::script_tracker::count() }
    #[cfg(not(windows))]
    { None }
}

/// Pending asks might not be present in the shared count yet. Double-counting
/// one that already appeared is conservative. We never credit a requested delete.
fn row_room(sample: Option<TrackerCount>, shown_or_leaving: usize, pending: usize) -> usize {
    let local = shown_or_leaving.saturating_add(pending);
    let headroom = match sample {
        Some(t) if t.free_empty => 0,
        Some(t) => t.size.saturating_sub(t.size.div_ceil(4).max(64))
            .saturating_sub(t.used).saturating_sub(pending),
        None => FALLBACK_MAX.saturating_sub(local),
    };
    headroom.min(SHOWN_MAX.saturating_sub(local))
}

#[cfg(windows)]
pub(crate) fn headroom_status() -> String {
    let tracker = tracker_count().map_or_else(
        || format!("unavailable (fallback {FALLBACK_MAX})"),
        |t| format!("{}/{} (reserve {})", t.used, t.size, t.size.div_ceil(4).max(64)),
    );
    let census = crate::own_models::script_tracker::census_status();
    with(|p| {
        let l = &p.lifecycle;
        let asked = p.live.iter().filter(|&&i| matches!(p.entries[i].state, State::Asked(_))).count();
        format!("; script-entity tracker {tracker}; map objects shown={} waiting for rows={} leaving={} asked={asked} late={}{census}; map lifecycle sent={} uncertain={} found={} height_found={} late_found={} late_expired={} gone={} disappeared={} lost={}",
            p.shown, p.waiting_rows, p.deletions.len(), p.late.len(), l.sent, l.uncertain,
            l.found, l.height_found, l.late_found, l.late_expired, l.gone, l.disappeared, l.lost)
    })
}

/// Whether an object at `d` metres with this `distance` is wanted (`shown`:
/// it is in the game now, and stays a little farther).
pub(crate) fn in_reach(d: f32, distance: f32, shown: bool) -> bool {
    d <= distance + if shown { KEEP_BEYOND } else { 0.0 }
}

fn dist(a: [f32; 3], b: Vector3) -> f32 {
    ((a[0] - b.x).powi(2) + (a[1] - b.y).powi(2) + (a[2] - b.z).powi(2)).sqrt()
}

fn v3(a: [f32; 3]) -> Vector3 {
    Vector3::new(a[0], a[1], a[2])
}

/// Slots as title+0x4C129C0 reads them (as `held` makes its objects); the
/// last is the id box's type.
enum CreateResult { Deferred, Dispatched, Uncertain }

fn prepare_model(m: &Mod, s: &Spec) -> bool {
    let grown = crate::own_models::fit_model(m, s.model);
    if crate::own_models::is_keyed(s.model) && !grown {
        m.log(&format!("map objects: {:016x} has no verified keyed shape; placement deferred", s.model));
        return false;
    }
    if s.solid && !grown { crate::own_models::solid_stock(m, s.model); }
    true
}

fn ask(m: &Mod, s: &Spec, admit: impl FnOnce() -> bool) -> CreateResult {
    let args = Args::new().u64(s.model).vector(v3(s.pos)).bool(false).bool(false).bool(false).bool(false).bool(false)
        .int(0).u64(0).u64(world::ID_BOX);
    if !admit() { return CreateResult::Deferred; }
    match m.call(n::CREATE_OBJECT, &args) {
        Some(_) => CreateResult::Dispatched,
        None => CreateResult::Uncertain,
    }
}

fn closest(m: &Mod, model: u64, pos: Vector3, radius: f32) -> Option<Guid> {
    let args = Args::new().vector(pos).float(radius).u64(model).bool(false).bool(false).bool(false);
    Some(m.call(n::GET_CLOSEST_OBJECT_OF_TYPE, &args)?.guid())
}

fn height_from_bounds(min_z: f32, max_z: f32) -> Option<f32> {
    let height = max_z - min_z;
    (height.is_finite() && height >= 0.0 && height <= MAX_MATCH_HEIGHT)
        .then_some(height.max(FIND_WITHIN))
}

fn model_height(m: &Mod, model: u64) -> Option<f32> {
    // Same out-array layout as the existing held-prop dimension probe.
    let mut min = [f32::NAN; 8];
    let mut max = [f32::NAN; 8];
    let args = Args::new().u64(model).ptr(min.as_mut_ptr()).ptr(max.as_mut_ptr());
    m.call(n::GET_MODEL_DIMENSIONS, &args)?;
    height_from_bounds(min[2], max[2])
}

/// The engine may lift the starting origin by part of the model's height.
fn in_column(s: &Spec, at: Vector3, height: f32) -> bool {
    let dz = at.z - s.pos[2];
    (at.x - s.pos[0]).hypot(at.y - s.pos[1]) <= FIND_WITHIN
        && (-FIND_WITHIN..=height).contains(&dz)
}

fn column_query(s: &Spec, height: f32) -> (Vector3, f32) {
    let half = (height + FIND_WITHIN) * 0.5;
    (Vector3::new(s.pos[0], s.pos[1], s.pos[2] + half - FIND_WITHIN), half.hypot(FIND_WITHIN))
}

/// A fresh placement must not create on top of an unclaimed existing object.
/// Known shown neighbours don't block it; a deleting one still does.
fn site_empty(m: &Mod, s: &Spec, taken: &[Guid], deletions: &VecDeque<Deletion>, height: f32) -> bool {
    let (center, radius) = column_query(s, height);
    for (center, radius) in [(v3(s.pos), FIND_WITHIN), (center, radius)] {
        let Some(g) = closest(m, s.model, center, radius) else { return false; };
        if g == Guid::NONE { continue; }
        if taken.contains(&g) && !deletions.iter().any(|d| d.guid == g) { continue; }
        if game::coords(m, g).is_none_or(|v| in_column(s, v, height)) { return false; }
    }
    true
}

/// Reconcile only requests already dispatched by this placer. Height changes
/// the Z acceptance/search radius, not model, ownership or XY checks.
fn made(m: &Mod, s: &Spec, taken: &[Guid], pending: &mut Pending) -> Option<(Guid, bool)> {
    let height = pending.height;
    let accepts = |g| {
        if g == Guid::NONE || taken.contains(&g) { return None; }
        let pos = game::coords(m, g)?;
        if !in_column(s, pos, height) { return None; }
        let a = Args::new().guid(g);
        (world::model_of(m, g)? == s.model
            && m.call(n::GET_ENTITY_TYPE, &a)?.int() == 3
            && m.call(n::DOES_ENTITY_BELONG_TO_THIS_SCRIPT, &Args::new().guid(g).bool(false))?.bool()
            && m.call(n::GET_ENTITY_ATTACHED_TO, &a)?.guid() == Guid::NONE)
            .then_some((g, dist(s.pos, pos) > FIND_WITHIN))
    };
    probe_column(s, pending, |at, radius| closest(m, s.model, at, radius), accepts)
}

/// Do not keep asking the same two centres after the nearest object was
/// rejected. Sample above/below the blocker and across the column on later
/// looks. The original model, ownership and cylinder checks still decide.
fn probe_column(
    s: &Spec, pending: &mut Pending,
    mut query: impl FnMut(Vector3, f32) -> Option<Guid>,
    mut accept: impl FnMut(Guid) -> Option<(Guid, bool)>,
) -> Option<(Guid, bool)> {
    let origin = v3(s.pos);
    if let Some(hit) = query(origin, FIND_WITHIN).and_then(&mut accept) {
        return Some(hit);
    }
    let (center, radius) = column_query(s, pending.height);
    let hit = query(center, radius)?;
    if hit == Guid::NONE {
        // This sphere encloses the whole accepted column.
        return None;
    }
    if let Some(found) = accept(hit) { return Some(found); }

    // Alternate low/high anchors and cardinal XY offsets. The probe radius
    // is unchanged; the shifted centre changes which candidate ranks first.
    // This is a bounded best effort, not a pool scan or proof of absence.
    const LEVELS: [f32; 5] = [1.0, 0.5, 0.75, 0.25, 0.0];
    const OFFSETS: [(f32, f32); 5] = [(0.0, 0.0), (1.5, 0.0), (0.0, 1.5), (-1.5, 0.0), (0.0, -1.5)];
    for _ in 0..OFFSET_PROBES {
        let i = usize::from(pending.offset);
        pending.offset = (pending.offset + 1) % ((LEVELS.len() * OFFSETS.len()) as u8);
        let fraction = LEVELS[i % LEVELS.len()];
        let (dx, dy) = OFFSETS[i / LEVELS.len()];
        let z = origin.z - FIND_WITHIN + (pending.height + FIND_WITHIN) * fraction;
        if let Some(found) = query(Vector3::new(origin.x + dx, origin.y + dy, z), radius)
            .filter(|&g| g != hit).and_then(&mut accept)
        {
            return Some(found);
        }
    }
    None
}

/// An object model, not a person's or a car's. `None`: the game didn't say.
fn object_model(m: &Mod, model: u64) -> Option<bool> {
    let one = Args::new().u64(model);
    Some(!m.call(n::IS_MODEL_A_PED, &one)?.bool() && !m.call(n::IS_MODEL_A_VEHICLE, &one)?.bool())
}

/// An already dispatched request nearby can find the same entity. Loading
/// alone does not block: nearest-first dispatch makes the first ask win.
fn crowded(p: &Placer, look: &[usize], me: usize, height: f32) -> bool {
    crowded_in(&p.entries, look, &p.late, me, height)
}

/// Do not run two unidentified creates whose same-model columns overlap.
fn crowded_in(entries: &[Entry], look: &[usize], late: &VecDeque<Late>, me: usize, height: f32) -> bool {
    let s = &entries[me].spec;
    let overlaps = |o: &Spec, other: f32| o.model == s.model
        && (o.pos[0] - s.pos[0]).hypot(o.pos[1] - s.pos[1]) <= 2.0 * FIND_WITHIN
        && o.pos[2] - FIND_WITHIN <= s.pos[2] + height
        && s.pos[2] - FIND_WITHIN <= o.pos[2] + other;
    look.iter().any(|&i| {
        let e = &entries[i];
        i != me && matches!(e.state, State::Asked(r) if overlaps(&e.spec, r.height))
    }) || late.iter().any(|l| overlaps(&l.spec, l.pending.height))
}

fn unload(m: &Mod, model: u64) {
    m.call(n::SET_MODEL_AS_NO_LONGER_NEEDED, &Args::new().u64(model));
}

/// Puts a new object exactly where and how its entry says, and keeps the
/// game from tidying it away.
fn settle(m: &Mod, g: Guid, s: &Spec, model_held: bool) {
    m.call(n::SET_ENTITY_AS_MISSION_ENTITY, &Args::new().guid(g).bool(true).bool(true));
    m.call(n::SET_ENTITY_COORDS_NO_OFFSET, &Args::new().guid(g).vector(v3(s.pos)).bool(false).bool(false).bool(false));
    world::set_rotation(m, g, v3(s.rotation));
    m.call(n::FREEZE_ENTITY_POSITION, &Args::new().guid(g).bool(s.frozen));
    m.call(n::SET_ENTITY_COLLISION, &Args::new().guid(g).bool(s.solid).bool(false));
    if model_held { unload(m, s.model); }
}

/// The models map files place, each once.
pub(crate) fn models() -> Vec<u64> {
    with(|p| {
        let mut out: Vec<u64> = p.entries.iter().map(|e| e.spec.model).collect();
        out.sort_unstable();
        out.dedup();
        out
    })
}



fn taken(p: &Placer) -> Vec<Guid> {
    p.live.iter().filter_map(|&i| {
        if let State::Shown(g) = p.entries[i].state { Some(g) } else { None }
    }).chain(p.deletions.iter().map(|d| d.guid)).collect()
}

fn take_found(m: &Mod, p: &mut Placer, i: usize, r: Pending, g: Guid, used_height: bool) {
    let e = &mut p.entries[i];
    settle(m, g, &e.spec, r.model_held);
    e.state = State::Shown(g);
    p.lifecycle.found = p.lifecycle.found.saturating_add(1);
    if used_height { p.lifecycle.height_found = p.lifecycle.height_found.saturating_add(1); }
}

/// Recent requests only: settle before the next 200 ms placement pass. The
/// normal tick owns all new requests, retirements and grid rebuilds.
fn catch_early(m: &Mod, p: &mut Placer, now: Instant) {
    if p.dirty || p.live.is_empty()
        || p.early_at.is_some_and(|at| now.saturating_duration_since(at) < EARLY_EVERY) { return; }
    let len = p.live.len();
    let is_recent = |r: Pending| now.saturating_duration_since(r.since) < EARLY_FOR;
    if !p.live.iter().any(|&i| matches!(p.entries[i].state, State::Asked(r) if is_recent(r))) { return; }
    p.early_at = Some(now);
    let mut occupied = taken(p);
    let mut checked = 0;
    for k in 0..len {
        let at = (p.early_from + k) % len;
        let i = p.live[at];
        let e = &p.entries[i];
        let State::Asked(mut r) = e.state else { continue };
        if !is_recent(r) || leaves(&p.leaving, &e.owner, e.generation) { continue; }
        checked += 1;
        if let Some((g, used_height)) = made(m, &e.spec, &occupied, &mut r) {
            take_found(m, p, i, r, g, used_height);
            occupied.push(g);
        } else {
            p.entries[i].state = State::Asked(r);
        }
        if checked == EARLY_A_FRAME {
            p.early_from = (at + 1) % len;
            break;
        }
    }
}

/// Round-robin cleanup: give each request a final lookup before expiring it.
/// A miss consumes no more admission after its deadline; it is not a delete.
fn reconcile_late(late: &mut VecDeque<Late>, now: Instant, mut matched: impl FnMut(&mut Late) -> bool) -> u64 {
    let mut expired = 0;
    for _ in 0..late.len().min(LATE_A_LOOK) {
        let Some(mut r) = late.pop_front() else { break };
        if matched(&mut r) { continue; }
        if r.pending.expired(now) { expired += 1; }
        else { late.push_back(r); }
    }
    expired
}

/// Looks at the entries every [`LOOK_EVERY`]: makes, finds, keeps and removes.
pub fn tick(m: &Mod, now: Instant) {
    with(|p| {
        if p.looked.is_some_and(|at| now.saturating_duration_since(at) < LOOK_EVERY) {
            catch_early(m, p, now);
            return;
        }
        if p.entries.is_empty() && p.hides.is_empty() && p.leaving.is_empty() && p.late.is_empty() && p.deletions.is_empty() { return; }
        p.looked = Some(now);
        look(m, p, now);
    });
}

fn look(m: &Mod, p: &mut Placer, now: Instant) {
    // Hides: the leaving ones taken back, then the rest kept near the player.
    let me = game::player_ped(m).and_then(|ped| game::coords(m, ped));
    let mut budget = HIDE_A_LOOK;
    let leaving = p.leaving.clone();
    p.hides.retain(|h| {
        if !leaves(&leaving, &h.owner, h.generation) {
            return true;
        }
        if h.made.is_some() {
            if budget == 0 {
                return true;
            }
            budget -= 1;
            unhide(m, &h.spec);
        }
        false
    });
    let count = p.hides.len();
    let mut looked = 0;
    while looked < count && budget > 0 {
        let i = (p.hide_from + looked) % count;
        looked += 1;
        let h = &mut p.hides[i];
        let near = me.is_some_and(|me| dist(h.spec.pos, me) <= h.spec.radius + HIDE_RANGE);
        match hide_step(h.made, near, now) {
            HideStep::Nothing => continue,
            HideStep::Apply => hide(m, &h.spec),
            HideStep::Refresh => {
                unhide(m, &h.spec);
                hide(m, &h.spec);
            }
            HideStep::Withdraw => {
                unhide(m, &h.spec);
                h.made = None;
                budget -= 1;
                continue;
            }
        }
        h.made = Some(now);
        budget -= 1;
    }
    p.hide_from = if count == 0 { 0 } else { (p.hide_from + looked) % count };
    // Retired resources cannot spawn. Their live entities keep their handles
    // until confirmed gone; late arrivals go through the same deletion queue.
    if !p.leaving.is_empty() {
        let before = p.entries.len();
        p.entries.retain_mut(|e| {
            if !leaves(&leaving, &e.owner, e.generation) {
                return true;
            }
            match e.state {
                State::Shown(g) => {
                    begin_delete(&mut p.deletions, g, now);
                    e.state = State::Leaving(g);
                    return true;
                }
                State::Leaving(_) => return true,
                State::Asked(mut pending) => {
                    if pending.model_held { unload(m, e.spec.model); }
                    pending.model_held = false;
                    p.late.push_back(Late { spec: e.spec, pending });
                }
                State::Loading(_) => unload(m, e.spec.model),
                _ => {}
            }
            false
        });
        p.dirty |= p.entries.len() != before;
        p.leaving.retain(|l| {
            let l = std::slice::from_ref(l);
            p.entries.iter().any(|e| leaves(l, &e.owner, e.generation))
                || p.hides.iter().any(|h| leaves(l, &h.owner, h.generation))
        });
    }
    if p.dirty {
        index(p);
    }
    let mut taken = taken(p);
    let expired = reconcile_late(&mut p.late, now, |late| {
        if let Some((g, used_height)) = made(m, &late.spec, &taken, &mut late.pending) {
            taken.push(g);
            begin_delete(&mut p.deletions, g, now);
            p.lifecycle.late_found = p.lifecycle.late_found.saturating_add(1);
            if used_height { p.lifecycle.height_found = p.lifecycle.height_found.saturating_add(1); }
            true
        } else {
            false
        }
    });
    p.lifecycle.lost = p.lifecycle.lost.saturating_add(expired);
    p.lifecycle.late_expired = p.lifecycle.late_expired.saturating_add(expired);
    let gone = drain_deletes(&mut p.deletions, now, |g| world::existence(m, g), |g| world::delete_object(m, g));
    if !gone.is_empty() {
        p.lifecycle.gone = p.lifecycle.gone.saturating_add(gone.len() as u64);
        taken.retain(|g| !gone.contains(g));
        for &i in &p.live {
            remove_confirmed(&mut p.entries[i], &gone);
        }
    }
    let Some(me) = me else {
        p.shown = p.live.iter().filter(|&&i| matches!(p.entries[i].state, State::Shown(_))).count();
        p.waiting_rows = 0;
        return;
    };
    let look = near(p, me);
    let len = look.len();
    let mut checked = 0;
    for k in 0..len {
        let i = look[(p.check_from + k) % len.max(1)];
        let e = &mut p.entries[i];
        let State::Shown(g) = e.state else { continue };
        if !in_reach(dist(e.spec.pos, me), e.spec.distance, true) {
            begin_delete(&mut p.deletions, g, now);
            e.state = State::Leaving(g);
        } else if checked < CHECK_A_LOOK {
            checked += 1;
            if world::existence(m, g) == Some(false) {
                e.state = State::Away;
                p.lifecycle.disappeared = p.lifecycle.disappeared.saturating_add(1);
                taken.retain(|&id| id != g);
            }
        }
    }
    p.check_from = (p.check_from + CHECK_A_LOOK) % len.max(1);
    // Reconcile dispatched creates before admitting more. Loading a model does
    // not spend a row; a dispatched create reserves one until reconciled.
    let mut pending = p.late.len();
    let mut probes = 0;
    let start = p.active_from;
    for k in 0..len {
        let at = (start + k) % len;
        let i = look[at];
        let e = &mut p.entries[i];
        match e.state {
            State::Asked(mut r) => {
                let wanted = in_reach(dist(e.spec.pos, me), e.spec.distance, true);
                let probed = probes < ACTIVE_A_LOOK;
                if probed {
                    probes += 1;
                    p.active_from = (at + 1) % len;
                    if let Some((g, used_height)) = made(m, &e.spec, &taken, &mut r) {
                        taken.push(g);
                        if wanted {
                            // If the player returned before we got a handle,
                            // this is still the original object, not a retry.
                            take_found(m, p, i, r, g, used_height);
                        } else {
                            if r.model_held { unload(m, e.spec.model); }
                            begin_delete(&mut p.deletions, g, now);
                            e.state = State::Leaving(g);
                            p.lifecycle.late_found = p.lifecycle.late_found.saturating_add(1);
                            if used_height { p.lifecycle.height_found = p.lifecycle.height_found.saturating_add(1); }
                        }
                        continue;
                    }
                }
                if probed && r.expired(now) {
                    if r.model_held { unload(m, e.spec.model); }
                    e.state = State::Lost;
                    p.lifecycle.lost = p.lifecycle.lost.saturating_add(1);
                } else {
                    pending += 1;
                    if r.model_held && (!wanted || now.saturating_duration_since(r.since) >= MAKE_FOR) {
                        unload(m, e.spec.model);
                        r.model_held = false;
                    }
                    e.state = State::Asked(r);
                }
            }
            State::Loading(_) if !in_reach(dist(e.spec.pos, me), e.spec.distance, false) => {
                unload(m, e.spec.model);
                e.state = State::Away;
            }
            State::Wait(until) if now >= until => e.state = State::Away,
            _ => {}
        }
    }
    p.shown = look.iter().filter(|&&i| matches!(p.entries[i].state, State::Shown(_))).count();
    let occupied = p.shown + p.deletions.len();
    let wanted: Vec<(usize, f32)> = look.iter().map(|&i| (i, &p.entries[i]))
        .filter(|(_, e)| matches!(e.state, State::Away | State::Loading(_)) && !leaves(&leaving, &e.owner, e.generation))
        .map(|(i, e)| (i, dist(e.spec.pos, me)))
        .filter(|&(i, d)| in_reach(d, p.entries[i].spec.distance, false))
        .filter(|&(i, _)| {
            #[cfg(windows)]
            {
                let e = &p.entries[i];
                !crate::own_models::placement_key_pending(&e.owner, e.spec.model)
            }
            #[cfg(not(windows))]
            { let _ = i; true }
        })
        .collect();
    let room = if wanted.is_empty() { 0 } else { row_room(tracker_count(), occupied, pending) };
    let mut candidates = wanted.len();
    let mut work = ASK_A_LOOK.min(room);
    for i in pick(wanted, if room > 0 { CANDIDATES_A_LOOK } else { 0 }, CANDIDATES_A_LOOK) {
        if work == 0 {
            break;
        }
        let spec = p.entries[i].spec;
        if crowded(p, &look, i, FIND_WITHIN) { continue; }
        work -= 1;
        if p.entries[i].state == State::Away {
            match (world::model_validity(m, spec.model), object_model(m, spec.model)) {
                (Some(true), Some(true)) => {}
                (Some(false), _) => {
                    m.log(&format!("map objects: [{}] the game has no model {:016x}", p.entries[i].owner, spec.model));
                    p.entries[i].state = State::Refused;
                    candidates -= 1;
                    continue;
                }
                (_, Some(false)) => {
                    m.log(&format!("map objects: [{}] {:016x} is a person's or a car's model, not an object's", p.entries[i].owner, spec.model));
                    p.entries[i].state = State::Refused;
                    candidates -= 1;
                    continue;
                }
                _ => {
                    p.entries[i].state = State::Wait(now + RETRY_AFTER);
                    candidates -= 1;
                    continue;
                }
            }
            p.entries[i].state = State::Loading(now);
        }
        let State::Loading(since) = p.entries[i].state else { unreachable!() };
        if !world::load_model(m, spec.model) {
            if now.saturating_duration_since(since) > LOAD_FOR {
                m.log(&format!("map objects: [{}] {:016x} not loaded in {} s", p.entries[i].owner, spec.model, LOAD_FOR.as_secs()));
                unload(m, spec.model);
                p.entries[i].state = State::Wait(now + RETRY_AFTER);
                candidates -= 1;
            }
            continue;
        }
        if !prepare_model(m, &spec) {
            unload(m, spec.model);
            p.entries[i].state = State::Wait(now + RETRY_AFTER);
            candidates -= 1;
            continue;
        }
        let Some(height) = model_height(m, spec.model) else {
            // Do not publish an object without a meaningful match envelope.
            unload(m, spec.model);
            p.entries[i].state = State::Wait(now + RETRY_AFTER);
            candidates -= 1;
            continue;
        };
        if crowded(p, &look, i, height) || !site_empty(m, &spec, &taken, &p.deletions, height) {
            unload(m, spec.model);
            p.entries[i].state = State::Wait(now + RETRY_AFTER);
            candidates -= 1;
            continue;
        }
        match ask(m, &spec, || row_room(tracker_count(), occupied, pending) != 0) {
            CreateResult::Deferred => break,
            CreateResult::Dispatched => {
                p.lifecycle.sent = p.lifecycle.sent.saturating_add(1);
                pending += 1;
                p.entries[i].state = State::Asked(Pending { since: now, model_held: true, height, offset: 0 });
            }
            CreateResult::Uncertain => {
                p.lifecycle.uncertain = p.lifecycle.uncertain.saturating_add(1);
                pending += 1;
                p.entries[i].state = State::Asked(Pending { since: now, model_held: true, height, offset: 0 });
            }
        }
        candidates -= 1;
    }
    p.waiting_rows = if candidates == 0 { 0 } else {
        candidates.saturating_sub(row_room(tracker_count(), occupied, pending))
    };
    // In play from now on: only entries this look went through can have come into play.
    p.live = look.into_iter().filter(|&i| in_play(p.entries[i].state)).collect();
}

/// What `mod sixm maps` shows: entries and objects in the game, by resource.
pub fn status() -> String {
    with(|p| {
        // entries, shown, loading, asked, waiting, refused, hides, leaving, lost
        let mut by: std::collections::BTreeMap<&str, [usize; 9]> = Default::default();
        for h in &p.hides {
            by.entry(h.owner.as_str()).or_default()[6] += usize::from(h.made.is_some());
        }
        for e in &p.entries {
            let c = by.entry(e.owner.as_str()).or_default();
            c[0] += 1;
            c[match e.state {
                State::Shown(_) => 1,
                State::Leaving(_) => 7,
                State::Loading(_) => 2,
                State::Asked(_) => 3,
                State::Wait(_) => 4,
                State::Refused => 5,
                State::Lost => 8,
                State::Away => continue,
            }] += 1;
        }
        if by.is_empty() {
            return "map objects: none".to_owned();
        }
        by.iter()
            .map(|(o, c)| {
                format!("map objects: [{o}] {} entries, {} in the game, {} loading, {} asked for, {} waiting, {} refused, {} leaving, {} lost; {} hides in the game", c[0], c[1], c[2], c[3], c[4], c[5], c[7], c[8], c[6])
            })
            .collect::<Vec<_>>()
            .join("\n")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: &str = r#"{"version":1,"objects":[{"model":"0x29d36e3922988b3d","pos":[10,20,30],"rotation":[0,0,90],"solid":true,"frozen":true,"distance":150}],"hide":[{"model":"0x2222222222222222","pos":[1,2,3],"radius":1}]}"#;

    #[test]
    fn a_map_file_is_read_as_the_server_checks_it() {
        let (objects, hides) = parse(ONE).unwrap();
        assert_eq!(objects, vec![Spec { model: 0x29d3_6e39_2298_8b3d, pos: [10.0, 20.0, 30.0], rotation: [0.0, 0.0, 90.0], solid: true, frozen: true, distance: 150.0 }]);
        assert_eq!(hides, vec![HideSpec { model: 0x2222_2222_2222_2222, pos: [1.0, 2.0, 3.0], radius: 1.0 }]);
        assert_eq!(parse(r#"{"version":1,"hide":[]}"#), Some((vec![], vec![])));
        assert_eq!(parse(r#"{"version":1}"#), Some((vec![], vec![])));
        for bad in [
            ONE.replace("\"version\":1", "\"version\":2"),
            ONE.replace("0x29d36e3922988b3d", "0x29d36e39"),
            ONE.replace("0x29d36e3922988b3d", "0x0000000000000000"),
            ONE.replace("[10,20,30]", "[10,20]"),
            ONE.replace("[10,20,30]", "[10,20,300000]"),
            ONE.replace("[0,0,90]", "[0,0,400]"),
            ONE.replace("\"distance\":150", "\"distance\":0.5"),
            ONE.replace("\"solid\":true", "\"solid\":1"),
            ONE.replace("\"radius\":1", "\"radius\":30"),
            ONE.replace("\"radius\":1", "\"radius\":0.05"),
            ONE.replace("0x2222222222222222", "2222222222222222"),
            ONE.replace("\"hide\":[", "\"hide\":{\"x\":[").replace("}]}", "}]}}"),
            "not json".to_owned(),
        ] {
            assert_eq!(parse(&bad), None, "{bad}");
        }
    }

    #[test]
    fn the_nearest_wanted_are_asked_for_within_room_and_budget() {
        let wanted = vec![(0, 50.0), (1, 5.0), (2, 20.0), (3, 1.0)];
        assert_eq!(pick(wanted.clone(), 10, 2), vec![3, 1]);
        assert_eq!(pick(wanted.clone(), 1, 4), vec![3]);
        assert!(pick(wanted, 0, 4).is_empty());
    }

    #[test]
    fn tracker_reserve_and_in_flight_creates_gate_nearest_first() {
        let sample = |used, size, free_empty| Some(TrackerCount { used, size, free_empty });
        let wanted = vec![(0, 40.0), (3, 10.0), (2, 10.0)];
        let room = row_room(sample(297, 400, false), 90, 1);
        assert_eq!(pick(wanted.clone(), room, 4), vec![2, 3]);
        assert!(pick(wanted, row_room(sample(299, 400, false), 90, 1), 4).is_empty());
        assert_eq!(row_room(sample(301, 400, false), 90, 0), 0);
        assert_eq!(row_room(sample(191, 256, false), 0, 0), 1);
        assert_eq!(row_room(sample(63, 128, false), 0, 0), 1);
        assert_eq!(row_room(sample(0, 63, false), 0, 0), 0);
        assert_eq!(row_room(sample(0, 400, true), 0, 0), 0);
    }

    #[test]
    fn missing_tracker_counts_live_leaving_and_in_flight_against_fixed_budget() {
        assert_eq!(row_room(None, 0, 0), FALLBACK_MAX);
        assert_eq!(row_room(None, 126, 1), 1);
        assert_eq!(row_room(None, 126, 2), 0);
        assert_eq!(row_room(None, 125, 2), 1);
    }

    #[test]
    fn leaving_stays_owned_until_existence_is_confirmed_false() {
        let t = Instant::now();
        let g = Guid { low: 7, high: 1 };
        let spec = Spec {model:1, pos:[0.0;3], rotation:[0.0;3], solid:true, frozen:true, distance:10.0};
        let mut e = Entry { owner: "map".into(), generation: 1, spec, state: State::Leaving(g) };
        let mut q = VecDeque::new();
        begin_delete(&mut q, g, t);
        let mut calls = 0;
        let gone = drain_deletes(&mut q, t, |_| Some(true), |_| calls += 1);
        remove_confirmed(&mut e, &gone);
        assert_eq!(calls, 1);
        assert_eq!(e.state, State::Leaving(g));
        let gone = drain_deletes(&mut q, t + DELETE_RETRY, |_| None, |_| panic!("unknown handle"));
        remove_confirmed(&mut e, &gone);
        assert_eq!(e.state, State::Leaving(g));
        let gone = drain_deletes(&mut q, t + DELETE_RETRY, |_| Some(true), |_| calls += 1);
        remove_confirmed(&mut e, &gone);
        assert_eq!(calls, 2);
        assert_eq!(e.state, State::Leaving(g));
        let gone = drain_deletes(&mut q, t + DELETE_RETRY, |_| Some(false), |_| panic!("already gone"));
        remove_confirmed(&mut e, &gone);
        assert_eq!(e.state, State::Away);
        assert!(q.is_empty());
    }

    #[test]
    fn final_unload_dispatches_each_handle_without_a_following_tick() {
        use world::ObjectDeleteRequest::*;
        let now = Instant::now();
        let g = |low| Guid { low, high: 1 };
        let spec = Spec { model: 1, pos: [0.0; 3], rotation: [0.0; 3], solid: true, frozen: true, distance: 10.0 };
        let entry = |state| Entry { owner: "map".into(), generation: 1, spec, state };
        let mut entries: Vec<_> = (1..=21).map(|i| entry(State::Shown(g(i)))).collect();
        entries.extend([entry(State::Leaving(g(22))), entry(State::Asked(Pending { since: now, model_held: true, height: 2.0, offset: 0 }))]);
        let mut pending = VecDeque::new();
        for guid in [g(22), g(23), g(1), Guid::NONE] { begin_delete(&mut pending, guid, now); }
        let mut requested = Vec::new();
        let out = dispatch_final_deletes(&entries, pending, |g| {
            requested.push(g.low);
            match g.low {
                22 => AwaitingPrior,
                23 => NoReply,
                _ => Sent,
            }
        });
        assert!(requested.len() > DELETE_ASKS_A_LOOK);
        assert_eq!(requested, (1..=23).collect::<Vec<_>>());
        assert_eq!(out, FinalDeletes { unconfirmed: 23, sent: 21, awaiting_prior: 1, no_reply: 1 });
    }

    #[test]
    fn cleanup_bounds_checks_and_calls_without_discarding_retries() {
        let t = Instant::now();
        let mut q = VecDeque::new();
        for low in 1..=64 {
            begin_delete(&mut q, Guid { low, high: 1 }, t);
        }
        let mut checked = Vec::new();
        let mut calls = Vec::new();
        drain_deletes(&mut q, t, |g| { checked.push(g.low); Some(true) }, |g| calls.push(g.low));
        assert_eq!(checked.len(), DELETE_CHECKS_A_LOOK);
        assert_eq!(calls.len(), DELETE_ASKS_A_LOOK);
        checked.clear();
        calls.clear();
        drain_deletes(&mut q, t, |g| { checked.push(g.low); Some(true) }, |g| calls.push(g.low));
        assert_eq!(checked[0], 33);
        assert_eq!(calls[0], 33);
        calls.clear();
        drain_deletes(&mut q, t + Duration::from_secs(1), |_| Some(true), |g| calls.push(g.low));
        assert!(!calls.contains(&1));
        assert_eq!(q.len(), 64);
    }

    #[test]
    fn a_tall_model_matches_its_lifted_origin_without_widening_xy() {
        let s = Spec { model: 1, pos: [10.0, 20.0, 40.0], rotation: [0.0;3], solid: true, frozen: true, distance: 150.0 };
        let height = height_from_bounds(-2.2, 2.8).unwrap();
        let lifted = Vector3::new(10.0, 20., 42.2);
        assert!(dist(s.pos, lifted) > FIND_WITHIN, "would be rejected by the old sphere");
        assert!(in_column(&s, lifted, height));
        let (center, radius) = column_query(&s, height);
        assert!(dist([center.x, center.y, center.z], lifted) <= radius, "the native search can reach it");
        assert!(!in_column(&s, Vector3::new(12.1, 20., 42.2), height));
        assert!(!in_column(&s, Vector3::new(10., 20., 45.1), height));
        assert_eq!(height_from_bounds(f32::NAN, 5.), None);
        assert_eq!(height_from_bounds(5., 2.), None);
    }

    #[test]
    fn stopped_pending_create_gets_one_final_probe_then_releases_admission() {
        let now = Instant::now();
        let spec = Spec { model: 4, pos: [0.0;3], rotation: [0.0;3], solid: true, frozen: true, distance: 150.0 };
        let pending = Pending { since: now, model_held: false, height: 5.0, offset: 0 };
        let entry = Entry { owner: "map".into(), generation: 1, spec, state: State::Away };
        let mut late = VecDeque::from([Late { spec, pending }]);
        assert_eq!(reconcile_late(&mut late, now + MAKE_FOR, |_| false), 0);
        assert!(crowded_in(std::slice::from_ref(&entry), &[0], &late, 0, 2.0));
        let mut deleted = 0;
        assert_eq!(reconcile_late(&mut late, now + LOST_AFTER, |_| { deleted += 1; true }), 0);
        assert_eq!(deleted, 1);
        late.push_back(Late { spec, pending });
        assert_eq!(reconcile_late(&mut late, now + LOST_AFTER, |_| false), 1);
        assert!(late.is_empty());
        assert!(!crowded_in(&[entry], &[0], &late, 0, 2.0));
        assert_eq!(row_room(None, FALLBACK_MAX - 1, late.len()), 1);
        assert!(!in_play(State::Lost));
    }

    #[test]
    fn rotating_probes_find_a_lifted_object_behind_a_shown_neighbour() {
        let spec = Spec { model: 4, pos: [0., 0., 40.], rotation: [0.;3], solid: true, frozen: true, distance: 150. };
        let mut pending = Pending { since: Instant::now(), model_held: false, height: 4.4, offset: 0 };
        let taken = Guid { low: 1, high: 0 };
        let raised = Guid { low: 2, high: 0 };
        let mut probes = Vec::new();
        let objects = [(taken, Vector3::new(0.5, 0., 41.0)), (raised, Vector3::new(0., 0., 42.2))];
        let pick = |at: Vector3, radius: f32| {
            objects.iter().map(|&(g, v)| (g, dist([at.x, at.y, at.z], v)))
                .filter(|&(_, d)| d <= radius).min_by(|a,b| a.1.total_cmp(&b.1))
                .map_or(Guid::NONE, |(g, _)| g)
        };
        assert_eq!(pick(v3(spec.pos), FIND_WITHIN), taken);
        let (center, radius) = column_query(&spec, pending.height);
        assert_eq!(pick(center, radius), taken);
        let found = probe_column(&spec, &mut pending,
            |at,r| { probes.push(at); Some(pick(at,r)) },
            |g| (g == raised).then_some((g,true)));
        assert_eq!(found, Some((raised,true)));
        assert!(probes.len() <= 2 + usize::from(OFFSET_PROBES));
    }

    #[test]
    fn a_shown_object_stays_a_little_beyond_its_distance() {
        assert!(in_reach(100.0, 100.0, false));
        assert!(!in_reach(101.0, 100.0, false));
        assert!(in_reach(120.0, 100.0, true));
        assert!(!in_reach(100.0 + KEEP_BEYOND + 1.0, 100.0, true));
    }

    #[test]
    fn a_hide_is_kept_fresh_near_the_player_and_taken_back_beyond() {
        let t = Instant::now();
        let later = t + HIDE_REFRESH;
        assert_eq!(hide_step(None, true, t), HideStep::Apply);
        assert_eq!(hide_step(None, false, t), HideStep::Nothing);
        assert_eq!(hide_step(Some(t), true, t + Duration::from_millis(500)), HideStep::Nothing);
        assert_eq!(hide_step(Some(t), true, later), HideStep::Refresh);
        assert_eq!(hide_step(Some(t), false, t), HideStep::Withdraw);
    }

    #[test]
    fn stacked_probes_advance_past_both_taken_layers() {
        let spec = Spec { model: 4, pos: [0., 0., 40.], rotation: [0.;3], solid: true, frozen: true, distance: 150. };
        let mut pending = Pending { since: Instant::now(), model_held: false, height: 12.0, offset: 0 };
        let objects: [(u64, f32); 4] = [(1, 41.0), (2, 45.0), (3, 50.0), (4, 49.0)];
        let query = |at: Vector3, radius: f32| {
            objects.iter().filter(|&&(_, z)| (z - at.z).abs() <= radius)
                .min_by(|a,b| (a.1 - at.z).abs().total_cmp(&(b.1 - at.z).abs()))
                .map(|&(low, _)| Guid { low, high: 0 }).or(Some(Guid::NONE))
        };
        let accept = |g: Guid| (g.low == 4).then_some((g, true));
        let mut found = None;
        let mut looks = 0;
        while found.is_none() && looks < 13 {
            found = probe_column(&spec, &mut pending, query, accept);
            looks += 1;
        }
        assert_eq!(found, Some((Guid { low: 4, high: 0 }, true)));
        assert!(looks > 1, "resume the bounded probe sequence across looks");
    }

    #[test]
    fn a_restart_replaces_and_a_stop_removes_only_what_was_there() {
        let spec = Spec { model: 1, pos: [0.0; 3], rotation: [0.0; 3], solid: true, frozen: true, distance: 10.0 };
        let entry = |owner: &str, generation| Entry { owner: owner.into(), generation, spec, state: State::Away };
        let mut p = Placer { entries: vec![entry("a", 1), entry("a", 2), entry("b", 1)], ..Default::default() };
        // Stopped: what "a" has now goes.
        retire(&mut p, "a");
        assert!(leaves(&p.leaving, "a", 1) && leaves(&p.leaving, "a", 2) && !leaves(&p.leaving, "b", 1));
        // Stopped again, then started again before the sweep (as load does: retire, then the
        // new start): the new start stays, and nothing is listed twice.
        retire(&mut p, "a");
        p.entries.push(entry("a", 3));
        assert!(!leaves(&p.leaving, "a", 3));
        assert_eq!(p.leaving.len(), 2, "{:?}", p.leaving);
    }

    #[test]
    fn neighbours_of_one_model_go_in_turn() {
        let now = Instant::now();
        let spec = |x: f32, model: u64| Spec { model, pos: [x, 0.0, 0.0], rotation: [0.0; 3], solid: true, frozen: true, distance: 100.0 };
        let entry = |x: f32, model: u64, state: State| Entry { owner: "r".into(), generation: 1, spec: spec(x, model), state };
        // Two loading side by side: whichever is nearest can dispatch first.
        let e = vec![entry(0.0, 7, State::Loading(now)), entry(1.0, 7, State::Loading(now))];
        assert!(!crowded_in(&e, &(0..e.len()).collect::<Vec<_>>(), &VecDeque::new(), 0, 2.0));
        assert!(!crowded_in(&e, &(0..e.len()).collect::<Vec<_>>(), &VecDeque::new(), 1, 2.0));
        // An asked one holds back every neighbour; another model or a far one doesn't.
        let e = vec![entry(0.0, 7, State::Away), entry(1.0, 7, State::Asked(Pending { since: now, model_held: true, height: 2.0, offset: 0 })), entry(1.0, 8, State::Away), entry(9.0, 7, State::Away)];
        assert!(crowded_in(&e, &(0..e.len()).collect::<Vec<_>>(), &VecDeque::new(), 0, 2.0));
        assert!(!crowded_in(&e, &(0..e.len()).collect::<Vec<_>>(), &VecDeque::new(), 2, 2.0));
        assert!(!crowded_in(&e, &(0..e.len()).collect::<Vec<_>>(), &VecDeque::new(), 3, 2.0));
        // A given-up request may still bring its object: it holds back too.
        let e = vec![entry(0.0, 7, State::Away)];
        assert!(crowded_in(&e, &(0..e.len()).collect::<Vec<_>>(), &VecDeque::from([Late { spec: spec(0.5, 7), pending: Pending { since: now, model_held: false, height: 2.0, offset: 0 } }]), 0, 2.0));
        assert!(!crowded_in(&e, &(0..e.len()).collect::<Vec<_>>(), &VecDeque::from([Late { spec: spec(0.5, 8), pending: Pending { since: now, model_held: false, height: 2.0, offset: 0 } }]), 0, 2.0));
    }

    #[test]
    fn a_look_goes_through_near_entries_and_those_in_play_only() {
        let at = |x: f32, y: f32| Spec { model: 1, pos: [x, y, 0.0], rotation: [0.0; 3], solid: true, frozen: true, distance: 150.0 };
        let mut p = Placer::default();
        // A 100 km line of entries 50 m apart: 2001 of them.
        for k in 0..=2000 {
            p.entries.push(Entry { owner: "a".into(), generation: 1, spec: at(k as f32 * 50.0, 0.0), state: State::Away });
        }
        // One shown far behind the player: still looked at, to be taken away.
        p.entries[2000].state = State::Shown(Guid::default());
        index(&mut p);
        let look = near(&p, v3([10_000.0, 0.0, 0.0]));
        assert!(look.contains(&2000), "in play");
        assert!(look.contains(&200) && look.contains(&197) && look.contains(&203), "within reach");
        // Nothing within reach is left out, and far entries are not gone through.
        let reach = |i: usize| (p.entries[i].spec.pos[0] - 10_000.0).abs() <= p.reach;
        assert!((0..p.entries.len()).filter(|&i| reach(i)).all(|i| look.contains(&i)));
        assert!(look.len() < 40, "{}", look.len());
        assert!(look.windows(2).all(|w| w[0] < w[1]));
    }
}
