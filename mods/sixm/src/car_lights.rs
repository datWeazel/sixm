//! `car.lights` and `car.engine`: the lights, the emergency light pattern and
//! the engine of the car our player drives, set by a resource.
//!
//! A call only records what the resource wants (a few small values, nothing
//! that grows), so a script may make it every frame for hours. The tick
//! writes it to the game: changes at most every [`MIN_GAP_MS`], then a
//! readback every 250 ms that writes again only if the game moved it. The
//! driver's own sync reads the lights back from the game as it always does,
//! so everyone else sees what the car shows; nothing here goes on the wire.
//!
//! The siren pattern (`siren` 1 to 5) is the emergency lights only. The game
//! makes the siren sound with its own siren button and nothing here starts
//! or stops that sound.
//!
//! What a resource holds ends when it stops, when its start fails, when the
//! player leaves the driver's seat (or the character changes) and when it
//! asks for nothing: the lights and the siren go back to the game's, and an
//! engine switched off can be started again.

use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use larp_mod_api::{Guid, Mod, game};
use larp_net::MAX_SIREN_LEVEL;

use crate::vehicle_lights::{
    IndicatorApply, IndicatorMode, ReassertEdge, STATUS_HOLD_CHECK_MS, SirenApply, SirenReadback,
};

/// A changed request is written to the game no sooner than this after the last
/// change (ms). The latest request wins: a script that flips a pattern every
/// frame gets at most ten changes a second, and is never refused for it.
pub const MIN_GAP_MS: f64 = 100.0;
/// How long a look at which car we drive stands in for a new one: calls come
/// every frame, the natives that read it do not.
const DRIVING_TTL: Duration = Duration::from_millis(100);
/// The same for a read of the car's lights (`car.lights()`).
const READ_TTL: Duration = Duration::from_millis(200);
/// Short cache for `car.horn()` so per-frame script reads stay cheap without
/// missing brief taps inside the game's 250 ms horn window.
const HORN_TTL: Duration = Duration::from_millis(50);

/// What `car.lights(opts)` asks for. A part left out is not the resource's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Lights {
    pub headlights: Option<bool>,
    pub high_beams: Option<bool>,
    pub indicators: Option<IndicatorMode>,
    /// The emergency light pattern, 0 to 5; 0 is off.
    pub siren: Option<u8>,
}

/// What every resource together wants now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Wanted {
    lights: Lights,
    engine: Option<bool>,
}

impl Wanted {
    fn none(&self) -> bool {
        *self == Self::default()
    }
}

/// One part's holder and what it wants. The last to ask has it.
type Slot<T> = Option<(String, T)>;

fn take<T>(slot: &mut Slot<T>, owner: &str, want: Option<T>) {
    match (want, slot.as_mut()) {
        (Some(v), Some((o, held))) if o == owner => *held = v,
        (Some(v), _) => *slot = Some((owner.to_owned(), v)),
        (None, Some((o, _))) if o == owner => *slot = None,
        (None, _) => {}
    }
}

fn drop_of<T>(slot: &mut Slot<T>, owner: &str) {
    if slot.as_ref().is_some_and(|(o, _)| o == owner) {
        *slot = None;
    }
}

#[derive(Default)]
struct Holds {
    headlights: Slot<bool>,
    high_beams: Slot<bool>,
    indicators: Slot<IndicatorMode>,
    siren: Slot<u8>,
    engine: Slot<bool>,
}

impl Holds {
    /// `owner` asks for these lights: the parts it leaves out go back.
    fn lights(&mut self, owner: &str, want: Lights) {
        take(&mut self.headlights, owner, want.headlights);
        take(&mut self.high_beams, owner, want.high_beams);
        take(&mut self.indicators, owner, want.indicators);
        take(&mut self.siren, owner, want.siren);
    }

    fn engine(&mut self, owner: &str, on: bool) {
        take(&mut self.engine, owner, Some(on));
    }

    /// The parts `owner` holds now: each part's slot, while it is theirs.
    fn of(&self, owner: &str) -> Lights {
        fn mine<T: Copy>(slot: &Slot<T>, owner: &str) -> Option<T> {
            slot.as_ref().filter(|(o, _)| o == owner).map(|(_, v)| *v)
        }
        Lights {
            headlights: mine(&self.headlights, owner),
            high_beams: mine(&self.high_beams, owner),
            indicators: mine(&self.indicators, owner),
            siren: mine(&self.siren, owner),
        }
    }

    fn release(&mut self, owner: &str) {
        drop_of(&mut self.headlights, owner);
        drop_of(&mut self.high_beams, owner);
        drop_of(&mut self.indicators, owner);
        drop_of(&mut self.siren, owner);
        drop_of(&mut self.engine, owner);
    }

    fn wanted(&self) -> Wanted {
        Wanted {
            lights: Lights {
                headlights: self.headlights.as_ref().map(|s| s.1),
                high_beams: self.high_beams.as_ref().map(|s| s.1),
                indicators: self.indicators.as_ref().map(|s| s.1),
                siren: self.siren.as_ref().map(|s| s.1),
            },
            engine: self.engine.as_ref().map(|s| s.1),
        }
    }
}

/// Whether a call may hold the car: we drive one, and no race has the car.
fn allowed(driving: Option<Guid>, racing: bool) -> bool {
    driving.is_some() && !racing
}

/// What the game is asked to do, and read from it. One car at a time.
trait Car {
    fn headlights(&self, veh: Guid, on: bool);
    fn release_headlights(&self, veh: Guid);
    fn high_beams(&self, veh: Guid, on: bool) -> bool;
    fn high_live(&self, veh: Guid) -> Option<bool>;
    fn exists(&self, _: Guid) -> bool { true }
    fn indicators(&self, veh: Guid, mode: IndicatorMode);
    fn release_indicators(&self, veh: Guid);
    fn siren(&self, veh: Guid, level: u8);
    fn engine(&self, veh: Guid, on: bool);
    /// Whether it runs, as the game says now.
    fn engine_runs(&self, veh: Guid) -> bool;
    fn allow_engine_start(&self, veh: Guid);
    /// What the lights read now: low beam, then the indicators. None where
    /// the game cannot say yet.
    fn live(&self, veh: Guid) -> (Option<bool>, Option<IndicatorMode>);
    fn siren_level(&self, veh: Guid) -> Option<SirenReadback>;
}

struct Live<'a>(&'a Mod);

impl Car for Live<'_> {
    fn headlights(&self, veh: Guid, on: bool) {
        crate::vehicle_lights::write_low_beams(self.0, veh, on);
    }
    fn release_headlights(&self, veh: Guid) {
        crate::vehicle_lights::release_headlights(self.0, veh);
    }
    fn high_beams(&self, veh: Guid, on: bool) -> bool {
        crate::vehicle_lights::write_high_beams(self.0, veh, on)
    }
    fn high_live(&self, veh: Guid) -> Option<bool> {
        crate::vehicle_lights::read_high_settled(self.0, veh)
    }
    fn exists(&self, veh: Guid) -> bool {
        crate::world::existence(self.0, veh) == Some(true)
    }
    fn indicators(&self, veh: Guid, mode: IndicatorMode) {
        crate::vehicle_lights::write_indicators(self.0, veh, mode);
    }
    fn release_indicators(&self, veh: Guid) {
        crate::vehicle_lights::release_indicators(self.0, veh);
    }
    fn siren(&self, veh: Guid, level: u8) {
        crate::vehicle_lights::write_siren(self.0, veh, level);
    }
    fn engine(&self, veh: Guid, on: bool) {
        crate::world::set_engine(self.0, veh, on);
    }
    fn engine_runs(&self, veh: Guid) -> bool {
        crate::world::engine_running(self.0, veh)
    }
    fn allow_engine_start(&self, veh: Guid) {
        crate::world::allow_engine_start(self.0, veh);
    }
    fn live(&self, veh: Guid) -> (Option<bool>, Option<IndicatorMode>) {
        crate::vehicle_lights::read_settled(self.0, veh)
    }
    fn siren_level(&self, veh: Guid) -> Option<SirenReadback> {
        crate::vehicle_lights::read_siren(self.0, veh)
    }
}

/// What the tick did to the holds this frame.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    /// Nothing is held, here or in the game.
    Idle,
    /// Held parts are kept up.
    Held,
    /// We are no longer in the car the holds were for: every hold ends.
    Clear,
}

/// Who sits at the wheel of which car. A new character in the same car is a new seat.
#[derive(Clone, Copy, PartialEq)]
struct Seat {
    ped: Guid,
    veh: Guid,
}

/// What has been written to the game for the car in hand, so it can be put back.
#[derive(Default)]
struct Drive {
    vehicle: Option<Seat>,
    /// The request last let through the pace limit, and when.
    paced: Option<Wanted>,
    changed_ms: f64,
    headlights: ReassertEdge,
    high_beams: ReassertEdge,
    high_before: Option<bool>,
    high_commanded: Option<bool>,
    high_read_ms: Option<f64>,
    indicators: IndicatorApply,
    siren: SirenApply,
    head_held: bool,
    indicators_held: bool,
    /// The pattern we last wrote, if the siren is ours.
    siren_held: Option<u8>,
    engine: Option<bool>,
    engine_off: bool,
    /// When an engine held off was last written or looked at.
    engine_seen_ms: f64,
}

impl Drive {
    fn step(&mut self, car: &impl Car, driving: Option<Seat>, want: Wanted, now_ms: f64) -> Step {
        match (self.vehicle, driving) {
            (Some(a), Some(b)) if a == b => {}
            (Some(a), _) => {
                // Out of the seat, into another car or another character: what was
                // written goes back.
                self.put_back(car, a.veh);
                *self = Self::default();
                return Step::Clear;
            }
            (None, Some(b)) if !want.none() => self.vehicle = Some(b),
            (None, _) => return if want.none() { Step::Idle } else { Step::Clear },
        }
        let Some(Seat { veh, .. }) = self.vehicle else {
            return Step::Idle;
        };
        if self.paced != Some(want) {
            if self.paced.is_some() && now_ms - self.changed_ms < MIN_GAP_MS {
                return Step::Held;
            }
            self.paced = Some(want);
            self.changed_ms = now_ms;
        }
        self.headlights(car, veh, want.lights.headlights, now_ms);
        self.high_beams(car, veh, want.lights.high_beams, now_ms);
        self.indicators(car, veh, want.lights.indicators, now_ms);
        self.siren(car, veh, want.lights.siren, now_ms);
        self.engine(car, veh, want.engine, now_ms);
        if want.none() && !self.holding() {
            *self = Self::default();
            return Step::Idle;
        }
        Step::Held
    }

    fn holding(&self) -> bool {
        self.head_held || self.high_before.is_some() || self.indicators_held || self.siren_held.is_some() || self.engine_off
    }

    fn headlights(&mut self, car: &impl Car, veh: Guid, want: Option<bool>, now_ms: f64) {
        let Some(on) = want else {
            if self.head_held {
                car.release_headlights(veh);
                self.head_held = false;
            }
            self.headlights = ReassertEdge::default();
            return;
        };
        let live = self
            .headlights
            .needs_hold_readback(on, now_ms, STATUS_HOLD_CHECK_MS)
            .then(|| car.live(veh).0)
            .flatten();
        if self
            .headlights
            .step_hold(on, live, now_ms, STATUS_HOLD_CHECK_MS)
            .is_some()
        {
            car.headlights(veh, on);
            self.head_held = true;
        }
    }

    fn high_beams(&mut self, car: &impl Car, veh: Guid, want: Option<bool>, now_ms: f64) {
        let Some(on) = want else { self.release_high(car, veh); return };
        let need_original = self.high_before.is_none();
        let due = self.high_read_ms.is_none_or(|last| now_ms - last >= STATUS_HOLD_CHECK_MS);
        let live = if due && (need_original || self.high_beams.needs_hold_readback(on, now_ms, STATUS_HOLD_CHECK_MS)) {
            self.high_read_ms = Some(now_ms);
            car.high_live(veh)
        } else { None };
        if need_original {
            let Some(before) = live else { return };
            self.high_before = Some(before);
        }
        if self.high_beams.step_hold(on, live, now_ms, STATUS_HOLD_CHECK_MS).is_some() {
            if car.high_beams(veh, on) {
                self.high_commanded = Some(on);
            } else {
                self.high_before = None;
                self.high_beams = ReassertEdge::default();
            }
        }
    }

    fn release_high(&mut self, car: &impl Car, veh: Guid) {
        if let (Some(before), Some(commanded)) = (self.high_before.take(), self.high_commanded.take())
            && before != commanded && car.high_live(veh) == Some(commanded)
        {
            car.high_beams(veh, before);
        }
        self.high_beams = ReassertEdge::default();
        self.high_read_ms = None;
    }

    fn indicators(&mut self, car: &impl Car, veh: Guid, want: Option<IndicatorMode>, now_ms: f64) {
        let Some(mode) = want else {
            if self.indicators_held {
                car.release_indicators(veh);
                self.indicators_held = false;
            }
            self.indicators = IndicatorApply::default();
            return;
        };
        let live = self
            .indicators
            .needs_readback(mode, now_ms)
            .then(|| car.live(veh).1)
            .flatten();
        if let Some(mode) = self.indicators.step(mode, live, now_ms) {
            car.indicators(veh, mode);
            self.indicators_held = true;
        }
    }

    fn siren(&mut self, car: &impl Car, veh: Guid, want: Option<u8>, now_ms: f64) {
        let Some(level) = want else {
            self.release_siren(car, veh);
            return;
        };
        let level = level.min(MAX_SIREN_LEVEL);
        if self.siren.needs_drift_check(level, now_ms)
            && let Some(live) = car.siren_level(veh)
        {
            self.siren.check_drift(live, now_ms);
        }
        if let Some(level) = self.siren.due(level, now_ms) {
            car.siren(veh, level);
            self.siren.record(level, car.siren_level(veh));
            self.siren_held = Some(level);
        }
    }

    /// The pattern goes off only while it is still the one we wrote: a driver
    /// who pressed the game's siren button meanwhile keeps what that gave.
    fn release_siren(&mut self, car: &impl Car, veh: Guid) {
        if let Some(level) = self.siren_held.take()
            && car.siren_level(veh).is_none_or(|live| live.matches(level))
        {
            car.siren(veh, 0);
        }
        self.siren = SirenApply::default();
    }

    fn engine(&mut self, car: &impl Car, veh: Guid, want: Option<bool>, now_ms: f64) {
        match want {
            Some(on) if self.engine != Some(on) => {
                car.engine(veh, on);
                self.engine = Some(on);
                self.engine_off = !on;
                self.engine_seen_ms = now_ms;
            }
            // The game starts it all the same for a driver who had only just sat down
            // when it was switched off: they drove on with it held off.
            Some(false) if now_ms - self.engine_seen_ms >= STATUS_HOLD_CHECK_MS => {
                self.engine_seen_ms = now_ms;
                if car.engine_runs(veh) {
                    car.engine(veh, false);
                }
            }
            Some(_) => {}
            None => {
                if self.engine_off {
                    car.allow_engine_start(veh);
                }
                self.engine = None;
                self.engine_off = false;
            }
        }
    }

    /// Everything written to `veh` goes back, at once.
    fn put_back(&mut self, car: &impl Car, veh: Guid) {
        if !car.exists(veh) { return; }
        self.release_high(car, veh);
        if self.head_held {
            car.release_headlights(veh);
        }
        if self.indicators_held {
            car.release_indicators(veh);
        }
        self.release_siren(car, veh);
        if self.engine_off {
            car.allow_engine_start(veh);
        }
    }
}

#[derive(Default)]
struct State {
    holds: Holds,
    drive: Drive,
    /// Which car we drive, as last read.
    seen: Option<(Instant, Option<Seat>)>,
    /// The last read of `car.lights()`.
    read: Option<(Instant, Option<Reading>)>,
    /// The last read of `car.horn()` for a given driver ped.
    horn: Option<(Instant, Guid, bool)>,
    epoch: Option<Instant>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Mutex::default);

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

impl State {
    fn now_ms(&mut self, now: Instant) -> f64 {
        let origin = *self.epoch.get_or_insert(now);
        now.saturating_duration_since(origin).as_secs_f64() * 1000.0
    }
}

/// The seat our player drives from, `Some(None)` on foot or in a passenger
/// seat, `None` where it cannot be read.
fn driving_read(m: &Mod) -> Option<Option<Seat>> {
    let me = game::player_ped(m)?;
    if !game::in_any_vehicle(m, me)? {
        return Some(None);
    }
    let Some(veh) = crate::world::vehicle_of(m, me) else {
        return Some(None);
    };
    let ours = crate::drive::local_driver_now(m, veh)?;
    Some(ours.then_some(Seat { ped: me, veh }))
}

/// The same, at most every [`DRIVING_TTL`].
fn driving_now(m: &Mod, s: &mut State, now: Instant) -> Option<Seat> {
    if let Some((at, car)) = s.seen
        && now.saturating_duration_since(at) < DRIVING_TTL
    {
        return car;
    }
    let car = driving_read(m).flatten();
    s.seen = Some((now, car));
    car
}

/// `car.lights(opts)`: whether the car we drive is held to these lights.
/// False when we do not drive one, or a race has the car. An empty `opts`
/// gives back what this resource held, and is always true.
pub fn ask_lights(m: &Mod, owner: &str, want: Lights) -> bool {
    let racing = crate::race::current_lock().is_some();
    let mut s = state();
    let driving = driving_now(m, &mut s, Instant::now());
    claim_lights(
        &mut s.holds,
        owner,
        want,
        driving.map(|seat| seat.veh),
        racing,
    )
}

/// `car.lights_held()`: the lights `owner` holds now. Empty once the hold
/// ends: released, taken by another resource, or let go when the driver
/// leaves the seat.
pub fn held(owner: &str) -> Lights {
    state().holds.of(owner)
}

fn claim_lights(
    holds: &mut Holds,
    owner: &str,
    want: Lights,
    driving: Option<Guid>,
    racing: bool,
) -> bool {
    if want == Lights::default() {
        holds.lights(owner, want);
        return true;
    }
    if !allowed(driving, racing) {
        return false;
    }
    holds.lights(owner, want);
    true
}

/// `car.engine(on)`: whether the car we drive is held to this engine state.
pub fn ask_engine(m: &Mod, owner: &str, on: Option<bool>) -> bool {
    let Some(on) = on else {
        take(&mut state().holds.engine, owner, None);
        return true;
    };
    let racing = crate::race::current_lock().is_some();
    let mut s = state();
    let driving = driving_now(m, &mut s, Instant::now());
    if !allowed(driving.map(|seat| seat.veh), racing) {
        return false;
    }
    s.holds.engine(owner, on);
    true
}

/// A resource stopped or failed to start: what it held goes back at the next tick.
pub fn release(owner: &str) {
    state().holds.release(owner);
}

/// Makes `owner` hold a pattern, as a call from a car would.
#[cfg(test)]
pub(crate) fn hold_for_test(owner: &str) {
    state().holds.lights(
        owner,
        Lights {
            siren: Some(1),
            ..Lights::default()
        },
    );
}

/// Makes `owner` hold the engine, a different part from the pattern.
#[cfg(test)]
pub(crate) fn hold_engine_for_test(owner: &str) {
    state().holds.engine(owner, false);
}

/// The holds, the cached seat and the race lock are one list for the whole
/// client: a test that sets the car or the lock holds this while it does.
#[cfg(test)]
pub(crate) fn serial_for_test() -> std::sync::MutexGuard<'static, ()> {
    static SERIAL: Mutex<()> = Mutex::new(());
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

/// Says we drive a car (or, with `false`, nothing) as of now, as a read would.
#[cfg(test)]
pub(crate) fn drive_for_test(driving: bool) {
    let seat = Seat {
        ped: Guid { low: 100, high: 1 },
        veh: Guid { low: 7, high: 1 },
    };
    let mut s = state();
    s.seen = Some((Instant::now(), driving.then_some(seat)));
    s.horn = None;
}

/// Whether `owner` holds anything now.
#[cfg(test)]
pub(crate) fn holding(owner: &str) -> bool {
    let s = state();
    [
        s.holds.siren.as_ref().map(|h| &h.0),
        s.holds.engine.as_ref().map(|h| &h.0),
    ]
    .into_iter()
    .flatten()
    .any(|o| o == owner)
}

/// The lights of the car we drive, as `car.lights()` gives them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    pub headlights: Option<bool>,
    pub high_beams: Option<bool>,
    pub indicators: Option<IndicatorMode>,
    /// The emergency light pattern, 0 to 5. Not the sound: the game gives
    /// no way to read that.
    pub siren: Option<u8>,
}

/// `car.lights()`: nil when we do not drive a car. A read costs the game a
/// few lookups, so one made inside [`READ_TTL`] of the last gets its answer.
pub fn read(m: &Mod) -> Option<Reading> {
    let now = Instant::now();
    let mut s = state();
    if let Some((at, r)) = s.read
        && now.saturating_duration_since(at) < READ_TTL
    {
        return r;
    }
    let reading =
        driving_now(m, &mut s, now).map(|seat| crate::vehicle_lights::read_own(m, seat.veh));
    s.read = Some((now, reading));
    reading
}

fn read_horn_cached(
    cache: &mut Option<(Instant, Guid, bool)>,
    now: Instant,
    seat: Option<Seat>,
    probe: impl FnOnce(Guid) -> bool,
) -> bool {
    let Some(seat) = seat else {
        *cache = None;
        return false;
    };
    if let Some((at, ped, on)) = *cache
        && ped == seat.ped
        && now.saturating_duration_since(at) < HORN_TTL
    {
        return on;
    }
    let on = probe(seat.ped);
    *cache = Some((now, seat.ped, on));
    on
}

/// `car.horn()`: true while our player is at the wheel of a vehicle and
/// pressing the horn (keyboard or controller), false otherwise.
pub fn horn(m: &Mod) -> bool {
    let now = Instant::now();
    let mut s = state();
    let seat = driving_now(m, &mut s, now);
    read_horn_cached(&mut s.horn, now, seat, |ped| {
        crate::vehicle_lights::read_ped_pressing_horn(m, ped)
    })
}

/// Every frame. Free when nothing is held.
pub fn tick(m: &Mod) {
    let mut s = state();
    let wanted = s.holds.wanted();
    if wanted.none() && s.drive.vehicle.is_none() {
        return;
    }
    let now = Instant::now();
    let Some(driving) = driving_read(m) else {
        return;
    };
    s.seen = Some((now, driving));
    let now_ms = s.now_ms(now);
    if s.drive.step(&Live(m), driving, wanted, now_ms) == Step::Clear {
        s.holds = Holds::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn g(n: u64) -> Guid {
        Guid { low: n, high: 1 }
    }

    /// Our player, at the wheel of car `n`.
    fn seat(n: u64) -> Seat {
        Seat {
            ped: g(100),
            veh: g(n),
        }
    }

    /// A car that writes down what it is told, and reads back what it holds.
    #[derive(Default)]
    struct Fake {
        log: RefCell<Vec<String>>,
        low_beam: RefCell<Option<bool>>,
        high: RefCell<Option<bool>>,
        indicators: RefCell<Option<IndicatorMode>>,
        level: RefCell<u8>,
        runs: RefCell<bool>,
        /// The game ignores the siren (the lightbar has not loaded).
        deaf: RefCell<bool>,
    }

    impl Fake {
        fn said(&self) -> Vec<String> {
            self.log.borrow().clone()
        }
        fn clear(&self) {
            self.log.borrow_mut().clear();
        }
        fn count(&self, what: &str) -> usize {
            self.log
                .borrow()
                .iter()
                .filter(|l| l.starts_with(what))
                .count()
        }
    }

    impl Car for Fake {
        fn headlights(&self, veh: Guid, on: bool) {
            self.log
                .borrow_mut()
                .push(format!("headlights {} {on}", veh.low));
            *self.low_beam.borrow_mut() = Some(on);
        }
        fn high_beams(&self, veh: Guid, on: bool) -> bool {
            self.log.borrow_mut().push(format!("high_beams {} {on}", veh.low));
            *self.high.borrow_mut() = Some(on);
            true
        }
        fn high_live(&self, _veh: Guid) -> Option<bool> { *self.high.borrow() }
        fn release_headlights(&self, veh: Guid) {
            self.log
                .borrow_mut()
                .push(format!("release_headlights {}", veh.low));
        }
        fn indicators(&self, veh: Guid, mode: IndicatorMode) {
            self.log
                .borrow_mut()
                .push(format!("indicators {} {mode:?}", veh.low));
            *self.indicators.borrow_mut() = Some(mode);
        }
        fn release_indicators(&self, veh: Guid) {
            self.log
                .borrow_mut()
                .push(format!("release_indicators {}", veh.low));
        }
        fn siren(&self, veh: Guid, level: u8) {
            self.log
                .borrow_mut()
                .push(format!("siren {} {level}", veh.low));
            if !*self.deaf.borrow() {
                *self.level.borrow_mut() = level;
            }
        }
        fn engine(&self, veh: Guid, on: bool) {
            self.log
                .borrow_mut()
                .push(format!("engine {} {on}", veh.low));
            *self.runs.borrow_mut() = on;
        }
        fn engine_runs(&self, _: Guid) -> bool { *self.runs.borrow() }
        fn allow_engine_start(&self, veh: Guid) {
            self.log
                .borrow_mut()
                .push(format!("allow_engine_start {}", veh.low));
        }
        fn live(&self, _: Guid) -> (Option<bool>, Option<IndicatorMode>) {
            (*self.low_beam.borrow(), *self.indicators.borrow())
        }
        fn siren_level(&self, _: Guid) -> Option<SirenReadback> {
            Some(SirenReadback::Exact(*self.level.borrow()))
        }
    }

    fn siren(level: u8) -> Wanted {
        Wanted {
            lights: Lights {
                siren: Some(level),
                ..Lights::default()
            },
            engine: None,
        }
    }

    const A: u64 = 1;

    #[test]
    fn low_beams_leave_high_alone_and_an_explicit_hold_restores_its_prior_value() {
        let car = Fake::default();
        *car.high.borrow_mut() = Some(true);
        let mut d = Drive::default();
        let mut want = Wanted {
            lights: Lights { headlights: Some(true), ..Lights::default() },
            ..Wanted::default()
        };
        assert_eq!(d.step(&car, Some(seat(A)), want, 0.0), Step::Held);
        assert_eq!(car.count("high_beams"), 0);
        assert_eq!(*car.high.borrow(), Some(true));
        want.lights.high_beams = Some(false);
        d.step(&car, Some(seat(A)), want, 250.0);
        assert_eq!(*car.high.borrow(), Some(false));
        want.lights.high_beams = None;
        d.step(&car, Some(seat(A)), want, 500.0);
        assert_eq!(*car.high.borrow(), Some(true));
        assert_eq!(car.count("high_beams"), 2);
    }

    #[test]
    fn a_pattern_is_written_once_and_kept_until_let_go() {
        let car = Fake::default();
        let mut d = Drive::default();
        let want = siren(3);
        assert_eq!(d.step(&car, Some(seat(A)), want, 0.0), Step::Held);
        assert_eq!(car.said(), ["siren 1 3"]);
        // The same request every frame for a minute writes nothing more
        // while the game shows it.
        car.clear();
        for frame in 1..3600 {
            let t = f64::from(frame) * 16.7;
            assert_eq!(d.step(&car, Some(seat(A)), want, t), Step::Held);
        }
        assert_eq!(car.count("siren"), 0, "{:?}", car.said());
        // Asking for nothing puts it back and the car is free again.
        assert_eq!(
            d.step(&car, Some(seat(A)), Wanted::default(), 60_100.0),
            Step::Idle
        );
        assert_eq!(car.said(), ["siren 1 0"]);
        assert!(d.vehicle.is_none());
    }

    #[test]
    fn a_pattern_flipped_every_frame_changes_at_most_every_hundred_ms() {
        let car = Fake::default();
        let mut d = Drive::default();
        for frame in 0..600 {
            let level = if frame % 2 == 0 { 1 } else { 2 };
            d.step(&car, Some(seat(A)), siren(level), f64::from(frame) * 16.7);
        }
        // 10 seconds: no more than a change per 100 ms, plus the first.
        let writes = car.count("siren");
        assert!(writes <= 101, "{writes} writes in 10 s");
        assert!(
            writes >= 2,
            "the latest request still gets written: {writes}"
        );
    }

    #[test]
    fn leaving_the_seat_or_the_car_puts_everything_back() {
        // Out of the car, into another, or the same car as another character.
        for driving in [
            None,
            Some(seat(2)),
            Some(Seat {
                ped: g(101),
                veh: g(A),
            }),
        ] {
            let car = Fake::default();
            let mut d = Drive::default();
            let want = Wanted {
                lights: Lights {
                    headlights: Some(true),
                    high_beams: None,
                    indicators: Some(IndicatorMode::Hazard),
                    siren: Some(2),
                },
                engine: Some(false),
            };
            d.step(&car, Some(seat(A)), want, 0.0);
            car.clear();
            assert_eq!(d.step(&car, driving, want, 20.0), Step::Clear);
            let said = car.said();
            for part in [
                "release_headlights 1",
                "release_indicators 1",
                "siren 1 0",
                "allow_engine_start 1",
            ] {
                assert!(said.iter().any(|l| l == part), "{part} in {said:?}");
            }
            assert!(d.vehicle.is_none() && !d.holding());
        }
    }

    #[test]
    fn a_part_a_resource_leaves_out_goes_back_but_the_rest_stays() {
        let car = Fake::default();
        let mut d = Drive::default();
        let both = Wanted {
            lights: Lights {
                headlights: Some(true),
                siren: Some(4),
                ..Lights::default()
            },
            engine: None,
        };
        d.step(&car, Some(seat(A)), both, 0.0);
        car.clear();
        d.step(&car, Some(seat(A)), siren(4), 200.0);
        assert_eq!(car.said(), ["release_headlights 1"]);
    }

    #[test]
    fn the_siren_stays_when_the_driver_pressed_the_games_button_over_it() {
        let car = Fake::default();
        let mut d = Drive::default();
        d.step(&car, Some(seat(A)), siren(2), 0.0);
        // The game's own button now shows another pattern.
        *car.level.borrow_mut() = 5;
        car.clear();
        d.step(&car, Some(seat(A)), Wanted::default(), 200.0);
        assert_eq!(
            car.count("siren"),
            0,
            "not ours to turn off: {:?}",
            car.said()
        );
    }

    #[test]
    fn a_siren_the_game_has_not_taken_is_tried_again() {
        let car = Fake::default();
        *car.deaf.borrow_mut() = true;
        let mut d = Drive::default();
        for t in [0.0, 500.0, 1000.0, 1500.0, 2000.0, 3000.0] {
            d.step(&car, Some(seat(A)), siren(1), t);
        }
        // Once, then each second (never every frame): 0 s, 1 s, 2 s and 3 s.
        assert_eq!(car.count("siren"), 4, "{:?}", car.said());
        *car.deaf.borrow_mut() = false;
        d.step(&car, Some(seat(A)), siren(1), 4100.0);
        assert_eq!(*car.level.borrow(), 1);
    }

    #[test]
    fn an_engine_held_off_goes_off_again_when_the_game_started_it() {
        let car = Fake::default();
        let mut d = Drive::default();
        let want = Wanted { engine: Some(false), ..Wanted::default() };
        d.step(&car, Some(seat(A)), want, 0.0);
        car.clear();
        // Getting in ends after that, with the engine started.
        *car.runs.borrow_mut() = true;
        d.step(&car, Some(seat(A)), want, 100.0);
        assert!(car.said().is_empty(), "looked at four times a second, not each frame");
        for t in [250.0, 300.0, 500.0, 750.0] {
            d.step(&car, Some(seat(A)), want, t);
        }
        assert_eq!(car.said(), ["engine 1 false"]);
        // One held on is the driver's to stall or wreck.
        let on = Wanted { engine: Some(true), ..Wanted::default() };
        d.step(&car, Some(seat(A)), on, 1000.0);
        car.clear();
        *car.runs.borrow_mut() = false;
        d.step(&car, Some(seat(A)), on, 2000.0);
        assert!(car.said().is_empty());
    }

    #[test]
    fn an_engine_switched_off_is_written_once_and_can_be_started_again() {
        let car = Fake::default();
        let mut d = Drive::default();
        let want = Wanted {
            engine: Some(false),
            ..Wanted::default()
        };
        for t in 0..1000 {
            d.step(&car, Some(seat(A)), want, f64::from(t) * 16.7);
        }
        assert_eq!(car.said(), ["engine 1 false"]);
        car.clear();
        d.step(&car, Some(seat(A)), Wanted::default(), 17_000.0);
        assert_eq!(car.said(), ["allow_engine_start 1"]);
        // An engine switched on leaves nothing to undo.
        let want = Wanted {
            engine: Some(true),
            ..Wanted::default()
        };
        d.step(&car, Some(seat(A)), want, 18_000.0);
        car.clear();
        d.step(&car, Some(seat(A)), Wanted::default(), 19_000.0);
        assert!(car.said().is_empty(), "{:?}", car.said());
    }

    #[test]
    fn indicators_and_headlights_are_kept_up_when_the_game_moves_them() {
        let car = Fake::default();
        let mut d = Drive::default();
        let want = Wanted {
            lights: Lights {
                headlights: Some(true),
                high_beams: None,
                indicators: Some(IndicatorMode::Left),
                siren: None,
            },
            engine: None,
        };
        d.step(&car, Some(seat(A)), want, 0.0);
        assert_eq!(car.count("headlights"), 1);
        assert_eq!(car.count("indicators"), 1);
        // The driver's own button or the steering cancels them.
        *car.low_beam.borrow_mut() = Some(false);
        *car.indicators.borrow_mut() = Some(IndicatorMode::Off);
        d.step(&car, Some(seat(A)), want, 300.0);
        assert_eq!(car.count("headlights"), 2);
        assert_eq!(car.count("indicators"), 2);
    }

    #[test]
    fn nothing_held_means_nothing_to_do() {
        let car = Fake::default();
        let mut d = Drive::default();
        assert_eq!(
            d.step(&car, Some(seat(A)), Wanted::default(), 0.0),
            Step::Idle
        );
        assert_eq!(d.step(&car, None, Wanted::default(), 16.0), Step::Idle);
        assert!(car.said().is_empty());
        // Holds made while in a car we then left before the tick are dropped.
        assert_eq!(d.step(&car, None, siren(1), 32.0), Step::Clear);
        assert!(car.said().is_empty());
    }

    #[test]
    fn only_a_driver_outside_a_race_may_hold_the_car() {
        let mut holds = Holds::default();
        let want = Lights {
            siren: Some(3),
            ..Lights::default()
        };
        // On foot or a passenger: refused, nothing kept.
        assert!(!claim_lights(&mut holds, "a", want, None, false));
        assert!(holds.wanted().none());
        // In a race: refused.
        assert!(!claim_lights(&mut holds, "a", want, Some(g(A)), true));
        assert!(holds.wanted().none());
        assert!(claim_lights(&mut holds, "a", want, Some(g(A)), false));
        assert_eq!(holds.wanted().lights.siren, Some(3));
        // Letting go is never refused.
        assert!(claim_lights(&mut holds, "a", Lights::default(), None, true));
        assert!(holds.wanted().none());
        assert!(!allowed(None, false) && !allowed(Some(g(A)), true) && allowed(Some(g(A)), false));
    }

    /// What a resource holds reads back as its own parts only: another
    /// resource's take of a part, a release and the end of a seat (all holds
    /// cleared) leave nothing of it.
    #[test]
    fn a_resource_reads_back_only_the_parts_it_still_holds() {
        let mut holds = Holds::default();
        let mine = Lights { siren: Some(2), indicators: Some(IndicatorMode::Hazard), headlights: Some(true), ..Lights::default() };
        assert!(claim_lights(&mut holds, "a", mine, Some(g(A)), false));
        assert_eq!(holds.of("a"), mine);
        assert_eq!(holds.of("b"), Lights::default());
        assert!(claim_lights(&mut holds, "b", Lights { siren: Some(4), ..Lights::default() }, Some(g(A)), false));
        assert_eq!(holds.of("a"), Lights { siren: None, ..mine }, "b took the siren");
        assert!(claim_lights(&mut holds, "a", Lights::default(), Some(g(A)), false));
        assert_eq!(holds.of("a"), Lights::default(), "released");
        assert!(claim_lights(&mut holds, "a", mine, Some(g(A)), false));
        holds = Holds::default(); // what `tick` does when the seat ends
        assert_eq!(holds.of("a"), Lights::default());
    }

    #[test]
    fn each_resource_holds_its_own_parts_and_the_last_to_ask_has_a_part() {
        let mut holds = Holds::default();
        holds.lights(
            "a",
            Lights {
                siren: Some(1),
                headlights: Some(true),
                ..Lights::default()
            },
        );
        holds.engine("b", false);
        // `c` takes the siren; `a` keeps its headlights.
        holds.lights(
            "c",
            Lights {
                siren: Some(5),
                ..Lights::default()
            },
        );
        let w = holds.wanted();
        assert_eq!(
            (w.lights.siren, w.lights.headlights, w.engine),
            (Some(5), Some(true), Some(false))
        );
        // `a` asks again without the headlights, and has nothing of the siren to give up.
        holds.lights(
            "a",
            Lights {
                indicators: Some(IndicatorMode::Left),
                ..Lights::default()
            },
        );
        let w = holds.wanted();
        assert_eq!((w.lights.siren, w.lights.headlights), (Some(5), None));
        assert_eq!(w.lights.indicators, Some(IndicatorMode::Left));
        // A resource that stops gives up all its parts and only those.
        holds.release("a");
        holds.release("c");
        let w = holds.wanted();
        assert_eq!((w.lights, w.engine), (Lights::default(), Some(false)));
        holds.release("b");
        assert!(holds.wanted().none());
    }

    #[test]
    fn a_call_every_frame_for_hours_keeps_no_more_than_the_first() {
        let mut holds = Holds::default();
        let want = Lights {
            siren: Some(2),
            headlights: Some(true),
            ..Lights::default()
        };
        for _ in 0..1_000_000 {
            assert!(claim_lights(&mut holds, "police", want, Some(g(A)), false));
            holds.engine("police", false);
        }
        assert_eq!(holds.wanted().lights, want);
        assert_eq!(holds.wanted().engine, Some(false));
    }

    #[test]
    fn car_horn_caches_within_ttl_and_clears_when_not_driving() {
        let mut cache = None;
        let t0 = Instant::now();
        let mut calls = 0usize;

        // Not driving: never probes, always false.
        assert!(!read_horn_cached(&mut cache, t0, None, |_| {
            calls += 1;
            true
        }));
        assert_eq!(calls, 0);

        // Driving: probes once, then reuses cached value within HORN_TTL.
        let s1 = seat(1);
        assert!(read_horn_cached(&mut cache, t0, Some(s1), |_| {
            calls += 1;
            true
        }));
        assert_eq!(calls, 1);
        assert!(read_horn_cached(
            &mut cache,
            t0 + Duration::from_millis(20),
            Some(s1),
            |_| {
                calls += 1;
                false
            }
        ));
        assert_eq!(calls, 1, "reuses cached horn within HORN_TTL");

        // After HORN_TTL, probes again and picks up release.
        assert!(!read_horn_cached(&mut cache, t0 + HORN_TTL, Some(s1), |_| {
            calls += 1;
            false
        }));
        assert_eq!(calls, 2);

        // Switching character ped invalidates the cache immediately.
        let s2 = Seat {
            ped: g(200),
            veh: g(1),
        };
        assert!(read_horn_cached(&mut cache, t0 + HORN_TTL, Some(s2), |_| {
            calls += 1;
            true
        }));
        assert_eq!(calls, 3);

        // Stepping out clears cache and returns false immediately.
        assert!(!read_horn_cached(&mut cache, t0 + HORN_TTL, None, |_| {
            calls += 1;
            true
        }));
        assert_eq!(calls, 3);
        assert!(cache.is_none());
    }
}
