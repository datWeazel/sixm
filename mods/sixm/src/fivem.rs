//! The game's functions a FiveM script may call: ones that only look.
//!
//! The scripts come from a server, so nothing here trusts them. An entity is
//! a plain number to them (as in FiveM), known here by a table: a number this
//! resource was not given is no entity, and an entity is asked after before
//! anything else is asked about it. No address, guid or native hash crosses.
//!
//! The shapes are FiveM's: headings in degrees, 0 for nothing. A model is the
//! low 53 bits of the game's 64-bit hash, what a script's number can hold.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use larp_mod_api::{Args, Guid, Mod, Result4, Vector3, natives as n};
use mlua::{Table, Value};
use sixm_script::{Vm, fivem::Info};

use crate::{pool, puppets};

const MODEL_BITS: u64 = (1 << 53) - 1;
/// Past this many, numbers whose entity is gone are forgotten.
const MANY: usize = 4096;
/// How long a line of sight holds (ms), the game's dearest answer here: up
/// to twice this, each pair its own, so they are not all asked in one frame.
const SIGHT: u64 = 350;
/// How far from the player a script sees entities, as on a FiveM server. The
/// game keeps far more cars than FiveM's game, most of them parked out of sight.
const REACH: f32 = 424.0;
/// The farthest a script's search looks.
const FAR: f32 = 1000.0;

/// FiveM's vehicle classes (`GetVehicleClass`) by the spawn list's headings.
/// The game's own class is not known yet: a model the police also drive
/// counts as theirs, whoever drives this one.
fn classes() -> &'static HashMap<u64, i32> {
    static ALL: OnceLock<HashMap<u64, i32>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut all = HashMap::new();
        for line in include_str!("../../../apps/sixm-server/resources/peds/vehicles.txt").lines() {
            let mut parts = line.split('|');
            let (Some(kind), Some(name), Some(model)) = (parts.next(), parts.next(), parts.next()) else { continue };
            let Ok(model) = u64::from_str_radix(model.trim(), 16) else { continue };
            let name = name.to_ascii_lowercase();
            let class = match kind {
                "Coupes & Sedans" => 1,
                "SUVs & Pickups" => 2,
                "Muscle" => 4,
                "Sports Classics" => 5,
                "Sports" => 6,
                "Super" => 7,
                "Motorcycles & Bicycles" => 8,
                "Off-Road" => 9,
                "Industrial & Utility" => 10,
                "Vans & Buses" => 12,
                "Boats" => 14,
                "Helicopters" => 15,
                "Planes" => 16,
                "Police & Service" if name.contains("taxi") => 17,
                "Police & Service" if name.contains("military") => 19,
                "Police & Service" => 18,
                _ if ["ambulance", "firetruk", "polmav", "riot", "brigade", "coastguard"].iter().any(|s| name.starts_with(s)) => 18,
                _ => 19,
            };
            let kept = all.entry(model).or_insert(class);
            // The police's word goes over a civilian heading.
            if class == 18 {
                *kept = 18;
            }
        }
        all
    })
}

#[derive(Default)]
struct Handles {
    last: u32,
    ids: HashMap<(u64, u64), u32>,
    guids: HashMap<u32, Guid>,
    models: HashMap<u64, u64>,
    sizes: HashMap<u64, [f32; 6]>,
    fuel: HashMap<(u64, u64), f32>,
}

struct Game {
    m: Mod,
    handles: RefCell<Handles>,
    /// What the game answered, by function and arguments. FiveM's scripts ask
    /// the same thing over and over: a radar, thousands of times a sweep.
    said: RefCell<HashMap<(u64, [u64; 6]), Said>>,
    blips: RefCell<BlipHandles>,
}

#[derive(Clone, Copy)]
struct Said {
    answer: Option<Result4>,
    frame: u64,
    at: Instant,
}

/// The game's frame, as the scripts see it: nothing moves within one.
static FRAME: AtomicU64 = AtomicU64::new(0);
/// Asked of the game, answered from memory, and the nanoseconds it took.
static ASKED: AtomicU64 = AtomicU64::new(0);
static REMEMBERED: AtomicU64 = AtomicU64::new(0);
static SPENT: AtomicU64 = AtomicU64::new(0);

/// A new frame: what the game answered may have changed.
pub fn new_frame() {
    FRAME.fetch_add(1, Relaxed);
}

/// What the scripts asked of the game since the last report.
pub fn report() -> String {
    let (asked, kept, ns) = (ASKED.swap(0, Relaxed), REMEMBERED.swap(0, Relaxed), SPENT.swap(0, Relaxed));
    format!("FiveM scripts asked the game {asked} times ({:.1} us each), {kept} more from memory", ns as f64 / 1000.0 / asked.max(1) as f64)
}

impl Game {
    /// What the game says, once a frame for the same question.
    fn ask(&self, native: u64, args: &Args) -> Option<Result4> {
        let mut key = (native, [0u64; 6]);
        let slots = args.slots();
        if slots.len() > key.1.len() {
            return self.m.call(native, args);
        }
        key.1[..slots.len()].copy_from_slice(slots);
        let frame = FRAME.load(Relaxed);
        if let Some(s) = self.said.borrow().get(&key) {
            let holds = match native {
                // What a thing is never changes.
                n::IS_ENTITY_A_VEHICLE | n::IS_ENTITY_A_PED | n::IS_ENTITY_AN_OBJECT | n::GET_ENTITY_MODEL => true,
                n::HAS_ENTITY_CLEAR_LOS_TO_ENTITY => s.at.elapsed() < Duration::from_millis(SIGHT + (key.1[2] >> 4) % SIGHT),
                _ => s.frame == frame,
            };
            if holds {
                REMEMBERED.fetch_add(1, Relaxed);
                return s.answer;
            }
        }
        let at = Instant::now();
        let answer = self.m.call(native, args);
        ASKED.fetch_add(1, Relaxed);
        SPENT.fetch_add(at.elapsed().as_nanos() as u64, Relaxed);
        let mut said = self.said.borrow_mut();
        if said.len() >= 1 << 14 {
            said.clear();
        }
        said.insert(key, Said { answer, frame, at });
        answer
    }

    fn of(&self, native: u64, g: Guid) -> Option<Result4> {
        self.ask(native, &Args::new().guid(g))
    }

    fn exists(&self, g: Guid) -> bool {
        g.is_some() && self.is(n::DOES_ENTITY_EXIST, g)
    }

    fn coords(&self, g: Guid) -> Option<Vector3> {
        self.ask(n::GET_ENTITY_COORDS, &Args::new().guid(g).bool(true)).map(|r| r.vector())
    }

    /// Pitch, roll and yaw in degrees.
    fn rotation(&self, g: Guid) -> Option<Vector3> {
        let r = self.ask(n::GET_ENTITY_ROTATION, &Args::new().guid(g).int(2))?.vector();
        Some(degrees(r))
    }

    /// A camera's rotation (pitch, roll, yaw) in degrees, by the native `rot`.
    fn camera_rotation(&self, rot: u64) -> Option<Vector3> {
        Some(degrees(self.ask(rot, &Args::new().int(2))?.vector()))
    }

    fn rides(&self, ped: Guid) -> bool {
        self.ask(n::IS_PED_IN_ANY_VEHICLE, &Args::new().guid(ped).bool(false).bool(false).bool(false)).is_some_and(|r| r.bool())
    }

    fn passenger_seats(&self, vehicle: Guid) -> i32 {
        self.of(n::GET_VEHICLE_MAX_NUMBER_OF_PASSENGERS, vehicle).map_or(0, |r| r.int()).clamp(0, crate::world::MAX_PASSENGERS)
    }

    /// Who sits in `seat` (-1 the driver's), if the vehicle has it.
    fn in_seat(&self, vehicle: Guid, seat: i32) -> Option<Guid> {
        if seat < -1 || seat >= self.passenger_seats(vehicle) {
            return None;
        }
        self.ask(n::GET_PED_IN_VEHICLE_SEAT, &Args::new().guid(vehicle).int(seat)).map(|r| r.guid()).filter(|g| g.is_some())
    }

    /// The number for an entity: the same one while it lives.
    fn number(&self, g: Option<Guid>) -> u32 {
        let Some(g) = g.filter(|g| g.is_some()) else { return 0 };
        let mut h = self.handles.borrow_mut();
        if let Some(id) = h.ids.get(&(g.low, g.high)) {
            return *id;
        }
        if h.guids.len() >= MANY {
            let gone: Vec<(u32, Guid)> = h.guids.iter().filter(|(_, g)| !self.exists(**g)).map(|(i, g)| (*i, *g)).collect();
            for (i, g) in gone {
                h.guids.remove(&i);
                h.ids.remove(&(g.low, g.high));
                h.fuel.remove(&(g.low, g.high));
            }
            if h.guids.len() >= MANY {
                return 0;
            }
        }
        // 0 is nothing, and small numbers are left to seats and players.
        h.last = h.last.wrapping_add(1) & 0x00FF_FFFF;
        let id = 0x0001_0000 + h.last;
        h.ids.insert((g.low, g.high), id);
        h.guids.insert(id, g);
        id
    }

    /// The entity a script means, if it is one and still there.
    fn entity(&self, v: &Value) -> Option<Guid> {
        let id = number(v)?;
        if id.fract() != 0.0 || !(1.0..=f64::from(u32::MAX)).contains(&id) {
            return None;
        }
        let g = *self.handles.borrow().guids.get(&(id as u32))?;
        self.exists(g).then_some(g)
    }

    fn vehicle(&self, v: &Value) -> Option<Guid> {
        self.entity(v).filter(|g| self.is(n::IS_ENTITY_A_VEHICLE, *g))
    }

    fn ped(&self, v: &Value) -> Option<Guid> {
        self.entity(v).filter(|g| self.is(n::IS_ENTITY_A_PED, *g))
    }

    fn is(&self, native: u64, g: Guid) -> bool {
        self.of(native, g).is_some_and(|r| r.bool())
    }

    fn model_of(&self, g: Guid) -> f64 {
        let Some(r) = self.of(n::GET_ENTITY_MODEL, g) else { return 0.0 };
        let full = r.0[0];
        self.handles.borrow_mut().models.insert(full & MODEL_BITS, full);
        (full & MODEL_BITS) as f64
    }

    /// A model a script has from [`Game::model_of`]: no other is asked about.
    fn model(&self, v: &Value) -> Option<u64> {
        let v = number(v)?;
        if v.fract() != 0.0 || !(1.0..=MODEL_BITS as f64).contains(&v) {
            return None;
        }
        self.handles.borrow().models.get(&(v as u64)).copied()
    }

    /// Two corners of a model, from its own middle.
    fn size(&self, model: u64) -> [f32; 6] {
        if let Some(s) = self.handles.borrow().sizes.get(&model) {
            return *s;
        }
        // Room for a vector in any of the ways the game stores one.
        let (mut min, mut max) = ([0f32; 8], [0f32; 8]);
        let args = Args::new().u64(model).ptr(min.as_mut_ptr()).ptr(max.as_mut_ptr());
        if self.m.call(n::GET_MODEL_DIMENSIONS, &args).is_none() {
            return [0.0; 6];
        }
        let s = [min[0], min[1], min[2], max[0], max[1], max[2]];
        if !s.iter().all(|v| v.is_finite() && v.abs() < 1000.0) {
            return [0.0; 6];
        }
        self.handles.borrow_mut().sizes.insert(model, s);
        s
    }

    fn all(&self, of: Option<Vec<Guid>>) -> Vec<u32> {
        let Some(here) = self.me().and_then(|p| self.coords(p)) else { return Vec::new() };
        let near = |g: &Guid| self.coords(*g).is_some_and(|at| at.distance(here) <= REACH);
        of.unwrap_or_default().into_iter().filter(near).map(|g| self.number(Some(g))).filter(|i| *i != 0).collect()
    }

    fn me(&self) -> Option<Guid> {
        self.ask(n::PLAYER_PED_ID, &Args::new()).map(|r| r.guid()).filter(|g| g.is_some())
    }

    /// The player whose ped `g` is.
    fn player_of(&self, g: Guid, me: Option<u32>) -> Option<u32> {
        if self.me().is_some_and(|p| same(p, g)) {
            return me;
        }
        puppets::plate_guids().into_iter().find(|(_, p)| same(*p, g)).map(|(id, _)| id)
    }

    fn sees(&self, a: Guid, b: Guid, flags: i32) -> bool {
        self.ask(n::HAS_ENTITY_CLEAR_LOS_TO_ENTITY, &Args::new().guid(a).guid(b).int(flags).int(0)).is_some_and(|r| r.bool())
    }
}

fn same(a: Guid, b: Guid) -> bool {
    a.low == b.low && a.high == b.high
}

/// The object ID of the shared car this game has bound to `v`, or 0.
fn net_id(v: Option<Guid>) -> u32 {
    v.and_then(crate::objects::object_id_for_vehicle)
        .unwrap_or(0)
}

/// The car this game has bound to the shared object a script named, if any.
fn net_vehicle(id: &Value) -> Option<Guid> {
    let id = number(id)?;
    if id.fract() != 0.0 || !(1.0..f64::from(u32::MAX)).contains(&id) {
        return None;
    }
    crate::objects::seat_vehicle(id as u32)
}

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Integer(i) => Some(*i as f64),
        Value::Number(x) if x.is_finite() => Some(*x),
        _ => None,
    }
}

/// A rotation the game gives in radians, in degrees.
fn degrees(r: Vector3) -> Vector3 {
    Vector3::new(r.x.to_degrees(), r.y.to_degrees(), r.z.to_degrees())
}

type Three = (f32, f32, f32);
fn three(v: Option<Vector3>) -> Three {
    v.map_or((0.0, 0.0, 0.0), |v| (v.x, v.y, v.z))
}

/// How far `p` is from the way from `a` to `b`, and how far along it (m).
fn beside(a: Vector3, b: Vector3, p: Vector3) -> (f32, f32) {
    let (d, w) = ([b.x - a.x, b.y - a.y, b.z - a.z], [p.x - a.x, p.y - a.y, p.z - a.z]);
    let len2 = d.iter().map(|x| x * x).sum::<f32>();
    let t = if len2 > 0.0 { (d.iter().zip(w).map(|(x, y)| x * y).sum::<f32>() / len2).clamp(0.0, 1.0) } else { 0.0 };
    let off = d.iter().zip(w).map(|(x, y)| (y - x * t).powi(2)).sum::<f32>().sqrt();
    (off, t * len2.sqrt())
}

/// What a ray found: whether it hit, where, and what.
#[derive(Clone, Copy, Default)]
struct Ray {
    hit: bool,
    at: Three,
    entity: u32,
}

static SCRIPT_BLIPS: AtomicU64 = AtomicU64::new(0);

/// The FiveM scripts' blips held, all in the companion style the pause map's
/// Personal list takes (see `race::share_rows`).
pub(crate) fn companion_blips() -> usize {
    SCRIPT_BLIPS.load(Relaxed) as usize
}

#[derive(Default)]
struct BlipHandles {
    last: u32,
    native: HashMap<u32, i32>,
}

impl BlipHandles {
    fn insert(&mut self, handle: i32) -> u32 {
        loop {
            self.last = self.last.wrapping_add(1).max(1);
            if let std::collections::hash_map::Entry::Vacant(entry) = self.native.entry(self.last) {
                entry.insert(handle);
                return self.last;
            }
        }
    }
}

fn blip_position(x: f32, y: f32, z: f32) -> bool {
    [x, y, z].into_iter().all(|v| v.is_finite() && v.abs() < 100_000.0)
}

impl Game {
    fn add_blip(&self, x: f32, y: f32, z: f32) -> u32 {
        if !blip_position(x, y, z) || self.blips.borrow().native.len() >= 32
            || ![n::BLIP_ADD_FOR_COORDS, n::DOES_BLIP_EXIST, n::REMOVE_BLIP].into_iter()
                .all(|hash| self.m.native_exists(hash))
            || SCRIPT_BLIPS.fetch_update(Relaxed, Relaxed, |n| (n < 128).then_some(n + 1)).is_err()
        {
            return 0;
        }
        // Same coordinate/style ABI as the existing on-map player marker.
        let result = self.m.call(n::BLIP_ADD_FOR_COORDS,
            &Args::new().int(0x1936_5607).vector(Vector3::new(x, y, z)));
        if let Some(h) = result.map(|r| r.int()).filter(|h| *h != 0) {
            self.blips.borrow_mut().insert(h)
        } else {
            SCRIPT_BLIPS.fetch_sub(1, Relaxed);
            0
        }
    }

    fn raw_blip(&self, id: u32) -> Option<i32> {
        self.blips.borrow().native.get(&id).copied().filter(|h| self.blip_exists(*h))
    }

    fn blip_exists(&self, handle: i32) -> bool {
        self.m.call(n::DOES_BLIP_EXIST, &Args::new().int(handle)).is_some_and(|r| r.bool())
    }

    fn free_blip(&self, mut h: i32) {
        if self.blip_exists(h) {
            let _ = self.m.call(n::REMOVE_BLIP, &Args::new().ptr(&mut h));
        }
        SCRIPT_BLIPS.fetch_sub(1, Relaxed);
    }

    fn remove_blip(&self, id: u32) {
        let h = self.blips.borrow_mut().native.remove(&id);
        if let Some(h) = h {
            self.free_blip(h);
        }
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        // The Lua resource owns the functions' final Game references.
        // Don't carry a RefCell guard across engine calls.
        for (_, h) in std::mem::take(&mut self.blips.get_mut().native) {
            self.free_blip(h);
        }
    }
}

#[test]
fn script_blips_use_resource_handles_and_validate_coordinates() {
    let mut a = BlipHandles::default();
    let mut b = BlipHandles::default();
    let id = a.insert(77);
    let other = b.insert(91);
    assert_eq!(id, other); // Tokens are meaningful only in their own resource.
    assert_eq!(a.native.remove(&id), Some(77));
    assert_eq!(b.native.get(&other), Some(&91));
    assert_ne!(a.insert(77), id);
    assert_eq!(b.native.remove(&other), Some(91));
    assert!(blip_position(1.0, 2.0, 3.0));
    assert!(!blip_position(f32::INFINITY, 2.0, 3.0));
}

/// Makes `vm` one FiveM scripts run in, with the game's functions. `me` is
/// our id on the server.
pub fn enable(m: &Mod, vm: &Vm, info: &Info, me: impl Fn() -> Option<u32> + 'static) -> Result<(), String> {
    let table = vm.lua().create_table().map_err(|e| e.to_string())?;
    add(&Rc::new(Game { m: m.clone(), handles: RefCell::default(), said: RefCell::default(), blips: RefCell::default() }), vm, &table, Rc::new(me)).map_err(|e| e.to_string())?;
    vm.api("__fivem").raw_set("game", table).map_err(|e| e.to_string())?;
    vm.enable_fivem(info)
}

fn fuel_level(value: f32) -> Option<f32> {
    value.is_finite().then(|| value.clamp(0.0, 100.0))
}

#[test]
fn script_fuel_is_finite_and_bounded() {
    assert_eq!(fuel_level(-1.0), Some(0.0));
    assert_eq!(fuel_level(42.5), Some(42.5));
    assert_eq!(fuel_level(105.0), Some(100.0));
    assert_eq!(fuel_level(f32::NAN), None);
    assert_eq!(fuel_level(f32::INFINITY), None);
}

fn add(g: &Rc<Game>, vm: &Vm, t: &Table, me: Rc<dyn Fn() -> Option<u32>>) -> mlua::Result<()> {
    let lua = vm.lua();
    // One function of the table: `|g, args| ...`.
    macro_rules! give {
        ($name:literal, |$g:ident, $args:tt : $ty:ty| $body:expr) => {{
            let $g = g.clone();
            t.raw_set($name, lua.create_function(move |_, $args: $ty| Ok($body))?)?;
        }};
    }
    give!("DoesEntityExist", |g, e: Value| g.entity(&e).is_some());
    give!("IsEntityAVehicle", |g, e: Value| g.vehicle(&e).is_some());
    give!("IsEntityAPed", |g, e: Value| g.ped(&e).is_some());
    give!("IsEntityAnObject", |g, e: Value| g.entity(&e).is_some_and(|e| g.is(n::IS_ENTITY_AN_OBJECT, e)));
    give!("GetEntityType", |g, e: Value| match g.entity(&e) {
        Some(e) if g.is(n::IS_ENTITY_A_PED, e) => 1,
        Some(e) if g.is(n::IS_ENTITY_A_VEHICLE, e) => 2,
        Some(_) => 3,
        None => 0,
    });
    give!("GetEntityCoords", |g, (e, _): (Value, Value)| three(g.entity(&e).and_then(|e| g.coords(e))));
    // The layer's own, never a script's: where an entity is, or nil when the
    // game didn't answer, so a failed read is never taken for the origin.
    give!("_coords", |g, e: Value| g.entity(&e).and_then(|e| g.coords(e)).map(|v| vec![v.x, v.y, v.z]));
    give!("GetEntityHeading", |g, e: Value| g.entity(&e).and_then(|e| g.of(n::GET_ENTITY_HEADING, e)).map_or(0.0, |r| r.float().to_degrees().rem_euclid(360.0)));
    give!("GetEntityRotation", |g, (e, _): (Value, Value)| three(g.entity(&e).and_then(|e| g.rotation(e))));
    // The camera: where it is and which way it looks, `(0, 0, 0)` and 0 before the game answers.
    give!("GetGameplayCamCoord", |g, _: Value| three(g.ask(n::GET_GAMEPLAY_CAM_COORD, &Args::new()).map(|r| r.vector())));
    give!("GetGameplayCamRot", |g, _: Value| three(g.camera_rotation(n::GET_GAMEPLAY_CAM_ROT)));
    give!("GetGameplayCamFov", |g, _: Value| g.ask(n::GET_GAMEPLAY_CAM_FOV, &Args::new()).map_or(0.0, |r| r.float()));
    give!("GetFinalRenderedCamCoord", |g, _: Value| three(g.ask(n::GET_FINAL_RENDERED_CAM_COORD, &Args::new()).map(|r| r.vector())));
    give!("GetFinalRenderedCamRot", |g, _: Value| three(g.camera_rotation(n::GET_FINAL_RENDERED_CAM_ROT)));
    give!("GetFinalRenderedCamFov", |g, _: Value| g.ask(n::GET_FINAL_RENDERED_CAM_FOV, &Args::new()).map_or(0.0, |r| r.float()));
    give!("GetEntityPitch", |g, e: Value| g.entity(&e).and_then(|e| g.rotation(e)).map_or(0.0, |r| r.x));
    give!("GetEntityRoll", |g, e: Value| g.entity(&e).and_then(|e| g.rotation(e)).map_or(0.0, |r| r.y));
    give!("GetEntitySpeed", |g, e: Value| {
        g.entity(&e).and_then(|e| g.ask(n::GET_ENTITY_SPEED, &Args::new().guid(e))).map_or(0.0, |r| r.float())
    });
    give!("GetEntityVelocity", |g, e: Value| {
        three(g.entity(&e).and_then(|e| g.ask(n::GET_ENTITY_VELOCITY, &Args::new().guid(e).int(0))).map(|r| r.vector()))
    });
    give!("GetEntityForwardVector", |g, e: Value| {
        three(g.entity(&e).and_then(|e| g.ask(n::GET_ENTITY_FORWARD_VECTOR, &Args::new().guid(e))).map(|r| r.vector()))
    });
    give!("GetEntityHealth", |g, e: Value| g.entity(&e).and_then(|e| g.of(n::GET_ENTITY_HEALTH, e)).map_or(0, |r| r.int()));
    give!("GetEntityMaxHealth", |g, e: Value| {
        g.entity(&e).and_then(|e| g.ask(n::GET_ENTITY_MAX_HEALTH, &Args::new().guid(e).int(0))).map_or(0, |r| r.int())
    });
    give!("GetPedMaxHealth", |g, e: Value| g.ped(&e).and_then(|e| g.of(n::GET_PED_MAX_HEALTH, e)).map_or(0, |r| r.int()));
    give!("IsEntityDead", |g, (e, _): (Value, Value)| g.entity(&e).is_some_and(|e| g.is(n::IS_ENTITY_DEAD, e)));
    // A ped's state, as death, revive and animation scripts ask it.
    give!("IsPedDeadOrDying", |g, (e, _): (Value, Value)| {
        g.ped(&e).and_then(|e| g.ask(n::IS_PED_DEAD_OR_DYING, &Args::new().guid(e).bool(true))).is_some_and(|r| r.bool())
    });
    give!("IsPedRagdoll", |g, e: Value| g.ped(&e).is_some_and(|e| g.is(n::IS_PED_RAGDOLL, e)));
    give!("IsPedMale", |g, e: Value| g.ped(&e).is_some_and(|e| g.is(n::IS_PED_MALE, e)));
    give!("GetEntityModel", |g, e: Value| g.entity(&e).map_or(0.0, |e| g.model_of(e)));
    give!("GetOffsetFromEntityInWorldCoords", |g, (e, x, y, z): (Value, f32, f32, f32)| {
        let ok = [x, y, z].iter().all(|v| v.is_finite() && v.abs() < 100_000.0);
        let r = g.entity(&e).filter(|_| ok).and_then(|e| g.ask(n::GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS, &Args::new().guid(e).vector(Vector3::new(x, y, z))));
        three(r.map(|r| r.vector()))
    });
    give!("HasEntityClearLosToEntity", |g, (a, b, flags): (Value, Value, Option<i32>)| {
        match (g.entity(&a), g.entity(&b)) {
            (Some(a), Some(b)) => g.sees(a, b, flags.unwrap_or(17)),
            _ => false,
        }
    });

    give!("GetModelDimensions", |g, model: Value| {
        let s = g.model(&model).map_or([0.0; 6], |m| g.size(m));
        (s[0], s[1], s[2], s[3], s[4], s[5])
    });
    for (name, native) in [
        ("IsThisModelABoat", n::IS_THIS_MODEL_A_BOAT),
        ("IsThisModelACar", n::IS_THIS_MODEL_A_CAR),
        ("IsThisModelAHeli", n::IS_THIS_MODEL_A_HELI),
        ("IsThisModelAPlane", n::IS_THIS_MODEL_A_PLANE),
        ("IsThisModelAJetski", n::IS_THIS_MODEL_A_JETSKI),
        ("IsModelAVehicle", n::IS_MODEL_A_VEHICLE),
    ] {
        let g = g.clone();
        t.raw_set(name, lua.create_function(move |_, model: Value| {
            Ok(g.model(&model).is_some_and(|m| g.ask(native, &Args::new().u64(m)).is_some_and(|r| r.bool())))
        })?)?;
    }

    give!("GetVehicleFuelLevel", |g, e: Value| g.vehicle(&e).map_or(0.0, |v| {
        g.handles.borrow().fuel.get(&(v.low, v.high)).copied().unwrap_or(100.0)
    }));
    give!("SetVehicleFuelLevel", |g, (e, level): (Value, f32)| {
        if let (Some(v), Some(level)) = (g.vehicle(&e), fuel_level(level)) {
            g.handles.borrow_mut().fuel.insert((v.low, v.high), level);
        }
    });

    give!("PlayerPedId", |g, (): ()| g.number(g.me()));
    let own = me.clone();
    give!("GetPlayerPed", |g, id: i64| {
        if id < 0 || own().map(i64::from) == Some(id) {
            g.number(g.me())
        } else {
            g.number(puppets::plate_guids().into_iter().find(|(p, _)| i64::from(*p) == id).map(|(_, e)| e))
        }
    });
    let of_player = {
        let (g, me) = (g.clone(), me.clone());
        move |e: &Value| g.ped(e).and_then(|e| g.player_of(e, me()))
    };
    let p = of_player.clone();
    t.raw_set("IsPedAPlayer", lua.create_function(move |_, e: Value| Ok(p(&e).is_some()))?)?;
    t.raw_set("NetworkGetPlayerIndexFromPed", lua.create_function(move |_, e: Value| Ok(of_player(&e).map_or(-1, i64::from)))?)?;
    // A shared car's object ID, as the server knows it. Only a handle this game
    // has bound to one answers: a street car or a nearby car of the same model never does.
    for name in ["NetworkGetNetworkIdFromEntity", "VehToNet"] {
        let g = g.clone();
        t.raw_set(name, lua.create_function(move |_, e: Value| Ok(net_id(g.vehicle(&e))))?)?;
    }
    for name in ["NetworkGetEntityFromNetworkId", "NetToVeh"] {
        let g = g.clone();
        t.raw_set(name, lua.create_function(move |_, id: Value| Ok(g.number(net_vehicle(&id).filter(|v| g.exists(*v) && g.is(n::IS_ENTITY_A_VEHICLE, *v)))))?)?;
    }
    give!("IsPedInAnyVehicle", |g, (e, _): (Value, Value)| g.ped(&e).is_some_and(|e| g.rides(e)));
    give!("GetVehiclePedIsIn", |g, (e, _): (Value, Value)| {
        let ped = g.ped(&e).filter(|e| g.rides(*e));
        g.number(ped.and_then(|e| g.ask(n::GET_VEHICLE_PED_IS_USING, &Args::new().guid(e).int(0))).map(|r| r.guid()))
    });
    give!("GetVehiclePedIsUsing", |g, e: Value| {
        g.number(g.ped(&e).and_then(|e| g.ask(n::GET_VEHICLE_PED_IS_USING, &Args::new().guid(e).int(0))).map(|r| r.guid()))
    });
    give!("GetVehiclePedIsEntering", |g, e: Value| {
        g.number(g.ped(&e).and_then(|e| g.ask(n::GET_VEHICLE_PED_IS_ENTERING, &Args::new().guid(e).int(0))).map(|r| r.guid()))
    });
    give!("IsPedGettingIntoAVehicle", |g, e: Value| g.ped(&e).is_some_and(|e| g.is(n::IS_PED_GETTING_INTO_A_VEHICLE, e)));

    give!("GetPedInVehicleSeat", |g, (e, seat): (Value, i32)| {
        g.number(g.vehicle(&e).and_then(|v| g.in_seat(v, seat)))
    });
    give!("IsVehicleSeatFree", |g, (e, seat): (Value, i32)| {
        g.vehicle(&e).is_some_and(|v| seat >= -1 && seat < g.passenger_seats(v) && g.in_seat(v, seat).is_none())
    });
    give!("GetVehicleMaxNumberOfPassengers", |g, e: Value| g.vehicle(&e).map_or(0, |v| g.passenger_seats(v)));
    give!("GetVehicleClass", |g, e: Value| {
        // FiveM's answer for what is no vehicle is its first class, too.
        let model = g.vehicle(&e).and_then(|v| g.ask(n::GET_ENTITY_MODEL, &Args::new().guid(v))).map(|r| r.0[0]);
        model.map_or(0, |m| classes().get(&m).copied().unwrap_or(1))
    });
    // Nobody has found how this game keeps a plate's letters: an empty plate,
    // never a made-up one.
    give!("GetVehicleNumberPlateText", |_g, _e: Value| "");
    give!("GetVehicleNumberPlateTextIndex", |_g, _e: Value| 0);
    give!("IsVehiclePreviouslyOwnedByPlayer", |_g, _e: Value| false);
    give!("IsPauseMenuActive", |_g, (): ()| crate::map_visibility::open());
    // The game's time of day, as the player sees it (the server's clock once
    // a server sets it).
    for (name, native) in [
        ("GetClockHours", n::GET_CLOCK_HOURS),
        ("GetClockMinutes", n::GET_CLOCK_MINUTES),
        ("GetClockSeconds", n::GET_CLOCK_SECONDS),
        ("GetClockDayOfWeek", n::GET_CLOCK_DAY_OF_WEEK),
    ] {
        let g = g.clone();
        t.raw_set(name, lua.create_function(move |_, ()| Ok(g.ask(native, &Args::new()).map_or(0, |r| r.int())))?)?;
    }
    give!("_vehicles", |g, (): ()| g.all(pool::vehicles()));
    give!("_peds", |g, (): ()| g.all(pool::peds()));
    give!("_objects", |_g, (): ()| Vec::<u32>::new());

    give!("AddBlipForCoord", |g, (x, y, z): (f32, f32, f32)| g.add_blip(x, y, z));
    give!("AddBlipForRadius", |_g, (_x, _y, _z, _radius): (f32, f32, f32, f32)| 0);
    give!("DoesBlipExist", |g, id: u32| g.raw_blip(id).is_some());
    give!("RemoveBlip", |g, id: u32| g.remove_blip(id));
    give!("SetBlipScale", |g, (id, scale): (u32, f32)| {
        if let Some(h) = g.raw_blip(id).filter(|_| (0.1..=4.0).contains(&scale)) {
            let _ = g.m.call(n::SET_BLIP_SCALE, &Args::new().int(h).float(scale));
        }
    });
    give!("SetBlipSprite", |g, (id, sprite): (u32, u32)| {
        // Only the title's observed chequered race sprite is known; the
        // FiveM's numeric sprite table is not the title's hash table.
        if let Some(h) = g.raw_blip(id).filter(|_| sprite == 0x7fec_961b) {
            let _ = g.m.call(n::SET_BLIP_SPRITE, &Args::new().int(h).int(sprite as i32).bool(true));
        }
    });
    give!("SetBlipColour", |_g, (_id, _colour): (u32, i32)| ());
    give!("SetBlipAlpha", |_g, (_id, _alpha): (u32, i32)| ());

    // A thick ray, answered from where everything is: the nearest vehicle or
    // ped within its radius, if nothing stands between it and the one asking.
    let rays: Rc<RefCell<(u32, HashMap<u32, Ray>)>> = Rc::default();
    let (gg, kept) = (g.clone(), rays.clone());
    let cast = lua.create_function(move |_, a: mlua::Variadic<Value>| {
        let f = |i: usize| a.get(i).and_then(number).unwrap_or(0.0) as f32;
        let (from, to) = (Vector3::new(f(0), f(1), f(2)), Vector3::new(f(3), f(4), f(5)));
        let radius = f(6).clamp(0.0, 50.0);
        let flags = f(7) as i32;
        let asking = a.get(8).and_then(|v| gg.entity(v));
        let mut ray = Ray { at: (to.x, to.y, to.z), ..Ray::default() };
        if from.distance(to) <= FAR {
            let mut all = Vec::new();
            if flags & 2 != 0 || flags == -1 {
                all.extend(pool::vehicles().unwrap_or_default());
            }
            if flags & (4 | 8) != 0 || flags == -1 {
                all.extend(pool::peds().unwrap_or_default());
            }
            let mut near: Vec<(f32, Guid, Vector3)> = all
                .into_iter()
                .filter(|e| asking.is_none_or(|a| !same(a, *e)))
                .filter_map(|e| {
                    let at = gg.coords(e)?;
                    let (off, along) = beside(from, to, at);
                    // About half a car's width on top of the ray's own.
                    (off <= radius + 1.0).then_some((along, e, at))
                })
                .collect();
            near.sort_by(|a, b| a.0.total_cmp(&b.0));
            let seen = near.into_iter().take(8).find(|(_, e, _)| asking.is_none_or(|a| gg.sees(a, *e, 17)));
            if let Some((_, e, at)) = seen {
                ray = Ray { hit: true, at: (at.x, at.y, at.z), entity: gg.number(Some(e)) };
            }
        }
        let mut k = kept.borrow_mut();
        if k.1.len() >= 64 {
            k.1.clear();
        }
        k.0 = k.0 % 0x7FFF_FFFF + 1;
        let id = k.0;
        k.1.insert(id, ray);
        Ok(id)
    })?;
    for name in ["StartShapeTestCapsule", "StartShapeTestSweptSphere", "StartExpensiveSynchronousShapeTestLosProbe", "StartShapeTestRay", "StartShapeTestLosProbe"] {
        t.raw_set(name, cast.clone())?;
    }
    t.raw_set("GetShapeTestResult", lua.create_function(move |_, id: Value| {
        let ray = number(&id).and_then(|id| rays.borrow_mut().1.remove(&(id as u32)));
        let r = ray.unwrap_or_default();
        Ok((if ray.is_some() { 2 } else { 0 }, i32::from(r.hit), r.at.0, r.at.1, r.at.2, 0.0, 0.0, 1.0, r.entity))
    })?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spawn_list_gives_classes() {
        let c = classes();
        assert!(c.len() > 200);
        // A police Stanier is a taxi and a plain one, too: the police's word holds.
        assert_eq!(c[&0xbf0a_70c5_2349_c98f], 18);
        assert_eq!(c[&0x3b06_70be_a710_2573], 18, "an ambulance");
        assert_eq!(c[&0x833f_7939_ecb6_a4e3], 19, "a tank");
        assert_eq!(c[&0x9132_b1fa_6b15_6c7c], 7, "a supercar");
    }

    fn shared(id: u32) -> larp_net::NetObject {
        larp_net::NetObject {
            auto_place: false,
            id,
            owner: 2,
            kind: larp_net::ObjectKind::Vehicle,
            model: 0x1234,
            pos: [0.0; 3],
            heading: 0.0,
            tag: 0,
            parked_source: None,
            street: None,
            paint_epoch: None,
            paint: None,
            owner_epoch: 0,
            looks: None,
        }
    }

    fn handle(low: u64) -> Guid {
        Guid {
            low,
            high: 0x7a_0001,
        }
    }

    /// A ped's dead, ragdolled and male reads are the game's, for a ped only.
    #[test]
    fn ped_states_are_the_games() {
        use crate::vehicle_lights::tests::fake_host;
        let m = fake_host::test_mod();
        fake_host::answer(n::DOES_ENTITY_EXIST, 1);
        fake_host::answer(n::IS_ENTITY_A_PED, 1);
        fake_host::answer(n::IS_PED_DEAD_OR_DYING, 1);
        fake_host::answer(n::IS_PED_RAGDOLL, 1);
        fake_host::answer(n::IS_PED_MALE, 0);
        let vm = Vm::new("peds", sixm_script::Limits::CLIENT, |_| {}).unwrap();
        let t = vm.lua().create_table().unwrap();
        let g = Rc::new(Game { m, handles: RefCell::default(), said: RefCell::default(), blips: RefCell::default() });
        let ped = g.number(Some(Guid { low: 41, high: 42 }));
        add(&g, &vm, &t, Rc::new(|| None)).unwrap();
        vm.lua().globals().set("game", t).unwrap();
        vm.lua().globals().set("ped", ped).unwrap();
        let said = vm.eval("return {game.IsPedDeadOrDying(ped, true), game.IsPedRagdoll(ped), game.IsPedMale(ped), game.IsPedRagdoll(0), game.IsPedDeadOrDying(nil)}").unwrap();
        assert_eq!(said, serde_json::json!([true, true, false, false, false]));
        let calls = fake_host::take_calls();
        assert!(calls.iter().any(|(h, a)| *h == n::IS_PED_DEAD_OR_DYING && a.len() == 3 && a[2] == 1), "with its bool: {calls:?}");
    }

    /// FiveM's clock reads are the game's own clock.
    #[test]
    fn the_clock_is_the_games() {
        use crate::vehicle_lights::tests::fake_host;
        let m = fake_host::test_mod();
        fake_host::answer(n::GET_CLOCK_HOURS, 21);
        fake_host::answer(n::GET_CLOCK_MINUTES, 45);
        fake_host::answer(n::GET_CLOCK_SECONDS, 7);
        fake_host::answer(n::GET_CLOCK_DAY_OF_WEEK, 3);
        let vm = Vm::new("clock", sixm_script::Limits::CLIENT, |_| {}).unwrap();
        let t = vm.lua().create_table().unwrap();
        let g = Rc::new(Game { m, handles: RefCell::default(), said: RefCell::default(), blips: RefCell::default() });
        add(&g, &vm, &t, Rc::new(|| None)).unwrap();
        vm.lua().globals().set("game", t).unwrap();
        let said = vm.eval("return {game.GetClockHours(), game.GetClockMinutes(), game.GetClockSeconds(), game.GetClockDayOfWeek()}").unwrap();
        assert_eq!(said, serde_json::json!([21, 45, 7, 3]));
    }

    #[test]
    fn a_bound_shared_car_gives_its_id_and_back() {
        let car = handle(1);
        crate::objects::bind_for_test(&shared(7101), car);
        assert_eq!(net_id(Some(car)), 7101);
        let back = net_vehicle(&Value::Integer(7101)).expect("bound");
        assert!(same(back, car));
        // Lua numbers arrive as floats as often as integers.
        assert!(net_vehicle(&Value::Number(7101.0)).is_some_and(|v| same(v, car)));
        crate::objects::unbind_for_test(7101);
    }

    #[test]
    fn a_car_that_is_not_bound_gives_zero() {
        // A street car, a ped, a copy bound to nothing, or no handle at all.
        assert_eq!(net_id(Some(handle(2))), 0);
        assert_eq!(net_id(Some(Guid { low: 0, high: 0 })), 0);
        assert_eq!(net_id(None), 0);
    }

    #[test]
    fn an_unknown_number_gives_no_car() {
        crate::objects::bind_for_test(&shared(7103), handle(3));
        for v in [
            Value::Integer(7104),
            Value::Integer(0),
            Value::Integer(-7103),
            Value::Integer(i64::from(u32::MAX)),
            Value::Integer(i64::MAX),
            Value::Number(7103.5),
            Value::Number(f64::NAN),
            Value::Number(f64::INFINITY),
            Value::Nil,
            Value::Boolean(true),
        ] {
            assert!(net_vehicle(&v).is_none(), "{v:?}");
        }
        crate::objects::unbind_for_test(7103);
    }

    #[test]
    fn two_handles_never_give_one_id() {
        // Two cars, two ids, each back to its own car.
        let (a, b) = (handle(4), handle(5));
        crate::objects::bind_for_test(&shared(7105), a);
        crate::objects::bind_for_test(&shared(7106), b);
        assert_ne!(net_id(Some(a)), net_id(Some(b)));
        assert!(net_vehicle(&Value::Integer(7105)).is_some_and(|v| same(v, a)));
        assert!(net_vehicle(&Value::Integer(7106)).is_some_and(|v| same(v, b)));
        // One handle bound to two shared cars is no answer for either.
        crate::objects::bind_for_test(&shared(7107), a);
        assert_eq!(net_id(Some(a)), 0);
        for id in [7105, 7106, 7107] {
            crate::objects::unbind_for_test(id);
        }
        assert_eq!(net_id(Some(a)), 0);
    }

    #[test]
    fn a_rotation_in_radians_comes_out_in_degrees() {
        let r = degrees(Vector3::new(std::f32::consts::FRAC_PI_2, -std::f32::consts::FRAC_PI_4, std::f32::consts::PI));
        assert_eq!((r.x.round(), r.y.round(), r.z.round()), (90.0, -45.0, 180.0));
    }

    #[test]
    fn a_ray_measures_beside_and_along_itself() {
        let (a, b) = (Vector3::new(0.0, 0.0, 0.0), Vector3::new(0.0, 10.0, 0.0));
        assert_eq!(beside(a, b, Vector3::new(3.0, 4.0, 0.0)), (3.0, 4.0));
        assert_eq!(beside(a, b, Vector3::new(0.0, 13.0, 4.0)), (5.0, 10.0));
        assert_eq!(beside(a, a, Vector3::new(0.0, 2.0, 0.0)), (2.0, 0.0));
    }
}
