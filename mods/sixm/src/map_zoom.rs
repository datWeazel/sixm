//! How far the game's big map is zoomed. Its view (title+0x22C7270 and the
//! functions around it, build 1.0.2.1) keeps the zoom at +0x314, between the
//! least at +0x3A4 (all the way out) and the most at +0x3A0; twice the zoom is
//! half as far to the edge of the screen. Every change of it goes through one
//! function, which is listened to here: the map works as without it.

use std::sync::Mutex;
use std::sync::atomic::{
    AtomicBool, AtomicU32, AtomicUsize,
    Ordering::{Acquire, Relaxed, Release},
};

use crate::entry_hook::{Entry, Hooked};

/// `(view, zoom, keep the tilt, within the limits, remember)`.
const SET_ZOOM: Entry = Entry {
    what: "the map's zoom",
    rva: 0x022C_7270,
    bytes: &[
        0x56, 0x53, 0x48, 0x83, 0xEC, 0x48, 0xC5, 0xF8, 0x29, 0x74, 0x24, 0x30, 0x44, 0x89, 0xC3,
        0xC5, 0xF8, 0x28, 0xF1, 0x48, 0x89, 0xCE,
    ],
    moved: 6,
};
/// Where the title reads the three: the place of each in its code.
const READS: [(usize, &[u8]); 3] = [
    (
        0x022C_72E9,
        &[0xC5, 0xFA, 0x11, 0xB6, 0x14, 0x03, 0x00, 0x00],
    ),
    (
        0x022C_72F4,
        &[0xC5, 0xFA, 0x10, 0x8E, 0xA4, 0x03, 0x00, 0x00],
    ),
    (
        0x022C_72FC,
        &[0xC5, 0xFA, 0x10, 0x86, 0xA0, 0x03, 0x00, 0x00],
    ),
];
const ZOOM_AT: usize = 0x314;
const MOST_AT: usize = 0x3A0;
const LEAST_AT: usize = 0x3A4;

type SetZoom = extern "system" fn(usize, f32, u64, u64, u64) -> u64;

static TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static UNDO: Mutex<Option<Hooked>> = Mutex::new(None);
static STOPPED: AtomicBool = AtomicBool::new(false);
/// The last zoom, least and most seen, as their bits; 0 before the first.
static SEEN: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

extern "system" fn on_zoom(view: usize, zoom: f32, a: u64, b: u64, c: u64) -> u64 {
    // SAFETY: the trampoline runs the title's function; set before the entry jumps here.
    let title: SetZoom = unsafe { std::mem::transmute(TRAMPOLINE.load(Acquire)) };
    let r = title(view, zoom, a, b, c);
    for (to, at) in SEEN.iter().zip([ZOOM_AT, LEAST_AT, MOST_AT]) {
        // SAFETY: the view the title's function has just used, at places it uses itself.
        to.store(
            unsafe { ((view + at) as *const u32).read_unaligned() },
            Relaxed,
        );
    }
    r
}

/// Starts listening, if not yet.
pub(crate) fn start() -> Result<(), String> {
    let mut undo = UNDO.lock().unwrap_or_else(|e| e.into_inner());
    if undo.is_some() {
        return Ok(());
    }
    if STOPPED.load(Acquire) {
        return Err("stopped".into());
    }
    let base = crate::pool::title().ok_or("no title")?;
    for (rva, bytes) in READS {
        let mut now = vec![0; bytes.len()];
        if !crate::pool::copy(base + rva, &mut now) || now != bytes {
            return Err("the map's zoom is not where it was (another game build)".into());
        }
    }
    let ready = crate::entry_hook::prepare(base, &[(&SET_ZOOM, on_zoom as *const () as usize)])?;
    TRAMPOLINE.store(ready.trampolines[0], Release);
    *undo = Some(crate::entry_hook::commit(ready)?);
    Ok(())
}

/// The title's function as it was, before the mod goes.
pub(crate) fn stop() {
    STOPPED.store(true, Release);
    if let Some(h) = UNDO.lock().unwrap_or_else(|e| e.into_inner()).take() {
        crate::entry_hook::restore(&h);
    }
}

/// How many times closer the map is than all the way out, and at the most:
/// None until it was zoomed or opened once.
pub(crate) fn closer() -> Option<(f32, f32)> {
    times_closer(SEEN.each_ref().map(|s| f32::from_bits(s.load(Relaxed))))
}

fn times_closer([zoom, least, most]: [f32; 3]) -> Option<(f32, f32)> {
    let sound = |v: f32| v.is_finite() && v > 1e-6;
    (sound(zoom) && sound(least) && sound(most) && most >= least)
        .then(|| ((zoom / least).max(1.0), (most / least).max(1.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hooked_entry_can_move() {
        assert!(crate::entry_hook::movable(SET_ZOOM.bytes, SET_ZOOM.moved));
    }

    #[test]
    fn closer_is_told_from_all_the_way_out() {
        assert_eq!(times_closer([0.0, 0.0, 0.0]), None, "not seen yet");
        assert_eq!(times_closer([0.5, 0.25, 4.0]), Some((2.0, 16.0)));
        assert_eq!(
            times_closer([0.2, 0.25, 4.0]),
            Some((1.0, 16.0)),
            "past the end, as while it moves"
        );
        assert_eq!(times_closer([f32::NAN, 0.25, 4.0]), None);
        assert_eq!(times_closer([1.0, 4.0, 2.0]), None, "not those fields");
    }
}
