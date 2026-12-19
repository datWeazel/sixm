// SPDX-License-Identifier: GPL-3.0-or-later
//! SXB1's newer messages (types 7-12, see PROTOCOL.md): what the server's
//! scripts show, the PS5's controller, and hits both ways.

use crate::host::{Panel, Tone, ToPs5};

pub const T_PANEL: u8 = 7;
pub const T_NOTIFY: u8 = 8;
pub const T_CMD: u8 = 9;
pub const T_PAD: u8 = 10;
pub const T_HIT: u8 = 11;
/// PS5 -> bridge (M15b): u8 flags (1 = typed and sent, 2 = cancelled), u8 len, UTF-8 text from the PS5 keyboard.
pub const T_TEXT: u8 = 12;
/// PS5 -> bridge (Leonida Duo M15b5): u8 0, u16 320, 320 x i16: 20 ms of the PS5's mic, 16 kHz mono.
pub const T_MIC: u8 = 13;
/// Bridge -> PS5: u8 flags (1: push-to-talk held), u16 n, n x i16 at 16 kHz mono to play (n 0: flags only).
pub const T_SPEAK: u8 = 14;

pub const CMD_SKIN: u8 = 1;
pub const CMD_TELEPORT: u8 = 2;
pub const CMD_DAMAGE: u8 = 3;
pub const CMD_CAPTURE: u8 = 4;

/// M15b60: u32 blocked, u32 hidden (PS pad bits): buttons the game must not see. Sent on change and every
/// MASK_REFRESH while not zero; the Duo lets go by itself after 2 s without one.
pub const CMD_INPUT_MASK: u8 = 53;
pub const MASK_REFRESH: std::time::Duration = std::time::Duration::from_millis(500);

pub fn input_mask((blocked, hidden): (u32, u32)) -> Vec<u8> {
    let mut b = header(T_CMD);
    b.push(CMD_INPUT_MASK);
    for m in [blocked, hidden] {
        b.extend_from_slice(&(m & crate::keymap::MASKABLE).to_le_bytes());
    }
    b
}

/// XEL port: what the server we are on needs of the PS5 (a mask of `feat`), each second while it isn't 0. Answered with
/// T_FEATURES: u8 1 it may (0: switches.txt says no_xel), u8 the mask it took, u8 those it has.
pub const CMD_FEATURES: u8 = 66;
pub const T_FEATURES: u8 = 0x69;
pub mod feat {
    pub const FX: u16 = 1;
    pub const ANIM: u16 = 2;
    pub const SCENE: u16 = 4;
    pub const HEALTH: u16 = 8;
    pub const TEXT: u16 = 16;
    pub const CARS: u16 = 32;
    pub const LOOKS: u16 = 64;
    pub const WEAPON: u16 = 128;
}
pub fn features(mask: u16) -> Vec<u8> {
    let mut b = header(T_CMD);
    b.push(CMD_FEATURES);
    b.extend_from_slice(&mask.to_le_bytes());
    b
}
/// XEL port: `weapon_step`: u8 number, u32 the weapon to give and take in hand (0: nothing asked). Answered with T_EQUIP: u8
/// number, u8 0 under way, 1 in hand, 2 not come, 3 not in hand, 4 not on foot / alive, 5 another body, u8 0.
pub const CMD_EQUIP: u8 = 67;
pub const T_EQUIP: u8 = 0x6A;
pub fn equip(serial: u8, weapon: u32) -> Vec<u8> {
    let mut b = header(T_CMD);
    b.extend_from_slice(&[CMD_EQUIP, serial]);
    b.extend_from_slice(&weapon.to_le_bytes());
    b
}

/// XEL port: L1 / R1 chords the Duo keeps from the game, told as `input_mask` is.
pub const CMD_CHORDS: u8 = 65;
pub fn chords(c: [u32; 3]) -> Vec<u8> {
    let mut b = header(T_CMD);
    b.push(CMD_CHORDS);
    for m in c { b.extend_from_slice(&m.to_le_bytes()); }
    b
}

/// Whether the mask goes out now: it changed, or a standing one is due again.
pub fn mask_due(now: (u32, u32), sent: (u32, u32), since: std::time::Duration) -> bool {
    now != sent || now != (0, 0) && since >= MASK_REFRESH
}

/// M15b66 (195): u8 max, u8 set, u8 serial; 255 = not given. The highest wanted level the server allows and one to set
/// now (done once per serial). Sent each second; the Duo gives the game its own back 4 s after the last one.
pub const CMD_WANTED: u8 = 55;
/// PS5 -> bridge (Duo M15b66), each second and on change: u8 level, u8 max, u8 being arrested.
pub const T_WANTED: u8 = 0x60;

pub fn wanted(max: Option<u8>, set: Option<u8>, serial: u8) -> Vec<u8> {
    let mut b = header(T_CMD);
    b.extend_from_slice(&[CMD_WANTED, max.map_or(255, |v| v.min(6)), set.map_or(255, |v| v.min(6)), serial]);
    b
}

/// (level, being arrested)
pub fn get_wanted(b: &[u8]) -> Option<(u8, bool)> {
    (b.len() >= 3 && b[0] <= 6).then(|| (b[0], b[2] != 0))
}

/// M15b72: clothes for our own player: u8 serial, u64 model they are for, u8 n, n x (u32 item, u32 variant; 0 = the
/// item's own). Sent each second; n 0: nothing. The Duo only dresses a body the server gave.
pub const CMD_WEAR: u8 = 71;
/// PS5 -> bridge (Duo M15b72): u8 serial, u8 state (0 waiting, 1 on, 2 failed, 3 story body), u8 items taken.
pub const T_WEAR: u8 = 0x6B;
/// PNUT's: where the cars the server made for our player stand: u8 version 1, u8 n (at most 3), n x { u32 object id, f32 x, y, z,
/// f32 heading, pitch, roll in degrees }.
pub const T_CARS: u8 = 0x70;
#[derive(Clone, Debug, PartialEq)]
pub struct CarPose { pub id: u32, pub pos: [f32; 3], pub heading: f32, pub pitch: f32, pub roll: f32 }
pub fn get_cars(p: &[u8]) -> Option<Vec<CarPose>> {
    if p.len() < 2 || p[0] != 1 || p[1] > 3 || p.len() != 2 + 28 * p[1] as usize { return None; }
    p[2..].chunks_exact(28).map(|c| {
        let f = |i: usize| f32::from_le_bytes(c[4 * i..4 * i + 4].try_into().unwrap());
        let q = CarPose { id: u32::from_le_bytes(c[..4].try_into().unwrap()), pos: [f(1), f(2), f(3)], heading: f(4), pitch: f(5), roll: f(6) };
        (q.id != 0 && q.pos.iter().all(|v| v.abs() < 100_000.0) && [q.heading, q.pitch, q.roll].iter().all(|v| v.abs() <= 720.0)).then_some(q)
    }).collect()
}
#[test]
fn the_cars_places_are_read_whole_or_not() {
    let mut b = vec![1u8, 1]; b.extend(7u32.to_le_bytes()); for v in [1f32, 2.0, 3.0, 90.0, 0.5, -0.5] { b.extend(v.to_le_bytes()); }
    assert_eq!(get_cars(&b), Some(vec![CarPose { id: 7, pos: [1.0, 2.0, 3.0], heading: 90.0, pitch: 0.5, roll: -0.5 }]));
    assert!(get_cars(&b[..29]).is_none() && get_cars(&[1, 4]).is_none() && get_cars(&[2, 0]).is_none());
    b[6..10].copy_from_slice(&f32::NAN.to_le_bytes()); assert!(get_cars(&b).is_none());
}
/// PS5 -> bridge (XEL port), every 2 s: u8 1: panels are HUD text, so longer words fit; 2 x u8 0.
pub const T_UI: u8 = 0x66;

pub fn wear(serial: u8, model: u64, items: &[(u32, u32)]) -> Vec<u8> {
    let items = &items[..items.len().min(32)];
    let mut b = header(T_CMD);
    b.extend_from_slice(&[CMD_WEAR, serial]);
    b.extend_from_slice(&model.to_le_bytes());
    b.push(items.len() as u8);
    for (i, v) in items { b.extend_from_slice(&i.to_le_bytes()); b.extend_from_slice(&v.to_le_bytes()); }
    b
}

/// (serial, state, items taken)
pub fn get_wear(b: &[u8]) -> Option<(u8, u8, u8)> {
    (b.len() == 3 && b[1] <= 3 && b[2] <= 32).then(|| (b[0], b[1], b[2]))
}

/// M15b71: how dark the black cover over the game is (u8, 0 clear to 255 black). Sent as it changes and each half
/// second; without one for 2 s the Duo clears it by itself.
pub const CMD_LABELS: u8 = 74;
/// M15b76: the words scripts put in the world that are near `ear` (np_label.h): at most 6, 24 letters each.
pub fn labels(near: &[crate::labels::Near]) -> Vec<u8> {
    let near = &near[..near.len().min(6)];
    let mut b = vec![b'S', b'X', b'B', b'1', 9, CMD_LABELS, near.len() as u8];
    for l in near {
        for v in [l.at[0], l.at[1], l.at[2] + l.style.height, l.range] { b.extend_from_slice(&v.to_le_bytes()); }
        b.extend_from_slice(&l.style.colour.unwrap_or([255, 246, 236]));
        b.push((l.style.size * 100.0).round() as u8);
        let mut t = crate::pages::plain(&l.text).trim().to_owned();
        if t.len() > 24 { t.truncate(22); t.push_str(".."); }
        if t.is_empty() { t.push('?'); }
        b.push(t.len() as u8);
        b.extend_from_slice(t.as_bytes());
    }
    b
}
pub const CMD_FADE: u8 = 70;

pub fn fade(dark: u8) -> Vec<u8> {
    let mut b = header(T_CMD);
    b.extend_from_slice(&[CMD_FADE, dark]);
    b
}

/// M15b70: what scripts do with the car our player drives: u8 serial, u8 action (1 repair, 2 flip; once per serial), u8
/// lights (0 the game's, 1 off, 2 on), u8 engine (the same). Sent each second; the Duo lets go 4 s after the last one.
pub const CMD_CAR: u8 = 56;
/// PS5 -> bridge (Duo M15b70), twice a second: u8 flags, u16 broken parts, f32 body, 3 f32 the waypoint.
pub const T_CAR: u8 = 0x61;

pub fn car((serial, action, lights, engine): (u8, u8, u8, u8)) -> Vec<u8> {
    let mut b = header(T_CMD);
    b.extend_from_slice(&[CMD_CAR, serial, action, lights, engine]);
    b
}

/// The car our player is in, and their waypoint.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CarReport {
    pub in_car: bool,
    pub driving: bool,
    pub still: bool,
    pub on_side: bool,
    pub parts: u16,
    pub body: f32,
    pub waypoint: Option<[f32; 3]>,
}

pub fn get_car(b: &[u8]) -> Option<CarReport> {
    if b.len() != 19 { return None; }
    let f = |i: usize| f32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let way = [f(7), f(11), f(15)];
    Some(CarReport {
        in_car: b[0] & 1 != 0,
        driving: b[0] & 3 == 3,
        still: b[0] & 4 != 0,
        on_side: b[0] & 8 != 0,
        parts: u16::from_le_bytes([b[1], b[2]]),
        body: Some(f(3)).filter(|v| v.is_finite())?.clamp(0.0, 1.0),
        waypoint: (b[0] & 16 != 0 && way.iter().all(|v| v.is_finite() && v.abs() < 50_000.0)).then_some(way),
    })
}

/// The most bytes of one PANEL part (rows past it go in the next part).
const PART: usize = 1100;
/// The most bytes of a span's text on the wire.
const SPAN_TEXT: usize = 120;

fn header(t: u8) -> Vec<u8> {
    let mut b = Vec::with_capacity(256);
    b.extend_from_slice(b"SXB1");
    b.push(t);
    b
}

/// `s` cut to at most `max` bytes, at a character's edge.
fn cut(s: &str, max: usize) -> &[u8] {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s.as_bytes()[..end]
}

fn row_bytes(band: u8, spans: &[(u16, String, Tone)]) -> Vec<u8> {
    let mut b = vec![band, spans.len().min(32) as u8];
    for (col, text, tone) in spans.iter().take(32) {
        b.push((*col).min(255) as u8);
        match tone {
            Tone::Named(n) => b.push(*n),
            Tone::Rgb(r, g, bl) => b.extend_from_slice(&[255, *r, *g, *bl]),
        }
        let t = cut(text, SPAN_TEXT);
        b.push(t.len() as u8);
        b.extend_from_slice(t);
    }
    b
}

/// A panel as one or more datagrams:
/// u8 surface, u16 serial, u8 part, u8 parts, u8 columns, u8 first_row,
/// u8 rows_here, then each row (u8 band, u8 spans, each span: u8 column,
/// u8 tone (0-7 named, 255 then r g b), u8 len, text). Hidden: parts = 0.
pub fn panel(surface: u8, serial: u16, p: Option<&Panel>) -> Vec<Vec<u8>> {
    let Some(p) = p else {
        let mut b = header(T_PANEL);
        b.push(surface);
        b.extend_from_slice(&serial.to_le_bytes());
        b.extend_from_slice(&[0, 0, 0, 0, 0]);
        return vec![b];
    };
    let rows: Vec<Vec<u8>> = p.rows.iter().map(|r| row_bytes(r.band, &r.spans)).collect();
    // group rows into parts
    let mut groups: Vec<(usize, Vec<&Vec<u8>>)> = vec![(0, Vec::new())];
    let mut size = 0;
    for (i, r) in rows.iter().enumerate() {
        if size + r.len() > PART && !groups.last().unwrap().1.is_empty() {
            groups.push((i, Vec::new()));
            size = 0;
        }
        size += r.len();
        groups.last_mut().unwrap().1.push(r);
    }
    let parts = groups.len().min(255) as u8;
    groups.iter().enumerate().take(255).map(|(i, (first, rs))| {
        let mut b = header(T_PANEL);
        b.push(surface);
        b.extend_from_slice(&serial.to_le_bytes());
        b.extend_from_slice(&[i as u8, parts, p.columns.min(255) as u8, *first as u8, rs.len() as u8]);
        for r in rs {
            b.extend_from_slice(r);
        }
        b
    }).collect()
}

/// u16 ms, u8 len, text.
pub fn notify(text: &str, ms: u32) -> Vec<u8> {
    let mut b = header(T_NOTIFY);
    b.extend_from_slice(&(ms.min(65_535) as u16).to_le_bytes());
    let t = cut(text, 240);
    b.push(t.len() as u8);
    b.extend_from_slice(t);
    b
}

pub fn to_ps5(serials: &mut [u16; 2], what: &ToPs5) -> Vec<Vec<u8>> {
    match what {
        ToPs5::Panel(s, p) => {
            let k = (*s as usize).min(1);
            serials[k] = serials[k].wrapping_add(1);
            panel(*s, serials[k], p.as_ref())
        }
        ToPs5::Notify(text, ms) => vec![notify(text, *ms)],
        ToPs5::Skin(model) => {
            let mut b = header(T_CMD);
            b.push(CMD_SKIN);
            b.extend_from_slice(&model.unwrap_or(0).to_le_bytes());
            vec![b]
        }
        ToPs5::SkinAgain(model) => {
            let mut b = header(T_CMD);
            b.push(CMD_SKIN);
            b.extend_from_slice(&model.to_le_bytes());
            b.push(1); // also when it is the model we have
            vec![b]
        }
        ToPs5::SkinLook(model, look) => {
            let mut b = header(T_CMD);
            b.push(CMD_SKIN);
            b.extend_from_slice(&model.to_le_bytes());
            b.push(1);
            b.extend_from_slice(&look.to_le_bytes());
            vec![b]
        }
        ToPs5::Teleport(p, ground) => {
            let mut b = header(T_CMD);
            b.push(CMD_TELEPORT);
            for v in p {
                b.extend_from_slice(&v.to_le_bytes());
            }
            if *ground { b.push(1); } // the Duo finds the ground there itself (M15b73)
            vec![b]
        }
    }
}

/// A hit on the PS5's player: u32 from (player id), i32 damage, u64 weapon,
/// i32 bone, u8 kind (larp-net ImpactKind order).
pub fn damage(from: u32, damage: i32, weapon: u64, bone: i32, kind: u8) -> Vec<u8> {
    let mut b = header(T_CMD);
    b.push(CMD_DAMAGE);
    b.extend_from_slice(&from.to_le_bytes());
    b.extend_from_slice(&damage.to_le_bytes());
    b.extend_from_slice(&weapon.to_le_bytes());
    b.extend_from_slice(&bone.to_le_bytes());
    b.push(kind);
    b
}

/// While on, the PS5 keeps its controller from the game (a box is open);
/// u8 on, u8 typing.
/// then (XEL port) u8 length and what is typed, for the keyboard's title; a Duo before it reads no further.
pub fn capture(on: bool, typing: bool, title: &str) -> Vec<u8> {
    let mut b = header(T_CMD);
    b.extend_from_slice(&[CMD_CAPTURE, on as u8, typing as u8]);
    let mut t = crate::pages::plain(title);
    t.truncate(39);
    if typing && !t.is_empty() { b.push(t.len() as u8); b.extend_from_slice(t.as_bytes()); }
    b
}

/// PS5 -> bridge PAD: u32 buttons held (PS layout).
pub fn get_pad(b: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(0..4)?.try_into().ok()?))
}

/// PS5 -> bridge HIT: our player hurt someone's puppet:
/// u32 target player, i32 damage, u64 weapon, i32 bone, u8 kind, f32 at[3].
pub struct Hit {
    pub target: u32,
    pub damage: i32,
    pub weapon: u64,
    pub bone: i32,
    pub kind: u8,
    pub at: [f32; 3],
}

pub fn get_hit(b: &[u8]) -> Option<Hit> {
    if b.len() < 33 {
        return None;
    }
    let u32_ = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let f = |i: usize| f32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let h = Hit {
        target: u32_(0),
        damage: u32_(4) as i32,
        weapon: u64::from_le_bytes(b[8..16].try_into().unwrap()),
        bone: u32_(16) as i32,
        kind: b[20],
        at: [f(21), f(25), f(29)],
    };
    (h.damage > 0 && h.damage <= 1000 && h.at.iter().all(|v| v.is_finite() && v.abs() < 100_000.0)).then_some(h)
}

// ---- M15b50-pnut: ported from PNUT's The Block bundle (2026-12-17), rewritten; all used only with `--pnut` words ----

/// PS5 -> bridge SWING (type 16): u32 id of the player our player punches (0: nobody known).
pub const T_SWING: u8 = 16;
pub const CMD_SPAWN_VEHICLE: u8 = 5;
pub const CMD_REMOVE_VEHICLE: u8 = 6;
pub const CMD_WORLD: u8 = 7;
pub const CMD_SWING: u8 = 8;

/// `damage` padded to 30 bytes: the Duo builds up to M15b48 only take DAMAGE at n >= 30 (the fields end at 27), so they
/// dropped every hit. M15b50-pnut with `pnut_hits` takes 27 and ignores the rest.
pub fn damage30(from: u32, dmg: i32, weapon: u64, bone: i32, kind: u8) -> Vec<u8> {
    let mut b = damage(from, dmg.clamp(1, 1000), weapon, bone, kind);
    b.extend_from_slice(&[0, 0, 0]);
    b
}

/// CMD 5: u32 object id, u64 model, f32 pos[3], f32 heading (degrees), u8 flags (1: put it beside the player).
pub fn spawn_vehicle(id: u32, model: u64, pos: [f32; 3], heading: f32, auto_place: bool) -> Vec<u8> {
    let mut b = header(T_CMD);
    b.push(CMD_SPAWN_VEHICLE);
    b.extend_from_slice(&id.to_le_bytes());
    b.extend_from_slice(&model.to_le_bytes());
    for v in pos.into_iter().chain([heading]) {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.push(auto_place as u8);
    b
}

/// CMD 6: u32 object id.
pub fn remove_vehicle(id: u32) -> Vec<u8> {
    let mut b = header(T_CMD);
    b.push(CMD_REMOVE_VEHICLE);
    b.extend_from_slice(&id.to_le_bytes());
    b
}

/// While the server fades between two weathers, the nearer one (the PS5 takes it at once); 0: each game keeps its own.
fn weather_target(w: &larp_net::World) -> u32 {
    match w.weather_segment {
        Some(s) if w.weather != 0 && s.from != 0 && s.to == w.weather => s.dominant(),
        _ => w.weather,
    }
}

/// CMD 7 (20 bytes): u8 flags (1 ambient on, 2 empty world), u8 h m s, u32 ms per minute, u32 weather, u8 traffic %, u8 people % (255: none).
pub fn world(w: &larp_net::World) -> Vec<u8> {
    let pct = |d: Option<larp_net::proto::Density>| d.map_or(255, |d| (d.value() * 100.0).round().clamp(0.0, 100.0) as u8);
    let mut b = header(T_CMD);
    b.extend_from_slice(&[CMD_WORLD, w.ambient as u8 | (w.empty_world as u8) << 1, w.hour.min(23), w.minute.min(59), w.second.min(59)]);
    b.extend_from_slice(&w.ms_per_minute.to_le_bytes());
    b.extend_from_slice(&weather_target(w).to_le_bytes());
    b.extend_from_slice(&[pct(w.traffic), pct(w.people)]);
    b
}

/// CMD 8 (14 bytes): u32 who swung, u32 at whom (0: nobody known).
pub fn swing(from: u32, target: Option<u32>) -> Vec<u8> {
    let mut b = header(T_CMD);
    b.push(CMD_SWING);
    b.extend_from_slice(&from.to_le_bytes());
    b.extend_from_slice(&target.unwrap_or(0).to_le_bytes());
    b
}

/// PS5 -> bridge SWING body: Some(None) for "nobody known".
pub fn get_swing(b: &[u8]) -> Option<Option<u32>> {
    let id = u32::from_le_bytes(b.get(0..4)?.try_into().ok()?);
    Some((id != 0).then_some(id))
}

/// Whether the PS5 player's punch lands by the server's last positions: both fresh, both alive, within `reach` metres.
/// own = (pos, flags, age ms), target = (pos, flags, health, age ms); Some(distance) when it lands.
pub fn punch_lands(own: Option<([f32; 3], u16, u128)>, target: Option<([f32; 3], u16, i16, u128)>, reach: f32) -> Option<f32> {
    let (mp, mf, mage) = own?;
    let (tp, tf, th, tage) = target?;
    if mage >= 500 || tage >= 1000 || (mf | tf) & larp_net::flags::DEAD != 0 || th <= 0 {
        return None;
    }
    let d2: f32 = (0..3).map(|i| (tp[i] - mp[i]).powi(2)).sum();
    (d2.is_finite() && d2 <= reach * reach).then(|| d2.sqrt())
}

/// Limits on the PS5's hits at the server: one target at most once in 60 ms (explosions excepted), 20 a second in all;
/// a bullet counts for at most 250.
#[derive(Default)]
pub struct HitGate {
    per_target: std::collections::HashMap<u32, std::time::Instant>,
    window: std::collections::VecDeque<std::time::Instant>,
}

impl HitGate {
    pub const TARGET_GAP: std::time::Duration = std::time::Duration::from_millis(60);
    pub const PER_SECOND: usize = 20;

    pub fn admit(&mut self, target: u32, kind: u8, now: std::time::Instant) -> bool {
        let sec = std::time::Duration::from_secs(1);
        while self.window.front().is_some_and(|t| now.saturating_duration_since(*t) >= sec) {
            self.window.pop_front();
        }
        if self.window.len() >= Self::PER_SECOND
            || (kind != 4 && self.per_target.get(&target).is_some_and(|t| now.saturating_duration_since(*t) < Self::TARGET_GAP))
        {
            return false;
        }
        self.window.push_back(now);
        self.per_target.insert(target, now);
        if self.per_target.len() > 64 {
            self.per_target.retain(|_, t| now.saturating_duration_since(*t) < 5 * sec);
        }
        true
    }

    pub fn points(kind: u8, damage: i32) -> i32 {
        damage.clamp(1, if kind == 1 { 250 } else { 1000 })
    }
}

/// `--pnut` words (comma separated): which ported features the bridge uses. All off by default.
#[derive(Default, Clone, Copy, Debug)]
pub struct Pnut { pub hits: bool, pub world: bool, pub cars: bool, pub swings: bool, pub punch: bool, pub gate: bool, pub mode: bool, pub summon: bool }

impl Pnut {
    pub fn parse(s: &str) -> Result<Pnut, String> {
        let mut p = Pnut::default();
        for w in s.split(',').map(str::trim).filter(|w| !w.is_empty()) {
            match w {
                "hits" => p.hits = true,
                "world" => p.world = true,
                "cars" => p.cars = true,
                "swings" => p.swings = true,
                "punch" => p.punch = true,
                "gate" => p.gate = true,
                "mode" => p.mode = true,
                "summon" => p.summon = true,
                "all" => p = Pnut { hits: true, world: true, cars: true, swings: true, punch: true, gate: true, mode: true, summon: true },
                _ => return Err(format!("unknown --pnut word {w} (hits world cars swings punch gate mode summon all)")),
            }
        }
        Ok(p)
    }
}

#[cfg(test)]
mod pnut_tests {
    use super::*;
    use larp_net::flags;
    use larp_net::proto::{Density, WeatherSegment};
    use std::time::{Duration, Instant};

    #[test]
    fn input_mask_layout_and_refresh() {
        let m = input_mask((0x0200, 0x0010));
        assert_eq!(m, [b'S', b'X', b'B', b'1', 9, 53, 0, 2, 0, 0, 0x10, 0, 0, 0]);
        let all = input_mask((u32::MAX, u32::MAX));
        assert_eq!(&all[6..], [0xf6, 0xff, 0, 0, 0xf6, 0xff, 0, 0], "no Options, Create, PS or touchpad");
        let ms = Duration::from_millis;
        assert!(mask_due((1, 0), (0, 0), ms(0)) && mask_due((0, 0), (1, 0), ms(0)), "a change goes at once");
        assert!(!mask_due((2, 0), (2, 0), ms(499)) && mask_due((2, 0), (2, 0), ms(500)));
        assert!(!mask_due((0, 0), (0, 0), ms(60_000)), "nothing held back: nothing sent");
        assert!(MASK_REFRESH * 3 < Duration::from_secs(2), "two lost datagrams don't let go");
    }

    #[test]
    fn world_is_twenty_bytes() {
        let mut w = larp_net::World::default();
        (w.hour, w.minute, w.second, w.ms_per_minute, w.weather) = (23, 59, 58, 2000, 0x54a6_9840);
        w.traffic = Some(Density::try_from(0.5).unwrap());
        let b = world(&w);
        assert_eq!(b.len(), 20);
        assert_eq!(&b[..6], &[b'S', b'X', b'B', b'1', T_CMD, CMD_WORLD]);
        assert_eq!(&b[6..10], &[1, 23, 59, 58]);
        assert_eq!(u32::from_le_bytes(b[10..14].try_into().unwrap()), 2000);
        assert_eq!(u32::from_le_bytes(b[14..18].try_into().unwrap()), 0x54a6_9840);
        assert_eq!((b[18], b[19]), (50, 255));
        (w.hour, w.minute, w.second) = (99, 200, 255);
        assert_eq!(&world(&w)[7..10], &[23, 59, 59]);
    }

    #[test]
    fn a_fading_weather_sends_the_nearer_one() {
        let seg = |from, to, sample_ms| WeatherSegment { epoch: 1, revision: 1, from, to, start_ms: 0, duration_ms: 30_000, sample_ms };
        let mut w = larp_net::World::default();
        w.weather = 0xB;
        w.weather_segment = Some(seg(0xA, 0xB, 5_000));
        assert_eq!(weather_target(&w), 0xA);
        w.weather_segment = Some(seg(0xA, 0xB, 20_000));
        assert_eq!(weather_target(&w), 0xB);
        w.weather = 0;
        assert_eq!(weather_target(&w), 0);
    }

    #[test]
    fn layouts_the_duo_reads() {
        let s = swing(7, Some(3));
        assert_eq!(s.len(), 14);
        assert_eq!((s[5], u32::from_le_bytes(s[6..10].try_into().unwrap()), u32::from_le_bytes(s[10..14].try_into().unwrap())), (CMD_SWING, 7, 3));
        let d = damage30(7, 5000, 0x1122_3344_5566_7788, -1, 0);
        assert_eq!(d.len(), 30);
        assert_eq!(i32::from_le_bytes(d[10..14].try_into().unwrap()), 1000, "clamped");
        assert_eq!(d[26], 0);
        let v = spawn_vehicle(9, 0xdead_beef, [1.0, 2.0, 3.0], 90.0, true);
        assert_eq!(v.len(), 35, "the Duo needs n >= 35");
        assert_eq!((v[5], v[34]), (CMD_SPAWN_VEHICLE, 1));
        assert_eq!(remove_vehicle(9).len(), 10);
        assert_eq!(get_swing(&[0, 0, 0, 0]), Some(None));
        assert_eq!(get_swing(&[5, 0, 0, 0]), Some(Some(5)));
        assert_eq!(get_swing(&[5]), None);
    }

    #[test]
    fn a_punch_lands_only_on_a_living_player_in_reach() {
        let me = Some(([0.0; 3], 0u16, 100u128));
        let at = |d: f32, f: u16, h: i16, age: u128| Some(([d, 0.0, 0.0], f, h, age));
        assert!(punch_lands(me, at(1.5, 0, 150, 200), 4.5).is_some_and(|d| (d - 1.5).abs() < 0.01));
        assert_eq!(punch_lands(me, at(4.6, 0, 150, 200), 4.5), None);
        assert_eq!(punch_lands(me, at(1.0, flags::DEAD, 150, 200), 4.5), None);
        assert_eq!(punch_lands(me, at(1.0, 0, 0, 200), 4.5), None);
        assert_eq!(punch_lands(me, at(1.0, 0, 150, 1000), 4.5), None);
        assert_eq!(punch_lands(Some(([0.0; 3], 0, 500)), at(1.0, 0, 150, 200), 4.5), None);
        assert_eq!(punch_lands(me, at(f32::NAN, 0, 150, 200), 4.5), None);
    }

    #[test]
    fn the_hit_gate_limits_a_looping_game() {
        let t0 = Instant::now();
        let mut g = HitGate::default();
        assert!(g.admit(2, 1, t0));
        assert!(!g.admit(2, 1, t0 + Duration::from_millis(30)));
        assert!(g.admit(3, 1, t0 + Duration::from_millis(30)));
        assert!(g.admit(2, 4, t0 + Duration::from_millis(40)), "explosions may repeat");
        let mut g = HitGate::default();
        let ok = (0..40u32).filter(|i| g.admit(100 + i, 0, t0 + Duration::from_millis(*i as u64 * 5))).count();
        assert_eq!(ok, HitGate::PER_SECOND);
        assert!(g.admit(1, 0, t0 + Duration::from_millis(1300)));
        assert_eq!((HitGate::points(1, 9999), HitGate::points(0, 9999), HitGate::points(1, 0)), (250, 1000, 1));
    }

    #[test]
    fn pnut_words() {
        let p = Pnut::parse("world, swings").unwrap();
        assert!(p.world && p.swings && !p.hits && !p.punch);
        assert!(Pnut::parse("").is_ok_and(|p| !p.world));
        assert!(Pnut::parse("all").is_ok_and(|p| p.hits && p.summon));
        assert!(Pnut::parse("blockmenu").is_err());
    }
}
