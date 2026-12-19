// Portions ported from GotTwoApples (https://github.com/TideOPL/GotTwoApples), crates/gottwoapples-game/src/vehicle.rs, by TideOPL, GPL-3.0-or-later.
//! What client and server say.
//!
//! Reliable messages go on one bidirectional stream per client, each a
//! little-endian `u32` length and then that much JSON. Positions and the
//! like go as QUIC datagrams (unreliable, unordered), packed by hand: see
//! [`Datagram`].
// Portions ported from GotTwoApples (https://github.com/TideOPL/GotTwoApples), crates/gottwoapples-game/src/vehicle.rs & docs/research/carinput/NOTES.md, by TideOPL, GPL-3.0-or-later.

use serde::{Deserialize, Serialize};

/// The protocol's version; a server refuses clients of another.
pub const VERSION: u32 = 11;
/// The most carried weapons a player's list holds ([`ClientMsg::Carried`]).
pub const MOST_CARRIED: usize = 32;

/// A carried-weapons list as it is kept and passed on: at most
/// [`MOST_CARRIED`], no zeros, sorted, each once.
pub fn carried_list(mut weapons: Vec<u32>) -> Vec<u32> {
    weapons.retain(|w| *w != 0);
    weapons.sort_unstable();
    weapons.dedup();
    weapons.truncate(MOST_CARRIED);
    weapons
}
/// This version's ALPN; the handshake offers the older ones too (`tls`), so
/// a mismatch is refused with a reason, not a failed handshake.
pub const ALPN: &[u8] = b"sixm/9";
/// The port a server takes unless told otherwise.
pub const DEFAULT_PORT: u16 = 30_120;
/// The first message has a much smaller limit, before admission.
pub(crate) const MAX_HELLO: usize = 4096;
/// The longest reliable message accepted (a resource's bundle is the
/// biggest).
pub const MAX_MESSAGE: usize = 1024 * 1024;
/// The longest welcome a game takes. It lists every car and person there, and
/// servers from before build 185 sent them all at once, however many: over
/// [`MAX_MESSAGE`] nobody new got in. Servers of today stay under that.
pub(crate) const MAX_WELCOME: usize = 12 * 1024 * 1024;
/// The most a resource's client files may come to.
pub const MAX_BUNDLE: usize = 24 * 1024 * 1024;
/// The most a game without [`crate::world::BIG_BUNDLES`] takes: what every game took before.
pub const LEGACY_BUNDLE: usize = 6 * 1024 * 1024;
/// The most that goes among the other messages. A bigger bundle has a stream
/// of its own, so chat and the rest don't wait for it.
pub const MAX_INLINE_BUNDLE: usize = 768 * 1024;
/// The longest bundle message: its files' text grows as JSON.
pub const MAX_BUNDLE_MESSAGE: usize = 2 * MAX_BUNDLE;

/// A resource the server has for its players: its name and its client
/// files' hash ([`Bundle::hash_of`]). A game that has that hash cached
/// runs it from the cache, else fetches it ([`ClientMsg::Fetch`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceRef {
    pub name: String,
    pub hash: String,
}

/// A resource's client side as sent: its files (path -> text) and the
/// scripts to run, in order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bundle {
    pub name: String,
    pub hash: String,
    pub scripts: Vec<String>,
    pub files: std::collections::BTreeMap<String, String>,
}

impl Bundle {
    /// A bundle of `files` running `scripts`, hashed.
    pub fn new(name: &str, scripts: Vec<String>, files: std::collections::BTreeMap<String, String>) -> Bundle {
        let hash = Bundle::hash_of(name, &scripts, &files);
        Bundle { name: name.to_owned(), hash, scripts, files }
    }

    /// SHA-256 (hex) over the name, the scripts' order and every file.
    pub fn hash_of(name: &str, scripts: &[String], files: &std::collections::BTreeMap<String, String>) -> String {
        let mut d = ring::digest::Context::new(&ring::digest::SHA256);
        let mut part = |b: &[u8]| {
            d.update(&(b.len() as u64).to_le_bytes());
            d.update(b);
        };
        part(name.as_bytes());
        for s in scripts {
            part(s.as_bytes());
        }
        for (path, text) in files {
            part(path.as_bytes());
            part(text.as_bytes());
        }
        d.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Whether its hash is its contents' (a bundle from the network or the
    /// cache).
    pub fn is_whole(&self) -> bool {
        self.hash == Bundle::hash_of(&self.name, &self.scripts, &self.files)
    }

    /// The bytes of its files.
    pub fn size(&self) -> usize {
        self.files.iter().map(|(p, t)| p.len() + t.len()).sum()
    }

    pub fn reference(&self) -> ResourceRef {
        ResourceRef { name: self.name.clone(), hash: self.hash.clone() }
    }
}

/// A player as everyone sees them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerInfo {
    /// The server's number for them, for this connection.
    pub id: u32,
    pub name: String,
    /// A verified hex public key, or a temporary guest: identifier.
    pub key: String,
    /// Their Fluxer account ID, on a server that requires Fluxer and so
    /// checked their pass: for a link to their Fluxer profile. Absent
    /// elsewhere, and from servers that don't send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fluxer: Option<String>,
}

#[cfg(test)]
#[test]
fn a_player_without_a_fluxer_account_reads_and_writes_as_before() {
    let old = r#"{"id":3,"name":"Sam","key":"ab"}"#;
    let p: PlayerInfo = serde_json::from_str(old).unwrap();
    assert_eq!(p.fluxer, None);
    assert_eq!(serde_json::to_string(&p).unwrap(), old, "nothing new is sent without one");
    let with = PlayerInfo { fluxer: Some("42".into()), ..p };
    let sent = serde_json::to_string(&with).unwrap();
    assert_eq!(serde_json::from_str::<PlayerInfo>(&sent).unwrap(), with);
}

// Missing means legacy. Explicit null is not a signature.
fn present_signature<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

#[test]
fn join_wire_versions() {
    #[derive(Deserialize)]
    struct OldProof { signature: String }
    let old = r#"{"t":"proof","signature":"a"}"#;
    assert!(matches!(serde_json::from_str::<ClientMsg>(old), Ok(ClientMsg::Proof { connection_signature: None, .. })));
    let new = ClientMsg::Proof { signature: "a".into(), connection_signature: Some("b".into()), fluxer: None };
    let wire = serde_json::to_string(&new).unwrap();
    assert_eq!(serde_json::from_str::<OldProof>(&wire).unwrap().signature, "a");
    assert_eq!(serde_json::from_str::<ClientMsg>(&wire).unwrap(), new);
    assert!(serde_json::from_str::<ClientMsg>(r#"{"t":"proof","signature":"a","connection_signature":null}"#).is_err());
}

impl PlayerInfo {
    pub fn is_guest(&self) -> bool {
        self.key.starts_with("guest:")
    }

    /// The first 8 hex digits of the key, to tell players apart at a glance.
    pub fn short_key(&self) -> &str {
        &self.key[..self.key.len().min(8)]
    }
}

/// A segment anchored in monotonic server milliseconds. Selectors, not engine indices.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeatherSegment {
    pub epoch: u64, pub revision: u64,
    pub from: u32, pub to: u32,
    pub start_ms: u64, pub duration_ms: u32, pub sample_ms: u64,
}

impl WeatherSegment {
    pub fn fraction(self) -> f32 {
        if self.duration_ms == 0 { return 1.0; }
        (self.sample_ms.saturating_sub(self.start_ms) as f64 / f64::from(self.duration_ms)).min(1.0) as f32
    }

    pub fn dominant(self) -> u32 { if self.fraction() < 0.5 { self.from } else { self.to } }
}

/// A finite fraction, including both endpoints. Private so Eq excludes NaN.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "f64")]
pub struct Density(f64);

impl Eq for Density {}

impl TryFrom<f64> for Density {
    type Error = &'static str;
    fn try_from(value: f64) -> Result<Self, Self::Error> {
        if (0.0..=1.0).contains(&value) { Ok(Self(value)) }
        else { Err("expected a number from 0 to 1") }
    }
}

impl std::str::FromStr for Density {
    type Err = &'static str;
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::try_from(text.parse::<f64>().map_err(|_| "expected a number from 0 to 1")?)
    }
}

impl Density {
    pub fn value(self) -> f64 { self.0 }
}

/// Highest wanted level supported by the game and protocol (`0..=6`).
pub const MAX_WANTED_LEVEL: u8 = 6;

/// The world every player shares, set by the server: the time of day (its
/// clock runs on, `ms_per_minute` real milliseconds a game minute), the
/// weather and whether the game's own people and traffic are about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct World {
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub ms_per_minute: u32,
    /// The weather type's hash (32-bit); 0 leaves each game's own.
    pub weather: u32,
    /// The game's ambient peds and traffic: off, every client clears them.
    pub ambient: bool,
    /// Free Roam with built-in map icons hidden, for peers that agreed to it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub empty_world: bool,
    /// Which parts of an empty world are on; `None` (and every older server)
    /// means all of them. Sent only with `empty_world`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub empty_parts: Option<EmptyParts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weather_segment: Option<WeatherSegment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traffic: Option<Density>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub people: Option<Density>,
    /// Other players' names, health and armour over their heads: `Some(false)` hides them in every game that reads this (older games still show them). `None` leaves each player's own setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nameplates: Option<bool>,
    /// Whether the game's wanted system and police AI may run (`None` on older
    /// servers: on when [`crate::world::SHARED_WANTED`] is negotiated, off otherwise).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wanted: Option<bool>,
    /// Highest wanted level allowed while `wanted` is enabled (`0..=MAX_WANTED_LEVEL`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_wanted: Option<u8>,
    /// The game's own police on the streets in free roam: `Some(false)` asks every game that reads this to make no new ones (older games still do). `None` leaves each game's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cops: Option<bool>,
    /// The game's cash and bank (BuckMe) on the HUD and the map: `Some(true)`
    /// hides them on any server, empty world or not (older games still show them).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hide_cash: Option<bool>,
}

fn is_false(value: &bool) -> bool { !value }

/// The parts of an empty world a server keeps on, one bit each. A part whose
/// bit is clear is left as the game has it. A game that does not know a bit
/// ignores it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EmptyParts(pub u32);

impl EmptyParts {
    /// The game's cash, bank and BuckMe on the HUD and the map.
    pub const HIDE_CASH: u32 = 1;
    /// The game's map icon records and their blips.
    pub const HIDE_MAP_ICONS: u32 = 2;
    /// The map's Jason & Lucia, Brief and Progress tabs.
    pub const HIDE_MAP_TABS: u32 = 4;
    /// Selected story notification feeds.
    pub const HIDE_STORY_FEEDS: u32 = 8;
    pub const BLOCK_WEAPON_WHEEL: u32 = 16;
    pub const BLOCK_PHONE: u32 = 32;
    /// The game's stock shop scripts.
    pub const BLOCK_SHOPS: u32 = 64;
    /// Unlimited stamina (and its HUD bar hidden); resources set a drain.
    pub const UNLIMITED_STAMINA: u32 = 128;
    /// Registered doors default to unlocked.
    pub const UNLOCK_DOORS: u32 = 256;
    /// Focus (the player's special ability) off, and its HUD bar hidden.
    pub const DISABLE_FOCUS: u32 = 512;
    /// The game's own ATMs (its world system "ATMs" switched off).
    pub const BLOCK_ATMS: u32 = 1024;
    /// The game's scooter rentals (its world system "Rentals" switched off).
    pub const BLOCK_RENTALS: u32 = 2048;
    /// The stock items in car trunks (each car's loot table emptied).
    pub const BLOCK_CAR_STORAGE: u32 = 4096;
    pub const ALL: EmptyParts = EmptyParts(8191);

    pub fn has(self, part: u32) -> bool { self.0 & part != 0 }
}

impl World {
    /// Whether an empty world has `part` (an [`EmptyParts`] bit) on.
    pub fn empty_part(&self, part: u32) -> bool {
        self.empty_world && self.empty_parts.unwrap_or(EmptyParts::ALL).has(part)
    }
}

impl Default for World {
    fn default() -> Self {
        World {
            hour: 12,
            minute: 0,
            second: 0,
            ms_per_minute: 2000,
            weather: 0,
            ambient: true,
            empty_world: false,
            empty_parts: None,
            weather_segment: None,
            traffic: None,
            people: None,
            nameplates: None,
            wanted: None,
            max_wanted: None,
            cops: None,
            hide_cash: None,
        }
    }
}

impl World {
    /// Whether the wanted system and police AI are enabled for this world
    /// (treating an omitted field as disabled).
    pub fn effective_wanted(&self) -> bool {
        self.wanted.unwrap_or(false)
    }

    /// Whether wanted levels are enabled for this world given negotiated
    /// `mod_bits`: an explicit `World::wanted` value always wins; otherwise
    /// Build 193 servers that negotiated [`crate::world::SHARED_WANTED`] enable
    /// police while older servers keep them off.
    pub fn effective_wanted_with(&self, mod_bits: u32) -> bool {
        self.wanted
            .unwrap_or(mod_bits & crate::world::SHARED_WANTED != 0)
    }

    /// Highest wanted level allowed for this world (`0` when wanted is disabled).
    pub fn effective_max_wanted(&self) -> u8 {
        if !self.effective_wanted() {
            0
        } else {
            self.max_wanted
                .unwrap_or(MAX_WANTED_LEVEL)
                .min(MAX_WANTED_LEVEL)
        }
    }

    /// Highest wanted level allowed for this world given negotiated `mod_bits`.
    pub fn effective_max_wanted_with(&self, mod_bits: u32) -> u8 {
        if !self.effective_wanted_with(mod_bits) {
            0
        } else {
            self.max_wanted
                .unwrap_or(MAX_WANTED_LEVEL)
                .min(MAX_WANTED_LEVEL)
        }
    }

    /// The time of day in game seconds since midnight.
    pub fn day_seconds(&self) -> u32 {
        u32::from(self.hour) * 3600 + u32::from(self.minute) * 60 + u32::from(self.second)
    }

    /// This world `by` later: its clock moved on.
    pub fn advanced(mut self, by: std::time::Duration) -> World {
        if let Some(t) = &mut self.weather_segment {
            t.sample_ms = t.sample_ms.saturating_add(u64::try_from(by.as_millis()).unwrap_or(u64::MAX));
        }
        let game_secs = if self.ms_per_minute == 0 { 0 } else { (by.as_millis() as u64 * 60 / u64::from(self.ms_per_minute)) as u32 };
        let t = (self.day_seconds() + game_secs) % 86_400;
        (self.hour, self.minute, self.second) = ((t / 3600) as u8, ((t / 60) % 60) as u8, (t % 60) as u8);
        self
    }
}

/// What kind of thing a [`NetObject`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObjectKind {
    Vehicle,
    /// A person or animal of the world (an NPC): one game runs it, the
    /// others show a clone (`REPLICATION.md`, phase C).
    Ped,
}

/// An entity of someone's (see `mods/sixm/REPLICATION.md`): a player's ped
/// (by the player's id) or a shared object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityRef {
    Player(u32),
    Object(u32),
}

impl std::fmt::Display for EntityRef {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            EntityRef::Player(id) => write!(f, "player #{id}"),
            EntityRef::Object(id) => write!(f, "object {id}"),
        }
    }
}

/// What an [`Impact`] was.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImpactKind {
    Melee,
    Bullet,
    /// A vehicle ran into it (or it into one).
    Vehicle,
    /// Bodies or cars touching, no damage meant: a shove.
    Push,
    Explosion,
    Other,
}

/// Something one player's game did to another's entity, seen on its clone
/// there: the entity's owner applies it to the real one (rule 3 of
/// `REPLICATION.md`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Impact {
    /// Correlates an optional owner pose receipt, never a damage source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shove_id: Option<u32>,
    pub target: EntityRef,
    pub kind: ImpactKind,
    /// Health to take off (0: no damage, a push).
    pub damage: i32,
    /// The weapon's hash; 0 for none known.
    #[serde(default)]
    pub weapon: u64,
    /// The bone hit, if the game said (-1: not known).
    #[serde(default = "no_bone")]
    pub bone: i32,
    /// Where it landed, in the world.
    pub at: [f32; 3],
    /// The change of velocity it gave the clone (m/s, world axes).
    #[serde(default)]
    pub impulse: [f32; 3],
    /// It knocked the clone over.
    #[serde(default)]
    pub ragdoll: bool,
}

fn no_bone() -> i32 {
    -1
}

impl Impact {
    pub fn player_push(&self) -> bool {
        self.kind == ImpactKind::Push && matches!(self.target, EntityRef::Player(_))
    }

    pub fn valid_shove(&self) -> bool {
        let [x,y,z] = self.impulse;
        self.player_push() && self.damage == 0 && z == 0. && x.hypot(y) <= 2.001
            && self.at.iter().all(|v| v.is_finite())
    }

    /// A hit for `damage` on player `target`'s ped: the plainest impact.
    pub fn hit(target: u32, kind: ImpactKind, damage: i32, weapon: u64, at: [f32; 3]) -> Impact {
        Impact { shove_id: None, target: EntityRef::Player(target), kind, damage, weapon, bone: -1, at, impulse: [0.0; 3], ragdoll: false }
    }
}

/// A thing every player sees (a car someone spawned). One player owns it:
/// that player's game moves it and sends its state ([`Datagram::Object`]);
/// everyone else shows a copy. The server hands it on when its owner
/// leaves or goes far from it, or to a player close to it who asks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NetObject {
    /// Relative request, not a real pose until the first owner publishes one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_place: bool,
    pub id: u32,
    pub owner: u32,
    pub kind: ObjectKind,
    pub model: u64,
    /// Where it was last known to be.
    pub pos: [f32; 3],
    /// Degrees.
    pub heading: f32,
    /// Not 0: the owner's game had the entity already ([`ClientMsg::Share`]
    /// with this tag), so it makes none; the others make a clone.
    #[serde(default)]
    pub tag: u32,
    /// Immutable source of a parked Share. A tag is local to the source
    /// connection; inheriting simulation ownership never transfers that tag.
    /// Zero session means an old source without session negotiation.
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub parked_source: Option<(u32,u64)>,
    /// Immutable (origin player, session, request) for enrolled street vehicles.
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub street: Option<(u32,u64,u32)>,
    /// Also advertises paint support. Advances on every ownership handoff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paint_epoch: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paint: Option<VehiclePaint>,
    /// Advances on every ownership handoff, so A, then B, then A again are
    /// three periods: a late car radio datagram from the first is told apart.
    /// Older servers leave it 0; older clients ignore it.
    #[serde(default)]
    pub owner_epoch: u32,
    /// Versioned full vehicle appearance (kit, preset, up to 256 fitted mod items).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub looks: Option<VehicleLooks>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VehiclePaint {
    pub kit: u32,
    pub slots: [u32; 4],
}

/// Maximum fitted vehicle mod items carried in [`VehicleLooks::parts`].
pub const MAX_VEHICLE_LOOKS_PARTS: usize = 256;
const LEGACY_PARTS: usize = 64;
const LOOK_BODY: usize = 6400; // compact full-width JSON peaks at 6357
fn parts_limit(bits: u32) -> usize {
    if bits & crate::world::LARGE_LOOKS != 0 { MAX_VEHICLE_LOOKS_PARTS } else { LEGACY_PARTS }
}

/// Verified 1.0.2.1 vehicle mod slot hashes prioritized first during canonicalization
/// so paint and livery are never truncated above [`MAX_VEHICLE_LOOKS_PARTS`].
pub const VEHICLE_LOOKS_SLOT_PAINT_PRIMARY: u32 = 0xFDB5_08CB;
pub const VEHICLE_LOOKS_SLOT_PAINT_SECONDARY: u32 = 0x9685_3611;
pub const VEHICLE_LOOKS_SLOT_PAINT_TERTIARY: u32 = 0x5A3D_8325;
pub const VEHICLE_LOOKS_SLOT_PAINT_TRIM: u32 = 0x32A8_7BF6;
pub const VEHICLE_LOOKS_SLOT_LIVERY: u32 = 0x805D_8F10;
pub const VEHICLE_LOOKS_SLOT_STICKER: u32 = 0x22C1_0B34;

const PRIORITY_VEHICLE_LOOK_SLOTS: [u32; 6] = [
    VEHICLE_LOOKS_SLOT_PAINT_PRIMARY,
    VEHICLE_LOOKS_SLOT_PAINT_SECONDARY,
    VEHICLE_LOOKS_SLOT_PAINT_TERTIARY,
    VEHICLE_LOOKS_SLOT_PAINT_TRIM,
    VEHICLE_LOOKS_SLOT_LIVERY,
    VEHICLE_LOOKS_SLOT_STICKER,
];

fn default_true() -> bool {
    true
}

/// Canonicalizes installed vehicle `(slot_hash, item_hash)` pairs: drops zero items,
/// deduplicates by `item_hash`, orders paint and livery slots first followed by
/// deterministic `(slot, item)` order, and caps to [`MAX_VEHICLE_LOOKS_PARTS`].
///
/// Returns `(ordered_parts, complete)` where `complete` is `true` iff no valid parts
/// were truncated.
pub fn order_vehicle_looks_parts(
    parts: impl IntoIterator<Item = (u32, u32)>,
) -> (Vec<(u32, u32)>, bool) {
    let mut all: Vec<(u32, u32)> = Vec::new();
    for (slot, item) in parts {
        if item != 0 && !all.iter().any(|&(_, i)| i == item) {
            all.push((slot, item));
        }
    }
    let rank = |slot: u32| {
        PRIORITY_VEHICLE_LOOK_SLOTS
            .iter()
            .position(|&s| s == slot)
            .unwrap_or(PRIORITY_VEHICLE_LOOK_SLOTS.len())
    };
    all.sort_by_key(|&(slot, item)| (rank(slot), slot, item));
    let complete = all.len() <= MAX_VEHICLE_LOOKS_PARTS;
    all.truncate(MAX_VEHICLE_LOOKS_PARTS);
    (all, complete)
}

/// Full versioned vehicle appearance: kit, preset, and up to 256 fitted
/// `(slot_hash, item_hash)` mod items covering paint, liveries, lightbars,
/// and body mods. Carried as an optional payload on [`NetObject`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VehicleLooks {
    /// Monotonic revision number (`>= 1`).
    pub version: u32,
    /// 64-bit vehicle model hash this look applies to.
    pub model: u64,
    pub kit: u32,
    pub preset: u32,
    /// Installed `(slot_hash, item_hash)` pairs, canonicalized, up to 256 (64 without LARGE_LOOKS).
    #[serde(default)]
    pub parts: Vec<(u32, u32)>,
    /// `true` when `parts` represents every fitted item (receiver may remove extras).
    #[serde(default = "default_true")]
    pub parts_complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extras_mask: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dirt_level: Option<u8>,
    /// The preset a script spawned this car in (`spawn_car` with `version`).
    /// Only the server sets it, and it stays through every later look, so a
    /// game whose copy has another kit puts it on before the parts. Older
    /// games ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawn_preset: Option<u32>,
}

impl Default for VehicleLooks {
    fn default() -> Self {
        Self {
            version: 0,
            model: 0,
            kit: 0,
            preset: 0,
            parts: Vec::new(),
            parts_complete: true,
            extras_mask: None,
            dirt_level: None,
            spawn_preset: None,
        }
    }
}

impl VehicleLooks {
    // Only project canonical copies. Never shorten the server's authoritative revision.
    pub(crate) fn for_peer(&mut self, bits: u32) {
        let limit = parts_limit(bits);
        if self.parts.len() > limit {
            self.parts.truncate(limit);
            self.parts_complete = false;
        }
    }

    /// Returns a canonically ordered, deduplicated, and capped copy.
    pub fn canonicalized(&self) -> Self {
        let (parts, complete) = order_vehicle_looks_parts(self.parts.iter().copied());
        Self {
            version: self.version,
            model: self.model,
            kit: self.kit,
            preset: self.preset,
            parts,
            parts_complete: self.parts_complete && complete,
            extras_mask: self.extras_mask,
            dirt_level: self.dirt_level,
            spawn_preset: self.spawn_preset,
        }
    }

    /// Returns `true` when no kit, preset, parts, extras, or dirt are present.
    pub fn is_empty(&self) -> bool {
        self.kit == 0
            && self.preset == 0
            && self.parts.is_empty()
            && self.extras_mask.is_none()
            && self.dirt_level.is_none()
    }

    /// Validates and canonicalizes a wire snapshot before caching or relaying.
    pub fn checked(self) -> Option<Self> {
        if self.version == 0 || self.model == 0 || self.parts.len() > MAX_VEHICLE_LOOKS_PARTS {
            return None;
        }
        let canon = self.canonicalized();
        (!canon.is_empty()).then_some(canon)
    }

    /// Extracts `[primary, secondary, tertiary, trim, livery]` item hashes for logging.
    pub fn paint_and_livery(&self) -> [u32; 5] {
        const SLOTS: [u32; 5] = [
            VEHICLE_LOOKS_SLOT_PAINT_PRIMARY,
            VEHICLE_LOOKS_SLOT_PAINT_SECONDARY,
            VEHICLE_LOOKS_SLOT_PAINT_TERTIARY,
            VEHICLE_LOOKS_SLOT_PAINT_TRIM,
            VEHICLE_LOOKS_SLOT_LIVERY,
        ];
        SLOTS.map(|s| {
            self.parts
                .iter()
                .find(|&&(slot, _)| slot == s)
                .map_or(0, |&(_, item)| item)
        })
    }

    /// Derives a legacy 4-slot [`VehiclePaint`] for old peers when the kit and
    /// all four paint slots are present and valid.
    pub fn to_legacy_paint(&self) -> Option<VehiclePaint> {
        if self.kit == 0 || self.kit == u32::MAX {
            return None;
        }
        let [p1, p2, p3, trim, _] = self.paint_and_livery();
        let slots = [p1, p2, p3, trim];
        if slots.iter().any(|&v| v == 0 || v == u32::MAX) {
            return None;
        }
        Some(VehiclePaint { kit: self.kit, slots })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LooksCacheResult {
    Rejected,
    Unchanged,
    Updated,
}

impl NetObject {
    /// Only the source connection can redeem its local parked-handle receipt.
    /// With older servers (no receipt field), retain their original behavior.
    pub fn claims_local_parked(&self, me:u32, session:Option<u64>) -> bool {
        self.kind==ObjectKind::Vehicle && self.tag & PARKED_TAG!=0 && self.owner==me
            && self.parked_source.is_none_or(|source|source==(me,session.unwrap_or(0)))
    }

    pub(crate) fn assign_owner(&mut self, next: u32) {
        if self.owner != next {
            self.auto_place = false;
            self.owner = next;
            self.owner_epoch = self.owner_epoch.wrapping_add(1);
            self.paint_epoch = self.paint_epoch.map(|v| v.wrapping_add(1).max(1));
        }
    }

    pub(crate) fn cache_paint(&mut self, owner: u32, epoch: u64, model: u64, paint: VehiclePaint) -> bool {
        if self.kind != ObjectKind::Vehicle || self.tag != 0 || self.owner != owner
            || self.paint_epoch != Some(epoch) || self.model != model
            || paint.kit == 0 || paint.kit == u32::MAX
            || paint.slots.iter().any(|v| *v == 0 || *v == u32::MAX)
            || self.paint.is_some()
        {
            return false;
        }
        self.paint = Some(paint);
        true
    }

    // An old owner cannot report removals or changes in the unseen suffix.
    pub(crate) fn cache_peer_looks(&mut self, owner: u32, looks: VehicleLooks, bits: u32) -> LooksCacheResult {
        let limit = parts_limit(bits);
        if self.owner != owner || looks.parts.len() > limit { return LooksCacheResult::Rejected; }
        if let Some(old) = self.looks.as_ref().filter(|old| old.model == looks.model && old.parts.len() > limit) {
            // Changing kits/presets can change what the entire fitted list means.
            if looks.version <= old.version || looks.kit != old.kit || looks.preset != old.preset {
                return LooksCacheResult::Rejected;
            }
            let mut merged = old.clone();
            // These explicit values have no effect on part membership.
            merged.extras_mask = looks.extras_mask.or(old.extras_mask);
            merged.dirt_level = looks.dirt_level.or(old.dirt_level);
            // Replace only an existing, unambiguous, visible paint/livery slot.
            // An omitted pair never removes anything, irrespective of completeness.
            let incoming = looks.canonicalized();
            for slot in PRIORITY_VEHICLE_LOOK_SLOTS {
                let mut old_slots = old.parts.iter().enumerate().filter(|(_, pair)| pair.0 == slot);
                let Some((index, &(_, prior))) = old_slots.next() else { continue };
                if index >= limit || old_slots.next().is_some() { continue; }
                let mut new_slots = incoming.parts.iter().filter(|pair| pair.0 == slot);
                let Some(&(_, item)) = new_slots.next() else { continue };
                if item == prior || new_slots.next().is_some() || merged.parts.iter().any(|pair| pair.1 == item) {
                    continue;
                }
                merged.parts[index].1 = item;
            }
            if merged == *old { return LooksCacheResult::Unchanged; }
            merged.version = looks.version;
            return self.cache_looks(owner, merged);
        }
        self.cache_looks(owner, looks)
    }

    /// Caches a versioned [`VehicleLooks`] baseline or revision from `owner`.
    /// Rejects wrong owners, model mismatches on vehicle objects, empty payloads,
    /// and stale/non-increasing versions for the same model. Also keeps legacy
    /// 4-slot [`Self::paint`] populated on manual vehicles for old peers.
    pub(crate) fn cache_looks(&mut self, owner: u32, looks: VehicleLooks) -> LooksCacheResult {
        if self.owner != owner {
            return LooksCacheResult::Rejected;
        }
        let Some(mut looks) = looks.checked() else {
            return LooksCacheResult::Rejected;
        };
        // The spawn's preset is the server's: what a game sends never sets it.
        looks.spawn_preset = self.looks.as_ref().and_then(|l| l.spawn_preset);
        if self.kind == ObjectKind::Vehicle && looks.model != self.model {
            return LooksCacheResult::Rejected;
        }
        if let Some(prev) = &self.looks {
            if prev == &looks {
                return LooksCacheResult::Unchanged;
            }
            if looks.model == prev.model && looks.version <= prev.version {
                return LooksCacheResult::Rejected;
            }
        }
        if self.kind == ObjectKind::Vehicle
            && self.tag == 0
            && let Some(paint) = looks.to_legacy_paint()
        {
            self.paint = Some(paint);
        }
        self.looks = Some(looks);
        LooksCacheResult::Updated
    }

    /// Replaces the looks of this car with `set` (a script's: its version and
    /// model are ignored) and returns the version now stored. Setting what is
    /// already stored changes nothing, and dirt left out stays as stored.
    /// Refuses what a client could not send: not a car, no kit (a game fits nothing for a kit that is not the
    /// model's own), too many parts, a part with no slot or item, a slot or
    /// an item twice, or nothing at all. The preset is not a script's to set:
    /// no game applies one from remote data, so what is stored stays.
    pub(crate) fn set_looks(&mut self, set: VehicleLooks) -> Result<u32, &'static str> {
        if self.kind != ObjectKind::Vehicle || self.street.is_some() {
            return Err("not a car");
        }
        if set.parts.len() > MAX_VEHICLE_LOOKS_PARTS {
            return Err("too many parts");
        }
        let bad = |v: u32| v == 0 || v == u32::MAX;
        if set.kit == u32::MAX || set.parts.iter().any(|&(slot, item)| bad(slot) || bad(item)) {
            return Err("a hash is not valid");
        }
        if set.kit == 0 {
            return Err("a kit is needed");
        }
        let mut items: Vec<u32> = set.parts.iter().map(|p| p.1).collect();
        items.sort_unstable();
        if items.windows(2).any(|w| w[0] == w[1]) {
            return Err("an item is listed twice");
        }
        let mut slots: Vec<u32> = set.parts.iter().map(|p| p.0).collect();
        slots.sort_unstable();
        if slots.windows(2).any(|w| w[0] == w[1]) {
            return Err("a slot is listed twice");
        }
        let prev = self.looks.as_ref().map_or(0, |l| l.version);
        let last = self.looks.as_ref().filter(|l| l.kit == set.kit);
        let mut parts = set.parts;
        if let Some(last) = last {
            parts.extend(last.parts.iter().copied().filter(|(slot, item)| {
                slots.binary_search(slot).is_err() && items.binary_search(item).is_err()
            }));
        }
        if parts.len() > MAX_VEHICLE_LOOKS_PARTS {
            return Err("too many parts");
        }
        // A set that gives no dirt leaves the stored dirt as it is.
        let dirt_level = set.dirt_level.or(self.looks.as_ref().and_then(|l| l.dirt_level));
        let looks = VehicleLooks {
            version: prev.max(1),
            model: self.model,
            preset: self.looks.as_ref().map_or(0, |l| l.preset),
            kit: set.kit,
            parts,
            parts_complete: last.is_none_or(|l| l.parts_complete),
            extras_mask: last.and_then(|l| l.extras_mask),
            dirt_level,
            spawn_preset: self.looks.as_ref().and_then(|l| l.spawn_preset),
        };
        let Some(canon) = looks.checked() else {
            return Err("no looks given");
        };
        if self.looks.as_ref().is_some_and(|l| *l == canon) {
            return Ok(prev);
        }
        let version = prev.checked_add(1).ok_or("looks can not change again")?;
        match self.cache_looks(self.owner, VehicleLooks { version, ..canon }) {
            LooksCacheResult::Updated => Ok(version),
            _ => Err("no looks given"),
        }
    }
}

/// Optional appearance keys keyed to a full model ID; never an engine memory image.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LookVariants {
    pub model: u64,
    pub pairs: Vec<(u32, u32)>,
    /// Locally catalog-validatable spawn preset, not a game descriptor or handle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<u32>,
    /// Persistent absence, never an instruction to spawn an object.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub knocked_off: Vec<u32>,
    /// The sender says the items are everything drawn on them, nothing carried
    /// over from an earlier look. Only then may a copy take off what is missing.
    /// Older peers drop it, and a look without it strips nothing.
    #[serde(default, skip_serializing_if = "is_false")]
    pub whole: bool,
}

impl LookVariants {
    pub(crate) fn checked(mut self, items: &[u32]) -> Option<Self> {
        if !matches!(self.knocked_off.as_slice(), [i] if *i != 0 && !items.contains(i)) {
            self.knocked_off.clear();
        }
        self.preset = self.preset.filter(|&key| key != 0);
        if self.model == 0 || (self.pairs.is_empty() && self.preset.is_none() && self.knocked_off.is_empty() && !self.whole)
            || self.pairs.len() > 32
            || self.pairs.iter().any(|&(item, variant)| item == 0 || variant == 0 || !items.contains(&item))
        {
            return None;
        }
        self.pairs.sort_unstable();
        if self.pairs.windows(2).any(|w| w[0].0 == w[1].0) { return None; }
        Some(self)
    }
}

/// Both participants play their own half through normal pose sync.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Gesture { Kiss, HoldHands }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GestureAction { Invite(Gesture), Accept, Stop, Ready }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GestureNotice { Offered(Gesture), Started(Gesture), Ended, Prepare(Gesture) }

pub const GESTURE_WAIT: std::time::Duration = std::time::Duration::from_secs(15);

/// Hand cosmetics only. Headwear and radio keep their own paths.
/// Bounds are wire limits, not evidence of a valid object or rig.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Prop {
    pub model: u64,
    pub bone: u16,
    pub offset: Option<[f32;3]>,
    pub rotation: Option<[f32;3]>, // local degrees
}
impl Prop {
    pub fn bounded(self) -> bool {
        self.model != 0 && self.bone < 4096
            && self.offset.is_none_or(|v| v.into_iter().map(|x| f64::from(x).powi(2)).sum::<f64>() <= 0.25)
            && self.rotation.is_none_or(|v| v.into_iter().all(|x| x.abs() <= 180.))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Slot { Left, Right }
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Place {
    Attached { holder:u32, slot:Slot },
    Loose { pos:[f32;3], moving:bool, seq:u32 },
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SmallThing { pub id:u64, pub rev:u64, pub prop:Prop, pub place:Place }
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum ThingAction {
    Make { prop:Prop, slot:Slot },
    Stow { id:u64, rev:u64 },
    Take { id:u64, rev:u64, slot:Slot },
    Drop { id:u64, rev:u64, pos:[f32;3] },
    Rest { id:u64, rev:u64, pos:[f32;3] },
}
/// Datagram: ASCII TH1: then JSON. Apply only to matching moving revisions.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct ThingMotion { pub id:u64, pub rev:u64, pub seq:u32, pub pos:[f32;3] }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ClientMsg {
    /// SHARED_WANTED only. Our own stars in the shared vehicle we occupy.
    Wanted { object: u32, level: u8 },
    Gesture { other: u32, token: u64, action: GestureAction },
    Things { action: ThingAction },
    /// First thing sent: who this is (name, public key hex) and the version.
    Hello {
        name: String, key: String, version: u32,
        /// Self-reported for update advice only. Legacy clients and tools may omit it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        build: Option<u32>,
        /// Older protocol-11 games omit this; the oldest cannot decode Look.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outfits: Option<bool>,
        #[serde(default, skip_serializing_if="Option::is_none")]
        street: Option<bool>,
        #[serde(default, skip_serializing_if="Option::is_none")]
        mod_v1: Option<u32>,
        // Never accept the earlier Hat/Bottle "things" flag as this schema.
        #[serde(rename="held_v2", default, skip_serializing_if="Option::is_none")]
        things: Option<bool>,
        /// Only read from pre-release games. New clients wait for Challenge.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fluxer: Option<crate::fluxer::Pass>,
        /// M15b51m: the client program, self-reported (`sixm-ps5-bridge M15b51m`); older servers ignore it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client: Option<String>,
    },
    /// The server's challenge signed with the key (hex).
    Proof {
        signature: String,
        #[serde(default, deserialize_with = "present_signature", skip_serializing_if = "Option::is_none")]
        connection_signature: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fluxer: Option<crate::fluxer::Pass>,
    },
    /// Asks the server to pass a ping to player `to`.
    Ping { to: u32, nonce: u64 },
    /// The answer to a ping from player `to`.
    Pong { to: u32, nonce: u64 },
    /// A resource's event for the server's scripts (`net.emit` in a
    /// client script): its name and arguments.
    Event { name: String, args: Vec<serde_json::Value> },
    /// A command line for the server's resources (`execute` in a client
    /// script, a command no client resource has): `name args...`.
    Command { line: String },
    /// Send resource `name`'s bundle (not in our cache).
    Fetch { name: String },
    /// We did something to an entity that isn't ours (we hit, shot or shoved
    /// its clone): for its owner to apply.
    Impact { impact: Impact },
    ShovePose { to: u32, contact: u32, seq: u32 },
    /// Our player started a melee attack, at player `target` if one
    /// (their ped, or their puppet here): every other game has our puppet
    /// swing the same way. The damage comes as an [`ClientMsg::Impact`].
    Melee { target: Option<u32> },
    /// What our player wears now (clothing items' hashes), sent on joining
    /// and when it changes. Only a game that sent this is told the others'.
    Look {
        items: Vec<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        variants: Option<LookVariants>,
    },
    /// The weapons our player carries now, stowed or in hand (32-bit
    /// hashes), sent when it changes. Only with [`crate::world::CARRIED_WEAPONS`].
    Carried { weapons: Vec<u32> },
    /// We died, killed by player `killer` if one was.
    Died { killer: Option<u32>, weapon: u64 },
    Respawned,
    /// Make a shared object here, ours.
    Spawn { kind: ObjectKind, model: u64, pos: [f32; 3], heading: f32,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        auto_place: bool },
    /// Share an entity our game has already (an NPC of ours): it becomes a
    /// shared object, ours, whose [`NetObject::tag`] is `tag` (ours to
    /// pick, to know it when it comes back).
    Share { kind: ObjectKind, model: u64, pos: [f32; 3], heading: f32, tag: u32 },
    /// Hand object `object` to us (we are at it, say in its driver's seat).
    Take { object: u32 },
    EnrollStreet { session:u64, request:u32, model:u64, pos:[f32;3], heading:f32 },
    VehiclePaint { object: u32, epoch: u64, model: u64, paint: VehiclePaint },
    VehicleLooks { object: u32, looks: VehicleLooks },
    /// Our object goes, for everyone. `culled`: our game took it away
    /// itself (an NPC it no longer keeps), not we: the server may hand it to
    /// another player who sees it instead. Older servers ignore it.
    Remove {
        object: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        culled: Option<bool>,
    },
    /// Leaving: `code` is the game's exit code when the game itself is ending
    /// (0: closed), none when only leaving the server. Older clients send no
    /// code and older servers ignore it.
    Bye {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<u32>,
    },
    /// Our player's wanted level changed (gated by [`crate::world::WANTED`]).
    WantedChanged {
        level: u8,
    },
    /// Our player was busted by law enforcement (gated by [`crate::world::WANTED`]).
    Busted {
        pos: [f32; 3],
        wanted: u8,
    },
    /// Our player killed an NPC ped (gated by [`crate::world::WANTED`]).
    PedKilled {
        model: u64,
        weapon: u64,
        pos: [f32; 3],
        is_law: bool,
    },
    /// Leaving, back in a moment as the same key (sixm reloading): the
    /// server holds the id for [`crate::server::AWAY_HOLD`] before telling
    /// anyone this player left.
    Away,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ServerMsg {
    /// Sent to the new driver owner between the vehicle and officer grants.
    PatrolReturn { officer: u32, car: u32 },
    /// A visual link for observers after both original grants. Neither owner changes.
    PatrolParked { officer: u32, car: u32 },
    /// SHARED_WANTED only. A higher level from another confirmed occupant.
    Wanted { object: u32, from: u32, level: u8 },
    Gesture { from: u32, token: u64, notice: GestureNotice },
    Thing { item: SmallThing },
    ThingGone { id: u64, rev: u64 },
    ModPage { page: crate::world::Page },
    /// Sign these bytes (hex) with your key: proves the key is yours.
    Challenge {
        nonce: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fluxer_required: Option<bool>,
        #[serde(default, skip_serializing_if="Option::is_none")]
        catalogue: Option<String>,
    },
    /// In: your id, everyone already here, and the resources to run.
    Welcome {
        /// Which families of the F9 console's tools this player may use
        /// here ([`console`] bits). None (an older server): all of them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        console: Option<u32>,
        id: u32,
        players: Vec<PlayerInfo>,
        world: World,
        objects: Vec<NetObject>,
        #[serde(default)]
        resources: Vec<ResourceRef>,
        #[serde(default, skip_serializing_if="Option::is_none")]
        street_session:Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vehicle_looks: Option<bool>,
        #[serde(default, skip_serializing_if="Option::is_none")]
        mod_v1: Option<u32>,
        // Never accept the earlier Hat/Bottle "things" flag as this schema.
        #[serde(rename="held_v2", default, skip_serializing_if="Option::is_none")]
        things: Option<bool>,
        /// The server's build, when it lets in only games on that build
        /// ([`crate::same_build`]). A game stays on it while it plays here.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        same_build: Option<u32>,
        /// The server's own Discord application (`[discord] app` in its
        /// server.toml): its scripts may then set what the player's Discord
        /// shows ([`crate::client::View::discord`]). None: the stock words.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        discord: Option<u64>,
    },
    StreetDenied { request:u32 },
    Refused { reason: String },
    Joined { player: PlayerInfo },
    Left { id: u32 },
    /// Player `from` pings you: answer with [`ClientMsg::Pong`].
    Ping { from: u32, nonce: u64 },
    /// Player `from` answered your ping.
    Pong { from: u32, nonce: u64 },
    /// A server script's event for the client scripts (`net.emit`).
    Event { name: String, args: Vec<serde_json::Value> },
    /// The server to this player alone (a refused command, an answer).
    Notice { text: String },
    /// A resource started or changed (restarted with new files): run it.
    Started { resource: ResourceRef },
    /// A resource stopped: stop it.
    Stopped { name: String },
    /// The bundle asked for with [`ClientMsg::Fetch`].
    Bundle { bundle: Bundle },
    /// The world now (sent when it changes, and every minute).
    World { world: World },
    /// Player `from` did this to an entity of ours: apply it.
    Impact { from: u32, impact: Impact },
    ShovePose { from: u32, contact: u32, seq: u32 },
    /// Player `from` started a melee attack, at player `target` if one.
    Melee { from: u32, target: Option<u32> },
    /// What player `from` wears.
    Look {
        from: u32, items: Vec<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        variants: Option<LookVariants>,
    },
    /// The weapons player `from` carries ([`ClientMsg::Carried`]). Only with
    /// [`crate::world::CARRIED_WEAPONS`].
    Carried { from: u32, weapons: Vec<u32> },
    /// Player `id` died, killed by `killer` if a player did it.
    Died { id: u32, killer: Option<u32>, weapon: u64 },
    Respawned { id: u32 },
    /// An object, new or with a new owner.
    Object { object: NetObject },
    Removed { object: u32 },
    /// Whose game runs the people around you: `leader` (you hide your own
    /// and show clones of theirs), or yours when `None`, with `followers`
    /// players near you showing clones of yours. Sent when it changes.
    Population {
        leader: Option<u32>,
        followers: u32,
        /// LOCAL_POPULATION only. The server may choose a nearer
        /// source than the group leader, including the receiver itself.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<u32>,
        /// Other sources with overlapping streets. Positions already arrive in player states.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        adjacent: Vec<u32>,
    },
    /// Set the player's wanted level (gated by [`crate::world::WANTED`]).
    WantedSet {
        level: u8,
    },
    /// Clear the player's wanted level (gated by [`crate::world::WANTED`]).
    WantedClear,
}

/// Real driver control inputs read from a road/bike vehicle's control
/// component, sent alongside legacy `aim[1]` for newer builds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DriverInputs {
    /// Steering fraction of full lock (`-1.0..=1.0`, native left-positive).
    #[serde(default)]
    pub steer: f32,
    /// Throttle (`-1.0..=1.0`, signed in case reverse uses negative throttle).
    #[serde(default)]
    pub throttle: f32,
    /// Service brake (`0.0..=1.0`).
    #[serde(default)]
    pub brake: f32,
    /// Handbrake engaged.
    #[serde(default)]
    pub handbrake: bool,
}

impl DriverInputs {
    fn clamp_unit(v: f32, lo: f32, hi: f32) -> f32 {
        if v.is_finite() { v.clamp(lo, hi) } else { 0.0 }
    }

    /// Quantizes the four controls into 4 wire bytes:
    /// `[steer: i8 (-127..=127), throttle: i8 (-127..=127), brake: u8 (0..=255), flags (bit 0 = handbrake)]`.
    pub fn to_bytes(self) -> [u8; 4] {
        let steer = (Self::clamp_unit(self.steer, -1.0, 1.0) * 127.0).round() as i8 as u8;
        let throttle = (Self::clamp_unit(self.throttle, -1.0, 1.0) * 127.0).round() as i8 as u8;
        [steer, throttle, self.brake_byte(), u8::from(self.handbrake)]
    }

    /// The service brake as it goes on the wire (`0..=255`). Decoding and
    /// re-quantizing gives the same byte back, so sender and receivers that
    /// compare this agree on a threshold.
    pub fn brake_byte(self) -> u8 {
        (Self::clamp_unit(self.brake, 0.0, 1.0) * 255.0).round() as u8
    }

    /// Decodes the 4 wire bytes back into clamped [`DriverInputs`].
    pub fn from_bytes(b: [u8; 4]) -> Self {
        Self {
            steer: (f32::from(b[0] as i8) / 127.0).clamp(-1.0, 1.0),
            throttle: (f32::from(b[1] as i8) / 127.0).clamp(-1.0, 1.0),
            brake: f32::from(b[2]) / 255.0,
            handbrake: b[3] & 1 != 0,
        }
    }
}

/// A player's state as sent 20 times a second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayerState {
    /// The sender's count, to drop old ones.
    pub seq: u32,
    /// The sender's clock (ms) when this was its state: receivers play
    /// states back on it, not on when they came.
    pub time: u32,
    /// The ped's place, or its vehicle's when in one.
    pub pos: [f32; 3],
    /// Degrees, the ped's or its vehicle's.
    pub heading: f32,
    /// Metres a second.
    pub speed: f32,
    /// Its velocity (m/s): the vehicle's when in one, else the ped's.
    pub velocity: [f32; 3],
    pub health: i16,
    /// [`flags`] bits: movement state, in a vehicle, driving.
    pub flags: u16,
    /// The weapon in hand (a 64-bit hash), 0 for none known.
    pub weapon: u64,
    /// The vehicle's model if in one, else 0.
    pub vehicle: u64,
    /// Exact registered vehicle carrying this player. Zero is legacy/no registered vehicle.
    pub seat_parent: u32,
    /// The ped's own model (0: the receiver picks).
    pub model: u64,
    /// The vehicle's pitch and roll in degrees when in one (its heading is
    /// [`heading`](Self::heading)), else zero.
    pub pitch: f32,
    pub roll: f32,
    /// The seat in the vehicle: -1 the driver's, 0 and up passengers'; [`NO_SEAT`] on foot.
    pub seat: i8,
    /// Where the player aims, in the world, while [`flags::AIMING`] or
    /// [`flags::SHOOTING`] is on; else zero.
    pub aim: [f32; 3],
    /// The vehicle's open doors, a bit each (door 0 is bit 0); the driver's to send.
    pub doors: u8,
    /// Real driver controls read from a Road/Bike vehicle's control component;
    /// `None` from older builds, on foot, or for aircraft/boats.
    pub driver_inputs: Option<DriverInputs>,
    /// Vehicle lights, indicators/hazards, siren level, and horn; `Some` when the
    /// sender carries the `"VL01"` extension (including all-off), `None` on foot or
    /// from an older build that omits it.
    pub lights: Option<VehicleLights>,
    /// The armour the game says the player wears (its own number, 0 when none),
    /// in the `"AR01"` extension; `None` from an older build.
    pub armour: Option<f32>,
    /// The state of the phone in the player's hand while it is out (the
    /// game's `_GET_MOBILE_PHONE_STATE_FOR_PED`), in the `"PH01"` extension,
    /// last; `None` when it is away, and from a game or server without
    /// [`crate::world::PHONE_HELD`]. Only [`phone_state_known`] values are read.
    pub phone: Option<i8>,
}

/// The phone states a reader takes from `"PH01"` (seen in the game, build
/// 194): 9 home or an app, 13 the camera, 5 and 14 putting it away, 0 a call
/// starting, 4 a call. Away (-1) is no extension. Others are not read, so a
/// sender cannot make others' games put a state on a copy that no game
/// showed.
pub fn phone_state_known(state: i8) -> bool {
    matches!(state, 0 | 4 | 5 | 9 | 13 | 14)
}

/// Maximum emergency siren level (`0..=5`).
pub const MAX_SIREN_LEVEL: u8 = 5;

/// Discrete vehicle lighting, emergency siren, and horn state carried alongside
/// [`PlayerState`]. Sent by the vehicle's driver (or owner during post-exit
/// grace); older builds omit and ignore it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct VehicleLights {
    /// Bit flags from [`light_flags`].
    #[serde(default)]
    pub flags: u8,
    /// Emergency siren level (`0..=5`, clamped on decode).
    #[serde(default)]
    pub siren: u8,
}

impl VehicleLights {
    /// Whether any light, indicator, siren, or horn state is active.
    #[inline]
    pub const fn is_active(self) -> bool {
        self.flags != 0 || self.siren != 0
    }

    /// Clears reserved flag bits and clamps [`Self::siren`] to `0..=MAX_SIREN_LEVEL`.
    #[inline]
    pub const fn sanitized(self) -> Self {
        let siren = if self.siren > MAX_SIREN_LEVEL { MAX_SIREN_LEVEL } else { self.siren };
        Self { flags: self.flags & light_flags::ALL, siren }
    }
}

/// [`VehicleLights::flags`] bits.
pub mod light_flags {
    /// Headlights (low beam) on.
    pub const HEADLIGHTS: u8 = 1 << 0;
    /// High beams (fullbeam) on.
    pub const HIGH_BEAMS: u8 = 1 << 1;
    /// Brake lights on.
    pub const BRAKE_LIGHTS: u8 = 1 << 2;
    /// Left turn indicator on (with [`INDICATOR_RIGHT`] = hazards).
    pub const INDICATOR_LEFT: u8 = 1 << 3;
    /// Right turn indicator on (with [`INDICATOR_LEFT`] = hazards).
    pub const INDICATOR_RIGHT: u8 = 1 << 4;
    /// Emergency siren active (level is [`super::VehicleLights::siren`]).
    pub const SIREN: u8 = 1 << 5;
    /// Driver pressing horn.
    pub const HORN: u8 = 1 << 6;
    pub const ALL: u8 =
        HEADLIGHTS | HIGH_BEAMS | BRAKE_LIGHTS | INDICATOR_LEFT | INDICATOR_RIGHT | SIREN | HORN;
}

/// [`PlayerState::seat`] on foot.
pub const NO_SEAT: i8 = -128;
/// Receiver must wait, not search by model. Never resolves to a local handle.
pub const UNRESOLVED_SEAT_PARENT:u32 = u32::MAX;

impl Default for PlayerState {
    fn default() -> Self {
        PlayerState {
            seq: 0,
            time: 0,
            pos: [0.0; 3],
            heading: 0.0,
            speed: 0.0,
            velocity: [0.0; 3],
            health: 0,
            flags: 0,
            weapon: 0,
            vehicle: 0,
            seat_parent: 0,
            model: 0,
            pitch: 0.0,
            roll: 0.0,
            seat: NO_SEAT,
            aim: [0.0; 3],
            doors: 0,
            driver_inputs: None,
            lights: None,
            armour: None,
            phone: None,
        }
    }
}

/// [`PlayerState::flags`] bits.
pub mod flags {
    pub const WALKING: u16 = 1;
    pub const RUNNING: u16 = 2;
    pub const SPRINTING: u16 = 4;
    pub const IN_VEHICLE: u16 = 8;
    /// In a vehicle, in the driver's seat: the vehicle's state is this player's to send.
    pub const DRIVER: u16 = 16;
    /// Mid-jump (a receiver starts a jump when this turns on).
    pub const JUMPING: u16 = 32;
    /// Crouched, sneaking.
    pub const CROUCHING: u16 = 64;
    /// Dead, until respawned.
    pub const DEAD: u16 = 128;
    /// Ragdolled (knocked over, falling, thrown): clones are left to physics.
    pub const RAGDOLL: u16 = 256;
    /// Aiming a weapon at [`super::PlayerState::aim`].
    pub const AIMING: u16 = 512;
    /// Firing (at [`super::PlayerState::aim`]).
    pub const SHOOTING: u16 = 1024;
    /// Reloading (a receiver starts a reload when this turns on).
    pub const RELOADING: u16 = 2048;
    /// The vehicle's engine runs; the driver's to send.
    pub const ENGINE: u16 = 4096;
    /// Climbing a ledge or obstacle (`TASK_CLIMB` on rising edge).
    pub const CLIMBING: u16 = 8192;
    /// Vaulting a low obstacle (`TASK_CLIMB` on rising edge).
    pub const VAULTING: u16 = 16384;
    /// Airborne (jumping, falling or off the ground).
    pub const IN_AIR: u16 = 32768;
}

/// An unreliable message.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Datagram {
    /// A player's state; `from` is 0 when a client sends it (the server
    /// puts the sender in when passing it on).
    State { from: u32, state: PlayerState },
    /// A ping of the server itself, echoed back as it is.
    Echo { nonce: u64, sent_micros: u64 },
    /// A shared object's state from its owner (the server passes on only
    /// the owner's): place, heading, velocity, pitch and roll.
    Object { id: u32, state: PlayerState },
}

/// A player's body pose, as a datagram of its own: its tag, who (0 from a
/// client; the server puts the sender in), a count, then bytes only the
/// games read. Peers that do not know the tag drop it.
const POSE: u8 = 4;
/// The most pose bytes: with the header, inside one datagram.
pub const MAX_POSE: usize = 1100;

pub fn encode_pose(from: u32, seq: u32, pose: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(9 + pose.len());
    b.push(POSE);
    b.extend_from_slice(&from.to_le_bytes());
    b.extend_from_slice(&seq.to_le_bytes());
    b.extend_from_slice(pose);
    b
}

/// `(from, seq, pose)` of a pose datagram.
pub fn decode_pose(b: &[u8]) -> Option<(u32, u32, &[u8])> {
    if *b.first()? != POSE || b.len() > 9 + MAX_POSE {
        return None;
    }
    let u32_at = |i: usize| Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?));
    Some((u32_at(1)?, u32_at(5)?, &b[9..]))
}

/// A shared ped's pose, keyed by object id instead of player id.
pub const OBJECT_POSE: u8 = 6;

pub fn encode_object_pose(id: u32, seq: u32, pose: &[u8]) -> Vec<u8> {
    assert!(pose.len() <= MAX_POSE);
    let mut b = Vec::with_capacity(9 + pose.len());
    b.push(OBJECT_POSE);
    b.extend_from_slice(&id.to_le_bytes());
    b.extend_from_slice(&seq.to_le_bytes());
    b.extend_from_slice(pose);
    b
}

/// `(id, seq, pose)` of a shared ped's pose datagram.
pub fn decode_object_pose(b: &[u8]) -> Option<(u32, u32, &[u8])> {
    if *b.first()? != OBJECT_POSE || b.len() > 9 + MAX_POSE {
        return None;
    }
    let u32_at = |i: usize| Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?));
    Some((u32_at(1)?, u32_at(5)?, &b[9..]))
}

/// A vehicle's car radio state, as a datagram of its own: tag, target kind
/// (0: player's car, 1: shared vehicle), target id (0 from a client for its
/// own player; the server puts the sender in), a count, and the radio fields.
/// Peers that do not know the tag drop it.
pub const RADIO: u8 = 7;
/// Fixed header + payload length of a car radio datagram.
pub const RADIO_LEN: usize = 27;
/// Maximum accepted car radio datagram length (allows trailing extensions).
pub const MAX_RADIO: usize = 64;
/// Tag of the trailing extension the server puts on a relayed shared vehicle
/// radio datagram: tag, length 8, the owner it came from and its
/// [`NetObject::owner_epoch`]. Extensions follow the fixed part as tag,
/// length, bytes; decoders skip tags they do not know.
pub const RADIO_EXT_OWNER: u8 = 1;
/// Upper bound (ms) on a valid track playback timestamp (1 hour).
pub const MAX_RADIO_TRACK_TIME_MS: u32 = 3_600_000;
/// [`VehicleRadio::flags`] bit: car radio is powered on.
pub const RADIO_ENABLED: u8 = 1 << 0;
/// [`VehicleRadio::flags`] bit: track fields are valid (music track playing).
pub const RADIO_HAS_TRACK: u8 = 1 << 1;

/// Car radio state for a driven or shared vehicle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VehicleRadio {
    pub flags: u8,
    pub station_hash: u32,
    pub track_list_hash: u32,
    pub track_sound_hash: u32,
    pub track_time_ms: u32,
}

impl VehicleRadio {
    #[inline]
    pub const fn enabled(self) -> bool {
        self.flags & RADIO_ENABLED != 0
    }

    #[inline]
    pub const fn has_track(self) -> bool {
        self.flags & RADIO_HAS_TRACK != 0
    }

    /// Whether a track timestamp is within a sane bound (`<= 1 h`).
    #[inline]
    pub const fn track_time_valid(self) -> bool {
        !self.has_track() || self.track_time_ms <= MAX_RADIO_TRACK_TIME_MS
    }
}

pub fn encode_radio(target: EntityRef, seq: u32, radio: VehicleRadio) -> Vec<u8> {
    let (kind, id) = match target {
        EntityRef::Player(id) => (0u8, id),
        EntityRef::Object(id) => (1u8, id),
    };
    let mut b = Vec::with_capacity(RADIO_LEN);
    b.push(RADIO);
    b.push(kind);
    b.extend_from_slice(&id.to_le_bytes());
    b.extend_from_slice(&seq.to_le_bytes());
    b.push(radio.flags);
    b.extend_from_slice(&radio.station_hash.to_le_bytes());
    b.extend_from_slice(&radio.track_list_hash.to_le_bytes());
    b.extend_from_slice(&radio.track_sound_hash.to_le_bytes());
    b.extend_from_slice(&radio.track_time_ms.to_le_bytes());
    b
}

/// [`encode_radio`] with the owner the server took it from and that owner's
/// epoch, as a trailing [`RADIO_EXT_OWNER`] extension.
pub fn encode_radio_owned(target: EntityRef, seq: u32, radio: VehicleRadio, owner: u32, epoch: u32) -> Vec<u8> {
    let mut b = encode_radio(target, seq, radio);
    b.push(RADIO_EXT_OWNER);
    b.push(8);
    b.extend_from_slice(&owner.to_le_bytes());
    b.extend_from_slice(&epoch.to_le_bytes());
    b
}

/// `(owner, epoch)` stamped on a car radio datagram, if it has a well-formed
/// stamp.
pub fn radio_owner(b: &[u8]) -> Option<(u32, u32)> {
    decode_radio(b)?;
    let mut ext = &b[RADIO_LEN..];
    while let [tag, len, rest @ ..] = ext {
        let body = rest.get(..usize::from(*len))?;
        if *tag == RADIO_EXT_OWNER {
            let body: [u8; 8] = body.try_into().ok()?;
            let u32_at = |i: usize| u32::from_le_bytes([body[i], body[i + 1], body[i + 2], body[i + 3]]);
            return Some((u32_at(0), u32_at(4)));
        }
        ext = &rest[body.len()..];
    }
    None
}

/// `(target, seq, radio)` of a car radio datagram. Ignores trailing bytes up to
/// [`MAX_RADIO`] for forward compatibility.
pub fn decode_radio(b: &[u8]) -> Option<(EntityRef, u32, VehicleRadio)> {
    if *b.first()? != RADIO || b.len() < RADIO_LEN || b.len() > MAX_RADIO {
        return None;
    }
    let u32_at = |i: usize| Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?));
    let id = u32_at(2)?;
    let target = match *b.get(1)? {
        0 => EntityRef::Player(id),
        1 => EntityRef::Object(id),
        _ => return None,
    };
    Some((
        target,
        u32_at(6)?,
        VehicleRadio {
            flags: *b.get(10)?,
            station_hash: u32_at(11)?,
            track_list_hash: u32_at(15)?,
            track_sound_hash: u32_at(19)?,
            track_time_ms: u32_at(23)?,
        },
    ))
}

/// The station a car radio datagram names for a car tuned to the server's own
/// radio station (`joaat("fastermp_server_station")`): no station of the
/// game's has this hash. A game that knows it turns the game's own radio off on
/// that car and plays the server's station from the car instead; an older one
/// finds no such station and leaves the car's radio as it is.
pub const SERVER_STATION_HASH: u32 = 0x5A01_52B8;

/// 20 ms of the server's own radio station, as a datagram of its own: tag, a
/// count, then one Opus packet as a compact voice frame has it
/// ([`OPUS_VOICE_MARKER`] and the packet, 48 kHz mono). Only a server sends
/// one, and only to a game that offered [`crate::world::STATION_AUDIO`]. Peers
/// that do not know the tag drop it.
const STATION_AUDIO: u8 = 9;

/// A frame of the server's station (see [`STATION_AUDIO`]). `opus` is one
/// packet of 1 to [`MAX_OPUS_VOICE`] bytes.
pub fn encode_station_audio(seq: u32, opus: &[u8]) -> Vec<u8> {
    assert!((1..=MAX_OPUS_VOICE).contains(&opus.len()));
    let mut b = Vec::with_capacity(6 + opus.len());
    b.push(STATION_AUDIO);
    b.extend_from_slice(&seq.to_le_bytes());
    b.push(OPUS_VOICE_MARKER);
    b.extend_from_slice(opus);
    b
}

/// `(seq, opus packet)` of a station audio datagram.
pub fn decode_station_audio(b: &[u8]) -> Option<(u32, &[u8])> {
    if *b.first()? != STATION_AUDIO {
        return None;
    }
    let seq = u32::from_le_bytes(b.get(1..5)?.try_into().ok()?);
    Some((seq, compact_voice(b.get(5..)?)?))
}

/// A 20 ms frame of a player's voice, as a datagram of its own, laid out as a
/// pose is: tag, who (0 from a client), a count, then the codec's bytes
/// (`mods/sixm/VOICE.md`). Peers that do not know the tag drop it.
const VOICE: u8 = 5;
/// A voice frame sent while the player holds their Radio key: tag 5's layout
/// under its own tag, client to server only. The server relays it as tag 5.
/// A server that does not know the tag drops it.
const VOICE_RADIO: u8 = 8;
/// A voice frame sent while the player holds their second Radio key: tag 5's
/// layout under its own tag, as [`VOICE_RADIO`] is. Client to server only, and
/// only where both sides offered [`crate::world::RADIO2_VOICE`]; the server
/// relays it as tag 5. A server that does not know the tag drops it.
const VOICE_RADIO2: u8 = 10;
/// Which Radio key a voice frame was sent with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceKey {
    Radio,
    Radio2,
}
/// A voice frame as a listener hears it over a channel with a sound of its own: tag 5's
/// layout with one byte more, the [`VoiceEffect`], before the codec's bytes. Server to
/// client only, and only to a game that offered [`crate::world::VOICE_EFFECTS`]; any other
/// game gets the frame as tag 5. A game that does not know the effect byte plays it plain.
const VOICE_HEARD: u8 = 11;
/// The sound a listener gives a voice frame, from the channel that carried it to them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceEffect {
    /// A `"radio"` or `"radio2"` channel, the talker holding its key.
    Radio = 1,
    /// A `"phone"` channel.
    Phone = 2,
}
pub const MAX_VOICE: usize = 400;
pub const LEGACY_VOICE_LEN: usize = 161;
pub const LEGACY_VOICE_MARKER: u8 = 0x61;
pub const OPUS_VOICE_MARKER: u8 = 0x62;
pub const MAX_OPUS_VOICE: usize = 180;

pub fn voice_extension(frame: &[u8]) -> Option<(&[u8], &[u8])> {
    if frame.first() != Some(&LEGACY_VOICE_MARKER)
        || frame.get(LEGACY_VOICE_LEN) != Some(&OPUS_VOICE_MARKER) { return None; }
    let opus = &frame[LEGACY_VOICE_LEN + 1..];
    (1..=MAX_OPUS_VOICE).contains(&opus.len()).then_some((&frame[..LEGACY_VOICE_LEN], opus))
}

/// The Opus packet of a compact voice frame: [`OPUS_VOICE_MARKER`] and the packet, without
/// the 8 kHz prefix. Only a server sends one, to a game that agreed to
/// [`crate::world::COMPACT_VOICE`]; it is the tail of a [`voice_extension`] frame.
pub fn compact_voice(frame: &[u8]) -> Option<&[u8]> {
    let opus = frame.strip_prefix(&[OPUS_VOICE_MARKER])?;
    (1..=MAX_OPUS_VOICE).contains(&opus.len()).then_some(opus)
}

pub fn encode_voice(from: u32, seq: u32, frame: &[u8]) -> Vec<u8> {
    let mut b = vec![VOICE];
    b.extend_from_slice(&from.to_le_bytes());
    b.extend_from_slice(&seq.to_le_bytes());
    b.extend_from_slice(frame);
    b
}

/// A frame of voice sent while the Radio key is held (see [`VOICE_RADIO`]).
pub fn encode_voice_radio(from: u32, seq: u32, frame: &[u8]) -> Vec<u8> {
    let mut b = encode_voice(from, seq, frame);
    b[0] = VOICE_RADIO;
    b
}

/// A frame of voice sent while the second Radio key is held (see [`VOICE_RADIO2`]).
pub fn encode_voice_radio2(from: u32, seq: u32, frame: &[u8]) -> Vec<u8> {
    let mut b = encode_voice(from, seq, frame);
    b[0] = VOICE_RADIO2;
    b
}

/// A frame of player `from`'s voice for a listener who hears it with `effect`: tag 5 for
/// none, else [`VOICE_HEARD`].
pub fn encode_voice_heard(from: u32, seq: u32, frame: &[u8], effect: Option<VoiceEffect>) -> Vec<u8> {
    let Some(effect) = effect else { return encode_voice(from, seq, frame) };
    let mut b = Vec::with_capacity(10 + frame.len());
    b.push(VOICE_HEARD);
    b.extend_from_slice(&from.to_le_bytes());
    b.extend_from_slice(&seq.to_le_bytes());
    b.push(effect as u8);
    b.extend_from_slice(frame);
    b
}

/// `(from, seq, frame, effect)` of a voice datagram a server sent: tag 5 (no effect) or
/// [`VOICE_HEARD`]. An effect byte this game does not know is none.
pub fn decode_voice_heard(b: &[u8]) -> Option<(u32, u32, &[u8], Option<VoiceEffect>)> {
    if b.first() != Some(&VOICE_HEARD) {
        return decode_voice(b).map(|(from, seq, frame)| (from, seq, frame, None));
    }
    let effect = match *b.get(9)? {
        1 => Some(VoiceEffect::Radio),
        2 => Some(VoiceEffect::Phone),
        _ => None,
    };
    voice_tagged(b, VOICE_HEARD, 10).map(|(from, seq, frame)| (from, seq, frame, effect))
}

/// `(key, seq, frame)` of a voice datagram a client sent: `key` is the Radio key
/// it was sent with, none for a plain frame. What [`decode_voice`] reads is never radio.
pub fn decode_voice_marked(b: &[u8]) -> Option<(Option<VoiceKey>, u32, &[u8])> {
    let (key, tag) = match *b.first()? {
        VOICE_RADIO => (Some(VoiceKey::Radio), VOICE_RADIO),
        VOICE_RADIO2 => (Some(VoiceKey::Radio2), VOICE_RADIO2),
        _ => (None, VOICE),
    };
    voice_tagged(b, tag, 9).map(|(_, seq, frame)| (key, seq, frame))
}

/// `(from, seq, frame)` of a voice datagram.
pub fn decode_voice(b: &[u8]) -> Option<(u32, u32, &[u8])> {
    voice_tagged(b, VOICE, 9)
}

/// Who, count and codec's bytes of a voice datagram whose header (tag, who, count, and any
/// more) is `head` bytes long.
fn voice_tagged(b: &[u8], tag: u8, head: usize) -> Option<(u32, u32, &[u8])> {
    if *b.first()? != tag || b.len() > head + MAX_VOICE {
        return None;
    }
    let u32_at = |i: usize| Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?));
    Some((u32_at(1)?, u32_at(5)?, b.get(head..)?))
}

const STATE: u8 = 1;
const ECHO: u8 = 2;
const OBJECT: u8 = 3;
const STATE_LEN: usize = 1 + 4 + 4 + 4 + 12 + 4 + 4 + 12 + 2 + 2 + 8 + 8 + 8 + 4 + 4 + 1 + 12 + 1;

impl Datagram {
    pub fn encode(&self) -> Vec<u8> {
        let capacity = match *self {
            Datagram::Echo { .. } => 17,
            Datagram::State { state: s, .. } | Datagram::Object { state: s, .. } => {
                let parent = matches!(self, Datagram::State { .. }) && s.seat_parent != 0
                    && s.vehicle != 0 && s.flags & flags::IN_VEHICLE != 0 && s.seat >= -1;
                STATE_LEN + 8 * usize::from(parent)
                    + 8 * usize::from(s.driver_inputs.is_some() && s.vehicle != 0)
                    + 6 * usize::from(s.lights.is_some())
                    + 8 * usize::from(s.armour.is_some())
                    + 5 * usize::from(s.phone.is_some())
            }
        };
        let mut b = Vec::with_capacity(capacity);
        match *self {
            Datagram::State { from: who, state: s } | Datagram::Object { id: who, state: s } => {
                b.push(if matches!(self, Datagram::Object { .. }) { OBJECT } else { STATE });
                b.extend_from_slice(&who.to_le_bytes());
                b.extend_from_slice(&s.seq.to_le_bytes());
                b.extend_from_slice(&s.time.to_le_bytes());
                for v in s.pos {
                    b.extend_from_slice(&v.to_le_bytes());
                }
                b.extend_from_slice(&s.heading.to_le_bytes());
                b.extend_from_slice(&s.speed.to_le_bytes());
                for v in s.velocity {
                    b.extend_from_slice(&v.to_le_bytes());
                }
                b.extend_from_slice(&s.health.to_le_bytes());
                b.extend_from_slice(&s.flags.to_le_bytes());
                b.extend_from_slice(&s.weapon.to_le_bytes());
                b.extend_from_slice(&s.vehicle.to_le_bytes());
                b.extend_from_slice(&s.model.to_le_bytes());
                b.extend_from_slice(&s.pitch.to_le_bytes());
                b.extend_from_slice(&s.roll.to_le_bytes());
                b.push(s.seat as u8);
                for v in s.aim {
                    b.extend_from_slice(&v.to_le_bytes());
                }
                b.push(s.doors);
                // Old p11 readers consume the fixed prefix (plus SP01 at STATE_LEN);
                // an old relay drops trailing extensions. Keep SP01 first so old
                // builds continue reading seat_parent at STATE_LEN.
                if matches!(self, Datagram::State { .. }) && s.seat_parent != 0
                    && s.vehicle != 0 && s.flags & flags::IN_VEHICLE != 0 && s.seat >= -1 {
                    b.extend_from_slice(b"SP01");
                    b.extend_from_slice(&s.seat_parent.to_le_bytes());
                }
                if let Some(inputs) = s.driver_inputs && s.vehicle != 0 {
                    b.extend_from_slice(b"DI01");
                    b.extend_from_slice(&inputs.to_bytes());
                }
                if let Some(lights) = s.lights {
                    let lights = lights.sanitized();
                    b.extend_from_slice(b"VL01");
                    b.push(lights.flags);
                    b.push(lights.siren);
                }
                if let Some(armour) = s.armour {
                    b.extend_from_slice(b"AR01");
                    b.extend_from_slice(&armour.to_le_bytes());
                }
                // Last: a reader that stops at a tag it does not know has
                // read every older extension by then.
                if let Some(phone) = s.phone.filter(|p| phone_state_known(*p))
                    && matches!(self, Datagram::State { .. })
                {
                    b.extend_from_slice(b"PH01");
                    b.push(phone as u8);
                }
            }
            Datagram::Echo { nonce, sent_micros } => {
                b.push(ECHO);
                b.extend_from_slice(&nonce.to_le_bytes());
                b.extend_from_slice(&sent_micros.to_le_bytes());
            }
        }
        b
    }

    pub fn decode(b: &[u8]) -> Option<Datagram> {
        let u32_at = |i: usize| Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?));
        let f32_at = |i: usize| u32_at(i).map(f32::from_bits);
        let u16_at = |i: usize| Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?));
        let u64_at = |i: usize| Some(u64::from_le_bytes(b.get(i..i + 8)?.try_into().ok()?));
        let tag = *b.first()?;
        match tag {
            STATE | OBJECT if b.len() >= STATE_LEN => {
                let state_flags = u16_at(47)?;
                let vehicle = u64_at(57)?;
                let seat = *b.get(81)? as i8;
                let mut seat_parent = 0;
                let mut driver_inputs = None;
                let mut lights = None;
                let mut armour = None;
                let mut phone = None;
                let mut tail = &b[STATE_LEN..];
                while tail.len() >= 4 {
                    match &tail[..4] {
                        b"SP01" => {
                            if tag == STATE && vehicle != 0 && state_flags & flags::IN_VEHICLE != 0 && seat >= -1 {
                                if tail.len() < 8 { return None; }
                                seat_parent = u32::from_le_bytes(tail[4..8].try_into().ok()?);
                                tail = &tail[8..];
                            } else if tail.len() >= 8 {
                                tail = &tail[8..];
                            } else {
                                break;
                            }
                        }
                        b"DI01" => {
                            if tail.len() < 8 { return None; }
                            if vehicle != 0 {
                                driver_inputs = Some(DriverInputs::from_bytes([tail[4], tail[5], tail[6], tail[7]]));
                            }
                            tail = &tail[8..];
                        }
                        b"VL01" => {
                            if tail.len() < 6 { return None; }
                            lights = Some(VehicleLights { flags: tail[4], siren: tail[5] }.sanitized());
                            tail = &tail[6..];
                        }
                        b"AR01" => {
                            if tail.len() < 8 {
                                return None;
                            }
                            let value = f32::from_le_bytes(tail[4..8].try_into().ok()?);
                            armour = Some(if value.is_finite() {
                                value.max(0.0)
                            } else {
                                0.0
                            });
                            tail = &tail[8..];
                        }
                        b"PH01" => {
                            if tail.len() < 5 {
                                return None;
                            }
                            let state = tail[4] as i8;
                            phone = (tag == STATE && phone_state_known(state)).then_some(state);
                            tail = &tail[5..];
                        }
                        _ => break,
                    }
                }
                let state = PlayerState {
                    seq: u32_at(5)?,
                    time: u32_at(9)?,
                    pos: [f32_at(13)?, f32_at(17)?, f32_at(21)?],
                    heading: f32_at(25)?,
                    speed: f32_at(29)?,
                    velocity: [f32_at(33)?, f32_at(37)?, f32_at(41)?],
                    health: u16_at(45)? as i16,
                    flags: state_flags,
                    weapon: u64_at(49)?,
                    vehicle,
                    model: u64_at(65)?,
                    pitch: f32_at(73)?,
                    roll: f32_at(77)?,
                    seat,
                    aim: [f32_at(82)?, f32_at(86)?, f32_at(90)?],
                    doors: *b.get(94)?,
                    seat_parent,
                    driver_inputs,
                    lights,
                    armour,
                    phone,
                };
                let who = u32_at(1)?;
                Some(if tag == OBJECT { Datagram::Object { id: who, state } } else { Datagram::State { from: who, state } })
            }
            ECHO => Some(Datagram::Echo { nonce: u64_at(1)?, sent_micros: u64_at(9)? }),
            _ => None,
        }
    }

    /// The same datagram with the sender put in (the server's job).
    pub fn from_player(self, id: u32) -> Datagram {
        match self {
            Datagram::State { state, .. } => Datagram::State { from: id, state },
            other => other,
        }
    }
}

/// Writes one reliable message.
pub async fn write_msg<T: Serialize>(send: &mut quinn::SendStream, msg: &T) -> Result<(), crate::Error> {
    write_msg_within(send, msg, MAX_MESSAGE).await
}

pub(crate) fn checked_body<T: Serialize>(msg: &T, limit: usize) -> Result<Vec<u8>, crate::Error> {
    let body = serde_json::to_vec(msg)?;
    if body.len() > limit {
        // The serde tag comes first. Never log the contents of a message.
        let kind = body.strip_prefix(b"{\"t\":\"").or_else(|| body.strip_prefix(b"{\"say\":\""))
            .and_then(|s| s.split(|&b| b == b'"').next()).and_then(|s| std::str::from_utf8(s).ok())
            .filter(|s| s.len() <= 48 && s.bytes().all(|c| c.is_ascii_lowercase() || c == b'_'))
            .unwrap_or(std::any::type_name::<T>());
        let reason = format!("refusing {kind}: {} bytes (limit {limit})", body.len());
        eprintln!("{reason}");
        return Err(crate::Error::Protocol(reason));
    }
    Ok(body)
}

/// The separate unidirectional bundle stream has its own reader limit.
pub(crate) async fn write_msg_within<T: Serialize>(send: &mut quinn::SendStream, msg: &T, limit: usize) -> Result<(), crate::Error> {
    let body = checked_body(msg, limit)?;
    send.write_all(&(body.len() as u32).to_le_bytes()).await.map_err(|e| crate::Error::Io(e.to_string()))?;
    send.write_all(&body).await.map_err(|e| crate::Error::Io(e.to_string()))?;
    Ok(())
}

/// Reads `recv`'s messages one after another on a task of their own, into
/// a channel: what a `select!` loop waits on. (`read_msg` itself is not
/// cancel-safe: dropped half-way, as a `select!` drops the branches that
/// lose, it leaves the stream mid-message and the next read takes body
/// bytes for a length.) The channel ends after the stream's end or an error,
/// which it gives as the last item.
pub fn reader<T: for<'de> Deserialize<'de> + Send + 'static>(
    recv: quinn::RecvStream,
) -> tokio::sync::mpsc::UnboundedReceiver<Result<Option<T>, crate::Error>> {
    filtered_reader(recv, |_, _| true)
}

fn within_looks_budget(msg: &ClientMsg, bytes: usize, bits: u32) -> bool {
    match msg {
        ClientMsg::VehicleLooks { looks, .. } => bytes <= LOOK_BODY && looks.parts.len() <= parts_limit(bits),
        _ => true,
    }
}

fn filtered_reader<T: for<'de> Deserialize<'de> + Send + 'static>(
    mut recv: quinn::RecvStream, accept: impl Fn(&T, usize) -> bool + Send + 'static,
) -> tokio::sync::mpsc::UnboundedReceiver<Result<Option<T>, crate::Error>> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let msg = match read_sized::<T>(&mut recv, MAX_MESSAGE).await {
                Ok(Some((m, bytes))) if !accept(&m, bytes) => continue,
                other => other.map(|m| m.map(|(value, _)| value)),
            };
            let last = !matches!(msg, Ok(Some(_)));
            if tx.send(msg).is_err() || last {
                break;
            }
        }
    });
    rx
}

/// A reliable reader of a client's messages with bounded decoded read-ahead,
/// dropping car looks beyond what was agreed (`bits`).
pub(crate) fn bounded_client_reader(
    recv: quinn::RecvStream,
    bits: u32,
    capacity: usize,
) -> tokio::sync::mpsc::Receiver<Result<Option<ClientMsg>, crate::Error>> {
    bounded_filtered_reader(recv, capacity, move |msg, bytes| within_looks_budget(msg, bytes, bits))
}

fn bounded_filtered_reader<T: for<'de> Deserialize<'de> + Send + 'static>(
    mut recv: quinn::RecvStream,
    capacity: usize,
    accept: impl Fn(&T, usize) -> bool + Send + 'static,
) -> tokio::sync::mpsc::Receiver<Result<Option<T>, crate::Error>> {
    let (tx, rx) = tokio::sync::mpsc::channel(capacity);
    tokio::spawn(async move {
        loop {
            let msg = match read_sized::<T>(&mut recv, MAX_MESSAGE).await {
                Ok(Some((m, bytes))) if !accept(&m, bytes) => continue,
                other => other.map(|m| m.map(|(value, _)| value)),
            };
            let last = !matches!(msg, Ok(Some(_)));
            if tx.send(msg).await.is_err() || last {
                break;
            }
        }
    });
    rx
}

/// Reads one reliable message; `None` at the stream's end.
pub async fn read_msg<T: for<'de> Deserialize<'de>>(recv: &mut quinn::RecvStream) -> Result<Option<T>, crate::Error> {
    read_msg_within(recv, MAX_MESSAGE).await
}

/// [`read_msg`], of at most `most` bytes.
pub async fn read_msg_within<T: for<'de> Deserialize<'de>>(recv: &mut quinn::RecvStream, most: usize) -> Result<Option<T>, crate::Error> {
    Ok(read_sized::<T>(recv, most).await?.map(|(value, _)| value))
}

// Keep the actual frame length, including whitespace and ignored fields.
async fn read_sized<T: for<'de> Deserialize<'de>>(recv: &mut quinn::RecvStream, most: usize)
    -> Result<Option<(T, usize)>, crate::Error>
{
    let mut len = [0u8; 4];
    match recv.read_exact(&mut len).await {
        Ok(()) => {}
        Err(quinn::ReadExactError::FinishedEarly(_)) => return Ok(None),
        Err(e) => return Err(crate::Error::Io(e.to_string())),
    }
    let len = u32::from_le_bytes(len) as usize;
    if len > most {
        return Err(crate::Error::Protocol(format!("a message of {len} bytes")));
    }
    let mut body = vec![0u8; len];
    recv.read_exact(&mut body).await.map_err(|e| crate::Error::Io(e.to_string()))?;
    Ok(Some((serde_json::from_slice(&body)?, len)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_population_preserves_the_original_message_without_an_assignment() {
        let wire = br#"{"t":"population","leader":3,"followers":0}"#;
        let old = ServerMsg::Population { leader: Some(3), followers: 0, source: None, adjacent: vec![] };
        assert_eq!(serde_json::from_slice::<ServerMsg>(wire).unwrap(), old);
        assert_eq!(serde_json::to_vec(&old).unwrap(), wire);
        let shared = ServerMsg::Population { leader: Some(3), followers: 0, source: Some(8), adjacent: vec![11] };
        let bytes = serde_json::to_vec(&shared).unwrap();
        assert_eq!(serde_json::from_slice::<ServerMsg>(&bytes).unwrap(), shared);
    }

    #[test]
    fn parked_and_returned_vehicles_have_distinct_messages() {
        for (msg, json) in [
            (ServerMsg::PatrolParked { officer: 7, car: 8 }, r#"{"t":"patrol_parked","officer":7,"car":8}"#),
            (ServerMsg::PatrolReturn { officer: 7, car: 8 }, r#"{"t":"patrol_return","officer":7,"car":8}"#),
        ] {
            assert_eq!(serde_json::to_string(&msg).unwrap(), json);
            assert_eq!(serde_json::from_str::<ServerMsg>(json).unwrap(), msg);
        }
    }

    #[test]
    fn writer_counts_escaped_bytes_and_respects_each_reader_limit() {
        let msg = ServerMsg::Event { name: "notice".into(), args: vec!["\n".repeat(MAX_MESSAGE / 2).into()] };
        let n = serde_json::to_vec(&msg).unwrap().len();
        let error = checked_body(&msg, MAX_MESSAGE).unwrap_err().to_string();
        assert!(error.contains("event") && error.contains(&n.to_string()));
        assert_eq!(checked_body(&msg, n).unwrap().len(), n);
        let bundle = Bundle::new("large", vec![], [("client".into(), "x".repeat(MAX_MESSAGE))].into());
        assert!(checked_body(&bundle, MAX_MESSAGE).is_err());
        assert!(checked_body(&bundle, MAX_BUNDLE_MESSAGE).is_ok());
    }

    #[test]
    fn ordinary_challenge_and_proof_keep_the_old_wire_shape() {
        let challenge = serde_json::json!({"t":"challenge","nonce":"abc"});
        let proof = serde_json::json!({"t":"proof","signature":"abc"});
        let c: ServerMsg = serde_json::from_value(challenge.clone()).unwrap();
        let p: ClientMsg = serde_json::from_value(proof.clone()).unwrap();
        assert!(matches!(&c, ServerMsg::Challenge { fluxer_required: None, .. }));
        assert!(matches!(&p, ClientMsg::Proof { fluxer: None, .. }));
        assert_eq!(serde_json::to_value(c).unwrap(), challenge);
        assert_eq!(serde_json::to_value(p).unwrap(), proof);
    }

    #[test]
    fn hello_build_is_optional_in_both_directions_and_fits_the_limit() {
        #[derive(Deserialize)]
        #[serde(tag = "t", rename_all = "snake_case")]
        enum Legacy {
            Hello { name: String, key: String, version: u32, outfits: Option<bool>, street: Option<bool> },
        }
        let old = r#"{"t":"hello","name":"test","key":"key","version":11}"#;
        let msg: ClientMsg = serde_json::from_str(old).unwrap();
        assert!(matches!(msg, ClientMsg::Hello { build: None, mod_v1: None, .. }));
        assert!(serde_json::to_value(&msg).unwrap().get("build").is_none());

        // The longest names, and a Fluxer pass with the longest account.
        let account = crate::fluxer::Account {
            id: "9".repeat(20), username: "\u{1f600}".repeat(32),
            global_name: Some("\u{1f600}".repeat(32)), avatar: Some(format!("a_{}", "f".repeat(64))),
        };
        let issuer = crate::Identity::generate().unwrap();
        let pass = crate::fluxer::Pass::issue(&issuer, account, &"f".repeat(64), u64::MAX / 2);
        let msg = ClientMsg::Hello {
            name: "\u{1f600}".repeat(32), key: "f".repeat(64), version: VERSION,
            outfits: Some(true), street: Some(true), build: Some(u32::MAX), mod_v1: Some(1), things: None, fluxer: Some(pass), client: Some("x".repeat(64)),
        };
        let bytes = serde_json::to_vec(&msg).unwrap();
        assert!(bytes.len() <= MAX_HELLO && MAX_HELLO == 4096, "{} bytes", bytes.len());
        let Legacy::Hello { name, key, version, outfits, street } = serde_json::from_slice(&bytes).unwrap();
        assert_eq!((name, key, version, outfits, street), ("\u{1f600}".repeat(32), "f".repeat(64), 11, Some(true), Some(true)));
        assert_eq!(serde_json::from_slice::<ClientMsg>(&bytes).unwrap(), msg);
    }

    /// M15b51m: a Hello with a field this server doesn't know (the PS5 bridge's `client`) is still read.
    #[test]
    fn hello_with_an_unknown_field_is_accepted() {
        let j = r#"{"t":"hello","name":"Sam [PS5]","key":"ab","version":11,"build":199,"client":"sixm-ps5-bridge M15b51m","future":{"x":1}}"#;
        let msg: ClientMsg = serde_json::from_str(j).unwrap();
        assert!(matches!(msg, ClientMsg::Hello { ref name, build: Some(199), .. } if name == "Sam [PS5]"));
    }

    #[test]
    fn object_pose_round_trips_at_the_limit() {
        let pose = vec![0x5a; MAX_POSE];
        let mut b = encode_object_pose(0x1234_5678, 0x90ab_cdef, &pose);
        assert_eq!(&b[..9], &[6, 0x78, 0x56, 0x34, 0x12, 0xef, 0xcd, 0xab, 0x90]);
        assert_eq!(decode_object_pose(&b), Some((0x1234_5678, 0x90ab_cdef, pose.as_slice())));
        assert!(decode_object_pose(&b[..8]).is_none());
        b.push(0);
        assert!(decode_object_pose(&b).is_none());
    }

    #[test]
    fn object_pose_is_not_a_player_pose_or_state() {
        let b = encode_object_pose(7, 9, b"pose");
        assert!(decode_pose(&b).is_none());
        assert!(Datagram::decode(&b).is_none());
        assert!(decode_object_pose(&encode_pose(7, 9, b"pose")).is_none());
        let state = Datagram::Object { id: 7, state: PlayerState::default() };
        assert!(decode_object_pose(&state.encode()).is_none());
    }

    #[test]
    fn compact_voice_is_the_tail_of_a_dual_frame() {
        let mut dual = vec![128; LEGACY_VOICE_LEN];
        dual[0] = LEGACY_VOICE_MARKER;
        dual.extend([OPUS_VOICE_MARKER, 50, 60]);
        let (_, opus) = voice_extension(&dual).unwrap();
        assert_eq!(compact_voice(&dual[LEGACY_VOICE_LEN..]), Some(opus));
        assert_eq!(compact_voice(&dual), None, "a dual frame is not compact");
        assert_eq!(voice_extension(&dual[LEGACY_VOICE_LEN..]), None, "nor the other way");
        assert_eq!(compact_voice(&[OPUS_VOICE_MARKER]), None, "no packet");
        let mut long = vec![OPUS_VOICE_MARKER; 2 + MAX_OPUS_VOICE];
        assert_eq!(compact_voice(&long), None);
        long.pop();
        assert_eq!(compact_voice(&long).map(<[u8]>::len), Some(MAX_OPUS_VOICE));
        assert_eq!(compact_voice(&[]), None);
    }

    #[test]
    fn radio_round_trips_and_old_decoders_drop_it() {
        let radio = VehicleRadio {
            flags: RADIO_ENABLED | RADIO_HAS_TRACK,
            station_hash: 0x1122_3344,
            track_list_hash: 0x5566_7788,
            track_sound_hash: 0x99AA_BBCC,
            track_time_ms: 42_750,
        };
        for target in [EntityRef::Player(7), EntityRef::Object(99)] {
            let mut b = encode_radio(target, 123, radio);
            assert_eq!(b.len(), RADIO_LEN);
            assert_eq!(decode_radio(&b), Some((target, 123, radio)));
            // Legacy datagram decoders drop unknown tag 7 cleanly.
            assert!(Datagram::decode(&b).is_none());
            assert!(decode_pose(&b).is_none());
            assert!(decode_object_pose(&b).is_none());
            assert!(decode_voice(&b).is_none());
            // Truncation is rejected; bounded trailing bytes are accepted.
            assert!(decode_radio(&b[..RADIO_LEN - 1]).is_none());
            b.extend_from_slice(&[0xDE, 0xAD]);
            assert_eq!(decode_radio(&b), Some((target, 123, radio)));
            b.resize(MAX_RADIO + 1, 0);
            assert!(decode_radio(&b).is_none());
        }
        let mut bad_kind = encode_radio(EntityRef::Player(1), 1, radio);
        bad_kind[1] = 2;
        assert!(decode_radio(&bad_kind).is_none());
    }

    #[test]
    fn a_voice_frame_sent_with_the_radio_key_held_has_a_tag_of_its_own() {
        let frame = [0x61, 128, 7];
        let (plain, radio) = (encode_voice(0, 9, &frame), encode_voice_radio(0, 9, &frame));
        // The same layout under another tag.
        assert_eq!(plain[1..], radio[1..]);
        assert_ne!(plain[0], radio[0]);
        assert_eq!(decode_voice_marked(&plain), Some((None, 9, &frame[..])));
        assert_eq!(
            decode_voice_marked(&radio),
            Some((Some(VoiceKey::Radio), 9, &frame[..]))
        );
        // What the server relays, and what a listener reads, is tag 5 whatever was sent: never the radio tag.
        assert_eq!(decode_voice(&plain), Some((0, 9, &frame[..])));
        assert!(decode_voice(&radio).is_none());
        // A server before the tag drops it cleanly: no datagram decoder it has reads it.
        assert!(Datagram::decode(&radio).is_none());
        assert!(decode_pose(&radio).is_none());
        assert!(decode_object_pose(&radio).is_none());
        assert!(decode_radio(&radio).is_none());
        // Bounded as a plain frame is, and truncation is rejected.
        assert!(decode_voice_marked(&radio[..8]).is_none());
        assert!(decode_voice_marked(&encode_voice_radio(0, 1, &[0; MAX_VOICE + 1])).is_none());
        assert!(decode_voice_marked(&encode_voice_radio(0, 1, &[0; MAX_VOICE])).is_some());
        assert!(decode_voice_marked(&[]).is_none());
    }

    #[test]
    fn a_voice_frame_sent_with_the_second_radio_key_has_a_tag_of_its_own() {
        let frame = [0x61, 128, 7];
        let (radio, radio2) = (
            encode_voice_radio(0, 9, &frame),
            encode_voice_radio2(0, 9, &frame),
        );
        // Tag 5's layout under a tag that is neither the plain one nor the first key's.
        assert_eq!(radio[1..], radio2[1..]);
        assert!(radio2[0] != radio[0] && radio2[0] != encode_voice(0, 9, &frame)[0]);
        assert_eq!(
            decode_voice_marked(&radio2),
            Some((Some(VoiceKey::Radio2), 9, &frame[..]))
        );
        // The first key's frame is still read as the first key's.
        assert_eq!(
            decode_voice_marked(&radio),
            Some((Some(VoiceKey::Radio), 9, &frame[..]))
        );
        // What a listener reads is tag 5 whatever was sent: never this tag.
        assert!(decode_voice(&radio2).is_none());
        // A server from before the tag drops it: no datagram decoder it has reads it.
        assert!(Datagram::decode(&radio2).is_none());
        assert!(decode_pose(&radio2).is_none());
        assert!(decode_object_pose(&radio2).is_none());
        assert!(decode_radio(&radio2).is_none());
        assert!(decode_station_audio(&radio2).is_none());
        // Bounded as a plain frame is, and truncation is rejected.
        assert!(decode_voice_marked(&radio2[..8]).is_none());
        assert!(decode_voice_marked(&encode_voice_radio2(0, 1, &[0; MAX_VOICE + 1])).is_none());
        assert!(decode_voice_marked(&encode_voice_radio2(0, 1, &[0; MAX_VOICE])).is_some());
    }

    #[test]
    fn a_voice_frame_heard_with_an_effect_carries_it_and_a_plain_one_stays_tag_5() {
        let frame = [0x62, 1, 2, 3];
        assert_eq!(encode_voice_heard(7, 9, &frame, None), encode_voice(7, 9, &frame));
        assert_eq!(decode_voice_heard(&encode_voice(7, 9, &frame)), Some((7, 9, &frame[..], None)));
        for effect in [VoiceEffect::Radio, VoiceEffect::Phone] {
            let b = encode_voice_heard(7, 9, &frame, Some(effect));
            assert_eq!(decode_voice_heard(&b), Some((7, 9, &frame[..], Some(effect))));
            // A game from before it, and the server's own readers, drop it.
            assert!(decode_voice(&b).is_none() && decode_voice_marked(&b).is_none());
            assert!(decode_station_audio(&b).is_none() && decode_pose(&b).is_none());
            assert!(Datagram::decode(&b).is_none());
        }
        let mut unknown = encode_voice_heard(7, 9, &frame, Some(VoiceEffect::Radio));
        unknown[9] = 200;
        assert_eq!(decode_voice_heard(&unknown), Some((7, 9, &frame[..], None)), "played plain");
        assert!(decode_voice_heard(&unknown[..9]).is_none());
        let longest = encode_voice_heard(0, 1, &[0; MAX_VOICE], Some(VoiceEffect::Phone));
        assert!(decode_voice_heard(&longest).is_some());
        assert!(decode_voice_heard(&encode_voice_heard(0, 1, &[0; MAX_VOICE + 1], Some(VoiceEffect::Phone))).is_none());
    }

    #[test]
    fn station_audio_round_trips_and_no_older_decoder_reads_it() {
        let opus = [0x78, 1, 2, 3];
        let b = encode_station_audio(41, &opus);
        assert_eq!(decode_station_audio(&b), Some((41, &opus[..])));
        // Its tail is a compact voice frame, as a server sends voice.
        assert_eq!(compact_voice(&b[5..]), Some(&opus[..]));
        // A game from before the tag drops it: none of its decoders reads it.
        assert!(Datagram::decode(&b).is_none());
        assert!(decode_voice(&b).is_none());
        assert!(decode_voice_marked(&b).is_none());
        assert!(decode_pose(&b).is_none());
        assert!(decode_object_pose(&b).is_none());
        assert!(decode_radio(&b).is_none());
        assert!(crate::compact_pose::unpack(&b).is_none());
        assert!(crate::compact_state::unpack(&b).is_none());
        // Nothing else is read as one.
        assert!(decode_station_audio(&encode_voice(0, 41, &b[5..])).is_none());
        assert!(decode_station_audio(&b[..5]).is_none(), "no packet");
        assert!(decode_station_audio(&b[..3]).is_none());
        let mut long = encode_station_audio(1, &[7; MAX_OPUS_VOICE]);
        assert!(decode_station_audio(&long).is_some());
        long.push(7);
        assert!(decode_station_audio(&long).is_none());
        // Not a station of the game's, nor one of the radio's own markers.
        assert_ne!(SERVER_STATION_HASH, 0);
        assert_ne!(SERVER_STATION_HASH, 0x077E_9145);
        assert_ne!(SERVER_STATION_HASH, 0xEBE2_3568);
    }

    #[test]
    fn radio_owner_stamp_is_a_trailing_extension() {
        let radio = VehicleRadio { flags: RADIO_ENABLED, station_hash: 0x1122_3344, ..Default::default() };
        let target = EntityRef::Object(99);
        let plain = encode_radio(target, 5, radio);
        assert_eq!(radio_owner(&plain), None);
        let owned = encode_radio_owned(target, 5, radio, 42, 3);
        assert!(owned.len() <= MAX_RADIO);
        // A decoder without the extension reads the same radio.
        assert_eq!(decode_radio(&owned), Some((target, 5, radio)));
        assert_eq!(radio_owner(&owned), Some((42, 3)));
        // Unknown extensions before it are skipped.
        let mut skipped = plain.clone();
        skipped.extend_from_slice(&[9, 2, 0xAA, 0xBB, RADIO_EXT_OWNER, 8]);
        skipped.extend_from_slice(&7u32.to_le_bytes());
        skipped.extend_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(radio_owner(&skipped), Some((7, u32::MAX)));
        // A cut or wrongly sized stamp is no stamp; the owner alone is too short.
        assert_eq!(radio_owner(&owned[..owned.len() - 1]), None);
        let mut short = plain.clone();
        short.extend_from_slice(&[RADIO_EXT_OWNER, 4]);
        short.extend_from_slice(&7u32.to_le_bytes());
        assert_eq!(radio_owner(&short), None);
    }

    #[test]
    fn datagrams_round_trip() {
        let s = Datagram::State {
            from: 7,
            state: PlayerState {
                seq: 9,
                time: 123_456,
                pos: [1.0, -2.5, 3.25],
                heading: 90.0,
                speed: 1.5,
                velocity: [0.5, -1.0, 2.0],
                health: -3,
                flags: 5,
                weapon: 11,
                vehicle: 0x3d45_e1e6_9ec0_9232,
                model: u64::MAX,
                pitch: -4.5,
                roll: 12.0,
                seat: 2,
                aim: [4.0, 5.5, -6.0],
                doors: 5,
                seat_parent: 0,
                driver_inputs: None,
                lights: None,
                armour: None,
                phone: None,
            },
        };
        assert_eq!(Datagram::decode(&s.encode()), Some(s));
        if let Datagram::State { state, .. } = s {
            let o = Datagram::Object { id: 5, state };
            assert_eq!(Datagram::decode(&o.encode()), Some(o));
        }
        let e = Datagram::Echo { nonce: 42, sent_micros: 1234 };
        assert_eq!(Datagram::decode(&e.encode()), Some(e));
        assert_eq!(Datagram::decode(&[1, 2, 3]), None);
    }

    #[test]
    fn seat_parent_survives_relay_but_legacy_prefix_remains_identical() {
        let s = PlayerState { vehicle: 17, seat_parent: 84, seat: 0, flags: flags::IN_VEHICLE, ..Default::default() };
        let msg=Datagram::State{from:1,state:s};
        let bytes=msg.encode();
        assert_eq!(bytes.len(),STATE_LEN+8);
        assert_eq!(Datagram::decode(&bytes),Some(msg));
        assert_eq!(Datagram::decode(&bytes[..STATE_LEN]),Some(Datagram::State{from:1,state:PlayerState{seat_parent:0,..s}}));
        assert_eq!(Datagram::decode(&bytes[..STATE_LEN+5]),None);
        let relay=Datagram::decode(&bytes).unwrap().from_player(10);
        assert_eq!(Datagram::decode(&relay.encode()),Some(Datagram::State{from:10,state:s}));
    }

    /// Exact copy of the pre-VL01 (`e464495`) `Datagram::decode` logic to verify
    /// that an unpatched reader handles full new datagrams without losing prefix fields.
    fn decode_e464495(b: &[u8]) -> Option<Datagram> {
        let u32_at = |i: usize| Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?));
        let f32_at = |i: usize| u32_at(i).map(f32::from_bits);
        let u16_at = |i: usize| Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?));
        let u64_at = |i: usize| Some(u64::from_le_bytes(b.get(i..i + 8)?.try_into().ok()?));
        let tag = *b.first()?;
        match tag {
            STATE | OBJECT if b.len() >= STATE_LEN => {
                let state = PlayerState {
                    seq: u32_at(5)?,
                    time: u32_at(9)?,
                    pos: [f32_at(13)?, f32_at(17)?, f32_at(21)?],
                    heading: f32_at(25)?,
                    speed: f32_at(29)?,
                    velocity: [f32_at(33)?, f32_at(37)?, f32_at(41)?],
                    health: u16_at(45)? as i16,
                    flags: u16_at(47)?,
                    weapon: u64_at(49)?,
                    vehicle: u64_at(57)?,
                    model: u64_at(65)?,
                    pitch: f32_at(73)?,
                    roll: f32_at(77)?,
                    seat: *b.get(81)? as i8,
                    aim: [f32_at(82)?, f32_at(86)?, f32_at(90)?],
                    doors: *b.get(94)?,
                    seat_parent: if tag == STATE && b.get(STATE_LEN..STATE_LEN + 4) == Some(b"SP01")
                        && u64_at(57)? != 0 && u16_at(47)? & flags::IN_VEHICLE != 0 && (*b.get(81)? as i8) >= -1 {
                        u32_at(STATE_LEN + 4)?
                    } else { 0 },
                    driver_inputs: None,
                    lights: None,
                    armour: None,
                    phone: None,
                };
                let who = u32_at(1)?;
                Some(if tag == OBJECT { Datagram::Object { id: who, state } } else { Datagram::State { from: who, state } })
            }
            ECHO => Some(Datagram::Echo { nonce: u64_at(1)?, sent_micros: u64_at(9)? }),
            _ => None,
        }
    }

    #[test]
    fn vehicle_lights_round_trip_and_stay_compatible_with_legacy_readers() {
        let lights = VehicleLights {
            flags: light_flags::HEADLIGHTS
                | light_flags::HIGH_BEAMS
                | light_flags::BRAKE_LIGHTS
                | light_flags::INDICATOR_LEFT
                | light_flags::INDICATOR_RIGHT
                | light_flags::SIREN
                | light_flags::HORN,
            siren: 4,
        };
        let s = PlayerState {
            vehicle: 17,
            seat_parent: 84,
            seat: -1,
            flags: flags::IN_VEHICLE | flags::DRIVER | flags::ENGINE,
            doors: 0b0010_0001,
            lights: Some(lights),
            ..Default::default()
        };
        let state_msg = Datagram::State { from: 3, state: s };
        let state_bytes = state_msg.encode();
        assert_eq!(state_bytes.len(), STATE_LEN + 8 + 6);
        assert_eq!(&state_bytes[STATE_LEN..STATE_LEN + 4], b"SP01");
        assert_eq!(&state_bytes[STATE_LEN + 8..STATE_LEN + 12], b"VL01");
        assert_eq!(Datagram::decode(&state_bytes), Some(state_msg));
        // An unpatched e464495 reader decoding the FULL new buffer keeps prefix + SP01 and ignores VL01.
        assert_eq!(
            decode_e464495(&state_bytes),
            Some(Datagram::State { from: 3, state: PlayerState { lights: None, ..s } }),
        );
        // Same for a new Datagram::State without SP01 (VL01 directly at STATE_LEN).
        let state_no_sp = PlayerState { seat_parent: 0, ..s };
        let state_no_sp_bytes = Datagram::State { from: 3, state: state_no_sp }.encode();
        assert_eq!(state_no_sp_bytes.len(), STATE_LEN + 6);
        assert_eq!(&state_no_sp_bytes[STATE_LEN..STATE_LEN + 4], b"VL01");
        assert_eq!(
            decode_e464495(&state_no_sp_bytes),
            Some(Datagram::State { from: 3, state: PlayerState { lights: None, ..state_no_sp } }),
        );
        // A legacy packet (no VL01 trailer) decodes on a new reader with lights = None.
        assert_eq!(
            Datagram::decode(&state_bytes[..STATE_LEN + 8]),
            Some(Datagram::State { from: 3, state: PlayerState { lights: None, ..s } }),
        );
        // Truncated VL01 trailer is rejected.
        assert_eq!(Datagram::decode(&state_bytes[..STATE_LEN + 8 + 5]), None);
        // Unknown trailing bytes after VL01 (e.g. a future extension) do not break decode.
        let mut with_future = state_bytes.clone();
        with_future.extend_from_slice(b"ZZ99\x01\x02\x03\x04");
        assert_eq!(Datagram::decode(&with_future), Some(state_msg));
        // With main's driver inputs too: SP01, DI01, then VL01, all read back.
        let both = Datagram::State {
            from: 3,
            state: PlayerState { driver_inputs: Some(DriverInputs { steer: 0.5, throttle: 1.0, brake: 0.0, handbrake: true }), ..s },
        };
        let both_bytes = both.encode();
        assert_eq!(both_bytes.len(), STATE_LEN + 8 + 8 + 6);
        assert_eq!(both_bytes.capacity(), both_bytes.len());
        for n in [0, 1, 12, MAX_POSE] {
            let pose = vec![1; n];
            let bytes = encode_pose(3, 4, &pose);
            assert_eq!(bytes.capacity(), bytes.len());
            assert_eq!(decode_pose(&bytes), Some((3, 4, pose.as_slice())));
        }
        assert_eq!(&both_bytes[STATE_LEN + 16..STATE_LEN + 20], b"VL01");
        let Some(Datagram::State { state: got, .. }) = Datagram::decode(&both_bytes) else { panic!("both extensions decode") };
        assert_eq!(got.lights, Some(lights));
        assert!(got.driver_inputs.is_some_and(|d| d.handbrake && (d.steer - 0.5).abs() < 0.01));

        // Datagram::Object carries VL01 directly after STATE_LEN (no SP01).
        let obj_state = PlayerState { seat_parent: 0, ..s };
        let obj_msg = Datagram::Object { id: 9, state: obj_state };
        let obj_bytes = obj_msg.encode();
        assert_eq!(obj_bytes.len(), STATE_LEN + 6);
        assert_eq!(&obj_bytes[STATE_LEN..STATE_LEN + 4], b"VL01");
        assert_eq!(Datagram::decode(&obj_bytes), Some(obj_msg));
        // An unpatched e464495 reader decoding the FULL object buffer ignores VL01 and keeps doors/engine.
        assert_eq!(
            decode_e464495(&obj_bytes),
            Some(Datagram::Object {
                id: 9,
                state: PlayerState { lights: None, ..obj_state },
            }),
        );
        // A legacy object packet (no VL01 trailer) decodes on a new reader with lights = None.
        assert_eq!(
            Datagram::decode(&obj_bytes[..STATE_LEN]),
            Some(Datagram::Object {
                id: 9,
                state: PlayerState { lights: None, ..obj_state },
            }),
        );

        // Explicit all-off ("VL01\0\0") stays distinguishable from an old sender omitting VL01 (None).
        let all_off_state = PlayerState { lights: Some(VehicleLights::default()), ..obj_state };
        let all_off_msg = Datagram::Object { id: 9, state: all_off_state };
        let all_off_bytes = all_off_msg.encode();
        assert_eq!(all_off_bytes.len(), STATE_LEN + 6);
        assert_eq!(&all_off_bytes[STATE_LEN..STATE_LEN + 6], b"VL01\x00\x00");
        assert_eq!(Datagram::decode(&all_off_bytes), Some(all_off_msg));
        assert_eq!(
            decode_e464495(&all_off_bytes),
            Some(Datagram::Object {
                id: 9,
                state: PlayerState { lights: None, ..all_off_state },
            }),
        );
        let legacy_no_lights_bytes =
            Datagram::Object { id: 9, state: PlayerState { lights: None, ..obj_state } }.encode();
        assert_eq!(legacy_no_lights_bytes.len(), STATE_LEN);
        assert_eq!(
            Datagram::decode(&legacy_no_lights_bytes),
            Some(Datagram::Object {
                id: 9,
                state: PlayerState { lights: None, ..obj_state },
            }),
        );

        // Out-of-range siren levels and reserved flag bits are sanitized on encode and decode.
        let mut raw = obj_bytes;
        raw[STATE_LEN + 4] = 0xFF;
        raw[STATE_LEN + 5] = 9;
        let decoded = Datagram::decode(&raw).unwrap();
        let Datagram::Object { state, .. } = decoded else { panic!("expected Object") };
        assert_eq!(
            state.lights,
            Some(VehicleLights { flags: light_flags::ALL, siren: MAX_SIREN_LEVEL }),
        );

        // JSON compatibility: missing fields default to 0, extra fields ignored.
        let empty: VehicleLights = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, VehicleLights::default());
        let with_extra: VehicleLights =
            serde_json::from_str(r#"{"flags":3,"siren":2,"future":true}"#).unwrap();
        assert_eq!(with_extra, VehicleLights { flags: 3, siren: 2 });
    }

    #[test]
    fn armour_round_trips_last_and_old_readers_ignore_it() {
        let lights = VehicleLights {
            flags: light_flags::HEADLIGHTS,
            siren: 0,
        };
        let s = PlayerState {
            vehicle: 17,
            seat_parent: 84,
            seat: -1,
            flags: flags::IN_VEHICLE | flags::DRIVER,
            health: 150,
            driver_inputs: Some(DriverInputs {
                steer: 1.0,
                throttle: 1.0,
                brake: 0.0,
                handbrake: false,
            }),
            lights: Some(lights),
            armour: Some(42.5),
            ..Default::default()
        };
        let msg = Datagram::State { from: 3, state: s };
        let bytes = msg.encode();
        assert_eq!(bytes.len(), STATE_LEN + 8 + 8 + 6 + 8);
        assert_eq!(bytes.capacity(), bytes.len());
        assert_eq!(&bytes[bytes.len() - 8..bytes.len() - 4], b"AR01");
        assert_eq!(Datagram::decode(&bytes), Some(msg));
        // A reader from before AR01 stops at it, with every older extension read.
        assert_eq!(
            decode_e464495(&bytes[..bytes.len() - 8]),
            decode_e464495(&bytes),
        );
        let Some(Datagram::State { state: old, .. }) = Datagram::decode(&bytes[..bytes.len() - 8])
        else {
            panic!("without AR01")
        };
        assert_eq!(old, PlayerState { armour: None, ..s });
        // On foot: AR01 alone after the fixed part.
        let foot = PlayerState {
            armour: Some(0.0),
            health: 200,
            ..Default::default()
        };
        let foot_bytes = Datagram::State {
            from: 4,
            state: foot,
        }
        .encode();
        assert_eq!(&foot_bytes[STATE_LEN..], b"AR01\x00\x00\x00\x00");
        assert_eq!(
            Datagram::decode(&foot_bytes),
            Some(Datagram::State {
                from: 4,
                state: foot
            })
        );
        assert_eq!(
            decode_e464495(&foot_bytes),
            Some(Datagram::State {
                from: 4,
                state: PlayerState {
                    armour: None,
                    ..foot
                }
            }),
        );
        // An older sender: no armour known.
        let none = Datagram::State {
            from: 4,
            state: PlayerState {
                armour: None,
                ..foot
            },
        }
        .encode();
        assert_eq!(none.len(), STATE_LEN);
        // A cut short AR01 is refused; a bad number is no armour.
        assert_eq!(Datagram::decode(&foot_bytes[..STATE_LEN + 7]), None);
        let mut bad = foot_bytes.clone();
        bad[STATE_LEN + 4..].copy_from_slice(&f32::NAN.to_le_bytes());
        let Some(Datagram::State { state: bad, .. }) = Datagram::decode(&bad) else {
            panic!("NaN")
        };
        assert_eq!(bad.armour, Some(0.0));
        // The server's relay keeps it.
        let relayed = Datagram::decode(&bytes).unwrap().from_player(9).encode();
        let Some(Datagram::State { state: got, .. }) = Datagram::decode(&relayed) else {
            panic!("relayed")
        };
        assert_eq!(got.armour, Some(42.5));
    }

    #[test]
    fn the_phone_rides_last_only_while_out_and_old_readers_ignore_it() {
        let s = PlayerState {
            health: 200,
            armour: Some(10.0),
            phone: Some(13),
            ..Default::default()
        };
        let msg = Datagram::State { from: 3, state: s };
        let bytes = msg.encode();
        assert_eq!(bytes.len(), STATE_LEN + 8 + 5);
        assert_eq!(bytes.capacity(), bytes.len());
        assert_eq!(&bytes[bytes.len() - 5..], b"PH01\x0d");
        assert_eq!(Datagram::decode(&bytes), Some(msg));
        // A reader from before PH01 stops at a tag it does not know, with
        // armour read: the same as a sender from before it.
        let mut unknown = bytes.clone();
        unknown[STATE_LEN + 8..STATE_LEN + 12].copy_from_slice(b"ZZ99");
        let before = PlayerState { phone: None, ..s };
        assert_eq!(Datagram::decode(&unknown), Some(Datagram::State { from: 3, state: before }));
        assert_eq!(decode_e464495(&bytes), decode_e464495(&bytes[..STATE_LEN]));
        // Away (or unknown) is no extension at all.
        assert_eq!(Datagram::State { from: 3, state: before }.encode().len(), STATE_LEN + 8);
        // Each state seen in the game goes; others are neither sent nor read.
        for state in [0, 4, 5, 9, 13, 14] {
            let on_foot = PlayerState { phone: Some(state), ..Default::default() };
            let b = Datagram::State { from: 1, state: on_foot }.encode();
            assert_eq!(&b[STATE_LEN..], [b'P', b'H', b'0', b'1', state as u8]);
            let Some(Datagram::State { state: got, .. }) = Datagram::decode(&b) else { panic!("{state}") };
            assert_eq!(got.phone, Some(state));
        }
        for state in [-1, 1, 2, 77, i8::MIN] {
            let odd = PlayerState { phone: Some(state), ..Default::default() };
            assert_eq!(Datagram::State { from: 1, state: odd }.encode().len(), STATE_LEN, "{state} sent");
            let mut b = Datagram::State { from: 1, state: PlayerState { phone: Some(9), ..Default::default() } }.encode();
            *b.last_mut().unwrap() = state as u8;
            let Some(Datagram::State { state: got, .. }) = Datagram::decode(&b) else { panic!("{state}") };
            assert_eq!(got.phone, None, "{state} read");
        }
        // Cut short, it is refused like the other extensions.
        assert_eq!(Datagram::decode(&bytes[..bytes.len() - 1]), None);
        // Shared objects carry no phone.
        let object = Datagram::Object { id: 5, state: PlayerState { phone: Some(9), ..Default::default() } };
        assert_eq!(object.encode().len(), STATE_LEN);
        // The server's relay keeps it, and so does the compact form.
        let relayed = Datagram::decode(&bytes).unwrap().from_player(9).encode();
        let Some(Datagram::State { state: got, .. }) = Datagram::decode(&relayed) else { panic!("relayed") };
        assert_eq!(got.phone, Some(13));
        let compact = crate::compact_state::pack(&relayed).expect("packs");
        assert_eq!(crate::compact_state::unpack(&compact).as_deref(), Some(&relayed[..]));
    }

    #[test]
    fn driver_inputs_round_trip_and_stay_compatible_with_old_builds() {
        let inputs = DriverInputs { steer: -1.0, throttle: 1.0, brake: 0.0, handbrake: true };
        assert_eq!(DriverInputs::from_bytes(inputs.to_bytes()), inputs);
        let mid = DriverInputs::from_bytes(DriverInputs { steer: 0.5, throttle: -0.5, brake: 0.5, handbrake: false }.to_bytes());
        assert!((mid.steer - 0.5).abs() < 0.01 && (mid.throttle + 0.5).abs() < 0.01 && (mid.brake - 0.5).abs() < 0.01 && !mid.handbrake);
        // Non-finite and out-of-range values clamp cleanly instead of corrupting the wire.
        let clean = DriverInputs::from_bytes(DriverInputs { steer: f32::NAN, throttle: -5.0, brake: 2.0, handbrake: false }.to_bytes());
        assert_eq!(clean, DriverInputs { steer: 0.0, throttle: -1.0, brake: 1.0, handbrake: false });
        // The brake byte survives decode + re-quantize unchanged, so both ends compare the same value.
        for byte in 0..=u8::MAX {
            assert_eq!(DriverInputs::from_bytes([0, 0, byte, 0]).brake_byte(), byte);
        }
        assert_eq!(DriverInputs { brake: 0.5, ..DriverInputs::default() }.brake_byte(), 128);
        // JSON serde defaults work when optional fields are omitted.
        assert_eq!(serde_json::from_str::<DriverInputs>("{}").unwrap(), DriverInputs::default());

        // State with BOTH seat_parent (SP01) and driver_inputs (DI01): SP01 stays at STATE_LEN for old builds.
        let s = PlayerState {
            vehicle: 17,
            seat_parent: 84,
            seat: -1,
            flags: flags::IN_VEHICLE | flags::DRIVER,
            aim: [0.0, 257.0, 0.0],
            driver_inputs: Some(inputs),
            ..Default::default()
        };
        let msg = Datagram::State { from: 1, state: s };
        let bytes = msg.encode();
        assert_eq!(bytes.len(), STATE_LEN + 16);
        assert_eq!(&bytes[STATE_LEN..STATE_LEN + 4], b"SP01");
        assert_eq!(&bytes[STATE_LEN + 8..STATE_LEN + 12], b"DI01");
        assert_eq!(Datagram::decode(&bytes), Some(msg));
        // Old client reading only the fixed prefix + SP01 still gets seat_parent and aim[1].
        assert_eq!(
            Datagram::decode(&bytes[..STATE_LEN + 8]),
            Some(Datagram::State { from: 1, state: PlayerState { driver_inputs: None, ..s } }),
        );
        // Very old client reading only the fixed prefix still gets aim[1].
        assert_eq!(
            Datagram::decode(&bytes[..STATE_LEN]),
            Some(Datagram::State { from: 1, state: PlayerState { seat_parent: 0, driver_inputs: None, ..s } }),
        );
        // Truncated DI01 fails cleanly.
        assert_eq!(Datagram::decode(&bytes[..STATE_LEN + 13]), None);
        // Unknown trailing extension after DI01 is ignored cleanly.
        let mut future = bytes.clone();
        future.extend_from_slice(b"ZZ99\x01\x02\x03\x04");
        assert_eq!(Datagram::decode(&future), Some(msg));
        // Relay preserves both SP01 and DI01.
        let relay = Datagram::decode(&bytes).unwrap().from_player(10);
        assert_eq!(Datagram::decode(&relay.encode()), Some(Datagram::State { from: 10, state: s }));

        // Object datagram carries DI01 directly at STATE_LEN.
        let obj = Datagram::Object { id: 9, state: PlayerState { seat_parent: 0, ..s } };
        let obytes = obj.encode();
        assert_eq!(obytes.len(), STATE_LEN + 8);
        assert_eq!(&obytes[STATE_LEN..STATE_LEN + 4], b"DI01");
        assert_eq!(Datagram::decode(&obytes), Some(obj));
        assert_eq!(
            Datagram::decode(&obytes[..STATE_LEN]),
            Some(Datagram::Object { id: 9, state: PlayerState { seat_parent: 0, driver_inputs: None, ..s } }),
        );

        // On foot (vehicle == 0), DI01 is never emitted.
        let foot = Datagram::State { from: 1, state: PlayerState { driver_inputs: Some(inputs), ..Default::default() } };
        assert_eq!(foot.encode().len(), STATE_LEN);
    }

    #[test]
    fn takeoff_flags_round_trip_and_stay_compatible_with_old_payloads() {
        const NEW_FLAGS: u16 = flags::CLIMBING | flags::VAULTING | flags::IN_AIR;
        // 1. Old build payload: 95-byte STATE datagram with only legacy flag bits (0..=12).
        let legacy_state = PlayerState {
            seq: 11,
            time: 4200,
            pos: [10.5, -20.25, 3.0],
            heading: 135.0,
            speed: 4.2,
            velocity: [1.5, -2.0, 0.25],
            health: 180,
            flags: flags::RUNNING | flags::JUMPING,
            weapon: 0x362c_337e,
            vehicle: 0,
            seat_parent: 0,
            model: 0xfbf1_dae4_1545_b75d,
            pitch: 0.0,
            roll: 0.0,
            driver_inputs: None,
            lights: None,
            armour: None,
            phone: None,
            seat: NO_SEAT,
            aim: [0.0; 3],
            doors: 0,
        };
        let old_bytes = Datagram::State { from: 4, state: legacy_state }.encode();
        assert_eq!(old_bytes.len(), STATE_LEN);
        let decoded_old = Datagram::decode(&old_bytes).unwrap();
        assert_eq!(decoded_old, Datagram::State { from: 4, state: legacy_state });
        if let Datagram::State { state, .. } = decoded_old {
            assert_eq!(state.flags & NEW_FLAGS, 0);
        }

        // 2. New build payload: setting CLIMBING / VAULTING / IN_AIR keeps exact STATE_LEN,
        // survives server relay (`from_player`), and leaves every legacy field identical.
        let new_state = PlayerState {
            flags: legacy_state.flags | flags::CLIMBING | flags::VAULTING | flags::IN_AIR,
            ..legacy_state
        };
        let new_bytes = Datagram::State { from: 0, state: new_state }.encode();
        assert_eq!(new_bytes.len(), STATE_LEN);
        // Every byte outside the sender id (1..5) and flags (47..49) matches the old payload.
        assert_eq!(&new_bytes[5..47], &old_bytes[5..47]);
        assert_eq!(&new_bytes[49..], &old_bytes[49..]);

        let relayed = Datagram::decode(&new_bytes).unwrap().from_player(9);
        let relayed_bytes = relayed.encode();
        assert_eq!(relayed_bytes.len(), STATE_LEN);
        let decoded_new = Datagram::decode(&relayed_bytes).unwrap();
        assert_eq!(decoded_new, Datagram::State { from: 9, state: new_state });

        // 3. An old reader masks/ignores unknown high bits and recovers exact legacy state.
        if let Datagram::State { mut state, .. } = decoded_new {
            state.flags &= !NEW_FLAGS;
            assert_eq!(state, legacy_state);
        }
    }

    #[test]
    fn messages_are_tagged_json() {
        let m = ClientMsg::Ping { to: 3, nonce: 4 };
        let j = serde_json::to_string(&m).unwrap();
        assert_eq!(j, r#"{"t":"ping","to":3,"nonce":4}"#);
        assert_eq!(serde_json::from_str::<ClientMsg>(&j).unwrap(), m);
    }

    #[test]
    fn a_bundle_is_hashed_whole() {
        let mut files = std::collections::BTreeMap::new();
        files.insert("client.luau".to_owned(), "print('hi')".to_owned());
        let b = Bundle::new("chat", vec!["client.luau".into()], files);
        assert!(b.is_whole());
        assert_eq!(b.hash.len(), 64);
        let mut changed = b.clone();
        changed.files.insert("client.luau".into(), "print('ho')".into());
        assert!(!changed.is_whole(), "a changed file breaks the hash");
        let mut renamed = b.clone();
        renamed.name = "other".into();
        assert!(!renamed.is_whole());
    }

    #[test]
    fn the_clock_runs_on() {
        let w = World { hour: 23, minute: 59, second: 0, ms_per_minute: 2000, ..World::default() };
        // 4 s real is 2 game minutes: past midnight.
        let later = w.advanced(std::time::Duration::from_secs(4));
        assert_eq!((later.hour, later.minute, later.second), (0, 1, 0));
        let still = World { ms_per_minute: 0, ..w }.advanced(std::time::Duration::from_secs(100));
        assert_eq!(still.day_seconds(), w.day_seconds());
    }
}

/// In a shared vehicle's tag: a parked car of its owner's world. It goes as
/// an NPC does (not kept far from everyone) until a driver takes it.
pub const PARKED_TAG: u32 = 1 << 31;

#[cfg(test)]
mod vehicle_paint_tests {
    use super::*;

    #[test]
    fn old_object_has_no_paint_capability_and_old_readers_can_ignore_paint() {
        let old = r#"{"id":8,"owner":2,"kind":"vehicle","model":77,"pos":[0,0,0],"heading":0}"#;
        let mut object: NetObject = serde_json::from_str(old).unwrap();
        assert_eq!(object.paint_epoch, None);
        assert_eq!(object.paint, None);
        let legacy = serde_json::to_string(&object).unwrap();
        assert!(!legacy.contains("auto_place"));
        assert!(!serde_json::from_str::<NetObject>(&legacy).unwrap().auto_place);
        object.auto_place = true;
        assert!(serde_json::from_str::<NetObject>(&serde_json::to_string(&object).unwrap()).unwrap().auto_place);
        let paint = VehiclePaint { kit: 19, slots: [2, 3, 4, 5] };
        assert!(!object.cache_paint(2, 0, 77, paint));
        object.paint_epoch = Some(1);
        assert!(object.cache_paint(2, 1, 77, paint));
        let data = serde_json::to_value(&object).unwrap();
        #[derive(Deserialize)]
        struct LegacyObject { id: u32, owner: u32 }
        let legacy: LegacyObject = serde_json::from_value(data).unwrap();
        assert_eq!((legacy.id, legacy.owner), (8, 2));
    }

    #[test]
    fn spawn_defaults_to_exact_coordinates_on_legacy_messages() {
        let request = ClientMsg::Spawn { model: 42, pos: [0.; 3], heading: 0.,
            kind: ObjectKind::Vehicle, auto_place: false };
        let old = serde_json::to_string(&request).unwrap();
        assert!(!old.contains("auto_place"));
        assert!(matches!(serde_json::from_str::<ClientMsg>(&old).unwrap(),
            ClientMsg::Spawn { auto_place: false, .. }));
    }

    #[test]
    fn parked_receipt_is_optional_on_the_wire() {
        let old=serde_json::json!({"id":11,"owner":2,"kind":"vehicle","model":77,"pos":[0,0,0],"heading":0,"tag":PARKED_TAG|1});
        let mut o:NetObject=serde_json::from_value(old).unwrap();
        assert!(o.claims_local_parked(2,Some(421)));
        assert!(!o.claims_local_parked(1,Some(421)));
        o.parked_source=Some((2,421));
        #[derive(Deserialize)]
        struct LegacyParked {id:u32,owner:u32,tag:u32}
        let legacy:LegacyParked=serde_json::from_value(serde_json::to_value(&o).unwrap()).unwrap();
        assert_eq!((legacy.id,legacy.owner,legacy.tag),(11,2,PARKED_TAG|1));
    }

    #[test]
    fn paint_is_intact_on_handoff_and_late_packets_cannot_overwrite_it() {
        let mut o = NetObject { auto_place: true, id: 8, owner: 2, kind: ObjectKind::Vehicle, model: 77,
            pos: [0.0; 3], heading: 0.0, tag: 0, parked_source:None, street:None, paint_epoch: Some(1), paint: None, owner_epoch: 0, looks: None };
        let paint = VehiclePaint { kit: 19, slots: [2, 3, 4, 5] };
        assert!(!o.cache_paint(1, 1, 77, paint));
        assert!(!o.cache_paint(2, 1, 78, paint));
        assert!(!o.cache_paint(2, 1, 77, VehiclePaint { kit: 19, slots: [2, 3, 0, 5] }));
        assert!(o.cache_paint(2, 1, 77, paint));
        assert!(!o.cache_paint(2, 1, 77, paint));
        o.assign_owner(3);
        assert!(!o.auto_place);
        o.assign_owner(2);
        o.assign_owner(2);
        assert_eq!(o.paint, Some(paint));
        assert_eq!(o.paint_epoch, Some(3));
        assert_eq!(o.owner_epoch, 2);
        let updated = VehiclePaint { kit: 19, slots: [2, 3, 4, 8] };
        assert!(!o.cache_paint(2, 1, 77, updated));
        assert!(!o.cache_paint(2, 3, 77, updated));
        assert_eq!(o.paint, Some(paint));
    }

    #[test]
    fn owner_epoch_is_optional_on_the_wire() {
        let old = r#"{"id":8,"owner":2,"kind":"vehicle","model":77,"pos":[0,0,0],"heading":0}"#;
        let mut o: NetObject = serde_json::from_str(old).unwrap();
        assert_eq!(o.owner_epoch, 0);
        o.assign_owner(3);
        let sent = serde_json::to_value(&o).unwrap();
        assert_eq!(sent["owner_epoch"], 1);
        #[derive(Deserialize)]
        struct LegacyObject { id: u32, owner: u32, kind: ObjectKind, model: u64, pos: [f32; 3], heading: f32 }
        let legacy: LegacyObject = serde_json::from_value(sent).unwrap();
        assert_eq!((legacy.id, legacy.owner, legacy.kind, legacy.model, legacy.pos, legacy.heading), (8, 3, ObjectKind::Vehicle, 77, [0.0; 3], 0.0));
    }

    #[test]
    fn a_scripts_looks_are_checked_versioned_and_stored_for_the_owner() {
        let car = || -> NetObject {
            serde_json::from_str(
                r#"{"id":8,"owner":2,"kind":"vehicle","model":77,"pos":[0,0,0],"heading":0}"#,
            )
            .unwrap()
        };
        let set = |kit: u32, parts: Vec<(u32, u32)>| VehicleLooks {
            kit,
            parts,
            ..VehicleLooks::default()
        };
        let mut o = car();
        assert_eq!(
            o.set_looks(set(5, vec![(VEHICLE_LOOKS_SLOT_PAINT_PRIMARY, 0x10)])),
            Ok(1)
        );
        let stored = o.looks.clone().unwrap();
        assert_eq!(
            (
                stored.version,
                stored.model,
                stored.kit,
                stored.parts_complete
            ),
            (1, 77, 5, true)
        );
        // The same again changes nothing; any other change is the next version.
        assert_eq!(
            o.set_looks(set(5, vec![(VEHICLE_LOOKS_SLOT_PAINT_PRIMARY, 0x10)])),
            Ok(1)
        );
        assert_eq!(o.looks, Some(stored));
        assert_eq!(
            o.set_looks(set(5, vec![(VEHICLE_LOOKS_SLOT_PAINT_PRIMARY, 0x11)])),
            Ok(2)
        );
        // The script's version and model are not trusted; dirt is kept.
        let sneaky = VehicleLooks {
            version: 40,
            model: 99,
            dirt_level: Some(200),
            ..set(5, vec![(1, 2)])
        };
        assert_eq!(o.set_looks(sneaky), Ok(3));
        let stored = o.looks.as_ref().unwrap();
        assert_eq!(
            (stored.version, stored.model, stored.dirt_level),
            (3, 77, Some(200))
        );

        // What a game would not have sent is refused, and nothing changes.
        let before = o.looks.clone();
        let many = (1..=MAX_VEHICLE_LOOKS_PARTS as u32 + 1)
            .map(|i| (i, i))
            .collect();
        for (bad, why) in [
            (set(5, many), "too many parts"),
            (set(5, vec![(0, 1)]), "a hash is not valid"),
            (set(5, vec![(1, u32::MAX)]), "a hash is not valid"),
            (set(u32::MAX, vec![(1, 2)]), "a hash is not valid"),
            (set(5, vec![(1, 7), (2, 7)]), "an item is listed twice"),
            (set(5, vec![(1, 7), (1, 8)]), "a slot is listed twice"),
            (set(0, vec![(1, 2)]), "a kit is needed"),
            (set(0, vec![]), "a kit is needed"),
        ] {
            assert_eq!(o.set_looks(bad), Err(why));
        }
        assert_eq!(o.looks, before);
        let full = (1..=MAX_VEHICLE_LOOKS_PARTS as u32)
            .map(|i| (i, i))
            .collect();
        assert_eq!(o.set_looks(set(5, full)), Ok(4));
        // A set with no dirt leaves the stored dirt as it is, and then the same set is no revision.
        assert_eq!(o.looks.as_ref().and_then(|l| l.dirt_level), Some(200));
        let again = o.looks.clone();
        let full = (1..=MAX_VEHICLE_LOOKS_PARTS as u32).map(|i| (i, i)).collect();
        assert_eq!(o.set_looks(set(5, full)), Ok(4));
        assert_eq!(o.looks, again);
        // The preset a car was read with stays, so a set of the same looks is no new revision.
        let mut read = car();
        read.looks = Some(VehicleLooks { version: 3, model: 77, kit: 5, preset: 9, parts: vec![(1, 2)], ..VehicleLooks::default() });
        assert_eq!(read.set_looks(set(5, vec![(1, 2)])), Ok(3));
        assert_eq!(read.looks.as_ref().map(|l| l.preset), Some(9));

        let old = read.looks.as_mut().unwrap();
        old.parts_complete = false;
        old.parts = vec![(1, 2), (3, 4), (5, 6)];
        assert_eq!(read.set_looks(set(5, vec![(3, 8)])), Ok(4));
        let kept = read.looks.as_ref().unwrap();
        assert_eq!(kept.parts, [(1, 2), (3, 8), (5, 6)]);
        assert!(!kept.parts_complete);
        assert_eq!(read.set_looks(set(5, vec![(7, 8)])), Ok(5));
        assert_eq!(read.looks.as_ref().unwrap().parts, [(1, 2), (5, 6), (7, 8)]);

        // Only a car a game runs: a person, and ambient traffic.
        let mut ped = car();
        ped.kind = ObjectKind::Ped;
        assert_eq!(ped.set_looks(set(5, vec![(1, 2)])), Err("not a car"));
        let mut street = car();
        street.street = Some((2, 1, 1));
        assert_eq!(street.set_looks(set(5, vec![(1, 2)])), Err("not a car"));
        // The last version cannot be passed.
        let mut worn = car();
        worn.looks = Some(VehicleLooks {
            version: u32::MAX,
            model: 77,
            kit: 1,
            ..VehicleLooks::default()
        });
        assert_eq!(
            worn.set_looks(set(5, vec![(1, 2)])),
            Err("looks can not change again")
        );
    }

    #[test]
    fn a_culled_remove_reads_as_a_plain_one_for_old_servers_and_back() {
        // Old clients send no flag; new ones only add it for a cull.
        let old: ClientMsg = serde_json::from_str(r#"{"t":"remove","object":7}"#).unwrap();
        assert_eq!(old, ClientMsg::Remove { object: 7, culled: None });
        assert_eq!(serde_json::to_string(&old).unwrap(), r#"{"t":"remove","object":7}"#);
        let culled = serde_json::to_string(&ClientMsg::Remove { object: 7, culled: Some(true) }).unwrap();
        assert_eq!(culled, r#"{"t":"remove","object":7,"culled":true}"#);
        // An older server's enum, without the field, still takes it.
        #[derive(serde::Deserialize, Debug, PartialEq)]
        #[serde(tag = "t", rename_all = "snake_case")]
        enum Old { Remove { object: u32 } }
        assert_eq!(serde_json::from_str::<Old>(&culled).unwrap(), Old::Remove { object: 7 });
    }

    #[test]
    fn vehicle_looks_is_optional_and_old_and_new_wire_formats_interoperate() {
        let old_obj = r#"{"id":8,"owner":2,"kind":"vehicle","model":77,"pos":[0,0,0],"heading":0}"#;
        let mut o: NetObject = serde_json::from_str(old_obj).unwrap();
        assert_eq!(o.looks, None);

        let old_welcome = r#"{"t":"welcome","id":1,"players":[],"world":{"hour":12,"minute":0,"second":0,"ms_per_minute":2000,"weather":0,"ambient":true},"objects":[]}"#;
        let parsed: ServerMsg = serde_json::from_str(old_welcome).unwrap();
        assert!(matches!(parsed, ServerMsg::Welcome { vehicle_looks: None, mod_v1: None, .. }));

        let v1 = VehicleLooks {
            version: 1,
            model: 77,
            kit: 0x1111,
            preset: 0x2222,
            parts: vec![
                (0xAAAA, 0x9999),
                (VEHICLE_LOOKS_SLOT_PAINT_PRIMARY, 0x1001),
                (VEHICLE_LOOKS_SLOT_PAINT_SECONDARY, 0x1002),
                (VEHICLE_LOOKS_SLOT_PAINT_TERTIARY, 0x1003),
                (VEHICLE_LOOKS_SLOT_PAINT_TRIM, 0x1004),
                (VEHICLE_LOOKS_SLOT_LIVERY, 0x1005),
            ],
            parts_complete: true,
            extras_mask: None,
            dirt_level: None,
            spawn_preset: None,
        };
        assert_eq!(o.cache_looks(2, v1.clone()), LooksCacheResult::Updated);
        assert_eq!(
            o.paint,
            Some(VehiclePaint { kit: 0x1111, slots: [0x1001, 0x1002, 0x1003, 0x1004] })
        );
        // Priority paint and livery slots are ordered first in canonical form.
        let stored = o.looks.as_ref().unwrap();
        assert_eq!(stored.parts[0], (VEHICLE_LOOKS_SLOT_PAINT_PRIMARY, 0x1001));
        assert_eq!(stored.parts[4], (VEHICLE_LOOKS_SLOT_LIVERY, 0x1005));

        // Legacy readers without `looks` deserialize new `NetObject` and `Welcome` cleanly.
        #[derive(Deserialize)]
        struct LegacyObject { id: u32, owner: u32, paint: Option<VehiclePaint> }
        let legacy: LegacyObject = serde_json::from_value(serde_json::to_value(&o).unwrap()).unwrap();
        assert_eq!((legacy.id, legacy.owner), (8, 2));
        assert_eq!(legacy.paint, o.paint);

        let new_welcome = ServerMsg::Welcome {
            console: Some(console::ALL),
            id: 1,
            players: Vec::new(),
            world: World::default(),
            objects: vec![o.clone()],
            resources: Vec::new(),
            street_session: None,
            vehicle_looks: Some(true), mod_v1: Some(1), things: None, same_build: None, discord: None,
        };
        #[derive(Deserialize)]
        #[serde(tag = "t", rename_all = "snake_case")]
        enum LegacyServerMsg {
            Welcome { id: u32, objects: Vec<LegacyObject> },
        }
        let legacy_msg: LegacyServerMsg =
            serde_json::from_value(serde_json::to_value(&new_welcome).unwrap()).unwrap();
        assert!(matches!(legacy_msg, LegacyServerMsg::Welcome { id: 1, objects } if objects.len() == 1));
    }

    /// A server's own-build rule is one more optional field of the welcome:
    /// an older game reads the welcome without it, a newer game reads an older
    /// server's welcome as "any build", and a server that has no such rule
    /// sends the welcome byte for byte as before.
    #[test]
    fn the_servers_own_build_in_the_welcome_is_optional_both_ways() {
        let welcome = |same_build| ServerMsg::Welcome {
            console: None,
            id: 1,
            players: Vec::new(),
            world: World::default(),
            objects: Vec::new(),
            resources: Vec::new(),
            street_session: None,
            vehicle_looks: None,
            mod_v1: None,
            things: None,
            same_build,
            discord: None,
        };
        let plain = serde_json::to_string(&welcome(None)).unwrap();
        assert!(!plain.contains("same_build"), "{plain}");
        assert!(matches!(serde_json::from_str::<ServerMsg>(&plain).unwrap(), ServerMsg::Welcome { same_build: None, .. }));
        // A server from before the rule.
        let old = r#"{"t":"welcome","id":1,"players":[],"world":{"hour":12,"minute":0,"second":0,"ms_per_minute":2000,"weather":0,"ambient":true},"objects":[]}"#;
        assert!(matches!(serde_json::from_str::<ServerMsg>(old).unwrap(), ServerMsg::Welcome { same_build: None, .. }));
        let strict = serde_json::to_string(&welcome(Some(193))).unwrap();
        assert!(matches!(serde_json::from_str::<ServerMsg>(&strict).unwrap(), ServerMsg::Welcome { same_build: Some(193), .. }));
        // A game from before the rule: it knows none of the newer fields.
        #[derive(Deserialize)]
        #[serde(tag = "t", rename_all = "snake_case")]
        enum Before {
            Welcome { id: u32 },
        }
        let Before::Welcome { id } = serde_json::from_str(&strict).unwrap();
        assert_eq!(id, 1);
    }

    #[test]
    fn full_look_wire_and_admission_limits() {
        use crate::world::LARGE_LOOKS;
        for (n, expected) in [(64, 1749), (128, 3285), (256, 6357), (512, 12501)] {
            let u = u32::MAX;
            let looks = VehicleLooks {
                version: u, model: u64::MAX, kit: u, preset: u,
                parts: (0..n).map(|i| (u - i, u - i)).collect(),
                parts_complete: false, extras_mask: Some(u), dirt_level: Some(u8::MAX),
                spawn_preset: None,
            };
            let msg = ClientMsg::VehicleLooks { object: u, looks };
            let size = checked_body(&msg, MAX_MESSAGE).unwrap().len();
            assert_eq!(size, expected);
            assert_eq!(within_looks_budget(&msg, size, 0), n <= 64);
            assert_eq!(within_looks_budget(&msg, size, LARGE_LOOKS), n <= 256);
            assert_eq!(within_looks_budget(&msg, LOOK_BODY, LARGE_LOOKS), n <= 256);
            assert!(!within_looks_budget(&msg, LOOK_BODY + 1, LARGE_LOOKS));
        }
    }

    #[test]
    fn a_spawn_preset_stays_through_the_owners_looks_and_only_the_server_sets_it() {
        let mut car = NetObject { auto_place: false, id: 3, owner: 2, kind: ObjectKind::Vehicle, model: 77, pos: [0.0; 3],
            heading: 0.0, tag: 0, parked_source: None, street: None, paint_epoch: None, paint: None, owner_epoch: 0,
            looks: VehicleLooks { version: 1, model: 77, preset: 0x99, spawn_preset: Some(0x99), ..Default::default() }.checked() };
        let full = VehicleLooks { version: 2, model: 77, kit: 0x900, preset: 0x99, parts: vec![(VEHICLE_LOOKS_SLOT_LIVERY, 0xC1)], ..Default::default() };
        assert_eq!(car.cache_looks(2, full), LooksCacheResult::Updated);
        assert_eq!(car.looks.as_ref().and_then(|l| l.spawn_preset), Some(0x99));

        let mut plain = NetObject { looks: None, ..car.clone() };
        let claimed = VehicleLooks { version: 1, model: 77, kit: 0x100, preset: 0x10, spawn_preset: Some(0x10), ..Default::default() };
        assert_eq!(plain.cache_looks(2, claimed), LooksCacheResult::Updated);
        assert_eq!(plain.looks.and_then(|l| l.spawn_preset), None);
    }

    #[test]
    fn vehicle_looks_revisions_enforce_monotonicity_cap_and_handoff_retention() {
        // Cap at the negotiated maximum while preserving priority paint/livery slots and marking incomplete.
        let mut raw = Vec::new();
        for i in 1..=270u32 {
            raw.push((0x5000 + i, 0x8000 + i));
        }
        raw.push((VEHICLE_LOOKS_SLOT_LIVERY, 0xBBBB));
        raw.push((VEHICLE_LOOKS_SLOT_PAINT_PRIMARY, 0xAAAA));
        raw.push((0x1234, 0)); // dropped
        raw.push((VEHICLE_LOOKS_SLOT_PAINT_PRIMARY, 0xAAAA)); // deduped
        let (ordered, complete) = order_vehicle_looks_parts(raw);
        assert_eq!(ordered.len(), MAX_VEHICLE_LOOKS_PARTS);
        assert!(!complete);
        assert_eq!(ordered[0], (VEHICLE_LOOKS_SLOT_PAINT_PRIMARY, 0xAAAA));
        assert_eq!(ordered[1], (VEHICLE_LOOKS_SLOT_LIVERY, 0xBBBB));

        // Parked vehicle: accepts looks, never populates legacy manual-only paint.
        let mut parked = NetObject { auto_place: false,
            id: 12,
            owner: 2,
            kind: ObjectKind::Vehicle,
            model: 77,
            pos: [0.0; 3],
            heading: 0.0,
            tag: PARKED_TAG | 1,
            parked_source: Some((2, 1)),
            street: None,
            paint_epoch: None,
            paint: None,
            owner_epoch: 0,
            looks: None,
        };
        let v1 = VehicleLooks {
            version: 1,
            model: 77,
            kit: 0x10,
            preset: 0x20,
            parts: vec![
                (VEHICLE_LOOKS_SLOT_PAINT_PRIMARY, 1),
                (VEHICLE_LOOKS_SLOT_PAINT_SECONDARY, 2),
                (VEHICLE_LOOKS_SLOT_PAINT_TERTIARY, 3),
                (VEHICLE_LOOKS_SLOT_PAINT_TRIM, 4),
            ],
            parts_complete: true,
            extras_mask: None,
            dirt_level: None,
            spawn_preset: None,
        };
        assert_eq!(parked.cache_looks(1, v1.clone()), LooksCacheResult::Rejected);
        assert_eq!(parked.cache_looks(2, VehicleLooks { model: 78, ..v1.clone() }), LooksCacheResult::Rejected);
        assert_eq!(parked.cache_looks(2, VehicleLooks { version: 0, ..v1.clone() }), LooksCacheResult::Rejected);
        assert_eq!(parked.cache_looks(2, v1.clone()), LooksCacheResult::Updated);
        assert_eq!(parked.paint, None);
        assert_eq!(parked.cache_looks(2, v1.clone()), LooksCacheResult::Unchanged);
        // Same version with different payload is rejected; higher version updates.
        let mut bad_same_ver = v1.clone();
        bad_same_ver.preset = 0x21;
        assert_eq!(parked.cache_looks(2, bad_same_ver), LooksCacheResult::Rejected);
        let mut v2 = v1.clone();
        v2.version = 2;
        v2.preset = 0x21;
        assert_eq!(parked.cache_looks(2, v2.clone()), LooksCacheResult::Updated);

        // Handoff preserves looks and requires monotonic version from the new owner.
        parked.assign_owner(3);
        assert_eq!(parked.looks, Some(v2.canonicalized()));
        assert_eq!(parked.cache_looks(2, VehicleLooks { version: 3, ..v2.clone() }), LooksCacheResult::Rejected);
        assert_eq!(parked.cache_looks(3, VehicleLooks { version: 2, preset: 0x22, ..v2.clone() }), LooksCacheResult::Rejected);
        assert_eq!(parked.cache_looks(3, VehicleLooks { version: 3, preset: 0x22, ..v2 }), LooksCacheResult::Updated);

        // Moving traffic driver Ped carries its vehicle's model in `looks.model`.
        let mut npc = NetObject { auto_place: false,
            id: 20,
            owner: 4,
            kind: ObjectKind::Ped,
            model: 0x1111,
            pos: [0.0; 3],
            heading: 0.0,
            tag: 9,
            parked_source: None,
            street: None,
            paint_epoch: None,
            paint: None,
            owner_epoch: 0,
            looks: None,
        };
        let cop_car_looks = VehicleLooks {
            version: 1,
            model: 0x9999,
            kit: 0x55,
            preset: 0x66,
            parts: vec![(VEHICLE_LOOKS_SLOT_LIVERY, 0x77)],
            parts_complete: true,
            extras_mask: None,
            dirt_level: None,
            spawn_preset: None,
        };
        assert_eq!(npc.cache_looks(4, cop_car_looks.clone()), LooksCacheResult::Updated);
        assert_eq!(npc.looks, Some(cop_car_looks.canonicalized()));
    }
}
#[cfg(test)]
mod weather_compat {
    use super::*;
    #[test]
    fn old_world_and_new_world_read_in_both_directions() {
        #[derive(Deserialize)]
        struct Legacy { weather: u32, hour: u8, minute: u8, second: u8, ms_per_minute: u32, ambient: bool }
        let old = r#"{"hour":9,"minute":1,"second":2,"ms_per_minute":0,"weather":2,"ambient":false}"#;
        let mut w: World = serde_json::from_str(old).unwrap();
        assert!(w.weather_segment.is_none());
        assert_eq!((w.traffic, w.people), (None, None));
        w.traffic = Some(Density::try_from(0.6).unwrap());
        w.people = Some(Density::try_from(1.0).unwrap());
        w.weather_segment = Some(WeatherSegment { epoch:3, revision:1, from:1, to:2,
            start_ms:500, duration_ms:1000, sample_ms:250 });
        let v = serde_json::to_value(w).unwrap();
        assert_eq!(serde_json::from_value::<World>(v.clone()).unwrap(), w);
        assert_eq!(v["traffic"], 0.6);
        assert_eq!(v["people"], 1.0);
        let l: Legacy = serde_json::from_value(v).unwrap();
        assert_eq!((l.weather,l.hour,l.minute,l.second,l.ms_per_minute,l.ambient),(2,9,1,2,0,false));
        assert_eq!(w.weather_segment.unwrap().fraction(),0.0);
        let mid = w.advanced(std::time::Duration::from_millis(750));
        assert_eq!(mid.hour,9);
        assert_eq!(mid.weather_segment.unwrap().fraction(),0.5);
        assert_eq!(mid.advanced(std::time::Duration::from_secs(8)).weather_segment.unwrap().fraction(),1.0);
    }

    #[test]
    fn names_over_heads_are_one_optional_field_both_ways() {
        // A world from before the field reads as "not said".
        let old = r#"{"hour":9,"minute":1,"second":2,"ms_per_minute":0,"weather":2,"ambient":false}"#;
        let mut w: World = serde_json::from_str(old).unwrap();
        assert_eq!(w.nameplates, None);
        // Not said: not sent, so a server that never sets it changes no bytes.
        assert!(serde_json::to_value(w).unwrap().get("nameplates").is_none());
        // Said, it round-trips.
        w.nameplates = Some(false);
        let v = serde_json::to_value(w).unwrap();
        assert_eq!(v["nameplates"], false);
        assert_eq!(serde_json::from_value::<World>(v.clone()).unwrap(), w);
        // An older game's `World` has no such field and skips it.
        #[derive(Deserialize)]
        struct Legacy { hour: u8, ambient: bool }
        let l: Legacy = serde_json::from_value(v).unwrap();
        assert_eq!((l.hour, l.ambient), (9, false));
        // And through a whole Welcome, as a game that knows the field reads it.
        let welcome = r#"{"t":"welcome","id":1,"players":[],"world":{"hour":12,"minute":0,"second":0,"ms_per_minute":2000,"weather":0,"ambient":true,"nameplates":false},"objects":[]}"#;
        let ServerMsg::Welcome { world, .. } = serde_json::from_str(welcome).unwrap() else { panic!("not a welcome") };
        assert_eq!(world.nameplates, Some(false));
    }

    #[test]
    fn street_police_are_one_optional_field_both_ways() {
        let old = r#"{"hour":9,"minute":1,"second":2,"ms_per_minute":0,"weather":2,"ambient":true}"#;
        let mut w: World = serde_json::from_str(old).unwrap();
        assert_eq!(w.cops, None, "an older server says nothing");
        assert!(serde_json::to_value(w).unwrap().get("cops").is_none(), "nothing new is sent unless set");
        w.cops = Some(false);
        let v = serde_json::to_value(w).unwrap();
        assert_eq!(v["cops"], false);
        assert_eq!(serde_json::from_value::<World>(v.clone()).unwrap(), w);
        #[derive(Deserialize)]
        struct Legacy { hour: u8, ambient: bool }
        let l: Legacy = serde_json::from_value(v).unwrap();
        assert_eq!((l.hour, l.ambient), (9, true), "an older game skips it");
        let mut w: World = serde_json::from_str(old).unwrap();
        assert_eq!(w.hide_cash, None);
        w.hide_cash = Some(true);
        let v = serde_json::to_value(w).unwrap();
        assert_eq!(v["hide_cash"], true);
        assert_eq!(serde_json::from_value::<World>(v).unwrap(), w);
    }
}

/// Who may use a family of the F9 console's tools on a server: `[console]`
/// in `server.toml`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    /// Every player (the default: as before).
    #[default]
    All,
    /// Only the server's admins (`admins.txt`, as for `/kick`).
    Admin,
    /// Nobody.
    Off,
}

impl Access {
    /// Whether a player, an admin or not, may.
    pub fn lets(self, admin: bool) -> bool {
        match self { Access::All => true, Access::Admin => admin, Access::Off => false }
    }
}

/// `[console]`: who may use each family of the F9 console's tools. Only
/// `cars` reaches the server (`share` and `drop`): it refuses those itself.
/// The rest run in the player's own game, which refuses them when told.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ConsoleAccess {
    /// `car`, `share`, `directcars`, `drop`.
    pub cars: Access,
    /// `spawn`, `clone`, `walker`, `find`, `walk`, `stop`, `obey`, `health`, `del`.
    pub people: Access,
    /// FasterMP's own `tp` (a resource's `/tp` keeps its own rules), `spawnpoint`.
    pub moves: Access,
    /// `eval`, `execute`, `nui press`.
    pub code: Access,
    /// `loopback`, `fakelook`, `marker`, `notice`.
    pub tests: Access,
}

/// The families of the F9 console's tools, as bits in `Welcome`'s `console`.
pub mod console {
    pub const CARS: u32 = 1;
    pub const PEOPLE: u32 = 2;
    pub const MOVES: u32 = 4;
    pub const CODE: u32 = 8;
    pub const TESTS: u32 = 16;
    pub const ALL: u32 = CARS | PEOPLE | MOVES | CODE | TESTS;
    /// Each family's name, as in `[console]` and `console_access()`.
    pub const NAMES: [(u32, &str); 5] = [(CARS, "cars"), (PEOPLE, "people"), (MOVES, "moves"), (CODE, "code"), (TESTS, "tests")];
}

impl ConsoleAccess {
    /// The families a player may use here.
    pub fn bits(&self, admin: bool) -> u32 {
        [(self.cars, console::CARS), (self.people, console::PEOPLE), (self.moves, console::MOVES),
            (self.code, console::CODE), (self.tests, console::TESTS)]
            .into_iter().filter(|(a, _)| a.lets(admin)).fold(0, |b, (_, bit)| b | bit)
    }
    /// `bits` as a table for scripts: each family's name, and whether it may.
    pub fn table(bits: u32) -> serde_json::Value {
        serde_json::Value::Object(console::NAMES.iter().map(|(bit, name)| ((*name).to_owned(), (bits & bit != 0).into())).collect())
    }
    /// The access a family has.
    pub fn of(&self, family: u32) -> Access {
        match family {
            console::CARS => self.cars, console::PEOPLE => self.people, console::MOVES => self.moves,
            console::CODE => self.code, _ => self.tests,
        }
    }
}

#[test]
fn console_access_is_open_by_default_and_admin_only_when_set() {
    let open = ConsoleAccess::default();
    assert_eq!(open.bits(false), console::ALL);
    let set: ConsoleAccess = toml_like(r#"{"cars":"admin","code":"off"}"#);
    assert_eq!(set.bits(false), console::PEOPLE | console::MOVES | console::TESTS);
    assert_eq!(set.bits(true), console::ALL & !console::CODE);
    assert!(serde_json::from_str::<ConsoleAccess>(r#"{"car":"admin"}"#).is_err(), "a misspelt family is an error");
    assert!(serde_json::from_str::<ConsoleAccess>(r#"{"cars":"admins"}"#).is_err());
    fn toml_like(s: &str) -> ConsoleAccess { serde_json::from_str(s).unwrap() }
}

#[cfg(test)]
mod wanted_compat {
    use super::*;

    #[test]
    fn world_wanted_fields_are_optional_and_backward_compatible() {
        #[derive(Deserialize)]
        struct OldWorld {
            hour: u8,
            minute: u8,
            second: u8,
            ms_per_minute: u32,
            weather: u32,
            ambient: bool,
        }

        // Old World JSON without wanted/max_wanted leaves both None.
        let old =
            r#"{"hour":12,"minute":0,"second":0,"ms_per_minute":2000,"weather":0,"ambient":true}"#;
        let parsed: World = serde_json::from_str(old).unwrap();
        assert_eq!(parsed.wanted, None);
        assert_eq!(parsed.max_wanted, None);
        assert!(!parsed.effective_wanted());
        assert_eq!(parsed.effective_max_wanted(), 0);
        // With Build 193's SHARED_WANTED negotiated and no explicit World.wanted, police are enabled.
        assert!(parsed.effective_wanted_with(crate::world::SHARED_WANTED));
        assert_eq!(
            parsed.effective_max_wanted_with(crate::world::SHARED_WANTED),
            MAX_WANTED_LEVEL
        );
        // Without SHARED_WANTED (Build 192 or wanted = false), police stay off.
        assert!(!parsed.effective_wanted_with(0));
        assert_eq!(parsed.effective_max_wanted_with(0), 0);

        // Default World omits wanted and max_wanted (identical wire output to Build 192/193).
        let default_wire = serde_json::to_string(&World::default()).unwrap();
        assert_eq!(default_wire, old);
        assert!(!default_wire.contains("wanted"));
        assert!(!default_wire.contains("max_wanted"));

        // Enabled World roundtrips and older structs ignore the extra fields.
        let enabled = World {
            wanted: Some(true),
            max_wanted: Some(3),
            ..World::default()
        };
        assert!(enabled.effective_wanted());
        assert_eq!(enabled.effective_max_wanted(), 3);
        let wire = serde_json::to_string(&enabled).unwrap();
        assert_eq!(serde_json::from_str::<World>(&wire).unwrap(), enabled);
        let legacy: OldWorld = serde_json::from_str(&wire).unwrap();
        assert_eq!(
            (
                legacy.hour,
                legacy.minute,
                legacy.second,
                legacy.ms_per_minute,
                legacy.weather,
                legacy.ambient,
            ),
            (12, 0, 0, 2000, 0, true),
        );

        // Effective max_wanted clamping and explicit disabled override semantics
        // (even if SHARED_WANTED was negotiated at welcome time).
        let default_cap = World {
            wanted: Some(true),
            max_wanted: None,
            ..World::default()
        };
        assert_eq!(default_cap.effective_max_wanted(), MAX_WANTED_LEVEL);
        let over_cap = World {
            wanted: Some(true),
            max_wanted: Some(9),
            ..World::default()
        };
        assert_eq!(over_cap.effective_max_wanted(), MAX_WANTED_LEVEL);
        let zero_cap = World {
            wanted: Some(true),
            max_wanted: Some(0),
            ..World::default()
        };
        assert_eq!(zero_cap.effective_max_wanted(), 0);
        let disabled = World {
            wanted: Some(false),
            max_wanted: Some(4),
            ..World::default()
        };
        assert_eq!(disabled.effective_max_wanted(), 0);
        assert!(!disabled.effective_wanted_with(crate::world::SHARED_WANTED));
        assert_eq!(
            disabled.effective_max_wanted_with(crate::world::SHARED_WANTED),
            0
        );
    }

    #[test]
    fn wanted_messages_round_trip() {
        let client_msgs = [
            ClientMsg::WantedChanged { level: 3 },
            ClientMsg::Busted {
                pos: [10.5, -20.25, 3.0],
                wanted: 4,
            },
            ClientMsg::PedKilled {
                model: 0x1234_5678_9abc_def0,
                weapon: 0xdead_beef,
                pos: [1.0, 2.0, 3.0],
                is_law: true,
            },
        ];
        for msg in client_msgs {
            let json = serde_json::to_string(&msg).unwrap();
            assert_eq!(serde_json::from_str::<ClientMsg>(&json).unwrap(), msg);
        }

        let server_msgs = [ServerMsg::WantedSet { level: 5 }, ServerMsg::WantedClear];
        for msg in server_msgs {
            let json = serde_json::to_string(&msg).unwrap();
            assert_eq!(serde_json::from_str::<ServerMsg>(&json).unwrap(), msg);
        }
    }
}
