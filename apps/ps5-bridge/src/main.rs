// SPDX-License-Identifier: GPL-3.0-or-later
//! sixm-ps5-bridge: joins a FasterMP server for a PS5 player, using FasterMP's own
//! `larp-net` client unchanged, and relays player states to and from the PS5
//! over the LAN (protocol SXB1, see PROTOCOL.md).
//!
//!   sixm-ps5-bridge <server ip[:port]> [--name PS5] [--key ps5.key]
//!                   [--listen 0.0.0.0:30180] [--fp <server fingerprint>]
//!                   [--build 186]
use std::collections::{HashMap, HashSet};
use std::net::{SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use larp_net::{Client, EntityRef, Event, Identity, Impact, ImpactKind, NO_SEAT, ObjectKind, PlayerState, flags};

const MAGIC: &[u8; 4] = b"SXB1";
const T_HELLO: u8 = 1;
const T_STATE: u8 = 2;
const T_STATUS: u8 = 3;
const T_PEER: u8 = 4;
const T_LEFT: u8 = 5;
const T_KNOCK: u8 = 6;
/// LOOK (outfits agent, M15b46): bridge -> PS5, what player `id` wears: u32 id, u64 model, u32 preset (0 none),
/// u8 n, n x (u32 item, u32 variant; 0 = the item's base). From FasterMP `Look` items + `LookVariants` pairs.
/// Sent when it changes and again every 5 s; older Duo builds ignore the type.
const T_LOOK: u8 = 15; // 13 is the PS5 mic, 14 SPEAK
const STATE_LEN: usize = 96;

/// Set by SIGINT/SIGTERM: say goodbye to the server instead of lingering until its timeout.
static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn on_signal(_: libc::c_int) { STOP.store(true, Ordering::SeqCst); }

fn stamp() -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let s = t.as_secs() % 86400;
    format!("{:02}:{:02}:{:02}.{:03}", s / 3600, s / 60 % 60, s % 60, t.subsec_millis())
}

macro_rules! log { ($($a:tt)*) => { println!("{} {}", crate::stamp(), format!($($a)*)) } }

mod companion;
mod effects; // XEL port
mod anim; // XEL port
mod natives; // M15b75
mod sounds; // M15b75
mod fivem; // M15b76
#[path = "../../../mods/sixm/src/labels.rs"]
#[allow(dead_code)]
mod labels; // M15b76: FasterMP's own rules
mod scene; // XEL port
mod fade; // M15b71
mod canvas; // the PC look
mod host;
mod kiwi;
mod osk;
mod keymap; // M15b60
mod nui_keys; // M15b65
mod nui_menu; // M15b50m
mod pages; // built-in pages
mod xel_page;
#[cfg(any(feature = "voice", feature = "voice-link"))]
mod voice;
#[cfg(not(any(feature = "voice", feature = "voice-link")))]
#[path = "voice_off.rs"]
mod voice;
#[cfg(feature = "ps5")]
use ps5_std_rt as _;
mod wire;

fn put_state(b: &mut Vec<u8>, s: &PlayerState) {
    let f = |b: &mut Vec<u8>, v: f32| b.extend_from_slice(&v.to_le_bytes());
    b.extend_from_slice(&s.seq.to_le_bytes());
    b.extend_from_slice(&s.time.to_le_bytes());
    for v in s.pos { f(b, v) }
    f(b, s.heading);
    f(b, s.speed);
    for v in s.velocity { f(b, v) }
    b.extend_from_slice(&s.health.to_le_bytes());
    b.extend_from_slice(&s.flags.to_le_bytes());
    b.extend_from_slice(&s.weapon.to_le_bytes());
    b.extend_from_slice(&s.vehicle.to_le_bytes());
    b.extend_from_slice(&s.model.to_le_bytes());
    b.extend_from_slice(&s.seat_parent.to_le_bytes());
    f(b, s.pitch);
    f(b, s.roll);
    b.push(s.seat as u8);
    b.push(s.doors);
    b.extend_from_slice(&[0, 0]);
    for v in s.aim { f(b, v) }
}

fn get_state(b: &[u8]) -> Option<PlayerState> {
    if b.len() < STATE_LEN { return None; }
    let u32_ = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let f32_ = |i: usize| f32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let u64_ = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    let mut s = PlayerState::default();
    s.seq = u32_(0);
    s.time = u32_(4);
    s.pos = [f32_(8), f32_(12), f32_(16)];
    s.heading = f32_(20);
    s.speed = f32_(24);
    s.velocity = [f32_(28), f32_(32), f32_(36)];
    s.health = i16::from_le_bytes([b[40], b[41]]);
    s.flags = u16::from_le_bytes([b[42], b[43]]);
    s.weapon = u64_(44);
    s.vehicle = u64_(52);
    s.model = u64_(60);
    s.seat_parent = u32_(68);
    s.pitch = f32_(72);
    s.roll = f32_(76);
    s.seat = b[80] as i8;
    s.doors = b[81];
    s.aim = [f32_(84), f32_(88), f32_(92)];
    let ok = s.pos.iter().chain(s.velocity.iter()).chain(s.aim.iter()).all(|v| v.is_finite() && v.abs() < 100_000.0)
        && [s.heading, s.pitch, s.roll].iter().all(|v| v.is_finite() && v.abs() <= 720.0)
        && s.speed.is_finite() && (0.0..1000.0).contains(&s.speed)
        && s.velocity.iter().all(|v| v.abs() < 1000.0);
    if !ok { return None; }
    if s.seat != NO_SEAT && s.seat < -1 { s.seat = NO_SEAT; }
    Some(s)
}

fn band_name(b: u8) -> &'static str { ["plain", "title", "selected", "rule", "head"][(b as usize).min(4)] }

fn header(t: u8) -> Vec<u8> {
    let mut b = Vec::with_capacity(160);
    b.extend_from_slice(MAGIC);
    b.push(t);
    b
}

fn put_name(b: &mut Vec<u8>, name: &str, max: usize) {
    // Cut on a character, never inside one.
    let mut end = name.len().min(max);
    while !name.is_char_boundary(end) { end -= 1; }
    let n = &name.as_bytes()[..end];
    b.push(n.len() as u8);
    b.extend_from_slice(n);
}

/// The buttons in PAD mask `p` that are pressed now: down in `p`, up in the PAD before it (`wire`), which it becomes.
fn pad_presses(wire: &mut u32, p: u32) -> u32 {
    let pressed = p & !*wire;
    *wire = p;
    pressed
}

struct Args { loader: Option<String>, update: bool, exit_after: Option<Duration>, feed: bool, open_mic: bool, ps5_voice: bool, ps5_keyboard: bool, server: String, name: String, key: PathBuf, listen: String, fp: Option<String>, build: Option<u32>, ps5: Option<SocketAddr>, companion: Option<String>, list: String, cache: PathBuf, pnut: wire::Pnut }

/// M15b51m: what this program is, in Hello (`client`) and the join event.
pub const CLIENT: &str = "sixm-ps5-bridge M15b76 (FasterMP 195)";
const TAG: &str = " [PS5]";
/// M15b51m: the player name with " [PS5]" on the end, always, so every server's join log ("#N name (key) in") shows a
/// PS5 player. The base is cut on a character so the whole fits the server's 32 (it trims, drops control characters,
/// and keeps 32); a tag the player typed already isn't doubled.
fn ps5_name(name: &str) -> String {
    let mut base: String = name.trim().chars().filter(|c| !c.is_control()).collect();
    loop {
        let low = base.to_ascii_lowercase();
        let t = low.trim_end();
        let cut = ["[ps5]", "(ps5)"].iter().find(|x| t.ends_with(*x)).map(|x| t.len() - x.len());
        match cut { Some(n) => { base.truncate(n); base = base.trim_end().to_string(); } None => break }
    }
    let base: String = base.chars().take(32 - TAG.chars().count()).collect();
    let base = base.trim_end();
    format!("{}{TAG}", if base.is_empty() { "Player" } else { base })
}

/// M15b75: no server's sounds at all: `--no-sounds` (the player's choice).
static NO_SOUNDS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(!cfg!(feature = "voice-link"));
/// The one server we could only join without its sounds (it insisted on other files, or its download failed).
/// Another server still gets its sounds; this one gets them again after the bridge restarts.
static NO_SOUNDS_AT: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
/// `--no-inject`: don't send the game side this bridge carries (a Duo sent by hand, or a test).
static NO_INJECT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn sounds_for(server: &str) -> bool {
    !NO_SOUNDS.load(std::sync::atomic::Ordering::Relaxed)
        && NO_SOUNDS_AT.lock().unwrap_or_else(|e| e.into_inner()).as_deref() != Some(server)
}
fn connect(a: &Args, server: &str, id: Identity, fp: Option<&str>) -> Result<Client, larp_net::Error> {
    if !sounds_for(server) { return Client::connect_build(server, &a.name, id, fp, a.build); }
    Client::connect_sounds(server, &a.name, id, fp, a.build, a.cache.with_file_name("sounds-cache"), sounds::DOWNLOAD_MOST)
}

fn args() -> Result<Args, String> {
    let mut a = Args { loader: if cfg!(feature = "ps5") { Some("127.0.0.1:9021".into()) } else { None }, update: true, exit_after: None, feed: false, open_mic: false, ps5_voice: false, ps5_keyboard: false, server: String::new(), name: "PS5".into(), key: "ps5.key".into(), listen: "0.0.0.0:30180".into(), fp: None, build: Some(larp_net::BUILD), ps5: None,
        companion: Some("0.0.0.0:30182".into()), list: larp_net::list::DEFAULT_LIST.into(), cache: "resources-cache".into(), pnut: wire::Pnut::default() };
    let mut it = arg_list().into_iter();
    while let Some(x) = it.next() {
        let mut val = || it.next().ok_or(format!("{x} needs a value"));
        match x.as_str() {
            "--name" => a.name = val()?,
            "--key" => a.key = val()?.into(),
            "--listen" => a.listen = val()?,
            "--fp" => a.fp = Some(val()?),
            "--pnut" => a.pnut = wire::Pnut::parse(&val()?)?, // M15b50-pnut
            "--ps5" => { let v = val()?; let v = if v.contains(':') { v } else { format!("{v}:30181") }; a.ps5 = Some(v.parse().map_err(|_| "bad --ps5")?) }
            "--build" => a.build = Some(val()?.parse().map_err(|_| "bad --build")?),
            "--companion" => a.companion = Some(val()?),
            "--no-companion" => a.companion = None,
            "--no-feed" => a.feed = false,
            "--feed" => a.feed = true,
            "--open-mic" => a.open_mic = true,
            // voice through the PS5's own mic and TV: off unless asked for, until the game side stops its mic by
            // itself when the bridge goes quiet (PROTOCOL.md, SPEAK)
            "--ps5-voice" => a.ps5_voice = true,
            "--ps5-keyboard" => a.ps5_keyboard = true, // it stops the game while it is up
            "--no-sounds" => NO_SOUNDS.store(true, std::sync::atomic::Ordering::Relaxed), // M15b75
            "--no-inject" => NO_INJECT.store(true, std::sync::atomic::Ordering::Relaxed), // the game side is loaded another way
            "--list" => a.list = val()?,
            "--cache" => a.cache = val()?.into(),
            "--loader" => a.loader = Some(val()?),
            "--no-update" => a.update = false,
            "--exit-after" => a.exit_after = Some(Duration::from_secs(val()?.parse().map_err(|_| "bad --exit-after")?)),
            "-h" | "--help" => return Err(String::new()),
            s if s.starts_with('-') => return Err(unknown_option(s)),
            s => a.server = s.to_string(),
        }
    }
    if a.server.is_empty() { return Err("no server given".into()); }
    a.name = ps5_name(&a.name); // M15b51m: always marked, whatever the args say
    // "auto": this machine's own network address (on the PS5: the loader's relay treats 127.0.0.1 as the game,
    // so the bridge knocks on the console's LAN address instead; the packets never leave the console)
    if a.listen.starts_with("auto") || a.ps5.is_none() && cfg!(feature = "ps5") {
        if let Some(ip) = own_ip() {
            if a.listen.starts_with("auto") { a.listen = format!("{ip}:30180"); }
            if a.ps5.is_none() && cfg!(feature = "ps5") { a.ps5 = Some(SocketAddr::new(ip, 30181)); }
        } else { return Err("couldn't find this machine's network address".into()); }
    }
    Ok(a)
}

static STAGE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static LOOPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Where the main loop is: 1 knock, 2 PS5 receive, 3 server events, 4 rejoin, 5 view, 6 send to PS5, 7 scripts, 9 report.
fn stage(n: u32) { STAGE.store(n, Ordering::Relaxed); }

/// Logs if the main loop stops going round for 5 s, with the step it is in (once every 10 s while stuck).
fn watchdog() {
    std::thread::spawn(|| {
        let (mut last, mut since, mut told) = (0u64, Instant::now(), Instant::now() - Duration::from_secs(60));
        loop {
            std::thread::sleep(Duration::from_millis(1000));
            let n = LOOPS.load(Ordering::Relaxed);
            if n != last { last = n; since = Instant::now(); continue; }
            if since.elapsed() >= Duration::from_secs(5) && told.elapsed() >= Duration::from_secs(10) {
                told = Instant::now();
                log!("watchdog: main loop stuck {} s in step {}", since.elapsed().as_secs(), STAGE.load(Ordering::Relaxed));
            }
            // PS5: nothing can stop a stuck payload from outside, so it ends itself (the server drops it on its timeout)
            #[cfg(feature = "ps5")]
            if since.elapsed() >= Duration::from_secs(60) {
                log!("watchdog: stuck for 60 s in step {}: exiting", STAGE.load(Ordering::Relaxed));
                std::process::exit(3);
            }
        }
    });
}

/// The address other machines on the LAN reach us on (a UDP connect only picks a route: nothing is sent).
fn own_ip() -> Option<std::net::IpAddr> {
    let u = UdpSocket::bind("0.0.0.0:0").ok()?;
    u.connect("192.0.2.1:9").ok()?;
    let ip = u.local_addr().ok()?.ip();
    (!ip.is_unspecified()).then_some(ip)
}

mod self_update;
mod game_side; // one ELF: the bridge carries and installs the game side

/// Logged once when no game has linked 20 s after the start.
const NOT_LINKED_HINT: &str = "PS5 not linked: the bridge runs, but nothing has come from the game. The game side isn't running in GTA. \
    Walk around in story mode, send LeonidaLoader once, and check that L3 + Square opens the menu. The bridge links by itself after that.";

/// An unknown option, with the two usual args.txt mistakes spelled out.
fn unknown_option(s: &str) -> String {
    if s.contains(char::is_whitespace) {
        format!("unknown option {s} (args.txt takes one item per line: put the value on its own line)")
    } else {
        format!("unknown option {s} (a name or value must not start with dashes: put it on the line under its option, like --name)")
    }
}

#[cfg(test)]
#[test]
fn args_mistakes_are_explained() {
    assert!(unknown_option("--Player1").contains("must not start with dashes"));
    assert!(unknown_option("--fp 0123").contains("one item per line"));
}

/// What to tell a PS5 player whose bridge a server turned away for its build
/// (`ours`), or None for any other refusal. The server's own text is for PC
/// (F9, `update now`); a bridge is a file the player sends to the console.
fn out_of_date(reason: &str, ours: u32) -> Option<String> {
    let theirs = larp_net::same_build::wanted(reason).filter(|b| *b != ours)?;
    let which = if theirs > ours { "a newer" } else { "an older" };
    // FasterMP-PS5 package: it ships one bridge per server build in elf/ (named for the build), so point there first.
    Some(format!(
        "This bridge is for FasterMP build {ours}, but the server runs {which} build, {theirs}. \
         Send the FasterMP-PS5 package's bridge for build {theirs} instead (elf/build-{theirs}/ in the package; \
         if it has none, get a newer FasterMP-PS5 package), or ask the server owner to move to build {ours}."
    ))
}

#[cfg(test)]
#[test]
fn a_build_refusal_says_which_bridge_to_get() {
    let refused = larp_net::same_build::refusal(195, Some(194));
    let text = out_of_date(&refused, 194).unwrap();
    assert!(text.contains("for FasterMP build 194") && text.contains("a newer build, 195") && text.contains("elf/build-195/"), "{text}");
    assert!(!text.contains("F9"), "no PC advice: {text}");
    assert!(out_of_date(&larp_net::same_build::refusal(193, Some(194)), 194).unwrap().contains("an older build, 193"));
    // Not a build refusal, or the same build: left as it was.
    assert_eq!(out_of_date("banned", 194), None);
    assert_eq!(out_of_date(&larp_net::same_build::refusal(194, None), 194), None);
}

/// The command line; on the PS5, which gives a payload none, BRIDGE_ARGS from the build, then the lines of
/// /data/sixm-bridge/args.txt (one argument per line, # for comments).
fn arg_list() -> Vec<String> {
    #[cfg(not(feature = "ps5"))]
    { std::env::args().skip(1).collect() }
    #[cfg(feature = "ps5")]
    {
        let mut v: Vec<String> = option_env!("BRIDGE_ARGS").unwrap_or("").split('\x1f').filter(|x| !x.is_empty()).map(String::from).collect();
        if let Ok(t) = std::fs::read_to_string(PS5_DIR.to_string() + "/args.txt") {
            v.extend(t.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from));
        }
        v
    }
}

/// M15b66: a file of this name in the working folder (on the PS5 /data/sixm-bridge) stops the bridge.
const STOP_FILE: &str = "stop";
/// Without the game this long, the bridge leaves the server (long enough for a crash or a restart of GTA).
const NO_GAME: Duration = Duration::from_secs(600);

#[cfg(feature = "ps5")]
const PS5_DIR: &str = "/data/sixm-bridge";

/// PS5: work in /data/sixm-bridge and send stdout and stderr to bridge.log there. The loader hands a payload
/// the socket it was sent over as stdout; once that closes, a println! would abort the payload.
#[cfg(feature = "ps5")]
fn ps5_setup() {
    use std::os::fd::IntoRawFd;
    let _ = std::fs::create_dir_all(PS5_DIR);
    let _ = std::env::set_current_dir(PS5_DIR);
    let log = PS5_DIR.to_string() + "/bridge.log";
    if std::fs::metadata(&log).is_ok_and(|m| m.len() > 4 << 20) { let _ = std::fs::rename(&log, log.clone() + ".old"); }
    if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(&log) {
        let fd = f.into_raw_fd();
        // SAFETY: plain descriptor copies onto stdout and stderr
        unsafe { libc::dup2(fd, 1); libc::dup2(fd, 2); libc::close(fd); }
    }
    println!("==== sixm-ps5-bridge {} (PS5 payload, larp-net build {}) ====", env!("CARGO_PKG_VERSION"), larp_net::BUILD);
}

fn main() {
    #[cfg(feature = "ps5")]
    ps5_setup();
    let started = Instant::now();
    let mut link_hint = false;
    let _ = larp_net::CLIENT.set(CLIENT.to_string()); // M15b51m
    host::offer_195(); // M15b59: no station audio, no gestures
    let a = match args() {
        Ok(a) => a,
        Err(e) => {
            if !e.is_empty() { eprintln!("{e}"); }
            eprintln!("usage: sixm-ps5-bridge <server ip[:port]> [--name PS5] [--key ps5.key] [--listen 0.0.0.0:30180] [--fp FINGERPRINT] [--build N] [--ps5 IP[:30181]]\n       [--companion 0.0.0.0:30182 | --no-companion] [--list URL] [--cache resources-cache]\n       [--feed] [--open-mic] [--ps5-voice] [--pnut hits,world,cars,swings,punch,gate,mode,summon|all]");
            std::process::exit(2);
        }
    };
    // SAFETY: the handler only stores to an atomic.
    unsafe {
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
    }
    // Retried: a bridge that just handed over to this one may hold it a moment longer.
    let mut asked = false;
    let sock = self_update::retry(|| UdpSocket::bind(&a.listen).inspect_err(|e| {
        // M15b66: an older bridge still has it: ask it to leave (it looks for this file twice a second)
        if cfg!(feature = "ps5") && e.kind() == std::io::ErrorKind::AddrInUse && !asked {
            asked = true;
            log!("a bridge is already running: asking it to stop");
            let _ = std::fs::write(STOP_FILE, "");
        }
    }))
        .unwrap_or_else(|e| { eprintln!("can't listen on {}: {e}", a.listen); std::process::exit(1) });
    #[cfg(not(feature = "ps5"))]
    sock.set_read_timeout(Some(Duration::from_millis(5))).ok();
    // PS5: non-blocking and polled. The first payload run's main loop stopped ~30 s in with the game linked;
    // a blocking receive with a timeout goes through ps5-std-rt's kevent wait, so it's kept out of the picture.
    #[cfg(feature = "ps5")]
    sock.set_nonblocking(true).ok();
    watchdog();
    log!("SXB1 listening on {} for the PS5", a.listen);
    // One ELF: the game side goes into GTA from here; nothing else to send.
    match a.loader.clone() {
        Some(loader) if game_side::carried() && !NO_INJECT.load(std::sync::atomic::Ordering::Relaxed) => {
            log!("game side: sending it to the ELF loader at {loader}");
            game_side::install(loader, |text| log!("{text}"));
        }
        _ if game_side::carried() => log!("game side: not sent (--no-inject, or no ELF loader)"),
        _ => {}
    }

    // Joins the server, retrying every 3 s (the server may be down or restarting).
    let join = |a: &Args, server: &str, fp: Option<&str>| -> Client {
        loop {
            let identity = Identity::load_or_create(&a.key).unwrap_or_else(|e| { eprintln!("key {}: {e}", a.key.display()); std::process::exit(1) });
            log!("joining {} as {:?} (key {}, build {:?})", server, a.name, &identity.public_hex()[..8], a.build);
            match connect(a, server, identity, fp) {
                Ok(c) => return c,
                Err(e) => { log!("can't connect: {e}; retrying in 3 s"); std::thread::sleep(Duration::from_secs(3)); }
            }
        }
    };
    // The server to be on: the one given, until the PS5 player picks another.
    let (mut server, mut server_fp) = (a.server.clone(), a.fp.clone());
    let mut client = join(&a, &server, server_fp.as_deref());
    let mut rejoin_at: Option<Instant> = None;
    let mut told: Option<u32> = None; // M15b51m: the id the join event was sent for

    // M15: the server's client scripts run here (host.rs); the companion page
    // (companion.rs) gives the player a keyboard, the server browser and the log.
    let mut host = host::Host::new(a.cache.clone());
    if a.ps5_keyboard { host.ps5_keyboard(); }
    let caps_file = std::path::PathBuf::from("caps.txt"); // M15b49m: the working folder (on the PS5 /data/sixm-bridge)
    host.set_server(&caps_file, &server);
    let page = a.companion.as_deref().and_then(|addr| match self_update::retry(|| companion::start(addr)) {
        Ok((p, tok)) => {
            // the address the PS5's network reaches this laptop on (no packet is sent: a UDP connect only picks a route)
            let here = UdpSocket::bind("0.0.0.0:0").ok().and_then(|u| { u.connect(a.ps5.unwrap_or_else(|| "192.0.2.1:9".parse().unwrap())).ok()?; u.local_addr().ok() })
                .map(|l| l.ip().to_string()).filter(|ip| ip != "0.0.0.0").unwrap_or_else(|| "<this laptop's LAN address>".into());
            let host = if addr.starts_with("0.0.0.0") { here } else { addr.rsplit_once(':').map_or(addr.to_string(), |h| h.0.to_string()) };
            log!("companion page (open on a phone or this laptop): http://{host}:{}/?t={tok}", addr.rsplit(':').next().unwrap_or("30182"));
            Some(p)
        }
        Err(e) => { log!("companion page not started on {addr}: {e}"); None }
    });
    let mut serials = [0u16; 2];
    let mut panels: [Option<host::Panel>; 2] = [None, None];
    let mut notices: std::collections::VecDeque<String> = Default::default();
    let mut pad_held = 0u32;      // buttons held, newest PAD; 0 once PAD has been quiet for 1 s
    // the newest PAD as it came, for presses only: kept over a quiet spell, so a button still held when PAD comes
    // back is no new press. Cleared for a new session, where the first PAD's buttons are presses.
    let mut pad_wire = 0u32;
    let mut pad_seen = Instant::now() - Duration::from_secs(60); // when the newest PAD came
    let mut pad_edges = 0u32;     // pressed since the last script tick
    let mut last_host_tick = Instant::now();
    let mut capture_sent = (false, false);
    let mut last_capture = Instant::now();
    let (mut wear_sent, mut last_wear) = (0u8, Instant::now()); // M15b72
    let (mut fade_sent, mut last_fade) = (0u8, Instant::now()); // M15b71
    let (mut car_sent, mut last_car) = ((0u8, 0u8, 0u8, 0u8), Instant::now()); // M15b70
    let (mut wanted_sent, mut last_wanted, mut was_arrested) = ((None, None, 0u8), Instant::now(), false); // M15b66
    let (mut chords_sent, mut last_chords) = ([0u32; 3], Instant::now()); // XEL port
    let (mut mask_sent, mut last_mask) = ((0, 0), Instant::now()); // M15b60
    let mut last_page = Instant::now();
    let mut last_panels = Instant::now();
    let mut cv = canvas::Link::new();
    // the server browser
    let mut servers: Vec<larp_net::list::Listed> = Vec::new();
    let mut servers_note = String::from("not fetched yet");
    // M15c: the server browser on the TV (FasterMP's menu action, R1 + Up)
    let mut browser = Browser::default();
    let mut feed_last: Option<host::Panel> = None;
    let mut hot_mic = false;
    // the hot-mic chord counts only once it has been let go in this session: held through a reconnect, it is no press
    let mut hot_mic_ready = false;
    let (list_tx, list_rx) = std::sync::mpsc::channel::<Result<Vec<larp_net::list::Listed>, String>>();
    // hits and deaths
    let mut last_hit: Option<(u32, u64, Instant)> = None;
    let mut was_dead = false;
    let mut hits_in = 0u64;
    let mut hits_out = 0u64;
    // M15b50-pnut (PNUT's The Block ports, each only with its --pnut word)
    let pn = a.pnut;
    let mut own_vehicles: HashSet<u32> = HashSet::new();
    let mut own_car: Option<u32> = None; // the server's car we are driving
    let mut car_place = CarPlace::default(); // XEL port
    let mut last_world = Instant::now() - Duration::from_secs(10);
    let mut my_swing: Option<Instant> = None;
    let mut own_at: Option<([f32; 3], u16, Instant)> = None;
    let mut last_punch: HashMap<u32, Instant> = HashMap::new();
    let mut last_swing: HashMap<u32, Instant> = HashMap::new();
    let mut hit_gate = wire::HitGate::default();
    let mut said_mode = false;
    let (mut swings_out, mut punches, mut hits_refused) = (0u32, 0u32, 0u32);
    if pn.hits || pn.world || pn.cars || pn.swings || pn.punch || pn.gate || pn.mode || pn.summon { log!("pnut ports on: {pn:?}"); }
    // voice: push-to-talk is the PS5 touchpad held (see PROTOCOL.md), or the companion page button
    let mut voice = voice::Voice::new();
    let mut page_talk = companion::TalkLease::default();
    #[cfg(feature = "voice-link")]
    let mut speak_flag = (false, Instant::now());
    #[cfg(feature = "voice-link")]
    let mut mic_frames = 0u64;

    let mut ps5: Option<SocketAddr> = None;
    let mut ps5_seen = Instant::now() - Duration::from_secs(60);
    let mut ps5_was_live = false;
    let mut sent_to_ps5: HashMap<u32, u32> = HashMap::new(); // id -> last seq relayed
    let mut sent_look: HashMap<u32, (u64, Instant)> = HashMap::new(); // LOOK: id -> (content hash, sent at)
    let mut known: HashSet<u32> = HashSet::new();
    let mut from_ps5 = 0u64;
    let mut to_ps5 = 0u64;
    let mut last_status = Instant::now() - Duration::from_secs(10);
    let _ = std::fs::remove_file(STOP_FILE); // left over, or meant for the one before
    let mut stop_look = Instant::now();
    let mut game_seen = Instant::now();
    let mut last_report = Instant::now();
    let mut last_ping = Instant::now();
    let mut buf = [0u8; 1500];
    let mut last_knock = Instant::now() - Duration::from_secs(10);
    let mut dropped = 0u64;
    let mut unknown_logged: HashSet<u8> = HashSet::new();

    loop {
        LOOPS.fetch_add(1, Ordering::Relaxed);
        if a.exit_after.is_some_and(|d| started.elapsed() >= d) && !STOP.load(Ordering::SeqCst) {
            log!("--exit-after reached: leaving the server");
            STOP.store(true, Ordering::SeqCst);
        }
        // M15b70: GTA closed and the bridge forgotten: don't stay on the server as a player who never moves
        if cfg!(feature = "ps5") && game_seen.elapsed() >= NO_GAME && !STOP.load(Ordering::SeqCst) {
            log!("no word from the game for {} minutes: leaving the server", NO_GAME.as_secs() / 60);
            STOP.store(true, Ordering::SeqCst);
        }
        if stop_look.elapsed() >= Duration::from_millis(500) {
            stop_look = Instant::now();
            if std::fs::remove_file(STOP_FILE).is_ok() { log!("the file \"stop\" is there: leaving the server"); STOP.store(true, Ordering::SeqCst); }
        }
        if let Some(update) = self_update::ready() {
            match update {
                Ok((build, elf)) => {
                    log!("bridge build {build} downloaded and checked against the signed release: handing over");
                    let _ = client.farewell().say(None, Duration::from_millis(1500));
                    if let Some(to) = ps5 {
                        let _ = sock.send_to(&wire::notify(&format!("Bridge updated to build {build}: starting it."), 8000), to);
                    }
                    let _ = std::fs::write("sixm-bridge-ps5.elf", &elf);
                    match self_update::hand_over(a.loader.as_deref().unwrap_or_default(), &elf) {
                        Ok(()) => { log!("handed to the loader: this bridge stops, build {build} starts"); std::process::exit(0); }
                        Err(e) => {
                            log!("the loader didn't take the new bridge ({e}); send sixm-bridge-ps5.elf by hand");
                            notices.push_back(format!("Update to build {build} couldn't start: {e}. Send the new bridge by hand."));
                            rejoin_at = Some(Instant::now() + Duration::from_secs(3));
                        }
                    }
                }
                Err(e) => {
                    log!("bridge update failed: {e}");
                    notices.push_back(format!("Bridge update failed: {e}. Download the new sixm-bridge-ps5.elf from the release."));
                }
            }
        }
        if STOP.load(Ordering::SeqCst) {
            let said = client.farewell().say(None, Duration::from_millis(1500));
            if let Some(to) = ps5 {
                if host.skin_home() { for d in wire::to_ps5(&mut serials, &host::ToPs5::Skin(None)) { let _ = sock.send_to(&d, to); } } // M15b72
                let _ = sock.send_to(&wire::features(0), to); // XEL port
                // no panel stays behind (the Duo clears them itself only once a bridge has been silent for 20 s)
                for k in 0..2 { for d in wire::to_ps5(&mut serials, &host::ToPs5::Panel(k, None)) { let _ = sock.send_to(&d, to); } }
                let mut b = header(T_STATUS);
                b.extend_from_slice(&[0; 11]);
                put_name(&mut b, "bridge stopped", 120);
                let _ = sock.send_to(&b, to);
            }
            log!("stopping: goodbye {}", if said { "received by the server" } else { "not confirmed" });
            std::process::exit(0);
        }
        // bridge -> PS5 first contact: the PS5 answers to where this came from
        stage(1);
        if let Some(p) = a.ps5 { if last_knock.elapsed() > Duration::from_secs(1) { last_knock = Instant::now(); let _ = sock.send_to(&header(T_KNOCK), p); } }
        // PS5 -> bridge
        let mut got_any = false;
        stage(2);
        while let Ok((n, from)) = sock.recv_from(&mut buf) {
            got_any = true;
            let b = &buf[..n];
            if n < 5 || &b[..4] != MAGIC { continue; }
            // Only the PS5: with --ps5, only its IP; and once linked, only that address
            // until it has been silent for 5 s (a restarted PS5 payload gets a new port).
            if a.ps5.is_some_and(|p| p.ip() != from.ip()) { dropped += 1; continue; }
            if ps5.is_some_and(|p| p != from) && ps5_seen.elapsed() < Duration::from_secs(5) { dropped += 1; continue; }
            #[cfg(feature = "voice-link")]
            if b[4] == wire::T_MIC && n == 8 + 640 && ps5 == Some(from) {
                if !a.ps5_voice { dropped += 1; continue; }
                if mic_frames == 0 { log!("voice: first mic frame from the PS5"); }
                mic_frames += 1;
                voice::from_ps5(&b[8..]);
                continue;
            }
            if !matches!(b[4], T_HELLO | T_STATE | wire::T_PAD | wire::T_HIT | wire::T_TEXT | wire::T_WANTED | wire::T_CAR | wire::T_CARS | wire::T_WEAR | wire::T_FEATURES | wire::T_EQUIP | effects::T_EFFECTS | effects::T_CARRIED | effects::T_HEALTH | natives::T_RESULT | anim::T_ANIM | scene::T_SCENE | scene::T_PEOPLE | wire::T_UI | canvas::T_CANVAS) && !(b[4] == wire::T_SWING && pn.swings) {
                if unknown_logged.insert(b[4]) { log!("PS5 sent unknown type {} (logged once)", b[4]); }
                dropped += 1;
                continue;
            }
            if ps5 != Some(from) {
                log!("PS5 at {from}");
                host.effects_again(); // XEL port
                pages::set_wide(false);
                cv.forget();
                // a new session of the game side: nothing held or switched on carries over to it
                #[cfg(feature = "voice-link")]
                if let Some(old) = ps5 { let _ = sock.send_to(&voice::release_ps5(), old); }
                if hot_mic { log!("hot mic off (a new PS5 session)"); }
                hot_mic = false;
                hot_mic_ready = false;
                pad_held = 0;
                pad_wire = 0;
                pad_edges = 0;
                #[cfg(feature = "voice-link")]
                { speak_flag = (false, Instant::now() - Duration::from_secs(1)); }
            }
            ps5 = Some(from);
            ps5_seen = Instant::now();
            match b[4] {
                T_HELLO => {}
                T_STATE => {
                    let Some(s) = get_state(&b[5..]) else { dropped += 1; continue };
                    {
                        if from_ps5 == 0 { log!("first PS5 state: pos {:.1},{:.1},{:.1} model {:x}", s.pos[0], s.pos[1], s.pos[2], s.model); }
                        from_ps5 += 1;
                        // deaths: the PS5's state says when its player is dead
                        let dead = s.flags & flags::DEAD != 0;
                        if dead && !was_dead {
                            let killer = last_hit.filter(|h| h.2.elapsed() < Duration::from_secs(10));
                            log!("PS5 player died{}", killer.map(|k| format!(", killed by #{}", k.0)).unwrap_or_default());
                            client.died(killer.map(|k| k.0), killer.map_or(0, |k| k.1));
                        } else if !dead && was_dead {
                            client.respawned();
                            last_hit = None;
                        }
                        was_dead = dead;
                        own_at = Some((s.pos, s.flags, Instant::now()));
                        host.set_own(s.pos, s.heading);
                        host.set_own_state(s.clone());
                        host.set_own_moves(s.velocity, s.flags & flags::RAGDOLL != 0); // M15b76
                        host.set_in_car(s.flags & flags::IN_VEHICLE != 0); // M15b60
                        host.set_dead(s.flags & flags::DEAD != 0);
                        host.set_car_model(if s.flags & flags::IN_VEHICLE != 0 { s.vehicle } else { 0 });
                        own_car = (s.seat_parent != 0 && s.flags & flags::DRIVER != 0).then_some(s.seat_parent);
                        // XEL port: the server's car we drive: its place is ours to tell, as the PC client does
                        if s.seat_parent != 0 && own_vehicles.contains(&s.seat_parent) && s.flags & flags::DRIVER != 0 { car_place.drive(&client, &s); }
                        client.send_state(s);
                    }
                }
                wire::T_PAD => {
                    if let Some(p) = wire::get_pad(&b[5..]) {
                        pad_edges |= pad_presses(&mut pad_wire, p);
                        pad_held = p;
                        // from a real PAD only: one with the hot-mic chord not all down arms it
                        let chord = host::action("hotmic").map_or(0, |a| a.1);
                        if chord != 0 && p & chord != chord { hot_mic_ready = true; }
                        pad_seen = Instant::now();
                    }
                }
                wire::T_FEATURES | wire::T_EQUIP | effects::T_EFFECTS | effects::T_CARRIED | effects::T_HEALTH | natives::T_RESULT | anim::T_ANIM | scene::T_SCENE | scene::T_PEOPLE => host.effects_report(b[4], &b[5..n]), // XEL port
                canvas::T_CANVAS => if cv.report(&b[5..n]) { log!("canvas: {}", if canvas::on() { "the PS5 draws XEL's pages as on PC" } else { "off" }); },
                wire::T_UI => if n == 8 { pages::set_wide(b[5] & 1 != 0); } // XEL port
                wire::T_CARS => for p in wire::get_cars(&b[5..n]).unwrap_or_default() {
                    // not the one we drive: its place comes with our own state
                    let driven = own_car == Some(p.id);
                    if own_vehicles.contains(&p.id) && !driven && let Some(m) = client.with_view(|v| v.objects.get(&p.id).map(|o| o.model)) { car_place.stands(&client, p.id, m, &p); }
                },
                wire::T_CAR => if let Some(c) = wire::get_car(&b[5..n]) { host.car_report(c); } // M15b70
                wire::T_WEAR => if let Some((serial, state, on)) = wire::get_wear(&b[5..n]) { host.wear_report(serial, state, on); } // M15b72
                // M15b66: our player's wanted level; scripts and the server hear of a change, and of an arrest
                wire::T_WANTED => {
                    if let Some((level, arrested)) = wire::get_wanted(&b[5..n]) {
                        if host.wanted_report(level).is_some() { log!("wanted level {level}"); client.wanted_changed(level); }
                        if arrested && !was_arrested && let Some((p, _, _)) = own_at {
                            log!("being arrested at level {level}");
                            client.busted(p, level);
                            host.busted(p, level);
                        }
                        was_arrested = arrested;
                    }
                }
                wire::T_TEXT => {
                    // the PS5 keyboard closed: what was typed goes to the open box, then Enter (or Escape)
                    if n >= 7 {
                        let len = (b[6] as usize).min(n - 7);
                        let text = String::from_utf8_lossy(&b[7..7 + len]).into_owned();
                        if b[5] & 1 != 0 {
                            log!("PS5 typed {} characters", text.chars().count());
                            host.type_text(&text);
                            host.press_key("enter");
                        } else {
                            log!("PS5 keyboard cancelled");
                            host.press_key("escape");
                        }
                    }
                }
                wire::T_SWING => {
                    // M15b50-pnut: our player swung a fist: the server tells the others (Melee), at most one in 400 ms
                    if let Some(target) = wire::get_swing(&b[5..n]) {
                        if my_swing.is_none_or(|at| at.elapsed() >= Duration::from_millis(400)) && client.joined() {
                            my_swing = Some(Instant::now());
                            client.melee(target);
                            swings_out += 1;
                            if swings_out <= 10 { log!("PS5 swings (at {target:?})"); }
                            // punch: 30 points when the server's own last positions put both within 4.5 m, once in 0.7 s per target
                            if let (true, Some(t)) = (pn.punch, target) {
                                let lands = {
                                    let view = client.view();
                                    let tgt = view.players.contains_key(&t).then(|| view.states.get(&t)).flatten();
                                    wire::punch_lands(own_at.map(|(p, f, at)| (p, f, at.elapsed().as_millis())),
                                        tgt.map(|(s, at)| (s.pos, s.flags, s.health, at.elapsed().as_millis())), 4.5)
                                        .and_then(|d| tgt.map(|(s, _)| (s.pos, d)))
                                };
                                if let Some((at, dist)) = lands {
                                    if last_punch.get(&t).is_none_or(|x| x.elapsed() >= Duration::from_millis(700)) {
                                        last_punch.insert(t, Instant::now());
                                        client.impact(Impact::hit(t, ImpactKind::Melee, 30, 0, at));
                                        punches += 1;
                                        if punches <= 20 { log!("PS5 punch hits #{t} for 30 ({dist:.1} m)"); }
                                    }
                                }
                            }
                        }
                    }
                }
                wire::T_HIT => {
                    if let Some(h) = wire::get_hit(&b[5..]) {
                        let (here, me) = { let v = client.view(); (v.players.contains_key(&h.target), v.id) };
                        // M15b50-pnut gate: not on ourselves, not while dead, rate-limited, bullets at most 250, weapon 0
                        let ok = !pn.gate || (Some(h.target) != me && !own_at.is_some_and(|(_, f, _)| f & flags::DEAD != 0) && hit_gate.admit(h.target, h.kind, Instant::now()));
                        if !ok && hits_refused < 10 { hits_refused += 1; log!("PS5 hit on #{} refused (us, dead, or too fast)", h.target); }
                        if here && ok {
                            let kind = match h.kind { 0 => ImpactKind::Melee, 1 => ImpactKind::Bullet, 2 => ImpactKind::Vehicle, 4 => ImpactKind::Explosion, _ => ImpactKind::Other };
                            let (dmg, weapon) = if pn.gate { (wire::HitGate::points(h.kind, h.damage), 0) } else { (h.damage, h.weapon) };
                            let mut imp = Impact::hit(h.target, kind, dmg, weapon, h.at);
                            imp.bone = h.bone;
                            client.impact(imp);
                            hits_out += 1;
                            if hits_out <= 20 { log!("PS5 hit #{} for {} (weapon {:x})", h.target, h.damage, h.weapon); }
                        }
                    }
                }
                _ => {}
            }
        }

        // PS5: the socket is non-blocking (no wait inside recv), so rest 2 ms when nothing came
        #[cfg(feature = "ps5")]
        if !got_any { std::thread::sleep(Duration::from_millis(2)); }
        #[cfg(not(feature = "ps5"))]
        let _ = got_any;
        stage(3);
        if pn.mode && !said_mode && client.joined() {
            said_mode = true; // M15b50-pnut: the server moves (/tp, /summon) only players whose game says free roam
            client.emit("sixm:mode", vec![false.into()]);
            log!("told the server our game is in free roam");
        }
        for e in client.events() {
            log!("{e}");
            host.event(&client, &e);
            // M15b50-pnut: an admin summoned our player to another one: the PS5 goes there (CMD 2, the server-fx teleport)
            if let (true, Event::Script { name, args }) = (pn.summon, &e) {
                if name == "moderation:move" && args.first().and_then(|a| a.as_str()) == Some("summon") {
                    let to = args.get(3).and_then(|a| a.as_u64()).and_then(|t| u32::try_from(t).ok());
                    let at = to.and_then(|t| client.view().states.get(&t).map(|(s, _)| s.pos));
                    match (at, ps5) {
                        (Some(p), Some(addr)) if p.iter().all(|v| v.is_finite() && v.abs() < 100_000.0) && p[2] > -300.0 && p[2] < 3000.0 => {
                            for d in wire::to_ps5(&mut serials, &host::ToPs5::Teleport([p[0] + 2.0, p[1], p[2] + 0.5], false)) { let _ = sock.send_to(&d, addr); }
                            log!("summoned to #{}: teleporting the PS5 there", to.unwrap_or(0));
                        }
                        _ => log!("a summon of the PS5 player could not be followed"),
                    }
                }
            }
            // M15b50-pnut: a vehicle the server made for our player: only our game can make it (CMD 5), and remove it (CMD 6)
            { // M15b75: on every server, as on PC
                if let Event::Object(o) = &e {
                    if o.kind == ObjectKind::Vehicle && o.tag == 0 && Some(o.owner) == client.view().id {
                        if let Some(to) = ps5 {
                            host.use_cars();
                            if let Some(m) = host.features_out() { let _ = sock.send_to(&wire::features(m), to); }
                            let _ = sock.send_to(&wire::spawn_vehicle(o.id, o.model, o.pos, o.heading, o.auto_place), to);
                            own_vehicles.insert(o.id);
                            log!("told the PS5 to create vehicle {} ({:x})", o.id, o.model);
                        }
                    }
                }
                if let Event::Removed(id) = &e {
                    if own_vehicles.remove(id) {
                        if let Some(to) = ps5 { let _ = sock.send_to(&wire::remove_vehicle(*id), to); }
                        log!("told the PS5 to remove vehicle {id}");
                    }
                }
            }
            // M15b66: the server sets or clears our player's wanted level
            match &e { Event::WantedSet(l) => host.wanted_from_server(*l), Event::WantedClear => host.wanted_from_server(0), _ => {} }
            // M15b50-pnut: a player we show swung: the PS5 plays it on their puppet (CMD 8), one in 150 ms per player
            if let (true, Event::Melee { from, target }) = (pn.swings, &e) {
                if let Some(to) = ps5 {
                    if known.contains(from) && last_swing.get(from).is_none_or(|t| t.elapsed() >= Duration::from_millis(150)) {
                        last_swing.insert(*from, Instant::now());
                        let _ = sock.send_to(&wire::swing(*from, *target), to);
                    }
                }
            }
            // a hit on our player: the PS5 applies it to its own character
            if let Event::Impact { from, impact } = &e {
                if impact.target == EntityRef::Player(client.view().id.unwrap_or(u32::MAX)) && impact.damage > 0 {
                    last_hit = Some((*from, impact.weapon, Instant::now()));
                    hits_in += 1;
                    if let Some(to) = ps5 {
                        let kind = match impact.kind { ImpactKind::Melee => 0, ImpactKind::Bullet => 1, ImpactKind::Vehicle => 2, ImpactKind::Push => 3, ImpactKind::Explosion => 4, ImpactKind::Other => 5 };
                        let d = if pn.hits { wire::damage30(*from, impact.damage, impact.weapon, impact.bone, kind) } else { wire::damage(*from, impact.damage, impact.weapon, impact.bone, kind) };
                        let _ = sock.send_to(&d, to);
                    }
                }
            }
            // A server on another build turns this bridge away every time: say
            // so where the player looks (TV, companion page), not in PC terms,
            // and ask again only once a minute.
            if let Event::Refused(reason) = &e
                && let Some(text) = out_of_date(reason, a.build.unwrap_or(larp_net::BUILD))
            {
                // A newer server: fetch its bridge, signed, and hand over to it.
                if let Some(want) = larp_net::same_build::wanted(reason)
                    && a.update && a.loader.is_some() && want > a.build.unwrap_or(larp_net::BUILD)
                    && self_update::start(a.build.unwrap_or(larp_net::BUILD), want)
                {
                    let note = format!("Updating this bridge to build {want} by itself: about a minute.");
                    log!("{note}");
                    notices.push_back(note.clone());
                    if let Some(to) = ps5 { let _ = sock.send_to(&wire::notify(&note, 15_000), to); }
                }
                log!("{text}");
                notices.push_back(text.clone());
                while notices.len() > 30 { notices.pop_front(); }
                if let Some(to) = ps5 { let _ = sock.send_to(&wire::notify(&text, 15_000), to); }
                rejoin_at = Some(Instant::now() + Duration::from_secs(60));
            } else if let Event::Disconnected(why) | Event::Refused(why) = &e {
                // M15b75: a server that insists on files we don't take, or a download that failed: join without its sounds
                if why.contains(larp_net::streams::NOT_OURS) || why.contains("download") {
                    log!("server sounds: off for {server} until the bridge starts again ({why})");
                    *NO_SOUNDS_AT.lock().unwrap_or_else(|e| e.into_inner()) = Some(server.clone());
                }
                // FasterMP-PS5: the disconnect that follows a build refusal must not undo its one-minute wait
                // (it did: the bridge asked every 3 s)
                if rejoin_at.is_some_and(|t| t > Instant::now() + Duration::from_secs(3)) {
                    log!("server link closed; asking again in a minute (the server runs another build)");
                } else {
                    log!("server link closed; rejoining in 3 s");
                    rejoin_at = Some(Instant::now() + Duration::from_secs(3));
                }
            }
        }
        stage(4);
        if rejoin_at.is_some_and(|t| Instant::now() >= t) {
            rejoin_at = None;
            // everyone the PS5 knows of is gone with the old link
            if let Some(to) = ps5 {
                for gone in known.drain() {
                    let mut b = header(T_LEFT);
                    b.extend_from_slice(&gone.to_le_bytes());
                    let _ = sock.send_to(&b, to);
                }
            }
            known.clear();
            sent_to_ps5.clear();
            own_vehicles.clear(); // XEL port
            host.stop_all();
            client = join(&a, &server, server_fp.as_deref());
            said_mode = false; // M15b50-pnut
            host.set_server(&caps_file, &server); // M15b50m: caps.txt again on every rejoin
            told = None;
            page_talk.clear();
            hot_mic = false;
        }

        stage(5);
        let view = client.view();
        // M15b51m: once a join: an event whose name says PS5. A stock server with no resource listening logs it
        // ("#N sent event sixm:client:ps5, which no resource listens for"), so owners see it even where character
        // names or Fluxer replace the player's name; a resource may listen (net.on) and get {platform, client}.
        if view.id.is_some() && told != view.id {
            told = view.id;
            client.emit("sixm:client:ps5", vec![serde_json::json!({"platform": "ps5", "client": CLIENT})]);
        }
        if last_ping.elapsed() > Duration::from_secs(5) {
            last_ping = Instant::now();
            for id in view.players.keys() { client.ping(*id); }
        }
        let ps5_live = ps5.is_some() && ps5_seen.elapsed() < Duration::from_secs(5);
        // M15b61: "not linked" alone told players nothing; say once what is missing
        if ps5.is_none() && !link_hint && started.elapsed() > Duration::from_secs(20) {
            link_hint = true;
            log!("{NOT_LINKED_HINT}");
        }
        if let (false, true, Some(_to)) = (ps5_live, ps5_was_live, ps5) {
            log!("PS5 silent for 5 s: mic released, hot mic off");
            hot_mic = false;
            #[cfg(feature = "voice-link")]
            {
                let _ = sock.send_to(&voice::release_ps5(), _to);
                speak_flag = (false, Instant::now());
            }
        }
        ps5_was_live = ps5_live;
        if ps5_live { game_seen = Instant::now(); }
        // hot mic belongs to one session on one server: not joined (a drop, a rejoin, another server) ends it, and
        // only a new press turns it on again
        if hot_mic && !client.joined() { log!("hot mic off (not joined)"); hot_mic = false; }
        // PAD comes on every change and about 5 times a second: a held button with no PAD for 1 s is not held any more
        if pad_seen.elapsed() > Duration::from_secs(1) { pad_held = 0; }
        stage(6);
        if let (true, Some(to)) = (ps5_live, ps5) {
            // remote players' newest states
            for (id, (state, at)) in &view.states {
                if Some(*id) == view.id { continue; }
                // only players who are here now, and only fresh states (no ghosts after a drop)
                if !view.players.contains_key(id) || at.elapsed() > Duration::from_secs(3) { continue; }
                if sent_to_ps5.get(id) == Some(&state.seq) { continue; }
                sent_to_ps5.insert(*id, state.seq);
                let name = view.players.get(id).map(|p| p.name.as_str()).unwrap_or("?");
                let mut b = header(T_PEER);
                b.extend_from_slice(&id.to_le_bytes());
                b.extend_from_slice(&(at.elapsed().as_millis().min(u32::MAX as u128) as u32).to_le_bytes());
                put_name(&mut b, name, 32);
                put_state(&mut b, state);
                if sock.send_to(&b, to).is_ok() { to_ps5 += 1; }
            }
            // LOOK: their outfit (items + named variants), on change and every 5 s
            for (id, items) in &view.looks {
                if Some(*id) == view.id || !view.players.contains_key(id) || items.is_empty() { continue; }
                let lv = view.look_variants.get(id);
                let model = lv.map(|v| v.model).unwrap_or(0);
                let preset = lv.and_then(|v| v.preset).unwrap_or(0);
                let mut b = header(T_LOOK);
                b.extend_from_slice(&id.to_le_bytes());
                b.extend_from_slice(&model.to_le_bytes());
                b.extend_from_slice(&preset.to_le_bytes());
                let n = items.len().min(40);
                b.push(n as u8);
                for item in &items[..n] {
                    let var = lv.and_then(|v| v.pairs.iter().find(|p| p.0 == *item)).map(|p| p.1).unwrap_or(0);
                    b.extend_from_slice(&item.to_le_bytes());
                    b.extend_from_slice(&var.to_le_bytes());
                }
                let h = b.iter().fold(0xcbf29ce484222325u64, |h, &x| (h ^ x as u64).wrapping_mul(0x100000001b3));
                if sent_look.get(id).is_some_and(|(old, at)| *old == h && at.elapsed() < Duration::from_secs(5)) { continue; }
                if sock.send_to(&b, to).is_ok() {
                    if sent_look.get(id).is_none_or(|(old, _)| *old != h) { log!("LOOK #{id}: {n} items, model {model:#x}, preset {preset:#x}"); }
                    sent_look.insert(*id, (h, Instant::now()));
                }
            }
            sent_look.retain(|id, _| view.players.contains_key(id));
            // departures
            let now: HashSet<u32> = view.players.keys().copied().collect();
            for gone in known.difference(&now) {
                let mut b = header(T_LEFT);
                b.extend_from_slice(&gone.to_le_bytes());
                let _ = sock.send_to(&b, to);
                sent_to_ps5.remove(gone);
            }
            known = now;
            // M15b50-pnut: the server's clock, weather and traffic, four times a second (CMD 7)
            if pn.world && last_world.elapsed() >= Duration::from_millis(250) {
                last_world = Instant::now();
                if let Some(w) = view.world_now() { let _ = sock.send_to(&wire::world(&w), to); }
            }
            if last_status.elapsed() > Duration::from_secs(1) {
                last_status = Instant::now();
                let mut b = header(T_STATUS);
                b.push(client.joined() as u8);
                b.extend_from_slice(&view.id.unwrap_or(0).to_le_bytes());
                b.extend_from_slice(&(view.server_rtt.map(|d| d.as_micros() as u32).unwrap_or(0)).to_le_bytes());
                b.extend_from_slice(&(view.players.len() as u16).to_le_bytes());
                put_name(&mut b, &view.status, 120);
                let _ = sock.send_to(&b, to);
            }
        }

        // the server's scripts, about 60 times a second
        stage(7);
        if last_host_tick.elapsed() >= Duration::from_millis(16) {
            last_host_tick = Instant::now();
            // what the companion page sent
            let mut inbox = page.as_ref().map(|p| std::mem::take(&mut p.lock().unwrap().inbox)).unwrap_or_default();
            // M15c: the server browser takes the controller while it is open
            let mut edges = std::mem::take(&mut pad_edges);
            let was_open = browser.open;
            if let Some(i) = browser.pad(edges, pad_held, host.texting(), &servers, &server) { inbox.push(i); }
            if browser.open || was_open { edges = 0; }
            host.set_overlay(browser.open); // M15b60
            // hot mic (FasterMP's action, R1 + Left on the PS5): talk without holding the touchpad, until pressed again
            let hot_chord = host::action("hotmic").map_or(0, |a| a.1);
            let chord_pressed = host::pad_action(edges, pad_held, 0, hot_chord);
            if chord_pressed && !hot_mic_ready { log!("hot mic chord held from before: let go and press again"); }
            if chord_pressed && hot_mic_ready && !host.texting() {
                hot_mic = !hot_mic;
                log!("hot mic {}", if hot_mic { "on" } else { "off" });
                if let (true, Some(to)) = (ps5_live, ps5) { let _ = sock.send_to(&wire::notify(if hot_mic { "Hot mic on" } else { "Hot mic off" }, 2500), to); }
            }
            if browser.open && !was_open {
                if servers.is_empty() || browser.fetched.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
                    inbox.push(companion::Input::Browse);
                }
            }
            for i in inbox {
                match i {
                    companion::Input::Type(t) => host.type_text(&t),
                    companion::Input::Key(k) => host.press_key(&k),
                    companion::Input::Command(line) => {
                        let line = line.trim().to_string();
                        if line.starts_with('/') { host.execute(&line); }
                        else if !line.is_empty() {
                            if host.running().iter().any(|r| r == "chat") { client.emit("chat:message", vec![line.into()]); }
                            else { notices.push_back("this server has no chat resource".into()); }
                        }
                    }
                    companion::Input::Join(addr, fp) => {
                        // one try: a server that is down leaves the player where they are
                        log!("PS5 player picked server {addr}");
                        let tried = Identity::load_or_create(&a.key).map_err(|e| e.to_string())
                            .and_then(|id| connect(&a, &addr, id, fp.as_deref()).map_err(|e| e.to_string()));
                        match tried {
                            Ok(c) => {
                                host.stop_all();
                                own_vehicles.clear(); // XEL port
                                if let Some(to) = ps5 {
                                    for gone in known.drain() { let mut b = header(T_LEFT); b.extend_from_slice(&gone.to_le_bytes()); let _ = sock.send_to(&b, to); }
                                }
                                known.clear();
                                sent_to_ps5.clear();
                                std::mem::replace(&mut client, c).close();
                                page_talk.clear();
                                hot_mic = false;
                                server = addr;
                                server_fp = fp;
                                host.set_server(&caps_file, &server); // M15b49m
                                told = None;
                                rejoin_at = None;
                                notices.push_back(format!("joining {server}"));
                            }
                            Err(e) => { log!("can't join {addr}: {e}"); notices.push_back(format!("can't join {addr}: {e}")); }
                        }
                    }
                    companion::Input::Browse => {
                        browser.fetched = Some(Instant::now());
                        servers_note = "fetching the list...".into();
                        let (tx, list) = (list_tx.clone(), a.list.clone());
                        std::thread::spawn(move || { let _ = tx.send(larp_net::list::fetch(&list).map_err(|e| e.to_string())); });
                    }
                    companion::Input::Talk(on) => page_talk.said(on, Instant::now()),
                }
            }
            if let Ok(r) = list_rx.try_recv() {
                match r {
                    Ok(l) => { servers_note = if l.is_empty() { "the list is empty".into() } else { String::new() }; servers = l; }
                    Err(e) => servers_note = format!("the list: {e}"),
                }
            }
            // push-to-talk: the companion page's button, or the PS5's touchpad held
            let talk = page_talk.held(Instant::now()) || a.open_mic || hot_mic || (ps5_live && pad_held & host::pad::TOUCHPAD != 0 && !host.capturing());
            voice.tick(&client, host.running().iter().any(|r| r == "voice"), talk);
            #[cfg(feature = "voice-link")]
            if let (true, Some(to)) = (ps5_live, ps5) {
                let on = a.ps5_voice && client.joined() && host.running().iter().any(|r| r == "voice") && !voice.failed;
                let frames = voice::to_ps5(on, talk, &mut speak_flag);
                for mut d in frames {
                    d[5] = if on { u8::from(talk) } else { 2 }; // 2: no voice chat, the mic stays shut
                    let _ = sock.send_to(&d, to);
                }
                for d in host.sounds_out() { let _ = sock.send_to(&d, to); }
            }
            if let Some(d) = &client.downloads {
                host.sounds_take(d.take_staged());
                if let Some(s) = d.status(true) { log!("server sounds: {s}"); }
            }
            let out = host.tick(&client, &client.view(), &a.name, edges, pad_held);
            for o in &out {
                match o {
                    // a panel only when it changed (scripts redraw every frame)
                    host::ToPs5::Panel(k, p) => {
                        let k = (*k as usize).min(1);
                        if panels[k] == *p { continue; }
                        panels[k] = p.clone();
                    }
                    host::ToPs5::Notify(t, _) => { notices.push_back(t.clone()); while notices.len() > 30 { notices.pop_front(); } }
                    _ => {}
                }
                if browser.open && matches!(o, host::ToPs5::Panel(0, _)) { continue; }
                // drawn as on PC: the text panel goes
                if let host::ToPs5::Panel(k, Some(p)) = o { if cv.show(*k as usize, Some(&p.look)) { if let (true, Some(to)) = (ps5_live, ps5) { for d in wire::to_ps5(&mut serials, &host::ToPs5::Panel(*k, None)) { let _ = sock.send_to(&d, to); } } continue; } }
                if let host::ToPs5::Panel(k, None) = o { cv.show(*k as usize, None); }
                if let (true, Some(to)) = (ps5_live, ps5) {
                    for d in wire::to_ps5(&mut serials, o) { let _ = sock.send_to(&d, to); }
                }
            }
            // the chat feed (--feed): new lines of the closed chat box go to the PS5's ticker too. Off by
            // default since M15c: the PS5 draws the chat box itself (M15b)
            let chat = host.panel_of(0, "chat");
            if a.feed && chat != feed_last {
                let lines = |p: &Option<host::Panel>| -> Vec<String> { p.as_ref().map(|p| p.rows.iter().filter(|r| r.band == 0)
                    .map(|r| r.spans.iter().map(|s| s.1.as_str()).collect::<String>().trim().to_string()).filter(|t| !t.is_empty()).collect()).unwrap_or_default() };
                let (old, new) = (lines(&feed_last), lines(&chat));
                // the box scrolls: new = old[d..] + what was added
                let d = (0..=old.len()).find(|&d| new.len() >= old.len() - d && new[..old.len() - d] == old[d..]).unwrap_or(old.len());
                // only the closed box's lines (new ones): the open box lists the history again
                if chat.as_ref().is_some_and(|p| !p.rows.iter().any(|r| r.band == 1)) {
                    for t in &new[old.len() - d..] {
                        if let (true, Some(to)) = (ps5_live, ps5) { let _ = sock.send_to(&wire::notify(t, 6000), to); }
                    }
                }
                feed_last = chat;
            }
            // the server browser's panel, when it changed; closed: the scripts' panel comes back
            let shown = browser.open.then(|| browser.panel(&servers, &servers_note, &server));
            if shown != browser.sent {
                let mut p = if browser.open { shown.clone() } else { panels[0].clone() };
                if cv.show(0, p.as_ref().map(|p| &p.look)) { p = None; }
                if let (true, Some(to)) = (ps5_live, ps5) {
                    for d in wire::to_ps5(&mut serials, &host::ToPs5::Panel(0, p)) { let _ = sock.send_to(&d, to); }
                }
                browser.sent = shown;
            }
            // what is shown, again every 2 s: a PS5 that missed a datagram (or just came) catches up
            if last_panels.elapsed() > Duration::from_secs(2) {
                last_panels = Instant::now();
                if let (true, Some(to)) = (ps5_live, ps5) {
                    for (k, p) in panels.iter().enumerate() {
                        let p = if k == 0 && browser.open { &browser.sent } else { p };
                        if p.is_some() && !cv.show(k, p.as_ref().map(|p| &p.look)) {
                            for d in wire::to_ps5(&mut serials, &host::ToPs5::Panel(k as u8, p.clone())) { let _ = sock.send_to(&d, to); }
                        }
                    }
                }
            }
            if let (true, Some(to)) = (ps5_live, ps5) { for d in cv.tick(host.xel_on(), Instant::now()) { let _ = sock.send_to(&d, to); } }
            // keys: while a box is open the PS5 keeps its controller from the game
            let cap = (host.capturing() || browser.open, host.ps5_typing());
            if let (true, Some(to)) = (ps5_live, ps5) {
                // M15b76: the game opens its keyboard when typing begins: a second text right after the first begins anew
                if host.take_retype() && cap.1 && capture_sent.1 { let _ = sock.send_to(&wire::capture(cap.0, false, ""), to); capture_sent = (cap.0, false); }
                if cap != capture_sent || (cap.0 && last_capture.elapsed() > Duration::from_secs(1)) {
                    capture_sent = cap;
                    last_capture = Instant::now();
                    let _ = sock.send_to(&wire::capture(cap.0, cap.1, &host.typing_title()), to);
                }
            }
            // M15b60: buttons the scripts keep from the game (input.block / input.hide_pad)
            let mask = host.input_mask();
            if let (true, Some(to), true) = (ps5_live, ps5, wire::mask_due(mask, mask_sent, last_mask.elapsed())) {
                (mask_sent, last_mask) = (mask, Instant::now());
                let _ = sock.send_to(&wire::input_mask(mask), to);
            }
            let c = host.chords();
            if let (true, Some(to), true) = (ps5_live, ps5, c != chords_sent || c != [0; 3] && last_chords.elapsed() >= wire::MASK_REFRESH) {
                (chords_sent, last_chords) = (c, Instant::now());
                let _ = sock.send_to(&wire::chords(c), to);
            }
            // M15b66: the wanted level's limit and a level to set
            let w = host.wanted_out(view.world_now().map(|w| w.effective_max_wanted_with(view.mod_bits)));
            if let (true, true, Some(to), true) = (client.joined(), ps5_live, ps5, w != wanted_sent || last_wanted.elapsed() >= Duration::from_secs(1)) {
                (wanted_sent, last_wanted) = (w, Instant::now());
                let _ = sock.send_to(&wire::wanted(w.0, w.1, w.2), to);
            }
            // M15b72: clothes for our own player
            if let (true, true, Some(to), Some((serial, model, items))) = (client.joined(), ps5_live, ps5, host.wear_out()) {
                if serial != wear_sent || last_wear.elapsed() >= Duration::from_secs(1) {
                    (wear_sent, last_wear) = (serial, Instant::now());
                    let _ = sock.send_to(&wire::wear(serial, model, &items), to);
                }
            }
            // XEL port: what this server needs of the PS5, before what uses it
            host.xel_step(Some(&client));
            if let (true, Some(to)) = (ps5_live, ps5) {
                if let Some(m) = host.features_out() { let _ = sock.send_to(&wire::features(m), to); }
            }
            // XEL port: map.marks, marker.*, seat.*, weapon.remove, health.*
            if let (true, true, Some(to)) = (client.joined(), ps5_live, ps5) {
                for d in host.effects_out() { let _ = sock.send_to(&d, to); }
            }
            // M15b75: a game function or two for scripts
            if let (true, Some(to)) = (ps5_live, ps5) {
                for d in host.natives_out() { let _ = sock.send_to(&d, to); }
            }
            // M15b71: screen.fade
            let dark = host.fade_out();
            if let (true, true, Some(to), true) = (client.joined(), ps5_live, ps5, dark != fade_sent || last_fade.elapsed() >= Duration::from_millis(500)) {
                (fade_sent, last_fade) = (dark, Instant::now());
                let _ = sock.send_to(&wire::fade(dark), to);
            }
            // M15b70: what scripts do with our car
            let c = host.car_out();
            if let (true, true, Some(to), true) = (client.joined(), ps5_live, ps5, c != car_sent || last_car.elapsed() >= Duration::from_secs(1)) {
                (car_sent, last_car) = (c, Instant::now());
                let _ = sock.send_to(&wire::car(c), to);
            }
            if let Some(p) = &page {
                if last_page.elapsed() > Duration::from_millis(200) {
                    last_page = Instant::now();
                    let pj = |p: &Option<host::Panel>| p.as_ref().map(|p| serde_json::json!({"columns": p.columns, "rows": p.rows.iter().map(|r| serde_json::json!({
                        "band": band_name(r.band),
                        "spans": r.spans.iter().map(|(c, t, tone)| serde_json::json!({"col": c, "text": t, "tone": match tone { host::Tone::Named(n) => serde_json::json!({"n": n}), host::Tone::Rgb(r, g, b) => serde_json::json!({"rgb": [r, g, b]}) }})).collect::<Vec<_>>()})).collect::<Vec<_>>()}));
                    let view = client.view();
                    let status = format!("{} | server {} | {} | PS5 {} | scripts: {}", if client.joined() { format!("on as #{}", view.id.unwrap_or(0)) } else { view.status.clone() },
                        server, format!("{} players", view.players.len() + 1), if ps5_live { "linked" } else { "not linked" }, host.running().join(", "));
                    let st = serde_json::json!({
                        "status": status,
                        "panels": [pj(&panels[0]), pj(&panels[1])],
                        "notices": notices.iter().rev().take(10).collect::<Vec<_>>(),
                        "log": host.lines.iter().rev().take(40).collect::<Vec<_>>(),
                        "servers": servers.iter().map(|s| serde_json::json!({"name": s.listing.name, "description": s.listing.description, "players": s.listing.players.len(), "max": s.listing.max_players, "join": s.join, "fingerprint": s.listing.fingerprint})).collect::<Vec<_>>(),
                        "servers_note": servers_note,
                    });
                    if let Ok(mut pg) = p.lock() { pg.state = st.to_string(); }
                }
            }
        }

        car_place.rest(&client, |id| own_vehicles.contains(&id));
        stage(9);
        if last_report.elapsed() > Duration::from_secs(10) {
            last_report = Instant::now();
            let peers: Vec<String> = view.players.values().map(|p| {
                let st = view.states.get(&p.id).map(|(s, at)| format!("{:.0},{:.0},{:.0} {}ms ago", s.pos[0], s.pos[1], s.pos[2], at.elapsed().as_millis())).unwrap_or_else(|| "no state".into());
                let rtt = view.ping_of(p.id).map(|d| format!(" rtt {:.0}ms", d.as_secs_f64() * 1000.0)).unwrap_or_default();
                format!("#{} {} [{st}{rtt}]", p.id, p.name)
            }).collect();
            log!("status: joined={} me=#{} server rtt {} | PS5 {} (states in {from_ps5}, out {to_ps5}, dropped {dropped}, hits in {hits_in} out {hits_out} (pnut swings {swings_out} punches {punches}), voice sent {} heard {} devices {:?}) | scripts: {} | players: {}",
                client.joined(), view.id.unwrap_or(0),
                view.server_rtt.map(|d| format!("{:.1}ms", d.as_secs_f64() * 1000.0)).unwrap_or("?".into()),
                if ps5_live { "linked" } else { "not linked" }, voice.sent, voice.heard, voice.devices(), host.running().join(","), if peers.is_empty() { "none".into() } else { peers.join("; ") });
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// aws-lc (pulled in by ureq's default rustls provider) asks for getentropy, which the PS5's FreeBSD 11 lacks;
/// ps5-std-rt provides getrandom, this is the same over it.
#[cfg(feature = "ps5")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn getentropy(buf: *mut libc::c_void, len: usize) -> libc::c_int {
    unsafe extern "C" { fn getrandom(buf: *mut libc::c_void, len: usize, flags: u32) -> isize; }
    if len > 256 { unsafe { *libc::__error() = libc::EIO }; return -1; }
    if unsafe { getrandom(buf, len, 0) } == len as isize { 0 } else { -1 }
}

/// XEL port: where the server's cars we made stand (objects.rs `parked_state`, GPL-3.0-or-later): 15 times a second while we
/// drive one, then its last place once a second, as PC clients do for a parked car of theirs.
#[derive(Default)]
struct CarPlace { seq: u32, start: Option<Instant>, cars: std::collections::BTreeMap<u32, (PlayerState, Instant)> }
impl CarPlace {
    fn state(&mut self, s: &PlayerState) -> PlayerState {
        self.seq = self.seq.wrapping_add(1);
        PlayerState { seq: self.seq, time: self.start.get_or_insert_with(Instant::now).elapsed().as_millis() as u32, pos: s.pos, heading: s.heading, pitch: s.pitch,
            roll: s.roll, speed: s.speed, velocity: s.velocity, vehicle: s.vehicle, doors: s.doors, flags: s.flags & flags::ENGINE, ..Default::default() }
    }
    fn drive(&mut self, client: &Client, s: &PlayerState) {
        if self.cars.get(&s.seat_parent).is_some_and(|c| c.1.elapsed() < Duration::from_millis(60)) { return; }
        let o = self.state(s);
        client.send_object_state(s.seat_parent, o.clone());
        self.cars.insert(s.seat_parent, (PlayerState { speed: 0.0, velocity: [0.0; 3], flags: 0, ..o }, Instant::now()));
    }
    /// Where the PS5 says one stands that nobody drives: without it the server takes a new car for one that never came (KiwiRP
    /// then makes it again and again). The report is PNUT's (Duo np_pnut.inc).
    fn stands(&mut self, client: &Client, id: u32, model: u64, p: &wire::CarPose) {
        if self.cars.get(&id).is_some_and(|c| c.0.vehicle == model && c.1.elapsed() < Duration::from_millis(400)) { return; }
        if !self.cars.contains_key(&id) { log!("our car {id} stands at {:.1},{:.1},{:.1}", p.pos[0], p.pos[1], p.pos[2]); }
        let o = self.state(&PlayerState { pos: p.pos, heading: p.heading, pitch: p.pitch, roll: p.roll, vehicle: model, ..Default::default() });
        client.send_object_state(id, o.clone());
        self.cars.insert(id, (o, Instant::now()));
    }
    fn rest(&mut self, client: &Client, ours: impl Fn(u32) -> bool) {
        self.cars.retain(|id, _| ours(*id));
        let due: Vec<(u32, PlayerState)> = self.cars.iter().filter(|c| c.1.1.elapsed() >= Duration::from_secs(1)).map(|(id, c)| (*id, c.0.clone())).collect();
        for (id, s) in due {
            let o = self.state(&s);
            client.send_object_state(id, o.clone());
            self.cars.insert(id, (o, Instant::now()));
        }
    }
}

/// M15c: the server browser on the TV, FasterMP's way (its menu action, R1 + Up): the public list as a
/// panel on the left box, picked with the controller. Up/Down choose, L1/R1 page, Cross joins,
/// Square fetches the list again, Circle or R1 + Up closes.
#[derive(Default)]
struct Browser {
    open: bool,
    sel: usize,
    fetched: Option<Instant>,
    sent: Option<host::Panel>,
}

const BROWSER_ROWS: usize = 7;

impl Browser {
    /// The controller's presses this tick; what the player asked for (a join, or the list again).
    fn pad(&mut self, edges: u32, held: u32, typing: bool, servers: &[larp_net::list::Listed], here: &str) -> Option<companion::Input> {
        use host::pad::*;
        let menu = host::action("menu").map_or(0, |a| a.1);
        if host::pad_action(edges, held, 0, menu) && (self.open || !typing) {
            self.open = !self.open;
            if self.open { self.sel = servers.iter().position(|s| s.join == here).unwrap_or(0); }
            return None;
        }
        if !self.open { return None; }
        let n = servers.len();
        let plain = held & (L1 | R1) == 0;
        if edges & CIRCLE != 0 { self.open = false; return None; }
        if n > 0 {
            if plain && edges & DOWN != 0 { self.sel = (self.sel + 1) % n; }
            if plain && edges & UP != 0 { self.sel = (self.sel + n - 1) % n; }
            if edges & R1 != 0 { self.sel = (self.sel + BROWSER_ROWS).min(n - 1); }
            if edges & L1 != 0 { self.sel = self.sel.saturating_sub(BROWSER_ROWS); }
            self.sel = self.sel.min(n - 1);
            if edges & CROSS != 0 {
                let s = &servers[self.sel];
                self.open = false;
                if s.join != here {
                    return Some(companion::Input::Join(s.join.clone(), Some(s.listing.fingerprint.clone()).filter(|f| !f.is_empty())));
                }
                return None;
            }
        }
        if edges & SQUARE != 0 { return Some(companion::Input::Browse); }
        None
    }

    fn panel(&self, servers: &[larp_net::list::Listed], note: &str, here: &str) -> host::Panel {
        use host::{Row, Tone::Named};
        let cut = |t: &str, n: usize| pages::cut(t.trim(), n);
        let mut rows = vec![Row { band: 1, spans: vec![(0, format!("Servers ({})", servers.len()), Named(1)), (28, "R1+Up / Circle".into(), Named(2))] }];
        if !note.is_empty() { rows.push(Row { band: 0, spans: vec![(0, cut(note, 44), Named(2))] }); }
        let top = self.sel.saturating_sub(BROWSER_ROWS - 1).min(servers.len().saturating_sub(BROWSER_ROWS));
        for (i, s) in servers.iter().enumerate().skip(top).take(BROWSER_ROWS) {
            let mut spans = vec![(0, cut(&s.listing.name, 31), Named(0)), (32, format!("{}/{}", s.listing.players.len(), s.listing.max_players), Named(3))];
            if s.join == here { spans.push((40, "here".into(), Named(4))); }
            rows.push(Row { band: if i == self.sel { 2 } else { 0 }, spans });
        }
        if let Some(s) = servers.get(self.sel) {
            rows.push(Row { band: 3, spans: vec![] });
            if !s.listing.description.trim().is_empty() { rows.push(Row { band: 0, spans: vec![(0, cut(&s.listing.description, 44), Named(2))] }); }
        }
        rows.push(Row { band: 0, spans: vec![(0, "Cross join  Square refresh  L1/R1 page".into(), Named(2))] });
        host::Panel { columns: 46, rows, look: vec![] }
    }
}

#[cfg(test)]
mod tests {
    use super::pad_presses;
    #[test]
    fn a_button_held_through_a_quiet_spell_is_no_new_press() {
        let mut wire = 0; // start or a new session: the first PAD's buttons are presses
        assert_eq!(pad_presses(&mut wire, 0x800), 0x800);
        assert_eq!(pad_presses(&mut wire, 0), 0);
        assert_eq!(pad_presses(&mut wire, 0x800), 0x800);
        // PAD goes quiet with the button down (the held state expires elsewhere), then comes back still down
        assert_eq!(pad_presses(&mut wire, 0x800), 0);
        assert_eq!(pad_presses(&mut wire, 0x880), 0x080);
    }

    #[test]
    fn the_name_always_says_ps5() {
        use super::ps5_name as n;
        assert_eq!(n("PS5"), "PS5 [PS5]");
        assert_eq!(n("  Sam  "), "Sam [PS5]");
        assert_eq!(n("Sam [PS5]"), "Sam [PS5]");
        assert_eq!(n("Sam [ps5] (PS5)"), "Sam [PS5]");
        assert_eq!(n(""), "Player [PS5]");
        assert_eq!(n("[PS5]"), "Player [PS5]");
        let long = n(&"é".repeat(40));
        assert_eq!(long.chars().count(), 32);
        assert!(long.ends_with(" [PS5]"));
        // what the server keeps (trim, no control characters, 32) still ends in the tag
        let kept: String = long.trim().chars().filter(|c| !c.is_control()).take(32).collect();
        assert_eq!(kept, long);
        assert_eq!(n("abcdefghijklmnopqrstuvwxy       z"), "abcdefghijklmnopqrstuvwxy [PS5]");
    }

    #[test]
    fn a_name_is_cut_on_a_character() {
        let mut b = Vec::new();
        super::put_name(&mut b, "ééé", 3);
        assert_eq!(b, [2, 0xc3, 0xa9]);
        b.clear();
        super::put_name(&mut b, "PS5", 16);
        assert_eq!(b, [3, b'P', b'S', b'5']);
    }
}
