//! /tp: local streaming stages are private. A seated driver publishes one
//! stationary ground pose until a verified landing. A rider follows a single
//! correction of the exact shared car, never another player's airborne pose.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use larp_mod_api::{Args, Guid, Mod, Vector3, game, natives as n, script::entity};
use larp_net::{Client, PlayerState, View, flags};

use crate::{net, objects, world};
#[path = "tp_target.rs"]
mod target;
#[path = "tp_follow.rs"]
mod follow;
pub(crate) use target::{GROUP_SLOTS, STORY_HINT};

/// How high above the ground the trip goes (m).
const HIGH: f32 = 600.0;
/// How long at the start (above it with no sky camera; with one, standing
/// there until it has climbed to its top), above where we go, and set down
/// there before we are let go.
const LEAVE: Duration = Duration::from_secs(3);
const APPROACH: Duration = Duration::from_secs(5);
/// The same on a trip shorter than [`crate::sky_cam::SHORT_TRIP`], whose
/// ground is near enough to be loaded already.
const LEAVE_SHORT: Duration = Duration::from_millis(1500);
const APPROACH_SHORT: Duration = Duration::from_millis(2500);
const LAND: Duration = Duration::from_millis(2500);
/// After landing, how long before others' things are made again.
const SETTLE: Duration = Duration::from_secs(6);
/// Looking for the ground below a map marker. Measured 2026-12-13 at five
/// streets: from 600 m it often can't be read at all, from 200 m after up to
/// 4.5 s, and from 80 m at once and steadily.
const LOOK: Duration = Duration::from_secs(2);
const MID: f32 = 200.0;
const LOW: f32 = 80.0;
/// Above a hill or tower taller than [`MID`] the ground is read from
/// inside it, where there is none: so the next look is from up here.
const UPPER: f32 = 450.0;
/// No ground seen from one height for so long: look from the other of
/// [`MID`] and [`UPPER`]. Over 5 s, as 200 m took up to 4.5 s.
const LOOK_AGAIN: Duration = Duration::from_secs(7);
/// Two readings this far apart have to agree before we go down.
const STEADY: Duration = Duration::from_millis(400);
const PROBE_LIMIT: Duration = Duration::from_secs(30);
/// How long after the release the ground has to carry us.
const CARRIED: Duration = Duration::from_secs(2);
/// By then the ground is there, if it is ever going to be.
const GROUND_LOADS: Duration = Duration::from_secs(5);
/// A trip shorter than this (m) goes straight there.
const NEAR: f32 = 150.0;
/// A direct move to a map marker: how long the ground there may take to load
/// with the player still standing where they are ([`Stage::Loading`]), and
/// from how high it is looked for, above the highest ground.
const PRELOAD: Duration = Duration::from_secs(3);
const FAR_LOOK: f32 = 1000.0;
/// A rider who is not out of the car by then stays in it.
const GET_OUT: Duration = Duration::from_secs(2);


#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Seat {
    car: Guid,
    id: u32,
    owner: u32,
    epoch: u32,
    model: u64,
    seat: i8,
}

impl Seat {
    fn read(m: &Mod, view: &View, me: Guid) -> Option<Self> {
        let (seat, fresh) = Self::evidence(m, view, me)?;
        fresh.then_some(seat)
    }

    // Only the passive rider watch may retain a previously verified origin
    // through a stale (not missing or contradictory) driver report.
    fn evidence(m: &Mod, view: &View, me: Guid) -> Option<(Self, bool)> {
        let car = world::vehicle_of(m, me)?;
        let id = objects::object_id_for_vehicle(car)?;
        let o = view.objects.get(&id)?;
        let seat = world::seat_of(m, me, car)?;
        if o.kind != larp_net::ObjectKind::Vehicle || world::model_of(m, car) != Some(o.model)
            || !alive(m, car) || !authority(view.id, o.owner, seat) { return None; }
        if seat == -1 && !objects::grant_ready(o, car) { return None; }
        let mut fresh = true;
        if seat >= 0 {
            let (d, at) = view.states.get(&o.owner)?;
            fresh = at.elapsed() < Duration::from_secs(2);
            if !view.players.contains_key(&o.owner)
                || d.seat_parent != id || d.vehicle != o.model || d.seat != -1
                || d.flags & (flags::DRIVER | flags::DEAD) != flags::DRIVER { return None; }
        }
        Some((Self { car, id, owner: o.owner, epoch: o.owner_epoch, model: o.model, seat }, fresh))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    Foot,
    Solo { car: Guid, grant: Option<Seat> },
    Together(Seat),
}

impl Route {
    fn car(self) -> Option<Guid> {
        match self {
            Self::Foot => None,
            Self::Solo { car, .. } => Some(car),
            Self::Together(s) => Some(s.car),
        }
    }
    fn grant(self) -> Option<Seat> {
        match self {
            Self::Foot => None,
            Self::Solo { grant, .. } => grant,
            Self::Together(s) => Some(s),
        }
    }
}

/// None is an unreadable layout or seat, never evidence of an empty car.
fn occupied(count: Option<i32>, mut read: impl FnMut(i32) -> Option<Option<Guid>>) -> Option<bool> {
    let n = count.and_then(world::capped_passengers)?;
    let mut known = Some(false);
    for i in 0..n {
        match read(i) {
            Some(Some(_)) => return Some(true),
            None => known = None,
            _ => {}
        }
    }
    known
}

fn choose(car: Guid, passengers: Option<bool>, grant: Option<Seat>, private: bool) -> Option<Route> {
    match passengers? {
        true => grant.map(Route::Together),
        false if private || grant.is_some() => Some(Route::Solo { car, grant }),
        false => None,
    }
}

fn driver(m: &Mod, view: &View, me: Guid, car: Guid) -> Option<Route> {
    let id = objects::object_id_for_vehicle(car);
    if world::vehicle_of(m, me) != Some(car) || world::seat_occupant(m, car, -1) != Some(Some(me))
        || crate::ride::is_remotely_driven(m, view, car, id) { return None; }
    let model = world::model_of(m, car)?;
    let grant = Seat::read(m, view, me).filter(|s| s.car == car && s.seat == -1);
    // A locally missing puppet doesn't cancel a fresh exact passenger receipt.
    let reported = id.is_some_and(|id| view.states.iter().any(|(pid, (s, at))|
        Some(*pid) != view.id && view.players.contains_key(pid) && at.elapsed() < Duration::from_secs(2)
        && s.seat_parent == id && s.vehicle == model && s.seat >= 0
        && s.flags & (flags::IN_VEHICLE | flags::DEAD) == flags::IN_VEHICLE));
    let passengers = if reported { Some(true) } else {
        occupied(m.call(n::GET_VEHICLE_MAX_NUMBER_OF_PASSENGERS, &Args::new().guid(car)).map(|r| r.int()),
            |i| world::seat_occupant(m, car, i))
    };
    let private = id.is_none() && objects::private_car(view, car) && !crate::npcs::is_shared(car)
        && !crate::puppets::possible_copy(car, model, game::coords(m, car)?);
    choose(car, passengers, grant, private)
}

fn authority(me: Option<u32>, owner: u32, seat: i8) -> bool {
    me.is_some_and(|me| (seat == -1 && me == owner) || (seat >= 0 && me != owner))
}

pub(crate) fn alive(m: &Mod, g: Guid) -> bool {
    world::exists(m, g) && m.call(n::IS_ENTITY_DEAD, &Args::new().guid(g)).is_some_and(|r| !r.bool())
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    /// A direct move to a map marker, before it goes: the player stands still
    /// and in sight where they are while the game loads the place.
    Loading,
    Leaving, Above, Probing, Landing, Returning, Settling,
}

#[derive(Clone, Copy)]
struct Body { guid: Guid, model: u64 }

// This budget starts once, when Returning begins, not at departure.
// Leave room for all seven choices even when every native read fails.
const RETURN_LIMIT: Duration = Duration::from_secs(10);
const TURN: Duration = Duration::from_millis(1200);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Exit { Side(usize), Refuge, Ground, Seat }

impl Exit {
    fn next(self) -> Self {
        match self {
            Self::Side(i) if i < 3 => Self::Side(i + 1),
            Self::Side(_) => Self::Refuge,
            Self::Refuge => Self::Ground,
            Self::Ground => Self::Seat,
            Self::Seat => Self::Side(0),
        }
    }

    fn target(self, from: Vector3, clearance: f32, refuge: Option<Vector3>) -> Option<Vector3> {
        match self {
            Self::Side(i) => {
                let (dx, dy) = [(3., 0.), (-3., 0.), (0., 3.), (0., -3.)][i];
                Some(Vector3::new(from.x + dx, from.y + dy, from.z))
            }
            Self::Refuge => refuge,
            Self::Ground => Some(Vector3::new(from.x, from.y, from.z - clearance + 1.)),
            Self::Seat => None,
        }
    }
}

#[derive(Clone, Copy)]
struct Rescue {
    ped: Body,
    exit: Exit,
    since: Instant,
    corrected: Option<f32>,
    floor: Option<Vector3>,
}

impl Rescue {
    fn new(ped: Body, now: Instant) -> Self {
        Self { ped, exit: Exit::Side(0), since: now, corrected: None, floor: None }
    }

    fn turn(&mut self, now: Instant) {
        if now.saturating_duration_since(self.since) >= TURN {
            self.exit = self.exit.next();
            self.since = now;
            self.corrected = None;
        }
    }

    fn observe(&mut self, target: Vector3, height: Option<f32>) {
        if can_release(true, height) {
            self.floor = Some(target);
        } else if self.corrected.is_none() && let Some(h) = height && h > 2. {
            // Read back next tick. A correction never renews this turn.
            self.corrected = corrected_z(target.z, h, 1.);
        }
    }
}

#[derive(Clone, Copy)]
struct Held {
    me: Guid,
    body: Body,
    route: Route,
    // Only departures have a public placeholder. A follower never publishes a car.
    public: Option<PlayerState>,
    from: Vector3,
    to: Vector3,
    clearance: f32,
    probe: bool,
    /// Shorter than [`crate::sky_cam::SHORT_TRIP`]: quicker above both ends.
    short: bool,
    /// Asked for with `{direct = true}`, the view held still over the trip:
    /// each wait ends as soon as the ground has been read, not after a fixed
    /// time. Never with others in the car: their games have to see it stand
    /// where it was before it jumps ([`follow`]).
    direct: bool,
    /// Where we hang while looking for the ground, and the last reading.
    hover: Vector3,
    seen: Option<(f32, Instant)>,
    /// The ground carried us after the release.
    carried: bool,
    /// On a direct trip: standing [`STEADY`] after the release. The view may
    /// come back; the watch for a fall goes on until [`CARRIED`].
    stood: bool,
    adjusted: bool,
    stage: Stage,
    started: Instant,
    since: Instant,
    released: bool,
    detached: Option<Rescue>,
    rescued: bool,
    refuge: Option<Vector3>,
    /// Left from the water, at this surface height: going back sets them down
    /// in it, since there is no ground there to read.
    from_water: Option<f32>,
}

/// A floor the same player actually stood on, not a guess beside the car.
/// Re-check collision, height and coordinates before using it for release.
static FOOT: Mutex<Option<(Guid, Vector3, Instant)>> = Mutex::new(None);

pub(crate) fn note_ground(m: &Mod, me: Guid, at: Vector3) {
    let mut foot = FOOT.lock().unwrap_or_else(PoisonError::into_inner);
    if foot.is_some_and(|(ped, _, seen)| ped == me && seen.elapsed() < Duration::from_secs(1)) { return; }
    if [at.x, at.y, at.z].iter().all(|c| c.is_finite())
        && can_release(true, altitude(m, me)) {
        *foot = Some((me, at, Instant::now()));
    }
}

static HELD: Mutex<Option<Held>> = Mutex::new(None);
static EXIT: Mutex<Option<(Guid, Guid, Vector3, Instant, bool, bool)>> = Mutex::new(None);
static RIDDEN: Mutex<Option<follow::Watch<(Guid, Seat)>>> = Mutex::new(None);

fn held() -> std::sync::MutexGuard<'static, Option<Held>> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether a script's seat in a car waits: a move is asked for (it starts
/// at the next tick, and would take the player out of the seat again), or
/// is under way and has not yet landed and been carried by the ground.
pub(crate) fn seat_waits() -> bool {
    let asked = PLACE.lock().unwrap_or_else(PoisonError::into_inner).is_some();
    let held = (*held()).map(|h| (h.stage, h.carried));
    let exiting = EXIT.lock().unwrap_or_else(PoisonError::into_inner).is_some();
    waits(asked, held, exiting)
}

fn waits(asked: bool, held: Option<(Stage, bool)>, exiting: bool) -> bool {
    asked || held.is_some_and(|(stage, carried)| !(stage == Stage::Settling && carried)) || exiting
}

/// No trip, or one whose ground has carried the player for a moment: the
/// sky camera may hand back then, with no fall left to see.
pub fn grounded() -> bool {
    held().is_none_or(|h| shows(h.stage, h.carried, h.stood))
}

fn shows(stage: Stage, carried: bool, stood: bool) -> bool {
    stage == Stage::Settling && (carried || stood)
}

/// While a move holds us and others are shown us where we left, standing
/// still ([`public_state`]: every stage before the last): when it began, and
/// our ped it holds.
pub(crate) fn departure() -> Option<(Instant, Guid)> {
    (*held()).filter(|h| !matches!(h.stage, Stage::Settling | Stage::Returning)).map(|h| (h.started, h.me))
}

pub fn busy() -> bool {
    held().is_some() || EXIT.lock().unwrap_or_else(PoisonError::into_inner).is_some()
}

fn freeze(m: &Mod, g: Guid, on: bool) -> bool {
    m.call(n::FREEZE_ENTITY_POSITION, &Args::new().guid(g).bool(on)).is_some()
        && entity::is_entity_frozen(m, g) == Some(on)
}

fn altitude(m: &Mod, g: Guid) -> Option<f32> {
    if entity::has_collision_loaded_around_entity(m, g) != Some(true) { return None; }
    m.call(n::GET_ENTITY_HEIGHT_ABOVE_GROUND, &Args::new().guid(g).bool(false))
        .map(|r| r.float()).filter(|h| h.is_finite() && *h >= -0.25)
}

/// Logs what the ground look from `z` read, before going on to `next`.
fn seeing(m: &Mod, g: Guid, z: f32, next: f32) {
    let loaded = entity::has_collision_loaded_around_entity(m, g);
    let height = m
        .call(
            n::GET_ENTITY_HEIGHT_ABOVE_GROUND,
            &Args::new().guid(g).bool(false),
        )
        .map(|r| r.float());
    m.log(&format!(
        "tp: ground look from {z:.0} m: collision loaded {loaded:?}, height {height:?}; next from {next:.0} m"
    ));
}

fn high(at: Vector3) -> Vector3 {
    Vector3::new(at.x, at.y, at.z + HIGH)
}

fn v3(p: [f32; 3]) -> Vector3 {
    Vector3::new(p[0], p[1], p[2])
}

/// Why the player's own `/tp` to somebody is refused while a race holds this
/// game's world. The race's moves (to the grid) don't come this way.
fn refused(race: Option<crate::race::Lock>) -> Option<&'static str> {
    race.map(|_| "You can't teleport during a race.")
}

/// Goes to the player named by `who`: an id (`2`, `#2`) or the start of a name.
pub fn go(m: &Mod, who: &str) -> Result<String, String> {
    if let Some(why) = refused(crate::race::current_lock()) { return Err(why.into()); }
    let v = net::view().ok_or("not connected")?;
    let (id, notice) = target::resolve(who, &v)?;
    visit(m, &v, id, notice, false, None)
}

// Resource calls already hold NET. Only use their snapshot, not a name lookup.
pub(crate) fn visit(m: &Mod, v: &View, id: u32, notice: String, admin: bool, group: Option<(u8, [f32; 3])>) -> Result<String, String> {
    let player = v.players.get(&id).ok_or("That player is no longer visible.")?;
    let (s, received) = v.states.get(&id).ok_or("Their position isn't known yet. Try again in a moment.")?;
    if busy() { return Err("still teleporting".into()); }
    // A group lands around the server's centre, not beside the target.
    if group.is_none() && s.flags & (flags::DEAD | flags::IN_AIR | flags::JUMPING | flags::RAGDOLL) != 0 {
        return Err("wait until they are on the ground".into());
    }
    // Clear of what they are in: a helicopter's rotor reaches past 2 m.
    let clearance = if s.flags & larp_net::flags::IN_VEHICLE == 0 {
        target::ON_FOOT
    } else if crate::flight::flies(m, s.vehicle) {
        target::BY_AIRCRAFT
    } else {
        target::BY_CAR
    };
    let [x,y,z] = if let Some((slot, centre)) = group {
        target::group_slot(centre, s.pos, received.elapsed(), slot)?
    } else {
        target::beside(v, s.pos, received.elapsed(), clearance)?
    };
    let to=Vector3::new(x,y,z);
    start(m, to, &format!("#{}", player.id), group.is_some(), false, admin.then_some(v))?;
    Ok(format!("{notice}Teleporting to {} (#{})", player.name, player.id))
}


fn start(m: &Mod, to: Vector3, what: &str, probe: bool, direct: bool, admin: Option<&View>) -> Result<(), String> {
    if busy() { return Err("still teleporting".into()); }
    let me = game::player_ped(m).ok_or("no player")?;
    if admin.is_none() {
        crate::ride::clear_pending();
        *RIDDEN.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
    let mut route = Route::Foot;
    if game::in_any_vehicle(m, me) != Some(false) {
        let car = world::vehicle_of(m, me).ok_or("wait for a confirmed seat")?;
        let index = world::seat_of(m, me, car).ok_or("wait for a confirmed seat")?;
        // An admin's move doesn't wait for anyone to get out: we leave the
        // car, which stays, and go on foot.
        if index >= 0 || admin.is_some() {
            if admin.is_some() {
                crate::ride::clear_pending();
                *RIDDEN.lock().unwrap_or_else(PoisonError::into_inner) = None;
            }
            world::stop(m, me).ok_or("could not leave the car")?;
            *EXIT.lock().unwrap_or_else(PoisonError::into_inner) = Some((me, car, to, Instant::now(), probe, direct));
            m.log(&format!("tp: leaving the car for {what}"));
            return Ok(());
        }
        let view = net::view().ok_or("not connected")?;
        // Leave normal enrollment/Take running until any pending grant settles.
        route = driver(m, &view, me, car).ok_or("wait for a confirmed driver seat and car, then retry /tp")?;
    }
    depart(m, me, route, to, probe, direct)?;
    if admin.is_some() { *RIDDEN.lock().unwrap_or_else(PoisonError::into_inner) = None; }
    m.log(&format!("tp: to {what} at {to}"));
    Ok(())
}

fn stationary(mut s: PlayerState, time: u32) -> PlayerState {
    s.time = time;
    s.velocity = [0.; 3];
    s.speed = 0.;
    s.driver_inputs = None;
    s.flags &= flags::ENGINE | flags::DRIVER | flags::IN_VEHICLE;
    if s.vehicle == 0 { s.aim = [0.; 3]; } else { s.aim[1] = 0.; }
    s
}

const WAIT_GROUND: &str = "wait for loaded ground";

fn depart(m: &Mod, me: Guid, route: Route, to: Vector3, probe: bool, direct: bool) -> Result<(), String> {
    let rider = route.grant().is_some_and(|s| s.seat >= 0);
    let g = route.car().unwrap_or(me);
    let from = game::coords(m, g).ok_or("no position")?;
    let model = world::model_of(m, g).ok_or("no model")?;
    if !alive(m, me) || !alive(m, g) || !from.distance(to).is_finite()
        || ![to.x, to.y, to.z].iter().all(|c| c.abs() < 100_000.)
        || entity::is_entity_frozen(m, g) != Some(false) {
        return Err("cannot move safely".into());
    }
    // A swimmer has water under them, not ground: they leave from it like a
    // player standing (feet about 1 m below the body).
    // Wading, with ground in reach, is an ordinary departure.
    let ground = altitude(m, g).filter(|h| *h <= 2.0);
    let wet = ground.is_none() && route.car().is_none()
        && m.call(n::IS_ENTITY_IN_WATER, &Args::new().guid(g)).is_some_and(|r| r.bool());
    // Only once the surface reads: going back sets them down on it.
    let from_water = if wet { Some(water_height(m, from).ok_or(WAIT_GROUND)?) } else { None };
    let clearance = if wet { 1.0 } else { ground.ok_or(WAIT_GROUND)? };
    let public = if rider { None } else {
        let s = net::player_state(m, 0, None).ok_or("no departure state")?;
        let same = match route.car() {
            Some(car) => s.seat_parent == route.grant().map_or(0, |seat| seat.id)
                && world::vehicle_of(m, me) == Some(car) && s.vehicle == model && s.seat == -1,
            None => s.vehicle == 0 && game::in_any_vehicle(m, me) == Some(false),
        };
        if s.flags & flags::DEAD != 0 || !same { return Err("seat changed".into()); }
        Some(stationary(s, 0))
    };
    let far = probe || from.distance(to) >= NEAR;
    let short = (from.x - to.x).hypot(from.y - to.y) < crate::sky_cam::SHORT_TRIP;
    let stage = if far && !rider { Stage::Leaving } else { Stage::Landing };
    // A direct move to a map marker loads the ground there first, the player
    // still here: when it is read they go there in one cut, else by the sky.
    let loading = direct && probe && stage == Stage::Leaving && !matches!(route, Route::Together(_));
    let stage = if loading { Stage::Loading } else { stage };
    let now = Instant::now();
    let refuge = (*FOOT.lock().unwrap_or_else(PoisonError::into_inner))
        .filter(|(ped, p, _)| *ped == me && p.distance(from) > 2.5).map(|(_, p, _)| p);
    let mut h = Held { me, body: Body { guid: g, model }, route, public, from, to, clearance, refuge, from_water, probe, short, direct: false,
        hover: high(to), seen: None, carried: false, stood: false, adjusted: false, stage, started: now, since: now, released: false, detached: None, rescued: false };
    // Before the move: the sky camera takes over from the view there. Under
    // it the player stays put while it climbs, so the start keeps its detail.
    let hop = if direct {
        crate::sky_cam::STILL
    } else if short {
        crate::sky_cam::SHORT
    } else {
        crate::sky_cam::LONG
    };
    let camera = stage == Stage::Leaving && crate::sky_cam::rise(m, from, hop);
    // With no camera (a build it doesn't know) the trip goes as it always has.
    h.direct = loading || (direct && camera && !matches!(route, Route::Together(_)));
    let first = match stage {
        Stage::Loading => from,
        Stage::Leaving if camera => from,
        Stage::Leaving => high(from),
        _ => to,
    };
    // No stage starts without a positive freeze readback. A dispatch whose
    // readback failed may still need undoing at the verified origin.
    if !freeze(m, g, true) || !place(m, g, first) {
        if !finish(m, &mut h, true) { *held() = Some(h); }
        return Err("could not confirm teleport; returning".into());
    }
    crate::ride::clear_pending();
    // Others stay in sight while the player does; they go once they leave.
    if far && !loading { crate::puppets::purge_streamed_but(m, route.car()); }
    if loading { focus(m, Some(to)); }
    *held() = Some(h);
    Ok(())
}

/// Called with NET held. Never take NET here or sample the streaming stages.
/// Outer None: ordinary sampling. Inner None: unsafe to publish this tick.
pub(crate) fn public_state(m: &Mod, time: u32, client: Option<&Client>) -> Option<Option<PlayerState>> {
    let h = (*held())?;
    if h.stage == Stage::Settling { return None; }
    if h.stage == Stage::Returning { return Some(None); }
    let s = stationary(h.public?, time);
    if game::player_ped(m) != Some(h.me) || !alive(m, h.me) { return Some(None); }
    // Solo trips need no object channel, even on a legacy server.
    if let Some(seat) = h.route.grant() {
        let Some(c) = client else { return Some(None) };
        if Seat::read(m, &c.view(), h.me) != Some(seat) { return Some(None); }
        if matches!(h.route, Route::Together(_)) { objects::hold_car(c, seat.id, s); }
    }
    Some(Some(s))
}

/// Only the exact shared object has a ground-only stream on the previous
/// build. Its driver's player stream may show all the airborne stages.
pub fn watch(m: &Mod, view: &View) {
    let current = (|| {
        let me = game::player_ped(m)?;
        let (seat, fresh) = Seat::evidence(m, view, me).filter(|(s, _)| s.seat >= 0)?;
        let (s, at) = view.object_states.get(&seat.id)?;
        if s.vehicle != seat.model || crate::damage::wrecked(s)
            || !objects::current_motion(seat.id, seat.owner, seat.epoch, *at) { return None; }
        Some((me, seat, follow::Seen::new(s)?, *at, fresh))
    })();
    use follow::Step;
    let mut last = RIDDEN.lock().unwrap_or_else(PoisonError::into_inner);
    let help = || crate::ui::notify(m, "Car out of sync? Check the driver ID, then /tp #ID to leave and rejoin nearby.", 6000);
    let Some((me, seat, seen, at, fresh)) = current else {
        let lost = last.take().is_some_and(|w| w.waiting());
        drop(last);
        if lost { help(); }
        return;
    };
    let step = follow::sample(&mut last, (me, seat), seen, at, Instant::now(), fresh);
    drop(last);
    match step {
        Step::Idle => return,
        Step::Baseline | Step::Uncertain => {
            // A lone distant picture may be the destination, or normal lag.
            if game::coords(m, seat.car).is_none_or(|p| p.distance(v3(seen.pos)) > 12.) {
                help();
            }
            return;
        }
        Step::Lost => { help(); return; }
        Step::Attempt => {}
    }
    let result = depart(m, me, Route::Together(seat), v3(seen.pos), false, false);
    // Only this refusal is transient and guaranteed pre-freeze. Never
    // restart a failed placement or interfere with an active return.
    if result.as_ref().err().is_some_and(|e| e == WAIT_GROUND) { return; }
    *RIDDEN.lock().unwrap_or_else(PoisonError::into_inner) = None;
    match result {
        Ok(()) => {
            m.log("tp: following a ground correction");
            crate::stats::event("ev=tp_along".into());
        }
        Err(e) => {
            m.log(&format!("tp: follow refused: {e}"));
            help();
        }
    }
}

/// NET is held. Only after release may ordinary steering and publication
/// resume for this car. Never hold HELD while steering.
pub fn underway(m: &Mod, client: &Client) {
    let Some(h) = *held() else { return };
    if h.stage != Stage::Settling { return; }
    let mut view = client.view();
    // Once the ground has carried us: a car of our own that a script asked
    // for here (a race's car on its grid spot) is made now, not once the
    // others' things are, 6 s on.
    let travelling = h.route.grant().map(|s| s.id);
    if h.carried && let Some(me) = view.id && let Some(at) = game::coords(m, h.me) {
        for id in objects::own_requested(&view.objects, me, at) {
            if Some(id) != travelling { objects::tick_own(m, client, &view, id); }
        }
    }
    let Some(seat) = h.route.grant() else { return };
    if game::player_ped(m) != Some(h.me) || Seat::read(m, &view, h.me) != Some(seat) { return; }
    objects::tick_one(m, client, &view, seat.id);
    if seat.seat >= 0 {
        let shared = objects::vehicles(&view);
        view.history.retain(|id, _| *id == seat.owner);
        let _ = crate::puppets::tick(m, &view, world::PLAYER_MODEL_FALLBACK, &shared);
    }
}

/// A place a server's script asked for, whether to look for the ground there,
/// whether to go direct, and which resource asked, kept for [`tick`].
static PLACE: Mutex<Option<(Vector3, bool, bool, String)>> = Mutex::new(None);

pub fn ask_at(x: f32, y: f32, z: f32, direct: bool, from: &str) {
    *PLACE.lock().unwrap_or_else(PoisonError::into_inner) = Some((Vector3::new(x, y, z), false, direct, from.to_owned()));
}

// Keep the map's untrusted z out of both streaming and placement.
pub(crate) fn ask_ground(x: f32, y: f32, direct: bool, from: &str) {
    *PLACE.lock().unwrap_or_else(PoisonError::into_inner) = Some((Vector3::new(x, y, 0.), true, direct, from.to_owned()));
}

/// A place to be put at once (`/tp x y z`), with when it was asked, kept for
/// [`tick`]. None of a trip's stages: no sky camera, no freeze, no ground
/// search and no going back. The player, or the car they drive alone, goes
/// to exactly there, and falls from there if it is in the air.
/// Also who asked (a resource: its stop drops it) and the character it was
/// asked for (a new one never makes the move); cancelled with the connection.
/// `exiting`: getting out was asked for, so from then on only the player on
/// foot is ever moved (never the car, even if it has become theirs alone).
struct Exact { to: Vector3, since: Instant, from: String, ped: Option<Guid>, car: Option<Guid>, exiting: bool }
static EXACT: Mutex<Option<Exact>> = Mutex::new(None);

pub fn ask_exact(m: &Mod, x: f32, y: f32, z: f32, from: &str) {
    *EXACT.lock().unwrap_or_else(PoisonError::into_inner) = Some(Exact {
        to: Vector3::new(x, y, z), since: Instant::now(), from: from.to_owned(), ped: game::player_ped(m),
        car: game::player_ped(m).and_then(|p| world::vehicle_of(m, p)),
        exiting: false,
    });
}

/// [`ask_exact`]: `Ok(false)` while still getting out of a car that can't
/// come along (a passenger, or other players on board).
fn jump(m: &Mod, to: Vector3) -> Result<bool, String> {
    // A trip under way holds the player and would put them back.
    if busy() { return Err("still teleporting".into()); }
    let me = game::player_ped(m).ok_or("no player")?;
    let mut body = me;
    if game::in_any_vehicle(m, me) != Some(false) {
        let car = world::vehicle_of(m, me).ok_or("wait for a confirmed seat")?;
        let alone = net::view().and_then(|v| driver(m, &v, me, car))
            .is_some_and(|r| matches!(r, Route::Solo { .. }));
        if !alone {
            world::stop(m, me);
            return Ok(false);
        }
        body = car;
    }
    request(m, to);
    world::set_velocity(m, body, Vector3::default());
    world::set_coords_no_offset(m, body, to).ok_or("could not move")?;
    m.log(&format!("tp: straight to {to}"));
    Ok(true)
}

/// The rest of an exact move once getting out was asked for: waits while the
/// player is in any seat (a passenger leaving first must not turn it into a
/// move of the whole car), and moves only the player once they're on foot.
fn on_foot_only(m: &Mod, to: Vector3) -> Result<bool, String> {
    // A trip under way holds the player and would put them back.
    if busy() { return Err("still teleporting".into()); }
    if !exit_done(game::in_any_vehicle(m, game::player_ped(m).ok_or("no player")?)) {
        return Ok(false);
    }
    let me = game::player_ped(m).ok_or("no player")?;
    request(m, to);
    world::set_velocity(m, me, Vector3::default());
    world::set_coords_no_offset(m, me, to).ok_or("could not move")?;
    m.log(&format!("tp: straight to {to} (on foot)"));
    Ok(true)
}

/// Out of the car only when the game says so for certain.
fn exit_done(in_vehicle: Option<bool>) -> bool { in_vehicle == Some(false) }

/// Drops a place `from` asked for that has not started yet: a race's move
/// to the grid once the racer has left it, or its script stopped.
pub(crate) fn drop_asked(from: &str) {
    let mut place = PLACE.lock().unwrap_or_else(PoisonError::into_inner);
    if place.as_ref().is_some_and(|p| p.3 == from) { *place = None; }
    let mut exact = EXACT.lock().unwrap_or_else(PoisonError::into_inner);
    if exact.as_ref().is_some_and(|e| e.from == from) { *exact = None; }
}

/// The ground below something at height `z` that reads `height` above it.
/// With nothing loaded below, the game gives our own height back (as if the
/// ground were at 0), which put players under the street (2026-12-13). So
/// that is never ground, not even where the land really is at 0.
fn ground_below(z: f32, height: f32) -> Option<f32> {
    let ground = z - height;
    (real_height(z, height) && height > 2. && ground.abs() < HIGH).then_some(ground)
}

fn real_height(z: f32, height: f32) -> bool {
    z.is_finite() && height.is_finite() && (height - z).abs() >= 0.1
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Look { Wait, Hang(f32), Land(f32) }

fn first_look(top: Option<f32>) -> f32 { top.map_or(MID, |top| MID.max(top + LOW)) }

/// Where to look from after seeing nothing from `z`.
fn look_again(z: f32) -> f32 { if z < UPPER - 1. { UPPER } else { MID } }

/// What to do with the ground read from height `z`, `waited` since we got
/// there. Only two equal readings from close by are trusted.
fn look(z: f32, ground: Option<f32>, seen: &mut Option<(f32, Instant)>, now: Instant, waited: Duration) -> Look {
    let Some(ground) = ground else {
        *seen = None;
        return if waited >= LOOK_AGAIN { Look::Hang(look_again(z)) } else { Look::Wait };
    };
    if z - ground > LOW + 20. {
        *seen = None;
        return Look::Hang(ground + LOW);
    }
    if steady(ground, seen, now) { Look::Land(ground) } else { Look::Wait }
}

/// Where the game loads the world: around `at`, or (`None`) around the player
/// again.
fn focus(m: &Mod, at: Option<Vector3>) {
    match at {
        Some(at) => m.call(n::SET_FOCUS_POS_AND_VEL, &Args::new().vector(at).vector(Vector3::default())),
        None => m.call(n::CLEAR_FOCUS, &Args::new()),
    };
}

/// The ground at `at`'s x and y, read from [`FAR_LOOK`] down: the highest
/// there, a roof too, as the look from above finds it.
fn ground_far(m: &Mod, at: Vector3) -> Option<f32> {
    let mut z = [f32::NAN; 8];
    let mut normal = [0.0f32; 8];
    let from = Vector3::new(at.x, at.y, FAR_LOOK);
    let found = m
        .call(
            n::GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD,
            &Args::new().vector(from).ptr(z.as_mut_ptr()).ptr(normal.as_mut_ptr()),
        )?
        .bool();
    far_ground(found, z[0])
}

/// With nothing loaded there the game finds nothing, or reads 0: never
/// ground, as our own height is never ground in [`ground_below`]. Within
/// 0.1 m of 0 is turned away too, as the landing's check ([`real_height`])
/// turns it away: taken here, a direct trip set the player down on ground
/// the release then never accepted, held frozen until the 30 s limit
/// (Astra on #453). Such a trip goes by the sky instead.
fn far_ground(found: bool, z: f32) -> Option<f32> {
    (found && z.is_finite() && z.abs() >= 0.1 && z.abs() < HIGH).then_some(z)
}

/// Whether `reading` has been the same for [`STEADY`].
fn steady(reading: f32, seen: &mut Option<(f32, Instant)>, now: Instant) -> bool {
    match *seen {
        Some((before, at)) if (before - reading).abs() < 0.2 => now.saturating_duration_since(at) >= STEADY,
        _ => { *seen = Some((reading, now)); false }
    }
}

/// How long at the start. A direct trip's view holds still, and the player
/// stands there under it: there is no climb to wait for. Nor does standing
/// there let anything go: the start unloads once the player has left, and the
/// puppets taken away are deleted only after the trip
/// ([`crate::puppets::collect_retired`]).
fn leave(direct: bool, short: bool) -> Duration {
    if direct { Duration::ZERO } else if short { LEAVE_SHORT } else { LEAVE }
}

/// Whether the first look, from [`HIGH`], is over: a direct trip goes lower
/// as soon as the ground shows from there.
fn looked(direct: bool, shows: bool, waited: Duration) -> bool {
    waited >= LOOK || (direct && shows)
}

/// Whether the ground under us, set down but held, has read the same for
/// [`STEADY`]. [`finish`] then checks it as after any other wait.
fn touched(m: &Mod, h: &mut Held) -> bool {
    let g = h.body.guid;
    let height = game::coords(m, g)
        .filter(|here| close(Some(*here), h.to))
        .and_then(|here| altitude(m, g).filter(|height| real_height(here.z, *height)));
    let Some(height) = height else {
        h.seen = None;
        return false;
    };
    steady(height, &mut h.seen, Instant::now())
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Footing { Falling, Firm, Open }

/// How we stand after the release: straight down with no ground within
/// reach below means there was no floor. Somebody who steps or jumps off a
/// ledge has ground below them and is left alone.
fn footing(put: Vector3, at: Vector3, height: Option<f32>) -> Footing {
    let height = height.filter(|h| real_height(at.z, *h));
    if height.is_some_and(|h| h <= 2.) { return Footing::Firm; }
    let dropped = put.z - at.z > 2. && (put.x - at.x).hypot(put.y - at.y) < 3.;
    if dropped && height.is_none_or(|h| h > 10.) { Footing::Falling } else { Footing::Open }
}

/// Whether a teleport is asked for or under way.
pub fn pending() -> bool {
    PLACE.lock().unwrap_or_else(PoisonError::into_inner).is_some() || busy()
}

/// A `/tp` typed in chat, kept for [`tick`].
static ASKED: Mutex<Option<String>> = Mutex::new(None);

/// Asks for [`go`] at the next tick: for a caller that holds the connection,
/// which `go` locks too (calling it there hung the game).
pub fn ask(who: &str) {
    *ASKED.lock().unwrap_or_else(PoisonError::into_inner) = Some(who.to_owned());
}

/// Does an asked teleport, and moves one under way on.
pub fn tick(m: &Mod) {
    let asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(who) = asked {
        match go(m, &who) {
            Ok(done) => crate::ui::notify(&m, &done, 3000),
            Err(e) => crate::ui::notify(&m, &e, 4000),
        }
    }
    let exact = EXACT.lock().unwrap_or_else(PoisonError::into_inner).take();
    // Only for the character and car it was asked in (getting out of that car
    // is the wait; any other car cancels it), and not past its time.
    let exact = exact.filter(|e| {
        let ped = game::player_ped(m);
        let car = ped.and_then(|p| world::vehicle_of(m, p));
        e.ped == ped && (car.is_none() || car == e.car) && e.since.elapsed() < GET_OUT
    });
    if let Some(mut e) = exact {
        let step = if e.exiting { on_foot_only(m, e.to) } else { jump(m, e.to) };
        match step {
            Ok(true) => {}
            Ok(false) if e.since.elapsed() < GET_OUT => {
                e.exiting = true;
                // Unless a newer place was asked for meanwhile.
                EXACT.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert(e);
            }
            Ok(false) => crate::ui::notify(m, "could not confirm exit", 4000),
            Err(e) => crate::ui::notify(m, &e, 4000),
        }
    }
    let place = PLACE.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some((to, probe, direct, _)) = place
        && let Err(e) = start(m, to, "a place", probe, direct, None)
    {
        crate::ui::notify(&m, &e, 4000);
    }
    let exit = EXIT.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some((me, car, to, since, probe, direct)) = exit {
        let result = if game::player_ped(m) != Some(me) || since.elapsed() >= GET_OUT {
            Err("could not confirm exit".to_owned())
        } else if game::in_any_vehicle(m, me) == Some(false) {
            depart(m, me, Route::Foot, to, probe, direct)
        } else if world::vehicle_of(m, me) == Some(car) {
            world::stop(m, me);
            *EXIT.lock().unwrap_or_else(PoisonError::into_inner) = Some((me, car, to, since, probe, direct));
            return;
        } else {
            Err("seat changed".to_owned())
        };
        if let Err(e) = result { crate::ui::notify(m, &e, 4000); }
        return;
    }
    // No net::view under HELD. The net tick takes the locks the other way.
    let Some(mut h) = *held() else { return };
    let keep = advance(m, &mut h);
    *held() = keep.then_some(h);
}

fn valid(m: &Mod, h: &Held) -> bool {
    if game::player_ped(m) != Some(h.me) || !alive(m, h.me)
        || !alive(m, h.body.guid) || world::model_of(m, h.body.guid) != Some(h.body.model) {
        return false;
    }
    if h.route == Route::Foot { return game::in_any_vehicle(m, h.me) == Some(false); }
    let Some(v) = net::view() else { return false };
    if let Route::Solo { car, .. } = h.route {
        return driver(m, &v, h.me, car) == Some(h.route);
    }
    let Route::Together(seat) = h.route else { return false };
    if Seat::read(m, &v, h.me) != Some(seat) { return false; }
    seat.seat == -1 || v.object_states.get(&seat.id).is_some_and(|(s, t)|
        t.elapsed() < Duration::from_secs(2) && s.vehicle == seat.model && !crate::damage::wrecked(s))
}

/// How far above the water's surface a player lands, to swim.
const SWIM_CLEARANCE: f32 = 1.0;

/// The surface of the water under `at` (the sea, a lake), if the game has
/// water there and its height reads. Asked from `MID`: from `UPPER` the game
/// answers no over open sea (seen 2026-12-16).
fn water_height(m: &Mod, at: Vector3) -> Option<f32> {
    let mut height = f32::NAN;
    let water = m.native_exists(n::GET_WATER_HEIGHT_NO_WAVES)
        && m.call(n::GET_WATER_HEIGHT_NO_WAVES, &Args::new().vector(Vector3::new(at.x, at.y, MID)).ptr(&mut height))
            .is_some_and(|r| r.bool());
    (water && height.is_finite()).then_some(height)
}

/// Whether a trip that ran out of time lands in the water: only while it was
/// still looking for ground (none safe found), still holding the body, and on
/// foot: cars and their passengers never land in water.
fn water_fallback(late: bool, probe: bool, stage: Stage, held: bool, foot: bool) -> bool {
    late && probe && held && foot && matches!(stage, Stage::Probing | Stage::Loading)
}

/// The water surface a trip going back sets the body down at, instead of
/// reading the ground: only for one that left from the water.
fn back_to_water(stage: Stage, from_water: Option<f32>) -> Option<f32> {
    from_water.filter(|_| stage == Stage::Returning)
}

/// Lets the player go in the water at the marker, just above the surface at
/// `water`: the ground under open water never reads as something to stand on,
/// so the trip would otherwise go back. A move or release that fails takes
/// them back instead. Settling still takes them back if they drop through
/// land that hadn't loaded.
fn swim(m: &Mod, h: &mut Held, water: f32) -> bool {
    if h.stage == Stage::Loading { focus(m, None); }
    h.to.z = water + SWIM_CLEARANCE;
    crate::sky_cam::land(m, h.to);
    if !set_down(m, h.body, h.to) {
        m.log("tp: could not set down in the water; going back");
        return !finish(m, h, true);
    }
    h.released = true;
    h.stage = Stage::Settling;
    h.since = Instant::now();
    true
}

fn expired(elapsed: Duration, probe: bool) -> bool {
    elapsed >= if probe { PROBE_LIMIT } else { follow::LIMIT }
}

/// Whether the trip is over: the ground has to carry us for a moment first.
fn settle(m: &Mod, h: &mut Held) -> bool {
    if !valid(m, h) { return false; }
    let g = h.body.guid;
    // A passenger follows the driver's car, which has its own check.
    let passenger = h.route.grant().is_some_and(|s| s.seat >= 0);
    // Not on a tick that comes late: by then they may be anywhere.
    // Water carries a swimmer: sinking in after the drop is not falling through.
    let wet = || m.call(n::IS_ENTITY_IN_WATER, &Args::new().guid(g)).is_some_and(|r| r.bool());
    let standing = if h.carried || passenger || h.since.elapsed() >= CARRIED * 2 { Footing::Open }
        else if h.route == Route::Foot && wet() { Footing::Firm }
        else { game::coords(m, g).map_or(Footing::Open, |at| footing(h.to, at, altitude(m, g))) };
    if standing == Footing::Falling {
        m.log("tp: the ground did not carry us; going back");
        crate::stats::event("ev=tp_fell".into());
        crate::ui::notify(m, "There was no ground to stand on. Taking you back.", 5000);
        h.stage = Stage::Landing;
        h.released = false;
        let _ = freeze(m, g, true);
        return !finish(m, h, true);
    }
    if h.direct && standing == Footing::Firm && h.since.elapsed() >= STEADY { h.stood = true; }
    if !h.carried && h.since.elapsed() >= CARRIED && (passenger || standing == Footing::Firm || h.since.elapsed() >= CARRIED * 2) {
        h.carried = true;
        m.log("tp: there, ground and release confirmed");
    }
    h.since.elapsed() < SETTLE
}

fn advance(m: &Mod, h: &mut Held) -> bool {
    if h.stage == Stage::Returning {
        if finish(m, h, true) { return false; }
        if h.since.elapsed() < RETURN_LIMIT { return true; }
        end_return(m, h);
        return false;
    }
    if h.stage == Stage::Settling { return settle(m, h); }
    // A fresh packet never changes started. Recovery only retries release;
    // it cannot restart the trip or accept another destination.
    let late = expired(h.started.elapsed(), h.probe);
    let held = valid(m, h) && entity::is_entity_frozen(m, h.body.guid) == Some(true);
    // No safe ground found over water: land in it instead of going back.
    if water_fallback(late, h.probe, h.stage, held, h.route == Route::Foot) && let Some(water) = water_height(m, h.to) {
        return swim(m, h, water);
    }
    if late && h.probe {
        if h.stage == Stage::Probing { seeing(m, h.body.guid, h.hover.z, h.hover.z); }
        crate::ui::notify(m, "No safe ground found at the destination. Taking you back.", 5000);
    }
    if late || !held {
        return !finish(m, h, true);
    }
    let elapsed = h.since.elapsed();
    if h.stage != Stage::Leaving { request(m, h.to); }
    let leave = leave(h.direct, h.short);
    let landed = h.stage == Stage::Landing && (elapsed >= LAND || (h.direct && touched(m, h)));
    let (next, at) = match h.stage {
        Stage::Loading => {
            focus(m, Some(h.to));
            let ground = ground_far(m, h.to);
            if ground.is_none() { h.seen = None; }
            if let Some(ground) = ground && steady(ground, &mut h.seen, Instant::now()) {
                m.log(&format!("tp: ground at the marker read from here after {} ms", elapsed.as_millis()));
                focus(m, None);
                if ground < -1.5 {
                    if h.route == Route::Foot && let Some(water) = water_height(m, h.to) { return swim(m, h, water); }
                    crate::ui::notify(m, "Your marker is below sea level. Set it on land.", 5000);
                    return !finish(m, h, true);
                }
                crate::puppets::purge_streamed_but(m, h.route.car());
                h.to.z = ground + h.clearance;
                (Stage::Landing, h.to)
            } else if elapsed >= PRELOAD {
                // Not loaded from here: the way that looks for it from above,
                // the view held still.
                m.log("tp: no ground read at the marker from here; going by the sky");
                focus(m, None);
                crate::puppets::purge_streamed_but(m, h.route.car());
                h.seen = None;
                h.direct = crate::sky_cam::rise(m, h.from, crate::sky_cam::STILL);
                (Stage::Leaving, if h.direct { h.from } else { high(h.from) })
            } else {
                return true;
            }
        }
        Stage::Leaving if elapsed >= leave && crate::sky_cam::risen() => (Stage::Above, high(h.to)),
        Stage::Above if h.probe && (h.direct || elapsed >= LOOK) => {
            // A roof or mountain above MID, if it shows from up here already.
            let top = game::coords(m, h.body.guid)
                .and_then(|p| altitude(m, h.body.guid).and_then(|height| ground_below(p.z, height)));
            if !looked(h.direct, top.is_some(), elapsed) { return true; }
            (Stage::Probing, Vector3::new(h.to.x, h.to.y, first_look(top)))
        }
        Stage::Above if !h.probe && elapsed >= if h.short { APPROACH_SHORT } else { APPROACH } => (Stage::Landing, h.to),
        Stage::Probing => {
            let g = h.body.guid;
            let Some(here) = game::coords(m, g).filter(|p| close(Some(*p), h.hover)) else { return !finish(m, h, true) };
            let ground = altitude(m, g).and_then(|height| ground_below(here.z, height));
            match look(here.z, ground, &mut h.seen, Instant::now(), elapsed) {
                Look::Wait => return true,
                Look::Hang(z) => {
                    seeing(m, g, here.z, z);
                    (Stage::Probing, Vector3::new(h.to.x, h.to.y, z))
                }
                Look::Land(ground) if ground < -1.5 => {
                    if h.route == Route::Foot && let Some(water) = water_height(m, h.to) { return swim(m, h, water); }
                    crate::ui::notify(m, "Your marker is below sea level. Set it on land.", 5000);
                    return !finish(m, h, true);
                }
                Look::Land(ground) => { h.to.z = ground + h.clearance; (Stage::Landing, h.to) }
            }
        }
        Stage::Landing if landed => {
            if finish(m, h, false) {
                h.stage = Stage::Settling;
                h.since = Instant::now();
            }
            return true;
        }
        _ => return true,
    };
    if !place(m, h.body.guid, at) { return !finish(m, h, true); }
    if next == Stage::Probing { h.hover = at; }
    // From here on it is the height we stand at, not the ground's.
    if next == Stage::Landing { h.seen = None; }
    match next {
        Stage::Above => crate::sky_cam::travel(h.to),
        Stage::Landing => crate::sky_cam::land(m, h.to),
        _ => {}
    }
    h.stage = next;
    h.since = Instant::now();
    true
}

fn request(m: &Mod, at: Vector3) {
    m.call(n::REQUEST_COLLISION_AT_COORD, &Args::new().vector(at));
}

fn close(read: Option<Vector3>, target: Vector3) -> bool {
    read.is_some_and(|p| p.distance(target) <= 0.75)
}

fn place(m: &Mod, g: Guid, at: Vector3) -> bool {
    request(m, at);
    world::set_velocity(m, g, Vector3::default());
    world::set_coords_no_offset(m, g, at).is_some() && close(game::coords(m, g), at)
}

/// At an offset beside a player the road or beach isn't necessarily at the
/// player's height. Only correct small, loaded height errors; never guess a
/// distant floor from an aircraft, a falling target or a missing native.
fn corrected_z(z: f32, height: f32, clearance: f32) -> Option<f32> {
    let change = height - clearance;
    (change.abs() > 0.35 && change.abs() <= 5.).then_some(z - change)
}

fn can_release(near: bool, loaded_height: Option<f32>) -> bool {
    near && loaded_height.is_some_and(|h| (-0.25..=2.).contains(&h))
}

/// A disappearing handle is not a reason to write through a recycled one.
/// A failed native query is not evidence of disappearance.
///
/// `waited`: long enough for the ground to load. Only then may a height equal
/// to our own count, for the few places where the land is at 0.
/// `Some(true)`: the body went away or the handle is another entity now, so
/// nothing may move it. `None`: unreadable this tick.
fn gone(m: &Mod, body: Body) -> Option<bool> {
    vanished(world::existence(m, body.guid), || world::model_of(m, body.guid), body.model)
}

/// [`gone`] on its readings; a handle that no longer exists is never asked
/// for its model.
fn vanished(exists: Option<bool>, model: impl FnOnce() -> Option<u64>, want: u64) -> Option<bool> {
    if !exists? { return Some(true); }
    Some(model()? != want)
}

/// Sets the body down in the water at `to` and lets it go, with the same
/// checks as [`release`]: a body that is gone is done with, never moved.
fn set_down(m: &Mod, body: Body, to: Vector3) -> bool {
    write_if_same(gone(m, body), || place(m, body.guid, to) && freeze(m, body.guid, false))
}

/// Runs `write` only on a body known to be the same one: gone is done with,
/// unreadable waits for the next tick.
fn write_if_same(gone: Option<bool>, write: impl FnOnce() -> bool) -> bool {
    match gone {
        Some(true) => true,
        None => false,
        Some(false) => write(),
    }
}

fn release(m: &Mod, body: Body, to: Vector3, waited: bool) -> bool {
    let g = body.guid;
    match gone(m, body) {
        Some(true) => return true,
        None => return false,
        Some(false) => {}
    }
    request(m, to);
    if !close(game::coords(m, g), to) && !place(m, g, to) {
        // A rejected no-offset dispatch can still have a working ordinary
        // move. Neither dispatch substitutes for the readback below.
        if world::set_coords(m, g, to).is_none() { return false; }
    }
    let Some(here) = game::coords(m, g) else { return false };
    if !can_release(close(Some(here), to), altitude(m, g).filter(|h| waited || real_height(here.z, *h))) { return false; }
    entity::is_entity_frozen(m, g) == Some(false) || freeze(m, g, false)
}

/// The only release path, also used for an interrupted move and unload.
/// Resolve the car and an ejected local ped independently: one success
/// must never discard a pending release for the other.
fn finish(m: &Mod, h: &mut Held, cancel: bool) -> bool {
    if h.stage == Stage::Loading { focus(m, None); }
    if h.stage == Stage::Settling { return true; }
    if cancel {
        if h.stage != Stage::Returning {
            crate::sky_cam::back(h.from);
            m.log("tp: interrupted; returning to verified departure");
            h.stage = Stage::Returning;
            h.since = Instant::now();
            h.to = h.from;
            h.adjusted = false;
        }
        if h.route.car().is_some() && !h.rescued && h.detached.is_none() && game::player_ped(m) == Some(h.me)
            && game::in_any_vehicle(m, h.me) == Some(false) && alive(m, h.me)
            && let Some(model) = world::model_of(m, h.me)
        {
            h.detached = Some(Rescue::new(Body { guid: h.me, model }, Instant::now()));
            let _ = freeze(m, h.me, true);
        }
    }
    let waited = (!h.probe || h.stage == Stage::Returning) && h.since.elapsed() >= GROUND_LOADS;
    let water = back_to_water(h.stage, h.from_water);
    if !h.released && let Some(water) = water {
        h.to.z = water + SWIM_CLEARANCE;
        h.released = set_down(m, h.body, h.to);
    }
    if !h.released && water.is_none() && !h.adjusted && world::model_of(m, h.body.guid) == Some(h.body.model)
        && let Some(here) = game::coords(m, h.body.guid).filter(|p| close(Some(*p), h.to))
        && let Some(height) = altitude(m, h.body.guid).filter(|height| real_height(here.z, *height))
        && let Some(z) = corrected_z(h.to.z, height, h.clearance)
    {
        h.to.z = z;
        h.adjusted = true;
        // Read back on a later tick, with collision confirmed at the new height.
        let _ = place(m, h.body.guid, h.to);
        return false;
    }
    if !h.released && water.is_none() { h.released = release(m, h.body, h.to, waited); }
    if let Some(mut rescue) = h.detached {
        let ped = rescue.ped;
        let gone = world::existence(m, ped.guid) == Some(false)
            || world::model_of(m, ped.guid).is_some_and(|model| model != ped.model);
        if gone || rescue_ped(m, h, &mut rescue) {
            h.detached = None;
            h.rescued = true;
        } else {
            h.detached = Some(rescue);
        }
    }
    h.released && h.detached.is_none()
}

fn rescue_ped(m: &Mod, h: &Held, r: &mut Rescue) -> bool {
    let ped = r.ped.guid;
    let Some(current) = game::player_ped(m) else { return false };
    if current != ped {
        // The title replaced the player. Drop only our own latch, never
        // move the replacement using the previous player's coordinates.
        return world::model_of(m, ped) == Some(r.ped.model) && freeze(m, ped, false);
    }
    if let Some(car) = world::vehicle_of(m, ped) {
        let Some(here) = game::coords(m, car) else { return false };
        return can_release(true, altitude(m, car).filter(|h| real_height(here.z, *h))) && freeze(m, ped, false);
    }
    if game::in_any_vehicle(m, ped) != Some(false) { return false; }

    r.turn(Instant::now());
    if r.exit == Exit::Seat { return rescue_seat(m, h, ped); }
    // A car may have moved back over the departure point since last tick.
    if r.exit == Exit::Ground && world::closest_vehicle_read(m, h.from, 2.5, 0) != Some(None) {
        return false;
    }
    let Some(mut target) = r.exit.target(h.from, h.clearance, h.refuge) else { return false };
    if let Some(z) = r.corrected { target.z = z; }
    // Each turn is another place, too short for a doubtful reading to count.
    if release(m, r.ped, target, false) { return true; }
    if let Some(here) = game::coords(m, ped).filter(|p| close(Some(*p), target)) {
        // A lone false reading must not send them below the street.
        r.observe(target, altitude(m, ped).filter(|h| real_height(here.z, *h)));
    }
    false
}

fn rescue_seat(m: &Mod, h: &Held, ped: Guid) -> bool {
    let car = h.body.guid;
    if !h.released || world::model_of(m, car) != Some(h.body.model)
        || !can_release(close(game::coords(m, car), h.to), altitude(m, car))
    { return false; }
    // Prefer a passenger seat. Never put the player behind the
    // wheel of a car which has changed hands during the return.
    let free = |i: &i32| world::seat_occupant(m, car, *i) == Some(None);
    let passenger = (0..world::passenger_seats(m, car)).find(free);
    let seat = passenger.or_else(|| {
        let still_ours = match h.route {
            Route::Solo { grant: None, .. } => !objects::is_object(car) && !crate::puppets::is_puppet(car),
            _ => h.route.grant().is_some_and(|s| s.seat == -1
                && objects::same_grant(s.id, s.owner, s.epoch, car)),
        };
        (still_ours && free(&-1)).then_some(-1)
    });
    let Some(seat) = seat else { return false };
    world::put_in(m, ped, car, seat)
        && world::seat_occupant(m, car, seat) == Some(Some(ped)) && freeze(m, ped, false)
}

// No next tick on disconnect/unload, or once the return budget runs out.
// Retry a move only for the same body; never move an already released car.
fn thaw(m: &Mod, body: Body, target: Option<Vector3>) {
    if world::existence(m, body.guid) == Some(false) { return; }
    let model = world::model_of(m, body.guid);
    if model.is_some_and(|model| model != body.model) { return; }
    if model == Some(body.model) && let Some(to) = target
        && !close(game::coords(m, body.guid), to) && !place(m, body.guid, to)
    {
        let _ = world::set_coords(m, body.guid, to);
    }
    if !freeze(m, body.guid, false) { m.log("tp: final thaw not confirmed"); }
}

fn end_return(m: &Mod, h: &Held) {
    m.log("tp: recovery timed out or session ended; releasing at best known ground");
    if !h.released { thaw(m, h.body, Some(h.to)); }
    if let Some(r) = h.detached {
        let ped = r.ped.guid;
        let target = if game::player_ped(m) == Some(ped) && game::in_any_vehicle(m, ped) == Some(false)
            && !can_release(true, altitude(m, ped))
        {
            let clear = world::closest_vehicle_read(m, h.from, 2.5, 0) == Some(None);
            r.floor.filter(|p| clear || p.distance(h.from) > 2.5)
                .or(h.refuge)
                .or_else(|| (if clear { Exit::Ground } else { Exit::Side(0) })
                    .target(h.from, h.clearance, None))
        } else { None };
        thaw(m, r.ped, target);
    }
}

fn cancel(m: &Mod, unloading: bool) {
    *FOOT.lock().unwrap_or_else(PoisonError::into_inner) = None;
    *RIDDEN.lock().unwrap_or_else(PoisonError::into_inner) = None;
    *EXIT.lock().unwrap_or_else(PoisonError::into_inner) = None;
    *ASKED.lock().unwrap_or_else(PoisonError::into_inner) = None;
    *PLACE.lock().unwrap_or_else(PoisonError::into_inner) = None;
    *EXACT.lock().unwrap_or_else(PoisonError::into_inner) = None;
    let Some(mut h) = held().take() else { return };
    // At unload a verified, already-loaded landing is preferable to
    // starting another stream with no subsequent tick to complete it.
    if unloading && h.stage == Stage::Landing && valid(m, &h)
        && close(game::coords(m, h.body.guid), h.to) && finish(m, &mut h, false) { return; }
    if !finish(m, &mut h, true) { end_return(m, &h); }
}

pub fn disconnected(m: &Mod) { cancel(m, false); }
pub fn stop(m: &Mod) { cancel(m, true); }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_water_fallback_is_only_for_a_trip_still_looking() {
        assert!(water_fallback(true, true, Stage::Probing, true, true));
        assert!(water_fallback(true, true, Stage::Loading, true, true));
        assert!(!water_fallback(true, true, Stage::Landing, true, true), "safe ground was found");
        assert!(!water_fallback(true, true, Stage::Probing, false, true), "the body is not held");
        assert!(!water_fallback(false, true, Stage::Probing, true, true), "not out of time");
        assert!(!water_fallback(true, false, Stage::Probing, true, true), "a trip that does not look");
        assert!(!water_fallback(true, true, Stage::Probing, true, false), "a car or its passengers");
    }

    #[test]
    fn a_body_that_went_away_or_changed_is_never_moved() {
        let never = || -> Option<u64> { panic!("asked the model of a handle that is gone") };
        assert_eq!(vanished(Some(false), never, 7), Some(true), "no longer exists");
        assert_eq!(vanished(None, never, 7), None, "existence unreadable");
        assert_eq!(vanished(Some(true), || Some(7), 7), Some(false), "the same body");
        assert_eq!(vanished(Some(true), || Some(8), 7), Some(true), "another entity on the handle");
        assert_eq!(vanished(Some(true), || None, 7), None, "model unreadable");

        let no_write = || -> bool { panic!("moved a body that is not known to be ours") };
        assert!(write_if_same(Some(true), no_write), "gone: done with, not moved");
        assert!(!write_if_same(None, no_write), "unreadable: try again next tick");
        assert!(write_if_same(Some(false), || true));
        assert!(!write_if_same(Some(false), || false), "a failed write is not a release");
    }

    #[test]
    fn a_trip_that_left_the_water_goes_back_into_it() {
        assert_eq!(back_to_water(Stage::Returning, Some(0.3)), Some(0.3));
        assert_eq!(back_to_water(Stage::Returning, None), None, "left from ground: the ground recovery");
        assert_eq!(back_to_water(Stage::Landing, Some(0.3)), None, "only on the way back");
    }

    #[test]
    fn waypoint_requires_a_ground_read_before_descent() {
        assert_eq!(ground_below(200., 175.), Some(25.));
        assert_eq!(ground_below(60., 64.), Some(-4.));
        for h in [0., 1., f32::NAN, f32::INFINITY, 1500.] {
            assert_eq!(ground_below(600., h), None);
        }
    }

    #[test]
    fn our_own_height_is_never_ground() {
        for z in [600., 200., 85., 5., 1.] {
            assert_eq!(ground_below(z, z), None);
            assert_eq!(ground_below(z, z + 0.05), None);
            assert!(!real_height(z, z));
        }
        let (now, mut seen) = (Instant::now(), None);
        for ms in (0..5000).step_by(500) {
            let waited = Duration::from_millis(ms);
            assert_eq!(look(200., ground_below(200., 200.), &mut seen, now + waited, waited), Look::Wait);
        }
        // Nothing from 200 m: above a hill or tower, maybe. Then 200 m again.
        assert_eq!(look(200., None, &mut seen, now, LOOK_AGAIN), Look::Hang(UPPER));
        assert_eq!(look(UPPER, None, &mut seen, now, LOOK_AGAIN), Look::Hang(MID));
        assert_eq!(look(320., None, &mut seen, now, LOOK_AGAIN), Look::Hang(UPPER));
        // From up there a hilltop is a place to look closer from.
        assert_eq!(look(UPPER, Some(290.), &mut seen, now, STEADY), Look::Hang(370.));
    }

    #[test]
    fn two_equal_readings_from_close_by_before_the_descent() {
        let (now, mut seen) = (Instant::now(), None);
        assert_eq!((first_look(None), first_look(Some(4.)), first_look(Some(240.))), (MID, MID, 320.));
        // The street seen from 200 m only says where to look closer.
        assert_eq!(look(200., Some(4.), &mut seen, now, STEADY), Look::Hang(84.));
        assert_eq!(look(84., Some(4.), &mut seen, now, STEADY), Look::Wait);
        assert_eq!(look(84., Some(4.1), &mut seen, now + STEADY / 2, STEADY), Look::Wait);
        // A missing or different one starts over.
        assert_eq!(look(84., None, &mut seen, now + STEADY, STEADY), Look::Wait);
        assert_eq!(look(84., Some(4.), &mut seen, now + STEADY, STEADY), Look::Wait);
        assert_eq!(look(84., Some(9.), &mut seen, now + STEADY * 2, STEADY), Look::Wait);
        assert_eq!(look(84., Some(9.), &mut seen, now + STEADY * 3, STEADY), Look::Land(9.));
    }

    #[test]
    fn only_a_direct_trip_goes_on_as_soon_as_the_ground_shows() {
        assert_eq!([leave(false, false), leave(false, true)], [LEAVE, LEAVE_SHORT]);
        assert_eq!([leave(true, false), leave(true, true)], [Duration::ZERO; 2]);
        let early = LOOK - Duration::from_millis(1);
        assert!(!looked(false, true, early) && looked(false, false, LOOK));
        // Nothing seen from up there: a direct trip waits as long as any.
        assert!(looked(true, true, Duration::ZERO) && !looked(true, false, early) && looked(true, false, LOOK));
    }

    #[test]
    fn the_ground_read_from_afar_is_only_what_was_loaded() {
        assert_eq!(far_ground(true, 31.5), Some(31.5));
        assert_eq!(far_ground(true, -4.), Some(-4.), "under water: the caller says so");
        assert_eq!(far_ground(true, 0.1), Some(0.1), "at the landing's own limit");
        for (found, z) in [(false, 31.5), (true, 0.), (true, 0.05), (true, -0.05), (true, f32::NAN), (true, HIGH), (true, -HIGH - 1.)] {
            assert_eq!(far_ground(found, z), None);
        }
        // From above the highest ground, and given up well before the trip's limit.
        assert!(FAR_LOOK > HIGH && PRELOAD < PROBE_LIMIT);
    }

    #[test]
    fn a_height_counts_once_it_has_stayed_the_same() {
        let (now, mut seen) = (Instant::now(), None);
        assert!(!steady(1., &mut seen, now));
        assert!(!steady(1.1, &mut seen, now + STEADY / 2));
        assert!(steady(1., &mut seen, now + STEADY));
        // Another reading, as after a correction, starts over.
        assert!(!steady(2., &mut seen, now + STEADY));
        assert!(!steady(2., &mut seen, now + STEADY + STEADY / 2));
        assert!(steady(2., &mut seen, now + STEADY * 2));
    }

    #[test]
    fn the_view_comes_back_only_after_the_release() {
        for stage in [Stage::Loading, Stage::Leaving, Stage::Above, Stage::Probing, Stage::Landing, Stage::Returning] {
            assert!(!shows(stage, true, true));
        }
        assert!(!shows(Stage::Settling, false, false));
        assert!(shows(Stage::Settling, true, false) && shows(Stage::Settling, false, true));
        // The watch for a fall goes on after it.
        assert!(STEADY < CARRIED);
    }

    #[test]
    fn falling_straight_down_is_no_landing() {
        let put = Vector3::new(10., 10., 5.);
        let under = Vector3::new(10.5, 10., 2.9);
        // Nothing below, our own height, or only the seabed far down.
        for height in [None, Some(2.9), Some(62.)] {
            assert_eq!(footing(put, under, height), Footing::Falling);
        }
        // Off a ledge: in the air with a floor below, then standing on it.
        assert_eq!(footing(put, under, Some(3.5)), Footing::Open);
        assert_eq!(footing(put, Vector3::new(10., 10., 1.5), Some(1.)), Footing::Firm);
        assert_eq!(footing(put, Vector3::new(10., 10., 4.), None), Footing::Open);
        assert_eq!(footing(put, Vector3::new(16., 10., 2.5), None), Footing::Open);
        assert_eq!(footing(put, put, Some(1.)), Footing::Firm);
    }

    #[test]
    fn legacy_solo_without_a_grant_but_not_pending_remote_or_unreadable() {
        let car = Guid { low: 7, high: 2 };
        let grant = Seat { car, id: 5, model: 6, owner: 1, epoch: 2, seat: -1 };
        assert_eq!(occupied(Some(30), |i| Some((i == 14).then_some(car))), Some(true));
        let alone = occupied(Some(3), |_| Some(None));
        assert_eq!(choose(car, alone, None, true), Some(Route::Solo { car, grant: None }));
        assert_eq!(choose(car, alone, None, false), None);
        assert_eq!(choose(car, alone, Some(grant), false), Some(Route::Solo { car, grant: Some(grant) }));
        assert_eq!(choose(car, occupied(None, |_| Some(None)), None, true), None);
        assert_eq!(choose(car, occupied(Some(2), |_| None), Some(grant), false), None);
        let aboard = occupied(Some(3), |i| if i == 2 { Some(Some(car)) } else { None });
        assert_eq!(choose(car, aboard, None, true), None);
        assert_eq!(choose(car, aboard, Some(grant), false), Some(Route::Together(grant)));
    }

    #[test]
    fn no_driver_trip_before_the_exact_grant() {
        assert!(!authority(None, 1, -1));
        assert!(!authority(Some(2), 1, -1));
        assert!(authority(Some(1), 1, -1));
        assert!(!authority(Some(1), 1, 0));
        assert!(authority(Some(2), 1, 0));
        let seat = Seat { car: Guid::NONE, id: 5, model: 6, owner: 1, epoch: 2, seat: 0 };
        assert_ne!(seat, Seat { epoch: 3, ..seat });
        assert_ne!(seat, Seat { seat: 1, ..seat });
        assert_ne!(seat, Seat { id: 7, ..seat });
    }

    #[test]
    fn same_public_origin_fresh_clocks_and_a_hard_deadline() {
        let s = PlayerState { pos: [50., 25., 1.], vehicle: 7, seat_parent: 3, seat: -1,
            flags: flags::DRIVER | flags::IN_VEHICLE, speed: 42., velocity: [42., 0., 0.],
            ..Default::default() };
        for t in (0..=15000u32).step_by(50) {
            let frame = stationary(s, t);
            assert_eq!((frame.time, frame.pos, frame.seat_parent, frame.seat), (t, s.pos, 3, -1));
            assert_eq!((frame.velocity, frame.speed, frame.flags), ([0.; 3], 0., s.flags));
            assert_eq!(expired(Duration::from_millis(t.into()), false), t >= 15000);
        }
    }

    #[test]
    fn corrections_and_failed_thaws_never_renew_a_turn() {
        let at = Vector3::new(8., 8., 10.);
        let now = Instant::now();
        let mut r = Rescue::new(Body { guid: Guid::NONE, model: 4 }, now);
        r.observe(at, Some(80.));
        assert_eq!(r.corrected, None);
        r.observe(at, Some(4.));
        assert_eq!(r.corrected, Some(7.));
        let floor = Vector3::new(8., 8., 7.);
        r.observe(floor, Some(4.));
        assert_eq!(r.corrected, Some(7.));
        r.observe(floor, Some(1.));
        r.turn(now + TURN);
        assert_eq!((r.exit, r.corrected, r.floor), (Exit::Side(1), None, Some(floor)));
    }

    #[test]
    fn failed_refuge_reaches_ground_and_seat_inside_one_return_budget() {
        let from = Vector3::new(4., 7., 10.);
        let foot = Vector3::new(50., 20., 3.);
        let now = Instant::now();
        let mut r = Rescue::new(Body { guid: Guid::NONE, model: 1 }, now);
        for i in 0..4 {
            r.turn(now + TURN * i);
            assert_eq!(r.exit, Exit::Side(i as usize));
        }
        r.turn(now + TURN * 4);
        assert_eq!(r.exit, Exit::Refuge);
        assert_eq!(r.exit.target(from, 2., None), None);
        assert_eq!(r.exit.target(from, 2., Some(foot)), Some(foot));
        r.observe(foot, None);
        r.turn(now + TURN * 5);
        assert_eq!(r.exit, Exit::Ground);
        assert_eq!(r.exit.target(from, 2., Some(foot)), Some(Vector3::new(4., 7., 9.)));
        r.turn(now + TURN * 6);
        assert_eq!(r.exit, Exit::Seat);
        r.turn(now + TURN * 7);
        assert_eq!(r.exit, Exit::Side(0));
        assert!(TURN * 7 < RETURN_LIMIT);
    }

    #[test]
    fn beach_height_refused_landing_and_missing_collision() {
        let target = Vector3::new(2., 5., 4.);
        assert_eq!(corrected_z(4., 4., 1.), Some(1.));
        assert_eq!(corrected_z(604., 604., 1.), None);
        assert!(!can_release(close(Some(high(target)), target), Some(1.)));
        assert!(!can_release(close(None, target), Some(1.)));
        assert!(!can_release(true, None));
        assert!(!can_release(true, Some(4.)));
        assert!(!can_release(true, Some(f32::NAN)));
        assert!(can_release(close(Some(target), target), Some(1.)));
    }

    #[test]
    fn a_seat_waits_for_a_move_asked_on_the_same_frame() {
        // A fallback move to the grid asked for the frame the car came: no
        // seat before it has started, landed and been carried.
        assert!(waits(true, None, false), "asked, not yet started");
        assert!(waits(false, Some((Stage::Above, false)), false));
        assert!(waits(false, Some((Stage::Settling, false)), false));
        assert!(!waits(false, Some((Stage::Settling, true)), false), "landed and carried");
        assert!(waits(false, None, true), "getting out first");
        assert!(!waits(false, None, false));
        // The only test that touches the asked place.
        ask_at(1., 2., 3., false, "race");
        assert!(seat_waits() && pending());
        drop_asked("another");
        assert!(seat_waits(), "another resource's leave keeps the race's move");
        drop_asked("race");
        assert!(!seat_waits() && !pending(), "left the race: its queued move is gone");
        ask_ground(1., 2., true, "race");
        assert!(seat_waits());
        let asked = PLACE.lock().unwrap().as_ref().map(|p| (p.1, p.2));
        assert_eq!(asked, Some((true, true)), "the ground looked for, and direct");
        drop_asked("race");
        assert!(!pending());
    }

    #[test]
    fn a_racer_cannot_tp_to_somebody() {
        assert_eq!(refused(None), None);
        let race = crate::race::lock(12, 0, None, true).unwrap();
        assert_eq!(refused(Some(race)), Some("You can't teleport during a race."));
    }
}

#[cfg(test)]
mod exit_tests {
    use super::exit_done;

    // The driver's exit is pending and the passenger leaves first: the car is
    // now the driver's alone, but they are still in it, so nothing moves.
    #[test]
    fn a_pending_exit_waits_until_on_foot() {
        assert!(!exit_done(Some(true)));
        assert!(!exit_done(None));
        assert!(exit_done(Some(false)));
    }
}
