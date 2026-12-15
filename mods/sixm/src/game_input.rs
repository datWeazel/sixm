//! Keeps the runner's own input from the game while sixm holds it.
//!
//! On the stock runner with `sixm_host`, `capture_input` lets mods see the
//! keys but cannot keep them from the title. The runner (`larp.exe`) reads
//! the keyboard and mouse as raw input, keys with `GetAsyncKeyState` and
//! the pad with `XInputGetState`, and holds the cursor in the middle of the
//! window (`SetCursorPos`, `ClipCursor`) for mouse look. While sixm holds
//! the input those calls of the runner's, and only the runner's (its import
//! table is patched), see nothing pressed, and the cursor is left free in
//! the window. sixm's own reads go through its own imports and see all.
//!
//! The runner also takes keys from the window's messages (`WM_KEYDOWN`),
//! as GotTwoApples found (TideOPL, GPL-3.0-or-later: its HookHub blocks
//! them in the window procedure while its menu or a text box is open).
//! `sixm_host` stands its own procedure before the game's, to read typing
//! from those messages, and hands each on with `CallWindowProcW`: that one
//! import of the host's is patched, so the host still sees every key (a
//! chat box gets its text) and only the game's procedure misses the key
//! presses and characters.
//!
//! The runner's procedure also hands mouse messages (`WM_LBUTTONDOWN` and
//! the other buttons) to a pointer of its own, which clicks the game's own
//! screens. So the buttons are kept from it as well: a click in a sixm menu
//! is the menu's alone, and does not also press what is behind it.
//!
//! Some runners (VODKA's) take key presses straight from their message
//! loop, before any window procedure: so while sixm holds the input, a
//! hook on the window thread's messages (`WH_GETMESSAGE`) turns each key
//! press into nothing as it leaves the queue, for every loop and procedure,
//! after making its character (`TranslateMessage`): the host still gets
//! the typing (a chat box its text), and the runner no W to walk with.
//!
//! Other mods in the process (an overlay's menu key, say) read the keys
//! themselves: their `GetAsyncKeyState`, `GetKeyState` and
//! `GetKeyboardState` see nothing pressed too while sixm holds the input.
//! Not sixm's, not the host's (it reads the keys for sixm), and not SDL3's
//! (sixm reads the pads through it).
//!
//! Releases still reach the game, so a key held when a menu opens is not
//! left down. Everything is put back when the mod is unloaded.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Whether the game is kept from the input now.
static BLOCKED: AtomicBool = AtomicBool::new(false);
/// Hooked calls in flight.
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
/// What each patched import held: (entry, ours, theirs).
static PATCHES: Mutex<Vec<(usize, usize, usize)>> = Mutex::new(Vec::new());

static RAW_INPUT: AtomicUsize = AtomicUsize::new(0);
static ASYNC_KEY: AtomicUsize = AtomicUsize::new(0);
static XINPUT: AtomicUsize = AtomicUsize::new(0);
static SET_CURSOR: AtomicUsize = AtomicUsize::new(0);
static CLIP_CURSOR: AtomicUsize = AtomicUsize::new(0);
static CALL_PROC: AtomicUsize = AtomicUsize::new(0);
static KEY_STATE: AtomicUsize = AtomicUsize::new(0);
/// user32's own GetAsyncKeyState, for other modules' reads: the runner's
/// original (`ASYNC_KEY`) may be another mod's wrapper.
static OTHER_ASYNC_KEY: AtomicUsize = AtomicUsize::new(0);
static KEYBOARD_STATE: AtomicUsize = AtomicUsize::new(0);
/// The hook on the game window thread's messages, if set.
static MESSAGE_HOOK: AtomicUsize = AtomicUsize::new(0);
/// The thread it was set on (or last failed on): a window made again on
/// another thread gets the hook again.
static MESSAGE_THREAD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Modules whose imports were looked at already.
static LOOKED_AT: Mutex<Vec<usize>> = Mutex::new(Vec::new());
/// What was typed while the input was held, as the message hook saw it:
/// with the key presses gone, the host may not see the typing itself.
static TYPED: Mutex<(String, Option<u16>)> = Mutex::new((String::new(), None));

/// Adds one UTF-16 unit of a `WM_CHAR` to `out`, pairing surrogates.
fn push_unit(pending: &mut Option<u16>, unit: u16, out: &mut String) {
    match unit {
        0xD800..=0xDBFF => *pending = Some(unit),
        0xDC00..=0xDFFF => {
            if let Some(high) = pending.take()
                && let Some(c) = char::decode_utf16([high, unit]).next().and_then(Result::ok)
            {
                out.push(c);
            }
        }
        _ => {
            *pending = None;
            if let Some(c) = char::from_u32(u32::from(unit)) {
                out.push(c);
            }
        }
    }
}

/// What was typed since last asked, while sixm holds the input and the
/// message hook is there to see it (then it, not the host, says what was
/// typed); `None` otherwise.
pub fn take_typed() -> Option<String> {
    let mut typed = TYPED.lock().unwrap_or_else(|e| e.into_inner());
    let text = std::mem::take(&mut typed.0);
    (MESSAGE_HOOK.load(Ordering::Acquire) != 0 && blocked()).then_some(text)
}

/// A line for sixm's log: which other modules had their key reads held back.
static NOTE: Mutex<Option<String>> = Mutex::new(None);

/// What was found since last asked, for sixm's log.
pub fn take_note() -> Option<String> {
    NOTE.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// The clip the game last asked for, while it was not given: whether it
/// asked, whether it was none (`ClipCursor(NULL)`), and the rectangle.
static CLIP: Mutex<Option<Option<[i32; 4]>>> = Mutex::new(None);

struct Call;

impl Call {
    fn enter() -> Self {
        ACTIVE.fetch_add(1, Ordering::AcqRel);
        Self
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::AcqRel);
    }
}

/// `RAWINPUTHEADER` is 24 bytes on 64-bit Windows; the device's data follows.
const HEADER: usize = 24;
const RIM_TYPEMOUSE: u32 = 0;
const RIM_TYPEKEYBOARD: u32 = 1;
const RID_INPUT: u32 = 0x1000_0003;
const RI_KEY_BREAK: u16 = 1;
const WM_KEYUP: u32 = 0x0101;
const WM_SYSKEYUP: u32 = 0x0105;
const WM_SYSKEYDOWN: u32 = 0x0104;
const WM_KEYDOWN: u32 = 0x0100;
const WM_CHAR: u32 = 0x0102;
const WM_DEADCHAR: u32 = 0x0103;
const WM_SYSCHAR: u32 = 0x0106;
const WM_SYSDEADCHAR: u32 = 0x0107;
const WM_MOUSEWHEEL: u32 = 0x020A;
const WM_MOUSEHWHEEL: u32 = 0x020E;
const VK_F4: usize = 0x73;

/// The mouse buttons' presses and double clicks, as window messages: left,
/// right, middle, and 4 and 5 (`WM_XBUTTON*`).
const BUTTON_PRESSES: [u32; 8] = [
    0x0201, 0x0203, 0x0204, 0x0206, 0x0207, 0x0209, 0x020B, 0x020D,
];

/// Whether the game's window procedure is not to see `message` while the
/// input is held: key presses, the characters they make, mouse button
/// presses and the wheel, but not releases, and not Alt+F4 (Windows closes
/// the game with it).
fn kept_from_game(message: u32, key: usize) -> bool {
    match message {
        WM_KEYDOWN | WM_CHAR | WM_DEADCHAR | WM_SYSCHAR | WM_SYSDEADCHAR | WM_MOUSEWHEEL
        | WM_MOUSEHWHEEL => true,
        WM_SYSKEYDOWN => key != VK_F4,
        _ => BUTTON_PRESSES.contains(&message),
    }
}

/// Whether a message leaving the queue is turned into nothing while the
/// input is held: key presses (their characters are made first), but not
/// Alt+F4 (Windows closes the game with it), and nothing else.
fn held_from_everyone(message: u32, key: usize) -> bool {
    match message {
        WM_KEYDOWN => true,
        WM_SYSKEYDOWN => key != VK_F4,
        _ => false,
    }
}

/// The modules whose own key reads are left alone: sixm's own (the host,
/// which reads the keys for sixm, and the NUI composition), and SDL3's (sixm
/// reads the pads through it).
fn keeps_its_keys(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("sixm") || name == "sdl3.dll"
}

/// The mouse buttons' "up" flags: left, right, middle, 4 and 5.
const BUTTONS_UP: u16 = 0x0002 | 0x0008 | 0x0020 | 0x0080 | 0x0200;

/// One raw input as the game is to see it while blocked: mouse movement,
/// presses and the wheel gone, key presses made into releases.
fn quieten(data: &mut [u8]) {
    if data.len() < HEADER {
        return;
    }
    let kind = u32::from_le_bytes(data[0..4].try_into().unwrap());
    let get16 = |d: &[u8], at: usize| u16::from_le_bytes([d[at], d[at + 1]]);
    match kind {
        RIM_TYPEMOUSE if data.len() >= HEADER + 24 => {
            // usFlags: relative movement of nothing.
            data[HEADER..HEADER + 2].copy_from_slice(&0u16.to_le_bytes());
            let flags = get16(data, HEADER + 4) & BUTTONS_UP;
            data[HEADER + 4..HEADER + 6].copy_from_slice(&flags.to_le_bytes());
            data[HEADER + 6..HEADER + 8].copy_from_slice(&0u16.to_le_bytes());
            // lLastX, lLastY.
            data[HEADER + 12..HEADER + 20].fill(0);
        }
        RIM_TYPEKEYBOARD if data.len() >= HEADER + 16 => {
            let flags = get16(data, HEADER + 2);
            if flags & RI_KEY_BREAK == 0 {
                data[HEADER + 2..HEADER + 4].copy_from_slice(&(flags | RI_KEY_BREAK).to_le_bytes());
                let message = u32::from_le_bytes(data[HEADER + 8..HEADER + 12].try_into().unwrap());
                let up = if message == WM_SYSKEYDOWN {
                    WM_SYSKEYUP
                } else {
                    WM_KEYUP
                };
                data[HEADER + 8..HEADER + 12].copy_from_slice(&up.to_le_bytes());
            }
        }
        _ => {}
    }
}

/// Whether the game is kept from the input now.
pub fn blocked() -> bool {
    BLOCKED.load(Ordering::Acquire)
}

/// Keeps the game from the input (true) or gives it back (false).
pub fn set_blocked(on: bool) {
    #[cfg(windows)]
    if on && !blocked() { crate::rig::drive::revoke(); }
    if BLOCKED.swap(on, Ordering::AcqRel) == on {
        return;
    }
    #[cfg(windows)]
    {
        if on {
            crate::pad_keys::release();
            win::hold_others();
        }
        win::blocked_changed(on);
    }
}

#[cfg(windows)]
pub use win::{install, uninstall, watch_messages};

/// Has the game window's messages seen (`nui_input`) without holding them.
#[cfg(not(windows))]
pub fn watch_messages() {}

#[cfg(not(windows))]
pub fn install() -> Result<usize, String> {
    Ok(0)
}

#[cfg(not(windows))]
pub fn uninstall() {}

#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::c_void;

    use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN,
        GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleHandleExW,
        GetModuleHandleW,
    };
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    use windows_sys::Win32::Foundation::{CloseHandle, FreeLibrary, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetClientRect, GetForegroundWindow, GetWindowThreadProcessId, MSG,
        SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, WH_GETMESSAGE,
    };

    type RawInputFn =
        unsafe extern "system" fn(*mut c_void, u32, *mut c_void, *mut u32, u32) -> u32;
    type AsyncKeyFn = unsafe extern "system" fn(i32) -> i16;
    type XInputFn = unsafe extern "system" fn(u32, *mut u8) -> u32;
    type SetCursorFn = unsafe extern "system" fn(i32, i32) -> i32;
    type ClipCursorFn = unsafe extern "system" fn(*const RECT) -> i32;
    type CallProcFn = unsafe extern "system" fn(usize, HWND, u32, usize, isize) -> isize;
    type KeyboardStateFn = unsafe extern "system" fn(*mut u8) -> i32;

    const PM_REMOVE: usize = 1;
    const WM_NULL: u32 = 0;

    /// Each message leaving the game window thread's queue: while the input
    /// is held, a key press becomes nothing, after its character is made.
    unsafe extern "system" fn held_message(code: i32, removed: usize, message: isize) -> isize {
        let _call = Call::enter();
        // SAFETY: a WH_GETMESSAGE hook: `message` is the MSG read, ours to change.
        unsafe {
            // A captured NUI page with the focus gets them all (`nui_input`),
            // also one that lets the game keep them.
            if code >= 0 && removed == PM_REMOVE && message != 0 && crate::nui_input::armed() {
                let msg = &*(message as *const MSG);
                let mut origin = POINT { x: 0, y: 0 };
                ClientToScreen(msg.hwnd, &mut origin);
                crate::nui_input::record(msg.message, msg.wParam, msg.lParam, (origin.x, origin.y));
            }
            if code >= 0 && removed == PM_REMOVE && message != 0 && BLOCKED.load(Ordering::Acquire) {
                let msg = &mut *(message as *mut MSG);
                if msg.message == WM_CHAR {
                    let mut typed = TYPED.lock().unwrap_or_else(|e| e.into_inner());
                    let (text, pending) = &mut *typed;
                    if text.len() < 4096 {
                        push_unit(pending, msg.wParam as u16, text);
                    }
                }
                if held_from_everyone(msg.message, msg.wParam) {
                    // Its WM_CHAR is queued now; the loop's own TranslateMessage
                    // of the nothing left makes none.
                    TranslateMessage(msg);
                    msg.message = WM_NULL;
                }
            }
            CallNextHookEx(std::ptr::null_mut(), code, removed, message)
        }
    }

    unsafe extern "system" fn key_state(key: i32) -> i16 {
        let _call = Call::enter();
        // SAFETY: the method as it was.
        let got = unsafe { std::mem::transmute::<usize, AsyncKeyFn>(KEY_STATE.load(Ordering::Acquire))(key) };
        // Held: up, but a lock key's toggle stays.
        if BLOCKED.load(Ordering::Acquire) { got & 1 } else { got }
    }

    unsafe extern "system" fn keyboard_state(keys: *mut u8) -> i32 {
        let _call = Call::enter();
        // SAFETY: the method as it was, then the 256 bytes it filled.
        unsafe {
            let got = std::mem::transmute::<usize, KeyboardStateFn>(KEYBOARD_STATE.load(Ordering::Acquire))(keys);
            if got != 0 && !keys.is_null() && BLOCKED.load(Ordering::Acquire) {
                for key in std::slice::from_raw_parts_mut(keys, 256) {
                    *key &= 1;
                }
            }
            got
        }
    }

    unsafe extern "system" fn other_async_key(key: i32) -> i16 {
        let _call = Call::enter();
        if BLOCKED.load(Ordering::Acquire) {
            return 0;
        }
        // SAFETY: user32's own method.
        unsafe { std::mem::transmute::<usize, AsyncKeyFn>(OTHER_ASYNC_KEY.load(Ordering::Acquire))(key) }
    }

    /// user32's own export `name`, or 0.
    fn user32(name: &[u8]) -> usize {
        let module: Vec<u16> = "user32.dll\0".encode_utf16().collect();
        let mut name = name.to_vec();
        name.push(0);
        // SAFETY: a loaded system module and a NUL-ended name.
        unsafe {
            let module = GetModuleHandleW(module.as_ptr());
            if module.is_null() {
                return 0;
            }
            GetProcAddress(module, name.as_ptr()).map_or(0, |f| f as usize)
        }
    }

    /// The key reads of other modules, held back with the runner's. Only
    /// entries that call user32's own methods are taken: one that already
    /// goes to another mod's wrapper is left to it, so nothing is skipped,
    /// held or not.
    fn others_hooks() -> Option<[Hook; 3]> {
        let methods: [(&'static [u8], usize, &'static AtomicUsize); 3] = [
            (b"GetAsyncKeyState", other_async_key as *const () as usize, &OTHER_ASYNC_KEY),
            (b"GetKeyState", key_state as *const () as usize, &KEY_STATE),
            (b"GetKeyboardState", keyboard_state as *const () as usize, &KEYBOARD_STATE),
        ];
        let mut hooks = Vec::new();
        for (name, hook, real) in methods {
            let own = user32(name);
            if own == 0 {
                return None;
            }
            real.store(own, Ordering::Release);
            hooks.push(("user32.dll", name, hook, real, own));
        }
        hooks.try_into().ok()
    }

    /// While sixm takes the input: the message hook on the game window's
    /// thread (once), and the key reads of modules loaded since last time.
    pub(super) fn hold_others() {
        watch_messages();
        let Some(hooks) = others_hooks() else {
            return;
        };
        hold_reads(hooks);
    }

    /// The message hook on the game window's thread, set once.
    pub fn watch_messages() {
        if let Some(window) = our_window() {
            // SAFETY: a hook on a thread of this process, taken off in `uninstall`.
            unsafe {
                let mut process = 0;
                let thread = GetWindowThreadProcessId(window, &mut process);
                let set = MESSAGE_HOOK.load(Ordering::Acquire);
                let same = MESSAGE_THREAD.load(Ordering::Acquire) == thread;
                // Set on this thread already: nothing to do. Failed on it
                // before: tried again, but said only once.
                if thread != 0 && !(set != 0 && same) {
                    if set != 0 {
                        UnhookWindowsHookEx(set as _);
                    }
                    let hook = SetWindowsHookExW(WH_GETMESSAGE, Some(held_message), std::ptr::null_mut(), thread);
                    MESSAGE_HOOK.store(hook as usize, Ordering::Release);
                    MESSAGE_THREAD.store(thread, Ordering::Release);
                    if !hook.is_null() {
                        note("input: key presses held back from every message loop while sixm holds the input".into());
                    } else if !same {
                        note("input: key presses cannot be held back from the message loop".into());
                    }
                }
            }
        }
    }

    /// The key reads of modules loaded since last time.
    fn hold_reads(hooks: [Hook; 3]) {
        let mut found = Vec::new();
        // SAFETY: lists this process's modules; the images stay loaded.
        unsafe {
            let mut own = std::ptr::null_mut();
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                hold_others as *const () as *const u16,
                &mut own,
            );
            let main = GetModuleHandleW(std::ptr::null()) as usize;
            let system = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into()).to_ascii_lowercase();
            let all = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, GetCurrentProcessId());
            if all == INVALID_HANDLE_VALUE {
                return;
            }
            let mut m = MODULEENTRY32W { dwSize: size_of::<MODULEENTRY32W>() as u32, ..std::mem::zeroed() };
            let mut more = Module32FirstW(all, &mut m);
            let mut looked = LOOKED_AT.lock().unwrap_or_else(|e| e.into_inner());
            while more != 0 {
                let base = m.modBaseAddr as usize;
                let text = |w: &[u16]| {
                    let end = w.iter().position(|c| *c == 0).unwrap_or(w.len());
                    String::from_utf16_lossy(&w[..end])
                };
                let name = text(&m.szModule);
                let path = text(&m.szExePath).to_ascii_lowercase();
                if !looked.contains(&base) {
                    looked.push(base);
                    // A reference held while we patch it, and kept if we did:
                    // the module is not unloaded under entries we will put back.
                    let mut held = std::ptr::null_mut();
                    if base != own as usize && base != main && !path.starts_with(&system) && !keeps_its_keys(&name)
                        && GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, base as *const u16, &mut held) != 0
                    {
                        match patch_imports(base, &hooks) {
                            Ok(n) if n > 0 => found.push(format!("{name} ({n})")),
                            _ => {
                                FreeLibrary(held);
                            }
                        }
                    }
                }
                more = Module32NextW(all, &mut m);
            }
            CloseHandle(all);
        }
        if !found.is_empty() {
            note(format!("input: other modules' key reads held back too: {}", found.join(", ")));
        }
    }

    fn note(line: String) {
        let mut n = NOTE.lock().unwrap_or_else(|e| e.into_inner());
        *n = Some(match n.take() { Some(was) => format!("{was}\n{line}"), None => line });
    }

    unsafe extern "system" fn call_window_proc(
        procedure: usize,
        window: HWND,
        message: u32,
        w: usize,
        l: isize,
    ) -> isize {
        let _call = Call::enter();
        if BLOCKED.load(Ordering::Acquire) && kept_from_game(message, w) {
            return 0;
        }
        // SAFETY: the method as it was, with the host's own arguments.
        unsafe {
            std::mem::transmute::<usize, CallProcFn>(CALL_PROC.load(Ordering::Acquire))(
                procedure, window, message, w, l,
            )
        }
    }

    unsafe extern "system" fn raw_input(
        input: *mut c_void,
        command: u32,
        data: *mut c_void,
        size: *mut u32,
        header: u32,
    ) -> u32 {
        let _call = Call::enter();
        // SAFETY: the method as it was, then the data it wrote, at most `got` bytes.
        unsafe {
            let real: RawInputFn = std::mem::transmute(RAW_INPUT.load(Ordering::Acquire));
            let got = real(input, command, data, size, header);
            if BLOCKED.load(Ordering::Acquire)
                && command == RID_INPUT
                && !data.is_null()
                && got != u32::MAX
                && got > 0
            {
                quieten(std::slice::from_raw_parts_mut(
                    data.cast::<u8>(),
                    got as usize,
                ));
            }
            got
        }
    }

    unsafe extern "system" fn async_key(key: i32) -> i16 {
        let _call = Call::enter();
        if BLOCKED.load(Ordering::Acquire) {
            return 0;
        }
        // SAFETY: the method as it was.
        unsafe { std::mem::transmute::<usize, AsyncKeyFn>(ASYNC_KEY.load(Ordering::Acquire))(key) }
    }

    unsafe extern "system" fn xinput(pad: u32, state: *mut u8) -> u32 {
        let _call = Call::enter();
        // SAFETY: the method as it was; then XINPUT_STATE's gamepad (12 bytes after the packet number) at rest.
        unsafe {
            let got =
                std::mem::transmute::<usize, XInputFn>(XINPUT.load(Ordering::Acquire))(pad, state);
            if got == 0 && !state.is_null() {
                // The successful call filled this caller-owned XINPUT_STATE.
                // Mix only into this return value, never the physical reader.
                let slot = state.cast::<windows_sys::Win32::UI::Input::XboxController::XINPUT_STATE>();
                let mut value = slot.read_unaligned();
                crate::pad_keys::xbox(pad, &mut value);
                slot.write_unaligned(value);
            } else {
                crate::pad_keys::disconnected(pad);
            }
            got
        }
    }

    unsafe extern "system" fn set_cursor(x: i32, y: i32) -> i32 {
        let _call = Call::enter();
        if BLOCKED.load(Ordering::Acquire) {
            return 1;
        }
        // SAFETY: the method as it was.
        unsafe {
            std::mem::transmute::<usize, SetCursorFn>(SET_CURSOR.load(Ordering::Acquire))(x, y)
        }
    }

    unsafe extern "system" fn clip_cursor(rect: *const RECT) -> i32 {
        let _call = Call::enter();
        if BLOCKED.load(Ordering::Acquire) {
            // Kept for when the game has the input back.
            // SAFETY: the game's rectangle, if any.
            let asked = (!rect.is_null())
                .then(|| unsafe { [(*rect).left, (*rect).top, (*rect).right, (*rect).bottom] });
            *CLIP.lock().unwrap_or_else(|e| e.into_inner()) = Some(asked);
            return 1;
        }
        // SAFETY: the method as it was.
        unsafe {
            std::mem::transmute::<usize, ClipCursorFn>(CLIP_CURSOR.load(Ordering::Acquire))(rect)
        }
    }

    /// The window in front, if it is this process's.
    fn our_window() -> Option<HWND> {
        // SAFETY: plain queries.
        unsafe {
            let window = GetForegroundWindow();
            let mut process = 0;
            GetWindowThreadProcessId(window, &mut process);
            (!window.is_null() && process == std::process::id()).then_some(window)
        }
    }

    fn clip(rect: Option<&RECT>) {
        let real = CLIP_CURSOR.load(Ordering::Acquire);
        if real == 0 {
            return;
        }
        // SAFETY: the real ClipCursor, with a rectangle or none.
        unsafe {
            std::mem::transmute::<usize, ClipCursorFn>(real)(
                rect.map_or(std::ptr::null(), |r| r as *const RECT),
            )
        };
    }

    pub(super) fn blocked_changed(on: bool) {
        if on {
            *CLIP.lock().unwrap_or_else(|e| e.into_inner()) = None;
            // The cursor stays in the game's window, free to move in it.
            let Some(window) = our_window() else {
                return clip(None);
            };
            // SAFETY: the client area of our window, in screen coordinates.
            unsafe {
                let mut area = RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                let mut corner = POINT { x: 0, y: 0 };
                if GetClientRect(window, &mut area) != 0 && ClientToScreen(window, &mut corner) != 0
                {
                    let rect = RECT {
                        left: corner.x,
                        top: corner.y,
                        right: corner.x + area.right,
                        bottom: corner.y + area.bottom,
                    };
                    return clip(Some(&rect));
                }
            }
            clip(None);
        } else {
            // The clip the game asked for while it was held.
            match CLIP.lock().unwrap_or_else(|e| e.into_inner()).take() {
                Some(Some([left, top, right, bottom])) => clip(Some(&RECT {
                    left,
                    top,
                    right,
                    bottom,
                })),
                _ => clip(None),
            }
        }
    }

    /// An import to take: its DLL, its name, our method, where the one it
    /// called is kept, and the only method it may call to be taken (0: any).
    type Hook = (&'static str, &'static [u8], usize, &'static AtomicUsize, usize);

    /// Writes `hook` into an import entry, keeping what it held in `real`.
    unsafe fn patch(entry: *mut usize, hook: usize, real: &AtomicUsize, only: usize) -> bool {
        // SAFETY: an entry of a loaded module's import address table.
        unsafe {
            let was = entry.read_volatile();
            if was == hook || was == 0 {
                return was == hook;
            }
            if only != 0 && was != only {
                return false;
            }
            let mut old = 0;
            if VirtualProtect(entry.cast(), 8, PAGE_READWRITE, &mut old) == 0 {
                return false;
            }
            // Two entries for one method (the runner imports user32 twice) share one original.
            if real.load(Ordering::Acquire) == 0 {
                real.store(was, Ordering::Release);
            }
            entry.write_volatile(hook);
            VirtualProtect(entry.cast(), 8, old, &mut old);
            PATCHES
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((entry as usize, hook, was));
            true
        }
    }

    fn hooks() -> [Hook; 5] {
        [
            (
                "user32.dll",
                b"GetRawInputData",
                raw_input as *const () as usize,
                &RAW_INPUT,
                0,
            ),
            (
                "user32.dll",
                b"GetAsyncKeyState",
                async_key as *const () as usize,
                &ASYNC_KEY,
                0,
            ),
            (
                "user32.dll",
                b"SetCursorPos",
                set_cursor as *const () as usize,
                &SET_CURSOR,
                0,
            ),
            (
                "user32.dll",
                b"ClipCursor",
                clip_cursor as *const () as usize,
                &CLIP_CURSOR,
                0,
            ),
            (
                "xinput1_4.dll",
                b"XInputGetState",
                xinput as *const () as usize,
                &XINPUT,
                0,
            ),
        ]
    }

    /// Patches the runner's imports, and the host's hand-on of window
    /// messages; how many entries were patched.
    pub fn install() -> Result<usize, String> {
        // SAFETY: the main module, as loaded.
        let main = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
        if main == 0 {
            return Err("no main module".into());
        }
        let mut patched = patch_imports(main, &hooks())?;
        let host: Vec<u16> = "sixm_host.dll\0".encode_utf16().collect();
        // SAFETY: a module by name, if loaded.
        let host = unsafe { GetModuleHandleW(host.as_ptr()) } as usize;
        if host != 0 {
            patched += patch_imports(
                host,
                &[(
                    "user32.dll",
                    b"CallWindowProcW",
                    call_window_proc as *const () as usize,
                    &CALL_PROC,
                    0,
                )],
            )?;
        }
        Ok(patched)
    }

    /// Patches `hooks` into the imports of the module at `base`. Every
    /// offset is checked against the image first: a packed or protected
    /// module whose tables are not as the loader lays them out is left alone.
    fn patch_imports(base: usize, hooks: &[Hook]) -> Result<usize, String> {
        // SAFETY: the module's headers and import tables, as the loader laid
        // them out, each read only inside its image.
        unsafe {
            let at = |offset: usize| base + offset;
            let u16_at = |offset: usize| (at(offset) as *const u16).read_unaligned();
            let u32_at = |offset: usize| (at(offset) as *const u32).read_unaligned() as usize;
            if u16_at(0) != 0x5A4D {
                return Err("a module is not a PE image".into());
            }
            let pe = u32_at(0x3C);
            if pe > 0x800 || u32_at(pe) != 0x4550 {
                return Err("a module's PE header is not where it says".into());
            }
            let optional = pe + 24;
            if u16_at(optional) != 0x20B {
                return Err("a module is not 64-bit".into());
            }
            let image = u32_at(optional + 56);
            let fits = |offset: usize, len: usize| offset.checked_add(len).is_some_and(|end| offset != 0 && end <= image);
            // Up to and with the import directory's entry.
            if u32_at(optional + 108) < 2 || !fits(optional, 112 + 16) {
                return Ok(0);
            }
            let imports = u32_at(optional + 120);
            let size = u32_at(optional + 124);
            if imports == 0 || !fits(imports, size.max(20)) {
                return Ok(0);
            }
            // A NUL-ended name inside the image, of at most 256 bytes.
            let name_at = |offset: usize| -> Option<&[u8]> {
                if !fits(offset, 1) {
                    return None;
                }
                let most = (image - offset).min(256);
                let bytes = std::slice::from_raw_parts(at(offset) as *const u8, most);
                bytes.iter().position(|b| *b == 0).map(|end| &bytes[..end])
            };
            let mut patched = 0;
            let mut descriptor = imports;
            while fits(descriptor, 20) && (size == 0 || descriptor + 20 <= imports + size) {
                let names = u32_at(descriptor);
                let dll = u32_at(descriptor + 12);
                let entries = u32_at(descriptor + 16);
                if dll == 0 || entries == 0 {
                    break;
                }
                descriptor += 20;
                // Without the names' own table the entries hold addresses,
                // not names: nothing to match.
                let Some(dll_name) = name_at(dll) else { continue };
                if names == 0 {
                    continue;
                }
                let dll_name = String::from_utf8_lossy(dll_name).to_ascii_lowercase();
                if !hooks.iter().any(|h| h.0 == dll_name) {
                    continue;
                }
                for i in 0..65_536 {
                    if !fits(names + i * 8, 8) || !fits(entries + i * 8, 8) {
                        break;
                    }
                    let thunk = (at(names + i * 8) as *const u64).read_unaligned();
                    if thunk == 0 {
                        break;
                    }
                    // By ordinal: no name to match.
                    if thunk & (1 << 63) != 0 || thunk > u32::MAX as u64 {
                        continue;
                    }
                    let Some(name) = name_at(thunk as usize + 2) else { continue };
                    for &(wanted_dll, wanted, hook, real, only) in hooks {
                        if dll_name == wanted_dll
                            && name == wanted
                            && patch(at(entries + i * 8) as *mut usize, hook, real, only)
                        {
                            patched += 1;
                        }
                    }
                }
            }
            Ok(patched)
        }
    }

    /// Puts the imports back and waits for calls in our hooks to leave.
    pub fn uninstall() {
        crate::pad_keys::release();
        super::set_blocked(false);
        MESSAGE_THREAD.store(0, Ordering::Release);
        let hook = MESSAGE_HOOK.swap(0, Ordering::AcqRel);
        if hook != 0 {
            // SAFETY: the hook `watch_messages` set.
            unsafe { UnhookWindowsHookEx(hook as _) };
        }
        let mut kept = false;
        for (entry, hook, was) in PATCHES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .rev()
        {
            let entry = entry as *mut usize;
            // SAFETY: an entry we patched, in a module that stays loaded.
            unsafe {
                if entry.read_volatile() != hook {
                    // Something patched over us and still calls us.
                    kept = true;
                    continue;
                }
                let mut old = 0;
                if VirtualProtect(entry.cast(), 8, PAGE_READWRITE, &mut old) != 0 {
                    entry.write_volatile(was);
                    VirtualProtect(entry.cast(), 8, old, &mut old);
                } else {
                    kept = true;
                }
            }
        }
        if kept {
            // Our hooks stay reachable: this copy of the mod stays loaded.
            let mut module = std::ptr::null_mut();
            // SAFETY: pins the module our hooks are in.
            unsafe {
                GetModuleHandleExW(
                    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
                    raw_input as *const () as *const u16,
                    &mut module,
                )
            };
        }
        let deadline = Instant::now() + Duration::from_secs(1);
        while ACTIVE.load(Ordering::Acquire) != 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mouse(flags: u16, buttons: u16, x: i32, y: i32) -> Vec<u8> {
        let mut d = vec![0u8; HEADER + 24];
        d[0..4].copy_from_slice(&RIM_TYPEMOUSE.to_le_bytes());
        d[HEADER..HEADER + 2].copy_from_slice(&flags.to_le_bytes());
        d[HEADER + 4..HEADER + 6].copy_from_slice(&buttons.to_le_bytes());
        d[HEADER + 6..HEADER + 8].copy_from_slice(&120u16.to_le_bytes());
        d[HEADER + 12..HEADER + 16].copy_from_slice(&x.to_le_bytes());
        d[HEADER + 16..HEADER + 20].copy_from_slice(&y.to_le_bytes());
        d
    }

    fn keyboard(flags: u16, message: u32) -> Vec<u8> {
        let mut d = vec![0u8; HEADER + 16];
        d[0..4].copy_from_slice(&RIM_TYPEKEYBOARD.to_le_bytes());
        d[HEADER..HEADER + 2].copy_from_slice(&0x11u16.to_le_bytes());
        d[HEADER + 2..HEADER + 4].copy_from_slice(&flags.to_le_bytes());
        d[HEADER + 6..HEADER + 8].copy_from_slice(&(b'W' as u16).to_le_bytes());
        d[HEADER + 8..HEADER + 12].copy_from_slice(&message.to_le_bytes());
        d
    }

    #[test]
    fn the_mouse_moves_nothing_and_only_lets_go() {
        // Moved, left down, wheel turned: nothing.
        let mut d = mouse(0, 0x0001 | 0x0400, 40, -7);
        quieten(&mut d);
        assert_eq!(&d[HEADER..HEADER + 8], &[0; 8], "no presses, no wheel");
        assert_eq!(&d[HEADER + 12..HEADER + 20], &[0; 8], "no movement");
        // Right let go while moving: the release stays.
        let mut d = mouse(1, 0x0008, 30000, 30000);
        quieten(&mut d);
        assert_eq!(
            u16::from_le_bytes([d[HEADER], d[HEADER + 1]]),
            0,
            "absolute movement becomes none"
        );
        assert_eq!(u16::from_le_bytes([d[HEADER + 4], d[HEADER + 5]]), 0x0008);
        assert_eq!(&d[HEADER + 12..HEADER + 20], &[0; 8]);
    }

    #[test]
    fn every_loop_misses_key_presses_but_not_their_characters() {
        assert!(held_from_everyone(WM_KEYDOWN, b'W' as usize), "W walks no one");
        assert!(held_from_everyone(WM_SYSKEYDOWN, b'W' as usize));
        assert!(!held_from_everyone(WM_SYSKEYDOWN, VK_F4), "Alt+F4 still closes the game");
        for message in [WM_CHAR, WM_SYSCHAR, WM_KEYUP, WM_SYSKEYUP, WM_MOUSEWHEEL, 0x0201] {
            assert!(!held_from_everyone(message, b'W' as usize), "{message:#x} goes on");
        }
    }

    #[test]
    fn typed_characters_are_kept_whole() {
        let (mut text, mut pending) = (String::new(), None);
        for unit in "olá ".encode_utf16().chain([0xD83D, 0xDE00, 0x08, 0x0D]) {
            push_unit(&mut pending, unit, &mut text);
        }
        assert_eq!(text, "olá \u{1F600}\u{8}\r", "a surrogate pair is one character; Backspace and Enter as the host says them");
        // A lone low half is dropped, not made into a wrong character.
        push_unit(&mut pending, 0xDE00, &mut text);
        assert!(text.ends_with('\r'));
    }

    #[test]
    fn only_sixm_and_sdl3_keep_their_own_key_reads() {
        for name in ["sixm_host.dll", "SIXM.DLL", "sixm-nui-composition.dll", "SDL3.dll"] {
            assert!(keeps_its_keys(name), "{name}");
        }
        for name in ["MFGUnlocker.dll", "sl.interposer.dll", "larp_freemode.dll"] {
            assert!(!keeps_its_keys(name), "{name}");
        }
    }

    #[test]
    fn the_games_window_misses_presses_and_characters_only() {
        for message in [WM_KEYDOWN, WM_CHAR, WM_SYSCHAR, WM_DEADCHAR] {
            assert!(kept_from_game(message, b'W' as usize));
        }
        assert!(kept_from_game(WM_SYSKEYDOWN, b'W' as usize));
        assert!(
            !kept_from_game(WM_SYSKEYDOWN, VK_F4),
            "Alt+F4 still closes the game"
        );
        assert!(
            !kept_from_game(WM_KEYUP, b'W' as usize),
            "a key let go reaches the game"
        );
        assert!(!kept_from_game(WM_SYSKEYUP, b'W' as usize));
        assert!(
            kept_from_game(WM_MOUSEWHEEL, 0),
            "the wheel scrolls the chat, not the game"
        );
        assert!(
            !kept_from_game(0x0200, 0),
            "moving the mouse still reaches it"
        );
    }

    #[test]
    fn a_click_in_a_menu_is_not_also_the_games() {
        // Left, right, middle, 4 and 5: pressed and double-clicked.
        for message in BUTTON_PRESSES {
            assert!(
                kept_from_game(message, 0),
                "{message:#x} kept from the game"
            );
        }
        // Let go: the game hears it, so no button is left down.
        for message in [0x0202, 0x0205, 0x0208, 0x020C] {
            assert!(!kept_from_game(message, 0), "{message:#x} reaches the game");
        }
        assert!(
            kept_from_game(WM_MOUSEHWHEEL, 0),
            "the wheel tilted sideways"
        );
    }

    #[test]
    fn a_key_pressed_reaches_the_game_as_let_go() {
        let mut d = keyboard(0, 0x0100);
        quieten(&mut d);
        assert_eq!(d, keyboard(RI_KEY_BREAK, WM_KEYUP));
        let mut d = keyboard(2, WM_SYSKEYDOWN);
        quieten(&mut d);
        assert_eq!(d, keyboard(2 | RI_KEY_BREAK, WM_SYSKEYUP));
        // Let go already: as it was.
        let mut d = keyboard(RI_KEY_BREAK, WM_KEYUP);
        quieten(&mut d);
        assert_eq!(d, keyboard(RI_KEY_BREAK, WM_KEYUP));
        // Too short to be what it says: untouched.
        let mut short = keyboard(0, 0x0100);
        short.truncate(HEADER + 4);
        let before = short.clone();
        quieten(&mut short);
        assert_eq!(short, before);
    }
}
