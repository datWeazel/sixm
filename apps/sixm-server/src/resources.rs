//! The server's resources: what makes its game, like FiveM's. A resource
//! is a folder in `--resources` (default `resources/`) with a
//! `resource.toml`:
//!
//! ```toml
//! description = "Text chat"
//! version = "1.0"
//! server_scripts = ["server.luau"]   # run here
//! client_scripts = ["client.luau"]   # sent to every player and run in their game
//! files = ["colours.json"]           # more files for the client scripts (`files.read`)
//! ```
//!
//! Every resource in the folder starts with the server (in name order;
//! `autostart = false` keeps one off). The console starts, stops and
//! restarts them (`resources`, `start <name>`, `stop <name>`, `restart
//! <name>`, `refresh` to look for new ones); a restart sends players the
//! new client scripts at once.
//!
//! Server scripts run in `sixm-script`'s sandbox (no files, no network, a
//! time and memory limit) on a thread of their own, with these besides the
//! common ones (`docs/resources.md` has them all):
//! - `net.emit(target, name, ...)`: an event to player `target`'s client
//!   scripts (-1: everyone's);
//! - `net.limit(name, count, ms)`: each player may send event `name` at
//!   most `count` times in any `ms`; more are dropped and the resources
//!   hear `net_limited(player, name)` ([`event_limits`]);
//! - `players()`, `player(id)` (`{id, name, key, pos}`), `notice(id, text)`,
//!   `kick(id, reason)`, `is_admin(id)` (the console, id 0, is);
//! - `store.get(key)`, `store.set(key, value)`: kept between runs.
//! - `player_data.set(id, key, value)`, `player_data.get(id, key)`,
//!   `player_data.private(id, key, on)`: values on a player that every
//!   game gets, or only the player's own for a private key ([`player_data`]);
//! - `set_zone(id, n)`: moves a player to zone `n`, a separate copy of the
//!   world (players and cars are seen only within one); `player(id).zone`;
//! - `set_join_zone(n, own)`: new players start in zone `n` (`n` + their
//!   number with `own`), not zone 0; false if `own` finds no zone free. One
//!   setting for the server, held by the last resource to set it and given
//!   up when that resource stops; 0 is the default. A player coming back
//!   keeps their zone;
//! - `set_zone_ambient(n, on)`: whether the games in zone `n` share their
//!   own people, traffic and parked cars with each other (they do until
//!   told otherwise); off, a zone shows only what players and scripts put
//!   there, as a race's track wants;
//! - `world.get()`, `world.set_time("21:30")`, `world.set_minute_ms(ms)`,
//!   `world.set_weather(name, instant)`: the time and weather, for everyone;
//! - `station.set(name, url, volume)`, `station.clear()`, `station.get()`:
//!   the server's own radio station (`crate::station`);
//! - `commands()`: every resource's commands (`{name, help, restricted,
//!   resource, usage, details}`), for suggestions and `/help <command>`;
//! - `execute(line)`: runs a command as the console;
//! - `emit(name, ...)` reaches every resource (after the running handler);
//! - events `player_joined(player)`, `player_left(player, reason)`,
//!   `player_died(player, death)`, `player_respawned(player)`,
//!   `resource_started(name)`, and `impact(from, impact)` when a player hits,
//!   shoots or shoves someone else's entity (returning `false` cancels it),
//!   and `command(from, name, args)` when a player runs a command (`return
//!   false, "why"` refuses it, and they are shown why; the console is never
//!   asked).
//!
//! A command line from a player (`/name args` they typed that no client
//! script took) runs the resource command `name` with the player as the
//! source; a `restricted` one only for the console and admins
//! (`admins.txt`, `--admin <key>` or the console's `admin add`: a player's
//! public key, or on a server that requires Fluxer their account,
//! `fluxer:<id>`).

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use larp_net::server::{Handle, Joining, Scripts, Target, VOICE_RESOURCE, VoiceHow, VoicePolicy};
use larp_net::{Bundle, Impact, PlayerInfo};
use mlua::{Lua, LuaSerdeExt, Value, Variadic};
use serde::Deserialize;
use sixm_script::{Json, Limits, Vm, to_json};

mod fivem;
mod maps;
mod models;
mod names;

mod registry;
mod places;
mod seats;
mod spawns;
mod areas;
mod projection;
mod doors;
mod player_data;
mod event_limits;
mod connecting;

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Manifest {
    #[serde(default)]
    stream: bool,
    #[serde(default)]
    stream_required: bool,
    #[serde(default)]
    description: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    server_scripts: Vec<String>,
    #[serde(default)]
    client_scripts: Vec<String>,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    maps: Vec<String>,
    #[serde(default)]
    models: Vec<String>,
    #[serde(default)]
    ui_page: Option<String>,
    #[serde(default = "yes")]
    autostart: bool,
    #[serde(default)]
    dependencies: Vec<String>,
    #[serde(default)]
    voice: Option<VoiceManifest>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VoiceManifest { whisper_m: f32, normal_m: f32, shout_m: f32 }

impl Manifest {
    fn voice_policy(&self, name: &str) -> Result<Option<VoicePolicy>, String> {
        match (name == VOICE_RESOURCE, &self.voice) {
            (true, Some(v)) if !self.client_scripts.is_empty() => {
                VoicePolicy::new(v.whisper_m, v.normal_m, v.shout_m).map(Some)
                    .ok_or_else(|| "voice distances must be ordered and between 1 and 120 m".into())
            }
            (true, _) => Err("voice needs a [voice] policy and a client script".into()),
            (false, Some(_)) => Err("[voice] is reserved for the voice resource".into()),
            (false, None) => Ok(None),
        }
    }
}

/// How many characters of a handler's reason for refusing a command the player is shown.
const MOST_REASON: usize = 200;

#[derive(Default)]
struct RefusalLog {
    since: Option<Instant>,
    logged: u8,
    suppressed: u64,
}
impl RefusalLog {
    fn note(&mut self, now: Instant) -> (bool, u64) {
        let mut summary = 0;
        if self.since.is_none_or(|start| now.saturating_duration_since(start) >= Duration::from_secs(1)) {
            self.since = Some(now);
            self.logged = 0;
            summary = std::mem::take(&mut self.suppressed);
        }
        let allowed = self.logged < 8;
        if allowed {
            self.logged += 1;
        } else {
            self.suppressed = self.suppressed.saturating_add(1);
        }
        (allowed, summary)
    }
}

fn refusal_text(s: &str, max: usize) -> String {
    s.trim().chars().filter(|c| !c.is_control()).take(max).collect()
}

fn yes() -> bool {
    true
}

/// Player-originated work retained for the resource thread, including a
/// fixed charge for each queue entry's allocation and channel bookkeeping.
const PLAYER_QUEUE_BYTES: usize = 4 * 1024 * 1024;
const PLAYER_QUEUE_ITEM_BYTES: usize = 256;

// Verified players keep their numeric id across reconnects. A guest can
// get a new number, so also bound all guest work together. Never refund
// on leave: the channel can still own items from the old connection.
const PLAYER_SHARE: usize = 256 * 1024;
const GUEST_QUEUE_BYTES: usize = PLAYER_QUEUE_BYTES / 2;
// Keep the final 256 KiB (128 KiB in the guest pool) for small first
// items from players with no pending work. This is admission, not priority.
const FIRST_ITEM: usize = 1024;
const FIRST_RESERVE: usize = 256 * 1024;

#[derive(Default)]
struct Charges {
    total: usize,
    guests: HashSet<u32>,
    guest_bytes: usize,
    players: BTreeMap<u32, usize>,
    warned: BTreeMap<u32, Instant>,
}

struct PlayerQueueBudget {
    charges: Mutex<Charges>,
    warnings: mpsc::SyncSender<u32>,
}

impl PlayerQueueBudget {
    fn new() -> (Arc<Self>, mpsc::Receiver<u32>) {
        let (warnings, rx) = mpsc::sync_channel(256);
        (Arc::new(Self { charges: Mutex::default(), warnings }), rx)
    }

    fn charges(&self) -> std::sync::MutexGuard<'_, Charges> {
        self.charges.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn reserve(self: &Arc<Self>, from: u32, bytes: usize) -> Option<PlayerQueuePermit> {
        let bytes = bytes.max(PLAYER_QUEUE_ITEM_BYTES);
        let mut c = self.charges();
        let used = c.players.get(&from).copied().unwrap_or_default();
        let guest = c.guests.contains(&from);
        let spare = if used == 0 && bytes <= FIRST_ITEM { 0 } else { FIRST_RESERVE };
        if bytes > PLAYER_SHARE - used || bytes > (PLAYER_QUEUE_BYTES - spare).saturating_sub(c.total)
            || (guest && bytes > (GUEST_QUEUE_BYTES - spare / 2).saturating_sub(c.guest_bytes))
        {
            let now = Instant::now();
            if c.warned.get(&from).is_none_or(|at| now.duration_since(*at) >= UNKNOWN_EVENT_LOG_WINDOW) {
                // Never let diagnostic traffic build another unbounded queue.
                if c.warned.len() >= 1024 {
                    c.warned.retain(|_, at| now.duration_since(*at) < UNKNOWN_EVENT_LOG_WINDOW);
                }
                if c.warned.len() < 1024 {
                    c.warned.insert(from, now);
                    let _ = self.warnings.try_send(from);
                }
            }
            return None;
        }
        c.total += bytes;
        if guest { c.guest_bytes += bytes; }
        c.players.insert(from, used + bytes);
        Some(PlayerQueuePermit { budget: self.clone(), from, guest, bytes })
    }
}

struct PlayerQueuePermit {
    budget: Arc<PlayerQueueBudget>,
    from: u32,
    guest: bool,
    bytes: usize,
}

impl Drop for PlayerQueuePermit {
    fn drop(&mut self) {
        let mut c = self.budget.charges();
        c.total -= self.bytes;
        if self.guest { c.guest_bytes -= self.bytes; }
        if let Some(used) = c.players.get_mut(&self.from) {
            *used -= self.bytes;
            if *used == 0 { c.players.remove(&self.from); }
        }
    }
}

fn event_queue_bytes(name: &str, args: &[Json]) -> usize {
    PLAYER_QUEUE_ITEM_BYTES
        .saturating_add(name.len())
        .saturating_add(serde_json::to_vec(args).map_or(PLAYER_QUEUE_BYTES, |body| body.len()))
}

const UNKNOWN_EVENT_LOG_BURST: u8 = 3;
const UNKNOWN_EVENT_LOG_WINDOW: Duration = Duration::from_secs(5);

struct UnknownEventLog {
    at: Instant,
    left: u8,
    dropped: u32,
}

impl UnknownEventLog {
    fn new(now: Instant) -> Self {
        Self { at: now, left: UNKNOWN_EVENT_LOG_BURST, dropped: 0 }
    }

    /// Whether to log this name, and how many names the previous window omitted.
    fn sample(&mut self, now: Instant) -> (bool, Option<u32>) {
        let summary = if now.duration_since(self.at) >= UNKNOWN_EVENT_LOG_WINDOW {
            let dropped = (self.dropped > 0).then_some(self.dropped);
            self.at = now;
            self.left = UNKNOWN_EVENT_LOG_BURST;
            self.dropped = 0;
            dropped
        } else {
            None
        };
        if self.left > 0 {
            self.left -= 1;
            (true, summary)
        } else {
            self.dropped = self.dropped.saturating_add(1);
            (false, summary)
        }
    }
}

fn log_event_name(name: &str) -> String {
    format!("{name:?}")
}

/// What reaches the scripts' thread.
enum In {
    /// Something is ready for a script: an answer or a message.
    Wake,
    /// A player is in; the join attempt the resources were asked about, if any.
    Joined(PlayerInfo, Option<u32>),
    /// A join attempt the resources were asked about ended without the player.
    ConnectEnded(u32),
    Left(PlayerInfo, &'static str),
    Died { player: PlayerInfo, killer: Option<u32>, weapon: u64 },
    Respawned(PlayerInfo),
    WantedChanged {
        player: PlayerInfo,
        level: u8,
        previous: u8,
        _queued: PlayerQueuePermit,
    },
    /// Bounded O(1)-per-player coalesced wanted reconciliation queued when
    /// `player_queue` is full so committed wanted edges are never lost.
    WantedReconcile(Arc<Mutex<Option<CoalescedWanted>>>),
    /// Atomic accepted arrest batch (`pre_bust` + `player_busted` + clear to 0).
    Arrest {
        player: PlayerInfo,
        pre_bust: Option<(u8, u8)>,
        pos: [f32; 3],
        wanted: u8,
        previous: u8,
        _queued: Option<PlayerQueuePermit>,
    },
    Busted {
        player: PlayerInfo,
        pos: [f32; 3],
        wanted: u8,
        _queued: Option<PlayerQueuePermit>,
    },
    PedKilled {
        player: PlayerInfo,
        model: u64,
        weapon: u64,
        pos: [f32; 3],
        is_law: bool,
        _queued: PlayerQueuePermit,
    },
    Event {
        from: u32,
        name: String,
        args: Vec<Json>,
        _queued: PlayerQueuePermit,
    },
    Command {
        from: u32,
        session: u64,
        queued: Instant,
        line: String,
        _queued: PlayerQueuePermit,
    },
    /// A console line, and where its answer goes.
    Console(String, Instant, mpsc::Sender<String>),
    /// Answered once everything sent before it has been handled.
    Settle(mpsc::Sender<()>),
    /// An impact for the resources to pass or cancel, and where the verdict goes.
    Impact {
        from: u32,
        impact: Impact,
        verdict: tokio::sync::oneshot::Sender<bool>,
        _queued: PlayerQueuePermit,
    },
    /// A player is joining: the resources say whether they come in.
    Connecting { who: Joining, verdict: connecting::Verdict, _queued: connecting::Queued },
}

struct CoalescedWanted {
    player: PlayerInfo,
    previous: u8,
    level: u8,
}

/// The server's side of [`Scripts`]: hands everything to the scripts'
/// thread.
struct ToThread {
    tx: mpsc::Sender<In>,
    player_queue: Arc<PlayerQueueBudget>,
    /// One active tail reconciliation slot per player when `wanted_changed`
    /// hits the player queue budget, keeping memory O(1) per player while
    /// reconciling final committed wanted state in FIFO channel order.
    pending_wanted: Mutex<BTreeMap<u32, Arc<Mutex<Option<CoalescedWanted>>>>>,
    /// Joining players queued for the scripts' thread, until it takes them.
    connecting: connecting::Queue,
    /// The join attempts sent to the scripts' thread, until they end: only
    /// their end is told there.
    admitted: Mutex<std::collections::BTreeSet<u32>>,
}

impl Scripts for ToThread {
    fn connecting(&self, who: Joining, verdict: connecting::Verdict) {
        // Held until the thread takes it, whether or not the game still
        // waits: a thread that falls behind can't pile up joins.
        let Some(queued) = self.connecting.enter() else {
            let _ = verdict.send(Err(connecting::BUSY.into()));
            return;
        };
        self.admitted.lock().unwrap_or_else(|e| e.into_inner()).insert(who.attempt);
        // A closed thread drops the verdict, which lets the player in:
        // nothing runs to object.
        let _ = self.tx.send(In::Connecting { who, verdict, _queued: queued });
    }
    fn joined_after(&self, player: &PlayerInfo, attempt: Option<u32>) {
        if player.is_guest() { self.player_queue.charges().guests.insert(player.id); }
        let attempt = attempt.filter(|n| self.admitted.lock().unwrap_or_else(|e| e.into_inner()).remove(n));
        let _ = self.tx.send(In::Joined(player.clone(), attempt));
    }
    fn connect_ended(&self, attempt: u32) {
        // One the thread never had (turned away at its queue): nothing to tell.
        if self.admitted.lock().unwrap_or_else(|e| e.into_inner()).remove(&attempt) {
            let _ = self.tx.send(In::ConnectEnded(attempt));
        }
    }
    fn joined(&self, player: &PlayerInfo) {
        self.joined_after(player, None);
    }
    fn left(&self, player: &PlayerInfo, reason: &'static str) {
        self.player_queue.charges().guests.remove(&player.id);
        let mut pending = self.pending_wanted.lock().unwrap_or_else(|e| e.into_inner());
        pending.remove(&player.id);
        let _ = self.tx.send(In::Left(player.clone(), reason));
    }
    fn died(&self, player: &PlayerInfo, killer: Option<u32>, weapon: u64) {
        let _ = self.tx.send(In::Died { player: player.clone(), killer, weapon });
    }
    fn respawned(&self, player: &PlayerInfo) {
        let _ = self.tx.send(In::Respawned(player.clone()));
    }
    fn wanted_changed(&self, player: &PlayerInfo, level: u8, previous: u8) {
        if let Some(queued) = self
            .player_queue
            .reserve(player.id, PLAYER_QUEUE_ITEM_BYTES)
        {
            // Seal any prior coalesced slot before sending so it stays strictly
            // ahead of this admitted edge in channel order.
            let mut pending = self.pending_wanted.lock().unwrap_or_else(|e| e.into_inner());
            pending.remove(&player.id);
            let _ = self.tx.send(In::WantedChanged {
                player: player.clone(),
                level,
                previous,
                _queued: queued,
            });
            return;
        }
        // Budget full: coalesce into at most one tail reconciliation slot per
        // player so queue memory stays bounded while final state never drifts.
        let mut pending = self.pending_wanted.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(slot) = pending.get(&player.id) {
            let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(coalesced) = guard.as_mut() {
                coalesced.player = player.clone();
                coalesced.level = level;
                return;
            }
        }
        let slot = Arc::new(Mutex::new(Some(CoalescedWanted {
            player: player.clone(),
            previous,
            level,
        })));
        pending.insert(player.id, slot.clone());
        let _ = self.tx.send(In::WantedReconcile(slot));
    }
    fn arrest(
        &self,
        player: &PlayerInfo,
        pre_bust: Option<(u8, u8)>,
        pos: [f32; 3],
        wanted: u8,
        previous: u8,
    ) {
        // Charge the player budget when room exists, but keep the entire
        // accepted arrest batch together (never drop or split it; larp-net
        // already bounds accepted arrests via BUSTED_COOLDOWN).
        let queued = self
            .player_queue
            .reserve(player.id, PLAYER_QUEUE_ITEM_BYTES);
        let mut pending = self.pending_wanted.lock().unwrap_or_else(|e| e.into_inner());
        pending.remove(&player.id);
        let _ = self.tx.send(In::Arrest {
            player: player.clone(),
            pre_bust,
            pos,
            wanted,
            previous,
            _queued: queued,
        });
    }
    fn busted(&self, player: &PlayerInfo, pos: [f32; 3], wanted: u8) {
        let queued = self
            .player_queue
            .reserve(player.id, PLAYER_QUEUE_ITEM_BYTES);
        let mut pending = self.pending_wanted.lock().unwrap_or_else(|e| e.into_inner());
        pending.remove(&player.id);
        let _ = self.tx.send(In::Busted {
            player: player.clone(),
            pos,
            wanted,
            _queued: queued,
        });
    }
    fn ped_killed(
        &self,
        player: &PlayerInfo,
        model: u64,
        weapon: u64,
        pos: [f32; 3],
        is_law: bool,
    ) {
        let Some(queued) = self
            .player_queue
            .reserve(player.id, PLAYER_QUEUE_ITEM_BYTES)
        else {
            return;
        };
        let _ = self.tx.send(In::PedKilled {
            player: player.clone(),
            model,
            weapon,
            pos,
            is_law,
            _queued: queued,
        });
    }
    fn event(&self, from: u32, name: String, args: Vec<Json>) {
        let Some(queued) = self.player_queue.reserve(from, event_queue_bytes(&name, &args)) else {
            return;
        };
        let _ = self.tx.send(In::Event { from, name, args, _queued: queued });
    }
    fn command(&self, _from: u32, _line: String) {} // Require a connection on player commands.
    fn session_command(&self, from: u32, session: u64, line: String) {
        let Some(queued) = self
            .player_queue
            .reserve(from, PLAYER_QUEUE_ITEM_BYTES.saturating_add(line.len()))
        else {
            return;
        };
        let _ = self.tx.send(In::Command { from, session, queued: Instant::now(), line, _queued: queued });
    }
    fn impact(&self, from: u32, impact: Impact, verdict: tokio::sync::oneshot::Sender<bool>) {
        // A full queue is not a vote to allow the impact.
        let Some(queued) = self.player_queue.reserve(from, PLAYER_QUEUE_ITEM_BYTES) else {
            let _ = verdict.send(false);
            return;
        };
        let _ = self.tx.send(In::Impact { from, impact, verdict, _queued: queued });
    }
}

/// The players' keys that may run restricted commands, shared with the
/// console (which adds and removes them while the server runs).
pub type Admins = Arc<RwLock<HashSet<String>>>;

/// Whether the player with `key` (and Fluxer account `fluxer`, where this
/// server requires Fluxer) is an admin.
pub fn admin_key(admins: &Admins, key: &str, fluxer: Option<&larp_net::fluxer::Account>) -> bool {
    larp_net::server::is_admin(&admins.read().unwrap_or_else(|e| e.into_inner()), key, fluxer)
}

/// The resources' thread, for the console.
pub struct Resources {
    tx: mpsc::Sender<In>,
}

impl Resources {
    /// Loads the resources in `dir` and starts their thread; the server
    /// tells it of players from now on.
    pub fn start(server: &larp_net::server::Server, dir: PathBuf, admins: Admins, log: impl Fn(String) + Send + 'static) -> Resources {
        Self::configured(
            crate::database::Engine::new(dir.join("../data"), Default::default()),
            Default::default(),
            server,
            dir,
            admins,
            Default::default(),
            false,
            log,
        )
    }
    pub fn configured(
        db: crate::database::Engine,
        net: crate::network::Engine,
        server: &larp_net::server::Server,
        dir: PathBuf,
        admins: Admins,
        (admin_tag, convars): (crate::config::AdminTag, crate::config::Convars),
        online: bool,
        log: impl Fn(String) + Send + 'static,
    ) -> Resources {
        let (tx, rx) = mpsc::channel();
        // An answer or a message that is ready wakes the thread.
        let woken = (Woken::default(), Woken::default());
        db.wake().set(woken.0.waker(&tx));
        net.wake().set(woken.1.waker(&tx));
        let (player_queue, warnings) = PlayerQueueBudget::new();
        server.set_scripts(Arc::new(ToThread {
            tx: tx.clone(),
            player_queue,
            pending_wanted: Mutex::default(),
            connecting: Default::default(),
            admitted: Default::default(),
        }));
        let handle = server.handle();
        std::thread::Builder::new()
            .name("sixm-resources".into())
            .spawn(move || {
                Host::new(
                    db,
                    net,
                    handle,
                    dir,
                    admins,
                    (admin_tag, convars),
                    online,
                    Box::new(log),
                )
                .run(rx, warnings, woken)
            })
            .expect("the resources' thread");
        Resources { tx }
    }

    /// Runs a console line that is not the server's own (resources, start,
    /// a resource's command). Waits for the answer (at most 2 s).
    pub fn console(&self, line: &str) -> String {
        let (tx, rx) = mpsc::channel();
        if self.tx.send(In::Console(line.to_owned(), Instant::now(), tx)).is_err() {
            return "the resources' thread is gone".into();
        }
        rx.recv_timeout(Duration::from_secs(2)).unwrap_or_else(|_| "(no answer)".into())
    }

    /// Waits until the resources have handled all they were told so far, such
    /// as `player_left`: what they store in it is asked for by then.
    pub fn settle(&self, within: Duration) -> bool {
        let (tx, rx) = mpsc::channel();
        self.tx.send(In::Settle(tx)).is_ok() && rx.recv_timeout(within).is_ok()
    }
}

/// What scripts asked for that needs every resource: done after the call.
enum Later {
    Local(String, Vec<Json>),
    /// An event for every resource but the one it came from, which had it.
    Others(String, String, Vec<Json>),
    Execute(String),
}

// One token per load, including server-only resources and failed starts.
struct Cars(Handle, Arc<()>);
impl Drop for Cars {
    fn drop(&mut self) {
        self.0.stop_cars(&self.1);
        self.0.stop_join_zone(&self.1);
        self.0.stop_anticheat_exempt(&self.1);
    }
}

struct Running {
    db: crate::database::Session,
    /// Its web requests: called off when it stops.
    net: crate::network::Session,
    lease: registry::Lease,
    _cars: Cars,
    vm: std::rc::Rc<Vm>,
    manifest: Manifest,
    has_client: bool,
    /// Its named models' donors (name -> key), from its bundle.
    picks: BTreeMap<String, u64>,
    /// This running copy's number, for what it holds in [`Host::limits`].
    owner: u64,
}

struct Host {
    doors: std::rc::Rc<std::cell::RefCell<doors::Doors>>,
    online: bool,
    db: crate::database::Engine,
    net: crate::network::Engine,
    session: std::rc::Rc<std::cell::Cell<Option<(Option<u64>, Instant)>>>,
    handle: Handle,
    dir: PathBuf,
    admins: Admins,
    /// `[admin_tag]`, for the chat resource (`chat.admin_tag()`).
    admin_tag: crate::config::AdminTag,
    /// `[convars]` and `[convars_players]`, for `GetConvar`: both to the
    /// server's scripts, only `[convars_players]` in each client's copy.
    convars: crate::config::Convars,
    log: Arc<dyn Fn(String) + Send>,
    world: registry::World,
    projection: projection::Projection,
    places: places::Sampler,
    seats: seats::Seats,
    spawns: spawns::Spawns,
    running: BTreeMap<String, Running>,
    unknown_events: BTreeMap<u32, UnknownEventLog>,
    /// The running resources, for `call` between them.
    calls: sixm_script::Calls,
    later: std::rc::Rc<std::cell::RefCell<Vec<Later>>>,
    /// Every resource's commands, kept for `commands()`, with the resource
    /// each is from.
    commands: std::rc::Rc<std::cell::RefCell<Vec<(sixm_script::CommandInfo, String)>>>,
    refusal_log: std::cell::RefCell<RefusalLog>,
    /// Shared player data (`player_data`), sent once a turn.
    player_data: std::rc::Rc<std::cell::RefCell<player_data::PlayerData>>,
    /// The scripts' limits on players' events (`net.limit`).
    limits: std::rc::Rc<std::cell::RefCell<event_limits::EventLimits>>,
    /// Players joining, until the resources let them in or refuse them.
    joins: std::rc::Rc<std::cell::RefCell<connecting::Joins>>,
    /// The last number given to a running copy of a resource.
    last_owner: u64,
}

/// A path in a manifest: relative, inside the resource.
fn inside(resource: &Path, path: &str) -> Result<PathBuf, String> {
    let p = Path::new(path);
    if path.is_empty() || p.is_absolute() || p.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return Err(format!("`{path}`: give a path inside the resource (no `..`, not absolute)"));
    }
    Ok(resource.join(p))
}

fn read(resource: &Path, path: &str) -> Result<String, String> {
    std::fs::read_to_string(inside(resource, path)?).map_err(|e| format!("{path}: {e}"))
}

/// Loads one declared UI asset. No symlink/junction may turn the resource into
/// a mount of a different directory, and an oversized file is not read in full.
fn ui_asset(resource: &Path, path: &str, remaining: usize) -> Result<Vec<u8>, String> {
    if !sixm_script::nui::valid_path(path) {
        return Err(format!("unsupported UI asset: {path}"));
    }
    bounded_file(resource, path, remaining, "NUI resource exceeds bundle limit")
}

fn bounded_file(resource: &Path, path: &str, remaining: usize, limit: &str) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let root = resource.canonicalize().map_err(|e| e.to_string())?;
    let real = inside(resource, path)?
        .canonicalize()
        .map_err(|e| format!("{path}: {e}"))?;
    if !real.starts_with(root) || !real.is_file() {
        return Err("asset outside resource or not a file".into());
    }
    let f = std::fs::File::open(real).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    f.take((remaining + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > remaining {
        return Err(limit.into());
    }
    Ok(bytes)
}

/// For games before [`larp_net::world::BIG_BUNDLES`]: the bundle within the limits they had
/// ([`larp_net::proto::LEGACY_BUNDLE`], model files 2 MiB), or `None` when it is within them
/// already. Model files go first, then map files: scripts and pages always stay, as they always
/// fit ([`client_bundle`] keeps them within the old limit).
/// `named`: the resource's maps place named models; without their model files (taken out
/// first) those would be stock props, so the maps go with them.
fn legacy_bundle(bundle: &Bundle, manifest: &Manifest, named: bool) -> Option<Bundle> {
    const OLD_MODEL_BYTES: usize = 2 * 1024 * 1024;
    let models: usize = manifest.models.iter().filter_map(|p| bundle.files.get(p)).map(String::len).sum();
    let prefix = sixm_script::model_picture::SIDECAR_PREFIX;
    let has_pictures = bundle.files.keys().any(|p| p.starts_with(prefix));
    if bundle.size() <= larp_net::proto::LEGACY_BUNDLE && models <= OLD_MODEL_BYTES && manifest.models.len() <= 8 && !has_pictures {
        return None;
    }
    let mut files = bundle.files.clone();
    files.retain(|p, _| !p.starts_with(prefix));
    if has_pictures && models <= OLD_MODEL_BYTES && manifest.models.len() <= 8 {
        let fallback = Bundle::new(&bundle.name, bundle.scripts.clone(), files.clone());
        if fallback.size() <= larp_net::proto::LEGACY_BUNDLE { return Some(fallback); }
    }
    let mut kept = sixm_script::content::Declared { maps: manifest.maps.clone(), models: Vec::new() };
    for p in &manifest.models {
        files.remove(p);
    }
    let size = |f: &BTreeMap<String, String>| f.iter().map(|(p, t)| p.len() + t.len()).sum::<usize>();
    if named || size(&files) > larp_net::proto::LEGACY_BUNDLE {
        for p in &manifest.maps {
            files.remove(p);
        }
        kept.maps.clear();
    }
    files.remove(sixm_script::content::INDEX);
    if let Some(index) = kept.index() {
        files.insert(sixm_script::content::INDEX.into(), index);
    }
    let legacy = Bundle::new(&bundle.name, bundle.scripts.clone(), files);
    (legacy.size() <= larp_net::proto::LEGACY_BUNDLE).then_some(legacy)
}

/// Strip keyed model files and their map rows; keep stock content and scripts.
fn keyless_bundle(bundle: &Bundle, manifest: &Manifest) -> Option<Bundle> {
    use serde_json::Value;
    let keyed: std::collections::HashSet<_> = manifest.models.iter().filter_map(|p| {
        let v: Value = serde_json::from_str(bundle.files.get(p)?).ok()?;
        let key = v.get("key")?.as_str()?.to_ascii_lowercase();
        Some((p.clone(), key))
    }).collect();
    if keyed.is_empty() { return None; }
    let keys: std::collections::HashSet<_> = keyed.iter().map(|(_, key)| key.as_str()).collect();
    let mut files = bundle.files.clone();
    let mut kept = sixm_script::content::Declared { maps: Vec::new(), models: manifest.models.clone() };
    for (p, _) in &keyed {
        files.remove(p);
        files.remove(&sixm_script::model_picture::sidecar_for(p));
    }
    kept.models.retain(|p| files.contains_key(p));
    for p in &manifest.maps {
        let Some(text) = files.get(p) else { continue };
        // The full bundle is validated before publication. Omit any map that
        // cannot be read here rather than sending unfiltered data.
        let Ok(mut map) = serde_json::from_str::<Value>(text) else {
            files.remove(p);
            continue;
        };
        let mut count = 0;
        let mut changed = false;
        for group in ["objects", "hide"] {
            if let Some(rows) = map.get_mut(group).and_then(Value::as_array_mut) {
                let before = rows.len();
                rows.retain(|row| !row.get("model").and_then(Value::as_str)
                    .is_some_and(|key| keys.contains(key.to_ascii_lowercase().as_str())));
                count += rows.len();
                changed |= rows.len() != before;
            }
        }
        if count == 0 { files.remove(p); continue; }
        if changed { files.insert(p.clone(), map.to_string()); }
        kept.maps.push(p.clone());
    }
    files.remove(sixm_script::content::INDEX);
    if let Some(index) = kept.index() {
        files.insert(sixm_script::content::INDEX.into(), index);
    }
    Some(Bundle::new(&bundle.name, bundle.scripts.clone(), files))
}

fn client_bundle(
    name: &str,
    dir: &Path,
    manifest: &Manifest,
    fx: Option<&fivem::Fx>,
    convars: &BTreeMap<String, String>,
) -> Result<Bundle, String> {
    client_bundle_picked(name, dir, manifest, fx, convars, &mut Vec::new()).map(|(bundle, _, _)| bundle)
}

/// [`client_bundle`], with the donors it picked for named models (name -> key): nothing is
/// taken until a start with them succeeds ([`names::commit`]).
fn client_bundle_picked(
    name: &str,
    dir: &Path,
    manifest: &Manifest,
    fx: Option<&fivem::Fx>,
    convars: &BTreeMap<String, String>,
    warnings: &mut Vec<String>,
) -> Result<(Bundle, BTreeMap<String, u64>, bool), String> {
    use sixm_script::nui;
    let (models, names, large_models) = models::load(name, dir, manifest, warnings)?;
    let mut files = maps::load(dir, manifest, &names)?;
    files.extend(models);
    if manifest.files.iter().chain(&manifest.client_scripts).chain(&manifest.ui_page)
        .any(|p| larp_net::streams::reserved(p)) {
        return Err("stream/ is reserved for binary data".into());
    }
    if manifest
        .files
        .iter()
        .chain(&manifest.client_scripts)
        .chain(&manifest.maps)
        .chain(&manifest.models)
        .chain(&manifest.ui_page)
        .any(|s| {
            s.eq_ignore_ascii_case(nui::INDEX)
                || s.eq_ignore_ascii_case(sixm_script::fivem::INDEX)
                || s.eq_ignore_ascii_case(sixm_script::content::INDEX)
                || s.to_ascii_lowercase().starts_with(sixm_script::model_picture::SIDECAR_PREFIX)
        })
    {
        return Err("reserved NUI metadata filename".into());
    }
    for p in &manifest.client_scripts {
        files.insert(p.clone(), read_script(dir, p, true)?);
    }
    if let Some(page) = &manifest.ui_page {
        let mut assets = BTreeMap::new();
        let mut remaining = larp_net::proto::MAX_BUNDLE;
        for p in std::iter::once(page).chain(manifest.files.iter().filter(|p| *p != page)) {
            if assets.len() >= nui::MAX_FILES {
                return Err("too many NUI assets".into());
            }
            let bytes = ui_asset(dir, p, remaining)?;
            remaining -= bytes.len();
            if assets.insert(p.clone(), bytes).is_some() {
                return Err("duplicate NUI asset".into());
            }
        }
        nui::package(page, assets, &mut files)?;
    } else {
        for p in &manifest.files {
            if p.to_ascii_lowercase().ends_with(".png") {
                use base64::Engine as _;
                let bytes = bounded_file(dir, p, 300 * 1024, "PNG exceeds 300 KiB")?;
                files.insert(p.clone(), base64::engine::general_purpose::STANDARD.encode(bytes));
            } else {
                files.insert(p.clone(), read(dir, p)?);
            }
        }
    }
    if let Some(fx) = fx {
        for p in &fx.texts {
            files.insert(p.clone(), read(dir, p)?);
        }
        let mut info = fx.said.info("client");
        info.convars = convars.clone();
        let info = serde_json::to_string(&info).map_err(|e| e.to_string())?;
        files.insert(sixm_script::fivem::INDEX.into(), info);
    }
    // The only files a player's game reads as maps or models: those the manifest declares.
    let content = sixm_script::content::Declared { maps: manifest.maps.clone(), models: manifest.models.clone() };
    if let Some(index) = content.index() {
        files.insert(sixm_script::content::INDEX.into(), index);
    }
    let content: usize = manifest.maps.iter().chain(&manifest.models).filter_map(|p| files.get(p)).map(|t| t.len()).sum();
    let bundle = Bundle::new(name, manifest.client_scripts.clone(), files);
    // Scripts, pages and the rest stay within what every game takes: only maps and models may
    // need games with larger bundles (older ones get the rest without them, `legacy_bundle`).
    if bundle.size() - content > larp_net::proto::LEGACY_BUNDLE {
        return Err(format!(
            "its client files other than maps and models come to {} KiB, more than {} KiB",
            (bundle.size() - content) / 1024,
            larp_net::proto::LEGACY_BUNDLE / 1024
        ));
    }
    if bundle.size() > larp_net::proto::MAX_BUNDLE {
        return Err(format!(
            "its client files come to {} KiB, more than {} KiB",
            bundle.size() / 1024,
            larp_net::proto::MAX_BUNDLE / 1024
        ));
    }
    Ok((bundle, names, large_models))
}

// One reserved name, even on case-insensitive filesystems. A stale folder
// must not start on refresh, direct start/restart, or automatic discovery.
fn enabled(name: &str, online: bool) -> bool {
    !name.eq_ignore_ascii_case("online") || (online && name == "online")
}

pub(crate) fn check_declarations(root: &Path, online: bool) -> Vec<String> {
    let mut out = Vec::new();
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) => return vec![format!("resources: {e}")],
    };
    let real_root = match root.canonicalize() {
        Ok(root) => root,
        Err(e) => return vec![format!("resources: {e}")],
    };
    let mut dirs = Vec::new();
    for entry in entries {
        match entry.and_then(|e| e.file_type().map(|kind| (e, kind))) {
            Ok((entry, kind)) if kind.is_dir() => dirs.push(entry.path()),
            Err(e) => out.push(format!("resources: {e}")),
            _ => {}
        }
    }
    dirs.sort();
    for dir in dirs {
        let Some(name) = dir.file_name().and_then(|n| n.to_str()) else { continue };
        if !enabled(name, online) { continue; }
        if !dir.canonicalize().is_ok_and(|path| path.starts_with(&real_root)) {
            out.push(format!("{name}: resource directory is outside the configured folder"));
            continue;
        }
        let plain = dir.join("resource.toml");
        let fx_file = fivem::file(&dir);
        if !plain.exists() && fx_file.is_none() { continue; }
        if !good_name(name) {
            out.push(format!("{name}: invalid resource name"));
            continue;
        }
        let loaded = if let Some(file) = fx_file {
            checked_asset(&dir, file).and_then(|_| fivem::load_for_check(&dir, file))
                .map(|(m, fx)| (m, Some(fx)))
        } else {
            checked_asset(&dir, "resource.toml").and_then(|p| {
                let text = std::fs::read_to_string(p).map_err(|e| e.to_string())?;
                toml::from_str::<Manifest>(&text).map_err(|e| e.to_string())
            }).map(|m| (m, None))
        };
        let (manifest, fx) = match loaded {
            Ok(ok) => ok,
            Err(e) => {
                out.push(format!("{name}: {e}"));
                continue;
            }
        };
        out.extend(fx.iter().flat_map(|fx| &fx.notes).map(|s| format!("{name}: {s}")));
        if let Err(e) = manifest.voice_policy(name) {
            out.push(format!("{name}: {e}"));
        }
        let declared = out.len();
        if let Err(e) = check_client_declaration(&manifest) {
            out.extend(e.into_iter().map(|s| format!("{name}: {s}")));
        }
        let bundle_paths = manifest.client_scripts.iter().chain(&manifest.files)
            .chain(&manifest.ui_page).chain(fx.iter().flat_map(|fx| &fx.texts))
            .collect::<std::collections::BTreeSet<_>>();
        let mut raw_bytes = 0u64;
        for path in &bundle_paths {
            let check = if manifest.client_scripts.contains(path) {
                checked_script_asset(&dir, path, true)
            } else {
                checked_asset(&dir, path)
            };
            match check.and_then(|p| p.metadata().map_err(|e| e.to_string())) {
                Ok(meta) => raw_bytes = raw_bytes.saturating_add(meta.len()),
                Err(e) => out.push(format!("{name}: {path}: {e}")),
            }
        }
        if raw_bytes > larp_net::proto::MAX_BUNDLE as u64 {
            out.push(format!("{name}: raw client files exceed the bundle limit"));
        }
        // Check the same encoding/aggregate limits and UTF-8 as runtime,
        // without installing resources or running their scripts. Don't
        // allocate for files already known oversized or outside the root.
        if out.len() == declared
            && let Err(e) = client_bundle(name, &dir, &manifest, fx.as_ref(), &BTreeMap::new())
        {
            out.push(format!("{name}: {e}"));
        }
        for path in manifest.server_scripts.iter().collect::<std::collections::BTreeSet<_>>() {
            // NUI files may be binary even when also declared as scripts.
            // Every server script needs its own bounded text validation.
            if let Err(e) = checked_script_asset(&dir, path, false).and_then(|p| {
                let f = std::fs::File::open(p).map_err(|e| e.to_string())?;
                use std::io::Read as _;
                let mut bytes = Vec::new();
                f.take(4 * 1024 * 1024 + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                if bytes.len() > 4 * 1024 * 1024 {
                    return Err("server source exceeds the preflight read limit".into());
                }
                std::str::from_utf8(&bytes).map_err(|_| "server source is not UTF-8".to_owned())?;
                Ok(())
            })
            {
                out.push(format!("{name}: {path}: {e}"));
            }
        }
    }
    out
}

fn check_client_declaration(manifest: &Manifest) -> Result<(), Vec<String>> {
    use sixm_script::nui;
    let mut out = Vec::new();
    for path in manifest.files.iter().chain(&manifest.client_scripts) {
        if path.eq_ignore_ascii_case(nui::INDEX) || path.eq_ignore_ascii_case(sixm_script::fivem::INDEX) {
            out.push(format!("{path}: reserved NUI metadata filename"));
        }
    }
    if let Some(page) = &manifest.ui_page {
        if nui::mime_for(page) != Some("text/html; charset=utf-8") || !nui::valid_path(page) {
            out.push(format!("{page}: NUI ui_page must be a local HTML file"));
        }
        let mut seen = HashSet::new();
        for path in std::iter::once(page).chain(manifest.files.iter().filter(|p| *p != page)) {
            if !nui::valid_path(path) || !seen.insert(path.to_ascii_lowercase()) {
                out.push(format!("{path}: unsupported or duplicate NUI asset path"));
            }
        }
        if seen.len() > nui::MAX_FILES {
            out.push("too many NUI assets".into());
        }
    }
    if out.is_empty() { Ok(()) } else { Err(out) }
}

#[test]
fn preflight_reports_all_static_client_declaration_errors() {
    let manifest: Manifest = toml::from_str(r#"
        client_scripts = [".SIXM-FIVEM-V1"]
        files = ["paint.png", "PAINT.PNG", "../other.png"]
        ui_page = "wrong.txt"
    "#).unwrap();
    let errors = check_client_declaration(&manifest).unwrap_err();
    assert!(errors.iter().any(|e| e.contains("reserved")));
    assert!(errors.iter().any(|e| e.contains("ui_page")));
    assert!(errors.iter().any(|e| e.contains("PAINT.PNG")));
    assert!(errors.iter().any(|e| e.contains("../other.png")));
}

fn checked_asset(dir: &Path, relative: &str) -> Result<PathBuf, String> {
    let root = dir.canonicalize().map_err(|e| e.to_string())?;
    let real = inside(dir, relative)?.canonicalize().map_err(|e| e.to_string())?;
    if !real.starts_with(root) || !real.is_file() {
        return Err("not a file within the resource directory".into());
    }
    if matches!(relative, "resource.toml" | "fxmanifest.lua" | "__resource.lua")
        && real.metadata().map_err(|e| e.to_string())?.len() > 4 * 1024 * 1024
    {
        return Err("resource manifest larger than 4 MiB".into());
    }
    Ok(real)
}

/// Checks whether `rel` is declared by `supplier_dir`'s manifest (`public_only`:
/// client-readable/public entries only; otherwise any declared script/file).
pub(super) fn supplier_declared_file(
    supplier_dir: &Path,
    rel: &str,
    public_only: bool,
) -> Result<PathBuf, String> {
    let norm = rel.replace('\\', "/");
    let norm = norm.trim_start_matches("./").trim_start_matches('/');
    if norm.is_empty() || norm.starts_with('@') {
        return Err("invalid cross-resource file path".into());
    }
    let allowed = if let Some(fx_file) = fivem::file(supplier_dir) {
        fivem::local_declared_contains(supplier_dir, fx_file, norm, public_only)?
    } else if supplier_dir.join("resource.toml").is_file() {
        let text = std::fs::read_to_string(checked_asset(supplier_dir, "resource.toml")?)
            .map_err(|e| e.to_string())?;
        let m: Manifest = toml::from_str(&text).map_err(|e| e.to_string())?;
        m.client_scripts.iter().any(|p| p == norm)
            || m.files.iter().any(|p| p == norm)
            || (!public_only && m.server_scripts.iter().any(|p| p == norm))
    } else {
        false
    };
    if !allowed {
        return Err("file is not declared by the supplying resource".into());
    }
    checked_asset(supplier_dir, norm)
}

pub(super) fn checked_script_asset(dir: &Path, path: &str, client_only: bool) -> Result<PathBuf, String> {
    let Some(rest) = path.strip_prefix('@') else {
        return checked_asset(dir, path);
    };
    if !rest.to_ascii_lowercase().ends_with(".lua") {
        return Err("only .lua scripts may be imported from another resource".into());
    }
    let Some((other, rel)) = rest.split_once('/') else {
        return Err("invalid cross-resource script path".into());
    };
    if !good_name(other)
        || rel.is_empty()
        || rel.split('/').any(|seg| seg.starts_with('.') && seg != ".")
    {
        return Err("invalid cross-resource script path".into());
    }
    let resources_root = dir
        .parent()
        .ok_or_else(|| "no resources parent directory".to_owned())?
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let other_dir = resources_root.join(other).canonicalize().map_err(|e| e.to_string())?;
    if !other_dir.starts_with(&resources_root) || !other_dir.is_dir() {
        return Err("imported resource directory is outside the resources folder".into());
    }
    supplier_declared_file(&other_dir, rel, client_only)
}

fn read_script(dir: &Path, path: &str, client_only: bool) -> Result<String, String> {
    let real = checked_script_asset(dir, path, client_only)?;
    std::fs::read_to_string(real).map_err(|e| format!("{path}: {e}"))
}

/// A resource's name: what its folder is called, plain.
fn good_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 48 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Topological autostart order for discovered `(name, autostart, dependencies)`
/// tuples, breaking ties alphabetically and reporting any dependency cycles.
fn start_order(resources: &[(String, bool, Vec<String>)]) -> (Vec<String>, Vec<String>) {
    let enabled: std::collections::BTreeSet<&str> = resources
        .iter()
        .filter(|(_, auto, _)| *auto)
        .map(|(name, _, _)| name.as_str())
        .collect();
    let mut indegree: BTreeMap<&str, usize> = enabled.iter().map(|&n| (n, 0)).collect();
    let mut dependents: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (name, auto, deps) in resources {
        if !*auto {
            continue;
        }
        let mut seen = HashSet::new();
        for dep in deps {
            let d = dep.as_str();
            if d != name && enabled.contains(d) && seen.insert(d) {
                *indegree.get_mut(name.as_str()).unwrap() += 1;
                dependents.entry(d).or_default().push(name.as_str());
            }
        }
    }
    let mut ready: std::collections::BTreeSet<&str> = indegree
        .iter()
        .filter(|&(_, &deg)| deg == 0)
        .map(|(&n, _)| n)
        .collect();
    let mut order = Vec::with_capacity(enabled.len());
    while let Some(next) = ready.pop_first() {
        order.push(next.to_owned());
        if let Some(children) = dependents.get(next) {
            for &child in children {
                let deg = indegree.get_mut(child).unwrap();
                *deg -= 1;
                if *deg == 0 {
                    ready.insert(child);
                }
            }
        }
    }
    let mut warnings = Vec::new();
    if order.len() < enabled.len() {
        let cycle: Vec<&str> = enabled
            .into_iter()
            .filter(|n| indegree.get(n).copied().unwrap_or(0) > 0)
            .collect();
        warnings.push(format!(
            "resources: dependency cycle among {}; starting them in name order",
            cycle.join(", ")
        ));
        for name in cycle {
            order.push(name.to_owned());
        }
    }
    (order, warnings)
}

impl Host {
    fn new(
        db: crate::database::Engine,
        net: crate::network::Engine,
        handle: Handle,
        dir: PathBuf,
        admins: Admins,
        (admin_tag, convars): (crate::config::AdminTag, crate::config::Convars),
        online: bool,
        log: Box<dyn Fn(String) + Send>,
    ) -> Host {
        Host {
            doors: Default::default(),
            online,
            db,
            net,
            session: Default::default(),
            handle,
            dir,
            admins,
            admin_tag,
            convars,
            log: Arc::from(log),
            world: registry::World::default(),
            projection: Default::default(),
            places: Default::default(),
            seats: Default::default(),
            spawns: Default::default(),
            running: BTreeMap::new(),
            calls: Default::default(), unknown_events: BTreeMap::new(),
            later: Default::default(),
            commands: Default::default(),
            refusal_log: Default::default(),
            player_data: Default::default(),
            limits: Default::default(),
            joins: Default::default(),
            last_owner: 0,
        }
    }

    fn say(&self, line: String) {
        (self.log)(line);
    }

    /// The resources in the folder, by name, with whether they start on
    /// their own. Kept cheap for `resources` and `refresh`.
    fn found(&self) -> Vec<(String, bool)> {
        let mut out = Vec::new();
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return out };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !enabled(&name, self.online) { continue; }
            let manifest = e.path().join("resource.toml");
            if good_name(&name) && manifest.is_file() {
                let auto = std::fs::read_to_string(&manifest).ok().and_then(|t| toml::from_str::<Manifest>(&t).ok()).is_none_or(|m| m.autostart);
                out.push((name, auto));
            } else if good_name(&name) && fivem::file(&e.path()).is_some() {
                out.push((name, true));
            }
        }
        out.sort();
        out
    }

    fn found_with_deps(&self) -> Vec<(String, bool, Vec<String>)> {
        let mut out = Vec::new();
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return out };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !enabled(&name, self.online) { continue; }
            let manifest = e.path().join("resource.toml");
            if good_name(&name) && manifest.is_file() {
                let (auto, deps) = std::fs::read_to_string(&manifest)
                    .ok()
                    .and_then(|t| toml::from_str::<Manifest>(&t).ok())
                    .map_or((true, Vec::new()), |m| (m.autostart, m.dependencies));
                out.push((name, auto, deps));
            } else if good_name(&name)
                && let Some(fx_file) = fivem::file(&e.path())
            {
                let deps = std::fs::read_to_string(e.path().join(fx_file))
                    .ok()
                    .and_then(|t| sixm_script::fivem::Manifest::read(&t).ok())
                    .map(|m| {
                        m.list("dependency")
                            .iter()
                            .filter(|d| !d.starts_with('/'))
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                out.push((name, true, deps));
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// `woken`: the database's and the network's.
    fn run(mut self, rx: mpsc::Receiver<In>, warnings: mpsc::Receiver<u32>, woken: (Woken, Woken)) {
        let found = self.found_with_deps();
        if found.is_empty() {
            self.say(format!("resources: none in {} (a folder per resource, with a resource.toml or a FiveM fxmanifest.lua)", self.dir.display()));
        }
        let (order, cycle_warnings) = start_order(&found);
        for warning in cycle_warnings {
            self.say(warning);
        }
        for name in order {
            let said = self.start(&name);
            self.say(said);
        }
        // The resource served last by each pump: a busy one can't keep the
        // later ones' callbacks waiting forever.
        let (mut last_database, mut last_network) = (None::<String>, None::<String>);
        let (mut database, mut network) = (Turn::new(woken.0), Turn::new(woken.1));
        // When the callbacks' turns ended and the rest of the pass began.
        let mut rest = None::<Instant>;
        loop {
            for id in warnings.try_iter().take(8) {
                (self.log)(format!("#{id} exceeded a resource queue budget: dropping work"));
            }
            if let Some(since) = rest.take() {
                database.passed(since.elapsed());
                network.passed(since.elapsed());
            }
            // Callbacks that wait for their time get it as soon as there is
            // some, not a whole tick later.
            let wait = TICK.min(database.wait()).min(network.wait());
            match rx.recv_timeout(wait) {
                Ok(i @ In::Settle(_)) => {
                    self.take(i);
                    break;
                }
                Ok(i) => self.take(i),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if let Some(time) = database.time() {
                let start = Instant::now();
                let until = start + time;
                let mut more = false;
                for (name, resource) in round(&self.running, last_database.as_deref()) {
                    last_database = Some(name.clone());
                    match resource.db.pump_until(&resource.vm, until) {
                        Ok(left) => more |= left,
                        Err(error) => (self.log)(format!("[{name}] database callback: {error}")),
                    }
                    if Instant::now() >= until {
                        more = true;
                        break;
                    }
                }
                database.took(start.elapsed(), more);
            }
            if let Some(time) = network.time() {
                let start = Instant::now();
                // All share the time.
                let order = round(&self.running, last_network.as_deref());
                let all = order.map(|(name, r)| (name.as_str(), &r.net, &*r.vm));
                let shared = crate::network::share(all, time);
                network.took(start.elapsed(), shared.more);
                // The next turn starts behind whoever ran last.
                last_network = shared.last.or(last_network);
                for (name, line) in shared.lines {
                    (self.log)(format!("[{name}] {line}"));
                }
            }
            rest = Some(Instant::now());
            for (name, r) in &self.running {
                for e in r.vm.tick() {
                    (self.log)(format!("[{name}] error: {e}"));
                }
            }
            self.do_later();
            self.joins.borrow_mut().sweep();
            self.send_player_data();
            self.sample_places();
            self.sample_seats();
            self.sample_objects();
            self.projection.tick(&self.handle,&self.world);
            self.doors.borrow_mut().send(&self.handle, None);
        }
    }

    fn take(&mut self, i: In) {
        match i {
            In::Joined(p, attempt) => {
                self.doors.borrow_mut().send(&self.handle, Some(p.id));
                // What is waiting goes first: the snapshot is the latest, and the
                // joiner hears nothing older after it.
                self.send_player_data();
                let snapshot = self.player_data.borrow_mut().joined(p.id, &p.key);
                self.send(snapshot);
                let mut player = player_json(&p, None, self.handle.zone(p.id), self.handle.fluxer(p.id), None);
                // The join `player_connecting` was asked about, as `p.join` there.
                let attempt = attempt.filter(|&n| self.joins.borrow_mut().ended(n));
                if let (Some(n), Json::Object(o)) = (attempt, &mut player) {
                    o.insert("join".into(), Json::from(n));
                }
                self.fire_all("player_joined", &[player]);
            }
            In::Wake => {}
            In::ConnectEnded(n) => {
                // Only for a join the scripts were asked about.
                if self.joins.borrow_mut().ended(n) {
                    self.fire_all("player_connecting_failed", &[Json::from(n)]);
                }
            }
            In::Settle(done) => {
                // Stop callbacks can still submit their final saves. Only then
                // seal admission and fence all four workers.
                for resource in self.running.values() {
                    resource.vm.fire("resource_stopping", &[]);
                    resource.db.stop();
                    resource.net.stop();
                }
                self.db.settle(done);
            }
            In::Left(p, reason) => {
                let player = player_json(&p, None, self.handle.zone(p.id), None, None);
                self.fire_all("player_left", &[player, Json::from(reason)]);
                let _ = self.unknown_events.remove(&p.id);
                self.send_player_data();
                let gone = self.player_data.borrow_mut().left(p.id, &p.key);
                self.send(gone);
                self.limits.borrow_mut().left(p.id);
                self.seats.left(p.id);
            }
            In::Died { player, killer, weapon } => {
                let p = player_json(&player, None, self.handle.zone(player.id), None, None);
                let mut death = serde_json::json!({"weapon": weapon});
                if let Some(k) = killer {
                    death["killer"] = Json::from(k);
                }
                self.fire_all("player_died", &[p, death]);
            }
            In::Respawned(player) => {
                let p = player_json(&player, None, self.handle.zone(player.id), None, None);
                self.fire_all("player_respawned", &[p]);
            }
            In::WantedChanged {
                player,
                level,
                previous,
                ..
            } => {
                let p = player_json(&player, None, self.handle.zone(player.id), None, None);
                self.fire_all(
                    "wanted_changed",
                    &[p, serde_json::json!({"level": level, "previous": previous})],
                );
            }
            In::WantedReconcile(slot) => {
                // Take and drop the slot guard before running script handlers:
                // a `wanted_changed` callback can change wanted policy while
                // the player's queue is still full and re-enter `ToThread`.
                let coalesced = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
                if let Some(coalesced) = coalesced
                    && coalesced.level != coalesced.previous
                {
                    let p = player_json(
                        &coalesced.player,
                        None,
                        self.handle.zone(coalesced.player.id),
                        None,
                        None,
                    );
                    self.fire_all(
                        "wanted_changed",
                        &[
                            p,
                            serde_json::json!({
                                "level": coalesced.level,
                                "previous": coalesced.previous,
                            }),
                        ],
                    );
                }
            }
            In::Arrest {
                player,
                pre_bust,
                pos,
                wanted,
                previous,
                ..
            } => {
                let p = player_json(&player, None, self.handle.zone(player.id), None, None);
                if let Some((level, before)) = pre_bust {
                    self.fire_all(
                        "wanted_changed",
                        &[
                            p.clone(),
                            serde_json::json!({"level": level, "previous": before}),
                        ],
                    );
                }
                let info =
                    serde_json::json!({"x": pos[0], "y": pos[1], "z": pos[2], "wanted": wanted});
                self.fire_all("player_busted", &[p.clone(), info]);
                self.fire_all(
                    "wanted_changed",
                    &[p, serde_json::json!({"level": 0, "previous": previous})],
                );
            }
            In::Busted {
                player,
                pos,
                wanted,
                ..
            } => {
                let p = player_json(&player, None, self.handle.zone(player.id), None, None);
                let info =
                    serde_json::json!({"x": pos[0], "y": pos[1], "z": pos[2], "wanted": wanted});
                self.fire_all("player_busted", &[p, info]);
            }
            In::PedKilled {
                player,
                model,
                weapon,
                pos,
                is_law,
                ..
            } => {
                let p = player_json(&player, None, self.handle.zone(player.id), None, None);
                self.fire_all(
                    "ped_killed",
                    &[
                        p,
                        serde_json::json!({
                            "model": format!("{model:016x}"),
                            "weapon": weapon,
                            "x": pos[0],
                            "y": pos[1],
                            "z": pos[2],
                            "is_law": is_law,
                        }),
                    ],
                );
            }
            In::Event { from, name, args, .. } => {
                // Dropped before any resource hears it; not a kick.
                let over = self.limits.borrow_mut().check(from, &name, Instant::now());
                if let Some(over) = over {
                    if over.report {
                        (self.log)(format!("#{from} sent event {} faster than a resource's limit: dropping", log_event_name(&name)));
                        self.fire_all("net_limited", &[Json::from(from), Json::from(name)]);
                    }
                    self.do_later();
                    return;
                }
                let mut heard = false;
                for (rname, r) in &self.running {
                    if r.vm.listens(&name) {
                        heard = true;
                        for e in r.vm.fire_net(&name, Some(from), &args) {
                            (self.log)(format!("[{rname}] error: {e}"));
                        }
                    }
                }
                if !heard {
                    let now = Instant::now();
                    let (log_name, dropped) = self
                        .unknown_events
                        .entry(from)
                        .or_insert_with(|| UnknownEventLog::new(now))
                        .sample(now);
                    if let Some(dropped) = dropped {
                        (self.log)(format!("#{from} sent {dropped} more unknown events: dropped"));
                    }
                    if log_name {
                        let name = log_event_name(&name);
                        (self.log)(format!(
                            "#{from} sent event {name}, which no resource listens for: dropped"
                        ));
                    }
                }
            }
            In::Command { from, session, queued, line, .. } => {
                if !self.handle.current_command(from, session) { return }
                self.session.set(Some((Some(session), queued)));
                if let Err(e) = self.command(from, &line) {
                    self.handle.notice(from, &e);
                }
                self.session.set(None);
            }
            In::Console(line, queued, reply) => {
                self.session.set(Some((None, queued)));
                let said = self.console(&line);
                self.session.set(None);
                let _ = reply.send(said);
            }
            In::Impact { from, impact, verdict, .. } => {
                let _ = verdict.send(self.impact(from, &impact));
            }
            In::Connecting { who, verdict, .. } => self.connecting(who, verdict),
        }
        self.do_later();
    }

    /// Sends the player data changed since the last time.
    fn send_player_data(&self) {
        let out = self.player_data.borrow_mut().flush();
        self.send(out);
    }

    fn send(&self, out: Vec<player_data::Out>) {
        for o in out {
            self.handle.emit_to_key(o.id, &o.who, player_data::EVENT, o.args);
        }
    }

    fn do_later(&mut self) {
        // Rounds, as a handler may ask for more (at most a few, against loops).
        for _ in 0..8 {
            let later: Vec<Later> = std::mem::take(&mut *self.later.borrow_mut());
            if later.is_empty() {
                return;
            }
            for l in later {
                match l {
                    Later::Local(name, args) => self.fire_all(&name, &args),
                    Later::Others(from, event, args) => {
                        for (name, r) in self.running.iter().filter(|(n, _)| **n != from) {
                            for e in r.vm.fire(&event, &args) {
                                (self.log)(format!("[{name}] error: {e}"));
                            }
                        }
                    }
                    Later::Execute(line) => {
                        let said = self.console(&line);
                        if !said.is_empty() {
                            self.say(said);
                        }
                    }
                }
            }
        }
    }

    /// Whether every running resource lets `from`'s impact go on.
    fn impact(&self, from: u32, impact: &Impact) -> bool {
        if !self.running.values().any(|r| r.vm.handles("impact")) {
            return true;
        }
        let args = [Json::from(from), serde_json::to_value(impact).unwrap_or(Json::Null)];
        let mut go_on = true;
        for (name, r) in &self.running {
            if !r.vm.handles("impact") {
                continue;
            }
            let (yes, errors) = r.vm.ask("impact", &args);
            for e in errors {
                (self.log)(format!("[{name}] error: {e}"));
            }
            if !yes {
                (self.log)(format!("[{name}] cancelled #{from}'s impact on {}", impact.target));
                go_on = false;
            }
        }
        go_on
    }

    /// Only the command's owner can veto it. Reasons are single-line.
    fn refused(&self, owner: &str, vm: &Vm, source: u32, name: &str, args: &[String]) -> Option<String> {
        if !vm.handles("command") {
            return None;
        }
        let asked = [Json::from(source), Json::from(name), Json::from(args)];
        let (refused, errors) = vm.refusal("command", &asked);
        for e in errors {
            (self.log)(format!("[{owner}] error: {e}"));
        }
        refused.map(|reason| {
            let (allowed, suppressed) = self.refusal_log.borrow_mut().note(Instant::now());
            if suppressed > 0 {
                (self.log)(format!("command refusals: {suppressed} log entries suppressed"));
            }
            if allowed {
                let name = refusal_text(name, 64);
                let owner = refusal_text(owner, 64);
                (self.log)(format!("[{owner}] refused command /{name}"));
            }
            let reason = refusal_text(&reason, MOST_REASON);
            let why = reason.trim();
            if why.is_empty() {
                format!("/{} is not allowed right now", refusal_text(name, 64))
            } else {
                why.to_owned()
            }
        })
    }

    /// Asks the resources about a joining player (`player_connecting`): the
    /// first `return false, why` refuses them; `connecting.hold` makes them
    /// wait for that resource's `connecting.done`.
    fn connecting(&self, who: Joining, verdict: connecting::Verdict) {
        // The game stopped waiting while this was queued: nobody to ask for.
        if verdict.is_closed() {
            return;
        }
        let n = who.attempt;
        if !self.joins.borrow_mut().open(n, verdict) {
            return;
        }
        let p = serde_json::json!({ "join": n, "name": who.name, "key": who.key, "fluxer": who.fluxer });
        let mut refused = None;
        for (rname, r) in &self.running {
            if !r.vm.handles("player_connecting") {
                continue;
            }
            let (why, errors) = r.vm.refusal("player_connecting", std::slice::from_ref(&p));
            for e in errors {
                (self.log)(format!("[{rname}] error: {e}"));
            }
            if let Some(why) = why {
                (self.log)(format!("[{rname}] refused {:?} joining", refusal_text(&who.name, 32)));
                refused = Some(why);
                break;
            }
        }
        self.joins.borrow_mut().asked(n, refused);
    }

    fn fire_all(&self, event: &str, args: &[Json]) {
        for (name, r) in &self.running {
            for e in r.vm.fire(event, args) {
                (self.log)(format!("[{name}] error: {e}"));
            }
        }
    }

    /// Runs command line `line` for `source` (0: the console).
    fn command(&self, source: u32, line: &str) -> Result<(), String> {
        let line = line.trim().trim_start_matches('/');
        let mut words = line.split_whitespace();
        let Some(name) = words.next() else { return Ok(()) };
        let args: Vec<String> = words.map(str::to_owned).collect();
        let name = name.to_lowercase();
        for (rname, r) in &self.running {
            let Some(info) = r.vm.command_info(&name) else { continue };
            if info.restricted && source != 0 && !self.is_admin(source) {
                return Err(format!("/{name}: only an admin may"));
            }
            if source != 0 {
                if let Some(why) = self.refused(rname, &r.vm, source, &name, &args) {
                    return Err(why);
                }
            }
            return match r.vm.command(&name, source, &args, line) {
                Some(Err(e)) => {
                    (self.log)(format!("[{rname}] error in /{name}: {e}"));
                    Err(format!("/{name} failed"))
                }
                _ => Ok(()),
            };
        }
        Err(format!("unknown command /{name}"))
    }

    fn is_admin(&self, id: u32) -> bool {
        // The connection that typed the command, not one that took its place.
        let session = self.session.get().and_then(|(s, _)| s);
        id == 0 || self.handle.who(id, session).is_some_and(|(key, account)| admin_key(&self.admins, &key, account.as_ref()))
    }

    /// A console line: the resources' own commands, else a resource's.
    fn console(&mut self, line: &str) -> String {
        let (word, rest) = line.trim().split_once(' ').map_or((line.trim(), ""), |(w, r)| (w, r.trim()));
        match word {
            "resources" if rest == "--json" => {
                let resources: Vec<_> = self.found().into_iter().map(|(name, _)| {
                    let r = self.running.get(&name);
                    serde_json::json!({
                        "name": name,
                        "running": r.is_some(),
                        "version": r.map_or("", |r| r.manifest.version.as_str()),
                        "kib": r.map(|r| r.vm.memory() / 1024),
                    })
                }).collect();
                serde_json::json!({"sixm_status": 1, "resources": resources}).to_string()
            }
            "resources" => {
                let found = self.found();
                let lines: Vec<String> = found
                    .iter()
                    .map(|(name, auto)| match self.running.get(name) {
                        Some(r) => format!(
                            "  {name} {}: running{}, {} KiB{}, {}",
                            r.manifest.version,
                            if r.has_client { ", sent to players" } else { "" },
                            r.vm.memory() / 1024,
                            if r.manifest.description.is_empty() { String::new() } else { format!(" ({})", r.manifest.description) },
                            r.lease.report()
                        ),
                        None => format!("  {name}: stopped{}", if *auto { "" } else { " (autostart off)" }),
                    })
                    .collect();
                format!("{} resources in {}\n{}", found.len(), self.dir.display(), lines.join("\n"))
            }
            "start" | "ensure" if !rest.is_empty() => {
                if self.running.contains_key(rest) && word == "start" {
                    return format!("{rest} is running (restart {rest} loads it again)");
                }
                self.start(rest)
            }
            "restart" if !rest.is_empty() => self.start(rest),
            "stop" if !rest.is_empty() => self.stop(rest),
            "downloads" => self.handle.streams().status(),
            "refresh" => {
                let found = self.found();
                format!("{} resources: {}", found.len(), found.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", "))
            }
            _ => match self.command(0, line) {
                Ok(()) => String::new(),
                Err(e) => e,
            },
        }
    }

    fn stop(&mut self, name: &str) -> String {
        match self.running.remove(name) {
            Some(r) => {
                names::release(name);
                self.handle.streams().remove(name);
                if name == VOICE_RESOURCE { self.handle.set_voice_policy(None); }
                // Not called from here on, not even by its own stopping.
                self.calls.withdraw(name);
                r.lease.seal();
                r.vm.fire("resource_stopping", &[]);
                // After its last callback, which may still set a limit.
                self.limits.borrow_mut().stopped(r.owner);
                // Nobody waits on a resource that is gone.
                self.joins.borrow_mut().stopped(name);
                r.db.stop();
                r.net.stop();
                if r.has_client {
                    self.handle.stop_resource(name);
                }
                self.refresh_commands();
                format!("{name} stopped")
            }
            None => format!("{name} is not running"),
        }
    }

    /// Loads resource `name` (again, if running).
    fn start(&mut self, name: &str) -> String {
        if !enabled(name, self.online) {
            return "online is optional: enable it in server.toml and use its exact lowercase name".into();
        }
        if !good_name(name) {
            return format!("`{name}` is no resource name (letters, digits, - and _)");
        }
        let dir = self.dir.join(name);
        self.last_owner += 1;
        let owner = self.last_owner;
        let loaded = (|| -> Result<Running, String> {
            let (manifest, fx) = match fivem::file(&dir) {
                Some(file) => fivem::load(&dir, file).map(|(m, fx)| (m, Some(fx)))?,
                None => {
                    let text = std::fs::read_to_string(dir.join("resource.toml")).map_err(|e| format!("resource.toml: {e}"))?;
                    (toml::from_str(&text).map_err(|e| format!("resource.toml: {e}"))?, None)
                }
            };
            let voice = manifest.voice_policy(name)?;
            if !manifest.models.is_empty() {
                let most = sixm_script::content::MAX_MODEL_RESOURCES;
                let others = self.running.iter().filter(|(n, r)| n.as_str() != name && !r.manifest.models.is_empty()).count();
                if others >= most {
                    return Err(format!("at most {most} running resources may have models: stop one first"));
                }
            }
            let store = self.handle.streams();
            let files = store.scan(name, &dir, manifest.stream, manifest.stream_required)?;
            let publication = store.preflight(name, files)?;
            // The client's files, checked before anything runs.
            let mut model_warnings = Vec::new();
            let (bundle, picks, large_models) = client_bundle_picked(name, &dir, &manifest, fx.as_ref(), &self.convars.public(), &mut model_warnings)?;
            for warning in model_warnings {
                self.say(format!("[{name}] warning: {warning}"));
            }
            let log = self.log.clone();
            let vm = Vm::new(name, Limits::SERVER, move |l| log(l))?;
            vm.join(&self.calls);
            let lease = self.world.load(name)?;
            let cars = Cars(self.handle.clone(), Arc::new(()));
            self.api(&vm, cars.1.clone(), owner)?;
            maps::bind(&vm, &manifest, &bundle.files)?;
            if fx.is_none(){ areas::bind(&vm, lease.0.clone(), self.handle.clone())?; }
            let db = self.db.bind(&vm)?;
            let net = self.net.bind(&vm)?;
            store_api(&vm, dir.join("store.json"))?;
            if name == "weapons" {
                vm.set("weapon_list", read(&dir, "weapons.txt")?)?;
            }
            if let Some(fx) = &fx {
                let (later, me) = (self.later.clone(), name.to_owned());
                vm.function("__fivem", "others", move |lua, (event, args): (String, Variadic<Value>)| {
                    later.borrow_mut().push(Later::Others(me.clone(), event, to_json(lua, args)?));
                    Ok(())
                })?;
                fivem::files_api(&vm, &dir, name, &self.calls)?;
                vm.fivem_kvp(dir.join("kvp.json"))?;
                let mut info = fx.said.info("server");
                info.convars = self.convars.all();
                vm.enable_fivem(&info)?;
                vm.load("mysql", include_str!("mysql.luau"))?;
                let mut sources = Vec::new();
                for path in &manifest.server_scripts {
                    let source = read_script(&dir, path, false)?;
                    vm.load_fivem(path, &source).map_err(|e| format!("{path}: {e}"))?;
                    sources.push(source);
                }
                for note in &fx.notes {
                    self.say(format!("[{name}] {note}"));
                }
                let missing = vm.fivem_missing(sources.iter().map(String::as_str));
                if !missing.is_empty() {
                    self.say(format!("[{name}] its server scripts use what sixm doesn't have: {}", missing.join(", ")));
                }
            } else {
                for path in &manifest.server_scripts {
                    vm.load(path, &read(&dir, path)?).map_err(|e| format!("{path}: {e}"))?;
                }
            }
            let has_client = manifest.ui_page.is_some() || !manifest.client_scripts.is_empty()
                || !manifest.maps.is_empty() || !manifest.models.is_empty();
            store.publish(publication)?;
            if name == VOICE_RESOURCE { self.handle.set_voice_policy(voice); }
            if has_client {
                let legacy = legacy_bundle(&bundle, &manifest, !picks.is_empty());
                let keyless = keyless_bundle(&bundle, &manifest);
                self.handle.start_resource_for_packs(bundle, legacy, keyless, large_models);
            }
            Ok(Running {
                db,
                net,
                lease,
                vm: std::rc::Rc::new(vm),
                manifest,
                has_client,
                picks,
                _cars: cars,
                owner,
            })
        })();
        match loaded {
            Ok(r) => {
                let again = self.running.contains_key(name);
                let had_client = self.running.get(name).is_some_and(|o| o.has_client);
                if let Some(old) = self.running.remove(name) {
                    self.calls.withdraw(name);
                    old.lease.seal();
                    old.vm.fire("resource_stopping", &[]);
                    // After its last callback, which may still set a limit.
                    self.limits.borrow_mut().stopped(old.owner);
                    old.db.stop();
                    old.net.stop();
                }
                if had_client && !r.has_client {
                    self.handle.stop_resource(name);
                }
                let what = format!(
                    "{name} {}{}: {} server, {} client scripts",
                    r.manifest.version,
                    if again { " restarted" } else { " started" },
                    r.manifest.server_scripts.len(),
                    r.manifest.client_scripts.len()
                );
                r.db.activate();
                names::commit(name, &r.picks);
                for (model, key) in names::given(name) {
                    self.say(format!("[{name}] model {model:?} is on donor {key:#018x}"));
                }
                self.running.insert(name.to_owned(), r);
                // Only now: a resource that failed to start was never callable.
                self.calls.publish(&self.running[name].vm);
                self.refresh_commands();
                let r = &self.running[name];
                // Players already in, for a resource that greets them.
                for e in r.vm.fire("resource_started", &[Json::from(name)]) {
                    (self.log)(format!("[{name}] error: {e}"));
                }
                what
            }
            Err(e) => {
                // What its scripts set before they failed goes with them.
                self.limits.borrow_mut().stopped(owner);
                format!("{name} not started: {e}")
            }
        }
    }

    fn refresh_commands(&self) {
        let mut all = Vec::new();
        for (rname, r) in &self.running {
            for c in r.vm.commands() {
                all.push((c, rname.clone()));
            }
        }
        *self.commands.borrow_mut() = all;
    }

    /// The server's functions for a resource's scripts.
    fn api(&self, vm: &Vm, instance: Arc<()>, owner: u64) -> Result<(), String> {
        doors::bind(vm, self.doors.clone(), self.handle.world().empty_world)?;
        {
            // The join number: `p.join` of `player_connecting`, or that table.
            fn join_of(v: &Value) -> mlua::Result<u32> {
                let n = match v {
                    Value::Table(t) => t.raw_get::<Value>("join")?,
                    other => other.clone(),
                };
                match n {
                    Value::Integer(n) => u32::try_from(n).ok(),
                    Value::Number(n) if n.fract() == 0.0 && (0.0..=u32::MAX as f64).contains(&n) => Some(n as u32),
                    _ => None,
                }
                .ok_or_else(|| mlua::Error::runtime("a joining player (from player_connecting) is needed"))
            }
            let (joins, me) = (self.joins.clone(), vm.name().to_owned());
            vm.function("connecting", "hold", move |_, p: Value| Ok(joins.borrow_mut().hold(join_of(&p)?, &me)))?;
            let (joins, me) = (self.joins.clone(), vm.name().to_owned());
            vm.function("connecting", "done", move |_, (p, why): (Value, Option<String>)| {
                Ok(joins.borrow_mut().done(join_of(&p)?, &me, why))
            })?;
        }
        if vm.name() == VOICE_RESOURCE {
            let h = self.handle.clone();
            vm.function("voice", "set_mode", move |_, (id, mode): (u32, u8)| {
                Ok(h.set_voice_mode(id, mode))
            })?;
            let h = self.handle.clone();
            vm.function(
                "voice",
                "join",
                move |_, (id, channel, how): (u32, u32, Option<String>)| {
                    // No word is "talk", as it was before there were words; one that is not a word joins no one.
                    let how = match how.as_deref() {
                        None => Some(VoiceHow::Talk),
                        Some(word) => VoiceHow::parse(word),
                    };
                    Ok(how.is_some_and(|how| h.join_voice_channel_as(id, channel, how)))
                },
            )?;
            let h = self.handle.clone();
            vm.function("voice", "leave", move |_, (id, channel): (u32, u32)| Ok(h.leave_voice_channel(id, channel)))?;
        }
        let h = self.handle.clone();
        vm.function("net", "emit", move |lua, (target, name, args): (i64, String, Variadic<Value>)| {
            if name == player_data::EVENT {
                return Err(mlua::Error::runtime(format!("net.emit: {} is the server's own (use player_data.set)", player_data::EVENT)));
            }
            let to = if target < 0 { Target::All } else { Target::Player(target as u32) };
            h.emit(to, &name, to_json(lua, args)?);
            Ok(())
        })?;
        let data = self.player_data.clone();
        vm.function("player_data", "set", move |lua, (id, key, value): (u32, String, Value)| {
            let value = to_json(lua, Variadic::from_iter([value]))?.pop().unwrap_or(Json::Null);
            if let Some(why) = player_data::bad_key(&key) {
                return Err(mlua::Error::runtime(format!("player_data.set: {why}")));
            }
            Ok(match data.borrow_mut().set(id, &key, value) {
                Ok(()) => (true, None),
                Err(why) if why == "no such player" => (false, Some(why)),
                Err(why) => return Err(mlua::Error::runtime(format!("player_data.set: {why}"))),
            })
        })?;
        let data = self.player_data.clone();
        vm.function("player_data", "get", move |lua, (id, key): (u32, String)| {
            match data.borrow().get(id, &key) {
                Some(v) => sixm_script::to_lua(lua, v),
                None => Ok(Value::Nil),
            }
        })?;
        let data = self.player_data.clone();
        vm.function("player_data", "private", move |_, (id, key, on): (u32, String, Option<bool>)| {
            if let Some(why) = player_data::bad_key(&key) {
                return Err(mlua::Error::runtime(format!("player_data.private: {why}")));
            }
            Ok(match data.borrow_mut().set_private(id, &key, on.unwrap_or(true)) {
                Ok(()) => (true, None),
                Err(why) if why == "no such player" => (false, Some(why)),
                Err(why) => return Err(mlua::Error::runtime(format!("player_data.private: {why}"))),
            })
        })?;
        let data = self.player_data.clone();
        vm.function("player_data", "is_private", move |_, (id, key): (u32, String)| Ok(data.borrow().is_private(id, &key)))?;
        let limits = self.limits.clone();
        vm.function("net", "limit", move |_, (name, count, ms): (Value, Value, Value)| {
            let fail = |why: &str| mlua::Error::runtime(format!("net.limit: {why}"));
            let Value::String(name) = name else { return Err(fail("the event's name is a string")) };
            let name = name.to_str().map_err(|_| fail("the event's name is UTF-8 text"))?.to_owned();
            if count.is_nil() {
                return Ok(limits.borrow_mut().clear(owner, &name));
            }
            let count = whole(&count).and_then(|n| u32::try_from(n).ok()).ok_or_else(|| fail("count is a whole number, or nil to take the limit away"))?;
            let ms = whole(&ms).ok_or_else(|| fail("ms is a whole number of milliseconds"))?;
            limits.borrow_mut().set(owner, &name, count, ms).map_err(|why| fail(&why))?;
            Ok(true)
        })?;
        let h = self.handle.clone();
        vm.function("", "players", move |lua, ()| {
            let list: Vec<Json> = h.players().iter().map(|p| {
                let mut j = player_json(p, h.player(p.id).and_then(|(_, pos)| pos), h.zone(p.id), h.fluxer(p.id), h.seat(p.id));
                with_weapon(&mut j, h.weapon(p.id));
                with_motion(&mut j, h.motion(p.id));
                with_ping(&mut j, h.ping(p.id));
                with_online(&mut j, h.online(p.id));
                j
            }).collect();
            sixm_script::to_lua(lua, &Json::Array(list))
        })?;
        if vm.name() == "moderation" {
            let (h, admins, session) = (self.handle.clone(), self.admins.clone(), self.session.clone());
            let moves = std::rc::Rc::new(std::cell::RefCell::new(larp_net::server::Moves::default()));
            let (step, step_handle, step_admins) = (moves.clone(), h.clone(), admins.clone());
            let (refuse, refuse_handle) = (moves.clone(), h.clone());
            // A game's refusal of the move it was asked for (its own words).
            vm.function("", "move_refused", move |_, (src, reason): (u32, String)| {
                refuse.borrow_mut().refused(&refuse_handle, src, &reason);
                Ok(())
            })?;
            vm.function("", "step_move_group", move |_, enabled: bool| {
                let roles = step_admins.read().unwrap_or_else(|e| e.into_inner());
                Ok(step.borrow_mut().step_group(&step_handle, &roles, enabled))
            })?;
            vm.function("", "moderate", move |_, (src, action, id, reason, selected): (u32, String, u32, String, Option<String>)| {
                let roles = admins.read().unwrap_or_else(|e| e.into_inner());
                let Some(context) = session.get() else { return Ok("Run this command directly.".to_owned()) };
                if (src == 0) != context.0.is_none() { return Ok("Admin access required.".to_owned()) }
                if action == "tp_group" {
                    return Ok(moves.borrow_mut().start_group(&h, &roles, context, src, id, reason == "force"));
                }
                if matches!(action.as_str(), "goto" | "bring" | "acceptbring" | "tp") {
                    return Ok(moves.borrow_mut().run(&h, &roles, context, src, &action, id, &reason));
                }
                Ok(h.moderate(src, context, &roles, &action, id, &reason, selected.as_deref()))
            })?;
        }
        let h = self.handle.clone();
        vm.function("", "player", move |lua, id: u32| match h.player(id) {
            Some((p, pos)) => {
                let mut j = player_json(&p, pos, h.zone(id), h.fluxer(id), h.seat(id));
                with_weapon(&mut j, h.weapon(id));
                with_motion(&mut j, h.motion(id));
                with_ping(&mut j, h.ping(id));
                with_online(&mut j, h.online(id));
                sixm_script::to_lua(lua, &j)
            }
            None => Ok(Value::Nil),
        })?;
        let h = self.handle.clone();
        vm.function("", "notice", move |_, (id, text): (u32, String)| {
            h.notice(id, &text);
            Ok(())
        })?;
        let h = self.handle.clone();
        vm.function("", "kick", move |_, (id, reason): (u32, Option<String>)| Ok(h.kick(id, reason.as_deref().unwrap_or("kicked"))))?;
        let h = self.handle.clone();
        // The model is a string: a Lua number can't hold 64 bits.
        let fleet = instance.clone();
        // The same token holds the start zone this resource chose, if it did.
        let holder = instance.clone();
        // And the server's radio station it put on the air: it goes off when
        // this resource stops.
        {
            let (sh, station_holder) = (self.handle.clone(), instance.clone());
            vm.function("station", "set", move |_, (name, url, volume): (String, String, Option<f64>)| {
                Ok(match crate::station::Config::new(&name, &url, volume) {
                    Ok(config) => {
                        crate::station::set(&sh, &station_holder, config);
                        (true, None)
                    }
                    Err(why) => (false, Some(why)),
                })
            })?;
            let (sh, station_holder) = (self.handle.clone(), instance.clone());
            vm.function("station", "clear", move |_, ()| Ok(crate::station::clear(&sh, &station_holder)))?;
            vm.function("station", "get", move |lua, ()| match crate::station::get() {
                Some((c, status)) => sixm_script::to_lua(lua, &serde_json::json!({
                    "name": c.name, "url": c.url, "volume": c.volume,
                    "state": status.state, "error": status.error, "listeners": status.listeners,
                })),
                None => Ok(Value::Nil),
            })?;
        }
        // And any god mode anticheat exemptions held by this resource.
        let anticheat_holder = instance.clone();
        vm.function("", "spawn_car", move |_, (id, model, options): (u32, String, Value)| {
            let (mut handoff, mut place, mut version) = (false, None, Some(0));
            if let Value::Table(t) = &options {
                handoff = matches!(t.raw_get::<Value>("handoff")?, Value::Boolean(true));
                // `at = {x, y, z}` and `heading` (degrees): a held car there.
                if let Value::Table(at) = t.raw_get::<Value>("at")? {
                    let pos: [f32; 3] = [at.raw_get(1)?, at.raw_get(2)?, at.raw_get(3)?];
                    let heading: Option<f32> = t.raw_get("heading")?;
                    place = Some((pos, heading.unwrap_or(0.)));
                }
                // One of the model's presets: its police version, say. Only a
                // held car carries looks, so without `handoff` it is refused.
                if let Some(hex) = t.raw_get::<Option<String>>("version")? {
                    if !handoff {
                        return Err(mlua::Error::runtime("spawn_car: version needs handoff=true"));
                    }
                    version = u32::from_str_radix(&hex, 16).ok();
                }
            }
            let Some(version) = version else { return Ok(None) };
            Ok(u64::from_str_radix(&model, 16).ok().and_then(|model| {
                if handoff { h.spawn_held_car_at(&fleet, id, model, place, version) } else { h.spawn_car(id, model, 5.0) }
            }))
        })?;
        let h = self.handle.clone();
        vm.function("", "remove_held_car", move |_, id: u32| {
            Ok(h.remove_held_car(&instance, id))
        })?;
        let h = self.handle.clone();
        vm.function("", "remove_object", move |_, object: u32| Ok(h.remove_object(object)))?;
        let h = self.handle.clone();
        vm.function("", "set_car_looks", move |lua, (object, looks): (u32, Value)| {
            let set = lua
                .from_value::<CarLooks>(looks)
                .map_err(|_| "give {kit, parts = {{slot, item}, ...}, dirt}, hashes as hex strings")
                .and_then(CarLooks::checked);
            Ok(match set.and_then(|set| h.set_car_looks(object, set)) {
                Ok(_) => (true, None),
                Err(why) => (false, Some(why)),
            })
        })?;
        let h = self.handle.clone();
        vm.function("", "car_looks", move |lua, object: u32| {
            match h.car_looks(object) {
                Some(looks) => sixm_script::to_lua(lua, &car_looks_json(&looks)),
                None => Ok(Value::Nil),
            }
        })?;
        let h = self.handle.clone();
        vm.function("", "car_model", move |_, object: u32| Ok(h.car_model(object).map(|m| format!("{m:016x}"))))?;
        let h = self.handle.clone();
        vm.function("", "objects", move |lua, ()| {
            let list: Vec<Json> = h.objects().iter().map(object_json).collect();
            sixm_script::to_lua(lua, &Json::Array(list))
        })?;
        let h = self.handle.clone();
        vm.function("", "object", move |lua, id: u32| match h.object(id) {
            Some(o) => sixm_script::to_lua(lua, &object_json(&o)),
            None => Ok(Value::Nil),
        })?;
        let h = self.handle.clone();
        vm.function("", "set_zone", move |_, (id, zone): (u32, u32)| Ok(h.set_zone(id, zone)))?;
        let h = self.handle.clone();
        vm.function("", "set_join_zone", move |_, (zone, own): (u32, Option<bool>)| Ok(h.set_join_zone(&holder, zone, own.unwrap_or(false))))?;
        let h = self.handle.clone();
        vm.function("", "set_zone_ambient", move |_, (zone, on): (u32, bool)| { h.set_zone_ambient(zone, on); Ok(()) })?;
        let h = self.handle.clone();
        vm.function(
            "",
            "set_zone_wanted",
            move |_, (zone, on): (u32, Option<bool>)| {
                h.set_zone_wanted(zone, on);
                Ok(())
            },
        )?;
        let (h, admins) = (self.handle.clone(), self.admins.clone());
        vm.function("", "is_admin", move |_, id: u32| Ok(id == 0 || h.who(id, None).is_some_and(|(key, account)| admin_key(&admins, &key, account.as_ref()))))?;
        let h = self.handle.clone();
        vm.function("anticheat", "exempt", move |_, (id, on): (u32, bool)| {
            Ok(h.set_anticheat_exempt(&anticheat_holder, id, on))
        })?;
        let h = self.handle.clone();
        vm.function("anticheat", "note_heal", move |_, id: u32| {
            Ok(h.note_anticheat_heal(id))
        })?;
        // Which families of the F9 console's tools player `id` may use (`[console]`).
        let (h, admins) = (self.handle.clone(), self.admins.clone());
        vm.function("", "console_access", move |lua, id: u32| {
            let Some((key, account)) = h.who(id, None) else { return Ok(Value::Nil) };
            let bits = h.console().bits(admin_key(&admins, &key, account.as_ref()));
            sixm_script::to_lua(lua, &larp_net::proto::ConsoleAccess::table(bits))
        })?;
        // The chat resource's admin tags, as `[admin_tag]` sets them.
        if vm.name() == "chat" {
            let tag = serde_json::to_value(&self.admin_tag).map_err(|e| e.to_string())?;
            vm.function("chat", "admin_tag", move |lua, ()| {
                sixm_script::to_lua(lua, &tag)
            })?;
        }
        let h = self.handle.clone();
        vm.function("world", "get", move |lua, ()| {
            let w = h.world();
            let weather = crate::weather::name_of(w.weather).map_or_else(|| format!("0x{:08x}", w.weather), str::to_owned);
            sixm_script::to_lua(lua, &serde_json::json!({
                "hour": w.hour, "minute": w.minute, "minute_ms": w.ms_per_minute,
                "weather": weather, "cycle": crate::weather::cycling(),
                "traffic": w.traffic.map_or(1.0, |v| v.value()),
                "people": w.people.map_or(1.0, |v| v.value()),
                "nameplates": w.nameplates != Some(false),
                "wanted": w.effective_wanted(),
                "wanted_ai": w.effective_wanted(),
                "max_wanted": w.max_wanted.unwrap_or(larp_net::MAX_WANTED_LEVEL).min(larp_net::MAX_WANTED_LEVEL),
                "cops": w.cops != Some(false),
            }))
        })?;
        // The setters answer true, or false and why.
        let h = self.handle.clone();
        vm.function("world", "set_traffic", move |_, value: f64| Ok(set_density(&h, value, |w, v| w.traffic = Some(v))))?;
        let h = self.handle.clone();
        vm.function("world", "set_people", move |_, value: f64| Ok(set_density(&h, value, |w, v| w.people = Some(v))))?;
        // Nothing is sent when it is already so, so a script may call it every tick.
        let h = self.handle.clone();
        vm.function("world", "set_nameplates", move |_, on: bool| {
            h.set_world(|w| w.nameplates = Some(on));
            Ok(true)
        })?;
        let h = self.handle.clone();
        vm.function("world", "set_cops", move |_, on: bool| {
            h.set_world(|w| w.cops = Some(on));
            Ok(true)
        })?;
        let h = self.handle.clone();
        vm.function("world", "set_time", move |_, time: String| {
            // Tried on a copy first: a refused time is not sent to everyone.
            if let Err(e) = crate::set_time(&mut h.world(), &time) {
                return Ok((false, Some(e)));
            }
            h.set_world(|w| { let _ = crate::set_time(w, &time); });
            Ok((true, None))
        })?;
        let h = self.handle.clone();
        vm.function("world", "set_minute_ms", move |_, ms: f64| {
            let ok = ms == 0.0 || (ms.fract() == 0.0 && (100.0..=3_600_000.0).contains(&ms));
            if ok {
                h.set_world(|w| w.ms_per_minute = ms as u32);
            }
            Ok((ok, (!ok).then_some("give 0 to stop the clock, or a whole number from 100 to 3600000")))
        })?;
        let h = self.handle.clone();
        vm.function("world", "set_weather", move |_, (name, instant): (String, Option<bool>)| {
            Ok(match crate::weather::choose(&h, &name, instant.unwrap_or(false)) {
                Ok(queued) => (true, queued.then(|| "queued".to_owned())),
                Err(e) => (false, Some(e)),
            })
        })?;
        let h = self.handle.clone();
        vm.function("world", "set_wanted_ai", move |_, on: bool| {
            h.set_world(|w| {
                w.wanted = Some(on);
                if on && w.max_wanted.is_none() {
                    w.max_wanted = Some(larp_net::MAX_WANTED_LEVEL);
                }
            });
            Ok(true)
        })?;
        let h = self.handle.clone();
        vm.function("world", "set_max_wanted", move |_, level: Value| {
            let Some(n) = parse_wanted_level(&level) else {
                return Ok((false, Some("expected a whole number from 0 to 6")));
            };
            h.set_world(|w| w.max_wanted = Some(n));
            Ok((true, None))
        })?;
        let h = self.handle.clone();
        vm.function("wanted", "get", move |_, id: u32| Ok(h.wanted_level(id)))?;
        let h = self.handle.clone();
        vm.function("wanted", "set", move |_, (id, level): (u32, Value)| {
            let Some(n) = parse_wanted_level(&level) else {
                return Err(mlua::Error::runtime(format!(
                    "wanted level must be between 0 and {}",
                    larp_net::MAX_WANTED_LEVEL,
                )));
            };
            Ok(h.set_wanted(id, n))
        })?;
        let h = self.handle.clone();
        vm.function("wanted", "clear", move |_, id: u32| Ok(h.clear_wanted(id)))?;
        let commands = self.commands.clone();
        vm.function("", "commands", move |lua: &Lua, ()| {
            let list: Vec<Json> = commands
                .borrow()
                .iter()
                .map(|(c, resource)| {
                    serde_json::json!({"name": c.name, "help": c.help, "restricted": c.restricted, "resource": resource,
                        "usage": c.usage, "details": c.details, "complete": c.complete})
                })
                .collect();
            sixm_script::to_lua(lua, &Json::Array(list))
        })?;
        let later = self.later.clone();
        vm.function("", "execute", move |_, line: String| {
            later.borrow_mut().push(Later::Execute(line));
            Ok(())
        })?;
        let later = self.later.clone();
        vm.function("", "emit", move |lua, (name, args): (String, Variadic<Value>)| {
            later.borrow_mut().push(Later::Local(name, to_json(lua, args)?));
            Ok(())
        })?;
        let later = self.later.clone();
        vm.function("", "give_weapon", move |_, (id, name): (u32, String)| {
            if id != 0 && !name.is_empty() && name.len() <= 40 {
                later.borrow_mut().push(Later::Local("weapons:script".into(), vec![Json::from(id), Json::from(name)]));
            }
            Ok(())
        })?;
        // The weapons resource checks the rest and reports on `weapons:taken`.
        let later = self.later.clone();
        vm.function("", "take_weapon", move |_, (id, hash): (u32, String)| {
            if id != 0 && !hash.is_empty() && hash.len() <= 40 {
                later.borrow_mut().push(Later::Local("weapons:take".into(), vec![Json::from(id), Json::from(hash)]));
            }
            Ok(())
        })?;
        vm.set("SERVER", true)?;
        Ok(())
    }
}

/// What a script gives `set_car_looks`. Hashes are hex strings, as a script's
/// number cannot hold every one; `dirt` runs from 0 (clean) to 1, and the
/// stored dirt stays when it is left out. The kit is needed: a game fits
/// nothing for a kit that is not the model's own.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct CarLooks {
    kit: Option<String>,
    parts: Vec<(String, String)>,
    dirt: Option<f64>,
}

impl CarLooks {
    fn checked(self) -> Result<larp_net::proto::VehicleLooks, &'static str> {
        let hash = |text: &str| {
            let digits = text.strip_prefix("0x").unwrap_or(text);
            if digits.is_empty() || digits.len() > 8 {
                return None;
            }
            u32::from_str_radix(digits, 16).ok()
        };
        let Some(kit) = self.kit.as_deref().map(hash) else {
            return Err("a kit is needed");
        };
        let Some(kit) = kit else {
            return Err("a hash is not up to 8 hex digits");
        };
        if self.parts.len() > larp_net::MAX_VEHICLE_LOOKS_PARTS {
            return Err("too many parts");
        }
        let mut parts = Vec::with_capacity(self.parts.len());
        for (slot, item) in &self.parts {
            let (Some(slot), Some(item)) = (hash(slot), hash(item)) else {
                return Err("a hash is not up to 8 hex digits");
            };
            parts.push((slot, item));
        }
        let dirt = match self.dirt {
            Some(d) if (0.0..=1.0).contains(&d) => Some((d * 255.0).round() as u8),
            Some(_) => return Err("dirt is a number from 0 to 1"),
            None => None,
        };
        Ok(larp_net::proto::VehicleLooks {
            kit,
            parts,
            dirt_level: dirt,
            ..Default::default()
        })
    }
}

/// The looks `car_looks` hands a script, in the shape `set_car_looks` takes.
/// A Lua number that is a whole number from 0.
fn whole(v: &Value) -> Option<u64> {
    match *v {
        Value::Integer(n) => u64::try_from(n).ok(),
        Value::Number(n) if n.fract() == 0.0 && (0.0..=u64::MAX as f64).contains(&n) => Some(n as u64),
        _ => None,
    }
}

fn car_looks_json(looks: &larp_net::proto::VehicleLooks) -> Json {
    let hex = |v: u32| Json::from(format!("{v:x}"));
    let mut out = serde_json::json!({
        "kit": hex(looks.kit),
        "parts": looks.parts.iter().map(|&(slot, item)| Json::from(vec![hex(slot), hex(item)])).collect::<Vec<_>>(),
    });
    if let Some(dirt) = looks.dirt_level {
        out["dirt"] = Json::from(f64::from(dirt) / 255.0);
    }
    out
}

/// `world.set_traffic` and `world.set_people`: true, or false and why.
fn set_density(
    handle: &Handle,
    value: f64,
    set: fn(&mut larp_net::World, larp_net::proto::Density),
) -> (bool, Option<&'static str>) {
    let Ok(value) = larp_net::proto::Density::try_from(value) else {
        return (false, Some("give a number from 0 to 1"));
    };
    handle.set_world(|w| set(w, value));
    (true, None)
}

/// Parses a Luau value as a whole wanted level from `0` to [`larp_net::MAX_WANTED_LEVEL`].
fn parse_wanted_level(value: &Value) -> Option<u8> {
    let n = match *value {
        Value::Integer(i) => i as f64,
        Value::Number(x) if x.is_finite() => x,
        _ => return None,
    };
    (n.fract() == 0.0 && (0.0..=f64::from(larp_net::MAX_WANTED_LEVEL)).contains(&n))
        .then_some(n as u8)
}

fn store_bytes(all: &serde_json::Map<String, Json>) -> mlua::Result<Vec<u8>> {
    const MOST: usize = 4 * 1024 * 1024;
    let text = serde_json::to_vec(all).map_err(|e| mlua::Error::runtime(e.to_string()))?;
    if text.len() > MOST {
        return Err(mlua::Error::runtime("the store is full"));
    }
    Ok(text)
}

/// What a resource keeps between runs: `store.get(key)` and
/// `store.set(key, value)` (nil removes), in `store.json` in its folder.
fn store_api(vm: &Vm, file: std::path::PathBuf) -> Result<(), String> {
    let all: serde_json::Map<String, Json> = match crate::store::read(&file) {
        // A file that can't be read is not written over.
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("store.json: {e}"))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
        Err(e) => return Err(format!("store.json: {e}")),
    };
    let all = std::rc::Rc::new(std::cell::RefCell::new(all));
    let read = all.clone();
    vm.function("store", "get", move |lua, key: String| match read.borrow().get(&key) {
        Some(v) => sixm_script::to_lua(lua, v),
        None => Ok(Value::Nil),
    })?;
    let set = move |lua: &Lua, (key, value): (String, Variadic<Value>)| {
        let value = to_json(lua, value)?
            .into_iter()
            .next()
            .unwrap_or(Json::Null);
        let mut all = all.borrow_mut();
        let before = if value.is_null() {
            all.remove(&key)
        } else {
            all.insert(key.clone(), value)
        };
        // A rejected edit must not appear in reads or in the next save.
        let text = store_bytes(&all).inspect_err(|_| {
            if let Some(old) = before {
                all.insert(key, old);
            } else {
                all.remove(&key);
            }
        })?;
        // An error here is from an earlier write. This one is already queued.
        crate::store::write(&file, text).map_err(|e| mlua::Error::runtime(format!("store.json: {e}")))
    };
    vm.function("store", "set", set)
}

/// A shared object for `objects()`. The model is text: a Lua number can't
/// hold 64 bits.
fn object_json(o: &larp_net::server::ObjectView) -> Json {
    let [x, y, z] = o.pos;
    let mut j = serde_json::json!({
        "id": o.id, "owner": o.owner, "zone": o.zone,
        "kind": if o.kind == larp_net::ObjectKind::Ped { "ped" } else { "vehicle" },
        "model": format!("{:016x}", o.model),
        "pos": {"x": x, "y": y, "z": z},
        "ambient": o.ambient, "parked": o.parked, "driving": o.driving, "riders": o.riders,
    });
    if let Some(quiet) = o.quiet {
        j["quiet"] = serde_json::json!(quiet);
    }
    j
}

/// A player as scripts see them. `car`, when known: the shared car they are
/// in and whether they drive it, or false for none.
fn player_json(p: &PlayerInfo, pos: Option<[f32; 3]>, zone: Option<u32>, fluxer: Option<larp_net::fluxer::Account>, car: Option<Option<(u32, bool)>>) -> Json {
    let mut j = serde_json::json!({"id": p.id, "name": p.name, "key": p.key, "zone": zone.unwrap_or(0)});
    // Signed in with Fluxer: who on Fluxer (ids are text: too long for a number).
    if let Some(a) = fluxer {
        j["fluxer"] = serde_json::json!({"id": a.id, "username": a.username, "name": a.shown()});
    }
    if let Some([x, y, z]) = pos {
        j["pos"] = serde_json::json!({"x": x, "y": y, "z": z});
    }
    match car {
        Some(Some((object, driver))) => j["car"] = serde_json::json!({"object": object, "driver": driver}),
        Some(None) => j["car"] = Json::Bool(false),
        None => {}
    }
    j
}

/// `ping`: the round trip to the player in whole milliseconds, as their
/// connection last measured it. Only `player` and `players` carry it.
fn with_ping(player: &mut Json, ping: Option<u32>) {
    if let Some(p) = ping {
        player["ping"] = Json::from(p);
    }
}

/// `online`: whole seconds since the player was let in. Only `player` and
/// `players` carry it.
fn with_online(player: &mut Json, online: Option<std::time::Duration>) {
    if let Some(d) = online {
        player["online"] = Json::from(d.as_secs());
    }
}

/// `heading` (degrees, 0 to 360) and `velocity` `{x, y, z}` (m/s): which way
/// the player faces and how fast they move, their vehicle's in one, as their
/// last state said. Absent before any. Only `player` and `players` carry them.
fn with_motion(player: &mut Json, motion: Option<(f32, [f32; 3])>) {
    if let Some((heading, [x, y, z])) = motion {
        if heading.is_finite() {
            player["heading"] = Json::from(f64::from(heading.rem_euclid(360.0)));
        }
        if x.is_finite() && y.is_finite() && z.is_finite() {
            player["velocity"] = serde_json::json!({"x": x, "y": y, "z": z});
        }
    }
}

/// `weapon`: the hash of what the player's last state said they hold, as hex
/// like the weapons resource's names. Their game's claim; absent when none is
/// known. Only `player` and `players` carry it, as with `car`.
fn with_weapon(player: &mut Json, weapon: Option<u64>) {
    if let Some(w) = weapon {
        player["weapon"] = Json::String(format!("{w:08x}"));
    }
}

/// Every entry once, from the one after `after` (which need not be there
/// any more) round to it.
/// The resources' thread looks around this often when nothing wakes it.
const TICK: Duration = Duration::from_millis(20);

/// Set while the resources' thread knows that something is ready for a
/// script and has not looked yet. However many answers come meanwhile,
/// one message wakes it.
#[derive(Clone, Default)]
struct Woken(Arc<AtomicBool>);

impl Woken {
    fn waker(&self, tx: &mpsc::Sender<In>) -> impl Fn() + Send + Sync + use<> {
        let (woken, tx) = (self.0.clone(), tx.clone());
        move || {
            if !woken.swap(true, Ordering::AcqRel) {
                let _ = tx.send(In::Wake);
            }
        }
    }
}

/// The time one kind of callback (the database's answers, or the
/// network's) may take of the resources' thread. Only time limits them: as
/// many run as fit. They may take [`Turn::MOST`] at once, and it comes back
/// at one part in [`Turn::ONE_IN`] of the time that passes: 2 ms in every
/// 20 ms. A pass of the thread that was made for them counts as theirs
/// too, all of it, so answers that come one by one and wake the thread
/// each time cannot make it spin: past a tenth of its time they are taken
/// together. Players' events, timers and what goes to the games keep the
/// rest.
struct Turn {
    left: Duration,
    /// When `left` was last counted up.
    at: Instant,
    /// Callbacks wait for more time.
    more: bool,
    /// This pass is theirs: something was ready, or was waiting.
    theirs: bool,
    woken: Woken,
}

impl Turn {
    const MOST: Duration = Duration::from_millis(2);
    /// Less than this is not worth a turn.
    const LEAST: Duration = Duration::from_micros(250);
    const ONE_IN: u32 = 10;

    fn new(woken: Woken) -> Turn {
        Turn { left: Turn::MOST, at: Instant::now(), more: false, theirs: false, woken }
    }

    /// The time the callbacks may take now, if it is worth a turn.
    fn time(&mut self) -> Option<Duration> {
        let now = Instant::now();
        self.left = (self.left + (now - self.at) / Turn::ONE_IN).min(Turn::MOST);
        self.at = now;
        if self.left < Turn::LEAST {
            // `woken` stays as it is: once set, nothing wakes the thread
            // for this kind until it has time again.
            self.more |= self.woken.0.load(Ordering::Acquire);
            return None;
        }
        // From here on, what gets ready wakes the thread again.
        self.theirs = self.woken.0.swap(false, Ordering::AcqRel) || self.more;
        Some(self.left)
    }

    /// They took `time`; `more` if that ended it and some may still wait.
    fn took(&mut self, time: Duration, more: bool) {
        self.left = self.left.saturating_sub(time);
        self.more = more;
    }

    /// The rest of the pass took `time`.
    fn passed(&mut self, time: Duration) {
        if std::mem::take(&mut self.theirs) {
            self.left = self.left.saturating_sub(time);
        }
    }

    /// How long until callbacks that wait have time again; a tick if none
    /// waits.
    fn wait(&self) -> Duration {
        if self.more {
            Turn::LEAST.saturating_sub(self.left) * Turn::ONE_IN
        } else {
            TICK
        }
    }
}

fn round<'a, V>(
    running: &'a BTreeMap<String, V>,
    after: Option<&str>,
) -> impl Iterator<Item = (&'a String, &'a V)> + use<'a, V> {
    use std::ops::Bound::{Excluded, Included, Unbounded};
    let (later, earlier) = match after {
        Some(a) => (
            running.range::<str, _>((Excluded(a), Unbounded)),
            running.range::<str, _>((Unbounded, Included(a))),
        ),
        None => (
            running.range::<str, _>((Unbounded, Unbounded)),
            running.range::<str, _>((Unbounded, Excluded(""))),
        ),
    };
    later.chain(earlier)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod store_tests;

#[cfg(test)]
pub(crate) fn database_fixture(dir: &Path) -> Result<Vec<String>, String> {
    let (manifest, fx) = fivem::load(dir, "fxmanifest.lua")?;
    assert!(fx.notes.is_empty(), "{:?}", fx.notes);
    Ok(manifest.server_scripts)
}

#[cfg(test)]
mod wanted_tests {
    use super::*;
    use larp_net::server::{ServerOptions, start};
    use larp_net::{Client, Identity};

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn temp_resource(tag: &str, script: &str) -> TempDir {
        let root = std::env::temp_dir().join(format!("sixm-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("resources").join("police");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("resource.toml"),
            "server_scripts = [\"server.luau\"]\n",
        )
        .unwrap();
        std::fs::write(dir.join("server.luau"), script).unwrap();
        TempDir(root)
    }

    /// A resource that asks twenty times, each time from the callback of
    /// the answer before, and says how long all of it took.
    fn chain(tag: &str, ask: &str) -> f64 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let script = format!(
            "local PORT, n, t0 = {port}, 0, now()
            local function step()
                n = n + 1
                if n > 20 then print('CHAIN:' .. (now() - t0)) return end
                {ask}
            end
            step()"
        );
        let root = temp_resource(tag, &script);
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut asked = [0; 1024];
                let _ = stream.read(&mut asked);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
            }
        });
        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            max_players: 8,
            ..Default::default()
        };
        let server = rt.block_on(start(options, |_| {})).unwrap();
        let logs = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let log_sink = logs.clone();
        let dir = root.0.join("resources");
        let net = crate::network::Settings {
            allow: vec![format!("127.0.0.1:{port}")],
            local_per_second: 1000,
            ..Default::default()
        };
        let resources = Resources::configured(
            crate::database::Engine::new(dir.join("../data"), Default::default()),
            crate::network::Engine::new(Some(net)).unwrap(),
            &server,
            dir,
            Admins::default(),
            Default::default(),
            false,
            move |line| log_sink.lock().unwrap().push(line),
        );
        let until = Instant::now() + Duration::from_secs(10);
        let took = loop {
            let said = logs.lock().unwrap().iter().find_map(|l| {
                l.split_once("CHAIN:").map(|(_, t)| t.trim().parse::<f64>().unwrap())
            });
            if let Some(took) = said {
                break took;
            }
            assert!(Instant::now() < until, "{:?}", logs.lock().unwrap());
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(resources.settle(Duration::from_secs(2)));
        drop((resources, server));
        took
    }

    #[test]
    fn callbacks_get_a_tenth_of_the_time_and_a_flood_wakes_the_thread_once() {
        let (tx, rx) = mpsc::channel();
        let woken = Woken::default();
        let wake = woken.waker(&tx);
        let flood = || (0..1000).for_each(|_| wake());
        let mut turn = Turn::new(woken);
        // However many are ready, one message wakes the thread.
        flood();
        assert_eq!(rx.try_iter().count(), 1);
        assert_eq!(turn.wait(), TICK);
        // It looks, with all its time. The callbacks take little, but the
        // pass was made for them: the rest of it is theirs too.
        let time = turn.time().unwrap();
        assert!(time > Turn::MOST - Turn::LEAST && time <= Turn::MOST, "{time:?}");
        turn.took(Duration::from_micros(100), false);
        turn.passed(Duration::from_micros(400));
        let left = turn.left;
        assert!(left <= Turn::MOST - Duration::from_micros(500), "{left:?}");
        // A pass for something else is not: a player's event, a tick.
        assert!(turn.time().is_some());
        turn.took(Duration::ZERO, false);
        turn.passed(Duration::from_micros(400));
        assert!(turn.left >= left, "{:?}", turn.left);
        // They use their time up.
        let time = turn.time().unwrap();
        turn.took(time, true);
        // What gets ready now wakes the thread again, once. It has no time
        // for it:
        flood();
        assert_eq!(rx.try_iter().count(), 1);
        assert!(turn.time().is_none());
        // so nothing wakes it for more until it had some: it sleeps, and for
        // no longer than it takes to earn the least worth a turn.
        flood();
        assert_eq!(rx.try_iter().count(), 0);
        let wait = turn.wait();
        assert!(!wait.is_zero() && wait <= Turn::LEAST * Turn::ONE_IN, "{wait:?}");
        std::thread::sleep(wait);
        let time = turn.time().unwrap();
        assert!(time >= Turn::LEAST && time < Turn::MOST, "{time:?}");
        flood();
        assert_eq!(rx.try_iter().count(), 1);
        // Nothing left to run: back to the tick.
        turn.took(Duration::ZERO, false);
        assert_eq!(turn.wait(), TICK);
    }

    // Without being woken, each answer waits for the next tick: twenty of
    // them take 0.4 s.
    #[test]
    fn a_reply_wakes_the_thread_for_its_callback() {
        let took = chain(
            "wake-http",
            "http.request('http://127.0.0.1:' .. PORT .. '/', step)",
        );
        assert!(took < 0.3, "twenty requests, one after another: {took} s");
    }

    #[test]
    fn a_database_answer_wakes_the_thread_for_its_callback() {
        let took = chain("wake-db", "db.scalar('SELECT 1', step)");
        assert!(took < 0.3, "twenty queries, one after another: {took} s");
    }

    #[test]
    fn wanted_script_apis_control_world_zones_and_players() {
        let script = r#"
register_command("check_world", function()
    local w = world.get()
    assert(w.wanted == true and w.wanted_ai == true, "default wanted")
    assert(w.max_wanted == 6, "default max_wanted")

    assert(world.set_wanted_ai(false) == true)
    w = world.get()
    assert(w.wanted == false and w.wanted_ai == false, "disabled wanted")
    assert(w.max_wanted == 6, "default max_wanted preserved")

    assert(world.set_wanted_ai(true) == true)
    w = world.get()
    assert(w.wanted == true and w.wanted_ai == true, "re-enabled wanted")
    assert(w.max_wanted == 6, "default max_wanted preserved")

    local ok, err = world.set_max_wanted(3)
    assert(ok == true and err == nil, "set_max_wanted(3)")
    assert(world.get().max_wanted == 3, "updated max_wanted")

    ok, err = world.set_max_wanted(0)
    assert(ok == true and err == nil, "set_max_wanted(0)")
    assert(world.get().max_wanted == 0)

    ok, err = world.set_max_wanted(6)
    assert(ok == true and err == nil, "set_max_wanted(6)")
    assert(world.get().max_wanted == 6)

    for _, bad in ipairs({ -1, 7, 2.5, 0/0, math.huge, "3", true }) do
        ok, err = world.set_max_wanted(bad)
        assert(ok == false and err == "expected a whole number from 0 to 6", "reject " .. tostring(bad))
    end
    ok, err = world.set_max_wanted(nil)
    assert(ok == false and err == "expected a whole number from 0 to 6", "reject nil")
    assert(world.get().max_wanted == 6, "invalid calls keep max_wanted")

    assert(world.set_max_wanted(4) == true)
    assert(world.set_wanted_ai(false) == true)
    w = world.get()
    assert(w.wanted_ai == false and w.max_wanted == 4, "disabling keeps max_wanted")
    assert(world.set_wanted_ai(true) == true)
    assert(world.get().max_wanted == 4, "re-enabling keeps explicit max_wanted")
    assert(world.set_max_wanted(6) == true)
end)

register_command("check_zone", function(_, args)
    local zone = tonumber(args[1])
    local mode = args[2]
    if mode == "on" then
        set_zone_wanted(zone, true)
    elseif mode == "off" then
        set_zone_wanted(zone, false)
    else
        set_zone_wanted(zone, nil)
    end
end)

register_command("check_player", function(_, args)
    local id = tonumber(args[1])
    assert(wanted.get(99999) == nil, "absent player get")
    assert(wanted.set(99999, 2) == false, "absent player set")
    assert(wanted.clear(99999) == false, "absent player clear")

    assert(wanted.get(id) == 0, "initial wanted level")
    assert(wanted.set(id, 6) == true, "set wanted level")
    assert(wanted.get(id) == 0, "waits for client report without optimistic drift")
    assert(wanted.clear(id) == true, "clear wanted level")
    assert(wanted.get(id) == 0, "cleared wanted level")

    for _, bad in ipairs({ -1, 7, 2.5 }) do
        local ok, err = pcall(wanted.set, id, bad)
        assert(
            ok == false and string.find(tostring(err), "wanted level must be between 0 and 6", 1, true),
            "reject " .. tostring(bad)
        )
    end
end)
"#;
        let root = temp_resource("wanted-api", script);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            max_players: 8,
            ..Default::default()
        };
        let server = rt.block_on(start(options, |_| {})).unwrap();
        let logs = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let log_sink = logs.clone();
        let resources = Resources::start(
            &server,
            root.0.join("resources"),
            Admins::default(),
            move |line| log_sink.lock().unwrap().push(line),
        );
        assert!(resources.console("resources").contains("police"));

        let out = resources.console("check_world");
        assert_eq!(out, "", "logs: {:?}", logs.lock().unwrap());
        assert_eq!(server.world().wanted, Some(true));
        assert_eq!(server.world().max_wanted, Some(6));

        let handle = server.handle();
        assert_eq!(handle.zone_wanted(7), None);
        assert_eq!(resources.console("check_zone 7 on"), "");
        assert_eq!(handle.zone_wanted(7), Some(true));
        assert_eq!(resources.console("check_zone 7 off"), "");
        assert_eq!(handle.zone_wanted(7), Some(false));
        assert_eq!(resources.console("check_zone 7 inherit"), "");
        assert_eq!(handle.zone_wanted(7), None);

        let addr = server.addr.to_string();
        let client = Client::connect(&addr, "alice", Identity::generate().unwrap()).unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while server.players().is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        let id = server
            .players()
            .into_iter()
            .next()
            .expect("player joined")
            .id;

        let out = resources.console(&format!("check_player {id}"));
        assert_eq!(out, "", "logs: {:?}", logs.lock().unwrap());
        // Once the client reports the new wanted level, wanted.get reflects it.
        client.wanted_changed(4);
        let until = Instant::now() + Duration::from_secs(5);
        while handle.wanted_level(id) != Some(4) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(handle.wanted_level(id), Some(4));
        client.wanted_changed(0);
        let until = Instant::now() + Duration::from_secs(5);
        while handle.wanted_level(id) != Some(0) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(handle.wanted_level(id), Some(0));
        assert!(resources.settle(Duration::from_secs(2)));
        drop((client, resources, server));
    }

    #[test]
    fn wanted_events_reach_server_resources() {
        let script = r#"
local got = {}
on("wanted_changed", function(p, info)
    table.insert(got, {
        kind = "wanted_changed",
        id = p.id,
        name = p.name,
        zone = p.zone,
        level = info.level,
        previous = info.previous,
    })
end)
on("player_busted", function(p, info)
    table.insert(got, {
        kind = "player_busted",
        id = p.id,
        name = p.name,
        zone = p.zone,
        x = info.x,
        y = info.y,
        z = info.z,
        wanted = info.wanted,
    })
end)
on("ped_killed", function(p, info)
    table.insert(got, {
        kind = "ped_killed",
        id = p.id,
        name = p.name,
        zone = p.zone,
        model = info.model,
        weapon = info.weapon,
        x = info.x,
        y = info.y,
        z = info.z,
        is_law = info.is_law,
    })
end)
register_command("dump", function()
    print("DUMP:" .. json.encode(got))
end)
"#;
        let root = temp_resource("wanted-events", script);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            max_players: 8,
            ..Default::default()
        };
        let server = rt.block_on(start(options, |_| {})).unwrap();
        let logs = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let log_sink = logs.clone();
        let resources = Resources::start(
            &server,
            root.0.join("resources"),
            Admins::default(),
            move |line| log_sink.lock().unwrap().push(line),
        );
        assert!(resources.console("resources").contains("police"));

        let addr = server.addr.to_string();
        let client = Client::connect(&addr, "alice", Identity::generate().unwrap()).unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while server.players().is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        let player = server.players().into_iter().next().expect("player joined");
        assert!(server.handle().set_zone(player.id, 4));

        // Report a state near the bust and ped-kill coordinates so reach checks pass.
        let until = Instant::now() + Duration::from_secs(10);
        let mut seq = 1u32;
        while server
            .handle()
            .player(player.id)
            .and_then(|(_, pos)| pos)
            .is_none()
            && Instant::now() < until
        {
            client.send_state(larp_net::PlayerState {
                seq,
                pos: [10.0, 20.0, 30.0],
                ..Default::default()
            });
            seq += 1;
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            server
                .handle()
                .player(player.id)
                .and_then(|(_, pos)| pos)
                .is_some(),
            "server received player state",
        );

        client.wanted_changed(3);
        client.busted([10.0, 20.0, 30.0], 3);
        client.ped_killed(0x0011_2233_4455_6677, 0x4567, [1.5, -2.5, 3.25], true);
        client.ped_killed(0xabcd, 0, [0.0, 0.0, 0.0], false);
        client.command("dump");

        let until = Instant::now() + Duration::from_secs(10);
        let dump_line = loop {
            if let Some(json) = logs
                .lock()
                .unwrap()
                .iter()
                .find_map(|line| line.split_once("DUMP:").map(|(_, json)| json.to_owned()))
            {
                break json;
            }
            assert!(
                Instant::now() < until,
                "timed out waiting for dump output: {:?}",
                logs.lock().unwrap(),
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        let parsed: Json = serde_json::from_str(&dump_line).unwrap();
        let events = parsed.as_array().expect("events array");
        assert_eq!(events.len(), 5);

        assert_eq!(events[0]["kind"], "wanted_changed");
        assert_eq!(events[0]["id"].as_f64(), Some(f64::from(player.id)));
        assert_eq!(events[0]["name"], "alice");
        assert_eq!(events[0]["zone"].as_f64(), Some(4.0));
        assert_eq!(events[0]["level"].as_f64(), Some(3.0));
        assert_eq!(events[0]["previous"].as_f64(), Some(0.0));

        assert_eq!(events[1]["kind"], "player_busted");
        assert_eq!(events[1]["id"].as_f64(), Some(f64::from(player.id)));
        assert_eq!(events[1]["name"], "alice");
        assert_eq!(events[1]["zone"].as_f64(), Some(4.0));
        assert_eq!(events[1]["x"].as_f64(), Some(10.0));
        assert_eq!(events[1]["y"].as_f64(), Some(20.0));
        assert_eq!(events[1]["z"].as_f64(), Some(30.0));
        assert_eq!(events[1]["wanted"].as_f64(), Some(3.0));

        assert_eq!(events[2]["kind"], "wanted_changed");
        assert_eq!(events[2]["id"].as_f64(), Some(f64::from(player.id)));
        assert_eq!(events[2]["level"].as_f64(), Some(0.0));
        assert_eq!(events[2]["previous"].as_f64(), Some(3.0));

        assert_eq!(events[3]["kind"], "ped_killed");
        assert_eq!(events[3]["id"].as_f64(), Some(f64::from(player.id)));
        assert_eq!(events[3]["name"], "alice");
        assert_eq!(events[3]["zone"].as_f64(), Some(4.0));
        assert_eq!(events[3]["model"], "0011223344556677");
        assert_eq!(events[3]["weapon"].as_f64(), Some(f64::from(0x4567u32)));
        assert_eq!(events[3]["x"].as_f64(), Some(1.5));
        assert_eq!(events[3]["y"].as_f64(), Some(-2.5));
        assert_eq!(events[3]["z"].as_f64(), Some(3.25));
        assert_eq!(events[3]["is_law"], true);

        assert_eq!(events[4]["kind"], "ped_killed");
        assert_eq!(events[4]["model"], "000000000000abcd");
        assert_eq!(events[4]["weapon"].as_f64(), Some(0.0));
        assert_eq!(events[4]["x"].as_f64(), Some(0.0));
        assert_eq!(events[4]["y"].as_f64(), Some(0.0));
        assert_eq!(events[4]["z"].as_f64(), Some(0.0));
        assert_eq!(events[4]["is_law"], false);

        assert!(resources.settle(Duration::from_secs(2)));
        drop((client, resources, server));
    }

    #[test]
    fn wanted_callbacks_respect_player_queue_budget() {
        let (player_queue, warnings) = PlayerQueueBudget::new();
        let (tx, rx) = mpsc::channel();
        let scripts = ToThread {
            tx,
            player_queue,
            pending_wanted: Mutex::default(),
            connecting: Default::default(),
            admitted: Default::default(),
        };
        let p1 = PlayerInfo {
            id: 1,
            name: "alice".into(),
            key: "k1".into(),
            fluxer: None,
        };
        let p2 = PlayerInfo {
            id: 2,
            name: "bob".into(),
            key: "k2".into(),
            fluxer: None,
        };

        let held = scripts.player_queue.reserve(p1.id, PLAYER_SHARE).unwrap();
        // Stateless ped_killed drops when the player's queue budget is full.
        scripts.ped_killed(&p1, 1, 2, [1.0, 2.0, 3.0], true);
        assert_eq!(warnings.try_iter().collect::<Vec<_>>(), [p1.id]);
        assert!(rx.try_recv().is_err());

        // Committed wanted edges under a full budget coalesce into one bounded
        // reconciliation item (never dropped and never growing unboundedly).
        scripts.wanted_changed(&p1, 2, 0);
        scripts.wanted_changed(&p1, 5, 2);
        scripts.wanted_changed(&p1, 3, 5);
        // An accepted arrest batch stays together atomically even at 0 free
        // budget and seals the prior reconciliation slot strictly before it.
        scripts.arrest(&p1, Some((4, 3)), [1.0, 2.0, 3.0], 4, 4);

        match rx.try_recv() {
            Ok(In::WantedReconcile(slot)) => {
                let c = slot.lock().unwrap().take().expect("coalesced state");
                assert_eq!((c.player.id, c.level, c.previous), (1, 3, 0));
            }
            Ok(_) => panic!("expected coalesced WantedReconcile first"),
            Err(e) => panic!("missing coalesced WantedReconcile: {e}"),
        }
        assert!(matches!(
            rx.try_recv(),
            Ok(In::Arrest {
                player,
                pre_bust: Some((4, 3)),
                wanted: 4,
                previous: 4,
                ..
            }) if player.id == 1
        ));
        assert!(rx.try_recv().is_err());

        // Coalesced round-trip (0 -> 4 -> 0) reconciles to a no-op (level == previous).
        scripts.wanted_changed(&p1, 4, 0);
        scripts.wanted_changed(&p1, 0, 4);
        match rx.try_recv() {
            Ok(In::WantedReconcile(slot)) => {
                let c = slot.lock().unwrap().take().expect("coalesced round-trip");
                assert_eq!((c.level, c.previous), (0, 0));
            }
            Ok(_) => panic!("expected WantedReconcile"),
            Err(e) => panic!("missing WantedReconcile: {e}"),
        }
        assert!(rx.try_recv().is_err());

        // A coalesced drop followed by an admitted edge once budget frees up
        // keeps exact FIFO order: reconcile(2<-0) then WantedChanged(3<-2).
        scripts.wanted_changed(&p1, 2, 0);
        drop(held);
        scripts.wanted_changed(&p1, 3, 2);
        match rx.try_recv() {
            Ok(In::WantedReconcile(slot)) => {
                let c = slot.lock().unwrap().take().expect("sealed reconcile");
                assert_eq!((c.level, c.previous), (2, 0));
            }
            Ok(_) => panic!("expected sealed WantedReconcile before admitted edge"),
            Err(e) => panic!("missing sealed WantedReconcile: {e}"),
        }
        assert!(matches!(
            rx.try_recv(),
            Ok(In::WantedChanged { player, level: 3, previous: 2, .. }) if player.id == 1
        ));
        assert!(rx.try_recv().is_err());

        // Another player's queue budget remains completely independent.
        scripts.wanted_changed(&p2, 2, 0);
        scripts.arrest(&p2, None, [4.0, 5.0, 6.0], 2, 2);
        scripts.ped_killed(&p2, 3, 4, [4.0, 5.0, 6.0], false);
        assert!(matches!(rx.try_recv(), Ok(In::WantedChanged { player, .. }) if player.id == 2));
        assert!(matches!(rx.try_recv(), Ok(In::Arrest { player, .. }) if player.id == 2));
        assert!(matches!(rx.try_recv(), Ok(In::PedKilled { player, .. }) if player.id == 2));
        assert!(rx.try_recv().is_err());

        assert_eq!(scripts.player_queue.charges().total, 0);
    }

    #[test]
    fn wanted_reconcile_handler_can_change_policy_while_queue_is_full() {
        let script = r#"
local seen = {}
on("wanted_changed", function(_p, info)
    table.insert(seen, tostring(info.previous) .. "->" .. tostring(info.level))
    if info.level == 3 then
        world.set_wanted_ai(false)
    end
end)
register_command("dump_reconcile", function()
    print("RECONCILE:" .. table.concat(seen, ","))
end)
"#;
        let root = temp_resource("wanted-reconcile-reentrant", script);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            max_players: 4,
            ..Default::default()
        };
        let server = rt.block_on(start(options, |_| {})).unwrap();
        let logs = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let log_sink = logs.clone();

        let (tx, rx) = mpsc::channel();
        let (player_queue, warnings) = PlayerQueueBudget::new();
        server.set_scripts(Arc::new(ToThread {
            tx: tx.clone(),
            player_queue: player_queue.clone(),
            pending_wanted: Mutex::default(),
            connecting: Default::default(),
            admitted: Default::default(),
        }));
        let handle = server.handle();
        let dir = root.0.join("resources");
        let thread = std::thread::Builder::new()
            .name("test-reconcile-resources".into())
            .spawn(move || {
                Host::new(
                    crate::database::Engine::new(dir.join("../data"), Default::default()),
                    Default::default(),
                    handle,
                    dir,
                    Admins::default(),
                    Default::default(),
                    false,
                    Box::new(move |line| log_sink.lock().unwrap().push(line)),
                )
                .run(rx, warnings, Default::default())
            })
            .expect("test resources thread");
        let resources = Resources { tx };
        assert!(resources.console("resources").contains("police"));

        let addr = server.addr.to_string();
        let client = Client::connect(&addr, "alice", Identity::generate().unwrap()).unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while server.players().is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        let player = server.players().into_iter().next().expect("player joined");

        // Hold alice's entire queue budget so both the initial wanted raise (0->3)
        // and the re-entrant policy clear (3->0) from inside the `wanted_changed`
        // handler take the `In::WantedReconcile` path on the same thread.
        let held = player_queue.reserve(player.id, PLAYER_SHARE).unwrap();
        assert!(server.world().effective_wanted());
        client.wanted_changed(3);

        // `world.set_wanted_ai(false)` runs only inside the Luau handler for `0->3`,
        // proving `In::WantedReconcile` fired and re-entered `ToThread` while `held`
        // still occupied 100% of alice's queue budget.
        let until = Instant::now() + Duration::from_secs(5);
        while server.world().effective_wanted() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!server.world().effective_wanted());
        assert_eq!(server.handle().wanted_level(player.id), Some(0));

        // `dump_reconcile` queues behind `In::WantedReconcile(3->0)` on `tx`.
        let _ = resources.console("dump_reconcile");
        drop(held);
        let until = Instant::now() + Duration::from_secs(5);
        let line = loop {
            if let Some(found) = logs
                .lock()
                .unwrap()
                .iter()
                .find_map(|l| l.split_once("RECONCILE:").map(|(_, v)| v.to_owned()))
            {
                break found;
            }
            assert!(
                Instant::now() < until,
                "timed out waiting for reconcile output (deadlock?): {:?}",
                logs.lock().unwrap(),
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(line, "0->3,3->0");

        assert!(resources.settle(Duration::from_secs(2)));
        drop((client, resources, server));
        thread.join().unwrap();
    }
}
