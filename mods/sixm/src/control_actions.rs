//! The game's control actions a resource may keep from the game
//! (`input.block`), by the names scripts use.
//!
//! This is the one place the names meet the game's action ids. In this title
//! an action is a 32-bit hash of its `INPUT_` name, the same name hash
//! `script_markers::joaat` computes (`INPUT_AIM` is `0xF84FA74F`, which the mod
//! already uses as `game_prompt::FOCUS`). So the table holds the names and the
//! ids are worked out from them. These are examples, not a supported list;
//! even a name that resolves to an id still needs proof in the game.

/// `(script name, the game's `INPUT_` name, proven in the game)`.
const ACTIONS: &[(&str, &str, bool)] = &[
    ("attack", "INPUT_ATTACK", false),
    ("aim", "INPUT_AIM", true),
    ("punch", "INPUT_MELEE_ATTACK", false),
    ("grapple", "INPUT_MELEE_GRAPPLE", false),
    ("wheel", "INPUT_OPEN_WHEEL_MENU", false),
    ("jump", "INPUT_JUMP", true),
    ("enter", "INPUT_ENTER", false),
];

/// The control group the game's player input reads: the first argument of
/// `DISABLE_CONTROL_ACTION`. Seen working in the game with aim and jump.
pub(crate) const PLAYER: i32 = 0;

/// The action a script name stands for; the name is not case sensitive.
pub(crate) fn action(name: &str) -> Option<u32> {
    if name.len() > 96 { return None; }
    let name = name.to_ascii_lowercase();
    if let Some((_, input, _)) = ACTIONS.iter().find(|(n, ..)| *n == name) {
        return Some(crate::script_markers::joaat(input));
    }
    let suffix = name.strip_prefix("input_")?;
    if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return None;
    }
    let hash = crate::script_markers::joaat(&name);
    (hash != 0).then_some(hash)
}

pub(crate) fn hash(number: f64) -> Option<u32> {
    if number.fract() != 0.0 || !(i32::MIN as f64..=u32::MAX as f64).contains(&number) {
        return None;
    }
    let hash = number as i64 as u32;
    (hash != 0).then_some(hash)
}

/// Bound game-thread native work after opening the name space.
pub(crate) const PER_RESOURCE: usize = 16;
pub(crate) const ALL: usize = 64;
/// `input.block` claims (action and claim name) one resource may hold at
/// once: four for each action it may block, so the host memory they take is
/// bounded however a script names them.
pub(crate) const CLAIMS_PER_RESOURCE: usize = 4 * PER_RESOURCE;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_ids_are_each_used_once() {
        for (i, (name, input, _)) in ACTIONS.iter().enumerate() {
            assert!(
                ACTIONS[i + 1..]
                    .iter()
                    .all(|(n, x, _)| n != name && x != input),
                "{name} twice"
            );
            assert_eq!(*name, name.to_ascii_lowercase());
        }
    }

    #[test]
    fn each_name_is_pinned_to_its_action_id() {
        let pinned: [(&str, u32); 7] = [
            ("attack", 0x07CE_1E61),
            ("aim", 0xF84F_A74F),
            ("punch", 0xB2F3_77E8),
            ("grapple", 0x2277_FAE9),
            ("wheel", 0xAC4B_D4F1),
            ("jump", 0xD9D0_E1C0),
            ("enter", 0xCEFD_9220),
        ];
        assert_eq!(pinned.len(), ACTIONS.len());
        for (name, id) in pinned {
            assert_eq!(action(name), Some(id), "{name}");
        }
    }

    #[test]
    fn a_name_finds_its_action_in_any_case_and_a_wrong_one_none() {
        assert_eq!(action("Aim"), Some(crate::game_prompt::FOCUS));
        assert_eq!(action("ATTACK"), action("attack"));
        assert_eq!(action("menu"), None);
        assert_eq!(action("input_aim"), action("aim"));
        assert_eq!(action("INPUT_DUCK"), Some(crate::script_markers::joaat("INPUT_DUCK")));
        assert_eq!(action("INPUT_"), None);
        assert_eq!(action("INPUT_AIM "), None);
        assert_eq!(hash(f64::from(crate::game_prompt::FOCUS)), action("aim"));
        assert_eq!(hash(f64::from(crate::game_prompt::FOCUS as i32)), action("aim"));
        for invalid in [0.0, 1.5, f64::NAN, f64::INFINITY, u32::MAX as f64 + 1.0] {
            assert_eq!(hash(invalid), None);
        }
    }
}
