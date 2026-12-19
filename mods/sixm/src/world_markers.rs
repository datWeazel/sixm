//! `marker.*`: ground markers any resource draws, on this player's game only.
//!
//! A script asks with `marker.set(id, {...})` as often as it likes, even every
//! frame. What it asked for is kept here, per resource ([`Wanted`]); the game's
//! own marker objects ([`Markers`]) follow it once a frame: one is made when
//! the player comes near, taken down when they go far or a map or menu is up,
//! and never made again for a marker whose values did not change.

use std::collections::BTreeMap;

use larp_mod_api::Mod;

use crate::script_markers as sm;

/// Most markers one resource keeps, and all resources together.
pub(crate) const PER_RESOURCE: usize = 32;
pub(crate) const IN_ALL: usize = 128;
/// The longest text id, in bytes.
pub(crate) const ID_LEN: usize = 32;
/// How far from the origin on any axis a marker may be, and its size range.
const FAR: f32 = 100_000.0;
const SCALE: std::ops::RangeInclusive<f32> = 0.1..=10.0;

/// A marker is made once the player is within `SHOW_WITHIN` metres and taken
/// down past `KEEP_WITHIN`: the gap keeps one on the edge from flickering.
const SHOW_WITHIN: f32 = 75.0;
const KEEP_WITHIN: f32 = 90.0;
/// The game's own markers alive at once, and requests per frame.
const LIVE_AT_MOST: usize = 16;
const MAKE_PER_FRAME: usize = 4;
/// Frames a changed marker may stand at its old values before it is
/// replaced ahead of new markers: a pending replacement is always served.
const STALE_AFTER: u32 = 8;
/// A marker nearer than the farthest one alive by this many metres takes its
/// place when all are in use.
const SWAP_GAIN: f32 = 5.0;
/// Frames to wait after the game refuses a marker before asking again.
const REFUSED_WAIT: u32 = 60;

/// A script's name for a marker: unique within its resource.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Id {
    Name(Box<str>),
    Num(i64),
}

/// An id as the script gave it, to match without making a copy.
#[derive(Clone, Copy, Debug)]
pub(crate) enum IdRef<'a> {
    Name(&'a str),
    Num(i64),
}

impl Id {
    pub(crate) fn by_ref(&self) -> IdRef<'_> {
        match self {
            Id::Name(s) => IdRef::Name(s),
            Id::Num(n) => IdRef::Num(*n),
        }
    }
}

impl IdRef<'_> {
    fn is(self, id: &Id) -> bool {
        match (self, id) {
            (IdRef::Name(a), Id::Name(b)) => a == &**b,
            (IdRef::Num(a), Id::Num(b)) => a == *b,
            _ => false,
        }
    }
    fn own(self) -> Id {
        match self {
            IdRef::Name(s) => Id::Name(s.into()),
            IdRef::Num(n) => Id::Num(n),
        }
    }
}

/// The shapes the game's marker list has that a script can ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shape {
    Cylinder,
    Chevron,
    PinkCylinder,
}

impl Shape {
    pub(crate) fn parse(s: &str) -> Option<Shape> {
        match s {
            "cylinder" => Some(Shape::Cylinder),
            "chevron" => Some(Shape::Chevron),
            "pink_cylinder" => Some(Shape::PinkCylinder),
            _ => None,
        }
    }
    fn model(self) -> u32 {
        match self {
            Shape::Cylinder => sm::MODEL_CYLINDER,
            Shape::Chevron => sm::MODEL_CHEVRON,
            Shape::PinkCylinder => sm::MODEL_CYLINDER_PINK,
        }
    }
}

/// The colours checked in the game, by the title's own names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Colour {
    Red,
    Blue,
    Green,
    Yellow,
    White,
    Named(u32),
}

impl Colour {
    pub(crate) fn parse(s: &str) -> Option<Colour> {
        match s {
            "red" => Some(Colour::Red),
            "blue" => Some(Colour::Blue),
            "green" => Some(Colour::Green),
            "yellow" => Some(Colour::Yellow),
            "white" => Some(Colour::White),
            s if !s.is_empty() && s.len() <= 64
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') =>
            {
                let n = s.to_ascii_lowercase();
                Some(Colour::Named(if n.starts_with("color_") {
                    sm::joaat(&n)
                } else {
                    sm::joaat(&format!("color_{n}"))
                }))
            }
            _ => None,
        }
    }
    fn hash(self) -> u32 {
        sm::joaat(match self {
            Colour::Red => "color_red",
            Colour::Blue => "color_blue",
            Colour::Green => "color_green",
            Colour::Yellow => "color_yellow",
            Colour::White => "color_white",
            Colour::Named(id) => return id,
        })
    }
}

/// What a script asked for. Compared as a whole: the same values again is no
/// change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Spec {
    pub at: [f32; 3],
    pub shape: Shape,
    pub colour: Colour,
    pub scale: f32,
    pub rotation: [f32; 3],
    pub alpha: f32,
}

impl Spec {
    /// A spec from a script's numbers, or why it is refused.
    pub(crate) fn new(
        at: [f64; 3],
        shape: Shape,
        colour: Colour,
        scale: f64,
    ) -> Result<Spec, String> {
        let [x, y, z] = at;
        if ![x, y, z]
            .iter()
            .all(|v| v.is_finite() && v.abs() <= f64::from(FAR))
        {
            return Err(format!(
                "marker.set: x, y and z are numbers within {FAR} of the origin"
            ));
        }
        if !scale.is_finite() || !SCALE.contains(&(scale as f32)) {
            return Err(format!(
                "marker.set: scale is a number from {} to {}",
                SCALE.start(),
                SCALE.end()
            ));
        }
        Ok(Spec {
            at: [x as f32, y as f32, z as f32],
            shape,
            colour,
            scale: scale as f32,
            rotation: [0.0; 3],
            alpha: 1.0,
        })
    }

    pub(crate) fn styling(mut self, rotation: [f64; 3], alpha: f64) -> Result<Self, String> {
        if !rotation.iter().all(|a| a.is_finite()) || !(0.0..=1.0).contains(&alpha) {
            return Err("marker.set: rotation must be finite degrees and alpha between 0 and 1".into());
        }
        self.rotation = rotation.map(|a| a.rem_euclid(360.0) as f32);
        self.alpha = alpha as f32;
        Ok(self)
    }

    /// The game's marker object for this spec.
    fn desc(&self) -> sm::Desc {
        let at = larp_mod_api::Vector3::new(self.at[0], self.at[1], self.at[2]);
        let mut d = sm::model_desc(self.shape.model(), at, self.rotation);
        if self.shape != Shape::PinkCylinder || self.colour != Colour::Red {
            d.uint(0x28, self.colour.hash());
        }
        d.float(0x58, self.alpha);
        d.vec4(0x48, [self.scale, self.scale, self.scale, 1.0]);
        d
    }
}

/// A whole-number id from a script's number: no fraction, within what a
/// double holds exactly.
pub(crate) fn whole(n: f64) -> Option<i64> {
    const EXACT: f64 = 9_007_199_254_740_992.0;
    (n.is_finite() && n.fract() == 0.0 && n.abs() <= EXACT).then_some(n as i64)
}

/// What every resource asked for, by resource name, in the order each gave it.
#[derive(Default)]
pub(crate) struct Wanted {
    by_owner: BTreeMap<String, Vec<(Id, Spec)>>,
    total: usize,
}

/// What `set` did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Set {
    /// The same values were already there: nothing changed, nothing was made.
    Same,
    Added,
    Changed,
}

impl Wanted {
    /// Keeps `spec` for `owner`'s `id`. The same values again make no copy and
    /// change nothing; a new id past a limit is refused.
    pub(crate) fn set(&mut self, owner: &str, id: IdRef, spec: Spec) -> Result<Set, String> {
        if let Some(list) = self.by_owner.get_mut(owner) {
            if let Some((_, have)) = list.iter_mut().find(|(i, _)| id.is(i)) {
                if *have == spec {
                    return Ok(Set::Same);
                }
                *have = spec;
                return Ok(Set::Changed);
            }
            if list.len() >= PER_RESOURCE {
                return Err(format!(
                    "marker.set: at most {PER_RESOURCE} markers per resource"
                ));
            }
        }
        if self.total >= IN_ALL {
            return Err(format!("marker.set: at most {IN_ALL} markers in all"));
        }
        self.by_owner
            .entry(owner.to_owned())
            .or_default()
            .push((id.own(), spec));
        self.total += 1;
        Ok(Set::Added)
    }

    /// Takes `owner`'s `id` off. True if it was there.
    pub(crate) fn clear(&mut self, owner: &str, id: IdRef) -> bool {
        let Some(list) = self.by_owner.get_mut(owner) else {
            return false;
        };
        let Some(at) = list.iter().position(|(i, _)| id.is(i)) else {
            return false;
        };
        list.remove(at);
        self.total -= 1;
        if list.is_empty() {
            self.by_owner.remove(owner);
        }
        true
    }

    /// Takes all of `owner`'s off (it stopped or failed to start).
    pub(crate) fn release(&mut self, owner: &str) {
        if let Some(list) = self.by_owner.remove(owner) {
            self.total -= list.len();
        }
    }

    /// Takes everything off (leaving a server, sixm unloading).
    pub(crate) fn release_all(&mut self) {
        self.by_owner.clear();
        self.total = 0;
    }

    pub(crate) fn len(&self) -> usize {
        self.total
    }

    pub(crate) fn count(&self, owner: &str) -> usize {
        self.by_owner.get(owner).map_or(0, Vec::len)
    }

    /// What `owner` has kept under `id`.
    #[cfg(test)]
    pub(crate) fn spec(&self, owner: &str, id: IdRef) -> Option<&Spec> {
        self.by_owner
            .get(owner)?
            .iter()
            .find(|(i, _)| id.is(i))
            .map(|(_, s)| s)
    }

    fn find(&self, owner: &str, id: &Id) -> Option<&Spec> {
        self.by_owner
            .get(owner)?
            .iter()
            .find(|(i, _)| i == id)
            .map(|(_, s)| s)
    }

    fn all(&self) -> impl Iterator<Item = (&str, &Id, &Spec)> {
        self.by_owner
            .iter()
            .flat_map(|(o, l)| l.iter().map(move |(i, s)| (o.as_str(), i, s)))
    }
}

/// The game's side: one marker object made and taken down at a time.
pub(crate) trait Backend {
    fn make(&mut self, spec: &Spec) -> Option<i32>;
    fn remove(&mut self, handle: i32);
}

struct Native<'a>(&'a Mod);

impl Backend for Native<'_> {
    fn make(&mut self, spec: &Spec) -> Option<i32> {
        sm::create(self.0, &spec.desc())
    }
    fn remove(&mut self, handle: i32) {
        sm::remove(self.0, handle);
    }
}

struct Live {
    owner: String,
    id: Id,
    spec: Spec,
    handle: i32,
    /// Frames this marker has stood with values its resource has since
    /// changed, waiting for its replacement to be made.
    waited: u32,
    /// How many times it was replaced: among those waiting as long, the
    /// least served goes first, so markers that change every frame take turns.
    served: u32,
}

/// The game's markers made for [`Wanted`].
#[derive(Default)]
pub(crate) struct Markers {
    live: Vec<Live>,
    /// Markers wanted and not alive as wanted, the frame's scratch:
    /// (class: 0 a replacement waiting `STALE_AFTER` frames, 1 a new
    /// marker, 2 another replacement; markers its resource holds (new ones
    /// only), frames waited, times served, distance², index in `wanted.all()`).
    near: Vec<(u8, usize, u32, u32, f32, usize)>,
    /// Backoff by resource, id and unchanged spec; bounded by Wanted.
    retry: Vec<(String, Id, Spec, u32)>,
    refused: u32,
}

fn d2(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.into_iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum()
}

impl Markers {
    /// How many of the game's markers are alive.
    pub(crate) fn alive(&self) -> usize {
        self.live.len()
    }

    /// Once a frame: the game's markers brought in line with `wanted`. With
    /// `hidden` (a map or menu is up) none stand. `player` is where the
    /// player is, None while it is not known: no marker is made then, and
    /// none is taken down for distance.
    pub(crate) fn tick(
        &mut self,
        wanted: &Wanted,
        player: Option<[f32; 3]>,
        hidden: bool,
        engine: &mut impl Backend,
    ) {
        self.retry.retain_mut(|(owner, id, spec, wait)| {
            *wait = wait.saturating_sub(1);
            *wait > 0 && wanted.find(owner, id) == Some(spec)
        });
        if self.live.is_empty() && (hidden || wanted.len() == 0) {
            return;
        }
        let keep2 = KEEP_WITHIN * KEEP_WITHIN;
        // A marker whose values changed stands where it was until its
        // replacement is made: taking it down first would leave a gap each
        // time the frame's makes are all taken.
        self.live.retain_mut(|l| {
            let now = wanted.find(&l.owner, &l.id);
            let kept = !hidden && now.is_some() && player.is_none_or(|p| d2(p, l.spec.at) <= keep2);
            if !kept {
                engine.remove(l.handle);
            } else if now != Some(&l.spec) {
                l.waited = l.waited.saturating_add(1);
            }
            kept
        });
        let (Some(player), false) = (player, hidden) else {
            return;
        };
        let show2 = SHOW_WITHIN * SHOW_WITHIN;
        self.near.clear();
        for (o, (owner, id, spec)) in wanted.all().enumerate() {
            let d = d2(player, spec.at);
            let live = self.live.iter().position(|l| l.owner == owner && l.id == *id);
            if live.is_some_and(|i| self.live[i].spec == *spec)
                || self.retry.iter().any(|(o, i, ..)| o == owner && i == id)
            {
                continue;
            }
            if d <= show2 || live.is_some() {
                let (class, held, waited, served) = match live {
                    // A replacement's turn goes by its wait alone, whatever
                    // its resource holds: no pack can keep another's stale.
                    Some(i) => {
                        let l = &self.live[i];
                        (if l.waited >= STALE_AFTER { 0 } else { 2 }, 0, l.waited, l.served)
                    }
                    None => (1, self.live.iter().filter(|l| l.owner == owner).count(), 0, 0),
                };
                self.near.push((class, held, waited, served, d, o));
            }
        }
        // Replacements waiting long first, then new markers (nothing shows
        // for them yet), fewest held first, then other replacements; among
        // replacements the longest waiting and least served first; nearest
        // breaks ties.
        self.near.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then(a.1.cmp(&b.1))
                .then(b.2.cmp(&a.2))
                .then(a.3.cmp(&b.3))
                .then(a.4.total_cmp(&b.4))
        });
        let mut made = 0;
        for k in 0..self.near.len() {
            if made == MAKE_PER_FRAME {
                break;
            }
            let (class, _, _, _, d, o) = self.near[k];
            let replacing = class != 1;
            let Some((owner, id, spec)) = wanted.all().nth(o) else {
                break;
            };
            if replacing {
                // Looked up now: a marker made or taken down above moves others.
                let Some(i) = self.live.iter().position(|l| l.owner == owner && l.id == *id) else {
                    continue;
                };
                // Made first, then the old one taken down: never a gap.
                made += 1;
                match engine.make(spec) {
                    Some(handle) => {
                        let l = &mut self.live[i];
                        engine.remove(l.handle);
                        l.spec = *spec;
                        l.handle = handle;
                        l.waited = 0;
                        l.served = l.served.saturating_add(1);
                    }
                    None => {
                        // The old one still stands: kept, and the change is
                        // tried again after the usual wait, in the same budget.
                        self.refused = self.refused.saturating_add(1);
                        self.retry.push((owner.to_owned(), id.clone(), *spec, REFUSED_WAIT));
                    }
                }
                continue;
            }
            if self.live.len() >= LIVE_AT_MOST {
                let held = self.live.iter().filter(|l| l.owner == owner).count();
                // Prefer a share for a new/underserved resource, without
                // moving the nearest quota between equally served owners.
                let crowded = (0..self.live.len()).filter_map(|i| {
                    let l = &self.live[i];
                    let others = self.live.iter().filter(|other| other.owner == l.owner).count();
                    (others > held + 1).then_some((i, others, d2(player, l.spec.at)))
                }).max_by(|a, b| a.1.cmp(&b.1).then(a.2.total_cmp(&b.2)));
                let replace = crowded.map(|(i, ..)| i).or_else(|| {
                    // Nearest with hysteresis within this owner's share.
                    // If there are more owners than live slots, the
                    // genuinely nearer unrepresented owner can replace one.
                    self.live.iter().enumerate()
                        .filter(|(_, l)| l.owner == owner || held == 0)
                        .filter(|(_, l)| d.sqrt() + SWAP_GAIN <= d2(player, l.spec.at).sqrt())
                        .max_by(|(_, a), (_, b)| d2(player, a.spec.at).total_cmp(&d2(player, b.spec.at)))
                        .map(|(i, _)| i)
                });
                let Some(replace) = replace else { continue };
                engine.remove(self.live.swap_remove(replace).handle);
            }
            // Failed native requests count towards the same frame budget.
            made += 1;
            match engine.make(spec) {
                Some(handle) => {
                    self.live.push(Live {
                        owner: owner.to_owned(),
                        id: id.clone(),
                        spec: *spec,
                        handle,
                        waited: 0,
                        served: 0,
                    });
                }
                None => {
                    self.refused = self.refused.saturating_add(1);
                    self.retry.push((owner.to_owned(), id.clone(), *spec, REFUSED_WAIT));
                }
            }
        }
    }

    /// Takes every marker down (leaving a server, sixm unloading).
    pub(crate) fn clear(&mut self, m: &Mod) {
        self.drop_all(&mut Native(m));
    }

    fn drop_all(&mut self, engine: &mut impl Backend) {
        for l in self.live.drain(..) {
            engine.remove(l.handle);
        }
        self.retry.clear();
    }

    /// Frame step on the real game.
    pub(crate) fn step(&mut self, m: &Mod, wanted: &Wanted) {
        if self.live.is_empty() && wanted.len() == 0 {
            return;
        }
        let player = larp_mod_api::game::player_ped(m)
            .and_then(|p| larp_mod_api::game::coords(m, p))
            .map(|v| [v.x, v.y, v.z]);
        self.tick(
            wanted,
            player,
            crate::map_visibility::open(),
            &mut Native(m),
        );
    }

    pub(crate) fn report(&self, m: &Mod, wanted: &Wanted) -> String {
        format!(
            "Script markers: natives {} | wanted {} | alive {} | refused {}",
            if sm::supported(m) { "ready" } else { "missing" },
            wanted.len(),
            self.live.len(),
            self.refused
        )
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    /// Counts this thread's heap allocations while [`allocations`] runs.
    struct Counting;

    thread_local! {
        static COUNT: Cell<Option<usize>> = const { Cell::new(None) };
    }

    fn bump() {
        let _ = COUNT.try_with(|c| {
            if let Some(n) = c.get() {
                c.set(Some(n + 1));
            }
        });
    }

    // SAFETY: every call goes straight to the system allocator.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            bump();
            unsafe { System.alloc(l) }
        }
        unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
            bump();
            unsafe { System.alloc_zeroed(l) }
        }
        unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
            bump();
            unsafe { System.realloc(p, l, new) }
        }
        unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
            unsafe { System.dealloc(p, l) }
        }
    }

    #[global_allocator]
    static ALLOCATOR: Counting = Counting;

    /// Runs `f`; how many times it asked the heap for memory on this thread.
    pub(crate) fn allocations(f: impl FnOnce()) -> usize {
        COUNT.with(|c| c.set(Some(0)));
        f();
        COUNT.with(|c| c.replace(None)).unwrap_or(0)
    }

    /// A game that counts what it was asked and can refuse.
    #[derive(Default)]
    struct Game {
        next: i32,
        made: u32,
        removed: Vec<i32>,
        refuse: bool,
        refuse_chevron: bool,
    }

    impl Backend for Game {
        fn make(&mut self, spec: &Spec) -> Option<i32> {
            if self.refuse || (self.refuse_chevron && spec.shape == Shape::Chevron) {
                return None;
            }
            self.made += 1;
            self.next += 1;
            Some(self.next)
        }
        fn remove(&mut self, handle: i32) {
            self.removed.push(handle);
        }
    }

    fn spec(x: f32) -> Spec {
        Spec {
            at: [x, 0.0, 0.0],
            shape: Shape::Cylinder,
            colour: Colour::Red,
            scale: 1.0,
            rotation: [0.0; 3],
            alpha: 1.0,
        }
    }

    const HERE: Option<[f32; 3]> = Some([0.0; 3]);

    fn name(s: &str) -> IdRef<'_> {
        IdRef::Name(s)
    }

    #[test]
    fn the_numbers_the_reference_row_states() {
        assert_eq!((PER_RESOURCE, IN_ALL, ID_LEN), (32, 128, 32));
        assert_eq!((LIVE_AT_MOST, MAKE_PER_FRAME), (16, 4));
    }

    #[test]
    fn a_marker_is_made_within_75_metres_and_kept_to_90() {
        let (mut w, mut m, mut g) = (Wanted::default(), Markers::default(), Game::default());
        w.set("a", name("door"), spec(0.0)).unwrap();
        m.tick(&w, Some([76.0, 0.0, 0.0]), false, &mut g);
        assert_eq!(m.alive(), 0);
        m.tick(&w, Some([74.0, 0.0, 0.0]), false, &mut g);
        assert_eq!(m.alive(), 1);
        m.tick(&w, Some([89.0, 0.0, 0.0]), false, &mut g);
        assert_eq!(m.alive(), 1);
        m.tick(&w, Some([91.0, 0.0, 0.0]), false, &mut g);
        assert_eq!(m.alive(), 0);
    }

    #[test]
    fn a_place_is_taken_to_100000_metres_and_not_past() {
        let at = |v: f64| Spec::new([v, -v, v], Shape::Cylinder, Colour::Red, 1.0);
        assert!(at(100_000.0).is_ok());
        assert!(at(100_001.0).is_err());
    }

    #[test]
    fn the_same_values_again_change_nothing_and_a_new_value_does() {
        let mut w = Wanted::default();
        assert_eq!(w.set("shop", name("door"), spec(1.0)), Ok(Set::Added));
        for _ in 0..1000 {
            assert_eq!(w.set("shop", name("door"), spec(1.0)), Ok(Set::Same));
        }
        assert_eq!(w.len(), 1);
        assert_eq!(w.set("shop", name("door"), spec(2.0)), Ok(Set::Changed));
        let mut other = spec(2.0);
        other.colour = Colour::Blue;
        assert_eq!(w.set("shop", name("door"), other), Ok(Set::Changed));
        other.scale = 2.0;
        assert_eq!(w.set("shop", name("door"), other), Ok(Set::Changed));
        other.shape = Shape::Chevron;
        assert_eq!(w.set("shop", name("door"), other), Ok(Set::Changed));
        assert_eq!(w.len(), 1);
    }

    #[test]
    fn the_same_values_again_make_no_allocation() {
        let (mut w, mut m, mut g) = (Wanted::default(), Markers::default(), Game::default());
        w.set("shop", name("door"), spec(5.0)).unwrap();
        w.set("shop", IdRef::Num(7), spec(5.0)).unwrap();
        m.tick(&w, HERE, false, &mut g);
        let n = allocations(|| {
            for _ in 0..1000 {
                assert_eq!(w.set("shop", name("door"), spec(5.0)), Ok(Set::Same));
                assert_eq!(w.set("shop", IdRef::Num(7), spec(5.0)), Ok(Set::Same));
                m.tick(&w, HERE, false, &mut g);
            }
        });
        assert_eq!((n, g.made), (0, 2), "no allocation, no game call");
    }

    #[test]
    fn the_same_values_every_frame_make_one_game_marker_and_no_more_calls() {
        let (mut w, mut m, mut g) = (Wanted::default(), Markers::default(), Game::default());
        for _ in 0..500 {
            w.set("shop", name("door"), spec(5.0)).unwrap();
            m.tick(&w, HERE, false, &mut g);
        }
        assert_eq!((g.made, g.removed.len(), m.alive()), (1, 0, 1));
    }

    #[test]
    fn a_text_id_and_a_number_are_different_ids_and_resources_do_not_share() {
        let mut w = Wanted::default();
        w.set("a", name("1"), spec(1.0)).unwrap();
        w.set("a", IdRef::Num(1), spec(2.0)).unwrap();
        w.set("b", name("1"), spec(3.0)).unwrap();
        assert_eq!((w.len(), w.count("a"), w.count("b")), (3, 2, 1));
        assert!(w.clear("a", IdRef::Num(1)));
        assert!(!w.clear("a", IdRef::Num(1)), "already gone");
        assert_eq!((w.count("a"), w.count("b")), (1, 1));
    }

    #[test]
    fn whole_numbers_are_ids_and_fractions_are_not() {
        assert_eq!(whole(7.0), Some(7));
        assert_eq!(whole(-3.0), Some(-3));
        assert_eq!(whole(0.5), None);
        assert_eq!(whole(f64::NAN), None);
        assert_eq!(whole(f64::INFINITY), None);
        assert_eq!(whole(1e300), None);
    }

    #[test]
    fn thirty_two_per_resource_and_a_hundred_and_twenty_eight_in_all() {
        let mut w = Wanted::default();
        for i in 0..PER_RESOURCE as i64 {
            w.set("a", IdRef::Num(i), spec(1.0)).unwrap();
        }
        let e = w.set("a", IdRef::Num(99), spec(1.0)).unwrap_err();
        assert!(e.contains("32 markers per resource"), "{e}");
        // One already there can still change at the limit.
        assert_eq!(w.set("a", IdRef::Num(0), spec(9.0)), Ok(Set::Changed));
        // Another resource still has its own 32, up to 128 together.
        for r in ["b", "c", "d"] {
            for i in 0..PER_RESOURCE as i64 {
                w.set(r, IdRef::Num(i), spec(1.0)).unwrap();
            }
        }
        assert_eq!(w.len(), IN_ALL);
        let e = w.set("e", name("x"), spec(1.0)).unwrap_err();
        assert!(e.contains("128 markers in all"), "{e}");
        // Taking one off makes room.
        assert!(w.clear("b", IdRef::Num(0)));
        assert_eq!(w.set("e", name("x"), spec(1.0)), Ok(Set::Added));
    }

    #[test]
    fn a_refused_set_leaves_what_was_there() {
        let mut w = Wanted::default();
        w.set("a", name("door"), spec(1.0)).unwrap();
        for i in 1..PER_RESOURCE as i64 {
            w.set("a", IdRef::Num(i), spec(1.0)).unwrap();
        }
        assert!(w.set("a", name("extra"), spec(1.0)).is_err());
        assert_eq!(w.count("a"), PER_RESOURCE);
        assert_eq!(w.find("a", &Id::Name("door".into())), Some(&spec(1.0)));
    }

    #[test]
    fn a_stopped_resources_markers_come_down_and_the_others_stay() {
        let (mut w, mut m, mut g) = (Wanted::default(), Markers::default(), Game::default());
        w.set("a", name("door"), spec(1.0)).unwrap();
        w.set("b", name("door"), spec(2.0)).unwrap();
        m.tick(&w, HERE, false, &mut g);
        assert_eq!(m.alive(), 2);
        w.release("a");
        m.tick(&w, HERE, false, &mut g);
        assert_eq!((m.alive(), g.removed.len(), w.len()), (1, 1, 1));
        assert_eq!(m.live[0].owner, "b");
        w.release("b");
        m.tick(&w, HERE, false, &mut g);
        assert_eq!((m.alive(), g.removed.len(), w.len()), (0, 2, 0));
    }

    #[test]
    fn releasing_every_resource_and_the_markers_leaves_nothing_in_the_game() {
        let (mut w, mut m, mut g) = (Wanted::default(), Markers::default(), Game::default());
        for r in ["a", "b", "c"] {
            w.set(r, name("door"), spec(1.0)).unwrap();
        }
        m.tick(&w, HERE, false, &mut g);
        assert_eq!(m.alive(), 3);
        w.release_all();
        m.drop_all(&mut g);
        assert_eq!((m.alive(), w.len(), g.removed.len()), (0, 0, 3));
    }

    #[test]
    fn a_marker_goes_down_when_far_and_is_made_again_when_back() {
        let (mut w, mut m, mut g) = (Wanted::default(), Markers::default(), Game::default());
        w.set("a", name("door"), spec(10.0)).unwrap();
        m.tick(&w, HERE, false, &mut g);
        assert_eq!((g.made, m.alive()), (1, 1));
        // Between 75 and 90 metres it stays alive: no flicker on the edge.
        m.tick(&w, Some([-80.0, 0.0, 0.0]), false, &mut g);
        assert_eq!((g.made, m.alive()), (1, 1));
        // Past 90 it is taken down.
        m.tick(&w, Some([-100.0, 0.0, 0.0]), false, &mut g);
        assert_eq!((m.alive(), g.removed.len()), (0, 1));
        // And not made again until within 75.
        m.tick(&w, Some([-80.0, 0.0, 0.0]), false, &mut g);
        assert_eq!((g.made, m.alive()), (1, 0));
        m.tick(&w, Some([-60.0, 0.0, 0.0]), false, &mut g);
        assert_eq!((g.made, m.alive()), (2, 1));
        // It is still wanted all the while.
        assert_eq!(w.len(), 1);
    }

    #[test]
    fn a_changed_marker_is_made_again_and_the_old_one_taken_down() {
        let (mut w, mut m, mut g) = (Wanted::default(), Markers::default(), Game::default());
        w.set("a", name("door"), spec(1.0)).unwrap();
        m.tick(&w, HERE, false, &mut g);
        w.set("a", name("door"), spec(2.0)).unwrap();
        m.tick(&w, HERE, false, &mut g);
        assert_eq!((g.made, g.removed.clone(), m.alive()), (2, vec![1], 1));
        assert_eq!(m.live[0].spec, spec(2.0));
    }

    #[test]
    fn a_changing_marker_costs_the_game_one_marker_a_frame_and_leaks_none() {
        let (mut w, mut m, mut g) = (Wanted::default(), Markers::default(), Game::default());
        for i in 0..200 {
            w.set("a", name("moving"), spec(i as f32 * 0.01)).unwrap();
            m.tick(&w, HERE, false, &mut g);
        }
        assert_eq!((g.made, g.removed.len(), m.alive()), (200, 199, 1));
    }

    /// Packs of unequal size all moving every frame, with new markers
    /// asked for as well: every changed marker is brought up to date within
    /// a bounded wait, whatever its resource holds.
    #[test]
    fn unequal_packs_all_get_their_replacements() {
        let (mut w, mut m, mut g) = (Wanted::default(), Markers::default(), Game::default());
        let packs = [("a", 2), ("b", 2), ("c", 8)];
        let set = |w: &mut Wanted, f: u32| {
            for (r, (owner, n)) in packs.iter().enumerate() {
                for i in 0..*n {
                    w.set(owner, IdRef::Num(i), spec(r as f32 * 20.0 + i as f32 + f as f32 * 0.01)).unwrap();
                }
            }
        };
        set(&mut w, 0);
        for _ in 0..4 {
            m.tick(&w, HERE, false, &mut g);
        }
        assert_eq!(m.alive(), 12);
        let mut last = std::collections::BTreeMap::<(String, String), u32>::new();
        let mut worst = 0;
        for f in 1..=60u32 {
            set(&mut w, f);
            // A small pack keeps asking for new markers too.
            if f % 3 == 0 && f < 30 {
                w.set("a", IdRef::Num(100 + f as i64), spec(5.0)).unwrap();
            }
            let before: Vec<_> = m.live.iter().map(|l| (l.owner.clone(), format!("{:?}", l.id), l.handle)).collect();
            m.tick(&w, HERE, false, &mut g);
            for l in &m.live {
                let key = (l.owner.clone(), format!("{:?}", l.id));
                if !before.iter().any(|(o, i, h)| *o == key.0 && *i == key.1 && *h == l.handle) {
                    last.insert(key.clone(), f);
                }
                // Only the moving ones (the new ones don't change).
                if matches!(l.id, Id::Num(i) if i < 100) {
                    worst = worst.max(f - last.get(&key).copied().unwrap_or(0));
                }
            }
        }
        assert!(worst <= STALE_AFTER + 4, "every replacement is served within a bounded wait: {worst}");
        for i in 0..8 {
            assert!(last.contains_key(&("c".to_owned(), format!("{:?}", Id::Num(i)))), "c {i} was updated: {last:?}");
        }
    }

    /// The game refusing a changed marker's replacement (no room for one
    /// more, for a while) leaves the old one standing; it is replaced once
    /// the game makes room again.
    #[test]
    fn a_refused_replacement_leaves_the_old_marker_up() {
        let (mut w, mut m, mut g) = (Wanted::default(), Markers::default(), Game::default());
        w.set("a", name("door"), spec(1.0)).unwrap();
        m.tick(&w, HERE, false, &mut g);
        let first = m.live[0].handle;
        w.set("a", name("door"), spec(2.0)).unwrap();
        g.refuse = true;
        for _ in 0..REFUSED_WAIT * 2 {
            m.tick(&w, HERE, false, &mut g);
            assert_eq!((m.alive(), m.live[0].handle), (1, first), "the old one stands");
        }
        assert!(g.removed.is_empty());
        assert!(m.refused >= 2, "tried again: {}", m.refused);
        g.refuse = false;
        for _ in 0..=REFUSED_WAIT {
            m.tick(&w, HERE, false, &mut g);
        }
        assert_eq!((m.alive(), m.live[0].spec), (1, spec(2.0)));
        assert_eq!(g.removed, [first], "taken down once replaced");
    }

    /// Three resources move two markers each every frame: more changes than
    /// the game makes a frame. None ever goes missing (a changed one stands
    /// where it was until its replacement is made), each is brought up to
    /// date in turn, an invalid update changes nothing, and stopping one
    /// resource takes only its markers down.
    #[test]
    fn markers_moving_in_three_resources_never_go_missing() {
        let (mut w, mut m, mut g) = (Wanted::default(), Markers::default(), Game::default());
        let owners = ["a", "b", "c"];
        let set = |w: &mut Wanted, f: u32| {
            for (r, owner) in owners.iter().enumerate() {
                for i in 0..2 {
                    w.set(owner, IdRef::Num(i), spec(r as f32 * 10.0 + i as f32 + f as f32 * 0.01)).unwrap();
                }
            }
        };
        set(&mut w, 0);
        m.tick(&w, HERE, false, &mut g);
        m.tick(&w, HERE, false, &mut g);
        assert_eq!(m.alive(), 6);
        let mut updated = std::collections::BTreeMap::<(String, String), u32>::new();
        for f in 1..=30 {
            set(&mut w, f);
            let made = g.made;
            let before: Vec<_> = m.live.iter().map(|l| (l.owner.clone(), l.id.clone(), l.handle)).collect();
            m.tick(&w, HERE, false, &mut g);
            assert_eq!(m.alive(), 6, "frame {f}: none missing");
            assert!(g.made - made <= MAKE_PER_FRAME as u32, "frame {f}: within the game's makes");
            for l in &m.live {
                if !before.iter().any(|(o, i, h)| *o == l.owner && *i == l.id && *h == l.handle) {
                    *updated.entry((l.owner.clone(), format!("{:?}", l.id))).or_default() += 1;
                }
            }
        }
        assert_eq!(updated.len(), 6, "each brought up to date: {updated:?}");
        let (low, high) = (updated.values().min().unwrap(), updated.values().max().unwrap());
        assert!(high - low <= 2, "in turn: {updated:?}");
        assert_eq!(g.removed.len() as u32 + 6, g.made, "every old one taken down, none leaked");

        // An invalid update is refused before it is kept: the marker stays
        // as it was, and stands.
        let was = *w.find("a", &Id::Num(0)).unwrap();
        assert!(Spec::new([0.0, 0.0, 1e9], Shape::Cylinder, Colour::Red, 1.0).is_err());
        m.tick(&w, HERE, false, &mut g);
        assert_eq!(w.find("a", &Id::Num(0)), Some(&was));
        assert_eq!(m.alive(), 6);

        // One resource stops: its two go, the others stand.
        w.release("b");
        m.tick(&w, HERE, false, &mut g);
        assert_eq!(m.alive(), 4);
        assert!(m.live.iter().all(|l| l.owner != "b"));
    }

    #[test]
    fn markers_are_hidden_over_the_map_or_a_menu_and_back_after() {
        let (mut w, mut m, mut g) = (Wanted::default(), Markers::default(), Game::default());
        w.set("a", name("door"), spec(1.0)).unwrap();
        m.tick(&w, HERE, false, &mut g);
        m.tick(&w, HERE, true, &mut g);
        assert_eq!((m.alive(), g.removed.len()), (0, 1));
        for _ in 0..10 {
            m.tick(&w, HERE, true, &mut g);
        }
        assert_eq!(g.made, 1, "none made while hidden");
        m.tick(&w, HERE, false, &mut g);
        assert_eq!((g.made, m.alive()), (2, 1));
    }

    #[test]
    fn nothing_is_made_while_the_players_place_is_unknown() {
        let (mut w, mut m, mut g) = (Wanted::default(), Markers::default(), Game::default());
        w.set("a", name("door"), spec(1.0)).unwrap();
        m.tick(&w, None, false, &mut g);
        assert_eq!((g.made, m.alive()), (0, 0));
        m.tick(&w, HERE, false, &mut g);
        assert_eq!(m.alive(), 1);
        // Once alive, a lost position does not take it down.
        m.tick(&w, None, false, &mut g);
        assert_eq!((m.alive(), g.removed.len()), (1, 0));
    }

    #[test]
    fn only_the_nearest_sixteen_stand_and_a_clearly_nearer_one_takes_a_place() {
        let (mut w, mut m, mut g) = (Wanted::default(), Markers::default(), Game::default());
        for i in 0..40 {
            w.set("a", IdRef::Num(i), spec(10.0 + i as f32)).ok();
            w.set("b", IdRef::Num(i), spec(-10.0 - i as f32)).ok();
        }
        for _ in 0..20 {
            m.tick(&w, HERE, false, &mut g);
        }
        assert_eq!(m.alive(), LIVE_AT_MOST);
        let far = m
            .live
            .iter()
            .map(|l| l.spec.at[0].abs())
            .fold(0.0, f32::max);
        assert!(far <= 18.0, "the nearest: {far}");
        // A marker made right at the player pushes the farthest out.
        w.set("c", name("here"), spec(0.5)).unwrap();
        m.tick(&w, HERE, false, &mut g);
        assert_eq!(m.alive(), LIVE_AT_MOST);
        assert!(m.live.iter().any(|l| l.owner == "c"));
        // A resource far under its share takes another place, even a little farther out.
        let made = g.made;
        w.set("c", name("close"), spec(17.5)).unwrap();
        m.tick(&w, HERE, false, &mut g);
        assert_eq!(g.made, made + 1);
        assert_eq!(m.alive(), LIVE_AT_MOST);
        // One of a resource's own, only a metre nearer than its farthest, does not churn.
        let made = g.made;
        assert!(w.clear("a", IdRef::Num(31)), "a far one, never shown, makes room under the 32 limit");
        w.set("a", name("close"), spec(16.5)).unwrap();
        m.tick(&w, HERE, false, &mut g);
        assert_eq!(g.made, made);
    }

    #[test]
    fn at_most_four_are_made_in_a_frame() {
        let (mut w, mut m, mut g) = (Wanted::default(), Markers::default(), Game::default());
        for i in 0..10 {
            w.set("a", IdRef::Num(i), spec(1.0 + i as f32)).unwrap();
        }
        m.tick(&w, HERE, false, &mut g);
        assert_eq!(g.made, MAKE_PER_FRAME as u32);
        m.tick(&w, HERE, false, &mut g);
        m.tick(&w, HERE, false, &mut g);
        assert_eq!((g.made, m.alive()), (10, 10));
    }

    #[test]
    fn a_marker_the_game_refuses_is_asked_for_again_after_a_wait_not_every_frame() {
        let (mut w, mut m, mut g) = (Wanted::default(), Markers::default(), Game::default());
        w.set("a", name("door"), spec(1.0)).unwrap();
        g.refuse = true;
        m.tick(&w, HERE, false, &mut g);
        assert_eq!((m.refused, m.alive()), (1, 0));
        for _ in 0..(REFUSED_WAIT - 1) {
            m.tick(&w, HERE, false, &mut g);
        }
        assert_eq!(m.refused, 1, "no new try while waiting");
        g.refuse = false;
        m.tick(&w, HERE, false, &mut g);
        assert_eq!((g.made, m.alive()), (1, 1));
    }

    #[test]
    fn an_idle_frame_with_nothing_wanted_and_nothing_alive_does_no_work() {
        let (w, mut m, mut g) = (Wanted::default(), Markers::default(), Game::default());
        m.tick(&w, HERE, false, &mut g);
        assert_eq!((g.made, g.removed.len(), m.near.capacity()), (0, 0, 0));
    }

    #[test]
    fn a_refused_chevron_does_not_hold_up_other_resources() {
        let (mut w, mut m, mut g) = (Wanted::default(), Markers::default(), Game::default());
        let mut refused = spec(0.0);
        refused.shape = Shape::Chevron;
        w.set("a", name("refused"), refused).unwrap();
        w.set("b", name("cylinder"), spec(1.0)).unwrap();
        g.refuse_chevron = true;
        m.tick(&w, HERE, false, &mut g);
        assert_eq!((m.refused, m.alive()), (1, 1));
        assert_eq!(m.live[0].owner, "b");
        m.tick(&w, HERE, false, &mut g);
        assert_eq!((m.refused, m.alive()), (1, 1));
    }

    #[test]
    fn a_full_nearby_resource_makes_room_for_a_second() {
        let (mut w, mut m, mut g) = (Wanted::default(), Markers::default(), Game::default());
        for i in 0..16 {
            w.set("a", IdRef::Num(i), spec(i as f32)).unwrap();
        }
        for _ in 0..4 {
            m.tick(&w, HERE, false, &mut g);
        }
        assert_eq!(m.alive(), 16);
        w.set("b", name("one"), spec(50.0)).unwrap();
        m.tick(&w, HERE, false, &mut g);
        assert_eq!(m.alive(), 16);
        assert!(m.live.iter().any(|l| l.owner == "b"));
    }

    #[test]
    fn a_spec_refuses_what_is_not_a_place_or_a_size() {
        let ok = |at, scale| Spec::new(at, Shape::Cylinder, Colour::Red, scale);
        assert!(ok([1.0, 2.0, 3.0], 1.0).is_ok());
        assert!(ok([f64::NAN, 0.0, 0.0], 1.0).is_err());
        assert!(ok([0.0, f64::INFINITY, 0.0], 1.0).is_err());
        assert!(ok([0.0, 0.0, 1e9], 1.0).is_err());
        assert!(ok([0.0; 3], 0.0).is_err());
        assert!(ok([0.0; 3], 11.0).is_err());
        assert!(ok([0.0; 3], f64::NAN).is_err());
    }

    #[test]
    fn the_games_marker_gets_the_shape_the_colour_the_size_and_the_place() {
        let s = Spec {
            at: [1.0, 2.0, 3.0],
            shape: Shape::Chevron,
            colour: Colour::Blue,
            scale: 2.5,
            rotation: [1.0, 2.0, 3.0],
            alpha: 0.4,
        };
        let d = s.desc();
        let f = |at: usize| f32::from_le_bytes(d.bytes()[at..at + 4].try_into().unwrap());
        let u = |at: usize| u32::from_le_bytes(d.bytes()[at..at + 4].try_into().unwrap());
        assert_eq!(u(0x08), sm::MODEL_CHEVRON);
        assert_eq!((f(0x18), f(0x1C), f(0x20)), (1.0, 2.0, 3.0));
        assert_eq!(u(0x28), sm::joaat("color_blue"));
        assert_eq!((f(0x38), f(0x3C), f(0x40), f(0x58)), (1.0, 2.0, 3.0, 0.4));
        assert_eq!((f(0x48), f(0x4C), f(0x50), f(0x54)), (2.5, 2.5, 2.5, 1.0));
        let c = Spec {
            shape: Shape::Cylinder,
            colour: Colour::White,
            ..s
        }
        .desc();
        assert_eq!(
            u32::from_le_bytes(c.bytes()[8..12].try_into().unwrap()),
            sm::MODEL_CYLINDER
        );
    }

    #[test]
    fn the_names_a_script_may_use_are_the_ones_checked() {
        for (n, c) in [
            ("red", Colour::Red),
            ("blue", Colour::Blue),
            ("green", Colour::Green),
            ("yellow", Colour::Yellow),
            ("white", Colour::White),
        ] {
            assert_eq!(Colour::parse(n), Some(c));
            assert_eq!(c.hash(), sm::joaat(&format!("color_{n}")));
        }
        assert_eq!(Colour::parse("orange").map(Colour::hash), Some(sm::joaat("color_orange")));
        assert_eq!(Colour::parse("not orange"), None);
        assert_eq!(Colour::parse("Red").map(Colour::hash), Some(Colour::Red.hash()));
        assert_eq!(Shape::parse("cylinder"), Some(Shape::Cylinder));
        assert_eq!(Shape::parse("chevron"), Some(Shape::Chevron));
        assert_eq!(Shape::parse("ring"), None);
    }
}
