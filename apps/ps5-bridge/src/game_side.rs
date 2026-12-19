// SPDX-License-Identifier: GPL-3.0-or-later
//! The game side travels inside the bridge: a PS5 player sends one ELF.
//!
//! The game side is the community Leonida Duo (apps/ps5-bridge/game: LeonidaMenu, the FasterMP code that
//! runs in GTA, and LeonidaLoader, which writes it into the game through ps5debug and hooks it in). CI
//! builds `LeonidaLoader.elf` from that source and the bridge carries it (feature `game-side`). At start
//! the bridge does what the player did by hand before: it sends that ELF to the console's ELF loader
//! (`--loader`, 127.0.0.1:9021) and reads the loader's log (`/data/leonida_loader.log`) for the outcome.
//!
//! A game side already in the game (a Duo sent by hand, or a bridge that handed over to a newer one)
//! stays: the loader sees it and installs nothing ("menu already loaded"). `--no-inject` sends nothing,
//! for a player who loads the game side another way.

use std::time::{Duration, Instant};

/// The loader's log: it appends a line for each step and outcome.
pub const LOG: &str = "/data/leonida_loader.log";

#[cfg(feature = "game-side")]
static ELF: &[u8] = include_bytes!(env!("SIXM_GAME_SIDE_ELF"));
#[cfg(not(feature = "game-side"))]
static ELF: &[u8] = &[];

/// Whether this bridge carries a game side.
pub fn carried() -> bool {
    !ELF.is_empty()
}

/// What a line of the loader's log means for us.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Installed now, or there already.
    Ready(&'static str),
    /// The game isn't up yet: send again later.
    NotYet,
    /// It won't install; the player has to act (the line says what to do).
    Failed,
}

/// The outcome a loader log line gives, if any. Lines that only report progress give none.
pub fn outcome(line: &str) -> Option<Outcome> {
    let l = line.trim();
    if l.starts_with("menu installed") {
        Some(Outcome::Ready("installed"))
    } else if l.starts_with("menu already loaded") {
        Some(Outcome::Ready("already in the game"))
    } else if l.starts_with("game not running") {
        Some(Outcome::NotYet)
    } else if l.contains("nothing installed") || l.contains("cannot continue") || l.contains("did NOT land")
        || l.contains("bad address") || l.starts_with("ps5debug not reachable")
    {
        Some(Outcome::Failed)
    } else {
        None
    }
}

/// Sends the game side to `loader` and waits for the loader's verdict in `log` (read from `from`, its
/// length before the send). Returns what to tell the player, and whether to try again later.
fn send_once(loader: &str, log: &str, wait: Duration) -> (String, bool) {
    let from = std::fs::metadata(log).map(|m| m.len()).unwrap_or(0);
    if let Err(e) = crate::self_update::hand_over(loader, ELF) {
        return (format!("game side: the ELF loader at {loader} didn't take it ({e}); send it by hand or load the Duo"), false);
    }
    let until = Instant::now() + wait;
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(500));
        let Ok(all) = std::fs::read(log) else { continue };
        let new = String::from_utf8_lossy(all.get(from as usize..).unwrap_or_default()).into_owned();
        for line in new.lines() {
            match outcome(line) {
                Some(Outcome::Ready(how)) => return (format!("game side: {how} ({})", line.trim()), false),
                Some(Outcome::NotYet) => return ("game side: GTA isn't running yet; sending it again in 30 s".into(), true),
                Some(Outcome::Failed) => return (format!("game side NOT installed: {}", line.trim()), false),
                None => {}
            }
        }
    }
    (format!("game side: no answer in {log} after {} s; is ps5debug-NG loaded?", wait.as_secs()), false)
}

/// At start, on its own thread: sends the game side, and again every 30 s while GTA isn't running.
/// Each outcome goes to `say` (the bridge's log and the PS5's notices).
pub fn install(loader: String, say: impl Fn(String) + Send + 'static) {
    if !carried() {
        return;
    }
    std::thread::spawn(move || {
        for _ in 0..40 {
            let (text, again) = send_once(&loader, LOG, Duration::from_secs(40));
            say(text);
            if !again {
                return;
            }
            std::thread::sleep(Duration::from_secs(30));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_loaders_lines_give_the_outcome() {
        assert_eq!(outcome("menu installed: Leonida Duo M15b76, the FasterMP game side"), Some(Outcome::Ready("installed")));
        assert_eq!(outcome("menu already loaded - restart the game"), Some(Outcome::Ready("already in the game")));
        assert_eq!(outcome("game not running"), Some(Outcome::NotYet));
        assert_eq!(outcome("ps5debug not reachable on 744 - load ps5debug first"), Some(Outcome::Failed));
        assert_eq!(outcome("nothing installed: another mod menu or trainer already changed the game's script hook"), Some(Outcome::Failed));
        assert_eq!(outcome("warn: the script hook did NOT land in the game's code"), Some(Outcome::Failed));
        assert_eq!(outcome("pid 123, ps5debug ok"), None);
        assert_eq!(outcome("script hook in place"), None);
    }

    /// A fake ELF loader and log: the bridge sends, the "loader" appends its verdict, the bridge reads only
    /// what came after its send.
    #[test]
    fn the_bridge_reads_only_the_verdict_after_its_send() {
        use std::io::{Read, Write};
        let dir = std::env::temp_dir().join(format!("sixm-game-side-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("leonida_loader.log");
        std::fs::write(&log, "menu installed: an old run\n").unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let log2 = log.clone();
        let fake = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut got = Vec::new();
            s.read_to_end(&mut got).unwrap();
            let mut f = std::fs::OpenOptions::new().append(true).open(&log2).unwrap();
            writeln!(f, "pid 7, ps5debug ok").unwrap();
            writeln!(f, "game not running").unwrap();
            got.len()
        });
        // An empty game side still goes through the same path here.
        let (text, again) = send_once(&addr, log.to_str().unwrap(), Duration::from_secs(5));
        assert_eq!(fake.join().unwrap(), ELF.len());
        assert!(again && text.contains("isn't running yet"), "{text}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
