//! Guarded read of the shared script-entity tracker's counts. Never writes to it.

use crate::map_objects::TrackerCount;
use crate::pool::{copy, title_at_hand};

const TRACKER: usize = 0x7BC_4FD8;
const REGISTER: usize = 0xCB_5900;
const REGISTER_BYTES: [u8; 12] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x38];
const INIT: usize = 0x16C_BE00;
const INIT_BYTES: [u8; 12] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0xa8];
const EMPTY: usize = 0x1_FFFE;
const HEAD: usize = 40;

fn parse(b: &[u8]) -> Option<TrackerCount> {
    let b = b.get(..HEAD)?;
    let word = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
    // Constructor stores the backing pointer, stride and capacity; the
    // register/return paths update used. Offset 32 is the lower free-list head.
    let (backing, stride, size, used, free) = (
        u64::from_le_bytes(b[..8].try_into().unwrap()), word(8), word(12), word(16), word(32),
    );
    if backing <= 0x1_0000 || stride != 120 || !(1..=EMPTY).contains(&size)
        || used > size || (free != EMPTY && free >= size)
    {
        return None;
    }
    Some(TrackerCount { used, size, free_empty: free == EMPTY })
}

fn read_head<const N: usize>() -> Option<(usize, [u8; N])> {
    let base = title_at_hand()?;
    let mut bytes = [0; 12];
    if !copy(base.checked_add(REGISTER)?, &mut bytes) || bytes != REGISTER_BYTES
        || !copy(base.checked_add(INIT)?, &mut bytes) || bytes != INIT_BYTES {
        return None;
    }
    let global = base.checked_add(TRACKER)?;
    let mut pointer = [0; 8];
    let mut after = [0; 8];
    let mut head = [0; N];
    if !copy(global, &mut pointer) { return None; }
    let address = usize::try_from(u64::from_le_bytes(pointer)).ok()?;
    if !copy(address, &mut head) || !copy(global, &mut after) || pointer != after {
        return None;
    }
    Some((address, head))
}

pub(crate) fn count() -> Option<TrackerCount> {
    parse(&read_head::<HEAD>()?.1)
}

// The census reads the free-list table pointer as well, but never runs on the
// frame's admission path. A sample must reconcile exactly with the used count.
const CENSUS_HEAD: usize = 56;
const STRIDE: usize = 120;
const CENSUS_MAX: usize = 1024;
const INDEX_MASK: u32 = 0x1ffff;

#[derive(Debug, PartialEq, Eq)]
struct Census {
    used: usize,
    size: usize,
    null_entity: usize,
    distinct: usize,
    duplicates: usize,
    guarded: usize,
}

fn census(head: &[u8; CENSUS_HEAD], links: &[u8], rows: &[u8]) -> Option<Census> {
    let c = parse(head)?;
    let n = c.size;
    if n > CENSUS_MAX || links.len() != 4*n || rows.len() != STRIDE*n { return None; }
    let mut free = vec![false; n];
    let mut index = u32::from_le_bytes(head[32..36].try_into().ok()?) as usize;
    let mut length = 0;
    while index != EMPTY {
        if *free.get(index)? { return None; }
        free[index] = true;
        length += 1;
        index = (u32::from_le_bytes(links[4*index..4*index+4].try_into().ok()?) & INDEX_MASK) as usize;
    }
    if length + c.used != n { return None; }
    let (mut null_entity, mut duplicates, mut guarded) = (0, 0, 0);
    let mut seen = std::collections::HashSet::new();
    for (is_free, row) in free.into_iter().zip(rows.chunks_exact(STRIDE)) {
        if is_free { continue; }
        // Only compare the bytes; never dereference or print an entity pointer.
        let entity = u64::from_le_bytes(row[104..112].try_into().ok()?);
        if entity == 0 { null_entity += 1; }
        else if !seen.insert(entity) { duplicates += 1; }
        if row[112] & 2 != 0 { guarded += 1; }
    }
    Some(Census { used: c.used, size: n, null_entity, distinct: seen.len(), duplicates, guarded })
}

fn read_census() -> Option<Census> {
    let (pointer, head) = read_head::<CENSUS_HEAD>()?;
    let n = parse(&head)?.size;
    if n > CENSUS_MAX { return None; }
    let at = |off| usize::try_from(u64::from_le_bytes(head[off..off+8].try_into().unwrap())).ok();
    let (table, data) = (at(40)?, at(0)?);
    let (mut links, mut rows) = (vec![0;4*n], vec![0;STRIDE*n]);
    let (mut links_again, mut rows_again) = (vec![0;4*n], vec![0;STRIDE*n]);
    if !copy(table, &mut links) || !copy(data, &mut rows)
        || !copy(table, &mut links_again) || !copy(data, &mut rows_again)
        || links != links_again || rows != rows_again
        || read_head::<CENSUS_HEAD>()? != (pointer, head) { return None; }
    census(&head, &links, &rows)
}

pub(crate) fn census_status() -> String {
    let Some(c) = read_census() else { return "; tracker row census unavailable".into() };
    format!("; row census {}/{} distinct={} duplicate={} null={} guarded={}",
        c.used, c.size, c.distinct, c.duplicates, c.null_entity, c.guarded)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(stride: u32, size: u32, used: u32, free: u32) -> [u8; HEAD] {
        let mut b = [0; HEAD];
        b[..8].copy_from_slice(&0x10_0000u64.to_le_bytes());
        for (at, v) in [(8, stride), (12, size), (16, used), (32, free)] {
            b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        b
    }

    #[test]
    fn reads_runtime_size_and_honors_empty_free_list() {
        assert_eq!(parse(&sample(120, 768, 31, 32)), Some(TrackerCount { used: 31, size: 768, free_empty: false }));
        assert!(parse(&sample(120, 400, 400, EMPTY as u32)).unwrap().free_empty);
    }

    #[test]
    fn census_reconciles_occupied_rows_without_following_entity_links() {
        let mut head = [0; CENSUS_HEAD];
        head[..HEAD].copy_from_slice(&sample(120, 5, 4, 1));
        let mut links = [0; 20];
        links[4..8].copy_from_slice(&((EMPTY as u32) | 0x20000).to_le_bytes());
        let mut rows = [0; 5*STRIDE];
        for (i, entity, flag) in [(0, 100u64, 0), (1, 200, 2), (2, 100, 2), (3, 0, 0), (4, 300, 2)] {
            rows[i*STRIDE+104..i*STRIDE+112].copy_from_slice(&entity.to_le_bytes());
            rows[i*STRIDE+112] = flag;
        }
        assert_eq!(census(&head, &links, &rows), Some(Census {
            used: 4, size: 5, null_entity: 1, distinct: 2, duplicates: 1, guarded: 2,
        }));
        links[4..8].copy_from_slice(&1u32.to_le_bytes());
        assert!(census(&head, &links, &rows).is_none(), "cyclic free list");
        links[4..8].copy_from_slice(&9u32.to_le_bytes());
        assert!(census(&head, &links, &rows).is_none(), "out of bounds");
        links[4..8].copy_from_slice(&(EMPTY as u32).to_le_bytes());
        head[16..20].copy_from_slice(&3u32.to_le_bytes());
        assert!(census(&head, &links, &rows).is_none(), "count mismatch");
    }

    #[test]
    fn rejects_unbacked_or_inconsistent_tracker() {
        for bad in [sample(119, 400, 31, 32), sample(120, 0, 0, 0),
            sample(120, 400, 401, EMPTY as u32), sample(120, 400, 31, 400)]
        {
            assert!(parse(&bad).is_none());
        }
        let mut empty = sample(120, 400, 31, 32);
        empty[..8].fill(0);
        assert!(parse(&empty).is_none());
    }
}
