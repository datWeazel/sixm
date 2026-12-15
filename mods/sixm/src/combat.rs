//! Phase 3: fights and the shared world, on the game's side.
//!
//! - **Hits.** Each game owns its player's ped, so damage is applied where
//!   the victim plays. A puppet has its player's health, so the game's own
//!   melee and weapons treat it as anyone; health the player takes off it
//!   goes to its player as an impact ([`crate::puppets`] counts it), and an
//!   impact that comes in is applied to our own ped with
//!   `APPLY_DAMAGE_TO_PED` and its weapon, bone and source.
//! - **Deaths.** When our ped dies we say so, with whoever hit us last (in
//!   the last [`KILL_WINDOW`]) as the killer, and our state carries
//!   `flags::DEAD`: puppets of us die too. [`RESPAWN_AFTER`] later we
//!   come back with `NETWORK_RESURRECT_LOCAL_PLAYER` where we died (or at
//!   `mod sixm spawnpoint`), unless the game brought us back itself or a
//!   resource holds the respawn (`health.hold`, for up to [`HOLD_LIMIT`]
//!   after the death) or revives us first (`health.revive`).
//! - **Swings.** When our player starts a melee attack we say so, with the
//!   player whose puppet it is aimed at; every other game has our puppet
//!   attack the same way (`TASK_MELEE`), so it fights back when we do. The
//!   game's AI does no melee damage while connected: only hits players
//!   land count.
//! - **The world.** The server's clock, weather and ambient setting are
//!   kept in this game: the game's clock is stopped and set to the server's
//!   every second, the weather is set when it changes, and with ambient off
//!   the game's people and traffic are cleared every frame.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use larp_mod_api::{Args, Guid, Mod, Vector3, game, natives as n};
use larp_net::{Client, EntityRef, Event, Impact, View, World};

use crate::{puppets, world};
#[path = "fight_kind.rs"] mod fight_kind;

#[path="fight_fall.rs"]
pub(crate) mod fall;

/// A hit this long before our death makes its player the killer.
pub const KILL_WINDOW: Duration = Duration::from_secs(10);
pub const RESPAWN_AFTER: Duration = Duration::from_secs(5);
/// A resource's hold keeps us down no longer than this after the death.
pub const HOLD_LIMIT: Duration = Duration::from_secs(10 * 60);
const CLOCK_SET_EVERY: Duration = Duration::from_secs(1);

use std::sync::atomic::{AtomicBool, Ordering};

static FALLS: AtomicBool = AtomicBool::new(true);
pub(crate) fn falls() -> bool { FALLS.load(Ordering::Relaxed) }
static REACT: AtomicBool = AtomicBool::new(true);
pub fn reactions() -> bool { REACT.load(Ordering::Relaxed) }
static PAIR: AtomicBool = AtomicBool::new(false);


pub fn option(name: Option<&str>, value: Option<&str>) -> Result<String, String> {
    let usage = "fight react|pair|falls on|off";
    let flag = match name {
        Some("pair") => &PAIR,
        Some("falls") => &FALLS,
        Some("react") => &REACT,
        _ => return Err(usage.into()),
    };
    let on = match value {
        Some("on") => true,
        Some("off") => false,
        _ => return Err(usage.into()),
    };
    flag.store(on, Ordering::Relaxed);
    Ok(format!("fight {} {}", name.unwrap(), value.unwrap()))
}

#[derive(Default)]
struct TraceBudget {
    recent: [Option<Instant>; 10],
    next: usize,
}

impl TraceBudget {
    fn take(&mut self, now: Instant) -> bool {
        if self.recent[self.next].is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(1)) {
            return false;
        }
        self.recent[self.next] = Some(now);
        self.next = (self.next + 1) % self.recent.len();
        true
    }
}

#[test]
fn fight_lines_have_a_rolling_limit() {
    let mut b = TraceBudget::default();
    let now = Instant::now();
    for _ in 0..10 { assert!(b.take(now)); }
    assert!(!b.take(now + Duration::from_millis(999)));
    assert!(b.take(now + Duration::from_secs(1)));
}

// Pair mode labels the other endpoint bot only for an isolated rig trial.
// No action key on 189; never emit shown on receipt or applied on dispatch.
pub fn trace(m: &Mod, event: &str, target: &str, damage: i32, bone: i32) {
    static BUDGET: std::sync::LazyLock<Mutex<TraceBudget>> = std::sync::LazyLock::new(Default::default);
    if !BUDGET.lock().unwrap_or_else(|e| e.into_inner()).take(Instant::now()) { return; }
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis();
    let label = if target == "peer" && PAIR.load(Ordering::Relaxed) { "bot" } else { target };
    m.log(&format!("FIGHT {ms} {event} - {label} {damage} {bone}"));
}

struct Combat {
    /// Who hit us last, with what, when.
    last_hit: Option<(u32, u64, Instant)>,
    /// Dead since; whether the server was told.
    dead: Option<Instant>,
    /// Where we died, to come back there.
    died_at: Option<(Vector3, f32)>,
    spawn_point: Option<(Vector3, f32)>,
    /// The world as last applied here.
    applied: Option<World>,
    weather: LocalWeather,
    clock_checked: Option<Instant>,
    clock_logged: Option<Instant>,
    /// Counts since the connection, for `mod sixm fights`.
    hits_given: u32,
    damage_given: i32,
    hits_taken: u32,
    damage_taken: i32,
    deaths: u32,
    kills: u32,
    /// Whether our player was in a melee action last tick, and swings
    /// thrown and replayed (sent by others) since the connection.
    swing_edge: SwingEdge,
    swings_thrown: u32,
    serial: u64,
    body: Option<Guid>,
    swings_replayed: u32,
    swings_missed: u32,
    /// When the AI's melee damage was last set to none.
    ai_damage_off_at: Option<Instant>,
    /// The game's max wanted level before we set it to 0 (put back on disconnect).
    wanted_before: Option<i32>,
    health_trace: HealthTrace,
    /// The resources that asked to keep us down (`health.hold`).
    holds: Holds,
}

static COMBAT: Mutex<Combat> = Mutex::new(Combat {
    last_hit: None,
    dead: None,
    died_at: None,
    spawn_point: None,
    applied: None,
    weather: LocalWeather::EMPTY,
    clock_checked: None,
    clock_logged: None,
    hits_given: 0,
    damage_given: 0,
    hits_taken: 0,
    damage_taken: 0,
    deaths: 0,
    kills: 0,
    swing_edge: SwingEdge { raw: false, active: false, pending: None, received: None, held: false },
    swings_thrown: 0,
    serial: 0,
    body: None,
    swings_replayed: 0,
    swings_missed: 0,
    ai_damage_off_at: None,
    wanted_before: None,
    health_trace: HealthTrace { previous: None, last_logged: None },
    holds: Holds(Vec::new()),
});

fn combat() -> std::sync::MutexGuard<'static, Combat> {
    COMBAT.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether we are dead now (our state's [`flags::DEAD`]).
pub fn dead() -> bool {
    combat().dead.is_some()
}

/// The player who hit us last, in the last [`KILL_WINDOW`]: their character
/// is made here before others' ([`crate::killer_cam::first`]).
pub fn attacker() -> Option<u32> {
    let c = combat();
    c.last_hit
        .filter(|(_, _, at)| at.elapsed() <= KILL_WINDOW)
        .map(|(k, _, _)| k)
}

/// A new connection: the world is applied afresh.
pub fn reset() {
    fall::connected();
    let mut c = combat();
    c.body = None;
    c.applied = None;
    c.weather = LocalWeather::EMPTY;
    c.clock_checked = None;
    c.last_hit = None;
    c.swing_edge = SwingEdge::default();
    c.ai_damage_off_at = None;
    c.health_trace = HealthTrace::default();
}

/// Disconnected: the game's AI does melee damage again, and the police
/// come as before.
pub fn disconnected(m: &Mod) {
    combat().swing_edge = SwingEdge::default();
    combat().holds = Holds::default();
    if combat().weather.release() { world::set_weather(m, 0); }
    world::ai_melee_damage(m, None);
    crate::protection::drain(m);
    let prior = combat().wanted_before.take();
    if let Some(level) = prior {
        world::set_max_wanted(m, level);
    }
    combat().ai_damage_off_at = None;
}

/// The resources keeping our player down, each with the ped it asked for:
/// a hold belongs to one character, and another resource's release leaves it.
#[derive(Default)]
struct Holds(Vec<(String, Guid)>);

impl Holds {
    fn set(&mut self, owner: &str, ped: Guid, on: bool) {
        self.release(owner);
        if on {
            self.0.push((owner.to_owned(), ped));
        }
    }
    fn release(&mut self, owner: &str) -> bool {
        let before = self.0.len();
        self.0.retain(|(o, _)| o != owner);
        self.0.len() != before
    }
    /// A different ped is a different character: its holds are over.
    fn keep_only(&mut self, ped: Guid) {
        self.0.retain(|(_, p)| *p == ped);
    }
    fn any(&self) -> bool {
        !self.0.is_empty()
    }
}

/// Whether the automatic respawn comes now: `since` the death, with a hold
/// in place or not. A hold never keeps us down past [`HOLD_LIMIT`].
fn respawn_due(since: Duration, held: bool) -> bool {
    since >= RESPAWN_AFTER && (!held || since >= HOLD_LIMIT)
}

/// Whether a script may bring us back now: only from a death, in free roam,
/// and not under a race's lock (the race puts its own racers back).
fn revive_allowed(dead: bool, free_roam: bool, racing: bool) -> bool {
    dead && free_roam && !racing
}

/// Whether a script may change our health now: in free roam and not in a
/// race; the dead are revived (`health.revive`), not healed.
fn set_allowed(health: i32, dead: bool, free_roam: bool, racing: bool) -> bool {
    free_roam && !racing && (health == 0 || !dead)
}

/// The health `health.set` asks the game for: `health`, capped at the ped's
/// `max`. None when the maximum could not be read (or is not above 0): the
/// cap cannot be kept, so nothing is set.
fn capped_health(health: i32, max: Option<i32>) -> Option<i32> {
    max.filter(|m| *m > 0).map(|m| health.min(m))
}

/// `health.hold(on)` for `owner`: keep us down after a death, or let go.
/// False when there is no player ped to hold it for.
pub fn hold(m: &Mod, owner: &str, on: bool) -> bool {
    let Some(ped) = game::player_ped(m) else {
        return false;
    };
    combat().holds.set(owner, ped, on);
    true
}

/// A resource stopped, failed to start, or unloaded: its hold goes.
pub fn release_hold(owner: &str) {
    combat().holds.release(owner);
}

/// Whether `owner` holds the respawn now.
#[cfg(test)]
pub fn holding(owner: &str) -> bool {
    combat().holds.0.iter().any(|(o, _)| o == owner)
}

#[cfg(test)]
pub(crate) fn hold_for_test(owner: &str, ped: Guid) {
    combat().holds.set(owner, ped, true);
}

/// `health.set(health)`: our player's health to `health`, up to the ped's
/// maximum. Zero kills, and the death is told in the usual way. Returns the
/// health read back, or None when refused or when the ped's maximum cannot be
/// read (the cap could not be kept).
pub fn set_health(m: &Mod, health: i32) -> Option<i32> {
    let ped = game::player_ped(m)?;
    let dead = life_sample(m, ped, game::health(m, ped)) == Some(true);
    let (free, racing) = (crate::story::free(m), crate::race::current_lock().is_some());
    if !set_allowed(health, dead, free, racing) {
        return None;
    }
    let wanted = capped_health(health, world::max_health(m, ped))?;
    world::set_health(m, ped, wanted)?;
    game::health(m, ped)
}

/// `health.revive(at?)`: brings our player back from a death, where we lie
/// or at `at`, with full health. The next tick sees us alive and tells the
/// server once, as it does for any respawn. False when refused or it did
/// not take.
pub fn revive(m: &Mod, at: Option<Vector3>) -> bool {
    let Some(ped) = game::player_ped(m) else {
        return false;
    };
    let dead = life_sample(m, ped, game::health(m, ped)) == Some(true);
    let (free, racing) = (crate::story::free(m), crate::race::current_lock().is_some());
    if !revive_allowed(dead, free, racing) {
        return false;
    }
    let heading = world::heading(m, ped).unwrap_or(0.0);
    let Some(at) = at.or_else(|| game::coords(m, ped)) else {
        return false;
    };
    let called = world::resurrect(m, at, heading);
    if let Some(max) = world::max_health(m, ped).filter(|h| *h > 0) {
        world::set_health(m, ped, max);
    }
    let back = life_sample(m, ped, game::health(m, ped)) == Some(false);
    m.log(&format!(
        "combat: script revive at {at}: called {called}, alive {back}"
    ));
    back
}

pub fn set_spawn_point(m: &Mod, what: &str) -> Result<String, String> {
    if what == "clear" {
        combat().spawn_point = None;
        return Ok("respawning where we die".into());
    }
    let player = game::player_ped(m).ok_or("no player")?;
    let at = game::coords(m, player).ok_or("no position")?;
    let heading = world::heading(m, player).unwrap_or(0.0);
    combat().spawn_point = Some((at, heading));
    Ok(format!("respawning at {at} from now on (`spawnpoint clear` undoes it)"))
}

/// One of the client's events: hits on us, deaths, the world.
pub fn event(m: &Mod, client: &Client, view: &View, e: &Event) {
    let who = |id: u32| {
        if view.id == Some(id) {
            Who::Me
        } else {
            Who::Them(
                view.players
                    .get(&id)
                    .map_or(format!("#{id}"), |p| p.name.clone()),
            )
        }
    };
    match *e {
        Event::Impact { from, ref impact } => {
            // On one of our NPCs: its owner's job is ours.
            let source = puppets::ped_of(from).filter(|&ped| world::exists(m, ped));
            if crate::npcs::apply(m, impact, source) || crate::objects::apply(m, impact) {
                return;
            }
            // The rest is for our ped.
            if !matches!(impact.target, EntityRef::Player(id) if view.id == Some(id)) {
                return;
            }
            let (damage, weapon) = (impact.damage, impact.weapon);
            let Some(player) = game::player_ped(m) else { return };
            if combat().dead.is_some() {
                return;
            }
            // God mode (an admin's, see `crate::god`): other players can't hurt us.
            if crate::god::on() {
                return;
            }
            // The game's own path: its damage event, with the attacker's
            // puppet as the source, plays the reaction a hit gets here.
            let baseline = fall::before(m, player, from, source, impact);
            let dispatched = world::apply_damage(m, player, damage, impact.bone, source, impact.weapon);
            if impact.ragdoll {
                fall::after(m, baseline);
            }
            let mut c = combat();
            // Void native: successful dispatch, not proof of health loss.
            c.swing_edge.received_hit(player, Instant::now(), impact.kind, damage, dispatched);
            c.last_hit = Some((from, weapon, Instant::now()));
            c.hits_taken += 1;
            c.damage_taken += damage;
            drop(c);
            trace(m, "received", "game", damage, impact.bone);
        }
        Event::Respawned(id) => puppets::life_changed(id, view.id),
        Event::Died { id, killer, .. } => {
            puppets::life_changed(id, view.id);
            if killer.is_some() && killer == view.id {
                combat().kills += 1;
            }
            // Our own death had its line when we died (see `tick`): never twice.
            if view.id != Some(id) {
                let line = feed_line(killer.map(who), who(id));
                crate::ui::notify(m, &line, 4000);
            }
        }
        Event::Melee { from, target } => {
            // Aimed at us: our ped; at someone else: their puppet here.
            let at = match target {
                Some(t) if view.id == Some(t) => game::player_ped(m),
                Some(t) => puppets::ped_of(t),
                None => None,
            };
            let actor = if target.is_some() && target == view.id { puppets::ped_of(from) } else { None };
            fall::swing(from, actor);
            let done = puppets::swing(m, view, from, target, at);
            let mut c = combat();
            match &done {
                Ok(_) => c.swings_replayed += 1,
                Err(_) => c.swings_missed += 1,
            }
            drop(c);
            let reason = match done { Ok(reason) | Err(reason) => reason };
            trace(m, "received", reason, 0, -1);
        }
        Event::World(w) => {
            m.log(&format!("combat: world {:02}:{:02} weather {:08x} ambient {}", w.hour, w.minute, w.weather, w.ambient));
        }
        _ => {}
    }
    let _ = client;
}

/// Who a kill feed line names: us, or another player.
#[derive(Clone, Debug, PartialEq)]
enum Who {
    Me,
    Them(String),
}

/// The kill feed's line for a death: `killer` killed `dead`, or `dead` died.
fn feed_line(killer: Option<Who>, dead: Who) -> String {
    match (killer, dead) {
        (Some(Who::Them(k)), Who::Me) => format!("{k} killed you"),
        (Some(Who::Me), Who::Them(d)) => format!("You killed {d}"),
        (Some(Who::Them(k)), Who::Them(d)) => format!("{k} killed {d}"),
        (_, Who::Me) => "You died".into(),
        (_, Who::Them(d)) => format!("{d} died"),
    }
}

#[test]
fn the_feed_says_who_killed_you_once_and_plainly() {
    let ann = || Who::Them("Ann".into());
    let bo = || Who::Them("Bo".into());
    assert_eq!(feed_line(Some(ann()), Who::Me), "Ann killed you");
    assert_eq!(feed_line(None, Who::Me), "You died");
    assert_eq!(feed_line(Some(Who::Me), ann()), "You killed Ann");
    assert_eq!(feed_line(Some(ann()), bo()), "Ann killed Bo");
    assert_eq!(feed_line(None, bo()), "Bo died");
    // Killing yourself is no kill.
    assert_eq!(feed_line(Some(Who::Me), Who::Me), "You died");
}

// A downed NPC-style task is not the player's death. Use the entity death
// predicate (verified title+0x3c0ddb0) and measured HP; unknown is not respawn.
fn owner_dead(dead: Option<bool>, health: Option<i32>) -> Option<bool> {
    match (dead, health) {
        (Some(true), _) | (_, Some(i32::MIN..=0)) => Some(true),
        (Some(false), Some(_)) => Some(false),
        _ => None,
    }
}

fn life_sample(m: &Mod, player: Guid, health: Option<i32>) -> Option<bool> {
    let dead = m.call(n::IS_ENTITY_DEAD, &Args::new().guid(player)).map(|r| r.bool());
    owner_dead(dead, health)
}

#[derive(Default)]
struct HealthTrace {
    previous: Option<(Guid, i32, u32)>,
    last_logged: Option<Instant>,
}

impl HealthTrace {
    fn sample(&mut self, now: Instant, player: Guid, hp: Option<i32>, impacts: u32) -> Option<(i32, bool)> {
        let previous = std::mem::replace(&mut self.previous, hp.map(|hp| (player, hp, impacts)));
        let (old_player, old_hp, old_impacts) = previous?;
        let loss = old_hp.saturating_sub(hp?);
        if old_player != player || loss <= 0 || self.last_logged.is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(1)) {
            return None;
        }
        self.last_logged = Some(now);
        Some((loss, impacts != old_impacts))
    }
}

#[test]
fn health_trace_does_not_cross_guids_or_unreadable_samples() {
    let t = Instant::now();
    let mut trace = HealthTrace::default();
    let a = Guid { low: 1, high: 0 };
    let b = Guid { low: 2, high: 0 };
    assert_eq!(trace.sample(t, a, Some(100), 0), None);
    assert_eq!(trace.sample(t, b, Some(50), 0), None);
    assert_eq!(trace.sample(t, b, None, 0), None);
    assert_eq!(trace.sample(t, b, Some(45), 0), None);
    assert_eq!(trace.sample(t, b, Some(40), 1), Some((5, true)));
    assert_eq!(trace.sample(t, b, Some(30), 1), None);
    assert_eq!(trace.sample(t + Duration::from_secs(1), b, Some(25), 1), Some((5, false)));
}

#[cfg(test)]
#[test]
fn owner_death_requires_positive_evidence() {
    assert_eq!(owner_dead(Some(false),Some(10)), Some(false));
    assert_eq!(owner_dead(Some(true),Some(10)), Some(true));
    assert_eq!(owner_dead(None,Some(0)), Some(true));
    assert_eq!(owner_dead(None,None), None);
    assert_eq!(owner_dead(Some(false),None), None);
}

#[test]
fn a_hold_keeps_us_down_until_the_limit() {
    let at = |s: u64| Duration::from_secs(s);
    // No hold: the usual 5 s.
    assert!(!respawn_due(at(4), false));
    assert!(respawn_due(at(5), false));
    // A hold waits, then the normal respawn comes.
    assert!(!respawn_due(at(5), true));
    assert!(!respawn_due(at(HOLD_LIMIT.as_secs() - 1), true));
    assert!(respawn_due(HOLD_LIMIT, true));
    assert!(respawn_due(HOLD_LIMIT + at(1), true));
}

#[test]
fn one_resource_letting_go_leaves_the_others_hold() {
    let (me, other) = (Guid { low: 1, high: 1 }, Guid { low: 2, high: 1 });
    let mut h = Holds::default();
    assert!(!h.any());
    h.set("ems", me, true);
    h.set("jail", me, true);
    // Asking twice is one hold.
    h.set("ems", me, true);
    assert_eq!(h.0.len(), 2);
    assert!(h.release("ems"));
    assert!(h.any(), "jail still holds");
    assert!(!h.release("ems"), "nothing left to release");
    h.set("jail", me, false);
    assert!(!h.any());
    // A new character ends the holds of the old one.
    h.set("ems", me, true);
    h.set("jail", other, true);
    h.keep_only(other);
    assert_eq!(h.0, vec![("jail".to_owned(), other)]);
}

#[test]
fn revive_and_set_refuse_where_they_would_fight_the_game() {
    // Revive: dead, in free roam, no race.
    assert!(revive_allowed(true, true, false));
    assert!(!revive_allowed(false, true, false), "a living player");
    assert!(!revive_allowed(true, false, false), "story or unknown");
    assert!(!revive_allowed(true, true, true), "a race's own reset");
    // Set: not in story or a race; the dead are only killed again, not healed.
    assert!(set_allowed(50, false, true, false));
    assert!(set_allowed(0, false, true, false), "zero is a kill");
    assert!(set_allowed(0, true, true, false));
    assert!(!set_allowed(50, true, true, false), "revive instead");
    assert!(!set_allowed(50, false, false, false));
    assert!(!set_allowed(50, false, true, true));
}

#[test]
fn set_health_keeps_the_cap_or_sets_nothing() {
    assert_eq!(capped_health(50, Some(200)), Some(50));
    assert_eq!(capped_health(100_000, Some(200)), Some(200), "capped");
    assert_eq!(capped_health(0, Some(200)), Some(0), "zero is a kill");
    // The maximum could not be read: no number is set unchecked.
    assert_eq!(capped_health(50, None), None);
    assert_eq!(capped_health(50, Some(0)), None);
    assert_eq!(capped_health(0, None), None);
}

/// Every tick while connected: deaths, respawns, the world.
pub fn tick(m: &Mod, client: &Client, view: &View) -> Option<Guid> {
    let player = game::player_ped(m)?;
    let hp = game::health(m, player);
    let life = life_sample(m, player, hp);
    let death_location = (life == Some(true) && !dead()).then(|| {
        game::coords(m, player).map(|at| (at, world::heading(m, player).unwrap_or(0.0)))
    }).flatten();
    let story = life == Some(true) && crate::story::active(m);
    let mut c = combat();
    c.holds.keep_only(player);
    let impacts = c.hits_taken;
    let health_loss = c.health_trace.sample(Instant::now(), player, hp, impacts);
    let was_dead = c.dead.is_some();
    let respawn = c.dead.is_some_and(|since| respawn_due(since.elapsed(), c.holds.any()));
    let dead_now = life.unwrap_or(was_dead);
    let mut notify = false;
    // We died just now, killed by this player or by nobody.
    let mut killed = None;
    match (c.dead, dead_now) {
        (None, true) => {
            let killer = c.last_hit.filter(|(_, _, at)| at.elapsed() <= KILL_WINDOW).map(|(k, w, _)| (k, w));
            killed = Some(killer.map(|(k, _)| k));
            client.died(killer.map(|(k, _)| k), killer.map_or(0, |(_, w)| w));
            c.dead = Some(Instant::now());
            c.deaths += 1;
            c.died_at = death_location;
            c.last_hit = None;
            m.log(&format!("combat: we died (killer {:?})", killer.map(|(k, _)| k)));
        }
        (Some(_), false) => {
            // The game brought us back itself.
            c.dead = None;
            client.respawned();
            m.log("combat: back (the game's own respawn)");
        }
        // In story mode the game handles our death.
        (Some(_), true) if life == Some(true) && respawn && !story => {
            let (at, heading) = c.spawn_point.or(c.died_at).unwrap_or((Vector3::new(0.0, 0.0, 0.0), 0.0));
            drop(c);
            let ok = world::resurrect(m, at, heading);
            if let Some(max) = world::max_health(m, player).filter(|h| *h > 0) {
                world::set_health(m, player, max);
            }
            let back = life_sample(m, player, game::health(m, player)) == Some(false);
            m.log(&format!("combat: resurrect at {at}: called {ok}, alive {back}"));
            c = combat();
            if back {
                c.dead = None;
                client.respawned();
                notify = true;
            } else {
                // Try again in a while.
                c.dead = Some(Instant::now());
            }
        }
        _ => {}
    }
    let changed = was_dead != c.dead.is_some();
    if changed { c.swing_edge = SwingEdge::default(); }
    let back = was_dead && c.dead.is_none();
    drop(c);
    if let Some(killer) = killed {
        // Named only when they are still here and not us, as the server does.
        let killer = killer.filter(|k| Some(*k) != view.id && view.players.contains_key(k));
        let name = killer
            .and_then(|k| view.players.get(&k))
            .map(|p| Who::Them(p.name.clone()));
        crate::ui::notify(m, &feed_line(name, Who::Me), 4000);
        crate::killer_cam::died(m, view, killer);
    }
    // The killer camera never holds the respawn: it goes as we come back.
    if back {
        crate::killer_cam::stop(m);
    }
    if notify { crate::ui::notify(&m, "sixm: respawned", 2000); }
    if changed { puppets::local_changed(); }
    if let Some((loss, impact_seen)) = health_loss {
        // Engine damage flags persist; they are hints, not per-hit attribution.
        let flag = |native| m.call(native, &Args::new().guid(player)).map_or(-1, |r| i32::from(r.bool()));
        let ped_flag = flag(n::HAS_ENTITY_BEEN_DAMAGED_BY_ANY_PED);
        let vehicle_flag = flag(n::HAS_ENTITY_BEEN_DAMAGED_BY_ANY_VEHICLE);
        let line = format!("ev=local_hp_loss loss={loss} network_impact_since_sample={} ped_flag={ped_flag} vehicle_flag={vehicle_flag} peers_in_view={}", u8::from(impact_seen), view.players.len());
        m.log(&line);
        crate::stats::event(line);
    }
    apply_world(m, view);
    // Skip the transition frame itself (including an in-tick resurrection).
    (life == Some(false) && !changed).then_some(player)
}

/// Sends our player's swings: the start of each melee action, with the
/// player whose puppet it is aimed at.
#[derive(Default)]
struct SwingEdge {
    raw: bool,
    active: bool,
    pending: Option<Instant>,
    received: Option<(Guid, Instant)>,
    held: bool,
}

impl SwingEdge {
    fn received_hit(&mut self, player: Guid, now: Instant, kind: larp_net::ImpactKind, loss: i32, dispatched: bool) {
        if dispatched && loss > 0 && kind == larp_net::ImpactKind::Melee {
            self.received = Some((player, now));
        }
    }

    fn changed_body(&mut self, player: Guid) {
        // Events are drained before action() learns of a skin change.
        let received = self.received.filter(|(body, _)| *body == player);
        *self = Self { received, ..Self::default() };
    }

    fn confirm(&mut self, active_action: Option<u64>, serial: u64) -> bool {
        self.active && active_action == Some(serial) && std::mem::take(&mut self.held)
    }

    fn sample(&mut self, now: Instant, active: bool, target: Option<u32>) -> Option<Option<u32>> {
        if active && !self.active {
            // Classify at the edge only. Crossing the deadline is not
            // evidence of an attack; a held edge cannot flush a miss.
            self.held = self.received.is_some_and(|(_, at)|
                now.saturating_duration_since(at) < Duration::from_millis(1200));
            self.pending = (!self.held).then_some(now);
        }
        if !active { self.held = false; }
        self.active = active;
        let since = self.pending?;
        // The action flag can rise before the engine resolves its target.
        // Never guess a victim: flush an untargeted event if none resolves.
        if active && target.is_none() && now.duration_since(since) < Duration::from_millis(200) {
            return None;
        }
        self.pending = None;
        Some(if active { target } else { None })
    }
}

#[test]
fn melee_edge_waits_for_target_and_never_duplicates() {
    let t = Instant::now();
    let mut edge = SwingEdge::default();
    assert_eq!(edge.sample(t, true, None), None);
    assert_eq!(edge.sample(t + Duration::from_millis(33), true, Some(4)), Some(Some(4)));
    assert_eq!(edge.sample(t + Duration::from_millis(50), true, Some(4)), None);
    assert_eq!(edge.sample(t + Duration::from_millis(60), false, None), None);
    assert_eq!(edge.sample(t + Duration::from_millis(70), true, Some(5)), Some(Some(5)));
}

#[test]
fn melee_edge_expires_without_inventing_a_target() {
    let t = Instant::now();
    let mut edge = SwingEdge::default();
    assert_eq!(edge.sample(t, true, None), None);
    assert_eq!(edge.sample(t + Duration::from_millis(250), true, None), Some(None));
    assert_eq!(edge.sample(t + Duration::from_millis(300), true, Some(3)), None);
    assert_eq!(edge.sample(t + Duration::from_millis(310), false, None), None);
    assert_eq!(edge.sample(t + Duration::from_millis(330), true, None), None);
    assert_eq!(edge.sample(t + Duration::from_millis(350), false, Some(9)), Some(None));
}

fn continuity(previous: Option<Guid>, observed: Option<Guid>) -> bool {
    observed.is_some() && previous == observed
}

fn invalidate_body() {
    fall::reset(None);
    {
        let mut c = combat();
        c.body = None;
        c.swing_edge = SwingEdge::default();
    }
    puppets::local_changed();
}

pub fn still_alive(m: &Mod, sampled: Option<Guid>) -> bool {
    let current = game::player_ped(m);
    if continuity(sampled, current)
        && current.is_some_and(|ped| life_sample(m, ped, game::health(m, ped)) == Some(false))
    {
        return true;
    }
    invalidate_body();
    false
}

#[test]
fn contact_life_requires_continuous_positive_observation() {
    let body = Some(Guid { low: 3, high: 7 });
    assert!(continuity(body, body));
    assert!(!continuity(body, None));
    assert!(!continuity(None, body)); // even the same handle after loss
    assert!(!continuity(None, None));
    assert!(!continuity(body, Some(Guid { low: 4, high: 7 })));
    assert_eq!(owner_dead(None, Some(20)), None);
    assert_eq!(owner_dead(Some(false), None), None);
}

pub fn action(m: &Mod, client: &Client, observed: Option<Guid>, aimed: &mut Option<Guid>) -> Option<u64> {
    let Some(player) = observed else {
        invalidate_body();
        return None;
    };
    let active = world::in_melee_action(m, player);
    let mut c = combat();
    if !continuity(c.body, observed) {
        fall::reset(Some(player));
        c.body = Some(player);
        c.swing_edge.changed_body(player);
        drop(c);
        puppets::local_changed();
        c = combat();
    }
    if active && !c.swing_edge.raw { c.serial = c.serial.wrapping_add(1); }
    c.swing_edge.raw = active;
    let action = active.then_some(c.serial);
    if c.dead.is_some() {
        c.swing_edge = SwingEdge::default();
        return None;
    }
    if !active && !c.swing_edge.active { return None; }
    let serial = c.serial;
    let resolve = active && (!c.swing_edge.active || c.swing_edge.pending.is_some());
    drop(c);
    *aimed = active.then(|| world::melee_target(m, player)).flatten();
    let kind = if active { fight_kind::attack(player) } else { None };
    let target = if resolve { (*aimed).and_then(puppets::player_of) } else { None };
    let mut c = combat();
    if c.dead.is_some() || c.body != observed || c.serial != serial { return None; }
    // A temporary swap in the event loop can already have ended by this tick.
    if c.swing_edge.received.is_some_and(|(body, _)| body != player) {
        c.swing_edge.received = None;
    }
    // Only filter the visual event. Contact serial, aim and damage stay unchanged.
    if kind == Some(false) {
        c.swing_edge.active = false;
        c.swing_edge.pending = None;
        c.swing_edge.held = false;
        return action;
    }
    if kind == Some(true) { c.swing_edge.received = None; }
    let Some(target) = c.swing_edge.sample(Instant::now(), active, target) else { return action };
    c.swings_thrown += 1;
    drop(c);
    client.melee(target);
    trace(m, "throw", if target.is_some() { "peer" } else { "none" }, 0, -1);
    action
}

/// Called only on the first attributed loss, before the delayed Impact.
pub fn confirm_throw(m: &Mod, client: &Client, player: Guid, action: Option<u64>, peer: u32) {
    let mut c = combat();
    let serial = c.serial;
    if c.body != Some(player) || c.dead.is_some() || !c.swing_edge.confirm(action, serial) { return; }
    c.swings_thrown += 1;
    drop(c);
    client.melee(Some(peer));
    trace(m, "throw", "peer", 0, -1);
}

#[test]
fn stumbles_never_flush_even_at_end_or_timeout() {
    let now = Instant::now();
    for ms in [145, 177, 268, 360, 364, 615, 661, 918, 998, 1089, 1199] {
        let mut e = SwingEdge::default();
        e.received_hit(Guid::NONE, now, larp_net::ImpactKind::Melee, 6, true);
        assert_eq!(e.sample(now + Duration::from_millis(ms), true, Some(3)), None);
        assert_eq!(e.sample(now + Duration::from_secs(2), true, Some(3)), None);
        assert_eq!(e.sample(now + Duration::from_secs(3), false, None), None);
        assert!(!e.confirm(Some(1), 1));
    }
}

#[test]
fn real_edge_miss_shove_and_combo_still_send_once() {
    let now = Instant::now();
    for ms in [1200, 3017] {
        let mut e = SwingEdge::default();
        e.received_hit(Guid::NONE, now, larp_net::ImpactKind::Melee, 6, true);
        let edge = now + Duration::from_millis(ms);
        assert_eq!(e.sample(edge, true, Some(3)), Some(Some(3))); // even a shove
        for delay in [460, 640, 820] {
            assert_eq!(e.sample(edge + Duration::from_millis(delay), true, Some(3)), None);
            assert!(!e.confirm(Some(1), 1));
        }
        assert_eq!(e.sample(edge + Duration::from_secs(1), false, None), None);
        assert_eq!(e.sample(edge + Duration::from_secs(2), true, None), None);
        assert_eq!(e.sample(edge + Duration::from_secs(3), false, None), Some(None)); // miss
    }
}

#[test]
fn counter_releases_at_contact_only_for_same_action() {
    let now = Instant::now();
    let mut e = SwingEdge::default();
    e.received_hit(Guid::NONE, now, larp_net::ImpactKind::Melee, 6, true);
    assert_eq!(e.sample(now, true, Some(3)), None);
    assert!(!e.confirm(Some(6), 7));
    assert!(e.confirm(Some(7), 7));
    assert!(!e.confirm(Some(7), 7)); // second blow in the same combo
    assert_eq!(e.sample(now, false, None), None);
    e.received_hit(Guid::NONE, now, larp_net::ImpactKind::Melee, 6, true);
    assert_eq!(e.sample(now, true, Some(3)), None);
    e.changed_body(Guid { low: 1, high: 2 });
    assert!(!e.confirm(Some(7), 7));
    assert_eq!(e.sample(now, true, Some(3)), Some(Some(3)));
}

#[test]
fn only_dispatched_positive_melee_on_this_body_holds_the_edge() {
    use larp_net::ImpactKind::*;
    let now = Instant::now();
    for (kind, amount, ok) in [(Vehicle, 4, true), (Bullet, 4, true), (Melee, 0, true), (Melee, 4, false)] {
        let mut e = SwingEdge::default();
        e.received_hit(Guid::NONE, now, kind, amount, ok);
        assert_eq!(e.sample(now, true, Some(3)), Some(Some(3)));
    }
    let mut e = SwingEdge::default();
    e.received_hit(Guid::NONE, now, Melee, 4, true);
    e.changed_body(Guid::NONE);
    assert_eq!(e.sample(now, true, Some(3)), None);
}

/// Getter keys are canonical, not the script hashes. Equal endpoints are a
/// steady state no matter where the engine leaves the blend scalar.
fn weather_agrees(expected: Option<(u32,u32)>, at: f32, steady: bool, got: Option<(u32,u32,f32)>) -> bool {
    got.is_some_and(|(a,b,f)| Some((a,b)) == expected && (steady || (f-at).abs() < 0.002))
}

#[test]
fn weather_sync_verifies_both_canonical_keys_and_fraction() {
    let endpoints = Some((11,22));
    assert!(weather_agrees(endpoints, 0.5, false, Some((11,22,0.501))));
    assert!(!weather_agrees(endpoints, 0.5, false, Some((11,22,1.0))));
    assert!(!weather_agrees(endpoints, 0.5, false, Some((22,11,0.5))));
    assert!(!weather_agrees(endpoints, 0.5, false, None));
    assert!(weather_agrees(Some((22,22)), 1.0, true, Some((22,22,0.0))));
}

#[derive(Clone, Copy)]
struct LocalWeather {
    key: Option<(u64, u64, u32, u32)>,
    canonical: Option<(u32,u32)>,
    aliases: [Option<u32>; 9],
    applied_at: Option<Instant>,
    fallback: bool,
    owns: bool,
    last_type: Option<u32>,
    wanted: f32,
    observed: Option<(u32,u32,f32)>,
    offset: i64,
}

impl LocalWeather {
    const EMPTY: Self = Self { key: None, canonical: None, aliases: [None; 9], applied_at: None, fallback: false, owns: false,
        last_type: None, wanted: 0.0, observed: None, offset: 0 };

    fn release(&mut self) -> bool {
        let owned = self.owns;
        *self = Self::EMPTY;
        owned
    }

    fn endpoint(&mut self, m: &Mod, selector: u32) -> Option<u32> {
        // Only the nine confirmed selectors are submitted to the direct path. An
        // unknown selector goes through the old writer, never a resolver probe.
        let i = world::weather_index(selector)?;
        if self.aliases[i].is_none() { self.aliases[i] = world::weather_key(m, selector); }
        self.aliases[i]
    }

    fn apply(&mut self, m: &Mod, w: World, offset: i64) {
        if w.weather == 0 {
            if self.release() { world::set_weather(m, 0); }
            return;
        }
        self.owns = true;
        self.offset = offset;
        let Some(s) = w.weather_segment.filter(|s| s.from != 0 && s.to == w.weather) else {
            if self.key.is_some() || self.last_type != Some(w.weather) {
                world::set_weather(m, w.weather);
            }
            self.key = None;
            self.last_type = Some(w.weather);
            return;
        };
        let f = s.fraction();
        let key = (s.epoch, s.revision, s.from, s.to);
        let changed = self.key != Some(key);
        if changed {
            self.key = Some(key);
            self.last_type = None;
            let a = self.endpoint(m, s.from);
            let b = if s.from == s.to { a } else { self.endpoint(m, s.to) };
            self.canonical = a.zip(b).filter(|(x,y)| s.from == s.to || x != y);
            self.fallback = self.canonical.is_none();
        }
        let moving = s.from != s.to && f < 1.0;
        let interval = Duration::from_millis(if moving { 100 } else { 1000 });
        if !changed && self.applied_at.is_some_and(|at| at.elapsed() < interval) { return; }
        self.applied_at = Some(Instant::now());
        self.wanted = f;
        self.observed = world::weather_pair(m);
        let steady = !moving;
        let canonical = self.canonical.map(|(a,b)| (if steady { b } else { a }, b));
        let agrees = |x| weather_agrees(canonical, f, steady, x);
        if !self.fallback && !agrees(self.observed) {
            let called = world::set_weather_pair(m, if steady { s.to } else { s.from }, s.to, f);
            self.observed = world::weather_pair(m);
            self.fallback = !called || !agrees(self.observed);
        }
        if self.fallback {
            let target = s.dominant();
            let expected = self.canonical.map(|(a,b)| if target == s.to { b } else { a });
            if self.last_type != Some(target) || expected.is_some_and(|e| !self.observed.is_some_and(|(a,b,_)| a == e && b == e)) {
                world::set_weather(m, target);
                self.observed = world::weather_pair(m);
                self.last_type = Some(target);
            }
        }
    }

    fn report(&self) -> String {
        match self.key {
            Some((_,rev,a,b)) => format!("weather r{rev} {a:08x}->{b:08x} {:.3}; read {:?}; clock offset {:+} ms; {}", self.wanted,
                self.observed, self.offset, if self.fallback { "instant fallback" } else { "direct pair" }),
            None => format!("weather legacy/unowned {:?}", self.last_type),
        }
    }
}

/// Keeps this game's clock, weather and ambient in step with the server's.
fn apply_world(m: &Mod, view: &View) {
    // Not while the game loads (a connection made at the loading screen
    // waits, as puppets and objects do). Deaths are still watched: a death
    // may fade the screen out.
    if !world::screen_faded_in(m) {
        return;
    }
    // The story has its own AI, police, clock and weather.
    if crate::story::active(m) {
        if combat().weather.release() { world::set_weather(m, 0); }
        combat().applied = None;
        return;
    }
    // Only players' hits do damage while connected (see the module's doc).
    {
        let mut c = combat();
        if c.ai_damage_off_at.is_none_or(|at| at.elapsed() >= CLOCK_SET_EVERY) {
            c.ai_damage_off_at = Some(Instant::now());
            drop(c);
            world::ai_melee_damage(m, Some(0.0));
            // Players are peds here: hitting one would be a crime. No
            // wanted level while connected (the game's max is put back after).
            if combat().wanted_before.is_none() {
                let before = world::max_wanted(m).unwrap_or(5);
                combat().wanted_before = Some(before);
            }
            world::set_max_wanted(m, 0);

        }
    }
    let Some(w) = view.world_now() else { return };
    // A racer sees the race's own time, weather and traffic.
    let w = crate::race::locked(w);
    if !w.ambient {
        world::no_ambient_this_frame(m);
    }
    let c = combat();
    let changed = c.applied.is_none_or(|a| a.weather != w.weather || a.ms_per_minute != w.ms_per_minute);
    let mut weather = c.weather;
    drop(c);
    weather.apply(m, w, view.weather_clock_offset_ms);
    let mut c = combat();
    c.weather = weather;
    if changed {
        c.applied = Some(w);
        m.log(&format!("combat: world applied: {:02}:{:02}, weather {:08x}, {} ms a minute", w.hour, w.minute, w.weather, w.ms_per_minute));
    }
    // The game's own clock is stopped and set to the server's every second:
    // the game ignores a minute's length set from here (something of the
    // title's sets its own, a game minute a real second), but a stopped
    // clock stays stopped.
    if changed || c.clock_checked.is_none_or(|at| at.elapsed() >= CLOCK_SET_EVERY) {
        c.clock_checked = Some(Instant::now());
        let log = c.clock_logged.is_none_or(|at| at.elapsed() >= Duration::from_secs(60));
        if log { c.clock_logged = Some(Instant::now()); }
        drop(c);
        world::stop_clock(m);
        world::set_clock(m, w.hour, w.minute, w.second);
        if log {
            let ours = world::clock(m);
            m.log(&format!("combat: clock {:02}:{:02} (the game reads {ours:?}); {}", w.hour, w.minute, weather.report()));
        }
    }
}

/// Impacts our player gave puppets this tick: to their players.
pub fn hits_given(m: &Mod, client: &Client, hits: &[Impact]) {
    for i in hits {
        let mut outgoing = *i;
        if outgoing.ragdoll {
            if outgoing.damage <= 0 { continue; }
            if !falls() {
                outgoing.ragdoll = false;
                outgoing.impulse = [0.;3];
            } else {
                m.log("ev=fall sent reason=observed");
            }
        }
        client.impact(outgoing);
        if matches!(i.target, EntityRef::Player(_)) {
            trace(m, "sent", "peer", i.damage, i.bone);
        }
        let mut c = combat();
        c.hits_given += 1;
        c.damage_given += i.damage;
    }
}

pub fn report(view: Option<&View>) -> String {
    let c = combat();
    let state = match c.dead {
        Some(since) => format!("dead for {:.1} s", since.elapsed().as_secs_f32()),
        None => "alive".into(),
    };
    let world = view.and_then(View::world_now).map_or("no world yet".to_owned(), |w| {
        format!("server time {:02}:{:02}, weather {:08x}, ambient {}", w.hour, w.minute, w.weather, if w.ambient { "on" } else { "off" })
    });
    let weather = c.weather.report();
    format!(
        "{state}; gave {} hits ({} health), took {} hits ({} health); {} deaths, {} kills; swung {} times, {} remote swings accepted ({} not)\n{world}\n{weather}",
        c.hits_given, c.damage_given, c.hits_taken, c.damage_taken, c.deaths, c.kills, c.swings_thrown, c.swings_replayed, c.swings_missed
    )
}
