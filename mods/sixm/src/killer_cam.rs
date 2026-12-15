//! The killer camera: when another player kills us, the view turns to them,
//! head and shoulders with their nameplate above, and follows them until we
//! come back.
//!
//! It is a script camera of the same kind as the sky camera's
//! ([`crate::sky_cam`]), made, moved and handed back the same way, with the
//! title's ready byte set around each camera call ([`with_ready`]). The sky
//! camera always wins: none starts while it is here, and one starting stops
//! this one. The respawn never waits for it: it hands back by itself before
//! the respawn is due ([`LENGTH`]), and [`crate::combat`] stops it as we come
//! back in any case.
//!
//! On a busy server the game makes other players' characters a few at a
//! time, and a shooter far off may have none here yet: whoever hits us, and
//! our killer, get the next turn ([`first`]), and the camera waits up to
//! [`START_WAIT`] for the killer's character to come.

use std::f32::consts::{PI, TAU};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use larp_mod_api::{Mod, Vector3, game, script::camera, script::ped};
use larp_net::View;

use crate::script_markers::joaat;
use crate::sky_cam::{Shot, apply, mix, smooth, turn, with_ready, xyz};

/// From the death view onto the killer.
const EASE_IN: Duration = Duration::from_millis(1000);
/// How long it shows, the ease in too; then back to the game's camera.
const LENGTH: Duration = Duration::from_millis(4000);
const EASE_BACK: i32 = 700;
/// Back quickly: the killer is gone from here.
const EASE_ABORT: i32 = 300;
/// After the death, the killer's character may still come this late.
const START_WAIT: Duration = Duration::from_millis(2000);
/// The killer's character gone this long (a new one made for them, say,
/// when theirs died here but they did not): back to the game's camera.
/// Until then the shot holds where it was.
const GAP: Duration = Duration::from_millis(1500);
/// Nothing holds the camera this long.
const WATCHDOG: Duration = Duration::from_secs(10);
/// The framing: this far from the killer (m) and a little above, looking at
/// a point this far below where their nameplate is anchored
/// ([`crate::nameplates::anchor`], over the head), so the face, the
/// shoulders and the plate above are all in the picture.
const DISTANCE: f32 = 2.0;
const RISE: f32 = 0.15;
const LOOK_BELOW: f32 = 0.3;
/// Degrees, eased to from what the game shows.
const FOV: f32 = 40.0;
const START_FOV: f32 = 50.0;
/// Turned off by this file in sixm's folder.
const OFF_FILE: &str = "no-killcam.txt";

/// The heading (radians) from `at` to the camera's side of it: towards
/// `eye`, where the view was, so the view turns as little as it can;
/// `fallback` when `eye` is right above `at`.
pub(crate) fn side(at: [f32; 3], eye: [f32; 3], fallback: f32) -> f32 {
    let (dx, dy) = (eye[0] - at[0], eye[1] - at[1]);
    if dx.hypot(dy) < 0.3 {
        fallback
    } else {
        (-dx).atan2(dy)
    }
}

fn wrap(heading: f32) -> f32 {
    (heading + PI).rem_euclid(TAU) - PI
}

/// Head and shoulders of the player whose nameplate is anchored at `plate`,
/// from the `side` heading, looking back at them.
pub(crate) fn framing(plate: [f32; 3], side: f32) -> Shot {
    let look = [plate[0], plate[1], plate[2] - LOOK_BELOW];
    Shot {
        pos: [
            look[0] - side.sin() * DISTANCE,
            look[1] + side.cos() * DISTANCE,
            look[2] + RISE,
        ],
        pitch: (-RISE).atan2(DISTANCE),
        heading: wrap(side + PI),
    }
}

/// The camera `t` in: from `start`, the death view, onto `to`.
pub(crate) fn shot(start: Shot, to: Shot, t: Duration) -> Shot {
    let k = smooth(t.as_secs_f32() / EASE_IN.as_secs_f32());
    Shot {
        pos: [
            mix(start.pos[0], to.pos[0], k),
            mix(start.pos[1], to.pos[1], k),
            mix(start.pos[2], to.pos[2], k),
        ],
        pitch: mix(start.pitch, to.pitch, k),
        heading: turn(start.heading, to.heading, k),
    }
}

/// The field of view `t` in, from the game's `start`.
pub(crate) fn fov(start: f32, t: Duration) -> f32 {
    mix(start, FOV, smooth(t.as_secs_f32() / EASE_IN.as_secs_f32()))
}

/// Whether the camera has shown long enough, `t` after the death, and
/// hands back. A late start doesn't make it last longer.
pub(crate) fn over(t: Duration) -> bool {
    t >= LENGTH
}

/// Whether a camera may still start `t` after the death.
pub(crate) fn may_start(t: Duration) -> bool {
    t <= START_WAIT
}

/// `order`, the players whose characters are made next (nearest first),
/// with those `wanted` here soonest first: whoever is hitting us, our killer.
pub(crate) fn first(mut order: Vec<u32>, wanted: &[Option<u32>]) -> Vec<u32> {
    let mut front = Vec::new();
    for id in wanted.iter().flatten() {
        if let Some(i) = order.iter().position(|o| o == id) {
            front.push(order.remove(i));
        }
    }
    front.extend(order);
    front
}

#[derive(Clone, Copy, Debug)]
struct Cam {
    cam: i32,
    /// The player shown.
    killer: u32,
    start: Shot,
    start_fov: f32,
    side: f32,
    /// When it started (the ease counts from then), and when we died (the
    /// end counts from then).
    since: Instant,
    died: Instant,
    /// The killer's character missing since then: the shot holds.
    lost: Option<Instant>,
    last: Shot,
    /// Handed back then: the camera goes once the ease is over.
    ending: Option<Instant>,
    /// `killcam test`: shown without a death.
    test: bool,
}

static CAM: Mutex<Option<Cam>> = Mutex::new(None);
/// A death whose killer has no character here yet, and when we died.
static WAITING: Mutex<Option<(u32, Instant)>> = Mutex::new(None);

fn waiting() -> MutexGuard<'static, Option<(u32, Instant)>> {
    WAITING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The player the camera shows, or waits to show.
pub fn wanted() -> Option<u32> {
    let shown = cam().as_ref().map(|k| k.killer);
    shown.or_else(|| waiting().map(|(k, _)| k))
}

fn cam() -> MutexGuard<'static, Option<Cam>> {
    CAM.lock().unwrap_or_else(PoisonError::into_inner)
}

fn off_file(m: &Mod) -> PathBuf {
    m.data_dir().join(OFF_FILE)
}

/// Whether the player has the killer camera on (it is, unless turned off).
pub fn enabled(m: &Mod) -> bool {
    !off_file(m).exists()
}

/// Where the camera is while it shows a player: what the nameplates measure
/// their distance from.
pub fn eye() -> Option<Vector3> {
    cam()
        .as_ref()
        .filter(|k| k.ending.is_none())
        .map(|k| crate::sky_cam::vector(k.last.pos))
}

/// F9's `killcam`.
pub fn command(m: &Mod, args: &[&str]) -> Result<String, String> {
    match args.first().copied() {
        None | Some("status") => Ok(format!(
            "killer camera: {} (killcam on|off; killcam test shows the nearest player)",
            if enabled(m) { "on" } else { "off" }
        )),
        Some("on") => {
            let _ = std::fs::remove_file(off_file(m));
            Ok("killer camera on: when a player kills you, the view turns to them".into())
        }
        Some("off") => {
            // Stopped first: a file that can't be written must not leave it on.
            stop(m);
            std::fs::write(
                off_file(m),
                "The killer camera is off while this file is here.\n",
            )
            .map_err(|e| e.to_string())?;
            Ok("killer camera off".into())
        }
        Some("test") => {
            let view = crate::net::view().ok_or("not connected")?;
            let here = game::player_ped(m)
                .and_then(|me| game::coords(m, me))
                .ok_or("no player")?;
            let (_, id) = view
                .players
                .keys()
                .filter(|&&id| Some(id) != view.id)
                .filter_map(|&id| {
                    let at = game::coords(m, crate::puppets::ped_of(id)?)?;
                    Some((here.distance(at), id))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .ok_or("no other player here")?;
            begin(m, id, true, Instant::now())?;
            let name = view.players.get(&id).map_or("?", |p| p.name.as_str());
            Ok(format!(
                "killer camera: on {name} for {} s",
                LENGTH.as_secs()
            ))
        }
        _ => Err("killcam [on|off|status|test]".into()),
    }
}

/// Where `player`'s nameplate is anchored: over their puppet's head.
fn plate_of(m: &Mod, player: u32) -> Option<[f32; 3]> {
    let ped = crate::puppets::ped_of(player).filter(|&p| crate::world::exists(m, p))?;
    let at = game::coords(m, ped)?;
    let head = ped::get_ped_bone_coords(
        m,
        ped,
        crate::nameplates::HEAD_BONE,
        Vector3::new(0.0, 0.0, 0.0),
    );
    Some(xyz(crate::nameplates::anchor(at, head)))
}

/// We died, `killer` killed us (`None`: nobody did): the view turns to
/// them, when it is on and their puppet is here and alive.
pub fn died(m: &Mod, view: &View, killer: Option<u32>) {
    let Some(killer) = killer else { return };
    if !enabled(m) {
        return;
    }
    let alive = view
        .states
        .get(&killer)
        .is_some_and(|(s, _)| s.flags & larp_net::proto::flags::DEAD == 0);
    if !alive {
        return;
    }
    let now = Instant::now();
    let tried = may_begin(m).and_then(|()| {
        if plate_of(m, killer).is_none() {
            // It gets the next turn ([`first`]): [`tick`] starts it then.
            *waiting() = Some((killer, now));
            m.log(&format!("killcam: waiting for #{killer}'s character"));
            return Ok(());
        }
        begin(m, killer, false, now)
    });
    if let Err(why) = tried {
        m.log(&format!("killcam: none ({why})"));
    }
}

fn may_begin(m: &Mod) -> Result<(), String> {
    if crate::story::active(m) {
        return Err("story mode".into());
    }
    if crate::sky_cam::busy() {
        return Err("the sky camera is on".into());
    }
    if !crate::sky_cam::ready_known() {
        return Err("not this game build's camera set-up".into());
    }
    Ok(())
}

fn begin(m: &Mod, killer: u32, test: bool, died: Instant) -> Result<(), String> {
    may_begin(m)?;
    let plate = plate_of(m, killer).ok_or("their character isn't here")?;
    // One still handing back goes before a new one.
    stop(m);
    let start = crate::sky_cam::view(m).ok_or("no view")?;
    let start_fov = camera::get_final_rendered_cam_fov(m)
        .filter(|f| f.is_finite() && (5.0..=120.0).contains(f))
        .unwrap_or(START_FOV);
    let handle =
        with_ready(|| camera::create_camera(m, joaat("DEFAULT_SCRIPTED_CAMERA") as i32, true))
            .flatten()
            .unwrap_or(-1);
    if handle == -1 || handle == 0 {
        return Err(format!("the game made no camera ({handle})"));
    }
    with_ready(|| {
        let _ = camera::set_cam_fov(m, handle, start_fov);
        let _ = camera::set_cam_active(m, handle, true);
    });
    apply(m, handle, start);
    // No ease from the game: the shot eases from the view itself.
    with_ready(|| camera::render_script_cams(m, true, false, 0, true, false, 0));
    *cam() = Some(Cam {
        cam: handle,
        killer,
        start,
        start_fov,
        side: side(plate, start.pos, start.heading + PI),
        since: Instant::now(),
        died,
        lost: None,
        last: start,
        ending: None,
        test,
    });
    m.log(&format!("killcam: on #{killer}"));
    Ok(())
}

/// Back to the game's camera, easing over `ease` ms; the camera goes once
/// the ease is over.
fn hand_back(m: &Mod, mut k: Cam, ease: i32) {
    k.ending = Some(Instant::now());
    *cam() = Some(k);
    with_ready(|| camera::render_script_cams(m, false, ease > 0, ease, true, false, 0));
}

/// Back to the game's camera at once and the camera gone: a respawn, the
/// sky camera starting, sixm unloading.
pub fn stop(m: &Mod) {
    *waiting() = None;
    let Some(k) = cam().take() else { return };
    with_ready(|| {
        if k.ending.is_none() {
            let _ = camera::render_script_cams(m, false, false, 0, true, false, 0);
        }
        let _ = camera::destroy_cam(m, k.cam, false);
    });
}

/// A killer whose character has come since the death: the camera starts.
fn start_late(m: &Mod) {
    let Some((killer, died)) = *waiting() else {
        return;
    };
    let why = if !crate::combat::dead() {
        Some("respawned first".to_owned())
    } else if !may_start(died.elapsed()) {
        Some("their character didn't come in time".to_owned())
    } else if plate_of(m, killer).is_none() {
        return;
    } else {
        begin(m, killer, false, died).err()
    };
    *waiting() = None;
    if let Some(why) = why {
        m.log(&format!("killcam: none ({why})"));
    }
}

pub fn tick(m: &Mod) {
    start_late(m);
    let Some(mut k) = *cam() else { return };
    let now = Instant::now();
    if let Some(since) = k.ending {
        if now.duration_since(since) > Duration::from_millis(EASE_BACK as u64 + 300) {
            stop(m);
        }
        return;
    }
    let t = now.duration_since(k.since);
    let since_death = now.duration_since(k.died);
    let why = if crate::sky_cam::busy() {
        Some("the sky camera")
    } else if crate::story::active(m) {
        Some("story mode")
    } else if !k.test && !crate::combat::dead() {
        Some("respawned")
    } else if !crate::net::joined() {
        Some("off the server")
    } else if t > WATCHDOG {
        Some("held too long")
    } else {
        None
    };
    if let Some(why) = why {
        m.log(&format!("killcam: off ({why})"));
        stop(m);
        return;
    }
    if over(since_death) {
        hand_back(m, k, EASE_BACK);
        return;
    }
    let Some(plate) = plate_of(m, k.killer) else {
        let lost = *k.lost.get_or_insert(now);
        if now.duration_since(lost) >= GAP {
            m.log("killcam: their character went; back to the game's camera");
            hand_back(m, k, EASE_ABORT);
        } else {
            // Held where it was: a new character may be coming for them.
            *cam() = Some(k);
        }
        return;
    };
    k.lost = None;
    let next = shot(k.start, framing(plate, k.side), t);
    apply(m, k.cam, next);
    with_ready(|| camera::set_cam_fov(m, k.cam, fov(k.start_fov, t)));
    k.last = next;
    *cam() = Some(k);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Where a shot looks: a unit vector.
    fn forward(s: Shot) -> [f32; 3] {
        let (h, p) = (s.heading, s.pitch);
        [-h.sin() * p.cos(), h.cos() * p.cos(), p.sin()]
    }

    /// The angle (radians) between where `s` looks and the way to `at`.
    fn off_centre(s: Shot, at: [f32; 3]) -> f32 {
        let d = [at[0] - s.pos[0], at[1] - s.pos[1], at[2] - s.pos[2]];
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        let f = forward(s);
        ((f[0] * d[0] + f[1] * d[1] + f[2] * d[2]) / len)
            .clamp(-1.0, 1.0)
            .acos()
    }

    const PLATE: [f32; 3] = [100.0, 200.0, 31.6];
    const DEATH_VIEW: Shot = Shot {
        pos: [96.0, 190.0, 32.0],
        pitch: -0.1,
        heading: 0.4,
    };

    #[test]
    fn the_killer_and_their_plate_are_in_the_picture() {
        for side in [0.0, 1.0, -2.5, PI] {
            let s = framing(PLATE, side);
            let along = (s.pos[0] - PLATE[0]).hypot(s.pos[1] - PLATE[1]);
            assert!((along - DISTANCE).abs() < 1e-3, "{side}: {along} m away");
            // Half the field of view up and down: the plate, the face and the
            // shoulders are inside it, and the plate is above the centre.
            let half = (FOV / 2.0).to_radians();
            let face = [PLATE[0], PLATE[1], PLATE[2] - 0.4];
            let shoulders = [PLATE[0], PLATE[1], PLATE[2] - 0.75];
            for (what, at) in [("plate", PLATE), ("face", face), ("shoulders", shoulders)] {
                assert!(off_centre(s, at) < half * 0.85, "{side}: {what}");
            }
            assert!(
                off_centre(s, PLATE) > 0.05,
                "the plate sits above the middle"
            );
            // Looking at them, not past them.
            let look = [PLATE[0], PLATE[1], PLATE[2] - LOOK_BELOW];
            assert!(off_centre(s, look) < 1e-3, "{side}");
        }
    }

    #[test]
    fn the_camera_comes_from_where_the_view_was() {
        // The view was south-west of them: the camera is on that side.
        let h = side(PLATE, DEATH_VIEW.pos, 0.0);
        let s = framing(PLATE, h);
        assert!(s.pos[0] < PLATE[0] && s.pos[1] < PLATE[1], "{:?}", s.pos);
        // Right above them: behind them along the view.
        assert_eq!(side(PLATE, [100.1, 200.1, 40.0], 2.0), 2.0);
    }

    #[test]
    fn it_eases_from_the_death_view_then_follows() {
        let to = framing(PLATE, side(PLATE, DEATH_VIEW.pos, 0.0));
        assert_eq!(shot(DEATH_VIEW, to, ms(0)), DEATH_VIEW);
        let mid = shot(DEATH_VIEW, to, EASE_IN / 2);
        assert!(mid.pos != DEATH_VIEW.pos && mid.pos != to.pos);
        let near = |a: Shot, b: Shot| {
            (0..3).all(|j| (a.pos[j] - b.pos[j]).abs() < 1e-3)
                && (a.pitch - b.pitch).abs() < 1e-4
                && wrap(a.heading - b.heading).abs() < 1e-4
        };
        assert!(near(shot(DEATH_VIEW, to, EASE_IN), to));
        // After the ease it is wherever the killer is now.
        let moved = framing([110.0, 205.0, 31.6], side(PLATE, DEATH_VIEW.pos, 0.0));
        assert!(near(shot(DEATH_VIEW, moved, EASE_IN + ms(1500)), moved));
        // No jump on the way.
        let mut last = DEATH_VIEW;
        for i in 1..=(EASE_IN.as_millis() as u64 / 16) {
            let now = shot(DEATH_VIEW, to, ms(i * 16));
            let step = (0..3)
                .map(|j| (now.pos[j] - last.pos[j]).abs())
                .sum::<f32>();
            assert!(step < 1.0, "{step} m at {} ms", i * 16);
            last = now;
        }
        assert_eq!(fov(60.0, ms(0)), 60.0);
        assert_eq!(fov(60.0, EASE_IN), FOV);
    }

    #[test]
    fn it_is_back_to_the_games_camera_before_the_respawn() {
        assert!(!over(LENGTH - ms(1)) && over(LENGTH));
        assert!(EASE_IN < LENGTH);
        // Shown and eased back before the respawn comes.
        let back = LENGTH + ms(EASE_BACK as u64);
        assert!(back < crate::combat::RESPAWN_AFTER, "{back:?}");
        assert!(WATCHDOG > back + ms(300));
        // A late start still eases all the way in before the end.
        assert!(may_start(START_WAIT) && !may_start(START_WAIT + ms(1)));
        assert!(START_WAIT + EASE_IN <= LENGTH);
        // A gap in the middle hands back before the respawn too.
        assert!(GAP < LENGTH);
    }

    #[test]
    fn whoever_hits_us_and_our_killer_are_made_first() {
        let nearest = vec![4, 9, 2, 7];
        assert_eq!(first(nearest.clone(), &[Some(7), None]), [7, 4, 9, 2]);
        assert_eq!(first(nearest.clone(), &[Some(2), Some(7)]), [2, 7, 4, 9]);
        // Asked twice, or not near at all: no change, nobody twice.
        assert_eq!(first(nearest.clone(), &[Some(9), Some(9)]), [9, 4, 2, 7]);
        assert_eq!(first(nearest.clone(), &[Some(5), None]), nearest);
    }
}
