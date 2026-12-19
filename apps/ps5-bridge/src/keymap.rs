// SPDX-License-Identifier: GPL-3.0-or-later
//! M15b60: PC keys on the PS5's controller (`input.pressed("e")`), keys.txt, and which pad buttons
//! `input.block` / `input.hide_pad` keep from the game (SXB1 CMD 53 INPUT_MASK).

use crate::host::pad::*;

/// The keys scripts may name, as the PC client's `key` takes them, under one name each. None: no such key.
pub fn canon(name: &str) -> Option<String> {
    let n = name.to_ascii_lowercase();
    let same = match n.as_str() {
        "return" => "enter",
        "esc" => "escape",
        "capslock" => "capital",
        "lalt" => "alt",
        "/" => "slash",
        "backquote" | "`" => "grave",
        "enter" | "escape" | "tab" | "space" | "backspace" | "up" | "down" | "left" | "right" | "pageup" | "pagedown"
        | "home" | "end" | "shift" | "ctrl" | "insert" | "delete" | "capital" | "alt" | "rshift" | "rcontrol" | "minus"
        | "equals" | "lbracket" | "rbracket" | "backslash" | "semicolon" | "apostrophe" | "comma" | "period" | "slash"
        | "grave" | "numpadmultiply" | "numpadadd" | "numpadsubtract" | "numpaddecimal" | "numpaddivide" => n.as_str(),
        _ => {
            let one = n.len() == 1 && n.as_bytes()[0].is_ascii_alphanumeric();
            let numpad = n.strip_prefix("numpad").is_some_and(|d| d.len() == 1 && d.as_bytes()[0].is_ascii_digit());
            let f = n.strip_prefix('f').and_then(|d| d.parse::<u32>().ok()).filter(|f| (1..=12).contains(f));
            return if let Some(f) = f { Some(format!("f{f}")) } else { (one || numpad).then_some(n) };
        }
    };
    Some(same.to_owned())
}

/// The keys that have a chord when keys.txt says nothing. None is one of ACTIONS' chords or L3 + Square.
pub const DEFAULTS: [(&str, u32); 14] = [
    ("e", L1 | CROSS),
    ("f", L1 | TRIANGLE),
    ("g", L1 | SQUARE),
    ("h", L1 | CIRCLE),
    ("x", R1 | CROSS),
    ("y", R1 | TRIANGLE),
    ("z", R1 | SQUARE),
    ("f1", L1 | R1 | UP),
    ("f2", L1 | R1 | RIGHT),
    ("f3", L1 | R1 | DOWN),
    ("f4", L1 | R1 | LEFT),
    ("f5", L1 | R1 | TRIANGLE),
    ("f6", L1 | R1 | CIRCLE),
    ("f7", L1 | R1 | CROSS),
];

const BUTTONS: [(&str, u32); 14] = [
    ("l1", L1), ("r1", R1), ("l2", L2), ("r2", R2), ("l3", L3), ("r3", R3), ("up", UP), ("down", DOWN), ("left", LEFT),
    ("right", RIGHT), ("cross", CROSS), ("circle", CIRCLE), ("square", SQUARE), ("triangle", TRIANGLE),
];

/// `L1+Cross`: one button, with L1 and / or R1 held. Options, PS and the touchpad have no name here.
pub fn chord(text: &str) -> Result<u32, &'static str> {
    let mut b = 0;
    for w in text.to_ascii_lowercase().split('+') {
        let Some((_, x)) = BUTTONS.iter().find(|(n, _)| *n == w) else { return Err("unknown button") };
        if b & x != 0 { return Err("a button twice"); }
        b |= x;
    }
    if (b & !(L1 | R1)).count_ones() != 1 { return Err("a chord is one button, with L1 and / or R1"); }
    if b & (L1 | R1) != 0 && crate::host::ACTIONS.iter().any(|a| a.2 == b) { return Err("that chord is the bridge's own"); }
    Ok(b)
}

pub type Map = Vec<(String, u32)>;

pub fn defaults() -> Map {
    DEFAULTS.iter().map(|(k, b)| ((*k).to_owned(), *b)).collect()
}

/// keys.txt (beside caps.txt): `<server|*> KEY=CHORD ...`, `#` comments; read in order from the defaults, a line
/// counts when its first word is `*` or this server's address. `KEY=none` takes a key off. A chord given to a key
/// is taken from the key that had it. Also returns what was ignored (line number and why; never the address).
pub fn keys_for(text: &str, server: &str) -> (Map, Vec<String>) {
    let (mut map, mut bad) = (defaults(), Vec::new());
    for (i, l) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let mut words = l.split('#').next().unwrap_or("").split_whitespace();
        match words.next() { Some(w) if w == "*" || w == server => {}, _ => continue }
        for w in words {
            let mut no = |why: &str| if bad.len() < 20 {
                bad.push(format!("line {}: {}: {why}", i + 1, w.chars().filter(|c| c.is_ascii_graphic()).take(40).collect::<String>()));
            };
            let Some((k, c)) = w.split_once('=') else { no("not KEY=CHORD"); continue };
            let Some(k) = canon(k) else { no("unknown key"); continue };
            if c.eq_ignore_ascii_case("none") { map.retain(|(n, _)| *n != k); continue; }
            match chord(c) {
                Ok(b) => { map.retain(|(n, x)| *n != k && *x != b); map.push((k, b)); }
                Err(why) => no(why),
            }
        }
    }
    (map, bad)
}

/// The keys this tick, from the pad. A key goes down on its chord's press and stays down while the whole chord is
/// held, so each press gives one `pressed` and one `released`.
#[derive(Default)]
pub struct Keys {
    pub pressed: Vec<String>,
    pub down: Vec<String>,
    pub released: Vec<String>,
}

impl Keys {
    pub fn tick(&mut self, map: &Map, pad_pressed: u32, pad_held: u32) {
        let held = |k: &String| map.iter().any(|(n, b)| n == k && pad_held & b == *b);
        let (down, released) = std::mem::take(&mut self.down).into_iter().partition(held);
        (self.down, self.released) = (down, released);
        self.pressed = map.iter().filter(|(k, b)| !self.down.contains(k) && crate::host::pad_action(pad_pressed, pad_held, 0, *b))
            .map(|(k, _)| k.clone()).collect();
        self.down.extend(self.pressed.iter().cloned());
    }
}

/// XEL port: the chords the Duo keeps from the game (CMD 65): the buttons that make one with L1 alone, R1 alone, and both;
/// on foot with L1 / R1 itself, which goes too once one is made. Decided there, where the game's pad is read.
pub fn chord_words(chords: impl Iterator<Item = u32>, in_car: bool) -> [u32; 3] {
    let mut out = [0; 3];
    for c in chords {
        let (mods, second) = (c & (L1 | R1), c & !(L1 | R1) & MASKABLE);
        if second == 0 { continue; }
        let k = match mods { L1 => 0, R1 => 1, m if m == L1 | R1 => 2, _ => continue };
        out[k] |= second | if in_car { 0 } else { mods };
    }
    out
}

// ---- input.block / input.hide_pad ----

/// The buttons that may be kept from the game: d-pad, face, L1-L3, R1-R3. Never Options, Create, PS or the touchpad.
pub const MASKABLE: u32 = UP | DOWN | LEFT | RIGHT | CROSS | CIRCLE | SQUARE | TRIANGLE | L1 | R1 | L2 | R2 | L3 | R3;

/// `input.hide_pad`'s names (the PC client's `pad_button`).
pub fn hide_button(name: &str) -> Option<u32> {
    Some(match name.to_ascii_lowercase().as_str() {
        "a" => CROSS, "b" => CIRCLE, "x" => SQUARE, "y" => TRIANGLE,
        "up" => UP, "down" => DOWN, "left" => LEFT, "right" => RIGHT,
        "lb" => L1, "rb" => R1, "ls" => L3, "rs" => R3,
        _ => return None,
    })
}

/// As on PC: at most this many blocked actions per resource, and in all.
pub const PER_RESOURCE: usize = 16;
pub const ALL: usize = 64;

pub const fn joaat(s: &str) -> u32 {
    let (b, mut h, mut i) = (s.as_bytes(), 0u32, 0);
    while i < b.len() {
        h = h.wrapping_add(b[i].to_ascii_lowercase() as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
        i += 1;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// `input.block`'s names, as on PC (mods/sixm/src/control_actions.rs): an alias or any `INPUT_*` name.
pub fn action(name: &str) -> Option<u32> {
    if name.len() > 96 { return None; }
    let n = name.to_ascii_lowercase();
    let input = match n.as_str() {
        "attack" => "input_attack", "aim" => "input_aim", "punch" => "input_melee_attack", "grapple" => "input_melee_grapple",
        "wheel" => "input_open_wheel_menu", "jump" => "input_jump", "enter" => "input_enter",
        s => s,
    };
    let rest = input.strip_prefix("input_")?;
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') { return None; }
    Some(joaat(input)).filter(|h| *h != 0)
}

pub fn action_hash(n: f64) -> Option<u32> {
    (n.fract() == 0.0 && (i32::MIN as f64..=u32::MAX as f64).contains(&n)).then_some(n as i64 as u32).filter(|h| *h != 0)
}

#[derive(Clone, Copy, PartialEq)]
enum When { Foot, Car, Both }

/// The button each game action is on, and when: the whole button goes, so `attack` (R2) must not take the
/// accelerator. Square, Circle, Cross and the d-pad are from the Duo's own per-button action tables; R2, L2, L1 and
/// Triangle are the game's usual layout, not yet proven. Anything else (walking is a stick) has no button.
const ACTION_BUTTONS: [(u32, u32, When); 18] = [
    (joaat("input_attack"), R2, When::Foot),
    (joaat("input_aim"), L2, When::Foot),
    (joaat("input_open_wheel_menu"), L1, When::Both),
    (joaat("input_enter"), TRIANGLE, When::Foot),
    (joaat("input_jump"), CROSS, When::Foot),
    (joaat("input_melee_block"), CROSS, When::Foot),
    (joaat("input_melee_attack"), SQUARE, When::Foot),
    (joaat("input_melee_attack_light"), SQUARE, When::Foot),
    (joaat("input_melee_attack_heavy"), SQUARE, When::Foot),
    (joaat("input_reload"), SQUARE, When::Foot),
    (joaat("input_duck"), CIRCLE, When::Foot),
    (joaat("input_phone"), UP, When::Both),
    (joaat("input_veh_accelerate"), R2, When::Car),
    (joaat("input_veh_brake"), L2, When::Car),
    (joaat("input_veh_exit"), TRIANGLE, When::Car),
    (joaat("input_veh_handbrake"), CROSS, When::Car),
    (joaat("input_veh_duck"), CIRCLE, When::Car),
    (joaat("input_veh_headlight"), RIGHT, When::Car),
];

pub fn has_button(action: u32) -> bool {
    ACTION_BUTTONS.iter().any(|a| a.0 == action)
}

/// The buttons the blocked actions are on now.
pub fn blocked_buttons(actions: impl Iterator<Item = u32>, in_car: bool) -> u32 {
    let now = |w: When| w == When::Both || (w == When::Car) == in_car;
    actions.flat_map(|a| ACTION_BUTTONS.iter().filter(move |b| b.0 == a && now(b.2))).fold(0, |m, b| m | b.1) & MASKABLE
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{ACTIONS, pad_action};

    #[test]
    fn default_map() {
        let m = defaults();
        for k in ["e", "f", "g", "h", "x", "y", "z", "f1", "f2", "f3", "f4", "f5", "f6", "f7"] {
            assert_eq!(m.iter().filter(|(n, _)| n == k).count(), 1, "{k}");
            assert_eq!(canon(k).as_deref(), Some(k));
        }
        for (i, (k, b)) in m.iter().enumerate() {
            assert!(m[i + 1..].iter().all(|(_, x)| x != b), "{k}: chord twice");
        }
    }

    #[test]
    fn the_game_sees_no_chord() {
        let all = [R1 | DOWN, L1 | R1 | UP, TOUCHPAD, UP, R1 | CROSS, L1 | UP, L1];
        assert_eq!(chord_words(all.into_iter(), false), [L1 | UP, R1 | DOWN | CROSS, L1 | R1 | UP]);
        assert_eq!(chord_words(all.into_iter(), true), [UP, DOWN | CROSS, UP], "in a car R1 is the handbrake: it stays the game's");
        let b = crate::wire::chords([L1 | UP, R1 | DOWN, 0]);
        assert_eq!((b.len(), b[5], &b[6..14]), (18, 65, &[0x10, 4, 0, 0, 0x40, 8, 0, 0][..]), "as the Duo's mask_test.c has it");
    }
    #[test]
    fn no_default_fires_with_an_existing_chord_or_the_other_way_round() {
        let listed = [L1 | RIGHT, L1 | UP, L1 | LEFT, L1 | DOWN, R1 | UP, R1 | DOWN, R1 | LEFT, L3 | SQUARE, TOUCHPAD];
        for (k, b) in DEFAULTS {
            let p = b & !(L1 | R1);
            assert_eq!((p.count_ones(), p & (L3 | TOUCHPAD | OPTIONS)), (1, 0), "{k}");
            for c in listed.into_iter().chain(ACTIONS.iter().map(|a| a.2).filter(|c| *c != 0)) {
                assert_ne!(b, c, "{k}");
                let cp = if c & !(L1 | R1) == 0 { c } else { c & !(L1 | R1) };
                assert!(!pad_action(cp, c, 0, b), "{c:x} also presses {k}");
                assert!(!pad_action(p, b, 0, c), "{k} also does {c:x}");
            }
        }
    }

    #[test]
    fn keys_txt() {
        let get = |m: &Map, k: &str| m.iter().find(|(n, _)| n == k).map(|x| x.1);
        assert_eq!(keys_for("", "a:1"), (defaults(), vec![]));
        let (m, bad) = keys_for("# mine\n* E=r1+circle K=L1+R1+Square  # two\nb:2 e=L3\na:1 f1=none Return=R3", "a:1");
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!((get(&m, "e"), get(&m, "k"), get(&m, "f1"), get(&m, "enter")), (Some(R1 | CIRCLE), Some(L1 | R1 | SQUARE), None, Some(R3)));
        // a chord moves: X was on R1+Cross
        let (m, _) = keys_for("* e=R1+Cross", "a:1");
        assert_eq!((get(&m, "e"), get(&m, "x")), (Some(R1 | CROSS), None));
    }

    #[test]
    fn bad_keys_txt_lines_are_ignored_and_told() {
        let text = "* e\n* nokey=L1+Cross\n* e=L1+Foo\n* e=L1\n* e=L3+Square\n* e=Options\n* e=Touchpad\n* e=PS\n* e=L1+Left\n* e=R1+Right\n* e=L1+L1+Up\n* e=\n* =\ngarbage\nb:2 e=Foo\n* g=Triangle";
        let (m, bad) = keys_for(text, "a:1");
        assert_eq!(bad.len(), 13, "{bad:?}");
        assert!(bad[0].starts_with("line 1: "));
        assert_eq!(m.len(), DEFAULTS.len());
        assert!(m.contains(&("e".into(), L1 | CROSS)) && m.contains(&("g".into(), TRIANGLE)));
        assert!(keys_for(&"* zz=1 ".repeat(500), "a:1").1.len() <= 20);
    }

    #[test]
    fn key_names_as_on_pc() {
        for k in ["E", "0", "f12", "Return", "esc", "/", "`", "numpad7", "NumpadAdd", "rcontrol", "lalt"] { assert!(canon(k).is_some(), "{k}"); }
        for k in ["", "f0", "f13", "ee", "numpad", "numpadx", "mouse1", "é"] { assert!(canon(k).is_none(), "{k}"); }
    }

    #[test]
    fn one_press_one_release() {
        let (m, mut k) = (defaults(), Keys::default());
        let e = vec!["e".to_owned()];
        k.tick(&m, L1, L1);
        assert!(k.pressed.is_empty() && k.down.is_empty());
        k.tick(&m, CROSS, L1 | CROSS);
        assert_eq!((&k.pressed, &k.down, k.released.len()), (&e, &e, 0));
        k.tick(&m, 0, L1 | CROSS);
        assert_eq!((k.pressed.len(), &k.down), (0, &e));
        k.tick(&m, 0, CROSS); // L1 let go first
        assert_eq!((k.pressed.len(), k.down.len(), &k.released), (0, 0, &e));
        k.tick(&m, 0, 0);
        assert!(k.released.is_empty());
        k.tick(&m, CROSS, CROSS);
        assert!(k.pressed.is_empty(), "Cross alone is no key");
    }

    #[test]
    fn actions_and_buttons() {
        // the ids the PC client pins
        for (n, h) in [("attack", 0x07CE_1E61), ("AIM", 0xF84F_A74F), ("punch", 0xB2F3_77E8), ("grapple", 0x2277_FAE9), ("wheel", 0xAC4B_D4F1), ("jump", 0xD9D0_E1C0), ("INPUT_ENTER", 0xCEFD_9220)] {
            assert_eq!(action(n), Some(h), "{n}");
        }
        for n in ["menu", "input_", "INPUT_A B", ""] { assert_eq!(action(n), None); }
        assert_eq!((action_hash(0.0), action_hash(1.5), action_hash(-1.0)), (None, None, Some(u32::MAX)));
        let b = |n: &str, car| blocked_buttons([action(n).unwrap()].into_iter(), car);
        assert_eq!((b("attack", false), b("attack", true)), (R2, 0), "never the accelerator");
        assert_eq!((b("wheel", false), b("wheel", true)), (L1, L1), "L1 opens the wheel in a car too (seen on a PS5)");
        assert_eq!((b("jump", false), b("INPUT_VEH_EXIT", true), b("INPUT_VEH_EXIT", false), b("INPUT_MOVE_UD", false)), (CROSS, TRIANGLE, 0, 0));
    }

    #[test]
    fn options_ps_and_touchpad_are_never_maskable() {
        assert_eq!(MASKABLE, 0xfff6);
        assert_eq!(MASKABLE & (OPTIONS | TOUCHPAD | 0x1 | 0x1_0000), 0);
        for n in ["menu", "view", "options", "start", "back", "ps", "guide", "touchpad"] { assert_eq!(hide_button(n), None, "{n}"); }
        assert!(ACTION_BUTTONS.iter().all(|a| a.1 & !MASKABLE == 0));
    }
}
