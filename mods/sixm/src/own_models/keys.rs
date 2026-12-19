//! Models under keys of their own: a server's named model gets a key no game model has, and the
//! game knows it as it knows its own models, with no stock prop given up for it.
//!
//! The game is given a model info for the key, a copy of a template model's (`like`), whose shape
//! comes from a drawable slot of its own. That slot streams the template's file, so the game
//! loads a copy of it for the key alone. The place hook ([`super::slots`]) then knows that copy's
//! blocks by their slot, and ours go in over them; the template's own blocks stay stock.
//!
//! Made on the game's thread under the native lock, once per key in a session: what is made stays
//! until the game exits (a new version of a model is a new key).
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use crate::game_notice::{Code, holds};

/// `sub_1400BF810(key, &tagged, mode) -> info`: the model lookup.
const LOOKUP: Code = Code {
    rva: 0xB_F810,
    bytes: "56 57 55 53 48 85 C9 74 4B 44 8B 15",
};
/// `sub_142677550(&module, &tagged, _, key)`: takes a free model info cell (zeroed, in use), writes
/// its tagged index and puts `key` in its bucket. Reads only the module number at `+0xC`.
const RESERVE: Code = Code {
    rva: 0x267_7550,
    bytes: "41 57 41 56 41 54 56 57 53 48 83 EC",
};
/// `sub_145248D70(_, def) -> info`: the game's own maker of a model info of the def's type, in the
/// info pool (global `+0x98F14D0`: +0 the infos, +8 their stride). Ours must be there: the info's
/// deleting destructor gives its memory back to that pool by `(info - base) / stride` (seen live:
/// infos of our own memory, more than one, lost the GPU). The type is the def's vtable's `+8`.
const INFO_NEW: Code = Code {
    rva: 0x524_8D70,
    bytes: "56 48 83 EC 20 48 8B 02 48 8D 0D",
};
/// The info pool: +0 the infos, +8 the stride.
const INFO_POOL: usize = 0x98F_14D0;
/// What of an info is the model's own (the rest the maker sets up: lists, counts): its bounds,
/// distances and flags, shape slot, key, dictionary, kind; and its type flags.
const DEFINITION: [(usize, usize); 2] = [(0x08, 0x90), (0x98, 0xA8)];
/// The drawable and fragment stores' allocate (their vtables' `+0xE0`): a free slot named `name`
/// (a shape slot is named by its model's key).
const ALLOCATE: Code = Code {
    rva: 0x63_9710,
    bytes: "41 56 56 57 53 48 83 EC 28 48 8B 41",
};

/// The model store: +4 the bucket count; bucket `b` (`key % count`) at +8 + b*0x58. A bucket's
/// second map, sorted by key: +0x48 its entries {u64 key, u32 value, 4 unused}, +0x50 the count
/// (u16), +0x52 the room (u16). The value names the file that describes the model; the request
/// of a key it doesn't list loads nothing, and the object factory drops the key's objects.
const MODELS: usize = 0x76D_5CD0;
/// The info table: +0 its cells, +8 the stride.
const MODEL_TABLE: usize = 0x76D_5C98;
const DRAWABLE_STORE: usize = 0xA92_E7D0;
const FRAGMENT_STORE: usize = 0xA92_E8A0;
/// The module array and the model info module's number in it (module: +8 its first handle,
/// +0x38 its loaded bitmap by cell).
const MODULES: usize = 0xABC_D210;
const MODEL_INFO_MODULE: usize = 0xAB5_D128;
/// The streamer's tables by handle: the streaming entry (u32), the registered and dependency bits.
const STREAM_CAP: usize = 0xABC_C590;
const STREAM_OF: usize = 0xABC_C598;
const REGISTERED_BITS: usize = 0xABC_C5A0;
const DEPENDENCY_BITS: usize = 0xABC_C5B0;
/// The stream manager; +0x16850 its loaded bitmap by handle.
const MANAGER: usize = 0x764_B240;

/// The size of a base model info: the info pool's stride.
const INFO_BYTES: usize = 0xC0;
const NO_SLOT: u32 = 0x3F_FFFF;

/// The keys made this session: key ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã‚Â ÃƒÂ¢Ã¢â€šÂ¬Ã¢â€žÂ¢ (kind, shape slot).
static MADE: Mutex<Option<HashMap<u64, (u8, u32)>>> = Mutex::new(None);

const MAX_ABANDONED: usize = 8;
// No coordinated release path is proven for the game's independent
// reservations. Failed attempts after allocation consume this session budget.
static ABANDONED: Mutex<Vec<u64>> = Mutex::new(Vec::new());

pub(super) fn supported() -> bool {
    crate::pool::title_at_hand().is_some()
        && [&LOOKUP, &RESERVE, &ALLOCATE, &INFO_NEW]
            .into_iter()
            .all(holds)
}

/// The shape slot of `key`, made now if it isn't yet, from `like`'s info.
pub(super) fn make(key: u64, like: u64, route: &super::swaps::SlotRoute) -> Result<(u8, u32), String> {
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    let made = made.get_or_insert_with(HashMap::new);
    if let Some(&s) = made.get(&key) {
        if route.get() != Some(&s) { bind(route, s)?; }
        return Ok(s);
    }
    let mut abandoned = ABANDONED.lock().unwrap_or_else(|e| e.into_inner());
    check_budget(&abandoned, key)?;
    if !supported() {
        return Err("this game build can't take models of their own".into());
    }
    let base = crate::pool::title_at_hand().ok_or("the game is not ready for keyed models")?;
    super::slots::hook(base)?;
    let s = crate::pool::with_native_lock(|base| {
        // SAFETY: the build and entry points were checked above; every table read is
        // checked readable first (`at`), and written only where the game itself keeps it.
        unsafe { make_locked(base, key, like, &mut abandoned, route) }
    })
    .ok_or("the game's lock isn't there")??;
    made.insert(key, s);
    Ok(s)
}

/// Route an already published key before swapping in a new finder.
pub(super) fn known_slot(key: u64) -> Option<(u8, u32)> {
    MADE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(&key).copied()
}

fn bind(route: &super::swaps::SlotRoute, slot: (u8, u32)) -> Result<(), String> {
    route.set(slot).map_err(|_| "the shape route was already bound".into())
}

/// Load from our published, currently resolved drawable slot. No fragment
/// or unknown key participates in the private shader-layout contract.
pub(super) fn owned_drawable(base: usize, (kind, slot): (u8, u32)) -> Option<usize> {
    if kind != 2 { return None; }
    let store = base.checked_add(DRAWABLE_STORE)?;
    if slot >= at::<u32>(store + 0x44).ok()? { return None; }
    let table = at::<usize>(store + 0x38).ok()?;
    let d = at::<usize>(table.checked_add(slot as usize * 8)?).ok()?;
    (d > 0x10000 && d.is_multiple_of(8) && d.checked_add(0x8c8).is_some()).then_some(d)
}

/// The keys made this session.
pub(super) fn made() -> usize {
    MADE.lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map_or(0, HashMap::len)
}

/// Each key made: its shape slot, and what the store holds there (the loaded shape, or 0). Two
/// slots holding one shape would be one load given to both.
pub(super) fn report() -> String {
    let made: Vec<(u64, (u8, u32))> = MADE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map_or_else(Vec::new, |m| m.iter().map(|(k, v)| (*k, *v)).collect());
    let Some(base) = crate::pool::title() else {
        return "no game".into();
    };
    let mut held = HashMap::new();
    let mut rows = Vec::new();
    for (key, (kind, slot)) in &made {
        let store = base
            + if *kind == 1 {
                FRAGMENT_STORE
            } else {
                DRAWABLE_STORE
            };
        let shape = at::<usize>(store + 0x38)
            .and_then(|o| at::<usize>(o + *slot as usize * 8))
            .unwrap_or(usize::MAX);
        if shape != 0 && shape != usize::MAX {
            *held.entry(shape).or_insert(0) += 1;
        }
        rows.push((*key, *slot, shape));
    }
    let shared = held.values().filter(|&&n| n > 1).count();
    let loaded = rows
        .iter()
        .filter(|r| r.2 != 0 && r.2 != usize::MAX)
        .count();
    let mut out = format!(
        "{} key(s), {loaded} with a shape loaded, {shared} shape(s) held by more than one slot",
        rows.len()
    );
    for (key, slot, shape) in rows {
        out += &format!(
            "; {key:016x} slot {slot:#x} shape {shape:#x}{}",
            if held.get(&shape).is_some_and(|&n| n > 1) {
                " SHARED"
            } else {
                ""
            }
        );
    }
    out
}

fn at<T: Copy>(a: usize) -> Result<T, String> {
    let mut b = [0u8; 16];
    let n = std::mem::size_of::<T>();
    if a == 0 || !crate::pool::copy(a, &mut b[..n]) {
        return Err(format!("unreadable game memory at {a:#x}"));
    }
    // SAFETY: n bytes were copied; T is plain data of at most 16 bytes.
    Ok(unsafe { (b.as_ptr() as *const T).read_unaligned() })
}

fn region(base: usize, count: usize, stride: usize, align: usize) -> Result<(), String> {
    region_named("model table", base, count, stride, align)
}

fn region_named(what: &str, base: usize, count: usize, stride: usize, align: usize) -> Result<(), String> {
    let len = count
        .checked_mul(stride)
        .filter(|&n| n != 0)
        .ok_or("invalid model table size")?;
    if base <= 0x1_0000
        || base % align != 0
        || base.checked_add(len).is_none()
        || !super::hook::writable_key_data(base, len)
    {
        super::hook::forget_key_regions();
        return Err(format!("the {what} at {base:#x} ({count} x {stride} bytes) is not a fully writable range"));
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Slots {
    first: u32,
    room: u32,
}

impl Slots {
    fn new(first: u32, room: u32, handles: u32) -> Result<Self, String> {
        if room == 0
            || room > NO_SLOT
            || handles == 0
            || handles > 0x1000_0000
            || first.checked_add(room).is_none_or(|end| end > handles)
        {
            return Err("model or shape handles exceed the stream table".into());
        }
        Ok(Self { first, room })
    }

    fn handle(self, index: u32) -> Result<usize, String> {
        if index >= self.room {
            return Err("the allocator returned an out-of-range slot".into());
        }
        Ok((self.first + index) as usize)
    }

    fn available(self, used: u32) -> Result<(), String> {
        if used >= self.room {
            Err("the store has no free slot".into())
        } else {
            Ok(())
        }
    }
}

fn pool_index(addr: usize, base: usize, stride: usize, room: usize) -> Result<usize, String> {
    let offset = addr
        .checked_sub(base)
        .filter(|_| stride != 0)
        .ok_or("info outside the model pool")?;
    let index = offset / stride;
    if offset % stride != 0 || index >= room {
        return Err("the info is outside the model pool capacity".into());
    }
    Ok(index)
}

#[derive(Clone, Copy)]
struct Bits(usize);

impl Bits {
    fn measured(base: usize, offset: usize, count: u32) -> Result<Self, String> {
        let addr = at::<usize>(base + offset)?;
        let words = at::<u32>(base + offset + 8)?;
        let bits = at::<u32>(base + offset + 12)?;
        if bits < count || words < bits.div_ceil(32) {
            return Err("the stream bitmap is shorter than its handle table".into());
        }
        Self::table(addr, count)
    }

    fn table(addr: usize, bits: u32) -> Result<Self, String> {
        region_named("stream bitmap", addr, bits.div_ceil(32) as usize, 4, 4)?;
        Ok(Self(addr))
    }

    fn read(self, index: usize) -> Result<bool, String> {
        Ok(at::<u32>(self.0 + (index >> 5) * 4)? & (1 << (index & 31)) != 0)
    }

    // Index and range are checked by the registration preflight.
    unsafe fn set(self, index: usize, on: bool) {
        let word = unsafe { &*((self.0 + (index >> 5) * 4) as *const AtomicU32) };
        if on {
            word.fetch_or(1 << (index & 31), Ordering::SeqCst);
        } else {
            word.fetch_and(!(1 << (index & 31)), Ordering::SeqCst);
        }
    }
}

#[derive(Clone, Copy)]
struct StreamValue {
    entry: u32,
    registered: bool,
    dependency: bool,
}

#[derive(Clone, Copy)]
struct Streams {
    entries: usize,
    registered: Bits,
    dependency: Bits,
}

impl Streams {
    fn read(self, i: usize) -> Result<StreamValue, String> {
        Ok(StreamValue {
            entry: at::<u32>(self.entries + i * 4)?,
            registered: self.registered.read(i)?,
            dependency: self.dependency.read(i)?,
        })
    }

    unsafe fn write(self, i: usize, v: StreamValue) {
        unsafe {
            ((self.entries + i * 4) as *mut u32).write_volatile(v.entry);
            self.registered.set(i, v.registered);
            self.dependency.set(i, v.dependency);
        }
    }
}

/// Where `key` goes in a sorted map's entries (16 bytes each), and the entry there if it is `key`.
fn sorted_at(entries: usize, n: usize, key: u64) -> Result<(usize, bool), String> {
    let (mut lo, mut hi) = (0, n);
    while lo < hi {
        let mid = (lo + hi) / 2;
        let k = at::<u64>(entries + mid * 16)?;
        if k == key {
            return Ok((mid, true));
        }
        if k < key { lo = mid + 1 } else { hi = mid }
    }
    Ok((lo, false))
}

/// The value `key` has in its bucket's sorted map.
fn file_of(base: usize, key: u64) -> Result<u32, String> {
    let bucket = bucket(base, key)?;
    let (entries, n) = (
        at::<usize>(bucket + 0x48)?,
        at::<u16>(bucket + 0x50)? as usize,
    );
    match sorted_at(entries, n, key)? {
        (i, true) => at::<u32>(entries + i * 16 + 8),
        _ => Err(format!("the template {key:016x} names no file")),
    }
}

fn bucket(base: usize, key: u64) -> Result<usize, String> {
    let count = at::<u32>(base + MODELS + 4)?;
    if count == 0 {
        return Err("the model store is empty".into());
    }
    Ok(base + MODELS + 8 + 0x58 * (key % u64::from(count)) as usize)
}

static RETAINED: AtomicUsize = AtomicUsize::new(0);
const MAP_BUDGET: usize = 16 * 1024 * 1024;

struct MapPlan {
    bucket: usize,
    entries: usize,
    count: u16,
    room: Option<u16>,
    bytes: Box<[u8]>,
}

impl MapPlan {
    fn prepare(base: usize, key: u64, file: u32) -> Result<Self, String> {
        let bucket = bucket(base, key)?;
        region_named("bucket map header", bucket + 0x48, 12, 1, 8)?;
        let entries = at::<usize>(bucket + 0x48)?;
        let n = at::<u16>(bucket + 0x50)? as usize;
        let room = at::<u16>(bucket + 0x52)? as usize;
        let next_room = growth_capacity(n, room)?;
        let (i, there) = sorted_at(entries, n, key)?;
        if there {
            return Err("the model file map already has the key".into());
        }
        let mut all = vec![0u8; n * 16];
        if n > 0 && !crate::pool::copy(entries, &mut all) {
            return Err("the model map can't be read".into());
        }
        let mut row = [0u8; 16];
        row[..8].copy_from_slice(&key.to_le_bytes());
        row[8..12].copy_from_slice(&file.to_le_bytes());
        all.splice(i * 16..i * 16, row);
        let room = if n < room && entries & 7 == 0 && super::hook::writable_key_data(entries, all.len())
        {
            None
        } else {
            let size = next_room * 16;
            if !fits_budget(RETAINED.load(Ordering::Relaxed), size, MAP_BUDGET) {
                return Err("the model map cannot grow within its session budget".into());
            }
            all.resize(size, 0);
            Some(next_room as u16)
        };
        let bytes = all.into_boxed_slice();
        if room.is_some() && bytes.as_ptr() as usize & 7 != 0 {
            return Err("the new model map is not aligned".into());
        }
        Ok(Self {
            bucket,
            entries,
            count: (n + 1) as u16,
            room,
            bytes,
        })
    }

    // The same native lock covers preparation through publication.
    unsafe fn publish(self) {
        let Self {
            bucket,
            entries,
            count,
            room,
            bytes,
        } = self;
        unsafe {
            if let Some(room) = room {
                RETAINED.fetch_add(bytes.len(), Ordering::Relaxed);
                let fresh = Box::leak(bytes).as_mut_ptr() as usize;
                ((bucket + 0x48) as *mut usize).write_volatile(fresh);
                ((bucket + 0x50) as *mut u16).write_volatile(count);
                ((bucket + 0x52) as *mut u16).write_volatile(room);
            } else {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), entries as *mut u8, bytes.len());
                ((bucket + 0x50) as *mut u16).write_volatile(count);
            }
        }
    }
}

fn growth_capacity(count: usize, room: usize) -> Result<usize, String> {
    let max = usize::from(u16::MAX);
    if count > room || count >= max || room > max {
        return Err("the model map is full or inconsistent".into());
    }
    Ok((room.max(8) * 2).min(max).max(count + 1))
}

fn fits_budget(used: usize, added: usize, limit: usize) -> bool {
    used.checked_add(added).is_some_and(|total| total <= limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_or_inconsistent_map_refuses_growth() {
        let fake = [u16::MAX; 2];
        assert!(growth_capacity(fake[0].into(), fake[1].into()).is_err());
        assert!(growth_capacity(9, 8).is_err());
        assert_eq!(growth_capacity(65534, 65534).unwrap(), 65535);
        assert!(fits_budget(48, 16, 64));
        assert!(!fits_budget(49, 16, 64));
        assert!(!fits_budget(usize::MAX, 1, usize::MAX));
    }
}

fn check_budget(abandoned: &[u64], key: u64) -> Result<(), String> {
    if abandoned.contains(&key) {
        return Err("an earlier registration for this key did not finish".into());
    }
    if abandoned.len() >= MAX_ABANDONED {
        return Err("the session reached its failed-registration limit".into());
    }
    Ok(())
}

trait Registration {
    fn shape(&mut self) -> Result<u32, String>;
    fn stage(&mut self, slot: u32) -> Result<(), String>;
    fn definition(&mut self, slot: u32) -> Result<usize, String>;
    fn reserve(&mut self) -> Result<u32, String>;
    fn publish(self, slot: u32, info: usize, tagged: u32) -> Result<(u8, u32), String>;
}

fn finish(
    key: u64,
    mut tx: impl Registration,
    abandoned: &mut Vec<u64>,
) -> Result<(u8, u32), String> {
    check_budget(abandoned, key)?;
    let result = (|| {
        let slot = tx.shape()?;
        tx.stage(slot)?;
        let info = tx.definition(slot)?;
        let tagged = tx.reserve()?;
        tx.publish(slot, info, tagged)
    })();
    if result.is_err() {
        abandoned.push(key);
    }
    result
}

type Lookup = extern "system" fn(u64, *mut u32, u64) -> usize;
type Reserve = extern "system" fn(*const u32, *mut u32, usize, u64) -> usize;
type Allocate = extern "system" fn(usize, *mut u32, usize, u64) -> usize;
type NewInfo = extern "system" fn(usize, *const usize) -> usize;

struct GameRegistration<'a> {
    route: &'a super::swaps::SlotRoute,
    key: u64,
    kind: u8,
    store: usize,
    records: usize,
    shape_slots: Slots,
    model_slots: Slots,
    cells: usize,
    model_used: usize,
    module_no: u32,
    infos: usize,
    info_room: usize,
    template_vtable: usize,
    template_slot: u32,
    definition: [u8; INFO_BYTES],
    type_of: usize,
    streams: Streams,
    shape_stream: StreamValue,
    model_stream: StreamValue,
    loaded: Bits,
    model_loaded: Bits,
    files: MapPlan,
    lookup: Lookup,
    allocate: Allocate,
    reserve: Reserve,
    new_info: NewInfo,
}

impl Registration for GameRegistration<'_> {
    fn shape(&mut self) -> Result<u32, String> {
        let mut tagged = u32::MAX;
        (self.allocate)(self.store, &raw mut tagged, 0, self.key);
        let slot = tagged & NO_SLOT;
        self.shape_slots.handle(slot)?;
        let record = self.records + slot as usize * 16;
        if at::<u64>(record)? != self.key || at::<u32>(record + 8)? != slot {
            return Err("the shape store did not reserve the requested record".into());
        }
        Ok(slot)
    }

    fn stage(&mut self, slot: u32) -> Result<(), String> {
        bind(self.route, (self.kind, slot))
    }

    fn definition(&mut self, slot: u32) -> Result<usize, String> {
        let vtable = [0usize, self.type_of];
        let def = [vtable.as_ptr() as usize];
        let clone = (self.new_info)(0, def.as_ptr());
        pool_index(clone, self.infos, INFO_BYTES, self.info_room)?;
        if at::<usize>(clone)? != self.template_vtable {
            return Err("the game made a model info of the wrong type".into());
        }
        region_named("new model info", clone, 1, INFO_BYTES, 8)?;
        let shape = (self.template_slot & !NO_SLOT) | slot;
        self.definition[0x58..0x5C].copy_from_slice(&shape.to_le_bytes());
        for (from, to) in DEFINITION {
            // SAFETY: this is a checked fresh pool slot, still unpublished.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    self.definition[from..to].as_ptr(),
                    (clone + from) as *mut u8,
                    to - from,
                );
            }
        }
        Ok(clone)
    }

    fn reserve(&mut self) -> Result<u32, String> {
        self.model_slots.available(at::<u32>(self.model_used)?)?;
        let module = [0, 0, 0, self.module_no];
        let mut tagged = u32::MAX;
        // The engine adds its first-map entry but leaves the cell null.
        // We add no info pointer or sorted file entry until publication.
        (self.reserve)(module.as_ptr(), &raw mut tagged, 0, self.key);
        self.model_slots.handle(tagged & NO_SLOT)?;
        if (tagged >> 22) & 0x3f != self.module_no {
            return Err("the model store returned a cell for the wrong module".into());
        }
        Ok(tagged)
    }

    fn publish(self, slot: u32, clone: usize, tagged: u32) -> Result<(u8, u32), String> {
        let cell = (tagged & NO_SLOT) as usize;
        let sh = self.shape_slots.first as usize + slot as usize;
        let mh = self.model_slots.first as usize + cell;
        // SAFETY: same native lock, all ranges checked, actual indices validated.
        // Complete the metadata before exposing the pointer; the file map goes last.
        unsafe {
            ((clone + 0x5C) as *mut u32).write_volatile(tagged);
            self.streams.write(sh, self.shape_stream);
            self.streams.write(mh, self.model_stream);
            self.loaded.set(sh, false);
            self.loaded.set(mh, false);
            self.model_loaded.set(cell, false);
            (&*((self.cells + cell * 8) as *const AtomicUsize)).store(clone, Ordering::Release);
            self.files.publish();
        }
        let mut back = u32::MAX;
        if (self.lookup)(self.key, &raw mut back, 0) != clone {
            return Err("the model was published but did not pass the lookup check".into());
        }
        Ok((self.kind, slot))
    }
}

/// # Safety
/// Holds the native lock and uses only the entry points checked by supported.
unsafe fn make_locked(
    base: usize,
    key: u64,
    like: u64,
    abandoned: &mut Vec<u64>,
    route: &super::swaps::SlotRoute,
) -> Result<(u8, u32), String> {
    let lookup: Lookup = unsafe { std::mem::transmute(base + LOOKUP.rva) };
    let mut tagged = u32::MAX;
    if lookup(key, &raw mut tagged, 0) != 0 {
        return Err("the game already has this model key".into());
    }
    let mut like_tag = u32::MAX;
    let info = lookup(like, &raw mut like_tag, 0);
    if info == 0 {
        return Err("the game has no template model".into());
    }
    let kind = at::<u8>(info + 0x84)? & 7;
    let store = base
        + match kind {
            1 => FRAGMENT_STORE,
            2 => DRAWABLE_STORE,
            _ => return Err("the template is not a drawable or fragment".into()),
        };
    let template_slot = at::<u32>(info + 0x58)?;
    let allocate = at::<usize>(at::<usize>(store)? + 0xE0)?;
    if allocate != base + ALLOCATE.rva {
        return Err("the shape store isn't the one this build has".into());
    }

    let handles = at::<u32>(base + STREAM_CAP)?;
    if at::<u32>(base + STREAM_CAP + 4)? != handles {
        return Err("stream handle capacities disagree".into());
    }
    let shape_slots = Slots::new(at::<u32>(store + 8)?, at::<u32>(store + 0x44)?, handles)?;
    shape_slots.available(at::<u32>(store + 0x48)?)?;
    let shape_from = template_slot & NO_SLOT;
    let shape_handle = shape_slots.handle(shape_from)?;
    let records = at::<usize>(store + 0x80)?;
    region_named("shape records", records, shape_slots.room as usize, 16, 8)?;
    region_named("shape objects", at::<usize>(store + 0x38)?, shape_slots.room as usize, 8, 8)?;
    let record = records + shape_from as usize * 16;
    if at::<u64>(record)? != like || at::<u32>(record + 8)? != shape_from {
        return Err("the template shape record does not match".into());
    }

    let table = base + MODEL_TABLE;
    let cells = at::<usize>(table)?;
    let room = at::<u32>(table + 0xC)?;
    let model_used = table + 0x10;
    let module_no = at::<u32>(base + MODEL_INFO_MODULE)?;
    if at::<u32>(table + 8)? != 8 || module_no > 0x3f || (like_tag >> 22) & 0x3f != module_no {
        return Err("the model table stride or module does not match the template".into());
    }
    let module = at::<usize>(at::<usize>(base + MODULES)? + module_no as usize * 8)?;
    if at::<u32>(module + 0x44)? != room {
        return Err("the model module room does not match the model table".into());
    }
    let model_slots = Slots::new(at::<u32>(module + 8)?, room, handles)?;
    model_slots.available(at::<u32>(model_used)?)?;
    let model_handle = model_slots.handle(like_tag & NO_SLOT)?;
    if shape_slots.first < model_slots.first + model_slots.room
        && model_slots.first < shape_slots.first + shape_slots.room
    {
        return Err("the shape and model stream handle ranges overlap".into());
    }
    region_named("model cells", cells, room as usize, 8, 8)?;
    let streams = Streams {
        entries: at::<usize>(base + STREAM_OF)?,
        registered: Bits::measured(base, REGISTERED_BITS, handles)?,
        dependency: Bits::measured(base, DEPENDENCY_BITS, handles)?,
    };
    region_named("stream entries", streams.entries, handles as usize, 4, 4)?;
    let shape_stream = streams.read(shape_handle)?;
    let model_stream = streams.read(model_handle)?;
    let manager = at::<usize>(base + MANAGER)?;
    let loaded = Bits::table(at::<usize>(manager + 0x16850)?, handles)?;
    let model_loaded = Bits::table(at::<usize>(module + 0x38)?, room)?;

    let pool = at::<usize>(base + INFO_POOL)?;
    let infos = at::<usize>(pool)?;
    let info_room = at::<u32>(pool + 0xC)? as usize;
    if at::<u32>(pool + 8)? as usize != INFO_BYTES || info_room > NO_SLOT as usize {
        return Err("the info pool layout doesn't match".into());
    }
    pool_index(info, infos, INFO_BYTES, info_room)?;
    // The pool's pages are committed as it grows: only the slot the game hands out is checked
    // (below, before anything is written to it), not the whole pool's room.
    let template_vtable = at::<usize>(info)?;
    let mut definition = [0u8; INFO_BYTES];
    if !crate::pool::copy(info, &mut definition) {
        return Err("the template's info can't be read".into());
    }
    definition[0x60..0x68].copy_from_slice(&key.to_le_bytes());
    let type_of = (base + INFO_NEW.rva + 0xF)
        .wrapping_add_signed(at::<i32>(base + INFO_NEW.rva + 0xB)? as isize);
    let files = MapPlan::prepare(base, key, file_of(base, like)?)?;
    finish(
        key,
        GameRegistration {
            route,
            key,
            kind,
            store,
            records,
            shape_slots,
            model_slots,
            cells,
            model_used,
            module_no,
            infos,
            info_room,
            template_vtable,
            template_slot,
            definition,
            type_of,
            streams,
            shape_stream,
            model_stream,
            loaded,
            model_loaded,
            files,
            lookup,
            allocate: unsafe { std::mem::transmute(allocate) },
            reserve: unsafe { std::mem::transmute(base + RESERVE.rva) },
            new_info: unsafe { std::mem::transmute(base + INFO_NEW.rva) },
        },
        abandoned,
    )
}

#[cfg(test)]
mod transaction_tests {
    use super::*;

    struct Fake<'a> {
        trace: &'a mut Vec<&'static str>,
        fail: &'static str,
    }

    impl Fake<'_> {
        fn record(&mut self, stage: &'static str) -> Result<(), String> {
            self.trace.push(stage);
            if stage == self.fail {
                Err(stage.into())
            } else {
                Ok(())
            }
        }
    }

    impl Registration for Fake<'_> {
        fn shape(&mut self) -> Result<u32, String> {
            self.record("shape")?;
            Ok(7)
        }
        fn stage(&mut self, _: u32) -> Result<(), String> {
            self.record("shape route")
        }

        fn definition(&mut self, slot: u32) -> Result<usize, String> {
            assert_eq!(slot, 7);
            self.record("private definition")?;
            Ok(9)
        }
        fn reserve(&mut self) -> Result<u32, String> {
            self.record("empty cell")?;
            Ok(4)
        }
        fn publish(mut self, slot: u32, info: usize, tagged: u32) -> Result<(u8, u32), String> {
            assert_eq!((slot, info, tagged), (7, 9, 4));
            self.trace
                .extend(["stream tables", "cell pointer", "sorted file map"]);
            self.record("lookup")?;
            Ok((2, slot))
        }
    }

    #[test]
    fn failed_native_stages_do_not_publish_and_success_lists_last() {
        let order = [
            "shape",
            "shape route",
            "private definition",
            "empty cell",
            "stream tables",
            "cell pointer",
            "sorted file map",
            "lookup",
        ];
        for (i, &fail) in order[..4].iter().enumerate() {
            let (mut trace, mut failures) = (Vec::new(), Vec::new());
            assert!(
                finish(
                    11,
                    Fake {
                        trace: &mut trace,
                        fail
                    },
                    &mut failures
                )
                .is_err()
            );
            assert_eq!(trace, order[..=i]);
            assert_eq!(failures, [11]);
        }
        let (mut trace, mut failures) = (Vec::new(), Vec::new());
        assert_eq!(
            finish(
                11,
                Fake {
                    trace: &mut trace,
                    fail: ""
                },
                &mut failures
            ),
            Ok((2, 7))
        );
        assert_eq!(trace, order);
        assert!(failures.is_empty());
        trace.clear();
        assert!(
            finish(
                13,
                Fake {
                    trace: &mut trace,
                    fail: "lookup"
                },
                &mut failures
            )
            .is_err()
        );
        assert_eq!(
            trace, order,
            "a failed receipt is after complete publication"
        );
        assert_eq!(failures, [13]);
    }

    #[test]
    fn invalid_indices_and_full_tables_refuse() {
        let slots = Slots::new(100, 4, 104).unwrap();
        assert_eq!(slots.handle(3), Ok(103));
        assert!(slots.handle(4).is_err());
        assert!(slots.available(3).is_ok());
        assert!(slots.available(4).is_err());
        assert!(Slots::new(100, 5, 104).is_err());
        assert!(Slots::new(u32::MAX, 2, 104).is_err());
        assert!(Slots::new(100, 0, 104).is_err());
        let base = 0x10000usize;
        assert_eq!(
            pool_index(base + 2 * INFO_BYTES, base, INFO_BYTES, 3),
            Ok(2)
        );
        assert!(pool_index(base + 3 * INFO_BYTES, base, INFO_BYTES, 3).is_err());
        assert!(pool_index(base + 1, base, INFO_BYTES, 3).is_err());
        assert!(pool_index(base - 1, base, INFO_BYTES, 3).is_err());
        assert!(pool_index(base, base, 0, 3).is_err());
    }

    #[test]
    fn eight_failed_attempts_stop_without_retrying_or_touching_more_slots() {
        let mut failures = Vec::new();
        for key in 1..=MAX_ABANDONED as u64 {
            let mut trace = Vec::new();
            assert!(
                finish(
                    key,
                    Fake {
                        trace: &mut trace,
                        fail: "shape"
                    },
                    &mut failures
                )
                .is_err()
            );
            assert_eq!(trace, ["shape"]);
            trace.clear();
            assert!(
                finish(
                    key,
                    Fake {
                        trace: &mut trace,
                        fail: ""
                    },
                    &mut failures
                )
                .is_err()
            );
            assert!(trace.is_empty());
        }
        let mut trace = Vec::new();
        assert!(
            finish(
                999,
                Fake {
                    trace: &mut trace,
                    fail: ""
                },
                &mut failures
            )
            .is_err()
        );
        assert!(trace.is_empty());
        assert_eq!(failures.len(), 8);
    }
}
