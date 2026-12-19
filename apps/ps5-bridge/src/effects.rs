//! XEL port, step 2: what scripts put in the world and do with our own player: `map.marks`, `marker.*`, `seat.*`,
//! `weapon.remove`, `health.*`. The rules, limits and words are FasterMP's (race.rs, world_markers.rs, seat.rs, combat.rs,
//! resources.rs of `mods/sixm`); this file decides, the Duo only carries out (SXB1 CMD 57-61, reports 0x62-0x64) and
//! undoes everything itself when the bridge goes quiet. See PROTOCOL.md.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

pub type Pos = [f32; 3];
pub const CMD_MARKS: u8 = 57;
pub const CMD_GROUND: u8 = 58;
pub const CMD_SEAT: u8 = 59;
pub const CMD_WEAPON: u8 = 60;
pub const CMD_HEALTH: u8 = 61;
/// PS5 -> bridge, twice a second while one of them is in use: what became of it.
pub const T_EFFECTS: u8 = 0x62;
/// PS5 -> bridge: the weapons our player carries.
pub const T_CARRIED: u8 = 0x63;
/// PS5 -> bridge: our player's health (Duo np_health.h: it ends a hold by itself after 10 minutes of a death).
pub const T_HEALTH: u8 = 0x64;

fn cmd(c: u8) -> Vec<u8> {
    let mut b = b"SXB1\x09".to_vec();
    b.push(c);
    b
}
fn put(b: &mut Vec<u8>, v: &[f32]) { for f in v { b.extend_from_slice(&f.to_le_bytes()); } }

pub fn joaat(text: &str) -> u32 {
    let mut h = 0u32;
    for b in text.bytes() {
        h = h.wrapping_add(b.to_ascii_lowercase().into());
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

// ---- map.marks (race.rs) ----

pub const MAX_MARKS: usize = 100;
const STYLE_OBJECTIVE: u32 = 0x1857_A152;
const STYLE_RACE: u32 = 0xC277_C3A0;
const SPRITE_RACE: u32 = 0x7FEC_961B;
const STYLE_STORE: u32 = 0xFF09_764C;
const PIN_COLOURS: [(&str, u32); 9] = [("white", 0), ("black", 0xBB36_0971), ("blue", 0xC277_C3A0), ("green", 0x7CB7_69AB), ("pink", 0x589C_BAB2),
    ("purple", 0x1EB0_123A), ("red", 0x93EF_B87C), ("teal", 0xC0C5_1D12), ("yellow", 0x2302_EB23)];
const ICON_COLOURS: [(&str, u32); 9] = [("white", 0x2F8D_C236), ("blue", 0x7674_3D16), ("green", 0x8ED5_9B22), ("grey", 0x07D2_56F7), ("pink", 0x20D2_D6CA),
    ("purple", 0x55AC_73F2), ("red", 0x50F4_99FF), ("teal", 0x8884_F563), ("yellow", 0x4CCD_B7E8)];

#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    /// 0 a blip, 1 the game's checkpoint beam, 2 the same with the finish flag.
    pub beam: u8,
    /// A race's start: a pink cylinder on the ground as well.
    pub start: bool,
    pub style: u32,
    /// 0: the style's own.
    pub sprite: u32,
    /// 0: none.
    pub tint: u32,
    pub pos: Pos,
    pub label: String,
}

fn icon(s: &str) -> Result<u32, String> {
    let hash = match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(hex) if (1..=8).contains(&hex.len()) => u32::from_str_radix(hex, 16).ok(),
        Some(_) => None,
        None if (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') => Some(joaat(s)),
        None => None,
    };
    hash.filter(|h| *h != 0).ok_or_else(|| format!("unknown map icon {s:?}: use a sprite's name or its 0x hash"))
}

pub fn label_text(name: &str) -> String {
    let t: String = name.chars().filter(|c| !c.is_control() && !matches!(c, '~' | '<' | '>')).take(32).collect();
    let t = t.trim();
    if t.is_empty() { "Player".to_owned() } else { t.to_owned() }
}

/// One mark as a script gave it, by PC's rules and with its words.
pub fn mark(pos: Pos, kind: &str, label: Option<&str>, icon_name: Option<&str>, colour: Option<&str>, icon_colour: Option<&str>) -> Result<Mark, String> {
    if !pos.iter().all(|c| c.is_finite() && c.abs() < 100_000.0) { return Err("a race mark needs finite x, y and z below 100000".into()); }
    let (beam, start, style, sprite, word) = match kind {
        "next" => (1, false, STYLE_OBJECTIVE, 0, "Checkpoint"),
        "after" => (0, false, STYLE_OBJECTIVE, 0, "Checkpoint"),
        "finish" => (2, false, STYLE_OBJECTIVE, 0, "Finish"),
        "grid" => (0, false, STYLE_OBJECTIVE, 0, "Grid"),
        "start" => (0, true, STYLE_RACE, SPRITE_RACE, "Race"),
        "organizer" => (0, false, STYLE_RACE, SPRITE_RACE, "Race organizer"),
        "place" => (0, false, STYLE_RACE, 0, "Place"),
        _ => return Err(format!("unknown race mark kind {kind:?}: use next, after, finish, grid, start, organizer or place")),
    };
    let icon = icon_name.map(icon).transpose()?;
    if icon.is_some() && beam > 0 { return Err("a next or finish mark is the game's own checkpoint: it takes no icon".into()); }
    let mut m = Mark { beam, start, style: if icon.is_some() { STYLE_STORE } else { style }, sprite: icon.unwrap_or(sprite), tint: 0, pos, label: label_text(label.unwrap_or(word)) };
    let (field, name, colours) = match (colour, icon_colour) {
        (None, None) => return Ok(m),
        (Some(_), Some(_)) => return Err("a mark takes colour (an icon on a pin) or icon_colour (an icon without one), not both".into()),
        (Some(c), None) => ("colour", c, &PIN_COLOURS),
        (None, Some(c)) => ("icon_colour", c, &ICON_COLOURS),
    };
    if beam > 0 { return Err(format!("a next or finish mark is the game's own checkpoint: it takes no {field}")); }
    if icon.is_none() { return Err(format!("a mark's {field} needs an icon")); }
    m.tint = colours.iter().find(|(n, _)| *n == name).map(|(_, t)| *t).ok_or_else(|| {
        format!("unknown {field} {name:?}: use {}", colours.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", "))
    })?;
    Ok(m)
}

// ---- marker.* (world_markers.rs) ----

pub const PER_RESOURCE: usize = 32;
pub const IN_ALL: usize = 128;
pub const ID_LEN: usize = 32;
const SHOW_WITHIN: f32 = 75.0;
const KEEP_WITHIN: f32 = 90.0;
/// The game's own markers alive at once.
pub const LIVE_AT_MOST: usize = 16;
const SWAP_GAIN: f32 = 5.0;
pub const PINK_CYLINDER: u32 = 0xEC03_2ADD;
/// How far above a race's start its cylinder stands.
const START_UP: f32 = 0.12;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Id { Name(String), Num(i64) }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spec { pub model: u32, pub colour: u32, pub at: Pos, pub rotation: Pos, pub scale: f32, pub alpha: f32 }

pub fn shape(s: &str) -> Option<u32> {
    Some(match s { "cylinder" => 0x94FD_AE17, "chevron" => 0x0C5B_4035, "pink_cylinder" => PINK_CYLINDER, _ => return None })
}
pub fn colour(s: &str) -> Option<u32> {
    if s.is_empty() || s.len() > 64 || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') { return None; }
    let n = s.to_ascii_lowercase();
    Some(if n.starts_with("color_") { joaat(&n) } else { joaat(&format!("color_{n}")) })
}

impl Spec {
    pub fn new(at: [f64; 3], model: u32, colour: u32, scale: f64, rotation: [f64; 3], alpha: f64) -> Result<Spec, String> {
        if !at.iter().all(|v| v.is_finite() && v.abs() <= 100_000.0) { return Err("marker.set: x, y and z are numbers within 100000 of the origin".into()); }
        if !scale.is_finite() || !(0.1f32..=10.0).contains(&(scale as f32)) { return Err("marker.set: scale is a number from 0.1 to 10".into()); }
        if !rotation.iter().all(|a| a.is_finite()) || !(0.0..=1.0).contains(&alpha) {
            return Err("marker.set: rotation must be finite degrees and alpha between 0 and 1".into());
        }
        Ok(Spec { model, colour, at: at.map(|v| v as f32), rotation: rotation.map(|a| a.rem_euclid(360.0) as f32), scale: scale as f32, alpha: alpha as f32 })
    }
}

#[derive(Default)]
pub struct Ground {
    wanted: BTreeMap<String, Vec<(Id, Spec)>>,
    live: Vec<(String, Id, Spec)>,
}

fn d2(a: Pos, b: Pos) -> f32 { (0..3).map(|i| (a[i] - b[i]).powi(2)).sum() }

impl Ground {
    pub fn set(&mut self, owner: &str, id: Id, spec: Spec) -> Result<(), String> {
        let all: usize = self.wanted.iter().filter(|(o, _)| !o.starts_with(STARTS)).map(|(_, l)| l.len()).sum();
        let list = self.wanted.entry(owner.to_owned()).or_default();
        if let Some(e) = list.iter_mut().find(|e| e.0 == id) { e.1 = spec; return Ok(()); }
        let full = if list.len() >= PER_RESOURCE { Some(format!("marker.set: at most {PER_RESOURCE} markers per resource")) }
            else if all >= IN_ALL { Some(format!("marker.set: at most {IN_ALL} markers in all")) } else { None };
        if let Some(why) = full {
            if list.is_empty() { self.wanted.remove(owner); }
            return Err(why);
        }
        list.push((id, spec));
        Ok(())
    }
    pub fn clear(&mut self, owner: &str, id: &Id) -> bool {
        let Some(list) = self.wanted.get_mut(owner) else { return false };
        let Some(at) = list.iter().position(|e| e.0 == *id) else { return false };
        list.remove(at);
        if list.is_empty() { self.wanted.remove(owner); }
        true
    }
    /// Which of them stand now: the nearest, shared fairly between resources, with a gap so that none flickers on the edge.
    fn step(&mut self, player: Option<Pos>) {
        let wanted = &self.wanted;
        let find = |o: &str, i: &Id| wanted.get(o).and_then(|l| l.iter().find(|e| e.0 == *i)).map(|e| e.1);
        self.live.retain(|(o, i, s)| find(o, i) == Some(*s) && player.is_none_or(|p| d2(p, s.at) <= KEEP_WITHIN * KEEP_WITHIN));
        let Some(player) = player else { return };
        let held = |live: &[(String, Id, Spec)], o: &str| live.iter().filter(|l| l.0 == o).count();
        let mut near: Vec<(f32, usize, &String, &Id, Spec)> = self.wanted.iter().flat_map(|(o, l)| l.iter().map(move |(i, s)| (o, i, *s)))
            .filter(|(o, i, s)| d2(player, s.at) <= SHOW_WITHIN * SHOW_WITHIN && !self.live.iter().any(|l| l.0 == **o && l.1 == **i))
            .map(|(o, i, s)| (d2(player, s.at), held(&self.live, o), o, i, s)).collect();
        near.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.total_cmp(&b.0)));
        for (d, _, owner, id, spec) in near {
            if self.live.len() >= LIVE_AT_MOST {
                let mine = held(&self.live, owner);
                let crowded = (0..self.live.len()).map(|i| (i, held(&self.live, &self.live[i].0), d2(player, self.live[i].2.at)))
                    .filter(|c| c.1 > mine + 1).max_by(|a, b| a.1.cmp(&b.1).then(a.2.total_cmp(&b.2))).map(|c| c.0);
                let replace = crowded.or_else(|| self.live.iter().enumerate()
                    .filter(|(_, l)| (l.0 == *owner || mine == 0) && d.sqrt() + SWAP_GAIN <= d2(player, l.2.at).sqrt())
                    .max_by(|(_, a), (_, b)| d2(player, a.2.at).total_cmp(&d2(player, b.2.at))).map(|(i, _)| i));
                let Some(r) = replace else { continue };
                self.live.swap_remove(r);
            }
            self.live.push((owner.clone(), id.clone(), spec));
        }
    }
}
/// The owner the cylinders at race starts are kept under (no resource's name has a space).
const STARTS: &str = "map.marks ";

// ---- seat.* (seat.rs) ----

pub const LAST_SEAT: i32 = 14;
const SEAT_FOR: f64 = 20.0;

#[derive(Clone, Debug, PartialEq)]
struct Ask { owner: String, car: u32, seat: Option<i32> }

#[derive(Default)]
struct Seat {
    serial: u8,
    live: Option<(Ask, Instant)>,
    ended: Option<(Ask, Instant)>,
    leave: Option<Instant>,
}

// ---- together ----

/// What the PS5 last said of them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Report { pub marks: u8, pub marks_live: u8, pub ground_live: u8, pub seat: u8, pub seat_result: u8, pub weapon: u8, pub weapon_result: u8, pub flags: u8 }

pub fn get_report(b: &[u8]) -> Option<Report> {
    (b.len() == 8 && b[4] <= 6 && b[6] <= 3).then(|| Report { marks: b[0], marks_live: b[1], ground_live: b[2], seat: b[3], seat_result: b[4], weapon: b[5], weapon_result: b[6], flags: b[7] })
}
/// u8 n, n x u32 (3 bytes of padding first, so it is never under 8 bytes).
pub fn get_carried(b: &[u8]) -> Option<Vec<u32>> {
    let n = *b.first()? as usize;
    (n <= 25 && b.len() == 4 + 4 * n).then(|| b[4..].chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect())
}
/// u8 serial done, u8 1 it worked, u8 1 dead, i32 health, i32 the most (np_health.inc: 16 bytes with the 5 of the header).
pub fn get_health(b: &[u8]) -> Option<Health> {
    let i = |k: usize| i32::from_le_bytes(b[k..k + 4].try_into().unwrap());
    (b.len() == 11 && b[1] <= 1 && b[2] <= 1).then(|| Health { serial: b[0], ok: b[1] == 1, dead: b[2] == 1, now: i(3), most: i(7) })
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Health { pub serial: u8, pub ok: bool, pub dead: bool, pub now: i32, pub most: i32 }

/// The state of our player the rules need.
#[derive(Clone, Copy, Debug, Default)]
pub struct Me { pub pos: Option<Pos>, pub in_car: bool, pub dead: bool, pub moving: bool }

/// The seats of a car other players hold (bit 0 the driver's), and whether the car is ours.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Claims { pub seats: u32, pub ours: bool, pub known: bool }

#[derive(Default)]
pub struct Effects {
    marks: BTreeMap<String, Vec<Mark>>,
    pub ground: Ground,
    seat: Seat,
    carried: Option<(Vec<u32>, Instant)>,
    weapon: (u8, u32, Option<Instant>),
    /// One the game didn't take though the script was told it would: asked again, as often as XEL asks (hash, times, when last).
    weapon_again: Option<(u32, u8, Instant)>,
    /// One that wasn't in the list: only a newer list can say it isn't carried (they come every 3 s).
    weapon_missing: Option<(u32, Instant)>,
    health_at: Option<(Health, Instant)>,
    /// serial, 1 set / 2 revive, amount, place, when; when a revive was last reported done.
    health_ask: Option<(u8, u8, i32, Option<Pos>, Instant)>,
    health_serial: u8,
    holds: std::collections::BTreeSet<String>,
    sent: Sent,
    pub report: Option<(Report, Instant)>,
}
#[derive(Default)]
struct Sent { marks: Vec<Mark>, serial: u8, marks_at: Option<Instant>, full_at: Option<Instant>, ground: Vec<u8>, ground_at: Option<Instant>, seat: Vec<u8>, seat_at: Option<Instant>, weapon: Vec<u8>, weapon_at: Option<Instant>, health: Vec<u8>, health_at: Option<Instant> }

const EACH: Duration = Duration::from_secs(1);

impl Effects {
    pub fn map_marks(&mut self, owner: &str, marks: Vec<Mark>) {
        let starts: Vec<(Id, Spec)> = marks.iter().filter(|m| m.start).enumerate().map(|(i, m)| (Id::Num(i as i64),
            Spec { model: PINK_CYLINDER, colour: joaat("color_red"), at: [m.pos[0], m.pos[1], m.pos[2] + START_UP], rotation: [0.0; 3], scale: 1.0, alpha: 1.0 })).collect();
        let key = format!("{STARTS}{owner}");
        if starts.is_empty() { self.ground.wanted.remove(&key); } else { self.ground.wanted.insert(key, starts); }
        if marks.is_empty() { self.marks.remove(owner); } else { self.marks.insert(owner.to_owned(), marks); }
    }

    pub fn seat_put(&mut self, owner: &str, car: Option<u32>, seat: Option<i32>, secs: Option<f64>) -> Result<(), &'static str> {
        let s = &mut self.seat;
        let Some(car) = car else {
            if s.live.as_ref().is_some_and(|l| l.0.owner == owner) { s.live = None; s.serial = s.serial.wrapping_add(1); }
            if s.ended.as_ref().is_some_and(|e| e.0.owner == owner) { s.ended = None; }
            return Ok(());
        };
        let ask = Ask { owner: owner.to_owned(), car, seat };
        if let Some((live, _)) = &s.live {
            if live.owner != owner { return Err("another resource is seating the player"); }
            if *live == ask { return Ok(()); }
        } else if s.ended.as_ref().is_some_and(|(a, t)| *a == ask && t.elapsed() < Duration::from_secs(2)) {
            return Err("that seat was asked for a moment ago; ask again in 2 s");
        }
        s.live = Some((ask, Instant::now() + Duration::from_secs_f64(secs.unwrap_or(SEAT_FOR))));
        s.leave = None;
        s.serial = s.serial.wrapping_add(1);
        Ok(())
    }
    pub fn seat_leave(&mut self, me: Me) -> Result<(), &'static str> {
        if me.pos.is_none() { return Err("no player"); }
        if !me.in_car { return Err("not in a vehicle"); }
        if me.moving { return Err("moving"); }
        if me.dead { return Err("dead"); }
        if self.seat.leave.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) { return Ok(()); } // on their way out
        self.seat.live = None;
        self.seat.leave = Some(Instant::now());
        self.seat.serial = self.seat.serial.wrapping_add(1);
        Ok(())
    }

    /// True: it is being taken. What the game then says goes to the log (`told`).
    pub fn weapon_remove(&mut self, hash: u32, me: Me) -> Result<(), &'static str> {
        if hash == 0x5595_784F { return Err("bare hands"); }
        if me.pos.is_none() { return Err("no player"); }
        if me.dead { return Err("dead"); }
        if me.in_car { return Err("in car"); }
        let Some((list, at)) = &mut self.carried else { return Err("not ready") };
        if at.elapsed() > Duration::from_secs(10) { return Err("not ready"); }
        let Some(i) = list.iter().position(|w| *w == hash) else {
            let asked = match self.weapon_missing { Some((h, t)) if h == hash => t, _ => { self.weapon_missing = Some((hash, Instant::now())); return Err("not ready"); } };
            return Err(if *at > asked { "not carried" } else { "not ready" });
        };
        if self.weapon.2.is_some_and(|t| t.elapsed() < Duration::from_millis(1500)) { return Err("one at a time"); }
        list.remove(i);
        self.weapon = (self.weapon.0.wrapping_add(1), hash, Some(Instant::now()));
        self.weapon_again = Some((hash, 0, Instant::now()));
        // asked for again while it is on its way: not there any more, once it is gone
        self.weapon_missing = None;
        Ok(())
    }

    /// The server gives this one: an earlier ask to take it away no longer counts.
    pub fn weapon_kept(&mut self, hash: u32) {
        if self.weapon_again.is_some_and(|a| a.0 == hash) { self.weapon_again = None; }
        self.weapon_missing = None;
    }

    pub fn health_now(&self) -> Option<Health> { self.health_at.filter(|h| h.1.elapsed() < Duration::from_millis(2500)).map(|h| h.0) }
    fn ask_health(&mut self, op: u8, n: i32, at: Option<Pos>) {
        self.health_serial = self.health_serial.wrapping_add(1);
        self.health_ask = Some((self.health_serial, op, n, at, Instant::now()));
    }
    /// The health it will have; None: refused (no player, or dead and not asked to die).
    pub fn health_set(&mut self, n: i32) -> Option<i32> {
        let h = self.health_now()?;
        if h.dead || h.most <= 0 { return None; }
        let n = n.min(h.most);
        if !self.health_ask.is_some_and(|a| a.1 == 1 && a.2 == n && a.4.elapsed() < Duration::from_millis(500)) { self.ask_health(1, n, None); }
        Some(n)
    }
    /// True once the PS5 says they are up. The first call asks, so a script that tries again (as PC's do) gets its true then.
    pub fn health_revive(&mut self, at: Option<Pos>) -> bool {
        let Some(h) = self.health_now() else { return false };
        if let Some((serial, 2, _, _, when)) = self.health_ask {
            if h.serial == serial {
                self.health_ask = None;
                if h.ok { return true; }
            } else if when.elapsed() < Duration::from_secs(3) { return false; }
        }
        if h.dead { self.ask_health(2, 0, at); }
        false
    }
    pub fn health_hold(&mut self, owner: &str, on: bool) -> bool {
        if self.health_now().is_none() { return false; }
        if on { self.holds.insert(owner.to_owned()); } else { self.holds.remove(owner); }
        true
    }

    pub fn release(&mut self, owner: &str) {
        self.map_marks(owner, Vec::new());
        self.ground.wanted.remove(owner);
        let _ = self.seat_put(owner, None, None, None);
        self.holds.remove(owner);
    }

    /// The PS5's report; what there is to say in the log.
    pub fn told(&mut self, r: Report) -> Option<String> {
        self.report = Some((r, Instant::now()));
        let s = &mut self.seat;
        if r.seat == s.serial && let Some((ask, _)) = &s.live {
            let why = match r.seat_result { 1 => "in the seat", 2 => "the car has no such seat", _ => "" };
            if !why.is_empty() {
                let line = format!("seat.put ({}): {why}", ask.owner);
                s.ended = s.live.take().map(|l| (l.0, Instant::now()));
                return Some(line);
            }
        }
        if let Some(at) = self.weapon.2 && r.weapon == self.weapon.0 && r.weapon_result > 0 {
            let line = format!("weapon.remove {:08x}: {} ({} ms)", self.weapon.1, match r.weapon_result { 1 => "taken", 2 => "not carried", _ => "the game would not take it" }, at.elapsed().as_millis());
            self.weapon.2 = None;
            if r.weapon_result != 3 { self.weapon_again = None; }
            return Some(line);
        }
        None
    }
    pub fn told_carried(&mut self, list: Vec<u32>) { self.carried = Some((list, Instant::now())); }
    pub fn told_health(&mut self, h: Health) { self.health_at = Some((h, Instant::now())); }

    /// What goes to the PS5 now. `claims`: who sits in a car. `health`: that game side is switched on.
    pub fn out(&mut self, me: Me, claims: impl Fn(u32) -> Claims, weapons: bool, health: bool) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let due = |at: Option<Instant>| at.is_none_or(|t| t.elapsed() >= EACH);
        let fresh = self.report.filter(|r| r.1.elapsed() < Duration::from_millis(2500)).map(|r| r.0);

        // the marks: all of them when they change and until the PS5 has them, else a word that they stand
        let want: Vec<Mark> = self.marks.values().flatten().take(MAX_MARKS).cloned().collect();
        let s = &mut self.sent;
        let changed = want != s.marks;
        if changed { s.serial = s.serial.wrapping_add(1); s.marks = want; }
        if changed || (due(s.marks_at) && (!s.marks.is_empty() || fresh.is_some_and(|r| r.marks_live > 0))) {
            s.marks_at = Some(Instant::now());
            let has = !changed && fresh.is_some_and(|r| r.marks == s.serial);
            if has || (!changed && s.full_at.is_some_and(|t| t.elapsed() < Duration::from_millis(1500))) {
                let mut b = cmd(CMD_MARKS);
                b.extend_from_slice(&[s.serial, s.marks.len() as u8, 0, 0]);
                out.push(b);
            } else { s.full_at = Some(Instant::now()); out.extend(marks(s.serial, &s.marks)); }
        }

        self.ground.step(me.pos);
        let mut b = cmd(CMD_GROUND);
        b.push(self.ground.live.len() as u8);
        for (_, _, m) in &self.ground.live {
            b.extend_from_slice(&m.model.to_le_bytes());
            b.extend_from_slice(&m.colour.to_le_bytes());
            put(&mut b, &m.at); put(&mut b, &m.rotation); put(&mut b, &[m.scale, m.alpha]);
        }
        let s = &mut self.sent;
        if b != s.ground && !(s.ground.is_empty() && b.len() == 7) || (due(s.ground_at) && b.len() > 7) { s.ground = b.clone(); s.ground_at = Some(Instant::now()); out.push(b); }

        if self.seat.live.as_ref().is_some_and(|l| Instant::now() >= l.1) {
            self.seat.ended = self.seat.live.take().map(|l| (l.0, Instant::now()));
            self.seat.serial = self.seat.serial.wrapping_add(1);
        }
        if self.seat.leave.is_some_and(|t| t.elapsed() > Duration::from_secs(3)) { self.seat.leave = None; }
        let (mut action, mut seat, mut car, mut taken) = (0u8, 0i32, 0u32, 0u32);
        if self.seat.leave.is_some() { action = 1; }
        else if let Some((ask, _)) = self.seat.live.as_ref().filter(|_| !me.moving && !me.dead) {
            let c = claims(ask.car);
            // another player's car: its driver's seat only when nobody sits in it
            if c.known && !(ask.seat == Some(-1) && !c.ours && c.seats != 0) { (action, seat, car, taken) = (2, ask.seat.unwrap_or(-2), ask.car, c.seats); }
        }
        let mut b = cmd(CMD_SEAT);
        b.extend_from_slice(&[self.seat.serial, action, seat as i8 as u8]);
        b.extend_from_slice(&car.to_le_bytes());
        b.extend_from_slice(&taken.to_le_bytes());
        if (b != s.seat && !(s.seat.is_empty() && action == 0)) || (action > 0 && s.seat_at.is_none_or(|t| t.elapsed() >= EACH)) { s.seat = b.clone(); s.seat_at = Some(Instant::now()); out.push(b); }

        if weapons {
            let quiet = self.weapon.2.is_none_or(|t| t.elapsed() > Duration::from_secs(3));
            if let Some((hash, n, at)) = self.weapon_again && quiet && at.elapsed() >= Duration::from_secs(3) {
                if n >= 20 { self.weapon_again = None; } else {
                    self.weapon_again = Some((hash, n + 1, Instant::now()));
                    if !me.in_car && !me.dead && me.pos.is_some() { self.weapon = (self.weapon.0.wrapping_add(1), hash, Some(Instant::now())); }
                }
            }
            let mut b = cmd(CMD_WEAPON);
            b.push(self.weapon.0);
            b.extend_from_slice(&self.weapon.2.filter(|t| t.elapsed() < Duration::from_secs(3)).map_or(0, |_| self.weapon.1).to_le_bytes());
            if b != self.sent.weapon || self.sent.weapon_at.is_none_or(|t| t.elapsed() >= EACH) { self.sent.weapon = b.clone(); self.sent.weapon_at = Some(Instant::now()); out.push(b); }
        }
        if health {
            let ask = self.health_ask.filter(|a| a.4.elapsed() < Duration::from_secs(3));
            let mut b = cmd(CMD_HEALTH);
            b.extend_from_slice(&[ask.map_or(self.health_serial, |a| a.0), ask.map_or(0, |a| a.1), !self.holds.is_empty() as u8, ask.is_some_and(|a| a.3.is_some()) as u8]);
            b.extend_from_slice(&ask.map_or(0, |a| a.2).to_le_bytes());
            put(&mut b, &ask.and_then(|a| a.3).unwrap_or_default());
            if b != self.sent.health || self.sent.health_at.is_none_or(|t| t.elapsed() >= EACH) { self.sent.health = b.clone(); self.sent.health_at = Some(Instant::now()); out.push(b); }
        }
        out
    }

    /// Another PS5 session, or another server: what was sent counts for nothing.
    pub fn forget_sent(&mut self) {
        let serial = self.sent.serial;
        self.sent = Sent { serial, ..Default::default() };
        self.report = None; self.carried = None; self.health_at = None; self.health_ask = None;
    }
}

/// u8 serial, u8 how many in all, u8 the first here, u8 how many here, each: u8 beam, u32 style, u32 sprite, u32 tint,
/// 3 f32, u8 length, label.
fn marks(serial: u8, list: &[Mark]) -> Vec<Vec<u8>> {
    let (mut out, mut first) = (Vec::new(), 0);
    while first < list.len().max(1) {
        let mut b = cmd(CMD_MARKS);
        b.extend_from_slice(&[serial, list.len() as u8, first as u8, 0]);
        let mut n = 0u8;
        for m in &list[first.min(list.len())..] {
            let mut t: String = m.label.chars().map(|c| if c.is_ascii() { c } else { '?' }).collect();
            t.truncate(32);
            if b.len() + 26 + t.len() > 1100 { break; }
            b.push(m.beam);
            for v in [m.style, m.sprite, m.tint] { b.extend_from_slice(&v.to_le_bytes()); }
            put(&mut b, &m.pos);
            b.push(t.len() as u8);
            b.extend_from_slice(t.as_bytes());
            n += 1;
        }
        b[9] = n;
        first += n.max(1) as usize;
        out.push(b);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: Me = Me { pos: Some([0.0; 3]), in_car: false, dead: false, moving: false };
    fn place(x: f32) -> Mark { mark([x, 2.0, 3.0], "place", Some("Bank"), Some("blip_bank"), Some("red"), None).unwrap() }
    fn spec(x: f64) -> Spec { Spec::new([x, 0.0, 0.0], shape("cylinder").unwrap(), colour("red").unwrap(), 1.0, [0.0, 0.0, 370.0], 1.0).unwrap() }
    fn out(e: &mut Effects, me: Me) -> Vec<Vec<u8>> { e.out(me, |_| Claims { seats: 0, ours: true, known: true }, false, false) }
    fn of(v: &[Vec<u8>], c: u8) -> Vec<&Vec<u8>> { v.iter().filter(|b| b[5] == c).collect() }

    #[test]
    fn marks_by_pcs_rules() {
        assert!(mark([f32::NAN, 0.0, 0.0], "next", None, None, None, None).is_err());
        assert!(mark([0.0, 2e5, 0.0], "next", None, None, None, None).is_err());
        assert!(mark([0.0; 3], "boost", None, None, None, None).is_err());
        assert!(mark([0.0; 3], "next", None, Some("0x12"), None, None).is_err());
        assert!(mark([0.0; 3], "place", None, None, Some("red"), None).is_err(), "a colour needs an icon");
        assert!(mark([0.0; 3], "place", None, Some("a"), Some("red"), Some("red")).is_err());
        for bad in ["", "0x", "0x0", "0x123456789", "0xZZ", "two words", "caf\u{e9}"] { assert!(mark([0.0; 3], "place", None, Some(bad), None, None).is_err(), "{bad:?}"); }
        let m = mark([1.0, 2.0, 3.0], "next", Some("~Check<point> 2~"), None, None, None).unwrap();
        assert_eq!((m.label.as_str(), m.beam, m.style), ("Checkpoint 2", 1, STYLE_OBJECTIVE));
        let m = place(1.0);
        assert_eq!((m.style, m.sprite, m.tint), (STYLE_STORE, joaat("blip_bank"), 0x93EF_B87C));
        assert_eq!(mark([0.0; 3], "start", None, None, None, None).unwrap().sprite, joaat("blip_race").max(SPRITE_RACE).min(SPRITE_RACE));
    }

    #[test]
    fn marks_go_out_whole_and_again_until_they_stand() {
        let mut e = Effects::default();
        assert!(out(&mut e, HERE).is_empty(), "nothing asked, nothing sent");
        e.map_marks("xel_core", (0..100).map(|i| place(i as f32)).collect());
        e.map_marks("zz", vec![place(-1.0)]);
        let v = out(&mut e, HERE);
        let parts = of(&v, CMD_MARKS);
        assert!(parts.len() == 3 && parts.iter().all(|b| b.len() <= 1100 && b[7] == 100 && b[6] == parts[0][6]));
        assert_eq!(parts.iter().map(|b| b[9] as usize).sum::<usize>(), 100, "PC's most, in resource order");
        assert_eq!(parts[1][8], parts[0][9], "each part says where it starts");
        assert_eq!(&parts[0][10..15], &[0, 0x4C, 0x76, 0x09, 0xFF]);
        assert!(out(&mut e, HERE).is_empty());
        // the PS5 hasn't got them: after a while everything again; it has: one short word
        e.sent.marks_at = None; e.sent.full_at = None;
        assert!(of(&out(&mut e, HERE), CMD_MARKS).len() == 3);
        e.told(Report { marks: e.sent.serial, marks_live: 100, ..Default::default() });
        e.sent.marks_at = None; e.sent.full_at = None;
        assert_eq!(out(&mut e, HERE), [[b"SXB1\x09\x39".as_slice(), &[e.sent.serial, 100, 0, 0]].concat()]);
        e.release("xel_core"); e.release("zz");
        assert_eq!(out(&mut e, HERE)[0][7..], [0, 0, 0], "none: said at once");
    }

    #[test]
    fn ground_markers_near_us_only() {
        let mut e = Effects::default();
        for i in 0..32 { e.ground.set("a", Id::Num(i), spec(i as f64 * 2.0)).unwrap(); }
        assert!(e.ground.set("a", Id::Num(99), spec(0.0)).unwrap_err().contains("32 markers per resource"));
        e.ground.set("a", Id::Num(1), spec(2.0)).unwrap();
        let v = out(&mut e, HERE);
        assert_eq!((v[0][5], v[0][6] as usize, v[0].len()), (CMD_GROUND, LIVE_AT_MOST, 7 + 40 * LIVE_AT_MOST));
        // a second resource gets its share at once; the first loses its farthest
        e.ground.set("b", Id::Name("door".into()), spec(40.0)).unwrap();
        out(&mut e, HERE);
        assert!(e.ground.live.iter().any(|l| l.0 == "b") && e.ground.live.len() == 16 && !e.ground.live.iter().any(|l| l.1 == Id::Num(15)));
        e.release("a");
        out(&mut e, Me { pos: Some([129.0, 0.0, 0.0]), ..HERE });
        assert_eq!(e.ground.live.len(), 1, "kept to 90 m");
        out(&mut e, Me { pos: Some([131.0, 0.0, 0.0]), ..HERE });
        assert_eq!(e.ground.live.len(), 0);
        out(&mut e, Me { pos: Some([120.0, 0.0, 0.0]), ..HERE });
        assert_eq!(e.ground.live.len(), 0, "made within 75 m");
        assert!(e.ground.clear("b", &Id::Name("door".into())) && !e.ground.clear("b", &Id::Name("door".into())));
        // a race's start has its cylinder
        e.map_marks("race", vec![mark([1.0, 2.0, 3.0], "start", None, None, None, None).unwrap()]);
        out(&mut e, HERE);
        assert_eq!(e.ground.live[0].2.model, PINK_CYLINDER);
        e.release("race");
        assert_eq!(of(&out(&mut e, HERE), CMD_GROUND)[0][6], 0);
        for bad in [Spec::new([1e6, 0.0, 0.0], 1, 1, 1.0, [0.0; 3], 1.0), Spec::new([0.0; 3], 1, 1, 11.0, [0.0; 3], 1.0), Spec::new([0.0; 3], 1, 1, 1.0, [f64::NAN, 0.0, 0.0], 1.0), Spec::new([0.0; 3], 1, 1, 1.0, [0.0; 3], 2.0)] { assert!(bad.is_err()); }
        assert_eq!((shape("cube"), colour("no way"), colour("Color_Red") == colour("red")), (None, None, true));
    }

    #[test]
    fn a_seat_is_asked_for_until_it_is_taken() {
        let mut e = Effects::default();
        e.seat_put("xel_school", Some(7), Some(-1), Some(20.0)).unwrap();
        let first = out(&mut e, HERE);
        assert_eq!(first[0][5..], [CMD_SEAT, 1, 2, 255, 7, 0, 0, 0, 0, 0, 0, 0]);
        assert!(e.seat_put("other", Some(8), None, None).is_err());
        e.seat_put("xel_school", Some(7), Some(-1), Some(20.0)).unwrap();
        assert!(out(&mut e, HERE).is_empty(), "asked every frame: the same one");
        assert_eq!(out(&mut e, Me { moving: true, ..HERE })[0][7], 0, "not while a move is under way");
        assert_eq!(e.told(Report { seat: 0, seat_result: 1, ..Default::default() }), None, "an older one's answer");
        assert_eq!(e.told(Report { seat: 1, seat_result: 1, ..Default::default() }).unwrap(), "seat.put (xel_school): in the seat");
        assert!(e.seat_put("xel_school", Some(7), Some(-1), None).unwrap_err().contains("a moment ago"));
        // another player's car with someone in it: its wheel is not ours
        e.seat_put("xel_school", Some(9), Some(-1), None).unwrap();
        let v = e.out(HERE, |_| Claims { seats: 2, ours: false, known: true }, false, false);
        assert!(v.is_empty() || v[0][7] == 0);
        let v = e.out(HERE, |_| Claims { seats: 2, ours: true, known: true }, false, false);
        assert_eq!((v[0][7], v[0][13]), (2, 2));
        // out of it
        assert_eq!(e.seat_leave(HERE), Err("not in a vehicle"));
        assert_eq!(e.seat_leave(Me { in_car: true, ..HERE }), Ok(()));
        let (a, b) = (out(&mut e, HERE), e.seat_leave(Me { in_car: true, ..HERE }));
        assert_eq!((a[0][7], b, out(&mut e, HERE).len()), (1, Ok(()), 0));
        e.release("xel_school");
    }

    #[test]
    fn a_weapon_is_taken_when_carried() {
        let mut e = Effects::default();
        let run = |e: &mut Effects| e.out(HERE, |_| Claims::default(), true, false);
        assert_eq!(run(&mut e)[0][5..], [CMD_WEAPON, 0, 0, 0, 0, 0], "asks for the list");
        assert_eq!(e.weapon_remove(0x29E4_8687, HERE), Err("not ready"));
        e.told_carried(get_carried(&[2, 0, 0, 0, 0x87, 0x86, 0xE4, 0x29, 1, 0, 0, 0]).unwrap());
        assert_eq!(e.weapon_remove(0x5595_784F, HERE), Err("bare hands"));
        assert_eq!(e.weapon_remove(5, HERE), Err("not ready"), "perhaps given after this list");
        e.told_carried(vec![0x29E4_8687, 1]);
        assert_eq!(e.weapon_remove(5, HERE), Err("not carried"));
        assert_eq!(e.weapon_remove(1, Me { in_car: true, ..HERE }), Err("in car"));
        assert_eq!(e.weapon_remove(1, Me { dead: true, ..HERE }), Err("dead"));
        assert_eq!(e.weapon_remove(0x29E4_8687, HERE), Ok(()));
        assert_eq!(run(&mut e)[0][6..], [1, 0x87, 0x86, 0xE4, 0x29]);
        assert_eq!(e.weapon_remove(0x29E4_8687, HERE), Err("not ready"), "already on its way");
        assert!(e.told(Report { weapon: 1, weapon_result: 1, ..Default::default() }).unwrap().contains("taken"));
        assert_eq!(run(&mut e)[0][6..], [1, 0, 0, 0, 0], "done: no longer asked");
        // the game refuses: asked again 3 s later, not in a car, and no more once it is gone
        let later = |e: &mut Effects| { let a = e.weapon_again.as_mut().unwrap(); a.2 -= Duration::from_secs(4); };
        e.weapon.2 = None;
        assert_eq!(e.weapon_remove(1, HERE), Ok(()));
        e.told(Report { weapon: 2, weapon_result: 3, ..Default::default() });
        assert_eq!(run(&mut e)[0][6..], [2, 0, 0, 0, 0], "not at once");
        later(&mut e);
        e.out(Me { in_car: true, ..HERE }, |_| Claims::default(), true, false);
        assert_eq!(e.weapon.0, 2, "not in a car");
        later(&mut e);
        assert_eq!(run(&mut e)[0][6..], [3, 1, 0, 0, 0]);
        e.told(Report { weapon: 3, weapon_result: 1, ..Default::default() });
        assert!(e.weapon_again.is_none());
        assert!(get_carried(&[3, 0, 0, 0, 1, 0, 0, 0]).is_none() && get_report(&[0; 7]).is_none() && get_health(&[0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0]).is_none());
        assert_eq!(get_health(&[0, 0, 0, 0x82, 0, 0, 0, 0x82, 0, 0, 0]), Some(Health { serial: 0, ok: false, dead: false, now: 130, most: 130 }), "as read on a PS5");
    }

    #[test]
    fn health_by_pcs_answers() {
        let mut e = Effects::default();
        let run = |e: &mut Effects| e.out(HERE, |_| Claims::default(), false, true);
        assert_eq!((e.health_set(50), e.health_revive(None), e.health_hold("x", true)), (None, false, false), "no player yet");
        let alive = Health { serial: 0, ok: false, dead: false, now: 120, most: 200 };
        e.told_health(alive);
        assert_eq!(e.health_set(100_000), Some(200), "the character's own most");
        assert_eq!(run(&mut e)[0][5..14], [CMD_HEALTH, 1, 1, 0, 0, 200, 0, 0, 0]);
        assert!(e.health_hold("xel_core", true));
        assert_eq!(run(&mut e)[0][8], 1);
        assert!(!e.health_revive(None), "alive");
        e.told_health(Health { dead: true, now: 0, ..alive });
        assert_eq!(e.health_set(10), None);
        assert!(!e.health_revive(Some([1.0, 2.0, 3.0])), "asked");
        assert!(!e.health_revive(None), "on its way, not asked twice");
        assert_eq!(run(&mut e)[0][6..10], [2, 2, 1, 1]);
        e.told_health(Health { serial: 2, ok: true, ..alive });
        assert!(e.health_revive(None), "up");
        assert!(!e.health_revive(None), "and only once");
        e.release("xel_core");
        assert_eq!(run(&mut e)[0][8], 0, "a stopped resource holds nobody down");
    }
}
