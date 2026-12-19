use larp_net::update::sha256_hex;
use std::{
    fs,
    path::Path,
};

const DLL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/sixm_host.dll"));
const EXPECTED: &str = include_str!("../host.sha256");

pub fn verify() -> Result<(), String> {
    verify_bytes(DLL, EXPECTED.trim())
}

fn verify_bytes(bytes: &[u8], expected: &str) -> Result<(), String> {
    if !bytes.starts_with(b"MZ") || sha256_hex(bytes) != expected {
        return Err("The launcher has no valid bundled FasterMP host. Extract the complete current SixM-Windows-Launcher.zip, or rebuild with tools/build_launcher.ps1.".into());
    }
    Ok(())
}

/// The bundled host's hash.
pub fn expected() -> &'static str {
    EXPECTED.trim()
}

/// Installs the host into `folder`, beside sixm.dll: it finds the client
/// there. While a runner runs (`live`) a changed host only waits as `.new`,
/// to go in with sixm.dll at the next start: true then.
pub fn install_in(folder: &Path, live: bool) -> Result<bool, String> {
    verify()?;
    let dest = folder.join("sixm_host.dll");
    let waits = install_proven(&dest, DLL, expected(), super::RELEASE_KEY, live)?;
    if waits {
        crate::say!("FasterMP host verified; it waits beside the old one and goes in with FasterMP at the next PLAY or INSTALL with the game closed.");
    } else {
        crate::say!("FasterMP host verified: {}", dest.display());
    }
    Ok(waits)
}

#[cfg(test)]
fn install_bytes(dest: &Path, bytes: &[u8], expected: &str) -> Result<(), String> {
    install_proven(dest, bytes, expected, super::RELEASE_KEY, false).map(|_| ())
}

/// True if the new host only waits (`live`).
pub(super) fn install_proven(dest: &Path, bytes: &[u8], expected: &str, key: &str, live: bool) -> Result<bool, String> {
    use larp_net::host_release::{verified, version};
    verify_bytes(bytes, expected)?;
    let old = match super::read(dest, super::DLL_LIMIT) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("Cannot read the installed FasterMP host: {e}")),
    };
    if old.as_deref() == Some(bytes) {
        return Ok(false);
    }
    if let Some(installed) = old.as_deref().filter(|b| b.starts_with(b"MZ")) {
        let invalid = |_| "Cannot establish the helper version. Keep both files and use the latest FasterMP launcher to repair.".to_owned();
        let previous = version(installed).map_err(invalid)?;
        let bundled = version(bytes).map_err(invalid)?;
        if previous != 0 && previous >= bundled {
            // A version marker by itself proves nothing. Do not overwrite or
            // start with an undocumented version or a conflicting build.
            if previous > bundled
                && dest.parent().is_some_and(|folder| verified(folder, installed, key))
            {
                crate::say!("Keeping newer, release-verified FasterMP helper {previous}.");
                return Ok(false);
            }
            return Err("A different, equal or newer FasterMP helper could not be verified against this launcher. It was not replaced. Get the latest FasterMP launcher.".into());
        }
    }
    fs::create_dir_all(dest.parent().ok_or("Missing host folder")?)
        .map_err(|e| format!("Cannot create the runner's mods folder: {e}"))?;
    if let Some(old) = old {
        super::atomic(&dest.with_extension("dll.before-launcher.bak"), &old)
            .map_err(|e| format!("Cannot back up the FasterMP host: {e}"))?;
    }
    if live {
        super::stage(dest, bytes)?;
        return Ok(true);
    }
    // A host loaded by something else moves aside, as sixm.dll does.
    match super::put(dest, bytes)? {
        super::Put::Now => Ok(false),
        super::Put::NextStart => Err("The new FasterMP host is ready, but something still has the old sixm_host.dll open (a game that is still closing, or antivirus). Press PLAY or INSTALL again in a moment; if this keeps happening, restart the PC.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn helper(n: u32) -> Vec<u8> {
        let mut bytes = vec![0; 4096];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[64..88].copy_from_slice(format!("SIXM-HOST-V1:{n:010};").as_bytes());
        bytes
    }

    #[test]
    fn upgrades_v1_helper_to_v2() {
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("sixm_host.dll");
        let old = helper(1);
        let new = helper(2);
        fs::write(&dest, &old).unwrap();
        install_bytes(&dest, &new, &sha256_hex(&new)).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), new);
        assert_eq!(fs::read(dest.with_extension("dll.before-launcher.bak")).unwrap(), old);
    }

    #[test]
    #[ignore = "requires SIXM_TEST_OLD_HOST and SIXM_TEST_NEW_HOST"]
    fn upgrades_real_v1_helper_in_temporary_folder() {
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("sixm_host.dll");
        let old = fs::read(std::env::var_os("SIXM_TEST_OLD_HOST").unwrap()).unwrap();
        let new = fs::read(std::env::var_os("SIXM_TEST_NEW_HOST").unwrap()).unwrap();
        assert_eq!(larp_net::host_release::version(&old), Ok(1));
        assert_eq!(larp_net::host_release::version(&new), Ok(2));
        fs::write(&dest, &old).unwrap();
        install_bytes(&dest, &new, &sha256_hex(&new)).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), new);
        assert_eq!(fs::read(dest.with_extension("dll.before-launcher.bak")).unwrap(), old);
    }

    #[test]
    fn two_pinned_plays_preserve_the_verified_newer_host() {
        let dir = tempfile::tempdir().unwrap();
        let mods = dir.path();
        let host = mods.join("sixm_host.dll");
        let client = mods.join("sixm.dll");
        let old = helper(1);
        let new = helper(2);
        let key = larp_net::Identity::generate().unwrap();
        let hash = sha256_hex(&new);
        let signed = serde_json::json!({
            "build": 200, "sha256": sha256_hex(b"newer client"), "host_sha256": hash
        }).to_string();
        let proof = mods.join(format!(".sixm-host-{hash}.proof"));
        fs::write(&proof, serde_json::to_vec(&(&signed, key.sign_hex(signed.as_bytes()))).unwrap()).unwrap();
        fs::write(&client, b"pinned client").unwrap();
        fs::write(&host, &new).unwrap();
        larp_net::same_build::pin(mods, 193).unwrap();
        let install = || install_proven(&host, &old, &sha256_hex(&old), &key.public_hex(), false);
        for _ in 0..2 {
            super::super::forget_server_build(super::super::Act::Play, mods);
            super::super::update(mods, mods, false).unwrap();
            install().unwrap();
            assert_eq!(fs::read(&host).unwrap(), new);
            assert_eq!(fs::read(&client).unwrap(), b"pinned client");
            assert_eq!(larp_net::same_build::pinned(mods), Some(193));
        }
        fs::write(&proof, b"bad signature").unwrap();
        assert!(install().is_err());
        assert_eq!(fs::read(&host).unwrap(), new);
        let mut conflict = old.clone();
        conflict[90] = 7;
        fs::write(&host, &conflict).unwrap();
        assert!(install().is_err());
        assert_eq!(fs::read(&host).unwrap(), conflict);
    }

    #[test]
    fn repairs_the_installed_copy_and_preserves_other_mods() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("mods/sixm_host.dll");
        fs::create_dir_all(first.parent().unwrap()).unwrap();
        fs::write(&first, b"old").unwrap();
        fs::write(first.parent().unwrap().join("another-mod.dll"), b"keep").unwrap();
        let bytes = b"MZ test host";
        install_bytes(&first, bytes, &sha256_hex(bytes)).unwrap();
        assert_eq!(fs::read(&first).unwrap(), bytes);
        assert_eq!(
            fs::read(first.with_extension("dll.before-launcher.bak")).unwrap(),
            b"old"
        );
        assert_eq!(
            fs::read(first.parent().unwrap().join("another-mod.dll")).unwrap(),
            b"keep"
        );
        // Unchanged: not written again (the backup would be the new bytes).
        install_bytes(&first, bytes, &sha256_hex(bytes)).unwrap();
        assert_eq!(
            fs::read(first.with_extension("dll.before-launcher.bak")).unwrap(),
            b"old"
        );
    }

    #[test]
    fn rejects_a_corrupt_host() {
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("sixm_host.dll");
        assert!(install_bytes(&dest, b"MZ test host", "wrong hash").is_err());
        assert!(!dest.exists());
    }

    #[test]
    #[ignore = "requires SIXM_TEST_RUNNER and SIXM_TEST_CLIENT_DLL; stops before gameplay"]
    fn installed_host_is_loaded_with_a_client_in_a_separate_profile_folder() {
        let root = tempfile::tempdir().unwrap();
        let runner = root.path().join("bin/larp.exe");
        fs::create_dir_all(runner.parent().unwrap()).unwrap();
        fs::copy(
            std::env::var_os("SIXM_TEST_RUNNER").expect("SIXM_TEST_RUNNER"),
            &runner,
        )
        .unwrap();
        let mods = root.path().join("custom selected mods");
        fs::create_dir_all(&mods).unwrap();
        let client = mods.join("sixm.dll");
        fs::copy(
            std::env::var_os("SIXM_TEST_CLIENT_DLL").expect("SIXM_TEST_CLIENT_DLL"),
            &client,
        )
        .unwrap();
        install_in(&runner.parent().unwrap().join("mods"), false).unwrap();
        let log = root.path().join("logs/host.log");
        let game = root.path().join("game_scarlett_master.exe");
        // A missing file lets a fast runner exit before the DLL's worker is
        // scheduled. Reading an inert file gives it time without executing
        // any title or creating a GPU device. This is not a game executable.
        std::fs::File::create(&game)
            .unwrap()
            .set_len(64 * 1024 * 1024)
            .unwrap();
        let output = std::process::Command::new(&runner)
            .current_dir(root.path())
            .args([
                std::ffi::OsStr::new("run"),
                game.as_os_str(),
                std::ffi::OsStr::new("--execute"),
            ])
            .env("LARP_NO_MODS", "0")
            .env("LARP_NO_ADVISOR", "1")
            .env("LARP_GAME_EXE", &game)
            .env("SIXM_CLIENT_DLL", &client)
            .env("SIXM_HOST_LOG", &log)
            .env("LARP_CACHE_DIR", root.path().join("cache"))
            .env("LARP_DATA_DIR", root.path().join("data"))
            .env("LOCALAPPDATA", root.path().join("local"))
            .output()
            .unwrap();
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(errors.contains("Mod sixm_host loaded"), "{errors}");
        let log = fs::read_to_string(log).unwrap();
        assert!(log.contains("client found"), "{log}");
        assert!(log.contains("custom selected mods"), "{log}");
        assert!(!log.contains("host: installed"), "{log}");
    }
}
