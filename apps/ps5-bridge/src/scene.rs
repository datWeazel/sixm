//! XEL port, step 5: `camera.*`, `peds.*`, `ped.hide`, `ped.face` and the look in `skin.set` / `skin.preset`, with the rules and
//! words of FasterMP's `script_cam.rs`, `race_organizers.rs` and `ped_hide.rs`. The bridge keeps who asked for what; the Duo
//! carries it out (SXB1 CMD 63 and 64, reports 0x67 and 0x68) and undoes all of it when the bridge goes quiet. See PROTOCOL.md.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

pub const CMD_SCENE: u8 = 63;
pub const CMD_PEOPLE: u8 = 64;
/// PS5 -> bridge, five times a second: the camera the game shows, our own body and its look.
pub const T_SCENE: u8 = 0x67;
/// PS5 -> bridge, twice a second while there are people, and on a change.
pub const T_PEOPLE: u8 = 0x68;
/// As many as one resource may ask for on PC. There all resources share 64, here these.
pub const MOST: usize = 16;
pub const CHANGE_EVERY: Duration = Duration::from_secs(1);
const EACH: Duration = Duration::from_millis(500);

/// Where, the way it looks (radians), field of view (degrees).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Shot { pub at: [f32; 3], pub pitch: f32, pub heading: f32, pub fov: f32 }

/// PC's `aim`: heading 0 looks north (+y), counter-clockwise; pitch is up from level.
pub fn aim(at: [f32; 3], look: [f32; 3]) -> Option<(f32, f32)> {
    let (dx, dy, dz) = (look[0] - at[0], look[1] - at[1], look[2] - at[2]);
    let level = dx.hypot(dy);
    if !(0.05..=500.0).contains(&level.hypot(dz)) || !at.iter().all(|c| c.is_finite() && c.abs() < 100_000.0) { return None; }
    Some((dz.atan2(level), (-dx).atan2(dy)))
}

/// One person asked for: heading in degrees, the look's key or 0 (the game picks one).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Person { pub at: [f32; 3], pub heading: f32, pub model: u64, pub look: u32 }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneSaid { pub ours: bool, pub hidden: bool, pub view: Shot, pub model: u64, pub look: u32 }

pub fn get_scene(b: &[u8]) -> Option<SceneSaid> {
    if b.len() != 39 || b[0] > 3 { return None; }
    let f = |i: usize| f32::from_le_bytes(b[3 + 4 * i..7 + 4 * i].try_into().unwrap());
    let view = Shot { at: [f(0), f(1), f(2)], pitch: f(3), heading: f(4), fov: f(5) };
    (0..6).all(|i| f(i).is_finite()).then(|| SceneSaid { ours: b[0] & 1 != 0, hidden: b[0] & 2 != 0, view,
        model: u64::from_le_bytes(b[27..35].try_into().unwrap()), look: u32::from_le_bytes(b[35..39].try_into().unwrap()) })
}
/// The list it is about, and for each of it: 0 away, 1 being made, 2 here, 3 failed, and its look.
pub fn get_people(b: &[u8]) -> Option<(u8, Vec<(u8, u32)>)> {
    if b.len() < 3 || b[1] as usize > MOST || b.len() != 3 + 5 * b[1] as usize { return None; }
    let l: Vec<_> = b[3..].chunks_exact(5).map(|c| (c[0], u32::from_le_bytes(c[1..].try_into().unwrap()))).collect();
    l.iter().all(|p| p.0 <= 3).then_some((b[0], l))
}

struct Cam { owner: String, shot: Shot, ease: u16 }
#[derive(Default)]
pub struct Scene {
    cam: Option<Cam>,
    cam_serial: u8,
    /// Counts the cameras let go of: one set again in between is a new one.
    dropped: u8,
    out_ms: u16,
    hide: BTreeSet<String>,
    face: (u8, f32),
    people: BTreeMap<String, Vec<Person>>,
    changed: BTreeMap<String, Instant>,
    serial: u8,
    said: Option<(SceneSaid, Instant)>,
    there: Option<(u8, Vec<(u8, u32)>)>,
    /// What was let go is said for some seconds, should a packet get lost.
    until: [Option<Instant>; 2],
    sent: [(Vec<u8>, Option<Instant>); 2],
}

impl Scene {
    fn a_while(&mut self, k: usize) { self.until[k] = Some(Instant::now() + Duration::from_secs(3)); }
    /// Whether the PS5 has its side on: it speaks then, all the time.
    pub fn works(&self) -> bool { self.said.is_some() }

    pub fn set_camera(&mut self, owner: &str, at: [f32; 3], look: [f32; 3], fov: Option<f32>, ease: u16) -> Result<(), &'static str> {
        let (pitch, heading) = aim(at, look).ok_or("not a place to look from (at most 500 m from what it looks at)")?;
        let fov = fov.unwrap_or(50.0);
        if !(5.0..=130.0).contains(&fov) { return Err("fov is 5 to 130"); }
        self.cam = Some(Cam { owner: owner.to_owned(), shot: Shot { at, pitch, heading, fov }, ease });
        self.cam_serial = self.cam_serial.wrapping_add(1);
        self.a_while(0);
        Ok(())
    }
    pub fn clear_camera(&mut self, owner: &str, ease: u16) -> bool {
        if self.cam.take_if(|c| c.owner == owner).is_none() { return false; }
        self.dropped = (self.dropped + 1) & 63;
        self.out_ms = ease;
        self.a_while(0);
        true
    }
    pub fn held(&self, owner: &str) -> bool { self.cam.as_ref().is_some_and(|c| c.owner == owner) }
    /// The camera the game shows, as last told.
    pub fn view(&self) -> Option<Shot> { self.said.filter(|s| s.1.elapsed() < Duration::from_secs(1)).map(|s| s.0.view) }
    /// The look of our body while it is `model`.
    pub fn look(&self, model: u64) -> Option<u32> { self.said.filter(|s| s.0.model == model && s.0.look != 0).map(|s| s.0.look) }

    pub fn hide(&mut self, owner: &str, on: bool) {
        if if on { self.hide.insert(owner.to_owned()) } else { self.hide.remove(owner) } { self.a_while(0); }
    }
    pub fn face(&mut self, degrees: f32) {
        self.face = (self.face.0.wrapping_add(1), degrees.rem_euclid(360.0).to_radians());
        self.a_while(0);
    }

    pub fn place(&mut self, owner: &str, want: Vec<Person>) -> Result<(), &'static str> {
        if self.people.get(owner).map_or(want.is_empty(), |old| *old == want) { return Ok(()); }
        if self.people.iter().filter(|(o, _)| *o != owner).map(|(_, l)| l.len()).sum::<usize>() + want.len() > MOST {
            return Err("the people this PS5 shows (16) are used up by other resources");
        }
        let now = Instant::now();
        if self.changed.get(owner).is_some_and(|t| now.saturating_duration_since(*t) < CHANGE_EVERY) { return Err("changed less than a second ago"); }
        self.changed.insert(owner.to_owned(), now);
        if want.is_empty() { self.people.remove(owner); } else { self.people.insert(owner.to_owned(), want); }
        self.serial = self.serial.wrapping_add(1);
        self.a_while(1);
        Ok(())
    }
    pub fn clear(&mut self, owner: &str) {
        if self.people.remove(owner).is_some() { self.serial = self.serial.wrapping_add(1); self.a_while(1); }
    }
    /// The look of each person `owner` placed, in its order: none for one not here yet.
    pub fn looks(&self, owner: &str) -> Vec<Option<u32>> {
        let Some(mine) = self.people.get(owner) else { return Vec::new() };
        let first: usize = self.people.iter().take_while(|(o, _)| o.as_str() < owner).map(|(_, l)| l.len()).sum();
        let there = self.there.as_ref().filter(|t| t.0 == self.serial).map_or(&[][..], |t| &t.1);
        (first..first + mine.len()).map(|i| there.get(i).filter(|p| p.0 == 2 && p.1 != 0).map(|p| p.1)).collect()
    }
    pub fn release(&mut self, owner: &str) {
        self.clear_camera(owner, 0);
        self.hide(owner, false);
        self.clear(owner);
        self.changed.remove(owner);
    }

    pub fn told(&mut self, s: SceneSaid) -> Option<String> {
        let before = self.said.replace((s, Instant::now())).map(|b| b.0);
        let Some(b) = before else { return Some("scene: the PS5 shows scripts' cameras and people".into()) };
        ((b.ours, b.hidden) != (s.ours, s.hidden)).then(|| format!("scene: {}, our player {}", if s.ours { "the script's camera" } else { "the game's camera" }, if s.hidden { "hidden" } else { "seen" }))
    }
    pub fn told_people(&mut self, serial: u8, l: Vec<(u8, u32)>) -> Option<String> {
        let now = (serial, l);
        if self.there.as_ref() == Some(&now) { return None; }
        let n = |k: u8| now.1.iter().filter(|p| p.0 == k).count();
        let line = format!("scene: people {} here, {} failed, of {}", n(2), n(3), now.1.len());
        let tell = now.1.iter().any(|p| p.0 >= 2) || now.1.is_empty();
        self.there = Some(now);
        tell.then_some(line)
    }
    pub fn out(&mut self) -> Vec<Vec<u8>> {
        let now = Instant::now();
        let mut out = Vec::new();
        let due = |t: Option<Instant>| t.is_some_and(|t| now < t);
        if self.cam.is_some() || !self.hide.is_empty() || due(self.until[0]) {
            let mut b = b"SXB1\x09".to_vec();
            let (shot, ease) = self.cam.as_ref().map_or((Shot { fov: 50.0, ..Shot::default() }, 0), |c| (c.shot, c.ease));
            b.extend_from_slice(&[CMD_SCENE, self.cam.is_some() as u8 | (!self.hide.is_empty() as u8) << 1 | self.dropped << 2, self.cam_serial, self.face.0]);
            for v in shot.at.into_iter().chain([shot.pitch, shot.heading, shot.fov]) { b.extend_from_slice(&v.to_le_bytes()); }
            for v in [ease, self.out_ms] { b.extend_from_slice(&v.to_le_bytes()); }
            b.extend_from_slice(&self.face.1.to_le_bytes());
            out.push((0, b));
        }
        if !self.people.is_empty() || due(self.until[1]) {
            let l: Vec<&Person> = self.people.values().flatten().collect();
            let mut b = b"SXB1\x09".to_vec();
            b.extend_from_slice(&[CMD_PEOPLE, self.serial, l.len() as u8]);
            for p in l {
                for v in p.at.into_iter().chain([p.heading.to_radians()]) { b.extend_from_slice(&v.to_le_bytes()); }
                b.extend_from_slice(&p.model.to_le_bytes());
                b.extend_from_slice(&p.look.to_le_bytes());
            }
            out.push((1, b));
        }
        out.into_iter().filter_map(|(k, b)| {
            if b == self.sent[k].0 && self.sent[k].1.is_some_and(|t| t.elapsed() < EACH) { return None; }
            self.sent[k] = (b.clone(), Some(now));
            Some(b)
        }).collect()
    }
    /// Another PS5 session: whether its side is on is not known yet.
    pub fn forget(&mut self) { self.said = None; self.there = None; self.sent = Default::default(); }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn f(b: &[u8], i: usize) -> f32 { f32::from_le_bytes(b[i..i + 4].try_into().unwrap()) }

    #[test]
    fn the_camera_is_one_resources_and_looks_as_on_pc() {
        let mut s = Scene::default();
        assert!(s.out().is_empty() && s.view().is_none() && !s.clear_camera("a", 0));
        assert!(s.set_camera("a", [0.0; 3], [0.0; 3], None, 0).is_err() && s.set_camera("a", [0.0; 3], [600.0, 0.0, 0.0], None, 0).is_err());
        assert!(s.set_camera("a", [0.0; 3], [0.0, 1.0, 0.0], Some(4.0), 0).is_err() && s.set_camera("a", [f32::NAN, 0.0, 0.0], [0.0, 1.0, 0.0], None, 0).is_err());
        s.set_camera("a", [1.0, 2.0, 3.0], [-9.0, 2.0, 13.0], None, 700).unwrap();
        let b = s.out().remove(0);
        assert_eq!((b.len(), b[5], b[6], b[7]), (41, 63, 1, 1));
        assert!((f(&b, 21) - std::f32::consts::FRAC_PI_4).abs() < 1e-4 && (f(&b, 25) - std::f32::consts::FRAC_PI_2).abs() < 1e-4 && f(&b, 29) == 50.0, "up 45 degrees, to the west");
        assert_eq!((b[33] as u16 | (b[34] as u16) << 8, s.out().len()), (700, 0));
        // dropped and set at once (XEL's Body.recamera): the game is to make it afresh
        assert!(s.clear_camera("a", 0) && s.set_camera("b", [0.0; 3], [0.0, 1.0, 0.0], Some(40.0), 0).is_ok());
        assert!(s.held("b") && !s.held("a") && !s.clear_camera("a", 0));
        let b = s.out().remove(0);
        assert_eq!((b[6], b[7]), (1 | 4, 2));
        s.release("b");
        let b = s.out().remove(0);
        assert_eq!(b[6], 8);
        s.until = [None; 2]; s.sent = Default::default();
        assert!(s.out().is_empty());
    }
    #[test]
    fn hidden_while_anyone_asks_and_turned_once() {
        let mut s = Scene::default();
        s.hide("a", true); s.hide("b", true); s.hide("a", false);
        assert_eq!(s.out()[0][6], 2);
        s.hide("b", false); s.face(-90.0);
        let b = s.out().remove(0);
        assert_eq!((b[6], b[8]), (0, 1));
        assert!((f(&b, 37) - 270f32.to_radians()).abs() < 1e-4);
    }
    #[test]
    fn people_are_kept_by_owner_and_their_looks_read_back() {
        let mut s = Scene::default();
        let p = |x: f32, look| Person { at: [x, 0.0, 0.0], heading: 180.0, model: 7, look };
        s.place("b", vec![p(1.0, 0), p(2.0, 5)]).unwrap();
        s.place("b", vec![p(1.0, 0), p(2.0, 5)]).unwrap();
        assert_eq!(s.place("b", vec![p(3.0, 0)]), Err("changed less than a second ago"));
        s.place("a", vec![p(9.0, 0)]).unwrap();
        assert!(s.place("c", vec![p(9.0, 0); 14]).is_err());
        let b = s.out().remove(0);
        assert_eq!((b.len(), b[5], b[6], b[7], f(&b, 8), b[32]), (8 + 3 * 28, 64, 2, 3, 9.0, 0));
        assert_eq!(s.looks("b"), [None, None]);
        s.told_people(1, vec![(2, 1), (2, 2)]);
        assert_eq!(s.looks("b"), [None, None], "about the list before");
        assert_eq!(s.told_people(2, vec![(2, 1), (2, 2), (1, 0)]).unwrap(), "scene: people 2 here, 0 failed, of 3");
        assert_eq!((s.looks("a"), s.looks("b"), s.looks("c")), (vec![Some(1)], vec![Some(2), None], vec![]));
        s.release("a"); s.clear("b");
        assert_eq!(s.out().remove(0)[6..8], [4, 0]);
        assert!(s.looks("b").is_empty());
    }
    #[test]
    fn reports() {
        let mut b = vec![1u8, 2, 3];
        for v in [1.0f32, 2.0, 3.0, 0.5, 0.25, 40.0] { b.extend_from_slice(&v.to_le_bytes()); }
        b.extend_from_slice(&9u64.to_le_bytes()); b.extend_from_slice(&0xc3cf4581u32.to_le_bytes());
        let r = get_scene(&b).unwrap();
        assert!(r.ours && !r.hidden && r.view.fov == 40.0 && get_scene(&b[1..]).is_none());
        let mut s = Scene::default();
        assert!(!s.works()); assert!(s.told(r).is_some() && s.told(r).is_none() && s.works());
        assert_eq!((s.look(9), s.look(8), s.view().unwrap().at[0]), (Some(0xc3cf4581), None, 1.0));
        assert_eq!(get_people(&[5, 1, 0, 2, 1, 0, 0, 0]), Some((5, vec![(2, 1)])));
        assert!(get_people(&[5, 1, 0, 4, 1, 0, 0, 0]).is_none() && get_people(&[5, 2, 0, 2, 1, 0, 0, 0]).is_none() && get_people(&[5]).is_none());
        s.forget(); assert!(!s.works());
    }
}
