//! Input for captured views (see `capture.rs`): the window messages the mod
//! sees while a page has the focus, as events that cross the pipe and that
//! the helper hands to the page over DevTools. Shared with the mod, which
//! includes this file; nothing here needs Windows.

use serde_json::{Value, json};
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

impl MouseButton {
    fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Middle => "middle",
            Self::Back => "back",
            Self::Forward => "forward",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        [
            Self::Left,
            Self::Right,
            Self::Middle,
            Self::Back,
            Self::Forward,
        ]
        .into_iter()
        .find(|b| b.name() == name)
    }
}

/// One thing the player did, with points in the game window's client pixels
/// (a wheel's point is on the screen until the mod makes it the window's).
#[derive(Clone, Debug, PartialEq)]
pub enum InputEvent {
    Move {
        x: i32,
        y: i32,
    },
    Button {
        button: MouseButton,
        down: bool,
        x: i32,
        y: i32,
    },
    /// In `WHEEL_DELTA` units: 120 a notch, up and right positive.
    Wheel {
        dx: i32,
        dy: i32,
        x: i32,
        y: i32,
    },
    Key {
        vk: u16,
        scan: u16,
        extended: bool,
        down: bool,
        repeat: bool,
        sys: bool,
    },
    Char {
        text: String,
    },
    /// A character typed with Alt held (`WM_SYSCHAR`): it says which key
    /// was pressed but types nothing, as on Windows.
    SysChar {
        text: String,
    },
    /// What went before is lost: the page lets go of everything it holds.
    Reset,
}

impl InputEvent {
    pub fn to_value(&self) -> Value {
        match self {
            Self::Move { x, y } => json!({"t":"move","x":x,"y":y}),
            Self::Button { button, down, x, y } => {
                json!({"t":"button","button":button.name(),"down":down,"x":x,"y":y})
            }
            Self::Wheel { dx, dy, x, y } => json!({"t":"wheel","dx":dx,"dy":dy,"x":x,"y":y}),
            Self::Key {
                vk,
                scan,
                extended,
                down,
                repeat,
                sys,
            } => json!({"t":"key","vk":vk,
                "scan":scan,"extended":extended,"down":down,"repeat":repeat,"sys":sys}),
            Self::Char { text } => json!({"t":"char","text":text}),
            Self::SysChar { text } => json!({"t":"syschar","text":text}),
            Self::Reset => json!({"t":"reset"}),
        }
    }

    pub fn from_value(v: &Value) -> Option<Self> {
        let int = |k: &str| v[k].as_i64().and_then(|n| i32::try_from(n).ok());
        let word = |k: &str| v[k].as_u64().and_then(|n| u16::try_from(n).ok());
        let flag = |k: &str| v[k].as_bool();
        Some(match v["t"].as_str()? {
            "move" => Self::Move {
                x: int("x")?,
                y: int("y")?,
            },
            "button" => Self::Button {
                button: MouseButton::from_name(v["button"].as_str()?)?,
                down: flag("down")?,
                x: int("x")?,
                y: int("y")?,
            },
            "wheel" => Self::Wheel {
                dx: int("dx")?,
                dy: int("dy")?,
                x: int("x")?,
                y: int("y")?,
            },
            "key" => Self::Key {
                vk: word("vk")?,
                scan: word("scan")?,
                extended: flag("extended")?,
                down: flag("down")?,
                repeat: flag("repeat")?,
                sys: flag("sys")?,
            },
            "char" => Self::Char {
                text: v["text"].as_str()?.to_owned(),
            },
            "syschar" => Self::SysChar {
                text: v["text"].as_str()?.to_owned(),
            },
            "reset" => Self::Reset,
            _ => return None,
        })
    }
}

const WM_KEYDOWN: u32 = 0x0100;
const WM_KEYUP: u32 = 0x0101;
const WM_SYSKEYDOWN: u32 = 0x0104;
const WM_SYSKEYUP: u32 = 0x0105;
const WM_MOUSEWHEEL: u32 = 0x020A;
const WM_MOUSEHWHEEL: u32 = 0x020E;

/// A window message as an input event. Characters (`WM_CHAR`) go through
/// [`CharJoin`] and moves are read once a frame: both give `None` here.
pub fn from_message(message: u32, w: usize, l: isize) -> Option<InputEvent> {
    let point = || {
        (
            (l & 0xFFFF) as u16 as i16 as i32,
            ((l >> 16) & 0xFFFF) as u16 as i16 as i32,
        )
    };
    let high = ((w >> 16) & 0xFFFF) as u16 as i16 as i32;
    let button = |button, down| {
        let (x, y) = point();
        Some(InputEvent::Button { button, down, x, y })
    };
    match message {
        WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP => {
            let down = matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN);
            Some(InputEvent::Key {
                vk: w as u16,
                scan: ((l >> 16) & 0xFF) as u16,
                extended: l & (1 << 24) != 0,
                down,
                repeat: down && l & (1 << 30) != 0,
                sys: matches!(message, WM_SYSKEYDOWN | WM_SYSKEYUP),
            })
        }
        // Down, and down again as a double click when the class asks for those.
        0x0201 | 0x0203 => button(MouseButton::Left, true),
        0x0202 => button(MouseButton::Left, false),
        0x0204 | 0x0206 => button(MouseButton::Right, true),
        0x0205 => button(MouseButton::Right, false),
        0x0207 | 0x0209 => button(MouseButton::Middle, true),
        0x0208 => button(MouseButton::Middle, false),
        0x020B..=0x020D => {
            let which = if high == 2 {
                MouseButton::Forward
            } else {
                MouseButton::Back
            };
            button(which, message != 0x020C)
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            let (x, y) = point();
            let (dx, dy) = if message == WM_MOUSEWHEEL {
                (0, high)
            } else {
                (high, 0)
            };
            Some(InputEvent::Wheel { dx, dy, x, y })
        }
        _ => None,
    }
}

/// Makes text of `WM_CHAR`'s UTF-16 units, pairing surrogates.
#[derive(Default)]
pub struct CharJoin {
    high: Option<u16>,
}

impl CharJoin {
    pub fn push(&mut self, unit: u16) -> Option<String> {
        match unit {
            0xD800..=0xDBFF => {
                self.high = Some(unit);
                None
            }
            0xDC00..=0xDFFF => {
                let high = self.high.take()?;
                char::decode_utf16([high, unit])
                    .next()?
                    .ok()
                    .map(String::from)
            }
            _ => {
                self.high = None;
                char::from_u32(u32::from(unit)).map(String::from)
            }
        }
    }
}

/// What waits for the next frame's send. Bounded: when full, everything in
/// it is dropped for a [`Reset`](InputEvent::Reset), so no release is lost
/// without the page letting go.
#[derive(Default)]
pub struct Queue {
    events: Vec<InputEvent>,
}

impl Queue {
    pub const LIMIT: usize = 512;

    pub fn push(&mut self, e: InputEvent) {
        if let (InputEvent::Move { .. }, Some(last @ InputEvent::Move { .. })) =
            (&e, self.events.last_mut())
        {
            *last = e;
            return;
        }
        if self.events.len() >= Self::LIMIT {
            self.events.clear();
            self.events.push(InputEvent::Reset);
        }
        self.events.push(e);
    }

    pub fn take(&mut self) -> Vec<InputEvent> {
        std::mem::take(&mut self.events)
    }

    /// Events taken but not sent: they go before what came since.
    pub fn put_back(&mut self, events: Vec<InputEvent>) {
        let since = std::mem::take(&mut self.events);
        for e in events.into_iter().chain(since) {
            self.push(e);
        }
    }
}

/// Where a captured view lies in the game's frame, and its CSS pixel size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub at: (i32, i32),
    pub scale: f64,
}

impl View {
    fn css(self, x: i32, y: i32) -> (f64, f64) {
        let scale = if self.scale > 0.0 { self.scale } else { 1.0 };
        (
            f64::from(x - self.at.0) / scale,
            f64::from(y - self.at.1) / scale,
        )
    }
}

/// Where the helper holds a page now: the generation of its own view, or of
/// its frame in the shared view, and whether that view has loaded.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Holder {
    pub own: Option<u64>,
    pub framed: Option<u64>,
    pub stage_ready: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Route {
    Own,
    Stage,
    Nowhere,
}

/// The page that holds the input: the one with the focus, at its current
/// load, in the view that holds that load, with the devices it asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct Hold {
    pub page: String,
    pub generation: u64,
    /// In the shared view, or in a view of its own.
    pub stage: bool,
    pub keyboard: bool,
    pub cursor: bool,
}

impl Hold {
    /// Whether the page takes this: keys with the keyboard, the mouse with
    /// the cursor.
    pub fn takes(&self, e: &InputEvent) -> bool {
        match e {
            InputEvent::Key { .. } | InputEvent::Char { .. } | InputEvent::SysChar { .. } => {
                self.keyboard
            }
            InputEvent::Move { .. } | InputEvent::Button { .. } | InputEvent::Wheel { .. } => {
                self.cursor
            }
            InputEvent::Reset => true,
        }
    }
}

/// Who holds the input now: the page `focus` with the devices it asked
/// for, where `holder` says the helper has it, while `active` (no SixM menu
/// covers the pages and the game's window is in front). Nobody otherwise.
pub fn hold(
    focus: &str,
    holder: Holder,
    keyboard: bool,
    cursor: bool,
    active: bool,
) -> Option<Hold> {
    if focus.is_empty() || !active || !(keyboard || cursor) {
        return None;
    }
    let (generation, stage) = match holder {
        Holder {
            own: Some(generation),
            ..
        } => (generation, false),
        Holder {
            framed: Some(generation),
            stage_ready: true,
            ..
        } => (generation, true),
        _ => return None,
    };
    Some(Hold {
        page: focus.to_owned(),
        generation,
        stage,
        keyboard,
        cursor,
    })
}

/// Which view takes input sent for `page` at `generation`: only the holder,
/// at the load it was sent for.
pub fn route(page: &str, generation: u64, hold: &Option<Hold>) -> Route {
    match hold {
        Some(h) if h.page == page && h.generation == generation => {
            if h.stage {
                Route::Stage
            } else {
                Route::Own
            }
        }
        _ => Route::Nowhere,
    }
}

/// What a page must let go of.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Release {
    pub keys: bool,
    pub buttons: bool,
}

impl Release {
    pub const ALL: Release = Release {
        keys: true,
        buttons: true,
    };
}

/// What the page that held the input (`old`) lets go of now that `new`
/// holds it: everything when another page or load holds it, or nobody,
/// and a device it no longer takes otherwise.
pub fn letting_go(old: &Option<Hold>, new: &Option<Hold>) -> Release {
    match (old, new) {
        (None, _) => Release::default(),
        (Some(o), Some(n))
            if o.page == n.page && o.generation == n.generation && o.stage == n.stage =>
        {
            Release {
                keys: o.keyboard && !n.keyboard,
                buttons: o.cursor && !n.cursor,
            }
        }
        (Some(_), _) => Release::ALL,
    }
}

pub type Call = (&'static str, Value);

/// The most DevTools calls that wait for a page that does not take them.
pub const CALL_LIMIT: usize = 1024;
/// The most keys and buttons a page holds down at once: a press beyond them
/// is not sent, so what is owed stays bounded.
pub const HELD_LIMIT: usize = 256;

/// A key (by its key code and where on the keyboard) or a mouse button.
#[derive(Clone, Debug, PartialEq)]
enum Part {
    Key { vk: u64, code: String },
    Button(String),
}

/// What a call presses (`true`) or lets go of (`false`), if anything.
fn part(c: &Call) -> Option<(Part, bool)> {
    let v = &c.1;
    match (c.0, v["type"].as_str()?) {
        ("Input.dispatchKeyEvent", kind @ ("rawKeyDown" | "keyDown" | "keyUp")) => Some((
            Part::Key {
                vk: v["windowsVirtualKeyCode"].as_u64()?,
                code: v["code"].as_str()?.to_owned(),
            },
            kind != "keyUp",
        )),
        ("Input.dispatchMouseEvent", kind @ ("mousePressed" | "mouseReleased")) => Some((
            Part::Button(v["button"].as_str()?.to_owned()),
            kind == "mousePressed",
        )),
        _ => None,
    }
}

/// Whether a call belongs to a device `what` lets go of.
fn of_device(c: &Call, what: Release) -> bool {
    if c.0 == "Input.dispatchMouseEvent" {
        what.buttons
    } else {
        what.keys
    }
}

/// A loaded document: the page and its load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Doc {
    pub page: String,
    pub generation: u64,
}

/// What a step of a view's sequence is, which says what happens when it
/// fails.
#[derive(Clone, Debug, PartialEq)]
pub enum StepKind {
    /// Changes where input goes: to this document after it, or to none.
    Target(Option<Doc>),
    /// The view's state (a page mounted, removed, shown, placed): sent again
    /// until it takes.
    State,
    /// Sent at most once (a message, a reply): dropped when it fails.
    Once,
}

/// A script that runs in a view in the same sequence as its input.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub js: String,
    pub kind: StepKind,
}

/// How a call to the page ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    Arrived,
    /// Turned down before it ran: it did nothing.
    Refused,
    /// Failed, perhaps after it ran.
    Failed,
}

/// What came back for a call.
pub enum Reply<'a> {
    /// It could not be sent.
    NotSent,
    /// Nothing came back in time.
    TimedOut,
    Done {
        ok: bool,
        json: &'a str,
    },
}

/// How a call ended, from what came back; `step` says it ran a script. A
/// call DevTools turns down as malformed, unknown or with invalid
/// parameters never ran; any other failure may have.
pub fn classify(step: bool, reply: Reply) -> Outcome {
    let (ok, json) = match reply {
        Reply::NotSent => return Outcome::Refused,
        Reply::TimedOut => return Outcome::Failed,
        Reply::Done { ok, json } => (ok, json),
    };
    let v: Value = serde_json::from_str(json).unwrap_or(Value::Null);
    match v["error"]["code"].as_i64() {
        Some(-32700 | -32600 | -32601 | -32602) => Outcome::Refused,
        Some(_) => Outcome::Failed,
        None if !ok || (step && v.get("exceptionDetails").is_some()) => Outcome::Failed,
        None => Outcome::Arrived,
    }
}

/// Why a view's sequence cannot go on.
#[derive(Clone, Debug, PartialEq)]
pub enum Trouble {
    /// A release keeps failing: the document it is owed by.
    Debtor(Option<Doc>),
    /// A step keeps failing, or never came back.
    Step,
}

/// What the shared stage is told of its focus, and where input goes after
/// it: `shown` is the focused page while its frame is visible and it took a
/// device, with whether it took the keyboard. The page keeps its place in
/// the stage without the input, so that nothing moves on Alt-Tab.
pub fn stage_want(
    shown: Option<(&str, bool)>,
    hold: &Option<Hold>,
) -> ((String, bool, bool), Option<Doc>) {
    let Some((page, keyboard)) = shown else {
        return ((String::new(), false, false), None);
    };
    let doc = hold
        .as_ref()
        .filter(|h| h.stage && h.page == page)
        .map(|h| Doc {
            page: h.page.clone(),
            generation: h.generation,
        });
    ((page.to_owned(), keyboard, doc.is_some()), doc)
}

/// A press handed to the page, whose release it is owed.
struct Owed {
    part: Part,
    /// The press, which the release is made from.
    press: Value,
    /// To be let go before anything else is sent.
    due: bool,
    /// The document the press went to.
    doc: Option<Doc>,
}

/// What waits in a view's sequence.
enum Item {
    Input(Call),
    Step(u64, Step),
}

/// What the call on its way is.
enum Sent {
    /// A press; `fresh` when it made a new entry of what is owed.
    Press {
        fresh: bool,
    },
    Release,
    Step(u64, Step),
    Other,
}

struct Sending {
    seq: u64,
    since_ms: u64,
    call: Call,
    sent: Sent,
}

/// A view's sequence: its input calls and steps, sent one at a time so the
/// view sees them in order, and what its pages hold down: a press handed
/// over is owed its release until a release of it arrives. Whatever is
/// lost on the way (calls that did not fit, a device let go) is made good
/// from what is owed, never by choosing which call to keep.
#[derive(Default)]
struct Outbox {
    calls: VecDeque<Item>,
    held: Vec<Owed>,
    sending: Option<Sending>,
    /// A release or step failed: nothing goes until it is tried again.
    stalled: Option<u64>,
    /// Where the last mouse call handed over put the pointer.
    pointer: Option<(Value, Value)>,
    /// The document input goes to, as the last focus step that arrived said.
    target: Option<Doc>,
    /// Failures in a row at the head of the sequence.
    tries: u32,
    /// A step never came back.
    step_lost: bool,
    /// The step at the head failed and waits to be sent again.
    step_failed: bool,
    seq: u64,
    steps: u64,
    now_ms: u64,
}

impl Outbox {
    /// Queues input calls; `false` when they do not fit, and nothing was
    /// queued. Steps take no room.
    fn queue(&mut self, new: Vec<Call>) -> bool {
        let waiting = self
            .calls
            .iter()
            .filter(|i| matches!(i, Item::Input(_)))
            .count();
        if waiting + new.len() > CALL_LIMIT {
            return false;
        }
        self.calls.extend(new.into_iter().map(Item::Input));
        true
    }

    fn step(&mut self, step: Step) -> u64 {
        self.steps += 1;
        self.calls.push_back(Item::Step(self.steps, step));
        self.steps
    }

    /// Drops the input calls not sent yet of the devices `what` names, and
    /// makes what is held of them due to be let go. Steps stay.
    fn let_go(&mut self, what: Release) {
        self.calls.retain(|i| match i {
            Item::Input(c) => !of_device(c, what),
            Item::Step(..) => true,
        });
        for o in &mut self.held {
            let key = matches!(o.part, Part::Key { .. });
            if (key && what.keys) || (!key && what.buttons) {
                o.due = true;
            }
        }
    }

    /// The call to send now: none while one is on its way or a failed one
    /// waits to be tried again. Releases due go first, the last pressed
    /// first.
    fn next(&mut self) -> Option<Call> {
        if self.sending.is_some() || self.stalled.is_some() || self.step_lost {
            return None;
        }
        let (call, sent) = loop {
            if let Some(i) = self.held.iter().rposition(|o| o.due) {
                break (self.release(i), Sent::Release);
            }
            match self.calls.pop_front()? {
                Item::Step(id, step) => {
                    self.step_failed = false;
                    let call = (
                        "Runtime.evaluate",
                        json!({"expression": step.js, "returnByValue": true}),
                    );
                    break (call, Sent::Step(id, step));
                }
                Item::Input(call) => match part(&call) {
                    Some((part, true)) if !self.held.iter().any(|o| o.part == part) => {
                        if self.held.len() >= HELD_LIMIT {
                            continue;
                        }
                        self.held.push(Owed {
                            part,
                            press: call.1.clone(),
                            due: false,
                            doc: self.target.clone(),
                        });
                        break (call, Sent::Press { fresh: true });
                    }
                    Some((_, true)) => break (call, Sent::Press { fresh: false }),
                    Some((_, false)) => break (call, Sent::Release),
                    None => break (call, Sent::Other),
                },
            }
        };
        if call.0 == "Input.dispatchMouseEvent" {
            self.pointer = Some((call.1["x"].clone(), call.1["y"].clone()));
        }
        self.seq += 1;
        self.sending = Some(Sending {
            seq: self.seq,
            since_ms: self.now_ms,
            call: call.clone(),
            sent,
        });
        Some(call)
    }

    /// The call on its way ended so. A press turned down owes nothing; one
    /// that failed may have arrived and stays owed. A release or a state
    /// step that did not arrive stays at the head and holds back what
    /// follows; anything else that did not arrive is dropped. Gives the
    /// step's number when a step arrived.
    fn done(&mut self, outcome: Outcome) -> Option<u64> {
        let s = self.sending.take()?;
        let arrived = outcome == Outcome::Arrived;
        if arrived {
            self.tries = 0;
        }
        match s.sent {
            Sent::Press { fresh: true } if outcome == Outcome::Refused => {
                if let Some((part, _)) = part(&s.call) {
                    self.held.retain(|o| o.part != part);
                }
            }
            Sent::Press { .. } | Sent::Other => {}
            Sent::Release => {
                let at = part(&s.call)
                    .and_then(|(part, _)| self.held.iter().position(|o| o.part == part));
                match (arrived, at) {
                    (true, Some(i)) => {
                        self.held.remove(i);
                    }
                    (false, Some(i)) => {
                        self.held[i].due = true;
                        self.stall();
                    }
                    (_, None) => {}
                }
            }
            Sent::Step(id, step) => {
                if arrived {
                    if let StepKind::Target(doc) = step.kind {
                        self.target = doc;
                    }
                    return Some(id);
                }
                if step.kind != StepKind::Once {
                    self.calls.push_front(Item::Step(id, step));
                    self.step_failed = true;
                    self.stall();
                }
            }
        }
        None
    }

    fn stall(&mut self) {
        self.tries += 1;
        self.stalled = Some(self.now_ms);
    }

    /// Whether a page still has to let go of something.
    fn owes(&self) -> bool {
        self.held.iter().any(|o| o.due)
    }

    fn steps_pending(&self) -> bool {
        self.calls.iter().any(|i| matches!(i, Item::Step(..)))
            || matches!(
                self.sending,
                Some(Sending {
                    sent: Sent::Step(..),
                    ..
                })
            )
    }

    /// What `doc` was owed ends with it.
    fn expire(&mut self, gone: impl Fn(&Option<Doc>) -> bool) {
        self.held.retain(|o| !gone(&o.doc));
        if !self.owes() && !self.step_failed {
            self.stalled = None;
            self.tries = 0;
        }
    }

    fn trouble(&self) -> Option<Trouble> {
        if self.step_lost {
            return Some(Trouble::Step);
        }
        if self.tries < PageInput::TRIES {
            return None;
        }
        if let Some(o) = self.held.iter().rev().find(|o| o.due) {
            return Some(Trouble::Debtor(o.doc.clone()));
        }
        self.step_failed.then_some(Trouble::Step)
    }

    /// The release of `held[i]`, saying what stays down: the modifiers and
    /// buttons of the other entries, at the pointer's last place.
    fn release(&self, i: usize) -> Call {
        let owed = &self.held[i];
        let others = || self.held.iter().enumerate().filter(move |(j, _)| *j != i);
        let modifiers = others().fold(0, |m, (_, o)| match &o.part {
            Part::Key { vk, .. } => m | modifier(*vk as u16),
            Part::Button(_) => m,
        });
        match &owed.part {
            Part::Key { .. } => {
                let mut v = owed.press.clone();
                if let Some(o) = v.as_object_mut() {
                    for k in ["autoRepeat", "commands", "text", "unmodifiedText"] {
                        o.remove(k);
                    }
                }
                v["type"] = json!("keyUp");
                v["modifiers"] = json!(modifiers);
                ("Input.dispatchKeyEvent", v)
            }
            Part::Button(name) => {
                let buttons = others().fold(0, |m, (_, o)| match &o.part {
                    Part::Button(b) => m | MouseButton::from_name(b).map_or(0, button_bit),
                    Part::Key { .. } => m,
                });
                let (x, y) = self
                    .pointer
                    .clone()
                    .unwrap_or_else(|| (owed.press["x"].clone(), owed.press["y"].clone()));
                let count = owed.press["clickCount"].as_u64().unwrap_or(1);
                (
                    "Input.dispatchMouseEvent",
                    json!({"type":"mouseReleased","x":x,"y":y,"button":name,
                        "buttons":buttons,"modifiers":modifiers,"clickCount":count}),
                )
            }
        }
    }
}

/// A view's input: the events turned into calls, and the sequence that
/// hands them over with the view's steps, so that every key or button that
/// went down comes back up.
#[derive(Default)]
pub struct PageInput {
    translator: Translator,
    outbox: Outbox,
}

impl PageInput {
    /// How long a call that failed waits before it is tried again.
    pub const RETRY_MS: u64 = 100;
    /// How long a call may take before it counts as failed.
    pub const WATCHDOG_MS: u64 = 2000;
    /// Failures in a row of one release or step that make it trouble.
    pub const TRIES: u32 = 5;

    /// For a view holding one document: its input goes there from the start.
    pub fn of(doc: Doc) -> Self {
        let mut p = Self::default();
        p.outbox.target = Some(doc);
        p
    }

    /// Takes a batch of events. A [`Reset`](InputEvent::Reset) lets go of
    /// everything before what follows it; a batch too big to wait lets go
    /// of everything and is dropped.
    pub fn input(&mut self, events: &[InputEvent], view: View, now_ms: u64) {
        self.outbox.now_ms = now_ms;
        let mut calls = Vec::new();
        for e in events {
            if *e == InputEvent::Reset {
                calls.clear();
                self.let_go(Release::ALL);
            } else {
                calls.extend(self.translator.translate(e, view, now_ms));
            }
        }
        calls.extend(self.translator.expire(now_ms));
        self.queue(calls);
    }

    fn queue(&mut self, calls: Vec<Call>) {
        if !self.outbox.queue(calls) {
            self.let_go(Release::ALL);
        }
    }

    /// Queues a step after what is queued; gives its number.
    pub fn step(&mut self, step: Step) -> u64 {
        self.outbox.step(step)
    }

    /// Whether a step is queued or on its way.
    pub fn steps_pending(&self) -> bool {
        self.outbox.steps_pending()
    }

    /// Lets go of the keys or buttons the page holds, as `what` says, and
    /// drops their calls not sent yet.
    pub fn let_go(&mut self, what: Release) {
        self.translator.forget(what);
        self.outbox.let_go(what);
    }

    /// Called every pass of the host's loop: sends a key press whose
    /// character did not come, lets a call that failed be tried again after
    /// [`RETRY_MS`](Self::RETRY_MS), and fails a call that did not come back
    /// within [`WATCHDOG_MS`](Self::WATCHDOG_MS). A step that did not come
    /// back is not sent again: it is trouble.
    pub fn tick(&mut self, now_ms: u64) {
        self.outbox.now_ms = now_ms;
        let late = self.translator.expire(now_ms);
        if !late.is_empty() {
            self.queue(late);
        }
        if let Some(since) = self.outbox.stalled
            && now_ms.saturating_sub(since) >= Self::RETRY_MS
        {
            self.outbox.stalled = None;
        }
        let late = self
            .outbox
            .sending
            .as_ref()
            .filter(|s| now_ms.saturating_sub(s.since_ms) >= Self::WATCHDOG_MS)
            .map(|s| matches!(s.sent, Sent::Step(..)));
        match late {
            Some(true) => {
                self.outbox.sending = None;
                self.outbox.step_lost = true;
            }
            Some(false) => {
                self.outbox.done(classify(false, Reply::TimedOut));
            }
            None => {}
        }
    }

    /// The call to send now: none while one is on its way.
    pub fn next(&mut self) -> Option<Call> {
        self.outbox.next()
    }

    /// The number of the call on its way, for [`done_seq`](Self::done_seq).
    pub fn seq(&self) -> u64 {
        self.outbox.sending.as_ref().map_or(0, |s| s.seq)
    }

    /// The call on its way ended so; gives the step's number when a step
    /// arrived.
    pub fn done(&mut self, outcome: Outcome) -> Option<u64> {
        self.outbox.done(outcome)
    }

    /// As [`done`](Self::done), for the call numbered `seq`: an answer that
    /// comes after its call was given up changes nothing.
    pub fn done_seq(&mut self, seq: u64, outcome: Outcome) -> Option<u64> {
        if self.outbox.sending.as_ref().is_some_and(|s| s.seq == seq) {
            self.outbox.done(outcome)
        } else {
            None
        }
    }

    /// Whether the page still has to let go of something.
    pub fn owes(&self) -> bool {
        self.outbox.owes()
    }

    /// What `doc` was owed ends with it: it is gone.
    pub fn expire(&mut self, doc: &Doc) {
        self.outbox.expire(|d| d.as_ref() == Some(doc));
    }

    /// What every document of the view was owed ends with them.
    pub fn expire_all(&mut self) {
        self.outbox.expire(|_| true);
    }

    /// Why the view's sequence cannot go on, if it cannot.
    pub fn trouble(&self) -> Option<Trouble> {
        self.outbox.trouble()
    }
}

/// A button's bit in DevTools' `buttons`.
fn button_bit(b: MouseButton) -> u32 {
    match b {
        MouseButton::Left => 1,
        MouseButton::Right => 2,
        MouseButton::Middle => 4,
        MouseButton::Back => 8,
        MouseButton::Forward => 16,
    }
}

const ALT: u8 = 1;
const CTRL: u8 = 2;
const META: u8 = 4;
const SHIFT: u8 = 8;
/// Two presses of one button within this long and this near are a double click.
const DOUBLE_CLICK_MS: u64 = 500;
const DOUBLE_CLICK_PX: i32 = 4;
/// Chromium's pixels for one notch (`WHEEL_DELTA`) of the wheel.
const NOTCH_PX: f64 = 100.0;

struct Press {
    button: MouseButton,
    at_ms: u64,
    x: i32,
    y: i32,
    count: u32,
}

#[derive(Clone)]
struct HeldKey {
    vk: u16,
    code: &'static str,
    key: String,
}

/// Turns input events into DevTools calls (`Input.dispatchMouseEvent`,
/// `Input.dispatchKeyEvent`), keeping what a page would know: which keys
/// and buttons are down, and how many clicks a press makes.
pub struct Translator {
    keys: Vec<HeldKey>,
    buttons: Vec<MouseButton>,
    last_press: Option<Press>,
    pointer: (i32, i32),
    /// A key press waiting for its character, which says what key it is,
    /// and since when.
    waiting: Option<(InputEvent, &'static str, u64)>,
}

impl Default for Translator {
    fn default() -> Self {
        Self::new()
    }
}

impl Translator {
    pub fn new() -> Self {
        Self {
            keys: Vec::new(),
            buttons: Vec::new(),
            last_press: None,
            pointer: (0, 0),
            waiting: None,
        }
    }

    fn modifiers(&self) -> u8 {
        self.keys.iter().fold(0, |m, k| m | modifier(k.vk))
    }

    fn mask(&self) -> u32 {
        self.buttons.iter().fold(0, |m, b| m | button_bit(*b))
    }

    fn mouse(&self, kind: &str, button: Option<MouseButton>, view: View, count: u32) -> Call {
        let (x, y) = view.css(self.pointer.0, self.pointer.1);
        let button = button
            .or_else(|| self.buttons.first().copied())
            .map_or("none", MouseButton::name);
        let mut v = json!({"type":kind,"x":x,"y":y,"button":button,"buttons":self.mask(),
            "modifiers":self.modifiers()});
        if count > 0 {
            v["clickCount"] = json!(count);
        }
        ("Input.dispatchMouseEvent", v)
    }

    /// How long a key press waits for its character, which may come with
    /// the next frame's input.
    pub const CHAR_WAIT_MS: u64 = 100;

    /// The calls for one event. A key press may wait for the character that
    /// follows it; [`expire`](Self::expire) sends it alone when none came.
    pub fn translate(&mut self, e: &InputEvent, view: View, now_ms: u64) -> Vec<Call> {
        let mut calls = Vec::new();
        if let InputEvent::SysChar { text } = e {
            if let Some((InputEvent::Key { vk, repeat, .. }, code, _)) = self.waiting.take() {
                let key = if typable(text) {
                    text.clone()
                } else {
                    fallback_key(vk, self.modifiers())
                };
                calls.push(self.key_down(vk, code, &key, repeat));
            }
            return calls;
        }
        if let InputEvent::Char { text } = e
            && let Some((InputEvent::Key { vk, repeat, .. }, code, _)) = self.waiting.take()
        {
            let printable = typable(text);
            let key = if printable {
                text.clone()
            } else {
                fallback_key(vk, self.modifiers())
            };
            calls.push(self.key_down(vk, code, &key, repeat));
            if printable {
                calls.push(self.char_call(text, &key, vk, code));
            }
            return calls;
        }
        calls.extend(self.finish());
        match e {
            InputEvent::Move { x, y } => {
                self.pointer = (*x, *y);
                calls.push(self.mouse("mouseMoved", None, view, 0));
            }
            InputEvent::Button {
                button,
                down: true,
                x,
                y,
            } => {
                self.pointer = (*x, *y);
                let count = match &self.last_press {
                    Some(p)
                        if p.button == *button
                            && now_ms.saturating_sub(p.at_ms) <= DOUBLE_CLICK_MS
                            && (p.x - x).abs() <= DOUBLE_CLICK_PX
                            && (p.y - y).abs() <= DOUBLE_CLICK_PX =>
                    {
                        p.count + 1
                    }
                    _ => 1,
                };
                self.last_press = Some(Press {
                    button: *button,
                    at_ms: now_ms,
                    x: *x,
                    y: *y,
                    count,
                });
                if !self.buttons.contains(button) {
                    self.buttons.push(*button);
                }
                calls.push(self.mouse("mousePressed", Some(*button), view, count));
            }
            InputEvent::Button {
                button,
                down: false,
                x,
                y,
            } => {
                self.pointer = (*x, *y);
                self.buttons.retain(|b| b != button);
                let count = self
                    .last_press
                    .as_ref()
                    .filter(|p| p.button == *button)
                    .map_or(1, |p| p.count);
                calls.push(self.mouse("mouseReleased", Some(*button), view, count));
            }
            InputEvent::Wheel { dx, dy, x, y } => {
                self.pointer = (*x, *y);
                let mut call = self.mouse("mouseWheel", None, view, 0);
                call.1["deltaX"] = json!(f64::from(*dx) / 120.0 * NOTCH_PX);
                call.1["deltaY"] = json!(-f64::from(*dy) / 120.0 * NOTCH_PX);
                calls.push(call);
            }
            InputEvent::Key {
                vk,
                scan,
                extended,
                down,
                repeat,
                ..
            } => {
                let code = code_of(*scan, *extended);
                if !*down {
                    let held = self.keys.iter().position(|k| k.vk == *vk && k.code == code);
                    let key = held.map_or_else(
                        || fallback_key(*vk, self.modifiers()),
                        |i| self.keys[i].key.clone(),
                    );
                    if let Some(i) = held {
                        self.keys.remove(i);
                    }
                    calls.push(self.key_call("keyUp", *vk, code, &key));
                } else if let Some(name) = named_key(*vk) {
                    calls.push(self.key_down(*vk, code, name, *repeat));
                } else {
                    // Its character, if any, follows at once: that says the key.
                    self.waiting = Some((e.clone(), code, now_ms));
                }
            }
            InputEvent::Char { text } => {
                // Without a key press before it (Alt codes, say): typed as it is.
                if typable(text) {
                    calls.push(self.char_call(text, text, 0, ""));
                }
            }
            InputEvent::SysChar { .. } | InputEvent::Reset => {}
        }
        calls
    }

    /// A key press that waited [`CHAR_WAIT_MS`](Self::CHAR_WAIT_MS) for its
    /// character, sent without one.
    pub fn expire(&mut self, now_ms: u64) -> Vec<Call> {
        match self.waiting {
            Some((_, _, since)) if now_ms.saturating_sub(since) >= Self::CHAR_WAIT_MS => {
                self.finish()
            }
            _ => Vec::new(),
        }
    }

    /// A key press still waiting for a character, sent without one.
    pub fn finish(&mut self) -> Vec<Call> {
        match self.waiting.take() {
            Some((InputEvent::Key { vk, repeat, .. }, code, _)) => {
                let key = fallback_key(vk, self.modifiers());
                vec![self.key_down(vk, code, &key, repeat)]
            }
            _ => Vec::new(),
        }
    }

    fn key_down(&mut self, vk: u16, code: &'static str, key: &str, repeat: bool) -> Call {
        if !self.keys.iter().any(|k| k.vk == vk && k.code == code) {
            self.keys.push(HeldKey {
                vk,
                code,
                key: key.to_owned(),
            });
        }
        let mut call = self.key_call("rawKeyDown", vk, code, key);
        call.1["autoRepeat"] = json!(repeat);
        let m = self.modifiers();
        if m & CTRL != 0
            && m & ALT == 0
            && let Some(command) = command(vk)
        {
            call.1["commands"] = json!([command]);
        }
        call
    }

    fn key_call(&self, kind: &str, vk: u16, code: &str, key: &str) -> Call {
        let mut v = json!({"type":kind,"modifiers":self.modifiers(),"windowsVirtualKeyCode":vk,
            "nativeVirtualKeyCode":vk,"code":code,"key":key});
        if code.starts_with("Numpad") {
            v["isKeypad"] = json!(true);
            v["location"] = json!(3);
        } else if code.ends_with("Left") && modifier(vk) != 0 {
            v["location"] = json!(1);
        } else if code.ends_with("Right") && modifier(vk) != 0 {
            v["location"] = json!(2);
        }
        ("Input.dispatchKeyEvent", v)
    }

    fn char_call(&self, text: &str, key: &str, vk: u16, code: &str) -> Call {
        let mut m = self.modifiers();
        // AltGr comes as Ctrl and Alt: what it types is no shortcut.
        if m & CTRL != 0 && m & ALT != 0 {
            m &= !(CTRL | ALT);
        }
        let mut call = self.key_call("char", vk, code, key);
        call.1["text"] = json!(text);
        call.1["unmodifiedText"] = json!(text);
        call.1["modifiers"] = json!(m);
        call
    }

    /// Forgets the keys or buttons it held, as `what` says: the page lets
    /// go of them by what it was handed.
    pub fn forget(&mut self, what: Release) {
        if what.keys {
            self.waiting = None;
            self.keys.clear();
        }
        if what.buttons {
            self.buttons.clear();
        }
    }
}

/// Text that types something: not a control character, except Enter's return.
fn typable(text: &str) -> bool {
    !text.is_empty() && (text == "\r" || !text.chars().any(char::is_control))
}

fn modifier(vk: u16) -> u8 {
    match vk {
        0x10 | 0xA0 | 0xA1 => SHIFT,
        0x11 | 0xA2 | 0xA3 => CTRL,
        0x12 | 0xA4 | 0xA5 => ALT,
        0x5B | 0x5C => META,
        _ => 0,
    }
}

/// The editing command a Ctrl shortcut runs in a text field.
fn command(vk: u16) -> Option<&'static str> {
    Some(match vk {
        0x41 => "selectAll",
        0x43 => "copy",
        0x56 => "paste",
        0x58 => "cut",
        0x5A => "undo",
        0x59 => "redo",
        _ => return None,
    })
}

/// `KeyboardEvent.key` of keys that type nothing.
fn named_key(vk: u16) -> Option<&'static str> {
    Some(match vk {
        0x08 => "Backspace",
        0x09 => "Tab",
        0x0D => "Enter",
        0x10 | 0xA0 | 0xA1 => "Shift",
        0x11 | 0xA2 | 0xA3 => "Control",
        0x12 | 0xA4 | 0xA5 => "Alt",
        0x13 => "Pause",
        0x14 => "CapsLock",
        0x1B => "Escape",
        0x21 => "PageUp",
        0x22 => "PageDown",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "ArrowLeft",
        0x26 => "ArrowUp",
        0x27 => "ArrowRight",
        0x28 => "ArrowDown",
        0x2C => "PrintScreen",
        0x2D => "Insert",
        0x2E => "Delete",
        0x5B | 0x5C => "Meta",
        0x5D => "ContextMenu",
        0x70..=0x87 => return FUNCTION_KEYS.get(usize::from(vk - 0x70)).copied(),
        0x90 => "NumLock",
        0x91 => "ScrollLock",
        _ => return None,
    })
}

const FUNCTION_KEYS: [&str; 24] = [
    "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "F13", "F14", "F15",
    "F16", "F17", "F18", "F19", "F20", "F21", "F22", "F23", "F24",
];

/// The key of a press no character came with (Ctrl+V, say): letters and
/// digits by their code, the rest unknown.
fn fallback_key(vk: u16, modifiers: u8) -> String {
    match vk {
        0x41..=0x5A => {
            let c = char::from(vk as u8);
            if modifiers & SHIFT != 0 {
                c.to_string()
            } else {
                c.to_ascii_lowercase().to_string()
            }
        }
        0x30..=0x39 => char::from(vk as u8).to_string(),
        0x20 => " ".into(),
        _ => named_key(vk).unwrap_or("Unidentified").into(),
    }
}

/// `KeyboardEvent.code` of a scan code (set 1), as on a US keyboard.
fn code_of(scan: u16, extended: bool) -> &'static str {
    if extended {
        return match scan {
            0x1C => "NumpadEnter",
            0x1D => "ControlRight",
            0x35 => "NumpadDivide",
            0x37 => "PrintScreen",
            0x38 => "AltRight",
            0x47 => "Home",
            0x48 => "ArrowUp",
            0x49 => "PageUp",
            0x4B => "ArrowLeft",
            0x4D => "ArrowRight",
            0x4F => "End",
            0x50 => "ArrowDown",
            0x51 => "PageDown",
            0x52 => "Insert",
            0x53 => "Delete",
            0x5B => "MetaLeft",
            0x5C => "MetaRight",
            0x5D => "ContextMenu",
            _ => "",
        };
    }
    const ROW: [&str; 0x59] = [
        "",
        "Escape",
        "Digit1",
        "Digit2",
        "Digit3",
        "Digit4",
        "Digit5",
        "Digit6",
        "Digit7",
        "Digit8",
        "Digit9",
        "Digit0",
        "Minus",
        "Equal",
        "Backspace",
        "Tab",
        "KeyQ",
        "KeyW",
        "KeyE",
        "KeyR",
        "KeyT",
        "KeyY",
        "KeyU",
        "KeyI",
        "KeyO",
        "KeyP",
        "BracketLeft",
        "BracketRight",
        "Enter",
        "ControlLeft",
        "KeyA",
        "KeyS",
        "KeyD",
        "KeyF",
        "KeyG",
        "KeyH",
        "KeyJ",
        "KeyK",
        "KeyL",
        "Semicolon",
        "Quote",
        "Backquote",
        "ShiftLeft",
        "Backslash",
        "KeyZ",
        "KeyX",
        "KeyC",
        "KeyV",
        "KeyB",
        "KeyN",
        "KeyM",
        "Comma",
        "Period",
        "Slash",
        "ShiftRight",
        "NumpadMultiply",
        "AltLeft",
        "Space",
        "CapsLock",
        "F1",
        "F2",
        "F3",
        "F4",
        "F5",
        "F6",
        "F7",
        "F8",
        "F9",
        "F10",
        "NumLock",
        "ScrollLock",
        "Numpad7",
        "Numpad8",
        "Numpad9",
        "NumpadSubtract",
        "Numpad4",
        "Numpad5",
        "Numpad6",
        "NumpadAdd",
        "Numpad1",
        "Numpad2",
        "Numpad3",
        "Numpad0",
        "NumpadDecimal",
        "",
        "",
        "IntlBackslash",
        "F11",
        "F12",
    ];
    ROW.get(usize::from(scan)).copied().unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_down_carries_code_scan_and_repeat() {
        assert_eq!(
            from_message(0x0100, 0x41, 0x401E_0001),
            Some(InputEvent::Key {
                vk: 0x41,
                scan: 0x1E,
                extended: false,
                down: true,
                repeat: true,
                sys: false
            })
        );
    }

    #[test]
    fn extended_keys_are_marked() {
        let Some(InputEvent::Key { extended, vk, .. }) = from_message(0x0100, 0x27, 0x014D_0001)
        else {
            panic!("a key");
        };
        assert!(extended);
        assert_eq!(vk, 0x27);
    }

    #[test]
    fn syskey_up_is_a_sys_release() {
        assert_eq!(
            from_message(0x0105, 0x12, 0xC038_0001u32 as i32 as isize),
            Some(InputEvent::Key {
                vk: 0x12,
                scan: 0x38,
                extended: false,
                down: false,
                repeat: false,
                sys: true
            })
        );
    }

    #[test]
    fn buttons_and_wheel_carry_the_point() {
        assert_eq!(
            from_message(0x0201, 1, (40 << 16) | 30),
            Some(InputEvent::Button {
                button: MouseButton::Left,
                down: true,
                x: 30,
                y: 40
            })
        );
        let Some(InputEvent::Button { button, down, .. }) = from_message(0x020C, 2 << 16, 0) else {
            panic!("a button");
        };
        assert_eq!((button, down), (MouseButton::Forward, false));
        assert_eq!(
            from_message(0x020A, ((-120i16) as u16 as usize) << 16, (200 << 16) | 100),
            Some(InputEvent::Wheel {
                dx: 0,
                dy: -120,
                x: 100,
                y: 200
            })
        );
    }

    #[test]
    fn a_double_click_message_is_a_press() {
        let Some(InputEvent::Button { button, down, .. }) = from_message(0x0203, 1, 0) else {
            panic!("a button");
        };
        assert_eq!((button, down), (MouseButton::Left, true));
    }

    #[test]
    fn other_messages_are_none() {
        assert_eq!(
            from_message(0x0102, 0x61, 0),
            None,
            "WM_CHAR goes through CharJoin"
        );
        assert_eq!(
            from_message(0x0200, 0, 0),
            None,
            "moves are read once a frame"
        );
    }

    #[test]
    fn surrogates_are_joined() {
        let mut join = CharJoin::default();
        assert_eq!(join.push(0xD83D), None);
        assert_eq!(join.push(0xDE00).as_deref(), Some("😀"));
        assert_eq!(join.push(0x00FC).as_deref(), Some("ü"));
        assert_eq!(join.push(0xDE00), None, "a lone low half is dropped");
    }

    #[test]
    fn moves_in_a_row_become_one() {
        let mut queue = Queue::default();
        queue.push(InputEvent::Move { x: 1, y: 1 });
        queue.push(InputEvent::Move { x: 2, y: 2 });
        queue.push(InputEvent::Move { x: 3, y: 4 });
        assert_eq!(queue.take(), vec![InputEvent::Move { x: 3, y: 4 }]);
    }

    #[test]
    fn events_survive_the_pipe() {
        let events = vec![
            InputEvent::Move { x: -5, y: 7 },
            InputEvent::Button {
                button: MouseButton::Back,
                down: true,
                x: 1,
                y: 2,
            },
            InputEvent::Wheel {
                dx: 120,
                dy: 0,
                x: 3,
                y: 4,
            },
            key(0x41),
            InputEvent::Char {
                text: "Grüße 😀".into(),
            },
            InputEvent::Reset,
        ];
        let back: Vec<_> = events
            .iter()
            .map(|e| InputEvent::from_value(&e.to_value()))
            .collect();
        assert_eq!(back, events.into_iter().map(Some).collect::<Vec<_>>());
        assert_eq!(
            InputEvent::from_value(&serde_json::json!({"t":"nonsense"})),
            None
        );
    }

    // DevTools ------------------------------------------------------------

    const PLAIN: View = View {
        at: (0, 0),
        scale: 1.0,
    };

    fn key_ev(vk: u16, scan: u16, extended: bool, down: bool) -> InputEvent {
        InputEvent::Key {
            vk,
            scan,
            extended,
            down,
            repeat: false,
            sys: false,
        }
    }

    fn text(t: &str) -> InputEvent {
        InputEvent::Char { text: t.into() }
    }

    const KEYS: Release = Release {
        keys: true,
        buttons: false,
    };
    const BUTTONS: Release = Release {
        keys: false,
        buttons: true,
    };

    /// Every call the page takes now, each one arriving.
    fn drain(p: &mut PageInput) -> Vec<Call> {
        let mut out = Vec::new();
        while let Some(c) = p.next() {
            p.done(Outcome::Arrived);
            out.push(c);
        }
        out
    }

    fn kinds(calls: &[Call]) -> Vec<String> {
        calls
            .iter()
            .map(|c| c.1["type"].as_str().unwrap_or("").to_owned())
            .collect()
    }

    fn press_a() -> [InputEvent; 2] {
        [key_ev(0x41, 0x1E, false, true), text("a")]
    }

    fn a_up() -> InputEvent {
        key_ev(0x41, 0x1E, false, false)
    }

    fn f5(down: bool) -> InputEvent {
        key_ev(0x74, 0x3F, false, down)
    }

    fn wheel() -> InputEvent {
        InputEvent::Wheel {
            dx: 0,
            dy: 120,
            x: 1,
            y: 1,
        }
    }

    fn holding_a() -> PageInput {
        let mut p = PageInput::default();
        p.input(&press_a(), PLAIN, 0);
        drain(&mut p);
        p
    }

    /// Every call for these events, the batch finished.
    fn run(
        tr: &mut Translator,
        events: &[InputEvent],
        view: View,
        now: u64,
    ) -> Vec<(&'static str, Value)> {
        let mut calls: Vec<_> = events
            .iter()
            .flat_map(|e| tr.translate(e, view, now))
            .collect();
        calls.extend(tr.finish());
        calls
    }

    #[test]
    fn mouse_points_are_view_relative_css_pixels() {
        let mut tr = Translator::new();
        let view = View {
            at: (0, 300),
            scale: 1.5,
        };
        let press = InputEvent::Button {
            button: MouseButton::Left,
            down: true,
            x: 150,
            y: 330,
        };
        let calls = run(&mut tr, &[press], view, 0);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "Input.dispatchMouseEvent");
        assert_eq!(
            calls[0].1,
            json!({"type":"mousePressed","x":100.0,"y":20.0,"button":"left","buttons":1,
                "clickCount":1,"modifiers":0})
        );
    }

    fn clicks(calls: &[(&'static str, Value)]) -> Vec<i64> {
        calls
            .iter()
            .filter(|c| c.1["type"] == "mousePressed")
            .map(|c| c.1["clickCount"].as_i64().unwrap())
            .collect()
    }

    #[test]
    fn a_second_click_soon_and_near_is_a_double_click() {
        let mut tr = Translator::new();
        let at = |down, x| InputEvent::Button {
            button: MouseButton::Left,
            down,
            x,
            y: 10,
        };
        let mut calls = run(&mut tr, &[at(true, 10), at(false, 10)], PLAIN, 0);
        calls.extend(run(&mut tr, &[at(true, 12)], PLAIN, 200));
        calls.extend(run(&mut tr, &[at(false, 12)], PLAIN, 250));
        assert_eq!(
            calls.last().unwrap().1["clickCount"],
            2,
            "the release counts too"
        );
        calls.extend(run(&mut tr, &[at(true, 12), at(false, 12)], PLAIN, 900));
        calls.extend(run(&mut tr, &[at(true, 40), at(false, 40)], PLAIN, 950));
        assert_eq!(
            clicks(&calls),
            vec![1, 2, 1, 1],
            "late, then far, starts again"
        );
    }

    #[test]
    fn wheel_becomes_pixels() {
        let mut tr = Translator::new();
        let calls = run(
            &mut tr,
            &[InputEvent::Wheel {
                dx: 0,
                dy: -120,
                x: 5,
                y: 6,
            }],
            PLAIN,
            0,
        );
        assert_eq!(calls[0].1["type"], "mouseWheel");
        assert_eq!(
            calls[0].1["deltaY"], 100.0,
            "a notch down scrolls 100 px down"
        );
        assert_eq!(calls[0].1["deltaX"], 0.0);
        assert_eq!(
            (calls[0].1["x"].as_f64(), calls[0].1["y"].as_f64()),
            (Some(5.0), Some(6.0))
        );
    }

    #[test]
    fn a_move_with_a_button_held_says_so() {
        let mut tr = Translator::new();
        let press = InputEvent::Button {
            button: MouseButton::Left,
            down: true,
            x: 1,
            y: 1,
        };
        let calls = run(&mut tr, &[press, InputEvent::Move { x: 9, y: 9 }], PLAIN, 0);
        assert_eq!(calls[1].1["type"], "mouseMoved");
        assert_eq!(calls[1].1["button"], "left");
        assert_eq!(calls[1].1["buttons"], 1);
    }

    #[test]
    fn a_key_press_is_raw_down_char_up() {
        let mut tr = Translator::new();
        let calls = run(
            &mut tr,
            &[
                key_ev(0x41, 0x1E, false, true),
                text("a"),
                key_ev(0x41, 0x1E, false, false),
            ],
            PLAIN,
            0,
        );
        let types: Vec<_> = calls
            .iter()
            .map(|c| c.1["type"].as_str().unwrap())
            .collect();
        assert_eq!(types, ["rawKeyDown", "char", "keyUp"]);
        assert!(calls.iter().all(|c| c.0 == "Input.dispatchKeyEvent"));
        for (_, v) in &calls {
            assert_eq!(v["key"], "a");
            assert_eq!(v["code"], "KeyA");
            assert_eq!(v["windowsVirtualKeyCode"], 65);
        }
        assert_eq!(calls[1].1["text"], "a");
    }

    #[test]
    fn a_letter_from_another_layout_keeps_its_character() {
        // German ü: VK_OEM_1 on the US [ key.
        let mut tr = Translator::new();
        let calls = run(
            &mut tr,
            &[key_ev(0xBA, 0x1A, false, true), text("ü")],
            PLAIN,
            0,
        );
        assert_eq!(calls[0].1["key"], "ü");
        assert_eq!(calls[0].1["code"], "BracketLeft");
        assert_eq!(calls[1].1["text"], "ü");
    }

    #[test]
    fn named_keys_have_their_key_and_code() {
        let cases: [(u16, u16, bool, &str, &str); 10] = [
            (0x0D, 0x1C, false, "Enter", "Enter"),
            (0x1B, 0x01, false, "Escape", "Escape"),
            (0x08, 0x0E, false, "Backspace", "Backspace"),
            (0x09, 0x0F, false, "Tab", "Tab"),
            (0x25, 0x4B, true, "ArrowLeft", "ArrowLeft"),
            (0x28, 0x50, true, "ArrowDown", "ArrowDown"),
            (0x2E, 0x53, true, "Delete", "Delete"),
            (0x24, 0x47, true, "Home", "Home"),
            (0x23, 0x4F, true, "End", "End"),
            (0x70, 0x3B, false, "F1", "F1"),
        ];
        for (vk, scan, extended, key, code) in cases {
            let mut tr = Translator::new();
            let calls = run(&mut tr, &[key_ev(vk, scan, extended, true)], PLAIN, 0);
            assert_eq!(calls.len(), 1, "{key}");
            assert_eq!(
                (calls[0].1["key"].as_str(), calls[0].1["code"].as_str()),
                (Some(key), Some(code))
            );
        }
    }

    #[test]
    fn enter_types_a_return_and_other_control_characters_type_nothing() {
        let mut tr = Translator::new();
        let calls = run(
            &mut tr,
            &[key_ev(0x0D, 0x1C, false, true), text("\r")],
            PLAIN,
            0,
        );
        assert_eq!(calls[1].1["type"], "char");
        assert_eq!(calls[1].1["text"], "\r");
        let calls = run(
            &mut tr,
            &[key_ev(0x08, 0x0E, false, true), text("\u{8}")],
            PLAIN,
            0,
        );
        assert_eq!(calls.len(), 1, "no char for a backspace");
    }

    #[test]
    fn shift_and_ctrl_set_modifiers() {
        let mut tr = Translator::new();
        let calls = run(
            &mut tr,
            &[
                key_ev(0x10, 0x2A, false, true),
                key_ev(0x41, 0x1E, false, true),
                text("A"),
            ],
            PLAIN,
            0,
        );
        assert_eq!(calls[1].1["modifiers"], 8);
        assert_eq!(calls[1].1["key"], "A");
        let calls = run(
            &mut tr,
            &[
                key_ev(0x10, 0x2A, false, false),
                key_ev(0x11, 0x1D, false, true),
            ],
            PLAIN,
            0,
        );
        assert_eq!(calls[1].1["modifiers"], 2, "shift up, ctrl down");
    }

    #[test]
    fn ctrl_v_runs_paste() {
        let mut tr = Translator::new();
        let calls = run(
            &mut tr,
            &[
                key_ev(0x11, 0x1D, false, true),
                key_ev(0x56, 0x2F, false, true),
                text("\u{16}"),
            ],
            PLAIN,
            0,
        );
        assert_eq!(calls.len(), 2, "the control character types nothing");
        assert_eq!(calls[1].1["type"], "rawKeyDown");
        assert_eq!(calls[1].1["key"], "v");
        assert_eq!(calls[1].1["commands"], json!(["paste"]));
    }

    #[test]
    fn altgr_types_its_character_and_runs_no_command() {
        let mut tr = Translator::new();
        let calls = run(
            &mut tr,
            &[
                key_ev(0x11, 0x1D, false, true),
                key_ev(0x12, 0x38, true, true),
                key_ev(0x51, 0x10, false, true),
                text("@"),
            ],
            PLAIN,
            0,
        );
        assert!(calls.iter().all(|c| c.1.get("commands").is_none()));
        let typed = calls
            .iter()
            .find(|c| c.1["type"] == "char")
            .expect("a char");
        assert_eq!(typed.1["text"], "@");
        assert_eq!(typed.1["modifiers"], 0, "AltGr is no shortcut");
    }

    #[test]
    fn held_keys_are_released_when_focus_moves() {
        let mut p = PageInput::default();
        let press = InputEvent::Button {
            button: MouseButton::Left,
            down: true,
            x: 3,
            y: 4,
        };
        p.input(
            &[key_ev(0x57, 0x11, false, true), text("w"), press],
            PLAIN,
            0,
        );
        drain(&mut p);
        p.let_go(Release::ALL);
        let calls = drain(&mut p);
        let mut sorted = kinds(&calls);
        sorted.sort();
        assert_eq!(sorted, ["keyUp", "mouseReleased"]);
        let up = calls.iter().find(|c| c.1["type"] == "keyUp").unwrap();
        assert_eq!(
            (up.1["code"].as_str(), up.1["key"].as_str()),
            (Some("KeyW"), Some("w"))
        );
        p.let_go(Release::ALL);
        assert!(drain(&mut p).is_empty(), "nothing is held any more");
    }

    #[test]
    fn a_held_key_repeats() {
        let mut tr = Translator::new();
        let held = InputEvent::Key {
            vk: 0x45,
            scan: 0x12,
            extended: false,
            down: true,
            repeat: true,
            sys: false,
        };
        let first = run(
            &mut tr,
            &[key_ev(0x45, 0x12, false, true), text("e")],
            PLAIN,
            0,
        );
        assert_eq!(first[0].1["autoRepeat"], false);
        let again = run(&mut tr, &[held, text("e")], PLAIN, 30);
        assert_eq!(again[0].1["type"], "rawKeyDown");
        assert_eq!(again[0].1["autoRepeat"], true);
    }

    fn doc(page: &str) -> Doc {
        Doc {
            page: page.into(),
            generation: 1,
        }
    }

    fn target(page: Option<&str>) -> Step {
        Step {
            js: format!("focus({page:?})"),
            kind: StepKind::Target(page.map(doc)),
        }
    }

    fn state(js: &str) -> Step {
        Step {
            js: js.into(),
            kind: StepKind::State,
        }
    }

    /// Input that goes to page `page`, as a confirmed focus step said.
    fn at(page: &str) -> PageInput {
        let mut p = PageInput::default();
        p.step(target(Some(page)));
        drain(&mut p);
        p
    }

    fn script(c: &Call) -> &str {
        c.1["expression"].as_str().unwrap_or("")
    }

    #[test]
    fn the_outcome_of_a_call_is_read_from_its_reply() {
        let done = |ok, json| Reply::Done { ok, json };
        let refused = |code: i64| format!(r#"{{"error":{{"code":{code},"message":"x"}}}}"#);
        let (e32602, e32601, e32000) = (refused(-32602), refused(-32601), refused(-32000));
        assert_eq!(classify(false, done(false, &e32602)), Outcome::Refused);
        assert_eq!(classify(false, done(false, &e32601)), Outcome::Refused);
        assert_eq!(classify(false, Reply::NotSent), Outcome::Refused);
        assert_eq!(classify(false, done(false, "")), Outcome::Failed);
        assert_eq!(classify(false, done(false, &e32000)), Outcome::Failed);
        assert_eq!(classify(false, Reply::TimedOut), Outcome::Failed);
        assert_eq!(classify(false, done(true, "{}")), Outcome::Arrived);
        let thrown = r#"{"result":{"type":"object"},"exceptionDetails":{}}"#;
        assert_eq!(classify(true, done(true, thrown)), Outcome::Failed);
        assert_eq!(classify(false, done(true, thrown)), Outcome::Arrived);
    }

    #[test]
    fn a_press_turned_down_owes_nothing() {
        let mut p = PageInput::default();
        p.input(&[f5(true)], PLAIN, 0);
        assert_eq!(p.next().unwrap().1["type"], "rawKeyDown");
        p.done(Outcome::Refused);
        p.let_go(KEYS);
        assert_eq!(p.next(), None);
    }

    #[test]
    fn a_press_that_may_have_arrived_stays_owed() {
        let mut p = PageInput::default();
        p.input(&[f5(true)], PLAIN, 0);
        assert!(p.next().is_some());
        p.done(Outcome::Failed);
        p.let_go(KEYS);
        let mut now = 0;
        for _ in 0..10 {
            let up = p.next().unwrap();
            assert_eq!(
                (up.1["type"].as_str(), up.1["code"].as_str()),
                (Some("keyUp"), Some("F5"))
            );
            p.done(Outcome::Failed);
            now += PageInput::RETRY_MS;
            p.tick(now);
        }
        assert!(p.owes(), "never given up");
    }

    #[test]
    fn a_repeat_turned_down_keeps_the_key_owed() {
        let mut p = PageInput::default();
        p.input(&[f5(true)], PLAIN, 0);
        assert!(p.next().is_some());
        p.done(Outcome::Arrived);
        let repeat = InputEvent::Key {
            vk: 0x74,
            scan: 0x3F,
            extended: false,
            down: true,
            repeat: true,
            sys: false,
        };
        p.input(&[repeat], PLAIN, 0);
        assert_eq!(p.next().unwrap().1["autoRepeat"], true);
        p.done(Outcome::Refused);
        p.let_go(KEYS);
        assert_eq!(kinds(&drain(&mut p)), ["keyUp"]);
    }

    #[test]
    fn a_focus_step_waits_for_the_release_before_it() {
        let mut p = holding_a();
        p.let_go(Release::ALL);
        p.step(target(Some("b")));
        p.input(&[f5(true)], PLAIN, 0);
        assert_eq!(p.next().unwrap().1["type"], "keyUp");
        assert_eq!(p.next(), None, "the step waits for the release");
        p.done(Outcome::Arrived);
        assert_eq!(p.next().unwrap().0, "Runtime.evaluate");
        assert_eq!(p.next(), None, "the press waits for the step");
        p.done(Outcome::Arrived);
        assert_eq!(p.next().unwrap().1["type"], "rawKeyDown");
    }

    #[test]
    fn a_page_replaced_under_its_name_is_let_go_first() {
        let mut p = holding_a();
        p.let_go(Release::ALL);
        p.step(target(None));
        p.step(state("remove"));
        p.step(state("mount"));
        let calls = drain(&mut p);
        assert_eq!(calls[0].1["type"], "keyUp");
        let scripts: Vec<_> = calls[1..].iter().map(script).collect();
        assert_eq!(scripts, ["focus(None)", "remove", "mount"]);
    }

    #[test]
    fn letting_go_and_a_full_queue_leave_the_steps() {
        let mut p = PageInput::default();
        p.step(state("one"));
        p.step(state("two"));
        p.let_go(KEYS);
        p.input(&vec![wheel(); CALL_LIMIT + 1], PLAIN, 0);
        assert!(p.steps_pending());
        let calls = drain(&mut p);
        let scripts: Vec<_> = calls.iter().map(script).filter(|s| !s.is_empty()).collect();
        assert_eq!(scripts, ["one", "two"]);
        assert!(!p.steps_pending());
    }

    #[test]
    fn a_step_that_fails_holds_back_what_follows() {
        let mut p = PageInput::default();
        p.step(state("show"));
        p.input(&[InputEvent::Move { x: 1, y: 1 }], PLAIN, 0);
        assert_eq!(script(&p.next().unwrap()), "show");
        p.done(Outcome::Failed);
        assert_eq!(p.next(), None);
        p.tick(PageInput::RETRY_MS);
        assert_eq!(script(&p.next().unwrap()), "show", "sent again");
        p.done(Outcome::Arrived);
        assert_eq!(p.next().unwrap().1["type"], "mouseMoved");
        p.done(Outcome::Arrived);
        p.step(Step {
            js: "msg".into(),
            kind: StepKind::Once,
        });
        p.input(
            &[InputEvent::Move { x: 2, y: 2 }],
            PLAIN,
            PageInput::RETRY_MS,
        );
        assert_eq!(script(&p.next().unwrap()), "msg");
        p.done(Outcome::Failed);
        assert_eq!(
            p.next().unwrap().1["type"],
            "mouseMoved",
            "a message goes once"
        );
    }

    #[test]
    fn what_is_owed_belongs_to_the_page_it_was_sent_to() {
        let mut p = at("a");
        p.input(&[f5(true)], PLAIN, 0);
        drain(&mut p);
        p.let_go(Release::ALL);
        p.step(state("next"));
        assert_eq!(p.next().unwrap().1["type"], "keyUp");
        p.done(Outcome::Failed);
        p.expire(&doc("b"));
        assert!(p.owes(), "another page's end changes nothing");
        p.expire(&doc("a"));
        assert!(!p.owes());
        assert_eq!(script(&p.next().unwrap()), "next");
    }

    #[test]
    fn a_release_that_keeps_failing_names_its_page() {
        let mut p = at("a");
        p.input(&[f5(true)], PLAIN, 0);
        drain(&mut p);
        p.let_go(KEYS);
        let mut now = 0;
        for _ in 0..PageInput::TRIES {
            assert_eq!(p.trouble(), None);
            assert_eq!(p.next().unwrap().1["type"], "keyUp");
            p.done(Outcome::Failed);
            now += PageInput::RETRY_MS;
            p.tick(now);
        }
        assert_eq!(p.trouble(), Some(Trouble::Debtor(Some(doc("a")))));
        p.expire(&doc("a"));
        assert_eq!(p.trouble(), None);
    }

    #[test]
    fn a_step_that_keeps_failing_is_trouble() {
        let mut p = PageInput::default();
        p.step(state("mount"));
        let mut now = 0;
        for _ in 0..PageInput::TRIES {
            assert_eq!(p.trouble(), None);
            assert!(p.next().is_some());
            p.done(Outcome::Failed);
            now += PageInput::RETRY_MS;
            p.tick(now);
        }
        assert_eq!(p.trouble(), Some(Trouble::Step));
    }

    #[test]
    fn a_view_of_its_own_owes_its_page() {
        let mut p = PageInput::of(doc("a"));
        p.input(&[f5(true)], PLAIN, 0);
        drain(&mut p);
        p.let_go(KEYS);
        let mut now = 0;
        for _ in 0..PageInput::TRIES {
            assert!(p.next().is_some());
            p.done(Outcome::Failed);
            now += PageInput::RETRY_MS;
            p.tick(now);
        }
        assert_eq!(p.trouble(), Some(Trouble::Debtor(Some(doc("a")))));
    }

    #[test]
    fn a_call_that_never_comes_back_has_failed() {
        let mut p = PageInput::default();
        p.input(&[f5(true), InputEvent::Move { x: 1, y: 1 }], PLAIN, 0);
        assert_eq!(p.next().unwrap().1["type"], "rawKeyDown");
        let lost = p.seq();
        p.tick(PageInput::WATCHDOG_MS - 1);
        assert_eq!(p.next(), None);
        p.tick(PageInput::WATCHDOG_MS);
        assert_eq!(p.next().unwrap().1["type"], "mouseMoved");
        assert_eq!(p.done_seq(lost, Outcome::Arrived), None);
        assert_eq!(p.next(), None, "the late answer was not the move's");
        p.done(Outcome::Arrived);
        p.let_go(KEYS);
        assert_eq!(kinds(&drain(&mut p)), ["keyUp"], "the press is still owed");
    }

    #[test]
    fn a_release_that_never_comes_back_is_tried_again() {
        let mut p = holding_a();
        p.let_go(KEYS);
        assert_eq!(p.next().unwrap().1["type"], "keyUp");
        p.tick(PageInput::WATCHDOG_MS);
        assert_eq!(p.next(), None, "it waits before it goes again");
        p.tick(PageInput::WATCHDOG_MS + PageInput::RETRY_MS);
        assert_eq!(p.next().unwrap().1["type"], "keyUp");
    }

    #[test]
    fn a_step_that_never_comes_back_is_trouble() {
        let mut p = PageInput::default();
        p.step(state("mount"));
        assert!(p.next().is_some());
        p.tick(PageInput::WATCHDOG_MS);
        assert_eq!(p.trouble(), Some(Trouble::Step));
        assert_eq!(p.next(), None, "a step is not sent twice");
    }

    #[test]
    fn the_stage_is_told_what_the_hold_says() {
        let staged = Some(held("a", 1, true));
        assert_eq!(
            stage_want(Some(("a", true)), &staged),
            (("a".into(), true, true), Some(doc("a")))
        );
        assert_eq!(
            stage_want(Some(("a", true)), &None),
            (("a".into(), true, false), None),
            "the page keeps its place, but takes nothing"
        );
        let own = Some(held("a", 1, false));
        assert_eq!(
            stage_want(None, &own),
            ((String::new(), false, false), None)
        );
        assert_eq!(
            stage_want(None, &None),
            ((String::new(), false, false), None)
        );
    }

    #[test]
    fn a_full_queue_resets_instead_of_dropping_one() {
        let mut queue = Queue::default();
        queue.push(a_up());
        for i in 0..Queue::LIMIT {
            queue.push(key_ev(i as u16, 0, false, false));
        }
        assert_eq!(
            queue.take(),
            vec![
                InputEvent::Reset,
                key_ev(Queue::LIMIT as u16 - 1, 0, false, false)
            ]
        );
    }

    #[test]
    fn a_release_waiting_when_its_device_is_let_go_still_arrives() {
        let mut p = holding_a();
        p.input(&[a_up()], PLAIN, 0);
        p.let_go(KEYS);
        let calls = drain(&mut p);
        assert_eq!(kinds(&calls), ["keyUp"]);
        assert_eq!(calls[0].1["code"], "KeyA");
        assert!(!p.owes());
        let mut p = PageInput::default();
        p.input(&press_a(), PLAIN, 0);
        assert_eq!(p.next().unwrap().1["type"], "rawKeyDown");
        p.let_go(KEYS);
        assert_eq!(p.next(), None, "one call at a time");
        p.done(Outcome::Arrived);
        assert_eq!(
            kinds(&drain(&mut p)),
            ["keyUp"],
            "the press on its way is let go"
        );
    }

    #[test]
    fn a_queue_of_nothing_but_releases_loses_none() {
        let mut p = PageInput::default();
        p.input(
            &[
                key_ev(0x10, 0x2A, false, true),
                key_ev(0x11, 0x1D, false, true),
                f5(true),
            ],
            PLAIN,
            0,
        );
        drain(&mut p);
        p.input(&[InputEvent::Move { x: 1, y: 1 }], PLAIN, 0);
        assert!(p.next().is_some());
        let ups = vec![a_up(); CALL_LIMIT + 10];
        p.input(&ups, PLAIN, 0);
        p.done(Outcome::Arrived);
        let calls = drain(&mut p);
        assert_eq!(kinds(&calls), ["keyUp", "keyUp", "keyUp"]);
        let codes: Vec<_> = calls
            .iter()
            .map(|c| c.1["code"].as_str().unwrap())
            .collect();
        assert_eq!(codes, ["F5", "ControlLeft", "ShiftLeft"]);
        assert!(!p.owes());
    }

    #[test]
    fn a_release_that_keeps_failing_is_never_given_up() {
        let mut p = holding_a();
        let mut now = 0;
        p.input(&[a_up(), f5(true)], PLAIN, now);
        for _ in 0..5 {
            let up = p.next().unwrap();
            assert_eq!(
                (up.1["type"].as_str(), up.1["code"].as_str()),
                (Some("keyUp"), Some("KeyA"))
            );
            p.done(Outcome::Failed);
            assert_eq!(p.next(), None, "nothing goes past a release that failed");
            now += PageInput::RETRY_MS;
            p.tick(now);
        }
        assert_eq!(p.next().unwrap().1["type"], "keyUp");
        p.done(Outcome::Arrived);
        assert_eq!(
            p.next().unwrap().1["type"],
            "rawKeyDown",
            "only now the next key"
        );
        assert!(!p.owes());
    }

    #[test]
    fn a_batch_is_never_cut_short() {
        let mut p = holding_a();
        let mut batch = vec![wheel(); Queue::LIMIT];
        batch.push(a_up());
        p.input(&batch, PLAIN, 0);
        let calls = drain(&mut p);
        assert_eq!(calls.last().unwrap().1["type"], "keyUp");
        assert_eq!(calls.last().unwrap().1["code"], "KeyA");
    }

    #[test]
    fn a_batch_too_big_to_wait_lets_go_of_everything() {
        let mut p = holding_a();
        p.input(&[InputEvent::Move { x: 1, y: 1 }], PLAIN, 0);
        assert!(p.next().is_some());
        let mut batch = vec![wheel(); 2000];
        batch.push(f5(true));
        p.input(&batch, PLAIN, 0);
        p.done(Outcome::Arrived);
        let calls = drain(&mut p);
        assert_eq!(kinds(&calls), ["keyUp"]);
        assert_eq!(calls[0].1["code"], "KeyA");
    }

    #[test]
    fn a_reset_lets_go_before_what_follows() {
        let mut p = holding_a();
        p.input(
            &[
                InputEvent::Reset,
                key_ev(0x42, 0x30, false, true),
                text("b"),
            ],
            PLAIN,
            0,
        );
        let calls = drain(&mut p);
        assert_eq!(kinds(&calls), ["keyUp", "rawKeyDown", "char"]);
        assert_eq!(calls[0].1["code"], "KeyA");
        assert_eq!(calls[1].1["code"], "KeyB");
    }

    #[test]
    fn left_and_right_of_a_key_are_let_go_apart() {
        let mut p = PageInput::default();
        p.input(
            &[
                key_ev(0x10, 0x2A, false, true),
                key_ev(0x10, 0x36, false, true),
            ],
            PLAIN,
            0,
        );
        drain(&mut p);
        p.let_go(Release::ALL);
        let calls = drain(&mut p);
        let codes: Vec<_> = calls
            .iter()
            .map(|c| c.1["code"].as_str().unwrap())
            .collect();
        assert_eq!(codes, ["ShiftRight", "ShiftLeft"]);
    }

    #[test]
    fn what_is_let_go_says_what_stays_down() {
        let mut p = PageInput::default();
        p.input(&[key_ev(0x10, 0x2A, false, true)], PLAIN, 0);
        p.input(&press_a(), PLAIN, 0);
        let press = InputEvent::Button {
            button: MouseButton::Left,
            down: true,
            x: 5,
            y: 5,
        };
        p.input(&[press, InputEvent::Move { x: 30, y: 40 }], PLAIN, 0);
        drain(&mut p);
        p.let_go(Release::ALL);
        let calls = drain(&mut p);
        assert_eq!(kinds(&calls), ["mouseReleased", "keyUp", "keyUp"]);
        let (up, a, shift) = (&calls[0].1, &calls[1].1, &calls[2].1);
        assert_eq!(
            (up["x"].as_f64(), up["y"].as_f64()),
            (Some(30.0), Some(40.0))
        );
        assert_eq!(
            (up["buttons"].as_u64(), up["button"].as_str()),
            (Some(0), Some("left"))
        );
        assert_eq!(
            (a["code"].as_str(), a["modifiers"].as_u64()),
            (Some("KeyA"), Some(8))
        );
        assert_eq!(
            (shift["code"].as_str(), shift["modifiers"].as_u64()),
            (Some("ShiftLeft"), Some(0))
        );
    }

    #[test]
    fn letting_go_twice_sends_one_release() {
        let mut p = holding_a();
        p.let_go(KEYS);
        p.let_go(KEYS);
        assert_eq!(kinds(&drain(&mut p)), ["keyUp"]);
    }

    #[test]
    fn only_the_device_let_go_loses_what_waits() {
        let mut p = PageInput::default();
        let press = InputEvent::Button {
            button: MouseButton::Left,
            down: true,
            x: 5,
            y: 5,
        };
        p.input(&[f5(true), press], PLAIN, 0);
        p.let_go(KEYS);
        assert_eq!(kinds(&drain(&mut p)), ["mousePressed"]);
    }

    #[test]
    fn no_more_keys_go_down_than_can_be_let_go() {
        let mut out = Outbox::default();
        let presses: Vec<Call> = (0..=HELD_LIMIT)
            .map(|n| {
                (
                    "Input.dispatchKeyEvent",
                    json!({"type":"rawKeyDown","windowsVirtualKeyCode":n,"code":"X"}),
                )
            })
            .collect();
        assert!(out.queue(presses));
        let mut sent = 0;
        while out.next().is_some() {
            out.done(Outcome::Arrived);
            sent += 1;
        }
        assert_eq!(sent, HELD_LIMIT);
    }

    #[test]
    fn a_failed_call_that_holds_nothing_is_dropped() {
        let mut p = PageInput::default();
        p.input(&[InputEvent::Move { x: 1, y: 1 }, f5(true)], PLAIN, 0);
        assert_eq!(p.next().unwrap().1["type"], "mouseMoved");
        p.done(Outcome::Failed);
        assert_eq!(p.next().unwrap().1["type"], "rawKeyDown");
    }

    #[test]
    fn what_could_not_be_sent_goes_first_next_time() {
        let mut queue = Queue::default();
        queue.push(key(2));
        queue.put_back(vec![key(0), key(1)]);
        assert_eq!(queue.take(), vec![key(0), key(1), key(2)]);
        let mut full = Queue::default();
        for i in 0..Queue::LIMIT / 2 {
            full.push(InputEvent::Move { x: i as i32, y: 0 });
            full.push(key(i as u16));
        }
        full.put_back(vec![key(9999)]);
        let events = full.take();
        assert!(events.len() <= Queue::LIMIT);
        assert_eq!(
            events[0],
            InputEvent::Reset,
            "what no longer fits starts over"
        );
    }

    fn held(page: &str, generation: u64, stage: bool) -> Hold {
        Hold {
            page: page.to_owned(),
            generation,
            stage,
            keyboard: true,
            cursor: true,
        }
    }

    #[test]
    fn only_a_focused_page_in_front_holds_the_input() {
        let own = Holder {
            own: Some(3),
            ..Holder::default()
        };
        assert_eq!(
            hold("chat", own, true, true, true),
            Some(held("chat", 3, false))
        );
        assert_eq!(
            hold("chat", own, true, true, false),
            None,
            "under a SixM menu or behind another window"
        );
        assert_eq!(hold("", own, true, true, true), None);
        assert_eq!(hold("chat", own, false, false, true), None);
        let mouse = hold("chat", own, false, true, true).unwrap();
        assert!(!mouse.keyboard && mouse.cursor);
        let framed = Holder {
            framed: Some(3),
            stage_ready: true,
            ..Holder::default()
        };
        assert_eq!(
            hold("chat", framed, true, true, true),
            Some(held("chat", 3, true))
        );
        let loading = Holder {
            framed: Some(3),
            ..Holder::default()
        };
        assert_eq!(
            hold("chat", loading, true, true, true),
            None,
            "a stage still loading"
        );
        assert_eq!(hold("chat", Holder::default(), true, true, true), None);
    }

    #[test]
    fn input_goes_only_to_the_holder_at_its_load() {
        let stage = Some(held("chat", 3, true));
        assert_eq!(route("chat", 3, &stage), Route::Stage);
        assert_eq!(route("chat", 3, &Some(held("chat", 3, false))), Route::Own);
        assert_eq!(
            route("chat", 2, &stage),
            Route::Nowhere,
            "an old load of the page"
        );
        assert_eq!(
            route("menu", 3, &stage),
            Route::Nowhere,
            "not the page with the focus"
        );
        assert_eq!(
            route("chat", 3, &None),
            Route::Nowhere,
            "nobody holds the input"
        );
    }

    #[test]
    fn a_holder_takes_only_what_it_asked_for() {
        let keys = Hold {
            cursor: false,
            ..held("chat", 3, true)
        };
        let click = InputEvent::Button {
            button: MouseButton::Left,
            down: false,
            x: 1,
            y: 1,
        };
        assert!(keys.takes(&key_ev(0x41, 0x1E, false, false)));
        assert!(keys.takes(&text("a")));
        assert!(!keys.takes(&click));
        let mouse = Hold {
            keyboard: false,
            ..held("chat", 3, true)
        };
        assert!(mouse.takes(&click));
        assert!(!mouse.takes(&InputEvent::SysChar { text: "a".into() }));
        assert!(keys.takes(&InputEvent::Reset) && mouse.takes(&InputEvent::Reset));
    }

    #[test]
    fn what_the_holder_loses_is_let_go() {
        let full = Some(held("chat", 3, true));
        let nothing = Release::default();
        let all = Release {
            keys: true,
            buttons: true,
        };
        assert_eq!(letting_go(&full, &full), nothing);
        let mouse = Some(Hold {
            keyboard: false,
            ..held("chat", 3, true)
        });
        assert_eq!(
            letting_go(&full, &mouse),
            Release {
                keys: true,
                buttons: false
            },
            "the keyboard dropped, the cursor kept"
        );
        let keys = Some(Hold {
            cursor: false,
            ..held("chat", 3, true)
        });
        assert_eq!(
            letting_go(&full, &keys),
            Release {
                keys: false,
                buttons: true
            }
        );
        assert_eq!(letting_go(&mouse, &full), nothing, "a device gained");
        assert_eq!(
            letting_go(&full, &Some(held("chat", 4, true))),
            all,
            "the page reloaded"
        );
        assert_eq!(
            letting_go(&full, &Some(held("menu", 1, true))),
            all,
            "another page"
        );
        assert_eq!(letting_go(&full, &None), all, "nobody holds it now");
        assert_eq!(letting_go(&None, &full), nothing);
    }

    #[test]
    fn keys_and_buttons_are_let_go_apart() {
        let mut p = PageInput::default();
        let press = InputEvent::Button {
            button: MouseButton::Left,
            down: true,
            x: 5,
            y: 5,
        };
        p.input(&[key_ev(0x10, 0x2A, false, true), press], PLAIN, 0);
        drain(&mut p);
        p.let_go(KEYS);
        assert_eq!(kinds(&drain(&mut p)), ["keyUp"]);
        p.let_go(BUTTONS);
        assert_eq!(kinds(&drain(&mut p)), ["mouseReleased"]);
        p.let_go(Release::ALL);
        assert!(drain(&mut p).is_empty());
    }

    #[test]
    fn an_alt_character_names_its_key_but_types_nothing() {
        let mut tr = Translator::new();
        let alt = InputEvent::Key {
            vk: 0x12,
            scan: 0x38,
            extended: false,
            down: true,
            repeat: false,
            sys: true,
        };
        let a = InputEvent::Key {
            vk: 0x41,
            scan: 0x1E,
            extended: false,
            down: true,
            repeat: false,
            sys: true,
        };
        let calls = run(
            &mut tr,
            &[alt, a, InputEvent::SysChar { text: "a".into() }],
            PLAIN,
            0,
        );
        let last = calls.last().unwrap();
        assert_eq!(last.1["type"], "rawKeyDown");
        assert_eq!(last.1["key"], "a");
        assert!(calls.iter().all(|c| c.1["type"] != "char"), "{calls:?}");
        assert_eq!(
            InputEvent::from_value(&InputEvent::SysChar { text: "a".into() }.to_value()),
            Some(InputEvent::SysChar { text: "a".into() })
        );
    }

    #[test]
    fn a_key_waits_a_moment_for_its_character() {
        let mut tr = Translator::new();
        let u = key_ev(0xBA, 0x1A, false, true);
        assert!(tr.translate(&u, PLAIN, 0).is_empty());
        assert!(
            tr.expire(10).is_empty(),
            "the character may come with the next batch"
        );
        let calls = tr.translate(&text("ü"), PLAIN, 20);
        assert_eq!(calls[0].1["key"], "ü");
        assert!(
            tr.translate(&key_ev(0x41, 0x1E, false, true), PLAIN, 100)
                .is_empty()
        );
        let late = tr.expire(100 + Translator::CHAR_WAIT_MS);
        assert_eq!(late.len(), 1, "no character came: the press goes alone");
        assert_eq!(late[0].1["type"], "rawKeyDown");
        assert!(tr.expire(1000).is_empty());
    }

    fn key(vk: u16) -> InputEvent {
        InputEvent::Key {
            vk,
            scan: 0,
            extended: false,
            down: true,
            repeat: false,
            sys: false,
        }
    }
}
