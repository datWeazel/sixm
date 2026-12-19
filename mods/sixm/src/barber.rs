//! Keep renderer-confirmed hair and facial hair in the outfit when a large
//! look forces capture to fall back to the inventory.
use crate::ride::{PROTAG_JASON, PROTAG_LUCIA};

// Ordinary catalog item IDs from https://kerosene.gg/research/database/wardrobe/.
const JASON: &[u32] = &[
    0x2410_0908,
    0xae89_3a57,
    0xe2e1_e38b,
    0xaef8_b93e,
    0xd4d9_b2d2,
    0x4340_4776,
    0xc81a_2fcb,
    0xc3ae_c1fa,
];
const LUCIA: &[u32] = &[
    0x655e_f880,
    0xdeea_2f5c,
    0xcad7_df59,
    0x32e4_d122,
    0x79c7_07cf,
    0xc0c1_78e0,
    0xb85b_7b98,
    0x1b4d_bfc8,
];
const BEARD: &[u32] = &[
    0x35c8_dfd6,
    0x6731_42a6,
    0x013d_77f8,
    0x04bc_fef3,
    0x6ee5_e30b,
    0x5278_2a30,
];

fn styles(model: u64, beard: bool) -> &'static [u32] {
    match (model, beard) {
        (PROTAG_JASON, false) => JASON,
        (PROTAG_JASON, true) => BEARD,
        (PROTAG_LUCIA, false) => LUCIA,
        _ => &[],
    }
}

pub(super) fn include_worn(model: u64, items: &mut Vec<u32>, drawn: &[u32]) {
    for beard in [false, true] {
        let mut matches = styles(model, beard)
            .iter()
            .copied()
            .filter(|id| drawn.contains(id));
        if let Some(id) = matches.next()
            && matches.next().is_none()
            && !items.contains(&id)
            && items.len() < super::WIRE_ITEMS
        {
            items.push(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outfit::{
        self, BASE_VARIANT, Capture, WIRE_ITEMS, merge_sources, wire_look_variants,
    };

    #[test]
    fn no_ambiguous_styles_or_displacement_of_a_full_wardrobe() {
        let mut items = vec![1];
        include_worn(PROTAG_JASON, &mut items, &[JASON[0], JASON[1], LUCIA[0]]);
        assert_eq!(items, [1]);
        let mut full: Vec<_> = (1..=WIRE_ITEMS as u32).collect();
        let before = full.clone();
        include_worn(PROTAG_JASON, &mut full, &[JASON[0], BEARD[0]]);
        assert_eq!(full, before);
    }

    #[test]
    fn observer_receives_a_haircut_then_its_replacement_with_the_beard_intact() {
        let model = PROTAG_JASON;
        let mut capture = Capture::default();
        assert!(capture.model_ready(model));
        let mut looks = Vec::new();
        let beard = BEARD[0];
        // The title can draw more than 32 pieces. Only the shirt is in
        // inventory. Hair and beard are confirmed by the renderer.
        for cut in [JASON[0], JASON[1], JASON[1]] {
            let mut inv = vec![1];
            let mut drawn: Vec<_> = (1..=40).collect();
            drawn.extend([cut, beard]);
            include_worn(model, &mut inv, &drawn);
            let (sample, off) = merge_sources(
                Some(inv),
                Some(&drawn),
                capture.last.as_deref(),
                &capture.off_evidence,
                |item| Some(drawn.contains(&item)),
            );
            capture.off_evidence = off;
            let (items, pairs) = capture
                .sampled(
                    sample,
                    Some(vec![(cut, BASE_VARIANT), (beard, BASE_VARIANT)]),
                    false,
                )
                .unwrap();
            let wire = wire_look_variants(model, pairs, None).unwrap();
            assert!(items.contains(&1) && items.contains(&cut) && items.contains(&beard));
            assert!(wire.pairs.contains(&(cut, BASE_VARIANT)));
            looks.push((items, wire));
        }
        // The first missing sample alone doesn't authorize a removal.
        assert!(looks[1].0.contains(&JASON[0]));
        assert!(!looks[2].0.contains(&JASON[0]));
        outfit::tests::check_relay(looks);
    }
}
