//! Browser helper isolated from the hot-reloadable SixM DLL.
#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(windows)]
mod capture;
#[cfg(windows)]
mod host;
#[cfg(any(windows, test))]
mod pace;
#[cfg(any(windows, test))]
mod scale;
// Shared with the mod, which uses the other half of it.
#[allow(dead_code)]
mod input;
mod wire;
#[cfg(windows)]
fn main() {
    if let Err(e) = host::run() {
        let event = serde_json::json!({ "op": "fatal", "message": e });
        let _ = wire::write_frame(&mut std::io::stdout().lock(), &event, wire::MAX_EVENT);
        std::process::exit(1)
    }
}
#[cfg(not(windows))]
fn main() {
    eprintln!("The SixM NUI browser host requires Windows.");
}
