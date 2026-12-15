//! The sky camera: up into the sky, across, and back down onto the player,
//! for a long teleport ([`crate::tp`]) and a switch to another server.
//!
//! A script camera of the title's own kind `DEFAULT_SCRIPTED_CAMERA` does
//! it, moved here every frame along [`shot`]. Checked in game 2026-12-14:
//! - CREATE_CAMERA (title+0x3CCFE80) takes the kind's hash and gives a
//!   handle, or -1;
//! - SET_CAM_ROT, like GET_CAM_ROT, is in radians (x pitch, z heading);
//! - IS_CAM_RENDERING says false even while the camera shows: what shows is
//!   read from GET_FINAL_RENDERED_CAM_COORD instead;
//! - the title makes and shows script cameras only while the byte at
//!   [`READY`] is 1 (title+0x5A734C6 and title+0x5B7ECDA test it). The title
//!   sets it at the end of its start-up (title+0x670E67), which this port's
//!   start skips, and other systems test it too: it is set for the length of
//!   one camera call at a time ([`with_ready`]), never left set. Only when
//!   both those tests are found as expected ([`READY_TESTS`]): a build that
//!   differs gets no camera, and its teleports go as they always have.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use larp_mod_api::{Mod, Vector3, game, script::camera, script::entity};

use crate::script_markers::joaat;

/// The ready byte (see the module doc).
const READY: usize = 0xAB7_F998;
/// Where the title tests it: `cmp byte ptr [rip+d], 1` aimed at [`READY`].
const READY_TESTS: [usize; 2] = [0x5A7_34C6, 0x5B7_ECDA];
/// How long each step of the climb and of the drop is shown.
const STEP: Duration = Duration::from_millis(1100);
/// The first step eases from the player's view.
const EASE_UP: Duration = Duration::from_millis(1300);

/// How far up the camera goes, how long it pans, and what is heard when.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Hop {
    /// Its heights above the ground (m), low to high. Clear of where a trip
    /// carries the player ([`crate::tp`]: 600 m up, then 200 and 80 m while
    /// it looks for the ground).
    steps: &'static [f32],
    travel: Duration,
    /// The switch's sound events (`switch_fx::sound`) of each phase, by when
    /// in it they are posted. "Out" goes with the hand back.
    rise: &'static [(Duration, &'static str)],
    pan: &'static [(Duration, &'static str)],
    land: &'static [(Duration, &'static str)],
    /// The view holds still where it was, and cuts to the player once they
    /// stand at the other end ([`STILL`]).
    still: bool,
}

/// A long trip, and a server switch: high enough that the player is a speck
/// far below, a whoosh leaving, a hit on each cut, the camera moving across.
pub(crate) const LONG: Hop = Hop {
    // 550 m between 300 and 1000: a jump of 700 m was too much (2026-12-14).
    steps: &[45.0, 300.0, 550.0, 1000.0],
    travel: Duration::from_millis(3500),
    rise: &[
        (Duration::ZERO, "In"),
        (EASE_UP.saturating_add(STEP), "Hit_1"),
        (EASE_UP.saturating_add(STEP.saturating_mul(2)), "Hit_2"),
        (EASE_UP.saturating_add(STEP.saturating_mul(3)), "Hit_1"),
    ],
    pan: &[(Duration::ZERO, "Camera_Move")],
    land: &[
        (STEP, "Hit_1"),
        (STEP.saturating_mul(2), "Hit_2"),
        (STEP.saturating_mul(3), "Hit_1"),
    ],
    still: false,
};

/// A trip under [`SHORT_TRIP`]: only partway up, a shorter pan, and the
/// switch's close-range sound with its whoosh.
pub(crate) const SHORT: Hop = Hop {
    steps: &[45.0, 300.0],
    travel: Duration::from_millis(2500),
    rise: &[
        (Duration::ZERO, "In"),
        (Duration::ZERO, "close_range"),
        (EASE_UP.saturating_add(STEP), "Hit_1"),
    ],
    pan: &[(Duration::ZERO, "Camera_Move")],
    land: &[(STEP, "Hit_2")],
    still: false,
};

/// The sky camera turned off: the trip still goes through the sky, but the
/// view holds still where the player was, then cuts to them standing at the
/// other end, so the move looks instant.
pub(crate) const STILL: Hop = Hop {
    steps: &[0.0],
    travel: Duration::ZERO,
    rise: &[],
    pan: &[],
    land: &[],
    still: true,
};

/// A trip shorter than this (m, along the ground) takes the [`SHORT`] hop.
pub(crate) const SHORT_TRIP: f32 = 1000.0;
/// Back into the game's camera at the end, and when cut short.
const EASE_BACK: i32 = 1500;
const EASE_ABORT: i32 = 400;
/// Nearly straight down: straight down has no heading.
const DOWN: f32 = -1.553;
const FOV: f32 = 50.0;
/// At the bottom, the hand back waits up to this long for the player to stand
/// ([`crate::tp::grounded`]) and the game's camera to come down to them
/// (within [`NEAR_VIEW`] m), so no fall shows.
const WAIT_GROUND: Duration = Duration::from_secs(8);
const NEAR_VIEW: f32 = 12.0;
/// Nothing holds the sky this long: back to the game's camera.
const WATCHDOG: Duration = Duration::from_secs(45);
/// A server switch: how long after joining a move (as the save resource's)
/// may still start, and how long the join may take.
const SWITCH_SETTLE: Duration = Duration::from_secs(7);
const SWITCH_LIMIT: Duration = Duration::from_secs(25);
/// Turned off by this file in sixm's folder.
const OFF_FILE: &str = "no-skycam.txt";

/// Where the camera is and where it looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shot {
    pub pos: [f32; 3],
    /// Radians: pitch (up is positive) and heading.
    pub pitch: f32,
    pub heading: f32,
}

/// What the camera is doing, from when.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Phase {
    /// From the player's view `start` up above `at`, in three steps.
    Rise { start: Shot, at: [f32; 3] },
    /// Across at the top, from `from` to above `to`.
    Travel { from: [f32; 3], to: [f32; 3] },
    /// Still, where it is.
    Hold { at: [f32; 3] },
    /// Down onto `at` in three steps, then back into the game's camera.
    Land { at: [f32; 3] },
}

pub(crate) fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(crate) fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn above(at: [f32; 3], up: f32) -> [f32; 3] {
    [at[0], at[1], at[2] + up]
}

/// The shortest turn from heading `a` to `b`, `t` of the way.
pub(crate) fn turn(a: f32, b: f32, t: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    let d = (b - a + PI).rem_euclid(TAU) - PI;
    a + d * t
}

/// The camera `t` into `phase`, looking along `heading` once it looks down.
pub(crate) fn shot(hop: &Hop, phase: &Phase, t: Duration, heading: f32) -> Shot {
    let steps = hop.steps;
    let top = steps.len() - 1;
    let s = t.as_secs_f32();
    let step = STEP.as_secs_f32();
    let down = |pos| Shot {
        pos,
        pitch: DOWN,
        heading,
    };
    match *phase {
        Phase::Rise { start, at } => {
            let ease = EASE_UP.as_secs_f32();
            if s < ease {
                let k = smooth(s / ease);
                let to = above(at, steps[0]);
                Shot {
                    pos: [
                        mix(start.pos[0], to[0], k),
                        mix(start.pos[1], to[1], k),
                        mix(start.pos[2], to[2], k),
                    ],
                    pitch: mix(start.pitch, DOWN, k),
                    heading: turn(start.heading, heading, k),
                }
            } else {
                // A cut up a step at a time, drifting up within each, the top
                // too, as the drop drifts down (2026-12-14). Less than the
                // drop's 10%: 6% looked better going up.
                let into = (s - ease) / step;
                let i = (into as usize).min(top);
                let within = (into - i as f32).clamp(0.0, 1.0);
                down(above(at, steps[i] * (1.0 + 0.06 * within)))
            }
        }
        Phase::Travel { from, to } => {
            let k = smooth(s / hop.travel.as_secs_f32());
            let to = above(to, steps[top]);
            down([
                mix(from[0], to[0], k),
                mix(from[1], to[1], k),
                mix(from[2], to[2], k),
            ])
        }
        Phase::Hold { at } => down(at),
        Phase::Land { at } => {
            let i = ((s / step) as usize).min(top);
            let within = (s / step - i as f32).clamp(0.0, 1.0);
            down(above(at, steps[top - i] * (1.0 - 0.1 * within)))
        }
    }
}

/// Whether `phase` has run its course `t` in: the top is reached, the pan is
/// over, the last step down is shown. A hold never ends by itself.
pub(crate) fn done(hop: &Hop, phase: &Phase, t: Duration) -> bool {
    if hop.still {
        return !matches!(phase, Phase::Hold { .. });
    }
    let steps = hop.steps.len() as u32;
    match phase {
        // The top shows for a step before the climb is over.
        Phase::Rise { .. } => t >= EASE_UP + STEP * steps,
        Phase::Travel { .. } => t >= hop.travel,
        Phase::Hold { .. } => false,
        Phase::Land { .. } => t >= STEP * steps,
    }
}

/// What comes after a phase that is done: the top holds, a landing hands
/// back to the game's camera (`None`).
pub(crate) fn after(phase: &Phase, last: Shot) -> Option<Phase> {
    match phase {
        Phase::Rise { .. } | Phase::Travel { .. } => Some(Phase::Hold { at: last.pos }),
        Phase::Hold { .. } => Some(*phase),
        Phase::Land { .. } => None,
    }
}

/// The sound events of `phase`, by when in it they are posted.
pub(crate) fn cues(hop: &Hop, phase: &Phase) -> &'static [(Duration, &'static str)] {
    match phase {
        Phase::Rise { .. } => hop.rise,
        Phase::Travel { .. } => hop.pan,
        Phase::Land { .. } => hop.land,
        Phase::Hold { .. } => &[],
    }
}

/// The cues of `phase` due after `heard` (none heard yet: `None`) up to `t`.
pub(crate) fn due(
    hop: &Hop,
    phase: &Phase,
    heard: Option<Duration>,
    t: Duration,
) -> impl Iterator<Item = &'static str> {
    cues(hop, phase)
        .iter()
        .filter(move |(at, _)| heard.is_none_or(|h| *at > h) && *at <= t)
        .map(|(_, name)| *name)
}

fn post(name: &str) {
    crate::switch_fx::sound(name, 0, -1);
}

#[derive(Clone, Copy, Debug)]
struct Sky {
    cam: i32,
    phase: Phase,
    since: Instant,
    /// When it went up, for [`WATCHDOG`].
    started: Instant,
    heading: f32,
    last: Shot,
    /// A server switch holds the sky until the new server is joined.
    switch: Option<Switch>,
    /// A drop asked for before the climb or the pan was over: it starts
    /// once they are, never from halfway across.
    land_at: Option<[f32; 3]>,
    /// A trip cut short: down onto the player once it has taken them back.
    back: bool,
    /// Handed back to the game's camera then: the camera goes once the ease
    /// is over.
    ending: Option<Instant>,
    /// How far up it goes.
    hop: Hop,
    /// A pan asked for before the climb was over: it starts once it is.
    travel_to: Option<[f32; 3]>,
    /// The phase (by its start) whose cues were heard, up to when.
    heard: Option<(Instant, Duration)>,
}

#[derive(Clone, Copy, Debug)]
struct Switch {
    asked: Instant,
    joined: Option<Instant>,
}

static SKY: Mutex<Option<Sky>> = Mutex::new(None);
/// A server switch asked for, to begin at the next tick.
static SWITCHING: Mutex<bool> = Mutex::new(false);
/// `skycam test`: up, then down where the player stands.
static TEST: Mutex<Option<Instant>> = Mutex::new(None);

fn sky() -> MutexGuard<'static, Option<Sky>> {
    SKY.lock().unwrap_or_else(PoisonError::into_inner)
}

fn off_file(m: &Mod) -> PathBuf {
    m.data_dir().join(OFF_FILE)
}

/// The server says this player may turn the sky camera off: an admin there
/// (`teleport.sky_optional`, which the waypoint resource calls).
static MAY_TURN_OFF: AtomicBool = AtomicBool::new(false);

/// `teleport.sky_optional(admin)`.
pub fn allow_off(may: bool) {
    MAY_TURN_OFF.store(may, Ordering::Relaxed);
}

fn may_turn_off() -> bool {
    MAY_TURN_OFF.load(Ordering::Relaxed)
}

/// Whether the player has the sky camera on: turning it off holds only for
/// a server's admin.
pub fn enabled(m: &Mod) -> bool {
    !(may_turn_off() && off_file(m).exists())
}

/// Whether the climb has reached its top step, or there is no climb: the
/// player may leave the start then. Before that the camera still looks at
/// the start, whose world empties once the player is far from it.
pub fn risen() -> bool {
    sky().as_ref().is_none_or(|s| {
        s.ending.is_some()
            || !matches!(s.phase, Phase::Rise { .. })
            || at_top(&s.hop, s.since.elapsed())
    })
}

/// Whether a climb `t` in has cut to its top step.
pub(crate) fn at_top(hop: &Hop, t: Duration) -> bool {
    hop.still || t >= EASE_UP + STEP * (hop.steps.len() as u32).saturating_sub(1)
}

/// Whether the camera is in the sky (not handing back).
pub fn up() -> bool {
    sky().is_some_and(|s| s.ending.is_none())
}

/// Whether the camera is here at all, handing back too: the killer camera
/// ([`crate::killer_cam`]) gives way to it.
pub fn busy() -> bool {
    sky().is_some()
}

/// F9's `skycam`.
pub fn command(m: &Mod, args: &[&str]) -> Result<String, String> {
    match args.first().copied() {
        None | Some("status") => Ok(format!(
            "sky camera: {} (skycam on|off, off for a server's admins; skycam test shows it here)",
            if enabled(m) { "on" } else { "off" }
        )),
        Some("on") => {
            let _ = std::fs::remove_file(off_file(m));
            Ok("sky camera on: long teleports and server switches go through the sky".into())
        }
        Some("off") if !may_turn_off() => {
            Err("Only a server admin can turn the sky camera off.".into())
        }
        Some("off") => {
            std::fs::write(
                off_file(m),
                "The sky camera is off while this file is here.\n",
            )
            .map_err(|e| e.to_string())?;
            cancel(m);
            Ok("sky camera off: a long teleport holds the view, then cuts to you there".into())
        }
        Some("test") => {
            let me = game::player_ped(m).ok_or("no player")?;
            let at = entity::get_entity_coords(m, me, true).ok_or("no position")?;
            if !rise_anyway(m, at, LONG) {
                return Err("the game made no camera (see the log)".into());
            }
            *TEST.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
            Ok("sky camera: up and back down here".into())
        }
        Some("sound") => crate::switch_fx::sound_command(&args[1..]),
        Some("clear") => {
            cancel(m);
            Ok(crate::switch_fx::clear(m))
        }
        Some("stop") => {
            cancel(m);
            Ok("sky camera: back to the game's camera".into())
        }
        _ => Err("skycam [on|off|status|test|sound|clear|stop]".into()),
    }
}

/// Whether `code`, read at `at` in the title, is its test of the ready byte:
/// `80 3D d32 01`, `cmp byte ptr [rip+d32], 1`, with the target [`READY`].
pub(crate) fn tests_ready(code: &[u8], at: usize) -> bool {
    let [0x80, 0x3D, a, b, c, d, 1] = *code else {
        return false;
    };
    let target = (at as i64 + 7).checked_add(i64::from(i32::from_le_bytes([a, b, c, d])));
    target == Some(READY as i64)
}

/// Whether the ready byte is where this build is known to keep it: the
/// title's own tests of it read as expected, and it can be read.
pub(crate) fn ready_known() -> bool {
    static KNOWN: OnceLock<bool> = OnceLock::new();
    let Some(t) = crate::pool::title() else {
        return false;
    };
    *KNOWN.get_or_init(|| {
        crate::pool::readable(t + READY, 1)
            && READY_TESTS.iter().all(|&at| {
                let mut code = [0u8; 7];
                crate::pool::copy(t + at, &mut code) && tests_ready(&code, at)
            })
    })
}

/// Runs `f` with the ready byte set, then puts back what it was; `None`,
/// without running it, when the byte isn't known ([`ready_known`]).
pub(crate) fn with_ready<T>(f: impl FnOnce() -> T) -> Option<T> {
    if !ready_known() {
        return None;
    }
    let at = crate::pool::title()? + READY;
    // SAFETY: a byte in the title's writable data, readable just above; the
    // game thread is the one here, as for every native call.
    let was = unsafe { std::ptr::read_volatile(at as *const u8) };
    unsafe { std::ptr::write_volatile(at as *mut u8, 1) };
    let out = f();
    unsafe { std::ptr::write_volatile(at as *mut u8, was) };
    Some(out)
}

pub(crate) fn vector(p: [f32; 3]) -> Vector3 {
    Vector3::new(p[0], p[1], p[2])
}

pub(crate) fn xyz(v: Vector3) -> [f32; 3] {
    [v.x, v.y, v.z]
}

pub(crate) fn apply(m: &Mod, cam: i32, s: Shot) {
    with_ready(|| {
        let _ = camera::set_cam_coord(m, cam, vector(s.pos), false);
        let _ = camera::set_cam_rot(m, cam, Vector3::new(s.pitch, 0.0, s.heading), 2, false);
    });
}

/// What the player sees now.
pub(crate) fn view(m: &Mod) -> Option<Shot> {
    let pos = camera::get_final_rendered_cam_coord(m)?;
    let rot = camera::get_final_rendered_cam_rot(m, 2)?;
    [pos.x, pos.y, pos.z, rot.x, rot.z]
        .iter()
        .all(|c| c.is_finite())
        .then_some(Shot {
            pos: xyz(pos),
            pitch: rot.x,
            heading: rot.z,
        })
}

/// Up from the player's view, above `at`. Called before the player is
/// moved: the camera takes over at once, from where the view is now. With
/// the camera already up (a server switch, then the save resource's move) it
/// stays up. False: it is off, or the game made no camera.
pub fn rise(m: &Mod, at: Vector3, hop: Hop) -> bool {
    rise_anyway(m, at, if enabled(m) { hop } else { STILL })
}

fn rise_anyway(m: &Mod, at: Vector3, hop: Hop) -> bool {
    if !ready_known() {
        static TOLD: AtomicBool = AtomicBool::new(false);
        if !TOLD.swap(true, Ordering::Relaxed) {
            m.log("skycam: not this game build's camera set-up; teleports go as before");
        }
        return false;
    }
    if up() {
        return true;
    }
    // One still handing back goes before a new one, and the sky camera
    // always wins over the killer camera.
    stop(m);
    crate::killer_cam::stop(m);
    let Some(start) = view(m) else { return false };
    let cam =
        with_ready(|| camera::create_camera(m, joaat("DEFAULT_SCRIPTED_CAMERA") as i32, true))
            .flatten()
            .unwrap_or(-1);
    if cam == -1 || cam == 0 {
        m.log(&format!("skycam: the game made no camera ({cam})"));
        return false;
    }
    with_ready(|| {
        let _ = camera::set_cam_fov(m, cam, FOV);
        let _ = camera::set_cam_active(m, cam, true);
    });
    apply(m, cam, start);
    // No ease: the game's view is about to leave with the player.
    with_ready(|| camera::render_script_cams(m, true, false, 0, true, false, 0));
    let now = Instant::now();
    *sky() = Some(Sky {
        cam,
        phase: Phase::Rise { start, at: xyz(at) },
        since: now,
        started: now,
        heading: start.heading,
        last: start,
        switch: None,
        land_at: None,
        back: false,
        ending: None,
        hop,
        travel_to: None,
        heard: None,
    });
    true
}

/// Across to above `to`, once up.
pub fn travel(to: Vector3) {
    if let Some(s) = sky().as_mut().filter(|s| s.ending.is_none()) {
        s.switch = None;
        s.land_at = None;
        s.back = false;
        let now = Instant::now();
        if matches!(s.phase, Phase::Rise { .. }) && !done(&s.hop, &s.phase, now - s.since) {
            s.travel_to = Some(xyz(to));
            return;
        }
        pan_to(s, xyz(to), now);
    }
}

fn pan_to(s: &mut Sky, to: [f32; 3], now: Instant) {
    s.phase = Phase::Travel {
        from: s.last.pos,
        to,
    };
    s.since = now;
    s.started = now;
    s.travel_to = None;
}

/// A trip cut short, going back to `from`: across to above it, and down onto
/// the player once the trip is over.
pub fn back(from: Vector3) {
    travel(from);
    if let Some(s) = sky().as_mut().filter(|s| s.ending.is_none()) {
        s.back = true;
    }
}

/// Down onto `at`, then back into the game's camera.
pub fn land(m: &Mod, at: Vector3) {
    let heading = gameplay_heading(m);
    if let Some(s) = sky().as_mut().filter(|s| s.ending.is_none()) {
        s.switch = None;
        s.back = false;
        let now = Instant::now();
        if s.travel_to.is_some()
            || matches!(s.phase, Phase::Rise { .. } | Phase::Travel { .. })
                && !done(&s.hop, &s.phase, now - s.since)
        {
            s.land_at = Some(xyz(at));
            return;
        }
        drop_onto(s, xyz(at), heading, now);
    }
}

fn drop_onto(s: &mut Sky, at: [f32; 3], heading: Option<f32>, now: Instant) {
    s.phase = Phase::Land { at };
    s.since = now;
    s.land_at = None;
    // Looking the way the game's camera does, behind the player, so the hand
    // back doesn't turn the view.
    if let Some(h) = heading {
        s.heading = h;
    }
}

fn gameplay_heading(m: &Mod) -> Option<f32> {
    camera::get_gameplay_cam_rot(m, 2)
        .map(|r| r.z)
        .filter(|h| h.is_finite())
}

/// Back to the game's camera quickly: a trip that was cut short.
pub fn abort(m: &Mod) {
    if let Some(s) = sky().as_mut().filter(|s| s.ending.is_none()) {
        s.ending = Some(Instant::now());
    } else {
        return;
    }
    hand_back(m, EASE_ABORT);
}

/// From the camera to the game's, easing over `ease` ms; at once, without a
/// sound, when the view held still.
fn hand_back(m: &Mod, ease: i32) {
    let still = sky().is_some_and(|s| s.hop.still);
    let ease = if still { 0 } else { ease };
    with_ready(|| camera::render_script_cams(m, false, ease > 0, ease, true, false, 0));
    if !still {
        post("Out");
    }
}

/// Back to the game's camera at once, the camera gone, nothing waiting.
pub fn cancel(m: &Mod) {
    stop(m);
    *SWITCHING.lock().unwrap_or_else(PoisonError::into_inner) = false;
    *TEST.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// Back to the game's camera at once and the camera gone; for sixm
/// unloading too.
pub fn stop(m: &Mod) {
    let Some(s) = sky().take() else { return };
    with_ready(|| {
        if s.ending.is_none() {
            let _ = camera::render_script_cams(m, false, false, 0, true, false, 0);
        }
        let _ = camera::destroy_cam(m, s.cam, false);
    });
}

/// A switch to another server begins (the old one is left next): up, and
/// held there until the new one is joined.
pub fn switching() {
    *SWITCHING.lock().unwrap_or_else(PoisonError::into_inner) = true;
}

/// Whether the player stands, and how far the game's camera is from them.
fn ready_to_hand_back(m: &Mod) -> (bool, Option<f32>) {
    let off = here(m)
        .zip(camera::get_gameplay_cam_coord(m))
        .map(|(p, c)| p.distance(c))
        .filter(|d| d.is_finite());
    (crate::tp::grounded(), off)
}

fn here(m: &Mod) -> Option<Vector3> {
    game::player_ped(m).and_then(|me| entity::get_entity_coords(m, me, true))
}

/// A server switch begins with the camera up: it holds until the new server
/// is joined. Nothing the trip before it asked for (a drop, a pan, a way
/// back) is still to come, and a drop under way stops where it is.
fn switch_over(s: &mut Sky, now: Instant) {
    s.switch = Some(Switch {
        asked: now,
        joined: None,
    });
    s.land_at = None;
    s.travel_to = None;
    s.back = false;
    if !matches!(s.phase, Phase::Rise { .. }) {
        s.phase = Phase::Hold { at: s.last.pos };
        s.since = now;
    }
    s.started = now;
}

/// A switch asked for with the camera already up: it holds at once, without
/// the player's position (a tick without it must not leave the trip before
/// it going on). False: there is no camera up, and a climb needs one.
fn switch_up(sky: &mut Option<Sky>, now: Instant) -> bool {
    let Some(s) = sky.as_mut().filter(|s| s.ending.is_none()) else {
        return false;
    };
    switch_over(s, now);
    true
}

pub fn tick(m: &Mod) {
    let now = Instant::now();
    let switch = std::mem::take(&mut *SWITCHING.lock().unwrap_or_else(PoisonError::into_inner));
    let held = switch && switch_up(&mut sky(), now);
    if switch
        && !held
        && let Some(at) = here(m)
        && rise(m, at, LONG)
        && let Some(s) = sky().as_mut()
    {
        switch_over(s, now);
    }
    // Off a server, nobody is its admin (a switch has already gone up).
    if !crate::net::joined() {
        allow_off(false);
    }
    let test = *TEST.lock().unwrap_or_else(PoisonError::into_inner);
    if test.is_some_and(|at| {
        now.duration_since(at)
            > EASE_UP + STEP * LONG.steps.len() as u32 + Duration::from_millis(1000)
    }) {
        *TEST.lock().unwrap_or_else(PoisonError::into_inner) = None;
        if let Some(at) = here(m) {
            land(m, at);
        }
    }
    let Some(mut s) = *sky() else { return };
    if let Some(since) = s.ending {
        if now.duration_since(since) > Duration::from_millis(EASE_BACK as u64 + 300) {
            stop(m);
        }
        return;
    }
    if now.duration_since(s.started) > WATCHDOG {
        m.log("skycam: held too long; back to the game's camera");
        abort(m);
        return;
    }
    if let Some(sw) = s.switch.as_mut() {
        if sw.joined.is_none() && crate::net::joined() {
            sw.joined = Some(now);
        }
        // Joined, and no move came (as the save resource's): down here.
        let settled = sw
            .joined
            .is_some_and(|j| now.duration_since(j) >= SWITCH_SETTLE)
            && !crate::tp::busy();
        if (settled || now.duration_since(sw.asked) >= SWITCH_LIMIT)
            && let Some(at) = here(m)
        {
            *sky() = Some(s);
            land(m, at);
            return;
        }
    }
    if done(&s.hop, &s.phase, now.duration_since(s.since)) {
        match after(&s.phase, s.last) {
            Some(next) if next != s.phase => {
                s.phase = next;
                s.since = now;
            }
            Some(_) => {}
            None => {
                let waited = now
                    .duration_since(s.since)
                    .saturating_sub(STEP * s.hop.steps.len() as u32);
                let (standing, off) = ready_to_hand_back(m);
                if !(standing && off.is_some_and(|d| d <= NEAR_VIEW)) && waited < WAIT_GROUND {
                    // Hold the last shot.
                    *sky() = Some(s);
                    return;
                }
                m.log(&format!(
                    "skycam: back to the game's camera after waiting {} ms (standing {standing}, view {off:?} m from the player)",
                    waited.as_millis()
                ));
                s.ending = Some(now);
                *sky() = Some(s);
                hand_back(m, EASE_BACK);
                return;
            }
        }
    }
    if matches!(s.phase, Phase::Hold { .. }) {
        if let Some(to) = s.travel_to {
            pan_to(&mut s, to, now);
        } else if let Some(at) = s.land_at {
            drop_onto(&mut s, at, gameplay_heading(m), now);
        } else if s.back
            && !crate::tp::busy()
            && let Some(at) = here(m)
        {
            s.back = false;
            drop_onto(&mut s, xyz(at), gameplay_heading(m), now);
        }
    }
    let t = now.duration_since(s.since);
    let heard = s
        .heard
        .filter(|(since, _)| *since == s.since)
        .map(|(_, h)| h);
    due(&s.hop, &s.phase, heard, t).for_each(post);
    s.heard = Some((s.since, t));
    if !s.hop.still {
        let next = shot(&s.hop, &s.phase, now.duration_since(s.since), s.heading);
        apply(m, s.cam, next);
        s.last = next;
    }
    *sky() = Some(s);
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: Shot = Shot {
        pos: [10.0, 20.0, 31.5],
        pitch: -0.2,
        heading: 1.0,
    };
    const AT: [f32; 3] = [10.0, 22.0, 30.0];

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn rise() -> Phase {
        Phase::Rise {
            start: START,
            at: AT,
        }
    }

    #[test]
    fn the_climb_starts_at_the_players_view_and_ends_at_the_top() {
        assert_eq!(shot(&LONG, &rise(), ms(0), 1.0), START);
        let first = shot(&LONG, &rise(), EASE_UP, 1.0);
        assert_eq!(first.pos, [10.0, 22.0, 30.0 + LONG.steps[0]]);
        assert_eq!(first.pitch, DOWN);
        let top = shot(&LONG, &rise(), EASE_UP + STEP * 3, 1.0);
        assert_eq!(top.pos, [10.0, 22.0, 30.0 + LONG.steps[3]]);
        // It drifts up through the top step as the drop drifts down through
        // its last, and holds where that left it.
        let end = shot(&LONG, &rise(), EASE_UP + STEP * 4, 1.0);
        assert!((end.pos[2] - (30.0 + LONG.steps[3] * 1.06)).abs() < 0.5);
        let later = shot(&LONG, &rise(), EASE_UP + STEP * 9, 1.0);
        assert!((later.pos[2] - end.pos[2]).abs() < 0.01);
        assert!(
            done(&LONG, &rise(), EASE_UP + STEP * 4) && !done(&LONG, &rise(), EASE_UP + STEP * 3)
        );
    }

    #[test]
    fn the_climb_moves_smoothly_and_only_cuts_between_steps() {
        let mut last = shot(&LONG, &rise(), ms(0), 1.0);
        let mut cuts = 0;
        for i in 1..=((EASE_UP + STEP * 4).as_millis() as u64 / 16) {
            let now = shot(&LONG, &rise(), ms(i * 16), 1.0);
            let jump = (now.pos[2] - last.pos[2]).abs();
            if jump > 20.0 {
                cuts += 1;
            } else {
                assert!(jump < 3.0, "a jump of {jump} m at {} ms", i * 16);
            }
            last = now;
        }
        assert_eq!(cuts, 3, "one cut to each higher step");
    }

    #[test]
    fn the_pan_ends_above_the_destination() {
        let to = [900.0, -400.0, 12.0];
        let pan = Phase::Travel {
            from: [10.0, 22.0, 630.0],
            to,
        };
        assert_eq!(shot(&LONG, &pan, ms(0), 1.0).pos, [10.0, 22.0, 630.0]);
        assert_eq!(
            shot(&LONG, &pan, LONG.travel, 1.0).pos,
            [900.0, -400.0, 12.0 + LONG.steps[3]]
        );
        assert!(done(&LONG, &pan, LONG.travel));
    }

    #[test]
    fn the_drop_comes_down_a_step_at_a_time_onto_the_player() {
        let land = Phase::Land { at: AT };
        assert_eq!(shot(&LONG, &land, ms(0), 2.0).pos[2], 30.0 + LONG.steps[3]);
        assert_eq!(shot(&LONG, &land, STEP, 2.0).pos[2], 30.0 + LONG.steps[2]);
        assert_eq!(
            shot(&LONG, &land, STEP * 2, 2.0).pos[2],
            30.0 + LONG.steps[1]
        );
        let last = shot(&LONG, &land, STEP * 3 + STEP / 2, 2.0);
        assert!((last.pos[2] - (30.0 + LONG.steps[0] * 0.95)).abs() < 0.5);
        assert_eq!(last.heading, 2.0);
        assert!(done(&LONG, &land, STEP * 4) && !done(&LONG, &land, STEP * 3));
        assert_eq!(after(&land, last), None, "a landing hands back");
    }

    #[test]
    fn the_top_holds_until_told_where_to_go() {
        let top = shot(&LONG, &rise(), EASE_UP + STEP * 4, 1.0);
        let hold = after(&rise(), top).unwrap();
        assert_eq!(hold, Phase::Hold { at: top.pos });
        assert!(!done(&LONG, &hold, Duration::from_secs(600)));
        assert_eq!(after(&hold, top), Some(hold));
    }

    #[test]
    fn the_camera_keeps_clear_of_where_a_trip_carries_the_player() {
        // tp.rs: HIGH 600 m, MID 200 m, LOW 80 m above the ground.
        for carried in [600.0_f32, 200.0, 80.0] {
            assert!(
                LONG.steps.iter().all(|h| (h - carried).abs() >= 35.0),
                "{carried}"
            );
        }
        // The player far below the top.
        const { assert!(LONG.steps[3] - 600.0 >= 300.0) };
    }

    #[test]
    fn a_short_hop_goes_partway_up_and_sooner_down() {
        let top = SHORT.steps[SHORT.steps.len() - 1];
        assert_eq!(
            shot(&SHORT, &rise(), EASE_UP + STEP, 1.0).pos[2],
            30.0 + top
        );
        assert!(top < LONG.steps[3] && SHORT.travel < LONG.travel);
        assert!(
            done(&SHORT, &rise(), EASE_UP + STEP * 2) && !done(&LONG, &rise(), EASE_UP + STEP * 2)
        );
        let land = Phase::Land { at: AT };
        assert_eq!(shot(&SHORT, &land, ms(0), 1.0).pos[2], 30.0 + top);
        assert!(done(&SHORT, &land, STEP * 2) && !done(&SHORT, &land, STEP));
        let all: Vec<_> = due(&SHORT, &rise(), None, EASE_UP + STEP * 2).collect();
        assert_eq!(all, ["In", "close_range", "Hit_1"]);
        // Clear of where the trip carries the player, as the long hop is.
        for carried in [600.0_f32, 200.0, 80.0] {
            assert!(SHORT.steps.iter().all(|h| (h - carried).abs() >= 35.0));
        }
    }

    #[test]
    fn a_still_view_waits_only_for_the_player() {
        assert!(done(&STILL, &rise(), ms(0)) && done(&STILL, &Phase::Land { at: AT }, ms(0)));
        assert!(!done(
            &STILL,
            &Phase::Hold { at: AT },
            Duration::from_secs(600)
        ));
        let travel = Phase::Travel { from: AT, to: AT };
        assert!(done(&STILL, &travel, ms(0)) && due(&STILL, &rise(), None, ms(5000)).count() == 0);
    }

    #[test]
    fn only_the_titles_own_test_of_the_ready_byte_passes() {
        // title+0x5A734C6 and title+0x5B7ECDA in the build this was made for.
        assert!(tests_ready(
            &[0x80, 0x3D, 0xCB, 0xC4, 0x10, 0x05, 0x01],
            READY_TESTS[0]
        ));
        assert!(tests_ready(
            &[0x80, 0x3D, 0xB7, 0x0C, 0x00, 0x05, 0x01],
            READY_TESTS[1]
        ));
        // Another target, another compare, another value, or cut short.
        assert!(!tests_ready(
            &[0x80, 0x3D, 0xCB, 0xC4, 0x10, 0x05, 0x01],
            READY_TESTS[1]
        ));
        assert!(!tests_ready(
            &[0x80, 0x3E, 0xCB, 0xC4, 0x10, 0x05, 0x01],
            READY_TESTS[0]
        ));
        assert!(!tests_ready(
            &[0x80, 0x3D, 0xCB, 0xC4, 0x10, 0x05, 0x00],
            READY_TESTS[0]
        ));
        assert!(!tests_ready(
            &[0x80, 0x3D, 0xCB, 0xC4, 0x10, 0x05],
            READY_TESTS[0]
        ));
    }

    fn up_over(phase: Phase) -> Sky {
        let then = Instant::now();
        Sky {
            cam: 1,
            phase,
            since: then,
            started: then,
            heading: 1.0,
            last: START,
            switch: None,
            land_at: Some([900.0, -400.0, 12.0]),
            back: true,
            ending: None,
            hop: LONG,
            travel_to: Some([900.0, -400.0, 12.0]),
            heard: None,
        }
    }

    #[test]
    fn the_player_leaves_the_start_once_the_top_step_shows() {
        let ms = Duration::from_millis;
        // Long: the cut to 1000 m comes 1.3 s + 3 steps in, a step before the climb ends.
        assert!(!at_top(&LONG, ms(4599)));
        assert!(at_top(&LONG, ms(4600)));
        assert!(!at_top(&SHORT, ms(2399)));
        assert!(at_top(&SHORT, ms(2400)));
        // The still view has no climb to wait for.
        assert!(at_top(&STILL, Duration::ZERO));
    }

    #[test]
    fn a_switch_forgets_where_the_trip_before_it_was_going() {
        for phase in [
            Phase::Hold { at: AT },
            Phase::Land {
                at: [900.0, -400.0, 12.0],
            },
            Phase::Travel {
                from: AT,
                to: [900.0, -400.0, 12.0],
            },
        ] {
            let mut s = up_over(phase);
            let now = Instant::now();
            switch_over(&mut s, now);
            assert!(
                s.land_at.is_none() && s.travel_to.is_none() && !s.back,
                "{phase:?}"
            );
            assert_eq!(
                s.phase,
                Phase::Hold { at: START.pos },
                "held where it is: {phase:?}"
            );
            assert!(
                s.switch
                    .is_some_and(|w| w.asked == now && w.joined.is_none())
            );
            assert_eq!(s.started, now, "the watchdog counts from the switch");
        }
        // A climb carries on to the top, and holds there.
        let mut s = up_over(rise());
        switch_over(&mut s, Instant::now());
        assert!(matches!(s.phase, Phase::Rise { .. }) && s.land_at.is_none());
    }

    #[test]
    fn a_switch_mid_pan_holds_without_the_players_position() {
        // Mid-pan to the old server's destination, a drop there waiting; the
        // switch's tick asks for no position, so one missing loses nothing.
        let mut sky = Some(up_over(Phase::Travel {
            from: AT,
            to: [900.0, -400.0, 12.0],
        }));
        let now = Instant::now();
        assert!(switch_up(&mut sky, now));
        let s = sky.expect("still up");
        assert!(s.switch.is_some_and(|w| w.asked == now));
        // The position back, the old destination is gone: held where it is
        // until the new server is joined.
        assert!(s.land_at.is_none() && s.travel_to.is_none() && !s.back);
        assert_eq!(s.phase, Phase::Hold { at: START.pos });
        // No camera up, or one handing back: a climb (which needs the
        // position) comes first.
        assert!(!switch_up(&mut None, now));
        let mut ending = Some(Sky {
            ending: Some(now),
            ..up_over(Phase::Hold { at: AT })
        });
        assert!(!switch_up(&mut ending, now));
        assert!(ending.is_some_and(|s| s.switch.is_none() && s.land_at.is_some()));
    }

    #[test]
    fn each_cue_is_heard_once_and_with_its_cut() {
        let all: Vec<_> = due(&LONG, &rise(), None, EASE_UP + STEP * 4).collect();
        assert_eq!(all, ["In", "Hit_1", "Hit_2", "Hit_1"]);
        assert_eq!(due(&LONG, &rise(), None, ms(0)).collect::<Vec<_>>(), ["In"]);
        assert_eq!(
            due(&LONG, &rise(), Some(ms(0)), EASE_UP + STEP - ms(1)).count(),
            0
        );
        assert_eq!(
            due(&LONG, &rise(), Some(EASE_UP), EASE_UP + STEP).collect::<Vec<_>>(),
            ["Hit_1"]
        );
        // A cue is where the shot cuts.
        let before = shot(&LONG, &rise(), EASE_UP + STEP - ms(1), 1.0).pos[2];
        let after = shot(&LONG, &rise(), EASE_UP + STEP, 1.0).pos[2];
        assert!(after - before > 20.0);
        let land = Phase::Land { at: AT };
        assert_eq!(
            due(&LONG, &land, None, STEP * 4).collect::<Vec<_>>(),
            ["Hit_1", "Hit_2", "Hit_1"]
        );
        assert_eq!(
            due(&LONG, &Phase::Travel { from: AT, to: AT }, None, ms(0)).collect::<Vec<_>>(),
            ["Camera_Move"]
        );
    }

    #[test]
    fn the_view_turns_the_short_way_round() {
        use std::f32::consts::PI;
        let t = turn(PI - 0.1, -PI + 0.1, 0.5);
        assert!((t - PI).abs() < 1e-4, "{t}");
    }
}
