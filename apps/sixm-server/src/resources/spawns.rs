//! Shared objects coming and going: the `object_created` and
//! `object_removed` events, from the hub's objects looked at a few times a
//! second, and only while a resource listens for them. No game calls.
use super::{Host, Json, object_json};
use larp_net::ObjectKind;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

/// How often the objects are looked at.
const EVERY: Duration = Duration::from_millis(200);

/// The objects seen at the last look, while anyone listens. The first look
/// after nobody did only learns them: what was there before is not new.
#[derive(Default)]
pub(super) struct Spawns {
    last: Option<Instant>,
    known: Option<BTreeMap<u32, ObjectKind>>,
}

/// What came and what went between two looks.
fn diff(before: &BTreeMap<u32, ObjectKind>, now: &BTreeMap<u32, ObjectKind>) -> (Vec<u32>, Vec<(u32, ObjectKind)>) {
    let came = now.keys().filter(|id| !before.contains_key(id)).copied().collect();
    let went = before.iter().filter(|(id, _)| !now.contains_key(id)).map(|(id, k)| (*id, *k)).collect();
    (came, went)
}

/// One look: what to keep, the new ones as `read` gives them, and those
/// gone. Every new one is read before any script runs; one already gone
/// then is told as neither and not kept, so its removal isn't told either.
/// The first look (nothing kept) only learns them.
fn look<T>(
    before: Option<BTreeMap<u32, ObjectKind>>,
    mut now: BTreeMap<u32, ObjectKind>,
    read: impl Fn(u32) -> Option<T>,
) -> (BTreeMap<u32, ObjectKind>, Vec<T>, Vec<(u32, ObjectKind)>) {
    let Some(before) = before else {
        return (now, Vec::new(), Vec::new());
    };
    let (came, went) = diff(&before, &now);
    let mut created = Vec::new();
    for id in came {
        match read(id) {
            Some(o) => created.push(o),
            None => {
                now.remove(&id);
            }
        }
    }
    (now, created, went)
}

fn kind_name(kind: ObjectKind) -> &'static str {
    if kind == ObjectKind::Ped { "ped" } else { "vehicle" }
}

impl Host {
    /// Fires `object_created(o)` for each shared object that came since the
    /// last look, and `object_removed(id, kind)` for each that went.
    pub(super) fn sample_objects(&mut self) {
        let wanted = self.running.values().any(|r| r.vm.handles("object_created") || r.vm.handles("object_removed"));
        if !wanted {
            self.spawns = Spawns::default();
            return;
        }
        if self.spawns.last.is_some_and(|t| t.elapsed() < EVERY) {
            return;
        }
        self.spawns.last = Some(Instant::now());
        let now: BTreeMap<u32, ObjectKind> = self.handle.object_kinds().into_iter().collect();
        let handle = &self.handle;
        let (known, created, went) = look(self.spawns.known.take(), now, |id| handle.object(id).map(|o| object_json(&o)));
        self.spawns.known = Some(known);
        for o in created {
            self.fire_all("object_created", &[o]);
        }
        for (id, kind) in went {
            self.fire_all("object_removed", &[Json::from(id), Json::from(kind_name(kind))]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_came_and_what_went_between_two_looks() {
        let before = BTreeMap::from([(1, ObjectKind::Vehicle), (2, ObjectKind::Ped)]);
        let now = BTreeMap::from([(2, ObjectKind::Ped), (3, ObjectKind::Vehicle)]);
        assert_eq!(diff(&before, &now), (vec![3], vec![(1, ObjectKind::Vehicle)]));
        assert_eq!(diff(&now, &now), (vec![], vec![]));
    }

    #[test]
    fn the_first_look_learns_and_a_creation_lost_is_no_removal() {
        let seen = BTreeMap::from([(1, ObjectKind::Vehicle)]);
        // Nobody listened before: what is there is not new.
        assert_eq!(look(None, seen.clone(), |id| Some(id)), (seen.clone(), vec![], vec![]));
        // Two came; one was gone by the time it was read (taken away while
        // the batch was looked at): only the other is told, and only it is kept.
        let now = BTreeMap::from([(1, ObjectKind::Vehicle), (2, ObjectKind::Vehicle), (3, ObjectKind::Vehicle)]);
        let (known, created, went) = look(Some(seen), now, |id| (id != 2).then_some(id));
        assert_eq!(created, vec![3]);
        assert!(went.is_empty());
        assert!(!known.contains_key(&2));
        // The next look, without it: no removal of a creation never told.
        let next = BTreeMap::from([(1, ObjectKind::Vehicle), (3, ObjectKind::Vehicle)]);
        assert_eq!(look(Some(known), next, |id| Some(id)).2, vec![]);
    }
}
