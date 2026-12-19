//! Looks made to measure for the people a script places (`peds.place` with
//! `pieces`): what the game needs before such a ped can be made, and what has
//! to stay for as long as one is there.
//!
//! - A look's pieces are only found while the catalogue of its model is
//!   loaded, and a ped made to measure keeps no more of it than what it wears.
//!   So an ordinary ped of the model, hidden and held, stands by while looks of
//!   that model are asked for ([`Helper`]).
//! - The game reads a look again after its ped is made, and has room for some
//!   125 of them: each is given back once its ped is gone.
//! - CREATE_PED makes nobody at once: it puts a request in the game's line,
//!   and the ped comes a frame or more later. The box it gives back reads the
//!   same while the request waits and once the ped is made. But a ped says
//!   which look it was made from ([`crate::outfit::made_from`]), and no two
//!   looks there are have the same name: so it is known for certain whose a
//!   ped is, however late it comes and wherever it stands. And the game counts
//!   the requests in its line ([`crate::pool::people_line`]): once it has
//!   none, ours was answered, so a look nobody wears by [`LOOK_KEPT`] after
//!   that, in a scan where every ped that could be wearing it was read, had
//!   its request answered with nobody ([`Shop::settle`]). A ped that can't be
//!   read holds back only the looks it could be wearing ([`Unread`]).
//! - A look is given back when every ped asked for in it has come and is
//!   gone, or was answered with nobody. Until then it is kept, and the same
//!   person asked for again is made from it ([`Shop::again`]): trying again
//!   takes no more of the game's room. Looks still waiting are bounded too,
//!   [`MOST_OPEN_HERE`] on a spot, [`MOST_GIVEN_UP_OF_ONE`] of one model and
//!   [`MOST_GIVEN_UP`] in all for those whose ped never came (so they can
//!   never take the room of people who are here, and one model's can't stop
//!   the others), and
//!   [`MOST_LOOKS`] in all; past that new ones are refused. With the game's
//!   line read, those bounds are not reached: they hold for a build where it
//!   can't be read.
//! - One that comes late is taken away, again and again if need be, and its
//!   look is held until the game says it is gone ([`Shop::retire`]).
//! - That holds over an update too: FasterMP unloads without knowing that its
//!   people are gone, and one it asked for may come after it. So no look is
//!   given back then: they are left to the FasterMP loaded next, with the
//!   tries left to take away those that came late ([`adopt`]). What an older
//!   FasterMP left is read too, and one this FasterMP can't read is kept for
//!   the next, never dropped unread.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use larp_mod_api::{Args, Guid, Mod, Vector3, game, natives as n};

use crate::outfit::made::{self, Made};
use crate::world;

/// Pieces and their states, as a script asked for them.
type Pieces = Vec<(u32, u32)>;

/// The most looks remembered beside those in use: more than people can be
/// asked for at once.
const MOST_ORDERS: usize = 128;
/// How long a piece may be missing with the helper there: a catalogue comes a
/// moment after the ped it belongs to.
const CATALOGUE_WAIT: Duration = Duration::from_secs(3);
/// How long a helper is looked for, and how long one stays with no look asked.
const FIND_FOR: Duration = Duration::from_secs(6);
const IDLE: Duration = Duration::from_secs(30);
/// How far from where it was asked for a new ped is taken to be the helper.
const FOUND_WITHIN: f32 = 2.5;
/// How far over the player it is kept.
const ABOVE: f32 = 40.0;
/// How long a look outlives its ped.
const LOOK_KEPT: Duration = Duration::from_secs(10);
/// The most looks in all: the game has room for some 125. Past that, new
/// looks are refused until one goes back.
const MOST_LOOKS: usize = 120;
/// The most looks whose ped was asked for and never came (given up on, or
/// came late and not gone yet), all spots together. Such a look holds one of
/// the game's room for nobody here until the game's line says its request was
/// answered ([`Shop::settle`]), so these are bounded, well under
/// [`MOST_LOOKS`]: the rest stays for people who are here.
///
/// They are counted by model: a model with [`MOST_GIVEN_UP_OF_ONE`] (4) of
/// them takes no new look, and each model counts for at most 4 of these 16.
/// So the looks of one model that can't settle (a ped of it can't be read,
/// [`Unread`]) refuse that model's new looks only; every model is refused
/// only once four models each hold 4. Nothing is given back for that: a look
/// whose ped may still come stays held. One model holds more than 4 only with
/// looks an earlier FasterMP left ([`adopt`]), which only go down: so at most
/// 16 counted plus 16 left, 32, are held, and 88 are left: room for all 64
/// people the game can have placed at once (`race_organizers::MOST`), the one
/// in flight, and 23 looks kept [`LOOK_KEPT`] after their people went. With the line read, a request given
/// up on is settled [`LOOK_KEPT`] after the line is empty, and only one is
/// given up on at a time, after a wait: so about 10 are held at most even if
/// every request is lost, one a second
/// (`a_lost_request_is_settled_so_the_bound_is_never_reached`). 16 is reached
/// only where the line can't be read and requests are lost. Past it, a new
/// person with `pieces` who would need another look is `failed` (the log says
/// why) until one of these comes or is gone; one asked for again in a look
/// still waiting is made from it.
const MOST_GIVEN_UP: usize = 16;
const MOST_GIVEN_UP_OF_ONE: usize = 4;
const _: () = assert!(MOST_GIVEN_UP_OF_ONE < MOST_GIVEN_UP);
const _: () = assert!(MOST_LOOKS - 2 * MOST_GIVEN_UP > crate::race_organizers::MOST + 1);
/// The most looks kept for one spot whose ped never came, and how near two
/// places are the same spot.
const MOST_OPEN_HERE: usize = 4;
const SAME_SPOT: f32 = 1.5;
/// How many times one that came late is asked to go, each after the game's
/// own wait between two deletes of the same ped.
const MOST_TRIES: u32 = 5;

struct Order {
    pieces: Pieces,
    used: Instant,
    failed: Option<Failed>,
}

/// Why a look can't be made, and the pieces the model doesn't have.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Failed {
    pub why: &'static str,
    pub unknown: Vec<u32>,
}

struct Helper {
    model: u64,
    used: Instant,
    state: HelperState,
}

enum HelperState {
    Asked {
        at: Vector3,
        before: HashSet<Guid>,
        since: Instant,
    },
    Here {
        ped: Guid,
        since: Instant,
    },
}

/// One that came late, being taken away: its look is held until the game says
/// it is gone.
#[derive(Debug, PartialEq)]
struct Retiring {
    ped: Guid,
    /// How many times it was asked to go, and when it may be asked again.
    tries: u32,
    next: Instant,
}

/// A look the game has for us, and the peds asked for in it.
#[derive(Debug, PartialEq)]
struct Look {
    made: Made,
    /// What it was made for: its order's key, the model and the last place.
    key: u64,
    model: u64,
    at: [f32; 3],
    /// How many peds asked for in it haven't come.
    open: u32,
    /// Those that came, and when each was last seen.
    peds: Vec<(Guid, Instant)>,
    /// When the game's line was first seen empty since it was last asked for
    /// ([`Shop::settle`]).
    drained: Option<Instant>,
}

#[derive(Default)]
struct Shop {
    orders: BTreeMap<u64, Order>,
    helpers: Vec<Helper>,
    looks: Vec<Look>,
    /// The number of the last request, and the name of its look while its ped
    /// is looked out for where it was asked for.
    requests: u64,
    asking: Option<[u32; 2]>,
    looked: Option<Instant>,
    /// [`Shop::counts`], as last logged.
    told: (usize, usize, usize),
    /// Those that came late and are not gone yet.
    retiring: Vec<Retiring>,
}

static SHOP: Mutex<Option<Shop>> = Mutex::new(None);

fn shop() -> MutexGuard<'static, Option<Shop>> {
    SHOP.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Works on the shop with its lock free: the game, and the other parts of
/// sixm asked whose a ped is, may ask [`is_helper`] meanwhile.
fn with_shop<T>(f: impl FnOnce(&mut Shop) -> T) -> T {
    let mut mine = shop().take().unwrap_or_default();
    let out = f(&mut mine);
    *shop() = Some(mine);
    out
}

/// Remembers a look, and gives the key it is asked for by: the same pieces on
/// the same model have the same key. What one model lacks another may have.
/// Nothing is forgotten here but in [`tick`], which knows what is in use.
pub(crate) fn order(model: u64, pieces: Pieces) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    (model, &pieces).hash(&mut hasher);
    let key = hasher.finish();
    let mut lock = shop();
    let orders = &mut lock.get_or_insert_default().orders;
    let now = Instant::now();
    orders
        .entry(key)
        .or_insert(Order {
            pieces,
            used: now,
            failed: None,
        })
        .used = now;
    key
}

/// Forgets the looks asked for longest ago while there are too many, but none
/// that is `live`: someone placed in it is made from it again each time the
/// player comes back.
fn forget(orders: &mut BTreeMap<u64, Order>, live: impl Fn(u64) -> bool) {
    while orders.len() > MOST_ORDERS {
        let idle = orders.iter().filter(|(k, _)| !live(**k));
        let Some(oldest) = idle.min_by_key(|(_, o)| o.used).map(|(k, _)| *k) else { return };
        orders.remove(&oldest);
    }
}

/// Why the look `key` can't be made, once that is known.
pub(crate) fn failed(key: u64) -> Option<Failed> {
    shop().as_ref()?.orders.get(&key)?.failed.clone()
}

pub(crate) enum Step {
    /// Not yet: ask again next frame.
    Wait,
    /// The number of this request, and what CREATE_PED takes the look by. To
    /// be followed by [`worn_by`], [`not_found`], or [`refused`] if the game
    /// made nobody.
    Ready(u64, [u32; 3]),
    Failed(&'static str),
}

/// One step towards the look `key` on `model`, for a person at `at`.
pub(crate) fn step(m: &Mod, model: u64, key: u64, at: Vector3) -> Step {
    with_shop(|shop| shop.step(m, model, key, at))
}

impl Shop {
    /// Why no other look of `model` may be made now for someone at `at`.
    fn full(&self, model: u64, at: [f32; 3]) -> Option<&'static str> {
        let near = |l: &&Look| l.at.iter().zip(at).map(|(a, b)| (a - b).powi(2)).sum::<f32>().sqrt() <= SAME_SPOT;
        let given_up = self.given_up_by_model();
        if self.looks.iter().filter(|l| l.open > 0).filter(near).count() >= MOST_OPEN_HERE {
            Some("too many others never came here")
        } else if given_up.get(&model).is_some_and(|&n| n >= MOST_GIVEN_UP_OF_ONE) {
            Some("too many people asked for in looks made to measure of this model never came: no other look of this model is made until one of them comes or is gone (other models go on)")
        } else if given_up.values().map(|&n| n.min(MOST_GIVEN_UP_OF_ONE)).sum::<usize>() >= MOST_GIVEN_UP {
            Some("too many people asked for in looks made to measure never came: no other look is made until one of them comes or is gone")
        } else if self.in_use() >= MOST_LOOKS {
            Some("all the looks the game has room for are held for people there or still to come: no other is made until one goes back")
        } else {
            None
        }
    }

    /// The looks held for someone asked for who never came: those with a
    /// request still open but the one in flight, and those that came late and
    /// are being taken away.
    fn given_up(&self) -> usize {
        self.given_up_by_model().values().sum()
    }

    /// [`Shop::given_up`] by model, as [`MOST_GIVEN_UP_OF_ONE`] and
    /// [`MOST_GIVEN_UP`] count them. One being taken away counts for the model
    /// of the look it came in.
    fn given_up_by_model(&self) -> BTreeMap<u64, usize> {
        let in_flight = |l: &Look| self.asking.is_some_and(|n| l.named(n));
        let open = self.looks.iter().filter(|l| l.open > u32::from(in_flight(l))).map(|l| l.model);
        let worn_by = |ped: Guid| self.looks.iter().find(|l| l.peds.iter().any(|p| p.0 == ped));
        let retiring = self.retiring.iter().map(|r| worn_by(r.ped).map_or(ANY_MODEL, |l| l.model));
        let mut by = BTreeMap::new();
        for model in open.chain(retiring) {
            *by.entry(model).or_insert(0) += 1;
        }
        by
    }

    /// The room taken in the game: a look for each ped there in it, or one.
    fn in_use(&self) -> usize {
        self.looks.iter().map(|l| l.peds.len().max(1)).sum()
    }

    /// A look like this one whose ped never came, for another try: its number,
    /// and the look's name.
    fn again(&mut self, model: u64, key: u64, at: [f32; 3]) -> Option<(u64, [u32; 3])> {
        let i = self.looks.iter().position(|l| l.open > 0 && (l.key, l.model) == (key, model))?;
        let name = self.looks[i].made.name;
        let request = self.ask(name);
        let look = &mut self.looks[i];
        look.at = at;
        look.open += 1;
        look.drained = None;
        Some((request, name))
    }

    fn ask(&mut self, name: [u32; 3]) -> u64 {
        self.requests += 1;
        self.asking = Some([name[0], name[1]]);
        self.requests
    }

    fn step(&mut self, m: &Mod, model: u64, key: u64, at: Vector3) -> Step {
        let place = [at.x, at.y, at.z];
        let full = self.full(model, place);
        if let Some((request, name)) = self.again(model, key, place) {
            m.log(&format!("people: asked again in the look still waiting for its person; {}", self.held()));
            return Step::Ready(request, name);
        }
        let shop = self;
        let now = Instant::now();
        let Some(order) = shop.orders.get_mut(&key) else {
            return Step::Failed("its look was forgotten");
        };
        order.used = now;
        if let Some(f) = &order.failed {
            return Step::Failed(f.why);
        }
        if let Some(why) = full {
            return Step::Failed(why);
        }
        let since = match shop.helpers.iter_mut().find(|h| h.model == model) {
            Some(h) => {
                h.used = now;
                match h.state {
                    HelperState::Here { ped, since } if world::existence(m, ped) != Some(false) => {
                        since
                    }
                    HelperState::Here { .. } => {
                        shop.helpers.retain(|h| h.model != model);
                        return Step::Wait;
                    }
                    HelperState::Asked { .. } => return Step::Wait,
                }
            }
            None => {
                // Asked for where the person will stand, which is ground.
                let at = Vector3::new(at.x, at.y, at.z + 0.5);
                if let Some(before) = crate::pool::ped_snapshot()
                    && world::request_ped(m, model, at, 0.0)
                {
                    let before = before.into_iter().collect();
                    shop.helpers.push(Helper {
                        model,
                        used: now,
                        state: HelperState::Asked {
                            at,
                            before,
                            since: now,
                        },
                    });
                }
                return Step::Wait;
            }
        };
        let (why, unknown) = match made::make(m, &order.pieces) {
            Ok(look) => {
                let name = look.name;
                let request = shop.ask(name);
                shop.looks.push(Look { made: look, key, model, at: place, open: 1, peds: Vec::new(), drained: None });
                return Step::Ready(request, name);
            }
            Err(made::NotMade::Unknown(_)) if since.elapsed() < CATALOGUE_WAIT => {
                return Step::Wait;
            }
            Err(made::NotMade::Unknown(unknown)) => {
                ("its model doesn't have all these pieces", unknown)
            }
            Err(made::NotMade::Build) => ("this build cannot make a look", Vec::new()),
            // No room, or it didn't take it this time: not for ever.
            Err(made::NotMade::Game) => return Step::Failed("the game did not take its look"),
        };
        order.failed = Some(Failed { why, unknown });
        Step::Failed(why)
    }
}

/// Whether `ped` was made by this `request`, or an earlier one for the same
/// look: it is the person asked for either way.
pub(crate) fn made_by(request: u64, ped: Guid) -> bool {
    let name = shop().as_ref().and_then(|s| s.asked(request));
    name.is_some() && crate::outfit::made_from(ped).flatten() == name
}

/// `ped` came, of this `request`: its look is kept for as long as they are there.
pub(crate) fn worn_by(request: u64, ped: Guid) {
    if let Some(shop) = shop().as_mut() {
        shop.worn_by(request, ped);
    }
}

/// Nobody looks out for the ped of this `request` any more. If it comes after
/// all, [`tick`] knows it and takes it away.
pub(crate) fn not_found(request: u64) {
    if let Some(shop) = shop().as_mut()
        && shop.asked(request).is_some()
    {
        shop.asking = None;
    }
}

/// The game made nobody for this `request`: its look goes back at once, unless
/// someone else may still come in it.
pub(crate) fn refused(m: &Mod, request: u64) {
    let look = shop().as_mut().and_then(|s| s.refused(request));
    if let Some(look) = look {
        look.release(m);
    }
}

/// `ped` came in one of our looks, and the one who asked for it doesn't want
/// it any more: it is taken away as one that came late is, again until the
/// game says it is gone, and its look is held till then ([`Shop::retire`]).
pub(crate) fn take_away(ped: Guid) {
    if let Some(shop) = shop().as_mut() {
        shop.take_away(ped);
    }
}

impl Shop {
    fn take_away(&mut self, ped: Guid) {
        if !self.retiring.iter().any(|r| r.ped == ped) {
            self.retiring.push(Retiring { ped, tries: 0, next: Instant::now() });
        }
    }

    /// The name of the look of this request, while it is the one in flight.
    fn asked(&self, request: u64) -> Option<[u32; 2]> {
        self.asking.filter(|_| request == self.requests)
    }

    fn worn_by(&mut self, request: u64, ped: Guid) {
        if let Some(name) = self.asked(request) {
            self.came(name, ped);
            self.asking = None;
        }
    }

    fn came(&mut self, name: [u32; 2], ped: Guid) {
        if let Some(l) = self.looks.iter_mut().find(|l| l.named(name)) {
            l.open = l.open.saturating_sub(1);
            l.peds.push((ped, Instant::now()));
        }
    }

    fn refused(&mut self, request: u64) -> Option<Made> {
        let name = self.asked(request)?;
        self.asking = None;
        let i = self.looks.iter().position(|l| l.named(name))?;
        self.looks[i].open -= 1;
        self.looks[i].over().then(|| self.looks.remove(i).made)
    }

    /// Of `peds`, each with the name of the look it was made from, those that
    /// came after they were given up: their looks are told, and they are put
    /// with those to take away ([`Shop::retire`]).
    fn late(&mut self, peds: impl Iterator<Item = (Guid, [u32; 2])>) -> Vec<Guid> {
        let mut late = Vec::new();
        for (ped, name) in peds {
            let waiting = |l: &Look| l.open > 0 && l.named(name) && l.peds.iter().all(|p| p.0 != ped);
            if self.asking == Some(name) || !self.looks.iter().any(waiting) {
                continue;
            }
            self.came(name, ped);
            self.retiring.push(Retiring { ped, tries: 0, next: Instant::now() });
            late.push(ped);
        }
        late
    }

    /// Asks the game to take away each that came late, until it says the ped
    /// is gone: once more after each [`world::DeleteLedger::AGAIN_AFTER`] (a
    /// second delete sooner can crash the game), [`MOST_TRIES`] times at most.
    /// Gives those still there after that, to be told. Their looks stay held
    /// for as long as they are there ([`Shop::done`]).
    fn retire(&mut self, now: Instant, there: impl Fn(Guid) -> Option<bool>, mut delete: impl FnMut(Guid)) -> Vec<Guid> {
        let mut stuck = Vec::new();
        self.retiring.retain_mut(|r| {
            if there(r.ped) == Some(false) {
                return false;
            }
            if now < r.next {
                return true;
            }
            if r.tries >= MOST_TRIES {
                stuck.push(r.ped);
                return false;
            }
            r.tries += 1;
            r.next = now + world::DeleteLedger::AGAIN_AFTER;
            delete(r.ped);
            true
        });
        stuck
    }

    /// The looks to give back now: every ped asked for in them came, and has
    /// been gone for a while. `there` is the game's answer; one that failed is
    /// not proof that they are gone, nor is one still being taken away.
    fn done(&mut self, now: Instant, there: impl Fn(Guid) -> Option<bool>) -> Vec<Made> {
        let Shop { looks, retiring, .. } = self;
        for l in looks.iter_mut() {
            l.peds.retain_mut(|(ped, seen)| {
                if there(*ped) != Some(false) || retiring.iter().any(|r| r.ped == *ped) {
                    *seen = now;
                }
                now.saturating_duration_since(*seen) <= LOOK_KEPT
            });
        }
        let (over, kept) = std::mem::take(&mut self.looks).into_iter().partition(Look::over);
        self.looks = kept;
        Vec::into_iter(over).map(|l: Look| l.made).collect()
    }

    /// Looks whose requests the game has answered with nobody: given up on
    /// (not the one in flight), and nobody has come in them for [`LOOK_KEPT`]
    /// since the game's line (`line`, the requests in it) was first seen empty
    /// after they were last asked for. A request leaves the line when it is
    /// answered, so none of theirs is left to come. That nobody came is known
    /// only from a scan of the game's people in which every ped that could be
    /// wearing the look was read (`unread`, what the scan [`Shop::late`] was
    /// just given couldn't read): one that wasn't could be wearing it, so the
    /// look waits for a scan that reads it. Looks it couldn't be wearing (of
    /// another model) are settled meanwhile. A ped seen in it, then or later, is
    /// known by [`Shop::late`] first, and its look held as ever. Their
    /// requests are closed and the number of looks so settled given: the
    /// looks go back in [`Shop::done`] once no ped is in them. A line that
    /// can't be read settles nothing.
    fn settle(&mut self, now: Instant, line: Option<u32>, unread: &Unread) -> usize {
        let asking = self.asking;
        let mut settled = 0;
        for l in self.looks.iter_mut().filter(|l| l.open > 0 && asking.is_none_or(|n| !l.named(n))) {
            match l.drained {
                None if line == Some(0) => l.drained = Some(now),
                Some(t) if !unread.blocks(l.model) && now.saturating_duration_since(t) >= LOOK_KEPT => {
                    (l.open, l.drained) = (0, None);
                    settled += 1;
                }
                _ => {}
            }
        }
        settled
    }
}

impl Look {
    /// Whether this is the look a ped was made from: the words of its name that
    /// are its own (the third is flags, which the game changes).
    fn named(&self, name: [u32; 2]) -> bool {
        self.made.name[..2] == name
    }

    fn over(&self) -> bool {
        self.open == 0 && self.peds.is_empty()
    }
}

/// Whether a helper is on its way: nobody else is to be asked for meanwhile,
/// as the two could not be told apart.
pub(crate) fn asking() -> bool {
    shop().as_ref().is_some_and(|s| {
        s.helpers
            .iter()
            .any(|h| matches!(h.state, HelperState::Asked { .. }))
    })
}

/// Our hidden stand-ins are not of the crowd.
pub(crate) fn is_helper(g: Guid) -> bool {
    shop().as_ref().is_some_and(|s| {
        s.helpers
            .iter()
            .any(|h| matches!(h.state, HelperState::Here { ped, .. } if ped == g))
    })
}

/// Finds the helper asked for, sends idle ones away and gives looks back.
/// `live`: whether someone placed, here or not, has the look of this key.
pub(crate) fn tick(m: &Mod, live: impl Fn(u64) -> bool) {
    match shop().as_mut() {
        Some(shop) => forget(&mut shop.orders, live),
        None => return,
    }
    with_shop(|shop| shop.tick(m));
}

impl Shop {
    fn tick(&mut self, m: &Mod) {
        let shop = self;
        for h in &mut shop.helpers {
            if let HelperState::Asked { at, before, .. } = &h.state
                && let Some(ped) = arrived(m, h.model, *at, before)
            {
                m.call(
                    n::SET_ENTITY_AS_MISSION_ENTITY,
                    &Args::new().guid(ped).bool(true).bool(true),
                );
                m.call(
                    n::SET_ENTITY_VISIBLE,
                    &Args::new().guid(ped).bool(false).bool(false),
                );
                m.call(
                    n::SET_ENTITY_COLLISION,
                    &Args::new().guid(ped).bool(false).bool(false),
                );
                m.call(n::FREEZE_ENTITY_POSITION, &Args::new().guid(ped).bool(true));
                world::set_coords_no_offset(m, ped, Vector3::new(at.x, at.y, at.z + ABOVE));
                h.state = HelperState::Here {
                    ped,
                    since: Instant::now(),
                };
            }
        }
        if shop
            .looked
            .is_some_and(|t| t.elapsed() < Duration::from_secs(1))
        {
            return;
        }
        shop.looked = Some(Instant::now());
        shop.helpers.retain(|h| match h.state {
            HelperState::Asked { since, .. } => since.elapsed() < FIND_FOR,
            HelperState::Here { ped, .. } if h.used.elapsed() > IDLE => {
                world::delete(m, ped, false);
                false
            }
            HelperState::Here { .. } => true,
        });
        // No scan, no proof: but then no look waits to be settled either.
        let mut unread = Unread::EVERYONE;
        if shop.looks.iter().any(|l| l.open > 0 && shop.asking.is_none_or(|n| !l.named(n))) {
            let models: HashSet<u64> = shop.looks.iter().filter(|l| l.open > 0).map(|l| l.model).collect();
            let found;
            (found, unread) = wearers(m, &models);
            for _ in shop.late(found.into_iter()) {
                m.log("people: someone made to measure came after they were given up: taken away");
            }
        }
        let line = crate::pool::people_line();
        let settled = shop.settle(Instant::now(), line, &unread);
        if settled > 0 {
            m.log(&format!(
                "people: {settled} asked for in looks made to measure were answered with nobody (the game's line is empty and nobody came in them): their looks go back"
            ));
        }
        shop.retire_now(m);
        for look in shop.done(Instant::now(), |ped| world::existence(m, ped)) {
            look.release(m);
        }
        let now = shop.counts();
        if std::mem::replace(&mut shop.told, now) != now {
            let line = line.map_or_else(|| "unread".to_owned(), |n| n.to_string());
            m.log(&format!("people: {}; requests in the game's line: {line}", shop.held()));
        }
    }

    /// [`Shop::retire`] in the game.
    fn retire_now(&mut self, m: &Mod) {
        let there = |ped| world::existence(m, ped);
        for _ in self.retire(Instant::now(), there, |ped| _ = world::delete(m, ped, false)) {
            m.log(&format!(
                "people: someone made to measure who came late is still there after {MOST_TRIES} tries to take them away; their look stays held while they are"
            ));
        }
    }

    /// The looks held, those of them still waiting for a ped, and those held
    /// for people who never came or came late ([`Shop::given_up`]).
    fn counts(&self) -> (usize, usize, usize) {
        let waiting = self.looks.iter().filter(|l| l.open > 0).count();
        (self.looks.len(), waiting, self.given_up())
    }

    fn held(&self) -> String {
        let (all, waiting, given_up) = self.counts();
        format!(
            "{all} looks held, {waiting} waiting for their person; {given_up} held for people who never came or came late (at most {MOST_GIVEN_UP})"
        )
    }
}

/// The model of a look whose model wasn't written (what a version 1 FasterMP
/// left of a ped given up on, [`read`]): its ped is looked for among all the
/// game's people, whatever their model ([`scan`]).
const ANY_MODEL: u64 = 0;

/// What a scan of the game's people couldn't read, and so the waiting looks
/// it proves nothing for ([`Shop::settle`]). A ped not read holds back only
/// the looks it could be wearing: those of its model, and those with
/// [`ANY_MODEL`], which may be on a ped of any model. A ped whose model and
/// look both can't be read, or a list that can't be, could be wearing any.
#[derive(Debug, PartialEq)]
struct Unread {
    /// Whether some ped could be wearing any look.
    all: bool,
    /// The models of peds whose look couldn't be read.
    models: BTreeSet<u64>,
}

impl Unread {
    /// Everyone was read.
    const NOTHING: Unread = Unread { all: false, models: BTreeSet::new() };
    /// Nobody was, or no scan was made.
    const EVERYONE: Unread = Unread { all: true, models: BTreeSet::new() };

    /// Whether a ped not read could be wearing a look of `model`.
    fn blocks(&self, model: u64) -> bool {
        self.all || self.models.contains(&model) || (model == ANY_MODEL && !self.models.is_empty())
    }
}

/// [`scan`] of the game's people.
fn wearers(m: &Mod, models: &HashSet<u64>) -> (Vec<(Guid, [u32; 2])>, Unread) {
    scan(crate::pool::ped_snapshot(), models, |g| world::model_of(m, g), crate::outfit::made_from)
}

/// Of `peds` (the game's list), those of `models` made from a look made to
/// measure, with the name of that look, and what couldn't be read ([`Unread`]).
/// The look of each ped of those models is read; with [`ANY_MODEL`] in
/// `models`, every ped's, whatever its model. A ped whose model can't be read
/// has its look read too, as it could be of any model.
fn scan(
    peds: Option<Vec<Guid>>,
    models: &HashSet<u64>,
    model_of: impl Fn(Guid) -> Option<u64>,
    made_from: impl Fn(Guid) -> Option<Option<[u32; 2]>>,
) -> (Vec<(Guid, [u32; 2])>, Unread) {
    let Some(peds) = peds else { return (Vec::new(), Unread::EVERYONE) };
    let any = models.contains(&ANY_MODEL);
    let mut found = Vec::new();
    let mut unread = Unread::NOTHING;
    for g in peds {
        let model = model_of(g);
        if !any && model.is_some_and(|m| !models.contains(&m)) {
            continue;
        }
        match (made_from(g), model) {
            (Some(Some(name)), _) => found.push((g, name)),
            (Some(None), _) => {}
            (None, Some(model)) => _ = unread.models.insert(model),
            (None, None) => unread.all = true,
        }
    }
    (found, unread)
}

fn arrived(m: &Mod, model: u64, at: Vector3, before: &HashSet<Guid>) -> Option<Guid> {
    let near = |c: Vector3| {
        ((c.x - at.x).powi(2) + (c.y - at.y).powi(2) + (c.z - at.z).powi(2)).sqrt() <= FOUND_WITHIN
    };
    let mut new = crate::pool::ped_snapshot()?.into_iter().filter(|&g| {
        !before.contains(&g)
            && world::model_of(m, g) == Some(model)
            && game::coords(m, g).is_some_and(near)
            && m.call(
                n::DOES_ENTITY_BELONG_TO_THIS_SCRIPT,
                &Args::new().guid(g).bool(false),
            )
            .is_some_and(|r| r.bool())
            && !crate::puppets::is_puppet(g)
            && !crate::is_ours(g)
    });
    // Two that could be it: neither is touched, and it is given up on.
    let one = new.next();
    if new.next().is_some() { None } else { one }
}

/// FasterMP unloading: no turn comes after this. The people have just been sent
/// away, but that none is left to wear a look isn't known yet, and one asked
/// for may still come. A look given back under its ped can crash the game, so
/// all of them are left, as they are, to the FasterMP loaded next, with those
/// that came late and are still being taken away. If none is, they stay: that
/// costs the game some of its room, not more.
pub(crate) fn unload(m: &Mod) {
    let Some(mut shop) = shop().take() else { return };
    for h in &shop.helpers {
        if let HelperState::Here { ped, .. } = h.state {
            world::delete(m, ped, false);
        }
    }
    // A try for those that came late whose time has come (never sooner: a
    // second delete too soon can crash the game); the rest go on after.
    shop.retire_now(m);
    let Some(ours) = write(&shop.looks, &shop.retiring) else { return };
    let kept = left();
    set_left(&hand_on(kept.as_deref(), &ours));
}

/// What is left at unload: what an earlier FasterMP left that this one could
/// not read (`kept`), then `ours`, one record a line, spread over as many
/// variables as they need ([`pack`]): nothing is dropped.
fn hand_on(kept: Option<&str>, ours: &str) -> Vec<String> {
    pack(kept.into_iter().flat_map(str::lines).chain([ours]))
}

/// Records, one a line, in as few parts as hold them: each no longer than
/// [`MOST_LEFT`], but for a record longer than that alone, which goes whole
/// in its own (it was read from one variable, so it fits in one). A record is
/// never cut.
fn pack<'a>(records: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    for record in records {
        match parts.last_mut() {
            Some(part) if part.len() + 1 + record.len() <= MOST_LEFT => {
                part.push('\n');
                part.push_str(record);
            }
            _ => parts.push(record.to_owned()),
        }
    }
    parts
}

/// The name of the variable of each part: [`LEFT`], then `LEFT_2` and on.
fn left_name(i: usize) -> String {
    if i == 0 { LEFT.to_owned() } else { format!("{LEFT}_{}", i + 1) }
}

/// All that was left, the parts one after the other, one record a line.
fn left() -> Option<String> {
    let parts: Vec<String> = (0..).map_while(|i| std::env::var(left_name(i)).ok()).collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

/// Leaves `parts`, and no other part after them.
fn set_left(parts: &[String]) {
    for (i, part) in parts.iter().enumerate() {
        // SAFETY: Windows keeps its own lock on the environment.
        unsafe { std::env::set_var(left_name(i), part) };
    }
    for name in (parts.len()..).map(left_name).take_while(|n| std::env::var_os(n).is_some()) {
        // SAFETY: as above.
        unsafe { std::env::remove_var(name) };
    }
}

/// Takes over the looks the FasterMP before this one left, once, before anyone
/// is asked for. Those it asked for and that come now are taken away, and the
/// looks go back as ever ([`tick`]).
pub(crate) fn adopt(m: &Mod) {
    let Some(text) = left() else { return };
    let (taken, kept) = take_over(&text);
    // What is taken over is gone from there at once, so nobody gives a look
    // back twice; what could not be read stays.
    set_left(&kept.as_deref().map(|k| pack(k.lines())).unwrap_or_default());
    for (version, looks, retiring) in &taken {
        m.log(&format!(
            "people: {} looks of before the update taken over (written as version {version}), and {} people still to take away",
            looks.len(),
            retiring.len()
        ));
    }
    if let Some(kept) = &kept {
        for line in kept.lines() {
            let version = line.split(';').next().unwrap_or_default();
            m.log(&format!(
                "people: looks left at an unload, written as version {version:.8}, could not be read; kept for a FasterMP that can, and their looks stay with the game"
            ));
        }
    }
    with_shop(|shop| {
        for (_, looks, retiring) in taken {
            shop.looks.extend(looks);
            shop.retiring.extend(retiring);
        }
    });
}

/// A record taken over: the version it was written as, and what it holds.
type Taken<'a> = (&'a str, Vec<Look>, Vec<Retiring>);

/// Of what was left (one record a line, oldest first), those that can be read,
/// with the version each was written as, and the lines of the others, as they
/// were.
fn take_over(text: &str) -> (Vec<Taken<'_>>, Option<String>) {
    let (mut taken, mut kept) = (Vec::new(), Vec::new());
    for line in text.lines() {
        match read(line) {
            Some((looks, retiring)) => taken.push((line.split(';').next().unwrap_or_default(), looks, retiring)),
            None => kept.push(line),
        }
    }
    (taken, (!kept.is_empty()).then(|| kept.join("\n")))
}

/// What one FasterMP leaves the next in this process. Windows takes 32,767
/// characters in a variable; [`MOST_LOOKS`] keeps one record to two thirds of
/// that, with as many being taken away. Records that don't fit in one
/// together are left in more ([`pack`]).
const LEFT: &str = "SIXM_PEOPLES_LOOKS";
const MOST_LEFT: usize = 32_000;
/// The way it is written. Those before are read too ([`read`]).
const WRITTEN: &str = "4";

/// A line for each look, in hex: its four words, its key, model and place, how
/// many are still to come, and the peds that came. Then one for each that came
/// late and is being taken away: `r`, the ped, its tries, and the milliseconds
/// before it may be asked again.
fn write(looks: &[Look], retiring: &[Retiring]) -> Option<String> {
    if looks.is_empty() && retiring.is_empty() {
        return None;
    }
    let mut out = WRITTEN.to_owned();
    for l in looks {
        let words = l.made.words().map(u64::from);
        let at = l.at.map(|v| u64::from(v.to_bits()));
        let peds = l.peds.iter().flat_map(|(g, _)| [g.low, g.high]);
        let all = words.into_iter().chain([l.key, l.model]).chain(at).chain([u64::from(l.open)]).chain(peds);
        out.push(';');
        out.push_str(&all.map(|v| format!("{v:x}")).collect::<Vec<_>>().join(" "));
    }
    let now = Instant::now();
    for r in retiring {
        let wait = r.next.saturating_duration_since(now).as_millis();
        out.push_str(&format!(";r {:x} {:x} {:x} {wait:x}", r.ped.low, r.ped.high, r.tries));
    }
    Some(out)
}

/// What [`write`] wrote, or a FasterMP before it; none if any of it isn't, or
/// it is written in a way this one doesn't know. The times begin again: when
/// anyone was last seen isn't known.
///
/// - Version 3 is version 4 with nobody being taken away (no `r` lines).
/// - Versions 1 and 2 have a line per look: its four words, then `w` and the
///   ped wearing it; or `n` for one whose ped was given up on (version 2 adds
///   its model and place); or `a`, its model and place, and the people there
///   before, for one in flight. Each becomes a look of the same name, with
///   that ped in it, or one still to come. What they didn't write is not
///   known: the key is none (nobody asks for it again), and a place not
///   written is no spot. A look waiting for a ped with its model not written
///   has [`ANY_MODEL`]: that ped is looked for among all the game's people.
fn read(text: &str) -> Option<(Vec<Look>, Vec<Retiring>)> {
    let mut lines = text.split(';');
    match lines.next()? {
        WRITTEN => {}
        "3" if !text.contains(";r ") => {}
        version @ ("1" | "2") => return Some((read_before_3(version, lines)?, Vec::new())),
        _ => return None,
    }
    let now = Instant::now();
    let hex = |line: &str| -> Option<Vec<u64>> { line.split(' ').map(|w| u64::from_str_radix(w, 16).ok()).collect() };
    let (retiring, looks): (Vec<&str>, Vec<&str>) = lines.partition(|l| l.starts_with("r "));
    let retiring = retiring
        .into_iter()
        .map(|line| {
            let &[low, high, tries, wait] = hex(&line[2..])?.as_slice() else { return None };
            let tries = u32::try_from(tries).ok().filter(|&t| t <= MOST_TRIES)?;
            let wait = Duration::from_millis(wait);
            (wait <= world::DeleteLedger::AGAIN_AFTER).then(|| Retiring { ped: Guid { low, high }, tries, next: now + wait })
        })
        .collect::<Option<Vec<_>>>()?;
    let looks = looks
        .into_iter()
        .map(|line| {
            let all = hex(line)?;
            let (&[a, b, c, d, key, model, x, y, z, open], peds) = all.split_first_chunk()?;
            let small = |v: u64| u32::try_from(v).ok();
            let (peds, rest) = peds.as_chunks::<2>();
            Some(Look {
                made: Made::from_words([small(a)?, small(b)?, small(c)?, small(d)?])?,
                key,
                model,
                at: [small(x)?, small(y)?, small(z)?].map(f32::from_bits),
                open: small(open)?,
                peds: peds.iter().map(|&[low, high]| (Guid { low, high }, now)).collect(),
                drained: None,
            })
            .filter(|_| rest.is_empty())
        })
        .collect::<Option<Vec<_>>>()?;
    Some((looks, retiring))
}

/// The looks of [`read`]'s versions 1 and 2, as they are now.
fn read_before_3<'a>(version: &str, lines: impl Iterator<Item = &'a str>) -> Option<Vec<Look>> {
    let now = Instant::now();
    let hex = |w: Option<&str>| u64::from_str_radix(w?, 16).ok();
    let small = |w: Option<&str>| u32::from_str_radix(w?, 16).ok();
    lines
        .map(|line| {
            let mut words = line.split(' ');
            let made = Made::from_words([small(words.next())?, small(words.next())?, small(words.next())?, small(words.next())?])?;
            let look = |model, at, open, peds| Look { made, key: 0, model, at, open, peds, drained: None };
            let place = |words: &mut std::str::Split<'a, char>| -> Option<(u64, [f32; 3])> {
                let model = hex(words.next())?;
                let at = [small(words.next())?, small(words.next())?, small(words.next())?];
                Some((model, at.map(f32::from_bits)))
            };
            let out = match words.next()? {
                "w" => look(0, [f32::NAN; 3], 0, vec![(Guid { low: hex(words.next())?, high: hex(words.next())? }, now)]),
                "n" if version == "1" => look(ANY_MODEL, [f32::NAN; 3], 1, Vec::new()),
                kind @ ("n" | "a") => {
                    let (model, at) = place(&mut words)?;
                    if kind == "a" {
                        // The people there before: no longer needed, the look's name says whose a ped is.
                        let before: Vec<_> = words.by_ref().map(|w| hex(Some(w))).collect::<Option<_>>()?;
                        if before.len() % 2 != 0 {
                            return None;
                        }
                    }
                    look(model, at, 1, Vec::new())
                }
                _ => return None,
            };
            words.next().is_none().then_some(out)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_pieces_are_the_same_look() {
        let a = order(7, vec![(1, 2), (3, 4)]);
        assert_eq!(a, order(7, vec![(1, 2), (3, 4)]));
        assert_ne!(a, order(7, vec![(1, 2), (3, 5)]));
        assert_eq!(failed(a), None);
    }

    #[test]
    fn what_one_model_lacks_says_nothing_of_another() {
        let (one, other) = (order(8, vec![(1, 2)]), order(9, vec![(1, 2)]));
        let lacks = Failed { why: "", unknown: vec![1] };
        shop().as_mut().unwrap().orders.get_mut(&one).unwrap().failed = Some(lacks.clone());
        assert_eq!(failed(one), Some(lacks));
        assert_eq!(failed(other), None);
    }

    /// A look of that number, made for the key 7, with one ped asked for in it.
    fn look(n: u32) -> Look {
        Look {
            made: Made::for_test([n, 9, 3]),
            key: 7,
            model: 5,
            at: [0.0, 0.0, 30.0],
            open: 1,
            peds: vec![],
            drained: None,
        }
    }

    fn ped(low: u64) -> Guid {
        Guid { low, high: u64::MAX }
    }

    /// A shop that asked for a ped in this look, and gave it up.
    fn given_up(n: u32) -> Shop {
        let mut shop = Shop { looks: vec![look(n)], ..Shop::default() };
        let request = shop.ask([n, 9, 3]);
        assert_eq!(shop.asked(request), Some([n, 9]));
        shop.asking = None;
        shop
    }

    #[test]
    fn trying_again_takes_no_other_look_and_each_ped_is_waited_for() {
        let mut shop = given_up(1);
        let (mut last, start) = (0, Instant::now());
        for _ in 0..100 {
            let (request, name) = shop.again(5, 7, [0.0; 3]).expect("the look is there");
            assert_eq!((name, shop.looks.len()), ([1, 9, 3], 1));
            last = request;
            shop.asking = (request == 100).then_some([1, 9]);
        }
        assert!(shop.again(5, 8, [0.0; 3]).is_none() && shop.again(6, 7, [0.0; 3]).is_none(), "another look, another model");
        // The last one is found. 100 others may still come in that look.
        shop.asking = Some([1, 9]);
        shop.worn_by(last, ped(1));
        let much_later = start + Duration::from_secs(100_000);
        assert!(shop.done(much_later, |_| Some(false)).is_empty());
        assert_eq!((shop.looks[0].open, shop.looks[0].peds.len()), (100, 0));
    }

    #[test]
    fn one_that_comes_late_is_known_and_its_look_goes_back_once_it_is_gone() {
        let mut shop = given_up(1);
        shop.looks.push(Look { open: 0, peds: vec![(ped(2), Instant::now())], ..look(2) });
        let there = [(ped(2), [2, 9]), (ped(3), [4, 9]), (ped(1), [1, 9])];
        assert_eq!(shop.late(there.into_iter()), [ped(1)], "not the one that is wanted, nor one that isn't ours");
        assert!(shop.late(there.into_iter()).is_empty(), "each is told once");
        let now = Instant::now();
        assert!(shop.done(now + LOOK_KEPT * 2, |_| Some(true)).is_empty());
        assert!(shop.done(now + LOOK_KEPT * 4, |_| None).is_empty(), "a read that failed says nothing");
        assert!(shop.done(now + LOOK_KEPT * 4, |_| Some(false)).is_empty(), "still being taken away");
        assert!(shop.retire(now + LOOK_KEPT * 4, |_| Some(false), |_| ()).is_empty());
        assert!(shop.done(now + LOOK_KEPT * 5, |_| Some(false)).is_empty(), "gone, but not for long");
        let back = shop.done(now + LOOK_KEPT * 6, |g| Some(g == ped(2)));
        assert_eq!(back.iter().map(|l| l.name[0]).collect::<Vec<_>>(), [1]);
        assert_eq!(shop.looks.len(), 1);
    }

    #[test]
    fn the_one_looked_out_for_is_left_to_who_asked_for_it() {
        let mut shop = Shop { looks: vec![look(1)], ..Shop::default() };
        let request = shop.ask([1, 9, 3]);
        assert!(shop.late([(ped(1), [1, 9])].into_iter()).is_empty());
        shop.worn_by(request, ped(1));
        assert_eq!((shop.looks[0].open, shop.looks[0].peds[0].0, shop.asking), (0, ped(1), None));
    }

    #[test]
    fn a_refused_request_gives_its_look_back_unless_another_may_wear_it() {
        let mut shop = Shop { looks: vec![look(1)], ..Shop::default() };
        let request = shop.ask([1, 9, 3]);
        assert_eq!(shop.refused(request).map(|l| l.name[0]), Some(1));
        let mut shop = given_up(1);
        let (request, _) = shop.again(5, 7, [0.0; 3]).unwrap();
        assert!(shop.refused(request).is_none());
        assert_eq!((shop.looks[0].open, shop.asking), (1, None));
    }

    #[test]
    fn those_who_never_came_hold_back_their_own_spot_only() {
        let here = [0.0, 0.0, 30.0];
        // Each of another model: no model is at its own bound.
        let other = |n: u32| Look { model: u64::from(n) + 100, ..look(n) };
        let mut shop = Shop { looks: (1..MOST_OPEN_HERE as u32).map(other).collect(), ..Shop::default() };
        assert_eq!(shop.full(5, here), None);
        shop.looks.push(other(50));
        assert!(shop.full(5, here).is_some());
        assert_eq!(shop.full(5, [10.0, 0.0, 30.0]), None, "the rest of the world goes on");
        // One of them came after all.
        shop.late([(ped(1), [50, 9])].into_iter());
        assert_eq!(shop.full(5, here), None);
        // In all, what the game has room for.
        shop.looks = (1..MOST_LOOKS as u32).map(|n| Look { open: 0, peds: vec![(ped(1), Instant::now())], ..look(n) }).collect();
        assert_eq!(shop.full(5, here), None);
        shop.looks[0].peds.push((ped(2), Instant::now()));
        assert!(shop.full(5, here).is_some());
    }

    #[test]
    fn one_given_up_after_it_came_is_taken_away_until_it_is_gone_and_its_look_held_till_then() {
        let mut shop = Shop { looks: vec![look(1)], ..Shop::default() };
        let request = shop.ask([1, 9, 3]);
        shop.worn_by(request, ped(1));
        shop.take_away(ped(1));
        shop.take_away(ped(1));
        assert_eq!(shop.retiring.len(), 1, "once");
        let now = Instant::now();
        let mut asked = Vec::new();
        assert!(shop.retire(now, |_| Some(true), |g| asked.push(g)).is_empty());
        assert_eq!(asked, [ped(1)]);
        assert!(shop.done(now + LOOK_KEPT * 2, |_| Some(false)).is_empty(), "still being taken away");
        // Handed on at a reload with the tries it has left.
        let (_, retiring) = read(&write(&shop.looks, &shop.retiring).unwrap()).unwrap();
        assert_eq!((retiring[0].ped, retiring[0].tries), (ped(1), 1));
        assert!(shop.retire(now + LOOK_KEPT * 2, |_| Some(false), |_| panic!()).is_empty());
        assert!(shop.done(now + LOOK_KEPT * 2, |_| Some(false)).is_empty(), "gone, but not for long");
        assert_eq!(shop.done(now + LOOK_KEPT * 4, |_| Some(false)).len(), 1);
    }

    #[test]
    fn one_that_came_late_is_asked_to_go_until_it_is_gone_and_its_look_is_held_till_then() {
        let wait = world::DeleteLedger::AGAIN_AFTER;
        let mut shop = given_up(1);
        assert_eq!(shop.late([(ped(1), [1, 9])].into_iter()), [ped(1)]);
        let start = Instant::now() + LOOK_KEPT;
        let mut asked = Vec::new();
        assert!(shop.retire(start, |_| Some(true), |g| asked.push(g)).is_empty());
        assert!(shop.retire(start + wait / 2, |_| Some(true), |g| asked.push(g)).is_empty());
        assert_eq!(asked, [ped(1)], "not asked twice within the game's wait");
        // Even a read that says gone is no reason to give its look back while
        // it is still being taken away.
        assert!(shop.done(start + LOOK_KEPT * 3, |_| Some(false)).is_empty());
        // Still there after every try: told, and its look held.
        let mut stuck = Vec::new();
        for i in 1..=MOST_TRIES {
            stuck = shop.retire(start + wait * i, |_| Some(true), |g| asked.push(g));
        }
        assert_eq!((asked.len() as u32, stuck), (MOST_TRIES, vec![ped(1)]));
        assert!(shop.retiring.is_empty());
        let later = start + wait * (MOST_TRIES + 1);
        assert!(shop.done(later, |_| Some(true)).is_empty());
        assert!(shop.done(later + LOOK_KEPT * 2, |_| None).is_empty());
        // Gone at last.
        assert!(shop.done(later + LOOK_KEPT * 3, |_| Some(false)).is_empty());
        assert_eq!(shop.done(later + LOOK_KEPT * 5, |_| Some(false)).len(), 1);
    }

    #[test]
    fn once_gone_it_is_asked_no_more() {
        let mut shop = given_up(1);
        shop.late([(ped(1), [1, 9])].into_iter());
        let (now, mut asked) = (Instant::now(), 0);
        shop.retire(now, |_| Some(true), |_| asked += 1);
        shop.retire(now + world::DeleteLedger::AGAIN_AFTER * 2, |_| Some(false), |_| asked += 1);
        assert_eq!((asked, shop.retiring.len()), (1, 0));
    }

    #[test]
    fn those_who_never_came_can_never_take_the_room_of_people_here() {
        // Spread over the world and over models: no spot and no model is
        // full, but as many never came as may.
        let spread = |n: u32| Look { at: [n as f32 * 10.0, 0.0, 30.0], model: u64::from(n), ..look(n) };
        let mut shop = Shop { looks: (1..MOST_GIVEN_UP as u32).map(spread).collect(), ..Shop::default() };
        let elsewhere = [-50.0, 0.0, 30.0];
        assert_eq!(shop.full(5, elsewhere), None);
        // The one in flight is not given up on: it is asked for now.
        let request = shop.ask([MOST_GIVEN_UP as u32, 9, 3]);
        shop.looks.push(spread(MOST_GIVEN_UP as u32));
        assert_eq!(shop.full(5, elsewhere), None);
        // Not found: now it is, and no other look is made.
        not_found_in(&mut shop, request);
        let why = shop.full(5, elsewhere).expect("refused");
        assert!(why.contains("never came"), "{why}");
        // Every one the game can have placed still has room: they never get
        // that far.
        let here = |n: u32| Look { open: 0, peds: vec![(ped(u64::from(n)), Instant::now())], at: [0.0, 500.0, 30.0], ..look(n) };
        let mut people = Shop { looks: shop.looks.iter().map(|l| spread(l.made.name[0])).collect(), ..Shop::default() };
        people.looks.extend((100..100 + crate::race_organizers::MOST as u32 + 1).map(here));
        assert!(people.in_use() < MOST_LOOKS);
        // The same person asked for again is made in the look still waiting.
        let held = shop.looks.len();
        assert!(shop.again(5, 7, elsewhere).is_some());
        assert_eq!(shop.looks.len(), held);
        shop.asking = None;
        // However long they wait, none goes back while its ped may come.
        let much_later = Instant::now() + Duration::from_secs(100_000);
        assert!(shop.done(much_later, |_| Some(false)).is_empty());
        assert!(shop.full(5, elsewhere).is_some());
        // One comes late: its room is still held while it is taken away.
        assert_eq!(shop.late([(ped(1), [3, 9])].into_iter()), [ped(1)]);
        assert!(shop.full(5, elsewhere).is_some());
        // Gone, and its look back: room for another.
        let now = Instant::now();
        assert!(shop.retire(now, |_| Some(false), |_| ()).is_empty());
        assert_eq!(shop.full(5, elsewhere), None);
        assert_eq!(shop.done(now + LOOK_KEPT * 2, |_| Some(false)).iter().map(|l| l.name[0]).collect::<Vec<_>>(), [3]);
        assert_eq!(shop.full(5, elsewhere), None);
    }

    #[test]
    fn a_request_is_settled_only_once_the_game_has_answered_it_and_nobody_came() {
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        // A line still holding requests, or one that can't be read, says
        // nothing: the look waits as before.
        let mut shop = given_up(1);
        for s in 0..100 {
            assert_eq!(shop.settle(at(s), Some(1), &Unread::NOTHING) + shop.settle(at(s), None, &Unread::NOTHING), 0);
        }
        assert_eq!(shop.looks[0].open, 1);
        // Empty: answered. Not given back before LOOK_KEPT, in case its ped
        // is on its way into the game's list of people.
        assert_eq!(shop.settle(at(100), Some(0), &Unread::NOTHING), 0);
        assert_eq!(shop.settle(at(105), Some(3), &Unread::NOTHING), 0, "others asked for since are not ours");
        assert!(shop.done(at(105), |_| Some(false)).is_empty());
        assert_eq!(shop.settle(at(110), Some(3), &Unread::NOTHING), 1);
        assert_eq!(shop.done(at(110), |_| Some(false)).iter().map(|l| l.name[0]).collect::<Vec<_>>(), [1]);
        assert_eq!(shop.given_up(), 0);
        // Its ped comes meanwhile: known first, taken away, and its look held.
        let mut shop = given_up(2);
        shop.settle(at(0), Some(0), &Unread::NOTHING);
        assert_eq!(shop.late([(ped(1), [2, 9])].into_iter()), [ped(1)]);
        assert_eq!(shop.settle(at(20), Some(0), &Unread::NOTHING), 0);
        assert!(shop.done(at(20), |_| Some(true)).is_empty());
        // Asked for again: that request is waited for anew.
        let mut shop = given_up(3);
        shop.settle(at(0), Some(0), &Unread::NOTHING);
        shop.again(5, 7, [0.0; 3]).unwrap();
        assert_eq!(shop.settle(at(20), Some(0), &Unread::NOTHING), 0, "in flight");
        shop.asking = None;
        assert_eq!(shop.settle(at(20), Some(1), &Unread::NOTHING), 0, "the line had not been seen empty since");
        assert_eq!(shop.settle(at(21), Some(0), &Unread::NOTHING), 0);
        assert_eq!(shop.settle(at(31), Some(0), &Unread::NOTHING), 1);
        assert_eq!((shop.looks[0].open, shop.done(at(31), |_| Some(false)).len()), (0, 1));
    }

    #[test]
    fn a_look_goes_back_only_after_a_scan_that_read_everyone() {
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        // The line is empty and the wait is over, but one ped's look couldn't
        // be read: it could be wearing this one, so the look stays, scan
        // after scan, for as long as none reads everyone.
        let mut shop = given_up(1);
        shop.settle(at(0), Some(0), &Unread::NOTHING);
        for s in 10..100 {
            assert_eq!(shop.settle(at(s), Some(0), &Unread::EVERYONE), 0);
            assert!(shop.done(at(s), |_| Some(false)).is_empty());
        }
        assert_eq!((shop.looks[0].open, shop.given_up()), (1, 1));
        // A later scan reads that ped, wearing it: taken away, and its look
        // held until it is gone, whatever the scans say meanwhile.
        assert_eq!(shop.late([(ped(1), [1, 9])].into_iter()), [ped(1)]);
        for s in 100..130 {
            assert_eq!(shop.settle(at(s), Some(0), &Unread::NOTHING) + shop.settle(at(s), Some(0), &Unread::EVERYONE), 0);
            assert!(shop.done(at(s), |_| Some(true)).is_empty());
            shop.retire(at(s), |_| Some(true), |_| {});
        }
        assert_eq!(shop.looks[0].peds.len(), 1);
        shop.retire(at(130), |_| Some(false), |_| {});
        assert!(shop.done(at(130), |_| Some(false)).is_empty(), "kept LOOK_KEPT after it went");
        assert_eq!(shop.done(at(141), |_| Some(false)).iter().map(|l| l.name[0]).collect::<Vec<_>>(), [1]);
        // One that comes after a missed read and after the wait, before any
        // whole scan: still known by its look's name, never given back under it.
        let mut shop = given_up(2);
        shop.settle(at(0), Some(0), &Unread::NOTHING);
        assert_eq!(shop.settle(at(30), Some(0), &Unread::EVERYONE), 0);
        assert_eq!(shop.late([(ped(2), [2, 9])].into_iter()), [ped(2)]);
        assert_eq!(shop.settle(at(31), Some(0), &Unread::NOTHING), 0);
        assert!(shop.done(at(31), |_| Some(true)).is_empty());
        // A whole scan that finds nobody in it: settled then, not before.
        let mut shop = given_up(3);
        shop.settle(at(0), Some(0), &Unread::NOTHING);
        assert_eq!(shop.settle(at(30), Some(0), &Unread::EVERYONE), 0);
        assert_eq!(shop.settle(at(31), Some(0), &Unread::NOTHING), 1);
        assert_eq!(shop.done(at(31), |_| Some(false)).len(), 1);
    }

    #[test]
    fn a_lost_request_is_settled_so_the_bound_is_never_reached() {
        // Worse than can be: every request lost, a new one given up on every
        // `every` seconds (one is asked for at a time, and given up on after
        // 6 s), each on a spot of its own, of `models` models in turn, the
        // game's line empty between. The most held given up, of any one model.
        let lose = |every: u64, models: u32| {
            let start = Instant::now();
            let mut shop = Shop::default();
            let (mut most, mut most_of_one) = (0, 0);
            for s in 0..1000u32 {
                let now = start + Duration::from_secs(u64::from(s) * every);
                let place = [s as f32 * 10.0, 0.0, 30.0];
                let model = u64::from(s % models) + 1;
                assert_eq!(shop.full(model, place), None, "refused at {s}");
                let request = shop.ask([s + 1, 9, 3]);
                shop.looks.push(Look { at: place, model, ..look(s + 1) });
                not_found_in(&mut shop, request);
                // Then the turn of the game: the line is empty.
                shop.settle(now, Some(0), &Unread::NOTHING);
                shop.done(now, |_| Some(false));
                most = most.max(shop.given_up());
                most_of_one = most_of_one.max(shop.given_up_by_model().into_values().max().unwrap_or(0));
            }
            (most, most_of_one, shop.looks.len())
        };
        // One a second, over four models: 10 held, under 16, none at 4.
        let (most, of_one, held) = lose(1, 4);
        assert!(most < MOST_GIVEN_UP && of_one < MOST_GIVEN_UP_OF_ONE, "{most} {of_one}");
        assert_eq!((most, held), (LOOK_KEPT.as_secs() as usize, LOOK_KEPT.as_secs() as usize));
        // All of one model, at the pace the game allows (one each 6 s): 2.
        let (_, of_one, _) = lose(6, 1);
        assert!(of_one < MOST_GIVEN_UP_OF_ONE, "{of_one}");
    }

    /// [`not_found`] on this shop.
    fn not_found_in(shop: &mut Shop, request: u64) {
        assert!(shop.asked(request).is_some());
        shop.asking = None;
    }

    #[test]
    fn more_than_may_never_come_after_an_update_is_kept_but_takes_no_more() {
        // Handed on by a FasterMP with more given up than this one allows.
        let spread = |n: u32| Look { at: [n as f32 * 10.0, 0.0, 30.0], ..look(n) };
        let mut shop = Shop { looks: (1..=MOST_LOOKS as u32).map(spread).collect(), ..Shop::default() };
        assert!(shop.full(5, [-50.0, 0.0, 30.0]).is_some());
        assert!(shop.done(Instant::now() + Duration::from_secs(100_000), |_| Some(false)).is_empty());
        assert_eq!(shop.looks.len(), MOST_LOOKS);
    }

    #[test]
    fn those_being_taken_away_are_handed_on_with_their_tries_and_wait() {
        let wait = world::DeleteLedger::AGAIN_AFTER;
        let mut shop = given_up(1);
        shop.late([(ped(1), [1, 9])].into_iter());
        let start = Instant::now();
        let mut asked = 0;
        for i in 0..2 {
            shop.retire(start + wait * i, |_| Some(true), |_| asked += 1);
        }
        assert_eq!((asked, shop.retiring[0].tries), (2, 2));
        // Unloaded right after the second try: the next FasterMP waits out
        // the rest of the game's wait, then goes on with the tries left.
        shop.retiring[0].next = Instant::now() + wait;
        let (looks, retiring) = read(&write(&shop.looks, &shop.retiring).unwrap()).unwrap();
        assert_eq!((looks.len(), looks[0].peds[0].0), (1, ped(1)));
        assert_eq!((retiring[0].ped, retiring[0].tries), (ped(1), 2));
        let mut next = Shop { looks, retiring, ..Shop::default() };
        let now = Instant::now();
        next.retire(now, |_| Some(true), |_| asked += 1);
        assert_eq!(asked, 2, "not asked again within the game's wait");
        let mut stuck = Vec::new();
        for i in 1..=MOST_TRIES {
            stuck.extend(next.retire(now + wait * i, |_| Some(true), |_| asked += 1));
        }
        assert_eq!((asked, stuck), (MOST_TRIES, vec![ped(1)]), "the tries count across the update");
        // Its look is held for as long as it is there, after the update too.
        assert!(next.done(now + wait * 20, |_| Some(true)).is_empty());
        assert_eq!(next.done(now + wait * 30, |_| Some(false)).len(), 1);
    }

    #[test]
    fn a_look_in_use_is_never_forgotten() {
        let start = Instant::now();
        let many = MOST_ORDERS as u64 * 2;
        let mut orders: BTreeMap<u64, Order> = (0..many)
            .map(|i| (i, Order { pieces: vec![], used: start + Duration::from_secs(i), failed: None }))
            .collect();
        // The three asked for longest ago are in use.
        forget(&mut orders, |k| k < 3);
        assert_eq!(orders.len(), MOST_ORDERS);
        assert!((0..3).all(|k| orders.contains_key(&k)));
        assert!(!orders.contains_key(&3) && orders.contains_key(&(many - 1)));
        // More in use than are remembered otherwise: all stay.
        let mut orders: BTreeMap<u64, Order> =
            (0..many).map(|i| (i, Order { pieces: vec![], used: start, failed: None })).collect();
        forget(&mut orders, |_| true);
        assert_eq!(orders.len() as u64, many);
    }

    #[test]
    fn no_look_is_given_back_at_unload_and_the_next_one_has_them_all() {
        let now = Instant::now();
        let left = vec![
            Look { open: 0, peds: vec![(ped(11), now), (ped(12), now)], at: [-1.5, 0.1, 30.0], ..look(1) },
            // One of these is still on its way.
            Look { open: 2, peds: vec![(ped(13), now)], key: u64::MAX, ..look(2) },
        ];
        let mut next = Shop { looks: read(&write(&left, &[]).unwrap()).unwrap().0, ..Shop::default() };
        next.looks.iter_mut().flat_map(|l| &mut l.peds).for_each(|p| p.1 = now);
        assert_eq!(next.looks, left);
        // It comes: known as before, and the same is handed on again.
        assert_eq!(next.late([(ped(14), [2, 9])].into_iter()), [ped(14)]);
        let last = read(&write(&next.looks, &[]).unwrap()).unwrap().0;
        assert_eq!((last[1].open, last[1].peds.len()), (1, 2));
    }

    #[test]
    fn all_there_may_be_is_handed_on() {
        // The longest each word can be.
        let all: Vec<Look> = (0..MOST_LOOKS)
            .map(|_| Look {
                made: Made::from_words([u32::MAX, u32::MAX, u32::MAX, 0xffff_fff3]).unwrap(),
                key: u64::MAX,
                model: u64::MAX,
                at: [f32::from_bits(u32::MAX); 3],
                open: u32::MAX,
                peds: vec![(Guid { low: u64::MAX, high: u64::MAX }, Instant::now())],
                drained: None,
            })
            .collect();
        let retiring: Vec<Retiring> = (0..MOST_LOOKS)
            .map(|_| Retiring {
                ped: Guid { low: u64::MAX, high: u64::MAX },
                tries: MOST_TRIES,
                next: Instant::now() + world::DeleteLedger::AGAIN_AFTER,
            })
            .collect();
        let text = write(&all, &retiring).unwrap();
        // Windows takes 32,767 characters.
        assert!(text.len() < 32_767 * 3 / 4, "{}", text.len());
        let (looks, retiring) = read(&text).unwrap();
        assert_eq!((looks.len(), retiring.len()), (MOST_LOOKS, MOST_LOOKS));
    }

    #[test]
    fn what_was_left_is_read_whole_or_not_at_all() {
        assert_eq!(write(&[], &[]), None, "nothing to hand on: what is there stays");
        let good = "4;1 1 1 3 7 5 0 0 0 1 b c;r b c 2 2710";
        let (looks, retiring) = read(good).unwrap();
        assert_eq!(looks[0].peds[0].0, Guid { low: 11, high: 12 });
        assert_eq!((retiring[0].ped, retiring[0].tries), (Guid { low: 11, high: 12 }, 2));
        for bad in ["", "0", "5;1 1 1 3 7 5 0 0 0 1", "4;", "4;1 1 1 3", "4;1 1 1 3 7 5 0 0 0", "4;1 1 1 3 7 5 0 0 0 1 b", "4;1 1 1 4 7 5 0 0 0 1", "4;0 1 1 3 7 5 0 0 0 1", "4;1 1 1 3 7 5 0 0 100000000 1", "4;1 1 1 3 7 5 0 0 0 1;x", "4;1 1 1 3 7 5 0 0 0 1;r b c 2", "4;1 1 1 3 7 5 0 0 0 1;r b c 6 0", "4;1 1 1 3 7 5 0 0 0 1;r b c 2 2711", "4;1 1 1 3 7 5 0 0 0 1;r b c 2 x"] {
            assert!(read(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn what_version_3_left_is_taken_over_as_version_4() {
        let now = Instant::now();
        let left = vec![
            Look { open: 0, peds: vec![(ped(11), now)], ..look(1) },
            Look { open: 2, peds: vec![], key: u64::MAX, at: [-1.5, 0.1, 30.0], ..look(2) },
        ];
        // Version 3 was version 4 with nobody being taken away.
        let three = write(&left, &[]).unwrap().replacen('4', "3", 1);
        assert!(three.starts_with("3;"));
        let (mut looks, retiring) = read(&three).unwrap();
        looks.iter_mut().flat_map(|l| &mut l.peds).for_each(|p| p.1 = now);
        assert_eq!((looks, retiring), (left, vec![]));
        // It wrote no `r` lines: one that has them is not version 3.
        assert!(read("3;1 1 1 3 7 5 0 0 0 1;r b c 2 2710").is_none());
        // Taken over, it is handed on as version 4.
        let (taken, kept) = take_over(&three);
        assert_eq!((taken.len(), taken[0].0, kept), (1, "3", None));
        assert!(write(&taken[0].1, &[]).unwrap().starts_with("4;"));
    }

    #[test]
    fn what_versions_1_and_2_left_is_taken_over() {
        let worn = |l: &Look| (l.made.name[0], l.open, l.peds.iter().map(|p| p.0).collect::<Vec<_>>());
        // Worn by a ped; given up on (version 2 with its model and place); in
        // flight, with the people there before.
        let (two, _) = read("2;1 1 1 3 w b c;2 2 1 3 n 5 0 0 41f00000;3 3 1 3 a 5 0 0 41f00000 d e").unwrap();
        assert_eq!(two.iter().map(worn).collect::<Vec<_>>(), [(1, 0, vec![Guid { low: 11, high: 12 }]), (2, 1, vec![]), (3, 1, vec![])]);
        assert!(two.iter().all(|l| l.key == 0), "nobody asks for these again");
        assert_eq!((two[1].model, two[1].at, two[2].model), (5, [0.0, 0.0, 30.0], 5));
        let (one, _) = read("1;1 1 1 3 w b c;2 2 1 3 n;3 3 1 3 a 5 0 0 41f00000").unwrap();
        assert_eq!(one.iter().map(worn).collect::<Vec<_>>(), [(1, 0, vec![Guid { low: 11, high: 12 }]), (2, 1, vec![]), (3, 1, vec![])]);
        // A look of version 1 given up on has no place: it holds no spot.
        let shop = Shop { looks: one, ..Shop::default() };
        assert!(shop.looks[1].at.iter().all(|v| v.is_nan()));
        assert_eq!(shop.full(5, [0.0; 3]), None);
        for bad in ["1;1 1 1 3 n 5 0 0 0", "2;1 1 1 3 n", "2;1 1 1 3 w b", "2;1 1 1 3 a 5 0 0 0 d", "2;1 1 1 3 x", "2;0 1 1 3 w b c"] {
            assert!(read(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn a_look_of_version_1_with_no_model_is_looked_for_on_every_ped() {
        // Version 1 left a look given up on with no model.
        let (taken, kept) = take_over("1;2 2 1 3 n");
        assert!(kept.is_none());
        let mut shop = Shop::default();
        shop.looks.extend(taken.into_iter().flat_map(|(_, looks, _)| looks));
        assert_eq!((shop.looks[0].model, shop.looks[0].open), (ANY_MODEL, 1));
        let models: HashSet<u64> = shop.looks.iter().filter(|l| l.open > 0).map(|l| l.model).collect();
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        shop.settle(at(0), Some(0), &Unread::NOTHING);
        // A ped of some model wearing it: its look is read whatever its
        // model, so it is found, taken away, and the look held.
        let wearing = |g: Guid| Some(Some(if g == ped(1) { [2, 1] } else { [8, 8] }));
        let (found, unread) = scan(Some(vec![ped(1), ped(2)]), &models, |g| Some(g.low * 1000), wearing);
        assert_eq!(unread, Unread::NOTHING);
        assert_eq!(shop.late(found.into_iter()), [ped(1)]);
        assert_eq!(shop.settle(at(20), Some(0), &unread), 0);
        assert!(shop.done(at(20), |_| Some(true)).is_empty());
        // Another such look: a ped of any model whose look can't be read
        // could be wearing it, and the look stays.
        let (taken, _) = take_over("1;3 3 1 3 n");
        let mut shop = Shop { looks: taken.into_iter().flat_map(|(_, looks, _)| looks).collect(), ..Shop::default() };
        shop.settle(at(0), Some(0), &Unread::NOTHING);
        let (found, unread) = scan(Some(vec![ped(1)]), &models, |_| Some(77), |_| None);
        assert!(found.is_empty() && unread.blocks(ANY_MODEL));
        assert_eq!(shop.settle(at(20), Some(0), &unread), 0);
        assert!(shop.done(at(20), |_| Some(false)).is_empty());
        assert_eq!(scan(None, &models, |_| Some(77), |_| Some(None)).1, Unread::EVERYONE, "no list read");
        // Every ped read, of any model, none wearing it: given back.
        let (found, unread) = scan(Some(vec![ped(1), ped(2)]), &models, |_| None, |_| Some(None));
        assert!(found.is_empty() && unread == Unread::NOTHING, "with no model known, a ped's model isn't needed");
        assert_eq!(shop.settle(at(21), Some(0), &unread), 1);
        assert_eq!(shop.done(at(21), |_| Some(false)).iter().map(|l| l.name[0]).collect::<Vec<_>>(), [3]);
        // With models known, a ped of another model isn't read. One whose
        // model can't be read has its look read; if that can't be either, it
        // could be wearing any look.
        let five = HashSet::from([5]);
        assert_eq!(scan(Some(vec![ped(1)]), &five, |_| Some(6), |_| None), (Vec::new(), Unread::NOTHING));
        assert_eq!(scan(Some(vec![ped(1)]), &five, |_| None, |_| Some(None)), (Vec::new(), Unread::NOTHING));
        assert_eq!(scan(Some(vec![ped(1)]), &five, |_| None, |_| Some(Some([4, 4]))), (vec![(ped(1), [4, 4])], Unread::NOTHING));
        assert_eq!(scan(Some(vec![ped(1)]), &five, |_| None, |_| None), (Vec::new(), Unread::EVERYONE));
    }

    /// A look given up on, of this model, its request answered: the line was
    /// seen empty at `start`.
    fn answered(shop: &mut Shop, n: u32, model: u64, start: Instant) {
        shop.looks.push(Look { model, at: [n as f32 * 10.0, 0.0, 30.0], ..look(n) });
        let request = shop.ask([n, 9, 3]);
        not_found_in(shop, request);
        shop.settle(start, Some(0), &Unread::NOTHING);
    }

    #[test]
    fn a_ped_not_read_holds_back_only_the_looks_it_could_be_wearing() {
        let start = Instant::now();
        let later = start + LOOK_KEPT;
        let names = |looks: Vec<Made>| looks.iter().map(|l| l.name[0]).collect::<Vec<_>>();
        // One look of model 5, one of model 6, and a ped of model 5 whose look
        // can't be read: the look of 6 goes back, that of 5 stays.
        let mut shop = Shop::default();
        answered(&mut shop, 1, 5, start);
        answered(&mut shop, 2, 6, start);
        let models = HashSet::from([5, 6]);
        let model_of = |g: Guid| Some(if g == ped(1) { 5 } else { 6 });
        let made_from = |g: Guid| if g == ped(1) { None } else { Some(None) };
        let (found, unread) = scan(Some(vec![ped(1), ped(2)]), &models, model_of, made_from);
        assert!(found.is_empty());
        assert_eq!(unread.models, BTreeSet::from([5]));
        assert_eq!(shop.settle(later, Some(0), &unread), 1);
        assert_eq!(names(shop.done(later, |_| Some(false))), [2]);
        assert_eq!(shop.given_up(), 1);
        // Read at last, wearing nothing of ours: that one goes back too.
        let (_, unread) = scan(Some(vec![ped(1), ped(2)]), &models, model_of, |_| Some(None));
        assert_eq!(shop.settle(later, Some(0), &unread), 1);
        assert_eq!(names(shop.done(later, |_| Some(false))), [1]);
        // A look of version 1, with no model, and one of model 6, with a ped
        // of model 5 not read: the first could be on it and is held, the
        // second can't and goes back. Held for as long as that ped isn't read.
        let mut shop = Shop::default();
        answered(&mut shop, 3, ANY_MODEL, start);
        answered(&mut shop, 4, 6, start);
        let models = HashSet::from([ANY_MODEL, 6]);
        let (found, unread) = scan(Some(vec![ped(1), ped(2)]), &models, model_of, made_from);
        assert!(found.is_empty() && unread.blocks(ANY_MODEL) && !unread.blocks(6));
        assert_eq!(shop.settle(later, Some(0), &unread), 1);
        assert_eq!(names(shop.done(later, |_| Some(false))), [4]);
        for s in 1..100 {
            assert_eq!(shop.settle(later + Duration::from_secs(s), Some(0), &unread), 0);
        }
        assert_eq!((shop.looks[0].made.name[0], shop.looks[0].open), (3, 1));
        // A ped whose model and look can't be read could be wearing either.
        let mut shop = Shop::default();
        answered(&mut shop, 5, 6, start);
        let (_, unread) = scan(Some(vec![ped(1)]), &HashSet::from([6]), |_| None, |_| None);
        assert_eq!(shop.settle(later, Some(0), &unread), 0);
    }

    #[test]
    fn at_the_limit_lost_requests_settle_and_new_looks_are_taken_again() {
        // Model 5's people never come, and a ped of model 5 can't be read:
        // its looks can't settle. Every other ped is read.
        let start = Instant::now();
        let later = start + LOOK_KEPT;
        let elsewhere = [-50.0, 0.0, 30.0];
        let models = HashSet::from([ANY_MODEL, 5, 6]);
        let model_of = |g: Guid| Some(if g == ped(1) { 5 } else { 6 });
        let made_from = |g: Guid| if g == ped(1) { None } else { Some(None) };
        let (found, unread) = scan(Some(vec![ped(1), ped(2)]), &models, model_of, made_from);
        assert!(found.is_empty() && unread.blocks(5) && unread.blocks(ANY_MODEL) && !unread.blocks(6));
        // Model 5 fills its share, beside a look of version 1 (no model): its
        // new looks are refused, and the log says why. Model 6 is not.
        let mut shop = Shop::default();
        answered(&mut shop, 99, ANY_MODEL, start);
        for n in 1..=MOST_GIVEN_UP_OF_ONE as u32 {
            assert_eq!(shop.full(5, elsewhere), None, "refused at {n}");
            answered(&mut shop, n, 5, start);
        }
        let why = shop.full(5, elsewhere).expect("refused");
        assert!(why.contains("of this model never came") && why.contains("other models go on"), "{why}");
        assert_eq!(shop.full(6, elsewhere), None);
        // A person of model 6 is asked for and never comes either: that look
        // settles and goes back, those of 5 and the version 1 one stay held
        // however long that ped isn't read.
        answered(&mut shop, 50, 6, start);
        assert_eq!(shop.settle(later, Some(0), &unread), 1);
        assert_eq!(shop.done(later, |_| Some(false)).iter().map(|l| l.name[0]).collect::<Vec<_>>(), [50]);
        for s in 1..100 {
            assert_eq!(shop.settle(later + Duration::from_secs(s), Some(0), &unread), 0);
        }
        assert_eq!(shop.given_up(), MOST_GIVEN_UP_OF_ONE + 1);
        assert!(shop.full(5, elsewhere).is_some());
        // Another of model 6 is taken, and comes.
        assert_eq!(shop.full(6, elsewhere), None);
        let request = shop.ask([60, 9, 3]);
        shop.looks.push(Look { at: elsewhere, model: 6, ..look(60) });
        shop.worn_by(request, ped(3));
        assert_eq!(shop.given_up(), MOST_GIVEN_UP_OF_ONE + 1);
        // Once that ped of 5 is read, wearing nothing of ours, the looks of 5
        // and of version 1 settle and go back, and model 5 is taken again.
        let (_, unread) = scan(Some(vec![ped(1), ped(2)]), &models, model_of, |_| Some(None));
        assert_eq!(shop.settle(later, Some(0), &unread), MOST_GIVEN_UP_OF_ONE + 1);
        assert_eq!(shop.done(later, |_| Some(false)).len(), MOST_GIVEN_UP_OF_ONE + 1);
        assert_eq!((shop.given_up(), shop.full(5, elsewhere)), (0, None));
        let request = shop.ask([70, 9, 3]);
        shop.looks.push(Look { at: elsewhere, ..look(70) });
        shop.worn_by(request, ped(4));
        assert_eq!((shop.looks.len(), shop.given_up()), (2, 0));

        // All 16 of one model, left by an earlier FasterMP: they stay held,
        // that model is refused, the others are not.
        let spread = |n: u32, model: u64| Look { at: [n as f32 * 10.0, 0.0, 30.0], model, ..look(n) };
        let shop = Shop { looks: (1..=MOST_GIVEN_UP as u32).map(|n| spread(n, 5)).collect(), ..Shop::default() };
        assert_eq!(shop.given_up(), MOST_GIVEN_UP);
        assert!(shop.full(5, elsewhere).is_some());
        assert_eq!(shop.full(6, elsewhere), None);
        // Every model is refused only once four models each hold their 4.
        let four = |n: u32| spread(n, 5 + u64::from(n) / MOST_GIVEN_UP_OF_ONE as u64);
        let mut shop = Shop { looks: (0..MOST_GIVEN_UP as u32 - 1).map(four).collect(), ..Shop::default() };
        assert_eq!(shop.full(9, elsewhere), None);
        shop.looks.push(four(MOST_GIVEN_UP as u32 - 1));
        let why = shop.full(9, elsewhere).expect("refused");
        assert!(why.contains("never came") && !why.contains("of this model"), "{why}");
    }

    #[test]
    fn what_can_not_be_read_is_kept_not_taken_and_handed_on() {
        let ours = write(&[look(1)], &[]).unwrap();
        // Of an unknown version: nothing taken, all of it kept as it was.
        let (taken, kept) = take_over("9;what a later FasterMP wrote");
        assert!(taken.is_empty());
        assert_eq!(kept.as_deref(), Some("9;what a later FasterMP wrote"));
        // Beside one that can be read: that one is taken, the other kept.
        let left = format!("9;x\n{ours}\n4;broken");
        let (taken, kept) = take_over(&left);
        assert_eq!((taken.len(), taken[0].1.len()), (1, 1));
        assert_eq!(kept.as_deref(), Some("9;x\n4;broken"));
        // At unload it is left again, before this one's looks.
        assert_eq!(hand_on(kept.as_deref(), &ours), [format!("9;x\n4;broken\n{ours}")]);
        assert_eq!(hand_on(None, &ours), [ours.clone()]);
    }

    #[test]
    fn what_was_left_unread_is_kept_however_long_it_is() {
        let ours = write(&[look(1)], &[]).unwrap();
        // Too long to go beside ours, and even longer than one part: kept
        // whole, in a part of its own, ours in the next.
        let long = "9;".to_owned() + &"x".repeat(MOST_LEFT);
        let parts = hand_on(Some(&format!("9;a\n{long}\n9;b")), &ours);
        assert_eq!(parts, ["9;a".to_owned(), long.clone(), format!("9;b\n{ours}")]);
        // Read back part after part: ours is taken, all the rest kept as it was.
        let all = parts.join("\n");
        let (taken, kept) = take_over(&all);
        assert_eq!((taken.len(), taken[0].1.len()), (1, 1));
        assert_eq!(kept, Some(format!("9;a\n{long}\n9;b")));
        // As many full records as come: none is cut or dropped.
        let full = write(&(1..=MOST_LOOKS as u32).map(look).collect::<Vec<_>>(), &[]).unwrap();
        let records: Vec<String> = (0..10).map(|i| format!("9;{i}{}", &full[1..])).collect();
        let parts = pack(records.iter().map(String::as_str));
        assert!(parts.len() > 1 && parts.iter().all(|p| p.len() <= MOST_LEFT));
        assert_eq!(parts.join("\n"), records.join("\n"));
    }

    #[test]
    fn what_was_left_goes_over_as_many_variables_as_it_needs_and_no_more() {
        assert_eq!((left_name(0), left_name(1), left_name(2)), (LEFT.to_owned(), format!("{LEFT}_2"), format!("{LEFT}_3")));
        // The only test that works on these variables.
        let parts: Vec<String> = ["9;a", "9;b", "9;c"].map(str::to_owned).into();
        set_left(&parts);
        assert_eq!(left().as_deref(), Some("9;a\n9;b\n9;c"));
        // Fewer parts after: none of the old ones is left behind them.
        set_left(&parts[..1]);
        assert_eq!(left().as_deref(), Some("9;a"));
        assert!(std::env::var_os(left_name(1)).is_none() && std::env::var_os(left_name(2)).is_none());
        set_left(&[]);
        assert_eq!(left(), None);
    }
}
