//! Where each player of an admin's group move lands around its centre. The
//! game lays the slots out and the server's test bot follows it, so both read
//! this one layout rather than keep copies that drift apart.

/// How many players a group can place (`GROUP_LIMIT` on the server).
pub const GROUP_SLOTS: u8 = 250;
/// The rings of builds up to 191, kept exactly: slots 0 to 63 land in the same
/// spot on every build, so a group of old and new games never shares one. The
/// server gives older games only these (`OLD_GROUP_SLOTS` on the server). Cars
/// have over 12 m between them.
const OLD_RINGS: [(u16, f32); 4] = [(6, 16.0), (12, 29.0), (18, 42.0), (28, 55.0)];
/// How far apart (m) the slots past the old rings are, along a ring and
/// between rings: an admin's move takes everybody out of their car, so all
/// arrive on foot.
const SLOT_SPACING: f32 = 5.0;
/// The first ring past the old ones (m).
const NEXT_RING: f32 = 60.0;

/// The slot's offset (m, x and y) from the centre, the nearest ring first.
/// Slots 0 to 63 as builds up to 191 lay them out; the last of
/// [`GROUP_SLOTS`] is 70 m out. `None` past the last slot.
pub fn group_offset(slot: u8) -> Option<[f32; 2]> {
    if slot >= GROUP_SLOTS {
        return None;
    }
    let mut at = u16::from(slot);
    let mut ring = None;
    for (count, radius) in OLD_RINGS {
        if at < count {
            ring = Some((count, radius));
            break;
        }
        at -= count;
    }
    let (count, radius) = match ring {
        Some(r) => r,
        None => {
            let mut radius = NEXT_RING;
            loop {
                let count = (std::f32::consts::TAU * radius / SLOT_SPACING) as u16;
                if at < count {
                    break (count, radius);
                }
                at -= count;
                radius += SLOT_SPACING;
            }
        }
    };
    let angle = f32::from(at) * std::f32::consts::TAU / f32::from(count);
    let (dy, dx) = angle.sin_cos();
    Some([radius * dx, radius * dy])
}

#[test]
fn the_rings_are_where_the_old_builds_put_them_and_end_70_m_out() {
    let far = |slot| group_offset(slot).map(|[x, y]| x.hypot(y));
    // Slots 6 to 17 on the 29 m ring, 18 to 35 on 42 m, 36 to 63 on 55 m.
    for (slot, radius) in [
        (0, 16.0),
        (5, 16.0),
        (6, 29.0),
        (17, 29.0),
        (18, 42.0),
        (30, 42.0),
        (35, 42.0),
        (36, 55.0),
        (63, 55.0),
        (64, 60.0),
    ] {
        assert!((far(slot).unwrap() - radius).abs() < 1e-3, "slot {slot}");
    }
    assert!((far(GROUP_SLOTS - 1).unwrap() - 70.0).abs() < 1e-3);
    assert_eq!(group_offset(GROUP_SLOTS), None);
}
