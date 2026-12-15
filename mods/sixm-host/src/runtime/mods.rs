//! Mods: DLLs from the folder `LARP_MODS` names, given `larp_mod_api`'s
//! table and run on the title's game thread.
//!
//! Before the title starts: the image's natives are found by their stubs
//! (each native's handler begins `cmp dword [rcx+10h], 0`, and for a
//! negative argument count branches to a `mov r64, imm64` of its hash, so
//! that a walk of the exception table's functions gives hash -> handler),
//! the title's per-frame update of its script threads
//! (`larp_game::hooks::Script::update_all`) is detoured, and each mod is
//! loaded and its `larp_mod_main` called.
//!
//! Each frame, after the title's script threads ran, on that thread: the
//! control file's `mod` lines waiting are carried out, the mods' folder is
//! looked at now and then for rebuilt DLLs (hot reload), and the mods' tick
//! callbacks run. Natives they invoke run as the title's scripts' do: with
//! a script thread current (a run context in the title's TLS slot whose +8
//! is the thread: ours, with a live thread from the thread table, when the
//! title has none there), a call context of argument slots, result slots
//! and the count, and the handler called with it.
//!
//! A mod is loaded from a copy of its DLL (`%LOCALAPPDATA%\larp\cache\
//! mod-copies`), so that the file in the mods' folder can be rebuilt while
//! the title runs; a changed file is unloaded (its `on_unload` callbacks
//! first, its ticks, commands, panels and input hold dropped) and loaded
//! again. `LARP_MODS_WATCH=0` turns that off.
//!
//! What a mod shows goes through `larp_gpu::overlay`'s mod surfaces; its
//! input through `larp_hle::modinput`. Off unless `LARP_MODS` is set: no
//! detour, nothing loaded.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use larp_game::hooks::Script;
use larp_gpu::overlay::{self, Band, ModSurface, Panel, Row, Span, Tone};
use larp_mod_api::{Api, CommandFn, RawPad, RawRow, ScriptStartFn, TickFn, VERSION};

/// The image, its script runtime, and its natives by hash.
struct Runtime {
    base: usize,
    script: Script,
    natives: HashMap<u64, usize>,
    folder: PathBuf,
    build: String,
}

static RUNTIME: OnceLock<Runtime> = OnceLock::new();
/// `scr_thread_update_all` as it was.
static UPDATE_ALL: AtomicUsize = AtomicUsize::new(0);
static TICK_COUNT: AtomicU64 = AtomicU64::new(0);
static START: OnceLock<Instant> = OnceLock::new();

/// A loaded mod.
struct Loaded {
    id: u32,
    name: String,
    /// The DLL in the mods' folder, and its time of change when loaded.
    source: PathBuf,
    changed: Option<SystemTime>,
    /// The copy loaded, and its module.
    copy: PathBuf,
    module: usize,
    ticks: Vec<(TickFn, usize)>,
    unloads: Vec<(TickFn, usize)>,
    commands: Vec<(String, CommandFn, usize)>,
    script_filters: Vec<(ScriptStartFn, usize)>,
    /// Whether the mod asked for the bare content.
    bare: bool,
    capture: bool,
    /// Whether it wants typed text (`larp_gpu::typing`).
    text: bool,
    data_dir: CString,
}

struct Mods {
    loaded: Vec<Loaded>,
    next_id: u32,
    /// DLLs that failed to load, with their time of change then: not tried
    /// again until they change.
    failed: BTreeMap<PathBuf, Option<SystemTime>>,
}

static MODS: Mutex<Mods> = Mutex::new(Mods { loaded: Vec::new(), next_id: 1, failed: BTreeMap::new() });

fn mods() -> MutexGuard<'static, Mods> {
    MODS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The control file's `mod` lines waiting for the game thread: id, line.
static PENDING: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// The mods' surfaces as shown: the owner and the panel (to skip showing it
/// again unchanged).
static SURFACES: Mutex<[Option<(u32, Panel)>; 2]> = Mutex::new([None, None]);

/// Notices: text, until when, from which mod.
struct Notices {
    list: Vec<(String, Instant, String)>,
    shown: Option<Panel>,
}
static NOTICES: Mutex<Notices> = Mutex::new(Notices { list: Vec::new(), shown: None });

/// The input as read at the start of this tick.
static SEEN: Mutex<Option<larp_hle::modinput::Seen>> = Mutex::new(None);

thread_local! {
    /// Set while the mods' callbacks run on the game thread (natives may be
    /// invoked).
    static ON_GAME_THREAD: Cell<bool> = const { Cell::new(false) };
    /// The mod whose code runs now (its `larp_mod_main` or a callback).
    static CURRENT: Cell<u32> = const { Cell::new(0) };
    /// The answer to the command running, line by line.
    static REPLY: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
    /// Why the last native call on this thread was not made or faulted.
    static LAST_FAULT: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Natives that faulted in this run: not called again (`crate::guard`).
static FAULTED: Mutex<std::collections::BTreeSet<u64>> = Mutex::new(std::collections::BTreeSet::new());

/// Faults at these places in the title are a call that did nothing, not a
/// native to block: the call is refused, counted, and the native stays
/// callable, up to [`RECOVERABLE_MOST`] times a run.
///
/// - title+0x13B42CF, in the title's give-a-ped-a-task helper
///   (title+0x13B4260, from title+0x1A5F680, which most TASK_ natives go
///   through): it reads the ped back through the new task record's weak
///   reference (+28h), which is empty when the ped could not take the task
///   just then. Every lock of the title's is released before it, so the
///   only cost is a task record left out of its pool. Seen with sixm's
///   puppets re-tasked with TASK_GO_STRAIGHT_TO_COORD, every few minutes,
///   and with about 1 in 12 of their TASK_MELEE swings. The lock its
///   handler takes is the native lock, which the guard puts back. The count
///   is across all natives, and past it the next fault blocks its native, so
///   it is high enough for hours of puppets: a cap against a fault in a
///   loop, not against these.
const RECOVERABLE: &[usize] = &[0x13B_42CF];
const RECOVERABLE_MOST: u32 = 2000;
/// Of those, the first this many are logged, then one in [`RECOVERED_LOG_EVERY`].
const RECOVERED_LOG_FIRST: u32 = 20;
const RECOVERED_LOG_EVERY: u32 = 100;
static RECOVERED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A native's name for messages: the database's, or its hash.
/// The native whose handler is at `handler`, for the script trace.
pub(crate) fn native_of_handler(handler: usize) -> Option<u64> {
    static BY_HANDLER: OnceLock<HashMap<usize, u64>> = OnceLock::new();
    let runtime = RUNTIME.get()?;
    BY_HANDLER.get_or_init(|| runtime.natives.iter().map(|(&h, &a)| (a, h)).collect()).get(&handler).copied()
}

pub(crate) fn native_name_pub(hash: u64) -> String {
    native_name(hash)
}

fn native_name(hash: u64) -> String {
    larp_mod_api::natives::name_of(hash).map_or_else(|| format!("{hash:016X}"), str::to_owned)
}

/// How often, in ticks, the mods' folder is looked at for changes.
const WATCH_EVERY: u64 = 30;
/// A DLL is loaded once it has not changed for this long (the linker may
/// still be writing it).
const SETTLED: Duration = Duration::from_millis(750);
static NEXT_COPY: AtomicU32 = AtomicU32::new(0);

static API: Api = Api {
    size: std::mem::size_of::<Api>() as u32,
    version: VERSION,
    log: api_log,
    on_tick: api_on_tick,
    invoke: api_invoke,
    key_pressed: api_key_pressed,
    key_down: api_key_down,
    native_exists: api_native_exists,
    tick_count: api_tick_count,
    on_command: api_on_command,
    reply: api_reply,
    show_panel: api_show_panel,
    hide_panel: api_hide_panel,
    notify: api_notify,
    capture_input: api_capture_input,
    pad: api_pad,
    pad_pressed: api_pad_pressed,
    data_dir: api_data_dir,
    on_unload: api_on_unload,
    seconds: api_seconds,
    on_script_start: api_on_script_start,
    bare_content: api_bare_content,
    want_text: api_want_text,
    typed: api_typed,
};

pub(crate) fn api() -> &'static Api { &API }

/// Whether any loaded mod asked for the bare content (world.rs reads it in
/// the content lookup, so a lock-free flag).
static BARE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn bare_wanted() -> bool {
    BARE.load(Ordering::Relaxed)
}

fn refresh_bare() {
    let any = mods().loaded.iter().any(|l| l.bare);
    if BARE.swap(any, Ordering::Relaxed) != any {
        tracing::info!("mods: the bare content {}", if any { "asked for" } else { "no longer asked for" });
    }
}

extern "C" fn api_on_script_start(filter: ScriptStartFn, user: *mut c_void) {
    with_current("on_script_start", |l| l.script_filters.push((filter, user as usize)));
}

extern "C" fn api_bare_content(on: bool) {
    if with_current("bare_content", |l| l.bare = on).is_some() {
        refresh_bare();
    }
}

/// Whether the mods let the script `hash` start: every filter of every
/// loaded mod is asked (none hold the mods' lock while they run).
pub(crate) fn script_may_start(hash: u32) -> bool {
    let filters: Vec<(u32, ScriptStartFn, usize)> =
        mods().loaded.iter().flat_map(|l| l.script_filters.iter().map(move |(f, u)| (l.id, *f, *u))).collect();
    let mut allowed = true;
    for (id, f, user) in filters {
        match as_mod(id, || f(hash, user as *mut c_void)) {
            Ok(true) => {}
            Ok(false) => allowed = false,
            Err(_) => tracing::warn!("mods: a script-start filter of mod #{id} panicked"),
        }
    }
    allowed
}

/// Loads the mods from `LARP_MODS`, if set. Call before the title runs;
/// `exe` is the title's file, whose exception table lists its functions.
pub fn install(blake3_hex: &str, base: usize, exe: &Path) -> Result<(), String> {
    let Some(folder) = std::env::var_os("LARP_MODS").filter(|f| !f.is_empty()) else {
        return Err("LARP_MODS is not set".into());
    };
    let folder = PathBuf::from(folder);
    let Some(script) = larp_game::hooks::hooks(blake3_hex).and_then(|h| h.script) else {
        return Err(format!("this title's script runtime is not known (BLAKE3 {blake3_hex})"));
    };
    let natives = match find_natives(base, exe) {
        Ok(n) => n,
        Err(e) => {
            return Err(format!("the title's natives were not found: {e}"));
        }
    };
    tracing::info!(natives = natives.len(), "mods: natives found by their stubs");
    let f = script.update_all;
    // SAFETY: the table is for this exact image (its hash), mapped at `base`; the bytes are
    // compared by `detour` before it writes, and no title code runs yet.
    if let Err(e) = unsafe {
        larp_loader::detour(base + f.rva, f.entry, f.rip_relative, update_all as *const () as usize, &UPDATE_ALL)
    } {
        return Err(format!("the script update at title+{:#x} was not detoured: {e}", f.rva));
    }
    let build = blake3_hex.chars().take(12).collect();
    let _ = RUNTIME.set(Runtime { base, script, natives, folder: folder.clone(), build });
    let _ = START.set(Instant::now());
    larp_hle::control::set_mod_handler(control);
    // Copies left by earlier runs.
    if let Ok(entries) = std::fs::read_dir(copies_dir()) {
        for e in entries.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let files = dlls(&folder);
    for file in &files {
        load(file);
    }
    let m = mods();
    let ticks: usize = m.loaded.iter().map(|l| l.ticks.len()).sum();
    tracing::info!(folder = %folder.display(), loaded = m.loaded.len(), ticks, "mods: ready; ticks start with the title's scripts");
    let sixm = m.loaded.iter().find(|l| l.name.eq_ignore_ascii_case("sixm"));
    match sixm {
        Some(client) if !client.ticks.is_empty() => Ok(()),
        Some(_) => Err("SixM's entry point registered no script ticks; client initialization failed (see preceding log lines)".into()),
        None => Err(format!("SixM did not load from {}; see preceding log lines for the Windows loader/entry-point error", folder.display())),
    }
}

/// The subfolder of the client's folder for other native mods. No runner
/// scans it, so a mod there is loaded once, by us: under a runner that has no
/// native-mod loader of its own (such as VODKA) this is the only way one runs.
const MODS_SUBFOLDER: &str = "sixm-mods";

/// The SixM client, then the native mods in `sixm-mods`. Other DLLs in a
/// flat folder belong to Neo's own loader.
fn dlls(folder: &Path) -> Vec<PathBuf> {
    scan(folder).0
}

/// [`dlls`], and whether every folder and entry could be read: a failed read
/// is no proof that a mod's DLL is gone, so the watcher unloads nothing then.
fn scan(folder: &Path) -> (Vec<PathBuf>, bool) {
    let mut complete = true;
    let mut files: Vec<_> = match std::fs::read_dir(folder) {
        Ok(entries) => entries
            .filter_map(|e| e.map_err(|_| complete = false).ok())
            .map(|e| e.path())
            // Never reload this bridge or another native mod/plugin host that
            // Neo has already initialized from the shared flat folder.
            .filter(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("sixm.dll")))
            .collect(),
        Err(e) => {
            tracing::warn!("mods: folder {} not read: {e}", folder.display());
            complete = false;
            Vec::new()
        }
    };
    files.sort();
    let (sub, sub_complete) = subfolder_mods(&folder.join(MODS_SUBFOLDER));
    files.extend(sub);
    (files, complete && sub_complete)
}

/// The DLLs in `sixm-mods`, sorted, and whether the folder could be read
/// whole. A missing folder is the usual case: no mods, and complete. Another
/// `sixm.dll` or `sixm_host.dll` there is never loaded.
fn subfolder_mods(dir: &Path) -> (Vec<PathBuf>, bool) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Vec::new(), true),
        Err(e) => {
            tracing::warn!("mods: folder {} not read: {e}", dir.display());
            return (Vec::new(), false);
        }
    };
    let mut complete = true;
    let mut files: Vec<_> = entries
        .filter_map(|e| e.map_err(|_| complete = false).ok())
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll")))
        .filter(|p| {
            p.file_name().is_some_and(|n| !n.eq_ignore_ascii_case("sixm.dll") && !n.eq_ignore_ascii_case("sixm_host.dll"))
        })
        .collect();
    files.sort();
    (files, complete)
}

/// The loaded mods whose DLL is gone: none when the scan was incomplete.
fn gone_mods<'a>(loaded: impl Iterator<Item = (u32, &'a PathBuf)>, files: &[PathBuf], complete: bool) -> Vec<u32> {
    if !complete {
        return Vec::new();
    }
    loaded.filter(|(_, source)| !files.contains(source)).map(|(id, _)| id).collect()
}

#[cfg(test)]
mod loader_tests {
    #[test]
    fn flat_client_scan_does_not_reload_neos_other_mods() {
        let dir = std::env::temp_dir().join(format!("sixm-flat-scan-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("sixm_host.dll"), []).unwrap();
        std::fs::write(dir.join("sixm.dll"), []).unwrap();
        std::fs::write(dir.join("another_native_mod.dll"), []).unwrap();
        assert_eq!(super::dlls(&dir), vec![dir.join("sixm.dll")]);
        std::fs::remove_file(dir.join("sixm_host.dll")).unwrap();
        std::fs::remove_file(dir.join("sixm.dll")).unwrap();
        std::fs::remove_file(dir.join("another_native_mod.dll")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn native_mods_load_from_the_sixm_mods_subfolder_after_the_client() {
        let dir = std::env::temp_dir().join(format!("sixm-subfolder-scan-test-{}", std::process::id()));
        let sub = dir.join(super::MODS_SUBFOLDER);
        std::fs::create_dir_all(sub.join("nested.dll")).unwrap(); // a folder, not a mod
        std::fs::write(dir.join("sixm.dll"), []).unwrap();
        std::fs::write(dir.join("flat_mod.dll"), []).unwrap();
        for name in ["b_mod.dll", "A_MOD.DLL", "notes.txt", "sixm.dll", "SIXM_HOST.dll"] {
            std::fs::write(sub.join(name), []).unwrap();
        }
        assert_eq!(super::dlls(&dir), vec![dir.join("sixm.dll"), sub.join("A_MOD.DLL"), sub.join("b_mod.dll")]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_incomplete_scan_unloads_nothing() {
        let (a, b) = (std::path::PathBuf::from("x/sixm.dll"), std::path::PathBuf::from("x/sixm-mods/m.dll"));
        let loaded = [(1, &a), (2, &b)];
        // The subfolder could not be read: m.dll is not in the list, but stays.
        assert!(super::gone_mods(loaded.into_iter(), &[a.clone()], false).is_empty());
        // A complete scan without it: it is gone.
        assert_eq!(super::gone_mods(loaded.into_iter(), &[a.clone()], true), vec![2]);
    }

    #[test]
    fn a_missing_subfolder_is_a_complete_scan() {
        let dir = std::env::temp_dir().join(format!("sixm-missing-subfolder-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("sixm.dll"), []).unwrap();
        assert_eq!(super::scan(&dir), (vec![dir.join("sixm.dll")], true));
        // The client's folder itself missing is not complete.
        assert!(!super::scan(&dir.join("nowhere")).1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_sixm_mods_subfolder_changes_nothing() {
        let dir = std::env::temp_dir().join(format!("sixm-no-subfolder-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("sixm.dll"), []).unwrap();
        assert_eq!(super::dlls(&dir), vec![dir.join("sixm.dll")]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

fn larp_dir(sub: &str) -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("larp").join(sub)
}

fn copies_dir() -> PathBuf {
    larp_dir("cache").join("mod-copies")
}

fn changed_at(file: &Path) -> Option<SystemTime> {
    std::fs::metadata(file).and_then(|m| m.modified()).ok()
}

/// Loads `file` (from a copy) and runs its `larp_mod_main`. On the thread
/// that installs, or the game thread between ticks.
fn load(file: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    let changed = changed_at(file);
    let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "mod".into());
    let fail = |why: String| {
        tracing::warn!("mods: {} not loaded: {why}", file.display());
        mods().failed.insert(file.to_owned(), changed);
        false
    };
    let dir = copies_dir();
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return fail(format!("no folder for its copy ({e})"));
    }
    let copy = dir.join(format!("{stem}-{}-{}.dll", std::process::id(), NEXT_COPY.fetch_add(1, Ordering::Relaxed)));
    if let Err(e) = std::fs::copy(file, &copy) {
        return fail(format!("not copied ({e})"));
    }
    // Its symbols beside it, for stacks that pass through it.
    let _ = std::fs::copy(file.with_extension("pdb"), copy.with_extension("pdb"));
    let wide: Vec<u16> = copy.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: a NUL-ended path. The DLL's own initialisation runs here.
    let module = unsafe { LoadLibraryW(wide.as_ptr()) };
    if module.is_null() {
        return fail(format!("LoadLibrary failed ({})", std::io::Error::last_os_error()));
    }
    // SAFETY: a loaded module and a NUL-ended name.
    let Some(main) = (unsafe { GetProcAddress(module, c"larp_mod_main".as_ptr().cast()) }) else {
        // SAFETY: the module just loaded; nothing of it is used.
        unsafe { FreeLibrary(module) };
        return fail("no export larp_mod_main".into());
    };
    // SAFETY: the export's documented signature (`larp_mod_api`).
    let main: extern "C" fn(*const Api) = unsafe { std::mem::transmute(main) };
    let data_dir = larp_dir("mods-data").join(&stem);
    let _ = std::fs::create_dir_all(&data_dir);
    let id = {
        let mut m = mods();
        let id = m.next_id;
        m.next_id += 1;
        m.failed.remove(file);
        m.loaded.push(Loaded {
            id,
            name: stem.clone(),
            source: file.to_owned(),
            changed,
            copy,
            module: module as usize,
            ticks: Vec::new(),
            unloads: Vec::new(),
            commands: Vec::new(),
            script_filters: Vec::new(),
            bare: false,
            capture: false,
            text: false,
            data_dir: CString::new(data_dir.to_string_lossy().into_owned()).unwrap_or_default(),
        });
        id
    };
    let ran = as_mod(id, || main(&API));
    if ran.is_err() {
        tracing::warn!("mods: {stem}: larp_mod_main panicked");
    }
    let m = mods();
    if let Some(l) = m.loaded.iter().find(|l| l.id == id) {
        tracing::info!(
            "mods: loaded {} ({} ticks, {} commands{})",
            l.name,
            l.ticks.len(),
            l.commands.len(),
            if l.commands.is_empty() { String::new() } else { format!(": {}", l.commands.iter().map(|c| c.0.as_str()).collect::<Vec<_>>().join(", ")) }
        );
    }
    true
}

/// Unloads the mod `id`: its unload callbacks, then all it registered, and
/// its DLL. On the game thread between ticks (or with no title code of the
/// mod's running).
fn unload(id: u32) -> Option<String> {
    use windows_sys::Win32::Foundation::FreeLibrary;
    let unloads = mods().loaded.iter().find(|l| l.id == id).map(|l| l.unloads.clone())?;
    for (f, user) in unloads {
        let _ = as_mod(id, || f(user as *mut c_void));
    }
    let gone = {
        let mut m = mods();
        let at = m.loaded.iter().position(|l| l.id == id)?;
        m.loaded.remove(at)
    };
    if gone.text {
        larp_gpu::typing::set_wanted(false);
    }
    if gone.capture {
        larp_hle::modinput::set_capture(false);
    }
    if gone.bare {
        refresh_bare();
    }
    {
        let mut surfaces = SURFACES.lock().unwrap_or_else(|e| e.into_inner());
        for (i, s) in surfaces.iter_mut().enumerate() {
            if s.as_ref().is_some_and(|(owner, _)| *owner == id) {
                *s = None;
                overlay::hide_mod(surface(i as u32).unwrap_or(ModSurface::Menu));
            }
        }
    }
    // SAFETY: the module loaded for this mod; nothing of it is registered
    // any more, and none of its code runs (between ticks).
    unsafe { FreeLibrary(gone.module as _) };
    let _ = std::fs::remove_file(&gone.copy);
    let _ = std::fs::remove_file(gone.copy.with_extension("pdb"));
    tracing::info!("mods: unloaded {}", gone.name);
    Some(gone.name)
}

/// Runs `f` as the mod `id`'s code: what it registers is the mod's. A panic
/// stops here.
fn as_mod<R>(id: u32, f: impl FnOnce() -> R) -> std::thread::Result<R> {
    let before = CURRENT.with(|c| c.replace(id));
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    CURRENT.with(|c| c.set(before));
    r
}

/// Reloads the mods whose DLL changed, loads new ones and unloads those
/// whose DLL is gone. Returns what it did.
fn watch(folder: &Path) -> Vec<String> {
    let mut did = Vec::new();
    let (files, complete) = scan(folder);
    if !complete {
        tracing::warn!("mods: the scan of {} was incomplete; no mod is unloaded this time", folder.display());
    }
    let now = SystemTime::now();
    let settled = |t: Option<SystemTime>| t.and_then(|t| now.duration_since(t).ok()).is_some_and(|d| d >= SETTLED);
    let (changed, gone): (Vec<(u32, PathBuf)>, Vec<u32>) = {
        let m = mods();
        let changed = m
            .loaded
            .iter()
            .filter_map(|l| {
                let t = changed_at(&l.source);
                (t.is_some() && t != l.changed && settled(t)).then(|| (l.id, l.source.clone()))
            })
            .collect();
        let gone = gone_mods(m.loaded.iter().map(|l| (l.id, &l.source)), &files, complete);
        (changed, gone)
    };
    for id in gone {
        if let Some(name) = unload(id) {
            did.push(format!("unloaded {name} (its DLL is gone)"));
        }
    }
    for (id, file) in changed {
        if let Some(name) = unload(id) {
            let ok = load(&file);
            did.push(format!("reloaded {name}{}", if ok { "" } else { " (failed; see the log)" }));
            notice("larp", format!("mod {name} reloaded"), Duration::from_secs(3));
        }
    }
    let new: Vec<PathBuf> = {
        let m = mods();
        files
            .into_iter()
            .filter(|f| !m.loaded.iter().any(|l| &l.source == f))
            .filter(|f| {
                let t = changed_at(f);
                settled(t) && m.failed.get(f).is_none_or(|was| *was != t)
            })
            .collect()
    };
    for file in new {
        let ok = load(&file);
        did.push(format!("loaded {}{}", file.display(), if ok { "" } else { " (failed; see the log)" }));
    }
    did
}

/// hash -> handler, from the stubs of the functions the file's exception
/// table lists, read in the mapped image.
fn find_natives(base: usize, exe: &Path) -> Result<HashMap<u64, usize>, String> {
    let file = std::fs::read(exe).map_err(|e| e.to_string())?;
    let u16_at = |o: usize| file.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let u32_at = |o: usize| file.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    let bad = || "not a PE file it knows".to_owned();
    let pe = u32_at(0x3C).ok_or_else(bad)?;
    let sections = u16_at(pe + 6).ok_or_else(bad)?;
    let optional = u16_at(pe + 20).ok_or_else(bad)?;
    let (exceptions, size) = (u32_at(pe + 24 + 112 + 3 * 8).ok_or_else(bad)?, u32_at(pe + 24 + 112 + 3 * 8 + 4).ok_or_else(bad)?);
    // The table's place in the file.
    let table = (0..sections)
        .filter_map(|i| {
            let s = pe + 24 + optional + i * 40;
            let (va, vsize, raw) = (u32_at(s + 12)?, u32_at(s + 8)?, u32_at(s + 20)?);
            (exceptions >= va && exceptions < va + vsize).then_some(exceptions - va + raw)
        })
        .next()
        .ok_or("no exception table")?;
    let mut natives = HashMap::new();
    for i in 0..size / 12 {
        let (Some(begin), Some(end)) = (u32_at(table + i * 12), u32_at(table + i * 12 + 4)) else { break };
        if end <= begin {
            continue;
        }
        // SAFETY: the function's bytes in the mapped image (`end` is past its last).
        let code = unsafe { std::slice::from_raw_parts((base + begin) as *const u8, (end - begin).min(64)) };
        if let Some(hash) = stub_hash(code, base + begin) {
            natives.insert(hash, base + begin);
        }
    }
    if natives.is_empty() {
        return Err("no stub found".into());
    }
    Ok(natives)
}

/// The hash a native's stub loads for a negative argument count, if
/// `code` (at `at`) is one.
fn stub_hash(code: &[u8], at: usize) -> Option<u64> {
    let cmp = code.windows(4).position(|w| w == [0x83, 0x79, 0x10, 0x00])?;
    let after = cmp + 4;
    // The `js` within 16 bytes, and where it goes.
    let target = (after..(after + 16).min(code.len())).find_map(|i| match code.get(i..)? {
        [0x78, d, ..] => Some(at as i64 + i as i64 + 2 + i64::from(*d as i8)),
        [0x0F, 0x88, a, b, c, d, ..] => Some(at as i64 + i as i64 + 6 + i64::from(i32::from_le_bytes([*a, *b, *c, *d]))),
        _ => None,
    })? as usize;
    // SAFETY: up to 26 bytes at a branch target inside the image's code (the
    // stubs' targets are a few bytes on).
    let there = unsafe { std::slice::from_raw_parts(target as *const u8, 26) };
    (0..16).find_map(|i| match there.get(i..i + 10)? {
        [0x48, 0xB8..=0xBF, rest @ ..] => Some(u64::from_le_bytes(rest.try_into().ok()?)),
        _ => None,
    })
}

/// In place of `scr_thread_update_all(collection)`: the title's script
/// threads, then the mods' tick.
extern "system" fn update_all(collection: usize) {
    // SAFETY: the function as it was, with its argument.
    let original: extern "system" fn(usize) = unsafe { std::mem::transmute(UPDATE_ALL.load(Ordering::Acquire)) };
    original(collection);
    // Nothing of ours unwinds into the title's code.
    let _ = std::panic::catch_unwind(run_tick);
}

fn run_tick() {
    let tick = TICK_COUNT.fetch_add(1, Ordering::Relaxed) + 1;
    if tick == 1 {
        tracing::info!("mods: first tick: the title's scripts run, natives can be called");
    }
    *SEEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(larp_hle::modinput::take());
    ON_GAME_THREAD.with(|t| t.set(true));
    let pending: Vec<(String, String)> = std::mem::take(&mut *PENDING.lock().unwrap_or_else(|e| e.into_inner()));
    for (id, line) in pending {
        run_command(&id, &line);
    }
    if tick.is_multiple_of(WATCH_EVERY)
        && std::env::var("LARP_MODS_WATCH").map_or(true, |v| v != "0")
        && let Some(r) = RUNTIME.get()
    {
        for did in watch(&r.folder) {
            tracing::info!("mods: {did}");
        }
    }
    let ticks: Vec<(u32, TickFn, usize)> =
        mods().loaded.iter().flat_map(|l| l.ticks.iter().map(move |(f, u)| (l.id, *f, *u))).collect();
    for (id, f, user) in ticks {
        if as_mod(id, || f(user as *mut c_void)).is_err() {
            tracing::warn!("mods: a tick of mod #{id} panicked");
        }
    }
    ON_GAME_THREAD.with(|t| t.set(false));
    show_notices();
}

/// Adds a notice for `for_how_long`.
fn notice(from: &str, text: String, for_how_long: Duration) {
    let mut n = NOTICES.lock().unwrap_or_else(|e| e.into_inner());
    n.list.push((text, Instant::now() + for_how_long, from.to_owned()));
    // Five at most: the oldest go first.
    let over = n.list.len().saturating_sub(5);
    n.list.drain(..over);
}

/// The notices' panel, shown when it changed.
fn show_notices() {
    let mut n = NOTICES.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    n.list.retain(|(_, until, _)| *until > now);
    let panel = (!n.list.is_empty()).then(|| {
        let lines: Vec<String> = n.list.iter().map(|(text, _, _)| text.chars().take(70).collect()).collect();
        let columns = lines.iter().map(|l| l.chars().count()).max().unwrap_or(10).max(10) as u16;
        Panel {
            columns,
            rows: lines.into_iter().map(|text| Row { band: Band::Plain, spans: vec![Span { column: 0, text, tone: Tone::Text }] }).collect(),
        }
    });
    if panel != n.shown {
        match &panel {
            Some(p) => overlay::show_mod(ModSurface::Notice, p.clone()),
            None => overlay::hide_mod(ModSurface::Notice),
        }
        n.shown = panel;
    }
}

/// The control file's `mod` line `args` (`id` is the line's id): answered
/// now if it needs nothing of the game thread, else at the next tick.
fn control(id: &str, args: &str) {
    let verb = args.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
    match verb.as_str() {
        "" | "help" | "list" => run_command(id, args),
        _ => {
            PENDING.lock().unwrap_or_else(|e| e.into_inner()).push((id.to_owned(), args.to_owned()));
            if TICK_COUNT.load(Ordering::Relaxed) == 0 {
                tracing::info!(target: "larp::control", "control {id} | queued: the title's scripts have not run yet");
            }
        }
    }
}

const HELP: &[&str] = &[
    "mod list                       the mods loaded, their ticks and commands",
    "mod reload [name]              unloads and loads a mod again (all without a name)",
    "mod natives [dump]             how many natives the image has; dump writes every hash to a file",
    "mod call <hash|NAME> [args]    calls a native: args i:5 u:7 f:1.5 b:1 h:0x1234 g:<low>,<high> v:x,y,z s:text",
    "mod notify <text>              a notice at the bottom of the screen",
    "mod diag                       the script thread state native calls depend on",
    "mod scripts                    every script thread: id, state, program and what it names",
    "mod modes                      the title's game-mode table",
    "mod threads                    every running script by the title's own iterator: id and name hash",
    "mod end <id>...                asks script threads to exit (_REQUEST_THREAD_EXIT); ids from mod threads",
    "mod kill <id>...               ends script threads at once (TERMINATE_THREAD)",
    "mod fade in|out [ms]           fades the screen from or to black (the title's own fader; 500 ms)",
    "mod <command> [args]           a command a mod added (list shows them)",
];

/// Carries out a `mod` line and answers it in the log.
fn run_command(id: &str, line: &str) {
    let ok = |text: &str| tracing::info!(target: "larp::control", "control {id} ok: {text}");
    let error = |text: &str| tracing::info!(target: "larp::control", "control {id} error: {text}");
    let lines = |all: &[String]| {
        for l in all {
            tracing::info!(target: "larp::control", "control {id} | {l}");
        }
    };
    let (verb, rest) = line.trim().split_once(char::is_whitespace).unwrap_or((line.trim(), ""));
    let rest = rest.trim();
    match verb.to_ascii_lowercase().as_str() {
        "" | "help" => {
            lines(&HELP.iter().map(|s| s.to_string()).collect::<Vec<_>>());
            ok("mod commands");
        }
        "list" => {
            let m = mods();
            let all: Vec<String> = m
                .loaded
                .iter()
                .map(|l| {
                    format!(
                        "{}: {} ticks, commands [{}]{}",
                        l.name,
                        l.ticks.len(),
                        l.commands.iter().map(|c| c.0.as_str()).collect::<Vec<_>>().join(", "),
                        if l.capture { ", holding the input" } else { "" }
                    )
                })
                .collect();
            drop(m);
            lines(&all);
            ok(&format!("{} mods; tick {}", all.len(), TICK_COUNT.load(Ordering::Relaxed)));
        }
        "reload" => {
            let ids: Vec<(u32, PathBuf)> = mods()
                .loaded
                .iter()
                .filter(|l| rest.is_empty() || l.name.eq_ignore_ascii_case(rest))
                .map(|l| (l.id, l.source.clone()))
                .collect();
            if ids.is_empty() && !rest.is_empty() {
                return error(&format!("no mod `{rest}` loaded"));
            }
            let mut said = Vec::new();
            for (id, file) in ids {
                if let Some(name) = unload(id) {
                    said.push(format!("{name}: {}", if load(&file) { "reloaded" } else { "unloaded, and failed to load again" }));
                }
            }
            if rest.is_empty()
                && let Some(r) = RUNTIME.get()
            {
                said.extend(watch(&r.folder));
            }
            lines(&said);
            ok(&format!("{} done", said.len()));
        }
        "natives" => {
            let Some(r) = RUNTIME.get() else { return error("no runtime") };
            if rest.eq_ignore_ascii_case("dump") {
                let mut all: Vec<(u64, usize)> = r.natives.iter().map(|(h, a)| (*h, a - r.base)).collect();
                all.sort();
                let text: String = all
                    .iter()
                    .map(|(h, rva)| format!("{h:016X} {rva:#x} {}\n", larp_mod_api::natives::name_of(*h).unwrap_or("")))
                    .collect();
                let file = larp_dir("data").join(format!("natives-{}.txt", r.build));
                let _ = std::fs::create_dir_all(file.parent().unwrap_or(Path::new(".")));
                match std::fs::write(&file, text) {
                    Ok(()) => ok(&format!("{} natives (hash, handler's offset in the title) -> {}", all.len(), file.display())),
                    Err(e) => error(&format!("not written: {e}")),
                }
            } else {
                let named = larp_mod_api::natives::ALL;
                let missing: Vec<&str> = named.iter().filter(|(_, _, h)| !r.natives.contains_key(h)).map(|(_, n, _)| *n).collect();
                if !missing.is_empty() {
                    lines(&[format!("named but without a stub here: {}", missing.iter().take(40).copied().collect::<Vec<_>>().join(", "))]);
                }
                ok(&format!(
                    "{} natives have stubs in this image; {} of the {} named in larp_mod_api::natives are among them",
                    r.natives.len(),
                    named.len() - missing.len(),
                    named.len()
                ));
            }
        }
        "call" => match call_line(rest) {
            Ok(said) => {
                let (last, before) = said.split_last().map_or((String::new(), &[][..]), |(l, b)| (l.clone(), b));
                lines(before);
                ok(&last);
            }
            Err(e) => error(&e),
        },
        "diag" => {
            let said = diag();
            lines(&said);
            ok("what native calls depend on, above");
        }
        "scripts" => {
            let said = scripts();
            lines(&said);
            ok("the title's script threads, above");
        }
        "threads" => match threads() {
            Ok(all) => {
                let said: Vec<String> = all.iter().map(|(id, hash)| format!("thread {id} name {hash:08x}{}", script_name(*hash).map(|n| format!(" ({n})")).unwrap_or_default())).collect();
                lines(&said);
                ok(&format!("{} script threads, above", all.len()));
            }
            Err(e) => error(&e),
        },
        "fade" => {
            let mut w = rest.split_whitespace();
            let way = w.next().unwrap_or("in");
            let ms = w.next().and_then(|m| m.parse::<u32>().ok()).unwrap_or(500);
            match fade(way.eq_ignore_ascii_case("in"), ms) {
                Ok(()) => ok(&format!("fading {way} over {ms} ms")),
                Err(e) => error(&e),
            }
        }
        "end" | "kill" => {
            let how = if verb.eq_ignore_ascii_case("kill") { TERMINATE_THREAD } else { REQUEST_THREAD_EXIT };
            let mut ended = Vec::new();
            for w in rest.split_whitespace() {
                let Ok(id) = w.parse::<u32>() else { return error(&format!("`{w}` is no thread id")) };
                if let Err(e) = native(how, &[u64::from(id)]) {
                    return error(&format!("thread {id}: {e}"));
                }
                ended.push(id.to_string());
            }
            ok(&format!("ended [{}]", ended.join(", ")));
        }
        "remove" => {
            let mut w = rest.split_whitespace();
            let parse = |t: Option<&str>| t.and_then(|t| if let Some(h) = t.strip_prefix("0x") { u32::from_str_radix(h, 16).ok() } else { t.parse().ok() });
            let (Some(thread), Some(kind), Some(id)) = (parse(w.next()), parse(w.next()), parse(w.next())) else {
                return error("usage: mod remove <thread id> <type> <id> (hex with 0x)");
            };
            match pool_remove(thread, kind as u16, id) {
                Ok(said) => ok(&format!(
                    "thread {thread} type {kind} id {id:#x}: {}",
                    match said { 1 => "removed", 2 => "no such thread", 3 => "the thread has no pool", _ => "not removed (no such object?)" }
                )),
                Err(e) => error(&e),
            }
        }
        "block" | "unblock" => {
            let on = verb.eq_ignore_ascii_case("block");
            let mut said = Vec::new();
            for w in rest.split_whitespace() {
                let Ok(hash) = u64::from_str_radix(w.trim_start_matches("0x"), 16) else { return error(&format!("`{w}` is no native hash")) };
                match crate::scripttrace::set_blocked(hash, on) {
                    Ok(()) => said.push(format!("{hash:016X}")),
                    Err(e) => return error(&e),
                }
            }
            ok(&format!("{} [{}]; blocked now: {}", verb, said.join(", "), crate::scripttrace::blocked_list()))
        }
        "modes" => {
            let said = modes();
            lines(&said);
            ok("the title's game modes, above");
        }
        "notify" => {
            notice("larp", rest.to_owned(), Duration::from_secs(5));
            ok("shown for 5 s");
        }
        other => {
            let found = mods().loaded.iter().find_map(|l| {
                l.commands.iter().find(|(name, _, _)| name.eq_ignore_ascii_case(other)).map(|(_, f, u)| (l.id, *f, *u))
            });
            let Some((mod_id, f, user)) = found else {
                return error(&format!("no command `{other}` (mod help, mod list)"));
            };
            let args = CString::new(rest.replace('\0', "")).unwrap_or_default();
            REPLY.with(|r| *r.borrow_mut() = Some(Vec::new()));
            let ran = as_mod(mod_id, || f(args.as_ptr(), user as *mut c_void));
            let said = REPLY.with(|r| r.borrow_mut().take()).unwrap_or_default();
            if ran.is_err() {
                lines(&said);
                return error("the command panicked");
            }
            let (last, before) = said.split_last().map_or(("done".to_owned(), &[][..]), |(l, b)| (l.clone(), b));
            lines(before);
            ok(&last);
        }
    }
}

/// `mod call`: a native by hash or name, with typed arguments.
fn call_line(rest: &str) -> Result<Vec<String>, String> {
    let mut words = rest.split_whitespace();
    let target = words.next().ok_or("mod call <hash|NAME> [args]")?;
    let hash = match target.strip_prefix("0x").or_else(|| target.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(&hex.replace('_', ""), 16).map_err(|e| format!("hash: {e}"))?,
        None => match larp_mod_api::natives::by_name(target) {
            Some(h) => h,
            None => u64::from_str_radix(target, 16).map_err(|_| format!("`{target}` is not a hash or a native named in larp_mod_api::natives"))?,
        },
    };
    let mut args = larp_mod_api::Args::new();
    for w in words {
        let (kind, v) = w.split_once(':').ok_or_else(|| format!("`{w}`: give kind:value (i: u: f: b: h: g: v: s:)"))?;
        let num = |s: &str| -> Result<u64, String> {
            match s.strip_prefix("0x") {
                Some(h) => u64::from_str_radix(h, 16).map_err(|e| e.to_string()),
                None => s.parse::<i64>().map(|v| v as u64).map_err(|e| e.to_string()),
            }
        };
        args = match kind {
            "i" => args.int(v.parse::<i32>().map_err(|e| format!("{w}: {e}"))?),
            "u" | "h" => args.u64(num(v).map_err(|e| format!("{w}: {e}"))? & if kind == "h" { 0xFFFF_FFFF } else { u64::MAX }),
            "f" => args.float(v.parse::<f32>().map_err(|e| format!("{w}: {e}"))?),
            "b" => args.bool(matches!(v, "1" | "true" | "on")),
            "s" => args.str(v),
            "g" => {
                let (lo, hi) = v.split_once(',').unwrap_or((v, "0"));
                let lo = u64::from_str_radix(lo.trim_start_matches("0x"), 16).map_err(|e| format!("{w}: {e}"))?;
                let hi = u64::from_str_radix(hi.trim_start_matches("0x"), 16).map_err(|e| format!("{w}: {e}"))?;
                args.guid(larp_mod_api::Guid { low: lo, high: hi })
            }
            "v" => {
                let p: Vec<f32> = v.split(',').map(|x| x.parse::<f32>()).collect::<Result<_, _>>().map_err(|e| format!("{w}: {e}"))?;
                let [x, y, z] = p[..] else { return Err(format!("{w}: three numbers")) };
                args.vector(larp_mod_api::Vector3::new(x, y, z))
            }
            other => return Err(format!("`{other}:` is no kind (i: u: f: b: h: g: v: s:)")),
        };
    }
    let Some(runtime) = RUNTIME.get() else { return Err("no runtime".into()) };
    if !runtime.natives.contains_key(&hash) {
        return Err(format!("{hash:016X}: no stub for it in this image"));
    }
    let mut out = [0u64; 4];
    let slots = args.slots();
    LAST_FAULT.with(|f| f.borrow_mut().take());
    if !api_invoke(hash, slots.as_ptr(), slots.len() as u32, out.as_mut_ptr()) {
        return Err(LAST_FAULT
            .with(|f| f.borrow_mut().take())
            .unwrap_or_else(|| "not called: no script thread to run it for yet".into()));
    }
    let f = |s: u64| f32::from_bits(s as u32);
    Ok(vec![
        format!("slots {:016x} {:016x} {:016x} {:016x}", out[0], out[1], out[2], out[3]),
        format!("as int {}, float {}, bool {}", out[0] as u32 as i32, f(out[0]), out[0] as u8 != 0),
        format!(
            "{} ({hash:016X}) called with {} slots; as a vector ({}, {}, {}), as an entity {:016x}:{:016x}",
            larp_mod_api::natives::name_of(hash).unwrap_or("unnamed"),
            slots.len(),
            f(out[0]),
            f(out[0] >> 32),
            f(out[1]),
            out[1],
            out[0]
        ),
    ])
}

fn seen() -> larp_hle::modinput::Seen {
    SEEN.lock().unwrap_or_else(|e| e.into_inner()).unwrap_or_default()
}

fn key_bit(keys: &[u64; 4], vk: u32) -> bool {
    vk < 256 && keys[vk as usize / 64] & (1 << (vk % 64)) != 0
}

extern "C" fn api_key_pressed(vk: u32) -> bool {
    key_bit(&seen().pressed, vk)
}

extern "C" fn api_key_down(vk: u32) -> bool {
    key_bit(&seen().down, vk)
}

extern "C" fn api_pad(out: *mut RawPad) -> bool {
    let p = seen().pad;
    if !out.is_null() {
        // SAFETY: by the ABI, a writable RawPad.
        unsafe {
            out.write(RawPad {
                connected: u32::from(p.connected),
                buttons: p.buttons,
                left_trigger: p.left_trigger,
                right_trigger: p.right_trigger,
                left_x: p.left_x,
                left_y: p.left_y,
                right_x: p.right_x,
                right_y: p.right_y,
            })
        };
    }
    p.connected
}

extern "C" fn api_pad_pressed(buttons: u32) -> bool {
    seen().pad_pressed & buttons != 0
}

extern "C" fn api_tick_count() -> u64 {
    TICK_COUNT.load(Ordering::Relaxed)
}

extern "C" fn api_seconds() -> f64 {
    START.get().map_or(0.0, |s| s.elapsed().as_secs_f64())
}

extern "C" fn api_native_exists(hash: u64) -> bool {
    RUNTIME.get().is_some_and(|r| r.natives.contains_key(&hash))
}

/// A NUL-ended string from a mod, or "" for null.
fn text(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: by the ABI, a NUL-ended string.
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

extern "C" fn api_log(module: *const c_char, line: *const c_char) {
    tracing::info!(target: "mod", "[{}] {}", text(module), text(line));
}

/// Runs `f` on the mod whose code runs now; warns once per call site's
/// kind if none does.
fn with_current<R>(what: &str, f: impl FnOnce(&mut Loaded) -> R) -> Option<R> {
    let id = CURRENT.with(Cell::get);
    let mut m = mods();
    let found = m.loaded.iter_mut().find(|l| l.id == id).map(f);
    if found.is_none() {
        tracing::warn!("mods: {what} called outside a mod's larp_mod_main or callbacks; ignored");
    }
    found
}

extern "C" fn api_on_tick(tick: TickFn, user: *mut c_void) {
    with_current("on_tick", |l| l.ticks.push((tick, user as usize)));
}

extern "C" fn api_on_unload(unload: TickFn, user: *mut c_void) {
    with_current("on_unload", |l| l.unloads.push((unload, user as usize)));
}

extern "C" fn api_on_command(name: *const c_char, command: CommandFn, user: *mut c_void) {
    let name = text(name).trim().to_ascii_lowercase();
    if name.is_empty() || name.contains(char::is_whitespace) || ["help", "list", "reload", "natives", "call", "notify", "diag", "scripts", "modes", "threads", "end", "kill", "fade", "remove", "block", "unblock"].contains(&name.as_str()) {
        tracing::warn!("mods: command name `{name}` not taken (empty, spaced, or larp's own)");
        return;
    }
    with_current("on_command", |l| {
        l.commands.retain(|(n, _, _)| *n != name);
        l.commands.push((name, command, user as usize));
    });
}

extern "C" fn api_reply(line: *const c_char) {
    let line = text(line);
    REPLY.with(|r| match r.borrow_mut().as_mut() {
        Some(said) => said.push(line),
        None => tracing::info!(target: "mod", "reply outside a command: {line}"),
    });
}

extern "C" fn api_notify(line: *const c_char, ms: u32) {
    let from = mods().loaded.iter().find(|l| l.id == CURRENT.with(Cell::get)).map(|l| l.name.clone()).unwrap_or_default();
    notice(&from, text(line), Duration::from_millis(u64::from(ms.clamp(500, 60_000))));
}

extern "C" fn api_capture_input(on: bool) {
    let changed = with_current("capture_input", |l| std::mem::replace(&mut l.capture, on) != on);
    if changed == Some(true) {
        larp_hle::modinput::set_capture(on);
    }
}

extern "C" fn api_want_text(on: bool) {
    let changed = with_current("want_text", |l| std::mem::replace(&mut l.text, on) != on);
    if changed == Some(true) {
        larp_gpu::typing::set_wanted(on);
    }
}

extern "C" fn api_typed(out: *mut u32, max: u32) -> u32 {
    if out.is_null() || with_current("typed", |l| l.text) != Some(true) {
        return 0;
    }
    let typed = larp_gpu::typing::take();
    let n = typed.len().min(max as usize);
    // SAFETY: by the ABI, `max` writable u32s at `out`.
    unsafe {
        for (i, c) in typed[..n].iter().enumerate() {
            out.add(i).write(*c as u32);
        }
    }
    n as u32
}

extern "C" fn api_data_dir() -> *const c_char {
    with_current("data_dir", |l| l.data_dir.as_ptr()).unwrap_or(c"".as_ptr())
}

fn surface(n: u32) -> Option<ModSurface> {
    match n {
        0 => Some(ModSurface::Menu),
        1 => Some(ModSurface::Hud),
        _ => None,
    }
}

/// A mod's rows as the overlay's panel; `None` if malformed.
///
/// # Safety
/// `rows` points at `count` rows whose spans point at `span_count` spans
/// with NUL-ended texts (the ABI's contract).
unsafe fn panel_of(columns: u16, rows: *const RawRow, count: u32) -> Option<Panel> {
    if !(4..=120).contains(&columns) || count > 64 || (count > 0 && rows.is_null()) {
        return None;
    }
    let rows: &[RawRow] = if count == 0 { &[] } else { unsafe { std::slice::from_raw_parts(rows, count as usize) } };
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        if r.span_count > 16 || (r.span_count > 0 && r.spans.is_null()) {
            return None;
        }
        let spans: &[larp_mod_api::RawSpan] = if r.span_count == 0 { &[] } else { unsafe { std::slice::from_raw_parts(r.spans, r.span_count as usize) } };
        let spans = spans
            .iter()
            .map(|s| Span {
                column: s.column.min(columns),
                text: text(s.text).chars().take(200).collect(),
                tone: match s.tone {
                    0 => Tone::Text,
                    1 => Tone::Heading,
                    2 => Tone::Dim,
                    3 => Tone::Value,
                    4 => Tone::Now,
                    5 => Tone::Later,
                    6 => Tone::Fixed,
                    _ => Tone::Rgb(s.rgb),
                },
            })
            .collect();
        let band = match r.band {
            0 => Band::Plain,
            1 => Band::Title,
            2 => Band::Selected,
            3 => Band::Rule,
            4 => Band::Head,
            5 => Band::Meter { parts: vec![(r.value, r.rgb)], mark: None, thick: r.thick.clamp(1, 24) },
            _ => return None,
        };
        out.push(Row { band, spans });
    }
    Some(Panel { columns, rows: out })
}

extern "C" fn api_show_panel(surface_n: u32, columns: u16, rows: *const RawRow, count: u32) -> bool {
    let Some(place) = surface(surface_n) else { return false };
    // SAFETY: the ABI's contract on `rows`.
    let Some(panel) = (unsafe { panel_of(columns, rows, count) }) else {
        return false;
    };
    let owner = CURRENT.with(Cell::get);
    let mut surfaces = SURFACES.lock().unwrap_or_else(|e| e.into_inner());
    let slot = &mut surfaces[surface_n as usize];
    if slot.as_ref().is_some_and(|(o, p)| *o == owner && *p == panel) {
        return true;
    }
    *slot = Some((owner, panel.clone()));
    overlay::show_mod(place, panel);
    true
}

extern "C" fn api_hide_panel(surface_n: u32) {
    let Some(place) = surface(surface_n) else { return };
    let mut surfaces = SURFACES.lock().unwrap_or_else(|e| e.into_inner());
    if surfaces[surface_n as usize].take().is_some() {
        overlay::hide_mod(place);
    }
}

/// The call context a native's handler takes.
#[repr(C)]
struct CallContext {
    args: *mut u64,
    result: *mut u64,
    count: i32,
    reserved: u32,
}

#[repr(C, align(16))]
struct Slots<const N: usize>([u64; N]);

extern "C" fn api_invoke(hash: u64, args: *const u64, count: u32, result: *mut u64) -> bool {
    if !ON_GAME_THREAD.with(|t| t.get()) || count > 32 || (count > 0 && args.is_null()) {
        return false;
    }
    let Some(runtime) = RUNTIME.get() else { return false };
    let Some(&handler) = runtime.natives.get(&hash) else { return false };
    if FAULTED.lock().unwrap_or_else(|e| e.into_inner()).contains(&hash) {
        LAST_FAULT.with(|f| *f.borrow_mut() = Some(format!("{} faulted earlier in this run; not called again", native_name(hash))));
        return false;
    }
    let Some(current) = CurrentThread::make(runtime) else { return false };
    // Zeroed slots past the mod's: a native that reads more arguments than
    // it was given reads zeros, not our stack.
    let mut slots = Slots([0u64; 32]);
    if count > 0 {
        // SAFETY: by the ABI, `count` slots at `args`.
        slots.0[..count as usize].copy_from_slice(unsafe { std::slice::from_raw_parts(args, count as usize) });
    }
    // Room past the four the ABI gives back, for a native that writes more.
    let mut out = Slots([0u64; 16]);
    let mut context = CallContext { args: slots.0.as_mut_ptr(), result: out.0.as_mut_ptr(), count: count as i32, reserved: 0 };
    let s = &runtime.script;
    // SAFETY: a native's handler (found by its stub) with a call context, on
    // the game thread with a script thread current; a fault in it is caught
    // and the handlers' lock left as it was.
    let called = unsafe {
        crate::guard::call(handler, (&raw mut context).cast(), &[runtime.base + s.native_lock, runtime.base + SCRIPT_THREAD_MAP_LOCK], runtime.base + s.native_unlock)
    };
    if let Err(fault) = called {
        let at = (fault.address as usize).wrapping_sub(runtime.base);
        if RECOVERABLE.contains(&at) {
            let n = RECOVERED.fetch_add(1, Ordering::Relaxed) + 1;
            if n <= RECOVERABLE_MOST {
                let what = format!("{} faulted: {}; a known harmless fault ({n} of {RECOVERABLE_MOST} allowed this run), not blocked", native_name(hash), fault.describe(runtime.base));
                if n <= RECOVERED_LOG_FIRST || n.is_multiple_of(RECOVERED_LOG_EVERY) {
                    tracing::warn!("mods: {what} (mod {})", CURRENT.with(|c| c.get()));
                }
                LAST_FAULT.with(|f| *f.borrow_mut() = Some(what));
                return false;
            }
        }
        let what = format!("{} faulted: {}; blocked for the rest of this run", native_name(hash), fault.describe(runtime.base));
        tracing::warn!("mods: {what} (mod {})", CURRENT.with(|c| c.get()));
        FAULTED.lock().unwrap_or_else(|e| e.into_inner()).insert(hash);
        LAST_FAULT.with(|f| *f.borrow_mut() = Some(what));
        return false;
    }
    if current.arena.is_some() && out.0[1..4].iter().all(|&v| v == 0)
        && let Some(payload) = unbox(out.0[0] as usize)
    {
        out.0[2] = payload[0];
        out.0[3] = payload[1];
    }
    if !result.is_null() {
        // SAFETY: by the ABI, four slots at `result`.
        unsafe { std::ptr::copy_nonoverlapping(out.0.as_ptr(), result, 4) };
    }
    true
}

/// A box's 16-byte payload, if `at` is one: natives that make entities give
/// a box from the script's arena (+0 its type; +72h in the type, the
/// payload's alignment as a power of two, 3 meaning 16; the payload after a
/// 24-byte header, aligned: title+0xBCCB60 writes it). The arena is wiped
/// when the call's scope ends, so it is read straight after the call.
fn unbox(at: usize) -> Option<[u64; 2]> {
    if at < 0x10000 || at % 8 != 0 || !readable(at, 8) {
        return None;
    }
    // SAFETY: each read is checked readable first.
    unsafe {
        let ty = (at as *const usize).read();
        if ty < 0x10000 || !readable(ty + 0x70, 8) {
            return None;
        }
        let align = ((ty + 0x72) as *const u8).read();
        let pad = if align == 3 { 16 } else { 1usize << (align & 7) };
        let data = at + 24 + pad;
        if !readable(data, 16) {
            return None;
        }
        Some([(data as *const u64).read_unaligned(), ((data + 8) as *const u64).read_unaligned()])
    }
}

/// A script thread current for a native's call, as the title's own runner
/// makes one (`scr_thread_run`, title+0x3DE1F10: it saves the pointer at
/// TLS + `holder_at`, puts its run context there, runs the thread, and puts
/// the old pointer back). The context's +8 is the thread, and natives find
/// "their" thread through it (`scr_thread_current_id` reads `[[tls+1478h]+8]
/// +348h`). Between the title's runs the slot is null: then a live thread's
/// own context goes there for the call (each thread keeps one for its life;
/// natives that make entities ask it for the thread's program through its
/// vtable). Only with no thread that has one does a context of ours, zeroed
/// but for the thread at +8, stand in: enough for natives that only read the
/// thread's id. With a context there already (a call from inside a run), it
/// is used as it is.
struct CurrentThread {
    /// The TLS slot, and what was in it before.
    slot: usize,
    before: usize,
    put: bool,
    /// The thread's memory arena entered for the call (the title's base and
    /// the guard to leave it by).
    arena: Option<(usize, Box<[u32; 4]>)>,
}

/// The title's memory arenas: each thread of the game keeps its current
/// arena's id at TLS+1458h and the arena at TLS+1470h, and the script
/// scheduler (title+0x3EF9A70) enters a script thread's own arena (its id at
/// thread+378h) around each update, with a guard of the one before:
/// `enter(&guard, id); begin(); update; end(); leave(&guard)`. Natives that
/// make entities allocate from the current arena, which is none between
/// updates, so mod calls between runs enter the thread's the same way.
const ARENA_ENTER: usize = 0x64_4B10;
const ARENA_BEGIN: usize = 0x64_4EF0;
const ARENA_END: usize = 0x64_5130;
const ARENA_LEAVE: usize = 0x64_4920;
const TLS_ARENA_AT: usize = 0x1470;
const THREAD_ARENA_ID_AT: usize = 0x378;

/// A script thread's id (the title's `GetCurrentScriptId`,
/// title+0x4F61E80, reads it from the current context's thread+348h, looks
/// the thread up by it and asks its class at vtable+58h whether it may own
/// what natives make).
const THREAD_ID_AT: usize = 0x348;
const MAY_OWN_SLOT: usize = 0x58;
/// The title's `return true` stub: a class whose vtable has it at
/// [`MAY_OWN_SLOT`] may own entities. The plain script class
/// (title+0x655EFE0) has `return false` there, so CREATE_PED and the like
/// called as one of those fail (zero guid, box state 5); the story's class
/// (title+0x6308290) has this.
const RETURNS_TRUE: usize = 0x4870;
/// The arena the story's class keeps its objects in (title+0x29ECEC0 tends
/// it each frame): a call answering as that class's script enters it, or
/// the promise the create native makes lands in another script's arena and
/// the next tending of this one faults (a write at 40h).
const CREATING_ARENA: u32 = 2;


/// A live script thread whose class may own entities (the story's), if
/// `thread`'s may not: mods' natives are all called as it, in its arena
/// ([`CREATING_ARENA`]), so what they make is that script's (as if it made
/// it) and the natives that act on a script's own entities
/// (SET_ENTITY_AS_MISSION_ENTITY and the like, which fault for a script
/// that owns none) find them. It is only read: our own context points at it.
///
/// # Safety
/// On the game thread, `thread` a live script thread of the title at `base`.
unsafe fn creating_thread(base: usize, s: &Script, thread: usize) -> Option<usize> {
    let may_own = |t: usize| unsafe {
        let vt = (t as *const usize).read();
        vt != 0 && ((vt + MAY_OWN_SLOT) as *const usize).read() == base + RETURNS_TRUE
    };
    // SAFETY: the title's globals and its table's slots, by the caller's contract.
    unsafe {
        if may_own(thread) {
            return None;
        }
        let count = ((base + s.thread_count) as *const u32).read_volatile() as usize;
        let table = ((base + s.thread_table) as *const usize).read_volatile();
        if table == 0 || count == 0 || count > 1 << 16 {
            return None;
        }
        (0..count).find_map(|i| {
            let slot = table + i * 16;
            let (id, t) = ((slot as *const u32).read(), ((slot + 8) as *const usize).read());
            let live = id != 0 && t != 0 && ((t + s.thread_state_at) as *const u8).read() != s.killed;
            (live && may_own(t) && ((t + THREAD_ID_AT) as *const u32).read() != 0).then_some(t)
        })
    }
}

/// Enters `thread`'s arena if the game thread is in none; the guard to
/// leave by.
///
/// # Safety
/// On the game thread, `block` its title TLS block and `thread` a live
/// script thread.
unsafe fn enter_arena(base: usize, block: usize, thread: usize, id: Option<u32>) -> Option<Box<[u32; 4]>> {
    unsafe {
        if ((block + TLS_ARENA_AT) as *const usize).read() != 0 {
            return None;
        }
        let id = id.unwrap_or_else(|| ((thread + THREAD_ARENA_ID_AT) as *const u32).read());
        // Threads of the class the scheduler runs by arena keep its id
        // there; the story's class (see `creating_thread`) holds -1 and runs in 0.
        let id = if id < 4 { id } else { 0 };
        let mut guard = Box::new([0u32; 4]);
        let enter: extern "system" fn(*mut u32, u32) -> *mut u32 = std::mem::transmute(base + ARENA_ENTER);
        let begin: extern "system" fn() = std::mem::transmute(base + ARENA_BEGIN);
        enter(guard.as_mut_ptr(), id);
        begin();
        Some(guard)
    }
}

/// A run context's call-frame stack: +40h its first frame, +48h its top
/// (the first minus one frame while empty). Frames are 38h bytes: +0 the
/// code position, +8 the program, +10h the arguments, +18h the locals
/// (non-zero while the frame is live). Natives that make entities ask the
/// context for "the program running" (vtable+20h, title+0x3DD2E0), which
/// walks down from the top to the first live frame without a bound: with
/// the stack empty it reads whatever lies below and faults. So our context
/// holds a stack of one frame for the thread's program (thread+380h).
const FRAMES_AT: usize = 0x40;
const FRAME_TOP_AT: usize = 0x48;
const FRAME_SIZE: usize = 0x38;
const PROGRAM_CODE_AT: usize = 0xE8;

/// Our run context, one per thread that calls natives (the game thread),
/// made afresh for each call: +0 a real context's vtable, +8 the thread
/// the call answers as, its own one-frame stack (+40h/+48h, see
/// [`FRAMES_AT`]); the rest zero.
///
/// Never a title thread's own context: script threads run on the title's
/// job workers alongside the game thread, and a frame pushed on a thread's
/// own context (as larp once did) was run by a worker that took the thread
/// up mid-call, from the program's start with no arguments (a fault at
/// title+0x3DE53A8, the interpreter's argument load). Nor is a thread
/// written to (its id swapped): only read.
#[repr(C, align(16))]
struct Context([usize; 128]);

/// Our context's frame, and what stands in for its arguments and locals.
#[repr(C, align(16))]
struct Frame {
    frame: [u64; FRAME_SIZE / 8 + 1],
    locals: [u64; 64],
}

thread_local! {
    static CONTEXT: std::cell::UnsafeCell<Context> = const { std::cell::UnsafeCell::new(Context([0; 128])) };
    static FRAME: std::cell::UnsafeCell<Frame> = const { std::cell::UnsafeCell::new(Frame { frame: [0; FRAME_SIZE / 8 + 1], locals: [0; 64] }) };
}

/// Fills our context to answer as `thread`, with `vtable` (a real
/// context's) and a frame for `program`; its address.
///
/// # Safety
/// On the game thread; `program` a live program of the title (or 0).
unsafe fn our_context(vtable: usize, thread: usize, program: usize) -> usize {
    unsafe {
        let ours = CONTEXT.with(|c| c.get());
        let f = FRAME.with(|f| f.get());
        (*f).frame = [0; FRAME_SIZE / 8 + 1];
        (*f).locals = [0; 64];
        let locals = (&raw mut (*f).locals) as u64;
        let frame = (&raw mut (*f).frame) as usize;
        if program != 0 {
            (*f).frame[0] = ((program + PROGRAM_CODE_AT) as *const u64).read();
            (*f).frame[1] = program as u64;
        }
        (*f).frame[2] = locals;
        (*f).frame[3] = locals;
        (*ours).0 = [0; 128];
        (*ours).0[0] = vtable;
        (*ours).0[1] = thread;
        (*ours).0[FRAMES_AT / 8] = frame;
        (*ours).0[FRAME_TOP_AT / 8] = frame;
        ours as usize
    }
}

impl CurrentThread {
    fn make(runtime: &Runtime) -> Option<Self> {
        let s = &runtime.script;
        let block = crate::hooks::title_tls_block();
        if block == 0 {
            return None;
        }
        let slot = block + s.holder_at;
        // SAFETY: the title's TLS block of this (the game) thread; title
        // threads and contexts are only read.
        unsafe {
            let before = (slot as *const usize).read();
            if before != 0 && ((before + 8) as *const usize).read() != 0 {
                // Inside a run (a mod called back from a script's native): its context as it is.
                return Some(CurrentThread { slot, before, put: false, arena: None });
            }
            let (plain, own) = live_thread(runtime.base, s)?;
            let base = runtime.base;
            let owner = creating_thread(base, s, plain);
            let thread = owner.unwrap_or(plain);
            let vtable = own.map_or(0, |c| (c as *const usize).read());
            let program = frame_program(thread, plain);
            let arena = enter_arena(base, block, thread, owner.map(|_| CREATING_ARENA)).map(|g| (base, g));
            (slot as *mut usize).write(our_context(vtable, thread, program));
            Some(CurrentThread { slot, before, put: true, arena })
        }
    }
}

impl Drop for CurrentThread {
    fn drop(&mut self) {
        if let Some((base, mut guard)) = self.arena.take() {
            // SAFETY: the arena entered in `make`, left the way the title does.
            unsafe {
                let end: extern "system" fn() = std::mem::transmute(base + ARENA_END);
                let leave: extern "system" fn(*mut u32) = std::mem::transmute(base + ARENA_LEAVE);
                end();
                leave(guard.as_mut_ptr());
            }
        }
        if self.put {
            // SAFETY: the TLS slot written in `make`, on the same thread.
            unsafe { (self.slot as *mut usize).write(self.before) };
        }
    }
}

/// `mod diag`: what the native calls depend on, as it stands on the game
/// thread now.
fn diag() -> Vec<String> {
    let Some(r) = RUNTIME.get() else { return vec!["no runtime".into()] };
    let s = &r.script;
    let block = crate::hooks::title_tls_block();
    let mut said = vec![format!("title TLS block {block:#x}")];
    if block == 0 {
        return said;
    }
    // SAFETY: as in `CurrentThread::make` and `live_thread`, on the game thread.
    unsafe {
        let context = ((block + s.holder_at) as *const usize).read();
        let current = if context != 0 { ((context + 8) as *const usize).read() } else { 0 };
        said.push(format!("run context at TLS+{:#x}: {context:#x}; its thread {current:#x}", s.holder_at));
        let count = ((r.base + s.thread_count) as *const u32).read_volatile();
        let table = ((r.base + s.thread_table) as *const usize).read_volatile();
        said.push(format!("thread table {table:#x}, {count} slots"));
        if table != 0 && count > 0 && count <= 1 << 16 {
            let (mut used, mut live, mut running) = (0, 0, 0);
            for i in 0..count as usize {
                let slot = table + i * 16;
                let (id, thread) = ((slot as *const u32).read(), ((slot + 8) as *const usize).read());
                if id == 0 || thread == 0 {
                    continue;
                }
                used += 1;
                let state = ((thread + s.thread_state_at) as *const u8).read();
                let ctx = ((thread + s.thread_context_at) as *const usize).read();
                if state != s.killed {
                    live += 1;
                }
                let back = if ctx != 0 { ((ctx + 8) as *const usize).read() } else { 0 };
                if ctx != 0 && back == thread {
                    running += 1;
                }
                if used <= 6 {
                    let own_id = ((thread + 0x348) as *const u32).read();
                    let vtable = if ctx != 0 { ((ctx as *const usize).read()).wrapping_sub(r.base) } else { 0 };
                    said.push(format!(
                        "  slot {i}: id {id:#x} thread {thread:#x} state {state} context {ctx:#x} (vtable title+{vtable:#x}, its thread {back:#x}) id-in-thread {own_id:#x}"
                    ));
                }
            }
            said.push(format!("{used} slots used, {live} not killed, {running} with their own context"));
        }
        said.push(format!(
            "picked for calls: {:?}",
            live_thread(r.base, s).map(|(t, c)| format!("thread {t:#x}, context {}", c.map_or("ours (zeroed)".into(), |c| format!("{c:#x}"))))
        ));
    }
    said
}

/// The game-mode table, for `mod modes` (build 930.048.020): a global
/// pointer to its owner, and in it the count and the 0x48-byte entries (+0
/// the mode's name hash). Read by title+0x604EC0, which falls back to the
/// mode 0xFF2E93E0.
const MODES_OWNER: usize = 0xA92_2BD8;
const MODES_COUNT_AT: usize = 0x7784;
const MODES_TABLE_AT: usize = 0x7788;

/// Names some mode hashes are known to be.
fn mode_name(hash: u32) -> &'static str {
    match hash {
        0x31B2_2B23 => "DefaultGameMode",
        0x5B5E_EFFE => "Story000",
        0xA297_6DEC => "Current",
        0xFF2E_93E0 => "(the bare content)",
        _ => "?",
    }
}

/// `mod modes`: every entry of the title's game-mode table, its words and
/// any text or short list they point to.
fn modes() -> Vec<String> {
    let Some(r) = RUNTIME.get() else { return vec!["no runtime".into()] };
    let mut said = Vec::new();
    // SAFETY: every read is checked readable first.
    unsafe {
        let owner_at = r.base + MODES_OWNER;
        let owner = (owner_at as *const usize).read_volatile();
        if !readable(owner + MODES_COUNT_AT, 16) {
            return vec![format!("no mode table (owner {owner:#x})")];
        }
        let count = ((owner + MODES_COUNT_AT) as *const u32).read() as usize;
        let table = ((owner + MODES_TABLE_AT) as *const usize).read();
        said.push(format!("owner {owner:#x}: {count} modes at {table:#x}; +7790h {:#x}", ((owner + 0x7790) as *const u32).read()));
        for i in 0..count.min(32) {
            let e = table + i * 0x48;
            if !readable(e, 0x48) {
                break;
            }
            let hash = (e as *const u32).read();
            let mut words = String::new();
            for k in 0..9 {
                let w = ((e + k * 8) as *const u64).read();
                words += &format!(" {w:x}");
                if let Some(t) = text_at(w as usize) {
                    words += &format!("(\"{t}\")");
                }
            }
            said.push(format!("mode {i}: {hash:#010x} {}:{words}", mode_name(hash)));
            // The two lists the title reads: +1Ch/+20h (24-byte items) and
            // +2Ch/+30h (8-byte pairs).
            for (n_at, p_at, size) in [(0x1C, 0x20, 24), (0x2C, 0x30, 8)] {
                let n = ((e + n_at) as *const u32).read() as usize;
                let p = ((e + p_at) as *const usize).read();
                if n == 0 || n > 256 || !readable(p, n * size) {
                    continue;
                }
                let mut items = String::new();
                for j in 0..n.min(24) {
                    let it = p + j * size;
                    let a = (it as *const u64).read();
                    items += &format!(" [{a:x}");
                    if size == 24 {
                        let b = ((it + 8) as *const u64).read();
                        let c = ((it + 16) as *const u64).read();
                        items += &format!(" {b:x} {c:x}");
                        for w in [a, b, c] {
                            if let Some(t) = text_at(w as usize) {
                                items += &format!(" \"{t}\"");
                            }
                        }
                    }
                    items += "]";
                }
                said.push(format!("  +{n_at:#x}: {n} items:{items}"));
            }
        }
    }
    said
}

/// Where a thread keeps its program (`scr_thread_start`, title+0x1C17F00,
/// stores its second argument there).
const THREAD_PROGRAM_AT: usize = 0x380;
/// Where a thread of the story's class keeps its program: it leaves
/// [`THREAD_PROGRAM_AT`] null. Read in the running game (build 1.0.2.1,
/// 2026-12-15): the story's thread held one program at +270h and again at
/// +278h, the one the frames of its own runs name. It is trusted only while
/// the two match.
const STORY_PROGRAM_AT: usize = 0x270;
/// A program's type ranges: their count, and the table of 24-byte entries
/// (a module, and at +10h/+14h its first token and the one past its last).
/// The async create natives take a token into them, so a script hook that
/// asks the context for "the program running" and looks its task type up
/// there finds it only in a program that has it. Layout as ViceHook's
/// docs/SPAWNING.md and Kerosene's spawn.cpp give it (both MIT); read in the
/// running game: the plain scripts' shared program has one range (1451
/// types, no task type), the story's eight (with the ped, object and vehicle
/// task types).
const PROGRAM_TYPE_RANGES_AT: usize = 0x144;
const PROGRAM_TYPE_TABLE_AT: usize = 0x148;
const MOST_TYPE_RANGES: u32 = 64;

/// Whether `at` reads as a script program: 1 to 64 type ranges and a table
/// of them that can be read.
fn is_program(at: usize) -> bool {
    if at == 0 || at % 8 != 0 || !readable(at, PROGRAM_TYPE_TABLE_AT + 8) {
        return false;
    }
    // SAFETY: readable up to the table's pointer, checked above.
    let (ranges, table) = unsafe {
        (
            ((at + PROGRAM_TYPE_RANGES_AT) as *const u32).read(),
            ((at + PROGRAM_TYPE_TABLE_AT) as *const usize).read(),
        )
    };
    (1..=MOST_TYPE_RANGES).contains(&ranges) && readable(table, ranges as usize * 24)
}

/// The story's program that last passed [`is_program`]. `frame_program` runs
/// for every native a mod calls between the title's runs, and the check
/// costs up to four `ReadProcessMemory` calls, so it is made once for each
/// value the story's slot holds, not once a call. A value that passed is
/// trusted for as long as a live story thread still holds it: the title
/// itself runs that thread by it.
static STORY_PROGRAM: AtomicUsize = AtomicUsize::new(0);

/// The program our context's frame names for a call answering as `thread`:
/// the thread's own, for the story's class the one it keeps at
/// [`STORY_PROGRAM_AT`], and only without either the plain thread's.
///
/// A call answering as the story's thread once named the plain scripts'
/// program (the story's class leaves [`THREAD_PROGRAM_AT`] null). Script
/// hooks that tick inside a native of ours (ViceHook hooks PLAYER_PED_ID,
/// and our calls answer with the story's thread id) then found a program
/// with no task types, and what their plugins spawn was refused ("this
/// script program has no vehicle task type", Kerosene, 2026-12-15).
///
/// # Safety
/// `thread` and `plain` live script threads of the title.
unsafe fn frame_program(thread: usize, plain: usize) -> usize {
    // SAFETY: the caller's.
    unsafe { frame_program_with(thread, plain, &STORY_PROGRAM) }
}

/// [`frame_program`], with the story's program that last passed the check
/// kept in `passed`.
///
/// # Safety
/// As [`frame_program`].
unsafe fn frame_program_with(thread: usize, plain: usize, passed: &AtomicUsize) -> usize {
    // SAFETY: threads are at least 390h bytes (the context at +388h is read
    // of every live one); the story's slot is checked before it is trusted.
    unsafe {
        let own = ((thread + THREAD_PROGRAM_AT) as *const usize).read();
        if own != 0 {
            return own;
        }
        // The story's thread holds its program twice, here and 8 bytes on:
        // a slot that is something else on another build rarely does.
        let story = ((thread + STORY_PROGRAM_AT) as *const usize).read();
        let again = ((thread + STORY_PROGRAM_AT + 8) as *const usize).read();
        if story != 0 && story == again {
            if passed.load(Ordering::Relaxed) == story {
                return story;
            }
            if is_program(story) {
                passed.store(story, Ordering::Relaxed);
                return story;
            }
        }
        ((plain + THREAD_PROGRAM_AT) as *const usize).read()
    }
}

#[cfg(test)]
mod frame_program_tests {
    use super::*;

    /// A stand-in script thread: 400h zeroed bytes.
    fn thread() -> Box<[usize; 0x80]> {
        Box::new([0; 0x80])
    }

    /// A stand-in program with `ranges` type ranges, and the table it points to.
    fn program(ranges: u32) -> (Box<[usize; 0x40]>, Box<[usize; 24]>) {
        let table = Box::new([0usize; 24]);
        let mut p = Box::new([0usize; 0x40]);
        p[PROGRAM_TYPE_RANGES_AT / 8] = (ranges as usize) << 32; // the u32 at +144h
        p[PROGRAM_TYPE_TABLE_AT / 8] = table.as_ptr() as usize;
        (p, table)
    }

    /// Puts `program` in both of a stand-in story thread's slots.
    fn hold(thread: &mut [usize; 0x80], program: usize) {
        thread[STORY_PROGRAM_AT / 8] = program;
        thread[STORY_PROGRAM_AT / 8 + 1] = program;
    }

    /// `frame_program` with a cache of the test's own.
    fn named(thread: &[usize; 0x80], plain: &[usize; 0x80], passed: &AtomicUsize) -> usize {
        // SAFETY: both stand-ins are 400h readable bytes; what the story's
        // slot holds is checked before it is read.
        unsafe { frame_program_with(thread.as_ptr() as usize, plain.as_ptr() as usize, passed) }
    }

    #[test]
    fn a_call_as_the_storys_thread_names_the_storys_program() {
        let (story_program, _story_table) = program(8);
        let (plain_program, _plain_table) = program(1);
        let (mut story, mut plain) = (thread(), thread());
        hold(&mut story, story_program.as_ptr() as usize);
        plain[THREAD_PROGRAM_AT / 8] = plain_program.as_ptr() as usize;
        let (passed, want) = (AtomicUsize::new(0), story_program.as_ptr() as usize);
        assert_eq!(named(&story, &plain, &passed), want);
    }

    #[test]
    fn a_plain_thread_keeps_its_own_program() {
        let (own, _table) = program(1);
        let mut plain = thread();
        plain[THREAD_PROGRAM_AT / 8] = own.as_ptr() as usize;
        hold(&mut plain, 0x1234_5678); // whatever a plain thread holds there
        let passed = AtomicUsize::new(0);
        assert_eq!(named(&plain, &plain, &passed), own.as_ptr() as usize);
        assert_eq!(passed.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn what_is_not_a_program_falls_back_to_the_plain_threads() {
        let (plain_program, _plain_table) = program(1);
        let (no_ranges, _t) = program(0);
        let (too_many, _u) = program(65);
        let (mut story, mut plain) = (thread(), thread());
        let fallback = plain_program.as_ptr() as usize;
        plain[THREAD_PROGRAM_AT / 8] = fallback;
        let passed = AtomicUsize::new(0);
        for held in [
            0,
            0x1001,
            0x7FFF_FFFF_0000,
            no_ranges.as_ptr() as usize,
            too_many.as_ptr() as usize,
        ] {
            hold(&mut story, held);
            assert_eq!(named(&story, &plain, &passed), fallback, "held {held:#x}");
            assert_eq!(passed.load(Ordering::Relaxed), 0, "held {held:#x}");
        }
    }

    #[test]
    fn a_program_held_once_only_is_not_trusted() {
        let (story_program, _story_table) = program(8);
        let (plain_program, _plain_table) = program(1);
        let (mut story, mut plain) = (thread(), thread());
        let fallback = plain_program.as_ptr() as usize;
        plain[THREAD_PROGRAM_AT / 8] = fallback;
        story[STORY_PROGRAM_AT / 8] = story_program.as_ptr() as usize;
        let passed = AtomicUsize::new(0);
        // +278h null, then something else: not the story's two slots.
        assert_eq!(named(&story, &plain, &passed), fallback);
        story[STORY_PROGRAM_AT / 8 + 1] = fallback;
        assert_eq!(named(&story, &plain, &passed), fallback);
        // Not even when it passed the check before.
        passed.store(story_program.as_ptr() as usize, Ordering::Relaxed);
        assert_eq!(named(&story, &plain, &passed), fallback);
    }

    #[test]
    fn the_check_is_made_once_for_each_value_the_slot_holds() {
        let (mut story_program, _story_table) = program(8);
        let (other_program, _other_table) = program(4);
        let (plain_program, _plain_table) = program(1);
        let (mut story, mut plain) = (thread(), thread());
        let fallback = plain_program.as_ptr() as usize;
        plain[THREAD_PROGRAM_AT / 8] = fallback;
        let at = story_program.as_ptr() as usize;
        hold(&mut story, at);
        let passed = AtomicUsize::new(0);
        assert_eq!(named(&story, &plain, &passed), at);
        assert_eq!(passed.load(Ordering::Relaxed), at);
        // It would fail the check now. It is not checked again: still named.
        story_program[PROGRAM_TYPE_RANGES_AT / 8] = 0;
        assert_eq!(named(&story, &plain, &passed), at);
        // Without the cache the same bytes are refused.
        assert_eq!(named(&story, &plain, &AtomicUsize::new(0)), fallback);
        // Another value in the slot is checked afresh, and kept in its turn.
        let other = other_program.as_ptr() as usize;
        hold(&mut story, other);
        assert_eq!(named(&story, &plain, &passed), other);
        assert_eq!(passed.load(Ordering::Relaxed), other);
    }
}

/// [`readable`], for the script hooks.
pub fn readable_pub(at: usize, len: usize) -> bool {
    readable(at, len)
}

/// `len` bytes at `at` can be read: a byte of each page is. Never with
/// `VirtualQuery` here: for one address it walks every used page of the region
/// around it, 3.6 ms a GB. In the title's heap that was 45 ms a question and
/// two questions for one native's answer, so a game stood at a few frames a
/// second near one car or person (2026-12-14). A copy of one byte asks only
/// for that page.
fn readable(at: usize, len: usize) -> bool {
    use windows_sys::Win32::System::{Diagnostics::Debug::ReadProcessMemory, Threading::GetCurrentProcess};
    let Some(last) = at.checked_add(len.saturating_sub(1)).filter(|&l| at >= 0x10000 && l < 0x7FFF_FFFF_0000) else {
        return false;
    };
    let byte = |at: usize| {
        let (mut to, mut got) = (0u8, 0usize);
        // SAFETY: one byte into our own buffer, from this process: an address
        // that cannot be read fails the call.
        unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, (&raw mut to).cast(), 1, &mut got) != 0 && got == 1 }
    };
    byte(at) && (at / 4096 + 1..=last / 4096).all(|page| byte(page * 4096))
}

#[cfg(all(test, windows))]
#[test]
fn readable_asks_page_by_page() {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_NOACCESS, PAGE_READWRITE, VirtualAlloc, VirtualFree, VirtualProtect};
    // SAFETY: three pages of our own: one to read, one closed, one reserved.
    unsafe {
        let at = VirtualAlloc(std::ptr::null(), 3 * 4096, MEM_RESERVE, PAGE_READWRITE) as usize;
        assert!(at != 0 && !readable(at, 1));
        assert!(!VirtualAlloc(at as _, 2 * 4096, MEM_COMMIT, PAGE_READWRITE).is_null());
        assert!(readable(at, 2 * 4096) && readable(at + 4095, 2));
        assert!(!readable(at, 2 * 4096 + 1) && !readable(at + 2 * 4096, 8));
        let mut old = 0;
        assert!(VirtualProtect((at + 4096) as _, 4096, PAGE_NOACCESS, &mut old) != 0);
        assert!(readable(at, 4096) && !readable(at + 4095, 2) && !readable(at + 4096, 1));
        VirtualFree(at as _, 0, MEM_RELEASE);
    }
    assert!(!readable(0, 8) && !readable(0xFFFF, 1) && !readable(usize::MAX - 2, 8));
}

/// An ASCII string of 3 or more printable bytes at `at`, if there is one.
fn text_at(at: usize) -> Option<String> {
    if at < 0x10000 {
        return None;
    }
    // A copy, not a slice of the title's memory: 64 bytes can reach into
    // another allocation, which a slice must not.
    let mut bytes = [0u8; 64];
    let mut got = 0usize;
    // SAFETY: 64 bytes into our own buffer, from this process: an address that
    // cannot be read fails the call.
    let ok = unsafe {
        use windows_sys::Win32::System::{Diagnostics::Debug::ReadProcessMemory, Threading::GetCurrentProcess};
        ReadProcessMemory(GetCurrentProcess(), at as *const _, bytes.as_mut_ptr().cast(), bytes.len(), &mut got) != 0
    };
    if !ok || got != bytes.len() {
        return None;
    }
    let len = bytes.iter().position(|&b| b == 0)?;
    (len >= 3 && bytes[..len].iter().all(|b| b.is_ascii_graphic() || *b == b' ')).then(|| String::from_utf8_lossy(&bytes[..len]).into_owned())
}

const SCRIPT_THREAD_ITERATOR_RESET: u64 = 0x2327_97B2_C6C7_D147;
const SCRIPT_THREAD_ITERATOR_GET_NEXT_THREAD_ID: u64 = 0x817C_8283_C31C_04E9;
const GET_HASH_OF_THREAD: u64 = 0xCA4D_7C2F_8DB3_4762;
const TERMINATE_THREAD: u64 = 0xBF15_E5AD_7812_AD51;
const REQUEST_THREAD_EXIT: u64 = 0xA852_9B93_821B_9BCE;
/// The lock over the title's id-to-thread map (TERMINATE_THREAD takes it,
/// then the thread's kill): left after a fault too, or the next script
/// update waits on it forever.
const SCRIPT_THREAD_MAP_LOCK: usize = 0x98C_1878;

/// What `fade` hands its shim (as a native's call context would be).
#[repr(C)]
struct FadeCall {
    target: usize,
    fade_in: bool,
    ms: u32,
}

/// Runs the title's fader under the guard: `context` is a `FadeCall`.
extern "system" fn fade_shim(context: *mut u8) {
    // SAFETY: `fade` passes its own `FadeCall`.
    let call = unsafe { &*(context as *const FadeCall) };
    let black: u32 = 0xFF00_0000;
    if call.fade_in {
        // SAFETY: the title's fade_in(ms, &argb, 0, 0), on the game thread.
        let f: extern "system" fn(u32, *const u32, u32, u32) = unsafe { std::mem::transmute(call.target) };
        f(call.ms, &black, 0, 0);
    } else {
        // SAFETY: the title's fade_out(ms, hold), on the game thread.
        let f: extern "system" fn(u32, u8) = unsafe { std::mem::transmute(call.target) };
        f(call.ms, 1);
    }
}

/// Fades the screen in (from black) or out (to black) over `ms`.
pub(crate) fn fade(fade_in: bool, ms: u32) -> Result<(), String> {
    if !ON_GAME_THREAD.with(|t| t.get()) {
        return Err("not on the game thread".into());
    }
    let Some(runtime) = RUNTIME.get() else { return Err("no runtime".into()) };
    let s = &runtime.script;
    let mut call = FadeCall { target: runtime.base + if fade_in { s.fade_in } else { s.fade_out }, fade_in, ms };
    // SAFETY: the title's fader through a shim of a handler's shape, on the
    // game thread; a fault is caught and the native lock left as it was.
    unsafe {
        crate::guard::call(
            fade_shim as *const () as usize,
            (&raw mut call).cast(),
            &[runtime.base + s.native_lock, runtime.base + SCRIPT_THREAD_MAP_LOCK],
            runtime.base + s.native_unlock,
        )
    }
    .map_err(|f| format!("the fader faulted: {}", f.describe(runtime.base)))
}

/// Each script thread's object pool (blips are type 16, volumes 26, item
/// sets 25, ...) is at +378h of the thread, which this looks up by id; the
/// pool's vtable+A8h is `remove(pool, type, id, 0, 1) -> bool`, which
/// REMOVE_BLIP uses on the calling script's pool.
const THREAD_BY_ID: usize = 0x4F6_1F30;
const THREAD_POOL_AT: usize = 0x378;

struct PoolRemove {
    base: usize,
    thread: u32,
    kind: u16,
    id: u32,
    removed: u8,
}

/// Runs the pool's remove under the guard: `context` is a `PoolRemove`.
extern "system" fn pool_remove_shim(context: *mut u8) {
    // SAFETY: `pool_remove` passes its own `PoolRemove`; the title's pool
    // manager and its remove, on the game thread under the native lock.
    unsafe {
        let call = &mut *(context as *mut PoolRemove);
        let get: extern "system" fn(u32) -> usize = std::mem::transmute(call.base + THREAD_BY_ID);
        let thread = get(call.thread);
        if thread == 0 {
            call.removed = 2;
            return;
        }
        let manager = ((thread + THREAD_POOL_AT) as *const usize).read();
        if manager == 0 {
            call.removed = 3;
            return;
        }
        let vtable = (manager as *const usize).read();
        let remove: extern "system" fn(usize, u64, u64, u64, u8) -> u8 = std::mem::transmute(((vtable + 0xA8) as *const usize).read());
        call.removed = remove(manager, u64::from(call.kind), u64::from(call.id), 0, 1);
    }
}

/// `mod remove <type> <id>`: removes one object of the title's script-object
/// pool by its type and handle (as the blip trace logs them).
pub(crate) fn pool_remove(thread: u32, kind: u16, id: u32) -> Result<u8, String> {
    if !ON_GAME_THREAD.with(|t| t.get()) {
        return Err("not on the game thread".into());
    }
    let Some(runtime) = RUNTIME.get() else { return Err("no runtime".into()) };
    let s = &runtime.script;
    let mut call = PoolRemove { base: runtime.base, thread, kind, id, removed: 0 };
    // SAFETY: as `fade`: a shim of a handler's shape, on the game thread,
    // faults caught and the native lock left as it was.
    unsafe {
        crate::guard::call(
            pool_remove_shim as *const () as usize,
            (&raw mut call).cast(),
            &[runtime.base + s.native_lock, runtime.base + SCRIPT_THREAD_MAP_LOCK],
            runtime.base + s.native_unlock,
        )
    }
    .map_err(|f| format!("the pool's remove faulted: {}", f.describe(runtime.base)))?;
    Ok(call.removed)
}

/// Calls one native with plain slots; its first result slot.
pub(crate) fn native(hash: u64, slots: &[u64]) -> Result<u64, String> {
    let mut out = [0u64; 4];
    LAST_FAULT.with(|f| f.borrow_mut().take());
    if api_invoke(hash, slots.as_ptr(), slots.len() as u32, out.as_mut_ptr()) {
        Ok(out[0])
    } else {
        Err(LAST_FAULT.with(|f| f.borrow_mut().take()).unwrap_or_else(|| "not called: no script thread yet".into()))
    }
}

/// Every running script thread, by the title's own iterator: (id, name hash).
pub(crate) fn threads() -> Result<Vec<(u32, u32)>, String> {
    native(SCRIPT_THREAD_ITERATOR_RESET, &[])?;
    let mut all = Vec::new();
    for _ in 0..1024 {
        let id = native(SCRIPT_THREAD_ITERATOR_GET_NEXT_THREAD_ID, &[])? as u32;
        if id == 0 {
            break;
        }
        let hash = native(GET_HASH_OF_THREAD, &[u64::from(id)])? as u32;
        all.push((id, hash));
    }
    Ok(all)
}

/// A script's name from its hash, for the names larp knows.
fn script_name(hash: u32) -> Option<&'static str> {
    SCRIPT_NAMES.iter().find(|(h, _)| *h == hash).map(|(_, n)| *n)
}

/// Script names larp knows (joaat of the lowercased name).
const SCRIPT_NAMES: &[(u32, &str)] = &[];

/// `mod scripts`: every thread in the title's table, its state and program,
/// and the first words of the program with any text they point to (to find
/// what names a program).
fn scripts() -> Vec<String> {
    let Some(r) = RUNTIME.get() else { return vec!["no runtime".into()] };
    let s = &r.script;
    let mut said = Vec::new();
    // SAFETY: the title's thread table on the game thread; every other read
    // is checked readable first.
    unsafe {
        let count = ((r.base + s.thread_count) as *const u32).read_volatile() as usize;
        let table = ((r.base + s.thread_table) as *const usize).read_volatile();
        if table == 0 || count == 0 || count > 1 << 16 {
            return vec!["no thread table yet".into()];
        }
        for i in 0..count {
            let slot = table + i * 16;
            let (id, thread) = ((slot as *const u32).read(), ((slot + 8) as *const usize).read());
            if id == 0 || thread == 0 {
                continue;
            }
            let state = ((thread + s.thread_state_at) as *const u8).read();
            let program = ((thread + THREAD_PROGRAM_AT) as *const usize).read();
            let mut line = format!("slot {i} id {id:#x} state {state} thread {thread:#x} program {program:#x}");
            // Text the thread itself holds (a name in the thread?).
            for at in (0..0x380).step_by(8) {
                if let Some(t) = text_at(thread + at) {
                    line += &format!(" | thread+{at:#x} \"{t}\"");
                }
            }
            said.push(line);
            if readable(program, 0x80) {
                let mut words = String::new();
                for k in 0..16 {
                    let w = ((program + k * 8) as *const usize).read();
                    words += &format!(" {w:x}");
                    if let Some(t) = text_at(w) {
                        words += &format!("(\"{t}\")");
                    }
                }
                said.push(format!("  program words:{words}"));
            }
        }
    }
    said
}

/// A script thread from the title's table that has not ended, with its own
/// run context (one whose +8 is the thread) when a thread has one, the first
/// such thread first.
///
/// # Safety
/// On the game thread, with the image mapped at `base`.
unsafe fn live_thread(base: usize, s: &Script) -> Option<(usize, Option<usize>)> {
    // SAFETY: the title's globals and its table's slots, by the caller's contract.
    unsafe {
        let count = ((base + s.thread_count) as *const u32).read_volatile() as usize;
        let table = ((base + s.thread_table) as *const usize).read_volatile();
        if table == 0 || count == 0 || count > 1 << 16 {
            return None;
        }
        let mut fallback = None;
        for i in 0..count {
            let slot = table + i * 16;
            let (id, thread) = ((slot as *const u32).read(), ((slot + 8) as *const usize).read());
            if id == 0 || thread == 0 || ((thread + s.thread_state_at) as *const u8).read() == s.killed {
                continue;
            }
            let context = ((thread + s.thread_context_at) as *const usize).read();
            if context != 0 && ((context + 8) as *const usize).read() == thread {
                return Some((thread, Some(context)));
            }
            fallback.get_or_insert((thread, None));
        }
        fallback
    }
}
