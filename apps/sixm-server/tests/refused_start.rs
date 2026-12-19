//! A server that refuses to start says so with its exit code, so a supervisor
//! (systemd's `Restart=on-failure`) or a script (`sixm-server && ...`) sees it.
use std::{
    fs,
    path::PathBuf,
    process::{Command, Stdio},
};

/// A folder of this test's own: made new (never one that was there
/// before), and only then removed when done.
struct Temp(PathBuf);
impl Temp {
    fn new(name: &str) -> Temp {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "sixm-refused-{name}-{}-{nanos}-{n}",
                std::process::id()
            ));
            // `create_dir` fails if it exists: whatever is there isn't ours.
            match fs::create_dir(&path) {
                Ok(()) => return Temp(path),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("{}: {e}", path.display()),
            }
        }
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn refused(name: &str, toml: &str) {
    let dir = Temp::new(name);
    fs::write(dir.0.join("bad.toml"), toml).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sixm-server"))
        .args(["--config", "bad.toml"])
        .current_dir(&dir.0)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!err.trim().is_empty(), "{name}: the reason is printed");
    assert_eq!(out.status.code(), Some(1), "{name}: {err}");
}

#[test]
fn bad_setting_exits_with_1() {
    refused("color", "who = \"home\"\n[admin_tag]\ncolor = \"plaid\"\n");
}

#[test]
fn unknown_key_exits_with_1() {
    refused("key", "who = \"home\"\nbogus_key = 1\n");
}
