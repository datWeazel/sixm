//! Input for captured NUI pages (see the helper's `capture.rs`): while a
//! captured page has the focus, the game window's messages are recorded as
//! they leave its queue (`game_input`'s message hook), and once a frame they
//! go to the helper, which hands them to the page over DevTools.

#[path = "../../../crates/sixm-nui-host/src/input.rs"]
#[allow(dead_code)]
mod input;

pub(crate) use input::InputEvent;
use input::{CharJoin, Queue};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

const WM_CHAR: u32 = 0x0102;
const WM_SYSCHAR: u32 = 0x0106;

/// Recording: a captured page holds the focus.
static ARMED: AtomicBool = AtomicBool::new(false);

/// A view and its generation: where input goes.
type Target = Option<(String, u64)>;

#[derive(Default)]
struct Recorded {
    queue: Queue,
    chars: CharJoin,
    /// The pointer last sent, in the frame's pixels.
    pointer: Option<(i32, i32)>,
    /// Where the last frame's input went.
    target: Target,
}

impl Recorded {
    fn record(&mut self, message: u32, w: usize, l: isize, origin: (i32, i32)) {
        let event = match message {
            WM_CHAR => self
                .chars
                .push(w as u16)
                .map(|text| InputEvent::Char { text }),
            WM_SYSCHAR => self
                .chars
                .push(w as u16)
                .map(|text| InputEvent::SysChar { text }),
            _ => input::from_message(message, w, l).map(|e| to_client(e, origin)),
        };
        if let Some(e) = event {
            self.queue.push(e);
        }
    }

    /// What was recorded for `target`. Recorded before it held the focus,
    /// or for the page before it, it goes nowhere: a page that takes input
    /// again starts with a [`Reset`](InputEvent::Reset), as what it was
    /// handed before may have lost its releases meanwhile.
    fn take_for(&mut self, target: &Target) -> Vec<InputEvent> {
        let events = self.queue.take();
        if self.target != *target {
            self.target = target.clone();
            self.pointer = None;
            return if target.is_some() {
                vec![InputEvent::Reset]
            } else {
                Vec::new()
            };
        }
        if target.is_none() { Vec::new() } else { events }
    }
}

/// Whether the page asked for this: keys with the keyboard, the mouse with
/// the pointer (`SetNuiFocus(keyboard, pointer)`). A reset goes either way.
pub fn wanted(e: &InputEvent, keyboard: bool, pointer: bool) -> bool {
    match e {
        InputEvent::Key { .. } | InputEvent::Char { .. } | InputEvent::SysChar { .. } => keyboard,
        InputEvent::Move { .. } | InputEvent::Button { .. } | InputEvent::Wheel { .. } => pointer,
        InputEvent::Reset => true,
    }
}

static RECORDED: Mutex<Option<Recorded>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Recorded) -> R) -> R {
    let mut held = RECORDED.lock().unwrap_or_else(|e| e.into_inner());
    f(held.get_or_insert_with(Recorded::default))
}

/// Whether input goes to a page: the helper captures pages, one has the
/// focus with the keyboard or the pointer, and no SixM menu covers them.
pub fn forwards(capture: bool, focus: Option<(bool, bool)>, suspended: bool) -> bool {
    capture && !suspended && focus.is_some_and(|(keyboard, pointer)| keyboard || pointer)
}

/// A wheel's point is on the screen: made the window's, whose client area
/// begins at `origin` on the screen.
pub fn to_client(e: InputEvent, origin: (i32, i32)) -> InputEvent {
    match e {
        InputEvent::Wheel { dx, dy, x, y } => InputEvent::Wheel {
            dx,
            dy,
            x: x - origin.0,
            y: y - origin.1,
        },
        other => other,
    }
}

/// A point in the window's client pixels made one in the frame's, where the
/// pages are drawn.
pub fn in_frame(e: InputEvent, client: (i32, i32), frame: (u32, u32)) -> InputEvent {
    let along = |at: i32, client: i32, frame: u32| {
        if client > 0 {
            (i64::from(at) * i64::from(frame) / i64::from(client)) as i32
        } else {
            at
        }
    };
    let (x_of, y_of) = (
        |x| along(x, client.0, frame.0),
        |y| along(y, client.1, frame.1),
    );
    match e {
        InputEvent::Button { button, down, x, y } => InputEvent::Button {
            button,
            down,
            x: x_of(x),
            y: y_of(y),
        },
        InputEvent::Wheel { dx, dy, x, y } => InputEvent::Wheel {
            dx,
            dy,
            x: x_of(x),
            y: y_of(y),
        },
        InputEvent::Move { x, y } => InputEvent::Move {
            x: x_of(x),
            y: y_of(y),
        },
        other => other,
    }
}

/// Whether the message hook records now.
pub fn armed() -> bool {
    ARMED.load(Ordering::Acquire)
}

/// One message leaving the game window's queue, while armed; `origin` is
/// where its client area begins on the screen.
pub fn record(message: u32, w: usize, l: isize, origin: (i32, i32)) {
    with(|r| r.record(message, w, l, origin));
}

/// Where the pointer is (in the frame's pixels), the window's client size
/// and the frame's: what [`flush`] needs for the points it sends.
pub type Placement = (Option<(i32, i32)>, (i32, i32), (u32, u32));

/// Once a frame: arms or disarms recording for the page that has the focus,
/// adds where the pointer is now, and sends what was recorded. `measure`
/// says where the pointer and window are, and is called only while a page
/// takes input. What the helper's pipe cannot take now waits for the next
/// frame.
pub fn flush(measure: impl FnOnce() -> Placement) {
    let target = crate::nui::input_target();
    let (pointer, client, frame) = if target.is_some() {
        measure()
    } else {
        (None, (0, 0), (0, 0))
    };
    if target.is_some() {
        crate::game_input::watch_messages();
    }
    ARMED.store(target.is_some(), Ordering::Release);
    let key = target.as_ref().map(|t| (t.0.clone(), t.1));
    let (recorded, events) = with(|r| {
        let recorded = r.take_for(&key);
        let Some((_, _, keyboard, wants_pointer)) = target else {
            return (recorded, Vec::new());
        };
        let mut events: Vec<_> = recorded
            .iter()
            .filter(|e| wanted(e, keyboard, wants_pointer))
            .map(|e| in_frame(e.clone(), client, frame))
            .collect();
        if wants_pointer
            && let Some((x, y)) = pointer
            && r.pointer != pointer
        {
            r.pointer = pointer;
            events.push(InputEvent::Move { x, y });
        }
        (recorded, events)
    });
    let Some((name, generation, _, _)) = target else {
        return;
    };
    if !events.is_empty() && !crate::nui::send_input(&name, generation, &events) {
        with(|r| {
            r.queue.put_back(recorded);
            r.pointer = None;
        });
    }
}

/// Whether SixM draws the pointer: a captured page with the focus wants one.
pub fn pointer() -> bool {
    armed() && crate::nui::input_target().is_some_and(|(_, _, _, pointer)| pointer)
}

#[cfg(test)]
mod tests {
    use super::input::MouseButton;
    use super::*;

    #[test]
    fn nothing_is_measured_while_no_page_takes_input() {
        flush(|| panic!("the window and pointer were read"));
        assert!(!armed());
    }

    #[test]
    fn input_goes_to_pages_only_while_captured_focused_and_not_suspended() {
        assert!(forwards(true, Some((true, false)), false));
        assert!(
            forwards(true, Some((false, true)), false),
            "a pointer alone is input too"
        );
        assert!(
            !forwards(false, Some((true, true)), false),
            "not captured: the page has its window"
        );
        assert!(!forwards(true, None, false));
        assert!(!forwards(true, Some((false, false)), false));
        assert!(
            !forwards(true, Some((true, true)), true),
            "suspended under a SixM menu"
        );
    }

    #[test]
    fn only_what_the_page_asked_for_goes() {
        let key = InputEvent::Char { text: "a".into() };
        let click = InputEvent::Button {
            button: MouseButton::Left,
            down: true,
            x: 1,
            y: 1,
        };
        let moved = InputEvent::Move { x: 1, y: 1 };
        assert!(wanted(&key, true, false));
        assert!(!wanted(&key, false, true), "a pointer alone takes no keys");
        assert!(wanted(&click, false, true));
        assert!(
            !wanted(&click, true, false),
            "the keyboard alone takes no clicks"
        );
        assert!(!wanted(&moved, true, false));
    }

    #[test]
    fn a_character_typed_with_alt_is_kept_apart() {
        let mut r = Recorded::default();
        r.record(0x0102, 'a' as usize, 0, (0, 0));
        r.record(0x0106, 'b' as usize, 0, (0, 0));
        assert_eq!(
            r.queue.take(),
            vec![
                InputEvent::Char { text: "a".into() },
                InputEvent::SysChar { text: "b".into() }
            ]
        );
    }

    #[test]
    fn a_stretch_of_recording_starts_with_a_reset() {
        let a = Some(("a".to_owned(), 1));
        let b = Some(("b".to_owned(), 1));
        let key = || InputEvent::Char { text: "x".into() };
        let mut r = Recorded::default();
        r.queue.push(key());
        assert_eq!(
            r.take_for(&a),
            vec![InputEvent::Reset],
            "what came before the page had the focus goes, and the page lets go"
        );
        r.queue.push(key());
        assert_eq!(r.take_for(&a), vec![key()]);
        r.queue.push(key());
        assert_eq!(
            r.take_for(&b),
            vec![InputEvent::Reset],
            "meant for the page before"
        );
        r.queue.push(key());
        assert!(r.take_for(&None).is_empty());
        assert!(r.queue.take().is_empty());
    }

    #[test]
    fn a_reset_goes_whatever_the_page_asked_for() {
        assert!(wanted(&InputEvent::Reset, false, true));
        assert!(wanted(&InputEvent::Reset, true, false));
        assert_eq!(
            in_frame(InputEvent::Reset, (100, 100), (200, 200)),
            InputEvent::Reset
        );
    }

    #[test]
    fn wheel_points_are_made_client_relative() {
        let wheel = InputEvent::Wheel {
            dx: 0,
            dy: 120,
            x: 300,
            y: 200,
        };
        assert_eq!(
            to_client(wheel, (100, 50)),
            InputEvent::Wheel {
                dx: 0,
                dy: 120,
                x: 200,
                y: 150
            }
        );
        let key = InputEvent::Char { text: "a".into() };
        assert_eq!(
            to_client(key.clone(), (100, 50)),
            key,
            "only the wheel is on the screen"
        );
    }

    #[test]
    fn points_follow_the_frame_size() {
        let press = InputEvent::Button {
            button: MouseButton::Left,
            down: true,
            x: 640,
            y: 360,
        };
        assert_eq!(
            in_frame(press, (1280, 720), (2560, 1440)),
            InputEvent::Button {
                button: MouseButton::Left,
                down: true,
                x: 1280,
                y: 720
            }
        );
        let wheel = InputEvent::Wheel {
            dx: 0,
            dy: -120,
            x: 10,
            y: 10,
        };
        assert_eq!(
            in_frame(wheel.clone(), (0, 0), (2560, 1440)),
            wheel,
            "no client size: as is"
        );
    }
}
