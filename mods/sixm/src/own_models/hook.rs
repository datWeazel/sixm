//! Where the title takes over each buffer of a loaded model: our bytes over
//! the stock ones, before anything is made from them.
//!
//! Every placed buffer of a file passes title+4EC54F0, a plain jump to the
//! function that makes its resource (title+6DC20, `(buffer, init)`). Its
//! memory is the file's own, which the buffer keeps. The hook looks at that
//! memory first and then goes where the jump went. A block is only ever
//! replaced by one of the same length, in place: the title owns what it owned
//! before, and no count or pointer changes.
//!
//! A part of another size goes in whole instead ([`Found::Grow`]): the buffer's count is set to
//! ours and the title is handed our bytes without memory, so it allocates, copies and owns them,
//! as it does for a block it makes from a source. With the triangle half, the part's counts go
//! into its table beside the buffers. The title frees that memory on its own path.
//!
//! The hook is put in when something is first asked of it, never before. Then
//! it stays for the process, as the wheel's does: without [`look`] it only
//! passes on. Unloading clears that and waits until nobody is in it, and a new
//! copy of sixm finds the hook again.

use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What goes in place of what. Asked on the title's loading threads: no lock,
/// no allocation, no log.
pub(super) trait Find: Send + Sync {
    /// Whether any block of `len` bytes is replaced: asked for every buffer.
    fn wants(&self, len: usize) -> bool;
    /// Ours for this stock block, of the same length. `writable`: the hook can write the block's
    /// memory. Not writable, a block of ours is [`Found::Refused`] and nothing is kept for it: a
    /// corner half refused leaves its triangle half stock too. `at`: the title's table of the
    /// part the block belongs to, where a grown part's counts go.
    fn find(&self, stock: &[u8], writable: bool, at: &dyn Site) -> Found<'_>;
}

pub(super) enum Found<'a> {
    No,
    Refused,
    Write(&'a [u8]),
    /// A block of another length, which the title copies into memory of its own.
    Grow(&'a Grown),
}

/// The counts in a part's table as the title keeps them beside its two buffers: clusters,
/// triangles, corners, and where the normal and surface planes start in the corner block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Table {
    pub clusters: u32,
    pub triangles: u32,
    pub corners: u32,
    pub normals_at: u32,
    pub surface_at: u32,
}

impl Table {
    /// The table that goes with these counts.
    pub(super) fn of([clusters, triangles, corners]: [u32; 3]) -> Table {
        Table { clusters, triangles, corners, normals_at: 0x80 + 8 * corners, surface_at: 0x80 + 12 * corners }
    }
}

/// Where a block is made: its part's table, if a grown block may go there. `None`: no table
/// that can be read and written, or growing is off.
pub(super) trait Site {
    /// For a corner half: its part's table, found beside the buffer by the stock corner count.
    fn corners(&self, stock: u32) -> Option<Table>;
    /// For a triangle half: the table of the part whose corners this thread grew last.
    fn triangles(&self) -> Option<Table>;
    /// Which grown corners ([`Grown::id`]) this thread put in last and no triangles followed yet;
    /// 0 for none.
    fn grown(&self) -> usize {
        0
    }
}

/// No table: for blocks only ever written in place.
pub(super) struct Nowhere;
impl Site for Nowhere {
    fn corners(&self, _: u32) -> Option<Table> {
        None
    }
    fn triangles(&self) -> Option<Table> {
        None
    }
}

/// One half of a grown part, kept as long as its finder: the title copies from it.
pub(super) struct Grown {
    block: Vec<u8>,
    /// What the title is handed instead of its own `init`: our bytes and their length, no memory.
    init: [u64; 6],
    pub(super) half: Half,
    /// A corner half's shape box, part space: written into the corner buffer's own box before
    /// the title makes it, as the title takes it then ([`super::bounds`]).
    shape: Option<([f32; 3], [f32; 3])>,
    /// A triangle half's stock block with every face a point, and its `init`: what goes in when
    /// our corners went in and these triangles then can't, so no stock face lies over our corners.
    blank: Option<(Vec<u8>, [u64; 6])>,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Half {
    /// Goes in while the table still has the stock counts: at least as many corners as stock.
    Corners { stock: u32 },
    /// Puts the part's counts in the table, over the grown corners `corners` ([`Grown::id`]) of
    /// `corner_len` bytes only, made last on the same thread.
    Triangles { stock: [u32; 3], new: [u32; 3], corners: usize, corner_len: usize },
    /// A stock-sized block of ours (every face a point), copied in place of the stock one: no
    /// table is touched, the counts stay stock. For triangles that can't go in over our corners
    /// when the stock block can't be written either. `corners`: the grown corners ([`Grown::id`])
    /// whose pair it finishes, which it does whatever the switch says by then.
    Blank { corners: usize },
}

impl Grown {
    pub(super) fn new(block: Vec<u8>, half: Half) -> Grown {
        let init = [block.as_ptr() as u64, block.len() as u64, 0, 0, 0, 0];
        let shape = matches!(half, Half::Corners { .. }).then(|| super::bounds::Shape::of(&block)).flatten().map(|s| (s.low, s.high));
        Grown { block, init, half, shape, blank: None }
    }
    /// With the stock layout's faces blanked (`blank`, the stock block's length) for a refusal.
    pub(super) fn with_blank(mut self, blank: Vec<u8>) -> Grown {
        let init = [blank.as_ptr() as u64, blank.len() as u64, 0, 0, 0, 0];
        self.blank = Some((blank, init));
        self
    }
    pub(super) fn len(&self) -> usize {
        self.block.len()
    }
    pub(super) fn bytes(&self) -> &[u8] {
        &self.block
    }
    /// Which grown block this is: where its bytes are, which never moves.
    pub(super) fn id(&self) -> usize {
        self.block.as_ptr() as usize
    }
}

/// In the title's part, from its corner buffer: where the plane offsets are (before it) and the
/// table with its counts (after it). They differ between models; each was measured live on stock
/// parts (the kiosk's first; the last two on parts with texture planes). The one whose five
/// numbers are the stock part's own is used, and only if no other is; a part none of them holds
/// stays stock, and where its table is is only noted ([`note_place`]) so it can be measured.
const PLACES: [(usize, usize); 6] = [(0x590, 0x1F0), (0x4B0, 0x1B0), (0x7B0, 0x130), (0x710, 0x180), (0x570, 0x1F0), (0x460, 0x1F0)];

/// Reads a table and its planes, if all of it is the title's writable memory.
fn read_table(table: usize, planes: usize) -> Option<Table> {
    if !(writable(table + 8, 8) && writable(planes + 0x10, 4) && writable(planes + 0x60, 4)) {
        return None;
    }
    // SAFETY: all of it the title's writable memory, checked just above.
    unsafe {
        let r32 = |at: usize| (at as *const u32).read_unaligned();
        Some(Table {
            clusters: u32::from(((table + 8) as *const u16).read_unaligned()),
            triangles: r32(table + 10) & 0xFF_FFFF,
            corners: r32(table + 12) >> 8,
            normals_at: r32(planes + 0x10),
            surface_at: r32(planes + 0x60),
        })
    }
}

static SEARCHED: AtomicU64 = AtomicU64::new(0);
static PLACE_FOUND: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

/// Where no known place holds a part's table: the one place in reach, if exactly one, where the
/// planes say this part's normal and surface starts (0x10 apart from 0x60) before the buffer, and
/// exactly one where a table of `stock` corners is after it. Only noted (`models` shows the last
/// one), never written: a part at a place not measured and pinned in [`PLACES`] stays stock.
fn note_place(v: usize, stock: u32) -> Option<(usize, usize)> {
    const BEFORE: std::ops::RangeInclusive<usize> = 0x100..=0x1000;
    const AFTER: std::ops::RangeInclusive<usize> = 0x40..=0x400;
    let want = Table::of([0, 0, stock]);
    let r32 = |at: usize| -> Option<u32> {
        // SAFETY: the title's writable memory, checked first.
        writable(at, 4).then(|| unsafe { (at as *const u32).read_unaligned() })
    };
    let planes: Vec<usize> = BEFORE
        .step_by(0x10)
        .filter_map(|b| v.checked_sub(b))
        .filter(|&p| r32(p + 0x10) == Some(want.normals_at) && r32(p + 0x60) == Some(want.surface_at))
        .collect();
    let tables: Vec<usize> = AFTER
        .step_by(0x10)
        .filter_map(|a| v.checked_add(a))
        .filter(|&t| {
            r32(t + 12).is_some_and(|w| w >> 8 == stock)
                && r32(t + 8).is_some_and(|w| (1..=2048).contains(&(w & 0xFFFF)))
        })
        .collect();
    let ([p], [t]) = (&planes[..], &tables[..]) else { return None };
    let found = read_table(*t, *p)?;
    if found != Table::of([found.clusters, found.triangles, stock]) || found.clusters == 0 {
        return None;
    }
    SEARCHED.fetch_add(1, Ordering::Relaxed);
    PLACE_FOUND[0].store(v - p, Ordering::Relaxed);
    PLACE_FOUND[1].store(t - v, Ordering::Relaxed);
    Some((v - p, t - v))
}

/// What ties a corner buffer to its own part and table, read live (2026-12-18, four stock
/// models, all already in place when the hook runs): the part just before the buffer holds the
/// buffer's address at `buffer - PART_LINK`, and the buffer holds the address `TABLE_LINK.1`
/// bytes into its own table at `buffer + TABLE_LINK.0`. (The planes are linked only later, after
/// the hook: no pointer to them, and no distance, is in reach when it runs.)
const PART_LINK: usize = 0x48;
const TABLE_LINK: (usize, usize) = (0x28, 0x20);
/// Where the corner buffer holds its planes' address: written after the corner half's hook, and
/// there by the triangle half's (read live 2026-12-18, every pair). Nothing is written to a
/// part's table or planes until it names the planes [`locate`] found.
const PLANES_LINK: usize = 0x40;

/// The planes the corner buffer `v` names, if it does by now.
fn linked_planes(v: usize) -> Option<usize> {
    // SAFETY: the title's writable memory, checked first.
    writable(v + PLANES_LINK, 8).then(|| unsafe { ((v + PLANES_LINK) as *const usize).read_unaligned() })
}

/// The table the corner buffer `v` links to, if `v` is a part's buffer (its part links back).
fn linked_table(v: usize) -> Option<usize> {
    let q = |at: usize| -> Option<usize> {
        // SAFETY: the title's writable memory, checked first.
        writable(at, 8).then(|| unsafe { (at as *const usize).read_unaligned() })
    };
    (q(v.checked_sub(PART_LINK)?)? == v).then_some(())?;
    q(v + TABLE_LINK.0)?.checked_sub(TABLE_LINK.1)
}

/// The table and planes beside the corner buffer `v` that hold `stock` corners: only at a
/// measured place whose table is the one this part's buffer links to ([`linked_table`]), so a
/// write is bound to this part, and only if exactly one such place has planes with this part's
/// numbers. A table that only looks like this part's, at a place the buffer doesn't link to,
/// leaves the part stock.
fn locate(v: usize, stock: u32) -> Option<(usize, usize, Table)> {
    let linked = linked_table(v);
    let mut found = None;
    for (before, after) in PLACES {
        let (Some(planes), Some(table)) = (v.checked_sub(before), v.checked_add(after)) else { continue };
        if linked != Some(table) {
            continue;
        }
        let Some(t) = read_table(table, planes) else { continue };
        if t == Table::of([t.clusters, t.triangles, stock]) && t.clusters > 0 {
            if found.is_some() {
                return None;
            }
            found = Some((table, planes, t));
        }
    }
    if found.is_none() {
        note_place(v, stock);
    }
    found
}

std::thread_local! {
    /// The corners this thread grew last: (their [`Grown::id`], buffer, table, planes).
    static LAST: std::cell::Cell<[usize; 4]> = const { std::cell::Cell::new([0; 4]) };
    /// For those corners, when they have texture planes: where the planes' starts are kept
    /// ([`texture_slots`]), both 0 when they have none.
    static TEXTURE: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
}

/// The two texture planes' starts of a part of `n` corners (after its corners, surface and
/// normals: 4 bytes a corner each).
fn texture_starts(n: u32) -> [u32; 2] {
    [0x80 + 16 * n, 0x80 + 20 * n]
}

/// Where in a planes struct the two texture planes' starts are kept (from its start), as measured
/// live (0x70/0x74 on the stock textured parts of 12-18). Only these are ever written; a part
/// whose starts are elsewhere stays stock.
const TEXTURE_AT: &[[usize; 2]] = &[[0x70, 0x74]];
static SLOT_FOUND: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
static UNPINNED: AtomicU64 = AtomicU64::new(0);

/// Where in `planes` the starts of a part's two texture planes are kept: each the one word in
/// its first 0x100 bytes that holds it, at a place pinned in [`TEXTURE_AT`]. Found elsewhere, it
/// is only noted (`models` shows the last); missing or there twice, or not pinned: None, and the
/// part isn't grown (its stock block goes in).
fn texture_slots(planes: usize, stock: u32) -> Option<[usize; 2]> {
    let found = texture_slots_by_value(planes, stock)?;
    let at = found.map(|a| a - planes);
    SLOT_FOUND[0].store(at[0], Ordering::Relaxed);
    SLOT_FOUND[1].store(at[1], Ordering::Relaxed);
    if pinned(at, TEXTURE_AT) {
        Some(found)
    } else {
        UNPINNED.fetch_add(1, Ordering::Relaxed);
        None
    }
}
fn pinned(at: [usize; 2], known: &[[usize; 2]]) -> bool {
    known.contains(&at)
}
fn texture_slots_by_value(planes: usize, stock: u32) -> Option<[usize; 2]> {
    const SPAN: usize = 0x100;
    if !writable(planes, SPAN) {
        return None;
    }
    let mut slots = [0usize; 2];
    for (k, want) in texture_starts(stock).into_iter().enumerate() {
        // SAFETY: the title's writable memory, checked above.
        let at: Vec<usize> = (0..SPAN / 4)
            .map(|i| planes + 4 * i)
            .filter(|&a| unsafe { (a as *const u32).read_unaligned() } == want)
            .collect();
        let [one] = at[..] else { return None };
        slots[k] = one;
    }
    Some(slots)
}
/// Off: grown parts are never made, every part fits in place or stays stock.
pub(super) static GROW_ON: AtomicBool = AtomicBool::new(true);
/// The hook in place can hand the title another `init` (an older copy's cannot).
static GROWS: AtomicBool = AtomicBool::new(false);

/// Is shown every buffer, on the same terms.
pub(super) trait See: Send + Sync {
    /// A block as it loads, and its corner buffer.
    fn saw(&self, bytes: &[u8], buffer: usize);
}

/// Where a corner block's part keeps its table and planes, read only: (before, after the
/// buffer, whether it is a measured place [`locate`] takes). For the watch: what a census
/// records per donor.
pub(super) fn place_of(buffer: usize, stock: u32) -> Option<(usize, usize, bool)> {
    match locate(buffer, stock) {
        Some((table, planes, _)) => Some((buffer - planes, table - buffer, true)),
        None => note_place(buffer, stock).map(|(b, a)| (b, a, false)),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Counts {
    pub seen: u64,
    pub matched: u64,
    pub replaced: u64,
    pub refused: u64,
    /// Blocks whose memory wasn't there yet.
    pub absent: u64,
    /// Of the replaced: grown blocks, copied by the title into memory of its own.
    pub grown: u64,
    /// Parts whose table no known place held, so left stock, noted by a search ([`note_place`]), and the
    /// last place found (before, after the corner buffer).
    pub searched: u64,
    pub place: (usize, usize),
    /// Textured parts left stock as their texture starts were at an unpinned place, and the last
    /// place found (from the planes struct's start).
    pub unpinned: u64,
    pub slots: (usize, usize),
}

const SITE_AT: usize = 0x4EC_54F0;
const MAKE_AT: usize = 0x6_DC20;
/// No stock buffer comes near this; a larger one is not read.
const MOST: usize = 256 << 20;

/// In the hook's page: how many are in [`look`] now, and its address.
const INSIDE: usize = 0;
const LOOK: usize = 0x40;
/// Written into the hook's page once it went in whole (table registered, guard in): a hook found
/// in without it (after a reload, say) is never used.
const COMPLETE: usize = 0x80;
const COMPLETE_MARK: u64 = 0x636F_6D70_6C65_7465;

static PAGE: AtomicUsize = AtomicUsize::new(0);
/// What [`look`] works with. Only changed while nobody is in it.
static WORK: AtomicPtr<Work> = AtomicPtr::new(std::ptr::null_mut());
static CHANGE: Mutex<()> = Mutex::new(());

static SEEN: AtomicU64 = AtomicU64::new(0);
static MATCHED: AtomicU64 = AtomicU64::new(0);
static REPLACED: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);
static ABSENT: AtomicU64 = AtomicU64::new(0);
static GROWN: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Default)]
struct Work {
    find: Option<Arc<dyn Find>>,
    see: Option<Arc<dyn See>>,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn VirtualAlloc(at: *const core::ffi::c_void, len: usize, kind: u32, protect: u32) -> *mut u8;
    fn RtlAddFunctionTable(table: usize, count: u32, base: usize) -> u8;
    fn RtlDeleteFunctionTable(table: usize) -> u8;
    fn VirtualFree(at: *mut u8, len: usize, kind: u32) -> i32;
    fn VirtualQuery(at: *const u8, info: *mut Region, len: usize) -> usize;
}

/// The jump at `at` to `to`, and the eleven bytes between functions behind it.
fn site(at: usize, to: usize) -> [u8; 16] {
    let mut s = [0xCC; 16];
    s[0] = 0xE9;
    s[1..5].copy_from_slice(&(to.wrapping_sub(at + 5) as u32).to_le_bytes());
    s
}

/// How Windows gets out of the hook's code: version 1, a start of 4 bytes,
/// one slot: `sub rsp, 48h`.
const FRAME: [u8; 8] = [1, 4, 1, 0, 4, 0x82, 0, 0];
/// Where `stub` has the page's address.
const PAGE_IN_STUB: usize = 26;

/// `look(buffer, init)`, then `to` with everything as it was, or with the `init` look gave back,
/// and out of the hook only after `to` returned: whatever `to` copies from stays while it does.
fn stub(page: usize, to: usize) -> Vec<u8> {
    let mut s = vec![
        0x48, 0x83, 0xEC, 0x48, // sub rsp, 48h
        0x48, 0x89, 0x4C, 0x24, 0x20, // mov [rsp+20h], rcx
        0x48, 0x89, 0x54, 0x24, 0x28, // mov [rsp+28h], rdx
        0x4C, 0x89, 0x44, 0x24, 0x30, // mov [rsp+30h], r8
        0x4C, 0x89, 0x4C, 0x24, 0x38, // mov [rsp+38h], r9
        0x49, 0xBB, // mov r11, page
    ];
    s.extend_from_slice(&(page as u64).to_le_bytes());
    s.extend_from_slice(&[0xF0, 0x41, 0xFF, 0x03]); // lock inc dword [r11]: inside
    s.extend_from_slice(&[0x4D, 0x8B, 0x53, LOOK as u8]); // mov r10, [r11+LOOK]
    s.extend_from_slice(&[0x31, 0xC0]); // xor eax, eax
    s.extend_from_slice(&[0x4D, 0x85, 0xD2]); // test r10, r10
    s.extend_from_slice(&[0x74, 0x03]); // je none
    s.extend_from_slice(&[0x41, 0xFF, 0xD2]); // call r10
    s.extend_from_slice(&[0x48, 0x85, 0xC0]); // none: test rax, rax
    s.extend_from_slice(&[0x74, 0x05]); // je keep
    s.extend_from_slice(&[0x48, 0x89, 0x44, 0x24, 0x28]); // mov [rsp+28h], rax: another init
    s.extend_from_slice(&[0x48, 0x8B, 0x4C, 0x24, 0x20]); // keep: mov rcx, [rsp+20h]
    s.extend_from_slice(&[0x48, 0x8B, 0x54, 0x24, 0x28]); // mov rdx, [rsp+28h]
    s.extend_from_slice(&[0x4C, 0x8B, 0x44, 0x24, 0x30]); // mov r8, [rsp+30h]
    s.extend_from_slice(&[0x4C, 0x8B, 0x4C, 0x24, 0x38]); // mov r9, [rsp+38h]
    s.extend_from_slice(&[0x48, 0xB8]); // mov rax, to
    s.extend_from_slice(&(to as u64).to_le_bytes());
    s.extend_from_slice(&[0xFF, 0xD0]); // call rax
    s.extend_from_slice(&[0x49, 0xBB]); // mov r11, page
    s.extend_from_slice(&(page as u64).to_le_bytes());
    s.extend_from_slice(&[0xF0, 0x41, 0xFF, 0x0B]); // lock dec dword [r11]: out again
    s.extend_from_slice(&[0x48, 0x83, 0xC4, 0x48]); // add rsp, 48h
    s.push(0xC3); // ret
    unwind(s)
}

/// The function table entry and unwind info behind the code.
fn unwind(mut s: Vec<u8>) -> Vec<u8> {
    let end = s.len();
    let entry = end.next_multiple_of(4);
    s.resize(entry, 0xCC);
    for at in [0, end, entry + 12] {
        s.extend_from_slice(&(at as u32).to_le_bytes());
    }
    s.extend_from_slice(&FRAME);
    s
}

/// The hook of copies before grown parts: `look(buffer, init)`, then a jump on to `to`. Still
/// found and used (a copy of sixm loaded again in the same game), only without growing.
fn stub_before_grow(page: usize, to: usize) -> Vec<u8> {
    let mut s = vec![
        0x48, 0x83, 0xEC, 0x48, // sub rsp, 48h
        0x48, 0x89, 0x4C, 0x24, 0x20, // mov [rsp+20h], rcx
        0x48, 0x89, 0x54, 0x24, 0x28, // mov [rsp+28h], rdx
        0x4C, 0x89, 0x44, 0x24, 0x30, // mov [rsp+30h], r8
        0x4C, 0x89, 0x4C, 0x24, 0x38, // mov [rsp+38h], r9
        0x49, 0xBB, // mov r11, page
    ];
    s.extend_from_slice(&(page as u64).to_le_bytes());
    s.extend_from_slice(&[0xF0, 0x41, 0xFF, 0x03]); // lock inc dword [r11]: inside
    s.extend_from_slice(&[0x4D, 0x8B, 0x53, LOOK as u8]); // mov r10, [r11+LOOK]
    s.extend_from_slice(&[0x4D, 0x85, 0xD2]); // test r10, r10
    s.extend_from_slice(&[0x74, 0x03]); // je none
    s.extend_from_slice(&[0x41, 0xFF, 0xD2]); // call r10
    s.extend_from_slice(&[0x49, 0xBB]); // none: mov r11, page
    s.extend_from_slice(&(page as u64).to_le_bytes());
    s.extend_from_slice(&[0xF0, 0x41, 0xFF, 0x0B]); // lock dec dword [r11]: out again
    s.extend_from_slice(&[0x48, 0x8B, 0x4C, 0x24, 0x20]); // mov rcx, [rsp+20h]
    s.extend_from_slice(&[0x48, 0x8B, 0x54, 0x24, 0x28]); // mov rdx, [rsp+28h]
    s.extend_from_slice(&[0x4C, 0x8B, 0x44, 0x24, 0x30]); // mov r8, [rsp+30h]
    s.extend_from_slice(&[0x4C, 0x8B, 0x4C, 0x24, 0x38]); // mov r9, [rsp+38h]
    s.extend_from_slice(&[0x48, 0x83, 0xC4, 0x48]); // add rsp, 48h
    s.extend_from_slice(&crate::crashfix::jump(to));
    unwind(s)
}

/// What `VirtualQuery` says of a region.
#[repr(C)]
#[derive(Default)]
struct Region {
    base: usize,
    allocation_base: usize,
    allocation_protect: u32,
    partition: u16,
    region_size: usize,
    state: u32,
    protect: u32,
    kind: u32,
}

/// Whether all `len` bytes at `at` are the title's own heap memory that may be written: committed,
/// private, writable, no guard page. Never code, an image or a mapping.
pub(super) fn writable(at: usize, len: usize) -> bool {
    writable_where(at, len, false)
}

/// [`writable`], or the title image's own data: read-write, never code.
pub(super) fn writable_data(at: usize, len: usize) -> bool {
    writable_where(at, len, true)
}

fn writable_where(at: usize, len: usize, data: bool) -> bool {
    const COMMIT: u32 = 0x1000;
    const PRIVATE: u32 = 0x20000;
    const IMAGE: u32 = 0x100_0000;
    // Other runners keep the title's memory in mapped views (sections), not private pages.
    const MAPPED: u32 = 0x40000;
    const WRITE: u32 = 0x04 | 0x08 | 0x40 | 0x80;
    const DATA_WRITE: u32 = 0x04 | 0x08;
    const GUARD_OR_NONE: u32 = 0x100 | 0x01;
    let Some(end) = at.checked_add(len) else { return false };
    let mut here = at;
    while here < end {
        let mut r = Region::default();
        // SAFETY: VirtualQuery reads no memory at `here`.
        if unsafe { VirtualQuery(here as *const u8, &mut r, size_of::<Region>()) } == 0 {
            return false;
        }
        let fits = if data {
            ((r.kind == PRIVATE || r.kind == MAPPED) && r.protect & WRITE != 0) || (r.kind == IMAGE && r.protect & DATA_WRITE != 0)
        } else {
            (r.kind == PRIVATE || r.kind == MAPPED) && r.protect & WRITE != 0
        };
        if r.state != COMMIT || !fits || r.protect & GUARD_OR_NONE != 0 {
            return false;
        }
        let Some(next) = r.base.checked_add(r.region_size).filter(|&n| n > here) else { return false };
        here = next;
    }
    true
}

/// Where the jump at `at` leads, if it is one of ours.
fn leads(at: usize) -> Option<usize> {
    let mut head = [0; 14];
    let there = crate::pool::copy(at, &mut head) && head[..6] == crate::crashfix::jump(0)[..6];
    there.then(|| usize::from_le_bytes(head[6..].try_into().unwrap_or_default()))
}

/// The page of the hook at `at`, if it is this one (after a reload it is the
/// copy before's), and whether it can grow parts.
fn ours(at: usize, to: usize) -> Option<(usize, bool)> {
    let code = leads(at)?;
    for (grows, make) in [(true, stub as fn(usize, usize) -> Vec<u8>), (false, stub_before_grow)] {
        let mut there = vec![0; make(0, to).len()];
        if !crate::pool::copy(code, &mut there) {
            continue;
        }
        let Some(page) = there[PAGE_IN_STUB..PAGE_IN_STUB + 8].try_into().ok().map(usize::from_le_bytes) else { continue };
        if page != 0 && there == make(page, to) && crate::pool::readable(page, 4096) {
            return Some((page, grows));
        }
    }
    None
}

/// Puts the hook in at `at`, or finds the one that is in: its page.
fn hook(at: usize, to: usize) -> Result<usize, String> {
    if let Some((page, grows)) = ours(at, to) {
        GROWS.store(grows, Ordering::Release);
        return if complete(page) { Ok(page) } else { Err("the hook is in but not complete (an earlier try)".into()) };
    }
    let stock = site(at, to);
    let mut now = [0; 16];
    if !crate::pool::copy(at, &mut now) || now != stock {
        return Err("the code is not as expected".into());
    }
    // SAFETY: a new page of our own.
    let page = unsafe { VirtualAlloc(std::ptr::null(), 4096, 0x3000, 0x04) } as usize;
    if page == 0 {
        return Err("no memory".into());
    }
    let code = stub(page, to);
    let table = code.len() - FRAME.len() - 12;
    // The unwind table is registered before the jump to the stub is written: the first call that
    // goes through always has it. Refused while another thread is just ending or stands there:
    // then a little later, each try with fresh memory that is freed if nothing was published.
    let mut registered = false;
    let mut ready = |start: usize, publish: bool| -> bool {
        // SAFETY: the entry inside the stub's own memory, made by `stub`, which stays while the
        // table is registered.
        unsafe {
            if publish {
                registered = RtlAddFunctionTable(start + table, 1, start) != 0;
                registered
            } else {
                RtlDeleteFunctionTable(start + table);
                registered = false;
                true
            }
        }
    };
    let mut put = String::new();
    for _ in 0..10 {
        put = crate::crashfix::install_with("own models", at, &stock, stock.len(), &code, &mut ready);
        if !put.starts_with("peer ") && !put.ends_with("nothing published") {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let published = ours(at, to) == Some((page, true));
    if !published {
        if leads(at).is_none() {
            // Nothing reaches the page: it goes.
            // SAFETY: our page, never published.
            unsafe { VirtualFree(page as *mut u8, 0, 0x8000) };
        }
        return Err(format!("the hook is not in ({put})"));
    }
    if !registered || put != "the guard is in" {
        // In, but not as it must be: it stays passive (`give` is never called), fail closed.
        return Err(format!("the hook is in but not complete ({put})"));
    }
    // SAFETY: the hook's page, ours and writable, which stays for the process.
    unsafe { &*((page + COMPLETE) as *const AtomicU64) }.store(COMPLETE_MARK, Ordering::SeqCst);
    GROWS.store(true, Ordering::Release);
    Ok(page)
}

fn complete(page: usize) -> bool {
    // SAFETY: the hook's page, readable by `ours`.
    unsafe { &*((page + COMPLETE) as *const AtomicU64) }.load(Ordering::SeqCst) == COMPLETE_MARK
}

fn give(page: usize, on: bool) {
    let f: extern "system" fn(usize, usize) -> usize = look;
    // SAFETY: the hook's page, which stays for the process.
    unsafe { &*((page + LOOK) as *const AtomicUsize) }.store(if on { f as usize } else { 0 }, Ordering::SeqCst);
}

fn drained(page: usize, within: Duration) -> bool {
    // SAFETY: as in `give`.
    let inside = unsafe { &*((page + INSIDE) as *const AtomicU32) };
    let from = Instant::now();
    while inside.load(Ordering::SeqCst) != 0 {
        if from.elapsed() >= within {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    true
}

/// A search of memory for the game is running (off the game's threads).
static LOOKING: AtomicBool = AtomicBool::new(false);
/// When a search last ran to its end without finding it (ms since the first search, 0 for never).
/// Another may run after [`RETRY_MS`]: a runner can map the game after this mod loads.
static MISSED_AT: AtomicU64 = AtomicU64::new(0);
const RETRY_MS: u64 = 30_000;
/// Asks a running search to stop between regions ([`join_search`]).
static STOP_SEARCH: AtomicBool = AtomicBool::new(false);
static FIRST: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

fn since_first_ms() -> u64 {
    // At least 1, so a miss is never stored as "never".
    (FIRST.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64).max(1)
}
/// The search's thread, ended before the mod unloads ([`join_search`]): a thread left running
/// would come back into this DLL's code after it is gone.
static SEARCH: std::sync::Mutex<Option<std::thread::JoinHandle<()>>> = std::sync::Mutex::new(None);

/// How long unloading waits for the search to see its stop flag. The flag is read between
/// regions, so this only runs out when one query of the address space is itself slow
/// (see `pool`), and that is the case that must not hold up a reload.
const SEARCH_WAIT: std::time::Duration = std::time::Duration::from_millis(250);

/// Before the mod unloads: stops a search still running (it looks at the flag between regions)
/// and waits for its thread, but never long. A thread still inside one slow query after
/// [`SEARCH_WAIT`] is left to finish on its own, and this copy of the DLL is pinned so its code
/// stays mapped under it (larp loads every reload from a new copy, so the pin never blocks one).
pub(super) fn join_search() {
    STOP_SEARCH.store(true, Ordering::Release);
    let handle = SEARCH.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(h) = handle
        && let Err(h) = join_within(h, SEARCH_WAIT)
        && !pin_this_dll()
    {
        // Not pinned: the DLL can't go while the search runs in it, so wait it out.
        let _ = h.join();
    }
}

/// Joins the thread if it ends within `limit`; otherwise hands it back, still running.
pub(super) fn join_within(h: std::thread::JoinHandle<()>, limit: std::time::Duration) -> Result<(), std::thread::JoinHandle<()>> {
    let start = std::time::Instant::now();
    while !h.is_finished() {
        if start.elapsed() >= limit {
            return Err(h);
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let _ = h.join();
    Ok(())
}

/// Keeps this copy of the DLL loaded until the process ends.
#[cfg(not(windows))]
pub(super) fn pin_this_dll() -> bool { false }
/// Keeps this copy of the DLL loaded until the process ends.
#[cfg(windows)]
pub(super) fn pin_this_dll() -> bool {
    use windows_sys::Win32::System::LibraryLoader as ll;
    fn here() {}
    let mut module = std::ptr::null_mut();
    // SAFETY: an address inside this DLL and a handle out; nothing else is touched.
    unsafe { ll::GetModuleHandleExW(ll::GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | ll::GET_MODULE_HANDLE_EX_FLAG_PIN, here as fn() as *const u16, &mut module) != 0 }
}

/// The game, as found already: under larp's name for it, or by `pool`'s search at load (matched
/// by the game's own code, under any runner's name or none). Never searches memory here: this runs
/// on the game's threads, and a search of every region once stood the game still until its
/// watchdog ended it. If it isn't known yet, one search starts on a thread of its own, and the
/// server's models are tried again once it finds the game.
fn base() -> Result<usize, String> {
    if let Some(base) = crate::pool::title_at_hand() {
        return Ok(base);
    }
    let missed = MISSED_AT.load(Ordering::Acquire);
    if missed != 0 && since_first_ms().saturating_sub(missed) < RETRY_MS {
        return Err("the game isn't found: this runner loads it where FasterMP can't see it, or it's another build (looked again on `models on` or a resource change, at most every 30 s)".into());
    }
    if !super::unloading() && !LOOKING.swap(true, Ordering::AcqRel) {
        let mut slot = SEARCH.lock().unwrap_or_else(|e| e.into_inner());
        // A search that ended earlier: its thread is done, joined at once.
        if let Some(old) = slot.take() {
            let _ = old.join();
        }
        since_first_ms();
        *slot = Some(std::thread::spawn(|| {
            let found = crate::pool::title_unless_stopped(&STOP_SEARCH).is_some();
            // A stopped search found nothing out: no miss is noted.
            if !found && !STOP_SEARCH.load(Ordering::Acquire) {
                MISSED_AT.store(since_first_ms(), Ordering::Release);
            }
            LOOKING.store(false, Ordering::Release);
            if found {
                super::wake();
            }
        }));
    }
    Err("the game isn't found yet; looking for it (the server's models go on by themselves once it is; for yours, `models on` again)".into())
}

/// Changes what [`look`] works with: it is taken out, everybody in it comes
/// out, and it goes back in. Buffers in between pass as they are.
fn change(how: impl FnOnce(&mut Work)) -> Result<(), String> {
    let _one = CHANGE.lock().unwrap_or_else(|e| e.into_inner());
    let mut page = PAGE.load(Ordering::Acquire);
    if page != 0 {
        give(page, false);
        if !drained(page, Duration::from_secs(1)) {
            give(page, true);
            return Err("the game is still loading with the old ones; try again".into());
        }
    }
    let old = WORK.load(Ordering::Acquire);
    // SAFETY: made by `Box::into_raw` below, and nobody is in `look`.
    let mut work = unsafe { old.as_ref() }.cloned().unwrap_or_default();
    how(&mut work);
    let any = work.find.is_some() || work.see.is_some();
    if any && page == 0 {
        let base = base()?;
        page = hook(base + SITE_AT, base + MAKE_AT)
            .map_err(|e| format!("the game is found, but its code here is not the build own models are for ({e})"))?;
        // A copy before this one cleared its own on unload.
        give(page, false);
        PAGE.store(page, Ordering::Release);
    }
    WORK.store(if any { Box::into_raw(Box::new(work)) } else { std::ptr::null_mut() }, Ordering::Release);
    if !old.is_null() {
        // SAFETY: as above, and it is no longer in `WORK`.
        drop(unsafe { Box::from_raw(old) });
    }
    if any {
        give(page, true);
    }
    Ok(())
}

/// What is replaced from now on; `None`: nothing. A model that is loaded
/// already stays as it is until it loads again.
pub(super) fn set(find: Option<Arc<dyn Find>>) -> Result<(), String> {
    change(|w| w.find = find)
}

/// Who is shown the buffers from now on.
pub(super) fn watch(see: Option<Arc<dyn See>>) -> Result<(), String> {
    change(|w| w.see = see)
}

pub(super) fn counts() -> Counts {
    let of = |c: &AtomicU64| c.load(Ordering::Relaxed);
    Counts {
        seen: of(&SEEN),
        matched: of(&MATCHED),
        replaced: of(&REPLACED),
        refused: of(&REFUSED),
        absent: of(&ABSENT),
        grown: of(&GROWN),
        searched: of(&SEARCHED),
        place: (PLACE_FOUND[0].load(Ordering::Relaxed), PLACE_FOUND[1].load(Ordering::Relaxed)),
        unpinned: of(&UNPINNED),
        slots: (SLOT_FOUND[0].load(Ordering::Relaxed), SLOT_FOUND[1].load(Ordering::Relaxed)),
    }
}

/// On unload, before the DLL goes: nothing is called any more, and nobody is
/// in there. False if somebody still was after a second.
pub(super) fn stop() -> bool {
    let _one = CHANGE.lock().unwrap_or_else(|e| e.into_inner());
    let page = PAGE.swap(0, Ordering::AcqRel);
    if page != 0 {
        give(page, false);
        if !drained(page, Duration::from_secs(1)) {
            return false;
        }
    }
    let old = WORK.swap(std::ptr::null_mut(), Ordering::AcqRel);
    if !old.is_null() {
        // SAFETY: made by `change`, and nobody is in `look`.
        drop(unsafe { Box::from_raw(old) });
    }
    true
}

/// On the title's loading threads, before each buffer's resource is made: 0, or the `init` the
/// title is handed instead (a grown block).
extern "system" fn look(buffer: usize, init: usize) -> usize {
    // A panic must not reach the title's frames.
    std::panic::catch_unwind(|| one(buffer, init)).unwrap_or_else(|_| {
        REFUSED.fetch_add(1, Ordering::Relaxed);
        0
    })
}

/// A part's table beside a buffer of the title.
struct At(usize);

fn growing() -> bool {
    GROW_ON.load(Ordering::Relaxed) && GROWS.load(Ordering::Acquire)
}

impl Site for At {
    fn corners(&self, stock: u32) -> Option<Table> {
        growing().then(|| locate(self.0, stock)).flatten().map(|(_, _, t)| t)
    }
    fn triangles(&self) -> Option<Table> {
        let [id, _, table, planes] = LAST.with(std::cell::Cell::get);
        // Corners grown on this thread: their pair is in flight and finishes grown, whatever the
        // switch says now (it only stops new pairs, [`At::corners`]).
        (id != 0).then(|| read_table(table, planes)).flatten()
    }
    fn grown(&self) -> usize {
        LAST.with(std::cell::Cell::get)[0]
    }
}

/// A grown half goes in: checks the table again and, with the triangle half, writes the part's
/// counts; then the buffer's count. The `init` to hand the title, or 0 for the stock block.
fn grow(buffer: usize, stride: usize, g: &Grown) -> usize {
    // A triangle half over corners of ours that went in on this thread: if it can't go in grown
    // now, every face a point, never stock faces over our corners.
    if let Half::Triangles { corners, corner_len, .. } = g.half {
        let [id, v, _, _] = LAST.with(std::cell::Cell::get);
        // SAFETY: read only when readable.
        let ours = id == corners
            && crate::pool::readable(v, 16)
            && unsafe {
                ((v + 8) as *const u32).read_unaligned() as usize * usize::from(((v + 12) as *const u16).read_unaligned() & 0xFFF)
            } == corner_len;
        if ours {
            // A pair whose corners went in grown finishes grown, even if growing was switched off
            // since: the switch only stops new pairs.
            let init = grow_inner(buffer, stride, g, true);
            if init != 0 {
                return init;
            }
            LAST.with(|c| c.set([0; 4]));
            return g.blank.as_ref().filter(|(b, _)| stride != 0 && b.len().is_multiple_of(stride)).map_or(0, |(b, init)| {
                BLANKED.fetch_add(1, Ordering::Relaxed);
                // SAFETY: the title's buffer, as below; the stock count, as the table still says.
                unsafe { ((buffer + 8) as *mut u32).write_unaligned((b.len() / stride) as u32) };
                init.as_ptr() as usize
            });
        }
    }
    // A blank for our corners that went in on this thread: their pair, in flight.
    let in_flight = matches!(g.half, Half::Blank { corners } if LAST.with(std::cell::Cell::get)[0] == corners);
    grow_inner(buffer, stride, g, in_flight)
}

/// Triangle halves refused over our corners that went in blanked ([`grow`]).
pub(super) static BLANKED: AtomicUsize = AtomicUsize::new(0);

/// `in_flight`: the triangles of a pair whose corners went in grown, which go in whatever the
/// switch says now.
fn grow_inner(buffer: usize, stride: usize, g: &Grown, in_flight: bool) -> usize {
    // A pair in flight finishes: its corners went in through a hook that was on.
    let on = in_flight || growing();
    if !on || stride == 0 || !g.len().is_multiple_of(stride) || g.len() / stride > u32::MAX as usize {
        return 0;
    }
    match g.half {
        Half::Corners { stock } => {
            let Some((table, planes, _)) = locate(buffer, stock) else { return 0 };
            // A block with texture planes (as grow::corners makes them): their starts move too.
            let textured = super::swaps::layout(&g.block).is_ok_and(|(_, f)| f[3] == 0x28);
            let texture = if textured {
                match texture_slots(planes, stock) {
                    Some(t) => t,
                    None => return 0,
                }
            } else {
                [0; 2]
            };
            LAST.with(|c| c.set([g.id(), buffer, table, planes]));
            TEXTURE.with(|c| c.set(texture));
            // The buffer's own box (+50 min, +60 max), before the title makes it from the buffer.
            if let Some((low, high)) = g.shape
                && super::bounds::holds_box(buffer + 0x50)
            {
                super::bounds::grow_box(buffer + 0x50, low, high);
            }
        }
        Half::Blank { .. } => {
            LAST.with(|c| c.set([0; 4]));
            TEXTURE.with(|c| c.set([0; 2]));
        }
        Half::Triangles { stock, new, corners, corner_len } => {
            let [id, v, table, planes] = LAST.with(std::cell::Cell::get);
            // Both halves this part's, and the planes proven its own (the buffer names them now),
            // before anything of the part's table or planes changes.
            if id != corners
                || !crate::pool::readable(v, 16)
                || linked_planes(v) != Some(planes)
                || read_table(table, planes).is_none_or(|t| t != Table::of(stock) && t != Table::of(new))
            {
                return 0;
            }
            let texture = TEXTURE.with(std::cell::Cell::get);
            // Still the stock starts (or ours), in writable memory: nothing else moved them.
            let texture_ok = texture == [0; 2]
                || (writable(texture[0], 4) && writable(texture[1], 4) && {
                    // SAFETY: writable, checked just before.
                    let now = texture.map(|a| unsafe { (a as *const u32).read_unaligned() });
                    now == texture_starts(stock[2]) || now == texture_starts(new[2])
                });
            if !texture_ok {
                return 0;
            }
            // SAFETY: the title's memory, readable (the corner buffer) and writable (table and
            // planes), checked above; nobody else has this part while it loads.
            unsafe {
                let corner_bytes = ((v + 8) as *const u32).read_unaligned() as usize
                    * usize::from(((v + 12) as *const u16).read_unaligned() & 0xFFF);
                if corner_bytes != corner_len {
                    // Its corners didn't go in grown: stock triangles over them.
                    return 0;
                }
                let [k, t, n] = new;
                let w = Table::of(new);
                ((table + 8) as *mut u16).write_unaligned(k as u16);
                ((table + 10) as *mut u16).write_unaligned(t as u16);
                ((table + 12) as *mut u32).write_unaligned(t >> 16 | n << 8);
                ((planes + 0x10) as *mut u32).write_unaligned(w.normals_at);
                ((planes + 0x60) as *mut u32).write_unaligned(w.surface_at);
                if texture != [0; 2] {
                    for (slot, start) in texture.into_iter().zip(texture_starts(n)) {
                        (slot as *mut u32).write_unaligned(start);
                    }
                }
            }
            LAST.with(|c| c.set([0; 4]));
            TEXTURE.with(|c| c.set([0; 2]));
        }
    }
    // SAFETY: the title's buffer, which the function after this reads the same way.
    unsafe { ((buffer + 8) as *mut u32).write_unaligned((g.len() / stride) as u32) };
    g.init.as_ptr() as usize
}

fn one(buffer: usize, init: usize) -> usize {
    SEEN.fetch_add(1, Ordering::Relaxed);
    // SAFETY: `change` and `stop` take it away only when nobody is in here.
    let Some(work) = (unsafe { WORK.load(Ordering::Acquire).as_ref() }) else { return 0 };
    if buffer == 0 || init == 0 {
        return 0;
    }
    // SAFETY: the title's own arguments, which the function after this reads
    // in the same way: `init` is source, its size, and the buffer's memory.
    let (source, memory, count, stride) = unsafe {
        (
            (init as *const usize).read_unaligned(),
            ((init + 0x10) as *const usize).read_unaligned(),
            ((buffer + 8) as *const u32).read_unaligned() as usize,
            usize::from(((buffer + 12) as *const u16).read_unaligned() & 0xFFF),
        )
    };
    // With a source the title fills the memory itself, later, and the
    // source's own length (at 8) may be less. No corner block has come so.
    let len = count * stride;
    if memory == 0 || source != 0 || len == 0 || len > MOST {
        return 0;
    }
    let find = work.find.as_ref().filter(|f| f.wants(len));
    if find.is_none() && work.see.is_none() {
        return 0;
    }
    // About one in 38,000 is room kept for a block that comes later (seen
    // 2026-12-14): reading it ends the game.
    if !crate::pool::readable(memory, len) {
        ABSENT.fetch_add(1, Ordering::Relaxed);
        return 0;
    }
    // Readable is not writable: a read-only or foreign destination would fault where nothing
    // catches it. Asked before the finder, so what it keeps is only for blocks written.
    let can_write = find.is_some() && writable(memory, len);
    let to = {
        // SAFETY: the buffer's memory, all of it there by the look above.
        let stock = unsafe { std::slice::from_raw_parts(memory as *const u8, len) };
        if let Some(see) = &work.see {
            see.saw(stock, buffer);
        }
        find.map_or(Found::No, |f| f.find(stock, can_write, &At(buffer)))
    };
    let to = match to {
        Found::No => return 0,
        Found::Refused => {
            MATCHED.fetch_add(1, Ordering::Relaxed);
            REFUSED.fetch_add(1, Ordering::Relaxed);
            return 0;
        }
        Found::Grow(g) => {
            MATCHED.fetch_add(1, Ordering::Relaxed);
            let init = grow(buffer, stride, g);
            if init == 0 {
                REFUSED.fetch_add(1, Ordering::Relaxed);
            } else {
                REPLACED.fetch_add(1, Ordering::Relaxed);
                GROWN.fetch_add(1, Ordering::Relaxed);
            }
            return init;
        }
        Found::Write(to) => to,
    };
    MATCHED.fetch_add(1, Ordering::Relaxed);
    if to.len() != len || !can_write {
        REFUSED.fetch_add(1, Ordering::Relaxed);
        return 0;
    }
    // SAFETY: committed, private, writable memory of the title (checked just above), and no
    // other thread has the buffer yet: its resource is made after this, from here.
    unsafe { std::ptr::copy_nonoverlapping(to.as_ptr(), memory as *mut u8, len) };
    REPLACED.fetch_add(1, Ordering::Relaxed);
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_writable_private_memory_is_written() {
        let mut heap = vec![0u8; 3 * 4096];
        assert!(writable(heap.as_mut_ptr() as usize, heap.len()));
        // SAFETY: a page of our own, read-only.
        let ro = unsafe { VirtualAlloc(std::ptr::null(), 4096, 0x3000, 0x02) } as usize;
        assert!(ro != 0 && !writable(ro, 16));
        // SAFETY: reserved, not committed.
        let reserved = unsafe { VirtualAlloc(std::ptr::null(), 4096, 0x2000, 0x04) } as usize;
        assert!(reserved != 0 && !writable(reserved, 16));
        // Code of the image: never.
        assert!(!writable(writable as usize, 16));
        assert!(!writable(usize::MAX - 4, 16));
        // SAFETY: both ours, from above.
        unsafe {
            VirtualFree(ro as *mut u8, 0, 0x8000);
            VirtualFree(reserved as *mut u8, 0, 0x8000);
        }
    }

    /// The title's buffer and what comes with it, as far as they are read.
    #[repr(C)]
    struct Buffer {
        table: u64,
        count: u32,
        stride: u16,
        bind: u16,
    }
    const _: () = assert!(std::mem::offset_of!(Buffer, stride) == 12);

    struct One {
        from: Vec<u8>,
        to: Vec<u8>,
    }
    impl Find for One {
        fn wants(&self, len: usize) -> bool {
            len == self.from.len()
        }
        fn find(&self, stock: &[u8], writable: bool, _: &dyn Site) -> Found<'_> {
            match (stock == self.from, writable) {
                (false, _) => Found::No,
                (true, false) => Found::Refused,
                (true, true) => Found::Write(&self.to[..]),
            }
        }
    }
    struct Sizes(AtomicUsize);
    impl See for Sizes {
        fn saw(&self, bytes: &[u8], _: usize) {
            self.0.fetch_add(bytes.len(), Ordering::SeqCst);
        }
    }

    /// Stands for title+6DC20: the first byte of the memory (or, with none, of the source it
    /// would copy), plus the third and fourth argument, which the hook must bring through.
    extern "system" fn make(buffer: usize, init: usize, third: usize, fourth: usize) -> usize {
        assert_eq!(buffer % 8, 0);
        // SAFETY: the test's own `init`, or the hook's for a grown block.
        let memory = unsafe { *((init + 0x10) as *const *const u8) };
        // SAFETY: as above.
        let memory = if memory.is_null() { unsafe { *(init as *const *const u8) } } else { memory };
        // SAFETY: the test's own block.
        usize::from(unsafe { *memory }) + third + fourth
    }

    type Make = extern "system" fn(usize, usize, usize, usize) -> usize;

    /// A page with the title's jump at its start and, behind it, the jump's
    /// target: `make` by its address.
    fn stand_in() -> (usize, usize) {
        // SAFETY: a page of the test's own.
        let at = unsafe { VirtualAlloc(std::ptr::null(), 4096, 0x3000, 0x40) } as usize;
        assert_ne!(at, 0);
        let to = at + 0x100;
        let f: Make = make;
        let (first, second) = (site(at, to), crate::crashfix::jump(f as usize));
        // SAFETY: inside that page.
        unsafe {
            std::ptr::copy_nonoverlapping(first.as_ptr(), at as *mut u8, first.len());
            std::ptr::copy_nonoverlapping(second.as_ptr(), to as *mut u8, second.len());
        }
        (at, to)
    }

    fn load(at: usize, block: &mut [u8], source: usize) -> usize {
        let b = Buffer { table: 0, count: (block.len() / 4) as u32, stride: 0xF004, bind: 0 };
        let init = [source, 0, block.as_mut_ptr() as usize];
        // SAFETY: the stand-in's code, or the hook over it.
        let f: Make = unsafe { std::mem::transmute(at) };
        f(&raw const b as usize, init.as_ptr() as usize, 1000, 2000)
    }

    #[test]
    fn the_jump_is_the_titles() {
        assert_eq!(site(SITE_AT, MAKE_AT)[..8], [0xE9, 0x2B, 0x87, 0x1A, 0xFB, 0xCC, 0xCC, 0xCC]);
        assert_eq!(stub(0x1122_3344_5566_7788, 0)[PAGE_IN_STUB..PAGE_IN_STUB + 8], 0x1122_3344_5566_7788u64.to_le_bytes());
    }

    /// One test for all of it: the hook's state is the process's.
    #[test]
    fn a_block_is_replaced_in_place_and_nothing_else() {
        let _one = super::SWITCH_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let (at, to) = stand_in();
        let stock = || vec![7u8; 64];
        assert_eq!(load(at, &mut stock(), 0), 3007);

        let page = hook(at, to).unwrap();
        PAGE.store(page, Ordering::Release);
        assert_eq!(load(at, &mut stock(), 0), 3007, "a hook with nothing to do passes on");
        assert_eq!(hook(at, to), Ok(page), "found again after a reload");

        set(Some(Arc::new(One { from: stock(), to: vec![9; 64] }))).unwrap();
        let before = counts();
        let mut block = stock();
        assert_eq!(load(at, &mut block, 0), 3009, "ours is there before the resource is made");
        assert_eq!(block, vec![9; 64]);
        // Other bytes, another length, a source of its own: as they are.
        for (mut other, source) in [(vec![8u8; 64], 0), (vec![7; 68], 0), (stock(), 0x1000)] {
            let was = other.clone();
            load(at, &mut other, source);
            assert_eq!(other, was);
        }
        let now = counts();
        assert_eq!((now.seen - before.seen, now.matched - before.matched, now.replaced - before.replaced), (4, 1, 1));

        // The same block again, as often as it loads: ours each time.
        for _ in 0..3 {
            let mut block = stock();
            load(at, &mut block, 0);
            assert_eq!(block, vec![9; 64]);
        }
        // One whose memory isn't there yet is not read.
        // SAFETY: address space of the test's own, kept but not given memory.
        let later = unsafe { VirtualAlloc(std::ptr::null(), 4096, 0x2000, 1) } as usize;
        let buffer = Buffer { table: 0, count: 16, stride: 4, bind: 0 };
        one(&raw const buffer as usize, [0, 0, later].as_ptr() as usize);
        assert_eq!(counts().absent, now.absent + 1);

        // Never one of another length.
        set(Some(Arc::new(One { from: stock(), to: vec![9; 68] }))).unwrap();
        let mut block = stock();
        load(at, &mut block, 0);
        assert_eq!((block, counts().refused - now.refused), (stock(), 1));

        // Shown to who watches, with and without a swap.
        let sizes = Arc::new(Sizes(AtomicUsize::new(0)));
        watch(Some(sizes.clone())).unwrap();
        load(at, &mut stock(), 0);
        set(None).unwrap();
        load(at, &mut [1; 12], 0);
        watch(None).unwrap();
        load(at, &mut [1; 12], 0);
        assert_eq!((sizes.0.load(Ordering::SeqCst), Arc::strong_count(&sizes)), (76, 1));

        // A grown part: both halves handed over whole, its counts in its table.
        struct Both(Grown, Grown);
        impl Find for Both {
            fn wants(&self, len: usize) -> bool {
                len == 64 || len == 32
            }
            fn find(&self, stock: &[u8], _: bool, at: &dyn Site) -> Found<'_> {
                match stock[0] {
                    7 if at.corners(4).is_some() => Found::Grow(&self.0),
                    5 if at.triangles().is_some() => Found::Grow(&self.1),
                    _ => Found::No,
                }
            }
        }
        let mut part = vec![0u8; 0x1000];
        let v = (part.as_mut_ptr() as usize + 0x800) & !7;
        let triangles = v - 0x150;
        let (table, planes) = (v + 0x1F0, v - 0x590);
        let buffer_at = |at: usize, len: usize| {
            // SAFETY: inside `part`.
            unsafe { (at as *mut Buffer).write(Buffer { table: 0, count: (len / 4) as u32, stride: 0xF004, bind: 0 }) }
        };
        let read = || read_table(table, planes);
        // The stock table, as each load of the part starts.
        let stock_table = || {
            // SAFETY: inside `part`.
            unsafe {
                ((table + 8) as *mut u16).write_unaligned(1);
                ((table + 10) as *mut u16).write_unaligned(2);
                ((table + 12) as *mut u32).write_unaligned(4 << 8);
                ((planes + 0x10) as *mut u32).write_unaligned(0x80 + 32);
                ((planes + 0x60) as *mut u32).write_unaligned(0x80 + 48);
                ((v - PART_LINK) as *mut usize).write_unaligned(v);
                ((v + TABLE_LINK.0) as *mut usize).write_unaligned(table + TABLE_LINK.1);
                ((v + PLANES_LINK) as *mut usize).write_unaligned(planes);
            }
        };
        stock_table();
        assert_eq!(read(), Some(Table::of([1, 2, 4])));
        assert_eq!(locate(v, 4).map(|x| x.2), Some(Table::of([1, 2, 4])));
        assert!(locate(v, 5).is_none(), "another corner count: not this part's table");
        // The same numbers, but the buffer links to a table at no measured place: not this part's.
        // SAFETY: inside `part`.
        unsafe { ((v + TABLE_LINK.0) as *mut usize).write_unaligned(v + 0x300) };
        assert!(locate(v, 4).is_none(), "a matching table the buffer doesn't link to stays stock");
        // Linked, but no part before the buffer holds it: not a part's buffer.
        stock_table();
        // SAFETY: inside `part`.
        unsafe { ((v - PART_LINK) as *mut usize).write_unaligned(v + 8) };
        assert!(locate(v, 4).is_none(), "a buffer no part links to stays stock");
        stock_table();
        let corners = Grown::new(vec![9; 128], Half::Corners { stock: 4 });
        let id = corners.id();
        set(Some(Arc::new(Both(
            corners,
            Grown::new(vec![8; 48], Half::Triangles { stock: [1, 2, 4], new: [2, 9, 30], corners: id, corner_len: 128 }),
        ))))
        .unwrap();
        let made = |buffer: usize, block: &mut [u8]| {
            let init = [0, 0, block.as_mut_ptr() as usize];
            // SAFETY: the hook over the stand-in.
            let f: Make = unsafe { std::mem::transmute(at) };
            f(buffer, init.as_ptr() as usize, 1000, 2000)
        };
        // SAFETY: the buffers inside `part`.
        let count = |b: usize| unsafe { ((b + 8) as *const u32).read_unaligned() };
        // Triangles first: no corners grown on this thread, so stock.
        buffer_at(v, 64);
        buffer_at(triangles, 32);
        assert_eq!(made(triangles, &mut [5; 32]), 3005);
        assert_eq!(read(), Some(Table::of([1, 2, 4])));
        // Corners: the title copies ours, the table keeps the stock counts.
        assert_eq!(made(v, &mut [7; 64]), 3009);
        assert_eq!((count(v), read()), (32, Some(Table::of([1, 2, 4]))));
        // On another thread the triangles don't belong to these corners: stock.
        std::thread::scope(|s| {
            s.spawn(|| assert_eq!(made(triangles, &mut [5; 32]), 3005));
        });
        // Planes the buffer doesn't name (yet): nothing of the table or planes changes.
        // SAFETY: inside `part`.
        unsafe { ((v + PLANES_LINK) as *mut usize).write_unaligned(0) };
        made(triangles, &mut [5; 32]);
        assert_eq!(read(), Some(Table::of([1, 2, 4])), "unproven planes: the part's table stays stock");
        // SAFETY: inside `part`.
        unsafe { ((v + PLANES_LINK) as *mut usize).write_unaligned(planes) };
        buffer_at(v, 64);
        assert_eq!(made(v, &mut [7; 64]), 3009);
        buffer_at(triangles, 32);
        // Then triangles: ours, and the part's counts go in.
        assert_eq!(made(triangles, &mut [5; 32]), 3008);
        assert_eq!((count(triangles), read()), (12, Some(Table::of([2, 9, 30]))));
        // Switched off between a pair's corners and its triangles: the pair finishes grown.
        stock_table();
        buffer_at(v, 64);
        assert_eq!(made(v, &mut [7; 64]), 3009);
        GROW_ON.store(false, Ordering::Relaxed);
        buffer_at(triangles, 32);
        assert_eq!(made(triangles, &mut [5; 32]), 3008, "an in-flight pair is never broken by the switch");
        assert_eq!((count(triangles), read()), (12, Some(Table::of([2, 9, 30]))));
        // Off: new pairs are stock, and the table as it is.
        stock_table();
        buffer_at(v, 64);
        assert_eq!(made(v, &mut [7; 64]), 3007);
        buffer_at(triangles, 32);
        assert_eq!(made(triangles, &mut [5; 32]), 3005);
        assert_eq!(read(), Some(Table::of([1, 2, 4])));
        GROW_ON.store(true, Ordering::Relaxed);
        assert!(counts().grown >= 2);
        drop(part);

        // Changed and stopped while four threads load: every block comes out
        // whole, stock or ours.
        let go = std::sync::atomic::AtomicBool::new(true);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    while go.load(Ordering::Relaxed) {
                        let mut block = stock();
                        let first = load(at, &mut block, 0);
                        assert!(block == stock() || block == vec![9; 64]);
                        assert_eq!(first, 3000 + usize::from(block[0]));
                    }
                });
            }
            for i in 0..200 {
                set((i % 2 == 0).then(|| Arc::new(One { from: stock(), to: vec![9; 64] }) as Arc<dyn Find>)).unwrap();
            }
            set(Some(Arc::new(One { from: stock(), to: vec![9; 64] }))).unwrap();
            assert!(stop());
            go.store(false, Ordering::Relaxed);
        });
        assert_eq!(load(at, &mut stock(), 0), 3007, "after the unload it only passes on");
        assert!(WORK.load(Ordering::Acquire).is_null());

        // Other code there: left alone.
        let (at, to) = stand_in();
        // SAFETY: the stand-in's page.
        unsafe { *((at + 9) as *mut u8) = 0x90 };
        assert!(hook(at, to).is_err());
        assert_eq!(load(at, &mut stock(), 0), 3007);
    }
}

#[cfg(test)]
mod bounded_join {
    use super::join_within;
    use std::time::{Duration, Instant};

    #[test]
    fn a_thread_stuck_in_one_call_does_not_hold_up_the_unload() {
        // Stands for a search inside one slow query: it can't see the stop flag until it returns.
        let h = std::thread::spawn(|| std::thread::sleep(Duration::from_secs(3)));
        let start = Instant::now();
        assert!(join_within(h, Duration::from_millis(100)).is_err());
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn a_thread_that_ends_in_time_is_joined() {
        let h = std::thread::spawn(|| std::thread::sleep(Duration::from_millis(20)));
        assert!(join_within(h, Duration::from_secs(2)).is_ok());
    }
}

/// Tests that switch growing off hold this: the switch is one for the process.
#[cfg(test)]
pub(super) static SWITCH_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod late_refusal {
    use super::{GROW_ON, Grown, Half, LAST, SWITCH_TEST, grow};

    #[test]
    fn texture_plane_starts_are_found_once_each_or_not_at_all() {
        let mut planes = vec![0u32; 64];
        let [a, b] = super::texture_starts(10);
        planes[5] = a;
        planes[9] = b;
        let at = planes.as_ptr() as usize;
        assert_eq!(super::texture_slots_by_value(at, 10), Some([at + 20, at + 36]));
        // Written only where pinned: elsewhere the part stays stock.
        assert!(super::pinned([20, 36], &[[20, 36]]) && !super::pinned([20, 36], &[[20, 40]]) && !super::pinned([20, 36], &[]));
        planes[30] = b;
        assert_eq!(super::texture_slots_by_value(planes.as_ptr() as usize, 10), None, "twice: not grown");
        planes[30] = 0;
        planes[5] = 0;
        assert_eq!(super::texture_slots_by_value(planes.as_ptr() as usize, 10), None, "missing: not grown");
    }
    use std::sync::atomic::Ordering;

    #[test]
    fn a_blank_for_our_corners_goes_in_with_growing_off() {
        let _one = SWITCH_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let corners = Grown::new(vec![0u8; 64], Half::Corners { stock: 4 });
        let blank = Grown::new(vec![3u8; 24], Half::Blank { corners: corners.id() });
        let mut buffer = [0u8; 0x20];
        GROW_ON.store(false, Ordering::Relaxed);
        // Corners of ours went in on this thread, then growing was switched off: the pair finishes.
        LAST.with(|c| c.set([corners.id(), 1, 2, 3]));
        let init = grow(buffer.as_mut_ptr() as usize, 4, &blank);
        assert_eq!(init, blank.init.as_ptr() as usize, "an in-flight pair is never stock faces over our corners");
        assert_eq!(LAST.with(std::cell::Cell::get), [0; 4]);
        // Another pair's blank, or none in flight: the switch holds.
        LAST.with(|c| c.set([corners.id() + 1, 1, 2, 3]));
        assert_eq!(grow(buffer.as_mut_ptr() as usize, 4, &blank), 0);
        LAST.with(|c| c.set([0; 4]));
        assert_eq!(grow(buffer.as_mut_ptr() as usize, 4, &blank), 0);
        GROW_ON.store(true, Ordering::Relaxed);
    }

    #[test]
    fn triangles_refused_over_our_corners_go_in_as_nothing() {
        // Our corners, as the title's buffer holds them after they went in: 4 corners of 16 bytes.
        let corners = Grown::new(vec![0u8; 64], Half::Corners { stock: 4 });
        let mut v = [0u8; 0x20];
        v[8..12].copy_from_slice(&4u32.to_le_bytes());
        v[12..14].copy_from_slice(&16u16.to_le_bytes());
        // A table that is neither the stock one nor ours: the grown triangles can't go in.
        let (table, planes) = (vec![0u8; 0x20], vec![0u8; 0x80]);
        let tri = Grown::new(vec![1u8; 48], Half::Triangles { stock: [1, 1, 4], new: [2, 2, 4], corners: corners.id(), corner_len: 64 })
            .with_blank(vec![2u8; 24]);
        let mut buffer = [0u8; 0x20];
        let set = |id: usize| LAST.with(|c| c.set([id, v.as_ptr() as usize, table.as_ptr() as usize, planes.as_ptr() as usize]));
        set(corners.id());
        let init = grow(buffer.as_mut_ptr() as usize, 4, &tri);
        let blank = tri.blank.as_ref().unwrap();
        assert_eq!(init, blank.1.as_ptr() as usize, "the blanked stock layout");
        assert_eq!(u32::from_le_bytes(buffer[8..12].try_into().unwrap()), 6, "its own count");
        assert_eq!(LAST.with(std::cell::Cell::get), [0; 4]);
        // Corners that weren't ours: the stock block, as before.
        set(corners.id() + 1);
        assert_eq!(grow(buffer.as_mut_ptr() as usize, 4, &tri), 0);
        LAST.with(|c| c.set([0; 4]));
    }
}
