//! Cooperative registration budget and verified Windows regions used only by keyed writes.
use std::time::Duration;

pub(super) const FRAME: Duration = Duration::from_millis(2);

/// Starts one unit even with no budget left; never starts another after the deadline.
/// Units cannot be preempted: this is a dispatch budget, not a hard wall clock cap.
pub(super) fn slice(mut elapsed: impl FnMut() -> Duration, mut one: impl FnMut() -> bool) {
    while one() {
        if elapsed() >= FRAME { break; }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(super) struct Region {
    pub base: usize,
    pub allocation_base: usize,
    pub allocation_protect: u32,
    pub partition: u16,
    pub region_size: usize,
    pub state: u32,
    pub protect: u32,
    pub kind: u32,
}

impl Region {
    pub(super) fn end(self, here: usize, data: bool) -> Option<usize> {
        let writable_heap = matches!(self.kind, 0x20000 | 0x40000) && self.protect & (4 | 8 | 0x40 | 0x80) != 0;
        let writable_image = data && self.kind == 0x100_0000 && self.protect & (4 | 8) != 0;
        if self.state != 0x1000 || self.protect & (0x100 | 1) != 0
            || !(writable_heap || writable_image) || here < self.base {
            return None;
        }
        self.base.checked_add(self.region_size).filter(|&end| here < end)
    }
}

/// Bounded exact VirtualQuery snapshots, never widen or combine regions.
/// Only use for title registration tables proved live under the native lock:
/// these are not a general-purpose proof for a resource-owned pointer.
#[derive(Default)]
pub(super) struct Regions(Vec<Region>);

impl Regions {
    pub(super) const fn new() -> Self { Self(Vec::new()) }
    pub(super) fn clear(&mut self) { self.0.clear(); }

    pub(super) fn check(&mut self, at: usize, len: usize, mut query: impl FnMut(usize) -> Option<Region>) -> bool {
        let Some(end) = at.checked_add(len).filter(|_| len != 0) else {
            self.clear(); return false;
        };
        let mut here = at;
        while here < end {
            if let Some(next) = self.0.iter().rev().find_map(|&r| r.end(here, true)) {
                here = next;
                continue;
            }
            let Some((r, next)) = query(here).and_then(|r| r.end(here, true).map(|next| (r, next))) else {
                self.clear(); return false;
            };
            // A miss may see an expanded or replaced region. Discard overlapping snapshots.
            self.0.retain(|old| old.base >= next || old.base.saturating_add(old.region_size) <= r.base);
            if self.0.len() == 64 { self.0.remove(0); }
            self.0.push(r);
            here = next;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, collections::VecDeque};

    fn region(base: usize, region_size: usize) -> Region {
        Region { base, region_size, state: 0x1000, protect: 4, kind: 0x20000, ..Region::default() }
    }

    #[test]
    fn regions_hit_miss_span_and_do_not_widen() {
        let mut cache = Regions::new();
        let mut queries = vec![];
        let mut query = |here| {
            queries.push(here);
            match here { 17 => Some(region(16, 16)), 32 => Some(region(32, 8)), _ => None }
        };
        assert!(cache.check(17, 1, &mut query));
        assert!(cache.check(31, 9, &mut query));
        assert!(cache.check(16, 24, &mut query));
        assert!(!cache.check(39, 2, &mut query));
        assert_eq!(queries, [17, 32, 40]);
    }

    #[test]
    fn failed_write_check_invalidates_all_cached_proof() {
        let mut cache = Regions::new();
        assert!(cache.check(16, 1, |_| Some(region(16, 16))));
        assert!(!cache.check(32, 1, |_| Some(Region { protect: 0x104, ..region(32, 16) })));
        assert!(!cache.check(16, 1, |_| None));
        assert!(!cache.check(usize::MAX, 2, |_| panic!("do not query an overflow")));
        assert!(!cache.check(20, 1, |_| Some(region(21, 16))));
    }

    #[test]
    fn frame_slices_keep_order_and_move_past_failures() {
        let ms = Cell::new(0);
        let mut work = VecDeque::from([(1, true), (2, false), (3, true)]);
        let mut attempted = Vec::new();
        let mut drain = |at: u64| {
            ms.set(at);
            slice(|| Duration::from_millis(ms.get()), || {
                let Some((k, ok)) = work.pop_front() else { return false };
                attempted.push((k, ok));
                ms.set(ms.get()+1);
                !work.is_empty()
            });
        };
        drain(0);
        drain(3);
        assert!(work.is_empty());
        assert_eq!(attempted, [(1, true), (2, false), (3, true)]);
    }
}
