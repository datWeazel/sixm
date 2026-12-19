//! Taking a player's clothes off by category (`skin.outfit` with `replace`).
//!
//! A street character's clothes are part of its model's look, not items the
//! game's take-off command knows, so they come off the way the game's own
//! wardrobe takes a whole category off: its MetaPed removal of a list of
//! categories. Only clothing and accessories are named; the body, face, hair
//! and skin never are. A ped whose clothes are its skin (no body layers under
//! them) is left alone: taking its clothes off would leave holes.
//!
//! The removal routine, its first bytes and flags, VODKA's detour over its
//! entry, where a piece's category is kept and which categories are clothes
//! and which are the body follow Kerosene's MetaPed research (`src/metaped.cpp`,
//! github.com/ACDevkit/Kerosene), by ACDevkit and the Kerosene contributors,
//! under the MIT licence (`mods/sixm/KEROSENE-LICENSE`).

use larp_mod_api::Guid;

use super::{base, read, variants};

/// Removes every component in a list of categories: (CPed*, {u32* categories,
/// u32 count, u32 0}*, removed out or null, u8 flags). Address, first bytes
/// and flags from Kerosene's MetaPed research (MIT, github.com/ACDevkit/Kerosene).
const REMOVE: usize = 0x027A_B720;
const REMOVE_STARTS: [u8; 30] = [
    0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x30, 0x48, 0x85, 0xc9, 0x74, 0x48, 0x83, 0x7a, 0x08,
    0x00, 0x48, 0x89, 0xd7, 0x74, 0x3f, 0x8b, 0xa9, 0x9c, 0x00, 0x00, 0x00,
];
/// VODKA 4.3 detours the routine's entry: a jump and five NOPs over its first
/// 10 bytes. The game's own callers go through it too, so it's called the same.
const DETOURED: usize = 10;
/// The flags the game's own wardrobe passes for a removal.
const FLAGS: u64 = 0x1d;

/// The hash the game names a category by.
const fn joaat(name: &str) -> u32 {
    let b = name.as_bytes();
    let mut h: u32 = 0;
    let mut i = 0;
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

/// The categories of clothes and accessories that come off. Each is also
/// taken off in its `alt` and `proxy` versions (see [`categories`]).
const CLOTHES: [&str; 47] = [
    // over the body
    "shirts", "tshirts", "tanktops", "sweatshirts", "hoodies", "jackets", "coats", "vests", "gilets", "dress",
    "pants", "shorts", "skirts", "shoes", "boots", "socks", "gloves", "armortorso", "armorarm", "armorleg",
    // on and over the clothes
    "hats", "helmets", "masks", "shades", "goggles", "headphones", "haircaps", "hairaccessories", "bandanas",
    "neckwear", "necklaces", "rings", "watches", "piercings", "badges", "pins", "patches", "beltbuckles",
    "suspenders", "aprons", "holstersshoulder", "holstersleg", "holstersarm", "backpacks", "handbags",
    "dufflebags", "slings",
];
/// Taken off as they are, with no `alt` or `proxy` versions.
const PLAIN: [&str; 3] = ["costume", "cycling", "bracelets"];

/// The two layers of body under the clothes, in either of the two ways models
/// have them.
const BODY: [[u32; 2]; 2] = [
    [joaat("basetops"), joaat("basebottoms")],
    [joaat("bodyuppers"), joaat("bodylowers")],
];

/// Every category hash that comes off.
fn categories() -> Vec<u32> {
    let mut out = Vec::with_capacity(CLOTHES.len() * 3 + PLAIN.len());
    for name in CLOTHES {
        out.push(joaat(name));
        out.push(joaat(&format!("alt{name}")));
        out.push(joaat(&format!("proxy{name}")));
    }
    out.extend(PLAIN.map(joaat));
    out
}

/// What a strip did: categories taken off, and clothing categories left on
/// because they held a piece that couldn't be put back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stripped {
    pub(crate) off: usize,
    pub(crate) kept: usize,
}

/// What to take off a ped drawn with `worn` pieces (item, category): the
/// clothing categories in it, or why nothing may come off. With `may_go`, a
/// category comes off only when every piece drawn in it is one of those
/// items (what can be put back, or was put on by a script); the others stay,
/// counted as kept.
pub(super) fn plan(worn: &[(u32, u32)], may_go: Option<&[u32]>) -> Result<(Vec<u32>, usize), &'static str> {
    let has = |c: u32| worn.iter().any(|&(_, cat)| cat == c);
    if !BODY.iter().any(|[up, down]| has(*up) && has(*down)) {
        return Err("this model has no body under its clothes");
    }
    let goes = |c: u32| {
        may_go.is_none_or(|ok| worn.iter().filter(|&&(_, cat)| cat == c).all(|(item, _)| *item != 0 && ok.contains(item)))
    };
    let mut clothes: Vec<u32> = categories().into_iter().filter(|c| has(*c)).collect();
    clothes.sort_unstable();
    clothes.dedup();
    let (off, kept): (Vec<u32>, Vec<u32>) = clothes.into_iter().partition(|&c| goes(c));
    Ok((off, kept.len()))
}

/// Takes the clothes and accessories off `ped` (with `may_go`, only the
/// categories [`plan`] lets go): what came off and what stayed, or why
/// nothing did.
pub(super) fn strip(ped: Guid, may_go: Option<&[u32]>) -> Result<Stripped, String> {
    let b = base().ok_or("clothes cannot be changed on this game build")?;
    if !read::<[u8; 30]>(b + REMOVE).is_some_and(|got| starts_right(&got)) {
        return Err("clothes cannot be taken off on this game build".into());
    }
    let done = variants::with_drawn_categories(ped, |b, obj, worn| {
        let (off, kept) = match plan(worn, may_go) {
            Ok(planned) => planned,
            Err(why) => return Some(Err(why.to_owned())),
        };
        if !off.is_empty() {
            let slice = Slice { categories: off.as_ptr(), count: off.len() as u32, reserved: 0 };
            // SAFETY: the game's removal by category, first bytes checked
            // above, under the lock `with_drawn_categories` holds; `slice`
            // and `off` outlive the call.
            unsafe {
                let remove: extern "system" fn(usize, *const Slice, usize, u64) = std::mem::transmute(b + REMOVE);
                remove(obj, &slice, 0, FLAGS);
            }
        }
        Some(Ok(Stripped { off: off.len(), kept }))
    });
    done.unwrap_or_else(|| Err("your clothes cannot be read now".into()))
}

/// What a copy wears that its owner doesn't: the readable pieces in its
/// clothing categories that aren't in `wanted` (the owner's whole drawn look),
/// and how many pieces there couldn't be read. The owner took those off with
/// [`strip`] before dressing; a copy made in its model's own outfit still has
/// them, and a shirt over the owner's top stays in sight for good. Only those
/// pieces go: a wanted piece in the same category stays on. Body, face and
/// hair are never named.
///
/// Only from a whole look: one sent from the owner's wardrobe alone (what is
/// drawn did not fit on the wire, or could not be read) leaves out pieces
/// still worn. The proof is the copy's own body layers in `wanted`: they are
/// sent only with everything drawn (`merge_sources_within`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Stale {
    pub(super) items: Vec<u32>,
    pub(super) unread: usize,
}

/// Why nothing may come off a copy.
pub(super) const NOT_WHOLE: &str = "its owner's look came without what is drawn on them";

pub(super) fn plan_stale(worn: &[(u32, u32)], wanted: &[u32]) -> Result<Stale, &'static str> {
    let has = |c: u32| worn.iter().any(|&(_, cat)| cat == c);
    if !BODY.iter().any(|[up, down]| has(*up) && has(*down)) {
        return Err("this model has no body under its clothes");
    }
    let layers: Vec<u32> = BODY.iter().flatten().copied().collect();
    let body: Vec<u32> = worn.iter().filter(|(_, cat)| layers.contains(cat)).map(|&(item, _)| item).collect();
    if body.is_empty() || body.iter().any(|item| *item == 0 || !wanted.contains(item)) {
        return Err(NOT_WHOLE);
    }
    let clothes = categories();
    let mut stale = Stale { items: Vec::new(), unread: 0 };
    for &(item, _) in worn.iter().filter(|(_, cat)| clothes.contains(cat)) {
        if item == 0 {
            stale.unread += 1;
        } else if !wanted.contains(&item) && !stale.items.contains(&item) {
            stale.items.push(item);
        }
    }
    Ok(stale)
}

/// Whether `sent` names every piece a copy could ever take off for it: each
/// piece `drawn` on the owner (item, category, read with nothing left out) in a
/// clothing category or a body layer. A piece the variant read skipped, or one
/// that can't be read, leaves the look not whole, so nothing comes off a copy
/// that may still wear it.
pub(super) fn covers(drawn: &[(u32, u32)], sent: &[u32]) -> bool {
    let clothes = categories();
    let layers: Vec<u32> = BODY.iter().flatten().copied().collect();
    let has_body = BODY.iter().any(|[up, down]| drawn.iter().any(|&(_, c)| c == *up) && drawn.iter().any(|&(_, c)| c == *down));
    has_body
        && drawn
            .iter()
            .filter(|(_, cat)| clothes.contains(cat) || layers.contains(cat))
            .all(|&(item, _)| item != 0 && sent.contains(&item))
}

/// [`covers`] for our own player as drawn now; false when it can't be read.
pub(super) fn covered(ped: Guid, sent: &[u32]) -> bool {
    variants::with_drawn_categories(ped, |_, _, drawn| Some(covers(drawn, sent))).unwrap_or(false)
}

/// Reads what [`plan_stale`] names on a copy, or why it can't be read now.
pub(super) fn stale(ped: Guid, wanted: &[u32]) -> Result<Stale, String> {
    variants::with_drawn_categories(ped, |_, _, worn| Some(plan_stale(worn, wanted).map_err(|why| why.to_owned())))
        .unwrap_or_else(|| Err("the copy's clothes cannot be read now".into()))
}

/// The routine's first bytes as the build has them, or with VODKA's detour
/// over its entry and the rest unchanged.
fn starts_right(got: &[u8; 30]) -> bool {
    got == &REMOVE_STARTS
        || (got[0] == 0xe9 && got[5..DETOURED].iter().all(|&b| b == 0x90) && got[DETOURED..] == REMOVE_STARTS[DETOURED..])
}

#[repr(C)]
struct Slice {
    categories: *const u32,
    count: u32,
    reserved: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn category_names_hash_as_the_game_names_them() {
        assert_eq!(joaat("shirts"), 0x1b3e_549c);
        assert_eq!(joaat("altshirts"), 0xd0c4_e8d3);
        assert_eq!(joaat("proxyshoes"), 0xf861_e7ca);
        assert_eq!(joaat("basetops"), 0x3459_6ce1);
        assert_eq!(joaat("bodyuppers"), 0x3817_131d);
    }

    #[test]
    fn a_copy_loses_only_the_pieces_its_owner_no_longer_wears() {
        let (shirts, tshirts, pants, heads) = (joaat("shirts"), joaat("tshirts"), joaat("pants"), joaat("heads"));
        let (base_top, base_bottom) = (joaat("basetops"), joaat("basebottoms"));
        let stale = |items: Vec<u32>, unread: usize| Ok(Stale { items, unread });
        // The copy: its model's own shirt (10) over the owner's t-shirt (11), the owner's
        // trousers (12), a head (13) the owner has too, and its body.
        let worn = [(1, base_top), (2, base_bottom), (10, shirts), (11, tshirts), (12, pants), (13, heads)];
        assert_eq!(plan_stale(&worn, &[1, 2, 11, 12, 13]), stale(vec![10], 0));
        // Wearing just what the owner wears: nothing comes off.
        assert_eq!(plan_stale(&worn, &[1, 2, 10, 11, 12, 13]), stale(vec![], 0));
        // A wanted piece sharing a category with a stale one stays on: only the stale one goes.
        let mixed = [(1, base_top), (2, base_bottom), (10, shirts), (14, shirts)];
        assert_eq!(plan_stale(&mixed, &[1, 2, 14]), stale(vec![10], 0));
        // A piece that can't be read is counted, so the look is tried again.
        let unread = [(1, base_top), (2, base_bottom), (0, shirts), (10, shirts)];
        assert_eq!(plan_stale(&unread, &[1, 2, 10]), stale(vec![], 1));
        // Body, face and hair never go, and nothing does on a model with no body.
        assert_eq!(plan_stale(&worn, &[1, 2]), stale(vec![10, 11, 12], 0));
        assert!(plan_stale(&[(10, shirts)], &[]).is_err());
        // A look sent from the wardrobe alone has no body layers: it may leave out
        // pieces still worn, so nothing comes off.
        assert_eq!(plan_stale(&worn, &[11, 12]), Err(NOT_WHOLE));
        assert_eq!(plan_stale(&worn, &[1, 11, 12]), Err(NOT_WHOLE));
        let unread_body = [(0, base_top), (2, base_bottom), (10, shirts)];
        assert_eq!(plan_stale(&unread_body, &[2]), Err(NOT_WHOLE));
    }

    #[test]
    fn only_clothes_come_off_and_only_over_a_body() {
        let (shirts, hats, heads, hair) = (joaat("shirts"), joaat("hats"), joaat("heads"), joaat("hair"));
        let body = [joaat("basetops"), joaat("basebottoms")];
        let worn: Vec<(u32, u32)> = [body[0], body[1], shirts, hats, heads, hair, joaat("altpants")]
            .iter()
            .enumerate()
            .map(|(i, &c)| (i as u32 + 1, c))
            .collect();
        let mut want = vec![shirts, hats, joaat("altpants")];
        want.sort_unstable();
        assert_eq!(plan(&worn, None), Ok((want, 0)));
        // The story models' body layers count too.
        assert!(plan(&[(1, joaat("bodyuppers")), (2, joaat("bodylowers")), (3, shirts)], None).is_ok());
        // Clothes that are the skin stay on.
        assert!(plan(&[(1, shirts), (2, hats)], None).is_err());
        assert!(plan(&[(1, body[0]), (2, shirts)], None).is_err());
    }

    #[test]
    fn a_category_with_a_piece_that_cant_go_back_stays_on() {
        let (shirts, hats, pants) = (joaat("shirts"), joaat("hats"), joaat("pants"));
        let worn = [
            (1, joaat("basetops")),
            (2, joaat("basebottoms")),
            (10, shirts),
            (11, hats),
            (12, hats),
            (13, pants),
            (0, pants),
        ];
        // 12 (a second hat) wasn't read, and a pants piece has no item.
        let (off, kept) = plan(&worn, Some(&[10, 11, 13])).unwrap();
        assert_eq!((off, kept), (vec![shirts], 2));
        // With nothing to keep, everything that is clothing comes off.
        let (off, kept) = plan(&worn, None).unwrap();
        assert_eq!((off.len(), kept), (3, 0));
    }

    #[test]
    fn the_routine_is_called_as_built_or_behind_vodkas_detour() {
        assert!(starts_right(&REMOVE_STARTS));
        let mut detoured = REMOVE_STARTS;
        detoured[..DETOURED].copy_from_slice(&[0xe9, 1, 2, 3, 4, 0x90, 0x90, 0x90, 0x90, 0x90]);
        assert!(starts_right(&detoured));
        // Anything else moved is another build: left alone.
        let mut other = detoured;
        other[20] ^= 1;
        assert!(!starts_right(&other));
        let mut short = detoured;
        short[7] = 0xcc;
        assert!(!starts_right(&short));
    }

    #[test]
    fn the_body_and_the_person_are_never_named() {
        let never = ["basetops", "basebottoms", "bodyuppers", "bodylowers", "heads", "eyes", "teeth", "hair",
            "beard", "fingernails", "skintone", "fullbody", "eyelashes", "hairstrands"];
        let off = categories();
        for name in never {
            assert!(!off.contains(&joaat(name)), "{name}");
        }
    }
}
