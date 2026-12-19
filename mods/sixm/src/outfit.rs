// Portions ported from GotTwoApples (https://github.com/TideOPL/GotTwoApples), mp/src/sync/players/looks.rs and crates/gottwoapples-game/src/ped/looks.rs, by TideOPL, GPL-3.0-or-later.
//! Players' clothes. Each game reads what its own player wears and sends the
//! items' hashes; the others dress that player's puppet in them.
//!
//! Reading the inventory and putting an item on are title functions with no
//! native, so this works on the one build they were found in and does
//! nothing on another.

#[path = "outfit_made.rs"]
pub(crate) mod made;
#[path = "outfit_own.rs"]
mod own;
#[path = "outfit_queue.rs"]
mod queue;
#[path = "outfit_variants.rs"]
mod variants;
#[path = "outfit_hat.rs"]
mod hat;
#[path = "barber.rs"]
mod barber;
#[path = "outfit_strip.rs"]
mod strip;
#[path = "outfit_cover.rs"]
mod cover;
pub(crate) use cover::{report as cover_report, tick as cover_tick, undo as cover_undo, unload as cover_unload};
#[allow(unused_imports)]
pub use variants::{active_variants, variant_context};
pub(crate) use own::{Look, MOST_ITEMS};
pub(crate) use strip::Stripped;

use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use larp_mod_api::natives as n;
use larp_mod_api::{Args, Guid, Mod, game};

/// The build: its headers' time stamp and image size.
const STAMP: u32 = 0x6af7_83d4;
const SIZE: u32 = 0x0b06_d000;

const LOCK: usize = 0x4B40;
const UNLOCK: usize = 0x4D9_DAB0;
const NATIVE_LOCK: usize = 0xAAD_44E0;
const PED_OBJECT: usize = 0x526_E340;
const INVENTORY: usize = 0x4D_D470;
const DESCRIBE: usize = 0x1A6_7930;
const PUT_ON: usize = 0x279_7AE0;
/// A ped's personality slot from its entity id, or 0 (see [`set_player_personality`]).
const PERSONALITY_SLOT: usize = 0xBB_8540;
/// Writes a personality hash for an entity id; `_SET_PED_PERSONALITY` calls it
/// for anyone but a player.
const PERSONALITY_WRITE: usize = 0xB4_B170;
/// The personality functions' first bytes, checked on their own: a build
/// where they differ loses only the player's personality, not the rest here.
const PERSONALITY_BYTES: [(usize, [u8; 8]); 2] = [
    (PERSONALITY_SLOT, [0x89, 0xc8, 0x25, 0x00, 0x00, 0x3e, 0x00, 0x3d]),
    (PERSONALITY_WRITE, [0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x89, 0xcf]),
];
/// Each function's first bytes, so a different or patched title is left alone.
const FIRST_BYTES: [(usize, [u8; 8]); 4] = [
    (PED_OBJECT, [0x56, 0x48, 0x83, 0xec, 0x20, 0xe8, 0x86, 0x8f]),
    (INVENTORY, [0x48, 0x83, 0xec, 0x28, 0xe8, 0x17, 0x00, 0x00]),
    (DESCRIBE, [0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28]),
    (PUT_ON, [0x56, 0x57, 0x48, 0x81, 0xec, 0x98, 0x00, 0x00]),
];

/// The most items sent or put on.
const MOST: usize = queue::MAX_LOOKS_ITEMS;
/// Most items one look puts on the wire. Older clients inspect at most 32 and
/// take old clothes off only once the whole list is confirmed, so a longer list
/// would leave them stuck on the old look. Until support for more is negotiated,
/// a look over this limit is not sent (as on main) and the last one stands.
const WIRE_ITEMS: usize = 32;
/// Wire cap on `LookVariants::pairs` so older 32-cap servers and clients keep
/// colour variants and `preset` intact instead of dropping the whole payload.
const WIRE_VARIANT_PAIRS: usize = 32;
/// Whether the server lets in only this build (`Welcome::same_build`). Then
/// every reader takes [`MOST`] items, and a character drawn from more than
/// [`WIRE_ITEMS`] pieces with nothing in its wardrobe is still sent: before,
/// such players were seen in the model's own clothes for good.
static SAME_BUILD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Told on every connect.
pub fn server_same_build(same_build: Option<u32>) {
    SAME_BUILD.store(same_build == Some(larp_net::BUILD), std::sync::atomic::Ordering::Relaxed);
}

/// Most items (and colour pairs) one look may put on the wire now.
fn wire_items() -> usize {
    if SAME_BUILD.load(std::sync::atomic::Ordering::Relaxed) { MOST } else { WIRE_ITEMS }
}
/// A puppet is looked over this often, and items not on yet are tried again.
const AGAIN: Duration = Duration::from_secs(3);
/// A placed person is looked over this often while some of its clothes are
/// not on yet: it is out of sight until they are (`peds.place`).
const PLACED_AGAIN: Duration = Duration::from_millis(250);
/// How long after a placed person is first dressed its clothes are first
/// read: it was found, and its own came off, before this is asked.
const PLACED_READY: Duration = Duration::from_millis(300);
/// The normal colour key, put on when no key is wanted.
const BASE_VARIANT: u32 = 0x44e2_1c90;

unsafe extern "system" {
    fn VirtualQuery(at: *const u8, info: *mut [usize; 6], size: usize) -> usize;
    fn ReadProcessMemory(process: isize, at: *const u8, to: *mut u8, size: usize, got: *mut usize) -> i32;
}

/// The value at `at`, if it can be read. `ReadProcessMemory` on ourselves
/// fails on a bad address. (Asking `VirtualQuery` first cost most of a
/// second per look at an inventory in the title's address space.)
fn read<T: Copy>(at: usize) -> Option<T> {
    if at < 0x10000 {
        return None;
    }
    let mut value = std::mem::MaybeUninit::<T>::uninit();
    let mut got = 0usize;
    // SAFETY: copies into a buffer of T's size; -1 is this process.
    let ok = unsafe { ReadProcessMemory(-1, at as *const u8, value.as_mut_ptr().cast(), size_of::<T>(), &mut got) };
    // SAFETY: all of it was written; T is plain data here.
    (ok != 0 && got == size_of::<T>()).then(|| unsafe { value.assume_init() })
}

/// The title's image, found by its headers.
fn base() -> Option<usize> {
    static BASE: OnceLock<Option<usize>> = OnceLock::new();
    *BASE.get_or_init(|| {
        let is = |start: usize| {
            let pe = start + read::<u32>(start + 0x3C).unwrap_or(0).min(0x300) as usize;
            read::<u16>(start) == Some(0x5A4D) && read::<u32>(pe) == Some(0x4550) && read::<u32>(pe + 8) == Some(STAMP) && read::<u32>(pe + 24 + 56) == Some(SIZE)
        };
        let checked = |start: usize| FIRST_BYTES.iter().all(|(rva, bytes)| read::<[u8; 8]>(start + rva) == Some(*bytes)).then_some(start);
        // Found already, without the walk below.
        if let Some(start) = crate::pool::title().filter(|&b| is(b)) {
            return checked(start);
        }
        let mut at = 0x10000usize;
        let mut info = [0usize; 6];
        // SAFETY: walks the address space by asking about it.
        while unsafe { VirtualQuery(at as *const u8, &mut info, size_of_val(&info)) } != 0 {
            let (start, allocation, region) = (info[0], info[1], info[3]);
            if start == allocation && is(start) {
                return checked(start);
            }
            at = start.checked_add(region)?;
        }
        None
    })
}

/// The same locally catalogued, type-four preset constructor used during
/// CREATE_PED default resolution. Only a model and preset *key* arrive over
/// the network. The title regenerates every other byte locally.
pub(crate) fn spawn_preset_descriptor(model:u64, preset:u32) -> Option<[u32;3]> {
    if model == 0 || preset == 0 { return None; }
    let b = base()?;
    const LOOKUP: usize = 0x0BF810;
    const BUILD: usize = 0x27946F0;
    if read::<[u8;8]>(b+LOOKUP)? != [0x56,0x57,0x55,0x53,0x48,0x85,0xc9,0x74]
        || read::<[u8;8]>(b+BUILD)? != [0x56,0x48,0x83,0xec,0x20,0x48,0x89,0xce] { return None; }
    // Same lock as CREATE_PED wrapper +4BC8D12. Keep the model lookup and
    // constructor inside one lock lifetime. Everything passed out is by value.
    unsafe {
        let lock:extern "system" fn(usize)=std::mem::transmute(b+LOCK);
        let unlock:extern "system" fn(usize)=std::mem::transmute(b+UNLOCK);
        let lookup:extern "system" fn(u64,usize,u32)->usize=std::mem::transmute(b+LOOKUP);
        let build:extern "system" fn(*mut u32,u64,u32)->usize=std::mem::transmute(b+BUILD);
        lock(b+NATIVE_LOCK);
        let out = (||{
            let info=lookup(model,0,0);
            if info==0 || read::<u8>(info.checked_add(0x99)?)? & 7 != 6 {return None;}
            let local_model=read::<u64>(info.checked_add(0x60)?)?;
            if local_model!=model {return None;}
            let mut d=[0u32;3];
            build(d.as_mut_ptr(),local_model,preset);
            (d[0]==preset && d[2]&0xf==4 && d[2]&0x100==0).then_some(d)
        })();
        unlock(b+NATIVE_LOCK);
        out
    }
}

/// The preset key `ped`'s look was made from: `Some(None)` when it has none,
/// `None` when it can't be read on this build.
pub(crate) fn preset_of(ped: Guid) -> Option<Option<u32>> {
    variants::active_preset(ped)
}

/// The look made to measure (`made`) `ped` was made from, by the two words that
/// name it: `Some(None)` for any other ped, `None` while it can't be read.
pub(crate) fn made_from(ped: Guid) -> Option<Option<[u32; 2]>> {
    variants::made_from(ped)
}

/// Calls `title+rva` under the native lock.
///
/// # Safety
/// `rva` is a function of this build and `a` what it takes.
unsafe fn call(base: usize, rva: usize, a: [u64; 6]) -> u64 {
    // SAFETY: the caller's.
    unsafe {
        let lock: extern "system" fn(usize) = std::mem::transmute(base + LOCK);
        let unlock: extern "system" fn(usize) = std::mem::transmute(base + UNLOCK);
        let f: extern "system" fn(u64, u64, u64, u64, u64, u64) -> u64 = std::mem::transmute(base + rva);
        lock(base + NATIVE_LOCK);
        let r = f(a[0], a[1], a[2], a[3], a[4], a[5]);
        unlock(base + NATIVE_LOCK);
        r
    }
}

/// Gives the player's ped a personality, which `_SET_PED_PERSONALITY` won't
/// (see `moves`). The title's writer (`title+B4B170`) doesn't check that the
/// entity has a personality slot and would write through a null one, so its
/// own lookup goes first. An unknown hash is ignored by the writer.
pub(crate) fn set_player_personality(ped: Guid, hash: u32) -> Option<()> {
    static CHECKED: OnceLock<Option<usize>> = OnceLock::new();
    let b = (*CHECKED.get_or_init(|| {
        let b = base()?;
        PERSONALITY_BYTES.iter().all(|(rva, bytes)| read::<[u8; 8]>(b + rva) == Some(*bytes)).then_some(b)
    }))?;
    // SAFETY: checked functions of this build (FIRST_BYTES, PERSONALITY_BYTES):
    // the ped lookup by guid, and the slot lookup and writer by entity id. All
    // three under one hold of the native lock, so the ped can't go between.
    unsafe {
        let lock: extern "system" fn(usize) = std::mem::transmute(b + LOCK);
        let unlock: extern "system" fn(usize) = std::mem::transmute(b + UNLOCK);
        let find: extern "system" fn(*const Guid) -> usize = std::mem::transmute(b + PED_OBJECT);
        let slot: extern "system" fn(u32) -> usize = std::mem::transmute(b + PERSONALITY_SLOT);
        let write: extern "system" fn(u32, u32) = std::mem::transmute(b + PERSONALITY_WRITE);
        lock(b + NATIVE_LOCK);
        let done = (|| {
            let object = find(&raw const ped);
            read::<[u8; 160]>(object)?;
            let id = read::<u32>(object.checked_add(0x9C)?)?;
            if slot(id) == 0 { return None; }
            write(id, hash);
            Some(())
        })();
        unlock(b + NATIVE_LOCK);
        done
    }
}

fn ped_object(base: usize, ped: Guid) -> Option<usize> {
    let guid = ped;
    // SAFETY: the title's lookup of a ped by its guid (16 bytes).
    let object = unsafe { call(base, PED_OBJECT, [(&raw const guid) as u64, 0, 0, 0, 0, 0]) } as usize;
    read::<[u8; 160]>(object).map(|_| object)
}

fn wearing(m: &Mod, ped: Guid, item: u32) -> Option<bool> {
    m.call(n::_IS_PED_WEARING_CLOTHING_ITEM, &Args::new().guid(ped).hash(item)).map(|r| r.bool())
}

/// None means the current wardrobe is unknown, NOT a command to undress.
/// Only return a complete sample; sparse slots are normal, unreadable ones aren't.
pub fn worn(m: &Mod, ped: Guid) -> Option<Vec<u32>> {
    let mut items: Vec<_> = worn_slots(m, ped)?.into_iter().map(|(_, id)| id).collect();
    items.sort_unstable();
    items.dedup();
    Some(items)
}

fn worn_slots(m: &Mod, ped: Guid) -> Option<Vec<(u32, u32)>> {
    worn_slots_within(m, ped, wire_items())
}

/// Most pieces read off a copy to find what a new look displaces. A copy made in
/// a street model's own outfit (often 40+ pieces) wears that and the owner's look
/// at once: capped at the wire's size the read gave up, nothing old came off, and
/// the model's own top stayed over the owner's for good.
const COPY_WARDROBE: usize = 512;

fn worn_slots_within(m: &Mod, ped: Guid, cap: usize) -> Option<Vec<(u32, u32)>> {
    let base = base()?;
    let handle = read::<u32>(ped_object(base, ped)? + 156)?;
    // SAFETY: the title's lookup of a ped's inventory by its handle.
    let inventory = unsafe { call(base, INVENTORY, [u64::from(handle), 0, 0, 0, 0, 0]) } as usize;
    if inventory == 0 { return None; }
    let mut inspected = false;
    let mut items = Vec::new();
    for set in 0..8 {
        let s = read::<usize>(inventory + 112 + 8 * set)?;
        if s == 0 { continue; }
        let count = usize::from(read::<u16>(s + 16)?);
        if count > 512 { return None; }
        if count == 0 { continue; }
        let array = read::<usize>(s + 8)?;
        if array == 0 { return None; }
        for i in 0..count {
            let item = read::<usize>(array + 8 * i)?;
            if item == 0 { continue; }
            inspected = true;
            if read::<u8>(item + 68)? & 1 == 0 { continue; }
            let descriptor = read::<usize>(item + 56)?;
            let hash = read::<u32>(descriptor + 8)?;
            let slot = read::<u32>(item + 64)?;
            if hash != 0 && !items.contains(&(slot, hash)) && wearing(m, ped, hash)? {
                items.push((slot, hash));
                // Partial wardrobes must not cause removal of omitted garments.
                if items.len() > cap { return None; }
            }
        }
    }
    items.sort_unstable();
    inspected.then_some(items)
}

fn put_on(base: usize, object: usize, item: u32, keyed: Option<(u32,u32)>) -> bool {
    let (context, variant) = keyed.unwrap_or((0,0));
    let mut description = [0u32; 4];
    // SAFETY: fills the 12-byte description of an item.
    unsafe { call(base, DESCRIBE, [description.as_mut_ptr() as u64, u64::from(item), u64::from(context), u64::from(variant), 0, 0]) };
    if description[0] != item || item == 0 || (keyed.is_some() && (description[1] != variant || description[2] as u8 != ((context as u8) << 4 | 1))) {
        return false;
    }
    description[2] = description[2] & 0xFF00_FFFF | 0x000F_0000;
    let (mut out, list) = ([0u32; 4], [0u64; 4]);
    // SAFETY: as the title's own mask code calls it, with buffers of ours.
    unsafe { call(base, PUT_ON, [out.as_mut_ptr() as u64, object as u64, 1, description.as_ptr() as u64, 0, list.as_ptr() as u64]) };
    true // queued; only a later wearing read proves it was applied
}

/// Paced MetaPed apply queue shared across all remote puppets.
struct QueueState {
    tick: u64,
    queue: queue::MetaPedItemQueue,
}

static QUEUE: LazyLock<Mutex<QueueState>> = LazyLock::new(|| {
    Mutex::new(QueueState { tick: 0, queue: queue::MetaPedItemQueue::default() })
});

fn enqueue_put_on(
    ped: Guid,
    model: u64,
    item: u32,
    keyed: Option<(u32, u32)>,
) -> queue::EnqueueResult {
    QUEUE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .queue
        .enqueue(ped, model, item, keyed)
}

/// The people scripts on this game placed (`peds.place`) that are being
/// dressed: the queue's commit-time check for their items.
static PLACED: LazyLock<Mutex<std::collections::HashSet<Guid>>> = LazyLock::new(Default::default);

/// These are the placed people being dressed now; any other's items are
/// dropped at commit time.
pub(crate) fn set_placed(peds: std::collections::HashSet<Guid>) {
    *PLACED.lock().unwrap_or_else(|e| e.into_inner()) = peds;
}

/// Queues an item for `dress`: a placed person's go in as such, other
/// players' copies' as the network's.
fn enqueue_dressing(
    placed: bool,
    ped: Guid,
    model: u64,
    item: u32,
    keyed: Option<(u32, u32)>,
) -> queue::EnqueueResult {
    if !placed {
        return enqueue_put_on(ped, model, item, keyed);
    }
    QUEUE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .queue
        .enqueue_placed(ped, model, item, keyed)
}

/// Whether a queued apply still belongs to the look `items`/`variants`: its
/// item is still wanted, and a colour key it carries is the one now wanted
/// (the base key when none is).
fn still_wanted(item: u32, keyed: Option<(u32, u32)>, items: &[u32], variants: &[(u32, u32)]) -> bool {
    items.iter().take(MOST).any(|&i| i == item)
        && keyed.is_none_or(|(_, v)| v == wanted_variant(item, variants).unwrap_or(BASE_VARIANT))
}

/// On a look change, drops what is still queued for `ped` from the old look,
/// so it cannot go on after the new look stopped tracking it. The ped's pacing
/// is left as it is.
fn reconcile_queue(q: &mut queue::MetaPedItemQueue, ped: Guid, items: &[u32], variants: &[(u32, u32)]) -> usize {
    q.reconcile_ped(ped, |item, keyed| still_wanted(item, keyed, items, variants))
}

/// Whether `item` may still appear on `ped` from an earlier request.
fn in_flight(ped: Guid, item: u32) -> bool {
    let state = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    state.queue.in_flight(ped, item, state.tick)
}

fn take_rejected(ped: Guid) -> usize {
    QUEUE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .queue
        .take_rejected(ped)
}

/// What each copy of another player (or a person a script placed) is asked to
/// wear now, as [`dress`] last got it from the network or the script: the
/// authoritative outfit, read by the nudity cover so it never takes off a
/// piece someone chose, even one it had lent them first.
/// Entries leave with their owner (retire, stream-out, resource stop via
/// [`retire_look`], disconnect via [`reset`]); the cap is a backstop.
/// Kept whether or not the nudity filter is on.
static WANTED: LazyLock<Mutex<WantedLooks>> = LazyLock::new(Default::default);

/// Most authoritative outfits kept at once; the oldest goes first.
const WANTED_CAP: usize = 512;

#[derive(Default)]
struct WantedLooks {
    seq: u64,
    map: std::collections::HashMap<Guid, (u64, Vec<u32>)>,
}

impl WantedLooks {
    fn get(&self, ped: &Guid) -> Option<&Vec<u32>> { self.map.get(ped).map(|e| &e.1) }
    fn insert(&mut self, ped: Guid, items: Vec<u32>) {
        self.seq += 1;
        if !self.map.contains_key(&ped) && self.map.len() >= WANTED_CAP {
            if let Some(oldest) = self.map.iter().min_by_key(|(_, e)| e.0).map(|(g, _)| *g) {
                self.map.remove(&oldest);
            }
        }
        self.map.insert(ped, (self.seq, items));
    }
    fn remove(&mut self, ped: &Guid) { self.map.remove(ped); }
    fn clear(&mut self) { self.map.clear(); }
    fn len(&self) -> usize { self.map.len() }
}

/// The items `ped` is asked to wear now by its player or script (empty when
/// it is nobody's copy).
pub(crate) fn wanted_items(ped: Guid) -> Vec<u32> {
    WANTED.lock().unwrap_or_else(|e| e.into_inner()).get(&ped).cloned().unwrap_or_default()
}

/// Cancels any pending queued clothing items for `ped` (a look change, its own
/// player's queue). The ped stays, so its authoritative look is kept.
pub(crate) fn cancel_ped(ped: Guid) {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).queue.cancel_ped(ped);
}

/// `ped` is leaving (puppet retired or streamed out, its resource stopped, a
/// model swap's old body): its queued work is cancelled and its look retired.
pub(crate) fn retire_look(ped: Guid) {
    cancel_ped(ped);
    WANTED.lock().unwrap_or_else(|e| e.into_inner()).remove(&ped);
}

/// Clears all pending queued clothing items (a purge, FasterMP unloading).
/// Characters that stay, like passengers kept in a car, keep their looks;
/// those that go retire theirs through [`retire_look`].
pub(crate) fn clear_queue() {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).queue.clear();
}

/// The full reset on disconnect: queued work and every look gone.
fn forget_looks() {
    clear_queue();
    WANTED.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

struct GameMetaPedOps<'a> {
    m: &'a Mod,
    base: usize,
}

impl queue::MetaPedOps for GameMetaPedOps<'_> {
    fn is_local_player(&mut self, ped: Guid) -> bool {
        game::player_ped(self.m) == Some(ped)
    }

    fn is_active_puppet(&mut self, ped: Guid, expected_model: u64) -> bool {
        crate::puppets::is_active_ped_puppet(ped, expected_model)
    }

    fn is_placed(&mut self, ped: Guid) -> bool {
        PLACED.lock().unwrap_or_else(|e| e.into_inner()).contains(&ped)
    }

    fn is_ped_live(&mut self, ped: Guid) -> bool {
        crate::world::existence(self.m, ped) == Some(true)
    }

    fn is_dead(&mut self, ped: Guid) -> bool {
        crate::world::is_dead(self.m, ped)
    }

    fn model_changing(&mut self) -> bool {
        crate::skin::changing()
    }

    fn ped_model(&mut self, ped: Guid) -> Option<u64> {
        crate::world::model_of(self.m, ped)
    }

    fn put_on(&mut self, ped: Guid, item: u32, keyed: Option<(u32, u32)>) -> bool {
        let Some(object) = ped_object(self.base, ped) else { return false };
        put_on(self.base, object, item, keyed)
    }
}

/// Advances the paced clothing apply queue by at most one `PUT_ON` call this tick.
pub(crate) fn step_queue(m: &Mod) {
    let mut state = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    state.tick = state.tick.saturating_add(1);
    if state.queue.is_empty() {
        return;
    }
    let Some(base) = base() else {
        state.queue.clear();
        return;
    };
    let tick = state.tick;
    let mut ops = GameMetaPedOps { m, base };
    let _ = state.queue.step(tick, &mut ops);
}

/// What a script on this game wants its own player to wear, and what the
/// player wore before (`outfit_own.rs`). Taken before the queue's lock, never
/// inside it.
static OWN: LazyLock<Mutex<own::Own>> = LazyLock::new(|| Mutex::new(own::Own::default()));

struct OwnGame<'a> {
    m: &'a Mod,
}

impl own::Game for OwnGame<'_> {
    fn now(&mut self) -> Instant {
        Instant::now()
    }

    fn player(&mut self) -> Option<(Guid, u64)> {
        let ped = game::player_ped(self.m)?;
        crate::world::model_of(self.m, ped).map(|model| (ped, model))
    }

    fn gone(&mut self, ped: Guid) -> bool {
        crate::world::existence(self.m, ped) == Some(false)
    }

    fn dead(&mut self, ped: Guid) -> bool {
        crate::world::is_dead(self.m, ped)
    }

    fn changing(&mut self) -> bool {
        crate::skin::changing()
    }

    fn read_look(&mut self, ped: Guid) -> Option<own::Look> {
        let items = worn(self.m, ped)?;
        let variants = active_variants(ped, &items)?;
        Some(own::Look { items, variants })
    }

    fn read_drawn(&mut self, ped: Guid) -> Option<own::Look> {
        read_drawn(self.m, ped)
    }

    fn is_clothing(&mut self, ped: Guid, model: u64, item: u32) -> Option<bool> {
        variants::known_wearable(ped, model, item)
    }

    fn wearing(&mut self, ped: Guid, item: u32) -> Option<bool> {
        wearing(self.m, ped, item)
    }

    fn colours_now(&mut self, ped: Guid, items: &[u32]) -> Option<Vec<(u32, u32)>> {
        active_variants(ped, items)
    }

    fn context(&mut self, ped: Guid, item: u32, variant: u32) -> Option<u32> {
        variant_context(ped, item, variant)
    }

    fn take_off(&mut self, ped: Guid, item: u32) {
        self.m.call(
            n::_REMOVE_CLOTHING_ITEM_FROM_PED,
            &Args::new().guid(ped).hash(item),
        );
    }

    fn strip(&mut self, ped: Guid, may_go: &[u32]) -> Result<strip::Stripped, String> {
        strip::strip(ped, Some(may_go))
    }

    fn enqueue(
        &mut self,
        ped: Guid,
        model: u64,
        item: u32,
        keyed: Option<(u32, u32)>,
    ) -> queue::EnqueueResult {
        QUEUE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .queue
            .enqueue_own(ped, model, item, keyed)
    }

    fn in_flight(&mut self, ped: Guid, item: u32) -> bool {
        in_flight(ped, item)
    }

    fn take_rejected(&mut self, ped: Guid) -> usize {
        take_rejected(ped)
    }

    fn keep_only(&mut self, ped: Guid, look: &own::Look) {
        reconcile_queue(
            &mut QUEUE.lock().unwrap_or_else(|e| e.into_inner()).queue,
            ped,
            &look.items,
            &look.variants,
        );
    }

    fn drop_queued(&mut self, ped: Guid) {
        cancel_ped(ped);
    }

    fn say(&mut self, line: String) {
        self.m.log(&format!("outfit: {line}"));
        crate::stats::event(line);
    }
}

fn own_state() -> std::sync::MutexGuard<'static, own::Own> {
    OWN.lock().unwrap_or_else(|e| e.into_inner())
}

/// `skin.outfit(look)` from the script of `owner`: put these clothes on the
/// player (with `replace`, after taking the rest off). Whether the build can do it is checked here, the rest in `own`.
pub(crate) fn script_ask(m: &Mod, owner: &str, look: own::Look, replace: bool) -> Result<(), String> {
    if base().is_none() {
        return Err("clothes cannot be changed on this game build".into());
    }
    own_state().ask_as(&mut OwnGame { m }, owner, look, replace)
}

/// `skin.outfit()`: what the player wears now.
pub(crate) fn script_read(m: &Mod) -> Result<own::Look, String> {
    if base().is_none() {
        return Err("clothes cannot be read on this game build".into());
    }
    own_state().read(&mut OwnGame { m })
}

/// Takes the clothes and accessories off a ped this game made (a placed
/// person), never its body, face or hair: what came off, or why none did.
/// Nothing needs to go back on it: a person FasterMP made can be made again.
pub(crate) fn strip_ped(ped: Guid) -> Result<strip::Stripped, String> {
    strip::strip(ped, None)
}

/// What `ped` is drawn in now, its model's own pieces too, if all of it can
/// be read: what the look others get is read from, each drawn piece the game
/// confirms is worn, with its colour. Only for the player: on a placed person
/// it was followed by the game reading freed memory once the person went.
fn read_drawn(m: &Mod, ped: Guid) -> Option<Look> {
    let records = variants::ordinary_records(ped, None)?;
    let (items, variants) = confirmed_render(records, |item| wearing(m, ped, item))?;
    Some(Look { items, variants })
}

/// Whether every item of `look` is clothing for `model` and every colour
/// asked for is one the game has for it on `ped`: `None` while that can't be
/// told yet.
pub(crate) fn fits(ped: Guid, model: u64, look: &Look) -> Option<Result<(), String>> {
    for &item in &look.items {
        match variants::known_wearable(ped, model, item)? {
            true => {}
            false => return Some(Err(format!("{item:08x} is not clothing for this model"))),
        }
    }
    for &(item, v) in &look.variants {
        if variant_context(ped, item, v).is_none() {
            return Some(Err(format!("{item:08x} has no colour {v:08x} on this model")));
        }
    }
    Some(Ok(()))
}

/// `skin.outfit_done()`: items on, and items asked for.
pub(crate) fn script_done() -> (usize, usize) {
    own_state().done()
}

/// A resource stopped, failed to start, or its connection ended: its look is
/// no longer wanted and the player's own clothes go back.
pub(crate) fn script_release(owner: &str) {
    own_state().release(owner, cancel_ped);
}

/// Whether `owner` wants a look on the player now.
#[cfg(test)]
pub(crate) fn script_wants(owner: &str) -> bool {
    own_state().wants(owner)
}

/// Whether the player's own clothes are being put back.
#[cfg(test)]
pub(crate) fn script_putting_back() -> bool {
    own_state().putting_back()
}

/// Makes `owner` the one who wants a look, as a successful ask does.
#[cfg(test)]
pub(crate) fn script_want_for_test(owner: &str) {
    own_state().want_for_test(owner);
}

#[cfg(test)]
pub(crate) fn script_reset_for_test() {
    *own_state() = own::Own::default();
}

/// The look is one for the whole client: the tests that set it take turns.
#[cfg(test)]
pub(crate) static OWN_TESTS: Mutex<()> = Mutex::new(());

/// One frame of what a script's look needs: the clothes going on, or back.
/// Run every frame, connected or not: the player's own clothes go back after
/// the connection ended too. With no connection the puppets' tick, which
/// steps the queue, does not run, so it is stepped here (only the player's
/// own items can be in it then). Takes the look's lock, and the queue's only
/// inside it, never the other way round.
pub(crate) fn script_tick(m: &Mod, connected: bool) {
    let mut own = own_state();
    if !own.busy() {
        return;
    }
    own.tick(&mut OwnGame { m });
    drop(own);
    if !connected {
        step_queue(m);
    }
}

/// What a puppet was last dressed in.
#[derive(Debug, Default)]
pub struct Dressed {
    ped: Option<Guid>,
    items: Vec<u32>,
    checked: Option<Instant>,
    said: Option<Instant>,
    tries: u32,
    ready: Option<Instant>,
    // Includes pending requests: asynchronous additions may complete after a
    // wardrobe change. Previously managed items stay tracked until confirmed off.
    managed: Vec<u32>,
    verified: usize,
    variants: Vec<(u32,u32)>,
    variant_verified: usize,
    variant_attempts: Vec<(u32,u8)>,
    hat: hat::Replica,
    /// A person a script placed, not another player's copy.
    placed: bool,
    /// The look a copy last had its other clothes taken off for.
    stripped_for: Vec<u32>,
    /// Passes that left this look's stale pieces on or unread, and when the
    /// next may run: see [`take_off_stale`].
    strip_tries: u8,
    strip_after: Option<Instant>,
    /// Its player's game said the look is everything drawn on them.
    whole: bool,
}

impl Dressed {
    /// How many items it was dressed in.
    pub fn count(&self) -> usize {
        self.verified
    }

    /// Whether the look it is dressed in came marked whole by its player's game.
    pub fn mark_whole(&mut self, whole: bool) {
        self.whole = whole;
    }

    /// A copy takes off what its player no longer wears only from a look its
    /// player's game called whole, and once per look.
    fn may_strip(&self, items: &[u32]) -> bool {
        self.whole && !self.placed && items.len() < wire_items() && self.stripped_for != items
    }
}

/// Dresses a person a script placed in `items`, as [`dress`] does a copy.
pub(crate) fn dress_placed(m: &Mod, dressed: &mut Dressed, ped: Guid, model: u64, items: &[u32], variants: &[(u32, u32)]) {
    dressed.placed = true;
    dress(m, dressed, ped, model, items, variants);
}

/// Dresses `ped` in `items`, and takes off what it was given before that
/// its player no longer wears.
pub fn dress(m: &Mod, dressed: &mut Dressed, ped: Guid, model:u64, items: &[u32], variants: &[(u32,u32)]) {
    let now = Instant::now();
    if dressed.ped != Some(ped) {
        if let Some(old) = dressed.ped {
            retire_look(old);
        }
        let bare = dressed.hat.bare;
        dressed.clear_hat(m);
        let wait = if dressed.placed { PLACED_READY } else { Duration::from_secs(1) };
        *dressed = Dressed { ped: Some(ped), ready: Some(now + wait), placed: dressed.placed, whole: dressed.whole, ..Default::default() };
        dressed.hat.bare = bare;
    }
    WANTED.lock().unwrap_or_else(|e| e.into_inner()).insert(ped, items.to_vec());
    let same = dressed.items == items && dressed.variants == variants;
    let verifying = dressed.hat.due(now);
    if !same {
        reconcile_queue(&mut QUEUE.lock().unwrap_or_else(|e| e.into_inner()).queue, ped, items, variants);
    }
    let again = if dressed.placed && dressed.verified < items.len() { PLACED_AGAIN } else { AGAIN };
    let full = check_due(now, dressed.ready, same, dressed.checked, again);
    if !full && (!verifying || dressed.ready.is_some_and(|at| now < at)) { return; }
    let Some(base) = base() else { return };
    if ped_object(base, ped).is_none() { return; }
    if !same {
        dressed.variant_attempts.clear();
        dressed.tries = 0;
        dressed.strip_tries = 0;
        dressed.strip_after = None;
        dressed.said = None;
    }
    dressed.hat.sync(m, ped, model, &dressed.items, now);
    if !full { return; } // a prop retry must not advance clothing queues or variant budgets
    dressed.checked = Some(now);
    let waiting = dressed.hat.waiting;
    let mut put = 0;
    let mut on = 0;
    let mut unknown = 0;
    let mut rejected = take_rejected(ped);
    let read_variants = !variants.is_empty() && crate::world::model_of(m,ped) == Some(model);
    let observed = if read_variants { active_variants(ped,items) } else { None };
    let mut variant_on = 0;
    let mut variant_put = 0;
    for &item in items.iter().take(MOST) {
        let wanted = if read_variants { wanted_variant(item, variants) } else { None };
        let current = observed.as_ref().and_then(|pairs| wanted_variant(item,pairs));
        let mut track_managed = true;
        match wearing(m, ped, item) {
            Some(true) => {
                on += 1;
                if let Some(v) = wanted {
                    if current == Some(v) {
                        variant_on += 1;
                        dressed.variant_attempts.retain(|&(i,_)| i != item);
                    } else if current.is_some() && has_variant_attempt(&dressed.variant_attempts, item) {
                        if let Some(ctx) = variant_context(ped, item, v) {
                            match enqueue_dressing(dressed.placed, ped, model, item, Some((ctx, v))) {
                                queue::EnqueueResult::Queued => {
                                    reserve_variant_attempt(&mut dressed.variant_attempts, item);
                                    variant_put += 1;
                                }
                                queue::EnqueueResult::Duplicate
                                | queue::EnqueueResult::PedLimitReached
                                | queue::EnqueueResult::GlobalLimitReached => {}
                                queue::EnqueueResult::Invalid => {
                                    reserve_variant_attempt(&mut dressed.variant_attempts, item);
                                    rejected += 1;
                                }
                            }
                        } else {
                            reserve_variant_attempt(&mut dressed.variant_attempts, item);
                            rejected += 1;
                        }
                    }
                }
            }
            Some(false) => {
                // No portable colour key does not imply context zero. Resolve
                // the normal base key in this replica's model context; do not
                // advertise this fallback as an exact match to the owner.
                let keyed = wanted.and_then(|v| variant_context(ped,item,v).map(|ctx|(ctx,v)));
                let context_default = (keyed.is_none() && crate::world::model_of(m,ped)==Some(model))
                    .then(|| variant_context(ped,item,BASE_VARIANT)).flatten().map(|ctx|(ctx,BASE_VARIANT));
                match enqueue_dressing(dressed.placed, ped, model, item, keyed.or(context_default)) {
                    queue::EnqueueResult::Queued => {
                        put += 1;
                        if keyed.is_some() { variant_put += 1; }
                    }
                    queue::EnqueueResult::Duplicate => {}
                    queue::EnqueueResult::PedLimitReached | queue::EnqueueResult::GlobalLimitReached => {
                        track_managed = false;
                    }
                    queue::EnqueueResult::Invalid => {
                        rejected += 1;
                        track_managed = false;
                    }
                }
            }
            None => { unknown += 1; continue; }
        }
        if track_managed && !dressed.managed.contains(&item) && dressed.managed.len() < MOST * 2 {
            dressed.managed.push(item);
        }
    }
    // Only remove old managed items once replacement items are confirmed on.
    // Never blindly strip a ped or touch a component with an unreadable status.
    if on == items.len() {
        if !items.is_empty() {
            match worn_slots_within(m, ped, COPY_WARDROBE) {
                Some(slots) => {
                    let mut off = 0;
                    for old in displaced(&slots, items) {
                        if waiting != Some(old) && !dressed.managed.contains(&old) && wearing(m, ped, old) == Some(true) {
                            m.call(n::_REMOVE_CLOTHING_ITEM_FROM_PED, &Args::new().guid(ped).hash(old));
                            off += 1;
                        }
                    }
                    if off > 0 {
                        m.log(&format!("outfit: a copy's look took {off} old piece(s) off (it wore {})", slots.len()));
                    }
                }
                None if !same => m.log("outfit: a copy's wardrobe can't be read; old pieces stay on"),
                None => {}
            }
            // Only a look its player's game called whole can say what is gone.
            if dressed.may_strip(items) {
                take_off_stale(m, ped, items, waiting, dressed);
            }
        }
        dressed.managed.retain(|&old| {
            if waiting == Some(old) || items.contains(&old) { return true; }
            match wearing(m, ped, old) {
                Some(true) => {
                    m.call(n::_REMOVE_CLOTHING_ITEM_FROM_PED, &Args::new().guid(ped).hash(old));
                    true // confirm on the next pass
                }
                // Not on yet, but a request may still land: keep it tracked so
                // a later pass takes it off.
                Some(false) => in_flight(ped, old),
                None => true,
            }
        });
    }
    if !same || dressed.verified != on || (rejected > 0 && dressed.tries < 6) || (on != items.len() && dressed.tries < 6
        && dressed.said.is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(10))) {
        dressed.tries += 1;
        dressed.said = Some(now);
        crate::stats::event(format!("ev=outfit_dressed want={} verified={on} requested={put} unknown={unknown} rejected={rejected}", items.len()));
        m.log(&format!("outfit: verified {on}/{} before apply; requested {put}, unreadable {unknown}, rejected {rejected}", items.len()));
    }
    if !variants.is_empty() && (!same || dressed.variant_verified != variant_on || variant_put > 0 || (rejected > 0 && dressed.tries < 6)) {
        crate::stats::event(format!("ev=outfit_variants want={} verified={variant_on} requested={variant_put} readable={} rejected={rejected}", variants.len(), observed.is_some()));
    }
    dressed.variants.clear();
    dressed.variants.extend_from_slice(variants);
    dressed.variant_verified = variant_on;
    dressed.verified = on;
    dressed.items = items.to_vec();
}

/// Passes a copy's stale pieces get one after another; after them, one
/// every [`STRIP_BACKOFF`] for as long as the body and look stay the same.
const STRIP_TRIES: u8 = 6;
const STRIP_BACKOFF: Duration = Duration::from_secs(30);

/// After a pass that didn't finish: when the next may run. The first
/// [`STRIP_TRIES`] go at once, the rest [`STRIP_BACKOFF`] apart, so a read
/// that works later still finishes the strip. True the first time it slows.
fn strip_later(tries: &mut u8, after: &mut Option<Instant>, now: Instant) -> bool {
    *tries = tries.saturating_add(1);
    if *tries < STRIP_TRIES { return false; }
    *after = Some(now + STRIP_BACKOFF);
    *tries == STRIP_TRIES
}

/// A copy of another player, its owner's look confirmed on: what its owner
/// took off comes off here too, piece by piece, and only from a whole look
/// ([`strip::plan_stale`]). The look counts as done once a read finds nothing
/// stale and nothing unread, or shows the look isn't whole; a failed read, an
/// unread piece or one just asked off is looked at again (see [`strip_later`]).
fn take_off_stale(m: &Mod, ped: Guid, items: &[u32], waiting: Option<u32>, dressed: &mut Dressed) {
    let now = Instant::now();
    if dressed.strip_after.is_some_and(|at| now < at) { return; }
    let left = match strip::stale(ped, items) {
        Ok(s) if s.items.is_empty() && s.unread == 0 => {
            dressed.stripped_for = items.to_vec();
            return;
        }
        Err(why) if why == strip::NOT_WHOLE => {
            m.log(&format!("outfit: a copy's other clothes stay on: {why}"));
            dressed.stripped_for = items.to_vec();
            return;
        }
        Ok(s) => {
            let mut off = 0;
            for &old in &s.items {
                if waiting != Some(old) {
                    m.call(n::_REMOVE_CLOTHING_ITEM_FROM_PED, &Args::new().guid(ped).hash(old));
                    off += 1;
                }
            }
            if off > 0 {
                m.log(&format!("outfit: a copy took off {off} piece(s) its owner doesn't wear"));
            }
            format!("{} stale, {} unread", s.items.len(), s.unread)
        }
        Err(why) => why,
    };
    if strip_later(&mut dressed.strip_tries, &mut dressed.strip_after, now) {
        m.log(&format!("outfit: a copy's other clothes not done after {STRIP_TRIES} passes ({left}); trying every {} s", STRIP_BACKOFF.as_secs()));
    }
}

#[test]
fn a_copy_strip_that_does_not_finish_slows_down_and_never_stops() {
    let now = Instant::now();
    let (mut tries, mut after) = (0, None);
    for _ in 1..STRIP_TRIES {
        assert!(!strip_later(&mut tries, &mut after, now));
        assert_eq!(after, None, "the first passes go at once");
    }
    assert!(strip_later(&mut tries, &mut after, now), "said once, when it slows");
    assert_eq!(after, Some(now + STRIP_BACKOFF));
    // Still the same body and look much later: still tried, never sealed.
    let later = now + STRIP_BACKOFF * 10;
    assert!(!strip_later(&mut tries, &mut after, later));
    assert_eq!(after, Some(later + STRIP_BACKOFF));
    // A count past its type's end doesn't wrap back to quick passes.
    tries = u8::MAX;
    assert!(!strip_later(&mut tries, &mut after, later));
    assert_eq!(tries, u8::MAX);
}

#[test]
fn a_look_is_whole_only_when_the_drawn_read_fit_and_nothing_was_carried() {
    // Body layers 1 and 2, a shirt 3 and trousers 4: all drawn, all fit.
    let drawn = [1, 2, 3, 4];
    assert_eq!(merge_sources_whole(8, Some(vec![]), Some(&drawn), None, &[], |_| None), (Some(drawn.to_vec()), vec![], true));
    // The same look again, read whole: still whole.
    assert!(merge_sources_whole(8, Some(vec![]), Some(&drawn), Some(&drawn), &[], |_| None).2);
    // They put on 5, which the renderer alone knows, and the drawn read no longer
    // fits: the wardrobe's list (3, 4) stands, and the last look's body IDs 1 and 2
    // are carried forward. The body layers are there, 5 is missing: not whole.
    let more = [1, 2, 3, 4, 5];
    let (items, _, whole) = merge_sources_whole(4, Some(vec![3, 4]), Some(&more), Some(&drawn), &[], |_| None);
    assert_eq!(items, Some(drawn.to_vec()));
    assert!(!whole, "a fallback carrying old body IDs must not claim the whole look");
    // No drawn read at all: the wardrobe alone is never whole.
    assert!(!merge_sources_whole(8, Some(vec![3, 4]), None, None, &[], |_| None).2);
    // A drawn read that fits, but an old piece not in it is kept until seen off twice.
    let (items, _, whole) = merge_sources_whole(8, Some(vec![]), Some(&[1, 2, 3]), Some(&drawn), &[], |_| Some(false));
    assert_eq!(items, Some(drawn.to_vec()));
    assert!(!whole);
    // A piece the renderer missed but the game says is worn is carried too.
    assert!(!merge_sources_whole(8, Some(vec![]), Some(&[1, 2, 3]), Some(&drawn), &[], |_| Some(true)).2);
    // Seen off twice it is dropped, and the read is whole again.
    let (items, _, whole) = merge_sources_whole(8, Some(vec![]), Some(&[1, 2, 3]), Some(&drawn), &[4], |_| Some(false));
    assert_eq!((items, whole), (Some(vec![1, 2, 3]), true));
}

#[test]
fn a_drawn_piece_the_variant_read_skips_leaves_the_look_not_whole() {
    let j = crate::game_text::joaat;
    let (base_top, base_bottom, shirts, pants) = (j("basetops"), j("basebottoms"), j("shirts"), j("pants"));
    // Drawn on the owner, read with nothing left out: body 1 and 2, a t-shirt 3,
    // trousers 4, and a shirt 9 over it whose variant is neither named nor base.
    let drawn = [(1, base_top), (2, base_bottom), (3, shirts), (4, pants), (9, shirts)];
    // The variant read, as `ordinary_records` classifies each record (variant,
    // named?, base?): 9 is dropped, and nothing says so.
    let reads = [(1, (0, false, true)), (2, (0, false, true)), (3, (7, true, false)), (4, (0, false, true)), (9, (5, false, false))];
    let records: Vec<(u32, Option<u32>)> = reads.iter()
        .filter_map(|&(item, (v, named, base))| variants::classified_variant(v, named, base).map(|key| (item, key)))
        .collect();
    assert!(!records.iter().any(|&(item, _)| item == 9));
    let (ids, _) = confirmed_render(records, |_| Some(true)).expect("read");
    // The merge alone sees a fitting drawn read with nothing carried: whole, by its lights.
    let (items, _, merged) = merge_sources_whole(MOST, Some(vec![]), Some(&ids), None, &[], |_| None);
    let items = items.expect("sent");
    assert!(merged);
    assert_eq!(items, vec![1, 2, 3, 4]);
    // The full drawn read finds 9 missing: not whole, so a copy still in 9 keeps it.
    assert!(!strip::covers(&drawn, &items));
    // Every drawn clothing and body piece named: whole.
    assert!(strip::covers(&drawn, &[1, 2, 3, 4, 9]));
    // A piece that can't be read, or no body at all: never whole.
    assert!(!strip::covers(&[(1, base_top), (2, base_bottom), (0, shirts)], &[1, 2]));
    assert!(!strip::covers(&[(3, shirts)], &[3]));
    // Pieces outside clothing and body (a head, hair) need not be named.
    assert!(strip::covers(&[(1, base_top), (2, base_bottom), (13, j("heads"))], &[1, 2]));
}

#[test]
fn the_same_clothes_read_whole_are_sent_again_once() {
    let mut c = Capture::default();
    // First read, from the fallback.
    assert!(c.sampled(Some(vec![1, 2]), Some(vec![]), false).is_some());
    assert!(!c.whole);
    // The same clothes, now read whole: sent again, so copies may strip.
    assert!(c.sampled(Some(vec![1, 2]), Some(vec![]), true).is_some());
    assert!(c.whole);
    // Nothing new after that, and a later partial read of the same clothes is not news.
    assert!(c.sampled(Some(vec![1, 2]), Some(vec![]), true).is_none());
    assert!(c.sampled(Some(vec![1, 2]), Some(vec![]), false).is_none());
    // Different clothes from a partial read are sent, not whole.
    assert!(c.sampled(Some(vec![1, 2, 5]), Some(vec![]), false).is_some());
    assert!(!c.whole);
}

#[test]
fn a_copy_strips_its_starting_clothes_only_from_a_whole_look() {
    use strip::plan_stale;
    let joaat = crate::game_text::joaat;
    let (shirts, pants, base_top, base_bottom) = (joaat("shirts"), joaat("pants"), joaat("basetops"), joaat("basebottoms"));
    // A copy still in its model's own shirt (10), under the owner's look 1, 2, 11, 12.
    let worn = [(1, base_top), (2, base_bottom), (10, shirts), (11, shirts), (12, pants)];
    let look = [1, 2, 11, 12];
    let mut d = Dressed::default();
    // The look came without the flag (an older game or server, or a fallback): nothing goes.
    assert!(!d.may_strip(&look));
    d.mark_whole(true);
    assert!(d.may_strip(&look));
    assert_eq!(plan_stale(&worn, &look).map(|s| s.items), Ok(vec![10]));
    // Done for this look; a person a script placed is never stripped.
    d.stripped_for = look.to_vec();
    assert!(!d.may_strip(&look));
    let placed = Dressed { placed: true, whole: true, ..Dressed::default() };
    assert!(!placed.may_strip(&look));
}

/// An unmanaged item may be displaced only by a verified wanted piece in
/// the same concrete slot. Leave whole-outfit, unknown and ambiguous slots alone.
fn displaced(visible: &[(u32, u32)], wanted: &[u32]) -> Vec<u32> {
    if wanted.is_empty() || !wanted.iter().all(|w| visible.iter().any(|(_, id)| id == w)) { return Vec::new(); }
    visible.iter().filter_map(|&(slot, old)| {
        if slot == 0 || slot == 1472235420 || wanted.contains(&old) || visible.iter().filter(|(_, id)| *id == old).count() != 1 { return None; }
        let matching = visible.iter().filter(|(s,id)| *s == slot && wanted.contains(id)).count();
        (matching == 1).then_some(old)
    }).collect()
}

fn has_variant_attempt(budget: &[(u32, u8)], item: u32) -> bool {
    budget.iter().find(|(id, _)| *id == item).is_none_or(|(_, used)| *used < 4)
}

/// Bound retries per garment and unchanged appearance snapshot; a confirmed
/// match clears its budget, allowing later genuine drift to be repaired.
fn reserve_variant_attempt(budget:&mut Vec<(u32,u8)>, item:u32) -> bool {
    if let Some((_, used)) = budget.iter_mut().find(|(id,_)| *id == item) {
        if *used >= 4 { return false; }
        *used += 1;
    } else { budget.push((item,1)); }
    true
}

fn wanted_variant(item:u32, pairs:&[(u32,u32)]) -> Option<u32> {
    if item == 0 || pairs.len() > MOST { return None; }
    let mut matches = pairs.iter().filter(|(id,_)| *id == item);
    let &(_, v) = matches.next()?;
    (v != 0 && matches.next().is_none()).then_some(v)
}

fn check_due(now: Instant, ready: Option<Instant>, same: bool, checked: Option<Instant>, again: Duration) -> bool {
    ready.is_none_or(|at| now >= at)
        && (!same || checked.is_none_or(|at| now.saturating_duration_since(at) >= again))
}

#[derive(Default)]
struct Capture {
    hat: hat::Watch,
    last: Option<Vec<u32>>,
    keys: Vec<(u32,u32)>,
    preset: Option<u32>,
    model: Option<u64>,
    empty_seen: bool,
    off_evidence: Vec<u32>,
    sampled_ped: Option<Guid>,
    /// Whether the look last sent was the whole drawn look.
    whole: bool,
}

impl Capture {
    fn model_ready(&mut self, model: u64) -> bool {
        if model == 0 { return false; }
        let previous = self.model.replace(model);
        if previous.is_some_and(|old| old != model) {
            // Let streaming settle and the state datagram advertise this model
            // before sending the next authoritative outfit (even if identical).
            self.last = None;
            self.keys.clear();
            self.off_evidence.clear();
            self.preset=None;
            self.empty_seen = false;
            self.whole = false;
            return false;
        }
        true
    }

    fn observe(&mut self, sample: Option<Vec<u32>>) -> Option<Vec<u32>> {
        let Some(items) = sample else { self.empty_seen = false; return None; };
        // Inventories can report a transient empty wardrobe during streaming.
        if items.is_empty() && !self.empty_seen { self.empty_seen = true; return None; }
        self.empty_seen = items.is_empty();
        if self.last.as_ref() == Some(&items) { return None; }
        self.last = Some(items.clone());
        Some(items)
    }
}
/// No rig/version is carried in protocol 11 Look. After observing a model
/// transition, don't dress the replacement with a snapshot from its predecessor.
#[derive(Debug, Default)]
pub struct LookEpoch { model: Option<u64>, after: Option<Instant> }

impl LookEpoch {
    pub fn allows(&mut self, model: u64, state_arrived: Instant, received: Option<Instant>) -> bool {
        if self.model.replace(model).is_some_and(|old| old != model) { self.after = Some(state_arrived); }
        self.after.is_none_or(|cutoff| received.is_some_and(|at| at >= cutoff))
    }
}

/// Our player's clothes, to send when they change.
static SENT: LazyLock<Mutex<(Option<Instant>, Capture)>> =
    LazyLock::new(|| Mutex::new((None, Capture::default())));

pub fn reset() {
    *SENT.lock().unwrap_or_else(|e| e.into_inner()) = (None, Capture::default());
    forget_looks();
}

impl Capture {
    /// Missing keys are observations we couldn't make, never a reset to base.
    /// Removed items and previous models, however, must not keep stale keys.
    fn sampled(&mut self, sample: Option<Vec<u32>>, variants: Option<Vec<(u32,u32)>>, whole: bool)
        -> Option<(Vec<u32>,Vec<(u32,u32)>)> {
        let membership = self.observe(sample.clone()).is_some();
        let items = sample?;
        if self.last.as_ref() != Some(&items) { return None; }
        let old = self.keys.clone();
        self.keys.retain(|(item,_)| items.contains(item));
        for (item,variant) in variants.into_iter().flatten() {
            if variant == 0 || !items.contains(&item) { continue; }
            self.keys.retain(|p| p.0 != item);
            self.keys.push((item,variant));
        }
        self.keys.sort_unstable();
        // The same clothes, now read whole: say so, or no copy ever strips.
        let news = membership || old != self.keys || (whole && !self.whole);
        if news { self.whole = whole; }
        news.then(|| (items,self.keys.clone()))
    }
}

/// Only a positive native "not worn" for the exact previously advertised ID
/// can revoke it. Two consecutive samples protect transient stream-out. This
/// also works without an inventory when the renderer reported zero accessories.
#[cfg(test)]
fn merge_sources(inv:Option<Vec<u32>>, render:Option<&[u32]>, last:Option<&[u32]>,
    prior_off:&[u32], wearing_now: impl FnMut(u32)->Option<bool>)
    -> (Option<Vec<u32>>,Vec<u32>) {
    merge_sources_within(WIRE_ITEMS,inv,render,last,prior_off,wearing_now)
}

/// [`merge_sources`] with `limit` items on the wire.
fn merge_sources_within(limit:usize, inv:Option<Vec<u32>>, render:Option<&[u32]>, last:Option<&[u32]>,
    prior_off:&[u32], wearing_now: impl FnMut(u32)->Option<bool>)
    -> (Option<Vec<u32>>,Vec<u32>) {
    let (items, off, _) = merge_sources_whole(limit, inv, render, last, prior_off, wearing_now);
    (items, off)
}

/// [`merge_sources_within`], and whether the list is the whole drawn look:
/// the renderer's read fit, and nothing was carried over from `last`.
fn merge_sources_whole(limit:usize, inv:Option<Vec<u32>>, render:Option<&[u32]>, last:Option<&[u32]>,
    prior_off:&[u32], mut wearing_now: impl FnMut(u32)->Option<bool>)
    -> (Option<Vec<u32>>,Vec<u32>,bool) {
    let previous=last.unwrap_or_default();
    if inv.is_none() && (render.is_none() || (previous.is_empty() && render.is_some_and(|r|r.is_empty()))) {
        return (None,Vec::new(),false);
    }
    let mut items=inv.unwrap_or_default();
    let mut whole=false;
    if let Some(ids)=render {
        let mut seen=items.clone();
        seen.extend_from_slice(ids);
        seen.sort_unstable(); seen.dedup();
        if seen.len()<=limit {
            items=seen;
            whole=true;
        } else if items.is_empty() {
            // Only the renderer knows these clothes, and not all fit: a part
            // of them would read as the whole look.
            return (None,Vec::new(),false);
        }
        // Else what is drawn (skin, hair and body pieces too) does not fit,
        // and the wardrobe's own list stands: the look is still sent.
    }
    let mut off=Vec::new();
    for &old in previous {
        if items.contains(&old) {continue;}
        match wearing_now(old) {
            Some(false) => {
                off.push(old);
                if !prior_off.contains(&old) {items.push(old); whole=false;}
            }
            _ => {items.push(old); whole=false;}
        }
    }
    items.sort_unstable(); items.dedup();
    // Too many to send: what was seen off is kept, so that the next look, seeing
    // it off again, drops it and fits. Forgotten, every look after failed alike.
    if items.len()>limit {return (None,off,false);}
    (Some(items),off,whole)
}

fn confirmed_render(records: Vec<(u32,Option<u32>)>, mut wearing_now: impl FnMut(u32)->Option<bool>)
    -> Option<(Vec<u32>,Vec<(u32,u32)>)> {
    let mut members = Vec::with_capacity(records.len());
    let mut variants = Vec::with_capacity(records.len());
    for (id, key) in records {
        if !wearing_now(id)? { continue; }
        members.push(id);
        if let Some(key) = key { variants.push((id,key)); }
    }
    Some((members,variants))
}


fn wire_look_variants(
    model: u64,
    pairs: Vec<(u32, u32)>,
    preset: Option<u32>,
) -> Option<larp_net::proto::LookVariants> {
    wire_look_variants_within(WIRE_VARIANT_PAIRS, model, pairs, preset)
}

/// [`wire_look_variants`] with `limit` colour pairs on the wire.
fn wire_look_variants_within(
    limit: usize,
    model: u64,
    mut pairs: Vec<(u32, u32)>,
    preset: Option<u32>,
) -> Option<larp_net::proto::LookVariants> {
    pairs.sort_unstable();
    if pairs.len() > limit {
        // The normal colour is what a garment is given without a key.
        pairs.retain(|p| p.1 != BASE_VARIANT);
    }
    pairs.truncate(limit);
    (!pairs.is_empty() || preset.is_some())
        .then_some(larp_net::proto::LookVariants { model, pairs, preset, knocked_off: vec![], whole: false })
}

pub fn changed(m: &Mod) -> Option<(Vec<u32>,Option<larp_net::proto::LookVariants>)> {
    let mut sent = SENT.lock().unwrap_or_else(|e| e.into_inner());
    if !sent.1.hat.due() { return None; }
    let Some((ped, model)) = crate::things::player(m)
        .and_then(|p| crate::world::model_of(m,p).map(|md| (p,md)))
        .filter(|&(_,md)| sent.1.model_ready(md)) else {
        sent.1.hat.reset();
        sent.1.off_evidence.clear(); sent.1.sampled_ped=None; sent.0=None; return None;
    };
    let (fresh, back) = sent.1.hat.poll(m, ped, model);
    if !fresh && !back && sent.0.is_some_and(|at| at.elapsed() < Duration::from_secs(2)) { return None; }
    sent.0 = Some(Instant::now());
    let mut inv = worn(m,ped);
    let inv_items = inv.as_ref().map(Vec::len);
    // Visible membership and exact colour are separate observations. Read
    // both from one bounded locked pass so they refer to the same records.
    let captured = variants::ordinary_records(ped,None)
        .and_then(|records| confirmed_render(records, |item| wearing(m,ped,item)));
    // A cut may be visible before it appears in the inventory.
    // On large looks merge_sources falls back to inventory alone, so keep
    // confirmed cuts alongside it if they fit within the legacy limit.
    if let (Some(items), Some((drawn, _))) = (&mut inv, &captured) {
        barber::include_worn(model, items, drawn);
    }
    let prior_off = if sent.1.sampled_ped==Some(ped) { &sent.1.off_evidence[..] } else { &[] };
    let (mut sample,off,whole)=merge_sources_whole(wire_items(),inv,captured.as_ref().map(|(ids,_)| ids.as_slice()),sent.1.last.as_deref(),prior_off,|id| variants::checked_wearing(ped,model,id));
    let drawn = captured.as_ref().map(|(ids,_)| ids.len());

    let preset_read = variants::active_preset(ped);
    // Discard transition samples instead of pairing one rig's keys with another.
    if game::player_ped(m) != Some(ped) || crate::world::model_of(m,ped) != Some(model) {
        sent.1.hat.reset();
        sent.1.off_evidence.clear(); sent.1.sampled_ped=None; return None;
    }
    let capture = &mut sent.1;
    let read = sample.clone();
    if !capture.hat.apply(back, captured.as_ref().map(|(ids,_)| ids.as_slice()),
        capture.last.as_deref().unwrap_or_default(), &mut sample, |id| wearing(m,ped,id)) { return None; }
    // The hat's own evidence changed the list: it is no longer the read.
    // And the variant read leaves out pieces it can't classify: only a list
    // that names every drawn piece a copy could take off is whole.
    let whole = whole && sample == read && sample.as_deref().is_some_and(|items| strip::covered(ped, items));
    let variants = captured.map(|(_,pairs)| pairs);
    let absent = capture.hat.absent;
    if absent.is_some() { capture.empty_seen = true; }
    sent.1.off_evidence=off;
    sent.1.sampled_ped=Some(ped);
    // Others see us in whatever we wore last, or in the model's own clothes:
    // without this nothing said so.
    if sample.is_none() || variants.is_none() {
        static SAID: Mutex<Option<Instant>> = Mutex::new(None);
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        if said.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) {
            *said = Some(Instant::now());
            crate::stats::event(format!("ev=outfit_unread look={} inventory={} drawn={} sent_before={} model={model:x}",
                u8::from(sample.is_some()), inv_items.map_or(-1, |n| n as i32), drawn.map_or(-1, |n| n as i32), u8::from(sent.1.last.is_some())));
        }
    }
    let previous=sent.1.preset;
    if let Some(current)=preset_read { sent.1.preset=current; }
    let preset=sent.1.preset;
    let (items,pairs)=sent.1.sampled(sample,variants,whole).or_else(|| {
        // A look sent again for its preset is no fresh read.
        (preset!=previous).then(|| { sent.1.whole=false; (sent.1.last.clone().unwrap_or_default(),sent.1.keys.clone()) })
    })?;
    let whole = sent.1.whole;
    let mut wire = wire_look_variants_within(wire_items().max(WIRE_VARIANT_PAIRS), model, pairs, preset);
    if let Some(id) = absent.filter(|id| !items.contains(id)) {
        wire.get_or_insert_with(|| larp_net::proto::LookVariants {
            model, pairs: vec![], preset, knocked_off: vec![], whole: false,
        }).knocked_off.push(id);
    }
    if whole {
        wire.get_or_insert_with(|| larp_net::proto::LookVariants {
            model, pairs: vec![], preset, knocked_off: vec![], whole: false,
        }).whole = true;
    }
    crate::stats::event(format!("ev=outfit_read items={} variants={} preset={:08x} model={model:x} build_ok=1", items.len(),wire.as_ref().map_or(0, |v| v.pairs.len()),preset.unwrap_or(0)));
    Some((items, wire))
}

/// `mod sixm outfit [player id]` takes a read-only snapshot, not a restyle.
pub fn report(m: &Mod, id: Option<u32>) -> String {
    if base().is_none() {
        return "appearance cannot be read on this game build".into();
    }
    let p = match id {
        Some(id) => crate::puppets::appearance_replica(m, id),
        None => game::player_ped(m),
    };
    let Some(p) = p else { return "player character is not loaded here".into(); };
    let show_key = |key: Option<u32>| key.map_or_else(|| "absent".to_owned(), |v| format!("{v:08x}"));
    let hair = match variants::hair::hair_keys(p) {
        Some(k) => format!("primary={} fallback={} chosen={}", show_key(k.primary), show_key(k.fallback), show_key(k.effective())),
        None => "unavailable".into(),
    };
    let items = worn(m, p).map_or_else(|| "unavailable".to_owned(), |ids| {
        if ids.is_empty() { return "none".into(); }
        ids.iter().map(|i| format!("{i:08x}")).collect::<Vec<_>>().join(" ")
    });
    let model = crate::world::model_of(m, p).map_or_else(|| "unknown".to_owned(), |v| format!("{v:016x}"));
    let who = id.map_or_else(|| "owner".to_owned(), |n| format!("replica#{n}"));
    let rendered = variants::ordinary_render_items(p).map_or_else(|| "unavailable".to_owned(), |ids| {
        if ids.is_empty() { return "none".into(); }
        ids.iter().map(|i| format!("{i:08x}")).collect::<Vec<_>>().join(" ")
    });
    format!("{who} model={model}; hair {hair}; inventory {items}; rendered wearables {rendered}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wanted_looks_leave_with_owners_and_stay_bounded() {
        // Filter off or on, the record is kept and retired the same way.
        let mut w = WantedLooks::default();
        let g = |n: u64| Guid { low: n, high: 7 };
        for round in 0..50u64 {
            for n in 0..20 { w.insert(g(n), vec![n as u32]); }
            for n in 0..20 { w.insert(g(1000 + round * 20 + n), vec![]); w.remove(&g(1000 + round * 20 + n)); }
            for n in 0..20 { w.remove(&g(n)); }
            assert_eq!(w.len(), 0, "retire empties round {round}");
            for n in 0..20 { w.insert(g(n), vec![1]); }
        }
        for n in 0..(WANTED_CAP as u64 * 3) { w.insert(g(5000 + n), vec![]); }
        assert_eq!(w.len(), WANTED_CAP);
        assert!(w.get(&g(5000)).is_none(), "oldest evicted");
        assert!(w.get(&g(5000 + WANTED_CAP as u64 * 3 - 1)).is_some());
        w.clear();
        assert_eq!(w.len(), 0);
    }
    #[test]
    fn spawned_models_can_wear_garments_without_inventory_entries() {
        let visible=[7,8];
        assert_eq!(merge_sources(Some(vec![]),Some(&visible),None,&[],|_|None).0,Some(vec![7,8]));
        assert_eq!(merge_sources(None,Some(&visible),Some(&[10]),&[],|_|None).0,Some(vec![7,8,10]));
        assert_eq!(merge_sources(Some(vec![8]),None,Some(&[10]),&[],|_|None).0,Some(vec![8,10]));
        assert_eq!(merge_sources(None,None,Some(&[10]),&[10],|_|Some(false)),(None,vec![]));
        let full: Vec<u32>=(1..=WIRE_ITEMS as u32).collect();
        assert_eq!(merge_sources(Some(full.clone()),Some(&[100]),None,&[],|_|None).0,Some(full));
    }
    /// A story character is drawn from some 48 pieces but wears 7 garments:
    /// those are sent, with their colours, rather than nothing at all.
    #[test]
    fn a_character_drawn_from_more_pieces_than_fit_still_sends_their_clothes() {
        let wardrobe: Vec<u32>=(1..=7).collect();
        let drawn: Vec<u32>=(1..=48).collect();
        let (look,off)=merge_sources(Some(wardrobe.clone()),Some(&drawn),None,&[],|_|None);
        assert_eq!((look.as_ref(),off.len()),(Some(&wardrobe),0));
        let mut sent=Capture::default();
        let keys: Vec<(u32,u32)>=drawn.iter().map(|&i|(i,1000+i)).collect();
        let (items,pairs)=sent.sampled(look,Some(keys),false).expect("sent");
        assert_eq!(items,wardrobe);
        assert_eq!(pairs,wardrobe.iter().map(|&i|(i,1000+i)).collect::<Vec<_>>());
        // A garment of the last look that is still worn is kept beside them.
        assert!(merge_sources(Some(wardrobe.clone()),Some(&drawn),Some(&[40]),&[],|_|Some(true)).0.unwrap().contains(&40));
        // Known only from what is drawn, and too many: nothing, as before.
        assert_eq!(merge_sources(Some(vec![]),Some(&drawn),None,&[],|_|None).0,None);
        assert_eq!(merge_sources(None,Some(&drawn),Some(&[3]),&[],|_|None).0,None);
    }
    #[test]
    fn visible_equipment_survives_an_unknown_named_variant() {
        let records = vec![(7,None),(8,Some(4)),(9,Some(3))];
        let (ids, pairs) = confirmed_render(records, |id|Some(id!=9)).unwrap();
        assert_eq!(ids,vec![7,8]);
        let mut c=Capture::default();
        assert_eq!(c.sampled(Some(ids), Some(pairs), false), Some((vec![7,8],vec![(8,4)])));
        assert!(confirmed_render(vec![(7,None)], |_|None).is_none());
    }
    #[test]
    fn last_render_only_accessory_can_be_removed_without_stripping_unknown_items() {
        let previous=Some(&[7,9][..]);
        let (first,off)=merge_sources(None,Some(&[]),previous,&[],|id|(id==7).then_some(false));
        assert_eq!((first,off.as_slice()),(Some(vec![7,9]),&[7][..]));
        let (second,_)=merge_sources(None,Some(&[]),previous,&off,|id|(id==7).then_some(false));
        assert_eq!(second,Some(vec![9]));
        assert_eq!(merge_sources(None,Some(&[]),Some(&[7]),&off,|_|Some(false)).0,Some(vec![]));
        assert_eq!(merge_sources(None,Some(&[]),previous,&off,|_|None),(Some(vec![7,9]),vec![]));
        assert_eq!(merge_sources(None,Some(&[7]),Some(&[7]),&off,|_|panic!()),(Some(vec![7]),vec![]));
    }
    /// A whole other outfit with both too many to send together: the old one is
    /// dropped on the second look, not held on to for good.
    #[test]
    fn a_big_change_of_clothes_settles_on_the_new_ones() {
        let old: Vec<u32>=(1..=30).collect();
        let new: Vec<u32>=(101..=107).collect();
        let (first,off)=merge_sources(Some(new.clone()),None,Some(&old),&[],|_|Some(false));
        assert_eq!((first,off.as_slice()),(None,&old[..]));
        assert_eq!(merge_sources(Some(new.clone()),None,Some(&old),&off,|_|Some(false)).0,Some(new));
    }
    #[test]
    fn colours_worth_saying_come_before_normal_ones() {
        let pairs: Vec<(u32,u32)>=(1..=40).map(|i|(i,if i<=38 {BASE_VARIANT} else {i})).collect();
        assert_eq!(wire_look_variants(1,pairs,None).unwrap().pairs,vec![(39,39),(40,40)]);
        let few=vec![(1,BASE_VARIANT),(2,7)];
        assert_eq!(wire_look_variants(1,few.clone(),None).unwrap().pairs,few);
    }
    #[test]
    fn repeated_readback_mismatch_does_not_requeue_forever() {
        let mut budget = Vec::new();
        for _ in 0..4 { assert!(reserve_variant_attempt(&mut budget, 7)); }
        assert!(!reserve_variant_attempt(&mut budget, 7));
        assert!(reserve_variant_attempt(&mut budget, 9));
    }
    #[test]
    fn reject_missing_duplicate_and_zero_variant_keys() {
        assert_eq!(wanted_variant(1,&[(1,5),(2,9)]),Some(5));
        assert_eq!(wanted_variant(1,&[(1,5),(1,6)]),None);
        assert_eq!(wanted_variant(1,&[(1,0)]),None);
        assert_eq!(wanted_variant(1,&[(2,5)]),None);
    }
    #[test]
    fn unmanaged_visible_garment_requires_a_worn_replacement_in_the_same_slot() {
        let visible = [(7,10),(7,11),(8,12),(0,13),(1472235420,14)];
        assert_eq!(displaced(&visible,&[11]), vec![10]);
        assert!(displaced(&visible,&[]).is_empty());
        assert!(displaced(&visible,&[11,99]).is_empty());
        assert!(displaced(&visible,&[10,11]).is_empty());
    }
    #[test]
    fn capture_resends_variant_only_change_and_preserves_unknown_samples() {
        let mut c=Capture::default();
        assert!(c.model_ready(1));
        assert_eq!(c.sampled(Some(vec![1,2]),Some(vec![(1,3)]),false),Some((vec![1,2],vec![(1,3)])));
        assert_eq!(c.sampled(Some(vec![1,2]),None,false),None);
        assert_eq!(c.sampled(Some(vec![1,2]),Some(vec![(1,4)]),false),Some((vec![1,2],vec![(1,4)])));
        assert_eq!(c.sampled(None,None,false),None);
        assert_eq!(c.sampled(Some(vec![2]),None,false),Some((vec![2],vec![])));
        assert!(!c.model_ready(2)); assert!(c.keys.is_empty());
    }

    #[test]
    fn unreadable_or_one_empty_sample_never_replaces_known_clothing() {
        let mut c = Capture::default();
        assert_eq!(c.observe(Some(vec![5, 8])), Some(vec![5, 8]));
        assert_eq!(c.observe(Some(vec![])), None);
        assert_eq!(c.observe(None), None);
        assert_eq!(c.observe(Some(vec![])), None);
        assert_eq!(c.observe(Some(vec![5, 8])), None);
        assert_eq!(c.observe(Some(vec![])), None);
        assert_eq!(c.observe(Some(vec![])), Some(vec![]));
        assert_eq!(c.observe(Some(vec![])), None);
    }
    #[test]
    fn model_change_requires_fresh_look_and_resends_even_identical_clothing() {
        let now = Instant::now();
        let later = now + AGAIN;
        let mut epoch = LookEpoch::default();
        assert!(epoch.allows(1, now, Some(now)));
        assert!(!epoch.allows(2, later, Some(now)));
        assert!(!epoch.allows(2, later, None));
        assert!(epoch.allows(2, later, Some(later)));
        let mut c = Capture::default();
        assert!(c.model_ready(1));
        assert!(c.observe(Some(vec![7])).is_some());
        assert!(!c.model_ready(2));
        assert!(c.model_ready(2));
        assert_eq!(c.observe(Some(vec![7])), Some(vec![7]));
    }
    #[test]
    fn new_ped_waits_even_when_nonempty_outfit_arrived_early() {
        let now = Instant::now();
        let ready = now + Duration::from_secs(1);
        assert!(!check_due(now, Some(ready), false, None, AGAIN));
        assert!(check_due(ready, Some(ready), false, None, AGAIN));
        assert!(!check_due(ready, Some(ready), true, Some(ready), AGAIN));
        assert!(check_due(ready + AGAIN, Some(ready), true, Some(ready), AGAIN));
        // A placed person not dressed yet is looked over sooner.
        assert!(!check_due(ready + PLACED_AGAIN / 2, Some(ready), true, Some(ready), PLACED_AGAIN));
        assert!(check_due(ready + PLACED_AGAIN, Some(ready), true, Some(ready), PLACED_AGAIN));
    }

    #[test]
    fn clearing_queued_work_keeps_a_living_look_and_retiring_removes_it() {
        let _g = OWN_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let (stays, goes) = (Guid { low: 91, high: 0x4f }, Guid { low: 92, high: 0x4f });
        let model = 0x2_0000_0042u64;
        WANTED.lock().unwrap().insert(stays, vec![11, 12]);
        WANTED.lock().unwrap().insert(goes, vec![13]);
        assert_eq!(enqueue_put_on(stays, model, 11, None), queue::EnqueueResult::Queued);
        cancel_ped(stays);
        clear_queue();
        assert_eq!(QUEUE.lock().unwrap().queue.pending_for_ped(stays), 0);
        assert_eq!(wanted_items(stays), vec![11, 12]);
        retire_look(goes);
        assert!(wanted_items(goes).is_empty());
        retire_look(stays);
        assert!(wanted_items(stays).is_empty());
    }

    /// A live puppet of `model` that takes every item, recording what went on.
    struct Wears(u64, Vec<(Guid, u32, Option<(u32,u32)>)>);
    impl queue::MetaPedOps for Wears {
        fn is_local_player(&mut self, _: Guid) -> bool { false }
        fn is_active_puppet(&mut self, _: Guid, model: u64) -> bool { model == self.0 }
        fn is_placed(&mut self, _: Guid) -> bool { false }
        fn is_ped_live(&mut self, _: Guid) -> bool { true }
        fn is_dead(&mut self, _: Guid) -> bool { false }
        fn model_changing(&mut self) -> bool { false }
        fn ped_model(&mut self, _: Guid) -> Option<u64> { Some(self.0) }
        fn put_on(&mut self, ped: Guid, item: u32, keyed: Option<(u32,u32)>) -> bool { self.1.push((ped, item, keyed)); true }
    }
    #[test]
    fn queued_outfit_replaced_by_an_empty_one_never_goes_on_and_keeps_its_pacing() {
        let model = 0x2_0000_0042u64;
        let (ped, other) = (Guid { low: 1, high: 7 }, Guid { low: 1, high: 8 });
        let mut q = queue::MetaPedItemQueue::default();
        let mut ops = Wears(model, Vec::new());
        for item in 1..=5 { assert_eq!(q.enqueue(ped, model, item, None), queue::EnqueueResult::Queued); }
        assert_eq!(q.enqueue(other, model, 9, None), queue::EnqueueResult::Queued);
        // Tick 1: item 1 goes on and the ped's cooldown runs to tick 5.
        assert_eq!(q.step(1, &mut ops).map(|s| (s.ped, s.item)), Some((ped, 1)));
        // The look is replaced by an empty one: the four still queued are dropped.
        assert_eq!(reconcile_queue(&mut q, ped, &[], &[]), 4);
        assert_eq!(q.pending_for_ped(ped), 0);
        assert_eq!(q.pending_for_ped(other), 1);
        // The committed item can still land, so it stays tracked until it is taken off.
        assert!(q.in_flight(ped, 1, 2));
        assert!(!q.in_flight(ped, 2, 2));
        assert!(!q.in_flight(ped, 1, 1 + queue::LANDING_TICKS));
        // Pacing is not reset: the next item waits out the cooldown from tick 1.
        assert_eq!(q.enqueue(ped, model, 20, None), queue::EnqueueResult::Queued);
        assert_eq!(q.step(2, &mut ops).map(|s| (s.ped, s.item)), Some((other, 9)));
        assert_eq!(q.step(3, &mut ops), None);
        assert_eq!(q.step(4, &mut ops), None);
        assert_eq!(q.step(5, &mut ops).map(|s| (s.ped, s.item)), Some((ped, 20)));
        assert_eq!(ops.1, vec![(ped, 1, None), (other, 9, None), (ped, 20, None)]);
    }
    #[test]
    fn look_change_drops_queued_colour_keys_the_new_look_does_not_want() {
        let model = 0x2_0000_0042u64;
        let ped = Guid { low: 1, high: 9 };
        let mut q = queue::MetaPedItemQueue::default();
        for (item, keyed) in [(7, Some((3, 0x70))), (8, Some((3, BASE_VARIANT))), (9, None), (10, Some((3, 0xa0)))] {
            assert_eq!(q.enqueue(ped, model, item, keyed), queue::EnqueueResult::Queued);
        }
        // 7 now wants another colour, 8 and 9 no key, 10 is gone.
        let (items, variants) = ([7, 8, 9], [(7, 0x71)]);
        assert_eq!(reconcile_queue(&mut q, ped, &items, &variants), 2);
        assert_eq!(q.pending_for_ped(ped), 2);
        assert!(!q.in_flight(ped, 7, 0) && !q.in_flight(ped, 10, 0));
        assert_eq!(q.enqueue(ped, model, 7, Some((3, 0x71))), queue::EnqueueResult::Queued);
        // The same look again drops nothing.
        assert_eq!(reconcile_queue(&mut q, ped, &items, &variants), 0);
        assert_eq!(q.pending_for_ped(ped), 3);
    }

    /// What an older client does with a look: it inspects at most 32 items and
    /// takes the old clothes off only once every listed item is confirmed on.
    fn legacy_takes_old_clothes_off(items: &[u32]) -> bool {
        items.len() <= 32
    }

    #[test]
    fn a_character_drawn_from_more_than_thirty_two_pieces_is_sent_where_every_reader_takes_more() {
        // Logged on the public server: wardrobe empty, 36 pieces drawn,
        // nothing ever sent. Others saw the model's own clothes for good.
        let drawn: Vec<u32> = (1..=36).collect();
        assert_eq!(merge_sources(Some(vec![]), Some(&drawn), None, &[], |_| None).0, None, "mixed builds: as before");
        assert_eq!(merge_sources_within(MOST, Some(vec![]), Some(&drawn), None, &[], |_| None).0, Some(drawn));
        // More than a reader takes is still not sent as if it were the whole look.
        let huge: Vec<u32> = (1..=MOST as u32 + 1).collect();
        assert_eq!(merge_sources_within(MOST, Some(vec![]), Some(&huge), None, &[], |_| None).0, None);
        let pairs: Vec<(u32, u32)> = (1..=40).map(|i| (i, 1000 + i)).collect();
        assert_eq!(wire_look_variants_within(MOST, 1, pairs, None).unwrap().pairs.len(), 40);
    }

    #[test]
    fn a_large_look_never_strands_a_legacy_client_on_the_old_one() {
        let old: Vec<u32> = (100..110).collect();
        // The wardrobe grows to 40 items: over the wire limit, nothing is sent
        // and the old look stands for every client (main's behaviour).
        let large: Vec<u32> = (1..=40).collect();
        let (sent, _) = merge_sources(Some(large), None, Some(&old), &[], |_| Some(false));
        assert_eq!(sent, None, "a look a legacy client could never confirm went out");
        // A look within the limit replaces it. Its first send also lists the old
        // items once, as evidence they came off (still within the limit); the
        // next is the new look alone. Every list sent fits an older client.
        let fits: Vec<u32> = (1..=20).collect();
        let (first, off) = merge_sources(Some(fits.clone()), None, Some(&old), &[], |_| Some(false));
        let first = first.expect("a look within the limit is sent");
        assert_eq!(off, old);
        assert!(first.len() <= WIRE_ITEMS && legacy_takes_old_clothes_off(&first));
        let (second, _) = merge_sources(Some(fits.clone()), None, Some(&first), &old, |_| Some(false));
        let second = second.expect("the new look alone");
        assert_eq!(second, fits);
        assert!(legacy_takes_old_clothes_off(&second));
    }

    #[test]
    fn a_full_wire_look_reaches_a_thirty_two_cap_reader_with_preset_intact() {
        let model = 0x2_0000_0042u64;
        let items: Vec<u32> = (1..=WIRE_ITEMS as u32).collect();
        let pairs: Vec<(u32, u32)> = (1..=WIRE_ITEMS as u32).map(|i| (i, 1000 + i)).collect();
        let preset = Some(0x55aa_1234);

        let mut capture = Capture::default();
        assert!(capture.model_ready(model));
        let (captured_items, captured_pairs) = capture
            .sampled(Some(items.clone()), Some(pairs), false)
            .expect("32-item outfit captured");
        assert_eq!(captured_items.len(), WIRE_ITEMS);
        assert_eq!(captured_pairs.len(), WIRE_ITEMS);

        let wire = wire_look_variants(model, captured_pairs, preset).expect("wire variants");
        assert_eq!(wire.pairs.len(), WIRE_VARIANT_PAIRS);
        assert_eq!(wire.preset, preset);

        check_relay([(captured_items, wire)]);
    }

    // Relay successive changes through a real server and a second client.
    pub(super) fn check_relay(looks: impl IntoIterator<Item = (Vec<u32>, larp_net::proto::LookVariants)>) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = larp_net::server::ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            max_players: 4,
            ..Default::default()
        };
        let server = rt
            .block_on(larp_net::server::start(options, |_| {}))
            .unwrap();
        let addr = server.addr.to_string();
        let sender =
            larp_net::Client::connect(&addr, "Sender", larp_net::Identity::generate().unwrap())
                .unwrap();
        let observer =
            larp_net::Client::connect(&addr, "Observer", larp_net::Identity::generate().unwrap())
                .unwrap();
        let wait_until = Instant::now() + Duration::from_secs(10);
        let sender_id = loop {
            if let Some(id) = sender.view().id && observer.view().players.contains_key(&id) {
                break id;
            }
            assert!(Instant::now() < wait_until, "clients did not join in time");
            std::thread::sleep(Duration::from_millis(10));
        };
        for (items, wire) in looks {
            sender.look_with_variants(items.clone(), Some(wire.clone()));
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let v = observer.view();
                if v.looks.get(&sender_id) == Some(&items)
                    && v.look_variants.get(&sender_id) == Some(&wire)
                {
                    break;
                }
                assert!(Instant::now() < deadline, "observer did not receive {items:?} with {wire:?}");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        sender.close();
        observer.close();
        drop(server);
    }
}
