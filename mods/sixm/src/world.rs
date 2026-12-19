// Portions ported from GotTwoApples (https://github.com/TideOPL/GotTwoApples), crates/gottwoapples-game/src/vehicle/spawn.rs & read.rs, by TideOPL, GPL-3.0-or-later.

//! Spawning and steering characters and vehicles, with the natives this
//! build takes them by (found in the title; see `larp-mod-api/natives/ours.json`).
//!
//! In this build entities are 128-bit guids: the low half is a tag the run
//! gives every entity (the player's has it too), the high half the handle.
//! The create natives are asynchronous (see [`request_ped`]): what they make
//! is found afterwards. Model hashes are 64-bit (`GET_ENTITY_MODEL` gives
//! them whole).
//! Many natives take their arguments as one packed C struct spread over the
//! slots, not a slot per argument: those are built here with [`Packed`].

use larp_mod_api::natives as n;
use larp_mod_api::{Args, Guid, Mod, Vector3, game};

/// The player's own model, a character that is surely in memory.
pub const PLAYER_MODEL_FALLBACK: u64 = 0xfbf1_dae4_1545_b75d;
/// `car`'s model when none is given: the Declasse '72 Tulip, a vehicle
/// (kind 5) in the model store. (The 32-bit id the story's opening gives its
/// car, 33a36a69, is not a model this build takes.)
pub const DEFAULT_CAR: u64 = 0x3d45_e1e6_9ec0_9232;

/// A native's argument struct, written field by field at byte offsets and
/// sent as slots.
pub struct Packed {
    bytes: [u8; 8 * 24],
    len: usize,
}

impl Packed {
    pub fn new(slots: usize) -> Self {
        Packed { bytes: [0; 8 * 24], len: slots.min(24) }
    }
    fn put(&mut self, at: usize, b: &[u8]) -> &mut Self {
        if at + b.len() <= self.len * 8 {
            self.bytes[at..at + b.len()].copy_from_slice(b);
        }
        self
    }
    pub fn f32(&mut self, at: usize, v: f32) -> &mut Self {
        self.put(at, &v.to_le_bytes())
    }
    pub fn i32(&mut self, at: usize, v: i32) -> &mut Self {
        self.put(at, &v.to_le_bytes())
    }
    pub fn u64(&mut self, at: usize, v: u64) -> &mut Self {
        self.put(at, &v.to_le_bytes())
    }
    pub fn vector(&mut self, at: usize, v: Vector3) -> &mut Self {
        self.f32(at, v.x).f32(at + 4, v.y).f32(at + 8, v.z)
    }
    /// The struct's slots, after `args`.
    pub fn onto(&self, mut args: Args) -> Args {
        for i in 0..self.len {
            let mut s = [0u8; 8];
            s.copy_from_slice(&self.bytes[i * 8..i * 8 + 8]);
            args = args.u64(u64::from_le_bytes(s));
        }
        args
    }
}

/// Asks for `model` to be loaded; whether it is now.
pub fn load_model(m: &Mod, model: u64) -> bool {
    if m.call(n::HAS_MODEL_LOADED, &Args::new().u64(model)).is_some_and(|r| r.bool()) {
        return true;
    }
    m.call(n::REQUEST_MODEL, &Args::new().u64(model));
    false
}

pub fn model_valid(m: &Mod, model: u64) -> bool {
    model_validity(m, model) == Some(true)
}

/// `IS_MODEL_VALID`, or `None` when the call itself did not run.
pub fn model_validity(m: &Mod, model: u64) -> Option<bool> {
    m.call(n::IS_MODEL_VALID, &Args::new().u64(model)).map(|r| r.bool())
}

pub fn model_of(m: &Mod, entity: Guid) -> Option<u64> {
    m.call(n::GET_ENTITY_MODEL, &Args::new().guid(entity)).map(|r| r.0[0])
}

/// The type of the box a create native's new entity id is written into when
/// the entity is made: a script passes it as a hidden argument. This is the
/// title's built-in type 4, 16 bytes like an entity id. Left 0 it names some
/// type of the story's program, the id overruns the box, and the title's next
/// sweep of script memory faults on it (title+0x558F1EA / 0x558F29B): with
/// many clones, within seconds (2026-12-09).
pub(crate) const ID_BOX: u64 = 0x8000_0004;

/// `CREATE_PED(model, pos, heading, is_network, p5, p6, ...)`: 14 slots,
/// as the probe made a ped with (network off, p6 on).
///
/// It makes no ped at once: the title queues the request (title+0xC4FF40)
/// and gives back a promise box, a GC object of the calling script that
/// nothing of ours keeps, so the guid never reaches us through it. The ped
/// comes a frame or so later; [`closest_ped`] finds it by place and model.
/// larp calls it answering as a script whose class may own entities (the
/// story's): as a plain script the request is refused.
pub fn request_ped(m: &Mod, model: u64, at: Vector3, heading_degrees: f32) -> bool {
    request_ped_with_preset(m, model, at, heading_degrees, None).0
}

/// Slots eight and nine contain the script ABI's
/// inline 12-byte spawn selector, not a pointer or a third position vector.
fn ped_args(model:u64,at:Vector3,heading_degrees:f32,d:[u32;3]) -> Args {
    let first=u64::from(d[0]) | (u64::from(d[1]) << 32);
    Args::new().u64(model).vector(at).float(heading_degrees.to_radians())
        .bool(false).bool(false).bool(true).u64(0)
        .u64(first).u64(u64::from(d[2])).u64(0).u64(0).u64(0).u64(ID_BOX)
}

/// [`request_ped`], in a look made to measure (`crate::outfit::made`).
pub(crate) fn request_ped_made(m: &Mod, model: u64, at: Vector3, heading_degrees: f32, name: [u32; 3]) -> bool {
    let args = ped_args(model, at, heading_degrees, name);
    crate::spawn_trace::trace(m, crate::spawn_trace::Operation::Ped, || m.call(n::CREATE_PED, &args).is_some())
}

pub(crate) fn request_ped_with_preset(m:&Mod, model:u64, at:Vector3, heading_degrees:f32, key:Option<u32>) -> (bool,Option<u32>) {
    let descriptor=key.and_then(|k|crate::outfit::spawn_preset_descriptor(model,k));
    let actual=key.filter(|_|descriptor.is_some());
    let args=ped_args(model,at,heading_degrees,descriptor.unwrap_or([0;3]));
    let queued=crate::spawn_trace::trace(m,crate::spawn_trace::Operation::Ped,||m.call(n::CREATE_PED,&args).is_some());
    if let Some(k)=key { crate::stats::event(format!("ev=replica_spawn_preset model={model:016x} preset={k:08x} accepted={} submitted={queued}",actual.is_some())); }
    (queued,actual.filter(|_|queued))
}

#[cfg(test)]
mod spawn_preset_tests {
    use super::*;
    #[test]
    fn inline_descriptor_writes_only_slots_eight_and_nine_and_preserves_id_box() {
        let at=Vector3::new(1.0,2.0,3.0);
        let plain=ped_args(5,at,90.0,[0;3]);
        let named=ped_args(5,at,90.0,[0x12345678,0xaabbccdd,0xff030004]);
        let a=plain.slots(); let b=named.slots();
        assert_eq!(b.len(),14);
        assert_eq!(&a[..8],&b[..8]);
        assert_eq!(&a[10..],&b[10..]);
        assert_eq!((b[8],b[9],b[13]),(0xaabbccdd12345678,0xff030004,ID_BOX));
    }
}

/// `CLONE_PED(ped, register, p2, p3, 0, 0)`: a copy of `ped` (look and all)
/// where it stands, asynchronously like CREATE_PED. Checked live.
pub fn request_clone(m: &Mod, ped: Guid) -> bool {
    let args = Args::new().guid(ped).int(0).int(1).int(1).u64(0).int(0);
    crate::spawn_trace::trace(m, crate::spawn_trace::Operation::Clone, || m.call(n::CLONE_PED, &args).is_some())
}

/// `GET_CLOSEST_PED(pos, radius, p3, p4, &out, p6, p7, p8, p9)`: whether a
/// ped is within `radius` of `at`, and which (its guid written to `out`).
pub fn closest_ped(m: &Mod, at: Vector3, radius: f32) -> Option<Guid> {
    closest_ped_read(m, at, radius).flatten()
}

/// The same, where `None` is "could not be read" and `Some(None)` nobody.
pub fn closest_ped_read(m: &Mod, at: Vector3, radius: f32) -> Option<Option<Guid>> {
    let mut out = Guid::NONE;
    let found = m
        .call(n::GET_CLOSEST_PED, &Args::new().vector(at).float(radius).bool(true).bool(true).ptr(&raw mut out).int(0).int(0).int(0).int(0))?
        .bool();
    Some((found && out.is_some()).then_some(out))
}

/// The doors a vehicle can have here.
pub const DOORS: u8 = 6;

/// Which of `vehicle`'s doors are open, a bit each. Checked live.
pub fn open_doors(m: &Mod, vehicle: Guid) -> u8 {
    (0..DOORS).fold(0, |mask, door| {
        let ratio = m.call(n::_GET_VEHICLE_DOOR_ANGLE_RATIO, &Args::new().guid(vehicle).int(door.into())).map_or(0.0, |r| r.float());
        if ratio > 0.1 { mask | 1 << door } else { mask }
    })
}

pub fn engine_running(m: &Mod, vehicle: Guid) -> bool {
    m.call(n::_GET_IS_VEHICLE_ENGINE_RUNNING, &Args::new().guid(vehicle)).is_some_and(|r| r.bool())
}

pub fn set_engine(m: &Mod, vehicle: Guid, on: bool) {
    // The last argument stops a seated driver starting it again.
    m.call(n::SET_VEHICLE_ENGINE_ON, &Args::new().guid(vehicle).bool(on).bool(true).bool(!on));
}

/// Lets a seated driver start `vehicle` again after [`set_engine`] switched it off. The engine
/// stays as it is now.
pub fn allow_engine_start(m: &Mod, vehicle: Guid) {
    let on = engine_running(m, vehicle);
    m.call(n::SET_VEHICLE_ENGINE_ON, &Args::new().guid(vehicle).bool(on).bool(true).bool(false));
}

/// Keeps a copy of someone's car in one piece: what breaks off it is its
/// owner's game's to say (only body health and broken parts are shared, in
/// `damage`), and pieces broken off here only differ from theirs. Parts torn off copies also faulted the game.
pub fn keep_whole(m: &Mod, vehicle: Guid) {
    m.call(n::SET_VEHICLE_CAN_BREAK, &Args::new().guid(vehicle).bool(false));
    m.call(n::SET_VEHICLE_STRONG, &Args::new().guid(vehicle).bool(true));
    m.call(n::SET_VEHICLE_WHEELS_CAN_BREAK, &Args::new().guid(vehicle).bool(false));
    // Nor does a copy burn or blow up of itself: a helicopter copy that
    // brushed a tree here burned on while its owner's flew on whole
    // (2026-12-12). Its owner's wreck still reaches it (damage::follow).
    m.call(n::SET_DISABLE_VEHICLE_ENGINE_FIRES, &Args::new().guid(vehicle).bool(true));
    m.call(n::SET_DISABLE_VEHICLE_PETROL_TANK_DAMAGE, &Args::new().guid(vehicle).bool(true));
}

pub fn set_door(m: &Mod, vehicle: Guid, door: u8, open: bool) {
    let args = Args::new().guid(vehicle).int(door.into()).bool(false);
    if open {
        m.call(n::SET_VEHICLE_DOOR_OPEN, &args.bool(false));
    } else {
        m.call(n::SET_VEHICLE_DOOR_SHUT, &args);
    }
}

/// `GET_CLOSEST_VEHICLE(pos, radius, model, flags)`.
pub fn closest_vehicle(m: &Mod, at: Vector3, radius: f32, model: u64) -> Option<Guid> {
    closest_vehicle_read(m, at, radius, model).flatten()
}

/// A failed vehicle query is not proof the area is clear.
///
/// When larp refuses the search (it blocks a native for the rest of a run
/// once it faulted in it), the game's own vehicle list answers instead: in a
/// friend's game the search was refused every time and no car copy of any
/// kind was ever made (2026-12-11).
pub fn closest_vehicle_read(m: &Mod, at: Vector3, radius: f32, model: u64) -> Option<Option<Guid>> {
    if let Some(r) = m.call(n::GET_CLOSEST_VEHICLE, &Args::new().vector(at).float(radius).u64(model).int(70)) {
        let g = r.guid();
        return Some(g.is_some().then_some(g));
    }
    closest_vehicle_listed(m, at, radius, model)
}

/// The nearest vehicle within `radius` of `at` (of `model` unless 0) from the
/// game's vehicle pool, its places read at most every 250 ms. `None` when the
/// pool cannot be read either.
fn closest_vehicle_listed(m: &Mod, at: Vector3, radius: f32, model: u64) -> Option<Option<Guid>> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static LISTED: Mutex<Option<(Instant, Vec<(Guid, Vector3)>)>> = Mutex::new(None);
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
        crate::stats::event("ev=native_refused name=GET_CLOSEST_VEHICLE fallback=pool".into());
    }
    let mut listed = LISTED.lock().unwrap_or_else(|e| e.into_inner());
    if listed.as_ref().is_none_or(|(t, _)| t.elapsed() >= Duration::from_millis(250)) {
        let cars = crate::pool::vehicles()?;
        let places = cars.into_iter().filter_map(|g| Some((g, larp_mod_api::game::coords(m, g)?))).collect();
        *listed = Some((Instant::now(), places));
    }
    let (_, places) = listed.as_ref()?;
    let near = places.iter()
        .filter(|(_, c)| c.distance(at) <= radius)
        .filter(|(g, _)| model == 0 || model_of(m, *g) == Some(model))
        .min_by(|a, b| a.1.distance(at).total_cmp(&b.1.distance(at)))
        .map(|(g, _)| *g);
    Some(near)
}

/// What was moved at once (`set_coords` and the like), and when: a place read
/// before that is no guide to where it is. Kept a second.
static MOVED: std::sync::Mutex<Vec<(Guid, std::time::Instant)>> = std::sync::Mutex::new(Vec::new());

fn moved(entity: Guid) {
    note_write(entity);
    let now = std::time::Instant::now();
    let mut moved = MOVED.lock().unwrap_or_else(|e| e.into_inner());
    moved.retain(|(g, at)| *g != entity && now.saturating_duration_since(*at) < std::time::Duration::from_secs(1));
    moved.push((entity, now));
}

/// Where a thing was last read to be (`cached`, read at `read_at`), unless it
/// was moved at once since (`moved_at`): then it is not known.
fn known_place(cached: Option<Vector3>, read_at: std::time::Instant, moved_at: Option<std::time::Instant>) -> Option<Vector3> {
    if moved_at.is_some_and(|t| t >= read_at) { None } else { cached }
}

/// Where the game's cars or people were when last read (at most every
/// 250 ms; `None` for one whose place could not be read), and when.
fn last_places(m: &Mod, peds: bool, all: &[Guid]) -> (std::time::Instant, std::collections::HashMap<Guid, Option<Vector3>>) {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    type Places = Mutex<Option<(Instant, std::collections::HashMap<Guid, Option<Vector3>>)>>;
    static CARS: Places = Mutex::new(None);
    static PEOPLE: Places = Mutex::new(None);
    let mut listed = (if peds { &PEOPLE } else { &CARS }).lock().unwrap_or_else(|e| e.into_inner());
    if listed.as_ref().is_none_or(|(t, _)| t.elapsed() >= Duration::from_millis(250)) {
        let places = all.iter().map(|&g| (g, larp_mod_api::game::coords(m, g))).collect();
        *listed = Some((Instant::now(), places));
    }
    listed.as_ref().map_or_else(|| (Instant::now(), Default::default()), |(t, p)| (*t, p.clone()))
}

/// Metres a second no car or person here goes: how far one may have come
/// since its place was last read.
const FASTEST: f32 = 130.0;

/// Whether anything in `all` but what `skip` names is within `radius` of `at`
/// now: `None` when that cannot be told. `last` is where each was when last
/// read, `age` ago (`None` for one never read, or moved at once since): one
/// that could not have driven within reach since is not read again; every
/// other place is read now (`now`). One whose place cannot be read now is
/// not taken for clear.
pub(crate) fn others_now<G: Copy>(all: &[G], age: std::time::Duration, last: impl Fn(G) -> Option<Vector3>,
    mut now: impl FnMut(G) -> Option<Vector3>, at: Vector3, radius: f32, mut skip: impl FnMut(G) -> bool) -> Option<bool> {
    let reach = radius + FASTEST * age.as_secs_f32() + 1.0;
    for &g in all {
        if last(g).is_some_and(|c| c.distance(at) > reach) { continue; }
        match now(g) {
            Some(c) if c.distance(at) > radius => {}
            Some(_) if skip(g) => {}
            Some(_) => return Some(true),
            None if skip(g) => {}
            None => return None,
        }
    }
    Some(false)
}

/// Whether a car (`peds` false) or a person other than those `skip` names is
/// within `radius` of `at` now, from the game's pools: where the nearest one
/// is one of those skipped, a second may be beside it. `None`: not known.
pub fn others_near(m: &Mod, at: Vector3, radius: f32, peds: bool, skip: impl FnMut(Guid) -> bool) -> Option<bool> {
    let all = if peds { crate::pool::peds() } else { crate::pool::vehicles() }?;
    let (read_at, last) = last_places(m, peds, &all);
    let moved: std::collections::HashMap<Guid, std::time::Instant> =
        MOVED.lock().unwrap_or_else(|e| e.into_inner()).iter().copied().collect();
    others_now(&all, read_at.elapsed(), |g| known_place(last.get(&g).copied().flatten(), read_at, moved.get(&g).copied()),
        |g| larp_mod_api::game::coords(m, g), at, radius, skip)
}

#[test]
fn a_second_thing_beside_one_skipped_is_seen_where_it_is_now() {
    use std::time::Duration;
    let at = Vector3::new(0.0, 0.0, 0.0);
    let v = |x: f32| Some(Vector3::new(x, 0.0, 0.0));
    let age = Duration::from_millis(250);
    // 1 is the car itself; 2 beside it; 3 far off.
    let here = |g: u32| match g { 1 => v(0.5), 2 => v(1.5), _ => v(500.0) };
    assert_eq!(others_now(&[1, 2, 3], age, here, here, at, 2.5, |g| g == 1), Some(true), "the second beside it");
    assert_eq!(others_now(&[1, 2, 3], age, here, here, at, 2.5, |g| g == 1 || g == 2), Some(false));
    // 2 was 20 m off when last read and has driven into the spot since: read again.
    let before = |g: u32| match g { 2 => v(20.0), _ => here(g) };
    assert_eq!(others_now(&[1, 2, 3], age, before, here, at, 2.5, |g| g == 1), Some(true), "moved in since");
    // One that could not have come so far since is not read again.
    let mut asked = Vec::new();
    assert_eq!(others_now(&[1, 3], age, here, |g| { asked.push(g); here(g) }, at, 2.5, |g| g == 1), Some(false));
    assert_eq!(asked, vec![1]);
    // A place that cannot be read now, or was never read, is not clear.
    let unread = |g: u32| if g == 2 { None } else { here(g) };
    assert_eq!(others_now(&[1, 2], age, here, unread, at, 2.5, |g| g == 1), None, "unreadable now");
    assert_eq!(others_now(&[1, 2], age, unread, unread, at, 2.5, |g| g == 1), None, "never read");
    // Two moves at once into the same spot before the places are read again:
    // the first car's old place, 300 m off, is no guide once it was moved.
    let read_at = std::time::Instant::now();
    let moved_at = Some(read_at + Duration::from_millis(10));
    let old = |g: u32| known_place(if g == 2 { v(300.0) } else { here(g) }, read_at, if g == 2 { moved_at } else { None });
    assert_eq!(others_now(&[1, 2, 3], age, old, here, at, 2.5, |g| g == 1), Some(true), "moved here at once since");
    assert_eq!(known_place(v(300.0), read_at, Some(read_at - Duration::from_millis(10))), v(300.0), "moved before the read");
    // The car itself unreadable is no matter.
    let own_unread = |g: u32| if g == 1 { None } else { here(g) };
    assert_eq!(others_now(&[1, 3], age, own_unread, own_unread, at, 2.5, |g| g == 1), Some(false));
}

pub fn set_coords(m: &Mod, entity: Guid, to: Vector3) -> Option<()> {
    moved(entity);
    game::teleport(m, entity, to)
}

/// Moves `entity` to `to` without ground-height adjustment while keeping active tasks
/// (`SET_ENTITY_COORDS_NO_OFFSET`, `keep_tasks = true`).
pub fn set_coords_no_offset(m: &Mod, entity: Guid, to: Vector3) -> Option<()> {
    moved(entity);
    let args = Args::new().guid(entity).vector(to).bool(true).bool(false).int(0).float(0.0);
    m.call(n::SET_ENTITY_COORDS_NO_OFFSET, &args).map(|_| ())
}

/// Aligns `entity` to `to` and `degrees` without ground-height adjustment while keeping tasks
/// (`_SET_ENTITY_COORDS_AND_HEADING_NO_OFFSET`, heading in radians).
pub fn set_coords_heading_no_offset(m: &Mod, entity: Guid, to: Vector3, degrees: f32) -> Option<()> {
    moved(entity);
    let args = Args::new()
        .guid(entity)
        .vector(to)
        .float(degrees.to_radians())
        .bool(true)
        .int(0)
        .float(0.0);
    m.call(n::_SET_ENTITY_COORDS_AND_HEADING_NO_OFFSET, &args).map(|_| ()).or_else(|| {
        set_coords_no_offset(m, entity, to)?;
        set_heading(m, entity, degrees)
    })
}

/// Headings: this build's natives take and give radians (0 north,
/// counter-clockwise; facing `(-sin h, cos h)`); sixm and larp-net speak
/// degrees, converted here.
pub fn set_heading(m: &Mod, entity: Guid, degrees: f32) -> Option<()> {
    m.call(n::SET_ENTITY_HEADING, &Args::new().guid(entity).float(degrees.to_radians())).map(|_| ())
}

/// `entity`'s heading in degrees, 0 to 360.
pub fn heading(m: &Mod, entity: Guid) -> Option<f32> {
    game::heading(m, entity).map(|r| r.to_degrees().rem_euclid(360.0))
}

/// `CREATE_VEHICLE(struct)`: a 60h-byte creation struct (+0 model, +20h
/// position, +30h heading in radians, +3Ah a flag the story sets), then a
/// u64 and a u32 (zero).
pub fn request_vehicle(m: &Mod, model: u64, at: Vector3, heading_degrees: f32, origin: &'static str, pending: usize) -> bool {
    let mut s = Packed::new(14);
    s.u64(0, model)
        .u64(0x18, 0xffff_ffff_0000_0000)
        .vector(0x20, at)
        .f32(0x30, heading_degrees.to_radians())
        .u64(0x38, 0xffff_ffff_0001_0000);
    s.u64(0x68, ID_BOX);
    let args = s.onto(Args::new());
    crate::spawn_trace::trace(m, crate::spawn_trace::Operation::Vehicle { origin, model, pending }, || m.call(n::CREATE_VEHICLE, &args).is_some())
}

/// `SET_VEHICLE_ON_GROUND_PROPERLY(vehicle, false, 0, false)` (this build's
/// four arguments): on its wheels, on the ground under it.
pub fn on_ground(m: &Mod, vehicle: Guid) -> bool {
    m.call(n::SET_VEHICLE_ON_GROUND_PROPERLY, &Args::new().guid(vehicle).bool(false).int(0).bool(false)).is_some_and(|r| r.bool())
}

pub fn exists(m: &Mod, entity: Guid) -> bool {
    existence(m, entity) == Some(true)
}

/// A failed native read is not proof that a bound vehicle disappeared.
pub fn existence(m: &Mod, entity: Guid) -> Option<bool> {
    m.call(n::DOES_ENTITY_EXIST,&Args::new().guid(entity)).map(|r|r.bool())
}

/// Keeps `ped` to its tasks: no reactions to the world (shots, threats,
/// bumps), its task kept, ours to delete.
pub fn make_obedient(m: &Mod, ped: Guid) {
    m.call(n::SET_ENTITY_AS_MISSION_ENTITY, &Args::new().guid(ped).bool(true).bool(true));
    m.call(n::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS, &Args::new().guid(ped).bool(true));
    m.call(n::SET_PED_KEEP_TASK, &Args::new().guid(ped).int(1));
    m.call(n::SET_PED_FLEE_ATTRIBUTES, &Args::new().guid(ped).int(0).int(0));
}

/// The game's `CRIMINAL` relationship group (joaat), one of the 64 groups
/// this build has (the table at title+0x92DAFF0; `HATES_PLAYER` is not one).
const CRIMINAL: u32 = 0xB94F_C338;

/// Lets the player fight `ped`. A ped made here starts in group 0xA448EF1C,
/// which the player likes (`GET_RELATIONSHIP_BETWEEN_PEDS` 2): the game's
/// lock-on and melee pass it by and punches did not land. In `CRIMINAL`
/// (relationship 0) they lock on and land (2026-12-07: 30, 30, 19 and a
/// knockout relayed). The game's AI then fights the player (melee combat,
/// 40 health off): the puppets clear that every tick ([`in_combat`]).
pub fn make_fightable(m: &Mod, ped: Guid) -> bool {
    let flag = m.call(n::SET_PED_CONFIG_FLAG, &Args::new().guid(ped).int(FLAG_COMPANION_FRIENDLY).bool(false)).is_some();
    m.call(n::SET_PED_RELATIONSHIP_GROUP_HASH, &Args::new().guid(ped).uint(CRIMINAL)).is_some() && flag
}

/// `IS_PED_IN_COMBAT(ped, nobody)` or `IS_PED_IN_MELEE_COMBAT(ped)`.
pub fn in_combat(m: &Mod, ped: Guid) -> bool {
    combat_read(m, ped).unwrap_or(false)
}

/// Only two negative reads establish that a retired player can be hidden.
pub(crate) fn combat_read(m: &Mod, ped: Guid) -> Option<bool> {
    let melee = m.call(n::IS_PED_IN_MELEE_COMBAT, &Args::new().guid(ped)).map(|r| r.bool());
    if melee == Some(true) { return Some(true); }
    let fighting = m.call(n::IS_PED_IN_COMBAT, &Args::new().guid(ped).guid(Guid::default())).map(|r| r.bool());
    match (melee, fighting) {
        (_, Some(true)) => Some(true),
        (Some(false), Some(false)) => Some(false),
        _ => None,
    }
}

/// The group a ped made by a script starts in, which the player likes. The
/// game's enter button then takes a passenger seat beside such a driver.
/// In `PLAYER` (0x6F0783F5, builds since PR 7) it drags the driver out, with
/// the same flags: 5 of 5 tries against 0 of 5 here (measured 2026-12-13).
pub(crate) const REL_GROUP_FRIEND: u32 = 0xA448_EF1C;

/// The player's own relationship group, `PLAYER` (joaat), the one the game's
/// people are strangers to.
pub(crate) const REL_GROUP_PLAYER: u32 = 0x6F07_83F5;

/// The relationship group `ped` is in, if it can be read.
pub(crate) fn group_of(m: &Mod, ped: Guid) -> Option<u32> {
    m.call(n::GET_PED_RELATIONSHIP_GROUP_HASH, &Args::new().guid(ped)).map(|r| r.uint())
}

/// Puts `ped` in `group`; whether the call ran.
pub(crate) fn set_group(m: &Mod, ped: Guid, group: u32) -> bool {
    m.call(n::SET_PED_RELATIONSHIP_GROUP_HASH, &Args::new().guid(ped).uint(group)).is_some()
}

/// `CPedConfigFlags` cleared/set for friendly remote drivers so non-story ped
/// models are never treated as hostile targets to carjack.
const FLAG_IS_ENEMY: i32 = 183;
const FLAG_COMPANION_FRIENDLY: i32 = 193;
const FLAG_HOSTILE_464: i32 = 464;

/// Marks `ped` as a friendly player companion ([`REL_GROUP_FRIEND`]
/// plus non-hostile config flags): the game's enter AI routes to a passenger
/// seat in a vehicle `ped` drives instead of carjacking seat -1, even when
/// `ped` uses a non-story NPC model.
pub fn make_liked(m: &Mod, ped: Guid) {
    set_occupant(m, ped, OccupantRelation::Entry);
}

/// Both profiles are local to the already-owned replica; never change a
/// relationship table or the local player's group.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum OccupantRelation {
    #[default]
    Entry,
    Shootable,
}

impl OccupantRelation {
    fn values(self) -> [u32; 4] {
        match self {
            Self::Entry => [REL_GROUP_FRIEND, 0, 1, 0],
            Self::Shootable => [CRIMINAL, 0, 0, 0],
        }
    }
}

pub(crate) fn set_occupant(m: &Mod, ped: Guid, relation: OccupantRelation) -> bool {
    let want = relation.values();
    let mut ok = true;
    for (id, value) in FRIEND_FLAGS.into_iter().zip(want[1..].iter().copied()) {
        ok &= m.call(n::SET_PED_CONFIG_FLAG, &Args::new().guid(ped).int(id).bool(value != 0)).is_some();
    }
    m.call(n::SET_PED_RELATIONSHIP_GROUP_HASH, &Args::new().guid(ped).uint(want[0])).is_some() && ok
}

const FRIEND_FLAGS: [i32; 3] = [FLAG_IS_ENEMY, FLAG_COMPANION_FRIENDLY, FLAG_HOSTILE_464];

pub(crate) fn friend_state(m: &Mod, ped: Guid) -> [Option<u32>; 4] {
    let group = m.call(n::GET_PED_RELATIONSHIP_GROUP_HASH, &Args::new().guid(ped)).map(|r| r.uint());
    let [a,b,c] = FRIEND_FLAGS.map(|id| m.call(n::GET_PED_CONFIG_FLAG,
        &Args::new().guid(ped).int(id).bool(true)).map(|r| u32::from(r.bool())));
    [group,a,b,c]
}

/// Only write known mismatches, and only count confirmed repairs.
pub(crate) fn repair_friend(m: &Mod, ped: Guid, relation: OccupantRelation) -> u8 {
    let want = relation.values();
    let before = friend_state(m, ped);
    let mut changed = 0u8;
    for i in [1usize, 2, 3, 0] {
        if before[i].is_none_or(|v| v == want[i]) { continue; }
        changed |= 1 << i;
        if i == 0 {
            m.call(n::SET_PED_RELATIONSHIP_GROUP_HASH, &Args::new().guid(ped).uint(want[i]));
        } else {
            m.call(n::SET_PED_CONFIG_FLAG, &Args::new().guid(ped).int(FRIEND_FLAGS[i-1]).bool(want[i] != 0));
        }
    }
    if changed == 0 { return 0; }
    for (i, value) in friend_state(m, ped).into_iter().enumerate() {
        if value != Some(want[i]) { changed &= !(1 << i); }
    }
    changed
}

/// The ragdoll a bullet starts (`SET_RAGDOLL_BLOCKING_FLAGS`). Checked live
/// 2026-12-14 on a player's copy: 15 of 15 bullets in 3.3 s landed with it,
/// and bits 2 and 4 made no difference. Blows and cars still knock it over.
const RAGDOLL_BULLET: i32 = 1;

/// Change only the bullet bit. The caller owns the matching rollback.
pub fn bullet_block(m: &Mod, ped: Guid, on: bool) -> bool {
    let native = if on { n::SET_RAGDOLL_BLOCKING_FLAGS } else { n::CLEAR_RAGDOLL_BLOCKING_FLAGS };
    m.call(native, &Args::new().guid(ped).int(RAGDOLL_BULLET)).is_some()
}

/// `TASK_GO_STRAIGHT_TO_COORD(ped, struct)`: +0 target, +10h speed (1 walk,
/// 2 run, 3 sprint), +14h time-out in ms (-1 none), +1Ch the distance to
/// slide into place, +20h the heading to end on (40000: any).
pub fn go_to(m: &Mod, ped: Guid, to: Vector3, speed: f32) -> Option<()> {
    let mut s = Packed::new(10);
    s.vector(0, to).f32(0x10, speed).i32(0x14, -1).f32(0x1C, 0.5).f32(0x20, 40000.0);
    m.call(n::TASK_GO_STRAIGHT_TO_COORD, &s.onto(Args::new().guid(ped))).map(|_| ())
}

/// `TASK_FOLLOW_NAV_MESH_TO_COORD`'s settings: unlike the go-straight
/// task's, passed by pointer (title+0x16DCF50 reads them). The title loads
/// +8 and +48h as aligned 16-byte vectors, so the settings start 8 bytes past
/// a 16-byte boundary (as they lie in a script's memory): a buffer 16-aligned
/// with the settings at its +8. Unset fields stay zero: +34h an entity guid
/// and +48h a point the walk is relative to, +5Ch a second guid, +70h a
/// pointer to more (none).
#[repr(C, align(16))]
struct NavMeshTo {
    bytes: [u8; 0x90],
}

/// Walks `ped` to `to` along the navigation mesh, around whatever is in the
/// way (`TASK_FOLLOW_NAV_MESH_TO_COORD(ped, &settings)`): +8 the target, +18h
/// the speed (1 walk, 2 run, 3 sprint), +1Ch flags, +20h a time-out in ms
/// (-1 none; 0 is refused), +24h how near counts as there, +2Ch the heading
/// to end on in radians (40000: any).
pub fn go_to_around(m: &Mod, ped: Guid, to: Vector3, speed: f32) -> Option<()> {
    const BASE: usize = 8;
    let mut n = NavMeshTo { bytes: [0; 0x90] };
    let mut put = |at: usize, b: &[u8]| n.bytes[BASE + at..BASE + at + b.len()].copy_from_slice(b);
    put(0x08, &to.x.to_le_bytes());
    put(0x0C, &to.y.to_le_bytes());
    put(0x10, &to.z.to_le_bytes());
    put(0x18, &speed.to_le_bytes());
    put(0x1C, &0i32.to_le_bytes());
    put(0x20, &(-1i32).to_le_bytes());
    put(0x24, &0.5f32.to_le_bytes());
    put(0x2C, &40000.0f32.to_le_bytes());
    let settings = n.bytes[BASE..].as_mut_ptr();
    m.call(n::TASK_FOLLOW_NAV_MESH_TO_COORD, &Args::new().guid(ped).ptr(settings)).map(|_| ())
}

/// `TASK_MELEE(&settings)`'s settings (title+0x44E1560 â†’ sub_1437C0880
/// reads them through the pointer): +0 the attacker's guid, +10h the
/// target's guid, +20h..+22h flags (zero: an attack the task picks), +24h a
/// melee move hash (zero: none), +40h more flags. Task type 122.
#[repr(C, align(16))]
struct MeleeSettings {
    bytes: [u8; 0x50],
}

/// `ped` attacks `target` once, the way the game's melee picks
/// (`TASK_MELEE`).
pub fn melee(m: &Mod, ped: Guid, target: Guid) -> Option<()> {
    let mut s = MeleeSettings { bytes: [0; 0x50] };
    s.bytes[0x00..0x08].copy_from_slice(&ped.low.to_le_bytes());
    s.bytes[0x08..0x10].copy_from_slice(&ped.high.to_le_bytes());
    s.bytes[0x10..0x18].copy_from_slice(&target.low.to_le_bytes());
    s.bytes[0x18..0x20].copy_from_slice(&target.high.to_le_bytes());
    m.call(n::TASK_MELEE, &Args::new().ptr(s.bytes.as_mut_ptr())).map(|_| ())
}

/// Whether `ped` is in a melee action now
/// (`IS_PED_PERFORMING_MELEE_ACTION(ped, -1, 0)`: with flags below zero
/// title+0x4BE73C0 asks only whether there is an action).
pub fn in_melee_action(m: &Mod, ped: Guid) -> bool {
    melee_level(m, ped).unwrap_or(false)
}

pub(crate) fn melee_level(m: &Mod, ped: Guid) -> Option<bool> {
    m.call(n::IS_PED_PERFORMING_MELEE_ACTION, &Args::new().guid(ped).int(-1).int(0)).map(|r| r.bool())
}

/// Who `ped`'s melee is aimed at (`GET_MELEE_TARGET_FOR_PED`).
pub fn melee_target(m: &Mod, ped: Guid) -> Option<Guid> {
    m.call(n::GET_MELEE_TARGET_FOR_PED, &Args::new().guid(ped)).map(|r| r.guid()).filter(|g| *g != Guid::default())
}

/// The damage the game's AI does in melee, as a share (1 normal, 0 none):
/// while connected only hits from players count, and puppets' swings do
/// nothing here.
pub fn ai_melee_damage(m: &Mod, share: Option<f32>) {
    match share {
        Some(v) => m.call(n::SET_AI_MELEE_WEAPON_DAMAGE_MODIFIER, &Args::new().float(v)),
        None => m.call(n::RESET_AI_MELEE_WEAPON_DAMAGE_MODIFIER, &Args::new()),
    };
}

/// The bit of `SET_ENTITY_PROOFS(entity, bits, false)` against blows. Checked
/// live 2026-12-14: a copy left to fight back took 10 a blow without it and
/// nothing with it, and went on stumbling under ours; what
/// `APPLY_DAMAGE_TO_PED` takes (a player's relayed hit) still goes through.
const PROOF_MELEE: i32 = 16;

/// Makes `ped` safe from the game's own blows, or not; its other proofs stay.
/// None: failed, Some(false): already so, Some(true): we changed it.
pub fn blow_proof(m: &Mod, ped: Guid, on: bool) -> Option<bool> {
    let now = m.call(n::_GET_ENTITY_PROOFS, &Args::new().guid(ped))?.int();
    let want = if on { now | PROOF_MELEE } else { now & !PROOF_MELEE };
    if want == now { return Some(false); }
    m.call(n::SET_ENTITY_PROOFS, &Args::new().guid(ped).int(want).bool(false))?;
    Some(true)
}

/// Whether `CRIMINAL` peds (the puppets, see [`make_fightable`]) can hurt
/// `ped`. A replayed swing is a real game punch: with only the AI melee
/// modifier at 0 one took 50 health (2026-12-07, 70 to 15 with a relayed
/// hit of 5).
///
/// Off only while one is replayed ([`crate::protection::accepted`]): the game
/// pairs no fight with a ped that cannot hurt the player. It took shoves
/// without stumbling and the blows never followed, in whichever group was
/// named here, and in no other (6 groups, fresh copies, live 2026-12-14).
pub fn puppets_can_hurt(m: &Mod, ped: Guid, can: bool) -> bool {
    m.call(
        n::SET_ENTITY_CAN_BE_DAMAGED_BY_RELATIONSHIP_GROUP,
        &Args::new().guid(ped).bool(can).uint(CRIMINAL),
    ).is_some()
}

/// Ends `ped`'s tasks the ordinary way (`CLEAR_PED_TASKS(ped, false, 0)`):
/// what it is doing winds down, unlike [`stop`].
pub fn end_tasks(m: &Mod, ped: Guid) {
    m.call(n::CLEAR_PED_TASKS, &Args::new().guid(ped).bool(false).int(0));
}

pub fn stop(m: &Mod, ped: Guid) -> Option<()> {
    m.call(n::CLEAR_PED_TASKS_IMMEDIATELY, &Args::new().guid(ped).bool(false).bool(true)).map(|_| ())
}

/// `SET_ENTITY_HEALTH(entity, health, killer, p3, p4)`.
pub fn set_health(m: &Mod, entity: Guid, health: i32) -> Option<()> {
    m.call(n::SET_ENTITY_HEALTH, &Args::new().guid(entity).int(health).guid(Guid::NONE).bool(false).int(0)).map(|_| ())
}

pub fn health(m: &Mod, entity: Guid) -> Option<i32> {
    game::health(m, entity)
}

/// Detach occupants before starting the retirement grace. None means a native
/// could not establish the state; true means detachment was needed this tick.
pub(crate) fn detach_for_retirement(m: &Mod, entity: Guid, vehicle: bool) -> Option<bool> {
    if vehicle {
        empty_vehicle(m, entity)
    } else if game::in_any_vehicle(m, entity)? {
        let at = game::coords(m, entity)?;
        moved(entity);
        game::teleport(m, entity, Vector3::new(at.x + 2.5, at.y, at.z + 0.5))?;
        Some(true)
    } else {
        Some(false)
    }
}

/// Submit final deletion after retirement. A consumed guid acknowledges the
/// request; physical destruction may finish later. Do not submit it repeatedly
/// while DOES_ENTITY_EXIST still sees the entity in the engine's destroy queue.
/// Newly attached occupants restart the grace in the collector.
pub fn delete(m: &Mod, entity: Guid, vehicle: bool) -> bool {
    try_delete(m, entity, vehicle) == Some(true)
}

/// None when no delete was attempted: leave the collector's budget for others.
pub(crate) fn try_delete(m: &Mod, entity: Guid, vehicle: bool) -> Option<bool> {
    if detach_for_retirement(m, entity, vehicle) != Some(false) { return None; }
    if !DELETES.lock().unwrap_or_else(|e| e.into_inner()).may_ask(entity, std::time::Instant::now()) { return None; }
    let mut var = entity;
    let native = if vehicle { n::DELETE_VEHICLE } else { n::DELETE_PED };
    Some(m.call(native, &Args::new().ptr(&raw mut var)).is_some() && var == Guid::NONE)
}

/// Asks for an object of ours to go; DELETE_OBJECT takes the id's address.
/// It clears the id even when it refuses, so that says nothing.
pub(crate) fn delete_object(m: &Mod, entity: Guid) {
    let _ = request_object_delete(m, entity);
}

#[derive(Clone, Copy)]
pub(crate) enum ObjectDeleteRequest { Sent, AwaitingPrior, NoReply }

/// Dispatch only. A return from the native is not proof that the object is gone.
pub(crate) fn request_object_delete(m: &Mod, entity: Guid) -> ObjectDeleteRequest {
    if !DELETES.lock().unwrap_or_else(|e| e.into_inner()).may_ask(entity, std::time::Instant::now()) {
        return ObjectDeleteRequest::AwaitingPrior;
    }
    let mut var = entity;
    if m.call(n::DELETE_OBJECT, &Args::new().ptr(&raw mut var)).is_some() {
        ObjectDeleteRequest::Sent
    } else {
        ObjectDeleteRequest::NoReply
    }
}

/// Every delete sixm asks the game for, lately. The game removes an entity
/// over several frames, and while it does the entity still exists, so a sweep
/// can find it again. A second request for a car is refused by the game, but
/// one for a person it is already tearing down crashes its delete drain
/// (title+0x24A5EEE, as GotTwoApples' traffic notes found for this build). So
/// nothing is asked twice within [`DeleteLedger::AGAIN_AFTER`].
static DELETES: std::sync::Mutex<DeleteLedger> = std::sync::Mutex::new(DeleteLedger::new());

pub(crate) struct DeleteLedger { asked: Vec<(Guid, std::time::Instant)> }
impl DeleteLedger {
    /// Long enough for the game to finish; a refused request is tried again after.
    pub(crate) const AGAIN_AFTER: std::time::Duration = std::time::Duration::from_secs(10);
    /// Bounded: the oldest request is forgotten first.
    const MAX: usize = 512;
    pub(crate) const fn new() -> Self { Self { asked: Vec::new() } }
    /// Whether `entity` may be asked for now, noting it if so.
    pub(crate) fn may_ask(&mut self, entity: Guid, now: std::time::Instant) -> bool {
        self.asked.retain(|(_, at)| now.saturating_duration_since(*at) < Self::AGAIN_AFTER);
        if self.asked.iter().any(|(g, _)| *g == entity) { return false; }
        if self.asked.len() >= Self::MAX { self.asked.remove(0); }
        self.asked.push((entity, now));
        true
    }
}

#[cfg(test)]
mod delete_ledger_tests {
    use super::*;
    use std::time::{Duration, Instant};
    #[test]
    fn an_entity_is_asked_for_once_until_the_wait_is_over() {
        let mut l = DeleteLedger::new();
        let t = Instant::now();
        let a = Guid { low: 1, high: 2 };
        let b = Guid { low: 3, high: 2 };
        assert!(l.may_ask(a, t));
        assert!(!l.may_ask(a, t + Duration::from_millis(500)));
        assert!(l.may_ask(b, t + Duration::from_millis(500)));
        assert!(!l.may_ask(a, t + Duration::from_secs(9)));
        assert!(l.may_ask(a, t + DeleteLedger::AGAIN_AFTER));
    }
    #[test]
    fn the_ledger_stays_bounded() {
        let mut l = DeleteLedger::new();
        let t = Instant::now();
        for i in 0..2000u64 { assert!(l.may_ask(Guid { low: i, high: 1 }, t)); }
        assert!(l.asked.len() <= DeleteLedger::MAX);
    }
}

/// Return ownership to the engine when unloading cannot keep a retirement
/// queue alive. The release native takes the full 128-bit guid by pointer.
pub(crate) fn release(m: &Mod, entity: Guid) {
    let mut var = entity;
    m.call(n::SET_ENTITY_AS_NO_LONGER_NEEDED, &Args::new().ptr(&raw mut var));
}

/// A point `ahead` metres in front of `entity`.
pub fn ahead_of(m: &Mod, entity: Guid, ahead: f32) -> Option<(Vector3, f32)> {
    let at = game::coords(m, entity)?;
    let h = heading(m, entity)?;
    let r = h.to_radians();
    Some((Vector3::new(at.x - r.sin() * ahead, at.y + r.cos() * ahead, at.z), h))
}

pub fn screen_faded_in(m: &Mod) -> bool {
    m.call(n::IS_SCREEN_FADED_IN, &Args::new()).is_some_and(|r| r.bool())
}

// ---- phase 2: what a player's state is read from, and what puppets are steered with

/// Metres a second.
pub fn speed(m: &Mod, entity: Guid) -> f32 {
    m.call(n::GET_ENTITY_SPEED, &Args::new().guid(entity)).map_or(0.0, |r| r.float())
}

/// `GET_ENTITY_VELOCITY(entity, 0)`.
pub fn velocity(m: &Mod, entity: Guid) -> Vector3 {
    velocity_read(m, entity).unwrap_or(Vector3::new(0.0, 0.0, 0.0))
}

pub fn velocity_read(m: &Mod, entity: Guid) -> Option<Vector3> {
    m.call(n::GET_ENTITY_VELOCITY, &Args::new().guid(entity).int(0)).map(|r| r.vector()).filter(|v| v.x.is_finite() && v.y.is_finite() && v.z.is_finite())
}

thread_local! {
    /// The one thing whose writes are counted ([`watch`]): `car_tune`'s grip
    /// trim follows the car the player drives. Every other write (the puppets
    /// move every remote car and person each frame) costs one compare.
    static WATCHED: std::cell::Cell<Option<Guid>> = const { std::cell::Cell::new(None) };
    /// How many times SixM moved the watched thing or set its velocity; it only
    /// ever goes up, also across a change of what is watched.
    static WRITES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Count SixM's writes to `entity` from now on, and to nothing else (none:
/// count nothing). Writes are counted on the thread that makes them, the
/// game's tick, where the trim reads them too.
pub fn watch(entity: Option<Guid>) {
    WATCHED.set(entity);
}

fn note_write(entity: Guid) {
    if WATCHED.get() == Some(entity) {
        WRITES.set(WRITES.get() + 1);
    }
}

/// A stamp of SixM's writes to `entity`, the thing [`watch`]ed (0 for anything
/// else): one that differs from the one read before says SixM moved it or set
/// its velocity since (`car_tune`'s grip trim drops its reading of a car then,
/// since the velocity jumped by SixM's hand).
pub fn write_stamp(entity: Guid) -> u64 {
    if WATCHED.get() == Some(entity) { WRITES.get() } else { 0 }
}

#[test]
fn only_the_watched_thing_has_its_writes_counted() {
    let (a, b) = (Guid { low: 1, high: 7 }, Guid { low: 2, high: 7 });
    watch(None);
    note_write(a);
    assert_eq!(write_stamp(a), 0, "nothing watched");
    watch(Some(a));
    let first = write_stamp(a);
    note_write(b);
    assert_eq!(write_stamp(a), first, "another thing's write");
    assert_eq!(write_stamp(b), 0);
    note_write(a);
    assert_ne!(write_stamp(a), first, "its own write");
    // However many other things are written, the watched one keeps its stamp.
    let now = write_stamp(a);
    for low in 0..1000 {
        note_write(Guid { low: 100 + low, high: 7 });
    }
    assert_eq!(write_stamp(a), now);
    // Watching another starts no lower: an old stamp never comes back.
    watch(Some(b));
    note_write(b);
    assert!(write_stamp(b) > now);
    watch(None);
    assert_eq!(write_stamp(b), 0);
}

/// True means the native dispatch ran, not that the physics body moved.
pub fn set_velocity(m: &Mod, entity: Guid, v: Vector3) -> bool {
    note_write(entity);
    m.call(n::SET_ENTITY_VELOCITY, &Args::new().guid(entity).vector(v)).is_some()
}

/// The vehicle `ped` is in or getting into (`GET_VEHICLE_PED_IS_USING(ped, 0)`).
pub fn vehicle_of(m: &Mod, ped: Guid) -> Option<Guid> {
    if !game::in_any_vehicle(m, ped).unwrap_or(false) {
        return None;
    }
    let g = m.call(n::GET_VEHICLE_PED_IS_USING, &Args::new().guid(ped).int(0))?.guid();
    g.is_some().then_some(g)
}

/// Who sits in `seat` (-1 the driver's).
pub fn ped_in_seat(m: &Mod, vehicle: Guid, seat: i32) -> Option<Guid> {
    seat_occupant(m, vehicle, seat).flatten()
}

/// Outer None = unreadable; Some(None) = confirmed empty.
pub fn seat_occupant(m: &Mod, vehicle: Guid, seat: i32) -> Option<Option<Guid>> {
    let g = m.call(n::GET_PED_IN_VEHICLE_SEAT, &Args::new().guid(vehicle).int(seat))?.guid();
    Some(g.is_some().then_some(g))
}

/// `SET_VEHICLE_STEER_BIAS(vehicle, angle)`: the front wheels, radians.
pub fn steer(m: &Mod, vehicle: Guid, angle: f32) {
    m.call(n::SET_VEHICLE_STEER_BIAS, &Args::new().guid(vehicle).float(angle));
}

/// title+0x4AAE900 checks seat + 1 < 16; +0x4DB6390 rejects indices > 15.
pub const MAX_SEATS: u8 = 16;
pub const MAX_PASSENGERS: i32 = MAX_SEATS as i32 - 1;

pub fn capped_passengers(n: i32) -> Option<i32> {
    (n >= 0).then_some(n.min(MAX_PASSENGERS))
}

/// Where a vehicle's total seat count came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeatCountSource {
    /// Authoritative `CVehicle::GetNumSeats` via `GET_VEHICLE_MAX_NUMBER_OF_PASSENGERS`.
    EngineLayout,
    /// `CModelInfo` seat count via `GET_VEHICLE_MODEL_NUMBER_OF_SEATS`.
    ModelInfo,
    /// Safe minimum for ground vehicles when layout queries fail.
    GroundFallback,
    /// Conservative fallback for non-ground vehicles when layout queries fail.
    SingleSeatFallback,
}

/// Resolves total seats (`1..=16`) from `CVehicle::GetNumSeats` (`max_passengers + 1`),
/// model-info seat count, and vehicle class fallback.
pub const fn resolve_seat_count(
    engine_passengers: Option<i32>,
    model_seats: Option<i32>,
    kind: crate::flight::Kind,
) -> (u8, SeatCountSource) {
    if let Some(p) = engine_passengers
        && p >= 0
    {
        return (if p >= MAX_PASSENGERS { MAX_SEATS } else { (p + 1) as u8 }, SeatCountSource::EngineLayout);
    }
    if let Some(n) = model_seats
        && n >= 1
    {
        return (if n > MAX_SEATS as i32 { MAX_SEATS } else { n as u8 }, SeatCountSource::ModelInfo);
    }
    if matches!(kind, crate::flight::Kind::Ground) {
        (2, SeatCountSource::GroundFallback)
    } else {
        (1, SeatCountSource::SingleSeatFallback)
    }
}

/// Authoritative total seats (`1..=16`) of `vehicle` from `CVehicle::GetNumSeats`
/// (`GET_VEHICLE_MAX_NUMBER_OF_PASSENGERS` + 1), with model-info and class fallbacks.
pub fn total_seats(m: &Mod, vehicle: Guid) -> (u8, SeatCountSource) {
    let engine_passengers = m
        .call(n::GET_VEHICLE_MAX_NUMBER_OF_PASSENGERS, &Args::new().guid(vehicle))
        .map(|r| r.int());
    if let Some(p) = engine_passengers.and_then(capped_passengers) {
        return ((p + 1) as u8, SeatCountSource::EngineLayout);
    }
    let model = model_of(m, vehicle);
    let model_seats = model.and_then(|mo| {
        m.call(n::GET_VEHICLE_MODEL_NUMBER_OF_SEATS, &Args::new().u64(mo))
            .map(|r| r.int())
    });
    let kind = model.map_or(crate::flight::Kind::Ground, |mo| crate::flight::kind(m, mo));
    resolve_seat_count(engine_passengers, model_seats, kind)
}

/// How many passengers `vehicle` takes (`0..=15`, from `CVehicle::GetNumSeats` up to 16 seats).
pub fn passenger_seats(m: &Mod, vehicle: Guid) -> i32 {
    i32::from(total_seats(m, vehicle).0.saturating_sub(1))
}

/// Designates `driver` as the exclusive driver of `vehicle` via
/// `SET_VEHICLE_EXCLUSIVE_DRIVER` (`CVehicleSeatManager::SetExclusiveDriver`).
/// While set, `CTaskEnterVehicle` routes friendly peds to passenger entry or
/// refuses driver-seat entry, preventing carjacking of a friend's vehicle.
pub fn set_exclusive_driver(m: &Mod, vehicle: Guid, driver: Guid) -> bool {
    let ok = m
        .call(n::SET_VEHICLE_EXCLUSIVE_DRIVER, &Args::new().guid(vehicle).guid(driver).int(0))
        .is_some();
    m.call(n::SET_VEHICLE_EXCLUSIVE_DRIVER, &Args::new().guid(vehicle).guid(Guid::NONE).int(1));
    ok
}

/// Clears both exclusive-driver slots on `vehicle` via
/// `CLEAR_VEHICLE_EXCLUSIVE_DRIVERS` (`CVehicleSeatManager::ClearExclusiveDrivers`),
/// falling back to clearing slots 0 and 1 via `SET_VEHICLE_EXCLUSIVE_DRIVER`
/// so normal driver-seat entry works once a remote driver leaves.
pub fn clear_exclusive_drivers(m: &Mod, vehicle: Guid) -> bool {
    if m.call(n::CLEAR_VEHICLE_EXCLUSIVE_DRIVERS, &Args::new().guid(vehicle)).is_some() {
        return true;
    }
    let s0 = m
        .call(n::SET_VEHICLE_EXCLUSIVE_DRIVER, &Args::new().guid(vehicle).guid(Guid::NONE).int(0))
        .is_some();
    let s1 = m
        .call(n::SET_VEHICLE_EXCLUSIVE_DRIVER, &Args::new().guid(vehicle).guid(Guid::NONE).int(1))
        .is_some();
    s0 || s1
}

#[cfg(test)]
mod seat_count_tests {
    use super::{SeatCountSource, resolve_seat_count};
    use crate::flight::Kind;

    #[test]
    fn seat_count_prefers_engine_then_model_then_class_up_to_sixteen() {
        assert_eq!(resolve_seat_count(Some(3), None, Kind::Ground), (4, SeatCountSource::EngineLayout));
        assert_eq!(resolve_seat_count(Some(0), None, Kind::Ground), (1, SeatCountSource::EngineLayout));
        assert_eq!(resolve_seat_count(Some(15), None, Kind::Plane), (16, SeatCountSource::EngineLayout));
        assert_eq!(resolve_seat_count(Some(i32::MAX), Some(6), Kind::Heli), (16, SeatCountSource::EngineLayout));
        assert_eq!(resolve_seat_count(Some(-1), Some(4), Kind::Ground), (4, SeatCountSource::ModelInfo));
        assert_eq!(resolve_seat_count(None, Some(16), Kind::Plane), (16, SeatCountSource::ModelInfo));
        assert_eq!(resolve_seat_count(None, Some(0), Kind::Ground), (2, SeatCountSource::GroundFallback));
        assert_eq!(resolve_seat_count(None, Some(17), Kind::Plane), (16, SeatCountSource::ModelInfo));
        assert_eq!(resolve_seat_count(None, None, Kind::Boat), (1, SeatCountSource::SingleSeatFallback));
    }
}

/// `TASK_ENTER_VEHICLE(ped, vehicle, no time limit, seat, walking pace, 1)`:
/// walks to that seat's door, opens it and sits.
pub fn board(m: &Mod, ped: Guid, vehicle: Guid, seat: i32) {
    m.call(n::TASK_ENTER_VEHICLE, &Args::new().guid(ped).guid(vehicle).int(-1).int(seat).float(1.0).int(1));
}

/// How fast `entity` spins (`_GET_ENTITY_ANGULAR_VELOCITY`): world axes,
/// rad/s, z is yaw (+ turns the heading up).
pub fn angular_velocity(m: &Mod, entity: Guid) -> Option<Vector3> {
    m.call(n::_GET_ENTITY_ANGULAR_VELOCITY, &Args::new().guid(entity)).map(|r| r.vector())
        .filter(|v| v.x.is_finite() && v.y.is_finite() && v.z.is_finite())
}

/// Sets how fast `entity` spins (`_SET_ENTITY_ANGULAR_VELOCITY`): world
/// axes, rad/s. Like a velocity it lasts a physics step or two against the
/// tyres, so a follower sets it every tick.
pub fn set_angular_velocity(m: &Mod, entity: Guid, w: Vector3) -> bool {
    m.call(n::_SET_ENTITY_ANGULAR_VELOCITY, &Args::new().guid(entity).vector(w)).is_some()
}

/// `SET_PED_INTO_VEHICLE(ped, vehicle, seat)`: at once, no animation.
/// Never for a ped that is ragdolled or dead, or into a wrecked car: a copy
/// that crashed threw its driver out, and seating the ped mid-fall faulted
/// in the title and took the game down (2026-12-11). Such a ped is put back
/// on a later try, once it is up. False when it was not tried.
pub fn put_in(m: &Mod, ped: Guid, vehicle: Guid, seat: i32) -> bool {
    try_put_in(m, ped, vehicle, seat) == Some(true)
}

/// Only a guard hold pauses boarding (None). Failed preconditions are
/// untried; a call sent to a disabled host native is still a try.
pub(crate) fn try_put_in(m: &Mod, ped: Guid, vehicle: Guid, seat: i32) -> Option<bool> {
    // Gone (or queued for destruction) counts as dead: its guid is stale.
    let dead = |e: Guid| existence(m, e) != Some(true)
        || m.call(n::IS_ENTITY_DEAD, &Args::new().guid(e)).is_none_or(|r| r.bool());
    if !seatable(is_ragdoll(m, ped), dead(ped), dead(vehicle)) {
        return Some(false);
    }
    let held = crate::limp_guard::held(n::SET_PED_INTO_VEHICLE, ped, || {
        m.call(n::SET_PED_INTO_VEHICLE, &Args::new().guid(ped).guid(vehicle).int(seat));
    });
    (!held).then_some(true)
}

/// A ped may be put in a seat only while up and alive, into a car that is
/// not wrecked (an unreadable answer counts as dead).
fn seatable(ragdoll: bool, ped_dead: bool, car_dead: bool) -> bool {
    !ragdoll && !ped_dead && !car_dead
}

#[cfg(test)]
#[test]
fn a_falling_or_dead_ped_is_never_seated() {
    assert!(seatable(false, false, false));
    assert!(!seatable(true, false, false));
    assert!(!seatable(false, true, false));
    assert!(!seatable(false, false, true));
}

/// The weapon in `ped`'s hand: `GET_CURRENT_PED_WEAPON(ped, &hash, 0, true)`
/// (a 32-bit hash; unarmed is 5595784f), else the held one.
pub fn weapon(m: &Mod, ped: Guid) -> u64 {
    let mut out = 0u64;
    let ok = m.call(n::GET_CURRENT_PED_WEAPON, &Args::new().guid(ped).ptr(&raw mut out).int(0).bool(true)).is_some_and(|r| r.bool());
    if ok && out != 0 {
        return out & 0xffff_ffff;
    }
    m.call(n::_GET_PED_CURRENT_HELD_WEAPON, &Args::new().guid(ped)).map_or(0, |r| u64::from(r.uint()))
}

/// The places a ped carries a weapon that are looked at. A drawn one was at
/// 0 and a stowed rifle at 9 (live 2026-12-16); none was seen past that.
const CARRIED_AT: std::ops::Range<i32> = 0..25;

/// Where `weapon` is carried, given what each place holds.
fn carried_at(weapon: u64, holds: impl Fn(i32) -> Option<u64>) -> Option<i32> {
    CARRIED_AT.into_iter().find(|&at| holds(at) == Some(weapon))
}

#[test]
fn a_weapon_is_found_in_the_hand_or_stowed() {
    let holds = |at| match at { 0 => Some(0x29e4_8687), 2 => Some(0x6370_1876), 9 => Some(0x13a8_dc79), _ => None };
    assert_eq!(carried_at(0x29e4_8687, holds), Some(0));
    assert_eq!(carried_at(0x13a8_dc79, holds), Some(9));
    assert_eq!(carried_at(0x362c_337e, holds), None);
}

/// Off with `SIXM_NO_CARRIED_WEAPONS=1`: ours aren't sent and copies keep
/// whatever they were handed, as before carried weapons were shared.
pub fn carried_off() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var("SIXM_NO_CARRIED_WEAPONS").as_deref() == Ok("1"))
}

/// Every weapon `ped` carries, in the hand or stowed, as the game says at
/// each carry place: 32-bit hashes, without unarmed. None when the game
/// answered at no place (no ped, or not now).
pub fn carried(m: &Mod, ped: Guid) -> Option<Vec<u32>> {
    let mut answered = false;
    let mut out = Vec::new();
    for at in CARRIED_AT {
        let mut hash = 0u64;
        let r = m.call(n::GET_CURRENT_PED_WEAPON, &Args::new().guid(ped).ptr(&raw mut hash).int(at).bool(false));
        answered |= r.is_some();
        if r.is_some_and(|r| r.bool()) {
            let w = (hash & 0xffff_ffff) as u32;
            if w != 0 && u64::from(w) != UNARMED { out.push(w); }
        }
    }
    answered.then(|| larp_net::proto::carried_list(out))
}

/// Takes `weapon` from `ped`, in the hand or stowed. None: it carries none
/// that could be found; false: the game would not say which one it is.
/// `_REMOVE_WEAPON_FROM_PED_BY_GUID(ped, &guid, 0)`, checked live.
pub fn remove_weapon(m: &Mod, ped: Guid, weapon: u64) -> Option<bool> {
    let at = carried_at(weapon, |at| {
        let mut hash = 0u64;
        m.call(n::GET_CURRENT_PED_WEAPON, &Args::new().guid(ped).ptr(&raw mut hash).int(at).bool(false))
            .is_some_and(|r| r.bool())
            .then_some(hash & 0xffff_ffff)
    })?;
    // The item's guid: two words were seen written, room is left for more.
    let mut guid = [0u64; 8];
    let known = m
        .call(n::GET_PED_WEAPON_GUID_AT_ATTACH_POINT, &Args::new().guid(ped).ptr(guid.as_mut_ptr()).int(at).int(0))
        .is_some_and(|r| r.bool());
    Some(known && m.call(n::_REMOVE_WEAPON_FROM_PED_BY_GUID, &Args::new().guid(ped).ptr(guid.as_mut_ptr()).int(0)).is_some())
}

/// Puts `weapon` in `ped`'s hand; false while the ped does not have it yet,
/// having asked for it (it arrives some frames later: call again). Checked live.
pub fn set_weapon(m: &Mod, ped: Guid, weapon: u64) -> bool {
    equip(m, ped, weapon, true)
}

/// When polling the same request, never give it a second time.
pub(crate) fn equip(m: &Mod, ped: Guid, weapon: u64, request: bool) -> bool {
    let has = m.call(n::HAS_PED_GOT_WEAPON, &Args::new().guid(ped).int(weapon as i32).int(0).bool(false)).is_some_and(|r| r.bool());
    if has {
        m.call(n::SET_CURRENT_PED_WEAPON, &Args::new().guid(ped).int(weapon as i32).int(1).int(0).int(0).int(0).int(0));
    } else if request && weapon != 0 && weapon != UNARMED {
        give_weapon(m, ped, weapon as u32);
    }
    has
}

/// Gives `ped` a weapon with no ammo (a puppet's shots are not from its own
/// magazine). The title takes a 48-byte descriptor in six slots: the weapon at
/// slot 2's low half, the rest zero; then a pointer and an int, both zero.
/// Checked live: 119 of the 168 weapons arrive this way; asking for ammo
/// refuses those that take none.
pub fn give_weapon(m: &Mod, ped: Guid, weapon: u32) {
    m.call(n::_GIVE_WEAPON_TO_PED_BY_DESCRIPTOR, &give_args(ped, weapon));
}

/// The last slot is the type of the result object the native makes, as on
/// the create natives ([`ID_BOX`]). Left 0, the title's sweep of script memory
/// steps by too small a size and lands inside the object; where the word there
/// isn't zero it reads it as a header and faults. The PS5 port's author caught
/// it there (game+0x2c070e4, garbage collector, 2026-12-18): 0 crashed, ID_BOX
/// held through 256 checked gives. Not seen on PC yet, but the same call.
fn give_args(ped: Guid, weapon: u32) -> Args {
    Args::new().guid(ped).u64(0).u64(0).u64(weapon.into()).u64(0).u64(0).u64(0).u64(0).u64(ID_BOX)
}

#[cfg(test)]
mod give_weapon_tests {
    use super::*;
    #[test]
    fn a_weapon_is_given_with_the_id_box_as_its_result_type() {
        let args = give_args(Guid::default(), 0x1b06d571);
        let s = args.slots();
        assert_eq!(s.last().copied(), Some(ID_BOX));
        assert!(s.contains(&0x1b06d571));
    }
}

/// The ammo type of `weapon` as `ped` has it; none for one that takes no
/// ammo, or that they don't carry.
fn ammo_kind(m: &Mod, ped: Guid, weapon: u32) -> Option<u32> {
    m.call(n::GET_PED_AMMO_TYPE_FROM_WEAPON, &Args::new().guid(ped).uint(weapon)).map(|r| r.uint()).filter(|kind| *kind != 0)
}

/// The most ammo `ped` may carry for `weapon`, when the game says it.
fn most_ammo(m: &Mod, ped: Guid, weapon: u32) -> Option<i32> {
    let mut most = 0i32;
    m.call(n::GET_MAX_AMMO, &Args::new().guid(ped).ptr(&raw mut most).uint(weapon));
    (most > 0).then_some(most)
}

/// How much ammo `ped` has for `weapon`, the magazine included, and the most
/// they may carry.
pub fn ammo_of(m: &Mod, ped: Guid, weapon: u32) -> Option<(i32, Option<i32>)> {
    let kind = ammo_kind(m, ped, weapon)?;
    let count = m.call(n::GET_PED_AMMO_BY_TYPE, &Args::new().guid(ped).uint(kind))?.int();
    (count >= 0).then(|| (count, most_ammo(m, ped, weapon)))
}

/// Raises the ammo for `weapon`'s ammo type to `amount`, or with none to the
/// most the ped may carry (the game never lowers it this way). From Kerosene's `fillAmmo` (docs/CREDITS.md):
/// 9999, which the game cuts to its own limit, when that can't be read.
/// False for a weapon that takes no ammo (a knife, a bat), and when the count
/// didn't change (it already had that much or more).
pub fn fill_ammo(m: &Mod, ped: Guid, weapon: u32, amount: Option<i32>) -> bool {
    let Some(kind) = ammo_kind(m, ped, weapon) else { return false };
    let amount = amount.unwrap_or_else(|| most_ammo(m, ped, weapon).unwrap_or(9999));
    // The game only ever raises the count this way (80 stays 80 when 5 is asked), so
    // true means it changed: read before and after where the count can be read.
    let count = || m.call(n::GET_PED_AMMO_BY_TYPE, &Args::new().guid(ped).uint(kind)).map(|r| r.int());
    let before = count();
    if m.call(n::SET_PED_AMMO_BY_TYPE, &Args::new().guid(ped).uint(kind).int(amount).int(0)).is_none() {
        return false;
    }
    match (before, count()) {
        (Some(was), Some(now)) => now != was,
        _ => true,
    }
}

/// How far along the camera's view the aim point is taken to be (m).
const AIM_REACH: f32 = 60.0;

/// The player's weapon bits (aiming, shooting, reloading) and, while aiming
/// or shooting, the point aimed at: along the rendered camera's view.
pub fn aim_state(m: &Mod, ped: Guid, shot: bool) -> (u16, [f32; 3]) {
    use larp_net::flags as f;
    let mut bits = 0;
    if m.call(n::IS_PLAYER_FREE_AIMING, &Args::new().int(0)).is_some_and(|r| r.bool()) {
        bits |= f::AIMING;
    }
    if shot || shooting(m, ped) {
        bits |= f::SHOOTING;
    }
    if m.call(n::IS_PED_RELOADING, &Args::new().guid(ped)).is_some_and(|r| r.bool()) {
        bits |= f::RELOADING;
    }
    if bits & (f::AIMING | f::SHOOTING) == 0 {
        return (bits, [0.0; 3]);
    }
    let Some((from, pitch, heading)) = view(m) else { return (bits, [0.0; 3]) };
    let ahead = forward(pitch, heading);
    (bits, [from.x + ahead[0] * AIM_REACH, from.y + ahead[1] * AIM_REACH, from.z + ahead[2] * AIM_REACH])
}

/// Where the rendered camera is and which way it looks: radians (x pitch, z
/// heading, as the game gives them), and the field of view in degrees.
pub struct Camera {
    pub at: Vector3,
    pub pitch: f32,
    pub heading: f32,
    pub fov: f32,
}

/// The rendered camera's place, pitch and heading (radians), or None before the game answers.
fn view(m: &Mod) -> Option<(Vector3, f32, f32)> {
    let at = m.call(n::GET_FINAL_RENDERED_CAM_COORD, &Args::new())?.vector();
    let rot = m.call(n::GET_FINAL_RENDERED_CAM_ROT, &Args::new().int(2))?.vector();
    Some((at, rot.x, rot.z))
}

/// The rendered camera ([`Camera`]), or None before the game answers.
pub fn camera(m: &Mod) -> Option<Camera> {
    let (at, pitch, heading) = view(m)?;
    let fov = m.call(n::GET_FINAL_RENDERED_CAM_FOV, &Args::new())?.float();
    Some(Camera { at, pitch, heading, fov })
}

/// The unit vector a camera with this pitch and heading (radians) looks along.
pub fn forward(pitch: f32, heading: f32) -> [f32; 3] {
    [-heading.sin() * pitch.cos(), heading.cos() * pitch.cos(), pitch.sin()]
}

/// Whether `ped` fires this frame (true only on the frames a shot leaves).
pub fn shooting(m: &Mod, ped: Guid) -> bool {
    m.call(n::IS_PED_SHOOTING, &Args::new().guid(ped)).is_some_and(|r| r.bool())
}

/// Bare hands, and the pistol shown when a shooter's weapon is not known
/// (weapon hashes from the title's weapon table, `tools/natives/weapons.txt`).
pub(crate) const UNARMED: u64 = 0x5595_784f;
const PISTOL: u64 = 0x362c_337e;

/// The weapon groups whose shots are bullets, as `GET_WEAPONTYPE_GROUP`
/// answers them (hashes of the groups' names): pistols, revolvers, SMGs,
/// machine guns, rifles, shotguns and snipers. Melee, thrown, launchers, the
/// stun gun and anything not known are not fired as a bullet.
const GUN_GROUPS: [u32; 7] = [0x18d5_fa97, 0xbe5b_8969, 0xc6e9_a5c5, 0x451b_04bc, 0x39d5_c192, 0x3343_1399, 0xb7bb_d827];

/// Whether a weapon of `group` fires bullets.
pub(crate) fn fires_bullets(group: u32) -> bool {
    GUN_GROUPS.contains(&group)
}

/// The most weapons whose group is kept (the game has about 170).
const GROUPS_KEPT: usize = 256;

/// Each weapon's group, asked once (the answer never changes).
static GROUPS: std::sync::Mutex<Option<std::collections::HashMap<u32, u32>>> = std::sync::Mutex::new(None);

/// Whether `weapon` fires bullets, by its group; false when the game gives none.
fn is_gun(m: &Mod, weapon: u32) -> bool {
    let mut groups = GROUPS.lock().unwrap_or_else(|e| e.into_inner());
    let groups = groups.get_or_insert_with(std::collections::HashMap::new);
    let group = match groups.get(&weapon) {
        Some(&g) => g,
        None => {
            let Some(r) = m.call(n::GET_WEAPONTYPE_GROUP, &Args::new().int(weapon as i32)) else { return false };
            let g = r.int() as u32;
            // 0 (no group: not a weapon, or one still loading) is asked again.
            // Weapon ids come from other players: at most GROUPS_KEPT are kept.
            if g != 0 && groups.len() < GROUPS_KEPT {
                groups.insert(weapon, g);
            }
            g
        }
    };
    fires_bullets(group)
}

/// A shot that is only seen and heard: from `ped`'s chest to `at`, with no
/// damage (the shooter's game decides what it hit). Only guns' shots are
/// shown: a melee, thrown, launcher or unknown weapon fired as a bullet is no
/// shot of that weapon, and the PS5 port's games crashed within minutes on a
/// busy server while every weapon was (none did with guns only).
pub fn shoot(m: &Mod, ped: Guid, at: Vector3, weapon: u64) {
    let weapon = if weapon == 0 || weapon == UNARMED { PISTOL } else { weapon };
    if !is_gun(m, weapon as u32) { return }
    let Some(p) = game::coords(m, ped) else { return };
    let (dx, dy) = (at.x - p.x, at.y - p.y);
    let flat = dx.hypot(dy).max(0.001);
    let from = Vector3::new(p.x + dx / flat * 0.7, p.y + dy / flat * 0.7, p.z + 0.45);
    m.call(
        n::SHOOT_SINGLE_BULLET_BETWEEN_COORDS,
        &Args::new().vector(from).vector(at).int(0).bool(true).int(if weapon == 0 || weapon == UNARMED { PISTOL } else { weapon } as i32).guid(ped).bool(true).float(-1.0).bool(false),
    );
}

#[cfg(test)]
mod shot_weapon_tests {
    use super::fires_bullets;

    /// The 32 weapons players held on a busy server, with the groups the
    /// game gave them (measured 2026-12-17), plus bare hands: 24 guns, 9 not.
    const SEEN: [(u32, u32); 33] = [
        (0x01b4_2dd9, 0x39d5_c192), (0x13a8_dc79, 0xb7bb_d827), (0x1fef_3cbd, 0x9928_27f7), (0x25ea_e03c, 0x5c4c_5883),
        (0x298d_4e30, 0x39d5_c192), (0x29e4_8687, 0xd493_21d4), (0x29eb_8ae0, 0x18d5_fa97), (0x2e40_179c, 0x3343_1399),
        (0x362c_337e, 0x18d5_fa97), (0x3a7f_4de1, 0x3343_1399), (0x3b20_9582, 0xc6e9_a5c5), (0x3db0_3763, 0xb7bb_d827),
        (0x40c2_bfb8, 0xbe5b_8969), (0x5875_b5dc, 0x18d5_fa97), (0x58a6_daa2, 0x18d5_fa97), (0x5dd5_e66d, 0x39d5_c192),
        (0x5ddf_8e20, 0x9928_27f7), (0x5ea6_e528, 0xc6e9_a5c5), (0x6370_1876, 0x18d5_fa97), (0x6390_0e61, 0xbe5b_8969),
        (0x78f7_8bad, 0xc6e9_a5c5), (0x817f_229b, 0xc6e9_a5c5), (0xa120_af7b, 0xc715_f939), (0xa13b_cf8e, 0x39d5_c192),
        (0xa856_495a, 0xd493_21d4), (0xb371_b958, 0x39d5_c192), (0xc24e_18bf, 0x5c4c_5883), (0xc4e9_d4ed, 0xb7bb_d827),
        (0xcf33_9c0d, 0x39d5_c192), (0xedda_1bf8, 0xc6e9_a5c5), (0xf238_661c, 0x3343_1399), (0xf591_e1d5, 0x2926_8262),
        (0x5595_784f, 0xa00f_c1e4),
    ];

    #[test]
    fn only_guns_fire_bullets() {
        let guns: Vec<u32> = SEEN.iter().filter(|(_, g)| fires_bullets(*g)).map(|(w, _)| *w).collect();
        assert_eq!(guns.len(), 24);
        // Bats, sticky bomb, grenade, launchers, stun gun, the unknown group, bare hands.
        for w in [0x29e4_8687, 0xa856_495a, 0x25ea_e03c, 0xc24e_18bf, 0x1fef_3cbd, 0x5ddf_8e20, 0xf591_e1d5, 0xa120_af7b, 0x5595_784f] {
            assert!(!guns.contains(&w), "{w:x}");
        }
        assert!(guns.contains(&super::PISTOL.try_into().unwrap()));
    }
}

/// `TASK_GO_TO_COORD_WHILE_AIMING_AT_COORD` (title+0x44C5F80): the ped
/// goes to `to` with its weapon raised at `aim`, without firing. Slots: ped,
/// destination, aim point, speed, how close is there, then 1 and flag 16
/// (found by trying: without both the weapon is only held low), one left off,
/// and no entity to go to.
///
/// The task ends on arriving, and the weapon drops with it: to aim standing
/// still, the destination is one the ped cannot reach ([`STAND`] above it,
/// with `near` 0: how close counts is measured flat, so any more is there).
pub fn go_aiming(m: &Mod, ped: Guid, to: Vector3, aim: Vector3, speed: f32, near: f32) -> Option<()> {
    let args = Args::new().guid(ped).vector(to).vector(aim).float(speed).float(near).int(1).int(16).int(0).u64(0).u64(0);
    m.call(n::TASK_GO_TO_COORD_WHILE_AIMING_AT_COORD, &args).map(|_| ())
}

/// How far above a standing ped its unreachable destination is (m).
pub const STAND: f32 = 5.0;

/// Crouches `ped` for `ms`.
pub fn duck(m: &Mod, ped: Guid, ms: i32) {
    m.call(n::TASK_DUCK, &Args::new().guid(ped).int(ms));
}

/// larp-net's movement bits for `ped`.
pub fn move_flags(m: &Mod, ped: Guid) -> u16 {
    use larp_net::flags as f;
    let is = |native: u64| m.call(native, &Args::new().guid(ped)).is_some_and(|r| r.bool());
    let mut bits = 0;
    if is(n::IS_PED_SPRINTING) {
        bits |= f::SPRINTING;
    } else if is(n::IS_PED_RUNNING) {
        bits |= f::RUNNING;
    } else if is(n::IS_PED_WALKING) {
        bits |= f::WALKING;
    }
    bits
}

/// [`go_to`] ending on `heading` (degrees).
pub fn go_to_facing(m: &Mod, ped: Guid, to: Vector3, speed: f32, heading: f32) -> Option<()> {
    let mut s = Packed::new(10);
    s.vector(0, to).f32(0x10, speed).i32(0x14, -1).f32(0x1C, 0.25).f32(0x20, heading.to_radians());
    m.call(n::TASK_GO_STRAIGHT_TO_COORD, &s.onto(Args::new().guid(ped))).map(|_| ())
}

/// Puts occupants beside the vehicle. Inspect every reported passenger seat;
/// an unavailable seat read is not evidence that the vehicle is empty.
pub fn empty_vehicle(m: &Mod, vehicle: Guid) -> Option<bool> {
    let count = m.call(n::GET_VEHICLE_MAX_NUMBER_OF_PASSENGERS, &Args::new().guid(vehicle))?.int();
    let count = capped_passengers(count)?;
    let mut occupants = Vec::new();
    for seat in -1..count {
        let ped = m.call(n::GET_PED_IN_VEHICLE_SEAT, &Args::new().guid(vehicle).int(seat))?.guid();
        if ped.is_some() { occupants.push(ped); }
    }
    if occupants.is_empty() { return Some(false); }
    // Seat ownership can change after the collector's earlier snapshot.
    // Never eject the local player to make a pending deletion proceed.
    let player = game::player_ped(m)?;
    if occupants.contains(&player) { return None; }
    let at = game::coords(m, vehicle)?;
    let heading = heading(m, vehicle).unwrap_or(0.0).to_radians();
    // Two and a half metres to the vehicle's left.
    let beside = Vector3::new(at.x - heading.cos() * 2.5, at.y - heading.sin() * 2.5, at.z + 0.5);
    // A held driver must not strand passengers. Never infer an empty car
    // from this pass, even when all the moves were accepted.
    let mut detached = Some(true);
    for ped in occupants {
        moved(ped);
        if game::teleport(m, ped, beside).is_none() { detached = None; }
    }
    detached
}

// ---- the rest of phase 2's state: rotation, seats, jumps

/// `GET_ENTITY_ROTATION(entity, 2)`: (pitch, roll, yaw) in degrees, by the
/// title's own rotation order 2.
pub fn rotation(m: &Mod, entity: Guid) -> Option<Vector3> {
    let r = m.call(n::GET_ENTITY_ROTATION, &Args::new().guid(entity).int(2))?.vector();
    Some(Vector3::new(r.x.to_degrees(), r.y.to_degrees(), r.z.to_degrees()))
}

/// `SET_ENTITY_ROTATION(entity, rotation, 2, true)` from (pitch, roll, yaw)
/// in degrees (the native takes radians, like the headings).
pub fn set_rotation(m: &Mod, entity: Guid, degrees: Vector3) {
    let r = Vector3::new(degrees.x.to_radians(), degrees.y.to_radians(), degrees.z.to_radians());
    m.call(n::SET_ENTITY_ROTATION, &Args::new().guid(entity).vector(r).int(2).bool(true));
}

/// The seat `ped` sits in in `vehicle` (-1 the driver's), if any.
pub fn seat_of(m: &Mod, ped: Guid, vehicle: Guid) -> Option<i8> {
    let passengers = passenger_seats(m, vehicle);
    (-1..passengers).find(|&seat| ped_in_seat(m, vehicle, seat) == Some(ped)).map(|s| s as i8)
}

pub fn is_jumping(m: &Mod, ped: Guid) -> bool {
    m.call(n::IS_PED_JUMPING, &Args::new().guid(ped)).is_some_and(|r| r.bool())
}

pub fn is_climbing(m: &Mod, ped: Guid) -> bool {
    m.call(n::IS_PED_CLIMBING, &Args::new().guid(ped)).is_some_and(|r| r.bool())
}

pub fn is_vaulting(m: &Mod, ped: Guid) -> bool {
    m.call(n::IS_PED_VAULTING, &Args::new().guid(ped)).is_some_and(|r| r.bool())
}

pub fn is_falling(m: &Mod, ped: Guid) -> bool {
    m.call(n::IS_PED_FALLING, &Args::new().guid(ped)).is_some_and(|r| r.bool())
}

pub fn is_in_air(m: &Mod, entity: Guid) -> bool {
    m.call(n::IS_ENTITY_IN_AIR, &Args::new().guid(entity)).is_some_and(|r| r.bool())
}

pub fn is_swimming(m: &Mod, ped: Guid) -> bool {
    m.call(n::IS_PED_SWIMMING, &Args::new().guid(ped)).is_some_and(|r| r.bool())
        || m.call(n::IS_PED_SWIMMING_UNDER_WATER, &Args::new().guid(ped)).is_some_and(|r| r.bool())
}

/// `TASK_JUMP(ped)`: this build's takes the ped alone (title+0x44C6EF0).
pub fn jump(m: &Mod, ped: Guid) -> bool {
    m.call(n::TASK_JUMP, &Args::new().guid(ped)).is_some()
}

/// `TASK_CLIMB(ped, true)`: starts a climb or vault (`CTaskJump` climb flag).
pub fn climb(m: &Mod, ped: Guid) -> bool {
    m.call(n::TASK_CLIMB, &Args::new().guid(ped).bool(true)).is_some()
}

/// Whether `ped` is crouched. No native says so in this build (no
/// IS_PED_DUCKING or stealth natives): see `CROUCH_FLAG`.
pub fn is_crouching(m: &Mod, ped: Guid) -> bool {
    CROUCH_FLAG.is_some_and(|flag| m.call(n::GET_PED_CONFIG_FLAG, &Args::new().guid(ped).int(flag).bool(true)).is_some_and(|r| r.bool()))
}

/// The ped config flag that is on while crouched, once found (None: not known).
pub const CROUCH_FLAG: Option<i32> = None;

/// `GET_PED_CONFIG_FLAG(ped, flag, true)`.
pub fn config_flag(m: &Mod, ped: Guid, flag: i32) -> bool {
    m.call(n::GET_PED_CONFIG_FLAG, &Args::new().guid(ped).int(flag).bool(true)).is_some_and(|r| r.bool())
}

// ---- phase 3: fighting and the shared world

/// Whether `victim` was hurt by `by` since its damage was last cleared
/// (`HAS_ENTITY_BEEN_DAMAGED_BY_ENTITY(victim, by, true, true)`).
pub fn damaged_by(m: &Mod, victim: Guid, by: Guid) -> bool {
    m.call(n::HAS_ENTITY_BEEN_DAMAGED_BY_ENTITY, &Args::new().guid(victim).guid(by).bool(true).bool(true)).is_some_and(|r| r.bool())
}

pub fn clear_damage(m: &Mod, entity: Guid) {
    m.call(n::CLEAR_ENTITY_LAST_DAMAGE_ENTITY, &Args::new().guid(entity));
}

pub fn set_max_health(m: &Mod, entity: Guid, health: i32) {
    m.call(n::SET_ENTITY_MAX_HEALTH, &Args::new().guid(entity).int(health));
}

/// `_GET_PED_TOTAL_ARMOUR(ped)`: the armour a ped wears, in the game's own
/// number, 0 when none. Unnamed in our list (title+0x4bcda20, slots `q q` ->
/// `f`); its name and hash are from the community gta6-hash-database
/// (github.com/NotHGM/gta6-hash-database).
const GET_PED_TOTAL_ARMOUR: u64 = 0x6FC6_758E_4241_EB7C;

pub fn armour(m: &Mod, ped: Guid) -> Option<f32> {
    m.call(GET_PED_TOTAL_ARMOUR, &Args::new().guid(ped))
        .map(|r| r.float())
        .filter(|a| a.is_finite())
}

pub fn max_health(m: &Mod, entity: Guid) -> Option<i32> {
    m.call(n::GET_ENTITY_MAX_HEALTH, &Args::new().guid(entity).int(0)).map(|r| r.int())
}

/// Takes `amount` off `ped`'s health as hurt by `source`
/// (`APPLY_DAMAGE_TO_PED`, title+0x4BD88B0: ped, amount, an int, the
/// source entity, a bool, an int).
/// `APPLY_DAMAGE_TO_PED(ped, amount, bone, source, p4, weapon)` (handler
/// title+0x4BD88B0, worker +0x4BE15B0): takes the health off, then makes
/// the game's damage event for the ped (the bone's component, -1 none; the
/// weapon, negative for the game's default 0x4C9EF866; `source` as the
/// inflictor) and queues it, which is what a ped reacts to. Weapon 0 is not
/// "none": it makes an event with weapon 0.
pub fn apply_damage(m: &Mod, ped: Guid, amount: i32, bone: i32, source: Option<Guid>, weapon: u64) -> bool {
    let weapon = if weapon == 0 { -1 } else { weapon as u32 as i32 };
    m.call(n::APPLY_DAMAGE_TO_PED, &Args::new().guid(ped).int(amount).int(bone).guid(source.unwrap_or(Guid::NONE)).bool(false).int(weapon)).is_some()
}

pub fn is_dead(m: &Mod, ped: Guid) -> bool {
    m.call(n::IS_PED_DEAD_OR_DYING, &Args::new().guid(ped).bool(true)).is_some_and(|r| r.bool())
}

/// Brings the local player back to life at `at` facing `heading_degrees`
/// (`NETWORK_RESURRECT_LOCAL_PLAYER`, title+0x4C15360: the place, the
/// heading in radians, an int, a slot it does not read, a vector, a bool).
pub fn resurrect(m: &Mod, at: Vector3, heading_degrees: f32) -> bool {
    let args = Args::new().vector(at).float(heading_degrees.to_radians()).int(0).int(0).vector(Vector3::new(0.0, 0.0, 0.0)).bool(false);
    m.call(n::NETWORK_RESURRECT_LOCAL_PLAYER, &args).is_some()
}

/// The game's time of day (hours, minutes).
pub fn clock(m: &Mod) -> Option<(i32, i32)> {
    let h = m.call(n::GET_CLOCK_HOURS, &Args::new())?.int();
    let min = m.call(n::GET_CLOCK_MINUTES, &Args::new())?.int();
    Some((h, min))
}

pub fn set_clock(m: &Mod, hour: u8, minute: u8, second: u8) {
    m.call(n::SET_CLOCK_TIME, &Args::new().int(i32::from(hour)).int(i32::from(minute)).int(i32::from(second)).bool(false));
}

/// Stops the game's own clock (`PAUSE_CLOCK(true)`): it then stays where
/// [`set_clock`] puts it. (`_SET_MILLISECONDS_PER_GAME_MINUTE` does not hold
/// in free roam: the clock went on at a game minute a real second.)
pub fn stop_clock(m: &Mod) {
    m.call(n::PAUSE_CLOCK, &Args::new().bool(true).int(0));
}

/// Sets the weather now and holds it (`SET_WEATHER_TYPE`, title+0x3E920D0:
/// the type's hash, three bools, the transition time, two bools); 0 lets
/// the game's own weather go on.
pub fn set_weather(m: &Mod, hash: u32) {
    if hash == 0 {
        m.call(n::_SET_WEATHER_TYPE_FROZEN, &Args::new().bool(false));
        m.call(n::CLEAR_OVERRIDE_WEATHER, &Args::new());
        m.call(n::CLEAR_WEATHER_TYPE_PERSIST, &Args::new());
        return;
    }
    m.call(n::SET_WEATHER_TYPE, &Args::new().hash(hash).bool(true).bool(true).bool(true).float(0.0).bool(false).bool(false));
    m.call(n::_SET_WEATHER_TYPE_FROZEN, &Args::new().bool(true));
}

/// The getter returns canonical keys, not script selectors. Its three outputs
/// are live until the synchronous native call returns (title+0x3EAF0F0).
pub(crate) fn weather_pair(m: &Mod) -> Option<(u32, u32, f32)> {
    let (mut a, mut b, mut f) = (0u32, 0u32, f32::NAN);
    m.call(n::GET_CURR_WEATHER_STATE, &Args::new().ptr(&mut a).ptr(&mut b).ptr(&mut f))?;
    (f.is_finite() && (0.0..=1.0).contains(&f) && a != 0 && b != 0).then_some((a,b,f))
}

pub(crate) fn set_weather_pair(m: &Mod, a: u32, b: u32, f: f32) -> bool {
    // Selectors in, not runtime row indices; freeze keeps our sampled fraction.
    m.call(n::SET_CURR_WEATHER_STATE, &Args::new().hash(a).hash(b).float(f).bool(true)).is_some()
}

pub(crate) fn weather_index(selector: u32) -> Option<usize> {
    [0x614a1f91, 0x36a83d84, 0x30fdaf5c, 0xbb898d2d, 0xd61bde01, 0x995c7f44, 0x54a69840, 0xb677829f, 0x320d0951]
        .iter().position(|&key| key == selector)
}

/// Resolve an endpoint through the working instant path once per connection.
/// Do both in the same game tick, before presenting the requested mixture.
pub(crate) fn weather_key(m: &Mod, selector: u32) -> Option<u32> {
    set_weather(m, selector);
    let (a,b,_) = weather_pair(m)?;
    (a == b).then_some(a)
}

/// No ambient people or traffic this frame.
pub fn no_ambient_this_frame(m: &Mod) {
    ambient_ped_density(m, 0.0);
    ambient_traffic_density(m, 0.0);
}

pub(crate) fn ambient_ped_density(m: &Mod, value: f32) {
    let args = Args::new().float(value);
    m.call(n::_SET_PED_DENSITY_MULTIPLIER_THIS_FRAME, &args);
    m.call(n::_SET_AMBIENT_PED_DENSITY_MULTIPLIER_THIS_FRAME, &args);
    m.call(n::SET_SCENARIO_PED_DENSITY_MULTIPLIER_THIS_FRAME, &args);
}

fn ambient_traffic_density(m: &Mod, value: f32) {
    ambient_moving_density(m, value);
    ambient_parked_density(m, value);
}

pub(crate) fn ambient_moving_density(m: &Mod, value: f32) {
    let args = Args::new().float(value);
    m.call(n::SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME, &args);
    m.call(n::SET_RANDOM_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME, &args);
}

pub(crate) fn ambient_parked_density(m: &Mod, value: f32) {
    m.call(n::SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME, &Args::new().float(value));
}

/// The game's own ceilings on ambient population: traffic (moving and
/// parked together) and people, 0..1. Unlike the `*_THIS_FRAME` multipliers,
/// which the game puts back to 1 every frame (a call landing before that reset
/// is lost, and the game spawned cars sixm then had to delete), these stay
/// until set again. Return to the host ceiling when no longer
/// following another player's world. Restore 1 on leave or in story.
pub(crate) fn ambient_caps(m: &Mod, traffic: Option<f32>, people: Option<f32>) -> [Option<bool>; 2] {
    // Success means dispatched, not a readback. Try both even if one fails.
    [
        traffic.map(|v| m.call(n::_SET_VEHICLE_DENSITY_MULTIPLIER_CAP, &Args::new().float(v)).is_some()),
        people.map(|v| m.call(n::_SET_MAX_AMBIENT_PED_DENSITY_MULTIPLIER, &Args::new().float(v)).is_some()),
    ]
}

#[path = "ped_task_gate.rs"]
mod ped_task_gate;

/// Whether `ped` can be given a task now: there, alive, on its feet (not
/// ragdolling, falling or getting up). A task given otherwise is refused by
/// the title, and its task helper then faults reading the ped back
/// (title+0x13B42CF; larp lets that fault pass a few times a run).
pub fn can_take_task(m: &Mod, ped: Guid) -> bool {
    task_block(m, ped).is_none()
}

pub(crate) fn task_block(m: &Mod, ped: Guid) -> Option<&'static str> {
    use ped_task_gate::Condition::*;
    ped_task_gate::block(|condition| match condition {
        Present => existence(m, ped),
        DeadOrDying => m.call(n::IS_PED_DEAD_OR_DYING, &Args::new().guid(ped).bool(true)).map(|r| r.bool()),
        Ragdoll => m.call(n::IS_PED_RAGDOLL, &Args::new().guid(ped)).map(|r| r.bool()),
        Falling => m.call(n::IS_PED_FALLING, &Args::new().guid(ped)).map(|r| r.bool()),
        GettingUp => m.call(n::IS_PED_GETTING_UP, &Args::new().guid(ped)).map(|r| r.bool()),
    })
}

/// Whether `ped` is ragdolled (`IS_PED_RAGDOLL`).
pub fn is_ragdoll(m: &Mod, ped: Guid) -> bool {
    m.call(n::IS_PED_RAGDOLL, &Args::new().guid(ped)).is_some_and(|r| r.bool())
}

/// Whether `ped` is getting up from the ground (`IS_PED_GETTING_UP`).
pub fn getting_up(m: &Mod, ped: Guid) -> bool {
    m.call(n::IS_PED_GETTING_UP, &Args::new().guid(ped)).is_some_and(|r| r.bool())
}

/// How `ped`'s body is, for the fight log: `dead`, `rag` (ragdolled), `up`
/// (getting up), `fall`, or `ok`.
pub fn body(m: &Mod, ped: Guid) -> &'static str {
    if is_dead(m, ped) {
        "dead"
    } else if is_ragdoll(m, ped) {
        "rag"
    } else if getting_up(m, ped) {
        "up"
    } else if is_falling(m, ped) {
        "fall"
    } else {
        "ok"
    }
}

/// Triggers Euphoria ragdoll (`CTaskNMRelax`) on `ped` via `GIVE_PED_NM_MESSAGE`
/// (title+0x04BE4600), after verifying its 16-byte entry signature and ensuring
/// `SET_PED_CAN_RAGDOLL(ped, 1)`.
///
/// Portions ported from GotTwoApples (https://github.com/TideOPL/GotTwoApples),
/// crates/gottwoapples-game/src/ped.rs, by TideOPL, GPL-3.0-or-later.
pub fn trigger_nm_ragdoll(m: &Mod, ped: Guid, min_ms: i32, max_ms: i32) -> bool {
    if !crate::pool::matches_code(
        crate::takeoff::RVA_GIVE_PED_NM_MESSAGE,
        &crate::takeoff::GIVE_PED_NM_MESSAGE_BYTES,
    ) {
        return false;
    }
    let Some(fn_addr) = crate::pool::title().and_then(|base| base.checked_add(crate::takeoff::RVA_GIVE_PED_NM_MESSAGE)) else {
        return false;
    };
    m.call(n::SET_PED_CAN_RAGDOLL, &Args::new().guid(ped).int(1));
    let params = crate::takeoff::NmRagdollParams::relax(crate::takeoff::HASH_NM_RELAX_TASK, min_ms, max_ms);
    crate::pool::with_item(ped, |ped_ptr| {
        // SAFETY: `pool::matches_code` verified the 16-byte entry signature of
        // `GIVE_PED_NM_MESSAGE` in the build-checked title image, `ped_ptr` is a live ped pool
        // item locked under `NATIVE_LOCK`, and `params` is a 16-byte-aligned 0x90-byte
        // `NmRagdollParams` block.
        let give_nm: unsafe extern "system" fn(usize, *const u8) -> u8 = unsafe { std::mem::transmute(fn_addr) };
        unsafe { give_nm(ped_ptr, params.0.as_ptr()) != 0 }
    })
    .unwrap_or(false)
}

/// The bone `ped` was last hit on, if the game says
/// (`GET_PED_LAST_DAMAGE_BONE(ped, &out)`).
pub fn last_damage_bone(m: &Mod, ped: Guid) -> Option<i32> {
    let mut out: i64 = -1;
    let said = m.call(n::GET_PED_LAST_DAMAGE_BONE, &Args::new().guid(ped).ptr(&raw mut out))?.bool();
    let bone = out as i32;
    (said && bone > 0).then_some(bone)
}

/// Whether `ped` ignores events (`SET_BLOCKING_OF_NON_TEMPORARY_EVENTS`):
/// blocked, it does not react to threats, but not to being hit either.
pub fn block_events(m: &Mod, ped: Guid, block: bool) {
    m.call(n::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS, &Args::new().guid(ped).bool(block));
}

#[cfg(test)]
mod camera_tests {
    use super::forward;

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5)
    }

    #[test]
    fn the_camera_looks_along_its_heading_and_pitch() {
        // Heading 0 looks north (+y), 90 degrees to the west (-x); pitch tips it up.
        assert!(close(forward(0.0, 0.0), [0.0, 1.0, 0.0]));
        assert!(close(forward(0.0, 90f32.to_radians()), [-1.0, 0.0, 0.0]));
        assert!(close(forward(90f32.to_radians(), 0.0), [0.0, 0.0, 1.0]));
        assert!(close(forward(-30f32.to_radians(), 180f32.to_radians()), [0.0, -0.866_025_4, -0.5]));
    }
}

#[cfg(test)]
#[path = "world_retirement_tests.rs"]
mod retirement_tests;
/// The local player's current wanted level (`GET_PLAYER_WANTED_LEVEL`),
/// clamped to `0..=larp_net::MAX_WANTED_LEVEL`. The game (1.0.2.1) takes the
/// 128-bit player ped [`Guid`] (`q q -> q`), not a 1-slot player index.
pub fn wanted_level(m: &Mod, ped: Guid) -> Option<u8> {
    larp_mod_api::script::player::get_player_wanted_level(m, ped)
        .map(|n| n.clamp(0, i32::from(larp_net::MAX_WANTED_LEVEL)) as u8)
}

/// Clears the local player's wanted level (`CLEAR_PLAYER_WANTED_LEVEL`,
/// `q q -> void`).
pub fn clear_wanted(m: &Mod, ped: Guid) -> bool {
    larp_mod_api::script::player::clear_player_wanted_level(m, ped).is_some()
}

/// Raises the local player's wanted level to `level` (`1..=MAX_WANTED_LEVEL`)
/// via Build 193's tested `LAW::_RAISE_PLAYER_WANTED_LEVEL` (`q q i -> void`).
///
/// Lowering from a higher level must clear on a prior frame before raising,
/// because calling `CLEAR_PLAYER_WANTED_LEVEL` and `_RAISE_PLAYER_WANTED_LEVEL`
/// in the same tick lets the pending clear wipe the raise back to `0`.
pub fn raise_wanted(m: &Mod, ped: Guid, level: u8) -> bool {
    let clamped = i32::from(level.min(larp_net::MAX_WANTED_LEVEL));
    if clamped <= 0 {
        return false;
    }
    larp_mod_api::script::law::raise_player_wanted_level(m, ped, clamped).is_some()
}

/// Whether the local player is currently being arrested
/// (`IS_PLAYER_BEING_ARRESTED(ped, false)`, `q q i -> q`).
pub fn being_arrested(m: &Mod, ped: Guid) -> bool {
    m.call(
        n::IS_PLAYER_BEING_ARRESTED,
        &Args::new().guid(ped).bool(false),
    )
    .is_some_and(|r| r.bool())
}

/// Resets the local player's arrest state (`RESET_PLAYER_ARREST_STATE`,
/// `q q -> void`) so the single-player busted sequence does not trigger.
pub fn reset_arrest_state(m: &Mod, ped: Guid) -> bool {
    m.call(n::RESET_PLAYER_ARREST_STATE, &Args::new().guid(ped))
        .is_some()
}

/// The entity that killed `ped` (`GET_PED_SOURCE_OF_DEATH`, `v -> v`), or
/// `None` if unknown or `Guid::NONE`.
pub fn ped_source_of_death(m: &Mod, ped: Guid) -> Option<Guid> {
    m.call(n::GET_PED_SOURCE_OF_DEATH, &Args::new().guid(ped))
        .map(|r| r.guid())
        .filter(|g| g.is_some())
}

/// The weapon or damage hash that killed `ped` (`GET_PED_CAUSE_OF_DEATH`,
/// `v -> q`).
pub fn ped_cause_of_death(m: &Mod, ped: Guid) -> Option<u64> {
    m.call(n::GET_PED_CAUSE_OF_DEATH, &Args::new().guid(ped))
        .map(|r| r.0[0])
}

/// `ped`'s default relationship group hash
/// (`GET_PED_RELATIONSHIP_GROUP_DEFAULT_HASH`, `v -> q`).
pub fn rel_group_default(m: &Mod, ped: Guid) -> Option<u32> {
    m.call(
        n::GET_PED_RELATIONSHIP_GROUP_DEFAULT_HASH,
        &Args::new().guid(ped),
    )
    .map(|r| r.uint())
}

/// Compile-time ASCII-lowercasing Jenkins one-at-a-time hash matching the
/// title's name hashes (`crate::script_markers::joaat`).
const fn joaat(text: &str) -> u32 {
    let bytes = text.as_bytes();
    let mut h: u32 = 0;
    let mut i = 0;
    while i < bytes.len() {
        h = h.wrapping_add(bytes[i].to_ascii_lowercase() as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
        i += 1;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

const REL_GROUP_COP: u32 = joaat("COP");
const REL_GROUP_ARMY: u32 = joaat("ARMY");
const REL_GROUP_SECURITY_GUARD: u32 = joaat("SECURITY_GUARD");
const REL_GROUP_LAW: u32 = joaat("LAW");

/// Whether `hash` is one of the title's law-enforcement relationship groups.
pub fn is_law_rel_group(hash: u32) -> bool {
    matches!(
        hash,
        REL_GROUP_COP | REL_GROUP_ARMY | REL_GROUP_SECURITY_GUARD | REL_GROUP_LAW
    )
}

#[cfg(test)]
mod wanted_tests {
    use super::*;

    #[test]
    fn law_relationship_groups_match_title_joaat() {
        for name in ["COP", "ARMY", "SECURITY_GUARD", "LAW"] {
            assert!(
                is_law_rel_group(crate::script_markers::joaat(name)),
                "{name}"
            );
        }
        assert_eq!(joaat("CRIMINAL"), CRIMINAL);
        assert!(!is_law_rel_group(0));
        assert!(!is_law_rel_group(CRIMINAL));
        assert!(!is_law_rel_group(REL_GROUP_FRIEND));
    }
}
