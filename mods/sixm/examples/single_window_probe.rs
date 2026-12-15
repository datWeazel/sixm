//! Exercises the SixM transport used by F7 using an isolated hidden LARP-like host window.
#[cfg(windows)]
mod directory {
    pub const OWNER: &str = "sixm-system-browser";
}
#[cfg(windows)]
#[path = "../src/directory/assets.rs"]
mod menu_assets;
#[cfg(windows)]
#[path = "../src/nui_browser.rs"]
mod nui_browser;
#[cfg(windows)]
#[path = "../src/nui_frames.rs"]
#[allow(dead_code)]
mod nui_frames;
#[cfg(windows)]
#[path = "../../../crates/sixm-nui-host/src/input.rs"]
#[allow(dead_code)]
mod input_model;
#[cfg(windows)]
mod nui_input {
    pub(crate) use crate::input_model::InputEvent;
}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use nui_browser::{Browser, Event};
    use std::{
        ptr::{null, null_mut},
        time::{Duration, Instant},
    };
    use windows_sys::Win32::{System::LibraryLoader::GetModuleHandleW, UI::WindowsAndMessaging::*};
    let helper = std::path::PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("pass the existing SixM helper executable")?,
    );
    let expect_composed = std::env::var("SIXM_SINGLE_WINDOW_NUI").as_deref() == Ok("1");
    let class: Vec<u16> = "larp".encode_utf16().chain(Some(0)).collect();
    let instance = unsafe { GetModuleHandleW(null()) };
    let klass = WNDCLASSW {
        lpfnWndProc: Some(DefWindowProcW),
        hInstance: instance,
        lpszClassName: class.as_ptr(),
        ..Default::default()
    };
    if unsafe { RegisterClassW(&klass) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            null(),
            WS_POPUP,
            0,
            0,
            1024,
            720,
            null_mut(),
            null_mut(),
            instance,
            null(),
        )
    };
    if hwnd.is_null() {
        return Err(std::io::Error::last_os_error().into());
    }
    let assets = menu_assets::bundle();
    let generation = 9;
    let mut browser = Browser::start(&helper, true)?;
    browser.mount(
        directory::OWNER,
        generation,
        "index.html",
        &assets,
        true,
        None,
        false,
    )?;
    let end = Instant::now() + Duration::from_secs(22);
    loop {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        match browser.poll() {
            Some(Event::Ready {
                resource,
                generation: got,
                ..
            }) => {
                assert_eq!(resource, directory::OWNER);
                assert_eq!(got, generation);
                assert_eq!(browser.directory_is_composed(), expect_composed);
                break;
            }
            Some(Event::Error { message, .. } | Event::Exited { message }) => {
                return Err(message.into());
            }
            _ => {}
        }
        if Instant::now() > end {
            return Err("directory readiness timeout".into());
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    browser.message(
        directory::OWNER,
        &serde_json::json!({"type":"sixm-directory","servers":[]}),
    )?;
    browser.visibility(directory::OWNER, true)?;
    browser.focus(directory::OWNER, true, true)?;
    browser.suspend(true)?;
    browser.visibility(directory::OWNER, false)?;
    browser.focus(directory::OWNER, false, false)?;
    browser.remove(directory::OWNER)?;
    drop(browser);
    assert_ne!(unsafe { IsWindow(hwnd) }, 0);
    unsafe {
        DestroyWindow(hwnd);
    }
    println!(
        "PASS: SixM directory mount, ready, model, visibility, focus, suspend, close; composition={expect_composed}"
    );
    Ok(())
}
#[cfg(not(windows))]
fn main() {}
