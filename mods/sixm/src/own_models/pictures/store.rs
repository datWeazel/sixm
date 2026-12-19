//! A page-file-backed ledger that outlives replaceable sixm DLLs.
use std::{cell::UnsafeCell, ffi::c_void, mem::size_of, ptr::NonNull,
    sync::atomic::{AtomicU32, Ordering::{Acquire, Release, Relaxed}}};

pub(super) const BUSY: &str = "picture store is busy";
pub(super) const OPEN: &str = "picture store unavailable: restart the game to change pictures";
pub(super) const LAYOUT: &str = "picture store from another build: restart the game to change pictures";
const READY: u32 = 0x3650_5542;
const MAGIC: u64 = 0x5349_584d_5049_4353;
const VERSION: u32 = 1;
const LIMIT: usize = 128;
const MAX_BYTES: u64 = 256 << 20;
const PENDING: u32 = 1;
const COMPLETE: u32 = 2;
const FAILED: u32 = 3;

pub(super) type Digest = [u8; 32];

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Receipt {
    pub texture: u64,
    pub view: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Record {
    digest: Digest,
    name: u32,
    state: u32,
    bytes: u64,
    receipt: Receipt,
}

#[repr(C)]
struct Ledger {
    magic: u64,
    version: u32,
    size: u32,
    process_started: u64,
    generation: u64,
    bytes: u64,
    used: u32,
    made: u32,
    records: [Record; LIMIT],
}

// Fixed layout, only integer fields and arrays, never DLL pointers/references.
// The two words' offsets must stay fixed for future incompatible versions.
#[repr(C)]
struct Shared {
    ready: AtomicU32,
    lock: AtomicU32,
    ledger: UnsafeCell<Ledger>,
}
const _: () = assert!(size_of::<Shared>() == 8248);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Decision {
    Reuse(Receipt),
    Reserved(Ticket),
    Wait,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Ticket {
    index: usize,
    digest: Digest,
    pub name: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Stats {
    pub made: u32,
    pub bytes: u64,
}

struct Held<'a>(&'a AtomicU32);
impl Drop for Held<'_> {
    fn drop(&mut self) { self.0.store(0, Release); }
}

pub(super) struct Store {
    ptr: NonNull<Shared>,
    pub generation: u64,
    pub adopted: bool,
}
// SAFETY: the mapped pages stay alive until this view is dropped. Ledger data
// is accessed only under the inter-generation atomic lock.
unsafe impl Send for Store {}
unsafe impl Sync for Store {}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> *mut c_void;
    fn GetProcessTimes(p: *mut c_void, create: *mut u64, exit: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
    fn GetLastError() -> u32;
    fn CreateFileMappingW(file: *mut c_void, attr: *const c_void, protect: u32, hi: u32, lo: u32, name: *const u16) -> *mut c_void;
    fn OpenFileMappingW(access: u32, inherit: i32, name: *const u16) -> *mut c_void;
    fn MapViewOfFile(handle: *mut c_void, access: u32, hi: u32, lo: u32, bytes: usize) -> *mut c_void;
    fn UnmapViewOfFile(view: *const c_void) -> i32;
    fn CloseHandle(handle: *mut c_void) -> i32;
}

fn started() -> Result<u64, &'static str> {
    let (mut create, mut exit, mut kernel, mut user) = (0, 0, 0, 0);
    // SAFETY: GetCurrentProcess yields a pseudo-handle; all four FILETIMEs
    // are writable eight-byte slots and used only during the call.
    let ok = unsafe { GetProcessTimes(GetCurrentProcess(), &mut create, &mut exit, &mut kernel, &mut user) };
    (ok != 0 && create != 0).then_some(create).ok_or(OPEN)
}

impl Store {
    pub(super) fn open() -> Result<Self, &'static str> {
        Self::open_named(&format!(r"Local\sixm-pictures-{}", std::process::id()), started()?)
    }

    fn open_named(name: &str, instance: u64) -> Result<Self, &'static str> {
        const FILE_MAP_WRITE: u32 = 2;
        const PAGE_READWRITE: u32 = 4;
        const ERROR_ALREADY_EXISTS: u32 = 183;
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: the name has one trailing NUL and is live throughout. The
        // INVALID_HANDLE_VALUE pseudo-handle makes this mapping page-file-backed.
        let (handle, created) = unsafe {
            let existing = OpenFileMappingW(FILE_MAP_WRITE, 0, name.as_ptr());
            if existing.is_null() {
                let h = CreateFileMappingW(
                    (-1isize) as *mut c_void, std::ptr::null(), PAGE_READWRITE,
                    0, size_of::<Shared>() as u32, name.as_ptr(),
                );
                let created = !h.is_null() && GetLastError() != ERROR_ALREADY_EXISTS;
                (h, created)
            } else {
                (existing, false)
            }
        };
        if handle.is_null() { return Err(OPEN); }
        // SAFETY: map precisely the length used by Shared, read/write.
        let ptr = NonNull::new(unsafe { MapViewOfFile(handle, FILE_MAP_WRITE, 0, 0, size_of::<Shared>()) }.cast::<Shared>());
        let Some(ptr) = ptr else {
            // Keep an existing store untouched, and do not keep a failed new
            // mapping alive. A different-size mapping also fails closed here.
            unsafe { CloseHandle(handle); }
            return Err(if created { OPEN } else { LAYOUT });
        };
        let mut store = Self { ptr, generation: 0, adopted: !created };
        if created {
            // New page-file pages are zeroed. Only the creator writes the
            // initial POD; another opener cannot read it until READY.
            let ledger = Ledger {
                magic: MAGIC, version: VERSION, size: size_of::<Shared>() as u32,
                process_started: instance, generation: 1, bytes: 0, used: 0, made: 0,
                records: [Record::default(); LIMIT],
            };
            unsafe { std::ptr::addr_of_mut!((*ptr.as_ptr()).ledger).write(UnsafeCell::new(ledger)); }
            store.shared().ready.store(READY, Release);
            store.generation = 1;
            // Intentionally keep this one creator handle open until process exit.
        } else {
            // The creator's process anchor remains open. Each later DLL keeps
            // a mapped view, not another permanently leaked handle.
            unsafe { CloseHandle(handle); }
            let generation = store.with_ledger(|l| {
                if l.process_started != instance { return Err(LAYOUT); }
                l.generation = l.generation.checked_add(1).ok_or(LAYOUT)?;
                Ok(l.generation)
            })??;
            store.generation = generation;
        }
        Ok(store)
    }

    fn shared(&self) -> &Shared {
        // SAFETY: valid exact-size mapped view, held for self's lifetime.
        unsafe { self.ptr.as_ref() }
    }

    fn with_ledger<R>(&self, f: impl FnOnce(&mut Ledger) -> R) -> Result<R, &'static str> {
        let shared = self.shared();
        match shared.ready.load(Acquire) {
            0 => return Err(BUSY), // the current creator has not published yet
            READY => (),
            _ => return Err(LAYOUT),
        }
        if shared.lock.compare_exchange(0, 1, Acquire, Relaxed).is_err() { return Err(BUSY); }
        let _held = Held(&shared.lock);
        // SAFETY: READY published the initialized data. This is the only holder
        // of the single shared lock; no reference escapes through the closure.
        let l = unsafe { &mut *shared.ledger.get() };
        if l.magic != MAGIC || l.version != VERSION || l.size != size_of::<Shared>() as u32
            || l.used as usize > LIMIT || l.made > l.used || l.bytes > MAX_BYTES {
            return Err(LAYOUT);
        }
        Ok(f(l))
    }

    pub(super) fn stats(&self) -> Result<Stats, &'static str> {
        self.with_ledger(|l| Stats { made: l.made, bytes: l.bytes })
    }

    /// A tagged stock reference needs no test. A plain view is eligible for
    /// replacement only if it was previously recorded in our process store.
    pub(super) fn knows_view(&self, view: usize) -> Result<bool, &'static str> {
        self.with_ledger(|l| l.records[..l.used as usize].iter()
            .any(|r| r.state == COMPLETE && r.receipt.view == view as u64))
    }

    pub(super) fn reserve(&self, digest: Digest, bytes: usize, may_make: bool) -> Result<Decision, &'static str> {
        self.with_ledger(|l| {
            let used = l.used as usize;
            let entries = &l.records[..used];
            if let Some(r) = entries.iter().find(|r| r.digest == digest) {
                return match r.state {
                    COMPLETE => Ok(Decision::Reuse(r.receipt)),
                    PENDING => Ok(Decision::Wait),
                    FAILED => Err("picture factory failed earlier"),
                    _ => Err(LAYOUT),
                };
            }
            if !may_make { return Ok(Decision::Wait); }
            if used == LIMIT { return Err("process picture count reached"); }
            let charge = u64::try_from(bytes).map_err(|_| LAYOUT)?;
            let total = l.bytes.checked_add(charge).filter(|n| *n <= MAX_BYTES)
                .ok_or("process picture bytes reached")?;
            let name = u32::from_be_bytes(digest[..4].try_into().unwrap());
            if entries.iter().any(|r| r.name == name) { return Err("picture name collision"); }
            l.records[used] = Record { digest, name, state: PENDING, bytes: charge, receipt: Receipt::default() };
            l.used += 1;
            l.bytes = total; // Charge before unlocking and before calling the factory.
            Ok(Decision::Reserved(Ticket { index: used, digest, name }))
        })?
    }

    pub(super) fn finish(&self, ticket: Ticket, receipt: Option<Receipt>) -> Result<(), &'static str> {
        self.with_ledger(|l| {
            let r = l.records.get_mut(ticket.index).filter(|r| r.state == PENDING && r.digest == ticket.digest)
                .ok_or(LAYOUT)?;
            if let Some(receipt) = receipt {
                r.receipt = receipt;
                r.state = COMPLETE;
                l.made += 1;
            } else {
                r.state = FAILED;
            }
            Ok(())
        })?
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        // SAFETY: this generation owns exactly this view, not the anchor.
        unsafe { UnmapViewOfFile(self.ptr.as_ptr().cast()); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    static N: AtomicUsize = AtomicUsize::new(0);

    fn name() -> String {
        format!(r"Local\sixm-pictures-test-{}-{}", std::process::id(), N.fetch_add(1, Relaxed))
    }
    fn digest(id: u8) -> Digest { [id; 32] }

    fn make(store: &Store, id: u8, bytes: usize, calls: &mut usize) -> Result<Receipt, &'static str> {
        match store.reserve(digest(id), bytes, true)? {
            Decision::Reuse(r) => Ok(r),
            Decision::Reserved(t) => {
                *calls += 1;
                let r = Receipt { texture: 100 + u64::from(id), view: 200 + u64::from(id) };
                store.finish(t, Some(r))?;
                Ok(r)
            }
            Decision::Wait => Err(BUSY),
        }
    }

    #[test]
    fn later_generation_adopts_and_only_makes_the_new_picture() {
        let (name, time, mut calls) = (name(), started().unwrap(), 0);
        let first = Store::open_named(&name, time).unwrap();
        assert_eq!((first.generation, first.adopted), (1, false));
        let a = make(&first, 1, 64, &mut calls).unwrap();
        drop(first);
        let next = Store::open_named(&name, time).unwrap();
        assert_eq!((next.generation, next.adopted), (2, true));
        assert_eq!(next.stats().unwrap(), Stats { made: 1, bytes: 64 });
        assert_eq!(make(&next, 1, 64, &mut calls).unwrap(), a);
        assert!(next.knows_view(a.view as usize).unwrap());
        assert!(!next.knows_view(999).unwrap());
        make(&next, 2, 128, &mut calls).unwrap();
        assert_eq!(calls, 2);
        assert_eq!(next.stats().unwrap(), Stats { made: 2, bytes: 192 });
    }

    #[test]
    fn capacity_and_reserved_name_survive_reload() {
        let (name, time, mut calls) = (name(), started().unwrap(), 0);
        let first = Store::open_named(&name, time).unwrap();
        for i in 0..LIMIT {
            make(&first, i as u8, 1, &mut calls).unwrap();
        }
        drop(first);
        let next = Store::open_named(&name, time).unwrap();
        assert_eq!(make(&next, 255, 1, &mut calls), Err("process picture count reached"));
        assert_eq!(calls, LIMIT);
        let name = self::name();
        let first = Store::open_named(&name, time).unwrap();
        make(&first, 7, MAX_BYTES as usize, &mut calls).unwrap();
        drop(first);
        let next = Store::open_named(&name, time).unwrap();
        assert_eq!(make(&next, 8, 1, &mut calls), Err("process picture bytes reached"));
        let mut same_name = digest(7);
        same_name[31] = 3;
        assert_eq!(next.reserve(same_name, 0, true), Err("picture name collision"));
        assert_eq!(next.stats().unwrap().bytes, MAX_BYTES);
    }

    #[test]
    fn generations_do_not_double_charge_while_factory_is_in_flight() {
        let (name, time) = (name(), started().unwrap());
        let first = Store::open_named(&name, time).unwrap();
        let Decision::Reserved(t) = first.reserve(digest(1), 64, true).unwrap() else { panic!() };
        // The second opener can acquire the shared lock before the first
        // finishes, just as a reentrant/overlapping factory client could.
        let (entered, wait_entered) = std::sync::mpsc::channel();
        let (finished, wait_finished) = std::sync::mpsc::channel();
        let r = Receipt { texture: 100, view: 200 };
        let thread = std::thread::spawn(move || {
            let next = Store::open_named(&name, time).unwrap();
            assert_eq!(next.reserve(digest(1), 64, true), Ok(Decision::Wait));
            assert_eq!(next.stats().unwrap(), Stats { made: 0, bytes: 64 });
            entered.send(()).unwrap();
            wait_finished.recv().unwrap();
            assert_eq!(next.reserve(digest(1), 64, true), Ok(Decision::Reuse(r)));
            assert_eq!(next.stats().unwrap(), Stats { made: 1, bytes: 64 });
        });
        wait_entered.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        first.finish(t, Some(r)).unwrap();
        finished.send(()).unwrap();
        thread.join().unwrap();
    }

    #[test]
    fn mismatched_or_unopenable_store_cannot_create_pictures() {
        let (name, time, mut calls) = (name(), started().unwrap(), 0);
        let first = Store::open_named(&name, time).unwrap();
        assert_eq!(Store::open_named(&name, time + 1).err(), Some(LAYOUT));
        first.with_ledger(|l| l.version += 1).unwrap();
        let open_and_make = |name: &str, calls: &mut usize| {
            Store::open_named(name, time).and_then(|s| make(&s, 4, 64, calls))
        };
        assert_eq!(open_and_make(&name, &mut calls), Err(LAYOUT));
        // A backslash after Local\ is not a valid kernel object name.
        assert_eq!(open_and_make(r"Local\bad\picture", &mut calls), Err(OPEN));
        assert_eq!(calls, 0);
    }
}
