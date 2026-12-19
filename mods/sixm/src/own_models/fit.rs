//! Offline slot budgeting only. Use the sibling format module from patch 02.
//! No stream encoding or renderer claims: logical counts do not prove byte fit.
#![forbid(unsafe_code)]
use super::format::{MAX_CORNERS, MAX_TRIANGLES, Part, Target};

#[derive(Clone, Copy)]
pub struct Slots {
    pub target: Target,
    pub corners: usize,
    pub triangles: usize,
}

#[derive(Debug, PartialEq)]
pub struct Padding {
    pub copies_of_corner_zero: usize,
    pub copies_of_face_000: usize,
}

/// Check each decoded part against its independent local counts. The input
/// has already passed format::decode; this step checks capacity, not trust.
/// Preserve every supplied index. Extra logical corners repeat the first;
/// repeated [0,0,0] faces have zero area by construction.
pub fn budget(part: &Part, slots: Slots) -> Result<Padding, &'static str> {
    if slots.target != part.target {
        return Err("stock slot identity changed");
    }
    if !(3..=MAX_CORNERS).contains(&slots.corners)
        || !(1..=MAX_TRIANGLES).contains(&slots.triangles)
        || part.corners.len() < 3
        || part.triangles.is_empty()
    {
        return Err("unsupported slot counts");
    }
    Ok(Padding {
        copies_of_corner_zero: slots
            .corners
            .checked_sub(part.corners.len())
            .ok_or("too many corners for stock part")?,
        copies_of_face_000: slots
            .triangles
            .checked_sub(part.triangles.len())
            .ok_or("too many triangles for stock part")?,
    })
}

#[cfg(test)]
mod tests {
    use super::super::format::{Corner, Fingerprint};
    use super::*;

    #[test]
    fn exact_small_oversize_and_wrong_identity() {
        let target = Target {
            lod: 1,
            part: 2,
            vertices: Fingerprint {
                sha256: [1; 32],
                len: 180,
            },
            indices: Fingerprint {
                sha256: [2; 32],
                len: 100,
            },
        };
        let mut slots = Slots {
            target,
            corners: 4,
            triangles: 2,
        };
        let part = Part {
            target,
            corners: [[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.]]
                .map(|position| Corner {
                    position,
                    normal: [0., 0., 1.],
                    rgba: [0; 4],
                    uv: None,
                })
                .into(),
            triangles: vec![[0, 1, 2], [0, 2, 3]],
        };
        assert_eq!(
            budget(&part, slots),
            Ok(Padding {
                copies_of_corner_zero: 0,
                copies_of_face_000: 0,
            })
        );
        slots.corners = 3;
        assert!(budget(&part, slots).is_err());
        slots.corners = 6;
        slots.triangles = 1;
        assert!(budget(&part, slots).is_err());
        slots.triangles = 9;
        assert_eq!(
            budget(&part, slots),
            Ok(Padding {
                copies_of_corner_zero: 2,
                copies_of_face_000: 7,
            })
        );
        slots.target.indices.sha256[0] ^= 1;
        assert!(budget(&part, slots).is_err());
    }
}
