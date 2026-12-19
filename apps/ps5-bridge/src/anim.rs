//! XEL port, step 3: `anim.play`, `anim.stop`, `anim.playing`, with the rules and words of FasterMP's `mods/sixm/src/anim.rs`.
//! The bridge keeps who asked for what; the Duo loads, plays and ends the clip (SXB1 CMD 62, report 0x65) and stops it
//! by itself when the bridge goes quiet. See PROTOCOL.md.

use std::time::{Duration, Instant};

pub const CMD_ANIM: u8 = 62;
/// PS5 -> bridge, twice a second while a clip is asked for or runs, and on a change.
pub const T_ANIM: u8 = 0x65;
const LONGEST_MS: u32 = 600_000;
const LONGEST_NAME: usize = 200;
/// The Duo gives up on a dictionary after 5 s; past this nothing is heard of it any more.
const LOAD_WITHIN: Duration = Duration::from_millis(5500);
const EACH: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct How { pub duration: Option<u32>, pub once: bool, pub cancel_on_move: bool }

#[derive(Clone, Debug, PartialEq)]
struct Play { owner: String, serial: u8, dict: u32, clip: u32, how: How, asked: Instant }

/// u8 the last request it has, u8 1 that one still loads, u8 the request that runs (0 none), u8 1 the game says it
/// plays, u8 what came last (0 nothing, 1 started, 2 not started in time, 3 ended, 4 stopped, 5 walked out, 6 another body, 7 no such dictionary).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Said { pub seen: u8, pub loading: bool, pub runs: u8, pub playing: bool, pub note: u8 }

pub fn get_said(b: &[u8]) -> Option<Said> {
    (b.len() == 5 && b[1] <= 1 && b[3] <= 1 && b[4] <= 7).then(|| Said { seen: b[0], loading: b[1] == 1, runs: b[2], playing: b[3] == 1, note: b[4] })
}

#[derive(Default)]
pub struct Anim {
    pending: Option<Play>,
    current: Option<Play>,
    playing: bool,
    serial: u8,
    stop: u8,
    blend: f32,
    said: Option<(Said, Instant)>,
    /// A stop is said for some seconds, should a packet get lost.
    stop_until: Option<Instant>,
    sent: (Vec<u8>, Option<Instant>),
}

fn name_hash(word: &str) -> Option<u32> {
    (!word.is_empty() && word.len() <= LONGEST_NAME && word.bytes().all(|b| b.is_ascii_graphic())).then(|| crate::effects::joaat(word))
}

impl Anim {
    pub fn play(&mut self, owner: &str, dict: &str, clip: &str, how: How) -> Result<(), &'static str> {
        let dict = name_hash(dict).ok_or("dictionary: a name of 1 to 200 printable characters")?;
        let clip = name_hash(clip).ok_or("clip: a name of 1 to 200 printable characters")?;
        if how.duration.is_some_and(|d| d == 0 || d > LONGEST_MS) { return Err("duration: 1 to 600000 ms"); }
        self.serial = self.serial.wrapping_add(1).max(1);
        self.pending = Some(Play { owner: owner.to_owned(), serial: self.serial, dict, clip, how, asked: Instant::now() });
        Ok(())
    }
    /// Only what `owner` asked for is stopped.
    pub fn stop(&mut self, owner: &str, blend: f32) -> bool {
        let pending = self.pending.take_if(|p| p.owner == owner).is_some();
        let running = self.current.take_if(|c| c.owner == owner).is_some();
        if running || pending {
            // the Duo may have started it without our knowing yet
            if running || self.current.is_none() { self.stop = self.stop.wrapping_add(1); self.blend = if blend.is_finite() { blend.clamp(0.0, 10.0) } else { 1.0 }; self.playing = false; }
            self.stop_until = Some(Instant::now() + Duration::from_secs(3));
        }
        pending || running
    }
    pub fn playing(&self, owner: &str) -> bool {
        self.pending.as_ref().is_some_and(|p| p.owner == owner && p.asked.elapsed() < LOAD_WITHIN)
            || (self.playing && self.said.is_some_and(|s| s.1.elapsed() < Duration::from_millis(2500)) && self.current.as_ref().is_some_and(|c| c.owner == owner))
    }
    /// The PS5's report; what there is to say in the log.
    pub fn told(&mut self, s: Said) -> Option<String> {
        let before = self.said.replace((s, Instant::now())).map(|b| b.0);
        if let Some(p) = self.pending.take_if(|p| p.serial == s.seen && !s.loading) {
            if s.runs == p.serial { self.current = Some(p); }
        }
        if self.current.as_ref().is_some_and(|c| c.serial != s.runs) { self.current = None; }
        self.playing = self.current.is_some() && s.playing;
        (before.is_none_or(|b| (b.note, b.seen) != (s.note, s.seen)) && s.note != 0).then(|| format!("anim {}: {}", s.seen,
            ["", "started", "not started within 5 s", "ended", "stopped", "walked out of", "left with the old body", "the game has no such dictionary"][s.note as usize]))
    }
    /// u8 the request (0 none), u8 the last stop, f32 its blend, u32 dictionary, clip, flags, ms (all ones: no end), u8 walking ends it.
    pub fn out(&mut self) -> Option<Vec<u8>> {
        if self.pending.as_ref().is_some_and(|p| p.asked.elapsed() >= LOAD_WITHIN) { self.pending = None; }
        let want = self.pending.as_ref().or(self.current.as_ref());
        if want.is_none() && self.stop_until.is_none_or(|t| Instant::now() >= t) { self.sent = Default::default(); return None; }
        let mut b = b"SXB1\x09".to_vec();
        b.extend_from_slice(&[CMD_ANIM, want.map_or(0, |p| p.serial), self.stop]);
        b.extend_from_slice(&self.blend.to_le_bytes());
        let (dict, clip, flags, ms) = want.map_or((0, 0, 0, 0), |p| (p.dict, p.clip, if p.how.once { 0x4000 } else { 0x4001 }, p.how.duration.unwrap_or(u32::MAX)));
        for v in [dict, clip, flags, ms] { b.extend_from_slice(&v.to_le_bytes()); }
        b.push(want.is_some_and(|p| p.how.cancel_on_move) as u8);
        if b == self.sent.0 && self.sent.1.is_some_and(|t| t.elapsed() < EACH) { return None; }
        self.sent = (b.clone(), Some(Instant::now()));
        Some(b)
    }
    /// Another PS5 session: nothing runs there.
    pub fn forget(&mut self) { self.current = None; self.playing = false; self.said = None; self.sent = Default::default(); }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn says(seen: u8, loading: bool, runs: u8, note: u8) -> Said { Said { seen, loading, runs, playing: runs != 0, note } }

    #[test]
    fn who_asked_stops_and_is_told() {
        let mut a = Anim::default();
        assert!(a.out().is_none());
        for (d, c, ms) in [("", "c", None), ("a b", "c", None), ("d", "caf\u{e9}", None), ("d", "c", Some(0)), ("d", "c", Some(600_001))] { assert!(a.play("r", d, c, How { duration: ms, ..How::default() }).is_err()); }
        a.play("r", "ambient@iteminteraction@cellphone@lh@portrait@hud", "texting_portrait", How { duration: Some(3000), once: true, cancel_on_move: true }).unwrap();
        let b = a.out().unwrap();
        assert_eq!((b.len(), b[5], b[6], b[28]), (29, 62, 1, 1));
        assert_eq!(b[12..28], [0x08, 0x04, 0x45, 0x44, 0x6D, 0xB6, 0x2E, 0x29, 0, 0x40, 0, 0, 0xB8, 0x0B, 0, 0], "PC's hashes and flags");
        assert!(a.out().is_none(), "not each tick");
        assert!(a.playing("r") && !a.playing("x") && !a.stop("x", 1.0));
        a.told(says(1, true, 0, 0));
        assert!(a.playing("r") && a.current.is_none());
        assert_eq!(a.told(says(1, false, 1, 1)).unwrap(), "anim 1: started");
        assert!(a.told(says(1, false, 1, 1)).is_none(), "said once");
        assert!(a.playing("r") && a.pending.is_none());
        a.sent.1 = None;
        assert_eq!(a.out().unwrap()[6], 1, "told again: it goes on");
        // it ended there
        a.told(says(1, false, 0, 3));
        assert!(!a.playing("r") && a.out().is_none());
    }
    #[test]
    fn a_stop_ends_what_runs_and_the_next_still_loads() {
        let mut a = Anim::default();
        a.play("r", "d", "c", How::default()).unwrap();
        a.told(says(1, false, 1, 1));
        assert!(a.stop("r", 99.0) && !a.playing("r"));
        a.play("r", "d", "e", How::default()).unwrap();
        let b = a.out().unwrap();
        assert_eq!((b[6], b[7], f32::from_le_bytes(b[8..12].try_into().unwrap()), b[20] & 1), (2, 1, 10.0, 1), "the stop goes with the new request");
        // another resource's clip stands in line: only that one is dropped by its owner
        a.told(says(2, false, 2, 1));
        a.play("z", "d", "f", How::default()).unwrap();
        assert_eq!(a.out().unwrap()[6], 3);
        assert!(a.stop("z", 1.0) && a.playing("r") && a.out().unwrap()[6..8] == [2, 1]);
        assert!(a.stop("r", 1.0));
        assert_eq!(a.out().unwrap()[6..8], [0, 2]);
        a.stop_until = None;
        assert!(a.out().is_none());
    }
    #[test]
    fn a_refused_one_goes() {
        let mut a = Anim::default();
        a.play("r", "d", "c", How::default()).unwrap();
        assert!(a.told(says(1, false, 0, 2)).is_some() && !a.playing("r"));
        assert!(get_said(&[1, 2, 0, 0, 0]).is_none() && get_said(&[1, 0, 0, 0]).is_none());
        a.play("r", "d", "c", How::default()).unwrap();
        a.told(says(2, false, 2, 1)); a.forget();
        assert!(!a.playing("r") && a.out().is_none());
    }
}
