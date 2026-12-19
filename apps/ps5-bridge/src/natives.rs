//! M15b75: the script functions that only need a game function or two: `ammo.*`, `weapon.current`, `car.door(s)`, `car.horn`,
//! `car.*_keys`, `ped.set`, `screen.effect`. The game function runs on the PS5 (SXB1 CMD 72, whose body is an SXH1 CALL;
//! answer 0x6f, an SXH1 RESULT). A server's script never names one: only the fixed list in `f` is ever sent.
//! A script's call answers at once, as on PC, from what was read a moment ago; reading goes on only while somebody asks.
//! The Duo undoes freeze, invincible and effects itself when the bridge goes quiet. Rules and words are FasterMP's.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::{Duration, Instant};

pub const CMD_CALL: u8 = 72;
pub const T_RESULT: u8 = 0x6f;
/// u8 on: our player flies (Duo np_noclip.h); said each half second, and it ends by itself without.
pub const CMD_NOCLIP: u8 = 73;

/// Where the game's functions are (01.002.001).
mod f {
    pub const PLAYER_PED_ID: u32 = 0x707c1d0;
    pub const CURRENT_WEAPON: u32 = 0x717d7e0;
    pub const SELECTED_WEAPON: u32 = 0x717f860;
    pub const AMMO_TYPE: u32 = 0x7186020;
    pub const AMMO: u32 = 0x7179f50;
    pub const SET_AMMO: u32 = 0x717a720;
    pub const MAX_AMMO: u32 = 0x7177200;
    pub const VEHICLE: u32 = 0x6eeeb50;
    pub const DOOR_ANGLE: u32 = 0x71ab820;
    pub const DOOR_OPEN: u32 = 0x719aa50;
    pub const DOOR_SHUT: u32 = 0x719ab30;
    pub const PRESSING_HORN: u32 = 0x70416d0;
    /// The game's key lock ("Clone Key": it will not start), FasterMP's car_keys.rs.
    pub const KEY_LOCKED: u32 = 0x71a4180;
    pub const NEEDS_KEYS: u32 = 0x71c2f80;
    pub const NEVER_UNLOCKS: u32 = 0x71b7530;
    pub const DOORS_LOCKED: u32 = 0x71a3c20;
    pub const FREEZE: u32 = 0x6f641e0;
    pub const INVINCIBLE: u32 = 0x6f63a70;
    pub const CAN_RAGDOLL: u32 = 0x703ed40;
    /// GIVE_PED_NM_MESSAGE (ped, what): u32 task, i32 least ms, i32 most ms, 0 up to 0x90 bytes, as PC's routine has it.
    pub const NM_MESSAGE: u32 = 0x7051b20;
    pub const VELOCITY: u32 = 0x6f61490;
    pub const EFFECT_PLAY: u32 = 0x6f88760;
    pub const EFFECT_STOP: u32 = 0x6f88a90;
    pub const FILTER: u32 = 0x6f88eb0;
    pub const FILTER_STRENGTH: u32 = 0x6f88150;
    pub const FILTER_CLEAR: u32 = 0x6f84040;
}

/// What scripts may ask about; each is read only while it is wanted.
#[derive(Clone, Copy, PartialEq)]
pub enum Read { Weapon = 0, Doors = 1, Horn = 2, Key = 3 }
/// Wanted every READ while a script asks, and every IDLE while one that could ask runs (so its first question has an answer).
const READ: Duration = Duration::from_millis(100);
const IDLE: Duration = Duration::from_millis(500);
const ASKED: Duration = Duration::from_secs(5);
const FRESH: Duration = Duration::from_secs(2);
const LOST: Duration = Duration::from_secs(1);
/// FasterMP's ragdoll.rs: CTaskNMRelax, and how soon after a fall the next may be asked for (all resources together).
const NM_RELAX: u32 = 0x1D38_1118;
const FALL_GAP: Duration = Duration::from_millis(500);

type Guid = [u64; 2];
#[derive(Clone, Copy, Debug)]
enum For { Ped, Weapon(Guid), Selected(Guid), AmmoType(Guid, u32), Ammo(u32), MaxAmmo(u32), Car, Door(Guid, u8), Horn, Key(Guid) }

pub const DOORS: [&str; 6] = ["front_left", "rear_left", "front_right", "rear_right", "hood", "boot"];
/// FasterMP's screen_fx.rs: the effects a script may play, and how many each.
// The game drops effects while its idle camera shows (nobody touched the pad for a while): checked 2026-12-18.
const EFFECTS: [u32; 12] = [0x9FCA3277, 0xBE516F85, 0x83B67A50, 0x712C553C, 0x1B9F0455, 0x6BE3A4F1, 0x0A3A61A0, 0x06705A0C, 0x365A2BF1, 0x6F091D4E, 0x50B8E0AE, 0x8DAA5A90];
const MOST_EFFECTS: usize = 8;
const FILTERS: [&str; 4] = ["POSTFX_DRUG_cokeGOOD", "MKU_drugtrip_intro", "Drug_Mandy_Spangled", "timelapse_sleep"];
type Filter = (u32, f32, u32);

#[derive(Default)]
pub struct Natives {
    serial: u32,
    out: Vec<Vec<u8>>,
    waiting: HashMap<u32, (For, Instant)>,
    scans: BTreeMap<String, [bool; 4]>,
    asked: [Option<Instant>; 4],
    round: Option<Instant>,
    ped: Option<(Guid, Instant)>,
    car: Option<(Guid, Instant)>,
    /// Weapon (0: bare of any), and for that one its ammo's kind, how much, and the most.
    weapon: Option<(u32, Instant)>,
    kind: Option<(u32, u32)>,
    ammo: Option<(u32, i32)>,
    most: Option<(u32, i32)>,
    doors: ([bool; 6], [Option<Instant>; 6]),
    door_ask: [Option<(Guid, bool, Instant)>; 6],
    horn: Option<(bool, Instant)>,
    /// The car we are in and whether its key lock is on; and the clears still to come after an unlock.
    key: Option<((Guid, bool), Instant)>,
    reclear: Vec<(Guid, Instant)>,
    /// Owner -> (frozen, invincible); and what our ped has now.
    flags: BTreeMap<String, (bool, bool)>,
    set: Option<(Guid, bool, bool, Instant)>,
    effects: BTreeMap<String, BTreeSet<u32>>,
    playing: BTreeSet<u32>,
    /// Owner -> (filter, strength, ms); the newest shows. And the one the game was told.
    filters: Vec<(String, Filter)>,
    filter: Option<Filter>,
    /// Who switched noclip on last; what the PS5 was told, when, and how many times more to say it.
    noclip: Option<String>,
    /// A fall asked for: how long, and the speed to have then; done with the next answer to who our ped is. And when the last was.
    fall: Option<(i32, Option<[f32; 3]>, Instant)>,
    fell: Option<Instant>,
    flew: (bool, Option<Instant>, u8),
}

fn fresh<T: Copy>(v: Option<(T, Instant)>) -> Option<T> { v.filter(|v| v.1.elapsed() < FRESH).map(|v| v.0) }

impl Natives {
    /// `ptr`: that slot points at 8 bytes of memory, which come back.
    fn call(&mut self, func: u32, slots: &[u64], ptr: Option<u16>, what: Option<For>) { self.call_with(func, slots, ptr.map(|p| (p, &[0u8; 8][..])), what); }
    fn call_with(&mut self, func: u32, slots: &[u64], ptr: Option<(u16, &[u8])>, what: Option<For>) {
        self.serial = self.serial.wrapping_add(1);
        let mut b = b"SXB1\x09".to_vec();
        b.push(CMD_CALL);
        b.extend_from_slice(b"SXH1\x02\0\0\0");
        b.extend_from_slice(&self.serial.to_le_bytes());
        b.extend_from_slice(&func.to_le_bytes());
        b.extend_from_slice(&[slots.len() as u8, ptr.is_some() as u8, 0, 0]);
        b.extend_from_slice(&ptr.map_or(0, |p| p.1.len() as u16).to_le_bytes());
        b.extend_from_slice(&[0, 0]);
        for s in slots { b.extend_from_slice(&s.to_le_bytes()); }
        if let Some((slot, mem)) = ptr { b.extend_from_slice(&slot.to_le_bytes()); b.extend_from_slice(&[0; 2]); b.extend_from_slice(mem); }
        self.out.push(b);
        if let Some(w) = what { self.waiting.insert(self.serial, (w, Instant::now())); }
    }

    /// The RESULT after the packet's 5 bytes: "SXH1", 3, 3 x 0, id, u32 ok, 4 x u64, u16 memory, u16 text, both.
    pub fn answer(&mut self, b: &[u8]) {
        if b.len() < 52 || &b[..5] != b"SXH1\x03" { return; }
        let u32_at = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
        let u64_at = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
        let Some((what, _)) = self.waiting.remove(&u32_at(8)) else { return };
        if u32_at(12) != 1 { return; }
        let (r, now) = ([u64_at(16), u64_at(24)], Instant::now());
        let mem = if u16::from_le_bytes([b[48], b[49]]) >= 8 && b.len() >= 60 { u64_at(52) } else { 0 };
        match what {
            For::Ped => {
                if r[0] == 0 { self.ped = None; return; }
                self.ped = Some((r, now));
                if self.wants(Read::Weapon, ASKED) { self.call(f::CURRENT_WEAPON, &[r[0], r[1], 0, 0, 1], Some(2), Some(For::Weapon(r))); }
                if self.wants(Read::Doors, ASKED) || self.wants(Read::Key, ASKED) { self.call(f::VEHICLE, &[r[0], r[1], 0], None, Some(For::Car)); }
                if self.wants(Read::Horn, ASKED) { self.call(f::PRESSING_HORN, &r, None, Some(For::Horn)); }
            }
            For::Weapon(ped) if r[0] as u8 != 0 && mem as u32 != 0 => self.held(ped, mem as u32),
            For::Weapon(ped) => self.call(f::SELECTED_WEAPON, &ped, None, Some(For::Selected(ped))),
            For::Selected(ped) => self.held(ped, r[0] as u32),
            For::AmmoType(ped, w) => if r[0] as u32 != 0 {
                self.kind = Some((w, r[0] as u32));
                self.call(f::AMMO, &[ped[0], ped[1], r[0] & 0xffff_ffff], None, Some(For::Ammo(w)));
                self.call(f::MAX_AMMO, &[ped[0], ped[1], 0, w.into()], Some(2), Some(For::MaxAmmo(w)));
            },
            For::Ammo(w) => if r[0] as i32 >= 0 { self.ammo = Some((w, r[0] as i32)); },
            For::MaxAmmo(w) => if mem as i32 > 0 { self.most = Some((w, mem as i32)); },
            For::Car => {
                if r[0] == 0 { self.car = None; self.key = None; return; }
                if self.car.is_none_or(|c| c.0 != r) { self.doors = Default::default(); }
                self.car = Some((r, now));
                if self.wants(Read::Key, ASKED) { self.call(f::KEY_LOCKED, &r, None, Some(For::Key(r))); }
                if self.wants(Read::Doors, ASKED) { for d in 0..6 { self.call(f::DOOR_ANGLE, &[r[0], r[1], d], None, Some(For::Door(r, d as u8))); } }
            }
            For::Door(car, d) => if self.car.is_some_and(|c| c.0 == car) {
                self.doors.0[d as usize] = f32::from_bits(r[0] as u32) > 0.1;
                self.doors.1[d as usize] = Some(now);
            },
            For::Key(car) => self.key = Some(((car, r[0] as u8 != 0), now)),
            For::Horn => self.horn = Some((r[0] as u8 != 0, now)),
        }
    }
    fn held(&mut self, ped: Guid, w: u32) {
        self.weapon = Some((w, Instant::now()));
        if w != 0 { self.call(f::AMMO_TYPE, &[ped[0], ped[1], w.into()], None, Some(For::AmmoType(ped, w))); }
    }

    fn wants(&self, r: Read, within: Duration) -> bool {
        self.asked[r as usize].is_some_and(|t| t.elapsed() < within) || self.scans.values().any(|s| s[r as usize])
    }
    /// A resource's scripts: what they could ask is kept read, slowly, so that the first question is answered too.
    pub fn scan<'a>(&mut self, owner: &str, sources: impl Iterator<Item = &'a str>) {
        let mut s = [false; 4];
        for t in sources {
            s[0] |= t.contains("weapon.current") || t.contains("ammo.");
            s[1] |= t.contains("car.door");
            s[2] |= t.contains("car.horn");
            s[3] |= t.contains("car.key_locked") || t.contains("car.unlock_keys");
        }
        if s.contains(&true) { self.scans.insert(owner.to_owned(), s); }
    }
    fn ask(&mut self, r: Read) { self.asked[r as usize] = Some(Instant::now()); }

    /// What goes to the PS5 now. `moving`: a teleport is on its way, which must not find our ped frozen.
    pub fn out(&mut self, moving: bool) -> Vec<Vec<u8>> {
        let now = Instant::now();
        self.waiting.retain(|_, w| now.duration_since(w.1) < LOST);
        let want = (!moving && self.flags.values().any(|f| f.0), self.flags.values().any(|f| f.1));
        let busy = self.asked.iter().flatten().any(|t| t.elapsed() < ASKED) || want != (false, false) || self.set.is_some() || self.fall.is_some();
        if (busy || !self.scans.is_empty()) && self.round.is_none_or(|t| now.duration_since(t) >= if busy { READ } else { IDLE }) {
            self.round = Some(now);
            self.call(f::PLAYER_PED_ID, &[], None, Some(For::Ped));
        }
        if let Some(ped) = fresh(self.ped) {
            // another body (a respawn, a skin): the new one is set whole, the old one is let go
            if let Some((was, fr, inv, _)) = self.set && was != ped {
                if fr { self.call(f::FREEZE, &[was[0], was[1], 0], None, None); }
                if inv { self.call(f::INVINCIBLE, &[was[0], was[1], 0], None, None); }
                self.set = None;
            }
            let (_, fr, inv, at) = self.set.unwrap_or((ped, false, false, now));
            let again = now.duration_since(at) >= Duration::from_secs(1); // the game may have taken it back
            if fr != want.0 || (fr && again) { self.call(f::FREEZE, &[ped[0], ped[1], want.0.into()], None, None); }
            if inv != want.1 || (inv && again) { self.call(f::INVINCIBLE, &[ped[0], ped[1], want.1.into()], None, None); }
            if want == (false, false) { self.set = None; } else if (fr, inv) != want || again { self.set = Some((ped, want.0, want.1, now)); }
        }
        self.fall = self.fall.filter(|f| now.duration_since(f.2) < LOST && !moving);
        if let (Some((ms, speed, at)), Some((ped, seen))) = (self.fall, self.ped) && seen >= at {
            self.fall = None;
            self.call(f::CAN_RAGDOLL, &[ped[0], ped[1], 1], None, None);
            let mut what = [0u8; 0x90];
            for (i, v) in [NM_RELAX, ms as u32, ms as u32].into_iter().enumerate() { what[4 * i..4 * i + 4].copy_from_slice(&v.to_le_bytes()); }
            self.call_with(f::NM_MESSAGE, &[ped[0], ped[1], 0], Some((2, &what)), None);
            if let Some([x, y, z]) = speed { self.call(f::VELOCITY, &[ped[0], ped[1], u64::from(x.to_bits()) | u64::from(y.to_bits()) << 32, z.to_bits().into()], None, None); }
        }
        // the game can lock a new car again in its first seconds
        for (car, at) in std::mem::take(&mut self.reclear) {
            if fresh(self.car).is_none_or(|c| c != car) { continue; }
            if now >= at { self.unlock(car); } else { self.reclear.push((car, at)); }
        }
        let wanted: BTreeSet<u32> = self.effects.values().flatten().copied().collect();
        for h in self.playing.difference(&wanted).copied().collect::<Vec<_>>() { self.call(f::EFFECT_STOP, &[h.into()], None, None); }
        for h in wanted.difference(&self.playing).copied().collect::<Vec<_>>() { self.call(f::EFFECT_PLAY, &[h.into()], None, None); }
        self.playing = wanted;
        let top = self.filters.last().map(|f| f.1);
        if top != self.filter {
            if let Some((h, strength, ms)) = top {
                self.call(f::FILTER, &[h.into(), (ms as f32 / 1000.0).to_bits().into()], None, None);
                self.call(f::FILTER_STRENGTH, &[strength.to_bits().into()], None, None);
            } else { self.call(f::FILTER_CLEAR, &[], None, None); }
            self.filter = top;
        }
        let on = self.noclip.is_some();
        if on != self.flew.0 { self.flew = (on, None, 5); }
        if (on || self.flew.2 > 0) && self.flew.1.is_none_or(|t| now.duration_since(t) >= IDLE) {
            self.flew = (on, Some(now), self.flew.2.saturating_sub(1));
            self.out.push([&b"SXB1\x09"[..], &[CMD_NOCLIP, on.into()]].concat());
        }
        std::mem::take(&mut self.out)
    }
    /// Another session of the game side: it holds nothing, and what we read is old.
    pub fn forget(&mut self) {
        let old = std::mem::take(self);
        *self = Natives { scans: old.scans, flags: old.flags, effects: old.effects, filters: old.filters, noclip: old.noclip, serial: old.serial, ..Default::default() };
    }
    pub fn release(&mut self, owner: &str) {
        self.scans.remove(owner);
        self.flags.remove(owner);
        self.effects.remove(owner);
        self.filter(owner, None).ok();
        if self.noclip.as_deref() == Some(owner) { self.noclip = None; }
    }

    // ---- what the script functions ask ----

    pub fn weapon(&mut self) -> Option<u32> { self.ask(Read::Weapon); fresh(self.weapon).filter(|w| *w != 0) }
    pub fn ammo(&mut self) -> (Option<i32>, Option<i32>) {
        let Some(w) = self.weapon() else { return (None, None) };
        let of = |v: Option<(u32, i32)>| v.filter(|v| v.0 == w).map(|v| v.1);
        of(self.ammo).map_or((None, None), |n| (Some(n), of(self.most)))
    }
    /// The game only ever raises it, up to its own limit: true when it will change.
    pub fn fill(&mut self, amount: Option<i32>) -> bool {
        let Some(w) = self.weapon() else { return false };
        let (Some(ped), Some((_, kind))) = (fresh(self.ped), self.kind.filter(|k| k.0 == w)) else { return false };
        let (Some(now), most) = self.ammo() else { return false };
        let to = amount.unwrap_or(9999).min(most.unwrap_or(9999));
        if to <= now { return false; }
        self.call(f::SET_AMMO, &[ped[0], ped[1], kind.into(), to as u64, 0], None, None);
        self.ammo = Some((w, to));
        true
    }
    /// The doors of the car we are in that stand open, once all were read.
    pub fn doors(&mut self) -> Option<Vec<&'static str>> {
        self.ask(Read::Doors);
        fresh(self.car)?;
        self.doors.1.iter().all(|t| t.is_some()).then(|| DOORS.iter().zip(self.doors.0).filter(|d| d.1).map(|d| *d.0).collect())
    }
    /// `driving` is the host's: the car must be ours.
    pub fn door(&mut self, driving: bool, door: u8, open: bool) -> Result<(), &'static str> {
        self.ask(Read::Doors);
        let car = fresh(self.car).ok_or("no car")?;
        if !driving { return Err("not yours"); }
        let d = door as usize;
        if self.doors.1[d].is_some() && self.doors.0[d] == open { return Ok(()); }
        if self.door_ask[d].is_some_and(|(c, o, at)| c == car && o == open && at.elapsed() < Duration::from_millis(500)) { return Ok(()); }
        self.door_ask[d] = Some((car, open, Instant::now()));
        if open { self.call(f::DOOR_OPEN, &[car[0], car[1], door.into(), 0, 0], None, None); } else { self.call(f::DOOR_SHUT, &[car[0], car[1], door.into(), 0], None, None); }
        Ok(())
    }
    pub fn horn(&mut self, driving: bool) -> bool { self.ask(Read::Horn); driving && fresh(self.horn) == Some(true) }
    /// None: not in a car, or not read yet.
    pub fn key_locked(&mut self) -> Option<bool> {
        self.ask(Read::Key);
        let car = fresh(self.car)?;
        fresh(self.key).filter(|k| k.0 == car).map(|k| k.1)
    }
    /// PC's answers (car_keys.rs). `driving` is the host's.
    pub fn unlock_keys(&mut self, driving: bool) -> Result<(), &'static str> {
        let locked = self.key_locked();
        if !driving { return Err("Not in the driver's seat."); }
        let car = fresh(self.car).ok_or("The key lock cannot be read.")?;
        if !locked.ok_or("The key lock cannot be read.")? { return Err("The car is not key-locked."); }
        self.unlock(car);
        self.call(f::DOORS_LOCKED, &[car[0], car[1], 1], None, None);
        self.key = Some(((car, false), Instant::now()));
        self.reclear = [1, 4].map(|s| (car, Instant::now() + Duration::from_secs(s))).to_vec();
        Ok(())
    }
    fn unlock(&mut self, car: Guid) { for func in [f::NEEDS_KEYS, f::NEVER_UNLOCKS] { self.call(func, &[car[0], car[1], 0], None, None); } }
    pub fn ped_set(&mut self, owner: &str, frozen: Option<bool>, invincible: Option<bool>) {
        let e = self.flags.entry(owner.to_owned()).or_default();
        *e = (frozen.unwrap_or(e.0), invincible.unwrap_or(e.1));
        if *e == (false, false) { self.flags.remove(owner); }
    }
    pub fn fall_busy(&self) -> bool { self.fell.is_some_and(|t| t.elapsed() < FALL_GAP) }
    /// Our player falls over for `ms`; the caller has checked that they may.
    pub fn fall(&mut self, ms: i32, speed: Option<[f32; 3]>) {
        let now = Instant::now();
        (self.fall, self.fell, self.round) = (Some((ms, speed, now)), Some(now), None);
    }
    pub fn noclip_set(&mut self, owner: &str, on: bool) { self.noclip = on.then(|| owner.to_owned()); }
    pub fn noclip_on(&self) -> bool { self.noclip.is_some() }
    pub fn ped_forget(&mut self, owner: &str) { self.flags.remove(owner); }
    pub fn effect(&mut self, owner: &str, hash: u32) -> Result<(), &'static str> {
        if !EFFECTS.contains(&hash) { return Err("unknown"); }
        let mine = self.effects.entry(owner.to_owned()).or_default();
        if !mine.contains(&hash) && mine.len() >= MOST_EFFECTS { return Err("too many"); }
        mine.insert(hash);
        Ok(())
    }
    pub fn filter(&mut self, owner: &str, f: Option<(&str, f32, u32)>) -> Result<(), &'static str> {
        let Some((name, strength, ms)) = f else { self.filters.retain(|x| x.0 != owner); return Ok(()) };
        let h = crate::effects::joaat(name);
        if !FILTERS.iter().any(|f| crate::effects::joaat(f) == h) { return Err("unknown"); }
        let new = (h, strength, ms);
        match self.filters.iter_mut().find(|x| x.0 == owner) { Some(x) => x.1 = new, None => self.filters.push((owner.to_owned(), new)) }
        Ok(())
    }
    pub fn effect_stop(&mut self, owner: &str, hash: Option<u32>) {
        match hash { Some(h) => { if let Some(m) = self.effects.get_mut(owner) { m.remove(&h); } } None => { self.effects.remove(owner); } }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A game that answers: (function, slots) -> (first two results, memory).
    pub fn play(n: &mut Natives, sent: Vec<Vec<u8>>, log: &mut Vec<(u32, Vec<u64>)>, game: &dyn Fn(u32, &[u64]) -> ([u64; 2], u64)) {
        for b in sent {
            assert_eq!(&b[..10], b"SXB1\x09\x48SXH1");
            let b = &b[6..];
            let (slots, ptrs) = (b[16] as usize, b[17] as usize);
            let mem = u16::from_le_bytes([b[20], b[21]]) as usize;
            assert_eq!(b.len(), 24 + slots * 8 + ptrs * 4 + mem, "as the Duo counts it");
            let func = u32::from_le_bytes(b[12..16].try_into().unwrap());
            let a: Vec<u64> = (0..slots).map(|i| u64::from_le_bytes(b[24 + i * 8..32 + i * 8].try_into().unwrap())).collect();
            let (r, m) = game(func, &a);
            log.push((func, a));
            let mut o = b"SXH1\x03\0\0\0".to_vec();
            o.extend_from_slice(&b[8..12]);
            o.extend_from_slice(&1u32.to_le_bytes());
            for v in [r[0], r[1], 0, 0] { o.extend_from_slice(&v.to_le_bytes()); }
            o.extend_from_slice(&(mem as u16).to_le_bytes());
            o.extend_from_slice(&[0, 0]);
            if mem > 0 { o.extend_from_slice(&m.to_le_bytes()); o.resize(o.len() + mem - 8, 0); }
            n.answer(&o);
        }
    }
    pub fn game(func: u32, a: &[u64]) -> ([u64; 2], u64) {
        match func {
            f::PLAYER_PED_ID => ([7, 8], 0),
            f::CURRENT_WEAPON => ([1, 0], 0x29e48687),
            f::AMMO_TYPE => ([0x55, 0], 0),
            f::AMMO => ([80, 0], 0),
            f::MAX_AMMO => ([1, 0], 250),
            f::VEHICLE => ([70, 80], 0),
            f::DOOR_ANGLE => ([if a[2] == 4 { 0.8f32.to_bits().into() } else { 0 }, 0], 0),
            f::PRESSING_HORN => ([1, 0], 0),
            f::KEY_LOCKED => ([1, 0], 0),
            _ => ([0, 0], 0),
        }
    }
    fn settle(n: &mut Natives) -> Vec<(u32, Vec<u64>)> {
        let mut log = vec![];
        n.round = None;
        for _ in 0..5 { let s = n.out(false); play(n, s, &mut log, &game); }
        log
    }

    #[test]
    fn nothing_is_sent_until_a_script_could_ask() {
        let mut n = Natives::default();
        assert!(settle(&mut n).is_empty());
        n.scan("a", ["print(weapon.current())"].into_iter());
        assert!(!settle(&mut n).is_empty());
        n.release("a");
        assert!(settle(&mut n).is_empty());
    }
    #[test]
    fn weapon_and_ammo() {
        let mut n = Natives::default();
        assert_eq!((n.weapon(), n.ammo(), n.fill(None)), (None, (None, None), false));
        settle(&mut n);
        assert_eq!((n.weapon(), n.ammo()), (Some(0x29e48687), (Some(80), Some(250))));
        assert!(!n.fill(Some(5)), "never lowered");
        assert!(n.fill(None) && !n.fill(None));
        let mut log = vec![]; let s = n.out(false); play(&mut n, s, &mut log, &game);
        assert!(log.contains(&(f::SET_AMMO, vec![7, 8, 0x55, 250, 0])));
    }
    #[test]
    fn doors_and_horn() {
        let mut n = Natives::default();
        assert_eq!((n.doors(), n.door(true, 4, true), n.horn(true)), (None, Err("no car"), false));
        settle(&mut n);
        assert_eq!(n.doors(), Some(vec!["hood"]));
        assert_eq!((n.horn(true), n.horn(false), n.door(false, 0, true)), (true, false, Err("not yours")));
        n.out(false);
        assert_eq!(n.door(true, 4, true), Ok(()));
        assert!(n.out.is_empty(), "open already");
        assert_eq!((n.door(true, 0, true), n.door(true, 0, true), n.out.len()), (Ok(()), Ok(()), 1));
    }
    #[test]
    fn a_new_cars_key_lock_goes() {
        let mut n = Natives::default();
        assert_eq!((n.key_locked(), n.unlock_keys(true)), (None, Err("The key lock cannot be read.")));
        assert!(!settle(&mut n).iter().any(|c| c.0 == f::DOOR_ANGLE), "nobody asked for doors");
        assert_eq!((n.key_locked(), n.unlock_keys(false)), (Some(true), Err("Not in the driver's seat.")));
        assert_eq!((n.unlock_keys(true), n.key_locked(), n.unlock_keys(true)), (Ok(()), Some(false), Err("The car is not key-locked.")));
        let off = [(f::NEEDS_KEYS, vec![70, 80, 0]), (f::NEVER_UNLOCKS, vec![70, 80, 0])];
        let mut log = vec![]; let s = n.out(false); play(&mut n, s, &mut log, &game);
        assert!(off.iter().all(|c| log.contains(c)) && log.contains(&(f::DOORS_LOCKED, vec![70, 80, 1])));
        n.reclear[0].1 = Instant::now();
        let l = settle(&mut n);
        assert!(off.iter().all(|c| l.iter().filter(|x| *x == c).count() == 1) && n.reclear.len() == 1);
        n.car = Some(([1, 2], Instant::now())); n.out(false);
        assert!(n.reclear.is_empty(), "another car");
    }
    #[test]
    fn ped_flags_are_given_back() {
        let mut n = Natives::default();
        n.ped_set("a", Some(true), None); n.ped_set("b", Some(true), Some(true));
        let l = settle(&mut n);
        assert!(l.contains(&(f::FREEZE, vec![7, 8, 1])) && l.contains(&(f::INVINCIBLE, vec![7, 8, 1])));
        n.release("b");
        let l = settle(&mut n);
        assert!(!l.iter().any(|c| c.0 == f::FREEZE) && l.contains(&(f::INVINCIBLE, vec![7, 8, 0])), "a still freezes");
        // a teleport thaws for a moment
        let moved: Vec<u8> = n.out(true).concat();
        assert!(moved.windows(4).any(|w| w == f::FREEZE.to_le_bytes()));
        n.ped_forget("a");
        settle(&mut n);
        assert!(n.set.is_none() && settle(&mut n).is_empty());
    }
    #[test]
    fn a_fall_is_told_once() {
        let mut n = Natives::default();
        settle(&mut n);
        n.fall(1500, Some([1.0, 2.0, 3.0]));
        assert!(n.fall_busy());
        let first = n.out(false);
        assert_eq!(first.len(), 1, "who our ped is comes first");
        let mut log = vec![]; play(&mut n, first, &mut log, &game);
        let sent = n.out(false);
        let nm = sent.iter().find(|b| b[18..22] == f::NM_MESSAGE.to_le_bytes()).unwrap();
        // 6 + 24 of head, 3 slots, the pointer (slot 2, at 0), 0x90 bytes
        assert_eq!((nm.len(), &nm[54..58], &nm[58..70]), (58 + 0x90, &[2u8, 0, 0, 0][..], &[0x18, 0x11, 0x38, 0x1d, 0xdc, 5, 0, 0, 0xdc, 5, 0, 0][..]));
        assert!(nm[70..].iter().all(|b| *b == 0));
        log.clear(); play(&mut n, sent, &mut log, &game);
        let fs: Vec<u32> = log.iter().map(|l| l.0).collect();
        assert_eq!(fs, [f::CAN_RAGDOLL, f::NM_MESSAGE, f::VELOCITY]);
        assert_eq!(log[2].1, vec![7, 8, 0x4000_0000_3f80_0000, 0x4040_0000]);
        assert!(settle(&mut n).is_empty(), "once");
        n.fall(300, None); n.out(false);
        n.out(true);
        assert!(n.fall.is_none(), "not while a teleport is on its way");
    }
    #[test]
    fn effects_play_once_and_end() {
        let mut n = Natives::default();
        assert_eq!(n.effect("a", 1), Err("unknown"));
        n.effect("a", EFFECTS[0]).unwrap(); n.effect("b", EFFECTS[0]).unwrap();
        assert_eq!((n.out(false).len(), n.out(false).len()), (1, 0), "played once");
        n.effect_stop("a", None);
        assert_eq!(n.out(false).len(), 0, "b still has it");
        n.release("b");
        assert_eq!(n.out(false).len(), 1);
    }
    #[test]
    fn the_newest_filter_shows() {
        let mut n = Natives::default();
        let tell = |n: &mut Natives| { let s = n.out(false); let mut l = vec![]; play(n, s, &mut l, &game); l };
        assert_eq!(n.filter("a", Some(("nope", 1.0, 0))), Err("unknown"));
        n.filter("a", Some(("timelapse_sleep", 1.0, 0))).unwrap(); n.filter("b", Some(("mku_drugtrip_intro", 0.5, 2000))).unwrap();
        let of = |t: &str| u64::from(crate::effects::joaat(t));
        assert_eq!(tell(&mut n), [(f::FILTER, vec![of("MKU_drugtrip_intro"), 2f32.to_bits().into()]), (f::FILTER_STRENGTH, vec![0.5f32.to_bits().into()])]);
        assert!(tell(&mut n).is_empty());
        n.release("b");
        assert_eq!(tell(&mut n)[0].1[0], of("timelapse_sleep"));
        n.filter("a", None).unwrap();
        assert_eq!(tell(&mut n), [(f::FILTER_CLEAR, vec![])]);
    }
    #[test]
    fn noclip_is_said_again_and_ends_with_its_resource() {
        let mut n = Natives::default();
        assert!(n.out(false).is_empty());
        n.noclip_set("admin", true);
        assert_eq!(n.out(false), [b"SXB1\x09\x49\x01".to_vec()]);
        assert!(n.out(false).is_empty());
        n.release("other"); assert!(n.noclip_on());
        n.release("admin"); assert!(!n.noclip_on());
        assert_eq!(n.out(false), [b"SXB1\x09\x49\x00".to_vec()], "at once");
        for _ in 0..8 { n.flew.1 = n.flew.1.map(|t| t - IDLE); n.out(false); }
        n.flew.1 = n.flew.1.map(|t| t - IDLE);
        assert!(n.out(false).is_empty(), "and then no more");
    }
    #[test]
    fn broken_answers_are_dropped() {
        let mut n = Natives::default();
        n.weapon(); n.out(false);
        for len in 0..80 { n.answer(&vec![0x53; len]); }
        assert!(n.ped.is_none());
    }
}
