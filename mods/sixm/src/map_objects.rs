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
//! The game makes an object a few frames after it is asked to and says nothing
//! about which one it made: the one found at that place, with that model, that
//! belongs to us and is no other entry's, is the one.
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
/// The most objects asked for in one look (a frame's worth of work).
const ASK_A_LOOK: usize = 4;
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
/// How long an object that turns up for a request given up on is still looked for, to be deleted.
const LATE_FOR: Duration = Duration::from_secs(30);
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
    Asked(Instant),
    Shown(Guid),
    /// The game has no such model: never asked for.
    Refused,
}

struct Entry {
    owner: String,
    /// Which start of its resource it came with.
    generation: u64,
    spec: Spec,
    state: State,
}

#[derive(Default)]
struct Placer {
    entries: Vec<Entry>,
    hides: Vec<Hide>,
    /// The (owner, generation) pairs whose entries and hides go at the next looks.
    leaving: Vec<(String, u64)>,
    /// Requests given up on (timed out, or their entry retired): an object that turns up for one
    /// is deleted, until [`LATE_FOR`].
    late: Vec<(Spec, Instant)>,
    generations: u64,
    looked: Option<Instant>,
    /// Where the existence check goes on from.
    check_from: usize,
    /// Where the hides' look goes on from.
    hide_from: usize,
    /// Entry indices by cell ([`CELL`]), and the farthest any entry is wanted from (m).
    grid: std::collections::HashMap<(i32, i32), Vec<u32>>,
    reach: f32,
    /// Entries in play: asked for, loading, shown or waiting. Every other one is away or refused.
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
    !matches!(s, State::Away | State::Refused)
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

/// The player leaves the server: every object goes and every hide is taken
/// back, now. Requests still open are given up: their models released, and an
/// object that turns up for one later is deleted (the late list outlives this).
pub fn clear(m: &Mod) {
    let now = Instant::now();
    let (shown, hidden, models): (Vec<Guid>, Vec<HideSpec>, Vec<u64>) = with(|p| {
        let g = p.entries.iter().filter_map(|e| if let State::Shown(g) = e.state { Some(g) } else { None }).collect();
        let h = p.hides.iter().filter(|h| h.made.is_some()).map(|h| h.spec).collect();
        let open = p.entries.iter().filter(|e| matches!(e.state, State::Asked(_) | State::Loading(_)));
        let models = open.clone().map(|e| e.spec.model).collect();
        let mut late = std::mem::take(&mut p.late);
        late.extend(open.filter(|e| matches!(e.state, State::Asked(_))).map(|e| (e.spec, now)));
        *p = Placer { late, ..Placer::default() };
        (g, h, models)
    });
    for g in shown {
        world::delete_object(m, g);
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
    wanted.sort_by(|a, b| a.1.total_cmp(&b.1));
    wanted.into_iter().take(room.min(budget)).map(|(i, _)| i).collect()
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
fn ask(m: &Mod, s: &Spec) -> bool {
    // A grown shape's boxes first: an object keeps the box it was made with.
    let grown = crate::own_models::fit_model(m, s.model);
    if crate::own_models::is_keyed(s.model) && !grown {
        m.log(&format!("map objects: {:016x} has no verified keyed shape; placement refused", s.model));
        return false;
    }
    // A stock model placed solid: collision from its own boxes (placed objects have none). A grown
    // one has its shape's already.
    if s.solid && !grown {
        crate::own_models::solid_stock(m, s.model);
    }
    let args = Args::new().u64(s.model).vector(v3(s.pos)).bool(false).bool(false).bool(false).bool(false).bool(false)
        .int(0).u64(0).u64(world::ID_BOX);
    m.call(n::CREATE_OBJECT, &args).is_some()
}

fn closest(m: &Mod, s: &Spec) -> Option<Guid> {
    let args = Args::new().vector(v3(s.pos)).float(FIND_WITHIN).u64(s.model).bool(false).bool(false).bool(false);
    Some(m.call(n::GET_CLOSEST_OBJECT_OF_TYPE, &args)?.guid())
}

/// Where the game has `g`, if it says.
fn at(m: &Mod, g: Guid) -> Option<Vector3> {
    game::coords(m, g)
}

/// Nothing of `s`'s model within [`FIND_WITHIN`] of its place, other than the map's own objects
/// (`taken`) of other entries: only then is an object asked for there, so what turns up
/// afterwards is the one asked for and never another feature's prop. The game's search goes by
/// size as well, so its answer is checked against where the object really is.
fn site_empty(m: &Mod, s: &Spec, taken: &[Guid]) -> bool {
    match closest(m, s) {
        Some(g) if g == Guid::NONE || taken.contains(&g) => true,
        Some(g) => at(m, g).is_some_and(|v| dist(s.pos, v) > FIND_WITHIN),
        None => false,
    }
}

/// The object made for `s`, once the game has it: ours, an object of its model, loose, near its
/// place, and none of `taken`. Asked for only on an empty site (see [`site_empty`]).
fn made(m: &Mod, s: &Spec, taken: &[Guid]) -> Option<Guid> {
    let g = closest(m, s)?;
    if g == Guid::NONE || taken.contains(&g) {
        return None;
    }
    let a = Args::new().guid(g);
    (dist(s.pos, at(m, g)?) <= FIND_WITHIN
        && world::model_of(m, g)? == s.model
        && m.call(n::GET_ENTITY_TYPE, &a)?.int() == 3
        && m.call(n::DOES_ENTITY_BELONG_TO_THIS_SCRIPT, &Args::new().guid(g).bool(false))?.bool()
        && m.call(n::GET_ENTITY_ATTACHED_TO, &a)?.guid() == Guid::NONE)
        .then_some(g)
}

/// An object model, not a person's or a car's. `None`: the game didn't say.
fn object_model(m: &Mod, model: u64) -> Option<bool> {
    let one = Args::new().u64(model);
    Some(!m.call(n::IS_MODEL_A_PED, &one)?.bool() && !m.call(n::IS_MODEL_A_VEHICLE, &one)?.bool())
}

/// Another request of the same model near entry `me` still open (asked, an earlier entry
/// loading, or given up on but maybe still coming): the two could find each other's object.
/// Loading entries only hold back later ones, so neighbours that load together go in turn.
fn crowded(p: &Placer, look: &[usize], me: usize) -> bool {
    crowded_in(&p.entries, look, &p.late, me)
}

/// `look`: the entries to compare with; every open request is among them.
fn crowded_in(entries: &[Entry], look: &[usize], late: &[(Spec, Instant)], me: usize) -> bool {
    let s = &entries[me].spec;
    let near = |o: &Spec| o.model == s.model && dist(o.pos, v3(s.pos)) <= 2.0 * FIND_WITHIN;
    look.iter().any(|&i| {
        let e = &entries[i];
        i != me
            && (matches!(e.state, State::Asked(_)) || (i < me && matches!(e.state, State::Loading(_))))
            && near(&e.spec)
    }) || late.iter().any(|(o, _)| near(o))
}

fn unload(m: &Mod, model: u64) {
    m.call(n::SET_MODEL_AS_NO_LONGER_NEEDED, &Args::new().u64(model));
}

/// Puts a new object exactly where and how its entry says, and keeps the
/// game from tidying it away.
fn settle(m: &Mod, g: Guid, s: &Spec) {
    m.call(n::SET_ENTITY_AS_MISSION_ENTITY, &Args::new().guid(g).bool(true).bool(true));
    m.call(n::SET_ENTITY_COORDS_NO_OFFSET, &Args::new().guid(g).vector(v3(s.pos)).bool(false).bool(false).bool(false));
    world::set_rotation(m, g, v3(s.rotation));
    m.call(n::FREEZE_ENTITY_POSITION, &Args::new().guid(g).bool(s.frozen));
    m.call(n::SET_ENTITY_COLLISION, &Args::new().guid(g).bool(s.solid).bool(false));
    m.call(n::SET_MODEL_AS_NO_LONGER_NEEDED, &Args::new().u64(s.model));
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



/// Looks at the entries every [`LOOK_EVERY`]: makes, finds, keeps and removes.
pub fn tick(m: &Mod, now: Instant) {
    with(|p| {
        if p.looked.is_some_and(|at| now.duration_since(at) < LOOK_EVERY)
            || (p.entries.is_empty() && p.hides.is_empty() && p.leaving.is_empty() && p.late.is_empty())
        {
            return;
        }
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
    // Leaving entries: their objects go, a few a look.
    if !p.leaving.is_empty() {
        let leaving = std::mem::take(&mut p.leaving);
        let mut gone = 0;
        let mut late = Vec::new();
        p.entries.retain(|e| {
            if !leaves(&leaving, &e.owner, e.generation) {
                return true;
            }
            match e.state {
                State::Shown(g) => {
                    if gone >= ASK_A_LOOK * 8 {
                        return true;
                    }
                    gone += 1;
                    world::delete_object(m, g);
                }
                // An object may still turn up for it: it's deleted then.
                State::Asked(_) => {
                    late.push((e.spec, now));
                    unload(m, e.spec.model);
                }
                State::Loading(_) => unload(m, e.spec.model),
                _ => {}
            }
            false
        });
        p.dirty = true;
        p.late.extend(late);
        p.leaving = leaving
            .into_iter()
            .filter(|l| {
                let l = std::slice::from_ref(l);
                p.entries.iter().any(|e| leaves(l, &e.owner, e.generation)) || p.hides.iter().any(|h| leaves(l, &h.owner, h.generation))
            })
            .collect();
    }
    // Objects that turned up for requests given up on: deleted.
    if !p.late.is_empty() {
        let taken: Vec<Guid> = p.entries.iter().filter_map(|e| if let State::Shown(g) = e.state { Some(g) } else { None }).collect();
        p.late.retain(|(spec, since)| {
            if let Some(g) = made(m, spec, &taken) {
                world::delete_object(m, g);
                return false;
            }
            now.duration_since(*since) < LATE_FOR
        });
    }
    let Some(me) = me else { return };
    if p.dirty {
        index(p);
    }
    let look = near(p, me);
    let len = look.len();
    // Shown: still there (a few a look), still wanted.
    let mut checked = 0;
    for k in 0..len {
        let i = look[(p.check_from + k) % len.max(1)];
        let e = &mut p.entries[i];
        let State::Shown(g) = e.state else { continue };
        if !in_reach(dist(e.spec.pos, me), e.spec.distance, true) {
            world::delete_object(m, g);
            e.state = State::Away;
        } else if checked < CHECK_A_LOOK {
            checked += 1;
            if world::existence(m, g) == Some(false) {
                e.state = State::Away;
            }
        }
    }
    p.check_from = (p.check_from + CHECK_A_LOOK) % len.max(1);
    // Asked or loading: found, loaded, or given up for a while. Asks this look, all told: at
    // most ASK_A_LOOK.
    let mut busy = 0;
    let mut asks = 0;
    for &i in &look {
        let spec = p.entries[i].spec;
        match p.entries[i].state {
            State::Asked(at) => {
                let taken: Vec<Guid> = look.iter().map(|&j| &p.entries[j]).filter_map(|e| if let State::Shown(g) = e.state { Some(g) } else { None }).collect();
                if let Some(g) = made(m, &spec, &taken) {
                    settle(m, g, &spec);
                    p.entries[i].state = State::Shown(g);
                } else if now.duration_since(at) > MAKE_FOR {
                    m.log(&format!("map objects: [{}] {:016x} at {:?} not found {} s after asking", p.entries[i].owner, spec.model, spec.pos, MAKE_FOR.as_secs()));
                    p.late.push((spec, now));
                    unload(m, spec.model);
                    p.entries[i].state = State::Wait(now + RETRY_AFTER);
                } else {
                    busy += 1;
                }
            }
            State::Loading(since) => {
                if !in_reach(dist(spec.pos, me), spec.distance, false) {
                    // Gone out of reach while it loaded.
                    unload(m, spec.model);
                    p.entries[i].state = State::Away;
                } else if asks >= ASK_A_LOOK || crowded(p, &look, i) {
                    // Its turn comes at a later look.
                    busy += 1;
                } else if world::load_model(m, spec.model) {
                    let taken: Vec<Guid> = look.iter().map(|&j| &p.entries[j]).filter_map(|e| if let State::Shown(g) = e.state { Some(g) } else { None }).collect();
                    if site_empty(m, &spec, &taken) {
                        asks += 1;
                        if ask(m, &spec) {
                            p.entries[i].state = State::Asked(now);
                            busy += 1;
                        } else {
                            unload(m, spec.model);
                            p.entries[i].state = State::Wait(now + RETRY_AFTER);
                        }
                    } else {
                        unload(m, spec.model);
                        p.entries[i].state = State::Wait(now + RETRY_AFTER);
                    }
                } else if now.duration_since(since) > LOAD_FOR {
                    m.log(&format!("map objects: [{}] {:016x} not loaded in {} s", p.entries[i].owner, spec.model, LOAD_FOR.as_secs()));
                    unload(m, spec.model);
                    p.entries[i].state = State::Wait(now + RETRY_AFTER);
                } else {
                    busy += 1;
                }
            }
            State::Wait(until) if now >= until => p.entries[i].state = State::Away,
            _ => {}
        }
    }
    // Wanted and not in the game: the nearest, within the room left.
    let shown_now = look.iter().filter(|&&i| matches!(p.entries[i].state, State::Shown(_))).count();
    let wanted: Vec<(usize, f32)> = look.iter().map(|&i| (i, &p.entries[i]))
        .filter(|(_, e)| e.state == State::Away)
        .map(|(i, e)| (i, dist(e.spec.pos, me)))
        .filter(|&(i, d)| in_reach(d, p.entries[i].spec.distance, false))
        .collect();
    let room = SHOWN_MAX.saturating_sub(shown_now + busy);
    for i in pick(wanted, room, ASK_A_LOOK.saturating_sub(asks)) {
        let spec = p.entries[i].spec;
        // Only this entry is refused; one the game didn't answer for is tried again later.
        match (world::model_validity(m, spec.model), object_model(m, spec.model)) {
            (Some(true), Some(true)) => {}
            (Some(false), _) => {
                m.log(&format!("map objects: [{}] the game has no model {:016x}", p.entries[i].owner, spec.model));
                p.entries[i].state = State::Refused;
                continue;
            }
            (_, Some(false)) => {
                m.log(&format!("map objects: [{}] {:016x} is a person's or a car's model, not an object's", p.entries[i].owner, spec.model));
                p.entries[i].state = State::Refused;
                continue;
            }
            _ => {
                p.entries[i].state = State::Wait(now + RETRY_AFTER);
                continue;
            }
        }
        // Never beside an open request of the same model, never where something of it stands.
        if crowded(p, &look, i) {
            continue;
        }
        let taken: Vec<Guid> = look.iter().map(|&j| &p.entries[j]).filter_map(|e| if let State::Shown(g) = e.state { Some(g) } else { None }).collect();
        if !site_empty(m, &spec, &taken) {
            p.entries[i].state = State::Wait(now + RETRY_AFTER);
            continue;
        }
        p.entries[i].state = State::Loading(now);
        if world::load_model(m, spec.model) {
            if ask(m, &spec) {
                p.entries[i].state = State::Asked(now);
            } else {
                unload(m, spec.model);
                p.entries[i].state = State::Wait(now + RETRY_AFTER);
            }
        }
    }
    // In play from now on: only entries this look went through can have come into play.
    p.live = look.into_iter().filter(|&i| in_play(p.entries[i].state)).collect();
}

/// What `mod sixm maps` shows: entries and objects in the game, by resource.
pub fn status() -> String {
    with(|p| {
        // entries, shown, loading, asked, waiting, refused
        let mut by: std::collections::BTreeMap<&str, [usize; 7]> = Default::default();
        for h in &p.hides {
            by.entry(h.owner.as_str()).or_default()[6] += usize::from(h.made.is_some());
        }
        for e in &p.entries {
            let c = by.entry(e.owner.as_str()).or_default();
            c[0] += 1;
            c[match e.state {
                State::Shown(_) => 1,
                State::Loading(_) => 2,
                State::Asked(_) => 3,
                State::Wait(_) => 4,
                State::Refused => 5,
                State::Away => continue,
            }] += 1;
        }
        if by.is_empty() {
            return "map objects: none".to_owned();
        }
        by.iter()
            .map(|(o, c)| {
                format!("map objects: [{o}] {} entries, {} in the game, {} loading, {} asked for, {} waiting, {} refused; {} hides in the game", c[0], c[1], c[2], c[3], c[4], c[5], c[6])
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
        // Two loading side by side: the first goes, the second waits for it.
        let e = vec![entry(0.0, 7, State::Loading(now)), entry(1.0, 7, State::Loading(now))];
        assert!(!crowded_in(&e, &(0..e.len()).collect::<Vec<_>>(), &[], 0));
        assert!(crowded_in(&e, &(0..e.len()).collect::<Vec<_>>(), &[], 1));
        // An asked one holds back every neighbour; another model or a far one doesn't.
        let e = vec![entry(0.0, 7, State::Away), entry(1.0, 7, State::Asked(now)), entry(1.0, 8, State::Away), entry(9.0, 7, State::Away)];
        assert!(crowded_in(&e, &(0..e.len()).collect::<Vec<_>>(), &[], 0));
        assert!(!crowded_in(&e, &(0..e.len()).collect::<Vec<_>>(), &[], 2));
        assert!(!crowded_in(&e, &(0..e.len()).collect::<Vec<_>>(), &[], 3));
        // A given-up request may still bring its object: it holds back too.
        let e = vec![entry(0.0, 7, State::Away)];
        assert!(crowded_in(&e, &(0..e.len()).collect::<Vec<_>>(), &[(spec(0.5, 7), now)], 0));
        assert!(!crowded_in(&e, &(0..e.len()).collect::<Vec<_>>(), &[(spec(0.5, 8), now)], 0));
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
