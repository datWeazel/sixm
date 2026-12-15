use larp_mod_api::{Mod, RawPad, pad};

// XInput uses 0x0004/0x0008 for D-pad Left/Right. The mod
// API uses those same two bits for A/B. Translate before routing.
#[cfg(any(windows, test))]
pub(crate) const MAP: [(u16, u32); 14] = [
    (0x0001, pad::UP), (0x0002, pad::DOWN), (0x0004, pad::LEFT), (0x0008, pad::RIGHT),
    (0x0010, pad::MENU), (0x0020, pad::VIEW), (0x0040, pad::LEFT_STICK),
    (0x0080, pad::RIGHT_STICK), (0x0100, pad::LEFT_SHOULDER), (0x0200, pad::RIGHT_SHOULDER),
    (0x1000, pad::A), (0x2000, pad::B), (0x4000, pad::X), (0x8000, pad::Y),
];

#[cfg(any(windows, test))]
fn xinput_buttons(raw: u16) -> u32 {
    MAP.iter().fold(0, |buttons, &(bit, mapped)| if raw & bit != 0 { buttons | mapped } else { buttons })
}

/// The XInput buttons in `raw` that the game is not to see
/// (`keys::kept_from_game`): a sixm shortcut's button while its modifier is held.
#[cfg(any(windows, test))]
pub fn xinput_kept(slot: u32, raw: u16) -> u16 {
    let kept = crate::keys::kept_from_game(crate::keys::PadId::Xinput(slot), xinput_buttons(raw), !0);
    MAP.iter().filter(|&&(_, mapped)| kept & mapped != 0).fold(0, |bits, &(bit, _)| bits | bit) & raw
}

/// LB and RB, which turn pages and tabs on a tap and are the shortcuts'
/// modifiers when held.
const SHOULDERS: u32 = pad::LEFT_SHOULDER | pad::RIGHT_SHOULDER;
/// The longest press that is still a tap.
const TAP_MOST: std::time::Duration = std::time::Duration::from_millis(600);

/// Following LB and RB to tell a tap (pressed and let go, alone and soon)
/// from a modifier held for a shortcut.
#[derive(Clone, Copy, Default)]
pub(crate) struct Taps {
    down: u32,
    spoiled: bool,
    since: Option<std::time::Instant>,
}

impl Taps {
    /// The shoulder buttons tapped, with `buttons` held at `now`. `fresh`: a
    /// pad just found, whose buttons may have been down before it was seen.
    pub(crate) fn step(&mut self, buttons: u32, now: std::time::Instant, fresh: bool) -> u32 {
        let shoulders = buttons & SHOULDERS;
        if fresh {
            *self = Taps { down: shoulders, spoiled: shoulders != 0, since: Some(now) };
            return 0;
        }
        if self.down == 0 && shoulders != 0 {
            *self = Taps { down: 0, spoiled: false, since: Some(now) };
        }
        if shoulders.count_ones() > 1 || (self.down | shoulders) != 0 && buttons & !SHOULDERS != 0 {
            self.spoiled = true;
        }
        let released = self.down & !shoulders;
        let tapped = released != 0
            && !self.spoiled
            && self.down.count_ones() == 1
            && self.since.is_some_and(|at| now.saturating_duration_since(at) <= TAP_MOST);
        self.down = shoulders;
        if tapped { released } else { 0 }
    }
}

#[cfg(windows)]
mod physical {
    use super::*;
    use std::sync::{Mutex, atomic::{AtomicBool, Ordering}};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;
    use windows_sys::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};

    #[derive(Clone, Copy, Default)]
    pub(super) struct Frame {
        pub raw: Option<RawPad>,
        pub edges: u32,
        /// LB or RB tapped ([`Taps`]).
        pub taps: u32,
    }
    static LATEST: Mutex<Frame> = Mutex::new(Frame { raw: None, edges: 0, taps: 0 });
    static FRAME: Mutex<Frame> = Mutex::new(Frame { raw: None, edges: 0, taps: 0 });
    static RUN: AtomicBool = AtomicBool::new(false);
    static THREAD: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);

    /// The pad slot past XInput's four: the runner's SDL3 pad.
    const SDL_SLOT: u32 = 4;

    fn read(slot: u32) -> Option<RawPad> {
        if slot == SDL_SLOT {
            return crate::sdl_pad::read();
        }
        let mut state = XINPUT_STATE::default();
        // The OS owns device selection, and fills only our local structure.
        if unsafe { XInputGetState(slot, &mut state) } != 0 { return None; }
        let p = state.Gamepad;
        let axis = |v: i16| (f32::from(v) / 32767.0).clamp(-1.0, 1.0);
        Some(RawPad {
            connected: 1,
            buttons: xinput_buttons(p.wButtons),
            left_trigger: f32::from(p.bLeftTrigger) / 255.0,
            right_trigger: f32::from(p.bRightTrigger) / 255.0,
            left_x: axis(p.sThumbLX), left_y: axis(p.sThumbLY),
            right_x: axis(p.sThumbRX), right_y: axis(p.sThumbRY),
        })
    }
    fn poll() {
        let mut active = None;
        let mut discover = std::time::Instant::now();
        let mut taps = Taps::default();
        while RUN.load(Ordering::Acquire) {
            // A pad may also be visible to XInput even though the runner
            // takes its input from SDL. Discover SDL in that case too.
            if active.is_some_and(|slot| slot != SDL_SLOT) && std::time::Instant::now() >= discover {
                crate::sdl_pad::discover();
                discover = std::time::Instant::now() + Duration::from_millis(400);
            }
            let previous = active;
            let next = if let Some(slot) = previous {
                read(slot).map(|p| (slot, p))
            } else {
                (0..=SDL_SLOT).find_map(|slot| read(slot).map(|p| (slot, p)))
            };
            let delay = if next.is_some() { 4 } else { 400 };
            {
                let mut q = LATEST.lock().unwrap_or_else(|e| e.into_inner());
                active = next.map(|(slot, _)| slot);
                let raw = next.map(|(_, p)| p);
                if let (Some(new), Some(old)) = (raw, q.raw)
                    && previous == active
                {
                    q.edges |= new.buttons & !old.buttons;
                } else {
                    q.edges = 0;
                }
                match raw {
                    Some(new) => q.taps |= taps.step(new.buttons, std::time::Instant::now(), previous != active),
                    None => q.taps = 0,
                }
                q.raw = raw;
            }
            if RUN.load(Ordering::Acquire) {
                thread::park_timeout(Duration::from_millis(delay));
            }
        }
    }

    pub(super) fn start() {
        let mut h = THREAD.lock().unwrap_or_else(|e| e.into_inner());
        if h.is_none() {
            RUN.store(true, Ordering::Release);
            *h = thread::Builder::new().name("sixm-pad".into()).spawn(poll).ok();
            if h.is_none() { RUN.store(false, Ordering::Release); }
        }
    }
    pub(super) fn stop() {
        RUN.store(false, Ordering::Release);
        if let Some(h) = THREAD.lock().unwrap_or_else(|e| e.into_inner()).take() {
            h.thread().unpark();
            let _ = h.join();
        }
        crate::sdl_pad::uninstall();
        *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = Frame::default();
        *FRAME.lock().unwrap_or_else(|e| e.into_inner()) = Frame::default();
    }
    pub(super) fn begin_frame() {
        let mut q = LATEST.lock().unwrap_or_else(|e| e.into_inner());
        *FRAME.lock().unwrap_or_else(|e| e.into_inner()) = *q;
        q.edges = 0;
        q.taps = 0;
    }
    pub(super) fn frame() -> Frame {
        *FRAME.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub fn start() {
    #[cfg(windows)]
    physical::start();
}
pub fn stop() {
    #[cfg(windows)]
    physical::stop();
}
pub fn begin_frame() {
    #[cfg(windows)]
    physical::begin_frame();
}
pub fn sample(m: &Mod) -> Option<RawPad> {
    #[cfg(windows)]
    if let Some(p) = physical::frame().raw { return Some(p); }
    #[cfg(windows)]
    if crate::pad_keys::raw_only() { return None; }
    m.pad()
}
/// Whether LB or RB in `mask` was tapped since the last tick: pressed and let
/// go alone, not held for a shortcut. Only for pads sixm reads itself.
pub fn tapped(m: &Mod, mask: u32) -> bool {
    taps(m) & mask != 0
}
/// LB and RB as tapped since the last tick ([`tapped`]).
pub fn taps(m: &Mod) -> u32 {
    #[cfg(windows)]
    {
        let frame = physical::frame();
        if frame.raw.is_some() { return frame.taps; }
    }
    let _ = m;
    0
}
pub fn pressed(m: &Mod, mask: u32) -> bool {
    #[cfg(windows)]
    {
        let frame = physical::frame();
        if frame.raw.is_some() { return frame.edges & mask != 0; }
    }
    #[cfg(windows)]
    if crate::pad_keys::raw_only() { return false; }
    m.pad_pressed(mask)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tap_is_a_shoulder_pressed_and_let_go_alone_and_soon() {
        let t0 = std::time::Instant::now();
        let at = |ms| t0 + std::time::Duration::from_millis(ms);
        let rb = pad::RIGHT_SHOULDER;
        let mut t = Taps::default();
        assert_eq!(t.step(0, at(0), true), 0);
        assert_eq!(t.step(rb, at(10), false), 0);
        assert_eq!(t.step(0, at(90), false), rb, "a tap");
        // Held for a shortcut: R1, then Up, then both let go.
        assert_eq!(t.step(rb, at(100), false), 0);
        assert_eq!(t.step(rb | pad::UP, at(150), false), 0);
        assert_eq!(t.step(rb, at(200), false), 0);
        assert_eq!(t.step(0, at(250), false), 0, "a shortcut is not a tap");
        // Held too long.
        assert_eq!(t.step(rb, at(300), false), 0);
        assert_eq!(t.step(0, at(1000), false), 0);
        // Both shoulders together.
        assert_eq!(t.step(rb | pad::LEFT_SHOULDER, at(1100), false), 0);
        assert_eq!(t.step(0, at(1150), false), 0);
        // Another button down first, then R1.
        assert_eq!(t.step(pad::A, at(1200), false), 0);
        assert_eq!(t.step(pad::A | rb, at(1250), false), 0);
        assert_eq!(t.step(0, at(1300), false), 0);
        // Down already when the pad was found (the menu opened with R1 + Up).
        assert_eq!(t.step(rb, at(1400), true), 0);
        assert_eq!(t.step(0, at(1450), false), 0);
        // And taps work again after.
        assert_eq!(t.step(pad::LEFT_SHOULDER, at(1500), false), 0);
        assert_eq!(t.step(0, at(1550), false), pad::LEFT_SHOULDER);
    }
    use crate::{controller::Navigation, keys::pad_edge_matches};
    use std::time::Instant;

    #[test]
    fn physical_dpad_and_face_buttons_never_alias_in_the_menu() {
        let empty = RawPad { connected: 1, ..RawPad::default() };
        let mapping = [pad::UP,pad::DOWN,pad::LEFT,pad::RIGHT,pad::A,pad::B,pad::X,pad::Y,0,0];
        let mut n = Navigation::default();
        let t = Instant::now();
        n.tick_sample(Some(1), Some(empty), t, mapping, 0, 0);
        let expected = [(0x1, "up"), (0x2, "down"), (0x4, "left"), (0x8, "right"),
                        (0x1000, "accept"), (0x2000, "back"), (0x4000, "secondary"), (0x8000, "tertiary")];
        for (raw, action) in expected {
            // Reproduce a whole physical tap between two SixM frames.
            assert_eq!(n.tick_sample(Some(1), Some(empty), t, mapping, xinput_buttons(raw), 0),Some(action));
        }
        assert!(!pad_edge_matches(0,pad::A,xinput_buttons(0x4)));
        assert!(!pad_edge_matches(0,pad::B,xinput_buttons(0x8)));
        assert_eq!(xinput_buttons(0x100 | 0x4), pad::LEFT_SHOULDER | pad::LEFT);
        assert_eq!(xinput_buttons(0x200 | 0x8), pad::RIGHT_SHOULDER | pad::RIGHT);
    }
}
