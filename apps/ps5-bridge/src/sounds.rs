//! M15b75: `sound.*`: the sounds a server sends as `.opus` files in a resource's `stream/` folder, played by that
//! resource's scripts. Rules, words and loudness are FasterMP's (mods/sixm/src/stream_sounds.rs); what differs:
//! 24 kHz, and the PS5's speaker thread plays them beside the voices (M15b76: SPEAK with flag 4, in stereo).

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use larp_net::streams::{Kind, Staged, kind, sound};
use opus_pure::OpusDecoder;

const MOST: usize = 8;
const RATE_MOST: usize = 10;
const RATE_TIME: Duration = Duration::from_secs(5);
pub const RANGE: f32 = 30.0;
pub const RANGE_MAX: f32 = 200.0;
const CLIPS_MOST: usize = 32 << 20;
/// What a server's sounds may take together: more, and none are downloaded.
pub const DOWNLOAD_MOST: u64 = 64 << 20;
const RATE: i32 = 24_000;
/// FasterMP counts samples at 48 kHz.
const STEP: u64 = 2;
/// The longest Opus packet (120 ms).
const LONGEST: usize = 2880;
/// A packet: 240 x left and right.
const FRAME: usize = 240;
const FRAME_TIME: Duration = Duration::from_millis(10);
/// SPEAK's flag for these.
pub const WIDE: u8 = 4;
/// How far ahead of the speaker the frames are sent (the Duo keeps at most 120 ms).
const AHEAD: u32 = 6;
const GLIDE: f32 = 0.004;

struct Clip { pre_skip: u64, samples: u64, packets: Vec<Vec<u8>> }
impl Clip { fn bytes(&self) -> usize { self.packets.iter().map(Vec::len).sum() } }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options { pub at: Option<[f32; 3]>, pub range: f32, pub volume: f32, pub looped: bool }
impl Default for Options { fn default() -> Self { Options { at: None, range: RANGE, volume: 1.0, looped: false } } }

/// Where sounds are heard from; without a heading (the camera's isn't known) both ears hear the same.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ear { pub at: [f32; 3], pub heading: Option<f32> }

/// How loud a sound is left and right: FasterMP's `gains`.
fn gains(ear: Option<Ear>, o: &Options) -> [f32; 2] {
    let Some(at) = o.at else { return [o.volume; 2] };
    let Some(ear) = ear else { return [0.0; 2] };
    let d: [f32; 3] = std::array::from_fn(|i| at[i] - ear.at[i]);
    let dist = d.iter().map(|x| x * x).sum::<f32>().sqrt();
    if !(dist < o.range) { return [0.0; 2]; }
    let level = o.volume * (1.0 - dist / o.range).powi(2);
    // the camera looks along (-sin h, cos h): its right is (cos h, sin h); right beside us is in both ears
    let flat = d[0].hypot(d[1]);
    let side = match ear.heading { Some(h) if flat > 0.01 => (d[0] * h.cos() + d[1] * h.sin()) / flat, _ => 0.0 };
    let angle = (side.clamp(-1.0, 1.0) * (flat / 3.0).min(1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
    let ear = |x: f32| level * (std::f32::consts::SQRT_2 * x).clamp(0.0, 1.0);
    [ear(angle.cos()), ear(angle.sin())]
}

struct Playing { id: u32, owner: String, clip: Arc<Clip>, o: Options, gain: [f32; 2], decoder: OpusDecoder, next: usize, skip: u64, left: u64, pcm: Vec<f32>, have: usize, read: usize }

impl Playing {
    fn rewind(&mut self) {
        let _ = self.decoder.reset_state();
        (self.next, self.skip, self.left, self.have, self.read) = (0, self.clip.pre_skip, self.clip.samples, 0, 0);
    }
    /// The next sample, left and right; none at the end.
    fn sample(&mut self) -> Option<[f32; 2]> {
        let mut wrapped = false;
        loop {
            if self.left == 0 {
                if !self.o.looped || wrapped || self.clip.samples == 0 { return None; }
                wrapped = true;
                self.rewind();
                continue;
            }
            if self.read < self.have {
                self.read += 1;
                if self.skip > 0 { self.skip -= 1; continue; }
                self.left -= 1;
                let i = 2 * (self.read - 1);
                return Some([self.pcm[i], self.pcm[i + 1]]);
            }
            let Some(packet) = self.clip.packets.get(self.next) else { self.left = 0; continue };
            self.next += 1;
            self.read = 0;
            self.have = self.decoder.decode(packet, LONGEST, &mut self.pcm).map(|n| n.min(LONGEST)).unwrap_or_else(|_| {
                // a packet the decoder would not take is silence of its length
                self.pcm.fill(0.0);
                let _ = self.decoder.reset_state();
                sound::samples(packet).map_or(0, |n| n as usize / STEP as usize).min(LONGEST)
            });
        }
    }
}

#[derive(Default)]
pub struct Sounds {
    files: BTreeMap<String, BTreeMap<String, PathBuf>>,
    clips: BTreeMap<(String, String), Arc<Clip>>,
    starts: BTreeMap<String, VecDeque<Instant>>,
    playing: Vec<Playing>,
    last: u32,
    ear: Option<Ear>,
    /// The sounds' clock: when the next packet is due.
    due: Option<Instant>,
}

fn key(path: &str) -> String { path.replace('\\', "/").trim_start_matches('/').to_ascii_lowercase() }

impl Sounds {
    /// Files that were downloaded and checked; how many sounds are new.
    pub fn take(&mut self, staged: Vec<Staged>) -> usize {
        let mut n = 0;
        for s in staged.into_iter().filter(|s| kind(&s.path) == Some(Kind::Sound)) {
            let k = key(&s.path);
            self.clips.remove(&(s.resource.clone(), k.clone()));
            self.files.entry(s.resource).or_default().insert(k, s.file);
            n += 1;
        }
        n
    }

    fn clip(&mut self, owner: &str, path: &str) -> Result<Arc<Clip>, String> {
        use std::io::Read;
        let k = (owner.to_owned(), key(path));
        if let Some(c) = self.clips.get(&k) { return Ok(c.clone()); }
        let file = self.files.get(owner).and_then(|f| f.get(&k.1)).ok_or("no such sound of this resource has downloaded")?;
        let mut bytes = Vec::new();
        std::fs::File::open(file).and_then(|f| f.take(Kind::Sound.max() + 1).read_to_end(&mut bytes)).map_err(|e| format!("not read: {e}"))?;
        let (s, packets) = sound::packets(&bytes).map_err(str::to_owned)?;
        let clip = Arc::new(Clip { pre_skip: u64::from(s.pre_skip) / STEP, samples: s.samples / STEP, packets });
        let held = |c: &BTreeMap<_, Arc<Clip>>| c.values().map(|c| c.bytes()).sum::<usize>();
        if held(&self.clips) + clip.bytes() > CLIPS_MOST {
            self.clips.retain(|_, c| Arc::strong_count(c) > 1);
            if held(&self.clips) + clip.bytes() > CLIPS_MOST { return Err("too many sounds are playing to read another".into()); }
        }
        self.clips.insert(k, clip.clone());
        Ok(clip)
    }

    pub fn play(&mut self, owner: &str, path: &str, o: Options) -> Result<u32, String> {
        if self.playing.len() >= MOST { return Err(format!("{MOST} sounds are playing already")); }
        let starts = self.starts.entry(owner.to_owned()).or_default();
        starts.retain(|t| t.elapsed() < RATE_TIME);
        if starts.len() >= RATE_MOST { return Err(format!("a resource starts at most {RATE_MOST} sounds in {} seconds", RATE_TIME.as_secs())); }
        starts.push_back(Instant::now());
        let clip = self.clip(owner, path)?;
        let decoder = OpusDecoder::new(RATE, 2).map_err(|_| "the sound could not be decoded".to_owned())?;
        self.last = self.last.wrapping_add(1).max(1);
        self.playing.push(Playing { id: self.last, owner: owner.to_owned(), gain: gains(self.ear, &o), o, decoder, next: 0, skip: clip.pre_skip, left: clip.samples, clip, pcm: vec![0.0; 2 * LONGEST], have: 0, read: 0 });
        Ok(self.last)
    }
    pub fn stop(&mut self, owner: &str, id: u32) -> bool {
        let n = self.playing.len();
        self.playing.retain(|p| p.id != id || p.owner != owner);
        n != self.playing.len()
    }
    pub fn playing(&self, owner: &str, id: u32) -> bool { self.playing.iter().any(|p| p.id == id && p.owner == owner) }
    /// A sound without a place stays one.
    pub fn place(&mut self, owner: &str, id: u32, at: [f32; 3]) -> bool {
        let Some(p) = self.playing.iter_mut().find(|p| p.id == id && p.owner == owner && p.o.at.is_some()) else { return false };
        p.o.at = Some(at);
        true
    }
    /// A resource stopped: its sounds stop. Its files stay: the server sends them once a visit, and it may start again.
    pub fn release(&mut self, owner: &str) {
        self.playing.retain(|p| p.owner != owner);
        self.clips.retain(|(o, _), _| o != owner);
        self.starts.remove(owner);
    }
    pub fn left(&mut self) { *self = Sounds { last: self.last, ..Default::default() }; }
    pub fn hear_from(&mut self, ear: Option<Ear>) { self.ear = ear; }

    /// The SPEAK packets to send now: one for each 10 ms while a sound plays. Voices go their own way.
    pub fn frames(&mut self, now: Instant) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        if self.playing.is_empty() { self.due = None; return out; }
        let end = now + FRAME_TIME * AHEAD;
        let mut due = self.due.filter(|d| *d + FRAME_TIME * 20 > now).unwrap_or(now);
        while due < end && !self.playing.is_empty() {
            let mut mix = [[0f32; 2]; FRAME];
            let ear = self.ear;
            self.playing.retain_mut(|p| {
                let to = gains(ear, &p.o);
                for m in &mut mix {
                    let Some(mut x) = p.sample() else { return false };
                    // a sound with a place comes from one point: its channels are one
                    if p.o.at.is_some() { x = [(x[0] + x[1]) * 0.5; 2]; }
                    for c in 0..2 {
                        p.gain[c] += (to[c] - p.gain[c]) * GLIDE;
                        m[c] += x[c] * p.gain[c];
                    }
                }
                true
            });
            let mut b = vec![b'S', b'X', b'B', b'1', crate::wire::T_SPEAK, WIDE, FRAME as u8, (FRAME >> 8) as u8];
            for x in mix.iter().flatten() { b.extend(((x.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()); }
            out.push(b);
            due += FRAME_TIME;
        }
        self.due = Some(due);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An Ogg Opus file of a 440 Hz tone, `secs` long.
    pub fn tone(secs: f32) -> Vec<u8> {
        use opus_pure::{Application, OpusEncoder};
        fn crc(b: &[u8]) -> u32 { b.iter().fold(0u32, |mut c, x| { c ^= u32::from(*x) << 24; for _ in 0..8 { c = if c >> 31 != 0 { c << 1 ^ 0x04c1_1db7 } else { c << 1 }; } c }) }
        fn page(out: &mut Vec<u8>, no: u32, flags: u8, at: u64, packet: &[u8]) {
            let mut p = b"OggS\0".to_vec();
            p.push(flags);
            p.extend(at.to_le_bytes()); p.extend(7u32.to_le_bytes()); p.extend(no.to_le_bytes()); p.extend([0; 4]);
            let n = packet.len() / 255 + 1;
            p.push(n as u8);
            p.extend(std::iter::repeat_n(255u8, n - 1)); p.push((packet.len() % 255) as u8);
            p.extend(packet);
            let c = crc(&p);
            p[22..26].copy_from_slice(&c.to_le_bytes());
            out.extend(p);
        }
        let mut out = Vec::new();
        let mut head = b"OpusHead\x01\x01".to_vec();
        head.extend(312u16.to_le_bytes()); head.extend(48000u32.to_le_bytes()); head.extend([0, 0, 0]);
        page(&mut out, 0, 2, 0, &head);
        let mut tags = b"OpusTags".to_vec();
        tags.extend(1u32.to_le_bytes()); tags.push(b'x'); tags.extend(0u32.to_le_bytes());
        page(&mut out, 1, 0, 0, &tags);
        let mut enc = OpusEncoder::new(48000, 1, Application::Audio).unwrap();
        let n = (secs * 50.0) as usize;
        for i in 0..n {
            let pcm: Vec<f32> = (0..960).map(|k| ((i * 960 + k) as f32 * 440.0 * std::f32::consts::TAU / 48000.0).sin() * 0.5).collect();
            let mut buf = vec![0u8; 1500];
            let len = enc.encode(&pcm, 960, &mut buf).unwrap();
            page(&mut out, i as u32 + 2, if i + 1 == n { 4 } else { 0 }, (i as u64 + 1) * 960, &buf[..len]);
        }
        out
    }

    fn with(name: &str, secs: f32) -> Sounds {
        let file = std::env::temp_dir().join(format!("sixm-sound-{}-{name}", std::process::id()));
        std::fs::write(&file, tone(secs)).unwrap();
        let mut s = Sounds::default();
        let st = |path: &str| Staged { file: file.clone(), resource: "r".into(), path: path.into(), hash: String::new() };
        assert_eq!(s.take(vec![st("a/Beep.opus"), st("x.ztd")]), 1);
        s
    }
    /// The loudest sample, left and right.
    fn both(f: &[u8]) -> [i32; 2] { std::array::from_fn(|c| f[8 + 2 * c..].chunks(4).map(|s| i32::from(i16::from_le_bytes([s[0], s[1]])).abs()).max().unwrap_or(0)) }
    fn loud(f: &[u8]) -> i32 { let [l, r] = both(f); assert!((l - r).abs() < 3, "{l} {r}"); l }
    /// Runs the clock from `t` for `ms`, a call each 7 ms: every frame that went out.
    fn run(s: &mut Sounds, t: &mut Instant, ms: u64) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        for _ in 0..ms / 7 { out.extend(s.frames(*t)); *t += Duration::from_millis(7); }
        out
    }

    #[test]
    fn a_sound_plays_in_real_time_and_ends() {
        let (mut s, mut t) = (with("one", 1.0), Instant::now());
        assert_eq!(s.play("r", "nope.opus", Options::default()).unwrap_err(), "no such sound of this resource has downloaded");
        assert!(s.play("other", "a/beep.opus", Options::default()).is_err());
        let id = s.play("r", "/a/beep.OPUS", Options::default()).unwrap();
        assert!(s.playing("r", id) && !s.playing("other", id) && !s.stop("other", id));
        let first = s.frames(t);
        assert_eq!(first.len(), AHEAD as usize);
        assert!(first.iter().all(|f| f.len() == 968 && f[4] == crate::wire::T_SPEAK && f[5] == WIDE && f[6] == 240 && f[7] == 0));
        let half = run(&mut s, &mut t, 490);
        assert!((47..=50).contains(&half.len()), "{}", half.len());
        assert!((12_000..20_000).contains(&loud(&half[5])), "{}", loud(&half[5]));
        run(&mut s, &mut t, 700);
        assert!(!s.playing("r", id));
        assert!(s.frames(t).is_empty());
    }

    #[test]
    fn a_place_a_loop_and_the_limits() {
        let (mut s, mut t) = (with("two", 0.2), Instant::now());
        s.hear_from(Some(Ear { at: [0.0; 3], heading: None }));
        let id = s.play("r", "a/beep.opus", Options { at: Some([15.0, 0.0, 0.0]), looped: true, ..Default::default() }).unwrap();
        let near = loud(&run(&mut s, &mut t, 700)[40]);
        assert!((2800..5200).contains(&near), "{near}"); // a quarter as loud at half the range
        assert!(s.playing("r", id) && s.place("r", id, [31.0, 0.0, 0.0]));
        assert!(loud(run(&mut s, &mut t, 700).last().unwrap()) < 20);
        let flat = s.play("r", "a/beep.opus", Options::default()).unwrap();
        assert!(!s.place("r", flat, [0.0; 3]) && s.stop("r", flat) && !s.stop("r", flat));
        for _ in 0..7 { s.play("r", "a/beep.opus", Options::default()).unwrap(); }
        assert_eq!(s.play("r", "a/beep.opus", Options::default()).unwrap_err(), "8 sounds are playing already");
        s.playing.clear();
        s.play("r", "a/beep.opus", Options::default()).unwrap();
        assert_eq!(s.play("r", "a/beep.opus", Options::default()).unwrap_err(), "a resource starts at most 10 sounds in 5 seconds");
        s.release("r");
        assert!(s.playing.is_empty() && s.play("r", "a/beep.opus", Options::default()).is_ok());
        s.left();
        assert!(s.play("r", "a/beep.opus", Options::default()).is_err());
    }

    #[test]
    fn left_and_right_follow_the_camera() {
        let (mut s, mut t) = (with("three", 0.2), Instant::now());
        let east = Options { at: Some([15.0, 0.0, 0.0]), looped: true, ..Default::default() };
        let mut hear = |s: &mut Sounds, heading| { s.hear_from(Some(Ear { at: [0.0; 3], heading })); both(run(s, &mut t, 700).last().unwrap()) };
        s.play("r", "a/beep.opus", east).unwrap();
        let [l, r] = hear(&mut s, Some(0.0)); // looking north: the east is right
        assert!(l < 30 && r > 4000, "{l} {r}");
        let [l, r] = hear(&mut s, Some(std::f32::consts::PI));
        assert!(r < 30 && l > 4000, "{l} {r}");
        for h in [Some(-std::f32::consts::FRAC_PI_2), None] { let [l, r] = hear(&mut s, h); assert!((l - r).abs() < 30 && l > 2800, "{l} {r}"); }
        let o = |at| Options { at: Some(at), ..Default::default() };
        let ear = Some(Ear { at: [0.0; 3], heading: Some(0.0) });
        let [l, r] = gains(ear, &o([0.3, 0.0, 0.0]));
        assert!(l > 0.85 && r > l, "{l} {r}");
        assert_eq!((gains(ear, &o([0.0, f32::NAN, 0.0])), gains(None, &o([0.0; 3])), gains(None, &Options::default())), ([0.0; 2], [0.0; 2], [1.0; 2]));
    }
}
