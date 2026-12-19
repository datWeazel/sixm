//! Main-thread staging of worker-validated model parts. A step takes one part,
//! one bounded group transition, or one key. Only a completed finder can register keys.
use super::{Fingerprint, Served, State, keys, pictures, swaps};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(super) type Sources = Vec<(String, Arc<Vec<Served>>)>;
type Row = (usize, usize);
pub(super) type KeySet = std::collections::BTreeSet<u64>;
type Queued = (String, u64, u64, swaps::SlotRoute, Option<Arc<pictures::Source>>);

pub(super) struct Stage {
    sources: Sources,
    owner: usize,
    part: usize,
    stock: HashSet<Fingerprint>,
    groups: BTreeMap<u64, Group>,
    current: Option<Checking>,
    lazy: swaps::Lazy,
    ready: VecDeque<Queued>,
    has_pictures: bool,
}

struct Group {
    owner: usize,
    like: u64,
    rows: Vec<Row>,
    conflict: bool,
}

struct Checking {
    key: u64,
    group: Group,
    vertices: Vec<Fingerprint>,
    at: usize,
    adding: bool,
    route: swaps::SlotRoute,
}

impl Stage {
    pub(super) fn new(sources: Sources) -> Self {
        Self { sources, owner: 0, part: 0, stock: HashSet::new(), groups: BTreeMap::new(),
            current: None, lazy: swaps::Lazy::default(), ready: VecDeque::new(), has_pictures: false }
    }

    pub(super) fn queued(&self) -> usize {
        self.groups.len() + usize::from(self.current.is_some()) + self.ready.len()
    }

    /// True when another stage step is possible.
    fn step(&mut self, mut log: impl FnMut(&str), failed: &mut usize, settled: &mut KeySet) -> bool {
        if let Some((owner, parts)) = self.sources.get(self.owner) {
            if let Some((p, st, plan, own, _)) = parts.get(self.part) {
                if let Some((key, like)) = *own {
                    let g = self.groups.entry(key).or_insert_with(|| Group {
                        owner: self.owner, like, rows: Vec::new(), conflict: false,
                    });
                    if g.owner != self.owner || g.like != like || g.rows.len() >= super::MAX_PARTS {
                        g.conflict = true;
                    }
                    if !g.conflict { g.rows.push((self.owner, self.part)); }
                } else if !self.stock.insert(st.target.vertices) {
                    log(&format!("models: [{owner}] a stock part another resource already changes, skipped"));
                } else if let Err(e) = self.lazy.add_planned(p, *st, plan.clone(), None) {
                    log(&format!("models: [{owner}] {e}"));
                }
                self.part += 1;
            } else {
                self.owner += 1;
                self.part = 0;
            }
            return true;
        }

        if let Some(mut c) = self.current.take() {
            let owner = &self.sources[c.group.owner].0;
            if let Some(&(s, i)) = c.group.rows.get(c.at) {
                let (p, st, plan, _, _) = &self.sources[s].1[i];
                let ok = if c.adding {
                    self.lazy.add_planned(p, *st, plan.clone(), Some((c.key, c.route.clone()))).is_ok()
                } else {
                    let vertex = st.target.vertices;
                    let unique = !c.vertices.contains(&vertex);
                    c.vertices.push(vertex);
                    unique && swaps::Lazy::check_plan(p, *st, plan).is_ok()
                };
                if ok {
                    c.at += 1;
                    self.current = Some(c);
                } else {
                    *failed += 1;
                    settled.insert(c.key);
                    log(&format!("models: [{owner}] {:016x}: conflicting or invalid keyed parts", c.key));
                }
            } else if !c.adding {
                c.at = 0;
                c.adding = true;
                self.current = Some(c);
            } else {
                if let Some(slot) = keys::known_slot(c.key) {
                    // A fresh route has never been bound.
                    let _ = c.route.set(slot);
                }
                let (o, i) = c.group.rows[0];
                let picture = self.sources[o].1[i].4.clone();
                self.has_pictures |= picture.is_some();
                self.ready.push_back((owner.clone(), c.key, c.group.like, c.route, picture));
            }
            return true;
        }

        let Some((key, group)) = self.groups.pop_first() else { return false };
        if group.conflict {
            *failed += 1;
            settled.insert(key);
            log(&format!("models: [{}] {key:016x}: conflicting or too many keyed parts", self.sources[group.owner].0));
        } else {
            self.current = Some(Checking { key, group, vertices: Vec::new(), at: 0,
                adding: false, route: swaps::SlotRoute::default() });
        }
        true
    }
}

#[derive(Default)]
pub(super) struct Progress {
    pub stage: Option<Stage>,
    waiting: VecDeque<Queued>,
    pub(super) settled: KeySet,
    made: usize,
    failed: usize,
    max: Duration,
}

impl Progress {
    pub(super) const fn new() -> Self {
        Self { stage: None, waiting: VecDeque::new(), settled: KeySet::new(), made: 0, failed: 0, max: Duration::ZERO }
    }

    pub(super) fn cancel(&mut self) {
        self.stage = None;
        self.waiting.clear();
        self.settled.clear();
    }

    pub(super) fn pending(&self) -> bool { self.stage.is_some() || !self.waiting.is_empty() }

    pub(super) fn placement_pending(&self, key: u64, declared: bool, refreshing: bool) -> bool {
        declared && !self.settled.contains(&key) && (self.pending() || refreshing)
    }

    pub(super) fn status(&self) -> String {
        let queued = self.waiting.len() + self.stage.as_ref().map_or(0, Stage::queued);
        format!("; keys queued={queued} made={} failed={} worst frame={:.3} ms{}",
            self.made, self.failed, self.max.as_secs_f64()*1000.,
            if self.stage.is_some() { " (staging)" } else { "" })
    }
}

pub(super) fn advance(m: &larp_mod_api::Mod, s: &mut State) {
    if !s.registration.pending() { return; }
    let started = Instant::now();
    super::key_budget::slice(|| started.elapsed(), || {
        if let Some(stage) = &mut s.registration.stage {
            if stage.step(|l| m.log(l), &mut s.registration.failed, &mut s.registration.settled) { return true; }
            let Some(stage) = s.registration.stage.take() else { return false };
            // Adopt the existing process mapping even when an earlier DLL
            // already registered the game's key and we may not republish it.
            if stage.has_pictures { pictures::prepare_store(); }
            let active: Arc<dyn super::Live> = Arc::new(stage.lazy);
            if let Err(e) = super::after_shape_hook(
                || super::hook::set(Some(active.clone() as Arc<dyn super::hook::Find>)),
                || s.registration.waiting = stage.ready,
            ) {
                if !s.stuck { m.log(&format!("models: the server's models can't be used here ({e}); no keys registered")); }
                s.stuck = true;
                return false;
            }
            s.active = Some(active);
            s.from_server = true;
            s.stuck = false;
            return !s.registration.waiting.is_empty();
        }
        let Some((owner, key, like, route, picture)) = s.registration.waiting.pop_front() else { return false };
        // make holds the native lock for one registration and publishes the key
        // only after the shape hook and route are ready.
        let result = keys::make(key, like, &route);
        s.registration.settled.insert(key);
        match result {
            Ok(slot) => {
                s.registration.made += 1;
                if let Some(picture) = picture {
                    let routes = s.picture_routes.get_or_insert_with(|| Arc::new(Vec::new()));
                    Arc::make_mut(routes).push((key, like, picture, slot));
                }
            }
            Err(e) => {
                s.registration.failed += 1;
                m.log(&format!("models: [{owner}] {key:016x}: {e}"));
            }
        }
        !s.registration.waiting.is_empty()
    });
    s.registration.max = s.registration.max.max(started.elapsed());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_map_look_between_slices_only_retries_the_keys_that_settled() {
        let mut progress = Progress::new();
        progress.stage = Some(Stage::new(Vec::new()));
        assert!(progress.placement_pending(1, true, false));
        assert!(progress.placement_pending(2, true, false));
        assert!(!progress.placement_pending(3, false, false));
        // Key 1 was made by this slice; key 2 is still paused.
        progress.settled.insert(1);
        assert!(!progress.placement_pending(1, true, false));
        assert!(progress.placement_pending(2, true, false));
        // A refused registration likewise becomes eligible for the normal
        // validity check, which refuses it instead of deferring it forever.
        progress.settled.insert(2);
        assert!(!progress.placement_pending(2, true, false));
        progress.cancel();
        assert!(!progress.placement_pending(2, true, false));
    }

    #[test]
    fn staged_keys_keep_order_and_conflicts_do_not_block_later_keys() {
        let json = super::super::sent_tests::data();
        let picture = Arc::new(pictures::Source::staging_fixture());
        let row = |key| {
            let (mut p, st) = super::super::sent(&json).unwrap().0.pop().unwrap();
            if key == 3 { p.corners[0].uv = Some([0.5, 1.0]); }
            let plan = super::super::grow::plan(&p);
            (p, st, plan, Some((key, 7)), (key == 3).then(|| picture.clone()))
        };
        let source = vec![
            ("alpha".into(), Arc::new(vec![row(9), row(3), row(5)])),
            ("beta".into(), Arc::new(vec![row(5)])),
        ];
        let mut stage = Stage::new(source);
        let mut failed = 0;
        let mut settled = KeySet::new();
        assert!(stage.step(|_| {}, &mut failed, &mut settled));
        assert!(stage.ready.is_empty(), "one staging unit does not publish a key");
        while stage.step(|_| {}, &mut failed, &mut settled) {}
        assert_eq!(failed, 1);
        assert_eq!(settled, KeySet::from([5]), "only the rejected key settled, not queued keys");
        assert_eq!(stage.ready.iter().map(|x| x.1).collect::<Vec<_>>(), [3, 9]);
        assert!(Arc::ptr_eq(stage.ready[0].4.as_ref().unwrap(), &picture));
        assert!(stage.ready[1].4.is_none());
        assert_eq!(stage.lazy.staged_uv(3), Some([0.5, 1.0]));

        let mut progress = Progress::new();
        progress.waiting = stage.ready;
        assert!(progress.pending());
        progress.cancel();
        assert!(!progress.pending(), "resource cancellation discards pending keys");
    }
}
