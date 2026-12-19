// Portions ported from GotTwoApples (https://github.com/TideOPL/GotTwoApples), mp/src/sync/vehicles.rs & crates/gottwoapples-game/src/vehicle/spawn.rs, by TideOPL, GPL-3.0-or-later.
// The enter assist (the game's enter control, F / Y, at a car another player drives) is ported from GotTwoApples' passenger entry assist in mp/src/sync/vehicles.rs, by TideOPL, GPL-3.0-or-later, including its first-press direct warp.

//! The ride key (H, or pad RB + d-pad right): into a passenger seat of the
//! nearest car that is another player's here.
//!
//! The game's own enter control (F / Y) at a car another player drives
//! takes the same path ([`enter_pressed`]), and so does the game's own enter
//! task heading for that driver's seat ([`guard_enter_task`]): the game's
//! player enter goes for the wheel and pulls the driver out (#663, #675),
//! whatever group their copy is in. Any other car is left to the game.
//!
//! Protects actively-driven remote vehicles against carjacking via
//! `SET_VEHICLE_EXCLUSIVE_DRIVER` (`CVehicleSeatManager::SetExclusiveDriver`)
//! and a relationship group the player likes, widens reach for aircraft, falls back
//! to a direct scripted passenger warp when non-story models or aircraft cannot
//! use native climb-in animations, verifies seating over 4 ticks with driver-seat
//! rescue, and guards against overlapping same-model copies within 2 m.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use larp_mod_api::{Guid, Mod, Vector3, game};
use larp_net::{View, flags};

use crate::{flight, keys, net, objects, puppets, world};

/// How near a ground or water vehicle has to be (m).
pub const REACH_GROUND: f32 = 5.5;
/// How near an aircraft (plane or helicopter) has to be (m; covers large airliners).
pub const REACH_AIRCRAFT: f32 = 12.0;
/// Same-model overlap radius (m) within which a vehicle is treated as an
/// actively-driven remote copy rather than enrolled as a separate local car.
pub const OVERLAP_RADIUS_M: f32 = 2.0;
/// Maximum ticks to verify and retry a scripted passenger warp.
pub const WARP_RETRY_TICKS: u8 = 4;
/// Minimum interval between driver-seat (`-1`) rescue warps.
pub const SEAT0_RESCUE_COOLDOWN: Duration = Duration::from_millis(250);
/// Minimum gap before a second ride press counts as an intentional double-press.
pub const DOUBLE_PRESS_MIN_GAP: Duration = Duration::from_millis(200);
/// Window in which a second ride press escalates native entry to direct warp.
pub const DOUBLE_PRESS_WINDOW: Duration = Duration::from_millis(1_500);
/// How often exclusive-driver protection is re-asserted while a remote driver sits in seat -1.
const EXCL_REASSERT_EVERY: Duration = Duration::from_secs(2);
/// Maximum time an exclusive-driver entry stays active without a refresh from
/// `puppets::step` before it is pruned automatically so a car can never stay
/// protected for the rest of the session.
pub const EXCL_TIMEOUT: Duration = Duration::from_secs(5);

/// Story protagonist 64-bit model hashes (Lucia and Jason).
pub const PROTAG_LUCIA: u64 = 0x6b13_b6b4_3f95_9856;
pub const PROTAG_JASON: u64 = 0xfbf1_dae4_1545_b75d;

/// How passenger entry should seat the local ped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryMode {
    /// Standard walk-to-door climb-in (`TASK_ENTER_VEHICLE`).
    NativeEnter,
    /// Immediate scripted passenger warp (`CLEAR_PED_TASKS` + `SET_PED_INTO_VEHICLE`).
    DirectWarp,
}

/// Entry reach (m) by vehicle kind: 5.5 m on the ground/water, 12 m for aircraft.
pub const fn reach_for(kind: flight::Kind) -> f32 {
    match kind {
        flight::Kind::Heli | flight::Kind::Plane => REACH_AIRCRAFT,
        flight::Kind::Ground | flight::Kind::Boat => REACH_GROUND,
    }
}

/// Whether `model` is one of the two story protagonists (or unknown `0`).
pub const fn is_story_protagonist(model: u64) -> bool {
    model == 0 || model == PROTAG_LUCIA || model == PROTAG_JASON
}

/// Whether pressing ride again on `car` at `now` is an intentional double-press
/// within `[DOUBLE_PRESS_MIN_GAP, DOUBLE_PRESS_WINDOW]`.
pub fn is_double_press(prev: Option<(Guid, Instant)>, car: Guid, now: Instant) -> bool {
    prev.is_some_and(|(prev_car, at)| {
        if prev_car != car {
            return false;
        }
        let dt = now.saturating_duration_since(at);
        dt >= DOUBLE_PRESS_MIN_GAP && dt <= DOUBLE_PRESS_WINDOW
    })
}

/// Chooses direct passenger warp when either ped uses a non-story model whose
/// native enter clipset can fail, when boarding aircraft, or on a double-press;
/// preserves native climb-in for story-to-story ground/water vehicles on first press.
pub const fn decide_entry_mode(
    local_story: bool,
    driver_story: bool,
    kind: flight::Kind,
    double_press: bool,
) -> EntryMode {
    if !local_story
        || !driver_story
        || matches!(kind, flight::Kind::Heli | flight::Kind::Plane)
        || double_press
    {
        EntryMode::DirectWarp
    } else {
        EntryMode::NativeEnter
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PendingWarp {
    car: Guid,
    seat: i32,
    driver: Option<Guid>,
    retries_left: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WarpStep {
    Confirmed(i8),
    RescueDriverSeat(i32),
    RetryWarp(i32),
    WaitSettle,
    Cancel,
}

/// One tick of the 4-tick post-warp readback state machine.
fn plan_warp_step(
    pw: &PendingWarp,
    in_veh: Option<Guid>,
    readback: Option<i8>,
    car_exists: bool,
) -> WarpStep {
    if !car_exists || pw.seat < 0 {
        return WarpStep::Cancel;
    }
    if let Some(seat) = readback {
        if seat >= 0 {
            return WarpStep::Confirmed(seat);
        }
        if seat == -1 {
            return WarpStep::RescueDriverSeat(pw.seat);
        }
    }
    if in_veh.is_some_and(|v| v != pw.car) {
        return WarpStep::Cancel;
    }
    if pw.retries_left == 0 {
        return WarpStep::Cancel;
    }
    if in_veh == Some(pw.car) {
        WarpStep::WaitSettle
    } else {
        WarpStep::RetryWarp(pw.seat)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ExclEntry {
    ped: Guid,
    veh: Guid,
    last_seen: Instant,
    reasserted_at: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExclAction {
    None,
    Set { veh: Guid, ped: Guid },
    Clear(Guid),
    Swap { old: Guid, new: Guid, ped: Guid },
}

/// Tracks which vehicle each remote player (`player_id`) currently holds
/// exclusive-driver protection on, together with the puppet ped handle and
/// timestamps. Keyed by stable player id so replacing a puppet's ped never
/// leaves a stale ped guid stuck for the session; entries also expire after
/// [`EXCL_TIMEOUT`] without a refresh and are pruned whenever the tracked ped
/// is no longer alive in seat `-1` of the vehicle.
#[derive(Default)]
struct ExclusiveDrivers {
    by_player: HashMap<u32, ExclEntry>,
}

impl ExclusiveDrivers {
    fn still_held(&self, veh: Guid) -> bool {
        self.by_player.values().any(|e| e.veh == veh)
    }

    fn update(
        &mut self,
        player_id: u32,
        ped: Guid,
        driving_veh: Option<Guid>,
        now: Instant,
    ) -> ExclAction {
        match driving_veh {
            Some(veh) => match self.by_player.get_mut(&player_id) {
                Some(e) if e.veh == veh && e.ped == ped => {
                    e.last_seen = now;
                    if now.saturating_duration_since(e.reasserted_at) >= EXCL_REASSERT_EVERY {
                        e.reasserted_at = now;
                        ExclAction::Set { veh, ped }
                    } else {
                        ExclAction::None
                    }
                }
                Some(e) if e.veh == veh => {
                    // Same remote player, same car, replaced puppet ped: re-target immediately.
                    e.ped = ped;
                    e.last_seen = now;
                    e.reasserted_at = now;
                    ExclAction::Set { veh, ped }
                }
                Some(e) => {
                    let old = e.veh;
                    e.ped = ped;
                    e.veh = veh;
                    e.last_seen = now;
                    e.reasserted_at = now;
                    if self.still_held(old) {
                        ExclAction::Set { veh, ped }
                    } else {
                        ExclAction::Swap {
                            old,
                            new: veh,
                            ped,
                        }
                    }
                }
                None => {
                    self.by_player.insert(
                        player_id,
                        ExclEntry {
                            ped,
                            veh,
                            last_seen: now,
                            reasserted_at: now,
                        },
                    );
                    ExclAction::Set { veh, ped }
                }
            },
            None => match self.by_player.remove(&player_id) {
                Some(old) if !self.still_held(old.veh) => ExclAction::Clear(old.veh),
                _ => ExclAction::None,
            },
        }
    }

    fn release(&mut self, player_id: u32) -> Option<Guid> {
        let old = self.by_player.remove(&player_id)?;
        (!self.still_held(old.veh)).then_some(old.veh)
    }

    fn prune_expired(&mut self, now: Instant) -> Vec<Guid> {
        let mut removed = Vec::new();
        self.by_player.retain(|_, e| {
            let keep = now.saturating_duration_since(e.last_seen) <= EXCL_TIMEOUT;
            if !keep {
                removed.push(e.veh);
            }
            keep
        });
        removed.retain(|&veh| !self.still_held(veh));
        removed.sort_unstable_by_key(|g| (g.high, g.low));
        removed.dedup();
        removed
    }

    fn entries_for(&self, veh: Guid) -> Vec<(u32, Guid)> {
        self.by_player
            .iter()
            .filter(|(_, e)| e.veh == veh)
            .map(|(&pid, e)| (pid, e.ped))
            .collect()
    }

    /// Removes entries that failed a live driver check, matching `(player_id, ped, veh)`
    /// so a newer replacement written while the lock was released is never disturbed.
    /// Returns any vehicle that lost its last exclusive-driver entry.
    fn prune_matching(&mut self, stale: &[(u32, Guid, Guid)]) -> Vec<Guid> {
        let mut removed = Vec::new();
        for &(pid, ped, veh) in stale {
            if self
                .by_player
                .get(&pid)
                .is_some_and(|e| e.ped == ped && e.veh == veh)
            {
                self.by_player.remove(&pid);
                removed.push(veh);
            }
        }
        removed.retain(|&veh| !self.still_held(veh));
        removed.sort_unstable_by_key(|g| (g.high, g.low));
        removed.dedup();
        removed
    }

    /// Pure liveness check + prune (unit-testable without a game host):
    /// drops expired entries and any entry for `veh` whose `is_live(ped, veh)` is false,
    /// returning `(still_protected, vehicles_to_clear)`.
    #[cfg(test)]
    fn check_protected(
        &mut self,
        veh: Guid,
        now: Instant,
        mut is_live: impl FnMut(Guid, Guid) -> bool,
    ) -> (bool, Vec<Guid>) {
        let mut to_clear = self.prune_expired(now);
        let mut stale = Vec::new();
        let mut live_any = false;
        for (&pid, e) in &self.by_player {
            if e.veh == veh {
                if is_live(e.ped, veh) {
                    live_any = true;
                } else {
                    stale.push((pid, e.ped, veh));
                }
            }
        }
        if !stale.is_empty() {
            to_clear.extend(self.prune_matching(&stale));
            to_clear.sort_unstable_by_key(|g| (g.high, g.low));
            to_clear.dedup();
        }
        (live_any, to_clear)
    }

    fn clear_all(&mut self) -> Vec<Guid> {
        let mut out: Vec<Guid> = self.by_player.drain().map(|(_, e)| e.veh).collect();
        out.sort_unstable_by_key(|g| (g.high, g.low));
        out.dedup();
        out
    }
}

/// Ownership and control context of the vehicle the local player currently sits in.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LocalVehicle {
    pub car: Guid,
    pub model: u64,
    pub pos: Vector3,
    /// Locally owned (`crate::is_ours` or a shared object owned by `view.id`).
    pub owned: bool,
    /// Already bound to a shared object of its own in `objects` (any owner).
    pub bound: bool,
    /// Already established as the vehicle the local player is driving locally.
    pub driving: bool,
}

/// A live remote vehicle candidate for the 2 m overlap and active-driver guards.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RemoteCandidate {
    pub car: Guid,
    pub model: u64,
    pub pos: Vector3,
    pub object_id: Option<u32>,
    pub driver_active: bool,
}

/// Result of checking a local vehicle against actively-driven remote copies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RemoteMatch {
    None,
    Exact {
        car: Guid,
        object_id: Option<u32>,
    },
    Overlapping {
        remote_car: Guid,
        object_id: Option<u32>,
    },
}

impl RemoteMatch {
    pub(crate) fn object_id(self) -> Option<u32> {
        match self {
            RemoteMatch::None => None,
            RemoteMatch::Exact { object_id, .. } | RemoteMatch::Overlapping { object_id, .. } => {
                object_id
            }
        }
    }
}

/// Matches `local` against actively-driven remote copies by exact handle first,
/// then by identical `model` within [`OVERLAP_RADIUS_M`] (2 m) ONLY when the
/// vehicle is newly entered and has no local ownership or object binding of its own.
/// Never matches a vehicle the local player owns. A car the local player was
/// taken to be driving still matches exactly (the real driver's state may come
/// late), but never by overlap.
pub(crate) fn match_active_remote(
    local: LocalVehicle,
    remotes: &[RemoteCandidate],
) -> RemoteMatch {
    if local.owned {
        return RemoteMatch::None;
    }
    if let Some(exact) = remotes
        .iter()
        .find(|r| r.driver_active && r.car == local.car)
    {
        return RemoteMatch::Exact {
            car: exact.car,
            object_id: exact.object_id,
        };
    }
    if local.bound
        || local.driving
        || local.model == 0
        || !local.pos.x.is_finite()
        || !local.pos.y.is_finite()
        || !local.pos.z.is_finite()
    {
        return RemoteMatch::None;
    }
    remotes
        .iter()
        .filter(|r| {
            r.driver_active
                && r.car != local.car
                && r.model == local.model
                && r.pos.x.is_finite()
                && r.pos.y.is_finite()
                && r.pos.z.is_finite()
        })
        .filter_map(|r| {
            let d = local.pos.distance(r.pos);
            (d.is_finite() && d <= OVERLAP_RADIUS_M).then_some((d, r))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map_or(RemoteMatch::None, |(_, r)| RemoteMatch::Overlapping {
            remote_car: r.car,
            object_id: r.object_id,
        })
}

/// Driver-seat rescue only ever warps within the exact remote copy entity,
/// never across to a different entity matched only by spatial overlap.
pub(crate) const fn rescue_target_for_match(matched: RemoteMatch) -> Option<Guid> {
    match matched {
        RemoteMatch::Exact { car, .. } => Some(car),
        RemoteMatch::Overlapping { .. } | RemoteMatch::None => None,
    }
}

/// Tracks the vehicle the local player is already established as driving locally
/// (in seat `-1`, not matched as an active remote copy), so driving that car
/// alongside an identical remote car within 2 m never triggers the overlap guard.
#[derive(Default, Debug)]
struct LocalDriveTracker {
    car: Option<Guid>,
}

impl LocalDriveTracker {
    fn is_driving(&self, car: Guid) -> bool {
        self.car == Some(car)
    }

    fn mark_driving(&mut self, car: Guid) {
        self.car = Some(car);
    }

    fn clear(&mut self) {
        self.car = None;
    }

    fn evaluate(
        &mut self,
        car: Guid,
        model: u64,
        pos: Vector3,
        sampled_seat: i8,
        owned: bool,
        bound: bool,
        remotes: &[RemoteCandidate],
    ) -> RemoteMatch {
        let local = LocalVehicle {
            car,
            model,
            pos,
            owned,
            bound,
            driving: self.is_driving(car),
        };
        let matched = match_active_remote(local, remotes);
        match matched {
            // Someone else is the driver after all: an earlier sample never outranks them.
            RemoteMatch::Exact { .. } => self.car = None,
            RemoteMatch::None if sampled_seat == -1 => self.car = Some(car),
            _ if self.car != Some(car) || sampled_seat != -1 => self.car = None,
            _ => {}
        }
        matched
    }
}

/// Pure seat-protection helper: when the local player sits in an actively-driven
/// remote copy, never report driver seat `-1` and preserve the remote
/// shared-object parent if known. A same-model car merely within 2 m is a
/// different car: it only holds off takeover and reports the sampled seat and
/// parent unchanged, never a seat in or a parent of the other car.
pub(crate) fn clamp_protected_seat(
    matched: RemoteMatch,
    sampled_seat: i8,
    seat_parent: u32,
    remembered_passenger_seat: Option<i8>,
) -> (i8, u32, bool) {
    match matched {
        RemoteMatch::None => return (sampled_seat, seat_parent, false),
        RemoteMatch::Overlapping { .. } => return (sampled_seat, seat_parent, true),
        RemoteMatch::Exact { .. } => {}
    }
    let seat = if sampled_seat >= 0 {
        sampled_seat
    } else {
        remembered_passenger_seat.filter(|&s| s >= 0).unwrap_or(0)
    };
    let parent = if seat_parent != 0 {
        seat_parent
    } else {
        matched.object_id().unwrap_or(0)
    };
    (seat, parent, true)
}

#[derive(Default)]
struct RideState {
    observed: Option<(Guid, Guid, Guid, i32)>,
    dispute: Dispute,
    exit: Option<(Guid, Guid, Instant)>,
    ambient_exits: HashMap<Guid, Instant>,
    pending: Option<PendingWarp>,
    last_press: Option<(Guid, Instant)>,
    /// The car the enter assist last seated us at, and when (bounces).
    last_enter: Option<(Guid, Instant)>,
    /// The car the enter-task guard last seated us at, and when.
    last_guard: Option<(Guid, Instant)>,
    last_passenger: Option<(Guid, i8, Instant)>,
    last_rescue: Option<Instant>,
    exclusive: ExclusiveDrivers,
    local_driver: LocalDriveTracker,
    /// Exclusive-driver access our own entries set, by car (the driver given it),
    /// outside the per-player tracker in `exclusive`. Each is kept until it is
    /// cleared or its car is confirmed gone, so boarding another car forgets none.
    entry_overrides: HashMap<Guid, Guid>,
}

static RIDE: LazyLock<Mutex<RideState>> = LazyLock::new(Default::default);

fn ride_state() -> std::sync::MutexGuard<'static, RideState> {
    RIDE.lock().unwrap_or_else(|e| e.into_inner())
}

// Bridge a brief passenger seat-query gap (five 20 Hz snapshots), never a
// vehicle change or a driver guess. Do not refresh the deadline on a miss.
#[derive(Default)]
pub(super) struct SeatMemory(Option<(Guid, Guid, i8, std::time::Instant)>);
impl SeatMemory {
    pub(super) fn sample(
        &mut self,
        ped: Guid,
        car: Guid,
        observed: Option<i8>,
        now: std::time::Instant,
    ) -> Option<i8> {
        if let Some(seat) = observed {
            self.0 = (seat >= 0).then_some((ped, car, seat, now));
            return Some(seat);
        }
        if let Some((p, c, seat, at)) = self.0 {
            if p == ped
                && c == car
                && now.saturating_duration_since(at) <= std::time::Duration::from_millis(250)
            {
                return Some(seat);
            }
        }
        self.0 = None;
        None
    }
}
pub(super) fn may_board<T>(observed: Option<Option<T>>) -> bool {
    matches!(observed, Some(None))
}

/// Free-roam seat reservations cache only GUIDs, not story receipt generations.
/// Forget them in memory; even clearing a stale reservation writes to the car.
pub(crate) fn forget_session() {
    *ride_state() = RideState::default();
}

/// Keeps `CVehicleSeatManager::SetExclusiveDriver` synced with whether remote
/// player `player_id` (currently puppet `ped`) is actively driving a vehicle copy.
pub(crate) fn sync_driver(m: &Mod, player_id: u32, ped: Guid, driving_veh: Option<Guid>, relation: world::OccupantRelation) {
    sync_driver_in_mode(m, player_id, ped, driving_veh, crate::story::free(m), relation)
}

fn sync_driver_in_mode(m: &Mod, player_id: u32, ped: Guid, driving_veh: Option<Guid>, free: bool, relation: world::OccupantRelation) {
    if !free { return; }
    let action = ride_state()
        .exclusive
        .update(player_id, ped, driving_veh, Instant::now());
    match action {
        ExclAction::None => {}
        ExclAction::Set { veh, ped } => {
            world::set_occupant(m, ped, relation);
            world::set_exclusive_driver(m, veh, ped);
        }
        ExclAction::Clear(old) => {
            if world::exists(m, old) {
                world::clear_exclusive_drivers(m, old);
            }
        }
        ExclAction::Swap { old, new, ped } => {
            if world::exists(m, old) {
                world::clear_exclusive_drivers(m, old);
            }
            world::set_occupant(m, ped, relation);
            world::set_exclusive_driver(m, new, ped);
        }
    }
}

/// Clears exclusive-driver protection when a remote driver's ped is replaced,
/// retired, killed, or removed.
pub(crate) fn release_driver(m: &Mod, player_id: u32) {
    if !crate::story::free(m) { return; }
    if let Some(old) = ride_state().exclusive.release(player_id)
        && world::exists(m, old)
    {
        world::clear_exclusive_drivers(m, old);
    }
}

/// Notes that the local player is back on foot, clearing established local-driver tracking.
pub(crate) fn left_local_vehicle() {
    ride_state().local_driver.clear();
}

/// Prunes exclusive-driver entries that have gone past [`EXCL_TIMEOUT`] without a refresh
/// and clears native exclusive-driver slots on those vehicles.
fn prune_expired_drivers(m: &Mod) {
    if !crate::story::free(m) { return; }
    let expired = ride_state().exclusive.prune_expired(Instant::now());
    for veh in expired {
        if world::exists(m, veh) {
            world::clear_exclusive_drivers(m, veh);
        }
    }
}

/// Verifies whether `veh` has a live, non-expired exclusive-driver entry whose tracked
/// remote ped still exists and still occupies driver seat `-1` of `veh`. Prunes expired
/// or stale entries and clears native exclusive-driver slots, never holding `RIDE` across
/// native calls.
fn is_vehicle_protected(m: &Mod, veh: Guid) -> bool {
    is_vehicle_protected_in_mode(m, veh, crate::story::free(m))
}

fn is_vehicle_protected_in_mode(m: &Mod, veh: Guid, free: bool) -> bool {
    if !free { return false; }
    let now = Instant::now();
    let (expired, candidates) = {
        let mut s = ride_state();
        let expired = s.exclusive.prune_expired(now);
        let candidates = s.exclusive.entries_for(veh);
        (expired, candidates)
    };
    for ev in expired {
        if world::exists(m, ev) {
            world::clear_exclusive_drivers(m, ev);
        }
    }
    if candidates.is_empty() {
        return false;
    }
    let seat_driver = world::ped_in_seat(m, veh, -1);
    let mut live_any = false;
    let mut stale = Vec::new();
    for (pid, ped) in candidates {
        if world::exists(m, ped) && seat_driver == Some(ped) {
            live_any = true;
        } else {
            stale.push((pid, ped, veh));
        }
    }
    if !stale.is_empty() {
        let cleared = ride_state().exclusive.prune_matching(&stale);
        for cv in cleared {
            if world::exists(m, cv) {
                world::clear_exclusive_drivers(m, cv);
            }
        }
    }
    live_any
}

/// Clears in-flight warp state on disconnect (when no `&Mod` is available).
pub(crate) fn clear_pending() {
    let mut s = ride_state();
    s.pending = None;
    s.last_press = None;
    s.last_enter = None;
    s.last_guard = None;
    s.last_passenger = None;
    s.last_rescue = None;
    s.dispute = Dispute::default();
    s.observed = None;
    s.exit = None;
    s.local_driver.clear();
}

/// Clears pending warps and releases all tracked exclusive-driver locks.
pub(crate) fn reset(m: &Mod) {
    reset_in_mode(m, crate::story::free(m))
}

fn reset_in_mode(m: &Mod, free: bool) {
    if !free { forget_session(); return; }
    let vehicles = {
        let mut s = ride_state();
        s.pending = None;
        s.last_press = None;
        s.last_enter = None;
        s.last_guard = None;
        s.last_passenger = None;
        s.last_rescue = None;
        s.dispute = Dispute::default();
        s.observed = None;
        s.exit = None;
        s.ambient_exits.clear();
        s.local_driver.clear();
        let mut vehicles = s.exclusive.clear_all();
        vehicles.extend(s.entry_overrides.drain().map(|(car, _)| car));
        vehicles
    };
    for veh in vehicles {
        if world::exists(m, veh) {
            world::clear_exclusive_drivers(m, veh);
        }
    }
}

/// Whether any other player is currently driving `veh` (by live driver ped,
/// verified live exclusive-driver entry, or fresh peer `PlayerState`).
pub(crate) fn is_remotely_driven(m: &Mod, view: &View, veh: Guid, object_id: Option<u32>) -> bool {
    let me = game::player_ped(m);
    if is_vehicle_protected(m, veh) {
        return true;
    }
    if world::ped_in_seat(m, veh, -1).is_some_and(|drv| Some(drv) != me) {
        return true;
    }
    state_says_driving(view, object_id)
}

/// Whether a fresh state of another player names them the driver of shared
/// object `object_id`.
fn state_says_driving(view: &View, object_id: Option<u32>) -> bool {
    let Some(oid) = object_id.filter(|&id| id != 0) else { return false };
    view.states.iter().any(|(&pid, (st, seen))| {
        Some(pid) != view.id
            && view.players.contains_key(&pid)
            && seen.elapsed() <= EXCL_TIMEOUT
            && st.flags & flags::IN_VEHICLE != 0
            && (st.flags & flags::DRIVER != 0 || st.seat == -1)
            && st.seat_parent == oid
    })
}

/// Whether player `owner` (not us) says they are at the wheel of their own
/// private car, the only one their copy drives here.
fn owner_says_driving(view: &View, owner: u32) -> bool {
    Some(owner) != view.id
        && view.players.contains_key(&owner)
        && view.states.get(&owner).is_some_and(|(st, seen)| {
            seen.elapsed() <= EXCL_TIMEOUT
                && st.seat_parent == 0
                && st.flags & flags::IN_VEHICLE != 0
                && (st.flags & flags::DRIVER != 0 || st.seat == -1)
        })
}

fn active_remote_candidates(m: &Mod, view: &View, me: Option<Guid>) -> Vec<RemoteCandidate> {
    let mut out = Vec::new();
    let mut push_unique = |cand: RemoteCandidate| {
        if let Some(existing) = out
            .iter_mut()
            .find(|c: &&mut RemoteCandidate| c.car == cand.car)
        {
            existing.driver_active |= cand.driver_active;
            if existing.object_id.is_none() {
                existing.object_id = cand.object_id;
            }
            if existing.model == 0 {
                existing.model = cand.model;
            }
        } else {
            out.push(cand);
        }
    };

    for (owner_id, car) in puppets::player_vehicles() {
        let Some(pos) = game::coords(m, car) else {
            continue;
        };
        let model = world::model_of(m, car).unwrap_or(0);
        let owner_driving = view.players.contains_key(&owner_id)
            && view.states.get(&owner_id).is_some_and(|(st, seen)| {
                seen.elapsed() <= EXCL_TIMEOUT
                    && st.flags & flags::IN_VEHICLE != 0
                    && (st.flags & flags::DRIVER != 0 || st.seat == -1)
            });
        let seat_driver = world::ped_in_seat(m, car, -1).is_some_and(|d| Some(d) != me);
        let driver_active = owner_driving || seat_driver || is_vehicle_protected(m, car);
        push_unique(RemoteCandidate {
            car,
            model,
            pos,
            object_id: None,
            driver_active,
        });
    }

    for (_owner_id, car, model) in objects::vehicles(view) {
        let Some(pos) = game::coords(m, car) else {
            continue;
        };
        let oid = objects::object_id_for_vehicle(car);
        let driver_active = is_remotely_driven(m, view, car, oid);
        push_unique(RemoteCandidate {
            car,
            model,
            pos,
            object_id: oid,
            driver_active,
        });
    }
    out
}

/// Returns `(owned, bound)` for `car` without holding `RIDE`.
fn local_vehicle_ownership(view: &View, car: Guid, seat_parent: u32) -> (bool, bool) {
    let oid = if seat_parent != 0 {
        Some(seat_parent)
    } else {
        objects::object_id_for_vehicle(car)
    };
    let bound = oid.is_some() || objects::is_object(car);
    let owned = crate::is_ours(car)
        || oid.is_some_and(|id| {
            view.objects
                .get(&id)
                .is_some_and(|n| Some(n.owner) == view.id)
        });
    (owned, bound)
}

/// Protects local state reporting when the local player is inside an actively-driven
/// remote copy, or freshly enters an unbound vehicle overlapping one within 2 m.
/// Never acts on a car the local player owns; one it was taken to be driving
/// is still checked every sample, so the real driver's late state wins.
pub(crate) fn protect_local_seat(
    m: &Mod,
    view: Option<&View>,
    me: Guid,
    car: Guid,
    model: u64,
    pos: Vector3,
    sampled_seat: i8,
    seat_parent: u32,
) -> (i8, u32, bool) {
    if !crate::story::free(m) { return (sampled_seat, seat_parent, false); }
    let Some(view) = view else {
        return (sampled_seat, seat_parent, false);
    };
    let (owned, bound) = local_vehicle_ownership(view, car, seat_parent);
    if owned {
        let mut s = ride_state();
        if sampled_seat == -1 {
            s.local_driver.mark_driving(car);
        } else {
            s.local_driver.clear();
        }
        return (sampled_seat, seat_parent, false);
    }
    let remotes = active_remote_candidates(m, view, Some(me));
    let (matched, remembered) = {
        let mut s = ride_state();
        let matched = s
            .local_driver
            .evaluate(car, model, pos, sampled_seat, owned, bound, &remotes);
        let remembered = s
            .last_passenger
            .filter(|(c, _, _)| *c == car)
            .map(|(_, seat, _)| seat);
        (matched, remembered)
    };
    clamp_protected_seat(matched, sampled_seat, seat_parent, remembered)
}

/// Direct scripted passenger warp preserving exclusive-driver protection.
/// Never warps into driver seat `-1`.
fn warp_passenger(m: &Mod, me: Guid, car: Guid, seat: i32, driver: Option<Guid>) -> bool {
    if seat < 0 {
        return false;
    }
    if let Some(drv) = driver
        && drv != me
    {
        world::make_liked(m, drv);
        puppets::entry_profile_written(drv);
        if world::set_exclusive_driver(m, car, drv) {
            ride_state().entry_overrides.insert(car, drv);
        }
    }
    world::end_tasks(m, me);
    world::put_in(m, me, car, seat)
}

#[derive(Default)]
struct Dispute {
    watch: Option<((Guid, u32, i8, u32), Instant)>,
    moved: Option<Instant>,
    exit_requested: bool,
}

impl Dispute {
    fn yield_now(&mut self, key: (Guid, u32, i8, u32), me: u32, seen: Instant, now: Instant) -> bool {
        if self.watch.is_none_or(|(old, _)| old != key) {
            self.watch = Some((key, now));
            return false;
        }
        // Waiting for a safe exit is not evidence of a legacy client.
        if key.3 >= me || seen.saturating_duration_since(self.watch.unwrap().1) < Duration::from_millis(450)
            || self.moved.is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(2))
        { return false; }
        self.moved = Some(now);
        self.watch = None;
        true
    }
}

fn claims(view: &View, id: u32) -> impl Iterator<Item=(i8, u32, Instant)> + '_ {
    view.states.iter().filter_map(move |(&pid, (s, seen))| {
        (id != 0 && id != u32::MAX && s.seat_parent == id && s.seat >= 0
            && Some(pid) != view.id && view.players.contains_key(&pid)
            && s.flags & flags::IN_VEHICLE != 0 && seen.elapsed() < Duration::from_secs(1)
            && view.objects.get(&id).is_some_and(|o| o.model == s.vehicle))
            .then_some((s.seat, pid, *seen))
    })
}

fn choose(count: i32, preferred: i32, taken: u16, mut free: impl FnMut(i32) -> bool) -> Option<i32> {
    std::iter::once(preferred).chain((0..count).filter(|s| *s != preferred))
        .find(|&i| (0..count).contains(&i) && taken & (1 << i) == 0 && free(i))
}

// The scan range can be a fallback, not a measured capacity.
type SeatRefusal = (&'static str, &'static str);

fn scan_seats(
    count: i32, preferred: i32, taken: u16,
    mut occupant: impl FnMut(i32) -> Option<Option<Guid>>,
) -> Result<i32, SeatRefusal> {
    let mut unknown = false;
    let mut occupied = false;
    let found = choose(count, preferred, taken, |i| match occupant(i) {
        Some(None) => true,
        Some(Some(_)) => { occupied = true; false }
        None => { unknown = true; false }
    });
    found.ok_or_else(|| {
        if unknown {
            ("seat_unknown", "couldn't check the seats, try again")
        } else if count <= 0 {
            ("seat_unconfirmed", "no passenger seat found")
        // `taken` holds friends who sit there as well as those boarding: the
        // reason tells them apart for us, the player reads the same.
        } else if !occupied {
            ("seat_reserved", "all passenger seats are taken")
        } else if taken & ((1u16 << count) - 1) != 0 {
            ("seat_mixed", "all passenger seats are taken")
        } else {
            ("seat_occupied", "all passenger seats are taken")
        }
    })
}

fn reserved(view: &View, id: u32) -> u16 {
    claims(view, id).filter(|x| i32::from(x.0) < world::MAX_PASSENGERS)
        .fold(0, |bits, (s, _, _)| bits | (1 << s))
}

fn retry_seat(m: &Mod, car: Guid, seat: i32) -> Option<i32> {
    seat_result(m, car, seat).ok()
}

fn seat_result(m: &Mod, car: Guid, seat: i32) -> Result<i32, SeatRefusal> {
    let taken = objects::object_id_for_vehicle(car).and_then(|id| net::view().map(|v| reserved(&v,id))).unwrap_or(0);
    scan_seats(world::passenger_seats(m, car), seat, taken, |i| world::seat_occupant(m, car, i))
}

const EXIT_WAIT: Duration = Duration::from_secs(5);

fn check_exit(m: &Mod) {
    let Some((ped, car, at)) = ride_state().exit else { return };
    if game::player_ped(m) != Some(ped) || game::in_any_vehicle(m, ped) == Some(false)
        || world::vehicle_of(m, ped).is_some_and(|v| v != car) {
        ride_state().exit = None;
    } else if at.elapsed() >= EXIT_WAIT {
        ride_state().exit = None;
        crate::stats::event("ev=ride_refused reason=exit_unconfirmed dist=-1 len=-1".into());
        crate::ui::notify(m, "exit not confirmed; try the normal exit control", 3000);
    }
}

fn step_out(m: &Mod, car: Guid, ped: Guid, seat: i32) -> Option<()> {
    use larp_mod_api::{Args, natives as n};
    let args = Args::new().guid(car);
    let model = world::model_of(m, car)?;
    if seat < 0 || model == 0 || [n::IS_THIS_MODEL_A_HELI, n::IS_THIS_MODEL_A_PLANE, n::IS_THIS_MODEL_A_BOAT]
        .into_iter().any(|h| m.call(h, &Args::new().u64(model)).is_none_or(|v| v.bool()))
        || !(0.0..0.5).contains(&m.call(n::GET_ENTITY_SPEED, &args)?.float())
        || !m.call(n::HAS_COLLISION_LOADED_AROUND_ENTITY, &args)?.bool() { return None; }
    let local = game::player_ped(m)? == ped;
    if !world::can_take_task(m, ped) || world::vehicle_of(m, ped) != Some(car)
        || world::seat_occupant(m, car, seat) != Some(Some(ped)) { return None; }
    // Let the engine choose the path and ground. A queued task is not
    // confirmation; never manufacture an exit by setting coordinates.
    m.call(n::TASK_LEAVE_VEHICLE, &Args::new().guid(ped).guid(car).int(0).guid(Guid::NONE).u64(0).int(0))?;
    if local { ride_state().exit = Some((ped, car, Instant::now())); }
    Some(())
}

fn ambient(player: Option<bool>, mission: Option<bool>) -> bool {
    player == Some(false) && mission == Some(false)
}

pub(super) fn make_room(m: &Mod, car: Guid, seat: i32, ped: Guid) {
    if !crate::story::free(m) { return; }
    use larp_mod_api::{Args, natives as n};
    if seat < 0 || game::player_ped(m).is_none_or(|me| me == ped) || puppets::is_puppet(ped)
        || crate::skin::is_own(ped) || crate::is_ours(ped) || crate::npcs::is_shared(ped)
        || objects::is_object(ped) { return; }
    let args = Args::new().guid(ped);
    let flag = |hash| m.call(hash, &args).map(|r| r.bool());
    if ambient(flag(n::IS_PED_A_PLAYER), flag(n::IS_ENTITY_A_MISSION_ENTITY)) {
        {
            let mut state = ride_state();
            state.ambient_exits.retain(|_, at| at.elapsed() < EXIT_WAIT);
            if state.ambient_exits.contains_key(&ped) { return; }
        }
        if step_out(m, car, ped, seat).is_some() {
            ride_state().ambient_exits.insert(ped, Instant::now());
        }
    }
}

fn settle(m: &Mod, view: &View, me: Guid, car: Guid, seat: Option<i8>) {
    let conflict = seat.filter(|s| *s >= 0).and_then(|seat| {
        let id = objects::object_id_for_vehicle(car)?;
        let (_, pid, seen) = claims(view, id).filter(|x| x.0 == seat).min_by_key(|x| x.1)?;
        Some(((car,id,seat,pid),seen))
    });
    let (Some((key, seen)), Some(local)) = (conflict, view.id) else {
        let mut state = ride_state();
        state.dispute.watch = None;
        if seat.is_some() { state.dispute.exit_requested = false; }
        return;
    };
    if ride_state().exit.is_some() { return; }
    if !ride_state().dispute.yield_now(key, local, seen, Instant::now()) { return; }
    let mut unread = false;
    let next = choose(world::passenger_seats(m, car), -1, reserved(view, key.1), |i| {
        let at = world::seat_occupant(m, car, i);
        unread |= at.is_none();
        at == Some(None)
    });
    if let Some(i) = next {
        warp_passenger(m, me, car, i, current_driver(m, me, car));
    } else if !unread {
        if ride_state().dispute.exit_requested { return; }
        let msg = if step_out(m, car, me, key.2.into()).is_some() {
            ride_state().dispute.exit_requested = true;
            "seat taken, no free seat; exit requested"
        } else { "seat taken, waiting for a safe stop" };
        crate::ui::notify(m, msg, 3000);
    }
}

/// Who is at the wheel of `car` now, other than `me`.
fn current_driver(m: &Mod, me: Guid, car: Guid) -> Option<Guid> {
    world::ped_in_seat(m, car, -1).filter(|&d| d != me)
}

/// What to do with the exclusive access our entry set on one car.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OverrideStep {
    Keep,
    /// The driver left and the per-player tracker does not hold the car: clear it.
    Clear,
    /// Forget it without clearing (car confirmed gone, or the tracker owns it now).
    Forget,
}

/// `existence` and `seat_driver` are `None` when they could not be read: an
/// unreadable check keeps the entry for the next tick rather than dropping it.
fn override_step(
    driver: Guid,
    existence: Option<bool>,
    seat_driver: Option<Option<Guid>>,
    tracker_holds: bool,
) -> OverrideStep {
    match existence {
        Some(false) => OverrideStep::Forget,
        None => OverrideStep::Keep,
        Some(true) if seat_driver.is_none_or(|d| d == Some(driver)) => OverrideStep::Keep,
        Some(true) if tracker_holds => OverrideStep::Forget,
        Some(true) => OverrideStep::Clear,
    }
}

/// Clears the exclusive access our entries set once each driver has left the
/// wheel; an entry whose clear fails stays for the next tick.
fn release_entry_override(m: &Mod) {
    release_entry_override_in_mode(m, crate::story::free(m))
}

fn release_entry_override_in_mode(m: &Mod, free: bool) {
    if !free { return; }
    let entries: Vec<(Guid, Guid)> = ride_state().entry_overrides.iter().map(|(&c, &d)| (c, d)).collect();
    for (car, driver) in entries {
        let existence = world::existence(m, car);
        let seat_driver = if existence == Some(true) { world::seat_occupant(m, car, -1) } else { None };
        let held = ride_state().exclusive.still_held(car);
        let done = match override_step(driver, existence, seat_driver, held) {
            OverrideStep::Keep => false,
            OverrideStep::Forget => true,
            OverrideStep::Clear => world::clear_exclusive_drivers(m, car),
        };
        if done {
            let mut s = ride_state();
            // Only if no newer entry replaced it meanwhile.
            if s.entry_overrides.get(&car) == Some(&driver) {
                s.entry_overrides.remove(&car);
            }
        }
    }
}

/// Finds a free passenger seat on `car` first and only then makes its driver
/// liked and the exclusive driver, so a full car is left exactly as it was.
fn claim_seat(m: &Mod, me: Guid, car: Guid) -> Result<(i32, Option<Guid>), SeatRefusal> {
    let seat = seat_result(m, car, -1)?;
    let driver = world::ped_in_seat(m, car, -1).filter(|&d| d != me);
    if let Some(drv) = driver {
        world::make_liked(m, drv);
        puppets::entry_profile_written(drv);
        if world::set_exclusive_driver(m, car, drv) {
            ride_state().entry_overrides.insert(car, drv);
        }
    }
    Ok((seat, driver))
}

/// Rescues `me` out of driver seat `-1` into a free passenger seat on `car`.
fn rescue_from_driver_seat(
    m: &Mod,
    me: Guid,
    car: Guid,
    preferred_seat: Option<i32>,
    driver: Option<Guid>,
) -> Option<i8> {
    let target_seat = retry_seat(m, car, preferred_seat.unwrap_or(-1))?;
    warp_passenger(m, me, car, target_seat, driver);
    let after = world::seat_of(m, me, car);
    let recorded = after.filter(|&s| s >= 0).unwrap_or(target_seat as i8);
    ride_state().last_passenger = Some((car, recorded, Instant::now()));
    after
}

fn advance_pending_warp(m: &Mod) {
    let Some(mut pw) = ride_state().pending else {
        return;
    };
    let Some(me) = game::player_ped(m) else {
        ride_state().pending = None;
        return;
    };
    let car_exists = world::exists(m, pw.car);
    let in_veh = world::vehicle_of(m, me);
    let readback = car_exists.then(|| world::seat_of(m, me, pw.car)).flatten();

    match plan_warp_step(&pw, in_veh, readback, car_exists) {
        WarpStep::Confirmed(seat) => {
            let mut s = ride_state();
            s.last_passenger = Some((pw.car, seat, Instant::now()));
            s.pending = None;
        }
        WarpStep::RescueDriverSeat(seat) => {
            pw.driver = current_driver(m, me, pw.car);
            let after = rescue_from_driver_seat(m, me, pw.car, Some(seat), pw.driver);
            pw.retries_left = pw.retries_left.saturating_sub(1);
            ride_state().pending = if after.is_some_and(|s| s >= 0) || pw.retries_left == 0 {
                None
            } else {
                Some(pw)
            };
        }
        WarpStep::WaitSettle => {
            pw.retries_left = pw.retries_left.saturating_sub(1);
            ride_state().pending = (pw.retries_left > 0).then_some(pw);
        }
        WarpStep::RetryWarp(seat) => {
            // Someone took the seat (and every other one) since the last try:
            // give up rather than end our tasks and warp at an occupied seat.
            let Some(target) = retry_seat(m, pw.car, seat) else {
                ride_state().pending = None;
                return;
            };
            pw.seat = target;
            // The driver may have left (or changed) since the first attempt: never
            // hand exclusive access back to someone no longer at the wheel.
            pw.driver = current_driver(m, me, pw.car);
            warp_passenger(m, me, pw.car, target, pw.driver);
            let after = world::seat_of(m, me, pw.car);
            pw.retries_left = pw.retries_left.saturating_sub(1);
            let mut s = ride_state();
            if let Some(confirmed) = after.filter(|&seat| seat >= 0) {
                s.last_passenger = Some((pw.car, confirmed, Instant::now()));
                s.pending = None;
            } else {
                s.pending = (pw.retries_left > 0).then_some(pw);
            }
        }
        WarpStep::Cancel => {
            ride_state().pending = None;
        }
    }
}

/// Guards against ever remaining in seat `-1` of an actively-driven remote copy
/// (exact handle only — never warps out of a locally owned/driven car or across
/// entities on a spatial overlap), rescuing to a free passenger seat.
fn guard_driver_seat(m: &Mod) {
    let Some(view) = net::view() else { return };
    let Some(me) = game::player_ped(m) else {
        return;
    };
    let Some(car) = world::vehicle_of(m, me) else {
        if game::in_any_vehicle(m, me) == Some(false) {
            let mut state = ride_state();
            state.local_driver.clear();
            state.dispute.watch = None;
            state.dispute.exit_requested = false;
        }
        return;
    };
    let seat = world::seat_of(m, me, car);
    settle(m, &view, me, car, seat);
    if seat != Some(-1) {
        if seat.is_some_and(|s| s >= 0) {
            ride_state().local_driver.clear();
        }
        return;
    }
    let (owned, bound) = local_vehicle_ownership(&view, car, 0);
    if owned {
        ride_state().local_driver.mark_driving(car);
        return;
    }
    let Some(pos) = game::coords(m, car) else {
        return;
    };
    let model = world::model_of(m, car).unwrap_or(0);
    let remotes = active_remote_candidates(m, &view, Some(me));
    let now = Instant::now();
    let target_car = {
        let mut s = ride_state();
        let matched = s
            .local_driver
            .evaluate(car, model, pos, -1, owned, bound, &remotes);
        let Some(target_car) = rescue_target_for_match(matched) else {
            return;
        };
        let due = s
            .last_rescue
            .is_none_or(|at| now.saturating_duration_since(at) >= SEAT0_RESCUE_COOLDOWN);
        if !due {
            return;
        }
        s.last_rescue = Some(now);
        target_car
    };
    let driver = world::ped_in_seat(m, target_car, -1).filter(|&d| d != me);
    // Never silently (#391): the player is told, and the log says so.
    m.log(&format!("ride: moved off the wheel of {target_car}: another player has the controls"));
    crate::ui::notify(m, "Another player has the controls", 3000);
    let _ = rescue_from_driver_seat(m, me, target_car, None, driver);
}

// Observe a native task ending on foot. Unknown reads discard the sample;
// neither the target getter nor an exclusive entry alone proves a vehicle.
fn observe_try(m: &Mod) -> Option<()> {
    use larp_mod_api::{Args, natives as n};
    let prior = {
        let mut state = ride_state();
        let old = state.observed.take();
        if state.pending.is_some() || state.exit.is_some() || state.exclusive.by_player.is_empty() { return None; }
        old
    };
    let me = game::player_ped(m)?;
    if game::in_any_vehicle(m, me)? { return None; }
    let seat = m.call(n::GET_SEAT_PED_IS_TRYING_TO_ENTER, &Args::new().guid(me))?.int();
    let (car, requested) = match seat {
        -3 => {
            let (ped, car, _, requested) = prior?;
            if ped != me { return None; }
            (car, requested)
        }
        i if (-1..world::MAX_PASSENGERS).contains(&i) => (m.call(n::GET_VEHICLE_PED_IS_ENTERING, &Args::new().guid(me).int(0))?.guid(), seat),
        _ => return None,
    };
    if !ride_state().exclusive.still_held(car) || !world::exists(m, car)
        || !m.call(n::IS_ENTITY_A_VEHICLE, &Args::new().guid(car))?.bool() { return None; }
    let driver = world::seat_occupant(m, car, -1)??;
    let pid = puppets::player_of(driver)?;
    if puppets::appearance_replica(m, pid)? != driver
        || !ride_state().exclusive.by_player.get(&pid).is_some_and(|e| (e.ped,e.veh) == (driver,car)) { return None; }
    let attempt = (me, car, driver, requested);
    if seat != -3 {
        ride_state().observed = Some(attempt);
    } else if prior == Some(attempt) {
        let kind = flight::kind(m, world::model_of(m, car)?);
        let way = if ride_state().last_press.is_some_and(|(g,t)| g == car && t.elapsed() < Duration::from_secs(5)) {
            "recent_h" } else { "native" };
        let [group,a,b,c] = world::friend_state(m, driver);
        crate::stats::event(format!("ev=ride_unseated kind={kind:?} way={way} seat={requested} group={group:?} flags={a:?},{b:?},{c:?}"));
    }
    Some(())
}

pub fn tick(m: &Mod) {
    if !crate::story::free(m) { return; }
    prune_expired_drivers(m);
    if crate::tp::busy() {
        clear_pending();
        release_entry_override(m);
        return;
    }
    let _ = observe_try(m);
    check_exit(m);
    advance_pending_warp(m);
    release_entry_override(m);
    guard_driver_seat(m);
    let now = Instant::now();
    if let Some(me) = game::player_ped(m) {
        guard_enter_task(m, me, now);
    }
    // Asked for only while it can run: so its button is kept from the game
    // only then (`keys::kept_from_game`).
    if !crate::resources::holding_input() && keys::pressed(m, keys::Action::Ride) {
        match get_in(m) {
            Ok(done) => crate::ui::notify(&m, &done, 2000),
            Err(e) => crate::ui::notify(&m, &e, 3000),
        }
    } else if game_enter_pressed(m)
        && let Some(Err(e)) = enter_pressed(m, now)
    {
        crate::ui::notify(&m, &e, 3000);
    }
}

/// The game's enter control, `INPUT_ENTER` (keyboard F, pad Y), the action
/// the game itself enters a vehicle on.
const INPUT_ENTER: u32 = 0xCEFD_9220;

/// How long after the guard seated us at a car it only ends the game's
/// enter task there again, not seating us once more.
pub const GUARD_COOLDOWN: Duration = Duration::from_millis(250);

/// What a press of the game's enter control (F / Y) on foot, or the game's
/// own enter task, does at a car.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EnterAssist {
    /// The game's: no player's car nearest in reach, or nobody else's player
    /// at its wheel (an empty car, a parked copy, an NPC's car, our own).
    Game,
    /// The same car again within [`DOUBLE_PRESS_MIN_GAP`] (a key or pad
    /// bounce): nothing new is done.
    Bounce,
    /// Another player drives it: a free passenger seat by the direct warp,
    /// never the game's walk to the driver's door, which pulls them out.
    Seat,
}

/// [`EnterAssist`] at `now` for `target` (the nearest player's car in reach,
/// and whether another player is at its wheel), with `prev` the car and time
/// the assist last seated us at.
pub(crate) fn decide_enter(target: Option<(Guid, bool)>, prev: Option<(Guid, Instant)>, now: Instant) -> EnterAssist {
    let Some((car, true)) = target else { return EnterAssist::Game };
    if prev.is_some_and(|(c, at)| c == car && now.saturating_duration_since(at) < DOUBLE_PRESS_MIN_GAP) {
        return EnterAssist::Bounce;
    }
    EnterAssist::Seat
}

/// Whether the game's own enter task is going for a driver's seat: getting
/// in, for seat -1 or pulling someone out. Unread answers are not.
pub(crate) fn task_for_wheel(getting_in: Option<bool>, seat: Option<i32>, jacking: Option<bool>) -> bool {
    getting_in == Some(true) && (seat == Some(-1) || jacking == Some(true))
}

/// Whether the guard may seat us at `car` again (else it only ends the task).
pub(crate) fn guard_due(last: Option<(Guid, Instant)>, car: Guid, now: Instant) -> bool {
    last.is_none_or(|(c, at)| c != car || now.saturating_duration_since(at) >= GUARD_COOLDOWN)
}

/// Which sign says another player (not an NPC, not us) is at a car's wheel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Driven {
    /// A live exclusive-driver entry: only players' copies get one.
    Excl,
    /// A player's copy in seat -1.
    Copy,
    /// The private car's owner says they drive it (their copy not seated yet).
    Owner,
    /// A fresh state of another player names them this shared car's driver.
    State,
}

impl Driven {
    const fn word(self) -> &'static str {
        match self {
            Driven::Excl => "excl",
            Driven::Copy => "copy",
            Driven::Owner => "owner",
            Driven::State => "state",
        }
    }
}

/// The first sign that another player drives `car`, cheapest first.
fn driven_by(m: &Mod, view: &View, me: Guid, car: Guid) -> Option<Driven> {
    if is_vehicle_protected(m, car) {
        return Some(Driven::Excl);
    }
    if world::ped_in_seat(m, car, -1).is_some_and(|d| d != me && puppets::player_of(d).is_some()) {
        return Some(Driven::Copy);
    }
    let owner = puppets::player_vehicles().into_iter().find(|&(_, c)| c == car).map(|(o, _)| o);
    if owner.is_some_and(|o| owner_says_driving(view, o)) {
        return Some(Driven::Owner);
    }
    state_says_driving(view, objects::object_id_for_vehicle(car)).then_some(Driven::State)
}

/// Whether the game's enter control went down since the last tick while the
/// game, not a FasterMP console, menu or page, takes input. The game's own
/// action, so a rebind, a pad and a resource's `input.block` count as the
/// game counts them.
fn game_enter_pressed(m: &Mod) -> bool {
    use larp_mod_api::script::pad;
    if crate::resources::holding_input() || crate::console::is_open() || crate::menu::is_open()
        || crate::nui::captures_game_input()
    {
        return false;
    }
    pad::is_control_just_pressed(m, crate::control_actions::PLAYER, INPUT_ENTER as i32) == Some(true)
}

/// Seats `me` beside the player at `car`'s wheel, through the ride key's own
/// path, by the warp: the seat other players claim is skipped and a full car
/// only has our enter task ended.
fn seat_beside(m: &Mod, me: Guid, car: Guid, kind: flight::Kind) -> Result<String, String> {
    world::end_tasks(m, me);
    ride_in(m, me, car, kind, true)
}

fn enter_line(how: &str, car: Guid, dist: f32, driven: Option<Driven>, decision: EnterAssist, result: &Result<String, String>) -> String {
    format!(
        "ev=enter_assist how={how} car={} dist={dist:.1} driven={} decision={decision:?} ok={}",
        objects::object_id_for_vehicle(car).map_or("-".into(), |id| id.to_string()),
        driven.map_or("none", Driven::word),
        u8::from(result.is_ok()),
    )
}

/// A press of the game's enter control on foot: at the nearest player's car
/// in reach (`nearest_player_car`, the ride key's choice), if another player
/// drives it, a passenger seat for us before the game's enter AI goes for
/// the driver's door. None: the press is the game's (or a bounce).
fn enter_pressed(m: &Mod, now: Instant) -> Option<Result<String, String>> {
    let me = game::player_ped(m)?;
    if game::in_any_vehicle(m, me) != Some(false) || ride_state().exit.is_some() { return None; }
    let view = net::view()?;
    let (car, kind, _, dist) = nearest_player_car(m, me, &view).ok()?;
    let driven = driven_by(m, &view, me, car);
    let decision = decide_enter(Some((car, driven.is_some())), ride_state().last_enter, now);
    if decision != EnterAssist::Seat { return None; }
    ride_state().last_enter = Some((car, now));
    let result = seat_beside(m, me, car, kind);
    crate::stats::event(enter_line("press", car, dist, driven, decision, &result));
    Some(result)
}

/// Every tick, press or none (our read of the control can miss a frame the
/// game's own does not): while `me` is on foot getting into the driver's
/// seat of a car another player drives, or pulling them out of it, the
/// game's task is ended and we are seated beside them. One native a tick
/// while not entering. Empty, NPC and our own undriven cars stay the game's.
fn guard_enter_task(m: &Mod, me: Guid, now: Instant) -> Option<()> {
    use larp_mod_api::{Args, natives as n};
    let args = Args::new().guid(me);
    let getting_in = m.call(n::IS_PED_GETTING_INTO_A_VEHICLE, &args).map(|r| r.bool());
    if getting_in != Some(true) { return None; }
    let seat = m.call(n::GET_SEAT_PED_IS_TRYING_TO_ENTER, &args).map(|r| r.int());
    let jacking = m.call(n::IS_PED_JACKING, &args).map(|r| r.bool());
    if !task_for_wheel(getting_in, seat, jacking) { return None; }
    let view = net::view()?;
    let named = m.call(n::GET_VEHICLE_PED_IS_ENTERING, &Args::new().guid(me).int(0))
        .map(|r| r.guid()).filter(|g| g.is_some());
    let (car, kind) = match named {
        Some(car) => (car, flight::kind(m, world::model_of(m, car)?)),
        None => nearest_player_car(m, me, &view).ok().map(|(c, k, _, _)| (c, k))?,
    };
    let driven = driven_by(m, &view, me, car)?;
    if !guard_due(ride_state().last_guard, car, now) {
        world::end_tasks(m, me);
        return Some(());
    }
    {
        let mut s = ride_state();
        s.last_guard = Some((car, now));
        // The press that started this task, read later this tick, is its bounce.
        s.last_enter = Some((car, now));
    }
    let result = seat_beside(m, me, car, kind);
    let dist = game::coords(m, me).zip(game::coords(m, car)).map_or(-1., |(a, b)| a.distance(b));
    crate::stats::event(enter_line("task", car, dist, Some(driven), EnterAssist::Seat, &result));
    Some(())
}

pub(crate) fn bounds(m: &Mod, model: u64) -> Option<([f32; 8], [f32; 8])> {
    use larp_mod_api::{Args, natives as n};
    let (mut lo, mut hi) = ([0f32; 8], [0f32; 8]);
    m.call(n::GET_MODEL_DIMENSIONS, &Args::new().u64(model).ptr(lo.as_mut_ptr()).ptr(hi.as_mut_ptr()))?;
    (0..3).all(|i| lo[i] > -100. && hi[i] < 100. && lo[i] < hi[i]).then_some((lo, hi))
}

fn gap(delta: Vector3, degrees: f32, lo: &[f32], hi: &[f32]) -> f32 {
    let (s, c) = degrees.to_radians().sin_cos();
    let local = [delta.x*c + delta.y*s, delta.y*c - delta.x*s, delta.z];
    (0..3).map(|i| (local[i] - local[i].clamp(lo[i], hi[i])).powi(2)).sum::<f32>().sqrt()
}

fn refused(reason: &str, dist: f32, len: f32, message: &str) -> String {
    crate::stats::event(format!("ev=ride_refused reason={reason} dist={dist:.1} len={len:.1}"));
    message.into()
}

fn reachable(dist: f32, centre: f32, kind: flight::Kind) -> bool {
    dist <= 2.5 || centre <= reach_for(kind)
}

fn eligible_owner(local: Option<u32>, owner: u32, remote_driver: bool) -> bool {
    local.is_some_and(|me| owner != me || remote_driver)
}

fn beside(m: &Mod, me: Guid, view: &View) -> Result<(Guid, flight::Kind, bool), String> {
    nearest_player_car(m, me, view)
        .map(|(car, kind, direct, _)| (car, kind, direct))
        .map_err(|(reason, dist, len, message)| refused(reason, dist, len, message))
}

/// Why no player's car is in reach: reason, gap (m), length (m), message.
type NotBeside = (&'static str, f32, f32, &'static str);

/// The nearest vehicle in reach if it is a player's (`beside`), with its
/// kind, whether only the warp seats us there, and its gap (m). Quiet: the
/// enter assist asks on every press of the game's enter control.
fn nearest_player_car(m: &Mod, me: Guid, view: &View) -> Result<(Guid, flight::Kind, bool, f32), NotBeside> {
    let here = game::coords(m, me).ok_or(("no_position", -1., -1., "player position unavailable"))?;
    let mut eligible: Vec<_> = puppets::player_vehicles().into_iter().filter_map(|(pid, car)| {
        let (s, seen) = view.states.get(&pid)?;
        (Some(pid) != view.id && view.players.contains_key(&pid) && seen.elapsed() < EXCL_TIMEOUT
            && s.seat_parent == 0 && s.flags & flags::IN_VEHICLE != 0 && s.seat == -1
            && world::model_of(m, car) == Some(s.vehicle)).then_some(car)
    }).collect();
    for (owner, car, model) in objects::vehicles(view) {
        if world::model_of(m, car) != Some(model) { continue; }
        // A driver can arrive before ownership changes. Never infer this from
        // proximity, matching models or an arbitrary local traffic driver.
        let Some(id) = objects::object_id_for_vehicle(car) else { continue };
        let driven = view.states.iter().any(|(&pid, (st, seen))| {
                Some(pid) != view.id && view.players.contains_key(&pid)
                    && seen.elapsed() < Duration::from_secs(2) && st.seat_parent == id
                    && st.vehicle == model && st.seat == -1 && st.flags & flags::IN_VEHICLE != 0
            });
        if eligible_owner(view.id, owner, driven) { eligible.push(car); }
    }
    // The ambient pool can veto boarding through another car, never grant it.
    let mut cars = crate::pool::vehicles().unwrap_or_default();
    cars.extend_from_slice(&eligible);
    cars.sort_unstable_by_key(|g| (g.high, g.low));
    cars.dedup();
    let nearest = cars.into_iter().filter_map(|g| {
        let at = game::coords(m, g)?;
        let centre = at.distance(here);
        if !centre.is_finite() || centre > 100. { return None; }
        let model = world::model_of(m, g)?;
        let delta = Vector3::new(here.x-at.x, here.y-at.y, here.z-at.z);
        let (dist, len) = bounds(m, model).zip(world::heading(m, g))
            .filter(|(_, h)| h.is_finite()).map_or((centre, -1.), |((lo, hi), h)|
                (gap(delta, h, &lo, &hi), hi[1]-lo[1]));
        Some((dist, centre, g, model, len))
    }).min_by(|a,b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let Some((dist, centre, car, model, len)) = nearest else {
        return Err(("no_copy", -1., -1., "no player vehicle here yet"));
    };
    if !eligible.contains(&car) {
        return Err(("not_player", dist, len, "this vehicle isn't a player's or isn't synced yet"));
    }
    let kind = flight::kind(m, model);
    let long = kind == flight::Kind::Ground && len >= 7.;
    if !reachable(dist, centre, kind) {
        return Err(("too_far", dist, len, if long { "too far from the bus" } else { "too far from the vehicle" }));
    }
    Ok((car, kind, long || dist == 0. || world::passenger_seats(m, car) > 5, dist))
}

/// `ride`.
pub fn get_in(m: &Mod) -> Result<String, String> {
    if !crate::story::free(m) { return Err("use normal vehicle entry in story".into()); }
    if crate::tp::busy() { return Err("still teleporting".into()); }
    let view = net::view().ok_or("not connected")?;
    let me = game::player_ped(m).ok_or("no player")?;
    if let Some(car) = world::vehicle_of(m, me) {
        let seat = world::seat_of(m, me, car).filter(|s| *s >= 0).ok_or("already in a vehicle")?;
        if ride_state().exit.is_some() { return Err("exit already requested".into()); }
        step_out(m, car, me, seat.into()).ok_or("wait for a safe stop or use normal exit")?;
        ride_state().pending = None;
        return Ok("exit requested".into());
    }
    let (car, kind, direct) = beside(m, me, &view)?;
    let double_press = is_double_press(ride_state().last_press, car, Instant::now());
    ride_in(m, me, car, kind, direct || double_press)
}

/// Into a free passenger seat of `car` (never seat -1; the seats other
/// players claim are skipped, `seat_result`): a climb-in where it works, the
/// direct warp where it does not or with `warp`, verified over the next
/// ticks with the driver's-seat rescue. A full car is left as it was.
fn ride_in(m: &Mod, me: Guid, car: Guid, kind: flight::Kind, warp: bool) -> Result<String, String> {
    let (seat, driver) = claim_seat(m, me, car).map_err(|(reason, message)| {
        // A climb-in from an earlier press must not go on to the driver's door.
        if world::ped_in_seat(m, car, -1).is_some_and(|d| d != me) {
            world::end_tasks(m, me);
        }
        refused(reason, -1., -1., message)
    })?;
    let local_story = is_story_protagonist(world::model_of(m, me).unwrap_or(0));
    let driver_story = driver.map_or(true, |d| {
        is_story_protagonist(world::model_of(m, d).unwrap_or(0))
    });
    let now = Instant::now();

    match decide_entry_mode(local_story, driver_story, kind, warp) {
        EntryMode::DirectWarp => {
            ride_state().last_press = None;
            let ok = warp_passenger(m, me, car, seat, driver);
            let readback = world::seat_of(m, me, car);
            if let Some(confirmed) = readback.filter(|&s| s >= 0) {
                let mut s = ride_state();
                s.last_passenger = Some((car, confirmed, now));
                s.pending = None;
            } else if readback == Some(-1) {
                let after = rescue_from_driver_seat(m, me, car, Some(seat), driver);
                ride_state().pending = if after.is_some_and(|s| s >= 0) {
                    None
                } else {
                    Some(PendingWarp {
                        car,
                        seat,
                        driver,
                        retries_left: WARP_RETRY_TICKS,
                    })
                };
            } else if ok {
                ride_state().pending = Some(PendingWarp {
                    car,
                    seat,
                    driver,
                    retries_left: WARP_RETRY_TICKS,
                });
            }
        }
        EntryMode::NativeEnter => {
            ride_state().last_press = Some((car, now));
            world::board(m, me, car, seat);
        }
    }
    Ok("riding along".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use larp_mod_api::{
        Api, CommandFn, RawPad, RawRow, ScriptStartFn, TickFn, VERSION, natives as n,
    };
    use std::cell::RefCell;
    use std::collections::HashSet;
    use std::ffi::{c_char, c_void};

    #[test]
    fn boxes_cover_both_doors_and_inside_without_stealing_a_nearer_car() {
        let (lo,hi) = ([-1.3,-6.,-1.], [1.3,6.,2.]);
        for y in [-6., 6.] {
            let d = gap(Vector3::new(-y, 3., 0.), 90., &lo, &hi);
            assert!((d-1.7).abs() < 0.001 && reachable(d, 6.7, flight::Kind::Ground));
            assert!(gap(Vector3::new(1.5,0.,0.), 0., &lo, &hi) < d);
        }
        assert_eq!(gap(Vector3::new(0.,0.,0.), 0., &lo, &hi), 0.);
        assert!(!reachable(2.51, 7., flight::Kind::Boat));
        assert!(reachable(4., 5.5, flight::Kind::Ground));
        assert!(reachable(9., 12., flight::Kind::Plane));
        assert!(!eligible_owner(Some(3), 3, false));
        assert!(eligible_owner(Some(3), 3, true));
        assert!(eligible_owner(Some(3), 4, false));
    }

    #[test]
    fn reservations_precede_local_emptiness_even_for_retries() {
        assert_eq!(choose(3, 0, 1, |i| i != 1), Some(2));
        assert_eq!(choose(2, -1, 3, |_| true), None);
        assert_eq!(choose(15, -1, 0x3fff, |_| true), Some(14));
        assert_eq!(world::capped_passengers(i32::MAX), Some(15));
        assert_eq!(world::capped_passengers(-1), None);
        assert!(ambient(Some(false), Some(false)));
        assert!(!ambient(Some(true), Some(false)));
        assert!(!ambient(None, Some(false)));
        assert!(!ambient(Some(false), Some(true)));
    }

    #[test]
    fn clash_needs_new_samples_and_respects_priority_and_cooldown() {
        let mut d = Dispute::default();
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let car = Guid { low: 31, high: 1 };
        let key = (car, 17, 0, 2);
        assert!(!d.yield_now(key, 3, t, t));
        assert!(!d.yield_now(key, 3, t, at(500)));
        assert!(d.yield_now(key, 3, at(510), at(510)));
        let next = (car, 17, 1, 2);
        assert!(!d.yield_now(next, 3, at(600), at(600)));
        assert!(!d.yield_now(next, 3, at(1600), at(1600)));
        assert!(d.yield_now(next, 3, at(2600), at(2600)));
        assert!(!d.yield_now(key, 1, at(3000), at(3000)));
        assert!(!d.yield_now(key, 1, at(5000), at(5000)));
        assert!(!d.yield_now(key, 1, at(8000), at(8000)));
        assert!(!d.yield_now(key, 1, at(60000), at(60000)));
    }

    static RIDE_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn passenger_grace_never_leaks_to_a_driver_another_car_or_a_later_trip() {
        use std::time::{Duration, Instant};
        let now = Instant::now();
        let p = Guid { low: 1, high: 0 };
        let c = Guid { low: 2, high: 0 };
        let other = Guid { low: 3, high: 0 };
        let mut m = SeatMemory::default();
        assert_eq!(m.sample(p, c, None, now), None);
        assert_eq!(m.sample(p, c, Some(1), now), Some(1));
        assert_eq!(
            m.sample(p, c, None, now + Duration::from_millis(249)),
            Some(1)
        );
        assert_eq!(m.sample(p, c, None, now + Duration::from_millis(251)), None);
        m.sample(p, c, Some(2), now);
        assert_eq!(m.sample(p, other, None, now), None);
        assert_eq!(m.sample(p, c, None, now), None);
        assert_eq!(m.sample(p, c, Some(-1), now), Some(-1));
        assert_eq!(m.sample(p, c, None, now), None);
    }

    #[test]
    fn remote_seat_assignment_never_displaces_an_occupant() {
        assert!(!may_board(Some(Some(42))));
        assert!(!may_board::<i32>(None));
        assert!(may_board::<i32>(Some(None)));
    }

    #[test]
    fn reach_scales_for_ground_boats_and_aircraft() {
        assert_eq!(reach_for(flight::Kind::Ground), 5.5);
        assert_eq!(reach_for(flight::Kind::Boat), 5.5);
        assert_eq!(reach_for(flight::Kind::Heli), 12.0);
        assert_eq!(reach_for(flight::Kind::Plane), 12.0);
    }

    #[test]
    fn entry_mode_uses_direct_warp_for_non_story_aircraft_and_double_press() {
        assert!(is_story_protagonist(0));
        assert!(is_story_protagonist(PROTAG_LUCIA));
        assert!(is_story_protagonist(PROTAG_JASON));
        assert!(!is_story_protagonist(0x9546_0bfd_b390_7738));

        // Story-to-story ground/boat keeps native climb-in on first press.
        assert_eq!(
            decide_entry_mode(true, true, flight::Kind::Ground, false),
            EntryMode::NativeEnter
        );
        assert_eq!(
            decide_entry_mode(true, true, flight::Kind::Boat, false),
            EntryMode::NativeEnter
        );
        // Non-story local or driver, aircraft, or double-press escalates to direct warp.
        assert_eq!(
            decide_entry_mode(false, true, flight::Kind::Ground, false),
            EntryMode::DirectWarp
        );
        assert_eq!(
            decide_entry_mode(true, false, flight::Kind::Ground, false),
            EntryMode::DirectWarp
        );
        assert_eq!(
            decide_entry_mode(true, true, flight::Kind::Plane, false),
            EntryMode::DirectWarp
        );
        assert_eq!(
            decide_entry_mode(true, true, flight::Kind::Heli, false),
            EntryMode::DirectWarp
        );
        assert_eq!(
            decide_entry_mode(true, true, flight::Kind::Ground, true),
            EntryMode::DirectWarp
        );

        // Double-press window rejects < 200 ms bounces and > 1500 ms stale presses.
        let t0 = Instant::now();
        let a = Guid { low: 10, high: 1 };
        let b = Guid { low: 11, high: 1 };
        assert!(!is_double_press(None, a, t0));
        assert!(!is_double_press(
            Some((a, t0)),
            a,
            t0 + Duration::from_millis(199)
        ));
        assert!(is_double_press(
            Some((a, t0)),
            a,
            t0 + Duration::from_millis(200)
        ));
        assert!(is_double_press(
            Some((a, t0)),
            a,
            t0 + Duration::from_millis(1500)
        ));
        assert!(!is_double_press(
            Some((a, t0)),
            a,
            t0 + Duration::from_millis(1501)
        ));
        assert!(!is_double_press(
            Some((a, t0)),
            b,
            t0 + Duration::from_millis(400)
        ));
    }

    #[test]
    fn exclusive_driver_tracker_sets_reasserts_swaps_and_clears() {
        let mut t = ExclusiveDrivers::default();
        let pid = 7;
        let ped = Guid { low: 1, high: 1 };
        let car1 = Guid { low: 10, high: 2 };
        let car2 = Guid { low: 20, high: 2 };
        let t0 = Instant::now();
        let always_live = |_: Guid, _: Guid| true;

        assert_eq!(
            t.update(pid, ped, Some(car1), t0),
            ExclAction::Set { veh: car1, ped }
        );
        assert_eq!(t.check_protected(car1, t0, always_live), (true, vec![]));
        assert_eq!(
            t.update(pid, ped, Some(car1), t0 + Duration::from_secs(1)),
            ExclAction::None
        );
        assert_eq!(
            t.update(pid, ped, Some(car1), t0 + EXCL_REASSERT_EVERY),
            ExclAction::Set { veh: car1, ped }
        );
        assert_eq!(
            t.update(pid, ped, Some(car2), t0 + Duration::from_secs(3)),
            ExclAction::Swap {
                old: car1,
                new: car2,
                ped
            }
        );
        assert_eq!(
            t.check_protected(car1, t0 + Duration::from_secs(3), always_live),
            (false, vec![])
        );
        assert_eq!(
            t.check_protected(car2, t0 + Duration::from_secs(3), always_live),
            (true, vec![])
        );
        assert_eq!(
            t.update(pid, ped, None, t0 + Duration::from_secs(4)),
            ExclAction::Clear(car2)
        );
        assert_eq!(
            t.check_protected(car2, t0 + Duration::from_secs(4), always_live),
            (false, vec![])
        );
        assert_eq!(
            t.update(pid, ped, None, t0 + Duration::from_secs(5)),
            ExclAction::None
        );

        assert_eq!(
            t.update(pid, ped, Some(car1), t0 + Duration::from_secs(6)),
            ExclAction::Set { veh: car1, ped }
        );
        assert_eq!(t.release(pid), Some(car1));
        assert_eq!(t.release(pid), None);

        let pid2 = 8;
        let ped2 = Guid { low: 2, high: 1 };
        t.update(pid, ped, Some(car1), t0);
        t.update(pid2, ped2, Some(car2), t0);
        let cleared = t.clear_all();
        assert_eq!(cleared.len(), 2);
        assert_eq!(t.check_protected(car1, t0, always_live), (false, vec![]));
        assert_eq!(t.check_protected(car2, t0, always_live), (false, vec![]));
    }

    #[test]
    fn exclusive_driver_ped_replacement_timeout_and_live_seat_prune_never_stick() {
        let mut t = ExclusiveDrivers::default();
        let pid = 42;
        let ped1 = Guid { low: 11, high: 1 };
        let ped2 = Guid { low: 12, high: 1 };
        let car = Guid { low: 99, high: 2 };
        let t0 = Instant::now();

        // 1. Remote player drives `car` with `ped1`, then ped is replaced by `ped2`
        // (e.g. story character switch or cull/respawn) while driving the same car.
        assert_eq!(
            t.update(pid, ped1, Some(car), t0),
            ExclAction::Set {
                veh: car,
                ped: ped1
            }
        );
        assert_eq!(
            t.update(pid, ped2, Some(car), t0 + Duration::from_millis(500)),
            ExclAction::Set {
                veh: car,
                ped: ped2
            }
        );
        // After the replacement ped leaves, protection is completely cleared (no stale ped1 entry).
        assert_eq!(
            t.update(pid, ped2, None, t0 + Duration::from_secs(1)),
            ExclAction::Clear(car)
        );
        assert_eq!(
            t.check_protected(car, t0 + Duration::from_secs(1), |_, _| true),
            (false, vec![])
        );

        // 2. Ped dropped to Slot::None (Gone / Forget / Retire): release by player id clears it.
        assert_eq!(
            t.update(pid, ped1, Some(car), t0),
            ExclAction::Set {
                veh: car,
                ped: ped1
            }
        );
        assert_eq!(t.release(pid), Some(car));
        assert_eq!(t.check_protected(car, t0, |_, _| true), (false, vec![]));

        // 3. Stale entry without refresh expires after EXCL_TIMEOUT so it can never last all session.
        assert_eq!(
            t.update(pid, ped1, Some(car), t0),
            ExclAction::Set {
                veh: car,
                ped: ped1
            }
        );
        assert_eq!(
            t.check_protected(car, t0 + EXCL_TIMEOUT, |p, v| p == ped1 && v == car),
            (true, vec![])
        );
        assert_eq!(
            t.check_protected(
                car,
                t0 + EXCL_TIMEOUT + Duration::from_millis(1),
                |_, _| true
            ),
            (false, vec![car])
        );
        assert_eq!(
            t.check_protected(
                car,
                t0 + EXCL_TIMEOUT + Duration::from_millis(2),
                |_, _| true
            ),
            (false, vec![])
        );

        // 4. Even within timeout, if the tracked ped no longer exists or no longer sits in
        // driver seat -1 of `car`, check_protected prunes the entry and requests a clear.
        assert_eq!(
            t.update(pid, ped1, Some(car), t0),
            ExclAction::Set {
                veh: car,
                ped: ped1
            }
        );
        assert_eq!(
            t.check_protected(car, t0 + Duration::from_secs(1), |p, v| {
                // Simulate ped1 no longer occupying seat -1 of `car`.
                !(p == ped1 && v == car)
            }),
            (false, vec![car])
        );
        assert_eq!(
            t.check_protected(car, t0 + Duration::from_secs(1), |_, _| true),
            (false, vec![])
        );
    }

    #[test]
    fn pending_warp_readback_confirms_retries_four_ticks_and_rescues_driver_seat() {
        let car = Guid { low: 5, high: 1 };
        let other = Guid { low: 6, high: 1 };
        let pw = PendingWarp {
            car,
            seat: 0,
            driver: None,
            retries_left: WARP_RETRY_TICKS,
        };

        // Confirmed passenger seat.
        assert_eq!(
            plan_warp_step(&pw, Some(car), Some(0), true),
            WarpStep::Confirmed(0)
        );
        assert_eq!(
            plan_warp_step(&pw, Some(car), Some(3), true),
            WarpStep::Confirmed(3)
        );
        // Accidental driver seat (-1) triggers immediate rescue to passenger seat.
        assert_eq!(
            plan_warp_step(&pw, Some(car), Some(-1), true),
            WarpStep::RescueDriverSeat(0)
        );
        // Inside target vehicle while seat readback settles: wait, do not re-clear tasks.
        assert_eq!(
            plan_warp_step(&pw, Some(car), None, true),
            WarpStep::WaitSettle
        );
        // Still outside car with retries left: retry warp.
        assert_eq!(
            plan_warp_step(&pw, None, None, true),
            WarpStep::RetryWarp(0)
        );
        // Entered another car or target gone or retries exhausted: cancel.
        assert_eq!(
            plan_warp_step(&pw, Some(other), None, true),
            WarpStep::Cancel
        );
        assert_eq!(plan_warp_step(&pw, None, None, false), WarpStep::Cancel);
        let exhausted = PendingWarp {
            retries_left: 0,
            ..pw
        };
        assert_eq!(
            plan_warp_step(&exhausted, None, None, true),
            WarpStep::Cancel
        );
        assert_eq!(
            plan_warp_step(&exhausted, Some(car), None, true),
            WarpStep::Cancel
        );
    }

    #[test]
    fn overlap_guard_matches_exact_or_same_model_within_two_meters_only_while_driven() {
        let remote_car = Guid { low: 100, high: 1 };
        let local_car = Guid { low: 200, high: 1 };
        let parked_remote = Guid { low: 300, high: 1 };
        let model = 0x65a4_6d35_b8a9_cfad;
        let other_model = 0x1111_2222_3333_4444;

        let remotes = [
            RemoteCandidate {
                car: remote_car,
                model,
                pos: Vector3::new(10.0, 20.0, 5.0),
                object_id: Some(77),
                driver_active: true,
            },
            RemoteCandidate {
                car: parked_remote,
                model,
                pos: Vector3::new(50.0, 50.0, 5.0),
                object_id: Some(88),
                driver_active: false,
            },
        ];

        let fresh = |car, model, pos, bound| LocalVehicle {
            car,
            model,
            pos,
            owned: false,
            bound,
            driving: false,
        };

        // Exact handle match on actively-driven remote copy (even when bound in objects).
        assert_eq!(
            match_active_remote(
                fresh(remote_car, model, Vector3::new(999.0, 0.0, 0.0), true),
                &remotes
            ),
            RemoteMatch::Exact {
                car: remote_car,
                object_id: Some(77)
            }
        );
        // Newly-entered unbound car of the same model within 2.0 m of actively-driven remote copy.
        assert_eq!(
            match_active_remote(
                fresh(local_car, model, Vector3::new(11.9, 20.0, 5.0), false),
                &remotes
            ),
            RemoteMatch::Overlapping {
                remote_car,
                object_id: Some(77)
            }
        );
        // Same model beyond 2.0 m is a separate local car and allowed normally.
        assert_eq!(
            match_active_remote(
                fresh(local_car, model, Vector3::new(12.1, 20.0, 5.0), false),
                &remotes
            ),
            RemoteMatch::None
        );
        // Different model even at 0.5 m is not matched.
        assert_eq!(
            match_active_remote(
                fresh(local_car, other_model, Vector3::new(10.5, 20.0, 5.0), false),
                &remotes
            ),
            RemoteMatch::None
        );
        // Empty/parked remote copy (driver_active = false) is never blocked, even at 0 m.
        assert_eq!(
            match_active_remote(
                fresh(parked_remote, model, Vector3::new(50.0, 50.0, 5.0), true),
                &remotes
            ),
            RemoteMatch::None
        );
        assert_eq!(
            match_active_remote(
                fresh(local_car, model, Vector3::new(50.2, 50.0, 5.0), false),
                &remotes
            ),
            RemoteMatch::None
        );
        // Non-finite coords never spuriously match.
        assert_eq!(
            match_active_remote(
                fresh(local_car, model, Vector3::new(f32::NAN, 20.0, 5.0), false),
                &remotes
            ),
            RemoteMatch::None
        );
    }

    #[test]
    fn two_same_model_cars_side_by_side_with_local_player_driving_one_does_nothing() {
        let remote_car = Guid { low: 100, high: 1 };
        let local_car = Guid { low: 200, high: 1 };
        let dup_car = Guid { low: 201, high: 1 };
        let model = 0x65a4_6d35_b8a9_cfad;

        let remotes = [RemoteCandidate {
            car: remote_car,
            model,
            pos: Vector3::new(10.0, 20.0, 5.0),
            object_id: Some(77),
            driver_active: true,
        }];

        // 1. Locally owned shared car scraping 1.5 m beside friend's identical car: untouched.
        let owned_side_by_side = LocalVehicle {
            car: local_car,
            model,
            pos: Vector3::new(11.5, 20.0, 5.0),
            owned: true,
            bound: true,
            driving: true,
        };
        let m_owned = match_active_remote(owned_side_by_side, &remotes);
        assert_eq!(m_owned, RemoteMatch::None);
        assert_eq!(rescue_target_for_match(m_owned), None);
        assert_eq!(clamp_protected_seat(m_owned, -1, 55, None), (-1, 55, false));

        // 2. Distinct bound shared car (e.g. parked shared car) 1.5 m beside friend's car: untouched.
        let bound_side_by_side = LocalVehicle {
            car: local_car,
            model,
            pos: Vector3::new(11.5, 20.0, 5.0),
            owned: false,
            bound: true,
            driving: false,
        };
        let m_bound = match_active_remote(bound_side_by_side, &remotes);
        assert_eq!(m_bound, RemoteMatch::None);
        assert_eq!(rescue_target_for_match(m_bound), None);

        // 3. Unbound street/mission car the local player is ALREADY driving, now racing
        // side by side within 1.5 m of friend's identical car: LocalDriveTracker remembers
        // `local_car` so nothing happens on contact.
        let mut tracker = LocalDriveTracker::default();
        assert_eq!(
            tracker.evaluate(
                local_car,
                model,
                Vector3::new(30.0, 20.0, 5.0),
                -1,
                false,
                false,
                &remotes
            ),
            RemoteMatch::None
        );
        assert!(tracker.is_driving(local_car));
        let m_racing = tracker.evaluate(
            local_car,
            model,
            Vector3::new(11.5, 20.0, 5.0),
            -1,
            false,
            false,
            &remotes,
        );
        assert_eq!(m_racing, RemoteMatch::None);
        assert_eq!(rescue_target_for_match(m_racing), None);
        assert_eq!(clamp_protected_seat(m_racing, -1, 0, None), (-1, 0, false));

        // 4. After getting out on foot, freshly entering an unbound duplicate entity within 2 m
        // suppresses seat -1 / enroll_driver via Overlapping, NEVER warps into `remote_car`,
        // and does not mark the duplicate as locally driven.
        tracker.clear();
        let m_overlap = tracker.evaluate(
            dup_car,
            model,
            Vector3::new(11.0, 20.0, 5.0),
            -1,
            false,
            false,
            &remotes,
        );
        assert_eq!(
            m_overlap,
            RemoteMatch::Overlapping {
                remote_car,
                object_id: Some(77)
            }
        );
        assert!(!tracker.is_driving(dup_car));
        assert_eq!(rescue_target_for_match(m_overlap), None);
        assert_eq!(clamp_protected_seat(m_overlap, -1, 0, None), (-1, 0, true));

        // 5. Freshly entering the EXACT remote copy rescues within that same entity only.
        let m_exact = tracker.evaluate(
            remote_car,
            model,
            Vector3::new(10.0, 20.0, 5.0),
            -1,
            false,
            true,
            &remotes,
        );
        assert_eq!(
            m_exact,
            RemoteMatch::Exact {
                car: remote_car,
                object_id: Some(77)
            }
        );
        assert_eq!(rescue_target_for_match(m_exact), Some(remote_car));
    }

    #[test]
    fn clamp_protected_seat_never_reports_driver_on_active_remote_copy() {
        let m_exact = RemoteMatch::Exact {
            car: Guid { low: 1, high: 1 },
            object_id: Some(42),
        };
        let m_overlap = RemoteMatch::Overlapping {
            remote_car: Guid { low: 1, high: 1 },
            object_id: Some(42),
        };
        assert_eq!(
            clamp_protected_seat(RemoteMatch::None, -1, 0, None),
            (-1, 0, false)
        );
        assert_eq!(clamp_protected_seat(m_exact, -1, 0, None), (0, 42, true));
        assert_eq!(clamp_protected_seat(m_exact, -1, 0, Some(2)), (2, 42, true));
        assert_eq!(
            clamp_protected_seat(m_overlap, -1, 99, None),
            (-1, 99, true)
        );
        assert_eq!(clamp_protected_seat(m_exact, 1, 0, None), (1, 42, true));
    }

    // ---- mock-host native call tests ----
    #[test]
    fn repair_skips_unreadable_flag_and_confirms_other_changes() {
        let _guard = RIDE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let m = Mod::new(&MOCK_API, "friend-test").unwrap();
        MOCK.with_borrow_mut(|h| *h = MockHost { friend: Some([0,1,0,1]), ..MockHost::default() });
        let ped = Guid { low: 7, high: 1 };
        assert_eq!(world::repair_friend(&m, ped, world::OccupantRelation::Entry), 0b1011);
        assert_eq!(world::repair_friend(&m, ped, world::OccupantRelation::Entry), 0);
        assert_eq!(calls_of(n::SET_PED_CONFIG_FLAG), 2);
        assert_eq!(calls_of(n::SET_PED_RELATIONSHIP_GROUP_HASH), 1);
    }

    #[test]
    fn driver_repair_keeps_the_live_shootable_profile() {
        let _guard = RIDE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let m = Mod::new(&MOCK_API, "occupant-test").unwrap();
        let ped = Guid { low: 7, high: 1 };
        MOCK.with_borrow_mut(|h| *h = MockHost {
            friend: Some([world::REL_GROUP_FRIEND, 0, 1, 0]), read_193: true, ..MockHost::default()
        });
        let shoot = world::OccupantRelation::Shootable;
        assert_eq!(world::repair_friend(&m, ped, shoot), 0b0101);
        assert_eq!(world::friend_state(&m, ped), [Some(0xB94F_C338), Some(0), Some(0), Some(0)]);
        assert_eq!(world::repair_friend(&m, ped, shoot), 0);
        assert_eq!(world::repair_friend(&m, ped, world::OccupantRelation::Entry), 0b0101);
        assert_eq!(world::friend_state(&m, ped), [Some(world::REL_GROUP_FRIEND), Some(0), Some(1), Some(0)]);
        assert_eq!(calls_of(n::SET_VEHICLE_EXCLUSIVE_DRIVER), 0);
    }

    struct MockHost {
        friend: Option<[u32;4]>,
        read_193: bool,
        passengers: Option<i32>,
        model_seats: Option<i32>,
        occupants: HashMap<i32, Guid>,
        missing: HashSet<Guid>,
        clear_excl_supported: bool,
        player: Option<Guid>,
        in_vehicle: Option<Guid>,
        calls: Vec<(u64, Vec<u64>)>,
    }
    impl Default for MockHost {
        fn default() -> Self {
            Self {
                friend: None,
                read_193: false,
                passengers: Some(15),
                model_seats: Some(16),
                occupants: HashMap::new(),
                missing: HashSet::new(),
                clear_excl_supported: true,
                player: None,
                in_vehicle: None,
                calls: Vec::new(),
            }
        }
    }
    thread_local! { static MOCK: RefCell<MockHost> = RefCell::new(MockHost::default()); }

    extern "C" fn mock_invoke(hash: u64, args: *const u64, count: u32, out: *mut u64) -> bool {
        MOCK.with_borrow_mut(|h| {
            let slice = unsafe { std::slice::from_raw_parts(args, count as usize) };
            h.calls.push((hash, slice.to_vec()));
            unsafe {
                std::ptr::write_bytes(out, 0, 4);
            }
            match hash {
                n::DOES_ENTITY_EXIST => {
                    let guid = Guid {
                        low: slice[0],
                        high: slice[1],
                    };
                    unsafe {
                        out.write(u64::from(!h.missing.contains(&guid)));
                    }
                }
                n::IS_ENTITY_DEAD | n::IS_PED_RAGDOLL => unsafe {
                    out.write(0);
                },
                n::GET_ENTITY_MODEL => unsafe {
                    out.write(0x1234_5678_9abc_def0);
                },
                n::GET_VEHICLE_MAX_NUMBER_OF_PASSENGERS => {
                    let Some(p) = h.passengers else { return false };
                    unsafe {
                        out.write(p as u64);
                    }
                }
                n::GET_VEHICLE_MODEL_NUMBER_OF_SEATS => {
                    let Some(s) = h.model_seats else { return false };
                    unsafe {
                        out.write(s as u64);
                    }
                }
                n::GET_PED_IN_VEHICLE_SEAT => {
                    let seat = slice[2] as i32;
                    if let Some(&ped) = h.occupants.get(&seat) {
                        unsafe {
                            out.write(ped.low);
                            out.add(1).write(ped.high);
                        }
                    }
                }
                n::SET_PED_INTO_VEHICLE => {
                    let ped = Guid {
                        low: slice[0],
                        high: slice[1],
                    };
                    let seat = slice[4] as i32;
                    h.occupants.retain(|_, p| *p != ped);
                    h.occupants.insert(seat, ped);
                    if h.player == Some(ped) {
                        h.in_vehicle = Some(Guid {
                            low: slice[2],
                            high: slice[3],
                        });
                    }
                }
                n::PLAYER_PED_ID => {
                    let Some(ped) = h.player else { return false };
                    unsafe {
                        out.write(ped.low);
                        out.add(1).write(ped.high);
                    }
                }
                n::IS_PED_IN_ANY_VEHICLE => unsafe {
                    out.write(u64::from(h.in_vehicle.is_some()));
                },
                n::GET_VEHICLE_PED_IS_USING => {
                    if let Some(car) = h.in_vehicle {
                        unsafe {
                            out.write(car.low);
                            out.add(1).write(car.high);
                        }
                    }
                }
                n::CLEAR_VEHICLE_EXCLUSIVE_DRIVERS => {
                    return h.clear_excl_supported;
                }
                n::GET_PED_RELATIONSHIP_GROUP_HASH | n::GET_PED_CONFIG_FLAG
                | n::SET_PED_RELATIONSHIP_GROUP_HASH | n::SET_PED_CONFIG_FLAG => {
                    let read = matches!(hash, n::GET_PED_RELATIONSHIP_GROUP_HASH | n::GET_PED_CONFIG_FLAG);
                    let read_193 = h.read_193;
                    let Some(values) = &mut h.friend else { return !read };
                    let flag = matches!(hash, n::GET_PED_CONFIG_FLAG | n::SET_PED_CONFIG_FLAG);
                    let i = if flag { match slice[2] { 183 => 1, 193 if read_193 => 2, 464 => 3, _ => return false } } else { 0 };
                    if read { unsafe { out.write(u64::from(values[i])); } }
                    else { values[i] = slice[if flag { 3 } else { 2 }] as u32; }
                }
                n::SET_VEHICLE_EXCLUSIVE_DRIVER | n::CLEAR_PED_TASKS => {}
                _ => return false,
            }
            true
        })
    }

    macro_rules! unused_cb {
        ($name:ident($($arg:ident: $ty:ty),*) -> $result:ty) => {
            extern "C" fn $name($($arg: $ty),*) -> $result { unreachable!("unexpected host callback") }
        };
    }
    unused_cb!(m_log(_m: *const c_char, _t: *const c_char) -> ());
    unused_cb!(m_reg(_t: TickFn, _u: *mut c_void) -> ());
    unused_cb!(m_key(_k: u32) -> bool);
    unused_cb!(m_native(_h: u64) -> bool);
    unused_cb!(m_ticks() -> u64);
    unused_cb!(m_cmd(_n: *const c_char, _c: CommandFn, _u: *mut c_void) -> ());
    unused_cb!(m_reply(_t: *const c_char) -> ());
    unused_cb!(m_panel(_s: u32, _c: u16, _r: *const RawRow, _n: u32) -> bool);
    unused_cb!(m_hide(_s: u32) -> ());
    unused_cb!(m_notify(_t: *const c_char, _ms: u32) -> ());
    unused_cb!(m_toggle(_on: bool) -> ());
    unused_cb!(m_pad(_o: *mut RawPad) -> bool);
    unused_cb!(m_data() -> *const c_char);
    unused_cb!(m_secs() -> f64);
    unused_cb!(m_script(_f: ScriptStartFn, _u: *mut c_void) -> ());
    unused_cb!(m_typed(_o: *mut u32, _m: u32) -> u32);
    static MOCK_API: Api = Api {
        size: std::mem::size_of::<Api>() as u32,
        version: VERSION,
        log: m_log,
        on_tick: m_reg,
        invoke: mock_invoke,
        key_pressed: m_key,
        key_down: m_key,
        native_exists: m_native,
        tick_count: m_ticks,
        on_command: m_cmd,
        reply: m_reply,
        show_panel: m_panel,
        hide_panel: m_hide,
        notify: m_notify,
        capture_input: m_toggle,
        pad: m_pad,
        pad_pressed: m_key,
        data_dir: m_data,
        on_unload: m_reg,
        seconds: m_secs,
        on_script_start: m_script,
        bare_content: m_toggle,
        want_text: m_toggle,
        typed: m_typed,
    };

    #[test]
    fn warp_and_anti_carjack_preserve_exclusive_driver_and_support_sixteen_seats() {
        let _guard = RIDE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let m = Mod::new(&MOCK_API, "ride-test").unwrap();
        reset_in_mode(&m, true);
        let me = Guid { low: 10, high: 1 };
        let friend = Guid { low: 20, high: 1 };
        let bus = Guid { low: 30, high: 2 };

        // 16-seat vehicle (15 passenger seats, indices 0..15): seats 0..14 occupied -> picks seat 14.
        MOCK.with_borrow_mut(|h| {
            *h = MockHost::default();
            h.occupants.insert(-1, friend);
            for s in 0..14 {
                h.occupants.insert(
                    s,
                    Guid {
                        low: 100 + s as u64,
                        high: 1,
                    },
                );
            }
        });
        assert_eq!(world::passenger_seats(&m, bus), 15);
        assert_eq!(retry_seat(&m, bus, -1), Some(14));

        // Warp passenger refuses driver seat -1 outright.
        assert!(!warp_passenger(&m, me, bus, -1, Some(friend)));

        // Valid passenger warp sets PLAYER rel group, sets exclusive driver, clears tasks,
        // warps into seat 14, and NEVER clears exclusive drivers.
        MOCK.with_borrow_mut(|h| h.calls.clear());
        assert!(warp_passenger(&m, me, bus, 14, Some(friend)));
        assert_eq!(world::seat_of(&m, me, bus), Some(14));
        MOCK.with_borrow(|h| {
            assert!(h.calls.iter().any(|(hash, args)| {
                *hash == n::SET_PED_RELATIONSHIP_GROUP_HASH
                    && args[2] as u32 == world::REL_GROUP_FRIEND
            }));
            assert!(h.calls.iter().any(|(hash, args)| {
                *hash == n::SET_VEHICLE_EXCLUSIVE_DRIVER && args[2] == friend.low && args[4] == 0
            }));
            assert!(h.calls.iter().any(|(hash, _)| *hash == n::CLEAR_PED_TASKS));
            assert!(
                h.calls.iter().any(|(hash, args)| {
                    *hash == n::SET_PED_INTO_VEHICLE && args[4] as i32 == 14
                })
            );
            assert!(
                !h.calls
                    .iter()
                    .any(|(hash, _)| *hash == n::CLEAR_VEHICLE_EXCLUSIVE_DRIVERS)
            );
        });

        // Seat-0 (driver-seat) rescue moves local ped out of -1 into a free passenger seat.
        MOCK.with_borrow_mut(|h| {
            h.occupants.clear();
            h.occupants.insert(-1, me);
        });
        assert_eq!(
            rescue_from_driver_seat(&m, me, bus, None, Some(friend)),
            Some(0)
        );
        assert_eq!(world::seat_of(&m, me, bus), Some(0));

        // Clear exclusive drivers falls back to slot 0/1 null writes if direct clear fails.
        MOCK.with_borrow_mut(|h| {
            h.clear_excl_supported = false;
            h.calls.clear();
        });
        assert!(world::clear_exclusive_drivers(&m, bus));
        MOCK.with_borrow(|h| {
            let slot_clears = h
                .calls
                .iter()
                .filter(|(hash, args)| {
                    *hash == n::SET_VEHICLE_EXCLUSIVE_DRIVER && args[2] == 0 && args[3] == 0
                })
                .count();
            assert_eq!(slot_clears, 2);
        });

        // Model-info fallback when GET_VEHICLE_MAX_NUMBER_OF_PASSENGERS fails.
        MOCK.with_borrow_mut(|h| {
            h.passengers = None;
            h.model_seats = Some(8);
        });
        assert_eq!(
            world::total_seats(&m, bus),
            (8, world::SeatCountSource::ModelInfo)
        );
        assert_eq!(world::passenger_seats(&m, bus), 7);
        reset_in_mode(&m, true);
    }

    // Exercise the mode gates without sharing the process-wide story cache
    // with other tests or asking this mock host for a real data folder.
    #[test]
    fn story_or_unknown_forgets_access_without_touching_the_vehicle() {
        let _guard = RIDE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let m = Mod::new(&MOCK_API, "ride-story-test").unwrap();
        let car = Guid { low: 52, high: 2 };
        let ped = Guid { low: 22, high: 1 };
        forget_session();
        MOCK.with_borrow_mut(|h| *h = MockHost::default());
        sync_driver_in_mode(&m, 9, ped, Some(car), false, world::OccupantRelation::Shootable);
        assert!(ride_state().exclusive.entries_for(car).is_empty());
        ride_state().entry_overrides.insert(car, ped);
        release_entry_override_in_mode(&m, false);
        assert_eq!(ride_state().entry_overrides.get(&car), Some(&ped));
        assert!(!is_vehicle_protected_in_mode(&m, car, false));
        reset_in_mode(&m, false);
        assert!(ride_state().entry_overrides.is_empty());
        MOCK.with_borrow(|h| assert!(h.calls.is_empty()));
    }

    #[test]
    fn exclusive_driver_ped_replaced_then_released_lets_local_player_drive() {
        let _guard = RIDE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let m = Mod::new(&MOCK_API, "ride-excl-test").unwrap();
        let pid = 9;
        let me = Guid { low: 10, high: 1 };
        let ped1 = Guid { low: 21, high: 1 };
        let ped2 = Guid { low: 22, high: 1 };
        let car = Guid { low: 40, high: 2 };
        let model = 0x1234_5678_9abc_def0;

        MOCK.with_borrow_mut(|h| {
            *h = MockHost::default();
            h.occupants.insert(-1, ped1);
        });
        reset_in_mode(&m, true);

        // Remote driver starts driving `car` with `ped1`.
        sync_driver_in_mode(&m, pid, ped1, Some(car), true, world::OccupantRelation::Entry);
        assert!(is_vehicle_protected_in_mode(&m, car, true));

        // Puppet ped is replaced mid-drive (e.g. character switch or cull/respawn):
        // old `ped1` disappears, `ped2` takes seat -1 and sync_driver updates player `pid`.
        MOCK.with_borrow_mut(|h| {
            h.missing.insert(ped1);
            h.occupants.insert(-1, ped2);
            h.calls.clear();
        });
        sync_driver_in_mode(&m, pid, ped2, Some(car), true, world::OccupantRelation::Shootable);
        assert!(is_vehicle_protected_in_mode(&m, car, true));
        MOCK.with_borrow(|h| {
            assert!(h.calls.iter().any(|(hash, args)| {
                *hash == n::SET_VEHICLE_EXCLUSIVE_DRIVER && args[2] == ped2.low && args[4] == 0
            }));
            assert!(h.calls.iter().any(|(hash, args)| {
                *hash == n::SET_PED_RELATIONSHIP_GROUP_HASH && args[..2] == [ped2.low, ped2.high]
                    && args[2] == 0xB94F_C338
            }));
            assert!(!h.calls.iter().any(|(hash, args)| {
                *hash == n::SET_PED_RELATIONSHIP_GROUP_HASH && args[2] == u64::from(world::REL_GROUP_FRIEND)
            }));
        });

        // New ped parks and walks away -> protection released and native clear called.
        MOCK.with_borrow_mut(|h| {
            h.occupants.clear();
            h.calls.clear();
        });
        sync_driver_in_mode(&m, pid, ped2, None, true, world::OccupantRelation::Entry);
        assert!(!is_vehicle_protected_in_mode(&m, car, true));
        MOCK.with_borrow(|h| {
            assert!(
                h.calls
                    .iter()
                    .any(|(hash, _)| *hash == n::CLEAR_VEHICLE_EXCLUSIVE_DRIVERS)
            );
        });

        // Also test direct ped cull/removal without an explicit `sync_driver(None)` or `release_driver`:
        // `is_vehicle_protected` checks live driver seat + existence, prunes, and clears native slots.
        MOCK.with_borrow_mut(|h| {
            h.missing.clear();
            h.occupants.insert(-1, ped2);
        });
        sync_driver_in_mode(&m, pid, ped2, Some(car), true, world::OccupantRelation::Entry);
        assert!(is_vehicle_protected_in_mode(&m, car, true));
        MOCK.with_borrow_mut(|h| {
            h.missing.insert(ped2);
            h.occupants.clear();
            h.occupants.insert(-1, me);
            h.calls.clear();
        });
        assert!(!is_vehicle_protected_in_mode(&m, car, true));
        MOCK.with_borrow(|h| {
            assert!(
                h.calls
                    .iter()
                    .any(|(hash, _)| *hash == n::CLEAR_VEHICLE_EXCLUSIVE_DRIVERS)
            );
        });

        // Local player can now drive `car` normally: not matched, not rescued, reports seat -1.
        let remotes = [RemoteCandidate {
            car,
            model,
            pos: Vector3::new(0.0, 0.0, 0.0),
            object_id: Some(77),
            driver_active: is_vehicle_protected_in_mode(&m, car, true),
        }];
        let mut tracker = LocalDriveTracker::default();
        let matched = tracker.evaluate(
            car,
            model,
            Vector3::new(0.0, 0.0, 0.0),
            -1,
            false,
            true,
            &remotes,
        );
        assert_eq!(matched, RemoteMatch::None);
        assert!(tracker.is_driving(car));
        assert_eq!(rescue_target_for_match(matched), None);
        assert_eq!(clamp_protected_seat(matched, -1, 77, None), (-1, 77, false));

        reset_in_mode(&m, true);
    }

    fn calls_of(hash: u64) -> usize {
        MOCK.with_borrow(|h| h.calls.iter().filter(|(c, _)| *c == hash).count())
    }

    #[test]
    fn a_pending_boarding_cannot_reseat_us_after_teleport_exit() {
        let _guard = RIDE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let m = Mod::new(&MOCK_API, "ride-tp-exit-test").unwrap();
        let car = Guid { low: 5, high: 1 };
        MOCK.with_borrow_mut(|host| *host = MockHost::default());
        ride_state().pending = Some(PendingWarp { car, seat: 0, driver: None, retries_left: WARP_RETRY_TICKS });
        clear_pending();
        assert!(ride_state().pending.is_none());
        advance_pending_warp(&m);
        assert_eq!(calls_of(n::SET_PED_INTO_VEHICLE), 0);
    }

    #[test]
    fn a_driver_who_leaves_between_attempts_gets_no_access_back() {
        let _guard = RIDE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let m = Mod::new(&MOCK_API, "ride-driver-exit-test").unwrap();
        let me = Guid { low: 11, high: 1 };
        let friend = Guid { low: 21, high: 1 };
        let car = Guid { low: 51, high: 2 };
        MOCK.with_borrow_mut(|h| {
            *h = MockHost::default();
            h.passengers = Some(3);
            h.player = Some(me);
            h.occupants.insert(-1, friend);
            h.clear_excl_supported = true;
        });
        reset_in_mode(&m, true);

        // First attempt: the friend drives, so our entry gives them exclusive access.
        assert_eq!(claim_seat(&m, me, car).map(|(_, d)| d), Ok(Some(friend)));
        assert_eq!(ride_state().entry_overrides.get(&car), Some(&friend));
        let pending = PendingWarp { car, seat: 0, driver: Some(friend), retries_left: WARP_RETRY_TICKS };

        // The friend gets out before the retry.
        MOCK.with_borrow_mut(|h| {
            h.occupants.remove(&-1);
            h.calls.clear();
        });
        ride_state().pending = Some(pending);
        advance_pending_warp(&m);
        // The retry used the current (empty) driver seat: no access handed back.
        MOCK.with_borrow(|h| {
            assert!(
                !h.calls.iter().any(|(hash, _)| *hash == n::SET_VEHICLE_EXCLUSIVE_DRIVER),
                "the retry restored a departed driver's exclusive access"
            );
        });
        // The access our entry set is cleared now that its driver has left.
        release_entry_override_in_mode(&m, true);
        assert!(ride_state().entry_overrides.is_empty());
        assert!(calls_of(n::CLEAR_VEHICLE_EXCLUSIVE_DRIVERS) >= 1);
        reset_in_mode(&m, true);
    }

    #[test]
    fn our_entry_access_is_kept_while_its_driver_stays_or_a_check_is_unread() {
        let (drv, other) = (Guid { low: 2, high: 0 }, Guid { low: 3, high: 0 });
        assert_eq!(override_step(drv, Some(true), Some(Some(drv)), false), OverrideStep::Keep);
        assert_eq!(override_step(drv, Some(true), None, false), OverrideStep::Keep);
        // An unreadable existence check is not proof the car is gone.
        assert_eq!(override_step(drv, None, None, false), OverrideStep::Keep);
        assert_eq!(override_step(drv, Some(true), Some(None), false), OverrideStep::Clear);
        assert_eq!(override_step(drv, Some(true), Some(Some(other)), false), OverrideStep::Clear);
        assert_eq!(override_step(drv, Some(true), Some(None), true), OverrideStep::Forget);
        assert_eq!(override_step(drv, Some(false), None, false), OverrideStep::Forget);
    }

    #[test]
    fn switching_cars_keeps_the_first_cars_access_until_its_driver_leaves() {
        let _guard = RIDE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let m = Mod::new(&MOCK_API, "ride-switch-cars-test").unwrap();
        let me = Guid { low: 12, high: 1 };
        let friend = Guid { low: 22, high: 1 };
        let (first, second) = (Guid { low: 52, high: 2 }, Guid { low: 53, high: 2 });
        MOCK.with_borrow_mut(|h| {
            *h = MockHost::default();
            h.passengers = Some(3);
            h.player = Some(me);
            h.occupants.insert(-1, friend);
            h.clear_excl_supported = true;
        });
        reset_in_mode(&m, true);
        // We ride in the first car, then board a second; the first car's driver
        // is still at its wheel.
        assert!(claim_seat(&m, me, first).is_ok());
        assert!(claim_seat(&m, me, second).is_ok());
        MOCK.with_borrow_mut(|h| h.calls.clear());
        release_entry_override_in_mode(&m, true);
        assert_eq!(ride_state().entry_overrides.get(&first), Some(&friend), "the first car's access was forgotten");
        assert_eq!(ride_state().entry_overrides.get(&second), Some(&friend));
        assert_eq!(calls_of(n::CLEAR_VEHICLE_EXCLUSIVE_DRIVERS), 0);
        // The driver leaves: both cars we set access on are cleared, none forgotten.
        MOCK.with_borrow_mut(|h| {
            h.occupants.remove(&-1);
        });
        release_entry_override_in_mode(&m, true);
        assert!(ride_state().entry_overrides.is_empty());
        assert_eq!(calls_of(n::CLEAR_VEHICLE_EXCLUSIVE_DRIVERS), 2);
        reset_in_mode(&m, true);
    }

    #[test]
    fn retry_cancels_when_someone_takes_the_last_seat_first() {
        let _guard = RIDE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let m = Mod::new(&MOCK_API, "ride-retry-test").unwrap();
        let me = Guid { low: 10, high: 1 };
        let friend = Guid { low: 20, high: 1 };
        let stranger = Guid { low: 30, high: 1 };
        let car = Guid { low: 50, high: 2 };
        let seat_taker = |s: i32| Guid {
            low: 100 + s as u64,
            high: 1,
        };

        // Four seats (driver + 0..3); seats 0 and 1 taken, seat 2 the warp's target.
        MOCK.with_borrow_mut(|h| {
            *h = MockHost::default();
            h.passengers = Some(3);
            h.player = Some(me);
            h.occupants.insert(-1, friend);
            h.occupants.insert(0, seat_taker(0));
            h.occupants.insert(1, seat_taker(1));
        });
        reset_in_mode(&m, true);
        let pending = PendingWarp {
            car,
            seat: 2,
            driver: Some(friend),
            retries_left: WARP_RETRY_TICKS,
        };

        // Someone else takes seat 2, the last one, just before the retry.
        ride_state().pending = Some(pending);
        MOCK.with_borrow_mut(|h| {
            h.occupants.insert(2, stranger);
            h.calls.clear();
        });
        assert_eq!(retry_seat(&m, car, 2), None);
        advance_pending_warp(&m);
        assert_eq!(ride_state().pending, None);
        assert_eq!(calls_of(n::CLEAR_PED_TASKS), 0);
        assert_eq!(calls_of(n::SET_PED_INTO_VEHICLE), 0);
        assert_eq!(calls_of(n::SET_VEHICLE_EXCLUSIVE_DRIVER), 0);
        MOCK.with_borrow(|h| {
            assert_eq!(h.occupants.get(&2), Some(&stranger));
            assert_eq!(h.in_vehicle, None);
        });

        // With seat 2 taken but seat 1 freed, the retry moves to seat 1 instead.
        ride_state().pending = Some(pending);
        MOCK.with_borrow_mut(|h| {
            h.occupants.remove(&1);
            h.calls.clear();
        });
        assert_eq!(retry_seat(&m, car, 2), Some(1));
        advance_pending_warp(&m);
        assert_eq!(ride_state().pending, None);
        assert_eq!(
            ride_state().last_passenger.map(|(c, s, _)| (c, s)),
            Some((car, 1))
        );
        MOCK.with_borrow(|h| {
            assert_eq!(h.occupants.get(&1), Some(&me));
            assert_eq!(h.occupants.get(&2), Some(&stranger));
            assert!(
                h.calls
                    .iter()
                    .all(|(c, a)| *c != n::SET_PED_INTO_VEHICLE || a[4] as i32 == 1)
            );
        });
        reset_in_mode(&m, true);
    }

    #[test]
    fn nearby_same_model_car_never_reports_a_seat_or_parent_in_it() {
        let remote_car = Guid { low: 100, high: 1 };
        let near_car = Guid { low: 200, high: 1 };
        let model = 0x65a4_6d35_b8a9_cfad;
        let remotes = [RemoteCandidate {
            car: remote_car,
            model,
            pos: Vector3::new(10.0, 20.0, 5.0),
            object_id: Some(77),
            driver_active: true,
        }];

        // Freshly in an unbound identical car 1.5 m from the friend's: an overlap.
        let mut tracker = LocalDriveTracker::default();
        let near = Vector3::new(11.5, 20.0, 5.0);
        for (sampled, remembered) in [(-1, None), (-1, Some(2)), (1, None), (1, Some(3))] {
            let matched = tracker.evaluate(near_car, model, near, sampled, false, false, &remotes);
            assert!(matches!(matched, RemoteMatch::Overlapping { .. }));
            assert_eq!(rescue_target_for_match(matched), None);
            // Takeover is held off, but the sampled seat and parent go out unchanged:
            // never seat 0 or the other car's object id 77.
            let (seat, parent, hold) = clamp_protected_seat(matched, sampled, 0, remembered);
            assert_eq!((seat, parent, hold), (sampled, 0, true));
            assert_ne!(parent, 77);
            let (seat, parent, _) = clamp_protected_seat(matched, sampled, 9, remembered);
            assert_eq!((seat, parent), (sampled, 9));
        }
        assert!(!tracker.is_driving(near_car));
    }

    #[test]
    fn exact_match_overrides_an_earlier_driving_sample() {
        let car = Guid { low: 300, high: 1 };
        let near_car = Guid { low: 301, high: 1 };
        let model = 0x65a4_6d35_b8a9_cfad;
        let at = Vector3::new(10.0, 20.0, 5.0);
        let copy = |driver_active| RemoteCandidate {
            car,
            model,
            pos: at,
            object_id: Some(77),
            driver_active,
        };
        let mut tracker = LocalDriveTracker::default();

        // One sample in seat -1 before the real driver's state arrives: "driving".
        assert_eq!(
            tracker.evaluate(car, model, at, -1, false, true, &[copy(false)]),
            RemoteMatch::None
        );
        assert!(tracker.is_driving(car));
        assert_eq!(
            match_active_remote(
                LocalVehicle {
                    car,
                    model,
                    pos: at,
                    owned: false,
                    bound: true,
                    driving: true,
                },
                &[copy(true)]
            ),
            RemoteMatch::Exact {
                car,
                object_id: Some(77)
            }
        );

        // The real driver's update arrives late: the exact match wins.
        let matched = tracker.evaluate(car, model, at, -1, false, true, &[copy(true)]);
        assert_eq!(
            matched,
            RemoteMatch::Exact {
                car,
                object_id: Some(77)
            }
        );
        assert!(!tracker.is_driving(car));
        assert_eq!(rescue_target_for_match(matched), Some(car));
        assert_eq!(clamp_protected_seat(matched, -1, 0, None), (0, 77, true));
        // And keeps winning on every later sample.
        assert!(matches!(
            tracker.evaluate(car, model, at, -1, false, true, &[copy(true)]),
            RemoteMatch::Exact { .. }
        ));
        assert!(!tracker.is_driving(car));

        // An earlier overlap decision does not outrank it either.
        let overlap_remote = [RemoteCandidate {
            car: near_car,
            ..copy(true)
        }];
        assert!(matches!(
            tracker.evaluate(car, model, at, -1, false, false, &overlap_remote),
            RemoteMatch::Overlapping { .. }
        ));
        assert!(matches!(
            tracker.evaluate(car, model, at, -1, false, false, &[copy(true)]),
            RemoteMatch::Exact { .. }
        ));

        // A car really ours never matches, and a driven car never matches by overlap.
        tracker.clear();
        assert_eq!(
            tracker.evaluate(car, model, at, -1, true, true, &[copy(true)]),
            RemoteMatch::None
        );
        tracker.mark_driving(car);
        assert_eq!(
            tracker.evaluate(car, model, at, -1, false, false, &overlap_remote),
            RemoteMatch::None
        );
        assert!(tracker.is_driving(car));
    }

    #[test]
    fn seat_refusal_uses_only_the_original_scan() {
        let busy = Some(Some(Guid { low: 1, high: 1 }));
        assert_eq!(scan_seats(0, -1, 1, |_| unreachable!()).unwrap_err().0, "seat_unconfirmed");
        assert_eq!(scan_seats(2, -1, 3, |_| unreachable!()).unwrap_err().0, "seat_reserved");
        assert_eq!(scan_seats(2, -1, 1, |_| busy).unwrap_err().0, "seat_mixed");
        assert_eq!(scan_seats(1, -1, 2, |_| busy).unwrap_err().0, "seat_occupied");
        let mut reads = Vec::new();
        let result = scan_seats(3, -1, 2, |i| {
            reads.push(i);
            if i == 0 { None } else { busy }
        });
        assert_eq!(reads, [0, 2]);
        assert_eq!(result.unwrap_err().0, "seat_unknown");

        reads.clear();
        let result = scan_seats(5, 3, 1, |i| {
            reads.push(i);
            if i == 3 { None } else { Some(None) }
        });
        assert_eq!(reads, [3, 1]);
        assert_eq!(result, Ok(1));
    }

    #[test]
    fn full_car_leaves_its_driver_untouched() {
        let _guard = RIDE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let m = Mod::new(&MOCK_API, "ride-claim-test").unwrap();
        let me = Guid { low: 10, high: 1 };
        let friend = Guid { low: 20, high: 1 };
        let car = Guid { low: 60, high: 2 };

        // Driver + three passenger seats, all taken.
        MOCK.with_borrow_mut(|h| {
            *h = MockHost::default();
            h.passengers = Some(3);
            h.player = Some(me);
            h.occupants.insert(-1, friend);
            for s in 0..3 {
                h.occupants.insert(
                    s,
                    Guid {
                        low: 100 + s as u64,
                        high: 1,
                    },
                );
            }
        });
        assert_eq!(claim_seat(&m, me, car).unwrap_err().0, "seat_occupied");
        assert_eq!(calls_of(n::SET_VEHICLE_EXCLUSIVE_DRIVER), 0);
        assert_eq!(calls_of(n::SET_PED_RELATIONSHIP_GROUP_HASH), 0);
        assert_eq!(calls_of(n::SET_PED_CONFIG_FLAG), 0);

        // A seat frees up: the seat is found first, then the driver is protected.
        MOCK.with_borrow_mut(|h| {
            h.occupants.remove(&1);
            h.calls.clear();
        });
        assert_eq!(claim_seat(&m, me, car), Ok((1, Some(friend))));
        MOCK.with_borrow(|h| {
            let found = h
                .calls
                .iter()
                .position(|(c, a)| *c == n::GET_PED_IN_VEHICLE_SEAT && a[2] as i32 == 1)
                .expect("seat 1 queried");
            let liked = h
                .calls
                .iter()
                .position(|(c, _)| *c == n::SET_PED_RELATIONSHIP_GROUP_HASH)
                .expect("liked");
            let excl = h
                .calls
                .iter()
                .position(|(c, a)| *c == n::SET_VEHICLE_EXCLUSIVE_DRIVER && a[2] == friend.low)
                .expect("exclusive driver");
            assert!(found < liked && found < excl);
        });
    }

    #[test]
    fn enter_seats_us_beside_a_player_driver_only() {
        let car = Guid { low: 1, high: 2 };
        let other = Guid { low: 3, high: 2 };
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        // No player's car in reach, or nobody else's player at its wheel: the game's.
        assert_eq!(decide_enter(None, None, t0), EnterAssist::Game);
        assert_eq!(decide_enter(Some((car, false)), None, t0), EnterAssist::Game);
        assert_eq!(decide_enter(Some((car, false)), Some((car, t0)), at(10)), EnterAssist::Game);
        // Another player drives it: a passenger seat on the first press.
        assert_eq!(decide_enter(Some((car, true)), None, t0), EnterAssist::Seat);
        // A bounce of the same press does nothing new; a later press, or another car, does.
        assert_eq!(decide_enter(Some((car, true)), Some((car, t0)), at(150)), EnterAssist::Bounce);
        assert_eq!(decide_enter(Some((car, true)), Some((car, t0)), at(200)), EnterAssist::Seat);
        assert_eq!(decide_enter(Some((car, true)), Some((other, t0)), at(10)), EnterAssist::Seat);
    }

    #[test]
    fn task_guard_acts_only_on_the_wheel_and_cools_down() {
        // The game's enter going for seat -1, or a jack: ours.
        assert!(task_for_wheel(Some(true), Some(-1), Some(false)));
        assert!(task_for_wheel(Some(true), Some(0), Some(true)));
        assert!(task_for_wheel(Some(true), None, Some(true)));
        // A passenger seat (the ride key's climb-in), any seat, unread or not entering: the game's.
        assert!(!task_for_wheel(Some(true), Some(0), Some(false)));
        assert!(!task_for_wheel(Some(true), Some(-2), None));
        assert!(!task_for_wheel(Some(true), None, None));
        assert!(!task_for_wheel(Some(false), Some(-1), Some(true)));
        assert!(!task_for_wheel(None, Some(-1), Some(true)));

        let car = Guid { low: 1, high: 2 };
        let other = Guid { low: 3, high: 2 };
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        assert!(guard_due(None, car, t0));
        assert!(!guard_due(Some((car, t0)), car, at(100)), "within the cooldown only the task ends");
        assert!(guard_due(Some((car, t0)), car, at(250)));
        assert!(guard_due(Some((other, t0)), car, at(1)));
    }

    #[test]
    fn only_another_players_fresh_driving_state_names_a_driver() {
        use larp_net::{PlayerInfo, PlayerState};
        let now = Instant::now();
        let mut view = View { id: Some(1), ..View::default() };
        for id in [1, 2] {
            view.players.insert(id, PlayerInfo { id, name: String::new(), key: String::new(), fluxer: None });
        }
        let driving = PlayerState {
            flags: flags::IN_VEHICLE | flags::DRIVER, seat: -1, seat_parent: 77, ..PlayerState::default()
        };
        view.states.insert(2, (driving, now));
        assert!(state_says_driving(&view, Some(77)));
        assert!(!state_says_driving(&view, Some(78)), "another shared car");
        assert!(!state_says_driving(&view, Some(0)) && !state_says_driving(&view, None));
        assert!(!owner_says_driving(&view, 2), "a shared car is not their private one");
        let rider = PlayerState { flags: flags::IN_VEHICLE, seat: 0, ..driving };
        view.states.insert(2, (rider, now));
        assert!(!state_says_driving(&view, Some(77)), "a passenger");
        // Their own private car.
        let private = PlayerState { seat_parent: 0, ..driving };
        view.states.insert(2, (private, now));
        assert!(owner_says_driving(&view, 2));
        assert!(!owner_says_driving(&view, 1) && !owner_says_driving(&view, 3));
        if let Some(old) = now.checked_sub(EXCL_TIMEOUT + Duration::from_secs(1)) {
            view.states.insert(2, (driving, old));
            assert!(!state_says_driving(&view, Some(77)), "stale");
        }
        // Ourselves, or someone who left.
        view.states.clear();
        view.states.insert(1, (driving, now));
        assert!(!state_says_driving(&view, Some(77)));
        view.states.insert(2, (driving, now));
        view.players.remove(&2);
        assert!(!state_says_driving(&view, Some(77)));
    }

    #[test]
    fn enter_assist_takes_a_free_passenger_seat_never_the_wheel() {
        let _guard = RIDE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let m = Mod::new(&MOCK_API, "ride-enter-test").unwrap();
        reset_in_mode(&m, true);
        let me = Guid { low: 10, high: 1 };
        let friend = Guid { low: 20, high: 1 };
        let car = Guid { low: 70, high: 2 };
        let seated = |s: i32| MOCK.with_borrow(|h| h.calls.iter().any(|(c, a)| *c == n::SET_PED_INTO_VEHICLE && a[4] as i32 == s));

        // A player at the wheel, seat 0 taken: we get seat 1 by the warp, the driver stays.
        MOCK.with_borrow_mut(|h| {
            *h = MockHost::default();
            h.passengers = Some(3);
            h.player = Some(me);
            h.occupants.insert(-1, friend);
            h.occupants.insert(0, Guid { low: 100, high: 1 });
        });
        assert_eq!(seat_beside(&m, me, car, flight::Kind::Heli), Ok(String::from("riding along")));
        assert!(seated(1) && !seated(-1));
        assert_eq!(world::seat_of(&m, me, car), Some(1));
        MOCK.with_borrow(|h| assert_eq!(h.occupants.get(&-1), Some(&friend)));
        assert!(calls_of(n::CLEAR_PED_TASKS) >= 1);
        assert_eq!(ride_state().pending, None);

        // A full car: our enter task is ended, nobody is moved, the driver is left as it was.
        MOCK.with_borrow_mut(|h| {
            *h = MockHost::default();
            h.passengers = Some(1);
            h.player = Some(me);
            h.occupants.insert(-1, friend);
            h.occupants.insert(0, Guid { low: 100, high: 1 });
        });
        assert!(seat_beside(&m, me, car, flight::Kind::Ground).is_err());
        assert!(!seated(-1) && !seated(0));
        assert!(calls_of(n::CLEAR_PED_TASKS) >= 1);
        assert_eq!(calls_of(n::SET_VEHICLE_EXCLUSIVE_DRIVER), 0);
        reset_in_mode(&m, true);
    }
}
