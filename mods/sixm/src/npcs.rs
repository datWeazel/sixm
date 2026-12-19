//! The world's people and cars, one version for everyone (`REPLICATION.md`).
//!
//! No server can simulate the title's world, so as in OneSync a game does:
//! every spot has exactly one player in charge of it ([`authority`]), the
//! earliest player near it, else the nearest. A game shares what it made in
//! its own spots (each person, and each car with or without a driver) and
//! removes local duplicates only once a remote replica has actually arrived,
//! showing the others' in their place ([`crate::puppets::tick_npcs`]). What
//! is shared stays its sharer's until they go far. A hit on a clone is an
//! impact for its owner's game, which applies it through the game's own
//! damage path, so everyone sees the reaction.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use larp_mod_api::natives as n;
use larp_mod_api::{Args, Guid, Mod, Vector3, game};
use larp_net::{Client, EntityRef, Impact, ObjectKind, PlayerState, View, flags};

use crate::{puppets, world};

mod street;

/// How often the leader looks for people to share, and a follower for its
/// own people to clear.
const SCAN_EVERY: Duration = Duration::from_millis(500);
/// The most of our own people and cars removed in one look.
const CLEAR_MOST: usize = 16;
const CLEAR_CARS_MOST: usize = 10;
/// The earliest player within this (m) of a spot is in charge of it.
const CHARGE: f32 = 150.0;
/// Our things are shared while another player is within this (m) of them.
const SEEN: f32 = 450.0;
/// How often an NPC's state goes out.
const SEND_EVERY: Duration = Duration::from_millis(100);
/// People within this (m) of our player are shared.
const SHARE_RADIUS: f32 = 90.0;
/// A share the server did not answer by then is given up.
const PENDING_WAIT: Duration = Duration::from_secs(5);
/// Retry only if the authoritative object list still owns the object after
/// the transport's five-second duplicate suppression interval.
const REMOVE_RETRY: Duration = Duration::from_secs(6);
const OBSERVER_GRACE: Duration = Duration::from_secs(6);
/// The most NPCs we share at once (the server allows 48).
const MAX_SHARED: usize = 40;
/// A dead NPC is shared this long, then let go.
const DEAD_KEEP: Duration = Duration::from_secs(20);

/// While traffic is shared: the most people shared at once and drivers among
/// them (the server allows 96), and the wider radii cars need.
const MAX_TRAFFIC: usize = 40;
const MAX_ALL: usize = 90;
const TRAFFIC_SHARE_RADIUS: f32 = 200.0;
const MOVING_SHARE_RADIUS: f32 = larp_net::server::RELEVANT;
const MAX_NEW_FOOT_PER_SCAN: usize = 6;
const MAX_NEW_MOVING_PER_SCAN: usize = 4;

/// Suppression is not proof of replacement. Keep a native car until a
/// same-model shared replica is actually present, even on a follower.
pub(crate) fn can_retire_duplicate(following: bool, ours: bool, matched: bool) -> bool {
    (following || !ours) && matched
}

#[test]
fn followed_area_does_not_retire_unreplaced_traffic() {
    assert!(!can_retire_duplicate(true, false, false));
    assert!(!can_retire_duplicate(false, false, false));
    assert!(can_retire_duplicate(true, true, true));
    assert!(can_retire_duplicate(false, false, true));
    assert!(!can_retire_duplicate(false, true, true));
}
/// A driver's state goes out as often as a player's.
const SEND_CAR_EVERY: Duration = Duration::from_millis(50);
/// With no other player within this (m) of it, an entity is sent less often.
const WATCHED: f32 = 100.0;
const SEND_UNWATCHED_EVERY: Duration = Duration::from_millis(200);

fn share_radius() -> f32 {
    if traffic() { TRAFFIC_SHARE_RADIUS } else { SHARE_RADIUS }
}

/// Whether another player is close enough to `at` to see it move.
fn watched(view: &View, at: Vector3) -> bool {
    view.states.values().any(|(s, _)| at.distance(Vector3::new(s.pos[0], s.pos[1], s.pos[2])) < WATCHED)
}

/// Whether the server wants traffic shared.
static TRAFFIC: AtomicBool = AtomicBool::new(true);

/// Whether our own people and cars are removed where another game is in
/// charge (`mod sixm clearing off`), to tell its faults apart.
static CLEARING: AtomicBool = AtomicBool::new(true);

pub fn set_clearing(on: bool) -> String {
    CLEARING.store(on, Ordering::Relaxed);
    format!("clearing our own people and cars: {on}")
}

pub fn clearing() -> bool {
    CLEARING.load(Ordering::Relaxed)
}

/// Ghost cars are taken away (`crate::ghost_cars`) unless turned off.
static GHOSTS: AtomicBool = AtomicBool::new(true);

pub fn set_ghosts(on: bool) -> String {
    GHOSTS.store(on, Ordering::Relaxed);
    format!("taking away ghost cars (empty, moving near us): {on}")
}

/// An NPC our game culled is offered to another game that sees it, unless
/// turned off (then it goes for everyone, as before).
static HANDOVER: AtomicBool = AtomicBool::new(true);

pub fn set_handover(on: bool) -> String {
    HANDOVER.store(on, Ordering::Relaxed);
    format!("NPCs our game culls go on in another game that sees them: {on}")
}

pub fn set_traffic(on: bool) {
    TRAFFIC.store(on, Ordering::Relaxed);
}

fn traffic() -> bool {
    TRAFFIC.load(Ordering::Relaxed)
}

/// The shared NPCs this game runs: object id and ped, the living ones.
pub fn running() -> Vec<(u32, Guid)> {
    with(|s| s.mine.iter().filter(|(_, x)| x.dead_since.is_none() && x.remove_requested.is_none()).map(|(id, x)| (*id, x.guid)).collect())
}

struct Mine {
    /// It was driving when last sent.
    driving: bool,
    guid: Guid,
    last_sent: Option<Instant>,
    dead_since: Option<Instant>,
    /// Keep the GUID claimed until the server removes or transfers this ID.
    remove_requested: Option<Instant>,
    looks_sender: crate::vehicle_looks::LocalVehicleLooksTracker,
}

impl Mine {
    fn ask_remove(&mut self, now: Instant) -> bool {
        if self.remove_requested.is_some_and(|at| now.saturating_duration_since(at) < REMOVE_RETRY) {
            return false;
        }
        self.remove_requested = Some(now);
        true
    }
}

#[derive(Default)]
struct Npcs {
    next_tag: u32,
    /// Shares asked for, by tag: the ped and when.
    pending: HashMap<u32, (Guid, Instant, u64, [f32;3])>,
    /// Our shared NPCs, by object id.
    mine: BTreeMap<u32, Mine>,
    scanned: Option<Instant>,
    seq: u32,
    start: Option<Instant>,
    /// Our own people cleared as a follower, NPCs taken over, shares made.
    cleared: u32,
    taken: u32,
    shared: u32,
    coverage: Option<Coverage>,
    local_walkers: street::Scan,
    vehicle_source: Option<u32>,
    /// The assigned street source and when it was first assigned.
    source_since: Option<(u32, Instant)>,
    last_coverage_report: Option<Instant>,
    /// Empty cars moving near us, and when they were last looked at.
    ghosts: crate::ghost_cars::Watch,
    ghosts_looked: Option<Instant>,
    /// Ghost cars taken away since the start.
    ghosts_gone: u32,
    /// Due ghost cars kept for a reason (`crate::ghost_cars::refusal`), each
    /// logged once while it stays near us; and how many were kept.
    ghosts_kept: std::collections::HashSet<Guid>,
    ghosts_kept_count: u32,
}

static NPCS: Mutex<Option<Npcs>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Npcs) -> R) -> R {
    let mut g = NPCS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Npcs::default))
}

/// Whether `g` is one of our shared NPCs (or asked to be).
pub fn is_shared(g: Guid) -> bool {
    with(|s| s.is_shared(g))
}

impl Npcs {
    fn is_shared(&self, g: Guid) -> bool {
        self.mine.values().any(|m| m.guid == g) || self.pending.values().any(|(p, ..)| *p == g)
    }

    fn refresh_owned(&mut self, ours: &[(u32, u32)]) {
        self.mine.retain(|id, _| ours.iter().any(|(o, _)| o == id));
    }
}

/// Continue sharing through brief packet loss for a last-known nearby peer,
/// but never assume that a roster-only or long-stale peer is nearby.
fn no_observer(at: Vector3, positions: impl Iterator<Item = ([f32; 3], Duration)>) -> bool {
    !positions.into_iter().any(|(p, age)| age <= OBSERVER_GRACE && (p[0] - at.x).hypot(p[1] - at.y) < SEEN)
}

// Effective (traffic, people), not just the two hold flags: hosts can
// change either ceiling while we stay on the same population source.
type Caps = (f32, f32);
const STOCK: Caps = (1.0, 1.0);
#[derive(Clone, Copy)]
struct Lane {
    sent: Option<f32>,
    failed: Option<(f32, Instant)>,
}

impl Lane {
    const NEW: Self = Self { sent: None, failed: None };

    fn due(&self, target: f32, now: Instant, force: bool) -> bool {
        self.sent != Some(target) && (force || self.failed.is_none_or(|(value, at)|
            value != target || now.saturating_duration_since(at) >= Duration::from_millis(250)))
    }

    fn record(&mut self, target: f32, now: Instant, dispatched: bool) {
        self.sent = dispatched.then_some(target);
        self.failed = (!dispatched).then_some((target, now));
    }
}

static HELD: Mutex<[Lane; 2]> = Mutex::new([Lane::NEW; 2]);

fn population_caps(free: bool, world: Option<larp_net::World>, traffic: bool, people: bool) -> Caps {
    if !free { return STOCK; }
    let w = world.unwrap_or_default();
    if !w.ambient { return (0.0, 0.0); }
    (
        if traffic { 0.0 } else { w.traffic.map_or(1.0, |d| d.value() as f32) },
        if people { 0.0 } else { w.people.map_or(1.0, |d| d.value() as f32) },
    )
}

fn hold_population(m: &Mod, next: Caps, force: bool) {
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    let targets = [next.0, next.1];
    let request = [0, 1].map(|i| held[i].due(targets[i], now, force).then_some(targets[i]));
    if request == [None, None] { return; }
    let result = world::ambient_caps(m, request[0], request[1]);
    for (lane, value) in result.into_iter().enumerate() {
        if let Some(ok) = value {
            held[lane].record(targets[lane], Instant::now(), ok);
        }
    }
}

/// The game's own street police (`SET_CREATE_RANDOM_COPS`), as last set by us:
/// `None` while the game's own choice stands. Only a change is sent, and while
/// they are off it is said again every second, in case a game script turned
/// them back on.
static COPS: Mutex<Option<(bool, Instant)>> = Mutex::new(None);
const COPS_AGAIN: Duration = Duration::from_secs(1);

/// Whether the game may make police: only a free roam server that said
/// `cops = false` stops it.
fn street_cops(world: Option<larp_net::World>) -> bool {
    world.is_none_or(|w| w.cops != Some(false))
}

fn cops_due(held: Option<(bool, Instant)>, on: bool, now: Instant) -> bool {
    match held {
        None => !on,
        Some((sent, at)) => sent != on || (!on && now.saturating_duration_since(at) >= COPS_AGAIN),
    }
}

fn hold_cops(m: &Mod, on: bool) {
    let mut held = COPS.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    if !cops_due(*held, on, now) { return; }
    // A failed call leaves the record as it was: the next tick tries again.
    if m.call(n::SET_CREATE_RANDOM_COPS, &Args::new().bool(on)).is_some() {
        *held = (!on).then_some((false, now));
    }
}

/// The game's police: the `COP` relationship group, as GTA V numbered it
/// (joaat "COP"). Read live on 1.0.2.1 with `copprobe` inside a police
/// station: the officers there, and nobody else, were in it.
const COP_GROUP: u32 = 0xA49E_591C;
const COP_SWEEP_EVERY: Duration = Duration::from_millis(400);
/// At most this many people and cars together go a sweep (a car with two
/// officers is three): the retirement queue takes them a few at a time
/// (puppets::retire_car).
const COP_SWEEP_MOST: usize = 6;
static COP_SWEPT: Mutex<Option<Instant>> = Mutex::new(None);
/// At most this many police go in a minute, nearest first. Where the game
/// keeps putting guards back (a prison), the sweep took about 1,200 in three
/// minutes (2026-12-18); past this, those further away wait, so whoever is
/// close to the player still goes.
const COP_TAKES_PER_MINUTE: usize = 40;
const COP_MINUTE: Duration = Duration::from_secs(60);
static COP_TAKES: Mutex<Vec<Instant>> = Mutex::new(Vec::new());

/// The minute's budget: how many more police may go this minute, given when
/// the last ones went. Separate from the sweep's own (`sweep_room`).
fn minute_room(takes: &[Instant], now: Instant) -> usize {
    let recent = takes.iter().filter(|&&t| now.saturating_duration_since(t) < COP_MINUTE).count();
    COP_TAKES_PER_MINUTE.saturating_sub(recent)
}

/// The sweep's budget: at most `COP_SWEEP_MOST` a sweep (the retirement queue
/// takes them a few at a time), and never more than the minute has left.
fn sweep_room(minute: usize) -> usize {
    minute.min(COP_SWEEP_MOST)
}

/// Reads the minute's budget, dropping takes older than a minute.
fn minute_room_now(now: Instant) -> usize {
    let mut t = COP_TAKES.lock().unwrap_or_else(|e| e.into_inner());
    t.retain(|&w| now.saturating_duration_since(w) < COP_MINUTE);
    minute_room(&t, now)
}

#[test]
fn the_sweep_slows_down_past_its_minute_limit() {
    let now = Instant::now();
    assert_eq!(minute_room(&[], now), COP_TAKES_PER_MINUTE);
    let busy = vec![now; COP_TAKES_PER_MINUTE - 2];
    assert_eq!(minute_room(&busy, now), 2);
    let full = vec![now; COP_TAKES_PER_MINUTE];
    assert_eq!(minute_room(&full, now), 0);
    // A minute on, those no longer count.
    assert_eq!(minute_room(&full, now + COP_MINUTE), COP_TAKES_PER_MINUTE);
    // The two budgets apart: a sweep takes at most its own, whatever the minute has.
    assert_eq!(sweep_room(COP_TAKES_PER_MINUTE), COP_SWEEP_MOST);
    assert_eq!(sweep_room(2), 2, "the minute nearly spent: only what it has");
    assert_eq!(sweep_room(0), 0);
}
/// How long the last sweep took, and the longest since the game started: for
/// `copprobe`, to check the cost in a busy place.
static COP_SWEEP_TIME: Mutex<(Duration, Duration)> = Mutex::new((Duration::ZERO, Duration::ZERO));

/// Posts: spots where the game puts police back as soon as they go. The
/// prison in Hamlet has its guards at scenario posts (population type 4): the
/// game makes a new guard at the post within moments of one being taken, and
/// taking them over and over (150 times in 25 s on 2026-12-18) ended with the
/// game crashing on one already gone. Left there, they arrested and shot a
/// player in the yard, whatever group or police setting they were given.
///
/// So a spot refilled soon after a take is a post, and a guard there is
/// calmed instead of taken: put in the street's group (`REL_GROUP_STREET`)
/// with his reactions blocked. He stays, so the post isn't refilled and the
/// sweep has nothing to take again. Only posts seen refilling are; elsewhere
/// police are taken. Calming can't be undone exactly (event blocking can't be
/// read on this game), so a calmed guard is never put back: when police are
/// allowed again, or this game leaves, those this game calmed are taken, at
/// most `COP_TAKES_PER_MINUTE` a minute and nearest first, and the game makes
/// normal guards there (traidy2222's review, 2026-12-18). Past the minute's
/// limit, police within `CALM_WITHIN` are calmed the same way.
const POST_NEAR: f32 = 4.0;
const POST_SOON: Duration = Duration::from_secs(20);
/// Posts farther than this are forgotten (and found again on the way back).
const POST_KEPT_WITHIN: f32 = 600.0;

/// A police officer on foot the sweep took: where, when, in which sweep, and who.
#[derive(Clone, Copy)]
struct Take {
    at: Vector3,
    when: Instant,
    sweep: u64,
    who: Guid,
}
struct Posts {
    /// Counts the sweeps, so "seen first in a later sweep" can be told.
    sweep: u64,
    taken: Vec<Take>,
    /// The sweep each officer on foot was first seen in.
    seen: Vec<(Guid, u64)>,
    posts: Vec<Vector3>,
    /// Guards this game calmed: only these are taken when police are allowed
    /// again, never anyone the game put there later.
    calmed: Vec<Calmed>,
}
static POSTS: Mutex<Posts> =
    Mutex::new(Posts { sweep: 0, taken: Vec::new(), seen: Vec::new(), posts: Vec::new(), calmed: Vec::new() });

// `POSTS` is never held while the game is called: what a sweep needs is
// copied out, the game asked, and the result written back.
fn posts() -> std::sync::MutexGuard<'static, Posts> {
    POSTS.lock().unwrap_or_else(|e| e.into_inner())
}

fn at_post(posts: &[Vector3], at: Vector3) -> bool {
    posts.iter().any(|p| p.distance(at) <= POST_NEAR)
}

/// The `most` nearest, nearest first; unread distances (negative) go last.
/// Picks them without sorting the rest.
fn nearest(mut all: Vec<(f32, Guid)>, most: usize) -> Vec<Guid> {
    let key = |d: f32| if d < 0.0 { f32::MAX } else { d };
    if all.len() > most {
        all.select_nth_unstable_by(most, |a, b| key(a.0).total_cmp(&key(b.0)));
        all.truncate(most);
    }
    all.sort_by(|a, b| key(a.0).total_cmp(&key(b.0)));
    all.into_iter().map(|(_, g)| g).collect()
}

/// Keeps when each officer still there was first seen, notes new ones in
/// this sweep, and forgets those gone.
fn note_seen(seen: &mut Vec<(Guid, u64)>, there: &[Guid], sweep: u64) {
    seen.retain(|(g, _)| there.contains(g));
    for &g in there {
        if !seen.iter().any(|(s, _)| *s == g) { seen.push((g, sweep)); }
    }
}

/// Notes a post, at most `POSTS_MOST`; whether it was noted.
fn note_post(posts: &mut Vec<Vector3>, at: Vector3) -> bool {
    if posts.len() >= POSTS_MOST { return false; }
    posts.push(at);
    true
}

/// A refill is a new officer near a recent take: first seen in a sweep after
/// the take, with the one taken gone or on its way out. Two officers standing
/// near each other in the same sweep are not a refill, nor is one seen while
/// the taken one is still at its post.
fn refilled(taken: &[Take], at: Vector3, now: Instant, first_seen: u64, gone: impl Fn(Guid) -> bool) -> bool {
    taken.iter().any(|t| t.at.distance(at) <= POST_NEAR
        && now.saturating_duration_since(t.when) <= POST_SOON
        && first_seen > t.sweep
        && gone(t.who))
}

/// Whether an officer the sweep took is gone, for telling a refill: gone from
/// the game, or on its way out (retired: the removal is gradual, and a post
/// put a new guard there while the old one still existed).
fn taken_gone(m: &Mod, g: Guid) -> bool {
    puppets::retired(g) || world::existence(m, g) == Some(false)
}

/// What the sweep does with an officer on foot.
#[derive(Debug, PartialEq, Eq)]
enum AtPost {
    /// Taken (and the take noted).
    Take,
    /// A refill at a new spot: it becomes a post, and this guard is calmed.
    NewPost,
    /// At a known post: calmed.
    Calm,
}

fn at_post_decision(known_post: bool, refill: bool) -> AtPost {
    match (known_post, refill) {
        (true, _) => AtPost::Calm,
        (false, true) => AtPost::NewPost,
        (false, false) => AtPost::Take,
    }
}

/// The street's people: a calmed guard goes in with them. Left in `COP`, the
/// prison's tower guards opened fire on a player in the yard; in the group the
/// player is liked by (world::REL_GROUP_FRIEND) they walked after the player
/// like companions (2026-12-18).
const REL_GROUP_STREET: u32 = 0x7669_4550;

/// A guard this game calmed: who, his model (an id the game gives someone
/// else later isn't him), and whether his removal has begun.
#[derive(Clone, Copy)]
struct Calmed {
    who: Guid,
    model: u64,
    going: bool,
}

/// At most this many calmed at once, so a huge crowd can't grow the list
/// without end. Past it, police are left as they are (said in the log).
const CALM_MOST: usize = 64;
/// Past the minute's limit, police within this of the player are calmed
/// instead of left as they are, nearest first: left, one on the ground at a
/// state prison shot the player and the rest joined in (2026-12-18).
const CALM_WITHIN: f32 = 100.0;
/// Two budgets, kept apart: removals (`COP_TAKES_PER_MINUTE`, shared by the
/// sweep and the swap back) and calming (`CALM_MOST` at once, at most
/// `CALM_PER_SWEEP` a sweep). Calming takes nobody, so it never spends a removal.
const CALM_PER_SWEEP: usize = 8;
/// Discovery is bounded too: a sweep looks at the nearest `SWEEP_LOOKS`
/// officers, and at most `POSTS_MOST` posts are kept.
const SWEEP_LOOKS: usize = 24;
/// First-seen history is kept for the nearest this many officers, so it
/// outlasts the shortlist but stays bounded.
const SEEN_MOST: usize = 96;
const POSTS_MOST: usize = 64;
static CALM_FULL_SAID: Mutex<Option<Instant>> = Mutex::new(None);

/// What the sweep does with an officer it would take.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Plan {
    Take,
    Calm,
    Leave,
}

/// Whether an officer is calmed at once, outside both budgets: fighting, and
/// within `CALM_WITHIN` of the player (negative: distance unread).
fn calm_at_once(d: f32, fighting: bool) -> bool {
    fighting && (0.0..=CALM_WITHIN).contains(&d)
}

/// `gone` taken so far this sweep; `sweep` this sweep's budget and `minute`
/// what the minute had left when the sweep began, kept apart: only once the
/// minute is spent is anyone calmed. A sweep that has used its own budget
/// while the minute has more leaves the rest for the next sweep (traidy2222's
/// review). `calmed` calmed so far this sweep, `d` the distance to the
/// player (negative when unread).
fn plan(gone: usize, sweep: usize, minute: usize, calmed: usize, d: f32) -> Plan {
    if gone < sweep {
        Plan::Take
    } else if gone < minute {
        Plan::Leave
    } else if calmed < CALM_PER_SWEEP && (0.0..=CALM_WITHIN).contains(&d) {
        Plan::Calm
    } else {
        Plan::Leave
    }
}

/// Calms `g` (with `POSTS` not held) and notes him for taking later.
/// `stop` also ends what he is doing: police calmed past the minute's limit
/// may be fighting already, and blocking only stops new reactions (one with
/// a rifle kept shooting, 2026-12-18). A guard at a post keeps his post
/// unless he is fighting: one put back at a post during a fight came out
/// shooting (2026-12-18).
fn calm_guard(m: &Mod, g: Guid, player: Guid, stop: bool) -> bool {
    if is_calmed(g) || !unclaimed(g, player) { return false; }
    if posts().calmed.len() >= CALM_MOST {
        let mut said = CALM_FULL_SAID.lock().unwrap_or_else(|e| e.into_inner());
        if said.is_none_or(|t| t.elapsed() >= Duration::from_secs(10)) {
            m.log(&format!("cops: {CALM_MOST} calmed already, the most at once: police left as they are"));
            *said = Some(Instant::now());
        }
        return false;
    }
    if world::existence(m, g) != Some(true) { return false; }
    let Some(model) = world::model_of(m, g) else { return false };
    if !world::set_group(m, g, REL_GROUP_STREET) { return false; }
    world::block_events(m, g, true);
    // Read again just before: the game may have removed him meanwhile.
    if (stop || world::in_combat(m, g))
        && unclaimed(g, player)
        && same_guard(world::existence(m, g), world::model_of(m, g), model)
    {
        world::end_tasks(m, g);
    }
    let mut p = posts();
    if !p.calmed.iter().any(|c| c.who == g) { p.calmed.push(Calmed { who: g, model, going: false }); }
    true
}

/// Whether nothing else has a claim on `g`, read from sixm's own lists just
/// before any change to him: not a player or one another player's game runs
/// (puppets), not going already, not a shared object, not something sixm or
/// a resource made (`is_ours`), not one of the shared crowd.
fn unclaimed(g: Guid, player: Guid) -> bool {
    !claimed_elsewhere(g, player) && !puppets::retired(g)
}

/// Whether something other than this sweep has a claim on `g`: a player, one
/// another player's game runs, a shared object, something sixm or a resource
/// made, or one of the shared crowd.
fn claimed_elsewhere(g: Guid, player: Guid) -> bool {
    g == player
        || crate::skin::is_own(g)
        || puppets::player_of(g).is_some()
        || puppets::is_puppet(g)
        || crate::objects::is_object(g)
        || crate::is_ours(g)
        || is_shared(g)
}

/// Whether an id still holds the guard noted: there, and the same model.
fn same_guard(exists: Option<bool>, model: Option<u64>, noted: u64) -> bool {
    exists == Some(true) && model == Some(noted)
}

/// Whether `g` is a guard this game calmed.
fn is_calmed(g: Guid) -> bool {
    posts().calmed.iter().any(|c| c.who == g)
}

/// What becomes of a calmed guard's entry when police are allowed again.
#[derive(Debug, PartialEq, Eq)]
enum Next {
    /// Gone (his removal is confirmed), or the id is someone else's now.
    Forget,
    /// Unread, or his removal is queued but not confirmed: kept, read again.
    /// Unread polls never drop him or his place in the queue.
    Wait,
    Take,
    /// Going, read to be still there and the same guard, but the removal
    /// queue no longer holds him: taken again.
    Retry,
    /// Claimed since by something else (a resource, the shared crowd, a
    /// shared object, another player's game): never taken by the swap back.
    /// He is forgotten and left exactly as he is, calm included: whatever
    /// claimed him owns him now, and calming can't be undone exactly (event
    /// blocking can't be read here), so nothing more is written to him.
    HandOver,
}

/// `queued`: whether the removal queue holds him now (puppets::retired);
/// `claimed`: whether something else has a claim on him ([`claimed_elsewhere`]).
fn calmed_next(exists: Option<bool>, model: Option<u64>, queued: bool, claimed: bool, c: Calmed) -> Next {
    match (exists, model) {
        (Some(false), _) => Next::Forget,
        (Some(true), Some(m)) if m != c.model => Next::Forget,
        // Already in the removal queue, it goes on; otherwise he is theirs.
        (Some(true), Some(_)) if claimed && !queued => Next::HandOver,
        (Some(true), Some(_)) if !c.going => Next::Take,
        (Some(true), Some(_)) if !queued => Next::Retry,
        _ => Next::Wait,
    }
}

/// Police are allowed again, or this game leaves: the guards this game calmed
/// are taken, nearest first and within the minute's limit, so a prison isn't
/// emptied in one frame. An entry is forgotten only once the guard is
/// confirmed gone. Called every tick until none is left.
fn replace_calmed(m: &Mod) {
    let calmed = posts().calmed.clone();
    if calmed.is_empty() { return; }
    let player = game::player_ped(m).unwrap_or_default();
    let here = game::coords(m, player);
    let mut ready: Vec<(f32, Guid)> = Vec::new();
    let mut forget: Vec<Guid> = Vec::new();
    for c in calmed {
        let claimed = claimed_elsewhere(c.who, player);
        match calmed_next(world::existence(m, c.who), world::model_of(m, c.who), puppets::retired(c.who), claimed, c) {
            Next::Forget => forget.push(c.who),
            Next::HandOver => {
                m.log("cops: a calmed guard was claimed by something else since: left as he is, not taken");
                forget.push(c.who);
            }
            Next::Wait => {}
            Next::Take | Next::Retry => {
                let d = match (here, game::coords(m, c.who)) { (Some(a), Some(b)) => a.distance(b), _ => f32::MAX };
                ready.push((d, c.who));
            }
        }
    }
    ready.sort_by(|a, b| a.0.total_cmp(&b.0));
    let now = Instant::now();
    let room = sweep_room(minute_room_now(now));
    // Marked going only once the removal queue holds him.
    // Claims read again just before each removal.
    let going: Vec<Guid> = ready
        .iter()
        .take(room)
        .map(|&(_, g)| g)
        .filter(|&g| !claimed_elsewhere(g, player) && delete_ambient(m, g))
        .collect();
    if !going.is_empty() {
        COP_TAKES.lock().unwrap_or_else(|e| e.into_inner()).extend(std::iter::repeat_n(now, going.len()));
        m.log(&format!("cops: took {} calmed guards for the game to replace ({} more to go)", going.len(), ready.len() - going.len()));
    }
    let mut p = posts();
    p.calmed.retain(|c| !forget.contains(&c.who));
    // Going only for those queued now; one that was going but isn't queued
    // any more (Retry, not taken this time) is back to waiting for a turn.
    for c in p.calmed.iter_mut() {
        c.going = if going.contains(&c.who) { true } else { c.going && !ready.iter().any(|&(_, g)| g == c.who) };
    }
}

/// The police are allowed again, or this game leaves: posts are forgotten,
/// and the guards calmed at them are replaced ([`replace_calmed`]).
fn forget_posts(m: &Mod) {
    {
        let mut p = posts();
        p.posts.clear();
        p.taken.clear();
        p.seen.clear();
    }
    replace_calmed(m);
}

#[test]
fn a_spot_refilled_soon_after_a_take_becomes_a_post() {
    let now = Instant::now();
    let gate = Vector3::new(100.0, 200.0, 10.0);
    let taken_one = Guid { low: 7, high: 0 };
    let taken = vec![Take { at: gate, when: now, sweep: 3, who: taken_one }];
    let gone = |_: Guid| true;
    let soon = now + Duration::from_secs(2);
    assert!(refilled(&taken, Vector3::new(102.0, 201.0, 10.0), soon, 4, gone));
    assert!(!refilled(&taken, Vector3::new(102.0, 201.0, 10.0), soon, 3, gone), "seen in the same sweep as the take: already there");
    assert!(!refilled(&taken, Vector3::new(102.0, 201.0, 10.0), soon, 2, gone), "seen before the take");
    assert!(!refilled(&taken, Vector3::new(102.0, 201.0, 10.0), soon, 4, |g| g != taken_one), "the one taken is still there");
    assert!(!refilled(&taken, Vector3::new(110.0, 200.0, 10.0), soon, 4, gone), "another spot");
    assert!(!refilled(&taken, gate, now + POST_SOON + Duration::from_secs(1), 9, gone), "long after: a new officer passing by");
    assert!(at_post(&[gate], Vector3::new(101.0, 203.0, 10.0)));
    assert!(!at_post(&[gate], Vector3::new(100.0, 210.0, 10.0)));
    assert!(!at_post(&[], gate));
}

#[test]
fn a_post_is_taken_once_and_one_that_refills_anyway_is_left_alone() {
    assert_eq!(at_post_decision(false, false), AtPost::Take, "anyone: taken");
    assert_eq!(at_post_decision(false, true), AtPost::NewPost, "seen refilling: a post, its guard calmed");
    assert_eq!(at_post_decision(true, false), AtPost::Calm, "at a known post: calmed");
    assert_eq!(at_post_decision(true, true), AtPost::Calm);
}

#[test]
fn a_calmed_guard_is_forgotten_only_once_gone() {
    let g = Guid { low: 7, high: 0 };
    let calm = Calmed { who: g, model: 7, going: false };
    let going = Calmed { going: true, ..calm };
    assert_eq!(calmed_next(Some(true), Some(7), false, false, calm), Next::Take);
    assert_eq!(calmed_next(Some(true), Some(7), true, false, going), Next::Wait, "queued, not confirmed gone");
    assert_eq!(calmed_next(Some(false), Some(7), true, false, going), Next::Forget, "confirmed gone");
    assert_eq!(calmed_next(None, None, false, false, going), Next::Wait, "unread while going: kept, his place too");
    assert_eq!(calmed_next(Some(true), None, false, false, going), Next::Wait, "model unread while going");
    assert_eq!(calmed_next(Some(true), Some(7), false, false, going), Next::Retry, "the queue let him go: taken again");
    assert_eq!(calmed_next(None, None, false, false, calm), Next::Wait, "unread: read again");
    assert_eq!(calmed_next(Some(true), Some(8), false, false, calm), Next::Forget, "the id is someone else now");
    // Claimed by something else since: handed over, never taken, while not queued.
    assert_eq!(calmed_next(Some(true), Some(7), false, true, calm), Next::HandOver);
    assert_eq!(calmed_next(Some(true), Some(7), false, true, going), Next::HandOver, "the queue let him go and he's claimed: theirs");
    assert_eq!(calmed_next(Some(true), Some(7), true, true, going), Next::Wait, "already queued: his removal goes on");
    assert_eq!(calmed_next(Some(false), Some(7), false, true, calm), Next::Forget);
}

#[test]
fn one_fighting_near_the_player_is_calmed_at_once() {
    assert!(calm_at_once(10.0, true));
    assert!(calm_at_once(CALM_WITHIN, true));
    assert!(!calm_at_once(CALM_WITHIN + 1.0, true), "too far: as before");
    assert!(!calm_at_once(-1.0, true), "distance unread: as before");
    assert!(!calm_at_once(10.0, false), "not fighting: removed within the budget as before");
}

#[test]
fn past_the_limit_the_nearest_within_100_m_are_calmed() {
    // Officers nearest first; the minute's limit lets two go.
    let distances = [5.0, 20.0, 60.0, 99.0, 140.0, -1.0];
    let (minute, mut gone, mut calmed) = (2, 0, 0);
    let sweep = sweep_room(minute);
    let plans: Vec<Plan> = distances.iter().map(|&d| {
        let p = plan(gone, sweep, minute, calmed, d);
        if p == Plan::Take { gone += 1; }
        if p == Plan::Calm { calmed += 1; }
        p
    }).collect();
    assert_eq!(plans, [Plan::Take, Plan::Take, Plan::Calm, Plan::Calm, Plan::Leave, Plan::Leave]);
    assert_eq!(plan(0, 0, 0, 0, 50.0), Plan::Calm, "the minute spent: calmed");
    assert_eq!(plan(0, 6, 40, 0, 50.0), Plan::Take, "within the limit: taken as before");
    assert_eq!(plan(0, 0, 0, CALM_PER_SWEEP, 50.0), Plan::Leave, "this sweep's calming used up: the next sweep");
    // The review's case: the sweep's 6 used, 34 left this minute: nobody calmed,
    // the next sweep takes them.
    assert_eq!(plan(6, 6, 40, 0, 10.0), Plan::Leave, "sweep budget spent, minute not: left for the next sweep");
    assert_eq!(plan(6, 6, 6, 0, 10.0), Plan::Calm, "both spent: calmed");
}

#[test]
fn only_the_nearest_are_picked() {
    let g = |i| Guid { low: i, high: 0 };
    let all = vec![(50.0, g(1)), (-1.0, g(2)), (5.0, g(3)), (20.0, g(4)), (90.0, g(5))];
    assert_eq!(nearest(all.clone(), 3), [g(3), g(4), g(1)]);
    assert_eq!(nearest(all, 10), [g(3), g(4), g(1), g(5), g(2)], "unread distance last");
}

#[test]
fn first_seen_is_kept_while_an_officer_is_there() {
    let (a, b) = (Guid { low: 1, high: 0 }, Guid { low: 2, high: 0 });
    let mut seen = Vec::new();
    note_seen(&mut seen, &[a], 1);
    // Sweep 2: b arrives. a is still there, though outside the nearest looked at.
    note_seen(&mut seen, &[a, b], 2);
    assert_eq!(seen, [(a, 1), (b, 2)], "a keeps sweep 1");
    note_seen(&mut seen, &[b], 3);
    assert_eq!(seen, [(b, 2)], "a gone: forgotten");
    // Bounded: it holds only what it is given, at most SEEN_MOST.
    let many: Vec<Guid> = (0..SEEN_MOST as u64).map(|i| Guid { low: 10 + i, high: 0 }).collect();
    note_seen(&mut seen, &many, 4);
    assert_eq!(seen.len(), SEEN_MOST);
}

#[test]
fn discovery_and_the_guard_checked_are_bounded() {
    let mut posts = Vec::new();
    for i in 0..POSTS_MOST {
        assert!(note_post(&mut posts, Vector3::new(i as f32 * 10.0, 0.0, 0.0)));
    }
    assert!(!note_post(&mut posts, Vector3::new(-50.0, 0.0, 0.0)), "past the cap: not noted");
    assert_eq!(posts.len(), POSTS_MOST);
    assert!(same_guard(Some(true), Some(7), 7));
    assert!(!same_guard(Some(true), Some(8), 7), "the id is someone else now: tasks left alone");
    assert!(!same_guard(Some(false), Some(7), 7));
    assert!(!same_guard(None, None, 7));
}

fn is_cop_group(group: u64) -> bool {
    group as u32 == COP_GROUP
}

/// Why the sweep leaves this police officer, or `None` when it takes them: for
/// `copprobe`.
fn cop_kept_because(g: Guid, player: Guid) -> Option<&'static str> {
    if g == player || crate::skin::is_own(g) { return Some("you"); }
    if puppets::player_of(g).is_some() { return Some("a player"); }
    if puppets::retired(g) { return Some("going already"); }
    if puppets::is_puppet(g) { return Some("another player's game runs them: it takes them"); }
    None
}

/// The sweep takes every police officer there is in this game but players and
/// the copies of people another player's game runs (that game takes those, or
/// they would come straight back). The game's own scripts make some of its
/// police too (population type 8, mission entities: a patrol car on
/// 2026-12-17); a resource that places one sees it go.
fn sweepable_cop(m: &Mod, g: Guid, player: Guid) -> bool {
    cop_kept_because(g, player).is_none()
        && m.call(n::GET_PED_RELATIONSHIP_GROUP_HASH, &Args::new().guid(g)).is_some_and(|r| is_cop_group(r.0[0]))
}

/// A car may go with its police only when it is nobody's (`car_free`), every
/// seat was read, and everyone in it is police the sweep takes. `seats` is
/// `None` when the number of seats or any seat could not be read; in it, a seat
/// is `None` when confirmed empty and `Some(cop)` for whoever sits there.
fn car_goes(car_free: bool, seats: Option<&[Option<bool>]>) -> bool {
    car_free && seats.is_some_and(|s| s.iter().any(|o| o.is_some()) && s.iter().all(|o| o.is_none_or(|cop| cop)))
}

/// What a car's removal charged the budget: the people in it whose removal
/// was queued, and the car if it was.
fn car_queued(people: usize, car: bool) -> usize {
    people + usize::from(car)
}

/// What a car's police cost the sweep's budget: each of them, and the car.
fn car_cost(seats: &[Option<bool>]) -> usize {
    seats.iter().flatten().count() + 1
}

#[test]
fn only_the_police_and_cars_holding_only_police_go() {
    assert!(is_cop_group(0xA49E_591C));
    assert!(is_cop_group(0xFFFF_FFFF_A49E_591C), "the slot may come sign-extended");
    assert!(!is_cop_group(0x7669_4550));
    assert!(!is_cop_group(0xFFFF_FFFF_BAB1_EA96));
    assert!(car_goes(true, Some(&[Some(true), None, Some(true)])));
    assert!(!car_goes(true, Some(&[Some(true), Some(false)])), "someone else rides along");
    assert!(!car_goes(false, Some(&[Some(true)])), "the player's, or anything ours");
    assert!(!car_goes(true, None), "a seat, or the number of seats, could not be read");
    assert!(!car_goes(true, Some(&[None, None])), "nobody read in it at all");
    assert_eq!(car_cost(&[Some(true), None, Some(true)]), 3);
    assert_eq!(car_queued(2, true), 3, "all queued: the full cost");
    assert_eq!(car_queued(1, true), 2, "one refused: charged only what was queued");
    assert_eq!(car_queued(0, false), 0);
}

/// Who sits in each seat of `car`, the driver's first, or `None` when the
/// number of seats or any seat can't be read (`world::seat_occupant`, which
/// tells an unread seat from an empty one).
fn seats_of(m: &Mod, car: Guid) -> Option<Vec<Option<Guid>>> {
    let seats = m.call(n::GET_VEHICLE_MAX_NUMBER_OF_PASSENGERS, &Args::new().guid(car))?.int();
    if !(0..=15).contains(&seats) { return None; }
    (-1..seats).map(|seat| world::seat_occupant(m, car, seat)).collect()
}

/// With `cops = false`: the game's police near this game, and the cars only
/// they sit in, are retired as the shared crowd's are. Spawning is switched
/// off too ([`hold_cops`]), but the game still sends some (2026-12-17: one
/// patrol car within minutes): this takes those, however they came.
fn sweep_cops(m: &Mod, player: Guid) {
    {
        let mut last = COP_SWEPT.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if last.is_some_and(|t| now.saturating_duration_since(t) < COP_SWEEP_EVERY) { return; }
        *last = Some(now);
    }
    let began = Instant::now();
    crate::timed(m, "npcs/cops", || sweep_cops_now(m, player));
    let took = began.elapsed();
    let mut t = COP_SWEEP_TIME.lock().unwrap_or_else(|e| e.into_inner());
    *t = (took, t.1.max(took));
}

fn sweep_cops_now(m: &Mod, player: Guid) {
    let Some(all) = crate::pool::peds() else { return };
    let mine = world::vehicle_of(m, player);
    let here = game::coords(m, player);
    let far = |g: Guid| match (here, game::coords(m, g)) { (Some(a), Some(b)) => a.distance(b), _ => -1.0 };
    let now = Instant::now();
    // The police there are this sweep, read once; officers on foot are noted
    // the first sweep they are seen in, for telling a refill. Any of them can
    // be at a post: a state prison's are partly made by its script
    // (population type 8), not only its scenario spots (2026-12-18).
    let every: Vec<(f32, Guid)> = all
        .into_iter()
        .filter(|&g| world::exists(m, g) && sweepable_cop(m, g, player))
        .map(|g| (far(g), g))
        .collect();
    // Bookkeeping (first seen) covers the nearest `SEEN_MOST`, the decisions
    // the nearest `SWEEP_LOOKS` of those; only those are sorted (nearest first:
    // when the minute's limit is reached, those close by have gone).
    let known: Vec<Guid> = nearest(every, SEEN_MOST);
    let cops: Vec<Guid> = known.iter().copied().take(SWEEP_LOOKS).collect();
    // The two budgets, read once and kept apart.
    let minute = minute_room_now(now);
    let room = sweep_room(minute);
    // Past the minute's limit nobody is taken, but guards at posts are still
    // calmed: that takes nobody.
    // Read from the game first, with POSTS not held.
    // Calmed guards the game has since removed are forgotten.
    let calmed: Vec<Calmed> = posts().calmed.clone();
    let calmed_gone: Vec<Guid> = calmed.iter().map(|c| c.who).filter(|&g| world::existence(m, g) == Some(false)).collect();
    // A calmed guard near the player who is fighting anyway is stopped again,
    // once read to be the same guard (there, the same model, not going).
    for c in calmed.iter().filter(|c| !c.going && !calmed_gone.contains(&c.who)) {
        let g = c.who;
        if (0.0..=CALM_WITHIN).contains(&far(g))
            && world::in_combat(m, g)
            && unclaimed(g, player)
            && same_guard(world::existence(m, g), world::model_of(m, g), c.model)
        {
            world::block_events(m, g, true);
            world::end_tasks(m, g);
        }
    }
    let sweep = {
        let mut p = posts();
        p.calmed.retain(|c| !calmed_gone.contains(&c.who));
        p.sweep += 1;
        let sweep = p.sweep;
        p.taken.retain(|t| now.saturating_duration_since(t.when) <= POST_SOON);
        if let Some(here) = here {
            p.posts.retain(|at| at.distance(here) <= POST_KEPT_WITHIN);
        }
        // Noted for every officer there, not only the nearest looked at, so
        // one moving in and out of the shortlist keeps when he was first seen
        // and isn't taken for a refill.
        note_seen(&mut p.seen, &known, sweep);
        sweep
    };
    // People and cars taken this sweep: a car's police count each.
    let mut gone = 0;
    let mut calmed_now = 0;
    for g in cops {
        if !world::exists(m, g) { continue; }
        // One already fighting near the player is calmed now, whatever the
        // removal budget: a removal only queues, and he fires meanwhile (a
        // state prison, 2026-12-19). Calming takes effect this frame.
        if calm_at_once(far(g), world::in_combat(m, g)) {
            calm_guard(m, g, player, true);
            continue;
        }
        let Some(car) = world::vehicle_of(m, g) else {
            let Some(at) = game::coords(m, g) else { continue };
            // Copied out of POSTS, then the game asked with it let go of.
            let (first_seen, known_post, near_takes) = {
                let p = posts();
                let first_seen = p.seen.iter().find(|(s, _)| *s == g).map(|(_, n)| *n);
                let near: Vec<Take> = p.taken.iter().copied().filter(|t| t.at.distance(at) <= POST_NEAR).collect();
                (first_seen, at_post(&p.posts, at), near)
            };
            if let Some(first_seen) = first_seen {
                let refill = refilled(&near_takes, at, now, first_seen, |t| taken_gone(m, t));
                match at_post_decision(known_post, refill) {
                    AtPost::Calm => {
                        if calmed_now < CALM_PER_SWEEP && calm_guard(m, g, player, false) { calmed_now += 1; }
                        continue;
                    }
                    AtPost::NewPost => {
                        if !note_post(&mut posts().posts, at) { continue; }
                        m.log(&format!("cops: the game keeps putting a guard back {:.0} m away: a post, its guard calmed", far(g)));
                        if calmed_now < CALM_PER_SWEEP && calm_guard(m, g, player, false) { calmed_now += 1; }
                        continue;
                    }
                    AtPost::Take => {}
                }
            }
            match plan(gone, room, minute, calmed_now, far(g)) {
                Plan::Take => {}
                Plan::Calm => {
                if calm_guard(m, g, player, true) { calmed_now += 1; }
                continue;
            }
                Plan::Leave => continue,
            }
            // Counted, and noted for telling a refill, only once queued.
            if delete_ambient(m, g) {
                posts().taken.push(Take { at, when: now, sweep, who: g });
                m.log(&format!("cops: took an officer on foot {:.0} m away", far(g)));
                gone += 1;
            }
            continue;
        };
        // The car goes too only when it is nobody's, every seat was read, and
        // everyone read in it is police. Otherwise only this officer does.
        let free = mine != Some(car)
            && !puppets::is_puppet(car)
            && !puppets::retired(car)
            && !crate::objects::is_object(car)
            && !crate::is_ours(car)
            && !crate::parked::protected_car(car);
        let seated = seats_of(m, car);
        let cops: Option<Vec<Option<bool>>> = seated.as_ref()
            .map(|s| s.iter().map(|o| o.map(|p| sweepable_cop(m, p, player))).collect());
        if car_goes(free, cops.as_deref()) {
            let (Some(seated), Some(cops)) = (seated, cops) else { continue };
            let cost = car_cost(&cops);
            if gone + cost > room {
                // A later sweep takes it; meanwhile one near enough is calmed.
                if cost <= COP_SWEEP_MOST {
                    if plan(gone, room, minute, calmed_now, far(g)) == Plan::Calm && calm_guard(m, g, player, true) { calmed_now += 1; }
                    continue;
                }
            } else {
                // Exactly those read above: nobody is looked for again. Each
                // counts, and is said, only once its removal is queued.
                let people = seated.into_iter().flatten().filter(|&p| delete_ambient(m, p)).count();
                delete_car(m, car);
                let queued = car_queued(people, puppets::retired(car));
                gone += queued;
                if people == cost - 1 && puppets::retired(car) {
                    m.log(&format!("cops: took a police car and {people} in it {:.0} m away", far(car)));
                } else {
                    m.log(&format!("cops: a police car {:.0} m away only partly taken: {people} of {} in it, car {}", far(car), cost - 1, if puppets::retired(car) { "queued" } else { "refused" }));
                }
                continue;
            }
        }
        match plan(gone, room, minute, calmed_now, far(g)) {
            Plan::Take => {}
            Plan::Calm => {
                if calm_guard(m, g, player, true) { calmed_now += 1; }
                continue;
            }
            Plan::Leave => continue,
        }
        if delete_ambient(m, g) {
            m.log(&format!("cops: took an officer out of a car {:.0} m away (the car stays)", far(g)));
            gone += 1;
        }
    }
    if gone > 0 {
        let mut t = COP_TAKES.lock().unwrap_or_else(|e| e.into_inner());
        t.extend(std::iter::repeat_n(now, gone));
    }
}

/// The player belongs in `PLAYER`. A body a script gives the player (a new
/// character's model, `skin.set`) can start in the group scripts' people start
/// in, which the player and the street like (world::REL_GROUP_FRIEND): then
/// nobody on the street can be hit or shot, and the enter button takes the
/// back seat of someone's car instead of the driver's (2026-12-17). Checked
/// once a second in free roam; only a wrong group is written, and said once.
static GROUP_CHECKED: Mutex<Option<(Instant, Guid)>> = Mutex::new(None);
/// When a fix was last said, and how many since.
static GROUP_SAID: Mutex<(Option<Instant>, u32)> = Mutex::new((None, 0));

fn group_fix(have: Option<u32>) -> bool {
    have.is_some_and(|g| g != world::REL_GROUP_PLAYER)
}

#[test]
fn only_a_known_wrong_group_is_put_right() {
    assert!(group_fix(Some(world::REL_GROUP_FRIEND)));
    assert!(!group_fix(Some(world::REL_GROUP_PLAYER)));
    assert!(!group_fix(None), "unread: left alone");
}

fn keep_player_group(m: &Mod, player: Guid) {
    {
        let mut last = GROUP_CHECKED.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if last.is_some_and(|(t, _)| now.saturating_duration_since(t) < Duration::from_secs(1)) { return; }
        *last = Some((now, player));
    }
    let have = world::group_of(m, player);
    if group_fix(have) && world::set_group(m, player, world::REL_GROUP_PLAYER) {
        let back = world::group_of(m, player);
        let mut said = GROUP_SAID.lock().unwrap_or_else(|e| e.into_inner());
        said.1 += 1;
        let now = Instant::now();
        if said.0.is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(10)) {
            m.log(&format!("player: relationship group {:x} put back to PLAYER (now {}; {} fixes so far)", have.unwrap_or(0), back.map_or("?".into(), |g| format!("{g:x}")), said.1));
            said.0 = Some(now);
        }
    }
}

/// Disconnect and unload get one immediate attempt, even during backoff.
pub fn release_population(m: &Mod) {
    hold_population(m, STOCK, true);
    hold_cops(m, true);
    forget_posts(m);
}

pub fn stock_tick(m: &Mod) {
    hold_population(m, STOCK, false);
    hold_cops(m, true);
}

pub fn retry_restore(m: &Mod) {
    let pending = HELD.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|l| l.failed.is_some())
        || COPS.lock().unwrap_or_else(|e| e.into_inner()).is_some();
    if pending { stock_tick(m); }
    replace_calmed(m);
}

#[test]
fn street_cops_stop_only_when_the_server_says_so() {
    let with = |cops| larp_net::World { cops, ..Default::default() };
    assert!(street_cops(None));
    assert!(street_cops(Some(with(None))), "an older server leaves them");
    assert!(street_cops(Some(with(Some(true)))));
    assert!(!street_cops(Some(with(Some(false)))));
    let t = Instant::now();
    assert!(!cops_due(None, true, t), "the game's own choice is left alone");
    assert!(cops_due(None, false, t));
    assert!(!cops_due(Some((false, t)), false, t));
    assert!(cops_due(Some((false, t)), false, t + COPS_AGAIN), "said again while off");
    assert!(cops_due(Some((false, t)), true, t), "given back");
}

#[test]
fn density_precedence_and_lifetime() {
    for free in [false, true] {
        for ambient in [false, true] {
            for traffic in [false, true] {
                for people in [false, true] {
                    for (t, p) in [(0.0, 1.0), (0.6, 0.4), (1.0, 0.0)] {
                        let w = larp_net::World { ambient,
                            traffic: Some(larp_net::proto::Density::try_from(t).unwrap()),
                            people: Some(larp_net::proto::Density::try_from(p).unwrap()),
                            ..Default::default() };
                        let want = if !free { STOCK } else {
                            (if ambient && !traffic { t as f32 } else { 0.0 },
                             if ambient && !people { p as f32 } else { 0.0 })
                        };
                        assert_eq!(population_caps(free, Some(w), traffic, people), want);
                    }
                }
            }
        }
    }
    let legacy = population_caps(true, Some(Default::default()), false, false);
    assert_eq!(legacy, STOCK);
    let now = Instant::now();
    let mut traffic = Lane::NEW;
    let mut people = Lane::NEW;
    traffic.record(0.0, now, true);
    people.record(0.8, now, true);
    assert!(traffic.due(0.5, now, false));
    traffic.record(0.5, now, true);
    assert!(!traffic.due(0.5, now, false));
    traffic.record(0.0, now, false);
    assert!(!traffic.due(0.0, now + Duration::from_millis(249), false));
    assert!(traffic.due(0.0, now + Duration::from_millis(250), false));
    assert!(!people.due(0.8, now + Duration::from_millis(250), false));
    assert!(traffic.due(1.0, now, false));
    traffic.record(1.0, now, false);
    assert!(!traffic.due(1.0, now, false));
    assert!(traffic.due(1.0, now, true));
    assert!(traffic.due(1.0, now + Duration::from_millis(250), false));
    traffic.record(1.0, now, true);
    assert!(!traffic.due(1.0, now, false));
    assert!(traffic.due(0.5, now, false));
}

/// Forgets every share (disconnected). The people stay: they are the game's.
pub fn clear() {
    with(|s| *s = Npcs::default());
}

/// People around `here`: the closest to each of a set of spots in rings
/// around it, turned a little each look so none is missed for long.
///
/// Not `GET_PED_NEARBY_PEDS`: the script array it makes corrupted the
/// title's script memory, crashing games in its sweep (title+0x558F1EA,
/// 2026-12-08: within 15 s of following a crowd; without it, none).
fn people_around(m: &Mod, here: Vector3, turn: f32) -> Vec<Guid> {
    /// (ring's distance, spots on it, how far each spot looks), metres.
    const RINGS: [(f32, u8, f32); 6] = [(4.0, 4, 5.0), (11.0, 8, 6.0), (21.0, 10, 8.0), (34.0, 12, 10.0), (52.0, 14, 12.0), (75.0, 16, 16.0)];
    let mut found: Vec<Guid> = Vec::new();
    // The game's own list has all of them; the rings are for a build it is
    // not known on.
    // Only where traffic is shared: not yet proven over a long session.
    if traffic()
        && let Some(all) = crate::pool::peds()
    {
        found = all.into_iter().filter(|&g| game::coords(m, g).is_some_and(|c| c.distance(here) < share_radius())).collect();
        return found;
    }
    for (distance, spots, reach) in RINGS {
        for i in 0..spots {
            let angle = (f32::from(i) + turn) / f32::from(spots) * std::f32::consts::TAU;
            let mut at = here;
            at.x += distance * angle.cos();
            at.y += distance * angle.sin();
            if let Some(g) = world::closest_ped(m, at, reach)
                && !found.contains(&g)
            {
                found.push(g);
            }
        }
    }
    found
}

/// `mod sixm riders`: who of everyone there is sits in what, and how far.
pub fn riders(m: &Mod) -> String {
    let Some(here) = game::player_ped(m).and_then(|p| game::coords(m, p)) else { return "no player".into() };
    let Some(all) = crate::pool::peds() else { return "this build's ped list is not known".into() };
    let mut said = Vec::new();
    for &g in &all {
        let Some(car) = crate::low_fps::span("npc_vehicle", || world::vehicle_of(m, g)) else { continue };
        let far = game::coords(m, g).map_or(-1.0, |c| c.distance(here));
        said.push(format!("{far:.0}m {} {:.0}m/s", if world::ped_in_seat(m, car, -1) == Some(g) { "driver" } else { "rider" }, world::speed(m, car)));
    }
    format!("{} peds, {} in vehicles: {}", all.len(), said.len(), said.join(", "))
}

/// `mod sixm copprobe [metres]`: the people near, nearest first, with what could
/// tell the game's police apart from everyone else (their model, relationship
/// group and population type, and what they drive), then how many of each
/// group. Reads only; nothing is changed.
pub fn cop_probe(m: &Mod, range: Option<&str>) -> Result<String, String> {
    const SHOWN: usize = 20;
    let range = match range {
        None => 80.0,
        Some(t) => t.parse::<f32>().ok().filter(|v| (1.0..=300.0).contains(v)).ok_or("copprobe [metres, 1-300]")?,
    };
    let player = game::player_ped(m).ok_or("no player")?;
    let here = game::coords(m, player).ok_or("no player")?;
    let all = crate::pool::peds().ok_or("this build's ped list is not known")?;
    let mut near: Vec<(f32, Guid)> = all.into_iter()
        .filter(|&g| g != player)
        .filter_map(|g| game::coords(m, g).map(|at| (at.distance(here), g)))
        .filter(|(d, _)| *d <= range)
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    // How the player stands with each of them (GET_RELATIONSHIP_BETWEEN_PEDS:
    // a group the player likes, 2, can't be locked on to or hit; see
    // world::make_fightable).
    let mut groups: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let mut lines = Vec::new();
    for (i, &(d, g)) in near.iter().enumerate() {
        let group = m.call(n::GET_PED_RELATIONSHIP_GROUP_HASH, &Args::new().guid(g)).map_or("?".to_owned(), |r| format!("{:x}", r.0[0]));
        let rel = m.call(n::GET_RELATIONSHIP_BETWEEN_PEDS, &Args::new().guid(player).guid(g)).map_or("?".to_owned(), |r| r.int().to_string());
        groups.entry(group.clone()).or_insert((0, rel.clone())).0 += 1;
        if i >= SHOWN {
            continue;
        }
        let model = world::model_of(m, g).map_or("?".to_owned(), |v| format!("{v:016x}"));
        let pop = m.call(n::GET_ENTITY_POPULATION_TYPE, &Args::new().guid(g)).map_or("?".to_owned(), |r| r.int().to_string());
        let who = if puppets::is_puppet(g) { " player" } else { "" };
        let car = world::vehicle_of(m, g).map_or(String::new(), |v| format!(
            " {} car {}",
            if world::ped_in_seat(m, v, -1) == Some(g) { "drives" } else { "rides" },
            world::model_of(m, v).map_or("?".to_owned(), |c| format!("{c:016x}")),
        ));
        let cop = m.call(n::GET_PED_RELATIONSHIP_GROUP_HASH, &Args::new().guid(g)).is_some_and(|r| is_cop_group(r.0[0]));
        let mission = if is(m, n::IS_ENTITY_A_MISSION_ENTITY, g) { " mission" } else { "" };
        // `COPS` holds a value only while police are off, so only then is anyone swept.
        let swept = if is_calmed(g) { " calmed (swapped for a fresh one when police are allowed)".to_owned() } else if !cop { String::new() } else if COPS.lock().unwrap_or_else(|e| e.into_inner()).is_none() { " POLICE (allowed)".to_owned() } else {
            match cop_kept_because(g, player) {
                Some(why) => format!(" POLICE kept: {why}"),
                None => " POLICE going".to_owned(),
            }
        };
        lines.push(format!("{d:.0}m model {model} group {group} rel {rel} pop {pop}{mission}{who}{car}{swept}"));
    }
    let tally: Vec<String> = groups.iter().map(|(g, (n, rel))| format!("{g} x{n} rel {rel}")).collect();
    let mine = m.call(n::GET_PED_RELATIONSHIP_GROUP_HASH, &Args::new().guid(player)).map_or("?".to_owned(), |r| format!("{:x}", r.uint()));
    let (last, worst) = *COP_SWEEP_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (kept, calmed) = { let p = posts(); (p.posts.len(), p.calmed.len()) };
    let removed = {
        let now = Instant::now();
        COP_TAKES.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|&&t| now.saturating_duration_since(t) < COP_MINUTE).count()
    };
    let head = format!("you are in group {mine}; {kept}/{POSTS_MOST} posts; removals {removed}/{COP_TAKES_PER_MINUTE} this minute; calmed {calmed}/{CALM_MOST}; police sweep last {:.2} ms, longest {:.2} ms; {} people within {range:.0} m; groups: {}",
        last.as_secs_f64() * 1000.0, worst.as_secs_f64() * 1000.0,
        near.len(), if tally.is_empty() { "none".to_owned() } else { tally.join(", ") });
    m.log(&format!("copprobe: {head}"));
    for l in &lines {
        m.log(&format!("copprobe: {l}"));
    }
    lines.insert(0, head);
    Ok(lines.join("\n"))
}

fn is(m: &Mod, native: u64, g: Guid) -> bool {
    m.call(native, &Args::new().guid(g)).is_some_and(|r| r.bool())
}

/// Anyone of the game's own that a mission, a mod or sixm has no claim on.
fn ambient(m: &Mod, g: Guid, player: Guid) -> bool {
    g != player
        && !puppets::is_puppet(g)
        && !crate::skin::is_own(g)
        && !crate::objects::is_object(g)
        && !crate::is_ours(g)
        && !is_shared(g)
        && world::exists(m, g)
        && !is(m, n::IS_ENTITY_A_MISSION_ENTITY, g)
        && !game::in_any_vehicle(m, g).unwrap_or(true)
        && !made_by_a_script(m, g)
}

/// A ped a script made (a mod menu's, to switch its player into) before that
/// script has claimed it: removed then, the switch failed. The game's crowd
/// reads 4 or 6 here, the player 7, a script's ped 8 (checked live).
fn made_by_a_script(m: &Mod, g: Guid) -> bool {
    m.call(n::GET_ENTITY_POPULATION_TYPE, &Args::new().guid(g)).is_some_and(|r| r.int() >= 7)
}

/// Retire ambient people through the same bounded grace as streamed puppets.
/// Whether the removal is queued afterwards (puppets::retire can refuse: a
/// player, or someone already gone).
fn delete_ambient(m: &Mod, g: Guid) -> bool {
    m.call(n::SET_ENTITY_AS_MISSION_ENTITY, &Args::new().guid(g).bool(true).bool(true));
    puppets::retire(m, g);
    puppets::retired(g)
}

fn state_of(m: &Mod, g: Guid, seq: u32, time: u32) -> Option<PlayerState> {
    let c = game::coords(m, g)?;
    let v = world::velocity(m, g);
    let mut f = world::move_flags(m, g);
    if world::is_ragdoll(m, g) {
        f |= flags::RAGDOLL;
    }
    if world::is_dead(m, g) {
        f |= flags::DEAD;
    }
    let mut s = PlayerState {
        seq,
        time,
        pos: [c.x, c.y, c.z],
        heading: world::heading(m, g).unwrap_or(0.0),
        speed: world::speed(m, g),
        velocity: [v.x, v.y, v.z],
        health: world::health(m, g).unwrap_or(0).clamp(0, i32::from(i16::MAX)) as i16,
        flags: f,
        weapon: world::weapon(m, g),
        model: world::model_of(m, g).unwrap_or(0),
        ..PlayerState::default()
    };
    // A driver is where its car is, as a player's state says it.
    if game::in_any_vehicle(m, g)? {
        // A transient vehicle/seat lookup must not publish an on-foot sample
        // or turn a passenger into another network driver.
        let car = crate::low_fps::span("npc_vehicle", || world::vehicle_of(m, g))?;
        if crate::low_fps::span("npc_seat", || world::seat_occupant(m, car, -1)) != Some(Some(g)) { return None; }
        let at = game::coords(m, car)?;
        let v = world::velocity(m, car);
        s.pos = [at.x, at.y, at.z];
        s.heading = world::heading(m, car)?;
        s.speed = world::speed(m, car);
        s.velocity = [v.x, v.y, v.z];
        s.vehicle = world::model_of(m, car)?;
        s.flags = flags::IN_VEHICLE | flags::DRIVER | flags::ENGINE | (s.flags & flags::DEAD);
        s.seat = -1;
        s.aim = crate::low_fps::span("npc_damage", || crate::damage::of(m, car));
        if let Some(r) = world::rotation(m, car) {
            (s.pitch, s.roll) = (r.x, r.y);
        }
    }
    Some(s)
}

/// Who is in charge of the spot `at`: of the players `(id, place)`, the
/// earliest within [`CHARGE`] of it, else the nearest.
pub fn authority(players: &[(u32, [f32; 3])], at: [f32; 3]) -> Option<u32> {
    let far = |p: &[f32; 3]| (p[0] - at[0]).hypot(p[1] - at[1]);
    players
        .iter()
        .filter(|(_, p)| far(p) <= CHARGE)
        .map(|(id, _)| *id)
        .min()
        .or_else(|| players.iter().min_by(|a, b| far(&a.1).total_cmp(&far(&b.1))).map(|(id, _)| *id))
}

// An assignment names the game responsible for new street life. Existing
// objects keep their own IDs and owners through a change of source.
fn local_source(me: u32, here: Vector3, assigned: Option<u32>, sample: Option<(Vector3, Duration)>) -> Option<(u32, Vector3)> {
    let id = assigned?;
    if id == me { return Some((me, here)); }
    let (at, age) = sample?;
    (age <= REPLICA_MAX_AGE && here.distance(at) < larp_net::world::LOCAL_LEAVE
        && (here.z - at.z).abs() < 6.0).then_some((id, at))
}

fn source_at(players: &[(u32, [f32; 3])], sources: &[(u32, [f32; 3])], at: Vector3) -> Option<u32> {
    let pos = [at.x, at.y, at.z];
    larp_net::world::local_population_owner(pos, sources.iter().copied())
        .or_else(|| authority(players, pos))
}

/// A car of ours this close (m) to another game's is the same spot taken
/// twice: the shared one stays.
const SAME_SPOT: f32 = 3.5;

const COVERAGE_RADIUS: f32 = 55.0;
const COVERAGE_MAX_AGE: Duration = Duration::from_secs(1);
const REPLICA_MAX_AGE: Duration = Duration::from_secs(2);
const COVERAGE_HOLD: Duration = Duration::from_secs(2);
const LEADER_MAX_DISTANCE: f32 = 85.0;
const VEHICLE_SOURCE_LEAVE_DISTANCE: f32 = 105.0;
const VEHICLE_SOURCE_GRACE: Duration = Duration::from_secs(4);

// A server-assigned source is independent of what replicas have finished
// loading or how far we moved since our last coverage sample. Keep an
// established source through brief packet gaps and boundary jitter.
fn vehicle_source(previous: Option<u32>, assigned: Option<u32>, sample: Option<(f32, Duration)>) -> Option<u32> {
    let id = assigned?;
    let (distance, age) = sample?;
    let retained = previous == Some(id);
    let (range, freshness) = if retained { (VEHICLE_SOURCE_LEAVE_DISTANCE, VEHICLE_SOURCE_GRACE) }
        else { (LEADER_MAX_DISTANCE, REPLICA_MAX_AGE) };
    ((0.0..range).contains(&distance) && age <= freshness).then_some(id)
}
const LANES: usize = 3;
const FOOT: usize = 0;
const MOVING: usize = 1;
const PARKED: usize = 2;

struct Coverage {
    sampled: Instant,
    here: Vector3,
    leader: Option<u32>,
    foot_since: Option<Instant>,
}

fn lane_covered(expected: usize, ready: usize) -> bool {
    expected >= 2 && ready >= 2 && ready >= expected - expected / 4
}

impl Coverage {
    fn usable(&self, now: Instant, here: Vector3, leader: Option<u32>) -> bool {
        leader.is_some() && self.leader == leader
            && now.saturating_duration_since(self.sampled) <= COVERAGE_MAX_AGE
            && self.here.distance(here) < 20.0
    }

    fn foot(&self, now: Instant) -> bool {
        self.foot_since.is_some_and(|t| now.saturating_duration_since(t) >= COVERAGE_HOLD)
    }

    fn next(previous: Option<&Self>, now: Instant, here: Vector3, leader: Option<u32>, expected: [usize; LANES], ready: [usize; LANES]) -> Self {
        let previous = previous.filter(|p| p.usable(now, here, leader));
        let foot_since = (leader.is_some() && lane_covered(expected[FOOT], ready[FOOT]))
            .then(|| previous.and_then(|p| p.foot_since).unwrap_or(now));
        Self { sampled: now, here, leader, foot_since }
    }
}

type Replica = (u64, Vector3);

fn near_replica(points: &[Replica], model: u64, at: Vector3, range: f32) -> bool {
    points.iter().any(|(other, p)| *other == model && p.distance(at) < range)
}

#[derive(Default)]
struct RealizedPopulation {
    foot: Vec<Replica>,
    cars: Vec<Replica>,
    by_id: HashMap<u32, (usize, Vector3)>,
}

fn realized_population(m: &Mod, view: &View, now: Instant) -> RealizedPopulation {
    let mut foot = Vec::new();
    let mut cars = Vec::new();
    let mut by_id = HashMap::new();
    let mut seen_cars = std::collections::HashSet::new();
    for (id, ped, vehicle) in puppets::bound_npc_guids() {
        let Some(object) = view.objects.get(&id).filter(|o| Some(o.owner) != view.id && o.kind == ObjectKind::Ped) else {continue};
        let Some((state, seen)) = view.object_states.get(&id) else {continue};
        if now.saturating_duration_since(*seen) > REPLICA_MAX_AGE || state.flags & flags::DEAD != 0
            || world::existence(m, ped) != Some(true) || world::model_of(m, ped) != Some(object.model) {
            continue;
        }
        if state.flags & flags::IN_VEHICLE != 0 {
            if let Some(car) = vehicle.filter(|&car| world::vehicle_of(m, ped) == Some(car))
                && let Some(at) = game::coords(m, car)
                && let Some(model) = world::model_of(m, car).filter(|&model| model == state.vehicle)
                && seen_cars.insert(car) {
                cars.push((model, at));
                if state.flags & flags::DRIVER != 0
                    && crate::low_fps::span("npc_seat", || world::seat_occupant(m, car, -1)) == Some(Some(ped))
                {
                    by_id.insert(id, (MOVING, at));
                }
            }
        } else if let Some(at) = game::coords(m, ped) {
            foot.push((object.model, at)); by_id.insert(id, (FOOT, at));
        }
    }
    for (owner, car, model) in crate::objects::vehicles(view) {
        if Some(owner) != view.id && world::existence(m, car) == Some(true) && world::model_of(m, car) == Some(model)
            && let Some(at) = game::coords(m, car)
            && seen_cars.insert(car) {
            cars.push((model, at));
        }
    }
    RealizedPopulation { foot, cars, by_id }
}

fn in_authoritative_vehicle_scope(here: Vector3, leader: Vector3, at: Vector3) -> bool {
    here.distance(at) < COVERAGE_RADIUS && leader.distance(at) < 90.0
        && (here.z - at.z).abs() < 6.0
}

fn replica_at_authoritative_spot(here: Vector3, expected: Vector3, actual: Vector3) -> bool {
    actual.distance(here) < COVERAGE_RADIUS && actual.distance(expected) <= 8.0
}

/// Count coverage by matching server object IDs in each lane, not by
/// nearby lookalikes or parked cars masquerading as moving traffic.
fn leader_coverage(m: &Mod, view: &View, replicas: &RealizedPopulation, leader: u32, here: Vector3, now: Instant) -> ([usize; LANES], [usize; LANES]) {
    let mut expected = [0; LANES];
    let mut ready = [0; LANES];
    let nearby = |p: Vector3| p.distance(here) < COVERAGE_RADIUS;
    for o in view.objects.values().filter(|o| o.owner == leader) {
        let state = view.object_states.get(&o.id);
        let lane = match o.kind {
            ObjectKind::Ped => {
                let Some((s, received)) = state else { continue; };
                if now.saturating_duration_since(*received) > REPLICA_MAX_AGE || s.flags & flags::DEAD != 0 { continue; }
                if s.flags & flags::IN_VEHICLE == 0 { FOOT }
                else if s.flags & flags::DRIVER != 0 && s.vehicle != 0 { MOVING }
                else { continue; }
            }
            ObjectKind::Vehicle if o.tag & larp_net::PARKED_TAG != 0 && o.street.is_none() => PARKED,
            _ => continue,
        };
        let [x, y, z] = state.map_or(o.pos, |(s, _)| s.pos);
        let at = Vector3::new(x, y, z);
        if !nearby(at) { continue; }
        expected[lane] += 1;
        let realized = if lane == PARKED {
            // paint_vehicle deliberately covers explicit spawns only: its
            // UI-notification flag is never set on parked ambient replicas.
            crate::objects::seat_vehicle(o.id).is_some_and(|g| {
                world::existence(m, g) == Some(true)
                    && world::model_of(m, g) == Some(o.model)
                    && game::coords(m, g).is_some_and(|p| replica_at_authoritative_spot(here, at, p))
            })
        } else {
            replicas.by_id.get(&o.id).is_some_and(|&(actual, p)| actual == lane && if lane == MOVING {
                replica_at_authoritative_spot(here, at, p)
            } else { nearby(p) })
        };
        ready[lane] += usize::from(realized);
    }
    (expected, ready)
}

fn in_scan(distance: f32) -> bool {
    distance.partial_cmp(&MOVING_SHARE_RADIUS) != Some(std::cmp::Ordering::Greater)
}

#[test]
fn moving_scan_keeps_the_original_boundary() {
    for d in [0., MOVING_SHARE_RADIUS, MOVING_SHARE_RADIUS + 1., f32::NAN, f32::INFINITY] {
        assert_eq!(in_scan(d), !(d > MOVING_SHARE_RADIUS));
    }
}

/// Every tick while connected.
pub fn tick(m: &Mod, client: &Client, view: &View) {
    if !crate::story::free(m) { return; }
    hold_cops(m, street_cops(view.world_now()));
    let Some(me) = view.id else { return };
    if !world::screen_faded_in(m) {
        return;
    }
    let Some(player) = game::player_ped(m) else { return };
    let Some(here) = game::coords(m, player) else { return };
    if !street_cops(view.world_now()) {
        sweep_cops(m, player);
    } else {
        forget_posts(m);
    }
    keep_player_group(m, player);
    crate::parked::note_used(m, player);
    take_ghosts(m, player, here);
    // The server groups players near enough to see each other's world; alone
    // (or where it keeps worlds apart) ours is left as it is.
    // A race without traffic, or a server without ambient life, shares none
    // of this game's street life: it is cleared there, not shown.
    let quiet = crate::race::no_street_life(view.world_now().map(|w| w.ambient), !crate::story::active(m));
    let together = !quiet && (view.population_source.is_some() || view.population_leader.is_some() || view.population_followers > 0);
    let now = Instant::now();
    let mut players: Vec<(u32, [f32; 3])> = view.states.iter()
        .filter(|(id, (_, at))| **id != me && now.saturating_duration_since(*at) <= OBSERVER_GRACE)
        .map(|(id, (s, _))| (*id, s.pos))
        .collect();
    players.push((me, [here.x, here.y, here.z]));
    let local = view.population_source.filter(|_| together);
    // A local source can itself follow someone in the wider streaming group.
    // In that case it must still generate traffic on its own street.
    let remote = local.or(view.population_leader).filter(|id| *id != me);
    let pose = remote.and_then(|id| view.states.get(&id)).map(|(state, received)| {
        let [x, y, z] = state.pos;
        (Vector3::new(x, y, z), now.saturating_duration_since(*received))
    });
    let source = local_source(me, here, local, pose);
    let assigned = remote.filter(|_| {
        clearing() && !crate::story::active(m) && view.world_now().is_some_and(|w| w.ambient)
    });
    let source_pose = pose.filter(|(at, _)| local.is_none() || (here.z - at.z).abs() < 6.0);
    let sample = source_pose.map(|(at, age)| (here.distance(at), age));
    // The server already applies the two distance thresholds. Applying
    // the older 85 m threshold again would restart local traffic too early.
    let chosen = assigned.filter(|id| source.is_some_and(|(owner, _)| owner == *id));
    let leader = chosen.or_else(|| vehicle_source(None, assigned, sample));
    let (traffic_source, old_source, foot) = with(|s| {
        let old_source = s.vehicle_source;
        s.vehicle_source = chosen.or_else(|| vehicle_source(old_source, assigned, sample));
        let foot = s.coverage.as_ref().is_some_and(|c| c.usable(now, here, leader) && c.foot(now));
        (s.vehicle_source, old_source, foot)
    });
    // With copies waiting for room, the gap they leave is not the game's to
    // fill: its own people would take that room.
    let short = leader.is_some() && crate::crashfix::people_short();
    // A fresh assignment stops a second generator while the shared
    // crowd loads. Removing a local walker needs separate evidence.
    let loading = with(|s| street::source_loading(&mut s.source_since, chosen, now));
    let foot = street::suppress(loading, foot, short);
    let lanes = [foot, traffic_source.is_some(), traffic_source.is_some()];
    if lanes[FOOT] { world::ambient_ped_density(m, 0.0); }
    if lanes[MOVING] { world::ambient_moving_density(m, 0.0); }
    if lanes[PARKED] { world::ambient_parked_density(m, 0.0); }
    hold_population(m, population_caps(true, view.world_now().map(crate::race::locked),
        lanes[MOVING] || lanes[PARKED], lanes[FOOT]), false);

    // Our objects: shares answered, NPCs handed to us, and what went.
    let ours: Vec<(u32, u32)> = view.objects.values().filter(|o| o.kind == ObjectKind::Ped && o.owner == me).map(|o| (o.id, o.tag)).collect();
    for (id, tag) in &ours {
        if with(|s| s.mine.contains_key(id)) {
            continue;
        }
        let object=&view.objects[id];
        let known=puppets::known_npc(*id);
        let pending=with(|s|s.pending.get(tag).copied());
        let candidate=pending.filter(|(_,_,model,pos)|puppets::ped_identity::original_share(*tag,known,*model,*pos,object.model,object.pos));
        if let Some((guid,_,_,_))=candidate {
            // Object id + source appearance, not a reused tag or recycled local handle.
            let Some(actual)=world::model_of(m,guid) else {continue};
            if actual==0 {continue}
            if actual!=object.model { client.remove_object(*id); continue; }
            with(|s|s.pending.remove(tag));
            with(|s| s.mine.insert(*id, Mine { driving: false, guid, last_sent: None, dead_since: None, remove_requested: None, looks_sender: Default::default() }));
            continue;
        }
        // Handed to us (its owner left): our clone is the real one now.
        let (ped, made) = puppets::take_npc(m, *id);
        let clone = ped.filter(|&guid| world::exists(m, guid));
        match (handed(clone.is_some(), HANDOVER.load(Ordering::Relaxed)), clone) {
            (Handed::Keep, Some(guid)) => {
                world::block_events(m, guid, false);
                world::end_tasks(m, guid);
                match world::vehicle_of(m, guid) {
                    Some(car) => drive_on(m, guid, car),
                    None => {
                        m.call(n::TASK_WANDER_STANDARD, &Args::new().guid(guid).float(10.0).int(10));
                    }
                }
                // The game's own again, as its other traffic, which it takes
                // away itself. Kept a script's, they stayed for good once
                // nobody was near: 100 such cars, and no other player's car
                // could be made here any more.
                if let Some(car) = made {
                    world::release(m, car);
                }
                world::release(m, guid);
                with(|s| {
                    s.mine.insert(*id, Mine { driving: false, guid, last_sent: None, dead_since: None, remove_requested: None, looks_sender: Default::default() });
                    s.taken += 1;
                });
                m.log(&format!("npcs: object {id} handed to us; its clone runs on its own now"));
            }
            (what, _) => {
                if let Some(car) = made {
                    puppets::retire_car(m, car);
                }
                if what == Handed::Decline { client.culled_object(*id) } else { client.remove_object(*id) }
            }
        }
    }
    // Ours no more (the server took it away): forget it.
    with(|s| s.refresh_owned(&ours));
    with(|s| s.pending.retain(|_, (_, at, ..)| at.elapsed() < PENDING_WAIT));

    let start = with(|s| *s.start.get_or_insert(now));
    let mine: Vec<_> = with(|s| s.mine.iter().map(|(id, x)| (*id, x.guid, x.last_sent, x.dead_since, x.remove_requested)).collect());
    let request_remove = |id| {
        if with(|s| s.mine.get_mut(&id).is_some_and(|mine| mine.ask_remove(now))) {
            client.remove_object(id);
        }
    };
    for (id, g, last_sent, dead_since, removing) in mine {
        if removing.is_some() {
            request_remove(id);
            continue;
        }
        match world::existence(m, g) {
            Some(false) => {
                // Gone without us: our game culled it. Alive, someone who
                // still sees it may keep it (the server decides).
                if HANDOVER.load(Ordering::Relaxed) && dead_since.is_none()
                    && with(|s| s.mine.get_mut(&id).is_some_and(|mine| mine.ask_remove(now)))
                {
                    client.culled_object(id);
                } else {
                    request_remove(id);
                }
                continue;
            }
            None => continue,
            Some(true) => {}
        }
        let Some(at) = game::coords(m, g) else { continue };
        // Shared only while someone is near enough to show it. If their
        // state briefly stops arriving, keep the current object identity.
        let unwanted = no_observer(at, view.states.iter().filter(|(id, _)| **id != me).map(|(_, (s, seen))| {
            (s.pos, now.saturating_duration_since(*seen))
        }));
        let dead = world::is_dead(m, g);
        let stale = dead && dead_since.is_some_and(|t| t.elapsed() > DEAD_KEEP);
        let car = crate::low_fps::span("npc_vehicle", || world::vehicle_of(m, g));
        // In a car it is shared only as its driver, with traffic on.
        let riding = car.is_some_and(|c| !traffic() || crate::low_fps::span("npc_seat", || world::ped_in_seat(m, c, -1)).is_some_and(|d| d != g));
        // Distance-based migration belongs to the server. Removing an NPC
        // earlier here would also remove it for an observer right beside it.
        if unwanted || stale || riding || quiet {
            request_remove(id);
            continue;
        }
        if dead && dead_since.is_none() {
            with(|s| s.mine.get_mut(&id).map(|x| x.dead_since = Some(now)));
        }
        let every = match car {
            _ if !watched(view, at) => SEND_UNWATCHED_EVERY,
            Some(_) => SEND_CAR_EVERY,
            None => SEND_EVERY,
        };
        with(|s| s.mine.get_mut(&id).map(|x| x.driving = car.is_some()));
        if view.vehicle_looks
            && let Some(car) = car
            && let Some(car_model) = world::model_of(m, car)
            && let Some(mut sender) = with(|s| s.mine.get_mut(&id).map(|x| std::mem::take(&mut x.looks_sender)))
        {
            let baseline = view.objects.get(&id).and_then(|o| o.looks.as_ref());
            crate::low_fps::span("npc_looks", || crate::vehicle_looks::drive_local(m, client, &mut sender, id, car, car_model, baseline, false));
            with(|s| s.mine.get_mut(&id).map(|x| x.looks_sender = sender));
        }
        if last_sent.is_none_or(|t| t.elapsed() >= every) {
            let seq = with(|s| {
                s.seq = s.seq.wrapping_add(1);
                s.seq
            });
            if let Some(state) = crate::low_fps::span("npc_state", || state_of(m, g, seq, crate::net::sample_clock())) {
                crate::low_fps::span("npc_send", || client.send_object_state(id, state));
            }
            with(|s| s.mine.get_mut(&id).map(|x| x.last_sent = Some(now)));
        }
    }

    if with(|s| s.scanned.is_some_and(|t| t.elapsed() < SCAN_EVERY)) {
        return;
    }
    with(|s| s.scanned = Some(now));
    // A third of the way between spots further each look.
    let turn = (start.elapsed().as_secs() % 3) as f32 / 3.0;
    let mut streets = Vec::new();
    if let Some((id, p)) = source {
        streets.push((id, [p.x, p.y, p.z]));
        for &other in &view.population_adjacent {
            if let Some((s, seen)) = view.states.get(&other)
                && now.saturating_duration_since(*seen) <= REPLICA_MAX_AGE {
                streets.push((other, s.pos));
            }
        }
    }
    let ours_at = |c: Vector3| source_at(&players, &streets, c) == Some(me);
    let seen_by_others = |c: Vector3| players.iter().any(|(p, q)| *p != me && (q[0] - c.x).hypot(q[1] - c.y) < SEEN);
    let replicas = if together && clearing() {
        realized_population(m, view, now)
    } else { RealizedPopulation::default() };
    let (expected, ready) = traffic_source.map_or(([0; LANES], [0; LANES]), |id| leader_coverage(m, view, &replicas, id, here, now));
    let next = with(|s| Coverage::next(s.coverage.as_ref(), now, here, leader, expected, ready));
    let verified = source.filter(|(id, _)| chosen == Some(*id)
        && street::complete(&next, now, expected[FOOT], ready[FOOT])
        && crate::race::current_lock().is_none()
        && world::health(m, player).is_some_and(|hp| hp > 0));
    let new_lanes = [street::suppress(loading, next.foot(now), short), lanes[MOVING], lanes[PARKED]];
    if new_lanes != lanes || old_source != traffic_source || (traffic_source.is_some() && with(|s| s.last_coverage_report.is_none_or(|t| t.elapsed() >= Duration::from_secs(15)))) {
        with(|s| s.last_coverage_report = Some(now));
        let status = format!("ev=population_coverage foot_ready={} foot_expected={} moving_ready={} moving_expected={} parked_ready={} parked_expected={} suppress={:03b} street={}",
            ready[FOOT], expected[FOOT], ready[MOVING], expected[MOVING], ready[PARKED], expected[PARKED],
            u8::from(new_lanes[FOOT]) | (u8::from(new_lanes[MOVING]) << 1) | (u8::from(new_lanes[PARKED]) << 2), chosen.is_some());
        m.log(&status);
        if crate::crash::enabled() { client.emit("sixm:stats", vec![status.into()]); }
    }
    let previous = with(|s| {
        s.coverage = Some(next);
        std::mem::take(&mut s.local_walkers)
    });
    // The extra grace prevents new local traffic, but never authorizes
    // cleanup using an old position.
    let vehicle_leader_at = source_pose.filter(|(_, age)| *age <= REPLICA_MAX_AGE).map(|(at, _)| at);
    // Clear only inside the actual overlap, not on a separate road or deck.
    let shared_vehicle_spot = |at| new_lanes[MOVING]
        && vehicle_leader_at.is_some_and(|p| in_authoritative_vehicle_scope(here, p, at));
    crate::parked::scan(m, client, view, together, quiet, &ours_at, &seen_by_others,
        &|model, at| near_replica(&replicas.cars, model, at, SAME_SPOT), &shared_vehicle_spot);
    if !together {
        return;
    }
    // People on foot.
    let mut walkers = street::Scan::default();
    let mut cleared = 0;
    let mut new_foot = 0;
    let mut candidates = Vec::new();
    for g in crate::low_fps::span("npc_scan", || people_around(m, here, turn)) {
        if !ambient(m, g, player) {
            continue;
        }
        let Some(c) = game::coords(m, g) else { continue };
        let Some(model) = world::model_of(m, g) else { continue };
        if puppets::pending_player_ped(g, model, c) {
            continue;
        }
        // Fill the limited first batch with people closest to a viewer.
        let rank = if local == Some(me) { street::priority(&players, me, c) } else { f32::INFINITY };
        candidates.push((rank, g, model, c));
    }
    candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, g, model, c) in candidates {
        if !ours_at(c) {
            let replaced = || near_replica(&replicas.foot, model, c, 1.8);
            if cleared < CLEAR_MOST && clearing() && (if local.is_none() { replaced() } else {
                verified.is_some_and(|(id, at)| in_authoritative_vehicle_scope(here, at, c)
                    && (at.z - c.z).abs() < 6. && source_at(&players, &streets, c) == Some(id)
                    && walkers.removable(&previous, m, id, g, model, now))
            }) {
                delete_ambient(m, g);
                with(|s| s.cleared += 1);
                cleared += 1;
            }
            continue;
        }
        let most = if traffic() { MAX_ALL - MAX_TRAFFIC } else { MAX_SHARED };
        let full = with(|s| s.mine.values().filter(|x| !x.driving).count() + s.pending.len()) >= most;
        if !seen_by_others(c) || c.distance(here) > share_radius() || world::is_dead(m, g) {
            continue;
        }
        if full || new_foot >= MAX_NEW_FOOT_PER_SCAN {
            // The replication budget is not a reason to clear local scenery.
            continue;
        }
        share(client, g, model, c, world::heading(m, g).unwrap_or(0.0), now);
        new_foot += 1;
    }
    with(|s| s.local_walkers = walkers);
    if !traffic() {
        return;
    }
    // Cars with a driver (empty ones are `parked`'s).
    let mut cars: Vec<(f32, Guid, Vector3)> = crate::pool::vehicles().unwrap_or_default().into_iter().filter_map(|car| game::coords(m, car).map(|c| (c.distance(here), car, c)))
        // Same exclusion (including unordered distances), before the stable sort.
        .filter(|(far, _, _)| in_scan(*far)).collect();
    // Nearest first: what the caps leave out is the farthest.
    cars.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut cleared = 0;
    let mut new_moving = 0;
    for (_, car, c) in cars {
        let Some(driver) = traffic_driver(m, car, player).filter(|&d| !is_shared(d)) else { continue };
        let Some(model) = world::model_of(m, driver) else { continue };
        if game::coords(m, driver).is_some_and(|at| puppets::pending_player_ped(driver, model, at)) {
            continue;
        }
        let duplicate = world::model_of(m, car).is_some_and(|model| near_replica(&replicas.cars, model, c, SAME_SPOT));
        let strict_follower = shared_vehicle_spot(c);
        let ours = ours_at(c);
        if strict_follower || !ours {
            // Do not clear a native traffic group with unresolved seats,
            // passengers, or a vehicle that the local player has used.
            let verified_native = m.call(n::GET_ENTITY_POPULATION_TYPE, &Args::new().guid(driver))
                .is_some_and(|r| matches!(r.int(), 4 | 6))
                && m.call(n::IS_ENTITY_A_MISSION_ENTITY, &Args::new().guid(car)).is_some_and(|r| !r.bool())
                && !crate::parked::protected_car(car);
            if can_retire_duplicate(strict_follower, ours, duplicate) && verified_native && clearing() && cleared < CLEAR_CARS_MOST
                && traffic_group_is_driver_only(
                    driver,
                    m.call(n::GET_VEHICLE_MAX_NUMBER_OF_PASSENGERS, &Args::new().guid(car)).map(|r| r.int()),
                    |seat| world::seat_occupant(m, car, seat),
                )
            {
                delete_ambient(m, driver);
                delete_car(m, car);
                with(|s| s.cleared += 1);
                cleared += 1;
            }
            continue;
        }
        let (driving, all) = with(|s| (s.mine.values().filter(|x| x.driving).count(), s.mine.len() + s.pending.len()));
        if !seen_by_others(c) || world::is_dead(m, driver) {
            continue;
        }
        if driving >= MAX_TRAFFIC || all >= MAX_ALL || new_moving >= MAX_NEW_MOVING_PER_SCAN {
            continue;
        }
        share(client, driver, model, c, world::heading(m, car).unwrap_or(0.0), now);
        new_moving += 1;
    }
}

fn share(client: &Client, g: Guid, model: u64, c: Vector3, heading: f32, now: Instant) {
    let tag = with(|s| {
        s.next_tag = s.next_tag.wrapping_add(1).max(1);
        s.pending.insert(s.next_tag, (g, now, model, [c.x,c.y,c.z]));
        s.shared += 1;
        s.next_tag
    });
    client.share(ObjectKind::Ped, model, [c.x, c.y, c.z], heading, tag);
}

/// The candidate still has exactly its verified driver. Unreadable seats,
/// any passenger (including an unreplicated NPC), or an unknown size all defer.
fn traffic_group_is_driver_only(
    driver: Guid,
    passenger_count: Option<i32>,
    mut seat: impl FnMut(i32) -> Option<Option<Guid>>,
) -> bool {
    let Some(count) = passenger_count.and_then(crate::world::capped_passengers) else { return false; };
    seat(-1) == Some(Some(driver)) && (0..count).all(|index| seat(index) == Some(None))
}

/// Our traffic the server's cleanup (`sixm:traffic_clear`) may take away is
/// never within this (m) of our player ...
const STUCK_KEEP_NEAR: f32 = 60.0;
/// ... and at most this many cars go in [`STUCK_WINDOW`], whatever the server
/// asks: a busy or faulty script never empties a street at once.
const STUCK_MOST: usize = 12;
const STUCK_WINDOW: Duration = Duration::from_secs(10);

static STUCK_CLEARED: Mutex<Vec<Instant>> = Mutex::new(Vec::new());

/// What was read of one car before taking it away ([`clear_stuck`]).
#[derive(Clone, Copy, Debug, Default)]
struct StuckReads {
    /// Metres from our player; None unread.
    distance: Option<f32>,
    on_screen: Option<bool>,
    /// Our player is in it (or that could not be read).
    ours: bool,
    /// Every seat read, and only the game's own people in them.
    aboard_ok: bool,
}

/// Unread is never proof: each read must say the car can go unnoticed.
fn stuck_may_go(r: StuckReads) -> bool {
    !r.ours && r.aboard_ok && r.on_screen == Some(false) && r.distance.is_some_and(|d| d > STUCK_KEEP_NEAR)
}

/// How many more may go now, cars taken away at `cleared`.
fn stuck_room(cleared: &mut Vec<Instant>, now: Instant) -> usize {
    cleared.retain(|t| now.saturating_duration_since(*t) < STUCK_WINDOW);
    STUCK_MOST.saturating_sub(cleared.len())
}

/// The server's traffic cleanup asks for these drivers of ours (object ids)
/// to go with their cars: traffic stuck where no player is. Its view is
/// positions only, so this game has the last say: never a car a player is
/// in or near, one on our screen, or one with anyone aboard but the game's
/// own people. The rest go as any retired car does (hidden, then deleted a
/// few a tick), and their shared ids with them, so every copy goes too.
/// Returns how many cars went.
pub fn clear_stuck(m: &Mod, client: &Client, ids: &[u32]) -> usize {
    let now = Instant::now();
    let Some(player) = game::player_ped(m) else { return 0 };
    let here = game::coords(m, player);
    let mut room = stuck_room(&mut STUCK_CLEARED.lock().unwrap_or_else(|e| e.into_inner()), now);
    let mut gone = 0;
    for id in ids {
        if room == 0 { break; }
        let driver = with(|s| s.mine.get(id)
            .filter(|x| x.driving && x.dead_since.is_none() && x.remove_requested.is_none())
            .map(|x| x.guid));
        let Some(driver) = driver else { continue };
        let Some(car) = world::vehicle_of(m, driver) else { continue };
        if world::ped_in_seat(m, car, -1) != Some(driver) { continue; }
        // The car the driver is in now must still be the game's own traffic:
        // a driver that moved to a car someone claims, a mission or a kept
        // car, or one our player has used, keeps it.
        let native = traffic_driver(m, car, player) == Some(driver)
            && m.call(n::GET_ENTITY_POPULATION_TYPE, &Args::new().guid(driver)).is_some_and(|r| matches!(r.int(), 4 | 6))
            && m.call(n::IS_ENTITY_A_MISSION_ENTITY, &Args::new().guid(car)).is_some_and(|r| !r.bool())
            && !crate::parked::protected_car(car);
        if !native { continue; }
        let aboard = occupants(m, car);
        let aboard_ok = aboard.as_ref().is_some_and(|people| people.iter().all(|&p| p != player
            && !puppets::is_puppet(p) && !crate::is_ours(p)
            && m.call(n::IS_PED_A_PLAYER, &Args::new().guid(p)).map(|r| r.bool()) == Some(false)));
        let reads = StuckReads {
            distance: here.zip(game::coords(m, car)).map(|(a, b)| a.distance(b)),
            on_screen: m.call(n::IS_ENTITY_ON_SCREEN, &Args::new().guid(car)).map(|r| r.bool()),
            ours: !puppets::car_is_clear(m, car),
            aboard_ok,
        };
        if !stuck_may_go(reads) { continue; }
        for p in aboard.unwrap_or_default() {
            let shared = with(|s| s.mine.iter_mut().find(|(_, x)| x.guid == p)
                .and_then(|(oid, x)| x.ask_remove(now).then_some(*oid)));
            if let Some(oid) = shared { client.remove_object(oid); }
            puppets::retire(m, p);
        }
        puppets::retire_car(m, car);
        STUCK_CLEARED.lock().unwrap_or_else(|e| e.into_inner()).push(now);
        room -= 1;
        gone += 1;
    }
    gone
}

/// Everyone in `car`, driver first; None if a seat or its size can't be read.
fn occupants(m: &Mod, car: Guid) -> Option<Vec<Guid>> {
    let seats = m.call(n::GET_VEHICLE_MAX_NUMBER_OF_PASSENGERS, &Args::new().guid(car))
        .and_then(|v| world::capped_passengers(v.int()))?;
    let mut people = Vec::new();
    for seat in -1..seats {
        if let Some(p) = world::seat_occupant(m, car, seat)? { people.push(p); }
    }
    Some(people)
}

#[test]
fn stuck_traffic_goes_only_unseen_and_far() {
    let far = StuckReads { distance: Some(120.0), on_screen: Some(false), ours: false, aboard_ok: true };
    assert!(stuck_may_go(far));
    assert!(!stuck_may_go(StuckReads { distance: Some(40.0), ..far }));
    assert!(!stuck_may_go(StuckReads { distance: None, ..far }));
    assert!(!stuck_may_go(StuckReads { on_screen: Some(true), ..far }));
    assert!(!stuck_may_go(StuckReads { on_screen: None, ..far }));
    assert!(!stuck_may_go(StuckReads { ours: true, ..far }));
    assert!(!stuck_may_go(StuckReads { aboard_ok: false, ..far }));
}

#[test]
fn stuck_traffic_goes_a_few_at_a_time() {
    let start = Instant::now();
    let mut cleared = vec![start; STUCK_MOST - 2];
    assert_eq!(stuck_room(&mut cleared, start), 2);
    cleared.extend([start, start]);
    assert_eq!(stuck_room(&mut cleared, start + Duration::from_secs(1)), 0);
    assert_eq!(stuck_room(&mut cleared, start + STUCK_WINDOW), STUCK_MOST);
}

/// Retires traffic through the occupancy check before hiding or freezing it.
pub fn delete_car(m: &Mod, car: Guid) {
    puppets::retire_car(m, car);
}

/// The game's own driver of `car`, if it is traffic nothing of ours claims
/// and our player is not in it.
fn traffic_driver(m: &Mod, car: Guid, player: Guid) -> Option<Guid> {
    if puppets::is_puppet(car) || crate::objects::is_object(car) || crate::is_ours(car) || world::vehicle_of(m, player) == Some(car) {
        return None;
    }
    let driver = world::ped_in_seat(m, car, -1)?;
    let claimed = driver == player
        || puppets::is_puppet(driver)
        || crate::objects::is_object(driver)
        || crate::is_ours(driver)
        || is(m, n::IS_ENTITY_A_MISSION_ENTITY, driver);
    (!claimed).then_some(driver)
}

/// A car of the game's own that nothing of ours claims, our player hasn't
/// used and nobody is in (every seat read as empty), moving.
fn empty_moving(m: &Mod, car: Guid, player: Guid) -> bool {
    if puppets::is_puppet(car) || crate::objects::is_object(car) || crate::is_ours(car)
        || world::vehicle_of(m, player) == Some(car) || crate::parked::protected_car(car)
        || !world::exists(m, car)
    {
        return false;
    }
    // Read in order, cheapest first, and stop at the first read that rules
    // the car out: most cars near us are parked, and cost two calls, as
    // before. What was read goes to the pure check all the same.
    use crate::ghost_cars::{Reads, eligible};
    let mut r = Reads { mission: None, speed: None, seats: None, driver_free: None };
    r.mission = m.call(n::IS_ENTITY_A_MISSION_ENTITY, &Args::new().guid(car)).map(|v| v.bool());
    if r.mission != Some(false) { return false; }
    r.speed = m.call(n::GET_ENTITY_SPEED, &Args::new().guid(car)).map(|v| v.float());
    if !r.speed.is_some_and(crate::ghost_cars::moving) { return false; }
    let Some(passengers) = m.call(n::GET_VEHICLE_MAX_NUMBER_OF_PASSENGERS, &Args::new().guid(car))
        .and_then(|v| world::capped_passengers(v.int())) else { return false };
    let mut seats = Vec::new();
    for seat in -1..passengers {
        let empty = world::seat_occupant(m, car, seat).map(|who| who.is_none());
        seats.push(empty);
        if empty != Some(true) { return false; }
    }
    r.seats = Some(seats);
    r.driver_free = m.call(n::IS_VEHICLE_SEAT_FREE, &Args::new().guid(car).int(-1)).map(|v| v.bool());
    eligible(&r)
}

/// What we do with an NPC the server handed to us.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Handed {
    /// Our clone of it is the real one now.
    Keep,
    /// No copy here (not made yet, or waiting for a place): pass it on. Said
    /// as a cull, the server offers it to the next game that sees it, never
    /// to us again for 30 s, and removes it with nobody left. Older servers
    /// remove it, as before.
    Decline,
    /// Gone for everyone (hand-over off: as before it).
    Remove,
}

fn handed(clone: bool, handover: bool) -> Handed {
    match (clone, handover) {
        (true, _) => Handed::Keep,
        (false, true) => Handed::Decline,
        (false, false) => Handed::Remove,
    }
}

/// Takes away ghost cars near us (`crate::ghost_cars`), twice a second: at
/// most [`crate::ghost_cars::MOST_PER_LOOK`] a look, and only one nothing
/// holds on to right now ([`ghost_around`]). One that must stay is logged once.
fn take_ghosts(m: &Mod, player: Guid, here: Vector3) {
    if !GHOSTS.load(Ordering::Relaxed) {
        // Off forgets what it saw: turned on again, every car starts at 0.
        with(|s| { s.ghosts = Default::default(); s.ghosts_looked = None; s.ghosts_kept.clear(); });
        return;
    }
    let now = Instant::now();
    if with(|s| s.ghosts_looked.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(500))) {
        return;
    }
    let cars = crate::pool::vehicles();
    let near: Vec<Guid> = cars.clone().unwrap_or_default().into_iter()
        .filter(|&car| game::coords(m, car).is_some_and(|c| c.distance(here) <= crate::ghost_cars::NEAR))
        .filter(|&car| empty_moving(m, car, player))
        .collect();
    let due = with(|s| {
        s.ghosts_looked = Some(now);
        s.ghosts_kept.retain(|g| near.contains(g));
        s.ghosts.look(near.iter().copied(), now)
    });
    if due.is_empty() { return; }
    // Where every car and person is, read once for all the due cars.
    let placed = |pool: Option<Vec<Guid>>| pool.map(|all| all.into_iter()
        .filter_map(|g| game::coords(m, g).map(|c| (g, c))).collect::<Vec<_>>());
    let cars = placed(cars);
    let people = placed(crate::pool::peds().map(|mut p| { p.push(player); p }));
    let mut taken = 0;
    for car in due {
        if taken >= crate::ghost_cars::MOST_PER_LOOK { break; }
        let refused = crate::ghost_cars::refusal(&ghost_around(m, car, cars.as_deref(), people.as_deref()));
        let model = world::model_of(m, car).map_or_else(|| "?".into(), |v| format!("{v:016x}"));
        with(|s| s.ghosts.done(car));
        if let Some(why) = refused {
            if with(|s| { s.ghosts_kept_count += 1; s.ghosts_kept.insert(car) }) {
                m.log(&format!("npcs: ghost car {car} ({model}): empty and moving near us, kept: {why}"));
            }
            continue;
        }
        m.log(&format!("npcs: ghost car {car} ({model}): empty and moving near us for {}s, taken away", crate::ghost_cars::FOR.as_secs()));
        delete_car(m, car);
        taken += 1;
        with(|s| s.ghosts_gone += 1);
    }
}

/// What holds on to a due ghost car, read now (#732): its kind, attachments
/// either way, and the people near it, the player too. `cars` and `people`
/// are the pools with where each is (None: unread).
fn ghost_around(m: &Mod, car: Guid, cars: Option<&[(Guid, Vector3)]>, people: Option<&[(Guid, Vector3)]>) -> crate::ghost_cars::Around {
    use crate::ghost_cars::LOOK_AROUND;
    let at = game::coords(m, car);
    let parent = |g: Guid| m.call(n::GET_ENTITY_ATTACHED_TO, &Args::new().guid(g)).map(|r| r.guid());
    let is_car = world::model_of(m, car)
        .and_then(|model| m.call(n::IS_THIS_MODEL_A_CAR, &Args::new().u64(model)))
        .map(|r| r.bool());
    let attached = parent(car).map(|p| p != Guid::NONE);
    // Another vehicle near it that hangs on it; any unread one leaves it unread.
    let towing = at.zip(cars).and_then(|(at, cars)| {
        let mut hangs = false;
        for &(other, c) in cars {
            if other == car || c.distance(at) > LOOK_AROUND { continue; }
            hangs |= parent(other)? == car;
        }
        Some(hangs)
    });
    // Everyone near it: how close the closest is, and whether anyone is getting
    // into any vehicle. Not which one: GET_VEHICLE_PED_IS_ENTERING on other
    // people faulted in this build (title+0x2146676, live 2026-12-19) and was
    // blocked, which left every car unread and kept. IS_PED_GETTING_INTO_A_VEHICLE
    // is read live elsewhere; anyone getting into anything near keeps the car.
    let near = at.zip(people).and_then(|(at, people)| {
        let mut nearest = f32::INFINITY;
        let mut boarding = Vec::new();
        for &(p, c) in people {
            let d = c.distance(at);
            if d > LOOK_AROUND { continue; }
            nearest = nearest.min(d);
            boarding.push(m.call(n::IS_PED_GETTING_INTO_A_VEHICLE, &Args::new().guid(p)).map(|r| r.bool()));
        }
        Some((nearest, crate::ghost_cars::anyone_getting_in(boarding)?))
    });
    crate::ghost_cars::Around {
        is_car,
        attached,
        towing,
        entering: near.map(|(_, e)| e),
        nearest_person: near.map(|(d, _)| d),
    }
}

/// For `mod sixm traffic`: the game's vehicles by distance (under 100 m,
/// 100-250, beyond), how many are empty and how many of those move, and the
/// drivers' population types, with `m` for a mission entity.
pub fn traffic_report(m: &Mod) -> String {
    let Some(player) = game::player_ped(m) else { return "no player".into() };
    let Some(here) = game::coords(m, player) else { return "no position".into() };
    let mut bands = [[0u32; 3]; 3];
    let mut drivers: BTreeMap<String, u32> = BTreeMap::new();
    for car in crate::pool::vehicles().unwrap_or_default() {
        let Some(c) = game::coords(m, car) else { continue };
        let d = c.distance(here);
        let band = if d < 100.0 { 0 } else if d < 250.0 { 1 } else { 2 };
        bands[band][0] += 1;
        match world::ped_in_seat(m, car, -1) {
            None => {
                bands[band][1] += 1;
                if world::speed(m, car) > crate::ghost_cars::MOVING { bands[band][2] += 1; }
            }
            Some(driver) => {
                let pop = m.call(n::GET_ENTITY_POPULATION_TYPE, &Args::new().guid(driver)).map_or(-1, |r| r.int());
                let mission = if is(m, n::IS_ENTITY_A_MISSION_ENTITY, driver) { "m" } else { "" };
                let model = world::model_of(m, car).map_or_else(|| "?".into(), |v| format!("{v:016x}"));
                let key = if mission.is_empty() { format!("pop{pop}") } else { format!("pop{pop}m {model}") };
                *drivers.entry(key).or_default() += 1;
            }
        }
    }
    let band = |b: [u32; 3], name: &str| format!("{name}: {} cars, {} empty, {} of those moving", b[0], b[1], b[2]);
    format!("{}; {}; {}; drivers {:?}; ghost cars taken away {}, kept {}",
        band(bands[0], "under 100 m"), band(bands[1], "100-250 m"), band(bands[2], "beyond"), drivers,
        with(|s| s.ghosts_gone), with(|s| s.ghosts_kept_count))
}

/// Lets a driver handed to us carry on down the road.
fn drive_on(m: &Mod, driver: Guid, car: Guid) {
    m.call(n::TASK_VEHICLE_DRIVE_WANDER, &Args::new().guid(driver).guid(car).float(12.0).int(786_603).int(0));
}

/// An impact on one of our NPCs (from player `from`, whose puppet here is
/// `source`): the game's own damage path, as for our own ped. False when it
/// is not ours.
pub fn apply(m: &Mod, impact: &Impact, source: Option<Guid>) -> bool {
    let EntityRef::Object(id) = impact.target else { return false };
    let Some(g) = with(|s| s.mine.get(&id).map(|x| x.guid)) else { return false };
    if world::exists(m, g) && !world::is_dead(m, g) {
        let before = world::health(m, g);
        world::apply_damage(m, g, impact.damage, impact.bone, source, impact.weapon);
        m.log(&format!("npcs: object {id} ({g}) took a {:?} for {}: health {before:?} -> {:?}", impact.kind, impact.damage, world::health(m, g)));
    }
    true
}

/// For `mod sixm npcs`.
pub fn report(view: Option<&View>) -> String {
    let Some(view) = view else { return "not connected".into() };
    let theirs = view.objects.values().filter(|o| o.kind == ObjectKind::Ped && Some(o.owner) != view.id).count();
    let who = match view.population_source.or(view.population_leader) {
        Some(id) if Some(id) == view.id => "sharing our street with nearby players".into(),
        Some(l) => format!("one world with #{l} and those near"),
        None if view.population_followers > 0 => format!("one world with {} near", view.population_followers),
        None => "nobody near: our world as it is".into(),
    };
    with(|s| {
        let pools = (crate::pool::peds().map_or(0, |v| v.len()), crate::pool::vehicles().map_or(0, |v| v.len()));
        let line = format!(
            "{who}; in the game {} peds, {} vehicles; {} NPCs shared ({} driving, {} asked), {theirs} of others' here; since the start {} shares, {} of ours cleared, {} taken over",
            pools.0,
            pools.1,
            s.mine.len(),
            s.mine.values().filter(|x| x.driving).count(),
            s.pending.len(),
            s.shared,
            s.cleared,
            s.taken
        );
        let near: Vec<String> = s.mine.iter().take(8).map(|(id, x)| format!("{id}: {}", x.guid)).collect();
        if near.is_empty() { line } else { format!("{line}\n{}", near.join("\n")) }
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_handed_npc_is_kept_with_a_clone_else_passed_on_or_removed_when_off() {
        use super::{Handed, handed};
        assert_eq!(handed(true, true), Handed::Keep);
        assert_eq!(handed(true, false), Handed::Keep);
        // No clone yet: the server can still give it to a third game.
        assert_eq!(handed(false, true), Handed::Decline);
        assert_eq!(handed(false, false), Handed::Remove);
    }

    use super::*;

    #[test]
    fn traffic_cleanup_requires_every_passenger_seat_and_the_exact_driver() {
        let driver = Guid { low: 11, high: 1 };
        let passenger = Guid { low: 12, high: 1 };
        assert!(traffic_group_is_driver_only(driver, Some(7), |s| Some((s == -1).then_some(driver))));
        assert!(!traffic_group_is_driver_only(driver, Some(7), |s| {
            if s == 6 { return Some(Some(passenger)); }
            Some((s == -1).then_some(driver))
        }));
        assert!(!traffic_group_is_driver_only(driver, Some(7), |s| (s != 5).then_some((s == -1).then_some(driver))));
        assert!(!traffic_group_is_driver_only(driver, Some(3), |s| Some((s == -1).then_some(passenger))));
        assert!(!traffic_group_is_driver_only(driver, None, |_| Some(None)));
    }

    #[test]
    fn removing_keeps_guid_claimed_until_server_acknowledges() {
        let now = Instant::now();
        let guid = Guid { low: 123, high: 1 };
        let mut npcs = Npcs::default();
        npcs.mine.insert(7, Mine {
            driving: false, guid, last_sent: None, dead_since: None, remove_requested: None,
            looks_sender: Default::default(),
        });
        assert!(npcs.mine.get_mut(&7).unwrap().ask_remove(now));
        assert!(!npcs.mine.get_mut(&7).unwrap().ask_remove(now + Duration::from_secs(1)));
        npcs.refresh_owned(&[(7, 1)]);
        assert!(npcs.is_shared(guid), "do not rediscover the original before remove ack");
        assert!(npcs.mine.get_mut(&7).unwrap().ask_remove(now + REMOVE_RETRY));
        npcs.refresh_owned(&[]);
        assert!(!npcs.is_shared(guid), "release the claim on removal or transfer");
    }

    #[test]
    fn only_known_nearby_observers_hold_interest_for_a_bounded_grace() {
        let at = Vector3::new(0.0, 0.0, 0.0);
        let far = ([SEEN + 1.0, 0.0, 0.0], Duration::ZERO);
        let near = [SEEN - 1.0, 0.0, 0.0];
        assert!(no_observer(at, std::iter::empty()));
        assert!(no_observer(at, [far].into_iter()));
        assert!(!no_observer(at, [far, (near, OBSERVER_GRACE)].into_iter()));
        assert!(no_observer(at, [(near, OBSERVER_GRACE + Duration::from_millis(1))].into_iter()));
    }

    #[test]
    fn assigned_vehicle_source_survives_jitter_but_not_unassignment_or_stale_pose() {
        let fresh = Duration::from_millis(50);
        assert_eq!(vehicle_source(None, Some(1), Some((80., fresh))), Some(1));
        assert_eq!(vehicle_source(None, Some(1), Some((95., fresh))), None);
        assert_eq!(vehicle_source(Some(1), Some(1), Some((95., Duration::from_secs(3)))), Some(1));
        assert_eq!(vehicle_source(Some(1), Some(1), Some((106., fresh))), None);
        assert_eq!(vehicle_source(Some(1), Some(1), Some((80., Duration::from_secs(5)))), None);
        assert_eq!(vehicle_source(Some(1), Some(2), Some((95., fresh))), None);
        assert_eq!(vehicle_source(Some(1), Some(2), Some((80., fresh))), Some(2));
        assert_eq!(vehicle_source(Some(1), None, Some((80., fresh))), None);
        assert_eq!(vehicle_source(Some(1), Some(1), Some((f32::NAN, fresh))), None);
    }

    #[test]
    fn only_the_shared_road_is_eligible_for_vehicle_cleanup() {
        let here = Vector3::new(0., 0., 0.);
        let leader = Vector3::new(10., 0., 0.);
        assert!(in_authoritative_vehicle_scope(here, leader, Vector3::new(12., 0., 0.)));
        assert!(!in_authoritative_vehicle_scope(here, leader, Vector3::new(56., 0., 0.)));
        assert!(!in_authoritative_vehicle_scope(here, leader, Vector3::new(12., 0., 6.)));
        assert!(!in_authoritative_vehicle_scope(here, Vector3::new(85., 0., 0.), Vector3::new(-20., 0., 0.)));
    }

    #[test]
    fn parked_coverage_requires_nearby_proven_position() {
        let here = Vector3::new(0.0, 0.0, 0.0);
        let at = Vector3::new(32.0, 0.0, 0.0);
        assert!(replica_at_authoritative_spot(here, at, Vector3::new(36.0, 0.0, 0.0)));
        assert!(!replica_at_authoritative_spot(here, at, Vector3::new(47.0, 0.0, 0.0)));
        let far = Vector3::new(60.0, 0.0, 0.0);
        assert!(!replica_at_authoritative_spot(here, far, far));
    }
    #[test]
    fn cleanup_requires_a_realized_replica_at_the_same_spot() {
        let here = Vector3::new(0.0, 0.0, 0.0);
        assert!(!near_replica(&[], 2, here, SAME_SPOT));
        assert!(!near_replica(&[(2, Vector3::new(0.0, 0.0, SAME_SPOT + 0.1))], 2, here, SAME_SPOT));
        let near = [(2, Vector3::new(SAME_SPOT - 0.1, 0.0, 0.0))];
        assert!(!near_replica(&near, 3, here, SAME_SPOT));
        assert!(near_replica(&near, 2, here, SAME_SPOT));
    }

    #[test]
    fn local_population_uses_the_driver_even_when_the_passenger_joined_first() {
        let players = [(1, [0.; 3]), (2, [1., 0., 0.])];
        let driver = &players[1..];
        let at = Vector3::new(5., 0., 0.);
        assert_eq!(source_at(&players, &[], at), Some(1));
        assert_eq!(source_at(&players, driver, at), Some(2));
        // Outside the assignment the established per-spot rule still applies.
        assert_eq!(source_at(&players, driver, Vector3::new(5., 0., 6.)), Some(1));
        assert_eq!(source_at(&players, driver, Vector3::new(-199., 0., 0.)), Some(1));
    }

    #[test]
    fn local_population_neighbours_agree_at_a_junction() {
        let players = [(1, [0.; 3]), (2, [100., 0., 0.])];
        for sources in [players, [players[1], players[0]]] {
            assert_eq!(source_at(&players, &sources, Vector3::new(50., 0., 0.)), Some(1));
            assert_eq!(source_at(&players, &sources, Vector3::new(60., 0., 0.)), Some(2));
        }
    }

    #[test]
    fn local_population_stops_using_a_stale_or_distant_street() {
        let here = Vector3::default();
        let other = Vector3::new(80., 0., 0.);
        let at = |age| Some((other, age));
        assert_eq!(local_source(7, here, Some(7), None), Some((7, here)));
        assert_eq!(local_source(7, here, Some(9), at(REPLICA_MAX_AGE)), Some((9, other)));
        assert_eq!(local_source(7, here, None, at(Duration::ZERO)), None);
        assert_eq!(local_source(7, here, Some(9), None), None);
        assert_eq!(local_source(7, here, Some(9), at(Duration::from_secs(3))), None);
        for observer in [Vector3::new(-61., 0., 0.), Vector3::new(80., 0., 6.)] {
            assert_eq!(local_source(7, observer, Some(9), at(Duration::ZERO)), None);
        }
    }

    #[test]
    fn every_spot_has_one_player_in_charge() {
        let two = [(1, [0.0, 0.0, 0.0]), (2, [100.0, 0.0, 0.0])];
        // Near both: the earliest.
        assert_eq!(authority(&two, [90.0, 0.0, 0.0]), Some(1));
        // Beyond the first's reach: the other.
        assert_eq!(authority(&two, [200.0, 0.0, 0.0]), Some(2));
        // Near nobody: the nearest.
        assert_eq!(authority(&two, [900.0, 0.0, 0.0]), Some(2));
        assert_eq!(authority(&two, [-900.0, 0.0, 0.0]), Some(1));
    }
}
