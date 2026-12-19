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

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use larp_mod_api::{Args, Guid, Mod, Vector3, game, natives as n, script};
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
const BUSTED_COOLDOWN: Duration = Duration::from_secs(2);
const PED_KILL_SCAN_EVERY: Duration = Duration::from_millis(250);
const PED_KILL_PROBE_MAX: usize = 96;
const PED_KILL_SCAN_MAX: usize = 64;
const PED_KILL_SCAN_RANGE: f32 = 120.0;
const PED_KILL_SEEN_MAX: usize = 128;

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
    empty_icons_checked: Option<Instant>,
    empty_icons: crate::markers::HiddenIcons,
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
    /// The game's max wanted level before we set it to 0 while the police
    /// aren't allowed ([`police_allowed`]); put back when they are again,
    /// in the story and on disconnect.
    wanted_before: Option<i32>,
    /// Per-resource ceilings from `wanted.set_max`.
    wanted_caps: WantedCaps,
    /// Active wanted state, arrest edge, and pending server overrides.
    wanted: WantedTracker,
    /// Deduplicated watcher for local-player NPC kills (when wanted AI is on).
    ped_kills: PedKillWatcher,
    health_trace: HealthTrace,
    /// The resources that asked to keep us down (`health.hold`).
    holds: Holds,
    /// The death (by [`Combat::deaths`]) a script's `health.revive` brought
    /// us back from and set the health for; only that death's respawn keeps it.
    revived: Option<u32>,
}

const NEW: Combat = Combat {
    last_hit: None,
    dead: None,
    died_at: None,
    spawn_point: None,
    applied: None,
    weather: LocalWeather::EMPTY,
    clock_checked: None,
    empty_icons_checked: None,
    empty_icons: crate::markers::HiddenIcons::new(),
    clock_logged: None,
    hits_given: 0,
    damage_given: 0,
    hits_taken: 0,
    damage_taken: 0,
    deaths: 0,
    kills: 0,
    swing_edge: SwingEdge { raw: false, active: false, pending: None, received: None, held: false, announced: None, last_push: None },
    swings_thrown: 0,
    serial: 0,
    body: None,
    swings_replayed: 0,
    swings_missed: 0,
    ai_damage_off_at: None,
    wanted_before: None,
    wanted_caps: WantedCaps::new(),
    wanted: WantedTracker::new(),
    ped_kills: PedKillWatcher::new(),
    health_trace: HealthTrace { previous: None, last_logged: None },
    holds: Holds(Vec::new()),
    revived: None,
};

static COMBAT: Mutex<Combat> = Mutex::new(NEW);

impl Combat {
    /// Transitions wanted state when `target_max == 0` (policy, zone, race, or
    /// `wanted.set_max(0)` cap). Clears pending overrides and active stars while
    /// keeping `ped_kills` corpse history intact for the session so re-enabling
    /// wanted cannot replay already-reported kills, and marks `ped_kills`
    /// blocked so the next `0 -> >0` transition seeds pre-existing corpses first.
    fn block_wanted(&mut self, had_active: bool) -> Option<(u8, u8)> {
        self.ped_kills.observe_blocked();
        self.wanted.clear_blocked(had_active)
    }
}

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
    c.wanted = WantedTracker::new();
    c.ped_kills.reset();
}

/// On disconnect, restore the title's AI melee damage, and the police
/// come as before.
pub fn disconnected(m: &Mod) {
    crate::money_hud::clear();
    crate::player_limits::clear(m);
    crate::door_probe::disconnected(m);
    release_clear_hold(m);
    let (release_weather, prior) = {
        let mut c = combat();
        c.empty_icons.restore();
        c.empty_icons_checked = None;
        c.swing_edge = SwingEdge::default();
        c.holds = Holds::default();
        c.wanted_caps.clear();
        c.wanted = WantedTracker::new();
        c.ped_kills.reset();
        c.ai_damage_off_at = None;
        (c.weather.release(), c.wanted_before.take())
    };
    if release_weather {
        world::set_weather(m, 0);
    }
    world::ai_melee_damage(m, None);
    crate::protection::drain(m);
    if let Some(level) = prior {
        script::player::set_max_wanted_level(m, level);
    }
}

/// Whether the game's police may chase us in free roam on a server without an
/// explicit `World::wanted` value: only on a server whose welcome took up
/// `SHARED_WANTED` (`wanted` on, the default) and never in a race.
pub(crate) fn police_allowed(mod_bits: u32, racing: bool) -> bool {
    mod_bits & larp_net::world::SHARED_WANTED != 0 && !racing
}

/// Whether the game's police may chase us for the current server `view` and
/// race state (honoring `World::wanted` when present, falling back to
/// [`police_allowed`] for Build 192/193 servers).
pub(crate) fn police_allowed_for(view: &View, racing: bool) -> bool {
    if racing {
        return false;
    }
    match view.world_now() {
        Some(w) => w.effective_wanted_with(view.mod_bits),
        None => police_allowed(view.mod_bits, false),
    }
}

/// Puts back the game's max wanted level, if we had changed it.
fn restore_wanted(m: &Mod) {
    let prior = {
        let mut c = combat();
        c.wanted.last_applied_max = None;
        c.wanted_before.take()
    };
    if let Some(level) = prior {
        script::player::set_max_wanted_level(m, level);
    }
}

#[test]
fn police_only_on_a_wanted_server_and_never_in_a_race() {
    use larp_net::world::{COMPACT_POSE, COMPACT_STATE, SHARED_WANTED};
    assert!(police_allowed(SHARED_WANTED, false));
    assert!(police_allowed(COMPACT_POSE | COMPACT_STATE | SHARED_WANTED, false));
    assert!(!police_allowed(SHARED_WANTED, true), "a race");
    assert!(!police_allowed(COMPACT_POSE | COMPACT_STATE, false), "an old server, or `wanted = false`");
    assert!(!police_allowed(0, false), "no features at all");
    assert!(!police_allowed(0, true));
}

/// Per-resource wanted level ceilings (`wanted.set_max`): when more than one
/// resource sets a cap, the strictest (lowest) ceiling applies until released.
#[derive(Default)]
struct WantedCaps(Vec<(String, u8)>);

impl WantedCaps {
    const fn new() -> Self {
        Self(Vec::new())
    }

    fn set(&mut self, owner: &str, max: Option<u8>) {
        self.release(owner);
        if let Some(level) = max {
            self.0
                .push((owner.to_owned(), level.min(larp_net::MAX_WANTED_LEVEL)));
        }
    }

    fn release(&mut self, owner: &str) -> bool {
        let before = self.0.len();
        self.0.retain(|(o, _)| o != owner);
        self.0.len() != before
    }

    fn clear(&mut self) {
        self.0.clear();
    }

    fn min(&self) -> Option<u8> {
        self.0.iter().map(|(_, max)| *max).min()
    }
}

/// Result of a rising arrest edge checked before emitting `WantedChanged(0)`.
#[derive(Debug, PartialEq, Eq)]
struct ArrestOutcome {
    /// If stars rose on the arrest tick itself, report `(new, prev)` first so
    /// the server accepts `Busted` with matching `p.wanted_level`.
    pre_bust_change: Option<(u8, u8)>,
    /// Pre-arrest wanted level (`> 0`), or `None` for a spurious 0-star edge.
    busted_wanted: Option<u8>,
    /// Post-bust `(0, prev)` drop emitted to BOTH the server (normal
    /// `WantedChanged(0)` edge after `Busted`: deduplicated no-op if accepted,
    /// clears server state if `Busted` is rejected) and local scripts.
    post_bust_change: Option<(u8, u8)>,
}

/// Delay between `CLEAR_PLAYER_WANTED_LEVEL` and `_RAISE_PLAYER_WANTED_LEVEL`
/// when lowering to a non-zero wanted level. Calling both on the same frame
/// lets the title's pending clear wipe the raise back to `0`.
const WANTED_LOWER_DELAY: Duration = Duration::from_millis(120);
/// Brief pursuit-reset hold after an explicit clear to `0` (`wanted.clear()`,
/// `WantedClear`, `wanted.set(0)`, or arrest) so nearby pursuing cops drop
/// the target instead of immediately re-raising stars seconds later.
const WANTED_CLEAR_HOLD: Duration = Duration::from_millis(1200);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PendingLower {
    target: u8,
    raise_at: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ClearHold {
    ped: Guid,
    until: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WantedWrite {
    None,
    ClearHold,
    ClearAndDefer(u8),
    Raise(u8),
}

/// Tracks the local player's wanted level, applied ceiling, arrest edge, and
/// pending server overrides when wanted levels are enabled.
#[derive(Default)]
struct WantedTracker {
    last_level: u8,
    last_applied_max: Option<i32>,
    last_busted: Option<Instant>,
    was_arresting: bool,
    resetting: bool,
    pending_set: Option<u8>,
    pending_clear: bool,
    pending_lower: Option<PendingLower>,
    clear_hold: Option<ClearHold>,
}

impl WantedTracker {
    const fn new() -> Self {
        Self {
            last_level: 0,
            last_applied_max: None,
            last_busted: None,
            was_arresting: false,
            resetting: false,
            pending_set: None,
            pending_clear: false,
            pending_lower: None,
            clear_hold: None,
        }
    }

    fn effective_max(world_enabled: bool, world_max: u8, cap: Option<u8>, racing: bool) -> u8 {
        if !world_enabled || racing {
            return 0;
        }
        let max = world_max.min(larp_net::MAX_WANTED_LEVEL);
        cap.map_or(max, |c| max.min(c.min(larp_net::MAX_WANTED_LEVEL)))
    }

    fn clear_pending(&mut self) {
        self.pending_set = None;
        self.pending_clear = false;
        self.pending_lower = None;
    }

    fn lowering_in_flight(&self) -> bool {
        self.pending_lower.is_some()
    }

    /// Plans how to transition the game's wanted level from `current` to
    /// `target` without issuing a same-tick clear + raise.
    fn plan_write(&mut self, now: Instant, current: u8, target: u8) -> WantedWrite {
        let target = target.min(larp_net::MAX_WANTED_LEVEL);
        if target == 0 {
            self.pending_lower = None;
            return WantedWrite::ClearHold;
        }
        if current == target {
            self.pending_lower = None;
            return WantedWrite::None;
        }
        if current > target {
            self.pending_lower = Some(PendingLower {
                target,
                raise_at: now + WANTED_LOWER_DELAY,
            });
            return WantedWrite::ClearAndDefer(target);
        }
        self.pending_lower = None;
        WantedWrite::Raise(target)
    }

    /// Advances a deferred two-step lower once its clear delay has elapsed,
    /// clamping the target if `target_max` dropped further in the meantime.
    fn poll_pending_lower(&mut self, now: Instant, target_max: u8) -> Option<u8> {
        let mut lower = self.pending_lower?;
        lower.target = lower.target.min(target_max.min(larp_net::MAX_WANTED_LEVEL));
        if lower.target == 0 {
            self.pending_lower = None;
            return None;
        }
        if now >= lower.raise_at {
            self.pending_lower = None;
            Some(lower.target)
        } else {
            self.pending_lower = Some(lower);
            None
        }
    }

    /// Returns the ped whose temporary clear-hold flags must be restored, or
    /// yields without restoring when [`crate::wanted::Sharing`] owns the
    /// post-respawn reset window.
    fn poll_clear_hold(
        &mut self,
        now: Instant,
        current_ped: Option<Guid>,
        resetting: bool,
    ) -> Option<Guid> {
        let hold = self.clear_hold?;
        if resetting {
            self.clear_hold = None;
            return None;
        }
        if now >= hold.until || current_ped != Some(hold.ped) {
            self.clear_hold = None;
            return Some(hold.ped);
        }
        None
    }

    /// Discards pending overrides and arrest edge while wanted cannot run
    /// (`target_max == 0`, dead, or post-respawn reset). When `zero_level` is
    /// set, also transitions `last_level` to `0` if it was positive.
    fn clear_blocked(&mut self, zero_level: bool) -> Option<(u8, u8)> {
        self.clear_pending();
        self.was_arresting = false;
        if zero_level {
            self.observe_level(0)
        } else {
            None
        }
    }

    /// Non-zero cap lowering: when active stars exceed `target_max`, returns
    /// `Some(target_max)` so the caller explicitly clamps them down.
    fn clamp_target(current_level: Option<u8>, target_max: u8) -> Option<u8> {
        current_level.filter(|&level| level > target_max).map(|_| target_max)
    }

    fn observe_level(&mut self, level: u8) -> Option<(u8, u8)> {
        let clamped = level.min(larp_net::MAX_WANTED_LEVEL);
        if clamped == self.last_level {
            return None;
        }
        let prev = self.last_level;
        self.last_level = clamped;
        Some((prev, clamped))
    }

    fn observe_arrest(&mut self, now: Instant, arresting: bool) -> bool {
        let rising = arresting && !self.was_arresting;
        self.was_arresting = arresting;
        if !rising {
            return false;
        }
        if self
            .last_busted
            .is_some_and(|at| now.saturating_duration_since(at) < BUSTED_COOLDOWN)
        {
            return false;
        }
        self.last_busted = Some(now);
        true
    }

    /// Evaluates an arrest edge BEFORE emitting `WantedChanged(0)` so same-tick
    /// star clearing on arrest preserves pre-arrest stars, drops spurious 0-star
    /// edges, and keeps client/server `player_busted` + `wanted_changed` parity.
    fn plan_arrest(
        &mut self,
        now: Instant,
        current_level: Option<u8>,
        target_max: u8,
        arresting: bool,
    ) -> Option<ArrestOutcome> {
        if !self.observe_arrest(now, arresting) {
            return None;
        }
        let prev = self.last_level;
        let wanted_at_bust = current_level
            .filter(|&l| l > 0)
            .unwrap_or(prev)
            .min(target_max);
        if wanted_at_bust == 0 {
            return Some(ArrestOutcome {
                pre_bust_change: None,
                busted_wanted: None,
                post_bust_change: None,
            });
        }
        let pre_bust_change = if wanted_at_bust > prev {
            self.observe_level(wanted_at_bust).map(|(p, n)| (n, p))
        } else {
            None
        };
        let post_bust_change = self.observe_level(0).map(|(p, n)| (n, p));
        Some(ArrestOutcome {
            pre_bust_change,
            busted_wanted: Some(wanted_at_bust),
            post_bust_change,
        })
    }
}

/// Result of probing one non-skipped ped during [`scan_ped_slice`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PedProbe {
    /// Ped was checked via natives (exists / coords / range / alive check).
    Checked,
    /// Dead ped in range whose death source / model were inspected.
    InspectedDead,
}

/// Bounded round-robin scan over `peds` starting from `*cursor`.
///
/// - Skips entries where `skip_cheap(ped)` is true without consuming work budget.
/// - Counts every real native probe (`PED_KILL_PROBE_MAX`) and every dead-ped
///   killer inspection (`PED_KILL_SCAN_MAX`) so neither distant/living crowds nor
///   large pools can starve later entries or do unbounded native work per tick.
/// - Advances `*cursor` to the first unvisited index so later ticks continue
///   through the whole pool instead of restarting on the same prefix forever.
fn scan_ped_slice(
    peds: &[Guid],
    cursor: &mut usize,
    mut skip_cheap: impl FnMut(Guid) -> bool,
    mut probe: impl FnMut(Guid) -> PedProbe,
) {
    let len = peds.len();
    if len == 0 {
        *cursor = 0;
        return;
    }
    let start = *cursor % len;
    let mut probed = 0usize;
    let mut dead_inspected = 0usize;
    let mut visited = 0usize;
    while visited < len {
        let idx = (start + visited) % len;
        let ped = peds[idx];
        if skip_cheap(ped) {
            visited += 1;
            continue;
        }
        if probed >= PED_KILL_PROBE_MAX || dead_inspected >= PED_KILL_SCAN_MAX {
            *cursor = idx;
            return;
        }
        probed += 1;
        if probe(ped) == PedProbe::InspectedDead {
            dead_inspected += 1;
        }
        visited += 1;
    }
    *cursor = (start + visited) % len;
}

/// Which kind of ped-kill scan should run on this tick for `target_max`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PedKillScan {
    /// `target_max == 0`: bounded cursor-based scan that marks nearby dead
    /// player-killed peds as seen without emitting `PedKilled`.
    SeedPeriodic,
    /// `target_max` transitioned from `None` or `0` to `> 0`: full-pool pass
    /// that seeds every currently dead player-killed ped in range before normal
    /// reporting starts.
    SeedAll,
    /// Steady-state `target_max > 0`: bounded cursor-based scan that marks and
    /// reports fresh nearby player kills.
    ReportPeriodic,
}

/// Runs the pool traversal for a planned [`PedKillScan`] without holding any
/// global locks:
/// - [`PedKillScan::SeedAll`]: visits every ped in `peds` (no probe/dead cap)
///   so corpses created right before wanted turned on or unreached by the
///   periodic cursor cannot be replayed.
/// - [`PedKillScan::SeedPeriodic`] / [`PedKillScan::ReportPeriodic`]: bounded
///   round-robin slice starting at `*cursor`.
fn execute_ped_kill_scan<T>(
    plan: PedKillScan,
    peds: &[Guid],
    already_seen: &[Guid],
    cursor: &mut usize,
    mut skip_extra: impl FnMut(Guid) -> bool,
    mut probe_seed: impl FnMut(Guid) -> (PedProbe, bool),
    mut probe_report: impl FnMut(Guid) -> (PedProbe, Option<T>),
) -> Vec<(Guid, Option<T>)> {
    let mut found: Vec<(Guid, Option<T>)> = Vec::new();
    let mut skip_cheap = |ped: Guid| skip_extra(ped) || already_seen.contains(&ped);
    match plan {
        PedKillScan::SeedAll => {
            for &ped in peds {
                if skip_cheap(ped) || found.iter().any(|(seen_ped, _)| *seen_ped == ped) {
                    continue;
                }
                if probe_seed(ped).1 {
                    found.push((ped, None));
                }
            }
        }
        PedKillScan::SeedPeriodic => {
            scan_ped_slice(peds, cursor, skip_cheap, |ped| {
                if found.iter().any(|(seen_ped, _)| *seen_ped == ped) {
                    return PedProbe::Checked;
                }
                let (probe, matched) = probe_seed(ped);
                if matched {
                    found.push((ped, None));
                }
                probe
            });
        }
        PedKillScan::ReportPeriodic => {
            scan_ped_slice(peds, cursor, skip_cheap, |ped| {
                if found.iter().any(|(seen_ped, _)| *seen_ped == ped) {
                    return PedProbe::Checked;
                }
                let (probe, report) = probe_report(ped);
                if let Some(report) = report {
                    found.push((ped, Some(report)));
                }
                probe
            });
        }
    }
    found
}

/// Deduplicates nearby ambient ped kills attributed to the local player so
/// each corpse is reported to the server at most once per session, tracks the
/// round-robin cursor across pool scans, and remembers the last effective
/// wanted ceiling so `0/None -> >0` transitions seed existing corpses first.
#[derive(Default)]
struct PedKillWatcher {
    seen: VecDeque<Guid>,
    last_scan: Option<Instant>,
    cursor: usize,
    last_target_max: Option<u8>,
}

impl PedKillWatcher {
    const fn new() -> Self {
        Self {
            seen: VecDeque::new(),
            last_scan: None,
            cursor: 0,
            last_target_max: None,
        }
    }

    fn due(&mut self, now: Instant) -> bool {
        if self
            .last_scan
            .is_some_and(|at| now.saturating_duration_since(at) < PED_KILL_SCAN_EVERY)
        {
            return false;
        }
        self.last_scan = Some(now);
        true
    }

    /// Notes that wanted is blocked (`target_max == 0`, story mode, death, or a
    /// reset/neverwanted hold) without clearing session corpse history or cursor,
    /// so the next active `target_max > 0` tick runs a full-range seed pass
    /// before reporting.
    fn observe_blocked(&mut self) {
        self.last_target_max = Some(0);
    }

    /// Chooses the scan pass to run for `(now, target_max)`.
    ///
    /// On a `None`/`0` -> `> 0` transition, returns [`PedKillScan::SeedAll`]
    /// immediately (bypassing [`PED_KILL_SCAN_EVERY`]) and leaves
    /// `last_target_max` unchanged until [`Self::commit_scan`] confirms the
    /// seed pass actually ran.
    fn plan_scan(
        &mut self,
        now: Instant,
        target_max: u8,
        can_report: bool,
    ) -> Option<PedKillScan> {
        if target_max == 0 {
            self.last_target_max = Some(0);
            return self.due(now).then_some(PedKillScan::SeedPeriodic);
        }
        if self.last_target_max.is_none_or(|prev| prev == 0) {
            return Some(PedKillScan::SeedAll);
        }
        self.last_target_max = Some(target_max);
        if !can_report {
            return None;
        }
        self.due(now).then_some(PedKillScan::ReportPeriodic)
    }

    /// Commits a completed scan pass, updating `cursor`, `seen`, and (for
    /// [`PedKillScan::SeedAll`]) transitioning `last_target_max` to `> 0`.
    /// Returns only the newly-seen kills to report (always empty for seed
    /// passes).
    fn commit_scan<T>(
        &mut self,
        plan: PedKillScan,
        now: Instant,
        target_max: u8,
        cursor: usize,
        found: Vec<(Guid, Option<T>)>,
    ) -> Vec<(Guid, T)> {
        match plan {
            PedKillScan::SeedPeriodic => {
                self.cursor = cursor;
                for (ped, _) in found {
                    self.mark_seen(ped);
                }
                Vec::new()
            }
            PedKillScan::SeedAll => {
                for (ped, _) in found {
                    self.mark_seen(ped);
                }
                self.last_target_max = Some(target_max);
                self.last_scan = Some(now);
                Vec::new()
            }
            PedKillScan::ReportPeriodic => {
                self.cursor = cursor;
                found
                    .into_iter()
                    .filter_map(|(ped, report)| {
                        let report = report?;
                        self.mark_seen(ped).then_some((ped, report))
                    })
                    .collect()
            }
        }
    }

    fn mark_seen(&mut self, ped: Guid) -> bool {
        if self.seen.contains(&ped) {
            return false;
        }
        if self.seen.len() >= PED_KILL_SEEN_MAX {
            self.seen.pop_front();
        }
        self.seen.push_back(ped);
        true
    }

    fn reset(&mut self) {
        self.seen.clear();
        self.last_scan = None;
        self.cursor = 0;
        self.last_target_max = None;
    }
}

/// Target wanted level for `wanted.set(level)`, or `None` when refused (story
/// mode, race lock, wanted off, or positive level capped to 0).
fn wanted_set_target(
    level: u8,
    free_roam: bool,
    racing: bool,
    world_enabled: bool,
    world_max: u8,
    cap: Option<u8>,
) -> Option<u8> {
    if !free_roam || racing || !world_enabled {
        return None;
    }
    let max = WantedTracker::effective_max(world_enabled, world_max, cap, racing);
    if level == 0 {
        return Some(0);
    }
    (max > 0).then(|| level.min(max))
}

/// `wanted.get()`: the local player's current wanted level (`0..=6`).
pub fn wanted_get(m: &Mod) -> u8 {
    game::player_ped(m)
        .and_then(|ped| world::wanted_level(m, ped))
        .unwrap_or(0)
}

fn restore_clear_hold_flags(m: &Mod, ped: Guid) {
    if world::exists(m, ped) {
        script::player::set_disable_player_wanted_level(m, ped, 0);
        script::law::set_police_ignore_player(m, ped, false);
    }
}

fn release_clear_hold(m: &Mod) {
    let hold = combat().wanted.clear_hold.take();
    if let Some(hold) = hold {
        restore_clear_hold_flags(m, hold.ped);
    }
}

fn tick_clear_hold(m: &Mod, now: Instant, ped: Option<Guid>, resetting: bool) {
    let old_ped = combat().wanted.poll_clear_hold(now, ped, resetting);
    if let Some(old_ped) = old_ped {
        restore_clear_hold_flags(m, old_ped);
    }
}

fn begin_clear_hold(m: &Mod, ped: Guid, now: Instant, resetting: bool) -> bool {
    let old_ped = {
        let mut c = combat();
        c.wanted.pending_lower = None;
        if resetting {
            c.wanted.clear_hold = None;
            None
        } else {
            let prev = c
                .wanted
                .clear_hold
                .filter(|h| h.ped != ped)
                .map(|h| h.ped);
            c.wanted.clear_hold = Some(ClearHold {
                ped,
                until: now + WANTED_CLEAR_HOLD,
            });
            prev
        }
    };
    if let Some(prev) = old_ped {
        restore_clear_hold_flags(m, prev);
    }
    if !resetting {
        script::law::set_police_ignore_player(m, ped, true);
        script::player::set_disable_player_wanted_level(m, ped, 1);
    }
    world::clear_wanted(m, ped)
}

fn apply_target_wanted(m: &Mod, ped: Guid, target: u8, now: Instant, resetting: bool) -> bool {
    let current = world::wanted_level(m, ped).unwrap_or(0);
    let write = combat().wanted.plan_write(now, current, target);
    match write {
        WantedWrite::None => true,
        WantedWrite::ClearHold => begin_clear_hold(m, ped, now, resetting),
        WantedWrite::ClearAndDefer(_) => {
            release_clear_hold(m);
            world::clear_wanted(m, ped)
        }
        WantedWrite::Raise(lvl) => {
            release_clear_hold(m);
            world::raise_wanted(m, ped, lvl)
        }
    }
}

/// `wanted.set(level)`: sets the local player's wanted level in free roam when
/// wanted levels are enabled and no race lock is active, respecting `effective_max`.
pub fn wanted_set(m: &Mod, view: Option<&View>, level: u8) -> bool {
    let Some(v) = view else {
        return false;
    };
    let Some(w) = v.world_now() else {
        return false;
    };
    let free = crate::story::free(m);
    let racing = crate::race::current_lock().is_some();
    let (cap, dead, resetting) = {
        let c = combat();
        (c.wanted_caps.min(), c.dead.is_some(), c.wanted.resetting)
    };
    if level > 0 && (dead || resetting) {
        return false;
    }
    let enabled = w.effective_wanted_with(v.mod_bits);
    let Some(target) = wanted_set_target(
        level,
        free,
        racing,
        enabled,
        w.effective_max_wanted_with(v.mod_bits),
        cap,
    ) else {
        return false;
    };
    let Some(ped) = game::player_ped(m) else {
        return false;
    };
    if target > 0 {
        // Keep SET_MAX_WANTED_LEVEL current before raising stars so same-tick
        // `wanted.set_max(5); wanted.set(4)` takes effect immediately.
        apply_wanted_cap(m, enabled && !racing, w.max_wanted, cap, false);
    }
    apply_target_wanted(m, ped, target, Instant::now(), resetting)
}

/// `wanted.clear()`: clears the local player's wanted level in free roam
/// outside races.
pub fn wanted_clear(m: &Mod) -> bool {
    if !crate::story::free(m) || crate::race::current_lock().is_some() {
        return false;
    }
    let Some(ped) = game::player_ped(m) else {
        return false;
    };
    let resetting = combat().wanted.resetting;
    begin_clear_hold(m, ped, Instant::now(), resetting)
}

/// `wanted.set_max(level?)`: sets or clears `owner`'s wanted ceiling.
pub fn set_wanted_cap(owner: &str, max: Option<u8>) {
    combat().wanted_caps.set(owner, max);
}

/// Immediately applies the active wanted cap (and clamps active stars down when
/// lowered) so same-tick `wanted.set_max` + `wanted.set` sees the updated cap.
pub fn sync_wanted_cap(m: &Mod, view: Option<&View>) {
    if !crate::story::free(m) {
        return;
    }
    let Some(v) = view else {
        return;
    };
    let Some(w) = v.world_now() else {
        return;
    };
    let w = crate::race::locked(w);
    let racing = crate::race::current_lock().is_some();
    let (cap, dead, resetting) = {
        let c = combat();
        (c.wanted_caps.min(), c.dead.is_some(), c.wanted.resetting)
    };
    if resetting {
        return;
    }
    let enabled = w.effective_wanted_with(v.mod_bits);
    apply_wanted_cap(m, enabled && !racing, w.max_wanted, cap, false);
    let target_max = WantedTracker::effective_max(
        enabled,
        w.effective_max_wanted_with(v.mod_bits),
        cap,
        racing,
    );
    if target_max == 0 {
        let mut c = combat();
        c.wanted.clear_pending();
        c.ped_kills.observe_blocked();
    }
    if dead {
        return;
    }
    let Some(ped) = game::player_ped(m) else {
        return;
    };
    if let Some(level) = world::wanted_level(m, ped)
        && level > target_max
    {
        apply_target_wanted(m, ped, target_max, Instant::now(), resetting);
    }
}

/// A resource stopped, failed to start, or unloaded: its wanted cap goes.
pub fn release_wanted_cap(owner: &str) {
    combat().wanted_caps.release(owner);
}

#[cfg(test)]
pub fn wanted_cap_of(owner: &str) -> Option<u8> {
    combat()
        .wanted_caps
        .0
        .iter()
        .find(|(o, _)| o == owner)
        .map(|(_, max)| *max)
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

/// The health to give when the game brought us back itself: its maximum, as
/// our own respawn and `health.revive` give, where a script may set health.
/// Not after a script's revive from this `death`: that script may have set
/// less (a medic's half). A marker from an earlier death does not count.
fn back_health(
    revived: Option<u32>,
    death: u32,
    free_roam: bool,
    racing: bool,
    max: Option<i32>,
) -> Option<i32> {
    max.filter(|h| *h > 0 && revived != Some(death) && set_allowed(*h, false, free_roam, racing))
}

/// The log line for the health set after the game's own respawn: what the
/// setter did and what reads back.
fn back_line(max: i32, set: Option<()>, got: Option<i32>) -> String {
    match (set, got) {
        (None, _) => format!("combat: back, setting health {max} failed"),
        (Some(()), Some(h)) => format!("combat: back with health {h}/{max}"),
        (Some(()), None) => format!("combat: back, set health {max} but could not read it back"),
    }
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

/// Whether any resource's `health.hold` keeps our player down now.
pub fn held() -> bool {
    combat().holds.any()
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

/// Our player's `ped` to its full health, as god mode gives when switched
/// on. A dead one is left as it is: bringing it back is a revive. None when
/// its state or maximum could not be read, or the set failed: try again.
pub(crate) fn heal_full(m: &Mod, ped: Guid) -> Option<()> {
    if life_sample(m, ped, game::health(m, ped))? {
        return Some(());
    }
    let max = world::max_health(m, ped).filter(|h| *h > 0)?;
    world::set_health(m, ped, max)?;
    m.log(&format!("god: healed to {max}"));
    Some(())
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
    let mut c = combat();
    // Tied to the death the tick knows; one it has not seen yet gets no respawn edge.
    c.revived = (back && c.dead.is_some()).then_some(c.deaths);
    drop(c);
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
            // Never fall through to damage, health counters or kill attribution,
            // including when the peer proposed malformed motion.
            if impact.player_push() {
                if impact.shove_id.is_some() && impact.valid_shove() && matches!(impact.target, EntityRef::Player(id) if Some(id)==view.id)
                    && view.players.contains_key(&from) && Some(from) != view.id
                    && view.states.get(&from).is_some_and(|(s,_)| s.health>0 && s.flags & (larp_net::flags::DEAD | larp_net::flags::IN_VEHICLE)==0)
                    && combat().dead.is_none()
                    && let (Some(me),Some(actor)) = (game::player_ped(m),puppets::ped_of(from))
                { fall::shove(m, me, actor, from, impact); }
                return;
            }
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
            let logging = crate::pvplog::on();
            let report = |why: &str, sent: bool, before: Option<i32>, after: Option<i32>| {
                if !logging { return; }
                let hp = |value: Option<i32>| value.map_or_else(|| "-".to_owned(), |v| v.to_string());
                crate::pvplog::line("hit_rx", &format!(
                    "from={from} kind={:?} dmg={damage} bone={} wpn={:x} rag={} sent={} source={} why={why} hp_before={} hp_after={}",
                    impact.kind, impact.bone, weapon & 0xffff_ffff, u8::from(impact.ragdoll),
                    u8::from(sent), u8::from(source.is_some()), hp(before), hp(after)
                ));
            };
            let Some(player) = game::player_ped(m) else {
                report("no_player", false, None, None);
                return;
            };
            if combat().dead.is_some() {
                report("dead", false, None, None);
                return;
            }
            // Hurt-proof (an admin's /god, or any resource's `ped.set`, see
            // `crate::god`): other players can't hurt us.
            if crate::god::on() {
                report("god", false, None, None);
                return;
            }
            // The game's own path: its damage event, with the attacker's
            // puppet as the source, plays the reaction a hit gets here.
            let baseline = fall::before(m, player, from, source, impact);
            let read_hp = || if logging { game::health(m, player) } else { None };
            let before = read_hp();
            let dispatched = world::apply_damage(m, player, damage, impact.bone, source, impact.weapon);
            let after = read_hp();
            if impact.ragdoll || (dispatched && impact.kind == larp_net::ImpactKind::Melee
                && Some(from) != view.id && view.players.contains_key(&from)
                && view.states.get(&from).is_some_and(|(s,_)| s.health > 0
                    && s.flags & (larp_net::flags::DEAD | larp_net::flags::IN_VEHICLE) == 0))
            {
                fall::after(m, impact.ragdoll, baseline);
            }
            let mut c = combat();
            // Void native: successful dispatch, not proof of health loss.
            c.swing_edge.received_hit(player, Instant::now(), impact.kind, damage, dispatched);
            c.last_hit = Some((from, weapon, Instant::now()));
            c.hits_taken += 1;
            c.damage_taken += damage;
            drop(c);
            report(if dispatched { "dispatched" } else { "dispatch_failed" }, dispatched, before, after);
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
            crate::pvplog::line("swing_rx", &format!("from={from} target={} ok={} how={reason}", target.map_or("none".to_owned(), |t| t.to_string()), u8::from(done.is_ok())));
            trace(m, "received", reason, 0, -1);
        }
        Event::World(w) => {
            m.log(&format!(
                "combat: world {:02}:{:02} weather {:08x} ambient {} wanted {} max_wanted {}",
                w.hour,
                w.minute,
                w.weather,
                w.ambient,
                w.effective_wanted_with(view.mod_bits),
                w.effective_max_wanted_with(view.mod_bits)
            ));
        }
        Event::WantedSet(level) => {
            let mut c = combat();
            c.wanted.pending_clear = false;
            c.wanted.pending_set = Some(level.min(larp_net::MAX_WANTED_LEVEL));
        }
        Event::WantedClear => {
            let mut c = combat();
            c.wanted.pending_clear = true;
            c.wanted.pending_set = None;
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
fn the_games_own_respawn_comes_back_full_but_a_scripts_revive_keeps_its_health() {
    assert_eq!(back_health(None, 2, true, false, Some(170)), Some(170));
    assert_eq!(
        back_health(Some(2), 2, true, false, Some(170)),
        None,
        "the script set it"
    );
    assert_eq!(
        back_health(None, 2, false, false, Some(170)),
        None,
        "story: the game's"
    );
    assert_eq!(
        back_health(None, 2, true, true, Some(170)),
        None,
        "a race puts racers back"
    );
    assert_eq!(back_health(None, 2, true, false, None), None);
    assert_eq!(back_health(None, 2, true, false, Some(0)), None);
}

#[test]
fn a_revive_marker_from_an_earlier_death_does_not_skip_the_heal() {
    assert_eq!(
        back_health(Some(1), 2, true, false, Some(170)),
        Some(170),
        "stale: death 1"
    );
    assert_eq!(
        back_health(Some(2), 2, true, false, Some(170)),
        None,
        "this death's revive"
    );
}

/// The game and the server for [`life_step`]: where we lie, and what the
/// server was told, in order.
#[cfg(test)]
#[derive(Default)]
struct FakeLife {
    at: Option<(Vector3, f32)>,
    sent: Vec<&'static str>,
}

#[cfg(test)]
impl LifeIo for FakeLife {
    fn location(&mut self) -> Option<(Vector3, f32)> {
        self.at
    }
    fn died(&mut self, _: Option<u32>, _: u64) {
        self.sent.push("died");
    }
    fn respawned(&mut self) {
        self.sent.push("respawned");
    }
    fn log(&mut self, _: &str) {}
}

/// Death 1 at `t`, then a script's revive that took (`revive` sets the marker).
#[cfg(test)]
fn revived_from_death_one(t: Instant) -> Combat {
    let mut c = NEW;
    let mut io = FakeLife::default();
    life_step(&mut c, Some(true), false, t, &mut io);
    assert_eq!((c.deaths, io.sent), (1, vec!["died"]));
    c.revived = Some(c.deaths);
    c
}

#[test]
fn an_unread_sample_after_a_revive_changes_nothing() {
    let t = Instant::now();
    let mut c = revived_from_death_one(t);
    let mut io = FakeLife::default();
    let step = life_step(&mut c, None, false, t + Duration::from_millis(16), &mut io);
    assert!(io.sent.is_empty(), "no respawn, no death: {:?}", io.sent);
    assert!(step.killed.is_none());
    assert_eq!((c.deaths, c.revived), (1, Some(1)), "the marker stays");
    // The next good sample sees the revive's back, once, without the heal.
    let step = life_step(&mut c, Some(false), false, t + Duration::from_millis(32), &mut io);
    assert_eq!(io.sent, ["respawned"]);
    assert!(step.was_dead && c.dead.is_none(), "not stuck dead");
    assert_eq!(step.game_back, Some((Some(1), 1)));
}

#[test]
fn down_again_after_a_revive_is_a_full_new_death() {
    let t = Instant::now();
    let mut c = revived_from_death_one(t);
    let here = (Vector3::new(10.0, 20.0, 30.0), 90.0);
    let mut io = FakeLife { at: Some(here), ..FakeLife::default() };
    let t2 = t + Duration::from_secs(1);
    let step = life_step(&mut c, Some(true), false, t2, &mut io);
    assert_eq!(io.sent, ["respawned", "died"], "the revive's back, then the death");
    assert!(!step.was_dead, "an alive-to-dead edge, as any death");
    assert_eq!(step.killed, Some(None));
    assert_eq!((c.deaths, c.revived, c.dead, c.died_at), (2, None, Some(t2), Some(here)));
    assert_eq!(back_health(c.revived, c.deaths, true, false, Some(170)), Some(170), "no marker on death 2");
    // Our own respawn brings us back where we died this time, not at the origin.
    let step = life_step(&mut c, Some(true), false, t2 + RESPAWN_AFTER, &mut io);
    assert_eq!(step.resurrect, Some(here));
}

#[test]
fn the_respawn_heal_logs_what_reads_back() {
    assert_eq!(
        back_line(200, Some(()), Some(200)),
        "combat: back with health 200/200"
    );
    assert_eq!(
        back_line(200, Some(()), Some(150)),
        "combat: back with health 150/200"
    );
    assert_eq!(
        back_line(200, Some(()), None),
        "combat: back, set health 200 but could not read it back"
    );
    assert_eq!(
        back_line(200, None, Some(150)),
        "combat: back, setting health 200 failed"
    );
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

#[test]
fn a_killer_who_left_or_ourselves_is_no_one_for_our_scripts() {
    let mut view = View { id: Some(1), ..View::default() };
    view.players.insert(4, larp_net::PlayerInfo { id: 4, name: String::new(), key: String::new(), fluxer: None });
    assert_eq!(killer_in_view(Some(4), &view), Some(4));
    assert_eq!(killer_in_view(Some(9), &view), None, "left before the death was seen");
    assert_eq!(killer_in_view(Some(1), &view), None, "ourselves");
    assert_eq!(killer_in_view(None, &view), None);
}

/// The game and the server, as the tick's life step uses them.
trait LifeIo {
    /// Where we lie and which way we face.
    fn location(&mut self) -> Option<(Vector3, f32)>;
    fn died(&mut self, killer: Option<u32>, weapon: u64);
    fn respawned(&mut self);
    fn log(&mut self, line: &str);
}

struct TickLife<'a> {
    m: &'a Mod,
    player: Guid,
    client: &'a Client,
    view: &'a View,
}

/// The killer our own scripts are told of: a player still in view and not
/// us, as the server keeps it. One who left since the hit is no one.
fn killer_in_view(killer: Option<u32>, view: &View) -> Option<u32> {
    killer.filter(|k| Some(*k) != view.id && view.players.contains_key(k))
}

impl LifeIo for TickLife<'_> {
    fn location(&mut self) -> Option<(Vector3, f32)> {
        let (m, player) = (self.m, self.player);
        game::coords(m, player).map(|at| (at, world::heading(m, player).unwrap_or(0.0)))
    }
    fn died(&mut self, killer: Option<u32>, weapon: u64) {
        self.client.died(killer, weapon);
        let pos = game::coords(self.m, self.player).map(|at| [at.x, at.y, at.z]);
        crate::resources::own_died(killer_in_view(killer, self.view), weapon, pos);
    }
    fn respawned(&mut self) {
        self.client.respawned();
        crate::resources::own_respawned();
    }
    fn log(&mut self, line: &str) {
        self.m.log(line);
    }
}

/// The edges the tick's life step found, for the rest of the tick.
struct LifeStep {
    /// Whether we were dead going in.
    was_dead: bool,
    /// We died just now, killed by this player or by nobody.
    killed: Option<Option<u32>>,
    /// Back by the game's own respawn; whether a script's revive did it.
    game_back: Option<(Option<u32>, u32)>,
    /// Our own respawn is due: resurrect here.
    resurrect: Option<(Vector3, f32)>,
}

/// The tick's deaths and respawns from this frame's `life` sample (None
/// when it could not be read: then nothing changes).
fn life_step(c: &mut Combat, life: Option<bool>, story: bool, now: Instant, io: &mut impl LifeIo) -> LifeStep {
    // A script's revive took this death back, and a fresh sample finds us
    // down before one saw us alive: that death is over, this is a new one.
    if life == Some(true) && c.dead.is_some() && c.revived == Some(c.deaths) {
        c.dead = None;
        io.respawned();
        io.log("combat: back (a script's revive), down again");
    }
    let was_dead = c.dead.is_some();
    let respawn = c.dead.is_some_and(|since| respawn_due(now.saturating_duration_since(since), c.holds.any()));
    let dead_now = life.unwrap_or(was_dead);
    let mut step = LifeStep { was_dead, killed: None, game_back: None, resurrect: None };
    match (c.dead, dead_now) {
        (None, true) => {
            let killer = c.last_hit.filter(|(_, _, at)| at.elapsed() <= KILL_WINDOW).map(|(k, w, _)| (k, w));
            step.killed = Some(killer.map(|(k, _)| k));
            io.died(killer.map(|(k, _)| k), killer.map_or(0, |(_, w)| w));
            c.dead = Some(now);
            c.revived = None;
            c.deaths += 1;
            c.died_at = io.location();
            c.last_hit = None;
            io.log(&format!("combat: we died (killer {:?})", killer.map(|(k, _)| k)));
        }
        (Some(_), false) => {
            // The game brought us back itself (or a script's revive did).
            c.dead = None;
            step.game_back = Some((c.revived.take(), c.deaths));
            io.respawned();
            io.log("combat: back (the game's own respawn)");
        }
        // In story mode the game handles our death.
        (Some(_), true) if life == Some(true) && respawn && !story => {
            step.resurrect = Some(c.spawn_point.or(c.died_at).unwrap_or((Vector3::new(0.0, 0.0, 0.0), 0.0)));
        }
        _ => {}
    }
    step
}

/// Every tick while connected: deaths, respawns, the world.
pub fn tick(m: &Mod, client: &Client, view: &View, wanted: &mut crate::wanted::Sharing) -> Option<Guid> {
    use larp_net::proto::EmptyParts as P;
    let empty = crate::net::empty_world(view) && crate::story::free(m);
    let part = |bit| empty && crate::net::empty_part(view, bit);
    crate::door_probe::tick(m, empty, part(P::UNLOCK_DOORS));
    let stamina = part(P::UNLIMITED_STAMINA);
    let no_focus = part(P::DISABLE_FOCUS);
    let drain = stamina.then(crate::resources::stamina_drain);
    crate::money_hud::update(m, crate::money_hud::Parts {
        cash: part(P::HIDE_CASH) || (crate::story::free(m) && crate::net::hides_cash(view)),
        tabs: part(P::HIDE_MAP_TABS),
        feeds: part(P::HIDE_STORY_FEEDS),
        focus: no_focus,
        unlimited: drain == Some(0.0),
    });
    // The title uses the same mapped controls for keyboard and gamepad.
    const OPEN_WHEEL: u32 = 0xAC4B_D4F1;
    const PHONE: u32 = 0x4CF8_71D0;
    for (action, blocked) in [(OPEN_WHEEL, part(P::BLOCK_WEAPON_WHEEL)), (PHONE, part(P::BLOCK_PHONE))] {
        if blocked {
            m.call(n::DISABLE_CONTROL_ACTION, &Args::new().int(0).hash(action).bool(false));
        }
    }
    if !(stamina || no_focus) {
        crate::player_limits::clear(m);
    }
    let player = game::player_ped(m)?;
    if stamina || no_focus {
        crate::player_limits::apply(m, player, drain, no_focus);
    }
    let hp = game::health(m, player);
    let life = life_sample(m, player, hp);
    let story = life == Some(true) && crate::story::active(m);
    let mut c = combat();
    c.holds.keep_only(player);
    let impacts = c.hits_taken;
    let health_loss = c.health_trace.sample(Instant::now(), player, hp, impacts);
    let LifeStep { was_dead, killed, game_back, resurrect } =
        life_step(&mut c, life, story, Instant::now(), &mut TickLife { m, player, client, view });
    let mut notify = false;
    if let Some((at, heading)) = resurrect {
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
            crate::resources::own_respawned();
            notify = true;
        } else {
            // Try again in a while.
            c.dead = Some(Instant::now());
        }
    }
    let changed = was_dead != c.dead.is_some();
    if changed { c.swing_edge = SwingEdge::default(); }
    let back = was_dead && c.dead.is_none();
    drop(c);
    // The game's own respawn left the player hurt: full, as after ours.
    if let Some((revived, death)) = game_back {
        let (free, racing) = (crate::story::free(m), crate::race::current_lock().is_some());
        if let Some(max) = back_health(revived, death, free, racing, world::max_health(m, player)) {
            let set = world::set_health(m, player, max);
            m.log(&back_line(max, set, game::health(m, player)));
        }
    }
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
    if changed {
        // Both instant resurrection and a later revival reach this edge.
        if was_dead {
            {
                let mut c = combat();
                c.wanted.pending_set = None;
                c.wanted.pending_clear = false;
                c.wanted.was_arresting = false;
            }
            wanted.respawned(m, player, view);
        } else {
            wanted.died(m, player);
        }
        puppets::local_changed();
    }
    if let Some((loss, impact_seen)) = health_loss {
        // Engine damage flags persist; they are hints, not per-hit attribution.
        let flag = |native| m.call(native, &Args::new().guid(player)).map_or(-1, |r| i32::from(r.bool()));
        let ped_flag = flag(n::HAS_ENTITY_BEEN_DAMAGED_BY_ANY_PED);
        let vehicle_flag = flag(n::HAS_ENTITY_BEEN_DAMAGED_BY_ANY_VEHICLE);
        let line = format!("ev=local_hp_loss loss={loss} network_impact_since_sample={} ped_flag={ped_flag} vehicle_flag={vehicle_flag} peers_in_view={}", u8::from(impact_seen), view.players.len());
        m.log(&line);
        crate::stats::event(line);
    }
    let is_dead = combat().dead.is_some() || life == Some(true);
    apply_world_inner(m, Some(client), view, wanted.is_resetting(), is_dead);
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
    announced: Option<(u32, Instant)>,
    last_push: Option<Instant>,
}

impl SwingEdge {
    fn release(&mut self, peer: u32) {
        // An empty frame closes the server relay, even if a swing for the
        // same peer was announced during the push. Reconfirm on next contact.
        if self.announced.is_some_and(|(who, _)| who == peer) {
            self.announced = None;
        }
    }

    fn block_grab(&mut self, now: Instant, pair: Option<Option<Duration>>) -> bool {
        match pair {
            Some(Some(age)) if age >= crate::pose::grapple::GRIP_GAP => self.last_push = Some(now),
            // A real hold or brief gap still needs the in-grip controls.
            Some(_) => self.last_push = None,
            None => {}
        }
        // Let the last outgoing pose expire before starting another hold.
        self.last_push.is_some_and(|at| now.saturating_duration_since(at) < larp_net::grapple::FRESH)
    }

    // Both bodies confirm the pair, even if the melee flag rose before
    // the target resolved. Consume the cue so a second hold gets its own.
    fn grab(&mut self, target: u32, now: Instant) -> bool {
        self.pending = None;
        self.held = false;
        !self.announced.take().is_some_and(|(id, at)|
            id == target && now.saturating_duration_since(at) <= Duration::from_secs(3))
    }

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

    fn contact(&mut self, action: Option<u64>, serial: u64, peer: u32, now: Instant) -> bool {
        if !self.active || action != Some(serial) { return false; }
        let counter = self.confirm(action, serial);
        // A combo can outlast the first cue, or start before the game
        // resolves the target. Refresh only at a proven contact boundary.
        let aimed = self.announced.is_some_and(|(who, at)|
            who == peer && now.saturating_duration_since(at) < Duration::from_millis(1500));
        self.pending = None;
        self.announced = Some((peer, now));
        counter || !aimed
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
        let peer = target.filter(|_| active);
        self.announced = peer.map(|id| (id, now));
        Some(peer)
    }
}

#[test]
fn a_released_grab_cannot_reuse_an_old_relay_cue() {
    let t = Instant::now();
    let mut edge = SwingEdge::default();
    assert!(edge.grab(2, t));
    assert_eq!(edge.sample(t, true, Some(2)), Some(Some(2)));
    edge.release(2);
    assert!(edge.grab(2, t + Duration::from_millis(81)));
    edge.sample(t, false, None);
    assert_eq!(edge.sample(t, true, Some(3)), Some(Some(3)));
    edge.release(2);
    assert!(!edge.grab(3, t + Duration::from_millis(151)));
}

#[test]
fn a_push_blocks_only_a_new_grab_till_the_pair_recovers() {
    let t = Instant::now();
    let at = |ms| t + Duration::from_millis(ms);
    let mut edge = SwingEdge::default();
    assert!(!edge.block_grab(t, None));
    assert!(!edge.block_grab(t, Some(None)));
    assert!(!edge.block_grab(at(110), Some(Some(Duration::from_millis(110)))));
    assert!(edge.block_grab(at(200), Some(Some(Duration::from_millis(200)))));
    assert!(edge.block_grab(at(1250), Some(Some(Duration::from_millis(1250)))));
    assert!(edge.block_grab(at(1401), None));
    assert_eq!(edge.sample(at(1401), true, Some(2)), Some(Some(2)));
    assert!(!edge.block_grab(at(1600), None));
    assert!(edge.block_grab(at(1900), Some(Some(Duration::from_millis(190)))));
    assert!(!edge.block_grab(at(1910), Some(None)));
    assert!(!edge.block_grab(at(1920), None));
}

#[test]
fn a_confirmed_grab_corrects_an_untargeted_swing_once() {
    let t = Instant::now();
    let mut edge = SwingEdge::default();
    assert_eq!(edge.sample(t, true, None), None);
    assert!(edge.grab(2, t));
    assert_eq!(edge.sample(t + Duration::from_millis(250), true, Some(2)), None);

    let mut edge = SwingEdge::default();
    assert_eq!(edge.sample(t, true, Some(2)), Some(Some(2)));
    assert!(!edge.grab(2, t));
    // The next grab cannot reuse a cue consumed by the first pair.
    assert!(edge.grab(2, t));
    let mut edge = SwingEdge::default();
    assert_eq!(edge.sample(t, true, Some(3)), Some(Some(3)));
    assert!(edge.grab(2, t));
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

pub(crate) fn attacking(actor: Guid) -> bool { fight_kind::attack(actor) == Some(true) }
pub(crate) fn reacting(ped: Guid) -> Option<bool> { fight_kind::attack(ped).map(|attack| !attack) }

pub(crate) fn guard_grab(m: &Mod, me: Guid) {
    let pair = puppets::grabbed_by(me).map(|(_, _, age)| age);
    let block = {
        let mut c = combat();
        c.body == Some(me) && c.swing_edge.block_grab(Instant::now(), pair)
    };
    // Only the initiator's grapple control. If the game accepts a new
    // grip anyway, both clients must still see it.
    if block && let Some(control) = crate::control_actions::action("grapple") {
        let args = Args::new().int(crate::control_actions::PLAYER).int(control as i32).bool(false);
        m.call(n::DISABLE_CONTROL_ACTION, &args);
    }
}

pub(crate) fn released_grab(target: u32) {
    combat().swing_edge.release(target);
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
    crate::pvplog::line("swing_tx", &format!("target={} serial={serial} how=edge", target.map_or("none".to_owned(), |t| t.to_string())));
    trace(m, "throw", if target.is_some() { "peer" } else { "none" }, 0, -1);
    action
}

pub(crate) fn confirm_grab(client: &Client, player: Guid, peer: u32) {
    let mut c = combat();
    if c.body != Some(player) || c.dead.is_some() || !c.swing_edge.grab(peer, Instant::now()) { return; }
    c.swings_thrown += 1;
    drop(c);
    client.melee(Some(peer));
    crate::pvplog::line("swing_tx", &format!("target={peer} how=grab"));
}

/// Called only on the first attributed loss, before the delayed Impact.
pub fn confirm_throw(m: &Mod, client: &Client, player: Guid, action: Option<u64>, peer: u32) {
    let mut c = combat();
    let serial = c.serial;
    if c.body != Some(player) || c.dead.is_some() || !c.swing_edge.contact(action, serial, peer, Instant::now()) { return; }
    c.swings_thrown += 1;
    drop(c);
    client.melee(Some(peer));
    crate::pvplog::line("swing_tx", &format!("target={peer} serial={serial} how=contact"));
    trace(m, "throw", "peer", 0, -1);
}

#[test]
fn a_confirmed_blow_can_repair_a_missing_or_expired_target_once() {
    let t = Instant::now();
    let mut edge = SwingEdge::default();
    assert_eq!(edge.sample(t, true, None), None);
    assert_eq!(edge.sample(t + Duration::from_millis(210), true, None), Some(None));
    let hit = t + Duration::from_millis(600);
    assert!(!edge.contact(None, 1, 2, hit));
    assert!(edge.contact(Some(1), 1, 2, hit));
    assert!(!edge.contact(Some(1), 1, 2, hit + Duration::from_millis(500)));
    assert!(edge.contact(Some(1), 1, 2, hit + Duration::from_millis(2300)));
    assert!(!edge.contact(Some(1), 1, 2, hit + Duration::from_millis(2301)));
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

fn save_wanted_before(m: &Mod) {
    let needs_save = combat().wanted_before.is_none();
    if needs_save {
        // A 0 read here can only be a respawn's brief reset
        // ([`crate::wanted`]): fall back to the title's 6-star ceiling
        // (`larp_net::MAX_WANTED_LEVEL`, `0..=6`).
        let before = script::player::get_max_wanted_level(m)
            .filter(|n| *n > 0)
            .unwrap_or(i32::from(larp_net::MAX_WANTED_LEVEL));
        combat().wanted_before = Some(before);
    }
}

/// Applies or restores the game's max wanted ceiling. When wanted is allowed
/// and neither the server (`world_max`) nor any script (`cap`) sets an
/// explicit ceiling, restores the title's own cap and leaves it untouched.
fn apply_wanted_cap(m: &Mod, allowed: bool, world_max: Option<u8>, cap: Option<u8>, refresh: bool) {
    let prev = combat().wanted.last_applied_max;
    if !allowed {
        if prev != Some(0) || refresh {
            save_wanted_before(m);
            script::player::set_max_wanted_level(m, 0);
            combat().wanted.last_applied_max = Some(0);
        }
        return;
    }
    let explicit = match (world_max, cap) {
        (Some(w), Some(c)) => Some(w.min(c).min(larp_net::MAX_WANTED_LEVEL)),
        (Some(w), None) => Some(w.min(larp_net::MAX_WANTED_LEVEL)),
        (None, Some(c)) => Some(c.min(larp_net::MAX_WANTED_LEVEL)),
        (None, None) => None,
    };
    let Some(limit) = explicit else {
        restore_wanted(m);
        return;
    };
    let target = i32::from(limit);
    if prev != Some(target) || refresh {
        save_wanted_before(m);
        script::player::set_max_wanted_level(m, target);
        combat().wanted.last_applied_max = Some(target);
    }
}

/// Applies server wanted rules, polls wanted/arrest transitions, and scans
/// nearby ped kills. When wanted is disabled or capped to `0`, holds
/// `SET_MAX_WANTED_LEVEL(0)` on the 1 s cadence without wanted/arrest polling;
/// on `WANTED`-capable servers it still runs the throttled seed-only ped scan
/// so kills made while blocked are marked seen and never replayed when wanted
/// turns back on. Cooperates with [`crate::wanted::Sharing`]'s post-respawn
/// pursuit reset so we never override its 1 s reset window.
fn apply_wanted(
    m: &Mod,
    client: Option<&Client>,
    mod_bits: u32,
    w: World,
    periodic: bool,
    resetting: bool,
    dead: bool,
) {
    let now = Instant::now();
    let player_for_hold = game::player_ped(m);
    tick_clear_hold(m, now, player_for_hold, resetting);
    let enabled = w.effective_wanted_with(mod_bits);
    let (cap, prev_max, last_level) = {
        let mut c = combat();
        c.wanted.resetting = resetting;
        let prev = c.wanted.last_applied_max;
        let last = c.wanted.last_level;
        if !enabled && prev == Some(0) && last == 0 {
            c.wanted.clear_blocked(false);
            c.ped_kills.observe_blocked();
        }
        (c.wanted_caps.min(), prev, last)
    };
    let racing = crate::race::current_lock().is_some();
    if !enabled && prev_max == Some(0) && last_level == 0 {
        if !resetting {
            apply_wanted_cap(m, false, None, None, periodic);
        }
        if !dead
            && mod_bits & larp_net::world::WANTED != 0
            && let Some(player) = player_for_hold
        {
            scan_ped_kills(m, None, player, 0, now);
        }
        return;
    }
    let target_max =
        WantedTracker::effective_max(enabled, w.effective_max_wanted_with(mod_bits), cap, racing);
    if !resetting {
        apply_wanted_cap(m, enabled && !racing, w.max_wanted, cap, periodic);
    }
    if target_max == 0 {
        let had_active = prev_max != Some(0) || last_level > 0;
        let dropped = combat().block_wanted(had_active);
        if had_active {
            if !resetting && let Some(player) = player_for_hold {
                begin_clear_hold(m, player, now, false);
            }
            if let Some((prev, now_level)) = dropped {
                if let Some(client) = client {
                    client.wanted_changed(now_level);
                }
                crate::resources::wanted_changed(now_level, prev);
            }
        }
        if !dead
            && mod_bits & larp_net::world::WANTED != 0
            && let Some(player) = player_for_hold
        {
            scan_ped_kills(m, None, player, 0, now);
        }
        return;
    }
    if dead || resetting {
        let dropped = combat().block_wanted(true);
        if let Some((prev, now_level)) = dropped {
            if let Some(client) = client {
                client.wanted_changed(now_level);
            }
            crate::resources::wanted_changed(now_level, prev);
        }
        if !dead
            && mod_bits & larp_net::world::WANTED != 0
            && let Some(player) = player_for_hold
        {
            scan_ped_kills(m, None, player, 0, now);
        }
        return;
    }
    let Some(player) = player_for_hold else {
        return;
    };
    let (pending_clear, pending_set, pending_lower) = {
        let mut c = combat();
        let clear = std::mem::take(&mut c.wanted.pending_clear);
        let set = c.wanted.pending_set.take();
        let lower = if !clear && set.is_none() {
            c.wanted.poll_pending_lower(now, target_max)
        } else {
            None
        };
        (clear, set, lower)
    };
    if pending_clear {
        begin_clear_hold(m, player, now, resetting);
    } else if let Some(lvl) = pending_set {
        apply_target_wanted(m, player, lvl.min(target_max), now, resetting);
    } else if let Some(lower_lvl) = pending_lower {
        release_clear_hold(m);
        world::raise_wanted(m, player, lower_lvl);
    }
    let mut current_level = world::wanted_level(m, player);
    // Check arrest BEFORE emitting WantedChanged(0) so same-tick star clearing
    // on arrest preserves pre-arrest stars for Busted and keeps event parity.
    let arresting = world::being_arrested(m, player);
    let arrest_outcome = combat()
        .wanted
        .plan_arrest(now, current_level, target_max, arresting);
    if let Some(outcome) = arrest_outcome {
        world::reset_arrest_state(m, player);
        if outcome.busted_wanted.is_some() {
            begin_clear_hold(m, player, now, resetting);
        } else {
            world::clear_wanted(m, player);
        }
        if let Some((now_level, prev)) = outcome.pre_bust_change {
            if let Some(client) = client {
                client.wanted_changed(now_level);
            }
            crate::resources::wanted_changed(now_level, prev);
        }
        if let Some(wanted_at_bust) = outcome.busted_wanted {
            let pos = game::coords(m, player).map_or([0.0; 3], |v| [v.x, v.y, v.z]);
            if let Some(client) = client {
                client.busted(pos, wanted_at_bust);
            }
            crate::resources::player_busted(pos, wanted_at_bust);
        }
        if let Some((now_level, prev)) = outcome.post_bust_change {
            // Send the normal WantedChanged(0) edge after Busted on the same
            // ordered stream: it is a deduplicated no-op when the server accepts
            // Busted, and ensures the server clears wanted_level if Busted is
            // rejected (e.g. position drift or cooldown).
            if let Some(client) = client {
                client.wanted_changed(now_level);
            }
            crate::resources::wanted_changed(now_level, prev);
        }
        return;
    }
    if let Some(clamped) = WantedTracker::clamp_target(current_level, target_max) {
        apply_target_wanted(m, player, clamped, now, resetting);
        current_level = world::wanted_level(m, player);
    }
    let lowering = combat().wanted.lowering_in_flight();
    if !lowering && let Some(level) = current_level {
        let changed = combat().wanted.observe_level(level);
        if let Some((prev, now_level)) = changed {
            if let Some(client) = client {
                client.wanted_changed(now_level);
            }
            crate::resources::wanted_changed(now_level, prev);
        }
    }
    if mod_bits & larp_net::world::WANTED != 0 {
        scan_ped_kills(m, client, player, target_max, now);
    }
}

struct PedKillReport {
    model: u64,
    weapon: u64,
    pos: [f32; 3],
    is_law: bool,
}

/// Checks whether `ped` exists, is within [`PED_KILL_SCAN_RANGE`] of `me`, is
/// dead, and has `player` as its source of death.
fn probe_player_killed_ped(
    m: &Mod,
    player: Guid,
    me: Vector3,
    ped: Guid,
) -> (PedProbe, Option<Vector3>) {
    if !world::exists(m, ped) {
        return (PedProbe::Checked, None);
    }
    let Some(at) = game::coords(m, ped) else {
        return (PedProbe::Checked, None);
    };
    let dist = at.distance(me);
    if !dist.is_finite() || dist > PED_KILL_SCAN_RANGE {
        return (PedProbe::Checked, None);
    }
    let dead = m
        .call(n::IS_ENTITY_DEAD, &Args::new().guid(ped))
        .is_some_and(|r| r.bool())
        || game::health(m, ped).is_some_and(|hp| hp <= 0);
    if !dead {
        return (PedProbe::Checked, None);
    }
    if world::ped_source_of_death(m, ped) != Some(player) {
        return (PedProbe::InspectedDead, None);
    }
    (PedProbe::InspectedDead, Some(at))
}

fn scan_ped_kills(
    m: &Mod,
    client: Option<&Client>,
    player: Guid,
    target_max: u8,
    now: Instant,
) {
    let (plan, already_seen, mut cursor) = {
        let mut c = combat();
        let Some(plan) = c.ped_kills.plan_scan(now, target_max, client.is_some()) else {
            return;
        };
        (
            plan,
            c.ped_kills.seen.iter().copied().collect::<Vec<_>>(),
            c.ped_kills.cursor,
        )
    };
    let Some(peds) = crate::pool::peds() else {
        return;
    };
    let Some(me) = game::coords(m, player) else {
        return;
    };
    let found = execute_ped_kill_scan(
        plan,
        &peds,
        &already_seen,
        &mut cursor,
        |ped| ped == player || puppets::player_of(ped).is_some() || puppets::retired(ped),
        |ped| {
            let (probe, killed_at) = probe_player_killed_ped(m, player, me, ped);
            (probe, killed_at.is_some())
        },
        |ped| {
            let (probe, killed_at) = probe_player_killed_ped(m, player, me, ped);
            let Some(at) = killed_at else {
                return (probe, None);
            };
            let Some(model) = world::model_of(m, ped).filter(|&v| v != 0) else {
                return (probe, None);
            };
            let weapon = world::ped_cause_of_death(m, ped).unwrap_or(0);
            let is_law = world::rel_group_default(m, ped).is_some_and(world::is_law_rel_group);
            (
                probe,
                Some(PedKillReport {
                    model,
                    weapon,
                    pos: [at.x, at.y, at.z],
                    is_law,
                }),
            )
        },
    );
    let to_send = combat()
        .ped_kills
        .commit_scan(plan, now, target_max, cursor, found);
    if let Some(client) = client {
        for (_, report) in to_send {
            client.ped_killed(report.model, report.weapon, report.pos, report.is_law);
        }
    }
}

/// Keeps this game's clock, weather, ambient and wanted rules in step with the server's.
pub(crate) fn apply_world(m: &Mod, view: &View) {
    let dead = combat().dead.is_some();
    apply_world_inner(m, None, view, false, dead);
}

fn apply_world_inner(m: &Mod, client: Option<&Client>, view: &View, resetting: bool, dead: bool) {
    // Not while the game loads (a connection made at the loading screen
    // waits, as puppets and objects do). Deaths are still watched: a death
    // may fade the screen out.
    if !world::screen_faded_in(m) {
        return;
    }
    // The story has its own AI, police, clock and weather.
    if crate::story::active(m) {
        release_clear_hold(m);
        let release = {
            let mut c = combat();
            c.applied = None;
            c.wanted.clear_blocked(false);
            c.ped_kills.observe_blocked();
            c.weather.release()
        };
        if release {
            world::set_weather(m, 0);
        }
        restore_wanted(m);
        return;
    }
    // Suppress duplicate melee damage from puppets.
    let periodic = {
        let mut c = combat();
        let due = c.ai_damage_off_at.is_none_or(|at| at.elapsed() >= CLOCK_SET_EVERY);
        if due {
            c.ai_damage_off_at = Some(Instant::now());
            drop(c);
            world::ai_melee_damage(m, Some(0.0));
        }
        due
    };
    let Some(w) = view.world_now() else {
        if !resetting {
            let cap = combat().wanted_caps.min();
            apply_wanted_cap(
                m,
                police_allowed(view.mod_bits, crate::race::current_lock().is_some()),
                None,
                cap,
                periodic,
            );
        }
        return;
    };
    // A racer sees the race's own time, weather and traffic.
    let w = crate::race::locked(w);
    apply_wanted(m, client, view.mod_bits, w, periodic, resetting, dead);
    if !w.ambient {
        world::no_ambient_this_frame(m);
    }
    let mut c = combat();
    if crate::net::empty_part(view, larp_net::proto::EmptyParts::HIDE_MAP_ICONS) && crate::story::free(m) {
        let first = c.empty_icons_checked.is_none();
        if c.empty_icons_checked.is_none_or(|at| at.elapsed() >= CLOCK_SET_EVERY) {
            c.empty_icons_checked = Some(Instant::now());
            match c.empty_icons.hide() {
                Some((records, blips)) if first => {
                    m.log(&format!("empty world: hid {records} map icon records and {blips} blips"));
                }
                None if first => m.log("empty world: map icon filtering unavailable on this title build"),
                _ => {}
            }
        }
    } else if c.empty_icons_checked.take().is_some() {
        c.empty_icons.restore();
    }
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
        if i.player_push() {
            if i.valid_shove() { client.impact(*i); }
            continue;
        }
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
        crate::pvplog::line("hit_tx", &format!("target={:?} kind={:?} dmg={} bone={} wpn={:x} rag={}", outgoing.target, outgoing.kind, outgoing.damage, outgoing.bone, outgoing.weapon & 0xffff_ffff, u8::from(outgoing.ragdoll)));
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
    let world = view.and_then(|v| v.world_now().map(|w| (v.mod_bits, w))).map_or("no world yet".to_owned(), |(bits, w)| {
        let enabled = w.effective_wanted_with(bits);
        let eff_max = WantedTracker::effective_max(
            enabled,
            w.effective_max_wanted_with(bits),
            c.wanted_caps.min(),
            crate::race::current_lock().is_some(),
        );
        format!(
            "server time {:02}:{:02}, weather {:08x}, ambient {}, wanted {} (max {})",
            w.hour,
            w.minute,
            w.weather,
            if w.ambient { "on" } else { "off" },
            if enabled { "on" } else { "off" },
            eff_max
        )
    });
    let weather = c.weather.report();
    format!(
        "{state}; gave {} hits ({} health), took {} hits ({} health); {} deaths, {} kills; swung {} times, {} remote swings accepted ({} not)\n{world}\n{weather}",
        c.hits_given, c.damage_given, c.hits_taken, c.damage_taken, c.deaths, c.kills, c.swings_thrown, c.swings_replayed, c.swings_missed
    )
}

#[cfg(test)]
mod wanted_tests {
    use super::*;

    #[test]
    fn wanted_caps_pick_lowest_and_release_per_owner() {
        let mut caps = WantedCaps::new();
        assert_eq!(caps.min(), None);
        caps.set("police", Some(4));
        caps.set("safezone", Some(1));
        assert_eq!(caps.min(), Some(1));
        // Updating an owner replaces its previous cap instead of stacking.
        caps.set("safezone", Some(3));
        assert_eq!(caps.min(), Some(3));
        // Values above MAX_WANTED_LEVEL clamp cleanly.
        caps.set("over", Some(99));
        assert_eq!(caps.min(), Some(3));
        assert!(caps.release("safezone"));
        assert!(!caps.release("safezone"));
        assert_eq!(caps.min(), Some(4));
        caps.set("police", None);
        assert_eq!(caps.min(), Some(larp_net::MAX_WANTED_LEVEL));
        caps.clear();
        assert_eq!(caps.min(), None);
    }

    #[test]
    fn effective_max_combines_world_cap_and_race_lock() {
        assert_eq!(WantedTracker::effective_max(false, 6, None, false), 0);
        assert_eq!(WantedTracker::effective_max(true, 6, None, true), 0);
        assert_eq!(WantedTracker::effective_max(true, 6, None, false), 6);
        assert_eq!(
            WantedTracker::effective_max(true, 9, None, false),
            larp_net::MAX_WANTED_LEVEL
        );
        assert_eq!(WantedTracker::effective_max(true, 4, Some(2), false), 2);
        assert_eq!(WantedTracker::effective_max(true, 2, Some(6), false), 2);
        assert_eq!(WantedTracker::effective_max(true, 6, Some(0), false), 0);
    }

    #[test]
    fn wanted_set_target_enforces_free_roam_race_and_caps() {
        assert_eq!(wanted_set_target(3, false, false, true, 6, None), None);
        assert_eq!(wanted_set_target(3, true, true, true, 6, None), None);
        assert_eq!(wanted_set_target(3, true, false, false, 6, None), None);
        assert_eq!(wanted_set_target(3, true, false, true, 0, None), None);
        assert_eq!(wanted_set_target(3, true, false, true, 6, Some(0)), None);
        assert_eq!(wanted_set_target(0, true, false, true, 6, Some(0)), Some(0));
        assert_eq!(wanted_set_target(6, true, false, true, 6, None), Some(6));
        assert_eq!(wanted_set_target(6, true, false, true, 3, None), Some(3));
        assert_eq!(wanted_set_target(6, true, false, true, 6, Some(2)), Some(2));
    }

    #[test]
    fn wanted_tracker_observes_level_changes_and_arrest_cooldown() {
        let mut tracker = WantedTracker::new();
        assert_eq!(tracker.observe_level(0), None);
        assert_eq!(tracker.observe_level(2), Some((0, 2)));
        assert_eq!(tracker.observe_level(2), None);
        assert_eq!(
            tracker.observe_level(9),
            Some((2, larp_net::MAX_WANTED_LEVEL))
        );
        assert_eq!(
            tracker.observe_level(0),
            Some((larp_net::MAX_WANTED_LEVEL, 0))
        );

        let t = Instant::now();
        assert!(!tracker.observe_arrest(t, false));
        // First rising edge triggers bust.
        assert!(tracker.observe_arrest(t, true));
        // Sustained true never re-triggers, even past cooldown.
        assert!(!tracker.observe_arrest(t + Duration::from_millis(50), true));
        assert!(!tracker.observe_arrest(t + Duration::from_secs(5), true));
        // Release and re-trigger inside cooldown is suppressed.
        let t2 = t + Duration::from_millis(500);
        let mut fresh = WantedTracker::new();
        assert!(fresh.observe_arrest(t, true));
        assert!(!fresh.observe_arrest(t + Duration::from_millis(200), false));
        assert!(!fresh.observe_arrest(t2, true));
        assert!(!fresh.observe_arrest(t + Duration::from_millis(1900), false));
        assert!(!fresh.observe_arrest(t + Duration::from_millis(1999), true));
        // Release and re-trigger at/after 2 s cooldown fires again.
        assert!(!fresh.observe_arrest(t + Duration::from_millis(1999), false));
        assert!(fresh.observe_arrest(t + BUSTED_COOLDOWN, true));
    }

    #[test]
    fn ped_kill_watcher_deduplicates_throttles_and_evicts_at_128() {
        let mut watcher = PedKillWatcher::new();
        let t = Instant::now();
        assert!(watcher.due(t));
        assert!(!watcher.due(t + Duration::from_millis(249)));
        assert!(watcher.due(t + PED_KILL_SCAN_EVERY));

        let g = |i: u64| Guid { low: i, high: 1 };
        for i in 1..=PED_KILL_SEEN_MAX as u64 {
            assert!(watcher.mark_seen(g(i)), "first insert {i}");
            assert!(!watcher.mark_seen(g(i)), "duplicate {i}");
        }
        assert_eq!(watcher.seen.len(), PED_KILL_SEEN_MAX);
        // 129th evicts #1 while #2..=#129 stay remembered.
        assert!(watcher.mark_seen(g(PED_KILL_SEEN_MAX as u64 + 1)));
        assert_eq!(watcher.seen.len(), PED_KILL_SEEN_MAX);
        assert!(!watcher.mark_seen(g(2)));
        assert!(
            watcher.mark_seen(g(1)),
            "evicted oldest can be recorded again"
        );

        watcher.reset();
        assert!(watcher.seen.is_empty());
        assert!(watcher.due(t));
    }

    #[test]
    fn police_allowed_for_handles_build192_build193_and_world_overrides() {
        use larp_net::world::{SHARED_WANTED, WANTED};
        let now = Instant::now();
        // Build 192 server (no SHARED_WANTED, no World.wanted) -> off.
        let mut v = View::default();
        assert!(!police_allowed_for(&v, false));
        v.world = Some((World::default(), now));
        assert!(!police_allowed_for(&v, false));
        // Build 193 server (SHARED_WANTED, no World.wanted) -> on outside races.
        v.mod_bits = SHARED_WANTED;
        assert!(police_allowed_for(&v, false));
        assert!(!police_allowed_for(&v, true));
        // Explicit World::wanted = false disables police even when SHARED_WANTED was welcomed.
        v.mod_bits = SHARED_WANTED | WANTED;
        v.world = Some((
            World {
                wanted: Some(false),
                ..World::default()
            },
            now,
        ));
        assert!(!police_allowed_for(&v, false));
        // Explicit World::wanted = true enables police outside races even without SHARED_WANTED.
        v.mod_bits = WANTED;
        v.world = Some((
            World {
                wanted: Some(true),
                ..World::default()
            },
            now,
        ));
        assert!(police_allowed_for(&v, false));
        assert!(!police_allowed_for(&v, true));
    }

    #[test]
    fn zero_cap_and_blocked_states_always_clear_pending_overrides() {
        let mut tracker = WantedTracker::new();
        tracker.last_applied_max = Some(0);
        tracker.last_level = 0;
        tracker.pending_set = Some(4);
        tracker.pending_clear = true;
        tracker.was_arresting = true;
        // Already at max=0 and level=0 (e.g. mid-race or wanted.set_max(0) safezone):
        // pending_set must still be discarded so it never leaks when leaving.
        assert_eq!(tracker.clear_blocked(false), None);
        assert_eq!(tracker.pending_set, None);
        assert!(!tracker.pending_clear);
        assert!(!tracker.was_arresting);

        // When dead or resetting with active stars, pending overrides clear and level drops to 0.
        assert_eq!(tracker.observe_level(3), Some((0, 3)));
        tracker.pending_set = Some(5);
        assert_eq!(tracker.clear_blocked(true), Some((3, 0)));
        assert_eq!(tracker.pending_set, None);
        assert_eq!(tracker.last_level, 0);
    }

    #[test]
    fn non_zero_cap_lowering_clamps_active_stars_down() {
        assert_eq!(WantedTracker::clamp_target(Some(4), 2), Some(2));
        assert_eq!(WantedTracker::clamp_target(Some(2), 2), None);
        assert_eq!(WantedTracker::clamp_target(Some(1), 2), None);
        assert_eq!(WantedTracker::clamp_target(None, 2), None);
    }

    #[test]
    fn arrest_checked_before_zero_level_preserves_stars_and_event_parity() {
        let t0 = Instant::now();

        // Same-tick game clears stars as arrest flips true: preserves pre-arrest level (3),
        // emits Busted(3) and post-bust wanted_changed(0, 3) (sent to server and local scripts),
        // and zeroes tracker so the next tick observing 0 emits nothing.
        let mut same_tick = WantedTracker::new();
        assert_eq!(same_tick.observe_level(3), Some((0, 3)));
        assert_eq!(
            same_tick.plan_arrest(t0, Some(0), 6, true),
            Some(ArrestOutcome {
                pre_bust_change: None,
                busted_wanted: Some(3),
                post_bust_change: Some((0, 3)),
            })
        );
        assert_eq!(same_tick.last_level, 0);
        assert_eq!(same_tick.observe_level(0), None);

        // Normal arrest path (current_level == 3): emits Busted(3) + wanted_changed(0, 3).
        let mut normal = WantedTracker::new();
        assert_eq!(normal.observe_level(3), Some((0, 3)));
        assert_eq!(
            normal.plan_arrest(t0, Some(3), 6, true),
            Some(ArrestOutcome {
                pre_bust_change: None,
                busted_wanted: Some(3),
                post_bust_change: Some((0, 3)),
            })
        );
        assert_eq!(normal.last_level, 0);
        assert_eq!(normal.observe_level(0), None);

        // Spurious arrest edge with 0 stars resets native state without firing Busted(0).
        let mut spurious = WantedTracker::new();
        assert_eq!(
            spurious.plan_arrest(t0, Some(0), 6, true),
            Some(ArrestOutcome {
                pre_bust_change: None,
                busted_wanted: None,
                post_bust_change: None,
            })
        );

        // Stars rising on the exact same tick as arrest emit pre_bust_change before Busted.
        let mut rising = WantedTracker::new();
        assert_eq!(
            rising.plan_arrest(t0, Some(2), 6, true),
            Some(ArrestOutcome {
                pre_bust_change: Some((2, 0)),
                busted_wanted: Some(2),
                post_bust_change: Some((0, 2)),
            })
        );
        assert_eq!(rising.last_level, 0);
    }

    #[test]
    fn ped_kill_scan_cursor_advances_across_ticks_and_counts_real_work() {
        let g = |i: u64| Guid { low: i, high: 2 };

        // Large pool (300 peds) with distant/living prefix and target corpse at the tail (#299):
        // every native probe counts against PED_KILL_PROBE_MAX, and the moving cursor reaches
        // the tail across subsequent scans instead of stopping on the same prefix forever.
        let peds: Vec<Guid> = (0..300).map(g).collect();
        let target = g(299);
        let mut cursor = 0usize;
        let mut found_on_tick = None;
        let mut per_tick_probes = Vec::new();
        for tick in 0..5 {
            let mut probes = 0usize;
            scan_ped_slice(
                &peds,
                &mut cursor,
                |_| false,
                |ped| {
                    probes += 1;
                    if ped == target {
                        found_on_tick = Some(tick);
                        PedProbe::InspectedDead
                    } else {
                        // Even distant / non-dead native checks count as real work.
                        PedProbe::Checked
                    }
                },
            );
            per_tick_probes.push(probes);
        }
        assert!(per_tick_probes.iter().all(|&p| p == PED_KILL_PROBE_MAX));
        assert_eq!(found_on_tick, Some(3), "tail corpse #299 must be reached");
        // Cursor wrapped cleanly back into the prefix after crossing the tail.
        assert_eq!(cursor, (5 * PED_KILL_PROBE_MAX) % peds.len());

        // Corpse pile exceeding PED_KILL_SCAN_MAX (80 corpses, player kill at #79):
        // tick 0 stops at 64 dead inspections, tick 1 resumes at 64 and reaches #79.
        let corpses: Vec<Guid> = (0..80).map(g).collect();
        let mut corpse_cursor = 0usize;
        let mut tick0 = Vec::new();
        scan_ped_slice(
            &corpses,
            &mut corpse_cursor,
            |_| false,
            |ped| {
                tick0.push(ped);
                PedProbe::InspectedDead
            },
        );
        assert_eq!(tick0.len(), PED_KILL_SCAN_MAX);
        assert_eq!(corpse_cursor, PED_KILL_SCAN_MAX);

        let mut tick1 = Vec::new();
        scan_ped_slice(
            &corpses,
            &mut corpse_cursor,
            |_| false,
            |ped| {
                tick1.push(ped);
                PedProbe::InspectedDead
            },
        );
        assert!(tick1.contains(&g(79)), "later corpse must be inspected next tick");

        // Cheaply skipped entries do not consume probe budget, and a shrunk pool wraps safely.
        let mut shrunk_cursor = 500usize;
        let small: Vec<Guid> = (0..10).map(g).collect();
        let mut probed_small = Vec::new();
        scan_ped_slice(
            &small,
            &mut shrunk_cursor,
            |ped| ped.low < 5,
            |ped| {
                probed_small.push(ped);
                PedProbe::Checked
            },
        );
        assert_eq!(probed_small.len(), 5);
        assert!(shrunk_cursor < small.len());
    }

    #[test]
    fn policy_toggle_preserves_corpse_history_within_session() {
        let corpse = Guid { low: 77, high: 3 };
        let mut c = Combat {
            last_hit: None,
            dead: None,
            died_at: None,
            spawn_point: None,
            applied: None,
            weather: LocalWeather::EMPTY,
            clock_checked: None,
            empty_icons_checked: None,
            empty_icons: crate::markers::HiddenIcons::new(),
            clock_logged: None,
            hits_given: 0,
            damage_given: 0,
            hits_taken: 0,
            damage_taken: 0,
            deaths: 0,
            kills: 0,
            swing_edge: SwingEdge::default(),
            swings_thrown: 0,
            serial: 0,
            body: None,
            swings_replayed: 0,
            swings_missed: 0,
            ai_damage_off_at: None,
            wanted_before: None,
            wanted_caps: WantedCaps::new(),
            wanted: WantedTracker::new(),
            ped_kills: PedKillWatcher::new(),
            health_trace: HealthTrace::default(),
            holds: Holds(Vec::new()),
            revived: None,
        };
        assert_eq!(c.wanted.observe_level(3), Some((0, 3)));
        assert!(c.ped_kills.mark_seen(corpse));
        c.ped_kills.cursor = 42;

        // Toggling wanted off (`target_max == 0`) drops active stars and pending overrides,
        // keeps the session's corpse history and scan cursor so re-enabling cannot replay,
        // and records the blocked state so the next `0 -> >0` transition seeds first.
        c.wanted.pending_set = Some(4);
        assert_eq!(c.block_wanted(true), Some((3, 0)));
        assert_eq!(c.wanted.last_level, 0);
        assert_eq!(c.wanted.pending_set, None);
        assert_eq!(c.ped_kills.last_target_max, Some(0));
        assert!(
            !c.ped_kills.mark_seen(corpse),
            "already-reported corpse must stay deduplicated after policy toggle"
        );
        assert_eq!(c.ped_kills.cursor, 42);

        // Session reset (new connection / disconnect) clears corpse history, cursor, and mode.
        c.ped_kills.reset();
        assert_eq!(c.ped_kills.cursor, 0);
        assert_eq!(c.ped_kills.last_target_max, None);
        assert!(c.ped_kills.mark_seen(corpse));
    }

    #[test]
    fn lowering_wanted_splits_clear_and_raise_across_ticks() {
        let mut tracker = WantedTracker::new();
        let t0 = Instant::now();
        assert_eq!(tracker.observe_level(5), Some((0, 5)));

        // Raising from 0 -> 3 writes immediately; no-op 5 -> 5 does nothing.
        assert_eq!(tracker.plan_write(t0, 0, 3), WantedWrite::Raise(3));
        assert!(!tracker.lowering_in_flight());
        assert_eq!(tracker.plan_write(t0, 5, 5), WantedWrite::None);

        // Lowering 5 -> 2 clears first and defers the raise by WANTED_LOWER_DELAY.
        assert_eq!(tracker.plan_write(t0, 5, 2), WantedWrite::ClearAndDefer(2));
        assert!(tracker.lowering_in_flight());
        assert_eq!(
            tracker.poll_pending_lower(t0 + Duration::from_millis(60), 2),
            None
        );
        // Further cap drop clamps the pending target before firing.
        assert_eq!(
            tracker.poll_pending_lower(t0 + Duration::from_millis(80), 1),
            None
        );
        assert_eq!(
            tracker.poll_pending_lower(t0 + WANTED_LOWER_DELAY, 1),
            Some(1)
        );
        assert!(!tracker.lowering_in_flight());

        // Clearing to 0 cancels any pending lower and requests a brief clear hold.
        assert_eq!(tracker.plan_write(t0, 4, 2), WantedWrite::ClearAndDefer(2));
        assert_eq!(tracker.plan_write(t0, 2, 0), WantedWrite::ClearHold);
        assert!(!tracker.lowering_in_flight());

        // Blocking wanted cancels pending lower as well.
        assert_eq!(tracker.plan_write(t0, 4, 2), WantedWrite::ClearAndDefer(2));
        assert_eq!(tracker.clear_blocked(true), Some((5, 0)));
        assert!(!tracker.lowering_in_flight());
    }

    #[test]
    fn clear_hold_restores_on_expiry_or_ped_swap_and_yields_to_respawn_reset() {
        let mut tracker = WantedTracker::new();
        let t0 = Instant::now();
        let p1 = Guid { low: 10, high: 1 };
        let p2 = Guid { low: 20, high: 1 };

        tracker.clear_hold = Some(ClearHold {
            ped: p1,
            until: t0 + WANTED_CLEAR_HOLD,
        });
        assert_eq!(
            tracker.poll_clear_hold(t0 + Duration::from_millis(500), Some(p1), false),
            None
        );
        assert_eq!(
            tracker.poll_clear_hold(t0 + WANTED_CLEAR_HOLD, Some(p1), false),
            Some(p1)
        );
        assert!(tracker.clear_hold.is_none());

        // Ped swap restores the previous ped immediately.
        tracker.clear_hold = Some(ClearHold {
            ped: p1,
            until: t0 + WANTED_CLEAR_HOLD,
        });
        assert_eq!(tracker.poll_clear_hold(t0, Some(p2), false), Some(p1));
        assert!(tracker.clear_hold.is_none());

        // Post-respawn reset owns police_ignore / disable_wanted: yield without restoring.
        tracker.clear_hold = Some(ClearHold {
            ped: p1,
            until: t0 + WANTED_CLEAR_HOLD,
        });
        assert_eq!(
            tracker.poll_clear_hold(t0 + WANTED_CLEAR_HOLD, Some(p1), true),
            None
        );
        assert!(tracker.clear_hold.is_none());
    }

    #[test]
    fn wanted_helpers_never_hold_combat_mutex_across_reentrant_calls() {
        use larp_mod_api::natives as n;
        use larp_mod_api::{Api, CommandFn, RawPad, RawRow, ScriptStartFn, TickFn, VERSION};
        use std::cell::Cell;
        use std::ffi::{c_char, c_void};

        thread_local! {
            static FAKE_WANTED: Cell<u64> = const { Cell::new(0) };
            static FAKE_ARRESTING: Cell<u64> = const { Cell::new(0) };
        }

        extern "C" fn invoke(hash: u64, args: *const u64, count: u32, out: *mut u64) -> bool {
            unsafe { std::ptr::write_bytes(out, 0, 4) };
            match hash {
                n::PLAYER_PED_ID => {
                    unsafe {
                        out.write(99);
                        out.add(1).write(1);
                    }
                    true
                }
                n::DOES_ENTITY_EXIST => {
                    unsafe { out.write(1) };
                    true
                }
                n::GET_PLAYER_WANTED_LEVEL => {
                    unsafe { out.write(FAKE_WANTED.get()) };
                    true
                }
                n::CLEAR_PLAYER_WANTED_LEVEL => {
                    FAKE_WANTED.set(0);
                    true
                }
                n::_RAISE_PLAYER_WANTED_LEVEL => {
                    if count >= 3 && !args.is_null() {
                        let lvl = unsafe { *args.add(2) };
                        FAKE_WANTED.set(lvl);
                    }
                    true
                }
                n::IS_PLAYER_BEING_ARRESTED => {
                    unsafe { out.write(FAKE_ARRESTING.get()) };
                    true
                }
                n::GET_MAX_WANTED_LEVEL => {
                    unsafe { out.write(6) };
                    true
                }
                n::RESET_PLAYER_ARREST_STATE
                | n::SET_POLICE_IGNORE_PLAYER
                | n::_SET_DISABLE_PLAYER_WANTED_LEVEL
                | n::SET_MAX_WANTED_LEVEL
                | n::GET_ENTITY_COORDS => true,
                _ => false,
            }
        }

        macro_rules! unused {
            ($name:ident($($arg:ident: $ty:ty),*) -> $result:ty) => {
                extern "C" fn $name($($arg: $ty),*) -> $result {
                    unreachable!("unexpected host callback")
                }
            };
        }
        unused!(log(_module: *const c_char, _text: *const c_char) -> ());
        unused!(register(_tick: TickFn, _user: *mut c_void) -> ());
        unused!(key(_key: u32) -> bool);
        unused!(native(_hash: u64) -> bool);
        unused!(ticks() -> u64);
        unused!(command(_name: *const c_char, _command: CommandFn, _user: *mut c_void) -> ());
        unused!(reply(_text: *const c_char) -> ());
        unused!(panel(_surface: u32, _columns: u16, _rows: *const RawRow, _count: u32) -> bool);
        unused!(hide(_surface: u32) -> ());
        unused!(notify(_text: *const c_char, _ms: u32) -> ());
        unused!(toggle(_on: bool) -> ());
        unused!(pad(_out: *mut RawPad) -> bool);
        unused!(data() -> *const c_char);
        unused!(seconds() -> f64);
        unused!(script(_filter: ScriptStartFn, _user: *mut c_void) -> ());
        unused!(typed(_out: *mut u32, _max: u32) -> u32);
        static API: Api = Api {
            size: std::mem::size_of::<Api>() as u32,
            version: VERSION,
            log,
            on_tick: register,
            invoke,
            key_pressed: key,
            key_down: key,
            native_exists: native,
            tick_count: ticks,
            on_command: command,
            reply,
            show_panel: panel,
            hide_panel: hide,
            notify,
            capture_input: toggle,
            pad,
            pad_pressed: key,
            data_dir: data,
            on_unload: register,
            seconds,
            on_script_start: script,
            bare_content: toggle,
            want_text: toggle,
            typed,
        };

        let m = Mod::new(&API, "wanted-mutex-test").unwrap();
        let ped = Guid { low: 99, high: 1 };
        let t0 = Instant::now();
        {
            let mut c = combat();
            c.wanted = WantedTracker::new();
            c.wanted_before = None;
        }
        FAKE_WANTED.set(0);
        FAKE_ARRESTING.set(0);

        // 1. Raise from 0 -> 2 (previously deadlocked in `match combat().wanted.plan_write`).
        assert!(apply_target_wanted(&m, ped, 2, t0, false));
        assert_eq!(FAKE_WANTED.get(), 2);

        // 2. Decrease 2 -> 1 (ClearAndDefer + release_clear_hold).
        assert!(apply_target_wanted(&m, ped, 1, t0, false));
        assert_eq!(FAKE_WANTED.get(), 0);
        assert!(combat().wanted.lowering_in_flight());

        // 3. Clear to 0 (ClearHold + begin_clear_hold), then raise with active hold.
        assert!(apply_target_wanted(&m, ped, 0, t0, false));
        assert!(combat().wanted.clear_hold.is_some());
        assert!(apply_target_wanted(&m, ped, 3, t0, false));
        assert!(combat().wanted.clear_hold.is_none());
        assert_eq!(FAKE_WANTED.get(), 3);

        // 4. `apply_wanted`: normal observe_level (`!lowering && let Some(level)`).
        let w = World {
            wanted: Some(true),
            max_wanted: Some(6),
            ..World::default()
        };
        apply_wanted(&m, None, larp_net::world::WANTED, w, false, false, false);
        assert_eq!(combat().wanted.last_level, 3);

        // 5. `apply_wanted`: due deferred lower (`poll_pending_lower` -> `release_clear_hold`).
        combat().wanted.pending_lower = Some(PendingLower {
            target: 1,
            raise_at: Instant::now() - Duration::from_secs(1),
        });
        apply_wanted(&m, None, larp_net::world::WANTED, w, false, false, false);
        assert_eq!(FAKE_WANTED.get(), 1);
        assert_eq!(combat().wanted.last_level, 1);

        // 6. `apply_wanted`: arrest (`plan_arrest` -> `begin_clear_hold`).
        FAKE_WANTED.set(3);
        apply_wanted(&m, None, larp_net::world::WANTED, w, false, false, false);
        assert_eq!(combat().wanted.last_level, 3);
        FAKE_ARRESTING.set(1);
        apply_wanted(&m, None, larp_net::world::WANTED, w, false, false, false);
        assert_eq!(FAKE_WANTED.get(), 0);
        assert_eq!(combat().wanted.last_level, 0);
        assert!(combat().wanted.clear_hold.is_some());

        // 7. `tick_clear_hold`: expiry path (`poll_clear_hold` -> `restore_clear_hold_flags`).
        tick_clear_hold(&m, Instant::now() + WANTED_CLEAR_HOLD + Duration::from_secs(1), Some(ped), false);
        assert!(combat().wanted.clear_hold.is_none());

        // 8. `apply_wanted`: disabled fast-path and `0 -> >0` transition with WANTED bit.
        FAKE_ARRESTING.set(0);
        let w_off = World {
            wanted: Some(false),
            max_wanted: Some(6),
            ..World::default()
        };
        apply_wanted(&m, None, larp_net::world::WANTED, w_off, false, false, false);
        assert_eq!(combat().ped_kills.last_target_max, Some(0));
        // Second disabled tick hits the `!enabled && prev_max == Some(0) && last_level == 0` fast-path.
        apply_wanted(&m, None, larp_net::world::WANTED, w_off, false, false, false);
        assert_eq!(combat().ped_kills.last_target_max, Some(0));
        apply_wanted(&m, None, larp_net::world::WANTED, w, false, false, false);

        // Clean up global COMBAT state for any subsequent tests.
        let mut c = combat();
        c.wanted = WantedTracker::new();
        c.ped_kills.reset();
        c.wanted_before = None;
    }

    #[test]
    fn ped_kills_while_wanted_blocked_are_seeded_and_never_replayed_when_enabled() {
        let g = |i: u64| Guid { low: i, high: 9 };
        let t0 = Instant::now();
        let mut watcher = PedKillWatcher::new();

        let run_step = |watcher: &mut PedKillWatcher,
                        now: Instant,
                        target_max: u8,
                        peds: &[Guid],
                        player_killed: &[Guid]|
         -> (Option<PedKillScan>, Vec<Guid>, usize) {
            let Some(plan) = watcher.plan_scan(now, target_max, true) else {
                return (None, Vec::new(), 0);
            };
            let already_seen: Vec<Guid> = watcher.seen.iter().copied().collect();
            let mut cursor = watcher.cursor;
            let mut report_probes = 0usize;
            let found = execute_ped_kill_scan(
                plan,
                peds,
                &already_seen,
                &mut cursor,
                |_| false,
                |ped| {
                    let matched = player_killed.contains(&ped);
                    (PedProbe::InspectedDead, matched)
                },
                |ped| {
                    report_probes += 1;
                    let report = player_killed.contains(&ped).then_some(ped.low);
                    (PedProbe::InspectedDead, report)
                },
            );
            let emitted = watcher
                .commit_scan(plan, now, target_max, cursor, found)
                .into_iter()
                .map(|(ped, _)| ped)
                .collect();
            (Some(plan), emitted, report_probes)
        };

        // (a) Before `wanted on` / in a quiet zone / during a race (`target_max == 0`):
        // 5 peds killed by the player are marked seen in seed-only mode with zero reports.
        let mut peds: Vec<Guid> = (1..=5).map(g).collect();
        let mut killed: Vec<Guid> = (1..=5).map(g).collect();
        let (plan, emitted, report_probes) = run_step(&mut watcher, t0, 0, &peds, &killed);
        assert_eq!(plan, Some(PedKillScan::SeedPeriodic));
        assert!(emitted.is_empty());
        assert_eq!(report_probes, 0, "seed-only scan must not invoke report path");
        assert_eq!(watcher.seen.len(), 5);

        // Within the 250 ms throttle window, another blocked tick is skipped.
        let (plan, emitted, _) =
            run_step(&mut watcher, t0 + Duration::from_millis(50), 0, &peds, &killed);
        assert_eq!(plan, None);
        assert!(emitted.is_empty());

        // A 6th ped dies 1 frame before wanted turns on (not yet seen by the periodic scan).
        peds.push(g(6));
        killed.push(g(6));

        // Wanted turns on (`0 -> 6`) inside the 250 ms window: immediate SeedAll marks #6
        // without reporting #1..=#6.
        let t_on = t0 + Duration::from_millis(100);
        let (plan, emitted, report_probes) = run_step(&mut watcher, t_on, 6, &peds, &killed);
        assert_eq!(plan, Some(PedKillScan::SeedAll));
        assert!(emitted.is_empty());
        assert_eq!(report_probes, 0);
        assert_eq!(watcher.seen.len(), 6);

        // Next reporting tick after wanted turns on: none of #1..=#6 replay.
        let t_rep1 = t_on + PED_KILL_SCAN_EVERY;
        let (plan, emitted, report_probes) = run_step(&mut watcher, t_rep1, 6, &peds, &killed);
        assert_eq!(plan, Some(PedKillScan::ReportPeriodic));
        assert!(emitted.is_empty());
        assert_eq!(report_probes, 0, "all seeded corpses must be skipped cheaply");

        // (c) Fresh kill #7 made AFTER wanted turned on IS reported normally.
        peds.push(g(7));
        killed.push(g(7));
        let t_rep2 = t_rep1 + PED_KILL_SCAN_EVERY;
        let (plan, emitted, _) = run_step(&mut watcher, t_rep2, 6, &peds, &killed);
        assert_eq!(plan, Some(PedKillScan::ReportPeriodic));
        assert_eq!(emitted, vec![g(7)]);

        // Changing cap between positive values (6 -> 3) stays in reporting mode and reports #8.
        peds.push(g(8));
        killed.push(g(8));
        let t_rep3 = t_rep2 + PED_KILL_SCAN_EVERY;
        let (plan, emitted, _) = run_step(&mut watcher, t_rep3, 3, &peds, &killed);
        assert_eq!(plan, Some(PedKillScan::ReportPeriodic));
        assert_eq!(emitted, vec![g(8)]);

        // Entering a race lock / safe zone (`target_max == 0`) blocks wanted, seeds #9 and #10,
        // and leaving it (`0 -> 6`) never replays them while reporting fresh kill #11 afterward.
        watcher.observe_blocked();
        peds.extend([g(9), g(10)]);
        killed.extend([g(9), g(10)]);
        let t_race = t_rep3 + PED_KILL_SCAN_EVERY;
        let (plan, emitted, _) = run_step(&mut watcher, t_race, 0, &peds, &killed);
        assert_eq!(plan, Some(PedKillScan::SeedPeriodic));
        assert!(emitted.is_empty());

        let t_race_end = t_race + Duration::from_millis(20);
        let (plan, emitted, _) = run_step(&mut watcher, t_race_end, 6, &peds, &killed);
        assert_eq!(plan, Some(PedKillScan::SeedAll));
        assert!(emitted.is_empty());

        peds.push(g(11));
        killed.push(g(11));
        let t_after = t_race_end + PED_KILL_SCAN_EVERY;
        let (plan, emitted, _) = run_step(&mut watcher, t_after, 6, &peds, &killed);
        assert_eq!(plan, Some(PedKillScan::ReportPeriodic));
        assert_eq!(emitted, vec![g(11)]);
    }

    #[test]
    fn ped_kill_transition_seeds_unreached_corpses_in_crowded_pool_and_initial_enable() {
        let g = |i: u64| Guid { low: i, high: 10 };
        let t0 = Instant::now();

        // Crowded pool of 300 peds:
        // - 0..200 are unrelated corpses (killed by other players / traffic) — must NOT fill `seen`.
        // - 200..290 are living peds.
        // - 290..295 are 5 corpses killed by the local player while `target_max == 0`, far past
        //   both PED_KILL_PROBE_MAX (96) and PED_KILL_SCAN_MAX (64).
        let peds: Vec<Guid> = (0..300).map(g).collect();
        let mut player_killed: Vec<Guid> = (290..295).map(g).collect();

        let mut watcher = PedKillWatcher::new();

        // One periodic blocked scan stops at PED_KILL_SCAN_MAX (64) dead inspections:
        // tail corpses 290..295 have NOT been reached yet, and unrelated corpses did not pollute `seen`.
        let plan = watcher.plan_scan(t0, 0, true).unwrap();
        assert_eq!(plan, PedKillScan::SeedPeriodic);
        let already_seen: Vec<Guid> = watcher.seen.iter().copied().collect();
        let mut cursor = watcher.cursor;
        let found = execute_ped_kill_scan::<u64>(
            plan,
            &peds,
            &already_seen,
            &mut cursor,
            |_| false,
            |ped| {
                let probe = if ped.low < 200 || player_killed.contains(&ped) {
                    PedProbe::InspectedDead
                } else {
                    PedProbe::Checked
                };
                (probe, player_killed.contains(&ped))
            },
            |_| unreachable!("seed pass must not call report probe"),
        );
        assert!(watcher.commit_scan(plan, t0, 0, cursor, found).is_empty());
        assert_eq!(watcher.cursor, PED_KILL_SCAN_MAX);
        assert!(
            watcher.seen.is_empty(),
            "unrelated dead peds must not enter seen and risk evicting player kills"
        );

        // Transition `0 -> 6`: if the first attempt aborts before `commit_scan` (e.g. coords
        // unavailable), the next tick STILL schedules `SeedAll` rather than skipping seeding.
        let t_on = t0 + Duration::from_millis(16);
        assert_eq!(watcher.plan_scan(t_on, 6, true), Some(PedKillScan::SeedAll));
        assert_eq!(
            watcher.plan_scan(t_on + Duration::from_millis(16), 6, true),
            Some(PedKillScan::SeedAll)
        );

        // Complete the full-range SeedAll pass: all 5 unreached tail corpses 290..295 are seeded.
        let already_seen: Vec<Guid> = watcher.seen.iter().copied().collect();
        let mut cursor = watcher.cursor;
        let found = execute_ped_kill_scan::<u64>(
            PedKillScan::SeedAll,
            &peds,
            &already_seen,
            &mut cursor,
            |_| false,
            |ped| (PedProbe::InspectedDead, player_killed.contains(&ped)),
            |_| unreachable!("SeedAll must not call report probe"),
        );
        let t_seeded = t_on + Duration::from_millis(16);
        assert!(
            watcher
                .commit_scan(PedKillScan::SeedAll, t_seeded, 6, cursor, found)
                .is_empty()
        );
        assert_eq!(watcher.seen.len(), 5);
        for id in 290..295 {
            assert!(watcher.seen.contains(&g(id)), "tail corpse #{id} must be seeded");
        }

        // Sweep the entire 300-ped pool across normal reporting ticks: zero replays of 290..295.
        let mut now = t_seeded;
        for _ in 0..6 {
            now += PED_KILL_SCAN_EVERY;
            let plan = watcher.plan_scan(now, 6, true).unwrap();
            assert_eq!(plan, PedKillScan::ReportPeriodic);
            let already_seen: Vec<Guid> = watcher.seen.iter().copied().collect();
            let mut cursor = watcher.cursor;
            let found = execute_ped_kill_scan(
                plan,
                &peds,
                &already_seen,
                &mut cursor,
                |_| false,
                |_| unreachable!("report pass must not call seed probe"),
                |ped| {
                    let probe = if ped.low < 200 || player_killed.contains(&ped) {
                        PedProbe::InspectedDead
                    } else {
                        PedProbe::Checked
                    };
                    (probe, player_killed.contains(&ped).then_some(ped.low))
                },
            );
            assert!(watcher.commit_scan(plan, now, 6, cursor, found).is_empty());
        }

        // Fresh kill at #299 AFTER wanted turned on IS reported once as the cursor wraps to it.
        player_killed.push(g(299));
        let mut reported = Vec::new();
        for _ in 0..6 {
            now += PED_KILL_SCAN_EVERY;
            let plan = watcher.plan_scan(now, 6, true).unwrap();
            let already_seen: Vec<Guid> = watcher.seen.iter().copied().collect();
            let mut cursor = watcher.cursor;
            let found = execute_ped_kill_scan(
                plan,
                &peds,
                &already_seen,
                &mut cursor,
                |_| false,
                |_| unreachable!(),
                |ped| {
                    let probe = if ped.low < 200 || player_killed.contains(&ped) {
                        PedProbe::InspectedDead
                    } else {
                        PedProbe::Checked
                    };
                    (probe, player_killed.contains(&ped).then_some(ped.low))
                },
            );
            reported.extend(
                watcher
                    .commit_scan(plan, now, 6, cursor, found)
                    .into_iter()
                    .map(|(ped, _)| ped),
            );
        }
        assert_eq!(reported, vec![g(299)]);

        // Initial `None -> >0` transition (first tick on a server with wanted already on) also
        // runs SeedAll first so pre-existing corpses are never reported.
        let mut fresh = PedKillWatcher::new();
        assert_eq!(fresh.plan_scan(t0, 6, true), Some(PedKillScan::SeedAll));
        let mut fresh_cursor = 0usize;
        let found = execute_ped_kill_scan::<u64>(
            PedKillScan::SeedAll,
            &[g(1), g(2)],
            &[],
            &mut fresh_cursor,
            |_| false,
            |ped| (PedProbe::InspectedDead, ped == g(1)),
            |_| unreachable!(),
        );
        assert!(
            fresh
                .commit_scan(PedKillScan::SeedAll, t0, 6, 0, found)
                .is_empty()
        );
        assert!(fresh.seen.contains(&g(1)));
        assert_eq!(
            fresh.plan_scan(t0 + PED_KILL_SCAN_EVERY, 6, true),
            Some(PedKillScan::ReportPeriodic)
        );
    }

    #[test]
    fn neverwanted_hold_seeds_and_resumes_without_replaying_persisting_corpse() {
        let g = |i: u64| Guid { low: i, high: 20 };
        let t0 = Instant::now();
        let mut c = Combat {
            last_hit: None,
            dead: None,
            died_at: None,
            spawn_point: None,
            applied: None,
            weather: LocalWeather::EMPTY,
            clock_checked: None,
            empty_icons_checked: None,
            empty_icons: crate::markers::HiddenIcons::new(),
            clock_logged: None,
            hits_given: 0,
            damage_given: 0,
            hits_taken: 0,
            damage_taken: 0,
            deaths: 0,
            kills: 0,
            swing_edge: SwingEdge::default(),
            swings_thrown: 0,
            serial: 0,
            body: None,
            swings_replayed: 0,
            swings_missed: 0,
            ai_damage_off_at: None,
            wanted_before: None,
            wanted_caps: WantedCaps::new(),
            wanted: WantedTracker::new(),
            ped_kills: PedKillWatcher::new(),
            health_trace: HealthTrace::default(),
            holds: Holds(Vec::new()),
            revived: None,
        };
        c.wanted.last_level = 3;

        let run_step = |c: &mut Combat,
                        now: Instant,
                        target_max: u8,
                        can_report: bool,
                        peds: &[Guid],
                        killed: &[Guid]|
         -> (Option<PedKillScan>, Vec<Guid>) {
            let Some(plan) = c.ped_kills.plan_scan(now, target_max, can_report) else {
                return (None, Vec::new());
            };
            let already_seen: Vec<Guid> = c.ped_kills.seen.iter().copied().collect();
            let mut cursor = c.ped_kills.cursor;
            let found = execute_ped_kill_scan(
                plan,
                peds,
                &already_seen,
                &mut cursor,
                |_| false,
                |ped| {
                    let dead = killed.contains(&ped);
                    (if dead { PedProbe::InspectedDead } else { PedProbe::Checked }, dead)
                },
                |ped| {
                    let dead = killed.contains(&ped);
                    (
                        if dead { PedProbe::InspectedDead } else { PedProbe::Checked },
                        dead.then_some(ped.low),
                    )
                },
            );
            let emitted = c
                .ped_kills
                .commit_scan(plan, now, target_max, cursor, found)
                .into_iter()
                .map(|(ped, _)| ped)
                .collect();
            (Some(plan), emitted)
        };

        // Start active wanted reporting (`target_max = 6`): initial SeedAll transitions to active.
        let mut peds = vec![g(1)];
        let mut killed: Vec<Guid> = Vec::new();
        let (plan, emitted) = run_step(&mut c, t0, 6, true, &peds, &killed);
        assert_eq!(plan, Some(PedKillScan::SeedAll));
        assert!(emitted.is_empty());

        // Toggle 1: `/neverwanted on` (`resetting = true`) drops stars and suspends kill scan.
        assert_eq!(c.block_wanted(true), Some((3, 0)));

        // Corpse #10 dies during hold #1 and is seeded by the periodic seed-only scan (`client=None`).
        peds.push(g(10));
        killed.push(g(10));
        let t1 = t0 + PED_KILL_SCAN_EVERY;
        let (plan, emitted) = run_step(&mut c, t1, 0, false, &peds, &killed);
        assert_eq!(plan, Some(PedKillScan::SeedPeriodic));
        assert!(emitted.is_empty());

        // Corpse #11 dies right before hold #1 ends (not yet reached by SeedPeriodic) and persists.
        peds.push(g(11));
        killed.push(g(11));

        // Toggle 1 off: `/neverwanted off` (`resetting = false`) resumes via SeedAll, seeding #11
        // without reporting #10 or #11.
        let t2 = t1 + Duration::from_millis(50);
        let (plan, emitted) = run_step(&mut c, t2, 6, true, &peds, &killed);
        assert_eq!(plan, Some(PedKillScan::SeedAll));
        assert!(emitted.is_empty());

        let t3 = t2 + PED_KILL_SCAN_EVERY;
        let (plan, emitted) = run_step(&mut c, t3, 6, true, &peds, &killed);
        assert_eq!(plan, Some(PedKillScan::ReportPeriodic));
        assert!(emitted.is_empty(), "corpses #10 and #11 from hold #1 must not replay");

        // Fresh kill #12 after hold #1 IS reported normally.
        peds.push(g(12));
        killed.push(g(12));
        let t4 = t3 + PED_KILL_SCAN_EVERY;
        let (plan, emitted) = run_step(&mut c, t4, 6, true, &peds, &killed);
        assert_eq!(plan, Some(PedKillScan::ReportPeriodic));
        assert_eq!(emitted, vec![g(12)]);

        // Toggle 2 on: `/neverwanted on` again while corpses #10, #11, #12 ALL persist,
        // and corpse #13 dies during hold #2 without even running a SeedPeriodic tick.
        assert_eq!(c.block_wanted(true), None);
        peds.push(g(13));
        killed.push(g(13));

        // Toggle 2 off: `/neverwanted off` resumes via SeedAll, seeding #13 and never replaying
        // persisting corpses #10, #11, #12 or #13.
        let t5 = t4 + Duration::from_millis(50);
        let (plan, emitted) = run_step(&mut c, t5, 6, true, &peds, &killed);
        assert_eq!(plan, Some(PedKillScan::SeedAll));
        assert!(emitted.is_empty());

        let t6 = t5 + PED_KILL_SCAN_EVERY;
        let (plan, emitted) = run_step(&mut c, t6, 6, true, &peds, &killed);
        assert_eq!(plan, Some(PedKillScan::ReportPeriodic));
        assert!(emitted.is_empty(), "persisting corpses across both toggles must never replay");

        // Fresh kill #14 after toggle 2 IS reported once.
        peds.push(g(14));
        killed.push(g(14));
        let t7 = t6 + PED_KILL_SCAN_EVERY;
        let (plan, emitted) = run_step(&mut c, t7, 6, true, &peds, &killed);
        assert_eq!(plan, Some(PedKillScan::ReportPeriodic));
        assert_eq!(emitted, vec![g(14)]);
    }
}
