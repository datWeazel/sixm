//! Which store slot the game is placing a loaded model into, on this thread, right now.
//!
//! The streaming loader puts a loaded drawable into its store through the store's place
//! function (dispatch slot 3): `place(store, slot, resource)`. The drawable is built from the
//! resource inside that call. A hook on the entry of the three places a model's shape can come
//! from (the drawable store, the fragment store and the drawable dictionary store, the same
//! kinds as a model info's `+0x84 & 7`) keeps the slot in a thread-local for the length of the
//! call, so code deeper in the same call sees which slot a buffer belongs to.
use crate::entry_hook::{self, Entry, Hooked};
use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

/// The kinds, as a model info's `+0x84 & 7` names its store.
pub(super) const FRAGMENT: u8 = 1;
pub(super) const DRAWABLE: u8 = 2;
pub(super) const DICTIONARY: u8 = 3;

/// All three places begin `push r14; push rsi; push rdi; push rbx; sub rsp, 0x238`.
const PLACE_ENTRY: &[u8] = &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x81, 0xEC, 0x38, 0x02, 0x00, 0x00];

static HOOKS: [Entry; 3] = [
    Entry { what: "drawable store place", rva: 0x54_BB90, bytes: PLACE_ENTRY, moved: 5 },
    Entry { what: "fragment store place", rva: 0x79_45C0, bytes: PLACE_ENTRY, moved: 5 },
    Entry { what: "drawable dictionary store place", rva: 0x23C_C5C0, bytes: PLACE_ENTRY, moved: 5 },
];
const KINDS: [u8; 3] = [DRAWABLE, FRAGMENT, DICTIONARY];

static TRAMPOLINES: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

struct Flight<'a>(&'a AtomicUsize);
impl<'a> Flight<'a> {
    fn enter(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::AcqRel);
        Self(count)
    }
}
impl Drop for Flight<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

static HOOKED: AtomicBool = AtomicBool::new(false);
static UNDO: Mutex<Option<Hooked>> = Mutex::new(None);
/// Places seen, per kind.
static PLACED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

thread_local! {
    static LOADING: Cell<u32> = const { Cell::new(NONE) };
}
const NONE: u32 = u32::MAX;

/// The slot being placed on this thread: (kind, slot index of 22 bits).
pub(super) fn loading() -> Option<(u8, u32)> {
    let v = LOADING.with(Cell::get);
    (v != NONE).then(|| ((v >> 24) as u8, v & 0x3F_FFFF))
}

/// Tests: this thread places `slot` (or nothing) from now on, as a hooked place would.
#[cfg(test)]
pub(super) fn set_loading(slot: Option<(u8, u32)>) {
    LOADING.with(|l| l.set(slot.map_or(NONE, |(kind, at)| u32::from(kind) << 24 | (at & 0x3F_FFFF))));
}

type Place = extern "system" fn(usize, u32, usize) -> usize;

fn run(i: usize, store: usize, slot: u32, resource: usize) -> usize {
    let _flight = Flight::enter(&IN_FLIGHT);
    PLACED[i].fetch_add(1, Ordering::Relaxed);
    let at = TRAMPOLINES[i].load(Ordering::Acquire);
    // SAFETY: the trampoline runs the title's own entry, made before the hook went in.
    let place: Place = unsafe { std::mem::transmute::<usize, Place>(at) };
    let before = LOADING.with(|l| l.replace(u32::from(KINDS[i]) << 24 | (slot & 0x3F_FFFF)));
    let r = place(store, slot, resource);
    LOADING.with(|l| l.set(before));
    r
}

extern "system" fn on_drawable(store: usize, slot: u32, resource: usize) -> usize {
    run(0, store, slot, resource)
}
extern "system" fn on_fragment(store: usize, slot: u32, resource: usize) -> usize {
    run(1, store, slot, resource)
}
extern "system" fn on_dictionary(store: usize, slot: u32, resource: usize) -> usize {
    run(2, store, slot, resource)
}

/// Puts the hooks in, once.
pub(super) fn hook(base: usize) -> Result<(), String> {
    let mut undo = UNDO.lock().unwrap_or_else(|e| e.into_inner());
    if undo.is_some() {
        return if HOOKED.load(Ordering::Acquire) { Ok(()) } else { Err("slot hooks are shutting down".into()) };
    }
    // An entry jump and the first instruction in run are not atomic.
    // Pin up front so a late arrival is safe even after a successful drain.
    if !super::hook::pin_this_dll() {
        return Err("the slot hook module could not be retained".into());
    }
    let ons = [on_drawable as *const () as usize, on_fragment as *const () as usize, on_dictionary as *const () as usize];
    let list: Vec<(&Entry, usize)> = HOOKS.iter().zip(ons).collect();
    let ready = entry_hook::prepare(base, &list)?;
    for (t, at) in TRAMPOLINES.iter().zip(&ready.trampolines) {
        t.store(*at, Ordering::Release);
    }
    *undo = Some(entry_hook::commit(ready)?);
    HOOKED.store(true, Ordering::Release);
    Ok(())
}

/// Takes the hooks out (on unload).
pub(super) fn unhook() {
    let mut undo = UNDO.lock().unwrap_or_else(|e| e.into_inner());
    HOOKED.store(false, Ordering::Release);
    let end = std::time::Instant::now() + std::time::Duration::from_millis(500);
    while IN_FLIGHT.load(Ordering::Acquire) != 0 {
        if std::time::Instant::now() >= end {
            // Leave the installed, process-pinned forwarding path alone.
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    if let Some(h) = undo.take() {
        entry_hook::restore_entries(&h);
    }
}

/// Places seen per kind (drawable, fragment, dictionary); `None` when not hooked.
pub(super) fn placed() -> Option<[u64; 3]> {
    HOOKED.load(Ordering::Acquire).then(|| PLACED.each_ref().map(|p| p.load(Ordering::Relaxed)))
}

/// The model store (`sub_1400BF810` reads it): +4 the bucket count; bucket `b` at
/// +8 + b*0x58: +4 its key count, +8 the keys, +0x18 their indices into the info table.
const MODELS: usize = 0x76D_5CD0;
/// The info table: +0 its cells, +8 the stride, +0x28 the bitmap of cells in use.
const MODEL_TABLE: usize = 0x76D_5C98;

fn read<T: Copy + Default>(at: usize) -> Option<T> {
    let mut b = vec![0u8; std::mem::size_of::<T>()];
    // SAFETY: `copy` checked every byte readable; T is plain data.
    crate::pool::copy(at, &mut b).then(|| unsafe { (b.as_ptr() as *const T).read_unaligned() })
}

/// The game's own model lookup, `sub_1400BF810(key, &index, mode) -> info`: it finds models
/// the plain walk of the store below misses (seen live: a donor that loads and grows).
const LOOKUP: crate::game_notice::Code = crate::game_notice::Code { rva: 0xB_F810, bytes: "56 57 55 53 48 85 C9 74 4B 44 8B 15" };

/// The store and slot a model's shape comes from, from its info (`+0x84 & 7` the kind,
/// `+0x58` the slot): known for every model the game knows, loaded or not.
pub(super) fn slot_of(base: usize, key: u64) -> Option<(u8, u32)> {
    let info = info_in_store(base, key).or_else(|| {
        if !crate::game_notice::holds(&LOOKUP) {
            return None;
        }
        let mut index = [0u32; 8];
        // SAFETY: the code is the expected lookup (checked above); it only reads the store and
        // writes the index into our buffer.
        let lookup: extern "system" fn(u64, *mut u32, u64) -> usize = unsafe { std::mem::transmute(base + LOOKUP.rva) };
        let info = lookup(key, index.as_mut_ptr(), 0);
        (info != 0).then_some(info)
    })?;
    let kind = read::<u8>(info + 0x84)? & 7;
    let slot = read::<u32>(info + 0x58)? & 0x3F_FFFF;
    (slot != 0x3F_FFFF).then_some((kind, slot))
}

/// Every model in the store whose shape has a slot: (key, kind, slot).
pub(super) fn registered(base: usize) -> Vec<(u64, u8, u32)> {
    let s = base + MODELS;
    let t = base + MODEL_TABLE;
    let (Some(buckets), Some(cells), Some(stride), Some(bitmap)) =
        (read::<u32>(s + 4), read::<usize>(t), read::<u32>(t + 8), read::<usize>(t + 0x28))
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for b in 0..buckets.min(1 << 20) as usize {
        let bucket = s + 8 + 0x58 * b;
        let (Some(n), Some(keys), Some(ix)) = (read::<u32>(bucket + 4), read::<usize>(bucket + 8), read::<usize>(bucket + 0x18)) else {
            continue;
        };
        for i in 0..n.min(1 << 20) as usize {
            let (Some(key), Some(index)) = (read::<u64>(keys + i * 8), read::<u32>(ix + i * 4)) else { continue };
            let c = (index & 0x3F_FFFF) as usize;
            if c == 0x3F_FFFF || read::<u8>(bitmap + (c >> 3)).is_none_or(|m| m & (1 << (c & 7)) == 0) {
                continue;
            }
            let Some(info) = read::<usize>(cells + c * stride as usize).filter(|&p| p != 0) else { continue };
            let (Some(kind), Some(slot)) = (read::<u8>(info + 0x84), read::<u32>(info + 0x58)) else { continue };
            let slot = slot & 0x3F_FFFF;
            if slot != 0x3F_FFFF {
                out.push((key, kind & 7, slot));
            }
        }
    }
    out
}

/// A model's info by a walk of the store, without the lookup's exclusions.
fn info_in_store(base: usize, key: u64) -> Option<usize> {
    let s = base + MODELS;
    let buckets = u64::from(read::<u32>(s + 4)?);
    if buckets == 0 {
        return None;
    }
    let bucket = s + 8 + 0x58 * (key % buckets) as usize;
    let (count, keys, indices) = (read::<u32>(bucket + 4)? as usize, read::<usize>(bucket + 8)?, read::<usize>(bucket + 0x18)?);
    let index = (0..count.min(1 << 20)).find(|i| read::<u64>(keys + i * 8) == Some(key)).and_then(|i| read::<u32>(indices + i * 4))?;
    let t = base + MODEL_TABLE;
    let (cells, stride, bitmap) = (read::<usize>(t)?, read::<u32>(t + 8)? as usize, read::<usize>(t + 0x28)?);
    let i = (index & 0x3F_FFFF) as usize;
    if i == 0x3F_FFFF || read::<u8>(bitmap + (i >> 3))? & (1 << (i & 7)) == 0 {
        return None;
    }
    read::<usize>(cells + i * stride).filter(|&info| info != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_flight_counts_nested_calls_until_both_return() {
        let count = AtomicUsize::new(0);
        let first = Flight::enter(&count);
        {
            let _second = Flight::enter(&count);
            assert_eq!(count.load(Ordering::Acquire), 2);
        }
        assert_eq!(count.load(Ordering::Acquire), 1);
        drop(first);
        assert_eq!(count.load(Ordering::Acquire), 0);
    }

    #[test]
    fn the_entries_can_move() {
        for e in &HOOKS {
            assert!(entry_hook::movable(e.bytes, e.moved), "{}", e.what);
        }
    }

    #[test]
    fn the_slot_is_this_threads_for_the_call_only() {
        assert_eq!(loading(), None);
        LOADING.with(|l| l.set(u32::from(DRAWABLE) << 24 | 0x12_3456));
        assert_eq!(loading(), Some((DRAWABLE, 0x12_3456)));
        std::thread::spawn(|| assert_eq!(loading(), None)).join().unwrap();
        LOADING.with(|l| l.set(NONE));
    }
}
