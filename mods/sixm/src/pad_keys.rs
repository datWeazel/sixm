//! Keyboard fallback after the runner has seen a pad. Only its output is
//! mixed; the physical reader and all SixM shortcuts stay upstream.
//! No polling OS keys here: key_down is the runner's own snapshot after
//! its settings menu, before it turns off the keyboard stand-in.
use larp_mod_api::{Mod, pad};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::Win32::UI::Input::XboxController::XINPUT_STATE;

const BUTTONS: [(u8, u32); 14] = [
    (27, pad::MENU),
    (9, pad::VIEW),
    (13, pad::A),
    (8, pad::B),
    (38, pad::UP),
    (40, pad::DOWN),
    (37, pad::LEFT),
    (39, pad::RIGHT),
    (b'F', pad::LEFT_STICK),
    (b'H', pad::RIGHT_STICK),
    (b'Q', pad::LEFT_SHOULDER),
    (b'E', pad::RIGHT_SHOULDER),
    (b'X', pad::X),
    (b'Y', pad::Y),
];

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
struct Keys {
    buttons: u32,
    // XInput orientation, SDL axis order. Zero leaves this component alone.
    axes: [i8; 6],
}
const NONE: Keys = Keys {
    buttons: 0,
    axes: [0; 6],
};

fn snapshot(down: impl Fn(u8) -> bool) -> Keys {
    let mut k = NONE;
    for (vk, button) in BUTTONS {
        if down(vk) {
            k.buttons |= button;
        }
    }
    let on = |v| down(v) as i8;
    k.axes = [
        on(b'D') - on(b'A'),
        on(b'W') - on(b'S'),
        on(b'L') - on(b'J'),
        on(b'I') - on(b'K'),
        on(b'Z'),
        on(b'C'),
    ];
    k
}

// Test fixture: virtual-key names or letters, separated by spaces. Never
// log keys, never send input to Windows. No I/O in either pad callback.
fn fixture(s: &str) -> Keys {
    let mut held = [false; 256];
    for token in s.split_ascii_whitespace() {
        let n = match token {
            "ESC" => 27,
            "TAB" => 9,
            "ENTER" => 13,
            "BACKSPACE" => 8,
            "LEFT" => 37,
            "UP" => 38,
            "RIGHT" => 39,
            "DOWN" => 40,
            _ if token.len() == 1 => token.as_bytes()[0].to_ascii_uppercase(),
            _ => return NONE,
        };
        held[n as usize] = true;
    }
    snapshot(|v| held[v as usize])
}

fn sample(m: &Mod) -> Keys {
    static FILE: OnceLock<Option<std::ffi::OsString>> = OnceLock::new();
    if let Some(path) = FILE.get_or_init(|| std::env::var_os("SIXM_TEST_HELD_KEYS")) {
        use std::io::Read;
        let mut buf = String::new();
        return match std::fs::File::open(path).and_then(|f| f.take(513).read_to_string(&mut buf)) {
            Ok(0..=512) => fixture(&buf),
            _ => NONE,
        };
    }
    snapshot(|v| m.key_down(u32::from(v)))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Sdl(usize),
    Xbox(u32),
}

#[derive(Default)]
struct Batch {
    fields: u32,
    keys: Keys,
}
impl Batch {
    fn starts(&self, bit: u32) -> bool {
        self.fields == 0 || self.fields & bit != 0
    }
    fn field(&mut self, bit: u32, keys: Keys) -> Keys {
        // SDL asks once per control. The first repeated control begins a
        // new sweep, independent of button/axis order.
        if self.starts(bit) {
            self.fields = 0;
            self.keys = keys;
        }
        self.fields |= bit;
        self.keys
    }
}

#[derive(Default)]
struct Packet {
    extra: u32,
    last: Keys,
    blocked: bool,
}
impl Packet {
    fn number(&mut self, raw: u32, keys: Keys, blocked: bool) -> u32 {
        if self.last != keys || self.blocked != blocked {
            self.blocked = blocked;
            self.extra = self.extra.wrapping_add(1);
            self.last = keys;
        }
        raw.wrapping_add(self.extra)
    }
}

#[derive(Default)]
struct Mixer {
    used: bool,
    owner: Option<(Source, Instant)>,
    batch: Batch,
    packets: [Packet; 4],
    frame: Option<(usize, Instant, Keys)>,
}
impl Mixer {
    fn release(&mut self) {
        self.frame = None;
        self.batch = Batch::default();
    }
    fn keys(
        &mut self,
        src: Source,
        field: Option<u32>,
        pressed: bool,
        now: Instant,
        front: impl FnOnce(usize, bool) -> bool,
    ) -> Keys {
        // Before the first real press do not elect an idle controller.
        // Afterwards the runner's keyboard fallback remains off even if
        // the used controller is replaced. Do not double on two slots.
        if !self.used && !pressed {
            return NONE;
        }
        if let Some((owner, seen)) = self.owner {
            if now.saturating_duration_since(seen) >= Duration::from_millis(100) {
                self.owner = None;
                self.batch = Batch::default();
            } else if owner != src {
                self.used |= pressed;
                return NONE;
            }
        }
        self.owner = Some((src, now));
        let Some((window, at, current)) = self.frame else {
            self.used |= pressed;
            return NONE;
        };
        if now.saturating_duration_since(at) >= Duration::from_millis(150)
            || !front(window, field.is_none_or(|bit| self.batch.starts(bit)))
        {
            self.release();
            self.used |= pressed;
            return NONE;
        }
        self.used = true;
        match field {
            Some(id) => self.batch.field(id, current),
            None => current,
        }
    }
}

fn state() -> std::sync::MutexGuard<'static, Mixer> {
    static STATE: OnceLock<Mutex<Mixer>> = OnceLock::new();
    STATE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

pub fn release() {
    state().release()
}

// If the physical reader hasn't caught up yet (or lost a pad), never
// interpret the runner's potentially mixed snapshot as a shortcut.
pub fn raw_only() -> bool {
    state().used
}

fn front(window: usize, start: bool) -> bool {
    !crate::game_input::blocked()
        && crate::rig::direct::foreground(window)
        && (!start || !crate::ui::runner_toggle_down())
}

pub fn tick(m: &Mod) {
    let window = sixm_egui::status().window;
    if !front(window, true)
        || crate::console::is_open()
        || crate::menu::is_open()
        || crate::resources::holding_input()
        || crate::resources::resource_typing()
        || crate::nui::captures_game_input()
        || crate::modeswitch::busy()
    {
        release();
        return;
    }
    let keys = sample(m);
    let mut s = state();
    if front(window, false) {
        s.frame = Some((window, Instant::now(), keys));
    } else {
        s.release();
    }
}

fn apply(out: &mut XINPUT_STATE, k: Keys) {
    let p = &mut out.Gamepad;
    for (raw, bit) in crate::pad_source::MAP {
        if k.buttons & bit != 0 {
            p.wButtons |= raw;
        }
    }
    for (i, axis) in [
        &mut p.sThumbLX,
        &mut p.sThumbLY,
        &mut p.sThumbRX,
        &mut p.sThumbRY,
    ]
    .into_iter()
    .enumerate()
    {
        if k.axes[i] != 0 {
            *axis = i16::from(k.axes[i]) * i16::MAX;
        }
    }
    if k.axes[4] != 0 {
        p.bLeftTrigger = 255;
    }
    if k.axes[5] != 0 {
        p.bRightTrigger = 255;
    }
}

fn active(p: &windows_sys::Win32::UI::Input::XboxController::XINPUT_GAMEPAD) -> bool {
    p.wButtons & 0xf3ff != 0
        || p.bLeftTrigger >= 64
        || p.bRightTrigger >= 64
        || [p.sThumbLX, p.sThumbLY, p.sThumbRX, p.sThumbRY]
            .iter()
            .any(|v| v.unsigned_abs() >= 8192)
}

pub fn xbox(slot: u32, out: &mut XINPUT_STATE) {
    if slot >= 4 {
        return;
    }
    let p = &mut out.Gamepad;
    let mut s = state();
    let blocked = crate::game_input::blocked();
    let keys = if blocked {
        *p = Default::default();
        s.release();
        NONE
    } else {
        p.wButtons &= !crate::pad_source::xinput_kept(slot, p.wButtons);
        let pressed = active(p);
        s.keys(Source::Xbox(slot), None, pressed, Instant::now(), front)
    };
    out.dwPacketNumber = s.packets[slot as usize].number(out.dwPacketNumber, keys, blocked);
    apply(out, keys);
}

pub fn disconnected(slot: u32) {
    let mut s = state();
    if s.owner.is_some_and(|(id, _)| id == Source::Xbox(slot)) {
        s.owner = None;
    }
}

pub fn button(id: usize, button: i32, bit: u32, pressed: bool) -> bool {
    if !(0..15).contains(&button) || bit == 0 {
        return pressed;
    }
    let k = state().keys(
        Source::Sdl(id),
        Some(1 << button),
        pressed,
        Instant::now(),
        front,
    );
    pressed || k.buttons & bit != 0
}

fn axis_value(k: Keys, axis: usize, raw: i16) -> i16 {
    let n = i16::from(k.axes[axis]);
    match (n, axis) {
        (0, _) => raw,
        (_, 1 | 3) => -n * i16::MAX,
        _ => n * i16::MAX,
    }
}
pub fn axis(id: usize, axis: i32, raw: i16) -> i16 {
    if !(0..6).contains(&axis) {
        return raw;
    }
    let pressed = if axis < 4 {
        raw.unsigned_abs() >= 8192
    } else {
        raw >= 8192
    };
    let k = state().keys(
        Source::Sdl(id),
        Some(1 << (axis + 16)),
        pressed,
        Instant::now(),
        front,
    );
    axis_value(k, axis as usize, raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn same_layout_and_keys_are_idempotent() {
        let k = fixture("ESC TAB ENTER BACKSPACE LEFT RIGHT UP DOWN Q E F H X Y W D L I Z C");
        assert_eq!(k.buttons, 0x3fff);
        let mut p = XINPUT_STATE::default();
        apply(&mut p, k);
        apply(&mut p, k);
        assert_eq!(p.Gamepad.wButtons, 0xf3ff);
        assert_eq!(p.Gamepad.bLeftTrigger, 255);
        assert_eq!(p.Gamepad.bRightTrigger, 255);
        assert_eq!(p.Gamepad.sThumbRY, 32767);
        assert_eq!(axis_value(k, 1, 0), -32767);
        assert_eq!(axis_value(k, 3, 0), -32767);
        assert_eq!(axis_value(fixture("S J"), 2, 0), -32767);
        assert_eq!(axis_value(fixture("A D"), 0, 425), 425);
        assert_eq!(fixture("T N"), NONE);
        assert_eq!(fixture("X BAD"), NONE);
    }

    #[test]
    fn physical_buttons_and_unrelated_axes_survive() {
        let mut raw = XINPUT_STATE::default();
        raw.Gamepad.wButtons = 0x1000;
        raw.Gamepad.sThumbRX = -555;
        let mut seen = raw;
        apply(&mut seen, fixture("X A W"));
        assert_eq!(seen.Gamepad.wButtons, 0x5000);
        assert_eq!(raw.Gamepad.wButtons, 0x1000);
        assert_eq!(seen.Gamepad.sThumbRX, -555);
        assert_eq!(seen.Gamepad.sThumbLX, -32767);
        assert_eq!(seen.Gamepad.sThumbLY, 32767);
    }

    #[test]
    fn quarter_threshold_and_idle_sdl_sibling() {
        let mut p = XINPUT_STATE::default().Gamepad;
        p.sThumbLY = -8191;
        p.bLeftTrigger = 63;
        assert!(!active(&p));
        p.sThumbLY = -8192;
        assert!(active(&p));
        p.sThumbLY = 0;
        p.bLeftTrigger = 64;
        assert!(active(&p));
        let t = Instant::now();
        let mut m = Mixer {
            frame: Some((42, t, fixture("W"))),
            ..Default::default()
        };
        assert_eq!(m.keys(Source::Sdl(1), Some(1), false, t, |_, _| true), NONE);
        assert_eq!(
            m.keys(Source::Sdl(2), Some(1), true, t, |_, _| true),
            fixture("W")
        );
        assert_eq!(m.keys(Source::Sdl(1), Some(2), true, t, |_, _| true), NONE);
        assert_eq!(m.keys(Source::Xbox(0), None, true, t, |_, _| true), NONE);
    }

    #[test]
    fn packet_tracks_key_edges_without_hardware_change() {
        let mut p = Packet::default();
        for (keys, n) in [("", 7), ("Y", 8), ("Y", 8), ("", 9)] {
            assert_eq!(p.number(7, fixture(keys), false), n);
        }
        assert_eq!(p.number(10, NONE, false), 12);
        assert_eq!(p.number(10, NONE, true), 13);
        assert_eq!(p.number(10, NONE, false), 14);
    }

    #[test]
    fn no_mix_before_pad_use_then_only_one_owner_until_gone() {
        let t = Instant::now();
        let mut m = Mixer {
            frame: Some((42, t, fixture("A"))),
            ..Default::default()
        };
        let a = Source::Xbox(0);
        let b = Source::Xbox(1);
        assert_eq!(m.keys(a, None, false, t, |_, _| true), NONE);
        assert!(m.owner.is_none());
        assert_eq!(m.keys(b, None, true, t, |_, _| true), fixture("A"));
        assert_eq!(m.keys(a, None, true, t, |_, _| true), NONE);
        assert_eq!(m.keys(b, None, false, t, |_, _| true), fixture("A"));
        assert_eq!(
            m.keys(a, None, false, t + Duration::from_millis(101), |_, _| true),
            fixture("A")
        );
    }

    #[test]
    fn settings_gate_clears_snapshot_and_only_samples_toggle_at_sweep_start() {
        let t = Instant::now();
        let mut m = Mixer {
            frame: Some((42, t, fixture("W"))),
            ..Default::default()
        };
        let a = Source::Sdl(2);
        assert_eq!(m.keys(a, Some(1), true, t, |_, start| start), fixture("W"));
        assert_eq!(m.keys(a, Some(2), true, t, |_, start| !start), fixture("W"));
        assert_eq!(m.keys(a, Some(1), true, t, |_, start| !start), NONE);
        assert!(m.frame.is_none());
        assert_eq!(m.keys(a, Some(2), true, t, |_, _| true), NONE);
    }

    #[test]
    fn sdl_sweep_keeps_snapshot_but_never_past_loss_capture_or_stall() {
        let t = Instant::now();
        let mut m = Mixer {
            frame: Some((42, t, fixture("W"))),
            ..Default::default()
        };
        let a = Source::Sdl(10);
        assert_eq!(m.keys(a, Some(1), true, t, |_, _| true), fixture("W"));
        m.frame = Some((42, t, fixture("J")));
        assert_eq!(m.keys(a, Some(2), false, t, |_, _| true), fixture("W"));
        assert_eq!(m.keys(a, Some(1), false, t, |_, _| true), fixture("J"));
        assert_eq!(m.keys(a, Some(2), false, t, |_, _| false), NONE);
        assert_eq!(m.keys(a, Some(4), false, t, |_, _| true), NONE);
        m.frame = Some((42, t, fixture("Y")));
        m.release();
        assert_eq!(m.keys(a, Some(1), false, t, |_, _| true), NONE);
        m.frame = Some((42, t, fixture("H")));
        assert_eq!(
            m.keys(a, Some(1), false, t + Duration::from_millis(151), |_, _| {
                true
            }),
            NONE
        );
    }
}
