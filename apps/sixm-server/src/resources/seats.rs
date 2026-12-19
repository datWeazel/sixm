//! Players getting into and out of shared cars: the `player_car` event, from
//! the seat each player's last admitted state has them in. No game calls.
use super::{Host, Json, player_json};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

/// How often seats are looked at.
const EVERY: Duration = Duration::from_millis(200);

/// The shared car each player was in when last looked at, and whether they
/// drove it.
#[derive(Default)]
pub(super) struct Seats {
    last: Option<Instant>,
    cars: BTreeMap<u32, (u32, bool)>,
}

/// A seat as scripts see it: `{object, driver}`, or false for none.
fn seat_json(seat: Option<(u32, bool)>) -> Json {
    match seat {
        Some((object, driver)) => serde_json::json!({"object": object, "driver": driver}),
        None => Json::Bool(false),
    }
}

impl Seats {
    /// What changed for player `id`, now in `now`: the seat before, if any.
    fn changed(&mut self, id: u32, now: Option<(u32, bool)>) -> Option<Option<(u32, bool)>> {
        let before = match now {
            Some(seat) => self.cars.insert(id, seat),
            None => self.cars.remove(&id),
        };
        (before != now).then_some(before)
    }

    /// Player `id` left: forgotten, with no event.
    pub(super) fn left(&mut self, id: u32) {
        self.cars.remove(&id);
    }
}

impl Host {
    /// Fires `player_car(p, now, before)` for each player whose shared car,
    /// or whether they drive it, changed since the last look.
    pub(super) fn sample_seats(&mut self) {
        if self.seats.last.is_some_and(|t| t.elapsed() < EVERY) {
            return;
        }
        self.seats.last = Some(Instant::now());
        let mut changes = Vec::new();
        for p in self.handle.players() {
            let Some(now) = self.handle.seat(p.id) else {
                continue;
            };
            if let Some(before) = self.seats.changed(p.id, now) {
                changes.push((p, now, before));
            }
        }
        for (p, now, before) in changes {
            let pos = self.handle.player(p.id).and_then(|(_, pos)| pos);
            let player = player_json(
                &p,
                pos,
                self.handle.zone(p.id),
                self.handle.fluxer(p.id),
                Some(now),
            );
            self.fire_all("player_car", &[player, seat_json(now), seat_json(before)]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_told_once_with_what_was_before() {
        let mut s = Seats::default();
        assert_eq!(s.changed(1, None), None, "never in a car: nothing");
        assert_eq!(s.changed(1, Some((7, false))), Some(None));
        assert_eq!(s.changed(1, Some((7, false))), None);
        assert_eq!(
            s.changed(1, Some((7, true))),
            Some(Some((7, false))),
            "took the wheel"
        );
        assert_eq!(
            s.changed(1, Some((9, true))),
            Some(Some((7, true))),
            "another car"
        );
        assert_eq!(s.changed(1, None), Some(Some((9, true))));
        assert_eq!(s.changed(1, None), None);
        s.changed(2, Some((4, false)));
        s.left(2);
        assert_eq!(s.changed(2, None), None, "a player who left is forgotten");
    }
}
