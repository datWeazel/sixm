//! Own pictures in the game's picture store, for the phone's tiles.
//!
//! A picture is a PNG a resource sends (as base64 text: bundles carry text).
//! It is decoded here, then made a texture in one of the game's own picture
//! dictionaries, registered in the store under a 64-bit key the UI asks for
//! (a tile's icon field holds such a key). The way is the one VISE found for
//! this build (MIT, github.com/letilav0/VISE, `core/src/game_ui.cpp`,
//! "picture_insert"): its findings, ported, not its code.
//!
//! The game's functions are compared byte for byte before the first call; if
//! one differs, no picture is made. A picture stays in the store until the
//! game ends: a reload of the mod finds its key there and uses it again.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// The store (a static object) and its final vtable.
const STORE: usize = 0x0AB4_2E88;
const STORE_VTABLE: usize = 0x061C_F7C0;

const CREATE_TEXTURE: (usize, &[u8]) =
    (0x0034_BEB0, &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x68]);
const MAKE_DICTIONARY: (usize, &[u8]) = (0x01D5_A370, &[0x56, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x89, 0xCE, 0xE8]);
const ADD_TEXTURE: (usize, &[u8]) =
    (0x05C0_61F0, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x89, 0xCF, 0x89, 0x54, 0x24, 0x24]);
const REGISTER: (usize, &[u8]) = (
    0x01D5_A3E0,
    &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xCF, 0x48, 0x8B, 0x09],
);
const KEY_EXISTS: (usize, &[u8]) =
    (0x01D5_A310, &[0x44, 0x8B, 0x91, 0x98, 0x00, 0x00, 0x00, 0x49, 0x89, 0xD0, 0x48, 0x89, 0xD0, 0x31, 0xD2]);
const RELEASE_TEXTURE: (usize, &[u8]) =
    (0x04FB_0380, &[0x56, 0x48, 0x83, 0xEC, 0x20, 0x66, 0xB8, 0xFF, 0xFF, 0x66, 0xF0, 0x0F, 0xC1, 0x41, 0x46]);
const ALLOCATE: (usize, &[u8]) = (0x04F9_7130, &[0xBA, 0x10, 0x00, 0x00, 0x00, 0xE9]);

/// The largest side of a picture, and how many a session makes.
const MOST_SIDE: u32 = 512;
const MOST_PICTURES: usize = 16;

/// 0: not checked, 1: the game's functions are as expected, 2: they are not.
static READY: AtomicU8 = AtomicU8::new(0);

struct Picture {
    owner: String,
    name: String,
    key: u64,
    width: u32,
    height: u32,
    /// The pixels until the picture is in the store.
    pixels: Option<Vec<u8>>,
    /// What happened: None while queued.
    done: Option<Result<(), String>>,
}

static PICTURES: Mutex<Vec<Picture>> = Mutex::new(Vec::new());

fn with<R>(f: impl FnOnce(&mut Vec<Picture>) -> R) -> R {
    f(&mut PICTURES.lock().unwrap_or_else(|e| e.into_inner()))
}

/// The game's key for a picture's name (MurmurHash3 x64-128, its first half,
/// over the name lowered and with `\` as `/`).
pub fn key_for(name: &str) -> u64 {
    const C1: u64 = 0x87C3_7B91_1142_53D5;
    const C2: u64 = 0x4CF5_AD43_2745_937F;
    fn fmix(mut k: u64) -> u64 {
        k ^= k >> 33;
        k = k.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
        k ^= k >> 33;
        k = k.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
        k ^ (k >> 33)
    }
    let bytes: Vec<u8> = name
        .bytes()
        .map(|c| match c {
            b'A'..=b'Z' => c + 32,
            b'\\' => b'/',
            c => c,
        })
        .collect();
    let (mut h1, mut h2) = (0u64, 0u64);
    let blocks = bytes.len() / 16;
    for i in 0..blocks {
        let k1 = u64::from_le_bytes(bytes[i * 16..i * 16 + 8].try_into().unwrap_or_default());
        let k2 = u64::from_le_bytes(bytes[i * 16 + 8..i * 16 + 16].try_into().unwrap_or_default());
        h1 ^= k1.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
        h1 = h1.rotate_left(27).wrapping_add(h2).wrapping_mul(5).wrapping_add(0x52DC_E729);
        h2 ^= k2.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
        h2 = h2.rotate_left(31).wrapping_add(h1).wrapping_mul(5).wrapping_add(0x3849_5AB5);
    }
    let tail = &bytes[blocks * 16..];
    let (mut k1, mut k2) = (0u64, 0u64);
    for (i, &b) in tail.iter().enumerate() {
        if i < 8 {
            k1 |= u64::from(b) << (i * 8);
        } else {
            k2 |= u64::from(b) << ((i - 8) * 8);
        }
    }
    if tail.len() > 8 {
        h2 ^= k2.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
    }
    if !tail.is_empty() {
        h1 ^= k1.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
    }
    let len = bytes.len() as u64;
    h1 ^= len;
    h2 ^= len;
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    h1 = fmix(h1);
    h2 = fmix(h2);
    h1.wrapping_add(h2)
}

/// A PNG to RGBA8: (width, height, pixels).
pub fn decode_png(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut d = png::Decoder::new(std::io::Cursor::new(bytes));
    d.set_transformations(png::Transformations::normalize_to_color8());
    let mut r = d.read_info().map_err(|e| format!("not a PNG: {e}"))?;
    let (w, h) = (r.info().width, r.info().height);
    if w == 0 || h == 0 || w > MOST_SIDE || h > MOST_SIDE {
        return Err(format!("{w}x{h}: each side 1 to {MOST_SIDE} pixels"));
    }
    let mut buf = vec![0u8; r.output_buffer_size().ok_or("too large")?];
    let info = r.next_frame(&mut buf).map_err(|e| format!("PNG: {e}"))?;
    let px = (w * h) as usize;
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf[..px * 4].to_vec(),
        png::ColorType::Rgb => buf[..px * 3].chunks(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => buf[..px * 2].chunks(2).flat_map(|c| [c[0], c[0], c[0], c[1]]).collect(),
        png::ColorType::Grayscale => buf[..px].iter().flat_map(|&g| [g, g, g, 255]).collect(),
        other => return Err(format!("PNG colours {other:?} not read")),
    };
    Ok((w, h, rgba))
}

/// `owner` asks for the picture `name` from a PNG: its key. It goes into the
/// game's store at the next tick; a tile can name the key right away.
pub fn load(owner: &str, name: &str, png_bytes: &[u8]) -> Result<u64, String> {
    if name.is_empty() || name.len() > 48 || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err("name: 1 to 48 letters, digits, - or _".into());
    }
    // One namespace per resource, so two cannot take each other's picture.
    let full = format!("sixm_{owner}_{name}");
    let key = key_for(&full);
    if let Some(had) = with(|p| p.iter().find(|p| p.key == key).map(|p| p.owner == owner)) {
        return if had { Ok(key) } else { Err("that name is another resource's".into()) };
    }
    let (width, height, pixels) = decode_png(png_bytes)?;
    with(|p| {
        if p.len() >= MOST_PICTURES {
            return Err(format!("at most {MOST_PICTURES} pictures"));
        }
        p.push(Picture { owner: owner.into(), name: full, key, width, height, pixels: Some(pixels), done: None });
        Ok(key)
    })
}

/// Whether the picture `key` is in the game's store now.
pub fn ready(key: u64) -> bool {
    with(|p| p.iter().any(|p| p.key == key && matches!(p.done, Some(Ok(())))))
}

fn checks(base: usize) -> Result<(), String> {
    for (what, (rva, bytes)) in [
        ("create texture", CREATE_TEXTURE),
        ("make dictionary", MAKE_DICTIONARY),
        ("add texture", ADD_TEXTURE),
        ("register", REGISTER),
        ("key exists", KEY_EXISTS),
        ("release texture", RELEASE_TEXTURE),
        ("allocate", ALLOCATE),
    ] {
        let mut now = vec![0u8; bytes.len()];
        if !crate::pool::copy(base + rva, &mut now) || now != bytes {
            return Err(format!("the game's {what} is not as expected"));
        }
    }
    let mut vt = [0u8; 8];
    if !crate::pool::copy(base + STORE, &mut vt) || usize::from_le_bytes(vt) != base + STORE_VTABLE {
        return Err("the picture store is not built yet".into());
    }
    Ok(())
}

/// Whether the game's picture store is built and as expected, so a picture
/// put now goes in (and isn't refused for being too early).
pub(crate) fn store_built() -> bool {
    crate::pool::title().is_some_and(|base| checks(base).is_ok())
}

/// The texture description the game reads (14 of its 16 bytes).
#[repr(C)]
struct Desc {
    width: u16,
    height: u16,
    mips: u16,
    unk6: u8,
    format: u8,
    unk8: u8,
    unk9: u8,
    unk10: u8,
    unk11: u8,
    flags12: u8,
    /// Bit 1 keeps the texture to a few formats (not RGBA8): always 0.
    flags13: u8,
    reserved: [u8; 2],
}

#[repr(C)]
struct Source {
    pixels: *const u8,
    size: u64,
    reserved: [u64; 3],
}

/// Puts one picture into the store, the UI lock held. Ok(false): its key was
/// there already (a picture from before a reload).
fn insert(base: usize, key: u64, hash: u32, width: u32, height: u32, pixels: &[u8]) -> Result<bool, String> {
    let store = base + STORE;
    // SAFETY: the title's functions (compared) with VISE's signatures, on the
    // script's thread with the UI lock held.
    unsafe {
        let key_exists: extern "system" fn(usize, u64) -> u8 = std::mem::transmute(base + KEY_EXISTS.0);
        if key_exists(store, key) & 1 != 0 {
            return Ok(false);
        }
        type Create = extern "system" fn(u64, *const Desc, u32, u32, *const Source, u32, u8, *mut u8, u64, usize) -> usize;
        let create: Create = std::mem::transmute(base + CREATE_TEXTURE.0);
        let allocate: extern "system" fn(u64) -> usize = std::mem::transmute(base + ALLOCATE.0);
        let make: extern "system" fn(usize) -> usize = std::mem::transmute(base + MAKE_DICTIONARY.0);
        let add: extern "system" fn(usize, u32, usize) -> u8 = std::mem::transmute(base + ADD_TEXTURE.0);
        let register: extern "system" fn(*mut usize, *mut u32, u64, usize) = std::mem::transmute(base + REGISTER.0);
        let release: extern "system" fn(usize) = std::mem::transmute(base + RELEASE_TEXTURE.0);

        let desc = Desc {
            width: width as u16,
            height: height as u16,
            mips: 1,
            unk6: 1,
            format: 0x1C, // DXGI_FORMAT_R8G8B8A8_UNORM
            unk8: 0xFF,
            unk9: 0,
            unk10: 1,
            unk11: 0,
            flags12: 0,
            flags13: 0,
            reserved: [0; 2],
        };
        let source = Source { pixels: pixels.as_ptr(), size: pixels.len() as u64, reserved: [0; 3] };
        let mut extra = [0u8; 0x30];
        let texture = create(0, &desc, 0, 2, &source, 8, 0, extra.as_mut_ptr(), 0, 0);
        if texture == 0 {
            return Err("the game made no texture".into());
        }
        let dictionary = allocate(0x40);
        if dictionary == 0 {
            release(texture);
            return Err("no memory for a picture dictionary".into());
        }
        make(dictionary);
        if add(dictionary, hash, texture) & 1 == 0 {
            // (the empty dictionary stays: a small leak, not a fault)
            release(texture);
            return Err("the dictionary took no texture".into());
        }
        let mut store_slot = store;
        let mut slot: u32 = 0x3F_FFFF;
        register(&mut store_slot, &mut slot, key, dictionary);
        if slot == 0x3F_FFFF {
            return Err("no place in the picture store".into());
        }
    }
    Ok(true)
}

/// A picture drawn here, not a resource's, into the store now: its key and its
/// texture's hash. For the map's icons, which need none of the detours below.
/// On the script's thread.
pub(crate) fn put(name: &str, width: u32, height: u32, pixels: &[u8]) -> Result<(u64, u32), String> {
    if width == 0 || height == 0 || width > MOST_SIDE || height > MOST_SIDE || pixels.len() != (width * height * 4) as usize {
        return Err("a picture's pixels and size do not agree".into());
    }
    let base = crate::pool::title().ok_or("no title")?;
    checks(base)?;
    let (key, hash) = (key_for(name), crate::game_text::joaat(name));
    match crate::game_home::ui_locked(|base| insert(base, key, hash, width, height, pixels)) {
        Some(made) => made.map(|_| (key, hash)),
        None => Err("the UI lock faulted".into()),
    }
}

/// Each frame: queued pictures into the store.
pub fn tick() {
    let Some(base) = crate::pool::title() else { return };
    let next = with(|p| {
        p.iter_mut()
            .find(|p| p.done.is_none())
            .map(|p| (p.key, p.name.clone(), p.width, p.height, p.pixels.take().unwrap_or_default()))
    });
    let Some((key, name, w, h, pixels)) = next else { return };
    let state = READY.load(Ordering::Acquire);
    let result = if state == 2 {
        Err("pictures are off: the game's functions are not as expected".to_string())
    } else {
        match checks(base) {
            Err(e) if e.contains("not built") => {
                // Too early: try again later.
                with(|p| {
                    if let Some(p) = p.iter_mut().find(|p| p.key == key) {
                        p.pixels = Some(pixels);
                    }
                });
                return;
            }
            Err(e) => {
                READY.store(2, Ordering::Release);
                Err(e)
            }
            Ok(()) => {
                READY.store(1, Ordering::Release);
                let hash = crate::game_text::joaat(&name);
                match crate::game_home::ui_locked(|base| insert(base, key, hash, w, h, &pixels)) {
                    Some(Ok(new)) => {
                        crate::game_home::note(format!(
                            "game picture: {name} {w}x{h} key {key:016x} {}",
                            if new { "is in the store" } else { "was in the store already" }
                        ));
                        show(key, hash, w, h);
                        hook(base).map_err(|e| format!("in the store, but the UI does not find it: {e}"))
                    }
                    Some(Err(e)) => Err(e),
                    None => Err("the UI lock faulted".into()),
                }
            }
        }
    };
    if let Err(e) = &result {
        crate::game_home::note(format!("game picture: {name} not made: {e}"));
    }
    with(|p| {
        if let Some(p) = p.iter_mut().find(|p| p.key == key) {
            p.done = Some(result);
        }
    });
}

// ---- the UI finds our pictures ------------------------------------------
//
// A picture in the store is not enough: the UI asks three functions about an
// image key (VISE's "picture asset override and image gates"): the asset
// lookup, whether the image is ready, and its natural size. Detoured, each
// answers for our keys (the lookup through the game's own store lookup, with
// the renderer and place it was given) and calls the title's code for every
// other key. They run on the UI's threads: they read only atomics.

const ASSET: crate::entry_hook::Entry = crate::entry_hook::Entry {
    what: "picture asset lookup",
    rva: 0x0403_7A10,
    bytes: &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x58, 0x48, 0x89, 0xCF, 0x4C, 0x89, 0xC1],
    moved: 9,
};
const READY_TEST: crate::entry_hook::Entry = crate::entry_hook::Entry {
    what: "picture ready test",
    rva: 0x013B_8A20,
    bytes: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x4C, 0x8B, 0x79, 0x08],
    moved: 15,
};
const SIZE: crate::entry_hook::Entry = crate::entry_hook::Entry {
    what: "picture size",
    rva: 0x015B_E960,
    bytes: &[0x56, 0x48, 0x83, 0xEC, 0x20, 0x48, 0xC7, 0x01, 0x00, 0x00, 0x00, 0x00, 0x48, 0x85, 0xD2],
    moved: 5,
};
/// The store's own lookup `(renderer, flags, key, texture hash, place)`, and
/// its call of the wrapper (both compared).
const STORE_LOOKUP: (usize, &[u8]) = (0x01A2_FED0, &[0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x60]);
const STORE_LOOKUP_WRAP: (usize, &[u8]) = (0x01A2_FFF8, &[0xE8, 0x23, 0x6F, 0x60, 0x02]);

/// Our pictures in the store, for the detours: key, texture hash, w << 16 | h.
static SHOWN: [(AtomicU64, AtomicU32, AtomicU32); MOST_PICTURES] =
    [const { (AtomicU64::new(0), AtomicU32::new(0), AtomicU32::new(0)) }; MOST_PICTURES];
static BASE: AtomicUsize = AtomicUsize::new(0);
static TRAMPOLINES: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
static HOOKED: AtomicBool = AtomicBool::new(false);
static UNDO: Mutex<Option<crate::entry_hook::Hooked>> = Mutex::new(None);

/// Pictures of the title that an open app of a resource shows as its own:
/// (app, the title's key, ours). Read on the UI's threads: atomics only.
static SWAPS: [(AtomicU32, AtomicU64, AtomicU64); MOST_PICTURES] =
    [const { (AtomicU32::new(0), AtomicU64::new(0), AtomicU64::new(0)) }; MOST_PICTURES];
/// Research: the keys the UI asked for (`gamephone asked`).
static ASKED: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];
static ASK_LOG: AtomicBool = AtomicBool::new(false);

/// The key to show for `key`: ours while the app that swapped it is open.
fn swapped(key: u64) -> u64 {
    if key == 0 {
        return key;
    }
    let open = crate::game_phone::open_app();
    if open == 0 {
        return key;
    }
    SWAPS
        .iter()
        .find(|s| s.1.load(Ordering::Acquire) == key && s.0.load(Ordering::Acquire) == open)
        .map_or(key, |s| s.2.load(Ordering::Acquire))
}

fn asked(key: u64) {
    if !ASK_LOG.load(Ordering::Relaxed) || key == 0 {
        return;
    }
    for slot in &ASKED {
        match slot.compare_exchange(0, key, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return,
            Err(k) if k == key => return,
            Err(_) => {}
        }
    }
}

fn shown(key: u64) -> Option<(u32, u32, u32)> {
    if key == 0 || !HOOKED.load(Ordering::Acquire) {
        return None;
    }
    SHOWN.iter().find(|s| s.0.load(Ordering::Acquire) == key).map(|s| {
        let wh = s.2.load(Ordering::Acquire);
        (s.1.load(Ordering::Acquire), wh >> 16, wh & 0xFFFF)
    })
}

fn show(key: u64, hash: u32, w: u32, h: u32) {
    if SHOWN.iter().any(|s| s.0.load(Ordering::Acquire) == key) {
        return;
    }
    if let Some(s) = SHOWN.iter().find(|s| s.0.load(Ordering::Acquire) == 0) {
        s.1.store(hash, Ordering::Release);
        s.2.store(w << 16 | h, Ordering::Release);
        s.0.store(key, Ordering::Release);
    }
}

extern "system" fn asset(context: usize, data: usize, key: u64, place: usize) -> usize {
    asked(key);
    let asked_for = key;
    let key = swapped(key);
    if let Some((hash, _, _)) = shown(key)
        && context >= 0x10000
        && data >= 0x10000
        && place >= 0x10000
    {
        // SAFETY: the UI's own arguments: its context (the renderer at
        // +0x18), its data (flags at +0x10) and the place (four floats).
        let (renderer, flags, rect) = unsafe {
            (
                ((context + 0x18) as *const usize).read_unaligned(),
                ((data + 0x10) as *const u32).read_unaligned(),
                (place as *const [f32; 4]).read_unaligned(),
            )
        };
        if renderer != 0 {
            #[repr(C, align(16))]
            struct Rect([f32; 4]);
            let rect = Rect(rect);
            // SAFETY: the store's lookup (compared), VISE's signature.
            let lookup: extern "system" fn(usize, u32, u64, u32, *const f32) -> usize =
                unsafe { std::mem::transmute(BASE.load(Ordering::Acquire) + STORE_LOOKUP.0) };
            let got = lookup(renderer, flags, key, hash, rect.0.as_ptr());
            if got != 0 {
                return got;
            }
        }
    }
    // SAFETY: the trampoline runs the title's lookup.
    let original: extern "system" fn(usize, usize, u64, usize) -> usize =
        unsafe { std::mem::transmute(TRAMPOLINES[0].load(Ordering::Acquire)) };
    original(context, data, asked_for, place)
}

extern "system" fn ready_test(reference: usize) -> u8 {
    if reference >= 0x10000 {
        // SAFETY: the UI's image reference; its key sits at +8.
        let key = unsafe { ((reference + 8) as *const u64).read_unaligned() };
        let key = swapped(key);
        if shown(key).is_some() {
            return 1;
        }
    }
    // SAFETY: the trampoline runs the title's test.
    let original: extern "system" fn(usize) -> u8 = unsafe { std::mem::transmute(TRAMPOLINES[1].load(Ordering::Acquire)) };
    original(reference)
}

extern "system" fn size(out: *mut f32, key: u64) {
    if !out.is_null()
        && let Some((_, w, h)) = shown(swapped(key))
    {
        // SAFETY: the UI's two floats for the size.
        unsafe {
            out.write_unaligned(w as f32);
            out.add(1).write_unaligned(h as f32);
        }
        return;
    }
    // SAFETY: the trampoline runs the title's size.
    let original: extern "system" fn(*mut f32, u64) = unsafe { std::mem::transmute(TRAMPOLINES[2].load(Ordering::Acquire)) };
    original(out, key)
}

/// The three detours, once (after the first picture is in the store).
fn hook(base: usize) -> Result<(), String> {
    if HOOKED.load(Ordering::Acquire) {
        return Ok(());
    }
    for (what, (rva, bytes)) in [("store lookup", STORE_LOOKUP), ("store lookup's wrap", STORE_LOOKUP_WRAP)] {
        let mut now = vec![0u8; bytes.len()];
        if !crate::pool::copy(base + rva, &mut now) || now != bytes {
            return Err(format!("the {what} is not as expected"));
        }
    }
    BASE.store(base, Ordering::Release);
    let ready = crate::entry_hook::prepare(
        base,
        &[(&ASSET, asset as *const () as usize), (&READY_TEST, ready_test as *const () as usize), (&SIZE, size as *const () as usize)],
    )?;
    for (slot, t) in TRAMPOLINES.iter().zip(&ready.trampolines) {
        slot.store(*t, Ordering::Release);
    }
    let hooked = crate::entry_hook::commit(ready)?;
    *UNDO.lock().unwrap_or_else(|e| e.into_inner()) = Some(hooked);
    HOOKED.store(true, Ordering::Release);
    crate::game_home::note("game picture: the UI finds our pictures (asset lookup, ready test, size)".into());
    Ok(())
}

/// Before the mod unloads: the UI's functions as they were.
pub fn unhook() {
    if !HOOKED.swap(false, Ordering::AcqRel) {
        return;
    }
    if let Some(h) = UNDO.lock().unwrap_or_else(|e| e.into_inner()).take() {
        crate::entry_hook::restore(&h);
    }
}

/// `mod sixm gamephone pictures`.
pub fn status() -> String {
    with(|p| {
        let list: Vec<String> = p
            .iter()
            .map(|p| {
                format!(
                    "{} {}x{} {:016x} {}",
                    p.name,
                    p.width,
                    p.height,
                    p.key,
                    match &p.done {
                        None => "queued".into(),
                        Some(Ok(())) => "in the store".into(),
                        Some(Err(e)) => format!("failed: {e}"),
                    }
                )
            })
            .collect();
        format!("game pictures: {} | {}", list.len(), list.join(" | "))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_murmur3_lowered() {
        // The same key for the same name in any case and with either slash.
        assert_eq!(key_for("Sixm_Taxi\\Icon"), key_for("sixm_taxi/icon"));
        assert_ne!(key_for("a"), key_for("b"));
        // A name over 16 bytes runs the block loop.
        assert_ne!(key_for("sixm_rp-taxi-phone_icon"), key_for("sixm_rp-taxi-phone_icoN2"));
        // MurmurHash3 x64-128 of "" with seed 0 is 0 (both halves).
        assert_eq!(key_for(""), 0);
    }

    #[test]
    fn a_png_decodes_to_rgba() {
        // 1x1 RGBA red, made by the png crate itself.
        let mut out = Vec::new();
        {
            let mut e = png::Encoder::new(&mut out, 1, 1);
            e.set_color(png::ColorType::Rgba);
            e.set_depth(png::BitDepth::Eight);
            let mut w = e.write_header().unwrap();
            w.write_image_data(&[255, 0, 0, 128]).unwrap();
        }
        assert_eq!(decode_png(&out).unwrap(), (1, 1, vec![255, 0, 0, 128]));
        assert!(decode_png(b"nope").is_err());
    }

    #[test]
    fn pictures_are_kept_per_resource() {
        let mut out = Vec::new();
        {
            let mut e = png::Encoder::new(&mut out, 2, 2);
            e.set_color(png::ColorType::Rgb);
            e.set_depth(png::BitDepth::Eight);
            let mut w = e.write_header().unwrap();
            w.write_image_data(&[0; 12]).unwrap();
        }
        let k = load("t-pic", "icon", &out).unwrap();
        assert_eq!(load("t-pic", "icon", &out), Ok(k));
        assert!(load("t-pic", "bad name", &out).is_err());
        assert!(!ready(k));
    }
}

/// App `app` shows our picture `to` in place of the title's `from` while it is
/// open (`to` 0: the title's again).
pub fn swap(app: u32, from: u64, to: u64) -> Result<(), String> {
    if from == 0 || app == 0 {
        return Err("a picture key and an app".into());
    }
    if let Some(s) = SWAPS.iter().find(|s| s.0.load(Ordering::Acquire) == app && s.1.load(Ordering::Acquire) == from) {
        if to == 0 {
            s.0.store(0, Ordering::Release);
            s.1.store(0, Ordering::Release);
        }
        s.2.store(to, Ordering::Release);
        return Ok(());
    }
    if to == 0 {
        return Ok(());
    }
    let s = SWAPS.iter().find(|s| s.0.load(Ordering::Acquire) == 0).ok_or(format!("at most {MOST_PICTURES} pictures swapped"))?;
    s.2.store(to, Ordering::Release);
    s.1.store(from, Ordering::Release);
    s.0.store(app, Ordering::Release);
    Ok(())
}

/// App `app` is gone: the title's pictures again.
pub fn unswap(app: u32) {
    for s in SWAPS.iter().filter(|s| s.0.load(Ordering::Acquire) == app) {
        s.0.store(0, Ordering::Release);
        s.1.store(0, Ordering::Release);
        s.2.store(0, Ordering::Release);
    }
}

/// `mod sixm gamephone asked on|off|list`: the picture keys the UI asked for.
pub fn asked_command(what: &str) -> Result<String, String> {
    match what {
        "on" => {
            for s in &ASKED {
                s.store(0, Ordering::Release);
            }
            ASK_LOG.store(true, Ordering::Release);
            Ok("game picture: keys the UI asks for are kept (asked list)".into())
        }
        "off" => {
            ASK_LOG.store(false, Ordering::Release);
            Ok("game picture: keys no longer kept".into())
        }
        "list" => {
            let keys: Vec<String> = ASKED.iter().map(|s| s.load(Ordering::Acquire)).filter(|&k| k != 0).map(|k| format!("{k:016x}")).collect();
            Ok(format!("game picture: {} keys asked: {}", keys.len(), keys.join(" ")))
        }
        _ => Err("asked: on, off or list".into()),
    }
}

/// Where one picture of a store dictionary is: the dictionary, where its
/// pointer to the texture is, and what that holds now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub dictionary: usize,
    pub at: usize,
}

/// Keeps a texture of ours (`format`, `data`) at picture `hash` of the
/// store's dictionary `name` (one pointer, nothing grown): if `ours` is
/// there already, nothing is done (Ok(None)); else a new texture is made
/// and put in, and Ok(Some((where, the texture it took the place of, the
/// new one))). The texture taken out is kept, not freed, to put back.
pub fn keep_ours(name: &str, hash: u32, ours: usize, width: u32, height: u32, format: u8, unk8: u8, data: &[u8]) -> Result<Option<(Place, usize, usize)>, String> {
    let base = crate::pool::title().ok_or("no title")?;
    checks(base)?;
    let key = key_for(name);
    crate::game_home::ui_locked(|base| -> Result<Option<(Place, usize, usize)>, String> {
        let place = place_in(base, key, name, hash)?;
        // SAFETY: `at` is the dictionary's own pointer to the picture, in
        // writable memory (`place_in`), read and written whole; the title's
        // texture maker (compared by `checks`) with the UI lock held.
        unsafe {
            let now = (*(place.at as *const AtomicUsize)).load(Ordering::Acquire);
            if ours != 0 && now == ours {
                return Ok(None);
            }
            let texture = make_texture_as(base, width, height, format, unk8, data)?;
            let old = (*(place.at as *const AtomicUsize)).swap(texture, Ordering::AcqRel);
            Ok(Some((place, old, texture)))
        }
    })
    .ok_or("the UI lock faulted")?
}

/// What putting the game's own texture back came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restore {
    /// The game's texture is back and ours is released.
    Done,
    /// Ours is positively no longer in the game's dictionary (the game loaded
    /// the dictionary again, or something else replaced our texture), so there
    /// is nothing to put back. Ours is not released: the game may have freed it.
    Retired,
    /// Not known yet (the game could not be read, or the swap was refused):
    /// keep the slot and the game's texture, and try again.
    Retry(&'static str),
}

/// What to do about `ours` in the dictionary as it is now. `current` is the
/// dictionary the store holds now (None: the store could not be read),
/// `expected` the one we put our texture in, and `list` its pictures now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    /// Swap the texture at this index of the current table.
    Swap(usize),
    Retired,
    Retry(&'static str),
}

/// Decides from the dictionary as it is now, never from a saved address: a
/// dictionary pointer that matches says nothing about its table.
pub fn restore_plan(current: Option<usize>, expected: usize, list: Option<&[(u32, usize)]>, hash: u32, ours: usize) -> Plan {
    let Some(current) = current else { return Plan::Retry("the store's dictionary can't be read") };
    if current != expected {
        return Plan::Retired;
    }
    let Some(list) = list else { return Plan::Retry("its pictures can't be read") };
    match list.iter().position(|(h, t)| *h == hash && *t == ours) {
        Some(index) => Plan::Swap(index),
        None if list.iter().any(|(_, t)| *t == ours) => Plan::Retry("our picture is at another place"),
        None => Plan::Retired,
    }
}

/// Puts `old` back where our texture `ours` is in the store's dictionary
/// `name` (picture `hash`). The dictionary and the slot are resolved again
/// with the UI lock held; the saved address is not trusted.
pub fn put_back(name: &str, hash: u32, place: Place, ours: usize, old: usize) -> Restore {
    let Some(base) = crate::pool::title() else { return Restore::Retry("no title") };
    if checks(base).is_err() {
        return Restore::Retry("the title is not the one checked");
    }
    let key = key_for(name);
    crate::game_home::ui_locked(|base| {
        let mut b = [0u8; 8];
        let current = slot_of(base + STORE, key)
            .and_then(|slot| crate::pool::copy(slot, &mut b).then(|| usize::from_le_bytes(b)))
            .filter(|d| *d != 0);
        let list = current.and_then(entries_of);
        match restore_plan(current, place.dictionary, list.as_deref(), hash, ours) {
            Plan::Retired => Restore::Retired,
            Plan::Retry(why) => Restore::Retry(why),
            Plan::Swap(index) => {
                let Some(dictionary) = current else { return Restore::Retry("no dictionary") };
                let Some(textures) = crate::pool::copy(dictionary + 0x30, &mut b).then(|| usize::from_le_bytes(b)) else {
                    return Restore::Retry("no textures");
                };
                let at = textures + index * 8;
                if !writable(at) {
                    return Restore::Retry("its pictures are read-only memory");
                }
                // SAFETY: the pointer of picture `hash` in the dictionary the
                // store holds now, found again just above, swapped back only
                // while it still holds ours.
                unsafe {
                    if (*(at as *const AtomicUsize)).compare_exchange(ours, old, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                        let release: extern "system" fn(usize) = std::mem::transmute(base + RELEASE_TEXTURE.0);
                        release(ours);
                        Restore::Done
                    } else {
                        Restore::Retry("the swap was refused")
                    }
                }
            }
        }
    })
    .unwrap_or(Restore::Retry("the UI lock faulted"))
}

/// Where picture `hash` of the store's dictionary (`key`, called `name`)
/// is, in writable memory. With the UI lock held.
fn place_in(base: usize, key: u64, name: &str, hash: u32) -> Result<Place, String> {
    let slot = slot_of(base + STORE, key).ok_or(format!("the store has no {name} yet"))?;
    let mut b = [0u8; 8];
    let dictionary = crate::pool::copy(slot, &mut b).then(|| usize::from_le_bytes(b)).filter(|d| *d != 0).ok_or("an empty slot")?;
    let list = entries_of(dictionary).ok_or("its pictures can't be read")?;
    let index = list.iter().position(|(h, _)| *h == hash).ok_or(format!("{name} has no picture {hash:08X}"))?;
    let textures = crate::pool::copy(dictionary + 0x30, &mut b).then(|| usize::from_le_bytes(b)).ok_or("no textures")?;
    let at = textures + index * 8;
    if !writable(at) {
        return Err(format!("{name}'s pictures are read-only memory"));
    }
    Ok(Place { dictionary, at })
}


#[link(name = "kernel32")]
unsafe extern "system" {
    fn VirtualQuery(at: *const u8, info: *mut [usize; 6], size: usize) -> usize;
}

/// Whether the page at `at` may be written (read-write or write-copy).
fn writable(at: usize) -> bool {
    let mut info = [0usize; 6];
    // SAFETY: VirtualQuery fills our buffer and reads nothing at `at`.
    if unsafe { VirtualQuery(at as *const u8, &mut info, std::mem::size_of_val(&info)) } == 0 {
        return false;
    }
    let protect = (info[4] >> 32) as u32;
    (info[4] as u32) == 0x1000 && protect & 0x100 == 0 && matches!(protect & 0xFF, 0x04 | 0x08 | 0x40 | 0x80)
}


/// A texture of the game's in DXGI `format` (0x1C RGBA8, 0x62 BC7) from
/// `data` laid out in it, with the description's byte after the format
/// (0xFF for ours; the game's map icons have 5).
unsafe fn make_texture_as(base: usize, width: u32, height: u32, format: u8, unk8: u8, pixels: &[u8]) -> Result<usize, String> {
    type Create = extern "system" fn(u64, *const Desc, u32, u32, *const Source, u32, u8, *mut u8, u64, usize) -> usize;
    // SAFETY: the title's function (compared by `checks`).
    let create: Create = unsafe { std::mem::transmute(base + CREATE_TEXTURE.0) };
    let desc = Desc {
        width: width as u16,
        height: height as u16,
        mips: 1,
        unk6: 1,
        format,
        unk8,
        unk9: 0,
        unk10: 1,
        unk11: 0,
        flags12: 0,
        flags13: 0,
        reserved: [0; 2],
    };
    let source = Source { pixels: pixels.as_ptr(), size: pixels.len() as u64, reserved: [0; 3] };
    let mut extra = [0u8; 0x30];
    let texture = create(0, &desc, 0, 2, &source, 8, 0, extra.as_mut_ptr(), 0, 0);
    if texture == 0 { Err("the game made no texture".into()) } else { Ok(texture) }
}


/// The store's slot for `key`, read as KEY_EXISTS and the slot lookup do
/// (buckets at +0x90, their count at +0x98, entries of 16 bytes at +0x80:
/// key, slot, next; a slot's place at +0x38 + slot * (+0x40), live where
/// its bit at +0x60 is set): where the slot keeps its dictionary.
fn slot_of(store: usize, key: u64) -> Option<usize> {
    let rd = |at: usize| -> Option<u64> {
        let mut b = [0u8; 8];
        crate::pool::copy(at, &mut b).then(|| u64::from_le_bytes(b))
    };
    let rd32 = |at: usize| rd(at).map(|v| v as u32);
    let buckets = rd32(store + 0x98)? as u64;
    if buckets == 0 {
        return None;
    }
    let mut index = rd32(rd(store + 0x90)? as usize + (key % buckets) as usize * 4)?;
    let entries = rd(store + 0x80)? as usize;
    let mut guard = 0;
    while index != u32::MAX && guard < 4096 {
        let entry = entries + index as usize * 16;
        if rd(entry)? == key {
            let slot = rd32(entry + 8)? & 0x3F_FFFF;
            if slot == 0x3F_FFFF {
                return None;
            }
            let bits = rd(store + 0x60)? as usize;
            let byte = rd32(bits + (slot as usize >> 3))? as u8;
            if byte >> (slot & 7) & 1 == 0 {
                return None;
            }
            return Some(rd(store + 0x38)? as usize + slot as usize * rd32(store + 0x40)? as usize);
        }
        index = rd32(entry + 0xC)?;
        guard += 1;
    }
    None
}

/// A dictionary's pictures: (hash, texture), from its sorted hashes (+0x20,
/// count +0x28) and textures (+0x30, count +0x38).
fn entries_of(dictionary: usize) -> Option<Vec<(u32, usize)>> {
    let mut b = [0u8; 0x40];
    if !crate::pool::copy(dictionary, &mut b) {
        return None;
    }
    let word = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap_or_default()) as usize;
    let count = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]) as usize;
    let (hashes, n, textures, m) = (word(0x20), count(0x28), word(0x30), count(0x38));
    if n != m || n > 8192 {
        return None;
    }
    let mut hb = vec![0u8; n * 4];
    let mut tb = vec![0u8; n * 8];
    if n > 0 && (!crate::pool::copy(hashes, &mut hb) || !crate::pool::copy(textures, &mut tb)) {
        return None;
    }
    Some(
        (0..n)
            .map(|i| {
                (
                    u32::from_le_bytes(hb[i * 4..i * 4 + 4].try_into().unwrap_or_default()),
                    u64::from_le_bytes(tb[i * 8..i * 8 + 8].try_into().unwrap_or_default()) as usize,
                )
            })
            .collect(),
    )
}

#[cfg(test)]
mod restore_tests {
    use super::{restore_plan, Plan};

    const H: u32 = 0x21E7915E;

    #[test]
    fn restore_follows_the_dictionary_as_it_is_now() {
        let list = [(1, 100), (H, 222), (9, 300)];
        assert_eq!(restore_plan(Some(7), 7, Some(&list), H, 222), Plan::Swap(1));
        // The table moved inside the same dictionary: the index is found
        // again, not taken from a saved address.
        let moved = [(H, 222), (1, 100)];
        assert_eq!(restore_plan(Some(7), 7, Some(&moved), H, 222), Plan::Swap(0));
    }

    #[test]
    fn restore_waits_when_it_cannot_tell() {
        let list = [(H, 222)];
        assert!(matches!(restore_plan(None, 7, Some(&list), H, 222), Plan::Retry(_)), "store unreadable");
        assert!(matches!(restore_plan(Some(7), 7, None, H, 222), Plan::Retry(_)), "pictures unreadable");
        let elsewhere = [(5, 222), (H, 300)];
        assert!(
            matches!(restore_plan(Some(7), 7, Some(&elsewhere), H, 222), Plan::Retry(_)),
            "ours is still in the dictionary, not where it should be"
        );
    }

    #[test]
    fn restore_gives_up_only_when_ours_is_known_gone() {
        let list = [(H, 300), (1, 100)];
        assert_eq!(restore_plan(Some(8), 7, Some(&list), H, 222), Plan::Retired, "another dictionary");
        assert_eq!(restore_plan(Some(7), 7, Some(&list), H, 222), Plan::Retired, "ours is not in it");
    }
}
