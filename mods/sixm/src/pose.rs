//! Other players' body poses: what their game draws, drawn on their puppet.
//!
//! Every animation (walking, a shot's flinch, a fall, a gesture) ends as pose
//! data: each bone's turn, place and size under its parent, or nothing. An
//! animation moves ~80 bones of a person's ~560. The title then works out the
//! rest (muscles, joints, every bone of the clothes) from those, in
//! title+0x48B3530, and builds the skeleton (title+0x4DA5740).
//!
//! We send the bones an animation moves, and write them into the puppet's
//! pose data before both steps, so its own game works out the muscles and
//! clothes for the pose it shows. The worked out ("driven") bones are never
//! sent or written: until build 172 they were, as turns without the places
//! and sizes that go with them, and bodies and shirts tore (2026-12-12).
//!
//! The addresses are one build's; nothing is touched unless the code there
//! is the code they were read from.
//!
//! Each pose names its rig: the sender's model, the skeleton's shared bone
//! count and a print of those bones' parents. A puppet takes it only when its
//! own model and skeleton are the same; otherwise it keeps the game's own
//! animation. (Protocol 11 poses had no rig identity and were turned off on
//! 2026-12-10; docs/animation/06-replication.md.) The world place stays the
//! movement stream's: only bones against the ped are written.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use larp_mod_api::{Guid, Mod};
use larp_net::{Client, View};

use crate::{pool, puppets};

#[path = "gesture_pose.rs"]
pub(crate) mod gesture_pose;

pub(crate) mod playback;
pub(crate) mod grapple;
const MAGIC: [u8; 4] = *b"SXR2";
const MAX_SHARED: usize = 4095;
type Local = ([f32; 4], [f32; 4]);
const HEADER: usize = 4 + 8 + 2 + 4;
/// No pose is sent with nobody this close (m).
const AUDIENCE_M: f32 = 300.0;
const EVERY_MS: u128 = 45;
/// A pose older than this is dropped: the puppet animates itself again.
const STALE_MS: u128 = 500;

const COMPOSE: usize = 0x4DA_5740;
/// The 19 bytes moved to the trampoline: eight pushes and `sub rsp, 128h`.
const ENTRY: [u8; 19] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0x28, 0x01, 0x00, 0x00];

/// A bone's transform: rotation (x, y, z, w), position, scale.
#[repr(C)]
#[derive(Clone, Copy)]
struct Bone {
    q: [f32; 4],
    t: [f32; 4],
    s: [f32; 4],
}

fn mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

fn conj(q: [f32; 4]) -> [f32; 4] {
    [-q[0], -q[1], -q[2], q[3]]
}

fn turn(q: [f32; 4], v: [f32; 4]) -> [f32; 4] {
    let r = mul(mul(q, [v[0], v[1], v[2], 0.0]), conj(q));
    [r[0], r[1], r[2], v[3]]
}

// Conjugation is an inverse only for a unit turn. Otherwise turning a
// displacement also multiplies its length by the squared norm.
fn unit(q: [f32; 4]) -> Option<[f32; 4]> {
    let n = q.iter().map(|x| x*x).sum::<f32>();
    (0.8..1.2).contains(&n).then(|| {
        let length = n.sqrt();
        q.map(|v| v / length)
    })
}

fn valid_joint((q, t): &Local) -> bool {
    unit(*q).is_some() && t[..3].iter().all(|v| v.is_finite())
}

/// `child` against `parent`: (rotation, place).
fn local(parent: &Bone, child: &Bone) -> ([f32; 4], [f32; 4]) {
    let Some(back) = unit(parent.q).map(conj) else { return ([0.; 4], [0.; 4]) };
    let d = [child.t[0] - parent.t[0], child.t[1] - parent.t[1], child.t[2] - parent.t[2], child.t[3]];
    (mul(back, child.q), turn(back, d))
}

/// The largest part left out (it follows from the other three), 15 bits
/// each for them.
fn pack_quat(q: [f32; 4]) -> [u8; 6] {
    let big = (0..4).max_by(|&a, &b| q[a].abs().total_cmp(&q[b].abs())).unwrap_or(3);
    let sign = if q[big] < 0.0 { -1.0 } else { 1.0 };
    let mut bits = big as u64;
    for (k, i) in (0..4).filter(|&i| i != big).enumerate() {
        let v = (q[i] * sign * std::f32::consts::SQRT_2).clamp(-1.0, 1.0);
        bits |= (((v + 1.0) * 16383.0).round() as u64) << (2 + 15 * k);
    }
    let b = bits.to_le_bytes();
    [b[0], b[1], b[2], b[3], b[4], b[5]]
}

fn unpack_quat(p: &[u8]) -> [f32; 4] {
    let mut b = [0u8; 8];
    b[..6].copy_from_slice(&p[..6]);
    let bits = u64::from_le_bytes(b);
    let big = (bits & 3) as usize;
    let mut q = [0.0f32; 4];
    let mut sum = 0.0;
    for (k, i) in (0..4).filter(|&i| i != big).enumerate() {
        let v = (((bits >> (2 + 15 * k)) & 0x7FFF) as f32 / 16383.0 - 1.0) / std::f32::consts::SQRT_2;
        q[i] = v;
        sum += v * v;
    }
    q[big] = (1.0 - sum).max(0.0).sqrt();
    q
}

struct Pose {
    q: Vec<Option<[f32; 4]>>,
    t: Vec<(usize, [f32; 3])>,
    /// Per bone, how many poses ago its turn was sent (0: in this one); see
    /// [`HOLD_POSES`]. Held turns also keep their original receipt time. Empty: every bone with a turn is fresh.
    age: Vec<(u8, Option<Instant>)>,
}

/// Poses a held bone turn lasts. Builds 159 to 172 sent some bones in turns,
/// each every few poses.
const HOLD_POSES: u8 = 12;

// On mismatch do nothing: driving an empty slice would clear tasks.
fn player_clips<T>(npc: bool, compatible: bool, clips: &[T]) -> Option<&[T]> {
    (!npc && compatible).then_some(clips)
}

impl Pose {
    /// This pose with the bones it lacks taken from `before`, where those
    /// were sent recently enough.
    fn held_over(mut self, before: &Pose, previous: Instant, at: Instant) -> Pose {
        if before.q.len() != self.q.len() {
            return self;
        }
        self.age = self.q.iter().map(|q| if q.is_some() { (0, None) } else { (u8::MAX, None) }).collect();
        for i in 0..self.q.len() {
            if self.q[i].is_some() { continue }
            let (was, first) = before.age.get(i).copied().unwrap_or_default();
            let first = first.unwrap_or(previous);
            if at.saturating_duration_since(first).as_millis() > STALE_MS { continue }
            if let Some(q) = before.q[i] && was < HOLD_POSES {
                self.q[i] = Some(q);
                self.age[i] = (was + 1, Some(first));
            }
        }
        self
    }
}

impl Pose {
    fn fresh_turn(&self, i: usize, progress: f32) -> bool {
        progress > 0.0 && self.age.get(i).is_none_or(|(age, _)| *age == 0)
    }

    fn expired(&self, i: usize, now: Instant) -> bool {
        self.age.get(i).and_then(|a| a.1)
            .is_some_and(|first| now.saturating_duration_since(first).as_millis() > STALE_MS)
    }

    fn rotation(&self, from: &Pose, i: usize, t: f32, now: Instant) -> Option<[f32; 4]> {
        if self.expired(i, now) { return None }
        if from.expired(i, now) { return self.q[i] }
        self.q[i].map(|b| from.q[i].map_or(b, |a| blend_rotation(a, b, t)))
    }

    fn position(&self, from: &Pose, i: usize, t: f32) -> Option<[f32; 3]> {
        let b = self.t.iter().find(|v| v.0 == i)?.1;
        Some(from.t.iter().find(|v| v.0 == i).map_or(b, |(_, a)| {
            std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t)
        }))
    }
}

// A tag can occur accidentally on an older packet. Run the same full
// check as before; keep its result for new targets instead of unpacking twice.
fn clip_pose(body: &[u8], shared: usize) -> Option<(Pose, Vec<crate::anim::Clip>)> {
    let (bones, clips) = crate::anim::decode(body)?;
    Some((unpack(bones, shared)?, clips))
}

fn unpack(b: &[u8], shared: usize) -> Option<Pose> {
    if !(1..=MAX_SHARED).contains(&shared) || HEADER + b.len() > larp_net::MAX_POSE { return None }
    let mask = b.get(..shared.div_ceil(8))?;
    if shared % 8 != 0 && mask.last()? >> (shared % 8) != 0 { return None }
    let mut cursor = mask.len();
    let mut q = vec![None; shared];
    for (i, slot) in q.iter_mut().enumerate() {
        if mask[i / 8] & (1 << (i % 8)) != 0 {
            let packed = b.get(cursor..cursor + 6)?;
            let q = unpack_quat(packed);
            // The omitted component was the largest. An older sender packed
            // without normalising, so a near-tie can come back with it a
            // little smaller: such a joint is dropped on its own, never the
            // whole pose and its clip drive. The four root joints are
            // required, so an impossible root still rejects the frame.
            if q.iter().any(|v| !v.is_finite()) { return None; }
            let largest = q[usize::from(packed[0] & 3)];
            let odd = q.iter().any(|v| v.abs() > largest + 0.01);
            if odd && i < 4 { return None; }
            *slot = if odd { None } else { Some(q) };
            cursor += 6;
        } else if i < 4 { return None }
    }
    let count = usize::from(*b.get(cursor)?);
    cursor += 1;
    if count > 6 || b.len() != cursor + 8 * count { return None }
    let mut t = Vec::with_capacity(count);
    for entry in b[cursor..].chunks_exact(8) {
        let i = usize::from(u16::from_le_bytes([entry[0], entry[1]]));
        if i >= shared || t.iter().any(|&(j, _)| j == i) { return None }
        t.push((i, std::array::from_fn(|k| f32::from(i16::from_le_bytes([entry[2+2*k], entry[3+2*k]])) * 0.001)));
    }
    if !(0..shared.min(2)).all(|i| t.iter().any(|v| v.0 == i)) { return None }
    Some(Pose { q, t, age: Vec::new() })
}

/// What a puppet's skeleton is to show: the pose before and the newest, to
/// move between.
#[derive(Clone)]
struct Target {
    weight: f32,
    // Paired samples can be selected well behind the latest packet.
    // Keep the display time separate from the source receipt.
    paired_at: Option<Instant>,
    ped: Guid,
    // Last actual local bone assignment and its source packet. Each
    // continuous actor/body/rig shares one cell, never acquired blocking.
    applied: Arc<std::sync::Mutex<Option<(Instant, Instant)>>>,
    /// A player's id, or a shared NPC's object id when `npc`.
    player: u32,
    npc: bool,
    rig: (u64, usize, u32),
    started: Instant,
    seq: u32,
    from: Arc<Pose>,
    to: Arc<Pose>,
    at: Instant,
    gap: f32,
    bones: Arc<Bones>,
}

fn blend_rotation(a: [f32;4], b: [f32;4], t: f32) -> [f32;4] {
    let side = if (0..4).map(|k| a[k] * b[k]).sum::<f32>() < 0.0 { -1.0 } else { 1.0 };
    let mix: [f32; 4] = std::array::from_fn(|k| a[k] * side * (1.0 - t) + b[k] * t);
    let n = mix.iter().map(|v| v*v).sum::<f32>().sqrt();
    if n > 0.001 { mix.map(|v| v/n) } else { b }
}

impl Target {
    fn progress(&self, now: Instant) -> f32 {
        (now.saturating_duration_since(self.started).as_secs_f32() / self.gap).clamp(0.0, 1.0)
    }

    // A newer packet can arrive before our last transition is finished. Start
    // from what the renderer was actually showing, not the old packet endpoint.
    fn displayed(&self, now: Instant) -> Arc<Pose> {
        let t = self.progress(now);
        if t >= 1.0 { return self.to.clone(); }
        Arc::new(Pose {
            age: self.to.age.clone(),
            q: (0..self.to.q.len()).map(|i| self.to.rotation(&self.from, i, t, now)).collect(),
            t: self.to.t.iter().filter_map(|&(i, _)| Some((i, self.to.position(&self.from, i, t)?))).collect(),
        })
    }
}

static TARGETS: RwLock<Option<HashMap<usize, Target>>> = RwLock::new(None);
/// Set once and kept: threads in the hook go on through it.
static TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static HOOKED: AtomicBool = AtomicBool::new(false);
static APPLIED: AtomicUsize = AtomicUsize::new(0);

/// A skeleton's buffer, shared bone count and bone count.
///
/// # Safety
/// `skeleton` is a live one of the title's.
unsafe fn shape(skeleton: usize) -> Option<(usize, usize, usize)> {
    // SAFETY: by the caller's contract; the layout of title+0x4FB4F10.
    unsafe {
        let buffer = *(skeleton as *const usize);
        let shared = *((skeleton + 0x1D0) as *const u32) as usize;
        let n = *((skeleton + 0x1D8) as *const u32) as usize;
        (buffer != 0 && shared <= n && n < 4096).then_some((buffer, shared, n))
    }
}

/// Bone `i`'s parent (title+0x4DA5A50), -1 for none.
///
/// # Safety
/// As [`shape`], with `i` below its bone count.
unsafe fn parent(skeleton: usize, shared: usize, i: usize) -> Option<usize> {
    // SAFETY: by the caller's contract.
    let p = unsafe {
        if i < shared {
            let table = *((*((skeleton + 0x18) as *const usize) + 0x40) as *const *const i16);
            *table.add(i)
        } else {
            *(*((skeleton + 0x198) as *const *const i16)).add(i - shared)
        }
    };
    usize::try_from(p).ok().filter(|&p| p < i)
}

/// A print of a skeleton's shared bones' parents (FNV-1a), with their count.
///
/// # Safety
/// As [`shape`].
unsafe fn rig_print(skeleton: usize, shared: usize) -> u32 {
    let mut h: u32 = 0x811C_9DC5;
    let mut eat = |b: u8| { h ^= u32::from(b); h = h.wrapping_mul(0x0100_0193); };
    for b in (shared as u32).to_le_bytes() { eat(b); }
    for i in 0..shared {
        // SAFETY: by the caller's contract, `i` below the bone count.
        let p = unsafe { parent(skeleton, shared, i) }.map_or(u16::MAX, |p| p as u16);
        for b in p.to_le_bytes() { eat(b); }
    }
    h
}

/// How many bones the body has that everybody with its model has too.
pub(crate) fn bone_count(ped: Guid) -> Option<usize> { rig_of(ped).map(|(shared, _)| shared) }

/// A skeleton's rig: shared bone count and print.
fn rig_of(ped: Guid) -> Option<(usize, u32)> {
    pool::with_skeleton(ped, |skeleton| {
        // SAFETY: a live ped's skeleton, under the native lock.
        unsafe {
            let (_, shared, _) = shape(skeleton)?;
            Some((shared, rig_print(skeleton, shared)))
        }
    })?
}

/// A pose on the wire: the header and the bones.
fn wire(model: u64, shared: usize, print: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER + body.len());
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&model.to_le_bytes());
    out.extend_from_slice(&(shared as u16).to_le_bytes());
    out.extend_from_slice(&print.to_le_bytes());
    out.extend_from_slice(body);
    out
}

/// `(model, shared, print, bones)` of a pose on the wire.
fn unwire(b: &[u8]) -> Option<(u64, usize, u32, &[u8])> {
    if b.len() < HEADER || b.len() > larp_net::MAX_POSE || b[..4] != MAGIC {
        return None;
    }
    let model = u64::from_le_bytes(b[4..12].try_into().ok()?);
    let shared = usize::from(u16::from_le_bytes(b[12..14].try_into().ok()?));
    let print = u32::from_le_bytes(b[14..18].try_into().ok()?);
    Some((model, shared, print, &b[HEADER..]))
}

/// Whether a pose of rig `(model, shared, print)` may go on `ped`.
fn same_rig(m: &Mod, ped: Guid, model: u64, shared: usize, print: u32) -> bool {
    crate::world::model_of(m, ped) == Some(model) && rig_of(ped) == Some((shared, print))
}

/// What is known of a rig's shared bones from the title's own steps.
struct Bones {
    /// Worked out by the title (see [`DRIVERS`]), whatever is worn.
    driven: Vec<AtomicBool>,
    /// Moved by an animation at some time, and not driven.
    animated: Vec<AtomicBool>,
    /// How many of the title's steps were looked at.
    seen: AtomicUsize,
}

/// Steps looked at before a rig's bones count as known: a body has about six
/// of them a frame, each for other bones.
const STEPS_TO_KNOW: usize = 60;

impl Bones {
    fn new(shared: usize) -> Self {
        let none = || (0..shared).map(|_| AtomicBool::new(false)).collect();
        Bones { driven: none(), animated: none(), seen: AtomicUsize::new(0) }
    }

    fn driven(&self, i: usize) -> bool {
        self.driven.get(i).is_some_and(|d| d.load(Ordering::Relaxed))
    }

    fn animated(&self, i: usize) -> bool {
        !self.driven(i) && self.animated.get(i).is_some_and(|d| d.load(Ordering::Relaxed))
    }

    fn writable(&self, i: usize, npc: bool) -> bool {
        // Writing an unknown slot before learned() reads it would count our
        // own write as proof that an animation owns that bone.
        if npc || i < 4 { !self.driven(i) } else { self.animated(i) }
    }

    /// Whether enough was seen to tell a driven bone.
    fn known(&self) -> bool {
        self.seen.load(Ordering::Relaxed) >= STEPS_TO_KNOW
    }

    /// The bones worth sending: an animation's, or all while unknown.
    fn worth_sending(&self) -> Vec<bool> {
        let known = self.known();
        (0..self.driven.len()).map(|i| !known || self.animated(i)).collect()
    }
}

/// Per rig print.
static BONES: RwLock<Option<HashMap<u32, Arc<Bones>>>> = RwLock::new(None);
/// The skeletons we send poses of, whose bones are learned from the title.
static LEARNING: RwLock<Option<HashMap<usize, Arc<Bones>>>> = RwLock::new(None);

fn bones_of(print: u32, shared: usize) -> Arc<Bones> {
    if let Some(b) = BONES.read().ok().and_then(|b| b.as_ref()?.get(&print).cloned()) {
        return b;
    }
    let Ok(mut all) = BONES.write() else { return Arc::new(Bones::new(shared)) };
    all.get_or_insert_default().entry(print).or_insert_with(|| Arc::new(Bones::new(shared))).clone()
}

/// A bone's places in the pose data: turn and place, `None` for one the
/// data has no room for (the top bit: all of those share one spot).
///
/// # Safety
/// `map` is the pose data's, and `i` below the skeleton's bone count.
unsafe fn slots(frame: usize, map: usize, i: usize) -> (Option<*mut [f32; 4]>, Option<*mut [f32; 4]>) {
    // SAFETY: by the caller's contract; the layout of title+0x4DA5A80.
    let (t, q) = unsafe {
        let m = (map + 12 * i) as *const u16;
        (*m, *m.add(1))
    };
    let slot = |v: u16| (v & 0x8000 == 0).then(|| (frame + 4 * usize::from(v)) as *mut [f32; 4]);
    (slot(q), slot(t))
}

/// Whether pose data holds a value here (all ones: none).
fn is_set(v: [u32; 4]) -> bool {
    v[0] != u32::MAX
}

fn player_offset(i: usize, game: [f32; 4], remote: [f32; 3]) -> bool {
    if i < 2 {
        return remote.iter().map(|v| v*v).sum::<f32>() <= 1.6 * 1.6;
    }
    // The local rig supplies the proportions. Allow small translations
    // (up to 15% or the movement threshold), never replace a rest slot.
    let len2 = game[..3].iter().map(|x| x*x).sum::<f32>();
    let delta2 = (0..3).map(|k| (remote[k] - game[k]).powi(2)).sum::<f32>();
    len2.is_finite() && delta2 <= (0.15 * 0.15 * len2).max(SHIFTED * SHIFTED)
}

/// Writes `target`'s pose into the pose data of its skeleton.
///
/// # Safety
/// `frame` and `map` are the pose data `skeleton` is being built from on
/// this thread.
unsafe fn write(skeleton: usize, frame: usize, map: usize, target: &Target) {
    // SAFETY: by the caller's contract.
    unsafe {
        let Some((_, shared, _)) = shape(skeleton) else { return };
        // A driven bone written before it is known as one would never be.
        if shared != target.rig.1 || !target.bones.known() {
            return;
        }
        let now = Instant::now();
        let t = target.progress(now);
        let weight = target.weight;
        if weight <= 0.0 { return }
        let mut assigned = false;
        for i in 0..shared {
            if !target.bones.writable(i, target.npc) { continue }
            let Some(q) = target.to.rotation(&target.from, i, t, now) else { continue };
            if let Some(slot) = slots(frame, map, i).0 {
                let q = if weight < 1. {
                    let game = slot.read_unaligned();
                    let norm = game.iter().map(|x| x*x).sum::<f32>();
                    if !(0.8..1.2).contains(&norm) { continue }
                    blend_rotation(game,q,weight)
                } else {q};
                slot.write_unaligned(q);
                assigned |= target.to.fresh_turn(i, t);
            }
        }
        for &(i, _) in &target.to.t {
            if !target.bones.writable(i, target.npc) { continue }
            if let (Some(v), Some(slot)) = (target.to.position(&target.from, i, t), slots(frame, map, i).1) {
                let game = slot.read_unaligned();
                if !target.npc && !player_offset(i, game, v) { continue }
                let v: [f32;3] = if weight < 1. {
                    if !game[..3].iter().all(|x|x.is_finite()) { continue }
                    std::array::from_fn(|k|game[k]+(v[k]-game[k])*weight)
                } else {v};
                slot.write_unaligned([v[0], v[1], v[2], 0.0]);
                assigned |= t > 0.0;
            }
        }
        if assigned && let Ok(mut last) = target.applied.try_lock()
            && last.is_none_or(|(_, source)| source <= target.at)
        {
            *last = Some((now, target.at));
        }
    }
}

fn target_of(skeleton: usize) -> Option<Target> {
    TARGETS.read().ok().and_then(|t| t.as_ref()?.get(&skeleton).cloned()).filter(|t| t.at.elapsed().as_millis() <= STALE_MS)
}

type Compose = extern "system" fn(usize, usize, usize, usize) -> usize;

extern "system" fn hooked(skeleton: usize, b: usize, c: usize, d: usize) -> usize {
    // SAFETY: set before the entry was patched; runs the moved bytes and
    // goes on in the title.
    let compose: Compose = unsafe { std::mem::transmute(TRAMPOLINE.load(Ordering::Acquire)) };
    if let Some(target) = target_of(skeleton) {
        // Again after the driven bones: a body far off has that step skipped.
        // SAFETY: the pose data the title is about to build it from.
        unsafe { write(skeleton, b, c, &target) };
        APPLIED.fetch_add(1, Ordering::Relaxed);
    }
    // SAFETY: same live skeleton and frame as write above.
    unsafe { gesture_pose::apply(skeleton, b, c, true) };
    compose(skeleton, b, c, d)
}

fn jump(to: usize) -> [u8; 14] {
    let mut j = [0xFF, 0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    j[6..].copy_from_slice(&to.to_le_bytes());
    j
}

/// Moves a function's first 19 bytes to a trampoline and jumps to `to`.
fn detour(rva: usize, entry: &[u8; 19], to: usize, trampoline: &AtomicUsize) -> bool {
    let Some(base) = pool::title() else { return false };
    let at = base + rva;
    // SAFETY: the title's code, compared before it is moved.
    unsafe {
        if std::slice::from_raw_parts(at as *const u8, 19) != entry {
            return false;
        }
        let t = pool::VirtualAlloc(std::ptr::null(), 64, 0x3000, 0x40);
        if t.is_null() {
            return false;
        }
        std::ptr::copy_nonoverlapping(entry.as_ptr(), t, 19);
        std::ptr::copy_nonoverlapping(jump(at + 19).as_ptr(), t.add(19), 14);
        trampoline.store(t as usize, Ordering::Release);
    }
    let mut patch = [0x90u8; 19];
    patch[..14].copy_from_slice(&jump(to));
    pool::patch(at, &patch);
    true
}

fn hook() -> bool {
    if HOOKED.load(Ordering::Acquire) {
        return true;
    }
    if !DRIVERS_HOOKED.load(Ordering::Acquire) {
        if !detour(DRIVERS, &DRIVERS_ENTRY, drivers as *const () as usize, &DRIVERS_TRAMPOLINE) {
            return false;
        }
        DRIVERS_HOOKED.store(true, Ordering::Release);
    }
    if !detour(COMPOSE, &ENTRY, hooked as *const () as usize, &TRAMPOLINE) {
        return false;
    }
    HOOKED.store(true, Ordering::Release);
    true
}

/// The job that works out the driven bones (muscles, joints, clothes) from
/// the ones an animation moves: `(job)`, before the limbs are put on the
/// ground and the compose. job +28h is the pose data, *(*(+40h) + 40h) the
/// skeleton, *(*(+48h)) + 20h each bone's places in the data.
const DRIVERS: usize = 0x48B_3530;
const DRIVERS_ENTRY: [u8; 19] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0xC8, 0x00, 0x00, 0x00];
static DRIVERS_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static DRIVERS_HOOKED: AtomicBool = AtomicBool::new(false);

extern "system" fn drivers(job: usize) -> usize {
    // SAFETY: set before the entry was patched.
    let run: extern "system" fn(usize) -> usize = unsafe { std::mem::transmute(DRIVERS_TRAMPOLINE.load(Ordering::Acquire)) };
    // SAFETY: a job the title is running: its fields as title+0x48B3530 reads them.
    let parts = unsafe {
        let word = |at: usize| *(at as *const usize);
        let (frame, creature, map) = (word(job + 0x28), word(job + 0x40), word(job + 0x48));
        if frame == 0 || creature == 0 || map == 0 || word(map) == 0 { None } else { Some((word(creature + 0x40), frame, word(map) + 0x20)) }
    };
    let Some((skeleton, frame, map)) = parts.filter(|p| p.0 != 0) else { return run(job) };
    if let Some(target) = target_of(skeleton) {
        // SAFETY: the job's own data.
        unsafe {
            write(skeleton, frame, map, &target);
            gesture_pose::apply(skeleton, frame, map, false);
        }
        DRIVEN.fetch_add(1, Ordering::Relaxed);
        return learned(skeleton, frame, map, &target.bones, || run(job));
    }
    let learning = LEARNING.read().ok().and_then(|l| l.as_ref()?.get(&skeleton).cloned());
    match learning {
        Some(bones) => {
            // SAFETY: this is the same live driver job passed to learned.
            unsafe { gesture_pose::apply(skeleton, frame, map, false) };
            learned(skeleton, frame, map, &bones, || run(job))
        }
        None => run(job),
    }
}

static DRIVEN: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static TURNS: std::cell::RefCell<Vec<[u32; 4]>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Runs the title's step and notes the bones it worked out.
fn learned(skeleton: usize, frame: usize, map: usize, bones: &Bones, run: impl FnOnce() -> usize) -> usize {
    // SAFETY: the running job's own skeleton.
    let Some((_, shared, _)) = (unsafe { shape(skeleton) }).filter(|s| s.1 == bones.driven.len()) else { return run() };
    // SAFETY: the running job's own pose data, its bones below `shared`.
    let read = |i: usize| unsafe { slots(frame, map, i).0.map(|p| p.cast::<[u32; 4]>().read_unaligned()) };
    // Taken out, not borrowed, over the title's code.
    let mut turns = TURNS.take();
    turns.clear();
    turns.extend((0..shared).map(|i| read(i).unwrap_or([u32::MAX; 4])));
    let result = run();
    for (i, before) in turns.iter().enumerate() {
        let Some(now) = read(i) else { continue };
        if !is_set(now) { continue }
        let which = if is_set(*before) { &bones.animated } else { &bones.driven };
        which[i].store(true, Ordering::Relaxed);
    }
    bones.seen.fetch_add(1, Ordering::Relaxed);
    TURNS.set(turns);
    result
}

/// Before the mod unloads: the title's entries as they were, and time for
/// the threads in ours to leave.
pub fn unhook() {
    gesture_pose::clear();
    if let Ok(mut s) = SENDS.lock() { s.clear(); }
    if let Ok(mut t) = TARGETS.write() {
        *t = None;
    }
    if let Ok(mut l) = LEARNING.write() {
        *l = None;
    }
    let Some(base) = pool::title() else { return };
    let composing = HOOKED.swap(false, Ordering::AcqRel);
    if composing {
        pool::patch(base + COMPOSE, &ENTRY);
    }
    let driving = DRIVERS_HOOKED.swap(false, Ordering::AcqRel);
    if driving {
        pool::patch(base + DRIVERS, &DRIVERS_ENTRY);
    }
    if composing || driving {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// Pose sharing turned off (`mod sixm poses off`), to tell its faults apart.
static OFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_on(on: bool) -> String {
    OFF.store(!on, Ordering::Release);
    if !on {
        unhook();
    }
    format!("pose sharing {}", if on { "on" } else { "off" })
}

/// Our ped's pose, as it is sent.
/// One sample of a rig: its print, each shared bone's place under its
/// parent, the parents, and each bone's reach (how far its rotation moves
/// what hangs from it: the furthest bone below it, metres).
type Sample = (u32, Vec<Local>, Vec<Option<usize>>, Vec<f32>);

fn sample(me: Guid) -> Option<Sample> {
    pool::with_skeleton(me, |skeleton| {
        // SAFETY: a live ped's skeleton, under the native lock.
        unsafe {
            let (buffer, shared, n) = shape(skeleton)?;
            if shared == 0 { return None }
            let bones = std::slice::from_raw_parts((buffer + 48 * (n + 1)) as *const Bone, n);
            let parents: Vec<Option<usize>> = (0..shared).map(|i| parent(skeleton, shared, i)).collect();
            let locals: Vec<_> = (0..shared).map(|i| match parents[i] {
                Some(p) => local(&bones[p], &bones[i]),
                None => (bones[i].q, bones[i].t),
            }).collect();
            // These four turns are mandatory on the wire. An unset
            // quaternion would otherwise decode as a valid rotation.
            if !locals.iter().take(4).all(valid_joint) { return None }
            let mut reach = vec![0f32; shared];
            for i in 0..shared {
                let mut a = parents[i];
                let mut hops = 0;
                while let Some(p) = a.filter(|_| hops < 64) {
                    let d = (0..3).map(|k| (bones[i].t[k] - bones[p].t[k]).powi(2)).sum::<f32>().sqrt();
                    if d.is_finite() { reach[p] = reach[p].max(d) }
                    a = parents[p];
                    hops += 1;
                }
            }
            Some((rig_print(skeleton, shared), locals, parents, reach))
        }
    })?
}

/// Every bone's place as drawn, against the first one's place and turn.
fn built(ped: Guid) -> Option<Vec<[f32; 4]>> {
    pool::with_skeleton(ped, |skeleton| {
        // SAFETY: a live ped's skeleton, under the native lock.
        unsafe {
            let (buffer, _, n) = shape(skeleton)?;
            let bones = std::slice::from_raw_parts((buffer + 48 * (n + 1)) as *const Bone, n);
            let root = bones.first()?;
            Some(bones.iter().map(|b| local(root, b).1).collect())
        }
    })?
}

/// A bone shifted this much (metres) between samples has its place sent.
const SHIFTED: f32 = 0.005;

/// What our rig's bones have done, to choose those sent.
///
/// A bone that has moved stays sent, still or not: chosen by recent motion
/// alone, an arm held up to aim stopped moving, dropped out and showed the
/// puppet's own arm. Over the size cap, bones that move more of the body
/// go first (thigh before toe, spine before face): ranked by bone count
/// instead, the face's hundreds of bones beat the legs and a puppet knelt
/// while its player stood (2026-12-12).
#[derive(Default)]
struct Motion {
    previous: Vec<Local>,
    rotation: Vec<f32>,
    translation: Vec<f32>,
    shifted: Vec<bool>,
    /// How far each bone's turn moves the body (see `Sample`).
    reach: Vec<f32>,
}

impl Motion {
    fn observe(&mut self, locals: Vec<Local>, reach: &[f32]) {
        if self.previous.len() != locals.len() {
            let n = locals.len();
            self.rotation = vec![0.; n];
            self.translation = vec![0.; n];
            self.shifted = vec![false; n];
        } else {
            for (i, ((a, p), (b, q))) in self.previous.iter().zip(&locals).enumerate() {
                let dot = (0..4).map(|k| a[k] * b[k]).sum::<f32>();
                let norm = (a.iter().map(|v| v*v).sum::<f32>() * b.iter().map(|v| v*v).sum::<f32>()).sqrt();
                let angle = if norm > 0. { 2. * (dot.abs()/norm).min(1.).acos() } else { 0. };
                let dist = (0..3).map(|k| (p[k]-q[k]).powi(2)).sum::<f32>().sqrt();
                self.rotation[i] = (self.rotation[i] * 0.9).max(angle);
                self.translation[i] = (self.translation[i] * 0.9).max(dist);
                self.shifted[i] |= dist > SHIFTED;
            }
        }
        // The rig's reach, kept at its largest: a curled limb is as long.
        self.reach.resize(locals.len(), 0.);
        for (r, &now) in self.reach.iter_mut().zip(reach) { *r = r.max(now) }
        self.previous = locals;
    }
}

/// The bones to send: the first `roots` always, then those in play, at
/// most `cap`, the furthest reaching first and the most moving among equals.
fn select(in_play: &[bool], reach: &[f32], recent: &[f32], roots: usize, cap: usize) -> Vec<usize> {
    let roots = roots.min(in_play.len());
    let mut chosen: Vec<_> = (roots..in_play.len()).filter(|&i| in_play[i]).collect();
    // The packet fits the entire selection: ranking cannot change the set.
    // Both ranges are already sorted and disjoint.
    if chosen.len() <= cap.saturating_sub(roots) {
        chosen.extend(0..roots);
        chosen.rotate_right(roots);
        return chosen;
    }
    chosen.sort_unstable_by(|&a, &b| reach[b].total_cmp(&reach[a]).then(recent[b].total_cmp(&recent[a])).then(a.cmp(&b)));
    chosen.truncate(cap.saturating_sub(roots));
    chosen.extend(0..roots);
    chosen.sort_unstable();
    chosen
}

/// A pose of at most `most` bytes (`larp_net::MAX_POSE` for a player), of
/// the bones `worth` sending: about 80 of a person's 560, so a player's are
/// all in every pose. The same bones each time, moved or not: the puppet's
/// own animation bends what ours holds still (a knee held straight here
/// knelt there).
fn encode(model: u64, print: u32, m: &Motion, worth: &[bool], most: usize) -> Vec<u8> {
    let shared = m.previous.len();
    let worth = |i: usize| worth.get(i).copied().unwrap_or(true) && valid_joint(&m.previous[i]);
    let shifted: Vec<bool> = m.shifted.iter().enumerate().map(|(i, &s)| s && worth(i)).collect();
    let placed = select(&shifted, &m.reach, &m.translation, 2, 6);
    let mask = shared.div_ceil(8);
    let budget = most.min(larp_net::MAX_POSE).saturating_sub(HEADER + mask + 1 + 8 * placed.len());
    let in_play: Vec<bool> = (0..shared).map(worth).collect();
    let turns = select(&in_play, &m.reach, &m.rotation, 4, budget / 6);
    let mut body = vec![0u8; mask];
    for i in turns {
        body[i / 8] |= 1 << (i % 8);
        body.extend_from_slice(&pack_quat(unit(m.previous[i].0).unwrap_or(m.previous[i].0)));
    }
    body.push(placed.len() as u8);
    for i in placed {
        body.extend_from_slice(&(i as u16).to_le_bytes());
        for &v in &m.previous[i].1[..3] {
            body.extend_from_slice(&((v * 1000.).round() as i16).to_le_bytes());
        }
    }
    wire(model, shared, print, &body)
}

#[derive(Default)]
struct Sending {
    grapple: grapple::Sending,
    /// The last pose sent, its clock not yet stamped in, for a move that
    /// holds us ([`while_held`]).
    kept: Option<(Kept, Instant)>,
    last: Option<Instant>,
    seq: u32,
    rigs: HashMap<u32, Motion>,
    bytes: Option<usize>,
}

/// A pose as sent: its bones before the clock is stamped in, and its clips,
/// with the ped it was read from and the connection it went out on.
#[derive(Clone, Default)]
struct Kept {
    bones: Vec<u8>,
    clips: Vec<u8>,
    me: Guid,
    connection: u32,
}

/// How soon before a move began its kept pose must have been read to stand
/// for the departure: within the gap after which a copy stops trusting one.
const KEPT_BEFORE: Duration = Duration::from_millis(STALE_MS as u64);

static SENDING: std::sync::LazyLock<std::sync::Mutex<Sending>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(Sending::default()));

/// A shared NPC's pose: smaller and less often than a player's, and only for
/// those near another player. Ten near NPCs cost ~40 KB/s of upload.
const NPC_POSE_BYTES: usize = 400;
const NPC_EVERY_MS: u128 = 100;
const NPC_AUDIENCE_M: f32 = 60.0;
/// The most NPC poses in one round (the nearest to someone first).
const NPC_PER_ROUND: usize = 10;

#[derive(Default)]
struct NpcSending {
    last: Option<Instant>,
    /// Per NPC object: its rig's print, motion and last number sent.
    rigs: HashMap<u32, (u32, Motion, u32)>,
    sent: u64,
    /// NPCs passed over: no model, no skeleton sample.
    no_model: u64,
    no_sample: u64,
    /// NPCs not animated here (an empty pose buffer: out of view or of
    /// detail), passed over until then: each look walks the ped pool.
    resting: HashMap<u32, Instant>,
    /// The last refused sample's skeleton: None (no skeleton), or its shape.
    last_refusal: Option<String>,
    /// Last round: NPCs we run, near another player, and why none went.
    last_round: (usize, usize, &'static str),
}

static NPC_SENDING: std::sync::LazyLock<std::sync::Mutex<NpcSending>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(NpcSending::default()));

/// The poses of the NPCs we run that another player is near enough to see,
/// for their clones there (`larp_net` object poses: the server passes on
/// only the owner's, to those near the NPC).
fn send_npcs(m: &Mod, client: &Client, view: &View, learning: &mut HashMap<usize, Arc<Bones>>) {
    let mut s = NPC_SENDING.lock().unwrap_or_else(|e| e.into_inner());
    if s.last.is_some_and(|at| at.elapsed().as_millis() < NPC_EVERY_MS) {
        return;
    }
    s.last = Some(Instant::now());
    let others: Vec<[f32; 3]> = view.states.iter()
        .filter(|(id, (_, at))| Some(**id) != view.id && at.elapsed().as_secs() < 3)
        .map(|(_, (st, _))| st.pos).collect();
    let running = crate::npcs::running();
    s.rigs.retain(|id, _| running.iter().any(|(r, _)| r == id));
    s.last_round = (running.len(), 0, "no other player");
    if others.is_empty() {
        return;
    }
    let mut near: Vec<(f32, u32, Guid)> = running.into_iter().filter_map(|(id, g)| {
        let c = larp_mod_api::game::coords(m, g)?;
        let d = others.iter().map(|p| (p[0] - c.x).hypot(p[1] - c.y)).fold(f32::INFINITY, f32::min);
        (d < NPC_AUDIENCE_M).then_some((d, id, g))
    }).collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    s.last_round = (s.last_round.0, near.len(), "");
    let now = Instant::now();
    s.resting.retain(|_, until| *until > now);
    let near: Vec<_> = near.into_iter().filter(|(_, id, _)| !s.resting.contains_key(id)).collect();
    for (_, id, g) in near.into_iter().take(NPC_PER_ROUND) {
        let Some(model) = crate::world::model_of(m, g) else { s.no_model += 1; continue };
        let Some((print, locals, _, reach)) = sample(g) else {
            s.no_sample += 1;
            // SAFETY: a live ped's skeleton, under the native lock.
            let why = pool::with_skeleton(g, |sk| unsafe { shape(sk) }.map(|(b, sh, n)| (b != 0, sh, n)));
            s.last_refusal = Some(format!("{why:?}"));
            s.resting.insert(id, now + Duration::from_secs(1));
            continue
        };
        let entry = s.rigs.entry(id).or_insert_with(|| (print, Motion::default(), 0));
        if entry.0 != print {
            *entry = (print, Motion::default(), entry.2);
        }
        entry.1.observe(locals, &reach);
        let bones = bones_of(print, entry.1.previous.len());
        if let Some(skeleton) = pool::with_skeleton(g, |s| s) { learning.insert(skeleton, bones.clone()); }
        let mut packet = encode(model, print, &entry.1, &bones.worth_sending(), NPC_POSE_BYTES);
        playback::stamp(&mut packet,crate::net::sample_clock());
        entry.2 = crate::net::rising_seq(entry.2);
        client.send_object_pose(id, entry.2, packet);
        s.sent += 1;
    }
}

fn player_body(view: &View, id: u32, at: Instant) -> Option<Guid> {
    if view.states.get(&id).is_some_and(|(s, _)| s.flags & larp_net::flags::DEAD != 0) {
        return None;
    }
    puppets::pose_body(id, at)
}

/// Every tick while connected: our pose out, others' onto their puppets.
/// While a move holds us where we were and others are shown us there
/// ([`crate::tp::departure`]), the pose from before it goes out again at
/// the usual rate: the held body is frozen, so it is still the true one. Else
/// their copy, hearing nothing, stands up where we lie until the move ends.
pub(crate) fn while_held(client: &Client) {
    if OFF.load(Ordering::Acquire) || crate::combat::dead() { return; }
    let Some((began, me)) = crate::tp::departure() else { return };
    let mut s = SENDING.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    let Some(kept) = again(&s, now, began, me, crate::net::connection()) else { return };
    let mut packet = kept.bones;
    playback::stamp(&mut packet, crate::net::sample_clock());
    packet.extend_from_slice(&kept.clips);
    s.bytes = Some(packet.len());
    s.last = Some(now);
    s.seq = crate::net::rising_seq(s.seq);
    client.send_pose(s.seq, packet);
}

/// The kept pose, when one is due: the usual gap since the last send, and
/// only the pose of this departure: read from `me` on this `connection`, just
/// before the move `began` ([`KEPT_BEFORE`]). A pose from an earlier trip, a
/// body since replaced or an earlier connection is never sent as this one.
fn again(s: &Sending, now: Instant, began: Instant, me: Guid, connection: u32) -> Option<Kept> {
    if s.last.is_some_and(|at| now.saturating_duration_since(at).as_millis() < EVERY_MS) { return None; }
    let (kept, at) = s.kept.as_ref()?;
    let this_departure = *at <= began && began.saturating_duration_since(*at) <= KEPT_BEFORE;
    (this_departure && kept.me == me && kept.connection == connection).then(|| kept.clone())
}

pub fn tick(m: &Mod, me: Guid, client: &Client, view: &View) {
    crate::anim::tidy(m);
    if OFF.load(Ordering::Acquire) {
        if let Ok(mut s) = SENDS.lock() { s.clear(); }
        return;
    }
    let alive = !crate::combat::dead();
    if alive && view.mod_bits & larp_net::world::GRAPPLE != 0 {
        crate::combat::guard_grab(m, me);
    }
    let mut learning = LEARNING.read().ok().and_then(|l| l.clone()).unwrap_or_default();
    {
        let mut s = SENDING.lock().unwrap_or_else(|e| e.into_inner());
        let here = larp_mod_api::game::coords(m, me);
        let watched = here.is_some_and(|h| view.states.iter().any(|(id, (st, at))| Some(*id) != view.id
            && at.elapsed().as_secs() < 3 && (st.pos[0] - h.x).hypot(st.pos[1] - h.y) < AUDIENCE_M));
        let sampled=Instant::now();
        // Each client simulates the fall on death. Keep relaying nearby NPCs.
        if !alive {
            s.grapple = Default::default();
        } else if watched && s.last.is_none_or(|at| at.elapsed().as_millis() >= EVERY_MS)
            && let Some(model) = crate::world::model_of(m, me)
            && let Some((print, locals, _, reach)) = crate::low_fps::span("pose_sample", || sample(me))
        {
            let motion = s.rigs.entry(print).or_default();
            motion.observe(locals, &reach);
            // The clips we run go after the bones (crate::anim).
            let clips = crate::anim::own(me);
            let bones = bones_of(print, motion.previous.len());
            let mut packet = encode(model, print, motion, &bones.worth_sending(), larp_net::MAX_POSE - (16 * crate::anim::MOST + 3));
            if let Some(skeleton) = pool::with_skeleton(me, |s| s) { learning.insert(skeleton, bones); }
            let bones_only = packet.clone();
            playback::stamp(&mut packet, crate::net::sample_clock());
            let clip_bytes = if clips.is_empty() { Vec::new() } else { crate::anim::encode(&clips) };
            packet.extend_from_slice(&clip_bytes);
            s.kept = Some((Kept { bones: bones_only, clips: clip_bytes, me, connection: crate::net::connection() }, Instant::now()));
            s.bytes = Some(packet.len());
            s.last = Some(Instant::now());
            s.seq = crate::net::rising_seq(s.seq);
            let seq = s.seq;
            client.send_pose(seq, packet);
            s.grapple.send(m, me, client, view, seq);
            crate::combat::fall::pose_sent(client,me,seq,sampled);
        }
    }
    send_npcs(m, client, view, &mut learning);
    // Skeletons no longer sent drop out with the rest, now and then.
    if learning.len() > 64 { learning.clear() }
    let sending = !learning.is_empty();
    if let Ok(mut l) = LEARNING.write() { *l = Some(learning) }
    let old = TARGETS.read().ok().and_then(|t| t.clone()).unwrap_or_default();
    let mut new = HashMap::new();
    let mut usable = Vec::new();
    let players = view.poses.iter().map(|(id, p)| (*id, p, false));
    let npcs = view.object_poses.iter().map(|(id, p)| (*id, p, true));
    for (id, (seq, bytes, at), npc) in players.chain(npcs) {
        if at.elapsed().as_millis() > STALE_MS {
            continue;
        }
        let ped = if npc {
            puppets::clone_of(id)
        } else {
            view.players.contains_key(&id).then(|| player_body(view, id, *at)).flatten()
        };
        let Some(ped) = ped else { continue };
        let Some(skeleton) = pool::with_skeleton(ped, |s| s) else { continue };
        let now = Instant::now();
        let Some((model, shared, print, body)) = unwire(bytes) else { continue };
        // Clips after the bones (a sender since build 158): the puppet plays
        // them at the sender's time.
        let (decoded, clips) = match clip_pose(body, shared) {
            Some((pose, clips)) => (Some(pose), clips),
            None => (None, Vec::new()),
        };
        let rig = (model, shared, print);
        let compatible = same_rig(m, ped, model, shared, print);
        if !compatible { continue }
        let before = old.get(&skeleton).filter(|b| b.ped == ped && b.player == id && b.npc == npc && b.rig == rig && now.saturating_duration_since(b.at).as_millis() <= STALE_MS);
        if decoded.is_none() && unpack(body,shared).is_none() { continue }
        if !playback::allowed(npc,id,*at){continue}
        let before=before.filter(|b| playback::allowed(npc,id,b.at) && view.pose_windows.get(&(npc,id))
            .is_none_or(|q|q.iter().any(|p|p.2==b.at)));
        let mut target = if let Some((from,to,started,gap,source,weight))=playback::pair(view,npc,id,now,rig) {
            Target { paired_at: None, ped, applied: before.map(|b| b.applied.clone()).unwrap_or_default(), player:id,npc,rig,seq:*seq,from,to,at:source,started,gap,weight,bones:bones_of(print,shared) }
        } else {
            let before=before.filter(|b| playback::read(bytes).is_none() || b.at==*at);
            match before {
            Some(b) if b.seq == *seq => Target { weight: 1., ..b.clone() },
            _ => {
                let Some(to) = decoded.or_else(|| unpack(body, shared)) else { continue };
                let to = Arc::new(match before {
                    Some(b) => to.held_over(&b.to, b.at, *at),
                    None => to,
                });
                let from = before.map_or_else(|| to.clone(), |b| b.displayed(now));
                let gap = before.map_or(0.05, |b| at.saturating_duration_since(b.at).as_secs_f32().clamp(0.02, 0.15));
                Target { paired_at: None, weight: 1., ped, applied: before.map(|b| b.applied.clone()).unwrap_or_default(), player: id, npc, rig, seq: *seq, from, to, at: *at, started: now, gap, bones: bones_of(print, shared) }
            }
        }};
        // A faded sample must not restart its clip or claim a later swing.
        if target.weight <= 0. || !playback::allowed(npc,id,*at) { continue; }
        // The pose clock can be behind the newest packet during a hit.
        let handback = if npc { 1. } else { puppets::hit_weight(id, target.at) };
        let reacting = handback == 0.;
        if !reacting && let Some(allowed) = player_clips(npc, compatible, &clips) {
            crate::low_fps::span("anim_drive", || crate::anim::drive(m, id, ped, allowed, *at));
        }
        if !npc && target.bones.known() { usable.push((id,ped,*at)); }
        // target.seq can refer to the newest packet, ahead of the playback
        // cursor. Match the actual selected source time back to its sequence.
        if !npc && reacting && target.weight>0. && target.bones.known()
            && let Some(&(contact,first))=view.shove_poses.get(&id)
            && let Some((shown,_,_))=view.pose_windows.get(&(false,id))
                .and_then(|q| q.iter().find(|p|p.2==target.at)) {
            puppets::shove_pose(id,ped,contact,first,*shown);
        }
        target.weight = target.weight.min(handback);
        new.insert(skeleton, target);
    }
    if alive { grapple::show(m, me, view, &old, &mut new); }
    if (sending || !new.is_empty() || !usable.is_empty()) && !hook() {
        if let Ok(mut s) = SENDS.lock() { s.clear(); }
        return;
    }
    if let Ok(mut s) = SENDS.lock() { *s = usable; }
    if let Ok(mut t) = TARGETS.write() {
        *t = Some(new);
    }
}

/// The players whose own movements arrive.
static SENDS: std::sync::Mutex<Vec<(u32,Guid,Instant)>> = std::sync::Mutex::new(Vec::new());

// Events can arrive before pose::tick. Check this view, not the last render callback.
pub(crate) fn fitting(m: &Mod, view: &View, id: u32, ped: Guid) -> bool {
    let Some((_,bytes,at)) = view.poses.get(&id) else { return false };
    if OFF.load(Ordering::Acquire) || !HOOKED.load(Ordering::Acquire)
        || !playback::usable(id,*at) || at.elapsed().as_millis() > STALE_MS
        || player_body(view,id,*at) != Some(ped) { return false }
    let Some((model,n,print,b)) = unwire(bytes) else { return false };
    same_rig(m,ped,model,n,print) && bones_of(print,n).known() && (clip_pose(b,n).is_some() || unpack(b,n).is_some())
}
pub(crate) fn sends(id: u32, ped: Guid) -> bool {
    !OFF.load(Ordering::Acquire) && SENDS.lock().is_ok_and(|s| s.iter().any(|&(who,g,at)|
        who == id && g == ped && at.elapsed().as_millis() <= STALE_MS))
}

pub fn forget_player(id: u32) {
    playback::reset(false,id);
    if let Ok(mut s) = SENDS.lock() { s.retain(|x| x.0 != id); }
    if let Ok(mut cache) = TARGETS.write() && let Some(targets) = cache.as_mut() {
        targets.retain(|_, t| t.npc || t.player != id);
    }
}

fn fresh_assignment(now: Instant, stamp: Option<(Instant, Instant)>, after: Option<Instant>) -> bool {
    let Some((assigned, source)) = stamp else { return false };
    let fresh = |at| now.saturating_duration_since(at) <= Duration::from_millis(150);
    fresh(assigned) && fresh(source) && after.is_none_or(|hit| source > hit && assigned > hit)
}

/// Bone assignment is not proof of rendered pixels or a particular move.
pub fn posed(id: u32, ped: Guid, after: Option<Instant>) -> bool {
    assignment(id, ped, after) == Some(true)
}

// A busy cache is not evidence that physics should start a second fall.
pub fn assignment(id: u32, ped: Guid, after: Option<Instant>) -> Option<bool> {
    let t = TARGETS.try_read().ok()?;
    let Some(targets) = t.as_ref() else { return Some(false) };
    let Some(x) = targets.values().find(|x| !x.npc && x.ped == ped && x.player == id)
        else { return Some(false) };
    let stamp = *x.applied.try_lock().ok()?;
    Some(fresh_assignment(Instant::now(), stamp, after))
}

#[test]
fn held_turns_cannot_relabel_an_old_hit_as_a_new_response() {
    let pose = Pose { q: vec![], t: vec![], age: vec![(1, Some(Instant::now())), (0, None)] };
    assert!(!pose.fresh_turn(0, 1.0));
    assert!(!pose.fresh_turn(1, 0.0));
    assert!(pose.fresh_turn(1, 0.5));
}

#[test]
fn pose_requires_real_fresh_assignment_and_newer_source_after_hit() {
    let t = Instant::now();
    let later = t + Duration::from_millis(50);
    assert!(!fresh_assignment(t, None, None));
    assert!(!fresh_assignment(later, Some((later, t)), Some(t)));
    assert!(fresh_assignment(later, Some((later, later)), Some(t)));
    assert!(!fresh_assignment(t + Duration::from_millis(151), Some((later, t)), None));
}

fn pose_counts(is_npc: impl Iterator<Item = bool>) -> (usize, usize) {
    is_npc.fold((0, 0), |(players, npcs), npc| {
        if npc { (players, npcs + 1) } else { (players + 1, npcs) }
    })
}

/// `mod sixm poses`.
pub fn report(m: &Mod, view: Option<&View>) -> String {
    let me = larp_mod_api::game::player_ped(m);
    let own = SENDING.lock().ok().and_then(|s| s.bytes);
    // SAFETY: a live ped's skeleton, under the native lock.
    let shape = me.and_then(|p| pool::with_skeleton(p, |s| unsafe { shape(s) }.map(|(_, shared, n)| (shared, n))));
    // How far each posed puppet's bones are from ours (a mirror bot sends
    // our own pose back): mean and worst turn of shared bones, degrees.
    let ours = me.and_then(sample);
    let mut matches = Vec::new();
    let targets = TARGETS.read().ok().and_then(|t| t.clone()).unwrap_or_default();
    let (players, npcs) = pose_counts(targets.values().map(|t| t.npc));
    for (&skeleton, t) in &targets {
        if t.npc { continue }
        let Some(ped) = puppets::ped_of(t.player) else { continue };
        let theirs = sample(ped);
        if let (Some((pa, a, _, reach)), Some((pb, b, _, _))) = (&ours, &theirs)
            && pa == pb && a.len() == b.len()
        {
            let sent = (0..a.len()).filter(|&i| t.to.q.get(i).copied().flatten().is_some()).count();
            // Off by: each bone's turn from ours, times its reach (how far
            // that moves the body), so a wrong thigh counts, a lip not.
            let mut off: Vec<(f32, usize, f32)> = (0..a.len()).map(|i| {
                let d = (0..4).map(|k| a[i].0[k] * b[i].0[k]).sum::<f32>().abs().min(1.0);
                let angle = 2.0 * d.acos();
                (angle * reach[i].max(0.02), i, angle.to_degrees())
            }).collect();
            off.sort_by(|x, y| y.0.total_cmp(&x.0));
            let worst: Vec<String> = off.iter().take(5).map(|(cm, i, deg)| format!(
                "{i}{} {deg:.0}°/{:.0} cm", if t.to.q.get(*i).copied().flatten().is_some() { "" } else { "*" }, cm * 100.)).collect();
            let total: f32 = off.iter().map(|v| v.0).sum();
            // And the drawn skeleton, clothes included: each bone's place
            // from the hips, ours against theirs.
            let drawn = me.and_then(built).zip(built(ped)).filter(|(a, b)| a.len() == b.len()).map(|(a, b)| {
                let mut d: Vec<(f32, usize)> = a.iter().zip(&b).enumerate().map(|(i, (a, b))| ((0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>().sqrt(), i)).collect();
                d.sort_by(|x, y| y.0.total_cmp(&x.0));
                format!("; drawn bones off {:.1} cm on average, worst {}", d.iter().map(|v| v.0).sum::<f32>() * 100. / d.len().max(1) as f32,
                    d.iter().take(5).map(|(v, i)| format!("{i} {:.0} cm", v * 100.)).collect::<Vec<_>>().join(", "))
            });
            matches.push(format!("#{} ({skeleton:x}): {sent}/{} bones sent, body off {:.0} cm in all; worst (* = not sent): {}{}",
                t.player, a.len(), total * 100., worst.join(", "), drawn.unwrap_or_default()));
        }
    }
    // Each heard pose, and why it is not shown if it is not.
    if let Some(v) = view {
        for (&id, (seq, bytes, at)) in &v.poses {
            let ped = puppets::ped_of(id);
            let why = match unwire(bytes) {
                None => "not an SXR2 pose".to_owned(),
                Some((model, shared, print, body)) => {
                    let mine = ped.and_then(rig_of);
                    let their_model = ped.and_then(|p| crate::world::model_of(m, p));
                    if ped.is_none() { "no puppet".into() }
                    else if their_model != Some(model) { format!("model {model:x} but puppet is {their_model:x?}") }
                    else if mine != Some((shared, print)) { format!("rig {shared}/{print:08x} but puppet is {mine:?}") }
                    else if unpack(body, shared).is_none() && crate::anim::decode(body).is_none_or(|(bones, _)| unpack(bones, shared).is_none()) { "bones unreadable".into() }
                    else { "fits".into() }
                }
            };
            matches.push(format!("heard #{id} seq {seq}, {} ms old, {} bytes: {why}", at.elapsed().as_millis(), bytes.len()));
        }
    }
    format!(
        "{}NPC poses: {} sent (running, near, no model, no sample: {:?}), {} heard, {} clones posed\nhooked {}, our bones: {}, last sent {:?} bytes (skeleton shared/all {:?}, model {:?}), {} poses heard, {} puppets posed, applied {} times ({} steps fed)",
        if matches.is_empty() { String::new() } else { format!("{}\n", matches.join("\n")) },
        NPC_SENDING.lock().map_or(0, |s| s.sent),
        NPC_SENDING.lock().map_or((0, 0, 0, 0, None), |s| (s.last_round.0, s.last_round.1, s.no_model, s.no_sample, s.last_refusal.clone())),
        view.map_or(0, |v| v.object_poses.len()),
        npcs,
        HOOKED.load(Ordering::Relaxed),
        ours.as_ref().map_or_else(String::new, |(print, l, _, _)| {
            let b = bones_of(*print, l.len());
            let count = |f: &dyn Fn(usize) -> bool| (0..l.len()).filter(|&i| f(i)).count();
            format!("{} moved by animation, {} worked out by the game", count(&|i| b.animated(i)), count(&|i| b.driven(i)))
        }),
        own, shape, me.and_then(|p| crate::world::model_of(m, p)).map(|v| format!("{v:x}")),
        view.map_or(0, |v| v.poses.len()),
        players,
        APPLIED.load(Ordering::Relaxed),
        DRIVEN.load(Ordering::Relaxed)
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_older_senders_near_tie_drops_one_joint_not_the_pose() {
        // Not normalised and nearly tied, as an older sender packed it.
        let odd = super::pack_quat([0.62, 0.61, 0.38, 0.33]);
        let fine = super::pack_quat([0.0, 0.0, 0.0, 1.0]);
        let q = super::unpack_quat(&odd);
        let largest = q[usize::from(odd[0] & 3)];
        if !q.iter().any(|v| v.abs() > largest + 0.01) { return } // this packing came back clean
        let shared = 6;
        let mut b = vec![0b11_1111u8];
        for i in 0..shared { b.extend_from_slice(if i == 5 { &odd } else { &fine }); }
        b.push(2);
        for i in 0..2u16 { b.extend_from_slice(&i.to_le_bytes()); b.extend_from_slice(&[0; 6]); }
        let pose = super::unpack(&b, shared).expect("the pose survives");
        assert!(pose.q[5].is_none(), "only the odd joint goes");
        assert!(pose.q[..5].iter().all(Option::is_some));
    }

    use super::*;

    #[test]
    fn a_held_move_sends_the_pose_from_before_it_again_at_the_usual_rate() {
        let me = Guid::default();
        let t0 = Instant::now();
        let kept = Kept { bones: vec![1, 2, 3], clips: vec![9], me, connection: 1 };
        let mut s = Sending { kept: Some((kept, t0)), ..Default::default() };
        // A move begins just after that pose was read: due at once, as it was.
        let began = t0 + Duration::from_millis(40);
        let sent = again(&s, began, began, me, 1).expect("due");
        assert_eq!((sent.bones, sent.clips), (vec![1, 2, 3], vec![9]));
        // Just sent: not before the usual gap, and then again for as long as it holds.
        s.last = Some(began);
        assert!(again(&s, began + Duration::from_millis(10), began, me, 1).is_none());
        assert!(again(&s, began + Duration::from_millis(EVERY_MS as u64), began, me, 1).is_some());
        assert!(again(&s, began + Duration::from_secs(20), began, me, 1).is_some());
        // Nothing kept: nothing sent.
        let empty = Sending::default();
        assert!(again(&empty, began, began, me, 1).is_none());
    }

    #[test]
    fn a_second_trip_never_sends_the_first_trips_pose() {
        let me = Guid::default();
        let t0 = Instant::now();
        let s = Sending { kept: Some((Kept { bones: vec![1], clips: vec![], me, connection: 1 }, t0)), ..Default::default() };
        let first = t0 + Duration::from_millis(30);
        assert!(again(&s, first, first, me, 1).is_some());
        // The first trip ends after 2 s, unwatched: no pose read since. The next
        // begins at once: the kept pose is the first trip's, and goes nowhere.
        let second = first + Duration::from_secs(2);
        assert!(again(&s, second, second, me, 1).is_none());
        // Read after the move began (never the case, a held tick reads none): not this departure's.
        assert!(again(&s, t0, t0 - Duration::from_millis(1), me, 1).is_none());
        // Another connection, or another body (respawned, replaced): never ours to send.
        assert!(again(&s, first, first, me, 2).is_none());
        let other = Guid { low: 7, high: 0 };
        assert!(again(&s, first, first, other, 1).is_none());
    }

    #[test]
    fn a_remote_joint_cannot_collapse_or_invert_the_local_body() {
        let native = [0., 0., 0.20, 0.];
        for z in [0., 0.08, -0.20, 0.35] {
            assert!(!player_offset(7, native, [0., 0., z]));
        }
        assert!(!player_offset(7, [f32::from_bits(u32::MAX); 4], [0., 0., 0.2]));
        assert!(player_offset(7, native, [0.002, 0., 0.205]));
        // The base still needs to move freely when kneeling.
        assert!(player_offset(1, native, [0., 0.1, -0.4]));
        assert!(!player_offset(0, native, [0., 0., 20.]));
    }

    #[test]
    fn learning_cannot_turn_an_unclassified_joint_into_an_animation() {
        let b = Bones::new(8);
        b.seen.store(STEPS_TO_KNOW, Ordering::Relaxed);
        assert!(!b.writable(7, false));
        b.animated[7].store(true, Ordering::Relaxed);
        assert!(b.writable(7, false));
        b.driven[7].store(true, Ordering::Relaxed);
        assert!(!b.writable(7, false));
        assert!(!b.writable(7, true));
    }

    #[test]
    fn source_turns_cannot_scale_a_joint_or_encode_unset_values() {
        let parent = Bone { q: [0., 0., 0., 0.95], t: [0.; 4], s: [1.; 4] };
        let child = Bone { q: ID, t: [0., 0., 0.2, 0.], ..parent };
        let (q, t) = local(&parent, &child);
        assert!((t[2] - 0.2).abs() < 1e-6);
        assert_eq!(q, ID);
        let mut frame = vec![(ID, [0.; 4]); 8];
        frame[6].0 = [0.; 4];
        frame[7].1[1] = f32::NAN;
        let mut m = Motion::default();
        m.observe(frame, &[1.; 8]);
        m.shifted.fill(true);
        let packet = encode(1, 2, &m, &[], larp_net::MAX_POSE);
        let p = unpack(&packet[HEADER..], 8).unwrap();
        assert!(p.q[6].is_none() && p.q[7].is_none());
        assert!(p.t.iter().all(|&(i, _)| i < 6));
    }

    #[test]
    fn only_matching_players_can_drive_or_end_clips() {
        let clips = [1, 2];
        assert_eq!(player_clips(false, true, &clips), Some(&clips[..]));
        assert_eq!(player_clips(false, false, &clips), None);
        assert_eq!(player_clips(false, false, &clips[..0]), None);
        assert_eq!(player_clips(false, true, &clips[..0]), Some(&clips[..0]));
        assert_eq!(player_clips(true, true, &clips), None);
        assert_eq!(player_clips(true, false, &clips), None);
    }

    #[test]
    fn clone_targets_are_not_player_puppets() {
        assert_eq!(pose_counts([false, true, true].into_iter()), (1, 2));
        assert_eq!(pose_counts([true].into_iter()), (0, 1));
        assert_eq!(pose_counts(std::iter::empty()), (0, 0));
    }

    #[test]
    fn only_a_valid_prefix_can_be_reused() {
        let mut motion = Motion::default();
        motion.observe(vec![(ID, [0.; 4]); 8], &[0.1; 8]);
        let packet = encode(1, 2, &motion, &[], larp_net::MAX_POSE);
        let mut body = packet[HEADER..].to_vec();
        let old = unpack(&body, 8).unwrap();
        body.extend(crate::anim::encode(&[]));
        let (new, clips) = clip_pose(&body, 8).unwrap();
        assert!(clips.is_empty());
        assert_eq!(new.q, old.q);
        assert_eq!(new.t, old.t);
        body[0] = 0;
        assert!(clip_pose(&body, 8).is_none());
    }

    #[test]
    fn a_packet_that_fits_keeps_the_same_sorted_roots_and_turns() {
        let active = [false, false, true, false, true, true];
        let rank = [0., 0., 4., 0., 2., 3.];
        assert_eq!(select(&active, &rank, &rank, 2, 5), [0, 1, 2, 4, 5]);
        assert_eq!(select(&active, &rank, &rank, 2, 4), [0, 1, 2, 5]);
        assert_eq!(select(&active, &rank, &rank, 6, 2), [0, 1, 2, 3, 4, 5]);
        assert!(select(&[], &[], &[], 2, 1).is_empty());
    }

    #[test]
    fn a_bad_rotation_cannot_distort_the_rest_of_a_limb() {
        let mut m = Motion::default();
        m.observe(vec![(ID, [0.; 4]); 8], &[0.; 8]);
        let mut packet = encode(99, 123, &m, &[], larp_net::MAX_POSE);
        // All three components at their limit cannot be a unit rotation.
        packet[HEADER+1..HEADER+7].fill(0);
        assert!(unpack(&packet[HEADER..], 8).is_none());
    }

    #[test]
    fn rotations_survive_the_wire() {
        for q in [[0.0, 0.0, 0.0, 1.0], [0.5, -0.5, 0.5, -0.5], [0.8, 0.1, -0.55, 0.2]] {
            let l = q.iter().map(|v: &f32| v * v).sum::<f32>().sqrt();
            let q = q.map(|v| v / l);
            let back = unpack_quat(&pack_quat(q));
            let dot: f32 = (0..4).map(|k| q[k] * back[k]).sum();
            assert!(dot.abs() > 0.99999, "{q:?} {back:?}");
        }
    }

    const ID: [f32; 4] = [0., 0., 0., 1.];

    #[test]
    fn early_pose_arrival_blends_from_the_displayed_frame() {
        let now = Instant::now();
        let pose = |x| Arc::new(Pose { q: vec![Some(ID); 4], t: vec![(0, [x, 0., 0.])], age: Vec::new() });
        let mut target = Target { paired_at: None, weight: 1., ped: Guid::NONE, applied: Default::default(), player: 4, npc: false, rig: (1, 4, 2), seq: 2, started: now, at: now, from: pose(0.), to: pose(1.), gap: 0.1, bones: Arc::new(Bones::new(4)) };
        let mid = now + std::time::Duration::from_millis(25);
        target.from = target.displayed(mid);
        target.to = pose(2.);
        target.started = mid;
        target.gap = 0.05;
        assert!((target.displayed(mid).t[0].1[0] - 0.25).abs() < 0.001);
        assert_eq!(target.displayed(mid + std::time::Duration::from_millis(50)).t[0].1[0], 2.);
        assert_eq!(blend_rotation([0., 0., 0., -1.], ID, 0.5), ID);
    }

    #[test]
    fn wire_round_trip_and_non_aligned_mask() {
        let mut m = Motion::default();
        m.observe(vec![(ID, [0.125, -0.25, 0., 0.]); 11], &[0.; 11]);
        m.shifted[8] = true;
        let mut w = encode(99, 123, &m, &[], larp_net::MAX_POSE);
        let (model, shared, print, body) = unwire(&w).unwrap();
        assert_eq!((model, shared, print), (99, 11, 123));
        assert_eq!(&body[..2], &[255, 7]);
        let p = unpack(body, shared).unwrap();
        assert!(p.q[6].is_some() && p.q[10].unwrap()[3] > 0.99999);
        assert_eq!(p.t.len(), 3);
        assert!((p.t[2].1[1] + 0.25).abs() < 0.00001);
        assert_eq!(p.t[2].0, 8);
        assert!(unpack(&body[..body.len()-1], shared).is_none());
        w[HEADER+1] |= 128;
        assert!(unpack(&w[HEADER..], shared).is_none());
        w[..4].copy_from_slice(b"SXR1");
        assert!(unwire(&w).is_none());
    }

    #[test]
    fn cap_keeps_roots_then_the_furthest_reaching_bones() {
        // Bone i reaches 560 - i: the nearer the root, the more it moves.
        let reach: Vec<f32> = (0..560).map(|i| (560 - i) as f32).collect();
        let mut m = Motion::default();
        m.observe(vec![(ID, [0.; 4]); 560], &reach);
        m.shifted = vec![true; 560];
        let w = encode(1, 2, &m, &[], larp_net::MAX_POSE);
        assert!(w.len() <= larp_net::MAX_POSE && w.len()+6 > larp_net::MAX_POSE);
        let p = unpack(&w[HEADER..], 560).unwrap();
        let kept = p.q.iter().flatten().count();
        // Nearest the root weigh most: a prefix of the chain is kept.
        for i in 0..560 { assert_eq!(p.q[i].is_some(), i < kept); }
        assert_eq!(p.t.iter().map(|v| v.0).collect::<Vec<_>>(), [0,1,2,3,4,5]);
    }

    #[test]
    fn far_reaching_bones_go_before_moving_near_ones() {
        let n = 400;
        // Bones 4..20 reach far but hold still; the rest twitch but reach
        // a centimetre (a face).
        let reach: Vec<f32> = (0..n).map(|i| if (4..20).contains(&i) { 0.5 } else { 0.01 }).collect();
        let mut m = Motion::default();
        m.observe(vec![(ID, [0.; 4]); n], &reach);
        let twitch = [0.6f32, 0.8, 0., 0.];
        let frame: Vec<Local> = (0..n).map(|i| if i >= 20 { (twitch, [0.; 4]) } else { (ID, [0.; 4]) }).collect();
        m.observe(frame, &reach);
        let p = unpack(&encode(1, 2, &m, &[], larp_net::MAX_POSE)[HEADER..], n).unwrap();
        assert!((4..20).all(|i| p.q[i].is_some()));
        assert!(p.q.iter().flatten().count() < n);
    }

    #[test]
    fn blend_changes_masks_immediately() {
        let now = Instant::now();
        let half_turn = [0., 0., 1., 0.];
        let from = Arc::new(Pose { q: vec![Some(ID), Some(ID), None], t: vec![(0,[0.;3]), (1,[1.;3])], age: Vec::new() });
        let to = Arc::new(Pose { q: vec![Some(half_turn), None, Some(ID)], t: vec![(0,[1.;3]), (2,[2.;3])], age: Vec::new() });
        let target = Target { paired_at: None, weight: 1., ped: Guid::NONE, applied: Default::default(), player: 1, npc: false, rig: (1,3,2), started: now, at: now, gap: 0.1, seq: 3, from, to, bones: Arc::new(Bones::new(3)) };
        let start = target.displayed(now);
        assert_eq!(start.q, vec![Some(ID), None, Some(ID)]);
        assert_eq!(start.t, vec![(0,[0.;3]), (2,[2.;3])]);
        let mid = target.displayed(now + std::time::Duration::from_millis(50));
        assert!((mid.q[0].unwrap()[2] - 0.5_f32.sqrt()).abs() < 0.0001);
        assert!((mid.t[0].1[0] - 0.5).abs() < 0.0001);
    }

    #[test]
    fn only_the_bones_an_animation_moves_are_sent() {
        let b = Bones::new(200);
        assert!(b.worth_sending().iter().all(|&w| w), "all while unknown");
        b.seen.store(STEPS_TO_KNOW, Ordering::Relaxed);
        for i in 0..200 { b.animated[i].store(i % 3 == 0, Ordering::Relaxed); }
        b.driven[30].store(true, Ordering::Relaxed);
        let mut m = Motion::default();
        m.observe(vec![(ID, [0.; 4]); 200], &[1.; 200]);
        m.shifted = vec![true; 200];
        let p = unpack(&encode(1, 2, &m, &b.worth_sending(), larp_net::MAX_POSE)[HEADER..], 200).unwrap();
        assert!((4..200).all(|i| p.q[i].is_some() == (i % 3 == 0 && i != 30)));
        assert!(p.t.iter().all(|&(i, _)| i < 2 || (i % 3 == 0 && i != 30)));
    }

    #[test]
    fn sparse_packets_cannot_refresh_a_missing_turn() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let pose = |q| Pose { q: vec![q], t: vec![], age: Vec::new() };
        let first = pose(None).held_over(&pose(Some(ID)), start, at(200));
        let held = pose(None).held_over(&first, at(200), at(400));
        assert_eq!(held.q[0], Some(ID));
        assert!(!held.expired(0, at(500)));
        assert!(held.expired(0, at(501)));
        let fresh = pose(Some([0., 0., 1., 0.]));
        assert_eq!(held.rotation(&fresh, 0, 1., at(501)), None);
        assert_eq!(fresh.rotation(&held, 0, 0., at(600)), fresh.q[0]);
        assert_eq!(fresh.rotation(&held, 0, 0., at(400)), held.q[0]);
        assert_eq!(pose(None).held_over(&held, at(400), at(600)).q[0], None);
        assert!(!pose(Some(ID)).held_over(&held, at(400), at(600)).expired(0, at(600)));
    }

    #[test]
    fn a_missing_bone_is_held_from_the_last_pose_then_let_go() {
        let id = Some([0., 0., 0., 1.]);
        let now = Instant::now();
        let mut held = Pose { q: vec![id, id, Some([0., 0., 1., 0.])], t: vec![], age: Vec::new() };
        for k in 0..usize::from(HOLD_POSES) + 2 {
            held = Pose { q: vec![id, id, None], t: vec![], age: Vec::new() }.held_over(&held, now, now);
            assert_eq!(held.q[2].is_some(), k < usize::from(HOLD_POSES), "pose {k}");
        }
        // A rig change takes nothing over.
        let other = Pose { q: vec![id; 2], t: vec![], age: Vec::new() };
        assert!(Pose { q: vec![id, None, None], t: vec![], age: Vec::new() }.held_over(&other, now, now).q[1].is_none());
    }
}
