//! A resource's own pictures as map icons (`map.icon`), on the pause map
//! and the minimap as the game's own are.
//!
//! The map draws a blip's icon from the picture its sprite names in the
//! game's `blips` texture dictionary: a 64 x 64 BC7 cut-out, of which only
//! the shape (alpha) is used; the blip's style gives the colour (the game's
//! own car icon, shown for its food places, comes out in the food style's
//! dark grey). The game cannot be given a new sprite, so a resource's
//! picture takes the place of one of [`SPARE`], sprites the dictionary has
//! and the map does not show in this mode, and `map.marks` names that
//! sprite. The game's own picture is kept and put back when the resource
//! stops or lets the icon go; until that is confirmed the sprite stays
//! reserved. Ours are put in again if the game loads the dictionary again
//! (each [`tick`] looks).
//!
//! `map.icon` gives a resource a handle of its own, not the sprite's hash: a
//! handle names one registration of one resource, and once that is removed
//! (or the resource stops) marks that still use it fall back to their kind's
//! own sprite, whoever has the spare sprite next. The picture is made on a
//! worker thread; its place is reserved when `map.icon` is called.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Older loaders release DLLs immediately after unload callbacks.
pub(crate) fn host_supported(provider: *const ()) -> bool {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::LibraryLoader::{
            GetModuleHandleExW, GetProcAddress, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
            GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        };
        let mut module = std::ptr::null_mut();
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            provider.cast(), &mut module,
        ) != 0 && GetProcAddress(module, c"larp_host_deferred_unload_v1".as_ptr().cast()).is_some()
    }
    #[cfg(not(windows))]
    { let _ = provider; false }
}

/// The dictionary the map's icons come from.
const DICTIONARY: &str = "blips";
/// Sprites `blips` has that the map does not show in multiplayer (the
/// story's temperament faces, a debug overlay and an arcade game's arrow):
/// one each for a resource's own pictures, at most this many in all.
///
/// Only sprites seen drawing a replaced picture on the pause map are listed
/// (checked in the game, 18 Dec 2026). Six more of the dictionary's
/// temperament faces (`positive`, `small_positive`, `very_positive`,
/// `negative`, `very_negative`, `inc_irredeemable`) took a picture without
/// error but were not drawn, so they are left out.
pub(crate) const SPARE: [&str; 10] = [
    "blip_emoji_temperament_01",
    "blip_emoji_temperament_02",
    "blip_emoji_temperament_03",
    "blip_emoji_temperament_04",
    "blip_emoji_temperament_05",
    "blip_emoji_temperament_irredeemable",
    "blip_emoji_temperament_crack_01",
    "blip_emoji_temperament_crack_02",
    "blip_overlay_debug",
    "blip_arcade_survivor_player_arrow",
];
/// The side of the game's map icons.
const SIDE: usize = 64;
/// DXGI_FORMAT_BC7_UNORM, and the description byte the game's icons have.
const BC7: u8 = 0x62;
const ICON_BYTE: u8 = 0x05;
/// How often the pictures are checked against the game's dictionary.
const LOOK_EVERY: Duration = Duration::from_millis(500);

/// One resource's picture in one spare sprite.
struct Entry {
    /// This registration, never used again.
    id: u64,
    owner: String,
    name: String,
    spare: usize,
    /// Unique registration number, kept separate from native sprite hashes.
    token: u64,
    /// Original PNG, retained to make repeated registrations idempotent.
    png: Vec<u8>,
    /// The 64 x 64 BC7 picture; None while the worker is making it.
    data: Option<Vec<u8>>,
    /// Where it is in the game's dictionary, the texture it took the place
    /// of, and ours there.
    put: Option<(crate::game_picture::Place, usize, usize)>,
    /// Why it could not be put in, logged once.
    said: Option<String>,
}

/// A spare sprite whose game picture is not back yet: reserved until it is,
/// or until ours is known to be gone from the dictionary.
#[derive(Clone)]
struct Restoring {
    owner: String,
    spare: usize,
    hash: u32,
    place: crate::game_picture::Place,
    old: usize,
    ours: usize,
}

struct Icons {
    list: Vec<Entry>,
    restoring: Vec<Restoring>,
    /// Things to log at the next tick.
    notes: Vec<String>,
    next_id: u64,
    looked: Option<Instant>,
}

static ICONS: Mutex<Icons> = Mutex::new(Icons {
    list: Vec::new(),
    restoring: Vec::new(),
    notes: Vec::new(),
    next_id: 1,
    looked: None,
});

fn icons() -> std::sync::MutexGuard<'static, Icons> {
    ICONS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A map icon's name as a resource gives it: 1 to 32 letters, digits, `_`
/// or `-`.
pub(crate) fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 32
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err("a map icon's name is 1 to 32 letters, digits, _ or -".into());
    }
    Ok(())
}

fn hash_of(i: usize) -> u32 {
    crate::script_markers::joaat(SPARE[i])
}

/// The sprite `map.marks` names for spare `i`, as its `icon`.
pub(crate) fn sprite_of(i: usize) -> String {
    format!("0x{:08X}", hash_of(i))
}

/// A handle as `map.icon` returns it, which `map.marks` takes as `icon`.
fn handle_of(token: u64) -> String {
    format!("map-icon:{token}")
}

/// A PNG's RGBA as the game's map icon: its shape only (alpha; the colour
/// is white, the style tints it), 64 x 64, in BC7.
pub(crate) fn cut_out(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let mut white = rgba.to_vec();
    for p in white.chunks_exact_mut(4) {
        p[..3].copy_from_slice(&[255, 255, 255]);
    }
    let small = crate::bc7::resize(width as usize, height as usize, &white, SIDE, SIDE);
    crate::bc7::encode(SIDE, SIDE, &small)
}

/// The first spare sprite nobody holds (`taken`: the ones held).
fn free_spare(taken: &[usize]) -> Option<usize> {
    (0..SPARE.len()).find(|i| !taken.contains(i))
}

/// Spares in use: a picture's, or one whose game picture is not back.
fn taken(icons: &Icons) -> Vec<usize> {
    icons
        .list
        .iter()
        .map(|e| e.spare)
        .chain(icons.restoring.iter().map(|r| r.spare))
        .collect()
}

/// A picture to make.
struct Job {
    id: u64,
    png: Vec<u8>,
}

/// The one worker that decodes and fits pictures, owned here: started on the
/// first picture, closed and joined when FasterMP unloads ([`finish`]), so no
/// thread of ours is left running code in an unloaded DLL. At most one job is
/// queued per reserved sprite, so the queue is as small as the list of
/// sprites.
struct Pool {
    tx: Option<SyncSender<Job>>,
    thread: Option<JoinHandle<()>>,
    canceled: Option<Arc<AtomicBool>>,
    /// Closed for good: nothing is started again.
    closed: bool,
}

impl Pool {
    const fn new() -> Self {
        Pool {
            tx: None,
            thread: None,
            canceled: None,
            closed: false,
        }
    }

    /// Queues `job` for `run`, starting the worker if it is not running.
    fn submit(&mut self, run: fn(Job), job: Job) -> Result<(), ()> {
        if self.closed {
            return Err(());
        }
        if self.tx.is_none() {
            let (tx, rx) = sync_channel::<Job>(SPARE.len());
            let canceled = Arc::new(AtomicBool::new(false));
            let stop = Arc::clone(&canceled);
            let thread = std::thread::Builder::new()
                .name("map-icons".into())
                .spawn(move || {
                    for job in rx {
                        if stop.load(Ordering::Acquire) {
                            break;
                        }
                        run(job);
                    }
                })
                .map_err(|_| ())?;
            self.canceled = Some(canceled);
            self.tx = Some(tx);
            self.thread = Some(thread);
        }
        self.tx.as_ref().ok_or(())?.try_send(job).map_err(|_| ())
    }

    /// Discard queued work. The active conversion may still be running.
    fn stop(&mut self) {
        self.closed = true;
        if let Some(stop) = &self.canceled {
            stop.store(true, Ordering::Release);
        }
        self.tx = None;
    }

    /// Join only after the worker has returned, keeping the DLL loaded until then.
    fn reap(&mut self) -> bool {
        if self.thread.as_ref().is_some_and(|t| !t.is_finished()) {
            return false;
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.canceled = None;
        true
    }
}

static POOL: Mutex<Pool> = Mutex::new(Pool::new());

fn pool() -> std::sync::MutexGuard<'static, Pool> {
    POOL.lock().unwrap_or_else(|e| e.into_inner())
}

/// Makes one picture and hands it to the registration it was made for, if
/// that is still there (the resource may have stopped, or let it go).
fn convert(job: Job) {
    if !icons().list.iter().any(|e| e.id == job.id) {
        return;
    }
    let made = crate::game_picture::decode_png(&job.png).map(|(w, h, rgba)| cut_out(w, h, &rgba));
    let mut icons = icons();
    let Some(at) = icons.list.iter().position(|e| e.id == job.id) else {
        return;
    };
    match made {
        Ok(data) => icons.list[at].data = Some(data),
        Err(why) => {
            let e = icons.list.remove(at);
            icons.notes.push(format!(
                "map icon {} of {} is not a usable PNG: {why}",
                e.name, e.owner
            ));
        }
    }
}

/// `map.icon(name, png)`: `owner`'s picture as the map icon `name`; Ok: the
/// handle to give `map.marks` as `icon`. Registering the same PNG again keeps
/// the handle. The size is checked here; the picture is made on the worker,
/// and until it is on the map the mark shows its kind's own sprite.
pub(crate) fn set(owner: &str, name: &str, png: &[u8]) -> Result<String, String> {
    check_name(name)?;
    {
        let icons = icons();
        if let Some(e) = icons
            .list
            .iter()
            .find(|e| e.owner == owner && e.name == name)
        {
            return if e.png == png {
                Ok(handle_of(e.token))
            } else {
                Err("remove the old icon before changing its PNG".into())
            };
        }
    }
    if png.len() > 300 * 1024 {
        return Err("a map icon is at most 300 KiB".into());
    }
    // Pixel count from the header, before anything is decoded.
    let (w, h) = png_size(png)?;
    if w > 256 || h > 256 {
        return Err(format!("a map icon is at most 256 x 256, not {w} x {h}"));
    }
    // Reserve the place before any work is done, so a registration that
    // will be refused costs nothing.
    let (id, handle) = {
        let mut icons = icons();
        if icons.list.iter().filter(|e| e.owner == owner).count() >= 8 {
            return Err("a resource may use at most 8 map icons".into());
        }
        let spare = free_spare(&taken(&icons))
            .ok_or(format!("all {} map icons are in use", SPARE.len()))?;
        let id = icons.next_id;
        icons.next_id = id.checked_add(1).ok_or("map icon generations exhausted")?;
        let token = id;
        icons.list.push(Entry {
            id,
            owner: owner.into(),
            name: name.into(),
            spare,
            token,
            png: png.to_vec(),
            data: None,
            put: None,
            said: None,
        });
        icons.looked = None;
        (id, handle_of(token))
    };
    let job = Job {
        id,
        png: png.to_vec(),
    };
    // Not with the list locked: the worker takes that lock.
    if pool().submit(convert, job).is_err() {
        let mut icons = icons();
        if let Some(at) = icons.list.iter().position(|e| e.id == id) {
            icons.list.remove(at);
        }
        return Err("map icons are unavailable".into());
    }
    Ok(handle)
}

/// A PNG's width and height, read from its header only.
fn png_size(png: &[u8]) -> Result<(u32, u32), String> {
    let r = png::Decoder::new(std::io::Cursor::new(png))
        .read_info()
        .map_err(|e| format!("not a PNG: {e}"))?;
    Ok((r.info().width, r.info().height))
}

/// What `owner`'s marks are drawn with. A handle of `owner`'s that is on the
/// map becomes its sprite; a handle that is not on the map yet, that is gone,
/// or that is another resource's becomes the mark kind's own sprite. Any
/// other icon is the game's own sprite and is left alone.
pub(crate) fn resolve(owner: &str, marks: &mut [crate::race::Mark]) {
    let icons = icons();
    for mark in marks {
        let Some(token) = mark.custom_icon else {
            continue;
        };
        mark.icon = icons
            .list
            .iter()
            .find(|e| e.token == token && e.owner == owner && e.put.is_some())
            .map(|e| hash_of(e.spare));
    }
}

/// `map.icon(name, nil)`: the game's own picture back in that sprite.
pub(crate) fn remove(owner: &str, name: &str) {
    let mut icons = icons();
    let (gone, kept): (Vec<Entry>, Vec<Entry>) = std::mem::take(&mut icons.list)
        .into_iter()
        .partition(|e| e.owner == owner && e.name == name);
    icons.list = kept;
    let ours = hold(&mut icons, gone);
    drop(icons);
    if ours {
        settle(Some(owner), restore_in_game);
    }
}

/// Everything `owner` put on the map, as it stops.
pub(crate) fn release(owner: &str) {
    let mut icons = icons();
    let (gone, kept): (Vec<Entry>, Vec<Entry>) = std::mem::take(&mut icons.list)
        .into_iter()
        .partition(|e| e.owner == owner);
    icons.list = kept;
    let ours = hold(&mut icons, gone);
    drop(icons);
    if ours {
        settle(Some(owner), restore_in_game);
    }
}

/// Every resource's, as they all stop. Restores that were refused earlier
/// are tried again too, also when nothing new is let go here.
pub(crate) fn release_all() {
    release_all_with(restore_in_game);
}

fn release_all_with(mut run: impl FnMut(&Restoring) -> crate::game_picture::Restore) {
    let mut icons = icons();
    let gone = std::mem::take(&mut icons.list);
    hold(&mut icons, gone);
    drop(icons);
    settle(None, &mut run);
}

/// FasterMP unloading for good: everything let go, the game's pictures put
/// back (a few tries, as the title may be busy), and the worker closed and
/// joined. A restore the title still refuses is kept, with its receipt, and
/// logged; it is the number returned.
pub(crate) fn finish(m: &crate::Mod) -> usize {
    let left = finish_with(restore_in_game, 1, Duration::ZERO);
    if left > 0 {
        m.log(&format!(
            "map icons: {left} game picture(s) could not be put back before unloading; \
             their sprites stay reserved"
        ));
    }
    left
}

fn finish_with(
    mut run: impl FnMut(&Restoring) -> crate::game_picture::Restore,
    tries: usize,
    wait: Duration,
) -> usize {
    release_all_with(&mut run);
    for _ in 1..tries {
        if icons().restoring.is_empty() {
            break;
        }
        std::thread::sleep(wait);
        settle(None, &mut run);
    }
    // After the pictures: nothing the worker still holds can add to them.
    pool().stop();
    icons().restoring.len()
}

/// Called by the host after unload callbacks, before releasing the DLL.
/// Keep this instance and its receipts alive until every restore is settled.
pub(crate) fn can_unload() -> bool {
    settle(None, restore_in_game);
    let worker_done = pool().reap();
    worker_done && icons().restoring.is_empty()
}

/// Lets these registrations go: their handles are refused from now on, and
/// each one that took a game picture keeps its sprite reserved until the
/// game's picture is back. True when some did.
fn hold(icons: &mut Icons, gone: Vec<Entry>) -> bool {
    let mut any = false;
    for e in gone {
        if let Some((place, old, ours)) = e.put {
            if ours != 0 {
                icons.restoring.push(Restoring {
                    owner: e.owner,
                    spare: e.spare,
                    hash: hash_of(e.spare),
                    place,
                    old,
                    ours,
                });
                any = true;
            }
        }
    }
    any
}

fn restore_in_game(r: &Restoring) -> crate::game_picture::Restore {
    crate::game_picture::put_back(DICTIONARY, r.hash, r.place, r.ours, r.old)
}

/// Tries every restore (`owner`'s, or all): one that is done, or whose
/// texture is known to be gone, frees its sprite; any other stays reserved
/// for the next try.
fn settle(owner: Option<&str>, mut run: impl FnMut(&Restoring) -> crate::game_picture::Restore) {
    use crate::game_picture::Restore;
    let todo: Vec<Restoring> = icons()
        .restoring
        .iter()
        .filter(|r| owner.is_none_or(|o| r.owner == o))
        .cloned()
        .collect();
    for r in todo {
        // Not under the lock: it takes the game's.
        if matches!(run(&r), Restore::Done | Restore::Retired) {
            icons()
                .restoring
                .retain(|x| !(x.spare == r.spare && x.ours == r.ours));
        }
    }
}

/// Puts each picture in where it is not (yet, or since the game loaded the
/// dictionary again), and tries again the restores that were refused, twice
/// a second at most.
pub(crate) fn tick(m: &crate::Mod) {
    {
        let mut icons = icons();
        for note in icons.notes.drain(..) {
            m.log(&note);
        }
        if (icons.list.is_empty() && icons.restoring.is_empty())
            || icons.looked.is_some_and(|t| t.elapsed() < LOOK_EVERY)
        {
            return;
        }
        icons.looked = Some(Instant::now());
    }
    settle(None, restore_in_game);
    let mut icons = icons();
    for e in &mut icons.list {
        let Some(data) = e.data.as_deref() else {
            continue;
        };
        let hash = hash_of(e.spare);
        let ours = e.put.map_or(0, |p| p.2);
        match crate::game_picture::keep_ours(
            DICTIONARY,
            hash,
            ours,
            SIDE as u32,
            SIDE as u32,
            BC7,
            ICON_BYTE,
            data,
        ) {
            Ok(None) => {}
            Ok(Some((place, old, new))) => {
                // keep_ours returns Some only when the current slot no longer
                // contains ours. Its displaced texture is the new receipt,
                // even if the dictionary address was reused.
                e.put = Some((place, old, new));
                e.said = None;
                m.log(&format!(
                    "map icon {} of {} is on the map as {}",
                    e.name, e.owner, SPARE[e.spare]
                ));
            }
            Err(why) => {
                if e.said.as_deref() != Some(why.as_str()) {
                    m.log(&format!(
                        "map icon {} of {} not on the map yet: {why}",
                        e.name, e.owner
                    ));
                    e.said = Some(why);
                }
            }
        }
    }
}

/// Tests that register icons share one list of sprites: they take turns.
#[cfg(test)]
pub(crate) static TEST_TURN: Mutex<()> = Mutex::new(());

/// Waits until `owner`'s pictures are made.
#[cfg(test)]
pub(crate) fn wait_made(owner: &str) {
    for _ in 0..1000 {
        if icons()
            .list
            .iter()
            .filter(|e| e.owner == owner)
            .all(|e| e.data.is_some())
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the pictures of {owner} were not made in 10 s");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_picture::Restore;

    fn turn() -> std::sync::MutexGuard<'static, ()> {
        TEST_TURN.lock().unwrap_or_else(|e| e.into_inner())
    }

    static RAN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    fn count(_: Job) {
        RAN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    static QUEUED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static STARTED: AtomicBool = AtomicBool::new(false);
    static CONTINUE: AtomicBool = AtomicBool::new(false);

    fn hold_worker(job: Job) {
        if job.id == 0 {
            STARTED.store(true, Ordering::Release);
            while !CONTINUE.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
        } else {
            QUEUED.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn stop_cancels_queued_jobs_without_waiting_for_active_work() {
        let mut pool = Pool::new();
        let before = QUEUED.load(Ordering::SeqCst);
        pool.submit(
            hold_worker,
            Job {
                id: 0,
                png: Vec::new(),
            },
        )
        .unwrap();
        while !STARTED.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        for id in 1..4 {
            pool.submit(
                hold_worker,
                Job {
                    id,
                    png: Vec::new(),
                },
            )
            .unwrap();
        }
        pool.stop();
        let pending = !pool.reap();
        CONTINUE.store(true, Ordering::Release);
        while !pool.reap() {
            std::thread::yield_now();
        }
        assert!(pending, "active work keeps the DLL loaded");
        assert_eq!(
            QUEUED.load(Ordering::SeqCst),
            before,
            "queued work was canceled"
        );
    }

    #[test]
    fn the_worker_is_closed_and_joined_and_not_started_again() {
        let mut pool = Pool::new();
        let before = RAN.load(std::sync::atomic::Ordering::SeqCst);
        for id in 0..3 {
            pool.submit(
                count,
                Job {
                    id,
                    png: Vec::new(),
                },
            )
            .unwrap();
        }
        pool.stop();
        while !pool.reap() {
            std::thread::yield_now();
        }
        assert!(
            pool.thread.is_none() && pool.tx.is_none(),
            "nothing is left running"
        );
        assert!(RAN.load(std::sync::atomic::Ordering::SeqCst) - before <= 3);
        assert!(
            pool.submit(
                count,
                Job {
                    id: 9,
                    png: Vec::new()
                }
            )
            .is_err(),
            "no new worker after the final unload"
        );
        assert!(pool.thread.is_none());
    }

    fn pending(owner: &str, spare: usize, ours: usize) -> Restoring {
        Restoring {
            owner: owner.into(),
            spare,
            hash: hash_of(spare),
            place: crate::game_picture::Place {
                dictionary: 1,
                at: 8,
            },
            old: 11,
            ours,
        }
    }

    #[test]
    fn final_teardown_settles_an_earlier_refused_restore_with_nothing_active() {
        let _t = turn();
        // A restore refused earlier, and no active icon at all.
        icons().restoring.push(pending("final-test", 3, 777));
        assert!(icons().list.iter().all(|e| e.owner != "final-test"));
        let mut asked = 0;
        let left = finish_with(
            |r| {
                if r.owner != "final-test" {
                    return Restore::Retry("not this test's");
                }
                asked += 1;
                if asked < 3 {
                    Restore::Retry("busy")
                } else {
                    Restore::Done
                }
            },
            5,
            Duration::ZERO,
        );
        assert_eq!(asked, 3, "tried again until the title took it");
        let _ = left;
        assert!(icons().restoring.iter().all(|r| r.owner != "final-test"));
        // The pool was closed by this: reopen it for the other tests.
        pool().closed = false;
    }

    #[test]
    fn final_teardown_keeps_the_receipt_the_title_refuses() {
        let _t = turn();
        icons().restoring.push(pending("refused-test", 4, 888));
        let left = finish_with(|_| Restore::Retry("busy"), 3, Duration::ZERO);
        assert!(left >= 1);
        {
            let icons = icons();
            let r = icons.restoring.iter().find(|r| r.owner == "refused-test");
            assert!(
                r.is_some_and(|r| r.ours == 888 && r.old == 11),
                "receipt kept"
            );
            assert!(taken(&icons).contains(&4), "sprite still reserved");
        }
        settle(Some("refused-test"), |_| Restore::Retired);
        pool().closed = false;
    }

    #[test]
    fn removed_handles_stay_fallback_after_many_registrations() {
        let _t = turn();
        let image = png(1, 1);
        let owner = "many-handles-test";
        let first = set(owner, "first", &image).unwrap();
        wait_made(owner);
        remove(owner, "first");
        for _ in 0..520 {
            let next = set(owner, "next", &image).unwrap();
            assert_ne!(next, first);
            wait_made(owner);
            remove(owner, "next");
        }
        let mut marks = mark_with(&first);
        resolve(owner, &mut marks);
        assert_eq!(marks[0].icon, None);
        assert!(marks[0].custom_icon.is_some());
        let mut unknown = mark_with("map-icon:18446744073709551615");
        resolve(owner, &mut unknown);
        assert_eq!(unknown[0].icon, None);
    }

    #[test]
    fn handles_are_distinct_from_hashes_and_checkpoint_icons_are_rejected() {
        let mut custom = mark_with("map-icon:42");
        let native = mark_with("0x0000002A");
        assert_eq!(custom[0].custom_icon, Some(42));
        assert_eq!(native[0].custom_icon, None);
        assert_eq!(native[0].icon, Some(42));
        resolve("parser-test", &mut custom);
        assert_eq!(custom[0].icon, None);
        assert!(crate::race::mark(1., 2., 3., "next", None, Some("map-icon:42")).is_err());
        assert!(crate::race::mark(1., 2., 3., "place", None, Some("map-icon:0")).is_err());
    }

    #[test]
    fn names_are_checked() {
        assert!(check_name("car_meet").is_ok());
        assert!(check_name("a-1").is_ok());
        assert!(check_name("").is_err());
        assert!(check_name("has space").is_err());
        assert!(check_name(&"x".repeat(33)).is_err());
    }

    #[test]
    fn spares_are_shared_out() {
        assert_eq!(free_spare(&[]), Some(0));
        assert_eq!(free_spare(&[0, 1]), Some(2), "the first free");
        assert_eq!(free_spare(&[1]), Some(0));
        let all: Vec<usize> = (0..SPARE.len()).collect();
        assert_eq!(free_spare(&all), None);
    }

    #[test]
    fn spares_are_distinct_sprites() {
        let mut hashes: Vec<String> = (0..SPARE.len()).map(sprite_of).collect();
        hashes.sort();
        hashes.dedup();
        assert_eq!(hashes.len(), SPARE.len());
        assert_eq!(
            sprite_of(0),
            "0x21E7915E",
            "blip_emoji_temperament_01, as seen in the game"
        );
    }

    #[test]
    fn a_cut_out_is_one_64_square_of_bc7() {
        let rgba: Vec<u8> = (0..128 * 128)
            .flat_map(|i| {
                if i % 2 == 0 {
                    [10, 200, 30, 255]
                } else {
                    [0, 0, 0, 0]
                }
            })
            .collect();
        assert_eq!(cut_out(128, 128, &rgba).len(), 16 * 16 * 16);
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, w, h);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().unwrap();
            writer
                .write_image_data(&vec![255; (w * h * 4) as usize])
                .unwrap();
        }
        out
    }

    fn mark_with(icon: &str) -> Vec<crate::race::Mark> {
        vec![crate::race::mark(1., 2., 3., "place", None, Some(icon)).unwrap()]
    }

    #[test]
    fn rejects_invalid_and_oversized_pngs() {
        assert!(set("validation-test", "a", b"not a png").is_err());
        assert!(set("validation-test", "a", &vec![0; 300 * 1024 + 1]).is_err());
        assert!(set("validation-test", "a", &png(257, 1)).is_err());
        assert_eq!(png_size(&png(3, 2)).unwrap(), (3, 2));
        assert!(
            set("validation-test", "a", &png(300, 300)).is_err(),
            "over 256 a side is refused by the header"
        );
        assert!(
            icons().list.iter().all(|e| e.owner != "validation-test"),
            "a refused registration holds no place"
        );
    }

    #[test]
    fn a_refused_registration_costs_no_work() {
        let _t = turn();
        let image = png(1, 1);
        let owner = "early-test";
        for i in 0..8 {
            set(owner, &format!("icon{i}"), &image).unwrap();
        }
        // The ninth is refused before anything is decoded: a PNG whose data
        // is not valid but whose header is, is refused for the count, not
        // for the data.
        let mut broken = png(1, 1);
        let n = broken.len();
        broken[n - 20] ^= 0xFF;
        assert_eq!(
            set(owner, "ninth", &broken).unwrap_err(),
            "a resource may use at most 8 map icons"
        );
        wait_made(owner);
        release(owner);
    }

    #[test]
    fn handles_are_scoped_to_their_registration() {
        let _t = turn();
        let image = png(1, 1);
        let owner = "handle-test";
        let handle = set(owner, "one", &image).unwrap();
        assert_eq!(set(owner, "one", &image).unwrap(), handle, "kept");
        assert!(set(owner, "one", &png(2, 2)).is_err(), "remove it first");
        assert!(
            !(0..SPARE.len()).any(|i| sprite_of(i) == handle),
            "a handle is not a stock sprite's hash"
        );
        wait_made(owner);

        // Not on the map yet: the mark's own kind.
        let mut marks = mark_with(&handle);
        resolve(owner, &mut marks);
        assert_eq!(marks[0].icon, None);

        // On the map (as `tick` leaves it): its sprite, for its owner only.
        let spare = {
            let mut icons = icons();
            let e = icons.list.iter_mut().find(|e| e.owner == owner).unwrap();
            e.put = Some((
                crate::game_picture::Place {
                    dictionary: 1,
                    at: 8,
                },
                11,
                22,
            ));
            e.spare
        };
        let mut marks = mark_with(&handle);
        resolve(owner, &mut marks);
        assert_eq!(marks[0].icon, Some(hash_of(spare)));
        let mut marks = mark_with(&handle);
        resolve("someone-else", &mut marks);
        assert_eq!(marks[0].icon, None, "another resource can't use it");

        // A stock sprite passes through.
        let mut marks = mark_with("blip_race");
        resolve(owner, &mut marks);
        assert!(marks[0].icon.is_some());

        // Gone: the handle is refused, also after the sprite is reused.
        remove(owner, "one");
        let mut marks = mark_with(&handle);
        resolve(owner, &mut marks);
        assert_eq!(marks[0].icon, None);
        settle(Some(owner), |_| Restore::Done);
        let again = set("handle-test-2", "two", &image).unwrap();
        assert_ne!(again, handle);
        wait_made("handle-test-2");
        let mut marks = mark_with(&handle);
        resolve("handle-test-2", &mut marks);
        assert_eq!(marks[0].icon, None, "the old handle stays dead");
        release("handle-test-2");
        settle(None, |_| Restore::Done);
    }

    #[test]
    fn a_sprite_stays_reserved_until_the_game_picture_is_back() {
        let _t = turn();
        let image = png(1, 1);
        let owner = "restore-test";
        set(owner, "one", &image).unwrap();
        wait_made(owner);
        let spare = {
            let mut icons = icons();
            let e = icons.list.iter_mut().find(|e| e.owner == owner).unwrap();
            e.put = Some((
                crate::game_picture::Place {
                    dictionary: 1,
                    at: 8,
                },
                11,
                22,
            ));
            e.spare
        };
        // Let it go while the game refuses the swap.
        let mut icons_now = icons();
        let (gone, kept): (Vec<Entry>, Vec<Entry>) = std::mem::take(&mut icons_now.list)
            .into_iter()
            .partition(|e| e.owner == owner);
        icons_now.list = kept;
        assert!(hold(&mut icons_now, gone));
        assert!(taken(&icons_now).contains(&spare), "reserved");
        drop(icons_now);

        settle(Some(owner), |_| Restore::Retry("busy"));
        assert!(
            taken(&icons()).contains(&spare),
            "still reserved after a refusal"
        );
        let other = set("restore-test-2", "x", &image).unwrap();
        wait_made("restore-test-2");
        assert!(
            icons().list.iter().all(|e| e.spare != spare),
            "nobody else is given it, got {other}"
        );

        settle(Some(owner), |_| Restore::Done);
        assert!(
            !icons().restoring.iter().any(|r| r.owner == owner),
            "free once the game picture is back"
        );
        release("restore-test-2");
        settle(None, |_| Restore::Retired);
    }

    #[test]
    fn registration_is_bounded() {
        let _t = turn();
        let image = png(1, 1);
        let owner = "limit-test";
        for i in 0..8 {
            let name = format!("icon{i}");
            let handle = set(owner, &name, &image).unwrap();
            assert_eq!(set(owner, &name, &image).unwrap(), handle);
        }
        assert!(set(owner, "ninth", &image).is_err());
        wait_made(owner);
        remove(owner, "icon0");
        settle(Some(owner), |_| Restore::Done);
        assert!(set(owner, "ninth", &image).is_ok());
        wait_made(owner);
        release(owner);
        settle(None, |_| Restore::Done);
    }

    #[test]
    fn a_bad_png_body_is_dropped_by_the_worker() {
        let _t = turn();
        // A good header with a broken body: the header check passes, the
        // worker's decode fails and the registration is taken back.
        let mut broken = png(4, 4);
        let n = broken.len();
        for b in &mut broken[n / 2..n - 12] {
            *b ^= 0xA5;
        }
        let owner = "broken-test";
        let handle = set(owner, "b", &broken).unwrap();
        wait_made(owner);
        assert!(icons().list.iter().all(|e| e.owner != owner));
        let mut marks = mark_with(&handle);
        resolve(owner, &mut marks);
        assert_eq!(marks[0].icon, None);
        assert!(
            icons()
                .notes
                .iter()
                .any(|n| n.contains("broken-test") || n.contains("of broken-test"))
        );
        icons().notes.clear();
    }
}
