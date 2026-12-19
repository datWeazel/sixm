//! A mod host that needs nothing of larp but to be loaded: it finds the
//! mapped title, hooks its script update, and runs the DLLs in the `sixm`
//! folder beside itself with `larp_mod_api`, as our larp does.

#[path = "runtime/guard.rs"]
mod guard;
#[path = "runtime/mods.rs"]
mod mods;
#[path = "runtime/world.rs"]
mod world;
mod host;
mod pad;

// Increment for every distinct released host, independent of the client build.
#[unsafe(no_mangle)]
pub static SIXM_HELPER_VERSION: [u8; 24] = *b"SIXM-HOST-V1:0000000002;";

/// Signals that this host polls larp_mod_can_unload before releasing a mod.
#[unsafe(no_mangle)]
pub extern "C" fn larp_host_deferred_unload_v1() {}

static EXISTING_API_HOST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// API-enabled runners may scan the bridge alongside the client. Let their
/// complete API v4 own initialization instead of installing a second hook.
#[unsafe(no_mangle)]
pub extern "C" fn larp_mod_main(api: *const larp_mod_api::Api) {
    if !api.is_null() {
        // SAFETY: the runner supplies a mod API pointer; inspect only its v1 header.
        let size = unsafe { api.cast::<u32>().read() };
        let version = unsafe { api.cast::<u32>().add(1).read() };
        if version >= 4 && size as usize >= std::mem::size_of::<larp_mod_api::Api>() {
            EXISTING_API_HOST.store(true, std::sync::atomic::Ordering::Release);
        }
    }
}

/// What `mods` asks of larp's native trace, which a stock larp has none of.
mod scripttrace {
    pub(crate) fn started(_hash: u32, _id: u32) {}
    pub(crate) fn set_blocked(_native: u64, _on: bool) -> Result<(), String> {
        Err("blocking natives needs our larp".into())
    }
    pub(crate) fn blocked_list() -> String {
        String::new()
    }
}

mod hooks {
    use std::sync::atomic::{AtomicU32, Ordering};

    pub(crate) static TLS_INDEX: AtomicU32 = AtomicU32::new(0);

    /// The title's static TLS block on this thread.
    pub(crate) fn title_tls_block() -> usize {
        let array: usize;
        // SAFETY: reads the TEB's pointer to the calling thread's TLS array.
        unsafe { std::arch::asm!("mov {}, gs:[0x58]", out(reg) array, options(nostack, readonly, preserves_flags)) };
        let index = TLS_INDEX.load(Ordering::Relaxed) as usize;
        // SAFETY: the array has a slot for every TLS index of the process.
        unsafe { ((array + index * 8) as *const usize).read() }
    }
}

#[unsafe(no_mangle)]
extern "system" fn DllMain(module: usize, reason: u32, _: usize) -> i32 {
    if reason == 1 {
        // API loaders can release a DLL after inspecting its exports. Keep
        // our worker and any installed callbacks valid for the process life.
        let mut pinned = std::ptr::null_mut();
        unsafe {
            windows_sys::Win32::System::LibraryLoader::GetModuleHandleExW(
                0x0000_0001 | 0x0000_0004, // PIN | FROM_ADDRESS
                DllMain as *const () as _,
                &mut pinned,
            );
        }
        // Nothing may be waited for here: the work is a thread's.
        std::thread::spawn(move || host::run(module));
    }
    1
}

/// Diagnostic export: the real table supplied to larp_mod_main, not a
/// relabelled older ABI. Kept separate from the runner's own API crate.
#[unsafe(no_mangle)]
pub extern "C" fn sixm_host_abi_version() -> u32 { mods::api().version }

#[unsafe(no_mangle)]
pub extern "C" fn sixm_host_api_size() -> u32 { mods::api().size }

#[cfg(test)]
mod tests {
    #[test]
    fn neo_bridge_supplies_the_complete_sixm_v4_table() {
        assert_eq!(super::sixm_host_abi_version(), 4);
        assert_eq!(super::sixm_host_api_size() as usize, std::mem::size_of::<larp_mod_api::Api>());
        assert_eq!(std::mem::offset_of!(larp_mod_api::Api, typed) + 8,
            super::sixm_host_api_size() as usize);
        assert!(larp_mod_api::Mod::new(super::mods::api(), "abi-smoke").is_some());
        // A v3 header or a truncated v4 table must still be refused.
        for legacy in [true, false] {
            let mut copy = Box::new(unsafe { std::ptr::read(super::mods::api()) });
            if legacy { copy.version = 3; } else { copy.size -= 8; }
            assert!(larp_mod_api::Mod::new(Box::leak(copy), "abi-smoke").is_none());
        }
    }

    #[test]
    fn complete_existing_api_host_owns_client_initialization() {
        use std::sync::atomic::Ordering;
        super::larp_mod_main(std::ptr::null());
        assert!(!super::EXISTING_API_HOST.load(Ordering::Acquire));
        let mut header = [184u32, 3];
        super::larp_mod_main(header.as_ptr().cast());
        assert!(!super::EXISTING_API_HOST.load(Ordering::Acquire));
        header = [8, 4];
        super::larp_mod_main(header.as_ptr().cast());
        assert!(!super::EXISTING_API_HOST.load(Ordering::Acquire));
        header = [184, 4];
        super::larp_mod_main(header.as_ptr().cast());
        assert!(super::EXISTING_API_HOST.load(Ordering::Acquire));
        super::EXISTING_API_HOST.store(false, Ordering::Release);
    }
}
