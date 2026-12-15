//! The first-launch welcome and server browser: a panel listing servers, with their
//! names in large text. It opens by itself once the world is up and the game
//! is in no server, and **F8** (pad: RB + d-pad up) opens or closes it.
//! It is drawn with egui into the game's frames (`ui`) where those can be
//! hooked, and otherwise as the page or the panel of text it was before.
//! **Up/Down** choose, **Enter** (A) joins, **M** (Y) switches mode when asked, **R** (X) reads the list again,
//! **Esc** (B) closes it. While it is open the game gets no keys.
//! `no-browser.txt` in the mod's data folder keeps it from opening by itself.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use larp_mod_api::{Band, Mod, Panel, Surface, Tone, vk};
use larp_net::list::Listed;

use crate::{browse, console, keys, net, story, world};

const COLUMNS: u16 = 52;
/// Servers on a page.
const PAGE: usize = 5;
/// Characters of a name in large text (twice the width).
const NAME: usize = 26;
const REFRESH: Duration = Duration::from_secs(15);
/// How long a join may take before it is given up.
const JOIN_WAIT: Duration = Duration::from_secs(15);
const SETUP_TAG: &str = "first-join-v1";
const NAME_HINT: &str = "3-16: letters, digits, spaces, _ or -.";
const NAME_INVALID: &str = "Start/end with a letter or digit; no double spaces.";
const RULES: [&str; 3] = [
    "Treat other players with respect.",
    "No harassment or deliberate disruption.",
    "No cheats or exploits.",
];

pub fn basic_rules() -> String {
    format!(
        "SixM basic rules; also follow your server's rules.\n{}",
        RULES.join("\n")
    )
}

fn named_join(server: &Listed) -> bool {
    server.listing.tags.iter().any(|tag| tag == SETUP_TAG)
}

fn fluxer_required(server: &Listed) -> bool {
    server.listing.tags.iter().any(|t| t == "fluxer-required")
}

/// A join asked for where F8 says that the server and its players see the
/// Fluxer name and profile: its "Join with Fluxer" buttons, and Enter once the
/// notice was on screen. A server that requires Fluxer gets the account,
/// signing in first when signed out. Every other join (the console, rejoining
/// the last server, going on after a mode switch) never sends it.
fn join_asked(m: &Mod, server: &Listed, signed_in: bool) {
    if !fluxer_required(server) {
        choose(m, server);
    } else if signed_in {
        choose_listed(m, server, true);
    } else {
        crate::fluxer::sign_in(m, Some((server.key.clone(), server.listing.fingerprint.clone())));
    }
}

/// The server the game is in, or is joining ([`net::destination`]), as the
/// browsers mark it.
fn connected(at: &Option<(String, Option<String>)>) -> Option<crate::ui::list::Connected<'_>> {
    at.as_ref()
        .map(|(address, pin)| crate::ui::list::Connected {
            address,
            pin: pin.as_deref(),
        })
}

fn is_current(at: &Option<(String, Option<String>)>, server: &Listed) -> bool {
    connected(at).is_some_and(|c| c.is(&server.listing.fingerprint, &server.join))
}

/// Leaves the server from the browser, as the console's `disconnect` does.
fn leave(m: &Mod) {
    // A join under way ends here, not later as one that got no answer.
    let cancelled = with(|s| s.joining.is_some());
    with(State::forget_join);
    if net::disconnect_and_clear(m) {
        let note = if cancelled {
            "Join cancelled. Pick a server to join."
        } else {
            "Disconnected. Pick a server to join."
        };
        with(|s| s.note = Some((note.into(), Tone::Good)));
    }
}

pub(crate) fn unset_name(name: &str) -> bool {
    let name = name.trim();
    name.is_empty()
        || ["player", "unnamed"]
            .iter()
            .any(|n| name.eq_ignore_ascii_case(n))
}

fn valid_name(name: &str) -> bool {
    let s = name.as_bytes();
    (3..=16).contains(&s.len())
        && s.first().is_some_and(u8::is_ascii_alphanumeric)
        && s.last().is_some_and(u8::is_ascii_alphanumeric)
        && s.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b' ' | b'_' | b'-'))
        && !s.windows(2).any(|w| w == b"  ")
        && !unset_name(name)
        && larp_net::names::softened(name).is_some()
}

/// What to tell the player of a name that cannot be used.
fn name_note(name: &str) -> &'static str {
    if larp_net::names::softened(name).is_none() {
        "That name is not allowed. Choose another."
    } else {
        "Enter a valid name (not Player or Unnamed)."
    }
}

fn name_refusal(reason: &str) -> Option<&'static str> {
    if reason.starts_with("Character name taken:") {
        Some("Name already taken. Try a different name.")
    } else if reason.starts_with("Character name required:") {
        Some("Choose a valid, non-default character name.")
    } else {
        None
    }
}

#[derive(Clone)]
struct Join {
    server: Listed,
    since: Instant,
}

struct Setup {
    /// A specific server after a refusal, or none for startup setup.
    server: Option<Listed>,
    input: String,
    cursor: usize,
    note: Option<&'static str>,
}

const PINK: Tone = Tone::Rgb(255, 105, 180);
const STORY: Tone = Tone::Rgb(190, 140, 255);

#[derive(Default)]
struct State {
    open: bool,
    rebinds: bool,
    settings_controls: bool,
    classic: bool,
    directory_ready: bool,
    prewarm_checked: bool,
    prewarmed: bool,
    directory_opened: Option<Instant>,
    directory_retry: Option<Instant>,
    /// The browser is drawn with egui this tick.
    egui: bool,
    /// The settings' last change: what to tell the player, and whether it was made.
    settings_note: Option<(String, bool)>,
    /// It has opened by itself, or must not (a server was joined first).
    offered: bool,
    /// The chosen server's key, so a new read keeps the choice.
    chosen: Option<String>,
    at: usize,
    read: Option<Instant>,
    joining: Option<Join>,
    setup: Option<Setup>,
    refusal: Option<String>,
    /// The connection dropped while joining (net's Disconnected): why.
    join_error: Option<String>,
    /// A line about the last thing done.
    note: Option<(String, Tone)>,
    /// A mode switch asked for once: the server's key.
    confirm: Option<String>,
    shown: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    f(STATE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(State::default))
}

pub fn is_open() -> bool {
    with(|s| s.open)
}

/// Whether the open menu is drawn with egui (`ui`), not as the page or panel.
pub fn drawn_with_egui() -> bool {
    with(|s| s.open && s.egui)
}

pub fn wants_text() -> bool {
    with(|s| s.open && (s.setup.is_some() || s.egui))
}

pub fn typed(text: &str) {
    if with(|s| s.open && s.egui) {
        return crate::ui::typed(text);
    }
    with(|s| {
        if s.open
            && let Some(setup) = s.setup.as_mut()
        {
            setup.type_in(text);
        }
    });
}

impl Setup {
    fn type_in(&mut self, text: &str) {
        for ch in text.chars() {
            match ch {
                '\u{8}' if self.cursor > 0 => {
                    self.cursor -= 1;
                    self.input.remove(self.cursor);
                }
                ch if (ch.is_ascii_alphanumeric() || matches!(ch, ' ' | '_' | '-'))
                    && self.input.len() < 16 =>
                {
                    self.input.insert(self.cursor, ch);
                    self.cursor += 1;
                }
                _ => continue,
            }
            self.note = None;
        }
    }
}

impl State {
    fn forget_join(&mut self) {
        if self.joining.take().is_some() {
            self.note = None;
        }
        self.refusal = None;
        self.join_error = None;
        self.confirm = None;
    }

    fn clear_for_name_setup(&mut self) {
        self.joining = None;
        self.refusal = None;
        self.setup = Some(Setup {
            server: None,
            input: String::new(),
            cursor: 0,
            note: None,
        });
    }

    fn take_refusal(&mut self) -> Option<(Listed, String)> {
        let reason = self.refusal.take()?;
        Some((self.joining.take()?.server, reason))
    }

    fn take_join_error(&mut self) -> Option<(Listed, String)> {
        let reason = self.join_error.take()?;
        Some((self.joining.take()?.server, reason))
    }

    fn join_result(&mut self, connected: bool, now: Instant) -> Option<(Join, bool)> {
        let at = self.joining.as_ref()?.since;
        if connected || now.saturating_duration_since(at) >= JOIN_WAIT {
            self.joining.take().map(|join| (join, connected))
        } else {
            None
        }
    }
}

/// A mode switch left the server: a join still being let in is dropped, so
/// the browser never goes on saying it is joining.
pub fn forget_join() {
    with(State::forget_join);
}

// Called on the network tick: never acquire the net mutex from here.
pub fn refused(reason: &str) {
    with(|s| {
        if s.joining.is_some() {
            s.refusal = Some(reason.to_owned());
        }
    });
}

/// The connection dropped while joining: the join ends at once, with why,
/// rather than after JOIN_WAIT. Called on the network tick, like [`refused`].
pub fn join_dropped(reason: &str) {
    with(|s| {
        if s.joining.is_some() {
            s.join_error = Some(reason.to_owned());
        }
    });
}

/// What a player sees when a join didn't get through: the real reason, on
/// the server list. A network failure is not a name problem, so it never
/// sends a player with a saved name back to the name screen (2026-12-12: a
/// player whose network didn't reach the server was sent there every time,
/// with "Try again", and took it for a name problem).
fn join_failed(m: &Mod, server: &Listed, why: &str) {
    let (_, name) = mode(&server.listing.name);
    m.log(&format!("menu: join failed: {why}"));
    let line = format!("Couldn't join {}: {}", cut(name, 24), cut(why, 60));
    if named_join(server) && !valid_name(&net::name(m)) {
        set_setup(m, Some(server), Some("Could not reach the server. Try again."));
    } else {
        with(|s| s.setup = None);
    }
    with(|s| s.note = Some((line, Tone::RED)));
}

/// Why a join got no answer: the likely causes, for the player.
const NO_ANSWER: &str = "no answer in 15 s. Your network or firewall may block UDP, or the server is down.";

pub fn join_from_console(m: &Mod, server: &Listed) -> Option<String> {
    if !named_join(server) {
        return None;
    }
    if !is_open() {
        set_open(m, true);
    }
    with(|s| s.chosen = Some(server.key.clone()));
    choose(m, server);
    Some(format!(
        "{}: close the console to continue in the server browser.",
        server.listing.name
    ))
}

/// `menu [open|close|enter|switch]` (`enter`: as Enter in the browser;
/// `switch`: as the key that confirms a change of mode).
pub fn command(m: &Mod, arg: Option<&str>) -> String {
    let open = match arg {
        Some("enter") => {
            let servers = sorted(browse::now().0, story::active(m));
            return match servers.get(with(|s| s.at)) {
                Some(server) => {
                    choose(m, server);
                    let note = with(|s| s.note.as_ref().map(|n| n.0.clone()));
                    format!(
                        "chose {}: {}",
                        server.listing.name,
                        note.unwrap_or_else(|| "joining".into())
                    )
                }
                None => "no server to choose".into(),
            };
        }
        Some("switch") => {
            let confirm = with(|s| s.confirm.clone());
            return match browse::now().0.into_iter().find(|v| Some(&v.key) == confirm.as_ref()) {
                Some(server) => {
                    switch(m, &server);
                    with(|s| s.note.as_ref().map(|n| n.0.clone())).unwrap_or_else(|| "switching".into())
                }
                None => "no switch to confirm (menu enter first)".into(),
            };
        }
        Some("classic") => {
            set_open_for_name(m, true);
            classic(m);
            return "classic server browser open".into();
        }
        Some("open") => true,
        Some("close") => false,
        _ => !is_open(),
    };
    set_open_for_name(m, open);
    format!("server browser {}", if open { "open" } else { "closed" })
}

/// Explicit name resets work even after the startup menu has been offered.
pub(crate) fn open_character_setup(m: &Mod) {
    set_open(m, true);
    with(State::clear_for_name_setup);
}

/// Manual reopening must also show setup for a saved default name.
fn set_open_for_name(m: &Mod, open: bool) {
    if open && unset_name(&net::name(m)) {
        open_character_setup(m);
    } else {
        set_open(m, open);
    }
}

/// The console's key was pressed with the browser open: the browser closes,
/// unless a join is under way or the name it asks for is still needed
/// (then it waits behind the console).
pub fn give_way_to_console(m: &Mod) {
    let (joining, asking) = with(|s| (s.joining.is_some(), s.setup.is_some()));
    let keep = joining || asking && unset_name(&net::name(m));
    if is_open() && !keep {
        set_open(m, false);
    }
}

/// Whether the settings page has the keyboard: a key pressed there is being
/// chosen, and does nothing else.
pub fn choosing_keys() -> bool {
    with(|s| s.open && s.rebinds) && (crate::directory::ready() || crate::ui::choosing_key())
}

pub fn open_rebinds(m:&Mod, controls:bool) {
    set_open(m,true);
    with(|s| {s.rebinds=true;s.settings_controls=controls;s.setup=None;s.classic=false;});
}

fn set_open(m: &Mod, open: bool) {
    with(|s| {
        if open && !s.open {
            s.classic = false;
            s.directory_opened = Some(Instant::now());
            s.directory_retry = None;
        }
        s.open = open;
        if !open {
            s.directory_ready = false;
            s.rebinds = false;
            s.egui = false;
            s.settings_note = None;
        }
        s.offered = true;
        s.confirm = None;
        if !open {
            s.setup = None;
        }
        if open {
            s.read = None;
            s.note = None;
        }
    });
    if !open {
        crate::directory::close();
        crate::ui::stop_choosing();
        crate::ui::hide();
        hide(m);
    }
}

pub fn hide(m: &Mod) {
    if with(|s| std::mem::replace(&mut s.shown, false)) {
        m.hide_panel(Surface::Menu);
    }
}

/// The mode a split server's entry is for (`true`: story), and its name
/// without that.
fn mode(name: &str) -> (Option<bool>, &str) {
    if let Some(n) = name.strip_suffix(" (story mode)") {
        (Some(true), n)
    } else if let Some(n) = name.strip_suffix(" (free roam)") {
        (Some(false), n)
    } else {
        (None, name)
    }
}

/// Servers that can be joined first, those for the mode we are in before
/// the others (so the one highlighted at first is not a switch), then the
/// fullest.
fn sorted(mut servers: Vec<Listed>, story: bool) -> Vec<Listed> {
    servers.sort_by(|a, b| {
        let old = |s: &Listed| s.listing.version != larp_net::proto::VERSION;
        let other = |s: &Listed| mode(&s.listing.name).0.is_some_and(|wants| wants != story);
        old(a)
            .cmp(&old(b))
            .then(other(a).cmp(&other(b)))
            .then(b.listing.occupancy().cmp(&a.listing.occupancy()))
            .then(a.listing.name.cmp(&b.listing.name))
    });
    servers
}

fn cut(text: &str, most: usize) -> String {
    let ascii: String = text
        .chars()
        .map(|c| {
            if c.is_ascii() && !c.is_ascii_control() {
                c
            } else {
                '?'
            }
        })
        .collect();
    if ascii.len() <= most {
        ascii
    } else {
        format!("{}..", &ascii[..most - 2])
    }
}

const DIRECTORY_LIMIT: usize = 240;

fn directory_id(s: &Listed) -> String {
    let bytes = serde_json::to_vec(&(&s.key, &s.join, &s.listing.fingerprint, s.listing.version))
        .unwrap_or_default();
    larp_net::update::sha256_hex(&bytes)[..24].to_owned()
}
fn directory_text(s: &str, limit: usize) -> String {
    // Bound the JSON-encoded size, not just the Unicode scalar count.
    let mut used = 0;
    s.chars()
        .filter(|c| !c.is_control())
        .take_while(|c| {
            used += c.len_utf8() + usize::from(matches!(c, '\\' | '"'));
            used <= limit
        })
        .collect()
}
fn directory_model(m: &Mod, servers: &[Listed], reading: bool, error: bool) -> serde_json::Value {
    use serde_json::json;
    let at = net::destination();
    let found: Vec<_> = servers.iter().take(DIRECTORY_LIMIT).map(|s| {
        let (mode, name) = mode(&s.listing.name);
        json!({
            "id": directory_id(s),
            "name": directory_text(name, 68),
            "description": directory_text(&s.listing.description, 150),
            "tags": s.listing.tags.iter().take(4).map(|v| directory_text(v, 19)).collect::<Vec<_>>(),
            "mode": match mode { Some(true) => "story", Some(false) => "free", _ => "other" },
            "players": s.listing.occupancy(), "capacity": s.listing.max_players,
            "compatible": s.listing.version == larp_net::proto::VERSION,
            "connected": is_current(&at, s),
        })
    }).collect();
    let (setup, note, joining, confirmed) = with(|s| {
        (
        s.setup.as_ref().map(|p| json!({
            "name": p.input, "note": p.note,
            "target": p.server.as_ref().map(|server| directory_text(mode(&server.listing.name).1, 68))
        })),
        s.note.as_ref().map(|(v,_)| v.clone()), s.joining.is_some(), s.confirm.clone(),
    )
    });
    let confirm = confirmed.as_ref().and_then(|key| {
        servers
            .iter()
            .take(DIRECTORY_LIMIT)
            .find(|s| &s.key == key)
            .map(directory_id)
    });
    // The page has a button for it; the note names the classic list's keys.
    let note = if confirm.is_some() { None } else { note };
    json!({"type":"sixm-directory", "mode":if story::active(m) {"story"} else {"free"},
         "switches":{"story":story::must_switch(m, true),"free":story::must_switch(m, false)},
         "servers":found, "reading":reading, "error":error, "note":note,
         "setup":setup, "joining":joining, "confirm":confirm, "total":servers.len(),
         "closeKey":keys::name(m, keys::Action::Menu), "talkKey":keys::talk_name(m)})
}
fn submit_name(m: &Mod, input: &str) {
    let input = input.trim();
    let Some(server) = with(|s| s.setup.as_ref().map(|e| e.server.clone())) else {
        return;
    };
    let note = if !valid_name(input) {
        Some(name_note(input))
    } else if let Err(e) = net::set_name(m, input) {
        m.log(&format!("menu: could not save character name: {e}"));
        Some("Could not save that name on this PC.")
    } else {
        if let Some(server) = server {
            begin_join(m, &server);
        } else {
            with(|s| {
                s.setup = None;
                s.note = Some(("Name saved. Pick Online or Story Mode.".into(), Tone::Good));
            });
        }
        return;
    };
    with(|s| {
        if let Some(setup) = s.setup.as_mut() {
            setup.note = note;
        }
    });
}
/// Saves `name` as the player's name from outside the name box (F8's "Use
/// as name"), and says so.
fn use_name(m: &Mod, name: &str) {
    let note = match net::set_name(m, name) {
        Ok(_) => (format!("Your name is now {name}, from your next join."), Tone::Good),
        Err(e) => {
            m.log(&format!("menu: could not save character name: {e}"));
            ("Could not save that name on this PC.".to_owned(), Tone::RED)
        }
    };
    with(|s| s.note = Some(note));
}
fn back(m: &Mod) {
    let close = with(|s| s.setup.take().is_none_or(|p| p.server.is_none()));
    if close {
        set_open(m, false);
    }
}
fn classic(m: &Mod) {
    crate::directory::hide();
    with(|s| s.classic = true);
    hide(m);
}
fn browser_calls(m: &Mod, servers: &[Listed]) {
    use serde_json::json;
    for (route, token, data) in crate::directory::calls() {
        if !is_open() || !crate::directory::ready() {
            break;
        }
        let server = || {
            data["id"]
                .as_str()
                .filter(|id| id.len() == 24)
                .and_then(|id| {
                    servers
                        .iter()
                        .take(DIRECTORY_LIMIT)
                        .find(|s| directory_id(s) == id)
                })
        };
        if with(|s|s.rebinds) {
            let result=match route.as_str() {
                "voice-save"=>crate::voice::save_settings(m,&data).map(|()|json!({"ok":true})),
                "binding-set"=>crate::keys::set_one(m,&data),
                "bindings-save"=>crate::keys::save_model(m,&data).map(|()|json!({"ok":true})),
                "close"|"back"=>Ok(json!({"ok":true})),
                _=>Err("Not available in SixM controls.".into()),
            };
            crate::nui::reply(crate::directory::OWNER,token,result);
            if matches!(route.as_str(),"close"|"back"){set_open(m,false);}
            continue;
        }
        let result = match route.as_str() {
            "close" => {
                set_open(m, false);
                Ok(())
            }
            "settings" if !wants_text() => {
                open_rebinds(m,false);
                Ok(())
            }
            "classic" => {
                classic(m);
                Ok(())
            }
            "back" => {
                back(m);
                Ok(())
            }
            "refresh" => {
                browse::refresh(m);
                with(|s| s.read = Some(Instant::now()));
                Ok(())
            }
            "name" if wants_text() => {
                if let Some(name) = data["name"].as_str().filter(|s| s.len() <= 32) {
                    submit_name(m, name);
                    Ok(())
                } else {
                    Err("Enter a valid character name.")
                }
            }
            "join" if !wants_text() => {
                if let Some(s) = server() {
                    with(|st| st.chosen = Some(s.key.clone()));
                    choose(m, s);
                    Ok(())
                } else {
                    Err("That server is no longer listed. Try refreshing.")
                }
            }
            "disconnect" if !wants_text() => {
                leave(m);
                Ok(())
            }
            "switch" if !wants_text() => {
                if let Some(s) = server().filter(|s| with(|st| st.confirm.as_ref() == Some(&s.key)))
                {
                    switch(m, s);
                    Ok(())
                } else {
                    Err("Select Join first to review the mode switch.")
                }
            }
            _ => Err("This action is not available right now."),
        };
        crate::nui::reply(
            crate::directory::OWNER,
            token,
            result.map(|_| json!({"ok":true})).map_err(str::to_owned),
        );
    }
}
impl State {
    fn retry_directory(&mut self, now: Instant) -> bool {
        if self.directory_ready
            || self.directory_retry.is_some()
            || self
                .directory_opened
                .is_none_or(|at| now.saturating_duration_since(at) > Duration::from_secs(4))
        {
            return false;
        }
        self.directory_retry = Some(now);
        true
    }
}

fn opening_directory(m: &Mod) {
    if keys::pressed(m,keys::Action::Back) || m.key_pressed(vk::ESCAPE) {
        return set_open(m, false);
    }
    if with(|s| {
        s.directory_opened
            .is_some_and(|at| at.elapsed() < Duration::from_millis(280))
    }) {
        return hide(m);
    }
    let mut panel = Panel::new(43);
    panel.row(Band::Title, [(1, "SIXM  /  ONLINE".into(), Tone::Heading)]);
    panel.text(
        if with(|s| s.setup.is_some()) {
            "Getting your first-join screen ready..."
        } else {
            "Opening the server browser..."
        },
        PINK,
    );
    panel.text("Esc / B  Close", Tone::Dim);
    if m.show_panel(Surface::Menu, &panel) {
        with(|s| s.shown = true);
    }
}

/// Follows a join under way, the browser open or not: it closes as the
/// join starts ([`begin_listed`]), and opens again with why if the join
/// doesn't get through. True once joined.
fn follow_join(m: &Mod) -> bool {
    let refused = with(State::take_refusal);
    if let Some((server, reason)) = refused {
        let shared = net::sharing_fluxer();
        net::disconnect_and_clear(m);
        reopen(m);
        if let Some(hint) = name_refusal(&reason) {
            set_setup(m, Some(&server), Some(hint));
        } else if reason.starts_with("Fluxer sign-in required") && !shared && crate::fluxer::view().account.is_some() {
            // Signed in, but joined some way that does not send the account
            // (an address typed in, the console).
            with(|s| s.note = Some(("This server requires Fluxer: join it from the F8 server list.".into(), Tone::Warn)));
        } else if reason.starts_with("Fluxer sign-in required") {
            with(|s| s.note = Some(("This server needs a Fluxer sign-in: sign in with Fluxer, then join again.".into(), Tone::Warn)));
        } else if reason.starts_with("Your Fluxer name") {
            // Says what to change on Fluxer: shown whole.
            with(|s| s.note = Some((reason.clone(), Tone::Warn)));
        } else {
            with(|s| s.note = Some((cut(&reason, 50), Tone::RED)));
        }
    }
    if let Some((server, why)) = with(State::take_join_error) {
        net::disconnect_and_clear(m);
        reopen(m);
        join_failed(m, &server, &why);
    }
    let connected = net::joined();
    if let Some((join, accepted)) = with(|s| s.join_result(connected, Instant::now())) {
        let (_, name) = mode(&join.server.listing.name);
        if accepted {
            crate::ui::notify(&m, 
                &format!(
                    "sixm: you are in {name}  ({}: servers)",
                    keys::name(m, keys::Action::Menu)
                ),
                5000,
            );
            let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let l = &join.server.listing;
            crate::ui::joined(m, crate::ui::store::Visit { key: join.server.key.clone(), name: l.name.clone(), join: join.server.join.clone(), fingerprint: l.fingerprint.clone(), at });
            if is_open() {
                set_open(m, false);
            }
            return true;
        }
        let _ = name;
        net::disconnect_and_clear(m);
        reopen(m);
        join_failed(m, &join.server, NO_ANSWER);
    }
    false
}

/// The browser back on screen for a join that didn't get through, before
/// what went wrong is put on it.
fn reopen(m: &Mod) {
    if !is_open() {
        set_open(m, true);
    }
}

pub fn tick(m: &Mod) {
    // Start the hidden helper while the game is loading, not on F8. It has
    // no focus or visible pane until a directory snapshot is ready to show.
    if m.seconds() >= 0.8 && !with(|s| std::mem::replace(&mut s.prewarm_checked, true)) {
        let dir = m.data_dir();
        crate::nui::configure_from(&dir);
        if !crate::ui::usable(m) && !dir.join("no-nui-browser.txt").exists() && !dir.join("no-nui-preload.txt").exists() {
            match crate::directory::prewarm() {
                Ok(()) => m.log("menu: starting hidden NUI preload"),
                Err(error) => m.log(&format!("menu: could not preload NUI: {error}")),
            };
        }
    }
    let connected = net::has_client();
    // Offered once: when the world is first seen and no server is joined.
    if !with(|s| s.offered) {
        if connected || m.data_dir().join("no-browser.txt").exists() {
            with(|s| s.offered = true);
        } else if m.seconds() > 5.0
            && world::screen_faded_in(m)
            && larp_mod_api::game::player_ped(m).is_some()
        {
            set_open_for_name(m, true);
        }
    }
    let chord = keys::pad_pressed(m,keys::Action::Menu);
    // The name asked for at first stays until one is saved.
    let naming = is_open() && with(|s| s.egui && s.setup.as_ref().is_some_and(|p| p.server.is_none())) && unset_name(&net::name(m));
    // Ctrl+Shift+F8 is the console's recovery key, not the browser's.
    let recovery = m.key_down(vk::CTRL) && m.key_down(vk::SHIFT);
    if keys::pressed(m,keys::Action::Menu) && !recovery && !naming && !choosing_keys()
        && (is_open() || !crate::resources::resource_typing()) {
        if console::is_open() {
            // The browser's key over the console switches to the browser.
            console::set_open(false);
            set_open_for_name(m, true);
        } else {
            set_open_for_name(m, !is_open());
        }
    }
    // A join may have started in the browser, which closed then, or in the
    // console.
    if follow_join(m) {
        return;
    }
    if !is_open() {
        if crate::directory::idle() && !with(|s| std::mem::replace(&mut s.prewarmed, true)) {
            m.log("menu: NUI preloaded while hidden");
        }
        return;
    }
    if console::is_open() {
        // The console draws over a browser kept open (a join or the name
        // asked for under way); hidden once, not each tick, or the two
        // would take the screen from each other.
        if with(|s| std::mem::replace(&mut s.egui, false)) {
            crate::ui::hide();
        }
        return hide(m);
    }

    if with(|s|s.rebinds) {
        if crate::ui::usable(m) {
            with(|s| s.egui = true);
            return settings_tick(m);
        }
        crate::ui::hide();
        with(|s| s.egui = false);
        browser_calls(m,&[]);
        if !is_open(){return;}
        let mut payload=keys::model(m);
        payload["controlsFirst"]=serde_json::Value::Bool(with(|s|s.settings_controls));
        match crate::directory::present(payload) {
            crate::directory::Visible::Active => hide(m),
            crate::directory::Visible::Waiting => opening_directory(m),
            crate::directory::Visible::Released => set_open(m,false),
            crate::directory::Visible::Failed(_) => {
                crate::ui::notify(&m, "SixM settings needs the browser. Use voice or bind in F9 as a fallback.",5000);
                set_open(m,false);
            }
        }
        return;
    }

    let (servers, reading, error) = browse::now();
    let servers = sorted(servers, story::active(m));
    if with(|s| s.read.is_none_or(|at| at.elapsed() >= REFRESH)) {
        browse::refresh(m);
        with(|s| s.read = Some(Instant::now()));
    }

    browser_calls(m, &servers);
    if !is_open() {
        return;
    }
    if crate::ui::usable(m) {
        if !with(|s| std::mem::replace(&mut s.egui, true)) {
            crate::directory::hide();
            hide(m);
        }
        return egui_tick(m, &servers, reading, error);
    }
    with(|s| s.egui = false);
    if !with(|s| s.classic) && !m.data_dir().join("no-nui-browser.txt").exists() {
        if with(|s| {
            s.directory_retry
                .is_some_and(|at| at.elapsed() < Duration::from_millis(350))
        }) {
            return opening_directory(m);
        }
        match crate::directory::present(directory_model(m, &servers, reading, error.is_some())) {
            crate::directory::Visible::Active => {
                if !with(|s| std::mem::replace(&mut s.directory_ready, true)) {
                    m.log("menu: NUI directory ready on the game window");
                }
                hide(m);

                return;
            }
            crate::directory::Visible::Released => {
                set_open(m, false);
                return;
            }
            crate::directory::Visible::Failed(err) => {
                let retry = with(|s| s.retry_directory(Instant::now()));
                if retry {
                    m.log(&format!("menu: retrying early NUI startup: {err}"));
                    crate::directory::hide();
                    return opening_directory(m);
                }
                m.log(&format!("menu: classic fallback: {err}"));
                classic(m);
            }
            crate::directory::Visible::Waiting => return opening_directory(m),
        }
    }
    if wants_text() {
        return setup_tick(m);
    }
    // The keys.
    with(|s| {
        if let Some(i) = s
            .chosen
            .as_ref()
            .and_then(|k| servers.iter().position(|v| &v.key == k))
        {
            s.at = i;
        }
        s.at = s.at.min(servers.len().saturating_sub(1));
        let step = if keys::pressed(m,keys::Action::Down) {
            1
        } else if keys::pressed(m,keys::Action::Up) && !chord {
            servers.len().saturating_sub(1)
        } else {
            0
        };
        if step != 0 && !servers.is_empty() {
            s.at = (s.at + step) % servers.len();
            s.confirm = None;
            s.note = None;
        }
        s.chosen = servers.get(s.at).map(|v| v.key.clone());
    });
    if keys::pressed(m,keys::Action::Back) || m.key_pressed(vk::ESCAPE) {
        return set_open(m, false);
    }
    if keys::pressed(m,keys::Action::Secondary) {
        browse::refresh(m);
        with(|s| s.read = Some(Instant::now()));
    }
    if (keys::pressed(m,keys::Action::Accept))
        && let Some(server) = servers.get(with(|s| s.at))
    {
        if is_current(&net::destination(), server) {
            leave(m);
        } else {
            choose(m, server);
        }
    }
    // Switching mode has a key of its own: pressing join twice (A is also
    // sprint, and the list opens by itself) changed it unasked.
    if (keys::pressed(m,keys::Action::Tertiary))
        && let Some(server) = servers.get(with(|s| s.at))
        && with(|s| s.confirm.as_ref() == Some(&server.key))
    {
        switch(m, server);
    }
    draw(m, &servers, reading, error);
}

fn choose(m: &Mod, server: &Listed) {
    choose_listed(m, server, false);
}

fn choose_listed(m: &Mod, server: &Listed, share: bool) {
    let l = &server.listing;
    let (wants, _) = mode(&l.name);
    if with(|s| s.joining.is_some()) {
        return;
    }
    if l.version != larp_net::proto::VERSION {
        return with(|s| {
            s.note = Some((
                "That server runs another version of sixm".into(),
                Tone::Warn,
            ))
        });
    }
    // A story entry needs a story game, and the other way round.
    if let Some(wants) = wants
        && story::must_switch(m, wants)
    {
        let to = if wants {
            "switch to story mode"
        } else {
            "go online"
        };
        return with(|s| {
            s.confirm = Some(server.key.clone());
            s.note = Some((format!("M (pad Y): {to} from your last save"), Tone::Warn));
        });
    }
    // Where the Fluxer name is used, the name typed here is not.
    if named_join(server) && !share && !valid_name(&net::name(m)) {
        set_setup(m, Some(server), None);
    } else {
        begin_listed(m, server, share);
    }
}

/// The key settings as egui draws them.
/// Everyone on the server joined, this player first and the others by name,
/// for the settings' Players list; none off a server. Each other player is
/// pinged every few seconds while the settings are open, for their ping.
fn server_players(m: &Mod) -> Option<Vec<crate::ui::settings::Player>> {
    use crate::ui::settings::Player;
    let me = net::name(m);
    let ms = |d: std::time::Duration| d.as_millis().min(9_999) as u32;
    net::with_client(|c| {
        if !c.joined() {
            return None;
        }
        let muted = crate::voice::mutes();
        // The client keeps the players' pings fresh itself.
        c.with_view(|v| {
            let mut list = vec![Player {
                id: v.id.unwrap_or(0),
                name: me,
                me: true,
                ping: v.server_rtt.map(ms),
                talking: false,
                muted: false,
                fluxer: None,
            }];
            let mut others: Vec<Player> = v
                .players
                .values()
                .map(|p| Player {
                    id: p.id,
                    name: p.name.clone(),
                    me: false,
                    ping: v.ping_of(p.id).map(ms),
                    talking: false,
                    muted: muted.contains(&p.id),
                    // Only ever a fluxer.com profile, whatever the server sent.
                    fluxer: p.fluxer.as_deref().and_then(larp_net::fluxer::profile_url),
                })
                .collect();
            others.sort_by_key(|p| (p.name.to_lowercase(), p.id));
            list.extend(others);
            Some(list)
        })
    })
    .flatten()
    .map(|mut list| {
        // Out of the view's lock: the voice takes its own.
        for p in &mut list {
            p.talking = crate::voice::talking((!p.me).then_some(p.id));
        }
        list
    })
}

fn settings_tick(m: &Mod) {
    use crate::ui::settings::{Action, General, View, Voice};
    let players = server_players(m);
    let rows = keys::settings(m);
    let name = net::name(m);
    let update_note = crate::update::said();
    let pads = keys::pad_choices();
    let note = with(|s| s.settings_note.clone());
    let tab_buttons = match (
        keys::pad_name(m, keys::Action::PageUp),
        keys::pad_name(m, keys::Action::PageDown),
    ) {
        (a, b) if a.is_empty() || b.is_empty() => format!("{a}{b}"),
        (a, b) => format!("{a} / {b}"),
    };
    let view = View {
        rows: &rows,
        pads: &pads,
        note: note.as_ref().map(|(text, ok)| (text.as_str(), *ok)),
        back: keys::pad_pressed(m, keys::Action::Back),
        tab: i32::from(keys::pad_pressed(m, keys::Action::PageDown))
            - i32::from(keys::pad_pressed(m, keys::Action::PageUp)),
        step: i32::from(keys::pad_pressed(m, keys::Action::Down))
            - i32::from(keys::pad_pressed(m, keys::Action::Up)),
        accept: keys::pad_pressed(m, keys::Action::Accept),
        accept_held: keys::pad_held(m, keys::Action::Accept)
            || m.key_down(vk::ENTER)
            || m.key_down(vk::SPACE),
        tab_buttons: &tab_buttons,
        keys_first: with(|s| s.settings_controls),
        voice: Voice {
            now: crate::voice::preferences(),
            defaults: crate::voice::Preferences::default(),
            running: crate::resources::voice_running(),
            microphone: crate::microphones::chosen(),
            microphones: crate::microphones::connected(),
        },
        general: General {
            name: if unset_name(&name) { "" } else { &name },
            discord: crate::discord::preferences(),
            autojoin: net::autojoin_on(m),
            updates: crate::update::enabled(m),
            build: crate::update::BUILD,
            update_note: &update_note,
            nameplates: crate::nameplates::shown(),
            nameplate_range: crate::nameplates::range(),
            story: story::active(m),
            switching: crate::modeswitch::busy(),
        },
        players: players.as_deref(),
        chat_ids: crate::chat_ids::shown(),
    };
    for action in crate::ui::settings(m, &view) {
        let said = match action {
            Action::Set { id, pad, value } => keys::set(m, id, pad, value).map_err(|e| e.to_string()),
            Action::Reset => keys::reset(m).map(|()| "Every key and button is back to its default.".to_owned()),
            Action::Voice(p) => crate::voice::set_preferences(m, p).map(|()| {
                if p.enabled { "Voice chat settings saved." } else { "Voice chat is off: you won't hear or be heard." }.to_owned()
            }),
            Action::Microphone(chosen) => crate::microphones::choose(m, chosen)
                .map(|()| "Microphone saved: it's used the next time you talk.".to_owned()),
            // What is said is what was saved, read back.
            Action::Autojoin(on) => net::keep_autojoin(m, on).map(|_| {
                if net::autojoin_on(m) {
                    "The last server is joined when the game starts."
                } else {
                    "No server is joined when the game starts."
                }
                .to_owned()
            }),
            Action::Discord(on) => crate::discord::save(m, on),
            Action::Updates(on) => crate::update::set_enabled(m, on),
            Action::CheckUpdates => Ok(crate::update::check_now(m)),
            Action::Nameplates(on) => crate::nameplates::set_shown(m, on),
            Action::NameplateRange(metres) => crate::nameplates::set_range(m, metres),
            Action::ChatIds(on) => crate::chat_ids::set_shown(m, on),
            // The mode chosen here is the one the game starts in, too.
            Action::Mode { story: wants } => {
                if let Err(e) = story::prefer(m, wants) {
                    Err(e)
                } else if !story::must_switch(m, wants) {
                    Ok(if wants {
                        "Already in story mode."
                    } else {
                        "Already online."
                    }
                    .to_owned())
                } else {
                    match crate::modeswitch::begin(m, wants, None) {
                        // The game loads the last save: the menu goes.
                        Ok(_) => {
                            crate::ui::stop_choosing();
                            with(|s| {
                                s.rebinds = false;
                                s.settings_note = None;
                            });
                            set_open(m, false);
                            return;
                        }
                        Err(e) => Err(e),
                    }
                }
            }
            Action::FluxerProfile(page) => crate::fluxer::open_browser(&page)
                .map(|()| "Opened their Fluxer profile in your browser.".to_owned())
                .map_err(|e| format!("Could not open the browser: {e}")),
            Action::Mute { id, mute } => {
                crate::voice::set_muted(id, mute);
                let who = players
                    .iter()
                    .flatten()
                    .find(|p| p.id == id)
                    .map_or_else(|| format!("Player #{id}"), |p| p.name.clone());
                Ok(format!(
                    "{who} {}.",
                    if mute {
                        "is muted"
                    } else {
                        "can be heard again"
                    }
                ))
            }
            Action::Rename => {
                crate::ui::stop_choosing();
                with(|s| {
                    s.rebinds = false;
                    s.settings_note = None;
                });
                set_setup(m, None, None);
                return;
            }
            Action::Back => {
                crate::ui::stop_choosing();
                with(|s| {
                    s.rebinds = false;
                    s.settings_note = None;
                });
                return;
            }
        };
        with(|s| {
            s.settings_note = Some(match said {
                Ok(note) => (note, true),
                Err(why) => (why, false),
            })
        });
    }
}

/// What a [`Tone`] looks like where egui draws the note.
pub(crate) fn rgb(tone: Tone) -> [u8; 3] {
    match tone {
        Tone::Text | Tone::Heading => [230, 230, 235],
        Tone::Dim => [150, 150, 160],
        Tone::Value => [140, 190, 255],
        Tone::Good => [120, 210, 140],
        Tone::Warn => [240, 190, 90],
        Tone::Accent => [255, 160, 60],
        Tone::Rgb(r, g, b) => [r, g, b],
    }
}

/// The browser as egui draws it: what is known goes in, what the player
/// asked for comes out and is done as the page's calls are.
fn egui_tick(m: &Mod, servers: &[Listed], reading: bool, error: Option<String>) {
    use crate::ui::browser::{Action, Naming, Pad, View};
    let name = net::name(m);
    let destination = net::destination();
    // No browsing under the default name: it is asked for first.
    if unset_name(&name) && with(|s| s.setup.is_none() && s.joining.is_none()) {
        set_setup(m, None, None);
    }
    let (note, confirm, joining, setup) = with(|s| {
        (
            s.note.clone(),
            s.confirm.clone(),
            s.joining.as_ref().map(|j| mode(&j.server.listing.name).1.to_owned()),
            s.setup.as_ref().map(|p| (p.server.as_ref().map(|v| mode(&v.listing.name).1.to_owned()), p.note)),
        )
    });
    let saved = if valid_name(&name) { name.clone() } else { String::new() };
    let rules = basic_rules();
    let fluxer = crate::fluxer::view();
    let (menu_key, console_key) = (keys::name(m, keys::Action::Menu), keys::name(m, keys::Action::Console));
    let chord = keys::pad_pressed(m, keys::Action::Menu);
    let pad = Pad {
        step: i32::from(keys::pad_pressed(m, keys::Action::Down)) - i32::from(keys::pad_pressed(m, keys::Action::Up) && !chord),
        accept: keys::pad_pressed(m, keys::Action::Accept),
        back: keys::pad_pressed(m, keys::Action::Back),
        refresh: keys::pad_pressed(m, keys::Action::Secondary),
        switch: keys::pad_pressed(m, keys::Action::Tertiary),
        tab: i32::from(keys::pad_pressed(m, keys::Action::PageDown)) - i32::from(keys::pad_pressed(m, keys::Action::PageUp)),
    };
    let tab_buttons = match (keys::pad_name(m, keys::Action::PageUp), keys::pad_name(m, keys::Action::PageDown)) {
        (a, b) if a.is_empty() || b.is_empty() => format!("{a}{b}"),
        (a, b) => format!("{a} / {b}"),
    };
    let view = View {
        servers,
        reading,
        error: error.as_deref(),
        note: note.as_ref().map(|(text, tone)| (text.as_str(), rgb(*tone))),
        confirm: confirm.as_deref(),
        joining: joining.as_deref(),
        naming: setup.as_ref().map(|(server, note)| Naming { server: server.as_deref(), note: *note, saved: &saved, required: unset_name(&name), hint: NAME_HINT, rules: &rules, valid: valid_name }),
        name: &name,
        version: larp_net::proto::VERSION,
        now: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()),
        menu_key: &menu_key,
        console_key: &console_key,
        tab_buttons: &tab_buttons,
        pad,
        fluxer: crate::ui::browser::Fluxer {
            account: fluxer.account.as_deref(),
            waiting: fluxer.waiting,
            finishing: fluxer.finishing,
            failed: fluxer.failed.as_deref(),
            name_fits: fluxer.username.as_deref().is_some_and(|u| valid_name(u) && u != name),
        },
        connected: connected(&destination),
    };
    let listed = |key: &str| servers.iter().find(|s| s.key == key);
    // Back from Fluxer, with a server waiting to be joined. A join that
    // starts closes the browser: not drawn again, or the notice that the
    // join is under way would go (review of #239).
    if let Some(server) = waiting_join(crate::fluxer::take_join(), servers) {
        with(|s| s.chosen = Some(server.key.clone()));
        choose_listed(m, server, true);
        if !is_open() {
            return;
        }
    }
    for action in crate::ui::browse(m, &view) {
        // An earlier action started a join, which closed the browser.
        if !is_open() {
            return;
        }
        match action {
            Action::Close => {
                if !unset_name(&net::name(m)) {
                    return set_open(m, false);
                }
            }
            Action::Refresh => {
                browse::refresh(m);
                with(|s| s.read = Some(Instant::now()));
            }
            Action::Join(key) => {
                if let Some(server) = listed(&key) {
                    with(|s| s.chosen = Some(key.clone()));
                    choose(m, server);
                }
            }
            Action::Disconnect => leave(m),
            Action::Switch(key) => {
                if let Some(server) = listed(&key).filter(|s| with(|st| st.confirm.as_ref() == Some(&s.key))) {
                    return switch(m, server);
                }
            }
            Action::Direct { name, address, fingerprint } => {
                if with(|s| s.joining.is_none()) {
                    let listing = larp_net::list::Listing { name, fingerprint: fingerprint.unwrap_or_default(), version: larp_net::proto::VERSION, ..Default::default() };
                    begin_join(m, &Listed { listing, key: String::new(), join: address, seen: 0 });
                }
            }
            Action::Name(name) => submit_name(m, &name),
            Action::Back => with(|s| s.setup = None),
            Action::Rename => set_setup(m, None, None),
            Action::Settings => return open_rebinds(m, false),
            Action::FluxerSignIn => crate::fluxer::sign_in(m, None),
            Action::FluxerJoin(key) => {
                if let Some(server) = listed(&key) {
                    join_asked(m, server, fluxer.account.is_some());
                }
            }
            Action::FluxerCancel => crate::fluxer::cancel(),
            Action::FluxerSignOut => {
                // A server that requires Fluxer took this player for their
                // account: signed out, they leave it.
                if net::sharing_fluxer() && net::disconnect_and_clear(m) {
                    with(|s| s.note = Some(("Signed out of Fluxer, so you left the server: it requires Fluxer.".into(), Tone::Warn)));
                }
                crate::fluxer::sign_out(m);
            }
            Action::FluxerName => {
                if let Some(username) = fluxer.username.as_deref().filter(|u| valid_name(u)) {
                    if with(|s| s.setup.is_some()) {
                        // The name box is open, and a join may wait on it:
                        // as if typed there.
                        submit_name(m, username);
                    } else {
                        use_name(m, username);
                    }
                }
            }
            Action::FluxerCommunity => {
                let note = match crate::fluxer::open_browser(crate::fluxer::COMMUNITY) {
                    Ok(()) => ("Opened SixM's Fluxer in your web browser.", Tone::Good),
                    Err(_) => ("Could not open your web browser.", Tone::RED),
                };
                with(|s| s.note = Some((note.0.into(), note.1)));
            }
        }
    }
}

/// The server a Fluxer sign-in was started for, if it is still listed with
/// the same fingerprint.
fn waiting_join(waiting: Option<(String, String)>, servers: &[Listed]) -> Option<&Listed> {
    let (key, fingerprint) = waiting?;
    servers
        .iter()
        .find(|s| s.key == key && s.listing.fingerprint == fingerprint)
}

fn begin_join(m: &Mod, server: &Listed) {
    begin_listed(m, server, false);
}

fn begin_listed(m: &Mod, server: &Listed, share: bool) {
    let required = fluxer_required(server);
    // History, shortcuts and automatic joins cannot grant permission.
    if required && !share {
        return with(|s| {
            s.setup = None;
            s.note = Some(("This server and its players see your Fluxer name and profile. Use its Fluxer join button in F8.".into(), Tone::Warn));
        });
    }
    // A listed server is always checked against its fingerprint; an address
    // typed in (no key) only when one was given with it.
    let fingerprint = &server.listing.fingerprint;
    let pin = (!server.key.is_empty() || !fingerprint.is_empty()).then_some(fingerprint.as_str());
    match net::connect_listed(m, &server.join, pin, required && share) {
        Ok(_) => {
            with(|s| {
                s.joining = Some(Join {
                    server: server.clone(),
                    since: Instant::now(),
                });
                s.refusal = None;
                s.join_error = None;
                s.setup = None;
                s.note = None;
            });
            // Out of the way while the join goes on, so the game shows the
            // switch; [`follow_join`] brings it back if the join fails.
            if is_open() {
                set_open(m, false);
                let (_, name) = mode(&server.listing.name);
                crate::ui::notify(m, &format!("Joining {}…", cut(name, 40)), 4000);
            }
        }
        Err(e) => join_failed(m, server, &e),
    }
}

fn set_setup(m: &Mod, server: Option<&Listed>, note: Option<&'static str>) {
    let saved = net::name(m);
    let input = if valid_name(&saved) {
        saved
    } else {
        String::new()
    };
    with(|s| {
        s.note = None;
        s.setup = Some(Setup {
            server: server.cloned(),
            cursor: input.len(),
            input,
            note,
        });
    });
}

fn setup_tick(m: &Mod) {
    if keys::pressed(m,keys::Action::Back) || m.key_pressed(vk::ESCAPE) {
        let was_startup = with(|s| s.setup.take().is_some_and(|v| v.server.is_none()));
        if was_startup {
            set_open(m, false);
        }
        return;
    }
    if keys::pressed(m,keys::Action::Left) || keys::pressed(m,keys::Action::Right) {
        with(|s| {
            if let Some(setup) = s.setup.as_mut() {
                if keys::pressed(m,keys::Action::Left) {
                    setup.cursor = setup.cursor.saturating_sub(1);
                } else {
                    setup.cursor = (setup.cursor + 1).min(setup.input.len());
                }
            }
        });
    }
    if keys::pressed(m,keys::Action::Accept) {
        if let Some((server, input)) = with(|s| {
            s.setup
                .as_ref()
                .map(|e| (e.server.clone(), e.input.trim().to_owned()))
        }) {
            let note = if !valid_name(&input) {
                Some(name_note(&input))
            } else if let Err(e) = net::set_name(m, &input) {
                m.log(&format!("menu: could not save character name: {e}"));
                Some("Could not save that name on this PC.")
            } else {
                if let Some(server) = server {
                    begin_join(m, &server);
                } else {
                    with(|s| {
                        s.setup = None;
                        s.note =
                            Some(("Name saved. Pick Online or Story Mode.".into(), Tone::Good));
                    });
                }
                return;
            };
            with(|s| {
                if let Some(e) = s.setup.as_mut() {
                    e.note = note;
                }
            });
        }
    }
    let Some((entry, input, cursor, note)) = with(|s| {
        s.setup.as_ref().map(|e| {
            (
                e.server.as_ref().map(|v| v.listing.name.clone()),
                e.input.clone(),
                e.cursor,
                e.note,
            )
        })
    }) else {
        return;
    };
    let mut p = Panel::new(COLUMNS);
    p.row(
        Band::Title,
        [(1, "SIXM   /   MULTIPLAYER".into(), Tone::Heading)],
    );
    p.row(
        Band::Meter {
            fill: 1.0,
            colour: (255, 105, 180),
            thick: 3,
        },
        [],
    );
    p.row(
        Band::Head,
        [(
            1,
            if entry.is_some() {
                "CHOOSE A NAME"
            } else {
                "WELCOME TO SIXM"
            }
            .into(),
            PINK,
        )],
    );
    if let Some(entry) = &entry {
        p.text(cut(entry, 50), Tone::Value);
    } else {
        p.text("Online or Story Mode. Start with a name.", Tone::Text);
    }
    p.rule();
    p.row(Band::Plain, [(1, "01   CHARACTER NAME".into(), PINK)]);
    let field = format!("{}|{}", &input[..cursor], &input[cursor..]);
    p.row(
        Band::Selected,
        [(2, format!("[ {field:<17} ]"), Tone::Heading)],
    );
    p.text(NAME_HINT, Tone::Dim);
    p.text(NAME_INVALID, Tone::Dim);
    if let Some(note) = note {
        p.text(note, Tone::Warn);
    }
    p.rule();
    p.row(Band::Plain, [(1, "02   BASIC RULES".into(), PINK)]);
    for r in RULES {
        p.text(r, Tone::Text);
    }
    p.text("Also follow any rules your server posts.", Tone::Dim);
    p.rule();
    p.row(Band::Plain, [(1, "03   CHAT QUICK GUIDE".into(), PINK)]);
    p.text("T opens chat. /help lists available commands.", Tone::Text);
    p.text("/me <action>    /l <nearby message>", Tone::Text);
    p.text("/w <name or #id> <message>    /r <reply>", Tone::Text);
    p.rule();
    if entry.is_some() {
        p.text(
            "ENTER / A  Check name and join    ESC / B  Back",
            Tone::Good,
        );
    } else {
        p.text(
            "ENTER / A  Save and continue      ESC / B  Close",
            Tone::Good,
        );
    }
    if m.show_panel(Surface::Menu, &p) {
        with(|s| s.shown = true);
    }
}

/// Changes to the mode `server`'s entry is for, and joins it there.
fn switch(m: &Mod, server: &Listed) {
    let Some(wants) = mode(&server.listing.name).0 else {
        return;
    };
    match crate::modeswitch::begin(m, wants, Some(server.clone())) {
        Ok(_) => set_open(m, false),
        Err(e) => with(|s| {
            s.confirm = None;
            s.note = Some((cut(&e, 50), Tone::RED));
        }),
    }
}

/// In the new world after a switch: goes on with the join. Asking to switch
/// was not asking to share the Fluxer account: F8 shows the server and its
/// notice, and the player presses its button.
pub fn resume(m: &Mod, server: &Listed) {
    set_open(m, true);
    with(|s| s.chosen = Some(server.key.clone()));
    choose(m, server);
}

fn draw(m: &Mod, servers: &[Listed], reading: bool, error: Option<String>) {
    let (at, joining, note) = with(|s| (s.at, s.joining.clone(), s.note.clone()));
    let destination = net::destination();
    let mut p = Panel::new(COLUMNS);
    let online: usize = servers.iter().map(|s| s.listing.occupancy()).sum();
    let count = format!("{} servers  {online} playing", servers.len());
    p.row(
        Band::Title,
        [
            (1, "SIXM  SERVER BROWSER".into(), Tone::Heading),
            (COLUMNS - 1 - count.len() as u16, count, PINK),
        ],
    );
    p.row(
        Band::Meter {
            fill: 1.0,
            colour: (255, 105, 180),
            thick: 3,
        },
        [],
    );
    if servers.is_empty() {
        let text = match &error {
            Some(e) => cut(&format!("The list can't be read: {e}"), 50),
            None if reading => "Looking for servers...".into(),
            None => "No servers are online right now.".into(),
        };
        p.text("", Tone::Text)
            .row(Band::Plain, [(1, text, Tone::Text)])
            .text("", Tone::Text);
    }
    let first = at / PAGE * PAGE;
    for (i, s) in servers.iter().enumerate().skip(first).take(PAGE) {
        let l = &s.listing;
        let (wants, name) = mode(&l.name);
        let here = i == at;
        let old = l.version != larp_net::proto::VERSION;
        let tone = if old {
            Tone::Dim
        } else if here {
            PINK
        } else {
            Tone::Heading
        };
        p.row(
            Band::Head,
            [(
                0,
                format!("{}{}", if here { ">" } else { " " }, cut(name, NAME - 1)),
                tone,
            )],
        );
        let (badge, colour) = match wants {
            Some(true) => ("STORY MODE", STORY),
            Some(false) => ("ONLINE", Tone::Value),
            None => ("ANY MODE", Tone::Dim),
        };
        let players = format!("{} / {} players", l.occupancy(), l.max_players);
        let busy = if l.occupancy() == 0 {
            Tone::Dim
        } else {
            Tone::Good
        };
        let band = if here { Band::Selected } else { Band::Plain };
        let end = if old {
            "OTHER VERSION".to_owned()
        } else if here && is_current(&destination, s) && joining.is_some() {
            "ENTER to cancel join".to_owned()
        } else if here && is_current(&destination, s) {
            "ENTER to disconnect".to_owned()
        } else if here {
            "ENTER to join".to_owned()
        } else {
            String::new()
        };
        p.row(
            band,
            [
                (2, badge.into(), colour),
                (16, players, busy),
                (COLUMNS - 1 - end.len() as u16, end, Tone::Heading),
            ],
        );
        let fill = (l.occupancy() as f32 / l.max_players.max(1) as f32).min(1.0);
        p.row(
            Band::Meter {
                fill,
                colour: (96, 220, 130),
                thick: 3,
            },
            [],
        );
    }
    if servers.len() > PAGE {
        p.row(
            Band::Plain,
            [(
                1,
                format!("page {} of {}", at / PAGE + 1, servers.len().div_ceil(PAGE)),
                Tone::Dim,
            )],
        );
    }
    if let Some(s) = servers.get(at) {
        let l = &s.listing;
        p.rule();
        if !l.description.is_empty() {
            p.row(Band::Plain, [(1, cut(&l.description, 50), Tone::Text)]);
        }
        let who = if l.occupancy() == 0 {
            "Nobody is in. Be the first.".to_owned()
        } else if l.players.is_empty() {
            "Player names unavailable.".to_owned()
        } else if l.occupancy() > l.players.len() {
            format!(
                "In now (+{} more): {}",
                l.occupancy() - l.players.len(),
                l.players.join(", ")
            )
        } else {
            format!("In now: {}", l.players.join(", "))
        };
        p.row(Band::Plain, [(1, cut(&who, 50), Tone::Dim)]);
    }
    if let Some(join) = &joining {
        let (_, name) = mode(&join.server.listing.name);
        let dots = ".".repeat(1 + (m.seconds() * 3.0) as usize % 3);
        p.row(
            Band::Plain,
            [(
                1,
                format!("Checking/joining {}{dots}", cut(name, 32)),
                Tone::Good,
            )],
        );
    } else if let Some((text, tone)) = note {
        p.row(Band::Plain, [(1, text, tone)]);
    }
    p.rule();
    p.row(
        Band::Plain,
        [
            (1, "UP/DOWN choose   ENTER join".into(), Tone::Dim),
            (32, "R refresh  ESC close".into(), Tone::Dim),
        ],
    );
    p.row(
        Band::Plain,
        [(
            1,
            format!(
                "{} opens this again    You are {}",
                keys::name(m, keys::Action::Menu),
                if story::active(m) {
                    "in story mode"
                } else {
                    "online"
                }
            ),
            Tone::Dim,
        )],
    );
    if m.show_panel(Surface::Menu, &p) {
        with(|s| s.shown = true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fluxer_sign_in_joins_only_the_server_it_was_for() {
        let mut server = listed("online");
        server.listing.fingerprint = "ab".repeat(32);
        let servers = [listed("story mode"), server.clone()];
        let waiting = |key: &str, fingerprint: &str| Some((key.to_owned(), fingerprint.to_owned()));
        let found = waiting_join(waiting("online", &server.listing.fingerprint), &servers);
        assert_eq!(found.map(|s| s.key.as_str()), Some("online"));
        // Gone from the list, or listed with another fingerprint: no join.
        assert!(waiting_join(waiting("gone", &server.listing.fingerprint), &servers).is_none());
        assert!(waiting_join(waiting("online", &"cd".repeat(32)), &servers).is_none());
        assert!(waiting_join(None, &servers).is_none());
    }

    #[test]
    fn a_join_is_followed_with_the_browser_closed() {
        // The browser closed as the join started; the connection then drops.
        let mut s = State {
            open: false,
            joining: Some(Join {
                server: listed("online"),
                since: Instant::now(),
            }),
            ..State::default()
        };
        s.join_error = Some("timed out".to_owned());
        let (server, why) = s
            .take_join_error()
            .expect("the failure, to show on reopening");
        assert_eq!((server.key.as_str(), why.as_str()), ("online", "timed out"));
        assert!(s.joining.is_none());
        // And one let in is seen as joined, open or not.
        s.joining = Some(Join {
            server: listed("online"),
            since: Instant::now(),
        });
        assert!(
            s.join_result(true, Instant::now())
                .is_some_and(|(_, ok)| ok)
        );
    }

    fn listed(mode: &str) -> Listed {
        Listed {
            listing: larp_net::list::Listing {
                name: format!("Test ({mode})"),
                tags: vec![SETUP_TAG.to_owned()],
                ..Default::default()
            },
            key: mode.to_owned(),
            join: "localhost:30120".to_owned(),
            seen: 0,
        }
    }

    #[test]
    fn typing_edits_setup_field_without_accepting_controls_or_unicode() {
        let mut field = Setup {
            server: Some(listed("story mode")),
            input: String::new(),
            cursor: 0,
            note: None,
        };
        field.type_in("trod");
        field.cursor = 3;
        field.type_in("i\r🌞");
        assert_eq!(field.input, "troid");
        field.type_in("\u{8}");
        assert_eq!(field.input, "trod");
        field.type_in("abcdefghijklmnopq");
        assert_eq!(field.input.len(), 16);
        assert!(field.input.is_ascii());
    }

    #[test]
    fn join_refusal_retains_exact_mode_for_explicit_retry_and_acceptance() {
        let story = listed("story mode");
        let roam = listed("free roam");
        assert_eq!(mode(&story.listing.name), (Some(true), "Test"));
        assert_eq!(mode(&roam.listing.name), (Some(false), "Test"));
        let now = Instant::now();
        let mut state = State {
            joining: Some(Join {
                server: story.clone(),
                since: now,
            }),
            refusal: Some("Character name taken: try another name".into()),
            ..State::default()
        };
        let (retry, reason) = state.take_refusal().unwrap();
        assert_eq!(retry.key, story.key);
        assert!(name_refusal(&reason).is_some());
        assert!(state.join_result(false, now).is_none());
        state.joining = Some(Join {
            server: retry,
            since: now,
        });
        assert!(state.join_result(false, now).is_none());
        let (accepted, ok) = state.join_result(true, now).unwrap();
        assert_eq!(accepted.server.key, story.key);
        assert!(ok);
        assert!(state.joining.is_none());
    }

    #[test]
    fn a_mode_switch_drops_a_join_still_being_let_in() {
        let mut state = State {
            joining: Some(Join {
                server: listed("story mode"),
                since: Instant::now(),
            }),
            note: Some(("joining".into(), Tone::Dim)),
            refusal: Some("full".into()),
            ..Default::default()
        };
        state.forget_join();
        assert!(state.joining.is_none() && state.note.is_none() && state.refusal.is_none());
        // With no join, a note of its own stays.
        state.note = Some(("hello".into(), Tone::Dim));
        state.forget_join();
        assert!(state.note.is_some());
        assert!(
            state.join_result(true, Instant::now()).is_none(),
            "nothing answers late"
        );
    }

    #[test]
    fn resetting_name_enters_setup_after_startup_offer() {
        let mut state = State {
            open: true,
            offered: true,
            joining: Some(Join {
                server: listed("story mode"),
                since: Instant::now(),
            }),
            refusal: Some("old request".into()),
            ..State::default()
        };
        state.clear_for_name_setup();
        assert!(state.open && state.offered);
        assert!(state.joining.is_none() && state.refusal.is_none());
        let setup = state.setup.as_mut().unwrap();
        assert!(setup.server.is_none());
        assert!(setup.input.is_empty());
        setup.type_in("troid");
        assert_eq!(setup.input, "troid");
    }

    #[test]
    fn automatic_welcome_is_for_unset_names_only() {
        for name in ["", "   ", "Player", "UnNamed"] {
            assert!(unset_name(name));
        }
        for name in ["troid", "Player One", "A.B.", "ab"] {
            assert!(!unset_name(name));
        }
    }

    #[test]
    fn onboarding_name_policy() {
        for name in ["troid", "Rae Dawn", "A_b-C", "123", "abcdefghijklmnop"] {
            assert!(valid_name(name), "{name}");
        }
        for name in [
            "",
            "ab",
            "abcdefghijklmnopq",
            "player",
            "PLAYER",
            "Unnamed",
            "A__",
            " ab",
            "ab ",
            "A  B",
            "foo.bar",
            "sun🌞",
            "A\tB",
        ] {
            assert!(!valid_name(name), "{name}");
        }
    }

    #[test]
    fn a_dropped_join_ends_with_its_reason_once() {
        let mut s = State::default();
        let server = Listed { listing: larp_net::list::Listing { name: "x".into(), version: 11, ..Default::default() }, join: "a:1".into(), key: "k".into(), seen: 0 };
        s.join_error = Some("stale".into());
        assert!(s.take_join_error().is_none(), "no join: nothing to end");
        assert!(s.join_error.is_none(), "and the stale reason is gone");
        s.joining = Some(Join { server, since: Instant::now() });
        s.join_error = Some("timed out".into());
        let (_, why) = s.take_join_error().unwrap();
        assert_eq!(why, "timed out");
        assert!(s.joining.is_none() && s.take_join_error().is_none());
    }

    #[test]
    fn name_refusals_are_retryable_without_parsing_server_text() {
        assert!(name_refusal("Character name taken: select another name").is_some());
        assert!(name_refusal("Character name required: use a valid name").is_some());
        assert!(name_refusal("the server is full").is_none());
    }
}

#[cfg(test)]
mod directory_tests {
    use super::*;
    #[test]
    fn directory_tokens_bind_endpoint_and_certificate_not_population() {
        let mut listed = Listed {
            listing: larp_net::list::Listing {
                fingerprint: "key-one".into(),
                version: 11,
                ..Default::default()
            },
            key: "listing-key".into(),
            join: "test.invalid:30120".into(),
            seen: 0,
        };
        let token = directory_id(&listed);
        listed.listing.players.push("player".into());
        assert_eq!(token, directory_id(&listed));
        listed.listing.fingerprint = "key-two".into();
        assert_ne!(token, directory_id(&listed));
        listed.listing.fingerprint = "key-one".into();
        listed.join = "other.invalid:30120".into();
        assert_ne!(token, directory_id(&listed));
    }
    #[test]
    fn directory_text_fits_escaped_unicode_budget() {
        let s = directory_text(&"😎\n\"\\".repeat(90), 80);
        assert!(serde_json::to_vec(&s).unwrap().len() <= 82);
        assert!(!s.contains('\n'));
    }
}

#[cfg(test)]
mod directory_startup_tests {
    use super::*;
    #[test]
    fn retries_one_early_failure_only() {
        let now = Instant::now();
        let mut startup = State {
            directory_opened: Some(now),
            ..Default::default()
        };
        assert!(startup.retry_directory(now));
        assert!(!startup.retry_directory(now));
        let mut returned = State {
            directory_opened: Some(now),
            directory_ready: true,
            ..Default::default()
        };
        assert!(!returned.retry_directory(now));
        let mut late = State {
            directory_opened: Some(now),
            ..Default::default()
        };
        assert!(!late.retry_directory(now + Duration::from_secs(20)));
    }
}
