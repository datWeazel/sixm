//! Hooks on a title function's entry: its first bytes (pushes and
//! `sub rsp, imm8` only, which run anywhere) move to a trampoline, and the
//! entry jumps (5 bytes, `jmp rel32`) to a near page of ours, which jumps on
//! to our function. Ours calls the trampoline to run the title's code.
//!
//! Every slot of the page is 64 bytes: a far jump to ours at +0 and the
//! trampoline (the moved bytes, a far jump back) at +16. Pages are never
//! freed: a thread may still be in one when the mod unloads.

pub(crate) struct Entry {
    pub what: &'static str,
    pub rva: usize,
    /// The entry as it must be.
    pub bytes: &'static [u8],
    /// How many of them move: whole instructions without a place of their own.
    pub moved: usize,
}

const SLOT: usize = 64;

/// The entries ready to be changed: the trampolines are already in place.
pub(crate) struct Ready {
    pub trampolines: Vec<usize>,
    jumps: Vec<(usize, Vec<u8>)>,
    restore: Vec<(usize, Vec<u8>)>,
}

/// Entries changed by [`commit`]; [`restore`] puts them back.
pub(crate) struct Hooked {
    restore: Vec<(usize, Vec<u8>)>,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn VirtualAlloc(at: *const std::ffi::c_void, len: usize, kind: u32, protect: u32) -> *mut u8;
    fn FlushInstructionCache(process: isize, at: *const u8, len: usize) -> i32;
}

/// A fresh RWX page within a rel32 jump of `near`.
pub(crate) fn page_near(near: usize) -> Option<usize> {
    const STEP: usize = 0x1_0000;
    let start = near & !(STEP - 1);
    for i in 1..0x7000usize {
        for at in [start.checked_sub(i * STEP), start.checked_add(i * STEP)].into_iter().flatten() {
            // SAFETY: asks for a fresh page at `at`; null when that is taken.
            let p = unsafe { VirtualAlloc(at as *const _, 4096, 0x3000, 0x40) } as usize;
            if p != 0 {
                return Some(p);
            }
        }
    }
    None
}

/// A fresh RWX page anywhere, for code that must outlive the mod.
pub(crate) fn page() -> Option<usize> {
    // SAFETY: a fresh page of our own.
    Some(unsafe { VirtualAlloc(std::ptr::null(), 4096, 0x3000, 0x40) } as usize).filter(|&p| p != 0)
}

pub(crate) fn flush(at: usize, len: usize) {
    // SAFETY: our own code.
    unsafe { FlushInstructionCache(-1, at as *const u8, len) };
}

pub(crate) fn far_jump(to: usize) -> [u8; 14] {
    let mut j = [0xFF, 0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    j[6..].copy_from_slice(&(to as u64).to_le_bytes());
    j
}

/// `jmp rel32` from `at` to `to`, padded with `nop` to `len` bytes.
pub(crate) fn near_jump(at: usize, to: usize, len: usize) -> Option<Vec<u8>> {
    let rel = i32::try_from(to as i64 - (at as i64 + 5)).ok()?;
    let mut j = vec![0x90u8; len.max(5)];
    j[0] = 0xE9;
    j[1..5].copy_from_slice(&rel.to_le_bytes());
    Some(j)
}

/// Whether `bytes[..moved]` are pushes, and at most one `sub rsp, imm8` ending there: none of
/// them is relative, so they run anywhere.
pub(crate) fn movable(bytes: &[u8], moved: usize) -> bool {
    if moved < 5 || moved > bytes.len() || 16 + moved + 14 > SLOT {
        return false;
    }
    let m = &bytes[..moved];
    let mut i = 0;
    while i < m.len() {
        match m[i] {
            0x50..=0x57 => i += 1,
            0x41 if m.get(i + 1).is_some_and(|b| (0x50..=0x57).contains(b)) => i += 2,
            0x48 if m.get(i + 1..i + 3) == Some(&[0x83, 0xEC]) && i + 4 == m.len() => return true,
            _ => return false,
        }
    }
    i == m.len()
}

/// Compares the entries and builds their trampolines; nothing of the title
/// changes yet.
pub(crate) fn prepare(base: usize, list: &[(&Entry, usize)]) -> Result<Ready, String> {
    if list.is_empty() || list.len() * SLOT > 4096 {
        return Err("hooks: 1 to 64 entries".into());
    }
    for (e, _) in list {
        if !movable(e.bytes, e.moved) {
            return Err(format!("{}: its entry cannot move", e.what));
        }
        let mut now = vec![0u8; e.bytes.len()];
        if !crate::pool::copy(base + e.rva, &mut now) {
            return Err(format!("{} is not readable", e.what));
        }
        if now != e.bytes {
            return Err(format!("{} is not as expected (another hook?): {now:02X?}", e.what));
        }
    }
    let page = page_near(base + list[0].0.rva).ok_or("no page near the title")?;
    let mut ready = Ready { trampolines: Vec::new(), jumps: Vec::new(), restore: Vec::new() };
    for (i, (e, to)) in list.iter().enumerate() {
        let at = base + e.rva;
        let slot = page + i * SLOT;
        let mut code = far_jump(*to).to_vec();
        code.resize(16, 0xCC);
        code.extend_from_slice(&e.bytes[..e.moved]);
        code.extend_from_slice(&far_jump(at + e.moved));
        // SAFETY: our own page, SLOT bytes per entry.
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), slot as *mut u8, code.len()) };
        ready.trampolines.push(slot + 16);
        ready.jumps.push((at, near_jump(at, slot, e.moved).ok_or("the page is out of a jump's reach")?));
        ready.restore.push((at, e.bytes[..e.moved].to_vec()));
    }
    flush(page, list.len() * SLOT);
    Ok(ready)
}

/// Changes the entries (once their trampolines are where the hooks find them).
pub(crate) fn commit(ready: Ready) -> Result<Hooked, String> {
    for (at, j) in &ready.jumps {
        crate::pool::patch(*at, j);
    }
    let hooked = Hooked { restore: ready.restore };
    for (at, j) in &ready.jumps {
        let mut now = vec![0u8; j.len()];
        if !crate::pool::copy(*at, &mut now) || now != *j {
            restore(&hooked);
            return Err("an entry could not be changed".into());
        }
    }
    Ok(hooked)
}

/// The entries as they were; then time for calls already in ours to leave.
pub(crate) fn restore(hooked: &Hooked) {
    restore_entries(hooked);
    std::thread::sleep(std::time::Duration::from_millis(200));
}

pub(crate) fn restore_entries(hooked: &Hooked) {
    for (at, bytes) in &hooked.restore {
        crate::pool::patch(*at, bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_near_jump_reaches_and_pads() {
        assert_eq!(near_jump(0x1_4000_0000, 0x1_4000_1000, 7).unwrap(), vec![0xE9, 0xFB, 0x0F, 0, 0, 0x90, 0x90]);
        assert_eq!(&near_jump(0x1_4000_1000, 0x1_4000_0000, 5).unwrap()[1..5], &(-0x1005i32).to_le_bytes());
        assert!(near_jump(0x1_0000_0000, 0x9_0000_0000, 5).is_none());
    }

    #[test]
    fn only_pushes_and_a_stack_frame_move() {
        assert!(movable(&[0x56, 0x48, 0x83, 0xEC, 0x30, 0x83], 5));
        assert!(movable(&[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x78], 16));
        // Cut inside the sub, or a jump with a place of its own.
        assert!(!movable(&[0x56, 0x48, 0x83, 0xEC, 0x30], 4));
        assert!(!movable(&[0x56, 0x48, 0x83, 0xEC, 0x30, 0x0F, 0x88], 7));
        assert!(!movable(&[0xE8, 0, 0, 0, 0], 5));
        // Pushes alone, ending on a whole one (the stores' place functions).
        assert!(movable(&[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x81, 0xEC], 5));
        assert!(!movable(&[0x41, 0x56, 0x56, 0x57, 0x41, 0x55], 5));
    }
}
