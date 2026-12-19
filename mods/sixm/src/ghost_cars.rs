//! Ghost cars: the game's traffic that moves with nobody in it.
//!
//! Far from the player most of the game's moving traffic is empty: it gets
//! drivers as it comes within about 70-100 m. A car that is still empty and
//! moving within [`NEAR`] for [`FOR`] never got one, and shows as a car
//! driving itself. It is taken away in the game that has it. It is never
//! shared either: only traffic with a driver is (see `npcs`).
//!
//! Ideas and numbers from SixMP's research notes (sixmp.online, "driverless
//! cars", CC BY 4.0, title 1.0.2.1); no code from there.
//!
//! Taking a car away is not free of risk (#732): the title keeps per-car seat
//! reservations, keyed by the car's attachment chain, that people about to get
//! in post to a job a frame later, and it crashed reading them right after a
//! ghost car was taken. So a car that is due goes only when [`refusal`] finds
//! nothing against it at that moment, and at most [`MOST_PER_LOOK`] a look.
use std::collections::HashMap;
use std::time::{Duration, Instant};

use larp_mod_api::Guid;

/// Within this of the player (m).
pub(crate) const NEAR: f32 = 80.0;
/// For this long, empty and moving.
pub(crate) const FOR: Duration = Duration::from_secs(6);
/// Faster than this is moving (m/s): a parked car nudged in a crash isn't.
pub(crate) const MOVING: f32 = 2.0;

/// Looks further apart than this (a pause, a load, ghosts off) start every
/// car again: one look after a gap says nothing about the time between.
pub(crate) const GAP: Duration = Duration::from_secs(2);

/// Ghost cars taken away in one look at most: a burst of removals in one tick
/// came just before every crash in #732.
pub(crate) const MOST_PER_LOOK: usize = 1;
/// Nobody may be this close to a car that is taken away (m).
pub(crate) const KEEP_CLEAR: f32 = 8.0;
/// People this close are asked whether they are getting into a vehicle (any
/// one: see [`anyone_getting_in`]), and cars this close whether they hang on
/// it (m).
pub(crate) const LOOK_AROUND: f32 = 30.0;

/// What the game said about a due ghost car and what is around it, read just
/// before it would go; `None` where a read failed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Around {
    /// The model is a car (not a trailer, train, bike, boat or aircraft).
    pub is_car: Option<bool>,
    /// It hangs on something (towed, carried, a trailer's load).
    pub attached: Option<bool>,
    /// Another vehicle hangs on it (a trailer, a towed car).
    pub towing: Option<bool>,
    /// Someone within [`LOOK_AROUND`] is getting into a vehicle, this one or
    /// any other (or on the way to).
    pub entering: Option<bool>,
    /// The closest person, the player too (m); infinite with nobody near.
    pub nearest_person: Option<f32>,
}

/// Why a due ghost car must stay, or None when it may go. Unread is never
/// proof: every read must answer that nothing holds on to the car.
pub(crate) fn refusal(a: &Around) -> Option<&'static str> {
    if a.is_car != Some(true) {
        return Some("not a plain car (or its kind unread)");
    }
    if a.attached != Some(false) {
        return Some("attached to something (or unread)");
    }
    if a.towing != Some(false) {
        return Some("another vehicle is attached to it (or unread)");
    }
    if a.entering != Some(false) {
        return Some("someone is getting in (or unread)");
    }
    if !a.nearest_person.is_some_and(|d| d > KEEP_CLEAR) {
        return Some("someone is close to it (or unread)");
    }
    None
}

/// Whether anyone near a due car is getting into a vehicle, from each one's
/// IS_PED_GETTING_INTO_A_VEHICLE read (None: the read failed). Any unread one
/// leaves it unread, so the car stays. Which vehicle they are getting into is
/// not asked: GET_VEHICLE_PED_IS_ENTERING on other people faulted in this
/// build (an access violation at title+0x2146676, live 2026-12-19) and, once
/// blocked, left every car unread. Anyone getting into anything near keeps
/// the car: the safe side for #732.
pub(crate) fn anyone_getting_in(reads: impl IntoIterator<Item = Option<bool>>) -> Option<bool> {
    let mut any = false;
    for r in reads {
        any |= r?;
    }
    Some(any)
}

/// A speed read (m/s) that counts as moving; NaN never does.
pub(crate) fn moving(speed: f32) -> bool {
    speed.is_finite() && speed > MOVING
}

/// What the game said about one car near us; `None` where a read failed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Reads {
    pub mission: Option<bool>,
    /// m/s.
    pub speed: Option<f32>,
    /// Each seat, the driver's first: empty or not. `None` for all of them
    /// when the seat count couldn't be read.
    pub seats: Option<Vec<Option<bool>>>,
    /// The driver's seat read as free.
    pub driver_free: Option<bool>,
}

/// A car that counts as empty and moving: only on reads that all answered,
/// confirming it isn't a mission car, moves, and has nobody in any seat (the
/// driver's read both ways).
pub(crate) fn eligible(r: &Reads) -> bool {
    r.mission == Some(false)
        && r.speed.is_some_and(moving)
        && r.seats.as_ref().is_some_and(|seats| !seats.is_empty() && seats.iter().all(|&empty| empty == Some(true)))
        && r.driver_free == Some(true)
}

/// Since when each car near us has been empty and moving.
#[derive(Default)]
pub(crate) struct Watch {
    since: HashMap<Guid, Instant>,
    last: Option<Instant>,
}

impl Watch {
    /// One look at the cars near the player: those empty and moving, and
    /// nothing else. Returns the ones that have been so for [`FOR`], longest
    /// first; a car that stopped, got someone in or left the area starts
    /// again. A returned car stays due until [`Watch::done`] says it was
    /// taken or refused.
    pub(crate) fn look(&mut self, empty_moving: impl IntoIterator<Item = Guid>, now: Instant) -> Vec<Guid> {
        let seen: Vec<Guid> = empty_moving.into_iter().collect();
        if self.last.is_none_or(|last| now.saturating_duration_since(last) > GAP) {
            self.since.clear();
        }
        self.last = Some(now);
        self.since.retain(|g, _| seen.contains(g));
        let mut ghosts = Vec::new();
        for g in seen {
            let since = *self.since.entry(g).or_insert(now);
            if now.saturating_duration_since(since) >= FOR {
                ghosts.push((since, g));
            }
        }
        ghosts.sort_by_key(|&(since, g)| (since, g.high, g.low));
        ghosts.into_iter().map(|(_, g)| g).collect()
    }

    /// `car` was taken away or refused: it starts again from 0.
    pub(crate) fn done(&mut self, car: Guid) {
        self.since.remove(&car);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn g(n: u64) -> Guid { Guid { low: n, high: 1 } }

    /// Looks every second from `from` to `to` (s) with `cars`; what came out,
    /// each taken at once.
    fn looks(w: &mut Watch, t: Instant, from: u64, to: u64, cars: &[Guid]) -> Vec<Guid> {
        (from..=to).flat_map(|s| {
            let due = w.look(cars.iter().copied(), t + Duration::from_secs(s));
            for &g in &due { w.done(g); }
            due
        }).collect()
    }

    #[test]
    fn only_six_seconds_in_a_row_make_a_ghost() {
        let mut w = Watch::default();
        let t = Instant::now();
        assert!(looks(&mut w, t, 0, 3, &[g(1), g(2)]).is_empty());
        // 2 stops (or gets a driver): it starts again when it moves empty again (at 5).
        assert!(looks(&mut w, t, 4, 4, &[g(1)]).is_empty());
        assert!(looks(&mut w, t, 5, 5, &[g(1), g(2)]).is_empty());
        assert_eq!(looks(&mut w, t, 6, 6, &[g(1), g(2)]), vec![g(1)]);
        // Taken away once, not again; 2 at 5 + 6.
        assert!(looks(&mut w, t, 7, 10, &[g(2)]).is_empty());
        assert_eq!(looks(&mut w, t, 11, 11, &[g(2)]), vec![g(2)]);
    }

    #[test]
    fn a_gap_between_looks_starts_every_car_again() {
        let mut w = Watch::default();
        let t = Instant::now();
        assert!(looks(&mut w, t, 0, 3, &[g(1)]).is_empty());
        // Nothing looked for 10 s (paused, or ghosts off): one look isn't 6 s.
        assert!(looks(&mut w, t, 13, 18, &[g(1)]).is_empty());
        assert_eq!(looks(&mut w, t, 19, 19, &[g(1)]), vec![g(1)]);
    }

    fn empty() -> Reads {
        Reads { mission: Some(false), speed: Some(8.0), seats: Some(vec![Some(true); 4]), driver_free: Some(true) }
    }

    #[test]
    fn only_a_fully_read_empty_moving_car_is_eligible() {
        assert!(eligible(&empty()));
        let not = |change: fn(&mut Reads)| { let mut r = empty(); change(&mut r); !eligible(&r) };
        assert!(not(|r| r.mission = None));
        assert!(not(|r| r.mission = Some(true)));
        assert!(not(|r| r.speed = None));
        assert!(not(|r| r.speed = Some(f32::NAN)));
        assert!(not(|r| r.speed = Some(1.0)));
        assert!(not(|r| r.seats = None));
        assert!(not(|r| r.seats = Some(vec![])));
        assert!(not(|r| r.seats = Some(vec![Some(true), None, Some(true)])));
        assert!(not(|r| r.seats = Some(vec![Some(false), Some(true)])));
        assert!(not(|r| r.seats = Some(vec![Some(true), Some(false)])));
        assert!(not(|r| r.driver_free = None));
        assert!(not(|r| r.driver_free = Some(false)));
    }

    #[test]
    fn a_rejected_look_breaks_the_streak() {
        let mut w = Watch::default();
        let t = Instant::now();
        assert!(looks(&mut w, t, 0, 4, &[g(1)]).is_empty());
        // At 5 a read failed (or someone got in): not in the look.
        assert!(looks(&mut w, t, 5, 5, &[]).is_empty());
        // 6 s from the start, but the streak began again at 6.
        assert!(looks(&mut w, t, 6, 11, &[g(1)]).is_empty());
        assert_eq!(looks(&mut w, t, 12, 12, &[g(1)]), vec![g(1)]);
    }

    #[test]
    fn a_failed_speed_read_is_not_moving() {
        assert!(!moving(f32::NAN) && !moving(f32::INFINITY) && !moving(MOVING) && moving(MOVING + 0.1));
    }

    fn clear() -> Around {
        Around { is_car: Some(true), attached: Some(false), towing: Some(false), entering: Some(false), nearest_person: Some(f32::INFINITY) }
    }

    #[test]
    fn only_a_car_nothing_holds_on_to_may_go() {
        assert_eq!(refusal(&clear()), None);
        assert_eq!(refusal(&Around { nearest_person: Some(KEEP_CLEAR + 0.5), ..clear() }), None);
        let refused = |change: fn(&mut Around)| { let mut a = clear(); change(&mut a); refusal(&a).is_some() };
        assert!(refused(|a| a.is_car = None));
        assert!(refused(|a| a.is_car = Some(false)));
        assert!(refused(|a| a.attached = None));
        assert!(refused(|a| a.attached = Some(true)));
        assert!(refused(|a| a.towing = None));
        assert!(refused(|a| a.towing = Some(true)));
        assert!(refused(|a| a.entering = None));
        assert!(refused(|a| a.entering = Some(true)));
        assert!(refused(|a| a.nearest_person = None));
        assert!(refused(|a| a.nearest_person = Some(KEEP_CLEAR)));
        assert!(refused(|a| a.nearest_person = Some(1.0)));
        assert!(refused(|a| a.nearest_person = Some(f32::NAN)));
    }

    #[test]
    fn anyone_getting_in_anything_near_keeps_the_car() {
        assert_eq!(anyone_getting_in([]), Some(false));
        assert_eq!(anyone_getting_in([Some(false), Some(false)]), Some(false));
        assert_eq!(anyone_getting_in([Some(false), Some(true)]), Some(true));
        // One failed read leaves it unread, whatever the others said.
        assert_eq!(anyone_getting_in([Some(false), None]), None);
        assert_eq!(anyone_getting_in([None, Some(true)]), None);
        // Nobody near: the car may go (if nothing else holds on to it).
        let a = Around { entering: anyone_getting_in([]), ..clear() };
        assert_eq!(refusal(&a), None);
        let a = Around { entering: anyone_getting_in([Some(true)]), ..clear() };
        assert_eq!(refusal(&a), Some("someone is getting in (or unread)"));
    }

    #[test]
    fn the_first_reason_is_given() {
        let a = Around { is_car: Some(true), attached: Some(true), towing: None, entering: Some(true), nearest_person: Some(0.0) };
        assert_eq!(refusal(&a), Some("attached to something (or unread)"));
    }

    #[test]
    fn a_due_car_not_taken_stays_due() {
        let mut w = Watch::default();
        let t = Instant::now();
        let at = |s: u64| t + Duration::from_secs(s);
        for s in 0..6 { assert!(w.look([g(1)], at(s)).is_empty()); }
        w.look([g(2)].into_iter().chain([g(1)]), at(5));
        // 1 is due; 2 joined later. One taken per look: 1 waits for its turn.
        assert_eq!(w.look([g(1), g(2)], at(6)), vec![g(1)]);
        for s in 7..=10 { assert_eq!(w.look([g(1), g(2)], at(s)), vec![g(1)]); }
        // Both due, the longest first.
        assert_eq!(w.look([g(2), g(1)], at(11)), vec![g(1), g(2)]);
        w.done(g(1));
        assert_eq!(w.look([g(2), g(1)], at(12)), vec![g(2)]);
        // A refused one starts again from 0.
        w.done(g(2));
        assert!(w.look([g(2), g(1)], at(13)).is_empty());
    }
}
