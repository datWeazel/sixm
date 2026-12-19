//! sixm's networking.
//!
//! - [`server`]: the server (`sixm-server` runs it): it checks who players
//!   are, keeps the list of who is in, and passes messages along.
//! - [`client`]: a client with its own threads, for the game's mod and for
//!   headless test clients (`sixm-server bot`).
//! - [`proto`]: what they say: reliable JSON messages on one QUIC stream per
//!   client, and hand-packed datagrams for states.
//! - [`identity`]: a player is an Ed25519 key made and kept locally, plus a
//!   name; no accounts anywhere.
//!
//! The transport is QUIC (quinn): a server makes itself a certificate at each
//! start and clients take it as it is ([`tls`]).

#[allow(dead_code)]
mod ambient_registry;
pub mod client;
pub mod sharded;
mod compact_pose;
mod compact_state;
mod feed;
mod idle;
mod pose_change;
pub mod fluxer;
pub mod group_slots;
pub mod grapple;
pub mod host_release;
pub mod identity;
mod keyfile;
mod line;
pub mod list;
pub mod names;
pub mod meet;
pub mod nearby;
pub mod ping;
mod outbox;
pub mod portmap;
pub mod socket;
pub mod proto;
pub mod same_build;
pub mod world;
pub mod server;
pub mod station;
pub mod streams;
pub mod update;
pub mod tls;
/// M15b51m: what this client is, sent in Hello as `client` when set (the PS5 bridge sets it; the game doesn't).
pub static CLIENT: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// The FasterMP build shipped with this server and its bot, not the wire version.
/// Keep in step with the mod's update::BUILD (checked by the mod's tests).
pub const BUILD: u32 = 195;

pub use client::{Client, Event, Farewell, HISTORY, View};
pub use identity::Identity;
pub use proto::{
    Bundle, DriverInputs, EntityRef, Impact, ImpactKind, MAX_POSE, MAX_RADIO_TRACK_TIME_MS,
    MAX_SIREN_LEVEL, MAX_VEHICLE_LOOKS_PARTS, MAX_WANTED_LEVEL, NO_SEAT, NetObject, ObjectKind,
    PARKED_TAG, PlayerInfo, PlayerState, RADIO_ENABLED, RADIO_HAS_TRACK, ResourceRef,
    UNRESOLVED_SEAT_PARENT, VEHICLE_LOOKS_SLOT_LIVERY, VEHICLE_LOOKS_SLOT_PAINT_PRIMARY,
    VEHICLE_LOOKS_SLOT_PAINT_SECONDARY, VEHICLE_LOOKS_SLOT_PAINT_TERTIARY,
    VEHICLE_LOOKS_SLOT_PAINT_TRIM, VEHICLE_LOOKS_SLOT_STICKER, VehicleLights, VehicleLooks,
    VehiclePaint, VehicleRadio, World, flags, light_flags, order_vehicle_looks_parts,
};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Io(String),
    #[error("This system's network refused FasterMP's socket: {0}")]
    SocketSetup(#[source] std::io::Error),
    #[error("tls: {0}")]
    Tls(String),
    #[error("key: {0}")]
    Key(String),
    #[error("protocol: {0}")]
    Protocol(String),
    #[error("refused: {0}")]
    Refused(String),
    #[error("message: {0}")]
    Json(#[from] serde_json::Error),
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::*;

    fn wait_for(c: &Client, what: impl Fn(&View) -> bool) -> View {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let v = c.view();
            if what(&v) || Instant::now() > until {
                return v;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Waits until `ok`, 10 s at most.
    fn until(mut ok: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !ok() {
            assert!(Instant::now() < end, "never happened");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Its number, once the server has given it one.
    fn id_of(c: &Client) -> u32 {
        wait_for(c, |v| v.id.is_some()).id.unwrap()
    }

    #[test]
    fn old_build_gets_one_private_notice_or_a_refusal_before_welcome() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (logs, lines) = std::sync::mpsc::channel();
        let start = |refuse| {
            let logs = logs.clone();
            let opts = server::ServerOptions {
                bind: (std::net::Ipv4Addr::LOCALHOST, 0).into(),
                builds: server::BuildPolicy { refuse, ..Default::default() },
                ..Default::default()
            };
            rt.block_on(server::start(opts, move |line| { let _ = logs.send(line); })).unwrap()
        };
        let join = |s: &server::Server, build| {
            Client::connect_build(&s.addr.to_string(), "test", Identity::generate().unwrap(), None, build).unwrap()
        };
        // The command reply is a barrier on the same stream as the notice.
        let through = |c: &Client, done: fn(&Event) -> bool| {
            let mut seen = Vec::new();
            let until = Instant::now() + Duration::from_secs(10);
            loop {
                seen.extend(c.events());
                if seen.iter().any(done) { break seen; }
                assert!(Instant::now() < until, "{seen:?}");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let warnings = |c: &Client| {
            c.command("barrier");
            through(c, |e| matches!(e, Event::Notice(t) if t == "this server runs no resources"))
                .into_iter().filter_map(|e| match e {
                    Event::Notice(t) if t.starts_with("Your SixM") => Some(t),
                    _ => None,
                }).collect::<Vec<_>>()
        };
        let warn = start(false);
        let current = join(&warn, Some(BUILD));
        assert!(wait_for(&current, |v| v.id.is_some()).id.is_some());
        let strict = start(true);
        strict.handle().start_resource(Bundle::new("chat", vec![], Default::default()));
        for build in [Some(BUILD - 1), None] {
            let old = join(&warn, build);
            assert!(wait_for(&old, |v| v.id.is_some()).id.is_some());
            let notes = warnings(&old);
            assert_eq!(notes.len(), 1);
            assert!(notes[0].contains("update now"));
            assert!(warnings(&current).is_empty());
            let refused = join(&strict, build);
            let seen = through(&refused, |e| matches!(e, Event::Refused(_)));
            assert!(seen.contains(&Event::Refused(notes[0].clone())));
            assert!(!seen.iter().any(|e| matches!(e, Event::Resources(_) | Event::Connected { .. })));
            assert!(strict.players().is_empty());
        }
        let joined: Vec<_> = lines.try_iter().filter(|line| line.contains(") in; ")).collect();
        assert!(joined.iter().any(|l| l.ends_with(&format!(" players build={BUILD}"))));
        assert!(joined.iter().any(|l| l.ends_with(" players build=old")));
        let newer = join(&strict, Some(BUILD + 1));
        assert!(wait_for(&newer, |v| v.id.is_some()).id.is_some());

        // Cold cache: even a repeated fetch yields only one notice, after chat.
        warn.handle().start_resource(Bundle::new("chat", vec![], Default::default()));
        let cold = join(&warn, None);
        assert!(wait_for(&cold, |v| v.id.is_some()).id.is_some());
        cold.fetch("chat");
        cold.fetch("chat");
        cold.command("barrier");
        let seen = through(&cold, |e| matches!(e, Event::Notice(t) if t == "this server runs no resources"));
        let bundle = seen.iter().position(|e| matches!(e, Event::Bundle(_))).unwrap();
        let notice = seen.iter().position(|e| matches!(e, Event::Notice(t) if t.starts_with("Your SixM"))).unwrap();
        assert!(bundle < notice);
        assert_eq!(seen.iter().filter(|e| matches!(e, Event::Notice(t) if t.starts_with("Your SixM"))).count(), 1);
        // Cached chat needs no fetch. It still gets the notice.
        let cached = join(&warn, None);
        assert!(event(&cached, |e| matches!(e, Event::Notice(t) if t.starts_with("Your SixM"))).is_some());
    }

    /// A server set to its own build lets in that one only, says which in
    /// the refusal (for the game to change to it) and in the welcome (for
    /// the game to stay on it). One not set so says nothing of the kind.
    #[test]
    fn a_server_for_its_own_build_lets_in_no_other() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let start = |same| {
            let opts = server::ServerOptions {
                bind: (std::net::Ipv4Addr::LOCALHOST, 0).into(),
                builds: server::BuildPolicy { same, ..Default::default() },
                ..Default::default()
            };
            rt.block_on(server::start(opts, |_| {})).unwrap()
        };
        let join = |s: &server::Server, build| Client::connect_build(&s.addr.to_string(), "test", Identity::generate().unwrap(), None, build).unwrap();
        let strict = start(true);
        let own = join(&strict, Some(BUILD));
        assert_eq!(wait_for(&own, |v| v.id.is_some()).same_build, Some(BUILD));
        // Newer, older and unnamed builds alike: each is told the server's.
        for build in [Some(BUILD + 1), Some(BUILD - 1), None] {
            let other = join(&strict, build);
            let reason = event(&other, |e| matches!(e, Event::Refused(_))).map(|e| match e {
                Event::Refused(reason) => reason,
                _ => unreachable!(),
            });
            let reason = reason.unwrap_or_else(|| panic!("build {build:?} was not refused"));
            assert_eq!(same_build::wanted(&reason), Some(BUILD), "{reason}");
            assert_eq!(reason, same_build::refusal(BUILD, build));
        }
        assert_eq!(strict.players().len(), 1, "only the game on the server's build is in");
        let open = start(false);
        for build in [Some(BUILD + 1), Some(BUILD), Some(BUILD - 1), None] {
            let any = join(&open, build);
            assert_eq!(wait_for(&any, |v| v.id.is_some()).same_build, None);
        }
    }

    /// A server with its own Discord application names it in the welcome;
    /// one without says nothing of it.
    #[test]
    fn a_servers_discord_app_is_in_the_welcome() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        for discord in [Some(1374503052933075015), None] {
            let bind = (std::net::Ipv4Addr::LOCALHOST, 0).into();
            let opts = server::ServerOptions { bind, discord, ..Default::default() };
            let s = rt.block_on(server::start(opts, |_| {})).unwrap();
            let c = Client::connect(&s.addr.to_string(), "test", Identity::generate().unwrap()).unwrap();
            assert_eq!(wait_for(&c, |v| v.id.is_some()).discord, discord);
        }
    }

    /// Two clients join one server, see each other, ping each other and
    /// pass a state along.
    #[test]
    fn two_clients_see_and_ping_each_other() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = server::ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
        let server = rt.block_on(server::start(options, |l| eprintln!("server: {l}"))).unwrap();
        let addr = server.addr.to_string();

        let a = Client::connect(&addr, "alice", Identity::generate().unwrap()).unwrap();
        assert!(wait_for(&a, |v| v.id.is_some()).id.is_some(), "a got in");
        let b = Client::connect(&addr, "bob", Identity::generate().unwrap()).unwrap();
        let vb = wait_for(&b, |v| v.players.len() == 1);
        assert_eq!(vb.players.values().next().unwrap().name, "alice");
        let va = wait_for(&a, |v| v.players.len() == 1);
        let bob_id = *va.players.keys().next().unwrap();
        assert_eq!(va.players[&bob_id].name, "bob");

        a.ping(bob_id);
        let va = wait_for(&a, |v| v.player_rtt.contains_key(&bob_id));
        assert!(va.player_rtt.contains_key(&bob_id), "a's ping of b came back");
        assert!(b.events().contains(&Event::PingedBy(va.id.unwrap())));

        b.send_state(PlayerState { seq: 1, pos: [1.0, 2.0, 3.0], ..PlayerState::default() });
        let va = wait_for(&a, |v| v.states.contains_key(&bob_id));
        assert_eq!(va.states[&bob_id].0.pos, [1.0, 2.0, 3.0]);
        assert!(wait_for(&a, |v| v.server_rtt.is_some()).server_rtt.is_some());

        b.close();
        assert!(wait_for(&a, |v| v.players.is_empty()).players.is_empty(), "a saw b leave");
        drop(a);
        drop(server);
    }

    /// The phone in a player's hand reaches the others while it is out; a
    /// game from before the bit sends none, and its states still pass.
    #[test]
    fn the_phone_in_hand_reaches_others_and_an_old_game_sends_none() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = server::ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
        let server = rt.block_on(server::start(options, |l| eprintln!("server: {l}"))).unwrap();
        let addr = server.addr.to_string();
        let a = Client::connect(&addr, "alice", Identity::generate().unwrap()).unwrap();
        assert_ne!(wait_for(&a, |v| v.id.is_some()).mod_bits & world::PHONE_HELD, 0);
        let b = Client::connect(&addr, "bob", Identity::generate().unwrap()).unwrap();
        let bob = wait_for(&b, |v| v.id.is_some()).id.unwrap();
        let old = Client::connect_without_phone(&addr, "old", Identity::generate().unwrap()).unwrap();
        let vo = wait_for(&old, |v| v.id.is_some());
        assert_eq!(vo.mod_bits & world::PHONE_HELD, 0);
        let old_id = vo.id.unwrap();

        b.send_state(PlayerState { seq: 1, pos: [1.0, 0.0, 0.0], phone: Some(9), ..PlayerState::default() });
        let va = wait_for(&a, |v| v.states.get(&bob).is_some_and(|s| s.0.phone == Some(9)));
        assert_eq!(va.states[&bob].0.phone, Some(9));
        // The old game hears the state; it reads no phone in it (it cannot).
        assert!(wait_for(&old, |v| v.states.contains_key(&bob)).states.contains_key(&bob));
        b.send_state(PlayerState { seq: 2, pos: [1.0, 0.0, 0.0], phone: None, ..PlayerState::default() });
        let va = wait_for(&a, |v| v.states.get(&bob).is_some_and(|s| s.0.seq == 2));
        assert_eq!(va.states[&bob].0.phone, None, "put away");

        old.send_state(PlayerState { seq: 1, pos: [2.0, 0.0, 0.0], phone: Some(13), ..PlayerState::default() });
        let va = wait_for(&a, |v| v.states.contains_key(&old_id));
        assert_eq!(va.states[&old_id].0.pos, [2.0, 0.0, 0.0]);
        assert_eq!(va.states[&old_id].0.phone, None, "not agreed, not sent");
        drop((a, b, old));
        drop(server);
    }

    #[test]
    fn a_server_that_needs_fluxer_takes_only_passes_it_trusts() {
        let _offer = fluxer::TEST_OFFER.lock().unwrap_or_else(|e| e.into_inner());
        let rt = tokio::runtime::Runtime::new().unwrap();
        let issuer = Identity::generate().unwrap();
        let stranger = Identity::generate().unwrap();
        let options = server::ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            fluxer: Some(server::FluxerOptions { trust: vec![issuer.public_hex()], required: true }),
            ..Default::default()
        };
        let server = rt.block_on(server::start(options, |_| {})).unwrap();
        let addr = server.addr.to_string();
        let account = fluxer::Account { id: "42".into(), username: "sam".into(), global_name: None, avatar: None };
        let refused = |c: &Client| {
            let until = Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(reason) = c.events().into_iter().find_map(|e| if let Event::Refused(r) = e { Some(r) } else { None }) {
                    assert!(reason.starts_with("Fluxer sign-in required:"), "{reason}");
                    break;
                }
                assert!(Instant::now() < until, "expected a refusal");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let join = |player| Client::connect_listed(&addr, "Sam", player, Some(&server.fingerprint), None, true).unwrap();
        // No pass: refused.
        fluxer::offer(None);
        refused(&join(Identity::generate().unwrap()));
        // A pass from a signer it does not trust: refused.
        let player = Identity::generate().unwrap();
        let pass = fluxer::Pass::issue(&stranger, account.clone(), &player.public_hex(), fluxer::now());
        fluxer::offer(Some(pass));
        refused(&join(Identity::from_pkcs8(player.pkcs8()).unwrap()));
        // A trusted pass, for another player's key: refused.
        let pass = fluxer::Pass::issue(&issuer, account.clone(), &stranger.public_hex(), fluxer::now());
        fluxer::offer(Some(pass));
        refused(&join(Identity::from_pkcs8(player.pkcs8()).unwrap()));
        // A trusted pass for this key: in.
        let pass = fluxer::Pass::issue(&issuer, account, &player.public_hex(), fluxer::now());
        fluxer::offer(Some(pass));
        refused(&Client::connect(&addr, "Sam", Identity::from_pkcs8(player.pkcs8()).unwrap()).unwrap());
        let ok = join(player);
        assert!(wait_for(&ok, |v| v.id.is_some()).id.is_some(), "the pass let the player in");
        fluxer::offer(None);
    }

    #[test]
    fn a_server_that_needs_fluxer_names_players_by_their_fluxer_account() {
        let _offer = fluxer::TEST_OFFER.lock().unwrap_or_else(|e| e.into_inner());
        let rt = tokio::runtime::Runtime::new().unwrap();
        let issuer = Identity::generate().unwrap();
        let options = server::ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            fluxer: Some(server::FluxerOptions { trust: vec![issuer.public_hex()], required: true }),
            ..Default::default()
        };
        let server = rt.block_on(server::start(options, |_| {})).unwrap();
        let addr = server.addr.to_string();
        // Each joins with a pass for its own key, under a name of its own.
        let join = |typed: &str, shown: Option<&str>, username: &str| {
            let player = Identity::generate().unwrap();
            let account = fluxer::Account { id: "42".into(), username: username.into(), global_name: shown.map(Into::into), avatar: None };
            fluxer::offer(Some(fluxer::Pass::issue(&issuer, account, &player.public_hex(), fluxer::now())));
            let c = Client::connect_listed(&addr, typed, player, Some(&server.fingerprint), None, true).unwrap();
            assert!(wait_for(&c, |v| v.id.is_some()).id.is_some(), "{typed:?} got in");
            c
        };
        let named = |v: &View, name: &str| v.players.values().any(|p| p.name == name);
        // The display name, not the name the game typed.
        let sam = join("Custom Name", Some("Sam the Great"), "sam");
        // No display name: the username. No name typed at all is fine here.
        let riley = join("", None, "riley");
        assert!(named(&wait_for(&riley, |v| named(v, "Sam the Great")), "Sam the Great"));
        let seen = wait_for(&sam, |v| named(v, "riley"));
        assert!(named(&seen, "riley") && !named(&seen, "Custom Name"));
        // Each sees the other's account, for a link to their profile.
        assert!(seen.players.values().all(|p| p.fluxer.as_deref() == Some("42")), "{:?}", seen.players);
        fluxer::offer(None);
    }

    #[test]
    fn a_fluxer_account_is_an_admin_only_where_fluxer_is_required() {
        let _offer = fluxer::TEST_OFFER.lock().unwrap_or_else(|e| e.into_inner());
        let rt = tokio::runtime::Runtime::new().unwrap();
        let issuer = Identity::generate().unwrap();
        let admins: std::collections::HashSet<String> = [server::fluxer_admin("42")].into();
        // Joins `required` or open server with a pass for account `id`; says
        // whether the server counts them as one of `admins`.
        let admin_after_joining = |required: bool, id: &str| {
            let options = server::ServerOptions {
                bind: "127.0.0.1:0".parse().unwrap(),
                fluxer: required.then(|| server::FluxerOptions { trust: vec![issuer.public_hex()], required: true }),
                ..Default::default()
            };
            let server = rt.block_on(server::start(options, |_| {})).unwrap();
            let player = Identity::generate().unwrap();
            let key = player.public_hex();
            let account = fluxer::Account { id: id.into(), username: "sam".into(), global_name: None, avatar: None };
            fluxer::offer(Some(fluxer::Pass::issue(&issuer, account, &key, fluxer::now())));
            let c = Client::connect_listed(&server.addr.to_string(), "Sam", player, Some(&server.fingerprint), None, true).unwrap();
            let me = wait_for(&c, |v| v.id.is_some()).id.expect("joined");
            // What other players are told about them: the account only where checked.
            let told = server.players().into_iter().find(|p| p.id == me).and_then(|p| p.fluxer);
            assert_eq!(told.is_some(), required, "{told:?}");
            server::is_admin(&admins, &key, server.handle().fluxer(me).as_ref())
        };
        assert!(admin_after_joining(true, "42"), "the listed account, signed in where Fluxer is required");
        assert!(!admin_after_joining(true, "43"), "another account");
        assert!(!admin_after_joining(false, "42"), "an open server never checks the account, so it can't count");
        fluxer::offer(None);
    }

    #[test]
    fn a_ban_holds_the_fluxer_account_as_well_as_the_key() {
        let _offer = fluxer::TEST_OFFER.lock().unwrap_or_else(|e| e.into_inner());
        let rt = tokio::runtime::Runtime::new().unwrap();
        let issuer = Identity::generate().unwrap();
        let admins = std::collections::HashSet::new();
        let ban = |server: &server::Server, id: u32, selected: Option<&str>| {
            server.handle().moderate(
                0,
                (None, Instant::now()),
                &admins,
                "ban",
                id,
                "cheating",
                selected,
            )
        };
        // Joins as `player`, with a pass for account `id` if any: the client,
        // kept so the player stays, and the id it got or why it was refused.
        let join = |server: &server::Server,
                    player: Identity,
                    id: Option<&str>|
         -> (Client, Result<u32, String>) {
            let account = id.map(|id| fluxer::Account {
                id: id.into(),
                username: "sam".into(),
                global_name: None,
                avatar: None,
            });
            fluxer::offer(
                account
                    .map(|a| fluxer::Pass::issue(&issuer, a, &player.public_hex(), fluxer::now())),
            );
            let c = Client::connect_listed(
                &server.addr.to_string(),
                "Sam",
                player,
                Some(&server.fingerprint),
                None,
                true,
            )
            .unwrap();
            let until = Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(reason) = c.events().into_iter().find_map(|e| {
                    if let Event::Refused(r) = e {
                        Some(r)
                    } else {
                        None
                    }
                }) {
                    return (c, Err(reason));
                }
                if let Some(id) = c.view().id {
                    return (c, Ok(id));
                }
                assert!(Instant::now() < until, "neither in nor refused");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let banned = |(_, r): (Client, Result<u32, String>)| matches!(&r, Err(reason) if reason.contains("Banned: cheating"));
        let required = server::ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            fluxer: Some(server::FluxerOptions {
                trust: vec![issuer.public_hex()],
                required: true,
            }),
            ..Default::default()
        };
        let server = rt.block_on(server::start(required, |_| {})).unwrap();
        // Banned while signed in as account 42: a new key with 42 is refused.
        let (_sam, id) = join(&server, Identity::generate().unwrap(), Some("42"));
        let id = id.unwrap();
        assert!(ban(&server, id, None).starts_with(&format!("Banned #{id}")));
        assert!(
            banned(join(&server, Identity::generate().unwrap(), Some("42"))),
            "a new key, same account"
        );
        assert!(
            join(&server, Identity::generate().unwrap(), Some("43"))
                .1
                .is_ok(),
            "another account"
        );
        // The server window bans an account that isn't online.
        assert!(ban(&server, 0, Some("fluxer:44")).starts_with("Banned fluxer:44"));
        assert!(ban(&server, 0, Some("fluxer:x")).starts_with("Use ban fluxer:"));
        assert!(banned(join(
            &server,
            Identity::generate().unwrap(),
            Some("44")
        )));
        let lines =
            server
                .handle()
                .moderate(0, (None, Instant::now()), &admins, "bans", 0, "", None);
        assert!(
            lines.contains("(fluxer:42)") && lines.contains("Ban 2: fluxer:44"),
            "{lines}"
        );
        // One account on two keys at once: banning the first holds the
        // account, and banning the second still puts them out.
        let gone = |c: &Client| {
            let until = Instant::now() + Duration::from_secs(5);
            loop {
                if c.events()
                    .into_iter()
                    .any(|e| matches!(&e, Event::Disconnected(r) if r.contains("banned")))
                {
                    return true;
                }
                if Instant::now() > until {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let (first, a) = join(&server, Identity::generate().unwrap(), Some("45"));
        let (second, b) = join(&server, Identity::generate().unwrap(), Some("45"));
        let (a, b) = (a.unwrap(), b.unwrap());
        assert!(ban(&server, a, None).starts_with(&format!("Banned #{a} (ban 3)")));
        assert!(gone(&first), "the first session");
        assert_eq!(
            ban(&server, b, None),
            format!("#{b} is already banned (ban 3); disconnected.")
        );
        assert!(gone(&second), "the second session");
        assert_eq!(
            ban(&server, 0, Some("fluxer:45")),
            "fluxer:45 is already banned (ban 3)."
        );
        // A player without Fluxer is still banned by their key.
        let open = server::ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        };
        let server = rt.block_on(server::start(open, |_| {})).unwrap();
        let player = Identity::generate().unwrap();
        let again = || Identity::from_pkcs8(player.pkcs8()).unwrap();
        let (_riley, id) = join(&server, again(), None);
        let id = id.unwrap();
        assert!(ban(&server, id, None).starts_with(&format!("Banned #{id}")));
        assert!(banned(join(&server, again(), None)), "the same key");
        // Where Fluxer isn't required, an account is never checked, so it can't be banned.
        assert!(
            join(&server, Identity::generate().unwrap(), Some("42"))
                .1
                .is_ok()
        );
        fluxer::offer(None);
    }

    #[test]
    fn character_names_are_required_unique_and_persistent_when_enabled() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = std::env::temp_dir().join(format!(
            "sixm-first-join-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        std::fs::create_dir(&dir).unwrap();
        struct TestDir(std::path::PathBuf);
        impl Drop for TestDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = TestDir(dir);
        let options = server::ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            character_names: Some(dir.0.join("names.json")),
            ..Default::default()
        };
        let start = || rt.block_on(server::start(options.clone(), |_| {})).unwrap();
        let server = start();
        let addr = server.addr.to_string();
        let owner_key = Identity::generate().unwrap();
        let copy = || Identity::from_pkcs8(owner_key.pkcs8()).unwrap();
        let other = || Identity::generate().unwrap();
        let refused = |c: &Client, prefix| {
            let until = Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(reason) = c.events().into_iter().find_map(|e| {
                    if let Event::Refused(reason) = e { Some(reason) } else { None }
                }) {
                    assert!(reason.starts_with(prefix), "{reason}");
                    assert!(c.view().id.is_none());
                    break;
                }
                assert!(Instant::now() < until, "expected refusal {prefix}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };

        let invalid = Client::connect(&addr, "player", other()).unwrap();
        refused(&invalid, "Character name required:");
        let owner = Client::connect(&addr, "Alex Stone", copy()).unwrap();
        let owner_id = wait_for(&owner, |v| v.id.is_some()).id.unwrap();
        assert!(server.handle().set_zone(owner_id, 1));
        let duplicate = Client::connect(&addr, "alex stone", other()).unwrap();
        refused(&duplicate, "Character name taken:");
        let different = Client::connect(&addr, "Jill-J", other()).unwrap();
        assert!(wait_for(&different, |v| v.id.is_some()).id.is_some());

        // A refused rename must not close the original live session.
        let bad_rename = Client::connect(&addr, "JILL-J", copy()).unwrap();
        refused(&bad_rename, "Character name taken:");
        assert_eq!(owner.view().id, Some(owner_id));
        assert!(server.players().iter().any(|p| p.id == owner_id && p.name == "Alex Stone"));

        let back = Client::connect(&addr, "Alex Stone", copy()).unwrap();
        assert_eq!(wait_for(&back, |v| v.id.is_some()).id, Some(owner_id));
        drop(back);
        drop(owner);
        drop(different);
        drop(invalid);
        drop(duplicate);
        drop(bad_rename);
        drop(server);

        let restarted = start();
        let addr = restarted.addr.to_string();
        let duplicate = Client::connect(&addr, "ALEX STONE", other()).unwrap();
        refused(&duplicate, "Character name taken:");
        let rename = Client::connect(&addr, "Alex Moon", copy()).unwrap();
        assert!(wait_for(&rename, |v| v.id.is_some()).id.is_some());
        let next = Client::connect(&addr, "Alex Stone", other()).unwrap();
        assert!(wait_for(&next, |v| v.id.is_some()).id.is_some());
    }

    #[test]
    fn character_name_gate_is_disabled_by_default() {
        let (_rt, _server, addr) = serve();
        let one = Client::connect(&addr, "player", Identity::generate().unwrap()).unwrap();
        let two = Client::connect(&addr, "player", Identity::generate().unwrap()).unwrap();
        assert!(wait_for(&one, |v| v.id.is_some()).id.is_some());
        assert!(wait_for(&two, |v| v.id.is_some()).id.is_some());
    }

    /// A voice reaches the players within range, not the far ones nor the
    /// talker, and a flood is cut off.
    #[test]
    fn voice_reaches_those_near() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = server::ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
        let server = rt.block_on(server::start(options, |l| eprintln!("server: {l}"))).unwrap();
        let addr = server.addr.to_string();
        let join = |name: &str, x: f32| {
            let c = Client::connect(&addr, name, Identity::generate().unwrap()).unwrap();
            assert!(wait_for(&c, |v| v.id.is_some()).id.is_some(), "{name} got in");
            c.send_state(PlayerState { seq: 1, pos: [x, 0.0, 0.0], ..PlayerState::default() });
            c
        };
        let (a, near, far) = (join("a", 0.0), join("near", 10.0), join("far", 100.0));
        // A game from before compact voice.
        let older = Client::connect_without_compact_voice(&addr, "older", Identity::generate().unwrap()).unwrap();
        assert!(wait_for(&older, |v| v.id.is_some()).id.is_some(), "older got in");
        older.send_state(PlayerState { seq: 1, pos: [20.0, 0.0, 0.0], ..PlayerState::default() });
        // Their places reach the server.
        wait_for(&a, |v| v.states.len() == 3);
        let handle = server.handle();
        a.send_voice(900, vec![1, 2, 3]);
        std::thread::sleep(Duration::from_millis(200));
        assert!(near.take_voice().is_empty(), "relay defaults off");
        assert!(server::VoicePolicy::new(30.0, 8.0, 60.0).is_none());
        handle.set_voice_policy(server::VoicePolicy::new(8.0, 30.0, 60.0));
        assert_eq!(handle.set_voice_mode(id_of(&a), 0), Some(8.0));
        a.send_voice(901, vec![1, 2, 3]);
        std::thread::sleep(Duration::from_millis(200));
        assert!(near.take_voice().is_empty(), "10 m peer outside whisper range");
        assert_eq!(handle.set_voice_mode(id_of(&a), 1), Some(30.0));
        a.send_voice(1, vec![1, 2, 3]);
        let heard = wait_for(&near, |v| !v.voice.is_empty());
        assert_eq!(heard.voice.len(), 1);
        assert_eq!((heard.voice[0].0, heard.voice[0].1, &heard.voice[0].2[..]), (id_of(&a), 1, &[1u8, 2, 3][..]));
        assert_eq!(near.take_voice().len(), 1);
        wait_for(&older, |v| !v.voice.is_empty());
        older.take_voice();
        let mut dual = vec![128; proto::LEGACY_VOICE_LEN];
        dual[0] = proto::LEGACY_VOICE_MARKER;
        dual.extend([proto::OPUS_VOICE_MARKER, 50, 60]);
        // Games that have not said they decode Opus get the 8 kHz part.
        a.send_voice(2001, dual.clone());
        for c in [&near, &older] {
            let heard = wait_for(c, |v| !v.voice.is_empty());
            assert_eq!(&heard.voice[0].2[..], &dual[..proto::LEGACY_VOICE_LEN]);
            c.take_voice();
            c.emit("sixm:voice:wideband", Vec::new());
        }
        std::thread::sleep(Duration::from_millis(200));
        // Then a game that agreed to compact voice gets only the Opus part, an older one all of it.
        assert_ne!(near.view().mod_bits & world::COMPACT_VOICE, 0);
        assert_eq!(older.view().mod_bits & world::COMPACT_VOICE, 0);
        a.send_voice(2002, dual.clone());
        let heard = wait_for(&near, |v| !v.voice.is_empty());
        assert_eq!((heard.voice[0].1, &heard.voice[0].2[..]), (2002, &dual[proto::LEGACY_VOICE_LEN..]));
        assert_eq!(proto::compact_voice(&heard.voice[0].2), Some(&[50, 60][..]));
        let heard = wait_for(&older, |v| !v.voice.is_empty());
        assert_eq!(&heard.voice[0].2[..], dual.as_slice());
        near.take_voice();
        older.take_voice();
        // A game may not send a compact frame itself: it reaches no one.
        a.send_voice(2003, dual[proto::LEGACY_VOICE_LEN..].to_vec());
        std::thread::sleep(Duration::from_millis(300));
        assert!(near.take_voice().is_empty() && older.take_voice().is_empty(), "compact from a game");
        std::thread::sleep(Duration::from_millis(1100));
        for seq in 2..202 {
            a.send_voice(seq, vec![0; 70]);
        }
        std::thread::sleep(Duration::from_millis(500));
        let got = near.take_voice().len();
        assert!(got > 0 && got <= 120, "{got} of a flood got through");
        assert!(far.take_voice().is_empty() && a.take_voice().is_empty());
        handle.set_voice_policy(None);
        assert_eq!(handle.set_voice_mode(id_of(&a), 2), None);
        a.send_voice(902, vec![1, 2, 3]);
        std::thread::sleep(Duration::from_millis(200));
        assert!(near.take_voice().is_empty(), "stop silences connected clients");
        drop(server);
    }

    /// A server with compact voice off sends a wideband game each frame whole, as before it.
    #[test]
    fn a_server_without_compact_voice_sends_frames_whole() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = server::ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, compact_voice: false, ..Default::default() };
        let server = rt.block_on(server::start(options, |l| eprintln!("server: {l}"))).unwrap();
        let addr = server.addr.to_string();
        let join = |name: &str, x: f32| {
            let c = Client::connect(&addr, name, Identity::generate().unwrap()).unwrap();
            assert!(wait_for(&c, |v| v.id.is_some()).id.is_some(), "{name} got in");
            c.send_state(PlayerState { seq: 1, pos: [x, 0.0, 0.0], ..PlayerState::default() });
            c
        };
        let (a, near) = (join("a", 0.0), join("near", 10.0));
        wait_for(&a, |v| v.states.len() == 1);
        assert_eq!(near.view().mod_bits & world::COMPACT_VOICE, 0, "not agreed");
        assert_ne!(near.view().mod_bits & world::COMPACT_POSE, 0, "the rest is");
        server.handle().set_voice_policy(server::VoicePolicy::new(8.0, 30.0, 60.0));
        near.emit("sixm:voice:wideband", Vec::new());
        std::thread::sleep(Duration::from_millis(200));
        let mut dual = vec![128; proto::LEGACY_VOICE_LEN];
        dual[0] = proto::LEGACY_VOICE_MARKER;
        dual.extend([proto::OPUS_VOICE_MARKER, 50, 60]);
        a.send_voice(1, dual.clone());
        let heard = wait_for(&near, |v| !v.voice.is_empty());
        assert_eq!(&heard.voice[0].2[..], dual.as_slice());
        drop(server);
    }

    /// The weapon a player holds is the one their last state said: none
    /// before the first state, none for 0 (none known), gone with the player.
    #[test]
    fn the_weapon_in_hand_follows_the_last_state() {
        let (_rt, server, addr) = serve();
        let handle = server.handle();
        let c = Client::connect(&addr, "armed", Identity::generate().unwrap()).unwrap();
        let id = id_of(&c);
        assert_eq!(handle.weapon(id), None, "nothing said yet");
        assert_eq!(handle.weapon(id + 1000), None, "no such player");
        let pistol = 0x362c_337e;
        c.send_state(PlayerState { seq: 1, weapon: pistol, ..PlayerState::default() });
        until(|| handle.weapon(id) == Some(pistol));
        // The 64 bits a state can carry are kept whole; it is only their game's word.
        c.send_state(PlayerState { seq: 2, weapon: u64::MAX, ..PlayerState::default() });
        until(|| handle.weapon(id) == Some(u64::MAX));
        c.send_state(PlayerState { seq: 3, weapon: 0, ..PlayerState::default() });
        until(|| handle.weapon(id) == None);
        c.send_state(PlayerState { seq: 4, weapon: pistol, ..PlayerState::default() });
        until(|| handle.weapon(id) == Some(pistol));
        c.close();
        until(|| handle.player(id).is_none());
        assert_eq!(handle.weapon(id), None, "gone with the player");
    }

    /// A player's ping is the connection's own round trip in whole
    /// milliseconds: there once they are in, not for a stranger, gone with
    /// the player.
    #[test]
    fn the_ping_is_the_connections_round_trip() {
        let (_rt, server, addr) = serve();
        let handle = server.handle();
        let c = Client::connect(&addr, "slow", Identity::generate().unwrap()).unwrap();
        let id = id_of(&c);
        let ping = handle.ping(id).expect("a connected player has one");
        assert!(ping < 5000, "loopback: {ping}");
        assert_eq!(handle.ping(id + 1000), None, "no such player");
        c.close();
        until(|| handle.player(id).is_none());
        assert_eq!(handle.ping(id), None, "gone with the player");
    }

    /// Voice channels carry a talker to their members in the zone whatever
    /// the distance, once each, and to no one else.
    #[test]
    fn voice_channels_reach_far_members_of_the_zone() {
        let (_rt, server, addr) = serve();
        let handle = server.handle();
        let join = |name: &str, x: Option<f32>| {
            let c = Client::connect(&addr, name, Identity::generate().unwrap()).unwrap();
            let id = id_of(&c);
            if let Some(x) = x {
                c.send_state(PlayerState { seq: 1, pos: [x, 0.0, 0.0], ..PlayerState::default() });
                until(|| handle.player(id).is_some_and(|p| p.1.is_some()));
            }
            (c, id)
        };
        // Waits for `n` voice frames at `c` and gives them, 10 s at most.
        let hear = |c: &Client, n: usize| {
            let mut got = Vec::new();
            until(|| { got.extend(c.take_voice()); got.len() >= n });
            got
        };
        let ((talker, a), (near, n), (far, f)) = (join("a", Some(0.0)), join("near", Some(10.0)), join("far", Some(100.0)));
        let ((other_zone, z), (unplaced, u), (stranger, s)) =
            (join("zoned", Some(5.0)), join("unplaced", None), join("stranger", Some(100.0)));
        assert!(!handle.join_voice_channel(a, 1), "no voice policy, no channels");
        handle.set_voice_policy(server::VoicePolicy::new(8.0, 30.0, 60.0));
        until(|| handle.set_zone(z, 5));
        other_zone.send_state(PlayerState { seq: 2, pos: [5.0, 0.0, 0.0], ..PlayerState::default() });
        until(|| handle.zone(z) == Some(5) && handle.player(z).is_some_and(|p| p.1.is_some()));
        assert!(!handle.join_voice_channel(404, 1), "a player who is not here cannot join");
        for id in [a, f, z, u] {
            assert!(handle.join_voice_channel(id, 1));
        }
        assert!(handle.join_voice_channel(a, 1), "joining again is a no-op");

        // Nobody has said where `mute` is: they reach no one, channel or not.
        let (mute, m) = join("mute", None);
        assert!(handle.join_voice_channel(m, 1));
        mute.send_voice(1, vec![1]);
        talker.send_voice(2, vec![2]);
        let heard = hear(&far, 1);
        assert_eq!((heard.len(), heard[0].0, heard[0].1), (1, a, 2), "only the talker with a place is heard");

        // The channel reaches the far member and the near one (in range, not on it) alike.
        let heard = hear(&near, 1);
        assert_eq!((heard[0].0, heard[0].1), (a, 2));
        // The member in range who is on it too hears a frame once, not twice.
        assert!(handle.join_voice_channel(n, 1));
        talker.send_voice(3, vec![3]);
        talker.send_voice(4, vec![4]);
        assert_eq!(hear(&far, 2).iter().map(|v| v.1).collect::<Vec<_>>(), [3, 4]);
        assert_eq!(hear(&near, 2).iter().map(|v| v.1).collect::<Vec<_>>(), [3, 4]);
        // The other zone, the player with no place, the stranger off the channel and the talker hear nothing.
        assert!(other_zone.take_voice().is_empty() && unplaced.take_voice().is_empty());
        assert!(stranger.take_voice().is_empty() && talker.take_voice().is_empty());

        // Their range mode makes no difference to the channel.
        assert_eq!(handle.set_voice_mode(a, 0), Some(8.0));
        talker.send_voice(5, vec![5]);
        assert_eq!(hear(&far, 1)[0].1, 5);
        assert_eq!(hear(&near, 1)[0].1, 5, "10 m is out of whisper range, but they share the channel");

        // Leaving ends it, for that player only.
        assert!(handle.leave_voice_channel(f, 1) && !handle.leave_voice_channel(f, 1));
        assert!(!handle.leave_voice_channel(404, 1));
        talker.send_voice(6, vec![6]);
        assert_eq!(hear(&near, 1)[0].1, 6);
        assert!(far.take_voice().is_empty());
        assert!(handle.join_voice_channel(f, 1));

        // A player is on 8 channels at most; joining one they are on still works.
        for channel in 10..17 {
            assert!(handle.join_voice_channel(f, channel));
        }
        assert!(!handle.join_voice_channel(f, 17) && handle.join_voice_channel(f, 10));

        // Stopping or restarting voice clears every channel.
        handle.set_voice_policy(server::VoicePolicy::new(8.0, 30.0, 60.0));
        assert_eq!(handle.set_voice_mode(a, 1), Some(30.0));
        talker.send_voice(7, vec![7]);
        assert_eq!(hear(&near, 1)[0].1, 7);
        assert!(far.take_voice().is_empty(), "the channel was cleared");
        assert!(!handle.leave_voice_channel(f, 1));
        drop((mute, stranger, s));
    }

    /// Joins `name` at `x` (placed in the world once the server knows where).
    fn place(addr: &str, handle: &server::Handle, name: &str, x: f32) -> (Client, u32) {
        let c = Client::connect(addr, name, Identity::generate().unwrap()).unwrap();
        let id = id_of(&c);
        c.send_state(PlayerState {
            seq: 1,
            pos: [x, 0.0, 0.0],
            ..PlayerState::default()
        });
        until(|| handle.player(id).is_some_and(|p| p.1.is_some()));
        (c, id)
    }

    /// The numbers (`seq`) of the voice frames `c` hears, once `n` have come, 10 s at most.
    fn heard_seqs(c: &Client, n: usize) -> Vec<u32> {
        let mut got = Vec::new();
        until(|| {
            got.extend(c.take_voice().into_iter().map(|v| v.1));
            got.len() >= n
        });
        got
    }

    /// Each listener hears a frame as the channel that carried it to them: over the radio,
    /// over the phone, or plain for those only near. A game from before
    /// [`world::VOICE_EFFECTS`] hears the same frames, plain.
    #[test]
    fn a_listener_hears_a_frame_as_the_channel_that_carried_it() {
        use proto::VoiceEffect::{Phone as OverPhone, Radio as OverRadio};
        use server::VoiceHow::{Phone, Radio};
        let (_rt, server, addr) = serve();
        let handle = server.handle();
        handle.set_voice_policy(server::VoicePolicy::new(8.0, 30.0, 60.0));
        let ((a_client, a), (near, _), (net, n), (call, c)) = (
            place(&addr, &handle, "a", 0.0),
            place(&addr, &handle, "near a", 10.0),
            place(&addr, &handle, "on the net", 100.0),
            place(&addr, &handle, "on the call", 200.0),
        );
        let old = Client::connect_without_voice_effects(&addr, "old", Identity::generate().unwrap()).unwrap();
        let o = id_of(&old);
        old.send_state(PlayerState { seq: 1, pos: [300.0, 0.0, 0.0], ..PlayerState::default() });
        until(|| handle.player(o).is_some_and(|p| p.1.is_some()));
        assert!(handle.join_voice_channel_as(a, 1, Radio) && handle.join_voice_channel_as(n, 1, Radio));
        assert!(handle.join_voice_channel_as(a, 2, Phone) && handle.join_voice_channel_as(c, 2, Phone));
        assert!(handle.join_voice_channel_as(o, 2, Phone));
        let heard = |cl: &Client, n: usize| {
            let mut got = Vec::new();
            until(|| {
                got.extend(cl.take_voice().into_iter().map(|v| (v.1, v.4)));
                got.len() >= n
            });
            got
        };
        a_client.send_voice(1, vec![1]);
        a_client.send_voice_radio(2, vec![2]);
        assert_eq!(heard(&near, 2), [(1, None), (2, None)], "near only: plain");
        assert_eq!(heard(&net, 1), [(2, Some(OverRadio))]);
        assert_eq!(heard(&call, 2), [(1, Some(OverPhone)), (2, Some(OverPhone))], "a call hears without the key");
        assert_eq!(heard(&old, 2), [(1, None), (2, None)], "an older game on the call hears it plain");
        // The call hears its other members over the phone too, whatever their word on other channels.
        call.send_voice(3, vec![3]);
        assert_eq!(heard(&a_client, 1), [(3, Some(OverPhone))]);
        assert_eq!(heard(&old, 1), [(3, None)]);
        assert!(net.take_voice().is_empty() && near.take_voice().is_empty());
    }

    /// A radio channel carries a frame sent with the Radio key held and no
    /// other: a plain frame from a radio member goes near, as it did before
    /// there were words. A talk member's frames reach the channel either way,
    /// a listener's never, and everyone on a channel hears whatever the word.
    #[test]
    fn a_radio_channel_carries_a_frame_only_while_the_key_is_held() {
        let (_rt, server, addr) = serve();
        let handle = server.handle();
        handle.set_voice_policy(server::VoicePolicy::new(8.0, 30.0, 60.0));
        // Far apart (range 30 m), except the two pairs that are not.
        let ((a_client, a), (near, _), (far, f), (talk, t), (listen, l), (beside, b)) = (
            place(&addr, &handle, "a", 0.0),
            place(&addr, &handle, "near a", 10.0),
            place(&addr, &handle, "radio", 100.0),
            place(&addr, &handle, "talk", 200.0),
            place(&addr, &handle, "listen", 300.0),
            place(&addr, &handle, "beside listen", 305.0),
        );
        let (radio, plain) = (server::VoiceHow::Radio, server::VoiceHow::Talk);
        assert!(
            handle.join_voice_channel_as(a, 1, radio) && handle.join_voice_channel_as(f, 1, radio)
        );
        assert!(
            handle.join_voice_channel_as(t, 1, plain)
                && handle.join_voice_channel_as(l, 1, server::VoiceHow::Listen)
        );
        assert!(
            handle.join_voice_channel_as(b, 2, plain),
            "on another channel"
        );

        // Not holding the key: a plain frame from a radio member stays near (as an old client's would).
        // Holding it: the radio channel hears too, and so does every member of the channel, however it is on it.
        a_client.send_voice(1, vec![1]);
        a_client.send_voice_radio(2, vec![2]);
        assert_eq!(heard_seqs(&near, 2), [1, 2], "a near player hears both");
        for (who, c) in [("radio", &far), ("talk", &talk), ("listen", &listen)] {
            assert_eq!(
                heard_seqs(c, 1),
                [2],
                "{who} member hears only the radio frame"
            );
        }
        assert!(
            beside.take_voice().is_empty(),
            "not on the channel, not near"
        );

        // A talk member's plain frames reach the channel. With no radio channel of their own, a
        // frame sent with the key held is dropped (a client is told when its key is live, a moment late
        // when a script changes it often), so the key never opens the microphone to those near.
        talk.send_voice(3, vec![3]);
        talk.send_voice_radio(4, vec![4]);
        talk.send_voice(5, vec![5]);
        for (who, c) in [("a", &a_client), ("radio", &far), ("listen", &listen)] {
            assert_eq!(
                heard_seqs(c, 2),
                [3, 5],
                "{who} hears a talk member, not the radio frame"
            );
        }
        assert!(near.take_voice().is_empty() && beside.take_voice().is_empty());

        // A listener's frames never reach the channel, key or no key; those near still hear.
        listen.send_voice(6, vec![6]);
        listen.send_voice_radio(7, vec![7]);
        listen.send_voice(8, vec![8]);
        assert_eq!(
            heard_seqs(&beside, 2),
            [6, 8],
            "the frame with the key held is dropped: a listener has no radio"
        );
        for c in [&a_client, &far, &talk, &near] {
            assert!(c.take_voice().is_empty(), "a listener reaches no one far");
        }

        // The word can change: a radio member made a talker reaches the channel with plain frames.
        assert!(handle.join_voice_channel_as(a, 1, plain));
        a_client.send_voice(9, vec![9]);
        assert_eq!(heard_seqs(&far, 1), [9]);
        assert_eq!(heard_seqs(&talk, 1), [9]);
    }

    /// Two Radio keys, a net each: a frame sent with the second key reaches the `radio2`
    /// channels and the talk ones and never a `radio` channel, and the first key's frame the
    /// other way round. A plain frame from the same player reaches neither, only those near.
    #[test]
    fn each_radio_key_reaches_only_its_own_channels() {
        use server::VoiceHow::{Listen, Radio, Radio2, Talk};
        let (_rt, server, addr) = serve();
        let handle = server.handle();
        handle.set_voice_policy(server::VoicePolicy::new(8.0, 30.0, 60.0));
        // Far apart (range 30 m): only the channels bring them together.
        let ((driver, d), (crew, c), (site, s), (both, b), (quiet, q), (alone, _)) = (
            place(&addr, &handle, "driver", 0.0),
            place(&addr, &handle, "crew", 100.0),
            place(&addr, &handle, "site", 200.0),
            place(&addr, &handle, "both", 300.0),
            place(&addr, &handle, "quiet", 400.0),
            place(&addr, &handle, "alone", 500.0),
        );
        for (who, channel, how) in [
            (d, 1, Radio),
            (d, 2, Radio2),
            (d, 3, Listen),
            (c, 1, Talk),
            (s, 2, Talk),
            (b, 1, Listen),
            (b, 2, Listen),
            (q, 3, Talk),
        ] {
            assert!(handle.join_voice_channel_as(who, channel, how));
        }
        driver.send_voice_radio(1, vec![1]);
        driver.send_voice_radio2(2, vec![2]);
        driver.send_voice(3, vec![3]);
        assert_eq!(
            heard_seqs(&crew, 1),
            [1],
            "the crew net hears the first key only"
        );
        assert_eq!(
            heard_seqs(&site, 1),
            [2],
            "the site net hears the second key only"
        );
        assert_eq!(
            heard_seqs(&both, 2),
            [1, 2],
            "a member of both hears each key's frame"
        );
        // Everyone on a channel hears whatever their word; the listen-only channel no key opens.
        assert!(quiet.take_voice().is_empty() && alone.take_voice().is_empty());
        // The plain frame reached only those near, and nobody was near.
        for c in [&crew, &site, &both, &quiet, &alone] {
            assert!(c.take_voice().is_empty(), "no plain frame goes far");
        }
        // A talk member's frames reach their net with either key or none, and a key they have no
        // channel for is dropped: it never opens the microphone to those near.
        crew.send_voice_radio2(4, vec![4]);
        crew.send_voice_radio(6, vec![6]);
        crew.send_voice(5, vec![5]);
        assert_eq!(
            heard_seqs(&driver, 1),
            [5],
            "a frame with a key the player has no channel for is dropped"
        );
        assert_eq!(heard_seqs(&both, 1), [5]);
        assert!(
            site.take_voice().is_empty()
                && driver.take_voice().is_empty()
                && both.take_voice().is_empty()
        );
    }

    /// A game from before the second key never takes its bit, so it is not told of a `radio2`
    /// channel, cannot send the new tag, and still has the first key as it was.
    #[test]
    fn a_game_from_before_the_second_key_works_as_it_did() {
        use server::VoiceHow::{Radio, Radio2, Talk};
        let (_rt, server, addr) = serve();
        let handle = server.handle();
        handle.set_voice_policy(server::VoicePolicy::new(8.0, 30.0, 60.0));
        let old =
            Client::connect_without_radio2(&addr, "old", Identity::generate().unwrap()).unwrap();
        let o = id_of(&old);
        old.send_state(PlayerState {
            seq: 1,
            pos: [0.0, 0.0, 0.0],
            ..PlayerState::default()
        });
        until(|| handle.player(o).is_some_and(|p| p.1.is_some()));
        assert!(
            old.radio_voice() && !old.radio2_voice(),
            "it has the first key and not the second"
        );
        let (far, f) = place(&addr, &handle, "far", 100.0);
        assert!(
            handle.join_voice_channel_as(f, 1, Talk) && handle.join_voice_channel_as(f, 2, Talk)
        );
        // A radio2 channel is no radio to it: nothing is told, and its frames with the second key never leave.
        assert!(handle.join_voice_channel_as(o, 2, Radio2));
        old.send_voice_radio2(1, vec![1]);
        assert!(handle.join_voice_channel_as(o, 1, Radio));
        old.send_voice_radio(2, vec![2]);
        assert_eq!(
            heard_seqs(&far, 1),
            [2],
            "the first key works, the second sent nothing"
        );
        let mut told = Vec::new();
        until(|| {
            for e in old.events() {
                if let Event::Script { name, args } = e
                    && name == server::VOICE_RADIO_EVENT
                {
                    told.push(
                        args.iter()
                            .map(|a| a.as_bool().unwrap())
                            .collect::<Vec<_>>(),
                    );
                }
            }
            told.last().is_some_and(|t| t[0])
        });
        assert!(
            told.iter().all(|t| t.get(1) == Some(&false)),
            "never told it has a radio2 channel: {told:?}"
        );
        assert!(far.take_voice().is_empty());
    }

    /// A player is told, in the one event, whether each key is live: the first argument is the
    /// first key and is what a game from before the second key reads; the second is the second key.
    #[test]
    fn the_server_tells_a_player_when_each_radio_key_is_live() {
        use server::VoiceHow::{Listen, Radio, Radio2, Talk};
        let (_rt, server, addr) = serve();
        let handle = server.handle();
        handle.set_voice_policy(server::VoicePolicy::new(8.0, 30.0, 60.0));
        let (client, a) = place(&addr, &handle, "a", 0.0);
        let settle = |last: [bool; 2]| {
            let mut told = Vec::new();
            until(|| {
                for e in client.events() {
                    if let Event::Script { name, args } = e
                        && name == server::VOICE_RADIO_EVENT
                    {
                        assert_eq!(args.len(), 2, "both keys, always");
                        told.push([args[0].as_bool().unwrap(), args[1].as_bool().unwrap()]);
                    }
                }
                told.last() == Some(&last)
            });
            told
        };
        // A talk or listen entry is neither radio.
        assert!(
            handle.join_voice_channel_as(a, 1, Talk) && handle.join_voice_channel_as(a, 2, Listen)
        );
        assert!(handle.join_voice_channel_as(a, 3, Radio2));
        assert_eq!(
            settle([false, true]),
            [[false, true]],
            "only the second key, told at once"
        );
        assert!(handle.join_voice_channel_as(a, 4, Radio));
        assert_eq!(settle([true, true]).last(), Some(&[true, true]));
        assert!(handle.leave_voice_channel(a, 3));
        assert_eq!(
            settle([true, false]).last(),
            Some(&[true, false]),
            "the second ends, the first stays"
        );
        assert!(handle.join_voice_channel_as(a, 4, Radio2));
        assert_eq!(
            settle([false, true]).last(),
            Some(&[false, true]),
            "one channel changing word moves a key to the other"
        );
        assert!(handle.leave_voice_channel(a, 4));
        assert_eq!(
            settle([false, false]).last(),
            Some(&[false, false]),
            "leaving"
        );
    }

    /// The server tells a player when they have a radio channel and when
    /// they have none, which is when their Radio key starts and stops doing
    /// anything: not for a talk or listen entry, and on every way a radio
    /// entry ends. A script that changes the word over and over is told about
    /// in a message or two, the last state being what the player is told.
    #[test]
    fn the_server_tells_a_player_when_the_radio_key_is_live() {
        let (_rt, server, addr) = serve();
        let handle = server.handle();
        let policy = server::VoicePolicy::new(8.0, 30.0, 60.0);
        handle.set_voice_policy(policy);
        let (client, a) = place(&addr, &handle, "a", 0.0);
        let (radio, plain, listen) = (
            server::VoiceHow::Radio,
            server::VoiceHow::Talk,
            server::VoiceHow::Listen,
        );
        // Waits for the last thing the server says of the radio to be `last`, and gives all it said.
        let settle = |last: bool| {
            let mut told = Vec::new();
            until(|| {
                for e in client.events() {
                    if let Event::Script { name, args } = e
                        && name == server::VOICE_RADIO_EVENT
                    {
                        told.push(args[0].as_bool().unwrap());
                    }
                }
                told.last() == Some(&last)
            });
            told
        };
        assert!(
            !handle.join_voice_channel_as(404, 1, radio),
            "a player who is not here"
        );
        // A talk or a listen entry is no radio.
        assert!(
            handle.join_voice_channel_as(a, 1, plain) && handle.join_voice_channel_as(a, 2, listen)
        );
        assert!(handle.join_voice_channel_as(a, 3, radio));
        assert_eq!(
            settle(true),
            [true],
            "told at once the first time, and not for the others"
        );
        // Still on one: nothing to say. Then the word of the last one changes again and again.
        assert!(
            handle.join_voice_channel_as(a, 4, radio) && handle.join_voice_channel_as(a, 3, radio)
        );
        assert!(handle.leave_voice_channel(a, 3));
        for _ in 0..50 {
            assert!(
                handle.join_voice_channel_as(a, 4, plain)
                    && handle.join_voice_channel_as(a, 4, radio)
            );
        }
        assert!(handle.join_voice_channel_as(a, 4, plain));
        let told = settle(false);
        assert!(
            told.len() <= 2,
            "fifty changes were not fifty messages: {told:?}"
        );
        // Every way a radio entry ends.
        assert!(handle.join_voice_channel_as(a, 5, radio));
        assert_eq!(settle(true).last(), Some(&true));
        assert!(handle.leave_voice_channel(a, 5));
        assert_eq!(settle(false).last(), Some(&false), "leaving");
        assert!(handle.join_voice_channel_as(a, 5, radio));
        assert_eq!(settle(true).last(), Some(&true));
        handle.set_voice_policy(policy);
        assert_eq!(
            settle(false).last(),
            Some(&false),
            "the voice resource restarted"
        );
        assert!(handle.join_voice_channel_as(a, 5, radio));
        assert_eq!(settle(true).last(), Some(&true));
        handle.set_voice_policy(None);
        assert_eq!(settle(false).last(), Some(&false), "it stopped");
        assert!(
            !handle.join_voice_channel_as(a, 5, radio),
            "with no policy there are no channels"
        );
    }

    /// Reliable messages stay whole while datagrams pour in both ways: the
    /// streams' readers must not be dropped mid-message by `select!` (once
    /// they were, and a body was read as a length: "a message of 578036347
    /// bytes").
    #[test]
    fn events_survive_a_flood_of_states() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = server::ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, event_limit: None, ..Default::default() };
        let server = rt.block_on(server::start(options, |_| {})).unwrap();
        let handle = server.handle();
        let addr = server.addr.to_string();
        let a = Client::connect(&addr, "alice", Identity::generate().unwrap()).unwrap();
        let ia = wait_for(&a, |v| v.id.is_some()).id.unwrap();
        let text = "a line long enough to span more than one read of the stream ".repeat(20);
        let mut got = 0;
        let count = |a: &Client| a.events().iter().filter(|e| matches!(e, Event::Script { name, args } if name == "flood" && args[0] == text.as_str())).count();
        for i in 0..300u32 {
            a.send_state(PlayerState { seq: i, ..PlayerState::default() });
            if i % 3 == 0 {
                handle.emit(server::Target::Player(ia), "flood", vec![text.clone().into()]);
            }
            got += count(&a);
            std::thread::sleep(Duration::from_millis(2));
        }
        let until = Instant::now() + Duration::from_secs(5);
        while got < 100 && Instant::now() < until {
            got += count(&a);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(got, 100, "every event came, whole");
        drop((a, server));
    }

    /// The server's scripts as a test sees them: what they were told.
    #[derive(Default)]
    struct Told(std::sync::Mutex<Vec<String>>);

    impl server::Scripts for Told {
        fn joined(&self, p: &PlayerInfo) {
            self.0.lock().unwrap().push(format!("joined {}", p.name));
        }
        fn left(&self, p: &PlayerInfo, reason: &'static str) {
            self.0.lock().unwrap().push(format!("left {} {reason}", p.name));
        }
        fn event(&self, from: u32, name: String, args: Vec<serde_json::Value>) {
            self.0.lock().unwrap().push(format!("event {from} {name} {}", serde_json::Value::Array(args)));
        }
        fn command(&self, from: u32, line: String) {
            self.0.lock().unwrap().push(format!("command {from} {line}"));
        }
    }

    /// Scripts that let joining players in, refuse them, or hold them until
    /// the test answers.
    #[derive(Default)]
    struct Door {
        asked: std::sync::Mutex<Vec<server::Joining>>,
        held: std::sync::Mutex<Vec<tokio::sync::oneshot::Sender<Result<(), String>>>>,
        /// How each attempt ended: `(attempt, Some(name))` in, `(attempt, None)` not.
        ended: std::sync::Mutex<Vec<(u32, Option<String>)>>,
    }

    impl server::Scripts for Door {
        fn connecting(&self, who: server::Joining, verdict: tokio::sync::oneshot::Sender<Result<(), String>>) {
            match who.name.as_str() {
                "mallory" => { let _ = verdict.send(Err("not on the list".into())); }
                "bob" => self.held.lock().unwrap().push(verdict),
                _ => { let _ = verdict.send(Ok(())); }
            }
            self.asked.lock().unwrap().push(who);
        }
        fn joined_after(&self, p: &PlayerInfo, attempt: Option<u32>) {
            self.ended.lock().unwrap().push((attempt.unwrap_or(0), Some(p.name.clone())));
        }
        fn connect_ended(&self, attempt: u32) {
            self.ended.lock().unwrap().push((attempt, None));
        }
        fn joined(&self, _: &PlayerInfo) {}
        fn left(&self, _: &PlayerInfo, _: &'static str) {}
        fn event(&self, _: u32, _: String, _: Vec<serde_json::Value>) {}
        fn command(&self, _: u32, _: String) {}
    }

    /// The server's scripts are asked about each joining player, with their
    /// proven key, before they are let in: they may refuse them with a reason,
    /// or hold them until they answer.
    #[test]
    fn scripts_decide_who_comes_in() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = server::ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
        let server = rt.block_on(server::start(options, |_| {})).unwrap();
        let door = std::sync::Arc::new(Door::default());
        server.set_scripts(door.clone());
        let addr = server.addr.to_string();

        let alice_id = Identity::generate().unwrap();
        let alice_key = alice_id.public_hex();
        let alice = Client::connect(&addr, "alice", alice_id).unwrap();
        assert!(wait_for(&alice, |v| v.id.is_some()).id.is_some(), "alice is let in");
        let asked = door.asked.lock().unwrap().clone();
        assert_eq!(asked, vec![server::Joining { attempt: 1, name: "alice".into(), key: Some(alice_key), fluxer: None }]);

        let mallory = Client::connect(&addr, "mallory", Identity::generate().unwrap()).unwrap();
        let refused = event(&mallory, |e| matches!(e, Event::Refused(_)));
        assert_eq!(refused, Some(Event::Refused("not on the list".into())));
        assert!(mallory.view().id.is_none());

        let bob = Client::connect(&addr, "bob", Identity::generate().unwrap()).unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while door.held.lock().unwrap().is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(300));
        assert!(bob.view().id.is_none(), "bob waits for the answer");
        let verdict = door.held.lock().unwrap().pop().expect("bob was held");
        verdict.send(Ok(())).unwrap();
        assert!(wait_for(&bob, |v| v.id.is_some()).id.is_some(), "bob is let in once answered");
        assert_eq!(server.players().len(), 2);
        // Held again, then gone before the answer: that attempt ends too.
        let carol = Client::connect(&addr, "bob", Identity::generate().unwrap()).unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while door.held.lock().unwrap().is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        // Its game is gone without a word: the server stops waiting after
        // CONNECTING_WAIT at the latest.
        carol.close();
        let until = Instant::now() + server::CONNECTING_WAIT + Duration::from_secs(3);
        while door.ended.lock().unwrap().len() < 4 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        // Each attempt ended once, the right way, under its own number.
        let mut ended = door.ended.lock().unwrap().clone();
        ended.sort();
        assert_eq!(ended, [(1, Some("alice".into())), (2, None), (3, Some("bob".into())), (4, None)]);
        drop((alice, mallory, bob, server));
    }

    /// Resources: a player is told which to run at the welcome, fetches
    /// the bundle, hears of changes; events and commands reach the
    /// server's scripts, which hear of joins and leaves; too many events
    /// are dropped with a notice.
    #[test]
    fn resources_and_events_reach_both_sides() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let limit = server::Limit { burst: 5.0, every: Duration::from_secs(10) };
        let options = server::ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, event_limit: Some(limit), ..Default::default() };
        let server = rt.block_on(server::start(options, |_| {})).unwrap();
        let told = std::sync::Arc::new(Told::default());
        server.set_scripts(told.clone());
        let handle = server.handle();
        let mut files = std::collections::BTreeMap::new();
        files.insert("client.luau".to_owned(), "print('hi')".to_owned());
        let bundle = Bundle::new("chat", vec!["client.luau".into()], files);
        handle.start_resource(bundle.clone());

        let a = Client::connect(
            &server.addr.to_string(),
            "alice",
            Identity::generate().unwrap(),
        )
        .unwrap();
        let ia = wait_for(&a, |v| v.id.is_some()).id.unwrap();
        let events = |c: &Client, ms: u64| {
            let until = Instant::now() + Duration::from_millis(ms);
            let mut out = Vec::new();
            while Instant::now() < until {
                out.extend(c.events());
                std::thread::sleep(Duration::from_millis(10));
            }
            out
        };
        let e = events(&a, 300);
        assert!(e.contains(&Event::Resources(vec![bundle.reference()])), "{e:?}");
        a.fetch("chat");
        a.fetch("nothing");
        let e = events(&a, 300);
        assert!(e.contains(&Event::Bundle(bundle.clone())));
        assert!(e.iter().any(|e| matches!(e, Event::Notice(t) if t.contains("nothing"))));

        // The same files come a few times, however often they are asked for;
        // changed files come again.
        let bundles = |e: &[Event], b: &Bundle| e.iter().filter(|e| matches!(e, Event::Bundle(x) if x == b)).count();
        for _ in 0..200 {
            a.fetch("chat");
        }
        assert_eq!(bundles(&events(&a, 600), &bundle) + 1, usize::from(server::MAX_SAME_RESOURCE));
        let long = "n".repeat(5000);
        a.fetch(&long);
        assert!(events(&a, 300).iter().any(|e| matches!(e, Event::Notice(t) if t.contains("nnn") && t.len() < 100)));

        a.emit("chat:message", vec!["hello".into()]);
        a.command("me waves");
        handle.emit(server::Target::All, "chat:add", vec![serde_json::json!({"text": "hi all"})]);
        let e = events(&a, 300);
        assert!(e.contains(&Event::Script { name: "chat:add".into(), args: vec![serde_json::json!({"text": "hi all"})] }));
        assert_eq!(
            *told.0.lock().unwrap(),
            vec!["joined alice".to_owned(), format!(r#"event {ia} chat:message ["hello"]"#), format!("command {ia} me waves")]
        );

        // Past the limit (5 at once, one more each 10 s): dropped, told.
        for i in 0..10 {
            a.emit("spam", vec![i.into()]);
        }
        let e = events(&a, 300);
        assert!(e.iter().any(|e| matches!(e, Event::Notice(t) if t.contains("too much"))), "{e:?}");
        let spam = told.0.lock().unwrap().iter().filter(|l| l.contains("spam")).count();
        assert_eq!(spam, 3, "5 at once, 2 used before");

        // A big one comes whole too, and the rest is not held up by it.
        let mut files = std::collections::BTreeMap::new();
        files.insert("big.txt".to_owned(), "x\n".repeat(crate::proto::MAX_INLINE_BUNDLE));
        let big = Bundle::new("big", vec![], files);
        handle.start_resource(big.clone());
        a.fetch("big");
        let mut e = Vec::new();
        for _ in 0..20 {
            e.extend(events(&a, 100));
            if e.iter().any(|e| matches!(e, Event::Bundle(_))) { break; }
        }
        assert!(e.iter().any(|e| matches!(e, Event::Bundle(b) if *b == big && b.is_whole())));
        handle.stop_resource("big");
        events(&a, 100);

        // A resource with files for older games: this game gets the whole one, an older game the
        // legacy one, each told and fetched its own.
        let mut lf = std::collections::BTreeMap::new();
        lf.insert("client.luau".to_owned(), "print('old')".to_owned());
        let legacy = Bundle::new("big", vec!["client.luau".into()], lf);
        handle.start_resource_with_legacy(big.clone(), Some(legacy.clone()));
        let old = Client::connect_without_big_bundles(&server.addr.to_string(), "old", Identity::generate().unwrap()).unwrap();
        let e = events(&a, 300);
        assert!(e.contains(&Event::Started(big.reference())), "{e:?}");
        let mut seen = Vec::new();
        for _ in 0..20 {
            seen.extend(events(&old, 100));
            if !seen.is_empty() { break; }
        }
        old.fetch("big");
        for _ in 0..20 {
            seen.extend(events(&old, 100));
            if seen.iter().any(|e| matches!(e, Event::Bundle(_))) { break; }
        }
        assert!(seen.iter().any(|e| matches!(e, Event::Bundle(b) if *b == legacy)), "{seen:?}");
        assert!(seen.iter().any(|e| matches!(e, Event::Resources(r) if r.contains(&legacy.reference()))), "{seen:?}");
        assert!(!seen.iter().any(|e| matches!(e, Event::Bundle(b) if *b == big)));
        old.close();
        handle.stop_resource("big");
        events(&a, 100);

        // Key support is independent of whether the client accepts large bundles.
        let keyless = Bundle::new("keys", vec![], Default::default());
        let keyed = Bundle::new("keys", vec![], [("models/key.model.json".into(), "{}".into())].into());
        handle.start_resource_variants(keyed.clone(), None, Some(keyless.clone()));
        let join = |name, bits| Client::connect_with_mod_bits(&server.addr.to_string(), name, Identity::generate().unwrap(), Some(bits)).unwrap();
        let old = join("keyless", world::BIG_BUNDLES);
        let new = join("keyed", world::KEYED_MODELS);
        for (peer, expected, other) in [(&old, &keyless, &keyed), (&new, &keyed, &keyless)] {
            let mut seen = events(peer, 300);
            peer.fetch("keys");
            for _ in 0..20 {
                seen.extend(events(peer, 100));
                if seen.iter().any(|e| matches!(e, Event::Bundle(_))) { break; }
            }
            assert!(seen.iter().any(|e| matches!(e, Event::Resources(r) if r.contains(&expected.reference()))), "{seen:?}");
            assert!(seen.iter().any(|e| matches!(e, Event::Bundle(b) if b.hash == expected.hash)), "{seen:?}");
            assert!(!seen.iter().any(|e| matches!(e, Event::Bundle(b) if b.hash == other.hash)), "{seen:?}");
        }
        old.close();
        new.close();
        handle.stop_resource("keys");
        events(&a, 100);

        // A changed resource and a stopped one reach those in.
        let mut files = bundle.files.clone();
        files.insert("client.luau".into(), "print('changed')".into());
        let changed = Bundle::new("chat", bundle.scripts.clone(), files);
        handle.start_resource(changed.clone());
        handle.start_resource(changed.clone());
        handle.stop_resource("chat");
        let e = events(&a, 300);
        let started: Vec<&Event> = e.iter().filter(|e| matches!(e, Event::Started(_))).collect();
        assert_eq!(started, vec![&Event::Started(changed.reference())], "once: the same files again change nothing");
        assert!(e.contains(&Event::Stopped("chat".into())));
        handle.start_resource(changed.clone());
        a.fetch("chat");
        assert_eq!(bundles(&events(&a, 300), &changed), 1);

        a.close();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(told.0.lock().unwrap().last().map(String::as_str), Some("left alice quit"));

        // Scripts hear why: kicked, or the server stopping.
        let b = Client::connect(&server.addr.to_string(), "bob", Identity::generate().unwrap()).unwrap();
        let ib = wait_for(&b, |v| v.id.is_some()).id.unwrap();
        assert!(handle.kick(ib, "test"));
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(told.0.lock().unwrap().last().map(String::as_str), Some("left bob kicked"));
        let c = Client::connect(&server.addr.to_string(), "carol", Identity::generate().unwrap()).unwrap();
        wait_for(&c, |v| v.id.is_some());
        let mut server = server;
        assert!(rt.block_on(server.goodbye()));
        assert_eq!(told.0.lock().unwrap().last().map(String::as_str), Some("left carol stopped"));
        drop((b, c, server));
    }

    #[test]
    fn large_model_packs_are_negotiated_on_join_restart_and_fetch() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = server::ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default()
        };
        let server = rt.block_on(server::start(options, |_| {})).unwrap();
        let handle = server.handle();
        let old_bits = world::BIG_BUNDLES | world::KEYED_MODELS;
        let connect = |name, bits| Client::connect_with_mod_bits(
            &server.addr.to_string(), name, Identity::generate().unwrap(), Some(bits),
        ).unwrap();
        let map = "maps/city.map.json";
        let compatible = Bundle::new("city", vec![], [(map.into(), "{}".into())].into());
        let mut files = compatible.files.clone();
        for i in 0..17 { files.insert(format!("models/{i}.model.json"), "{}".into()); }
        let large = Bundle::new("city", vec![], files);
        let collect = |c: &Client, until: &dyn Fn(&Event) -> bool| {
            let end = Instant::now() + Duration::from_secs(4);
            let mut got = Vec::new();
            while Instant::now() < end {
                got.extend(c.events());
                if got.iter().any(until) { break; }
                std::thread::sleep(Duration::from_millis(10));
            }
            got
        };
        let refusal = |e: &Event| matches!(e, Event::Notice(t) if t.contains("city") && t.contains("update"));
        handle.start_resource(compatible.clone());
        let old = connect("previous", old_bits);
        let original = collect(&old, &|e| matches!(e, Event::Resources(_)));
        assert!(original.contains(&Event::Resources(vec![compatible.reference()])), "{original:?}");
        handle.start_resource_for_packs(large.clone(), None, None, true);
        let changed = collect(&old, &refusal);
        assert!(changed.contains(&Event::Stopped("city".into())), "{changed:?}");
        assert!(changed.iter().any(refusal), "{changed:?}");
        assert!(!changed.contains(&Event::Started(large.reference())));
        let joining_old = connect("older", old_bits);
        let denied = collect(&joining_old, &refusal);
        assert!(denied.contains(&Event::Resources(vec![])) && denied.iter().any(refusal), "{denied:?}");
        old.fetch("city");
        let denied_fetch = collect(&old, &|e| matches!(e, Event::Notice(t) if t.contains("city")));
        assert!(denied_fetch.iter().any(|e| matches!(e, Event::Notice(t) if t.contains("city"))), "{denied_fetch:?}");
        assert!(!denied_fetch.iter().any(|e| matches!(e, Event::Bundle(_))));
        let new = connect("current", old_bits | world::LARGE_MODEL_PACKS);
        let offered = collect(&new, &|e| matches!(e, Event::Resources(_)));
        assert!(offered.contains(&Event::Resources(vec![large.reference()])), "{offered:?}");
        new.fetch("city");
        let fetched = collect(&new, &|e| matches!(e, Event::Bundle(_)));
        assert!(fetched.contains(&Event::Bundle(large.clone())) && large.files.contains_key(map), "{fetched:?}");
        handle.start_resource(compatible.clone());
        let restored = collect(&old, &|e| matches!(e, Event::Started(_)));
        assert!(restored.contains(&Event::Started(compatible.reference())), "{restored:?}");
    }

    /// A player whose game crashed or reloaded sixm comes back with the same
    /// key before the old connection timed out: the new one takes over with
    /// the same id, and the others never see it leave. Gone and back later,
    /// the key still gets its id; a new key gets a new one.
    #[test]
    fn the_same_key_keeps_its_id() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = server::ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
        let server = rt.block_on(server::start(options, |_| {})).unwrap();
        let addr = server.addr.to_string();
        let watcher = Client::connect(&addr, "w", Identity::generate().unwrap()).unwrap();
        let id = Identity::generate().unwrap();
        let bytes = id_bytes(&id);
        let a = Client::connect(&addr, "a", id).unwrap();
        let first = wait_for(&a, |v| v.id.is_some()).id.unwrap();
        wait_for(&watcher, |v| v.players.contains_key(&first));
        let b = Client::connect(&addr, "a", Identity::from_pkcs8(&bytes).unwrap()).unwrap();
        let second = wait_for(&b, |v| v.id.is_some()).id.expect("the same key got back in");
        assert_eq!(first, second, "the same id");
        let v = wait_for(&a, |v| v.status.starts_with("not connected"));
        assert!(v.status.starts_with("not connected"), "the old connection was closed: {}", v.status);
        std::thread::sleep(Duration::from_millis(500));
        assert!(!watcher.events().iter().any(|e| matches!(e, Event::Left(_))), "no one left");
        assert_eq!(watcher.view().players.keys().copied().collect::<Vec<_>>(), vec![first]);
        // Gone for good, then back: still the same id.
        b.close();
        assert_eq!(event(&watcher, |e| matches!(e, Event::Left(_))), Some(Event::Left(first)));
        let c = Client::connect(&addr, "a", Identity::from_pkcs8(&bytes).unwrap()).unwrap();
        assert_eq!(wait_for(&c, |v| v.id.is_some()).id, Some(first));
        let other = Client::connect(&addr, "o", Identity::generate().unwrap()).unwrap();
        let oid = wait_for(&other, |v| v.id.is_some()).id.unwrap();
        assert!(oid != first && oid != id_of(&watcher));
        drop((a, c, other, watcher, server));
    }

    /// Joined from the list, a game checks the server's certificate: the
    /// listed fingerprint gets in, another is refused.
    #[test]
    fn a_pinned_join_checks_the_certificate() {
        let (_rt, server, addr) = serve();
        let good = Client::connect_pinned(&addr, "a", Identity::generate().unwrap(), Some(&server.fingerprint.to_uppercase())).unwrap();
        assert!(wait_for(&good, |v| v.id.is_some()).id.is_some(), "the listed certificate got in");
        let bad = Client::connect_pinned(&addr, "b", Identity::generate().unwrap(), Some(&"00".repeat(32))).unwrap();
        let v = wait_for(&bad, |v| v.status.starts_with("not connected"));
        assert!(v.id.is_none() && v.status.starts_with("not connected"), "another certificate was refused: {}", v.status);
        drop((good, bad, server));
    }

    /// Joined by address alone, a game still knows which server it is on:
    /// the fingerprint of the certificate it was shown.
    #[test]
    fn a_join_names_the_server_it_reached() {
        let (_rt, server, addr) = serve();
        let c = Client::connect(&addr, "a", Identity::generate().unwrap()).unwrap();
        let v = wait_for(&c, |v| v.id.is_some());
        assert_eq!(v.server.as_deref(), Some(server.fingerprint.as_str()));
        drop((c, server));
    }

    /// Away for a moment (sixm reloading), then back with the same key: the
    /// same id, and no one saw a leave.
    #[test]
    fn away_for_a_moment_is_not_a_leave() {
        let (_rt, server, addr) = serve();
        let watcher = Client::connect(&addr, "w", Identity::generate().unwrap()).unwrap();
        let id = Identity::generate().unwrap();
        let bytes = id_bytes(&id);
        let a = Client::connect(&addr, "a", id).unwrap();
        let first = wait_for(&a, |v| v.id.is_some()).id.unwrap();
        wait_for(&watcher, |v| v.players.contains_key(&first));
        a.close_for_now();
        std::thread::sleep(Duration::from_millis(1500));
        let b = Client::connect(&addr, "a", Identity::from_pkcs8(&bytes).unwrap()).unwrap();
        assert_eq!(wait_for(&b, |v| v.id.is_some()).id, Some(first));
        std::thread::sleep(Duration::from_millis(500));
        assert!(!watcher.events().iter().any(|e| matches!(e, Event::Left(_))), "no one left");
        assert!(watcher.view().players.contains_key(&first));
        drop((b, watcher, server));
    }

    /// The game ends: the server hears why at once, not "timed out" after 15 s,
    /// and the others see them leave.
    #[test]
    fn a_game_that_ends_says_why() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = server::ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
        let said = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = said.clone();
        let server = rt.block_on(server::start(options, move |l| log.lock().unwrap().push(l.to_owned()))).unwrap();
        let addr = server.addr.to_string();
        let watcher = Client::connect(&addr, "w", Identity::generate().unwrap()).unwrap();
        wait_for(&watcher, |v| v.id.is_some());
        for (code, why) in [(Some(0), "closed the game"), (Some(0xC000_0005), "the game crashed (c0000005)"), (Some(0x887A_0005), "the graphics card stopped (887a0005)"), (None, "said bye")] {
            let c = Client::connect(&addr, "c", Identity::generate().unwrap()).unwrap();
            let id = wait_for(&c, |v| v.id.is_some()).id.unwrap();
            wait_for(&watcher, |v| v.players.contains_key(&id));
            let began = Instant::now();
            assert!(c.farewell().say(code, Duration::from_secs(2)), "the server had it");
            assert!(began.elapsed() < Duration::from_secs(1), "at once");
            wait_for(&watcher, |v| !v.players.contains_key(&id));
            let until = Instant::now() + Duration::from_secs(2);
            while !said.lock().unwrap().iter().any(|l| l.ends_with(&format!("#{id} c out: {why}"))) {
                assert!(Instant::now() < until, "{why}: {:?}", said.lock().unwrap());
                std::thread::sleep(Duration::from_millis(10));
            }
            // Over now: asking again does not hold the game up.
            let began = Instant::now();
            let _ = c.farewell().say(code, Duration::from_secs(2));
            assert!(began.elapsed() < Duration::from_secs(1));
        }
        drop((watcher, server));
    }

    /// Clients and servers before and after the exit code understand each other.
    #[test]
    fn a_goodbye_is_read_with_or_without_a_code() {
        let read = |t: &str| serde_json::from_str::<proto::ClientMsg>(t).unwrap();
        assert_eq!(read(r#"{"t":"bye"}"#), proto::ClientMsg::Bye { code: None });
        assert_eq!(read(r#"{"t":"bye","code":5}"#), proto::ClientMsg::Bye { code: Some(5) });
        assert_eq!(serde_json::to_string(&proto::ClientMsg::Bye { code: None }).unwrap(), r#"{"t":"bye"}"#);
        // What servers before build 169 read it as.
        #[derive(serde::Deserialize, Debug, PartialEq)]
        #[serde(tag = "t", rename_all = "snake_case")]
        enum Old { Bye }
        assert_eq!(serde_json::from_str::<Old>(r#"{"t":"bye","code":5}"#).unwrap(), Old::Bye);
    }

    /// A server in one's own home, joined from the list: its internet address
    /// leads nowhere from inside, and the join works all the same.
    #[test]
    fn ones_own_server_is_joined_from_the_list() {
        let (rt, server, addr) = serve();
        let port = addr.rsplit_once(':').unwrap().1.parse().unwrap();
        let about = nearby::About::default();
        about.set(&[(list::Listing { name: "mine".into(), fingerprint: server.fingerprint.clone(), ..Default::default() }, "k".into())], port);
        about.known_as("192.0.2.50:30120");
        assert!(rt.block_on(nearby::answer(std::net::Ipv4Addr::LOCALHOST.into(), about)));
        // 192.0.2.0/24 is for documentation: no one is ever there.
        let began = Instant::now();
        let listed = Client::connect_pinned("192.0.2.50:30120", "host", Identity::generate().unwrap(), Some(&server.fingerprint)).unwrap();
        assert!(wait_for(&listed, |v| v.id.is_some()).id.is_some());
        assert!(began.elapsed() < Duration::from_secs(2));
        let typed = Client::connect("192.0.2.50:30120", "typed", Identity::generate().unwrap()).unwrap();
        assert!(wait_for(&typed, |v| v.id.is_some()).id.is_some(), "by its internet address too");
        drop((listed, typed));
        // Another server's certificate is not taken for it.
        let other = Client::connect_pinned("192.0.2.51:30120", "x", Identity::generate().unwrap(), Some(&"00".repeat(32))).unwrap();
        std::thread::sleep(Duration::from_secs(1));
        assert!(other.view().id.is_none());
        drop((other, server));
    }

    /// Players ping each other on their own: the list has round trips
    /// without anyone asking.
    #[test]
    fn players_are_pinged_on_their_own() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = server::ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
        let server = rt.block_on(server::start(options, |_| {})).unwrap();
        let addr = server.addr.to_string();
        let a = Client::connect(&addr, "a", Identity::generate().unwrap()).unwrap();
        let b = Client::connect(&addr, "b", Identity::generate().unwrap()).unwrap();
        let v = wait_for(&a, |v| !v.player_rtt.is_empty());
        assert_eq!(v.player_rtt.len(), 1, "a has b's round trip");
        drop((a, b, server));
    }

    fn serve() -> (tokio::runtime::Runtime, server::Server, String) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = server::ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
        let server = rt.block_on(server::start(options, |l| eprintln!("server: {l}"))).unwrap();
        let addr = server.addr.to_string();
        (rt, server, addr)
    }

    #[test]
    fn grapple_playback_requires_more_than_a_build_or_file_downloads() {
        let (_rt, _server, addr) = serve();
        let bot = Client::connect_bot(&addr, "bot", Identity::generate().unwrap()).unwrap();
        let cache = std::env::temp_dir().join("sixm-grapple-streams");
        let files = Client::connect_streaming(&addr, "files", Identity::generate().unwrap(), None, Some(BUILD), false, cache).unwrap();
        for c in [&bot, &files] {
            let v = wait_for(c, |v| v.id.is_some());
            assert!(v.id.is_some());
            assert_ne!(v.mod_bits & world::SHOVE, 0);
            assert_eq!(v.mod_bits & (world::GRAPPLE | world::GRAPPLE_RENEW), 0);
        }
    }

    #[test]
    fn grapple_reaches_only_the_held_player_and_ends_on_release() {
        let (_rt, _server, addr) = serve();
        let join = |name| Client::connect_game(&addr, name, Identity::generate().unwrap(), None, Some(BUILD), false, std::env::temp_dir().join("sixm-grapple")).unwrap();
        let (a,b) = (join("actor"),join("held"));
        let old = Client::connect_build(&addr, "old", Identity::generate().unwrap(), None, Some(BUILD)).unwrap();
        let (actor,target,legacy) = (id_of(&a), id_of(&b), id_of(&old));
        let both = world::GRAPPLE | world::GRAPPLE_RENEW;
        assert_eq!(a.view().mod_bits & b.view().mod_bits & both, both);
        assert_eq!(old.view().mod_bits & both, 0);
        for c in [&a,&b,&old] {
            c.send_state(PlayerState { seq:1, health:100, ..Default::default() });
        }
        for c in [&a,&b,&old] { assert_eq!(wait_for(c,|v| v.states.len()==2).states.len(),2); }
        let frame = grapple::Frame {actor,target,seq:1,offset:[0.,0.6],turn:0.,pose:vec![7;128].into()};
        a.melee(Some(target));
        until(|| b.events().iter().any(|e| matches!(e,Event::Melee { from, target: Some(to) } if *from == actor && *to == target)));
        a.send_grapple(frame.clone());
        let got = wait_for(&b,|v| v.held.active(Instant::now()).is_some());
        assert_eq!(got.held.active(Instant::now()).map(|p|p.0),Some(&frame));
        // A later swing can briefly lack a target while the grip is still live.
        a.melee(None);
        until(|| b.events().iter().any(|e| matches!(e, Event::Melee { from, target: None } if *from == actor)));
        let held = grapple::Frame {seq:2, pose:b"SXR2grip"[..].into(), ..frame.clone()};
        a.renew_grapple(held.clone());
        until(|| b.view().held.active(Instant::now()).is_some_and(|(f, _)| f == &held));
        a.send_grapple(grapple::Frame {seq:3, pose:Arc::from([]), ..frame.clone()});
        until(|| b.view().held.released(actor, 3));
        a.melee(Some(legacy));
        a.send_grapple(grapple::Frame {target:legacy,seq:4,..frame.clone()});
        old.melee(Some(actor));
        old.send_grapple(grapple::Frame {actor:legacy,target:actor,seq:4,..frame});
        until(|| a.events().iter().any(|e| matches!(e, Event::Melee { from,.. } if *from == legacy)));
        assert!(old.view().held.active(Instant::now()).is_none());
        assert!(a.view().held.active(Instant::now()).is_none());
    }

    #[test]
    fn a_grab_before_the_first_states_recovers_without_a_second_swing() {
        let (_rt, _server, addr) = serve();
        let join = |name| Client::connect_game(&addr, name, Identity::generate().unwrap(), None, Some(BUILD), false, std::env::temp_dir().join("sixm-grapple")).unwrap();
        let (a, b) = (join("actor"), join("held"));
        let (actor, target) = (id_of(&a), id_of(&b));
        // The reliable cue arrives before either player's first on-foot datagram.
        a.melee(Some(target));
        until(|| b.events().iter().any(|e| matches!(e, Event::Melee { from, target: Some(to) } if *from == actor && *to == target)));
        for c in [&a, &b] {
            c.send_state(PlayerState { seq: 1, health: 100, ..Default::default() });
        }
        until(|| a.view().states.contains_key(&target) && b.view().states.contains_key(&actor));
        let grip = grapple::Frame { actor, target, seq: 2, offset: [0., 0.6], turn: 0., pose: b"SXR2grip"[..].into() };
        a.renew_grapple(grip.clone());
        until(|| b.view().held.active(Instant::now()).is_some_and(|(f, _)| f == &grip));
        let exit = grapple::Frame { seq: 3, pose: b"OUT1\0\0SXR2push"[..].into(), ..grip.clone() };
        a.send_grapple(exit.clone());
        until(|| b.view().held.active(Instant::now()).is_some_and(|(f, _)| f == &exit));
        assert!(!b.events().iter().any(|e| matches!(e, Event::Melee { .. })));
        // A swing with no target can arrive during the push, when there
        // are no more grip renewals. The push and the release must finish.
        a.melee(None);
        until(|| b.events().iter().any(|e| matches!(e, Event::Melee { from, target: None } if *from == actor)));
        std::thread::sleep(Duration::from_millis(45)); // one frame of the relay allowance
        let push = grapple::Frame { seq: 4, pose: b"OUT1\x2d\0SXR2push"[..].into(), ..exit };
        a.send_grapple(push.clone());
        until(|| b.view().held.active(Instant::now()).is_some_and(|(f, _)| f == &push));
        a.send_grapple(grapple::Frame { seq: 5, pose: Arc::from([]), ..grip });
        until(|| b.view().held.released(actor, 5));
    }

    /// A still player's states reach another 4-5 times a second, or with
    /// the host's `idle_heartbeat = false` each of them (crate::idle).
    #[test]
    fn a_still_player_is_thinned_unless_the_host_turns_it_off() {
        for idle in [true, false] {
            let rt = tokio::runtime::Runtime::new().unwrap();
            let options = server::ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, idle, ..Default::default() };
            let server = rt.block_on(server::start(options, |l| eprintln!("server: {l}"))).unwrap();
            let addr = server.addr.to_string();
            let join = |n| Client::connect(&addr, n, Identity::generate().unwrap()).unwrap();
            let (still, watcher) = (join("still"), join("watcher"));
            let id = id_of(&still);
            wait_for(&watcher, |v| v.players.len() == 2);
            for n in 1..=20u32 {
                still.send_state(PlayerState { seq: n, time: n * 50, health: 200, seat: NO_SEAT, ..Default::default() });
                std::thread::sleep(Duration::from_millis(50));
            }
            std::thread::sleep(Duration::from_millis(300));
            let got = watcher.view().history.get(&id).map_or(0, |h| h.len());
            if idle {
                assert!((3..=6).contains(&got), "{got} of 20 with the heartbeat on");
            } else {
                assert!(got >= 18, "{got} of 20 with the heartbeat off");
            }
        }
    }

    /// Events until one matches `what` (or 10 s).
    fn event(c: &Client, what: impl Fn(&Event) -> bool) -> Option<Event> {
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            if let Some(e) = c.events().into_iter().find(|e| what(e)) {
                return Some(e);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        None
    }

    /// A hit goes to its target only, with who did it; a death and a
    /// respawn go to everyone else.
    #[test]
    fn fights_reach_the_right_players() {
        let (_rt, server, addr) = serve();
        let a = Client::connect(&addr, "a", Identity::generate().unwrap()).unwrap();
        let b = Client::connect(&addr, "b", Identity::generate().unwrap()).unwrap();
        let c = Client::connect(&addr, "c", Identity::generate().unwrap()).unwrap();
        let (ia, ib) = (wait_for(&a, |v| v.players.len() == 2).id.unwrap(), wait_for(&b, |v| v.players.len() == 2).id.unwrap());
        wait_for(&c, |v| v.players.len() == 2);
        // A swing reaches every other player (not the swinger); a target
        // that isn't here is dropped.
        a.melee(Some(ib));
        assert_eq!(event(&b, |e| matches!(e, Event::Melee { .. })), Some(Event::Melee { from: ia, target: Some(ib) }));
        assert_eq!(event(&c, |e| matches!(e, Event::Melee { .. })), Some(Event::Melee { from: ia, target: Some(ib) }));
        a.melee(Some(999));
        assert_eq!(event(&b, |e| matches!(e, Event::Melee { .. })), Some(Event::Melee { from: ia, target: None }));
        let hit = Impact::hit(ib, ImpactKind::Melee, 40, 7, [0.0; 3]);
        a.impact(hit);
        assert_eq!(event(&b, |e| matches!(e, Event::Impact { .. })), Some(Event::Impact { from: ia, impact: hit }));
        b.died(Some(ia), 7);
        assert_eq!(event(&c, |e| matches!(e, Event::Died { .. })), Some(Event::Died { id: ib, killer: Some(ia), weapon: 7 }));
        b.respawned();
        assert_eq!(event(&a, |e| matches!(e, Event::Respawned(_))), Some(Event::Respawned(ib)));
        let rest = c.events();
        assert!(!rest.iter().any(|e| matches!(e, Event::Impact { .. })), "c was not hit");
        assert!(!a.events().iter().any(|e| matches!(e, Event::Melee { .. })), "a doesn't get its own swings");
        drop((a, b, c, server));
    }

    /// The server's resources hear of every death and respawn, the dead player's
    /// own included. The killer is only who is in and not the player themselves.
    #[test]
    fn resources_hear_of_deaths_and_respawns() {
        #[derive(Default)]
        struct Graves(std::sync::Mutex<Vec<String>>);
        impl server::Scripts for Graves {
            fn joined(&self, _: &PlayerInfo) {}
            fn left(&self, _: &PlayerInfo, _: &'static str) {}
            fn event(&self, _: u32, _: String, _: Vec<serde_json::Value>) {}
            fn command(&self, _: u32, _: String) {}
            fn died(&self, player: &PlayerInfo, killer: Option<u32>, weapon: u64) {
                self.0.lock().unwrap().push(format!("died {} {killer:?} {weapon}", player.id));
            }
            fn respawned(&self, player: &PlayerInfo) {
                self.0.lock().unwrap().push(format!("respawned {}", player.id));
            }
        }
        // What the scripts were told, once `n` things were.
        let told = |g: &Graves, n: usize| {
            let until = Instant::now() + Duration::from_secs(10);
            while g.0.lock().unwrap().len() < n && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(5));
            }
            g.0.lock().unwrap().clone()
        };
        let (_rt, server, addr) = serve();
        let graves = std::sync::Arc::new(Graves::default());
        server.set_scripts(graves.clone());
        let a = Client::connect(&addr, "a", Identity::generate().unwrap()).unwrap();
        let b = Client::connect(&addr, "b", Identity::generate().unwrap()).unwrap();
        let c = Client::connect(&addr, "c", Identity::generate().unwrap()).unwrap();
        let (ia, ib) = (wait_for(&a, |v| v.players.len() == 2).id.unwrap(), wait_for(&b, |v| v.players.len() == 2).id.unwrap());
        let ic = wait_for(&c, |v| v.players.len() == 2).id.unwrap();
        b.died(Some(ia), 7);
        b.respawned();
        b.died(Some(ib), 0);
        b.respawned();
        b.died(Some(999), 0);
        b.respawned();
        // c leaves: a later report naming c as the killer names no one.
        c.close();
        event(&a, |e| matches!(e, Event::Left(id) if *id == ic)).expect("c left");
        b.died(Some(ic), 9);
        let all = [
            format!("died {ib} Some({ia}) 7"), format!("respawned {ib}"),
            format!("died {ib} None 0"), format!("respawned {ib}"),
            format!("died {ib} None 0"), format!("respawned {ib}"),
            format!("died {ib} None 9"),
        ];
        assert_eq!(told(&graves, all.len()), all);
    }

    /// Resources are told only of a change of state: a death while dead, and a
    /// respawn when not dead, pass to the other players but not to them. A death
    /// they were told of always gets its respawn.
    #[test]
    fn resources_hear_only_of_changes_of_state() {
        #[derive(Default)]
        struct Graves(std::sync::Mutex<Vec<String>>);
        impl server::Scripts for Graves {
            fn joined(&self, _: &PlayerInfo) {}
            fn left(&self, _: &PlayerInfo, _: &'static str) {}
            fn event(&self, _: u32, _: String, _: Vec<serde_json::Value>) {}
            fn command(&self, _: u32, _: String) {}
            fn died(&self, _: &PlayerInfo, _: Option<u32>, weapon: u64) {
                self.0.lock().unwrap().push(format!("died {weapon}"));
            }
            fn respawned(&self, _: &PlayerInfo) {
                self.0.lock().unwrap().push("respawned".to_owned());
            }
        }
        let (_rt, server, addr) = serve();
        let graves = std::sync::Arc::new(Graves::default());
        server.set_scripts(graves.clone());
        let a = Client::connect(&addr, "a", Identity::generate().unwrap()).unwrap();
        let b = Client::connect(&addr, "b", Identity::generate().unwrap()).unwrap();
        wait_for(&a, |v| v.players.len() == 1);
        wait_for(&b, |v| v.players.len() == 1);
        // A respawn with no death, then a flood of the same death and the same respawn.
        b.respawned();
        for _ in 0..20 { b.died(None, 1); }
        for _ in 0..20 { b.respawned(); }
        b.died(None, 2);
        b.respawned();
        let all = ["died 1", "respawned", "died 2", "respawned"];
        let until = Instant::now() + Duration::from_secs(10);
        while graves.0.lock().unwrap().len() < all.len() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        // Anything extra would sit before the last pair, so the whole list is the check.
        assert_eq!(*graves.0.lock().unwrap(), all);
    }

    /// Impacts go to the owner of what was hit (a player's ped, an object's
    /// owner), never back to the sender, and not from out of reach.
    #[test]
    fn impacts_reach_the_owner_only() {
        let (_rt, _server, addr) = serve();
        let a = Client::connect(&addr, "a", Identity::generate().unwrap()).unwrap();
        let b = Client::connect(&addr, "b", Identity::generate().unwrap()).unwrap();
        let c = Client::connect(&addr, "c", Identity::generate().unwrap()).unwrap();
        let (ia, ib) = (wait_for(&a, |v| v.players.len() == 2).id.unwrap(), wait_for(&b, |v| v.players.len() == 2).id.unwrap());
        wait_for(&c, |v| v.players.len() == 2);
        for (cl, x) in [(&a, 0.0), (&b, 5.0), (&c, 8.0)] {
            cl.send_state(PlayerState { seq: 1, pos: [x, 0.0, 0.0], ..PlayerState::default() });
        }
        // b's car; a shoves it: b gets the push, c nothing.
        b.spawn_object(ObjectKind::Vehicle, 0xabc, [6.0, 0.0, 0.0], 0.0);
        let car = wait_for(&a, |v| !v.objects.is_empty()).objects.keys().next().copied().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let push = Impact {
            shove_id: None,
            target: EntityRef::Object(car),
            kind: ImpactKind::Push,
            damage: 0,
            weapon: 0,
            bone: -1,
            at: [6.0, 0.0, 0.0],
            impulse: [1.5, 0.0, 0.0],
            ragdoll: false,
        };
        a.impact(push);
        assert_eq!(event(&b, |e| matches!(e, Event::Impact { .. })), Some(Event::Impact { from: ia, impact: push }));
        // Its own car: dropped. A punch from 30 m: out of reach, dropped.
        b.impact(push);
        a.send_state(PlayerState { seq: 2, pos: [35.0, 0.0, 0.0], ..PlayerState::default() });
        std::thread::sleep(Duration::from_millis(200));
        a.impact(Impact::hit(ib, ImpactKind::Melee, 20, 0, [5.0, 0.0, 0.0]));
        // A shot from there is in reach.
        let shot = Impact::hit(ib, ImpactKind::Bullet, 30, 0x1234, [5.0, 0.0, 0.0]);
        a.impact(shot);
        assert_eq!(event(&b, |e| matches!(e, Event::Impact { .. })), Some(Event::Impact { from: ia, impact: shot }));
        std::thread::sleep(Duration::from_millis(200));
        assert!(!b.events().iter().any(|e| matches!(e, Event::Impact { .. })), "nothing else reached b");
        assert!(!c.events().iter().chain(a.events().iter()).any(|e| matches!(e, Event::Impact { .. })), "nor anyone else");
    }

    #[test]
    fn a_hit_after_a_teleport_uses_the_new_position_even_without_a_body_pose() {
        let (_rt, _server, addr) = serve();
        let a = Client::connect(&addr, "arriving", Identity::generate().unwrap()).unwrap();
        let b = Client::connect(&addr, "waiting", Identity::generate().unwrap()).unwrap();
        let ia = wait_for(&a, |v| v.players.len() == 1).id.unwrap();
        let ib = wait_for(&b, |v| v.players.len() == 1).id.unwrap();
        let state = PlayerState { seq: 1, health: 200, ..Default::default() };
        b.send_state(state);
        wait_for(&a, |v| v.states.contains_key(&ib));
        for (seq, x) in [(1, 45.), (2, 2.)] {
            a.send_state(PlayerState { seq, pos: [x, 0., 0.], ..state });
            wait_for(&b, |v| v.states.get(&ia).is_some_and(|(s, _)| s.pos[0] == x));
            let hit = Impact::hit(ib, ImpactKind::Melee, 20, 0, [0.; 3]);
            a.impact(hit);
            // Same ordered stream. Count every impact up to the following swing.
            a.melee(Some(ib));
            let mut hits = Vec::new();
            let end = Instant::now() + Duration::from_secs(10);
            loop {
                let mut swing = false;
                for e in b.events() {
                    if matches!(e, Event::Melee { from, .. } if from == ia) { swing = true; }
                    if matches!(e, Event::Impact { .. }) { hits.push(e); }
                }
                if swing { break; }
                assert!(Instant::now() < end, "swing did not arrive");
                std::thread::sleep(Duration::from_millis(10));
            }
            if seq == 1 { assert!(hits.is_empty()); }
            else { assert_eq!(hits, [Event::Impact { from: ia, impact: hit }]); }
        }
    }

    /// The server's resources see each impact and may cancel it.
    #[test]
    fn resources_may_cancel_impacts() {
        struct NoBigHits(std::sync::Mutex<Vec<(u32, i32)>>);
        impl server::Scripts for NoBigHits {
            fn joined(&self, _: &PlayerInfo) {}
            fn left(&self, _: &PlayerInfo, _: &'static str) {}
            fn event(&self, _: u32, _: String, _: Vec<serde_json::Value>) {}
            fn command(&self, _: u32, _: String) {}
            fn impact(&self, from: u32, impact: Impact, verdict: tokio::sync::oneshot::Sender<bool>) {
                self.0.lock().unwrap().push((from, impact.damage));
                let _ = verdict.send(impact.damage <= 100);
            }
        }
        let (_rt, server, addr) = serve();
        let seen = std::sync::Arc::new(NoBigHits(Default::default()));
        server.set_scripts(seen.clone());
        let a = Client::connect(&addr, "a", Identity::generate().unwrap()).unwrap();
        let b = Client::connect(&addr, "b", Identity::generate().unwrap()).unwrap();
        let (ia, ib) = (wait_for(&a, |v| v.players.len() == 1).id.unwrap(), wait_for(&b, |v| v.players.len() == 1).id.unwrap());
        a.impact(Impact::hit(ib, ImpactKind::Melee, 500, 0, [0.0; 3]));
        let small = Impact::hit(ib, ImpactKind::Melee, 25, 0, [0.0; 3]);
        a.impact(small);
        assert_eq!(event(&b, |e| matches!(e, Event::Impact { .. })), Some(Event::Impact { from: ia, impact: small }), "the 500 was cancelled");
        assert_eq!(*seen.0.lock().unwrap(), vec![(ia, 500), (ia, 25)]);
    }

    /// States go to the players near the entity as they come, and to those
    /// far off once a second.
    #[test]
    fn states_go_to_players_near() {
        let (_rt, _server, addr) = serve();
        let a = Client::connect(&addr, "a", Identity::generate().unwrap()).unwrap();
        let near = Client::connect(&addr, "near", Identity::generate().unwrap()).unwrap();
        let far = Client::connect(&addr, "far", Identity::generate().unwrap()).unwrap();
        let ia = wait_for(&a, |v| v.players.len() == 2).id.unwrap();
        wait_for(&near, |v| v.players.len() == 2);
        wait_for(&far, |v| v.players.len() == 2);
        near.send_state(PlayerState { seq: 1, pos: [100.0, 0.0, 0.0], ..PlayerState::default() });
        far.send_state(PlayerState { seq: 1, pos: [server::RELEVANT + 500.0, 0.0, 0.0], ..PlayerState::default() });
        std::thread::sleep(Duration::from_millis(300));
        for seq in 1..=5 {
            a.send_state(PlayerState { seq, pos: [0.0, 0.0, 0.0], ..PlayerState::default() });
            std::thread::sleep(Duration::from_millis(30));
        }
        assert!(wait_for(&near, |v| v.states.contains_key(&ia)).states.contains_key(&ia), "near gets a's states");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(far.view().states.get(&ia).map(|(s, _)| s.seq), Some(1), "far only gets one a second");
    }

    /// Connections that never join don't keep anybody out, nor stay for ever:
    /// the longest waiting make way. Who is in stays in.
    #[test]
    fn who_never_joins_makes_way() {
        let (rt, server, addr) = serve();
        let before = Client::connect(&addr, "before", Identity::generate().unwrap()).unwrap();
        let first = id_of(&before);
        let mut endpoint = {
            let _in = rt.enter();
            quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap()
        };
        endpoint.set_default_client_config(crate::tls::client_config_pinned(None).unwrap());
        let to: std::net::SocketAddr = addr.parse().unwrap();
        let silent: Vec<quinn::Connection> = rt.block_on(async {
            let mut all = Vec::new();
            for _ in 0..300 {
                all.push(endpoint.connect(to, "sixm").unwrap().await.unwrap());
            }
            all
        });
        let after = Client::connect(&addr, "after", Identity::generate().unwrap()).unwrap();
        let second = id_of(&after);
        let gone = || silent.iter().filter(|c| c.close_reason().is_some()).count();
        let until = Instant::now() + Duration::from_secs(10);
        while gone() < 40 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!((40..=60).contains(&gone()), "{} of 300 made way", gone());
        assert!(silent[0].close_reason().is_some() && silent[299].close_reason().is_none(), "the longest waiting first");
        assert!(wait_for(&before, |v| v.players.contains_key(&second)).players.contains_key(&second));
        assert!(wait_for(&after, |v| v.players.contains_key(&first)).players.contains_key(&first));
        drop((before, after, silent, server));
    }

    /// Players get the world on joining, with its clock run on, and every
    /// change after.
    #[test]
    fn the_world_is_shared() {
        let (_rt, server, addr) = serve();
        server.set_world(|w| {
            (w.hour, w.minute) = (18, 30);
            w.weather = 0xdead_beef;
        });
        let a = Client::connect(&addr, "a", Identity::generate().unwrap()).unwrap();
        let w = wait_for(&a, |v| v.world.is_some()).world_now().unwrap();
        assert_eq!((w.hour, w.weather), (18, 0xdead_beef));
        assert!(w.minute >= 30 && w.minute <= 32, "the clock ran on a little: {w:?}");
        server.set_world(|w| w.ambient = false);
        let v = wait_for(&a, |v| v.world.is_some_and(|(w, _)| !w.ambient));
        assert!(!v.world.unwrap().0.ambient);
        drop((a, server));
    }

    /// `[console] cars = "admin"`: a player who isn't an admin can't share a
    /// car or drop one made by `share`, and nobody drops a script's car; an
    /// admin can share. The welcome says which families each may use.
    #[test]
    fn a_server_keeps_the_consoles_car_tools_for_its_admins() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let admin_key = Identity::generate().unwrap();
        let roles = std::sync::Arc::new(std::sync::RwLock::new([admin_key.public_hex()].into_iter().collect()));
        let console = proto::ConsoleAccess { cars: proto::Access::Admin, ..Default::default() };
        let options = server::ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, console, ..Default::default() };
        let server = rt.block_on(server::start_with_admins(options, None, roles, |l| eprintln!("server: {l}"))).unwrap();
        let (addr, handle) = (server.addr.to_string(), server.handle());
        let admin = Client::connect(&addr, "ada", admin_key).unwrap();
        let player = Client::connect(&addr, "pat", Identity::generate().unwrap()).unwrap();
        let ia = wait_for(&admin, |v| v.id.is_some()).id.unwrap();
        let ip = wait_for(&player, |v| v.id.is_some() && v.players.len() == 1).id.unwrap();
        assert_eq!(admin.view().console, Some(proto::console::ALL));
        assert_eq!(player.view().console, Some(proto::console::ALL & !proto::console::CARS));

        // Refused, with a plain line, and nothing made.
        player.spawn_object(ObjectKind::Vehicle, 7, [0.0; 3], 0.0);
        let until = Instant::now() + Duration::from_secs(5);
        let mut told = false;
        while !told && Instant::now() < until {
            told = player.events().iter().any(|e| matches!(e, Event::Notice(t) if t.contains("admins can use the console's car tools")));
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(told, "the player is told why");
        // The admin's car is made, and seen by both.
        admin.spawn_object(ObjectKind::Vehicle, 8, [0.0; 3], 0.0);
        let car = *wait_for(&player, |v| v.objects.len() == 1).objects.keys().next().unwrap();
        assert!(player.view().objects.values().all(|o| o.owner == ia && o.model == 8), "only the admin's");

        // A script's car, given to the player: they drive it, but can't drop it.
        player.send_state(PlayerState { seq: 1, pos: [10.0, 0.0, 0.0], ..PlayerState::default() });
        let until = Instant::now() + Duration::from_secs(5);
        let script_car = loop {
            if let Some(id) = handle.spawn_car(ip, 9, 6.0) { break id; }
            assert!(Instant::now() < until, "no place for the script's car");
            std::thread::sleep(Duration::from_millis(20));
        };
        wait_for(&player, |v| v.objects.contains_key(&script_car));
        player.remove_object(script_car);
        admin.remove_object(car);
        wait_for(&player, |v| !v.objects.contains_key(&car));
        std::thread::sleep(Duration::from_millis(300));
        assert!(player.view().objects.contains_key(&script_car), "a script's car stays");
        drop((rt, server));
    }

    /// An object is its maker's; only the owner's states pass; when the
    /// owner leaves it goes to the player nearest it; a player near it can
    /// take it.
    /// A zone is its own copy of the world: moving there looks like leaving
    /// and joining, cars stay in theirs, and nothing crosses.
    #[test]
    fn zones_keep_players_apart() {
        let (rt, server, addr) = serve();
        let handle = server.handle();
        let a = Client::connect(&addr, "alice", Identity::generate().unwrap()).unwrap();
        let ia = wait_for(&a, |v| v.id.is_some()).id.unwrap();
        let key = Identity::generate().unwrap();
        let b = Client::connect(&addr, "bob", key).unwrap();
        let ib = wait_for(&b, |v| v.id.is_some()).id.unwrap();
        wait_for(&a, |v| v.players.len() == 1);
        a.spawn_object(ObjectKind::Vehicle, 7, [0.0; 3], 0.0);
        b.spawn_object(ObjectKind::Vehicle, 8, [0.0; 3], 0.0);
        wait_for(&a, |v| v.objects.len() == 2);
        wait_for(&b, |v| v.objects.len() == 2);

        assert!(handle.set_zone(ib, 3));
        let vb = wait_for(&b, |v| v.players.is_empty() && v.objects.is_empty());
        assert!(vb.players.is_empty() && vb.objects.is_empty(), "b sees no one: {vb:?}");
        // b's car stays behind and is a's now.
        let va = wait_for(&a, |v| v.players.is_empty() && v.objects.len() == 2 && v.objects.values().all(|o| o.owner == ia));
        assert!(va.players.is_empty() && va.objects.values().all(|o| o.owner == ia), "{va:?}");

        // States don't cross; what is made there is only seen there.
        b.send_state(PlayerState { seq: 1, ..PlayerState::default() });
        b.spawn_object(ObjectKind::Vehicle, 9, [0.0; 3], 0.0);
        wait_for(&b, |v| v.objects.len() == 1);
        std::thread::sleep(Duration::from_millis(300));
        let va = a.view();
        assert!(!va.states.contains_key(&ib) && va.objects.len() == 2, "{va:?}");

        // A newcomer is in zone 0.
        let c = Client::connect(&addr, "cara", Identity::generate().unwrap()).unwrap();
        let vc = wait_for(&c, |v| v.id.is_some() && v.players.len() == 1);
        assert_eq!((vc.players.keys().copied().collect::<Vec<_>>(), vc.objects.len()), (vec![ia], 2));

        // Back: seen again, with the cars there.
        assert!(handle.set_zone(ib, 0));
        let vb = wait_for(&b, |v| v.players.len() == 2 && v.objects.len() == 2);
        assert_eq!((vb.players.len(), vb.objects.len()), (2, 2), "{vb:?}");
        assert!(wait_for(&a, |v| v.players.contains_key(&ib)).players.contains_key(&ib));
        assert!(!handle.set_zone(999, 1), "no such player");
        drop((rt, server));
    }

    #[test]
    fn outfit_legacy_hello_never_gets_unsolicited_look_and_can_opt_in_by_publishing() {
        let old = r#"{"t":"hello","name":"old","key":"key","version":11}"#;
        assert!(matches!(serde_json::from_str::<proto::ClientMsg>(old).unwrap(), proto::ClientMsg::Hello { outfits: None, .. }));
        let (_rt,server,addr)=serve();
        let a=Client::connect(&addr,"Alice",Identity::generate().unwrap()).unwrap();
        let b=Client::connect_with_capabilities(&addr,"Bob",Identity::generate().unwrap(),None,None).unwrap();
        let ia=wait_for(&a,|v|v.players.len()==1).id.unwrap();
        let ib=wait_for(&b,|v|v.players.len()==1).id.unwrap();
        a.look(vec![7]);
        a.command("test-barrier"); assert!(event(&a, |e| matches!(e, Event::Notice(t) if t == "this server runs no resources")).is_some());
        let c=Client::connect_with_capabilities(&addr,"Cara",Identity::generate().unwrap(),None,None).unwrap();
        let ic=wait_for(&c,|v|v.players.len()==2).id.unwrap();
        assert!(server.handle().set_zone(ic,1)); assert!(server.handle().set_zone(ic,0));
        for client in [&b,&c] {
            client.command("test-barrier"); assert!(event(client, |e| matches!(e, Event::Notice(t) if t == "this server runs no resources")).is_some());
            assert!(client.view().looks.is_empty());
        }
        b.look(vec![42]);
        assert_eq!(wait_for(&b,|v|v.looks.contains_key(&ia)).looks[&ia],vec![7]);
        assert_eq!(wait_for(&a,|v|v.looks.contains_key(&ib)).looks[&ib],vec![42]);
        assert!(c.view().looks.is_empty());
    }

    #[test]
    fn outfits_reach_silent_clients_on_update_late_join_and_zone_return() {
        let (_rt, server, addr) = serve();
        let a = Client::connect(&addr, "Alice", Identity::generate().unwrap()).unwrap();
        let ident = Identity::generate().unwrap();
        let b = Client::connect(&addr, "Bob", Identity::from_pkcs8(&id_bytes(&ident)).unwrap()).unwrap();
        let ia = wait_for(&a, |v|v.players.len()==1).id.unwrap();
        let ib = wait_for(&b, |v|v.players.len()==1).id.unwrap();
        let expect_look = |client:&Client, who:u32, items:&[u32]| {
            let view = wait_for(client, |v|v.looks.get(&who).map(Vec::as_slice)==Some(items));
            assert_eq!(view.looks.get(&who).map(Vec::as_slice),Some(items));
        };
        a.look(vec![11,22]); // Bob never sends his outfit.
        expect_look(&b,ia,&[11,22]);
        let c=Client::connect(&addr,"Cara",Identity::generate().unwrap()).unwrap();
        expect_look(&c,ia,&[11,22]); // new client: no upload, cached look
        assert!(server.handle().set_zone(ib,5));
        let v=wait_for(&b,|v| !v.players.contains_key(&ia));
        assert!(!v.looks.contains_key(&ia));
        a.look(vec![33]); expect_look(&c,ia,&[33]);
        assert!(!b.view().looks.contains_key(&ia));
        b.look(vec![44]); // invisible to other zone until re-entry
        // Both messages on Bob's reliable stream: a command response is a barrier.
        b.command("outfit_test_barrier");
        assert!(event(&b, |e| matches!(e, Event::Notice(t) if t == "this server runs no resources")).is_some());
        assert!(!a.view().looks.contains_key(&ib));
        assert!(server.handle().set_zone(ib,0));
        expect_look(&b,ia,&[33]); expect_look(&a,ib,&[44]);
        // Replacing the same identity starts a new session: stale clothes clear.
        let replacement=Client::connect(&addr,"Bob",ident).unwrap();
        expect_look(&replacement,ia,&[33]);
        assert!(!wait_for(&a,|v| !v.looks.contains_key(&ib)).looks.contains_key(&ib));
        a.look(vec![55]); expect_look(&replacement,ia,&[55]);
    }

    #[test]
    fn carried_weapons_reach_games_that_agreed_on_change_late_join_and_zone_return() {
        let (_rt, server, addr) = serve();
        let a = Client::connect(&addr, "Alice", Identity::generate().unwrap()).unwrap();
        let b = Client::connect(&addr, "Bob", Identity::generate().unwrap()).unwrap();
        // A game that didn't agree to carried weapons: never told, and can't tell.
        let old = Client::connect_with_mod_bits(&addr, "Old", Identity::generate().unwrap(), Some(world::SHOVE)).unwrap();
        let ia = wait_for(&a, |v| v.players.len() == 2).id.unwrap();
        let ib = wait_for(&b, |v| v.players.len() == 2).id.unwrap();
        wait_for(&old, |v| v.players.len() == 2);
        let expect = |client: &Client, who: u32, weapons: &[u32]| {
            let view = wait_for(client, |v| v.carried.get(&who).map(Vec::as_slice) == Some(weapons));
            assert_eq!(view.carried.get(&who).map(Vec::as_slice), Some(weapons));
        };
        // Sorted, without zeros, each once.
        assert!(a.carried(vec![22, 0, 11, 22]));
        expect(&b, ia, &[11, 22]);
        assert!(!old.carried(vec![5]), "nothing is sent without the feature");
        // A late joiner gets what is already carried.
        let c = Client::connect(&addr, "Cara", Identity::generate().unwrap()).unwrap();
        expect(&c, ia, &[11, 22]);
        // Another zone hears nothing, and is told again on its way back.
        assert!(server.handle().set_zone(ib, 5));
        wait_for(&b, |v| !v.players.contains_key(&ia));
        assert!(!b.view().carried.contains_key(&ia), "a player gone takes their weapons");
        assert!(a.carried(vec![33]));
        expect(&c, ia, &[33]);
        assert!(server.handle().set_zone(ib, 0));
        expect(&b, ia, &[33]);
        // An empty list is a list: nothing carried.
        assert!(a.carried(vec![]));
        expect(&b, ia, &[]);
        old.command("carried_barrier");
        assert!(event(&old, |e| matches!(e, Event::Notice(t) if t == "this server runs no resources")).is_some());
        assert!(old.view().carried.is_empty());
    }

    #[test]
    fn people_left_behind_go_to_whoever_is_by_them() {
        let (_rt, server, addr) = serve();
        let a = Client::connect(&addr, "a", Identity::generate().unwrap()).unwrap();
        let b = Client::connect(&addr, "b", Identity::generate().unwrap()).unwrap();
        let ia = wait_for(&a, |v| v.players.len() == 1).id.unwrap();
        let ib = wait_for(&b, |v| v.players.len() == 1).id.unwrap();
        a.send_state(PlayerState { seq: 1, ..PlayerState::default() });
        b.send_state(PlayerState { seq: 1, pos: [150.0, 0.0, 0.0], ..PlayerState::default() });
        a.share(ObjectKind::Ped, 7, [10.0, 0.0, 0.0], 0.0, 1);
        wait_for(&b, |v| v.objects.len() == 1);
        assert_eq!(b.view().objects.values().next().unwrap().owner, ia);
        // a drives off; b is still by them.
        a.send_state(PlayerState { seq: 2, pos: [600.0, 0.0, 0.0], ..PlayerState::default() });
        let v = wait_for(&b, |v| v.objects.values().any(|o| o.owner == ib));
        assert!(v.objects.values().any(|o| o.owner == ib), "{v:?}");
        drop(server);
    }

    #[test]
    fn model_bound_look_variants_update_and_replay_without_breaking_hash_only_looks() {
        use crate::proto::{ClientMsg, LookVariants, ServerMsg};
        let old = r#"{"t":"look","items":[27]}"#;
        assert_eq!(serde_json::from_str::<ClientMsg>(old).unwrap(), ClientMsg::Look { items: vec![27], variants: None });
        let old = r#"{"t":"look","from":1,"items":[27]}"#;
        assert_eq!(serde_json::from_str::<ServerMsg>(old).unwrap(), ServerMsg::Look { from: 1, items: vec![27], variants: None });

        let (_rt, _server, addr) = serve();
        let join = |name| Client::connect(&addr, name, Identity::generate().unwrap()).unwrap();
        let a = join("Outfit owner");
        let id = wait_for(&a, |v| v.id.is_some()).id.unwrap();
        let b = join("Observer");
        wait_for(&a, |v| v.players.len() == 1);
        let v = |tag| LookVariants { knocked_off: vec![], whole: false, model: 0x2_0000_0042, pairs: vec![(27, tag)], preset: None };
        a.look_with_variants(vec![27], Some(v(31)));
        assert_eq!(wait_for(&b, |x| x.look_variants.get(&id) == Some(&v(31))).look_variants[&id], v(31));
        a.look_with_variants(vec![27], Some(v(32)));
        assert_eq!(wait_for(&b, |x| x.look_variants.get(&id) == Some(&v(32))).look_variants[&id], v(32));
        let later = join("Late observer");
        let snapshot = wait_for(&later, |x| x.look_variants.contains_key(&id));
        assert_eq!(snapshot.look_variants[&id], v(32));
        assert_eq!(snapshot.looks[&id], vec![27]);
        a.look_with_variants(vec![27], Some(LookVariants { knocked_off: vec![], whole: false, model: v(32).model, pairs: vec![(29, 33)], preset: None }));
        let fallback = wait_for(&later, |x| !x.look_variants.contains_key(&id));
        assert!(!fallback.look_variants.contains_key(&id));
        assert_eq!(fallback.looks[&id], vec![27]);
        let only_preset = LookVariants { knocked_off: vec![], whole: false, model: v(32).model, pairs: Vec::new(), preset: Some(0x71) };
        a.look_with_variants(Vec::new(), Some(only_preset.clone()));
        let read = wait_for(&later, |x| x.look_variants.get(&id) == Some(&only_preset));
        assert_eq!(read.look_variants[&id], only_preset);
        assert!(read.looks[&id].is_empty());
        a.look_with_variants(Vec::new(), Some(LookVariants { knocked_off: vec![], whole: false, model: v(32).model, pairs: Vec::new(), preset: Some(0) }));
        let read = wait_for(&later, |x| !x.look_variants.contains_key(&id));
        assert!(!read.look_variants.contains_key(&id));
    }

    #[test]
    fn a_whole_look_survives_the_relay_and_an_older_peer_reads_it_as_not_whole() {
        use crate::proto::LookVariants;
        let model = 0x2_0000_0042;
        let whole = LookVariants { model, pairs: vec![], preset: None, knocked_off: vec![], whole: true };
        // Only the flag: still worth keeping, and kept.
        assert_eq!(whole.clone().checked(&[1, 2]), Some(whole.clone()));
        let not = LookVariants { whole: false, ..whole.clone() };
        assert!(!serde_json::to_string(&not).unwrap().contains("whole"), "absent unless set");
        // An older peer has no such field: it reads the look, drops the flag, and
        // what it sends on reads as not whole.
        #[derive(serde::Deserialize, serde::Serialize)]
        struct OldLook { model: u64, pairs: Vec<(u32, u32)>, preset: Option<u32> }
        let old: OldLook = serde_json::from_str(&serde_json::to_string(&whole).unwrap()).unwrap();
        let again: LookVariants = serde_json::from_str(&serde_json::to_string(&old).unwrap()).unwrap();
        assert!(!again.whole);
        // Through this server it arrives whole; a list cut to fit arrives not whole.
        let (_rt, _server, addr) = serve();
        let join = |name| Client::connect(&addr, name, Identity::generate().unwrap()).unwrap();
        let a = join("Sender");
        let id = wait_for(&a, |v| v.id.is_some()).id.unwrap();
        let b = join("Receiver");
        wait_for(&a, |v| v.players.len() == 1);
        a.look_with_variants(vec![1, 2], Some(whole.clone()));
        assert!(wait_for(&b, |v| v.looks.get(&id) == Some(&vec![1, 2])).look_variants[&id].whole);
        let many: Vec<u32> = (1..=70).collect();
        a.look_with_variants(many, Some(whole.clone()));
        let cut = wait_for(&b, |v| v.looks.get(&id).is_some_and(|l| l.len() == 64));
        assert!(!cut.look_variants.contains_key(&id), "a cut look is not whole");
    }

    #[test]
    fn hat_snapshot_off_late_join_and_back_on() {
        use crate::proto::LookVariants;
        let cap = 0x79b7ed01;
        let mut look = LookVariants { model: 0xa5624d7f943bf2d0, pairs: vec![], preset: None, knocked_off: vec![], whole: false };
        let old = serde_json::to_string(&look).unwrap();
        assert!(!old.contains("knocked_off"));
        assert_eq!(serde_json::from_str::<LookVariants>(&old).unwrap(), look);
        let (_rt, _server, addr) = serve();
        let join = |name| Client::connect(&addr, name, Identity::generate().unwrap()).unwrap();
        let a = join("Sender");
        let id = wait_for(&a, |v| v.id.is_some()).id.unwrap();
        let b = join("Receiver");
        wait_for(&a, |v| v.players.len() == 1);
        a.look_with_variants(vec![cap], None);
        wait_for(&b, |v| v.looks.get(&id) == Some(&vec![cap]));
        look.knocked_off.push(cap);
        #[derive(serde::Deserialize)]
        struct OldLook { model: u64, pairs: Vec<(u32, u32)>, preset: Option<u32> }
        let legacy: OldLook = serde_json::from_str(&serde_json::to_string(&look).unwrap()).unwrap();
        assert_eq!((legacy.model, legacy.pairs, legacy.preset), (look.model, vec![], None));
        assert!(look.clone().checked(&[cap]).is_none());
        a.look_with_variants(vec![], Some(look.clone()));
        let bare = |v: &crate::client::View| v.look_variants.get(&id) == Some(&look);
        assert!(wait_for(&b, bare).looks[&id].is_empty());
        let late = join("Late");
        assert!(wait_for(&late, bare).looks[&id].is_empty());
        a.look_with_variants(vec![cap], None);
        for peer in [&b, &late] {
            let v = wait_for(peer, |v| v.looks.get(&id) == Some(&vec![cap]));
            assert!(!v.look_variants.contains_key(&id));
        }
    }

    #[test]
    fn a_script_sets_looks_for_a_game_that_brings_its_car_to_them_and_only_that_game() {
        let (_rt, server, addr) = serve();
        let handle = server.handle();
        let a = Client::connect(&addr, "Looks owner", Identity::generate().unwrap()).unwrap();
        let b = Client::connect(&addr, "Looks observer", Identity::generate().unwrap()).unwrap();
        let old =
            Client::connect_without_car_looks(&addr, "Old owner", Identity::generate().unwrap())
                .unwrap();
        let (owner, old_id) = (id_of(&a), id_of(&old));
        wait_for(&b, |v| v.players.len() == 2);
        // What each game was told it agreed to: the new ones the bit, the old one not.
        assert_eq!(wait_for(&a, |_| true).mod_bits & world::CAR_LOOKS, world::CAR_LOOKS);
        assert_eq!(wait_for(&old, |_| true).mod_bits & world::CAR_LOOKS, 0);
        a.spawn_object(ObjectKind::Vehicle, 0x3d45, [0.0; 3], 0.0);
        old.spawn_object(ObjectKind::Vehicle, 0x3d46, [0.0; 3], 0.0);
        let cars = wait_for(&b, |v| v.objects.len() == 2).objects;
        let (car, old_car) = (
            cars.values().find(|o| o.owner == owner).unwrap().clone(),
            cars.values().find(|o| o.owner == old_id).unwrap().clone(),
        );
        let set = |kit: u32, item: u32, dirt: Option<u8>| VehicleLooks {
            kit,
            parts: vec![
                (VEHICLE_LOOKS_SLOT_PAINT_PRIMARY, item),
                (0x8cb8_1681, 0x2002),
            ],
            dirt_level: dirt,
            ..VehicleLooks::default()
        };

        // Another player cannot restyle a car that is not theirs: its looks are the server's to set.
        b.vehicle_looks(
            car.id,
            VehicleLooks {
                version: 1,
                model: car.model,
                kit: 9,
                preset: 0,
                parts: vec![(1, 2)],
                ..VehicleLooks::default()
            },
        );
        // A script can; the owner and everyone else are told, and the version steps.
        assert_eq!(
            handle.set_car_looks(car.id, set(7, 0x1001, Some(30))),
            Ok(1)
        );
        for c in [&a, &b] {
            let seen = wait_for(c, |v| {
                v.objects.get(&car.id).is_some_and(|o| o.looks.is_some())
            })
            .objects[&car.id]
                .looks
                .clone()
                .unwrap();
            assert_eq!(
                (seen.version, seen.model, seen.kit, seen.dirt_level),
                (1, car.model, 7, Some(30))
            );
            assert_eq!(seen.parts[0], (VEHICLE_LOOKS_SLOT_PAINT_PRIMARY, 0x1001));
        }
        assert_eq!(
            handle.set_car_looks(car.id, set(7, 0x1001, Some(30))),
            Ok(1),
            "the same looks are no revision"
        );
        assert_eq!(
            handle.set_car_looks(car.id, set(7, 0x1002, Some(30))),
            Ok(2)
        );
        wait_for(&a, |v| {
            v.objects
                .get(&car.id)
                .and_then(|o| o.looks.as_ref())
                .is_some_and(|l| l.version == 2)
        });
        assert_eq!(handle.car_looks(car.id).map(|l| l.version), Some(2));
        // The same looks again told nobody: each game was sent version 1, then 2, and no second 1.
        for c in [&a, &b] {
            let mut sent = Vec::new();
            until(|| {
                sent.extend(c.events().into_iter().filter_map(|e| match e {
                    Event::Object(o) if o.id == car.id => o.looks.map(|l| l.version),
                    _ => None,
                }));
                sent.last() == Some(&2)
            });
            assert_eq!(sent, [1, 2], "an unchanged set sends nothing");
        }
        // The owner's own later readings still go through, above the script's version.
        a.vehicle_looks(
            car.id,
            VehicleLooks {
                version: 3,
                model: car.model,
                ..set(7, 0x1003, None)
            },
        );
        wait_for(&b, |v| {
            v.objects
                .get(&car.id)
                .and_then(|o| o.looks.as_ref())
                .is_some_and(|l| l.version == 3)
        });
        assert_eq!(handle.set_car_looks(car.id, set(7, 0x1004, None)), Ok(4));

        // A game from before this cannot be trusted to bring its car to the looks: refused, nothing stored or sent.
        assert_eq!(
            handle.set_car_looks(old_car.id, set(7, 0x1001, None)),
            Err("its owner's game is too old to take looks")
        );
        assert_eq!(handle.car_looks(old_car.id), None);
        assert_eq!(
            handle.set_car_looks(9999, set(7, 0x1001, None)),
            Err("no such object")
        );
        assert_eq!(
            handle.set_car_looks(car.id, set(0, 0, None)),
            Err("a hash is not valid")
        );
        assert_eq!(
            handle.set_car_looks(car.id, set(0, 0x1001, None)),
            Err("a kit is needed")
        );
        assert_eq!(handle.car_looks(car.id).map(|l| l.version), Some(4));
    }

    #[test]
    fn manual_vehicle_paint_relays_and_replays_to_late_joiner() {
        let (_rt, _server, addr) = serve();
        let join = |name| Client::connect(&addr, name, Identity::generate().unwrap()).unwrap();
        let a = join("Paint owner");
        let b = join("Paint observer");
        let owner = wait_for(&a, |v| v.id.is_some()).id.unwrap();
        wait_for(&a, |v| v.players.len() == 1);
        a.spawn_object(ObjectKind::Vehicle, 0x3d45, [0.0; 3], 0.0);
        let car = wait_for(&b, |v| !v.objects.is_empty()).objects.into_values().next().unwrap();
        assert_eq!(car.owner, owner);
        let paint = VehiclePaint { kit: 42, slots: [10, 11, 12, 13] };
        a.vehicle_paint(car.id, car.paint_epoch.unwrap(), car.model, paint);
        assert_eq!(wait_for(&b, |v| v.objects.get(&car.id).is_some_and(|o| o.paint == Some(paint)))
            .objects[&car.id].paint, Some(paint));
        let c = join("Late paint observer");
        assert_eq!(wait_for(&c, |v| v.objects.get(&car.id).is_some_and(|o| o.paint == Some(paint)))
            .objects[&car.id].paint, Some(paint));
    }

    #[test]
    fn vehicle_looks_relays_revisions_legacy_paint_and_late_joiner_baselines() {
        let (_rt, _server, addr) = serve();
        let join = |name| Client::connect(&addr, name, Identity::generate().unwrap()).unwrap();
        let a = join("Looks owner");
        let b = join("Looks observer");
        let owner = wait_for(&a, |v| v.id.is_some()).id.unwrap();
        assert!(a.view().vehicle_looks);
        wait_for(&a, |v| v.players.len() == 1);

        // 1. Manual car: full looks + derived 4-slot legacy paint + mid-drive revision.
        a.spawn_object(ObjectKind::Vehicle, 0x3d45, [0.0; 3], 0.0);
        let car = wait_for(&b, |v| !v.objects.is_empty()).objects.into_values().next().unwrap();
        assert_eq!(car.owner, owner);
        let v1 = VehicleLooks {
            version: 1,
            model: car.model,
            kit: 42,
            preset: 0xC091,
            parts: vec![
                (VEHICLE_LOOKS_SLOT_PAINT_PRIMARY, 10),
                (VEHICLE_LOOKS_SLOT_PAINT_SECONDARY, 11),
                (VEHICLE_LOOKS_SLOT_PAINT_TERTIARY, 12),
                (VEHICLE_LOOKS_SLOT_PAINT_TRIM, 13),
                (VEHICLE_LOOKS_SLOT_LIVERY, 14),
                (0x8cb8_1681, 15),
            ],
            parts_complete: true,
            extras_mask: None,
            dirt_level: None,
            spawn_preset: None,
        };
        a.vehicle_looks(car.id, v1.clone());
        let seen_v1 = wait_for(&b, |v| v.objects.get(&car.id).is_some_and(|o| o.looks.is_some()));
        assert_eq!(seen_v1.objects[&car.id].looks, Some(v1.canonicalized()));
        assert_eq!(seen_v1.objects[&car.id].paint, Some(VehiclePaint { kit: 42, slots: [10, 11, 12, 13] }));

        // Mid-drive revision v2 updates both looks and legacy paint.
        let mut v2 = v1.clone();
        v2.version = 2;
        v2.parts[0] = (VEHICLE_LOOKS_SLOT_PAINT_PRIMARY, 99);
        a.vehicle_looks(car.id, v2.clone());
        let seen_v2 = wait_for(&b, |v| {
            v.objects.get(&car.id).and_then(|o| o.looks.as_ref()).is_some_and(|l| l.version == 2)
        });
        assert_eq!(seen_v2.objects[&car.id].looks, Some(v2.canonicalized()));
        assert_eq!(seen_v2.objects[&car.id].paint, Some(VehiclePaint { kit: 42, slots: [99, 11, 12, 13] }));

        // 2. Parked traffic car and moving traffic driver Ped carry looks too.
        a.share(ObjectKind::Vehicle, 0x7777, [5.0, 0.0, 0.0], 0.0, PARKED_TAG | 1);
        let parked_id = wait_for(&b, |v| v.objects.values().any(|o| o.tag == (PARKED_TAG | 1)))
            .objects.values().find(|o| o.tag == (PARKED_TAG | 1)).unwrap().id;
        let parked_looks = VehicleLooks {
            version: 1,
            model: 0x7777,
            kit: 7,
            preset: 8,
            parts: vec![(VEHICLE_LOOKS_SLOT_LIVERY, 90)],
            parts_complete: true,
            extras_mask: None,
            dirt_level: None,
            spawn_preset: None,
        };
        a.vehicle_looks(parked_id, parked_looks.clone());
        wait_for(&b, |v| v.objects.get(&parked_id).and_then(|o| o.looks.as_ref()) == Some(&parked_looks.canonicalized()));

        a.share(ObjectKind::Ped, 0x1111, [10.0, 0.0, 0.0], 0.0, 5);
        let npc_id = wait_for(&b, |v| v.objects.values().any(|o| o.kind == ObjectKind::Ped))
            .objects.values().find(|o| o.kind == ObjectKind::Ped).unwrap().id;
        let traffic_looks = VehicleLooks {
            version: 1,
            model: 0x5555,
            kit: 12,
            preset: 0x9012,
            parts: vec![(VEHICLE_LOOKS_SLOT_LIVERY, 0x4444)],
            parts_complete: true,
            extras_mask: None,
            dirt_level: None,
            spawn_preset: None,
        };
        a.vehicle_looks(npc_id, traffic_looks.clone());
        wait_for(&b, |v| v.objects.get(&npc_id).and_then(|o| o.looks.as_ref()) == Some(&traffic_looks.canonicalized()));

        // 3. Enrolled street vehicle keeps looks hidden until the first state baseline arrives.
        let session = a.enrollment_session().unwrap();
        a.enroll_street(session, 1, 0x4444, [15.0, 0.0, 0.0], 0.0);
        let street_id = wait_for(&a, |v| v.objects.values().any(|o| o.street.is_some()))
            .objects.values().find(|o| o.street.is_some()).unwrap().id;
        let street_looks = VehicleLooks {
            version: 1,
            model: 0x4444,
            kit: 3,
            preset: 0x44,
            parts: vec![(VEHICLE_LOOKS_SLOT_PAINT_PRIMARY, 0x1234)],
            parts_complete: true,
            extras_mask: None,
            dirt_level: None,
            spawn_preset: None,
        };
        a.vehicle_looks(street_id, street_looks.clone());
        wait_for(&a, |v| v.objects.get(&street_id).and_then(|o| o.looks.as_ref()) == Some(&street_looks.canonicalized()));
        assert!(!b.view().objects.contains_key(&street_id));
        a.send_object_state(street_id, PlayerState { seq: 1, vehicle: 0x4444, pos: [15.0, 0.0, 0.0], ..Default::default() });
        let street_seen = wait_for(&b, |v| v.objects.contains_key(&street_id));
        assert_eq!(street_seen.objects[&street_id].looks, Some(street_looks.canonicalized()));

        // 4. Late joiner receives all baselines with full looks in Welcome.
        let c = join("Late looks observer");
        let late = wait_for(&c, |v| {
            v.objects.contains_key(&car.id)
                && v.objects.contains_key(&parked_id)
                && v.objects.contains_key(&npc_id)
                && v.objects.contains_key(&street_id)
        });
        assert_eq!(late.objects[&car.id].looks, Some(v2.canonicalized()));
        assert_eq!(late.objects[&parked_id].looks, Some(parked_looks.canonicalized()));
        assert_eq!(late.objects[&npc_id].looks, Some(traffic_looks.canonicalized()));
        assert_eq!(late.objects[&street_id].looks, Some(street_looks.canonicalized()));
    }

    #[test]
    fn observer_follows_new_object_owner_even_when_its_sender_sequence_is_lower() {
        let (_rt, _server, addr) = serve();
        let join = |name| Client::connect(&addr, name, Identity::generate().unwrap()).unwrap();
        let (a,b,c)=(join("Driver A"),join("Driver B"),join("Observer"));
        let ib=wait_for(&b, |v|v.players.len()==2).id.unwrap();
        let pos=|x| [x,0.,0.];
        for client in [&a,&b,&c] {
            client.send_state(PlayerState {seq:1, pos:pos(1.), ..Default::default()});
        }
        a.spawn_object(ObjectKind::Vehicle, 0x3d45,pos(1.),0.);
        let o=wait_for(&c, |v| !v.objects.is_empty()).objects.into_values().next().unwrap();
        let move_car=|client:&Client,seq,x|client.send_object_state(o.id,PlayerState {seq,pos:pos(x),..Default::default()});
        let saw=|x| {
            let v=wait_for(&c, |v| v.object_states.get(&o.id).is_some_and(|(s,_)|s.pos==pos(x)));
            assert_eq!(v.object_states[&o.id].0.pos,pos(x)); v.object_states[&o.id].0.seq
        };
        move_car(&a,90_000,2.); let old=saw(2.);
        b.send_state(PlayerState{seq:2,seat:-1,seat_parent:o.id,vehicle:o.model,pos:pos(2.),flags:flags::DRIVER|flags::IN_VEHICLE,..Default::default()});
        assert_eq!(wait_for(&c,|v|v.states.get(&ib).is_some_and(|s|s.0.seat_parent==o.id)).states[&ib].0.seat_parent,o.id);
        b.take(o.id);
        assert_eq!(wait_for(&c,|v|v.objects[&o.id].owner==ib).objects[&o.id].owner,ib);
        move_car(&b,2,3.); assert_eq!(saw(3.),old.wrapping_add(1));
        move_car(&a,90_001,5.); // former owner
        move_car(&b,1,6.);      // reordered new-owner state
        move_car(&b,3,4.); assert_eq!(saw(4.),old.wrapping_add(2));
        assert!(c.view().object_history[&o.id].iter().all(|(s,_)| s.pos!=pos(5.) && s.pos!=pos(6.)));
    }

    #[test]
    fn corrected_passenger_pose_and_distant_driver_cannot_transfer_vehicle() {
        let (_rt,_server,addr)=serve();
        let join=|n|Client::connect(&addr,n,Identity::generate().unwrap()).unwrap();
        let (a,b,c)=(join("owner"),join("rider"),join("witness"));
        let aid=wait_for(&a,|v|v.players.len()==2).id.unwrap();
        let bid=id_of(&b);
        a.spawn_object(ObjectKind::Vehicle,99,[0.;3],0.);
        let car=wait_for(&c,|v|!v.objects.is_empty()).objects.into_values().next().unwrap();
        a.send_object_state(car.id,PlayerState{seq:1,..Default::default()});
        assert!(wait_for(&c,|v|v.object_states.contains_key(&car.id)).object_states.contains_key(&car.id));
        let rider=PlayerState{seq:1,seat:0,seat_parent:car.id,vehicle:99,flags:flags::IN_VEHICLE,..Default::default()};
        let sample=|s:PlayerState|{
            // A second apart by the sender's clock: one that says nothing new
            // sooner may be held back (crate::idle).
            let s=PlayerState{time:s.seq*1000,..s};
            b.send_state(s);
            let v=wait_for(&c,|v|v.states.get(&bid).is_some_and(|p|p.0.seq==s.seq));
            assert_eq!(v.states[&bid].0.seq,s.seq); v.states[&bid].0
        };
        let rejected=|count|{
            b.take(car.id);
            // Reliable command from the same sender is the ordering barrier.
            b.spawn_object(ObjectKind::Vehicle,101,[0.;3],0.);
            let v=wait_for(&c,|v|v.objects.len()==count);
            assert_eq!(v.objects.len(),count); assert_eq!(v.objects[&car.id].owner,aid);
        };
        assert_eq!(sample(rider).seat_parent,car.id);
        let divergent=PlayerState{seq:2,pos:[41.,0.,0.],..rider};
        assert_eq!(sample(divergent).pos,[0.;3]); // Interest follows owner, not physical proof.
        rejected(2);
        let driver=PlayerState{seq:3,seat:-1,flags:flags::IN_VEHICLE|flags::DRIVER,..divergent};
        assert_eq!(sample(driver).seat_parent,car.id);
        rejected(3); // Seat alone also insufficient: raw position still 41m distant.
        sample(PlayerState{seq:4,pos:[2.,0.,0.],..driver});
        b.take(car.id);
        assert_eq!(wait_for(&c,|v|v.objects[&car.id].owner==bid).objects[&car.id].owner,bid);
    }

    #[test]
    fn wanted_stars_only_reach_other_seats_in_the_same_shared_vehicle() {
        let (_rt, server, addr) = serve();
        let join = |name| Client::connect(&addr, name, Identity::generate().unwrap()).unwrap();
        let (driver, rider, nearby) = (join("driver"), join("rider"), join("nearby"));
        let a = wait_for(&driver, |v| v.players.len() == 2).id.unwrap();
        let b = id_of(&rider);
        let c = id_of(&nearby);
        assert_ne!(driver.view().mod_bits & world::SHARED_WANTED, 0);
        driver.spawn_object(ObjectKind::Vehicle, 99, [0.; 3], 0.);
        nearby.spawn_object(ObjectKind::Vehicle, 99, [1., 0., 0.], 0.);
        let cars = wait_for(&rider, |v| v.objects.len() == 2).objects;
        let car_of = |owner| cars.values().find(|o| o.owner == owner).unwrap().id;
        let car = car_of(a);
        let other = car_of(c);
        let driving = PlayerState {
            seq: 1, health: 100, seat: -1, vehicle: 99, seat_parent: car,
            flags: flags::DRIVER | flags::IN_VEHICLE, ..Default::default()
        };
        driver.send_state(driving);
        rider.send_state(PlayerState { seat: 0, flags: flags::IN_VEHICLE, ..driving });
        nearby.send_state(PlayerState { seat_parent: other, ..driving });
        let h = server.handle();
        until(|| h.seat(a) == Some(Some((car, true))) && h.seat(b) == Some(Some((car, false)))
            && h.seat(c) == Some(Some((other, true))));
        // Reliable messages from a given connection are processed in order.
        // The extra spawn lets us wait until both reports reached the server.
        driver.report_wanted(car, 3);
        driver.spawn_object(ObjectKind::Vehicle, 100, [0.; 3], 0.);
        nearby.report_wanted(car, 6);
        nearby.spawn_object(ObjectKind::Vehicle, 101, [0.; 3], 0.);
        assert_eq!(wait_for(&rider, |v| v.objects.len() == 4).objects.len(), 4);
        rider.report_wanted(car, 0);
        let v = wait_for(&rider, |v| v.shared_wanted.is_some());
        assert_eq!(v.shared_wanted.map(|(o, from, n, _)| (o, from, n)), Some((car, a, 3)));
        assert!(nearby.view().shared_wanted.is_none());
        assert!(driver.view().shared_wanted.is_none());
        // A passenger can also pass a higher level to the driver.
        rider.report_wanted(car, 4);
        rider.spawn_object(ObjectKind::Vehicle, 102, [0.; 3], 0.);
        assert_eq!(wait_for(&driver, |v| v.objects.len() == 5).objects.len(), 5);
        driver.report_wanted(car, 3);
        let v = wait_for(&driver, |v| v.shared_wanted.is_some());
        assert_eq!(v.shared_wanted.map(|(o, from, n, _)| (o, from, n)), Some((car, b, 4)));
    }

    #[test]
    fn a_server_with_wanted_off_welcomes_without_shared_wanted() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = server::ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, wanted: false, ..Default::default() };
        let server = rt.block_on(server::start(options, |l| eprintln!("server: {l}"))).unwrap();
        let addr = server.addr.to_string();
        // Legacy Build 193 client (no WANTED bit): SHARED_WANTED is stripped so police stay off.
        let legacy_offer = world::offer_without(world::WANTED | world::KEYED_MODELS | world::LARGE_MODEL_PACKS).unwrap();
        let legacy = Client::connect_with_mod_bits(&addr, "legacy-off", Identity::generate().unwrap(), Some(legacy_offer)).unwrap();
        let lv = wait_for(&legacy, |v| v.id.is_some());
        assert_eq!(lv.mod_bits & world::SHARED_WANTED, 0, "legacy game keeps the police away");
        assert_eq!(lv.mod_bits, world::SHOVE | world::COMPACT_POSE | world::COMPACT_STATE | world::CAR_LOOKS | world::LARGE_LOOKS | world::COMPACT_VOICE | world::RADIO_VOICE | world::RADIO2_VOICE | world::EMPTY_WORLD | world::STATION_AUDIO | world::PHONE_HELD | world::LOCAL_POPULATION | world::GRAPPLE | world::GRAPPLE_RENEW | world::GESTURES | world::GESTURE_READY | world::VOICE_EFFECTS | world::BIG_BUNDLES | world::CARRIED_WEAPONS, "the other features stay");

        // Build 194+ client (offers WANTED): keeps SHARED_WANTED negotiated so dynamic wanted
        // enabling or leaving a quiet start zone can still share vehicle stars; World::wanted=false
        // gates police and sharing until enabled.
        let modern = Client::connect(&addr, "modern-off", Identity::generate().unwrap()).unwrap();
        let mv = wait_for(&modern, |v| v.id.is_some() && v.world.is_some());
        assert_ne!(mv.mod_bits & world::SHARED_WANTED, 0);
        assert_ne!(mv.mod_bits & world::WANTED, 0);
        assert!(!mv.world.unwrap().0.effective_wanted());

        // Enabling wanted dynamically lets a player who joined under --no-wanted share stars.
        let handle = server.handle();
        let rider = Client::connect(&addr, "rider-off", Identity::generate().unwrap()).unwrap();
        let (a, b) = (id_of(&modern), id_of(&rider));
        handle.set_world(|w| w.wanted = Some(true));
        wait_for(&modern, |v| v.world.is_some_and(|(w, _)| w.effective_wanted()));
        wait_for(&rider, |v| v.world.is_some_and(|(w, _)| w.effective_wanted()));
        modern.spawn_object(ObjectKind::Vehicle, 0xC0DE, [0.0; 3], 0.0);
        let car = wait_for(&rider, |v| !v.objects.is_empty())
            .objects
            .values()
            .next()
            .unwrap()
            .id;
        modern.send_state(PlayerState {
            seq: 1,
            vehicle: 0xC0DE,
            seat_parent: car,
            seat: -1,
            health: 100,
            flags: flags::DRIVER | flags::IN_VEHICLE,
            ..Default::default()
        });
        rider.send_state(PlayerState {
            seq: 1,
            vehicle: 0xC0DE,
            seat_parent: car,
            seat: 0,
            health: 100,
            flags: flags::IN_VEHICLE,
            ..Default::default()
        });
        until(|| handle.seat(a) == Some(Some((car, true))) && handle.seat(b) == Some(Some((car, false))));
        modern.report_wanted(car, 3);
        modern.spawn_object(ObjectKind::Vehicle, 0xC0DF, [0.0; 3], 0.0);
        wait_for(&rider, |v| v.objects.len() == 2);
        rider.report_wanted(car, 0);
        let shared = wait_for(&rider, |v| v.shared_wanted.is_some());
        assert_eq!(shared.shared_wanted.map(|(o, from, n, _)| (o, from, n)), Some((car, a, 3)));

        // The default server takes SHARED_WANTED up for everyone.
        let (_rt, _on, on_addr) = serve();
        let c = Client::connect(&on_addr, "on", Identity::generate().unwrap()).unwrap();
        assert_ne!(wait_for(&c, |v| v.id.is_some()).mod_bits & world::SHARED_WANTED, 0);
    }

    /// A texture dictionary header that adds up: `blips.ztd`, 32 bytes.
    fn little_ztd() -> Vec<u8> {
        let mut bytes = b"RSC8".to_vec();
        for word in [0x1F03u32, 0x10, 0x3] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.resize(32, 7);
        bytes
    }

    #[test]
    fn a_game_that_offered_takes_the_servers_files_and_one_that_did_not_gets_none() {
        let dir = std::env::temp_dir().join(format!("sixm-stream-e2e-{}", std::process::id()));
        let (res, cache) = (dir.join("res"), dir.join("cache"));
        std::fs::create_dir_all(res.join("stream")).unwrap();
        std::fs::write(res.join("stream").join("blips.ztd"), little_ztd()).unwrap();
        let (_rt, server, addr) = serve();
        let store = server.handle().streams();
        let files = store.scan("paint", &res, true, true).unwrap();
        let publication = store.preflight("paint", files).unwrap();
        store.publish(publication).unwrap();
        // A game from before the bit: joins, with nothing offered and no bit agreed.
        let old = Client::connect(&addr, "old", Identity::generate().unwrap()).unwrap();
        let v = wait_for(&old, |v| v.id.is_some());
        assert!(v.id.is_some(), "an old game still joins");
        assert_eq!(v.mod_bits & world::STREAM_FILES, 0);
        assert_eq!(store.status(), "0 downloads: ");
        // A game that offers it is asked, and the files come before it is in.
        let new = Client::connect_streaming(&addr, "new", Identity::generate().unwrap(), None, None, false, cache.clone()).unwrap();
        let downloads = new.downloads.clone().unwrap();
        until(|| downloads.status(false).is_some_and(|s| s.contains("CODE")));
        let asked = downloads.status(false).unwrap();
        assert!(asked.contains("files for its resources, not scripts"), "{asked}");
        let code = asked.rsplit("CODE ").next().unwrap().to_owned();
        assert!(downloads.answer("download", "not the code").is_err());
        downloads.answer("download", &code).unwrap();
        let v = wait_for(&new, |v| v.id.is_some());
        assert!(v.id.is_some(), "it joins once it has them");
        assert_ne!(v.mod_bits & world::STREAM_FILES, 0);
        let staged = downloads.take_staged();
        assert_eq!(staged.len(), 1);
        assert_eq!((staged[0].resource.as_str(), staged[0].path.as_str()), ("paint", "blips.ztd"));
        assert_eq!(std::fs::read(&staged[0].file).unwrap(), little_ztd());
        assert!(staged[0].file.starts_with(&cache));
        assert!(downloads.take_staged().is_empty(), "handed over once");
        drop((old, new));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sounds_go_only_to_a_game_that_takes_them() {
        let dir = std::env::temp_dir().join(format!("sixm-stream-safe-{}", std::process::id()));
        let res = dir.join("res");
        std::fs::create_dir_all(res.join("stream").join("music")).unwrap();
        let sound = streams::sound::tests::tone(2, 0.4);
        std::fs::write(res.join("stream").join("blips.ztd"), little_ztd()).unwrap();
        // A model file left in `stream/` (models go in the manifest's list): it stays on the
        // server, and the rest is offered as before.
        std::fs::write(res.join("stream").join("kiosk.s6mo"), b"S6MO\x01\x00\x01\x00").unwrap();
        std::fs::write(res.join("stream").join("music").join("intro.opus"), &sound).unwrap();
        let (_rt, server, addr) = serve();
        let store = server.handle().streams();
        let files = store.scan("shop", &res, true, false).unwrap();
        store.publish(store.preflight("shop", files).unwrap()).unwrap();
        let take = |c: &Client| {
            let downloads = c.downloads.clone().unwrap();
            until(|| downloads.status(false).is_some_and(|s| s.contains("CODE")));
            let code = downloads.status(false).unwrap().rsplit("CODE ").next().unwrap().to_owned();
            downloads.answer("download", &code).unwrap();
            until(|| downloads.status(false).is_some_and(|s| s.contains("verified")));
            let mut got: Vec<_> = downloads.take_staged().into_iter().map(|s| (s.path, std::fs::read(s.file).unwrap())).collect();
            got.sort();
            got
        };
        // A game from before: the texture alone, and in.
        let older = Client::connect_streaming_textures(&addr, "older", Identity::generate().unwrap(), dir.join("older")).unwrap();
        assert!(wait_for(&older, |v| v.id.is_some()).id.is_some());
        assert_eq!(wait_for(&older, |v| v.id.is_some()).mod_bits & world::STREAM_SOUNDS, 0);
        assert_eq!(take(&older), vec![("blips.ztd".to_owned(), little_ztd())]);
        // A game that takes sounds: the texture and the sound, whole.
        let newer = Client::connect_streaming(&addr, "newer", Identity::generate().unwrap(), None, None, false, dir.join("newer")).unwrap();
        assert_ne!(wait_for(&newer, |v| v.id.is_some()).mod_bits & world::STREAM_SOUNDS, 0);
        assert_eq!(take(&newer), vec![
            ("blips.ztd".to_owned(), little_ztd()),
            ("music/intro.opus".to_owned(), sound.clone()),
        ]);
        drop((older, newer));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// M15b75: the PS5 bridge: the sounds come without a question, textures never, and it won't say yes to what it doesn't take.
    #[test]
    fn a_client_of_sounds_alone() {
        let dir = std::env::temp_dir().join(format!("sixm-stream-sounds-{}", std::process::id()));
        let res = dir.join("res");
        std::fs::create_dir_all(res.join("stream")).unwrap();
        let sound = streams::sound::tests::tone(1, 0.4);
        std::fs::write(res.join("stream").join("blips.ztd"), little_ztd()).unwrap();
        std::fs::write(res.join("stream").join("intro.opus"), &sound).unwrap();
        let (_rt, server, addr) = serve();
        let store = server.handle().streams();
        let publish = |required: bool| store.publish(store.preflight("shop", store.scan("shop", &res, true, required).unwrap()).unwrap()).unwrap();
        let join = |most: u64| Client::connect_sounds(&addr, "ps5", Identity::generate().unwrap(), None, None, dir.join("cache"), most).unwrap();
        publish(false);
        for _ in 0..2 { // the second from the cache
            let c = join(1 << 20);
            assert!(wait_for(&c, |v| v.id.is_some()).id.is_some());
            let d = c.downloads.clone().unwrap();
            until(|| d.status(false).is_some_and(|s| s.contains("verified")));
            let got = d.take_staged();
            assert_eq!((got.len(), got[0].path.as_str()), (1, "intro.opus"));
            assert_eq!(std::fs::read(&got[0].file).unwrap(), sound);
        }
        let small = join(10);
        assert!(wait_for(&small, |v| v.id.is_some()).id.is_some());
        assert!(small.downloads.clone().unwrap().take_staged().is_empty());
        publish(true);
        let c = join(1 << 20);
        let mut why = String::new();
        until(|| { for e in c.events() { why += &e.to_string(); } why.contains(streams::NOT_OURS) });
        assert!(c.view().id.is_none());
        std::fs::remove_file(res.join("stream").join("blips.ztd")).unwrap();
        publish(true);
        let c = join(1 << 20);
        assert!(wait_for(&c, |v| v.id.is_some()).id.is_some());
        assert_eq!(c.downloads.clone().unwrap().take_staged().len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// PR 793 review: optional sounds over the budget don't cost the join when the required ones fit;
    /// the required sound comes, the optional one doesn't.
    #[test]
    fn a_client_of_sounds_alone_joins_when_only_its_required_sounds_fit() {
        let dir = std::env::temp_dir().join(format!("sixm-stream-sounds-mixed-{}", std::process::id()));
        let (need, extra) = (dir.join("need"), dir.join("extra"));
        for d in [&need, &extra] { std::fs::create_dir_all(d.join("stream")).unwrap(); }
        let small = streams::sound::tests::tone(1, 0.2);
        let big = streams::sound::tests::tone(2, 2.0);
        std::fs::write(need.join("stream").join("door.opus"), &small).unwrap();
        std::fs::write(extra.join("stream").join("music.opus"), &big).unwrap();
        let (_rt, server, addr) = serve();
        let store = server.handle().streams();
        let publish = |name: &str, res: &std::path::Path, required: bool| store.publish(store.preflight(name, store.scan(name, res, true, required).unwrap()).unwrap()).unwrap();
        publish("need", &need, true);
        publish("extra", &extra, false);
        let most = small.len() as u64 + big.len() as u64 / 2;
        let c = Client::connect_sounds(&addr, "ps5", Identity::generate().unwrap(), None, None, dir.join("cache"), most).unwrap();
        assert!(wait_for(&c, |v| v.id.is_some()).id.is_some(), "joined");
        let d = c.downloads.clone().unwrap();
        until(|| d.status(false).is_some_and(|s| s.contains("optional sounds are too big")));
        let got = d.take_staged();
        assert_eq!(got.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["door.opus"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_game_that_offered_joins_a_server_with_no_files_as_before() {
        let (_rt, server, addr) = serve();
        assert_eq!(server.handle().streams().status(), "0 downloads: ");
        let c = Client::connect_streaming(&addr, "new", Identity::generate().unwrap(), None, None, false, std::env::temp_dir().join("sixm-stream-none")).unwrap();
        let v = wait_for(&c, |v| v.id.is_some());
        assert!(v.id.is_some(), "no files, no prompt, no wait");
        let downloads = c.downloads.clone().unwrap();
        assert!(downloads.take_staged().is_empty());
        assert!(downloads.status(false).is_none(), "nothing was offered");
    }

    #[test]
    fn only_a_texture_file_that_is_a_resource_file_is_offered() {
        let dir = std::env::temp_dir().join(format!("sixm-stream-refused-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("stream")).unwrap();
        let (_rt, server, _addr) = serve();
        let store = server.handle().streams();
        // What is offered after a resource with this one file in its stream folder starts: the files
        // listed, or the reason the resource does not start.
        let offered = |name: &str, bytes: &[u8]| -> Result<usize, String> {
            std::fs::write(dir.join("stream").join(name), bytes).unwrap();
            let result = store.scan("paint", &dir, true, false).and_then(|files| store.preflight("paint", files)).and_then(|p| store.publish(p));
            std::fs::remove_file(dir.join("stream").join(name)).unwrap();
            result.map(|()| {
                let offer = store.offer(true, streams::Takes::ALL);
                store.remove("paint");
                offer.map_or(0, |o| serde_json::from_str::<Vec<serde_json::Value>>(&o.json).unwrap().len())
            })
        };
        assert_eq!(offered("a.ztd", &little_ztd()), Ok(1));
        let mut cut = little_ztd();
        cut.pop();
        assert!(offered("a.ztd", &cut).is_err(), "sizes that do not add up");
        assert!(offered("a.ztd", b"not a texture dictionary at all, just text").is_err());
        assert_eq!(offered("a.zdr", &little_ztd()), Ok(0), "a model stays on the server");
        assert_eq!(offered("a.yft", &[0, 255, 254]), Ok(0), "so do the cars of a resource made for another server");
        assert_eq!(offered("a.rpf", &little_ztd()), Ok(0), "an archive is never sent");
        assert_eq!(offered("a.awc", &[1, 2, 3]), Ok(0), "nor a sound of the game's");
        // A model file stays on the server, whatever is in it: models go in the manifest's list.
        assert_eq!(offered("a.s6mo", b"S6MO\x01\x00\x01\x00"), Ok(0), "a model file stays on the server");
        assert_eq!(offered("a.s6mo", &little_ztd()), Ok(0));
        // FasterMP's own sounds are offered, whole and good, or the resource does not start.
        let sound = streams::sound::tests::tone(1, 0.2);
        assert_eq!(offered("a.opus", &sound), Ok(1));
        assert!(offered("a.opus", &sound[..sound.len() - 1]).is_err(), "a sound cut short");
        assert!(offered("a.opus", b"OggS but not really").is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn gesture_requires_the_invited_peer_and_stays_private() {
        use proto::{Gesture::Kiss, GestureAction::*, GestureNotice::*};
        let (_rt, _server, addr) = serve();
        let join = |name| Client::connect(&addr, name, Identity::generate().unwrap()).unwrap();
        let (a, b, spectator) = (join("one"), join("two"), join("three"));
        let (aid, bid, sid) = (id_of(&a), id_of(&b), id_of(&spectator));
        for (i,c) in [&a,&b,&spectator].into_iter().enumerate() {
            c.send_state(PlayerState { seq: 1, health: 100, pos: [i as f32 * 0.4,0.,0.], ..Default::default() });
        }
        until(|| a.view().states.contains_key(&bid) && b.view().states.contains_key(&aid)
            && a.view().states.contains_key(&sid));
        let wait = |client: &Client, other, expected| until(|| client.events().iter().any(|e|
            matches!(e, Event::Gesture { from, token: 7, notice, .. } if *from == other && *notice == expected)));
        a.gesture(bid, 7, Invite(Kiss));
        wait(&b, aid, Offered(Kiss));
        spectator.gesture(aid, 7, Accept);
        a.gesture(bid, 7, Accept);
        b.gesture(aid, 8, Accept);
        b.ping(aid);
        until(|| b.events().iter().any(|e| matches!(e, Event::Pong { .. })));
        assert!(!a.events().iter().any(|e| matches!(e, Event::Gesture { .. })));
        b.gesture(aid, 7, Accept);
        wait(&a, bid, Prepare(Kiss));
        wait(&b, aid, Prepare(Kiss));
        // The guest can be in reach before the asker sees the last step.
        // A duplicate, a bystander or a stale token cannot supply the other half.
        spectator.gesture(bid, 7, Ready);
        a.gesture(bid, 8, Ready);
        b.gesture(aid, 7, Ready);
        b.gesture(aid, 7, Ready);
        b.ping(aid);
        until(|| {
            let events = b.events();
            assert!(!events.iter().any(|e| matches!(e, Event::Gesture { notice: Started(_), .. })));
            events.iter().any(|e| matches!(e, Event::Pong { .. }))
        });
        a.gesture(bid, 7, Ready);
        wait(&a, bid, Started(Kiss));
        wait(&b, aid, Started(Kiss));
        b.gesture(aid, 7, Stop);
        wait(&a, bid, Ended);
        wait(&b, aid, Ended);
        b.gesture(aid, 7, Invite(Kiss));
        wait(&a, bid, Offered(Kiss));
        a.gesture(bid, 7, Accept);
        wait(&a, bid, Prepare(Kiss));
        wait(&b, aid, Prepare(Kiss));
        b.gesture(aid, 7, Ready);
        a.died(None, 0);
        wait(&b, aid, Ended);
        assert!(!spectator.events().iter().any(|e| matches!(e, Event::Gesture { .. })));
    }

    #[test]
    fn gesture_invite_to_a_peer_without_support_ends_only_for_the_sender() {
        use proto::{Gesture::HoldHands, GestureAction::Invite, GestureNotice::Ended};
        let (_rt, _server, addr) = serve();
        let player = Client::connect(&addr, "player", Identity::generate().unwrap()).unwrap();
        let bot = Client::connect_bot(&addr, "bot", Identity::generate().unwrap()).unwrap();
        let (me, other) = (id_of(&player), id_of(&bot));
        assert_eq!(bot.view().mod_bits & (world::GESTURES | world::GESTURE_READY), 0);
        assert_ne!(bot.view().mod_bits & world::EMPTY_WORLD, 0);
        for c in [&player, &bot] {
            c.send_state(PlayerState { seq: 1, health: 100, ..Default::default() });
        }
        until(|| player.view().states.contains_key(&other) && bot.view().states.contains_key(&me));
        player.gesture(other, 7, Invite(HoldHands));
        until(|| player.events().iter().any(|e| matches!(e,
            Event::Gesture { from, token: 7, notice: Ended, .. } if *from == other
        )));
        assert!(!bot.events().iter().any(|e| matches!(e, Event::Gesture { .. })));
    }

    #[test]
    fn gesture_acceptance_still_starts_immediately_for_an_older_partner() {
        use proto::{Gesture::Kiss, GestureAction::*, GestureNotice::*};
        let (_rt, _server, addr) = serve();
        let a = Client::connect(&addr, "one", Identity::generate().unwrap()).unwrap();
        let b = Client::connect_without_gesture_ready(&addr, "two", Identity::generate().unwrap()).unwrap();
        let (aid, bid) = (id_of(&a), id_of(&b));
        assert_ne!(a.view().mod_bits & world::GESTURE_READY, 0);
        assert_eq!(b.view().mod_bits & world::GESTURE_READY, 0);
        for (c, x) in [(&a, 0.), (&b, 0.5)] {
            c.send_state(PlayerState { seq: 1, health: 100, pos: [x, 0., 0.], ..Default::default() });
        }
        until(|| a.view().states.contains_key(&bid) && b.view().states.contains_key(&aid));
        let wait = |client: &Client, expected| until(|| client.events().iter().any(|e|
            matches!(e, Event::Gesture { token: 7, notice, .. } if *notice == expected)));
        for (sender, guest, id, other) in [(&a, &b, aid, bid), (&b, &a, bid, aid)] {
            sender.gesture(other, 7, Invite(Kiss));
            wait(guest, Offered(Kiss));
            guest.gesture(id, 7, Accept);
            wait(sender, Started(Kiss));
            wait(guest, Started(Kiss));
            guest.gesture(id, 7, Stop);
            wait(sender, Ended);
            wait(guest, Ended);
        }
    }

    #[test]
    fn gesture_stops_when_players_separate_and_cannot_restart_at_a_distance() {
        use proto::{Gesture::HoldHands, GestureAction::*, GestureNotice::*};
        let (_rt, _server, addr) = serve();
        let a = Client::connect(&addr, "one", Identity::generate().unwrap()).unwrap();
        let b = Client::connect(&addr, "two", Identity::generate().unwrap()).unwrap();
        let (aid, bid) = (id_of(&a), id_of(&b));
        let at = |seq, x| PlayerState { seq, health: 100, pos: [x, 0., 0.], ..Default::default() };
        a.send_state(at(1, 0.));
        b.send_state(at(1, 0.7));
        until(|| a.view().states.contains_key(&bid) && b.view().states.contains_key(&aid));
        let wait = |client: &Client, token, expected| until(|| client.events().iter().any(|e|
            matches!(e, Event::Gesture { token: t, notice, .. } if *t == token && *notice == expected)));
        a.gesture(bid, 1, Invite(HoldHands));
        wait(&b, 1, Offered(HoldHands));
        b.gesture(aid, 1, Accept);
        wait(&a, 1, Prepare(HoldHands));
        wait(&b, 1, Prepare(HoldHands));
        a.gesture(bid, 1, Ready);
        b.gesture(aid, 1, Ready);
        wait(&a, 1, Started(HoldHands));
        wait(&b, 1, Started(HoldHands));
        b.send_state(at(2, 4.));
        wait(&a, 1, Ended);
        wait(&b, 1, Ended);
        b.gesture(aid, 2, Invite(HoldHands));
        wait(&b, 2, Ended);
        assert!(!a.events().iter().any(|e| matches!(e, Event::Gesture { .. })));
    }

    #[test]
    fn active_driver_keeps_vehicle_against_repeated_takes_until_exit() {
        let (_rt,_server,addr)=serve();
        let join=|n| Client::connect(&addr,n,Identity::generate().unwrap()).unwrap();
        let (a,b,c)=(join("owner"),join("challenger"),join("observer"));
        let aid=wait_for(&a,|v|v.players.len()==2).id.unwrap();
        let bid=id_of(&b);
        a.spawn_object(ObjectKind::Vehicle,99,[0.;3],0.);
        let car=wait_for(&c,|v|!v.objects.is_empty()).objects.into_values().next().unwrap();
        let driving=PlayerState{seq:1,seat:-1,vehicle:99,seat_parent:car.id,
            flags:flags::DRIVER|flags::IN_VEHICLE,..Default::default()};
        a.send_state(driving);
        b.send_state(driving);
        let v=wait_for(&c,|v|[aid,bid].iter().all(|id|v.states.get(id).is_some_and(|(s,_)|s.seat_parent==car.id)));
        assert_eq!(v.objects[&car.id].owner,aid);
        // One unresolved snapshot must not release an active owner.
        a.send_state(PlayerState{seq:2,seat_parent:u32::MAX,..driving});
        assert_eq!(wait_for(&c,|v|v.states[&aid].0.seq==2).states[&aid].0.seat_parent,u32::MAX);
        for _ in 0..4 {b.take(car.id);a.take(car.id);}
        // A reliable command on B's same ordered stream is the processing barrier.
        b.spawn_object(ObjectKind::Vehicle,100,[0.;3],0.);
        let v=wait_for(&c,|v|v.objects.len()==2);
        assert_eq!(v.objects[&car.id].owner,aid);
        a.send_state(PlayerState{seq:3,..Default::default()});
        assert_eq!(wait_for(&c,|v|v.states[&aid].0.seq==3).states[&aid].0.seat_parent,0);
        b.take(car.id);
        assert_eq!(wait_for(&c,|v|v.objects[&car.id].owner==bid).objects[&car.id].owner,bid);
    }

    #[test]
    fn seated_passenger_relay_tracks_car_past_two_hundred_metres_and_survives_invalid_parent() {
        let (_rt, _server, addr)=serve();
        let join=|name| Client::connect(&addr,name,Identity::generate().unwrap()).unwrap();
        let (driver,rider,observer)=(join("driver"),join("rider"),join("observer"));
        let rid=wait_for(&rider,|v|v.players.len()==2).id.unwrap();
        driver.spawn_object(ObjectKind::Vehicle,99,[0.;3],0.);
        let car=wait_for(&observer,|v|!v.objects.is_empty()).objects.into_values().next().unwrap();
        // A second apart by the rider's clock: a sitting rider's states saying
        // nothing new go only once the gap would grow too long (crate::idle).
        let ride=|seq:u32,parent,x|rider.send_state(PlayerState{seq,time:seq*1000,seat:0,vehicle:99,seat_parent:parent,
            pos:[x,0.,0.],flags:flags::IN_VEHICLE,..Default::default()});
        let seen=|seq|wait_for(&observer,|v|v.states.get(&rid).is_some_and(|(s,_)|s.seq==seq)).states[&rid].0;
        ride(1,car.id,0.); assert_eq!(seen(1).seat_parent,car.id);
        driver.send_object_state(car.id,PlayerState{seq:1,pos:[205.,0.,0.],..Default::default()});
        assert_eq!(wait_for(&observer,|v|v.object_states.contains_key(&car.id)).object_states[&car.id].0.pos[0],205.);
        ride(2,car.id,0.); assert_eq!(seen(2).pos[0],205.);
        // The next move puts the rider's last interest centre >400m from the owner.
        // Object packets (unlike players) have no periodic far broadcast.
        let observer_id=id_of(&observer);
        observer.send_state(PlayerState{seq:1,pos:[350.,0.,0.],..Default::default()});
        assert_eq!(wait_for(&driver,|v|v.states.contains_key(&observer_id)).states[&observer_id].0.pos[0],350.);
        driver.send_object_state(car.id,PlayerState{seq:2,pos:[615.,0.,0.],..Default::default()});
        assert_eq!(wait_for(&observer,|v|v.object_states[&car.id].0.pos[0]==615.).object_states[&car.id].0.pos[0],615.);
        // No intervening rider report: the exact seat subscription itself
        // must deliver the frame even when its old centre is out of range.
        assert_eq!(wait_for(&rider,|v|v.object_states.get(&car.id).is_some_and(|(s,_)|s.pos[0]==615.)).object_states[&car.id].0.pos[0],615.);
        ride(3,car.id,0.); assert_eq!(seen(3).pos[0],615.);
        driver.send_object_state(car.id,PlayerState{seq:3,pos:[616.,0.,0.],..Default::default()});
        assert_eq!(wait_for(&rider,|v|v.object_states.get(&car.id).is_some_and(|(s,_)|s.pos[0]==616.)).object_states[&car.id].0.pos[0],616.);
        ride(4,car.id+1,11.); let unresolved=seen(4);
        assert_eq!((unresolved.seat_parent,unresolved.pos[0]),(proto::UNRESOLVED_SEAT_PARENT,11.));
        rider.send_state(PlayerState{seq:5,pos:[12.,0.,0.],..Default::default()});
        assert_eq!(seen(5).seat_parent,0);
        driver.send_object_state(car.id,PlayerState{seq:4,pos:[617.,0.,0.],..Default::default()});
        assert_eq!(wait_for(&observer,|v|v.object_states.get(&car.id).is_some_and(|(s,_)|s.pos[0]==617.)).object_states[&car.id].0.pos[0],617.);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(rider.view().object_states[&car.id].0.pos[0],616.);
    }

    #[test]
    fn enrolled_street_vehicle_is_singleton_and_legacy_observers_never_get_a_second_car() {
        let (_rt, server, addr)=serve();
        let join=|name|Client::connect(&addr,name,Identity::generate().unwrap()).unwrap();
        let old=|name|Client::connect_caps(&addr,name,Identity::generate().unwrap(),None,Some(true),false).unwrap();
        let (driver,observer,legacy)=(join("driver"),join("observer"),old("legacy"));
        let dv=wait_for(&driver,|v|v.players.len()==2); let did=dv.id.unwrap(); let session=dv.street_session.unwrap();
        assert_eq!(legacy.enrollment_session(),None);
        driver.enroll_street(session,1,99,[0.;3],0.);
        let grant=wait_for(&driver,|v|!v.objects.is_empty()).objects.into_values().next().unwrap();
        driver.enroll_street(session,1,99,[0.;3],0.);
        let early=join("earlyjoin"); assert!(wait_for(&early,|v|v.id.is_some()).objects.is_empty());
        assert!(observer.view().objects.is_empty()); assert!(legacy.view().objects.is_empty());
        let sample=PlayerState{seq:1,vehicle:99,seat:-1,seat_parent:grant.id,flags:flags::IN_VEHICLE|flags::DRIVER,..Default::default()};
        driver.send_object_state(grant.id,sample); driver.send_state(sample);
        let v=wait_for(&observer,|v|v.objects.contains_key(&grant.id)); assert_eq!(v.objects.len(),1);
        assert_eq!(v.objects[&grant.id].street,Some((did,session,1)));
        assert!(wait_for(&early,|v|v.objects.contains_key(&grant.id)).objects.contains_key(&grant.id));
        assert!(wait_for(&legacy,|v|v.states.contains_key(&did)).objects.is_empty()); assert!(legacy.view().object_states.is_empty());
        let modern_late=join("latemodern"); let modern=wait_for(&modern_late,|v|v.id.is_some());
        assert_eq!(modern.objects[&grant.id].street,Some((did,session,1)));
        let late=old("latelegacy"); let lv=wait_for(&late,|v|v.id.is_some());assert!(lv.objects.is_empty());
        let lid=lv.id.unwrap();server.handle().set_zone(lid,1);server.handle().set_zone(lid,0);
        driver.send_state(PlayerState{seq:2,..sample});assert!(wait_for(&late,|v|v.states.get(&did).is_some_and(|s|s.0.seq==2)).objects.is_empty());
        driver.remove_object(grant.id);assert!(wait_for(&observer,|v|v.objects.is_empty()).objects.is_empty());
        driver.enroll_street(session,1,99,[0.;3],0.);
        assert_eq!(wait_for(&driver,|v|v.street_denied==Some(1)).street_denied,Some(1));assert!(driver.view().objects.is_empty());
    }
    /// Headless end-to-end transport smoke test: no game or public server.
    /// This proves identity and delivered moves, not native vehicle physics.
    #[test]
    fn traffic_replay_observers_share_same_cars_over_350_metres() {
        let (_rt, _server, addr) = serve();
        let a = Client::connect(&addr, "replay-source", Identity::generate().unwrap()).unwrap();
        let aid = wait_for(&a, |v| v.id.is_some()).id.unwrap();
        let b = Client::connect(&addr, "replay-left", Identity::generate().unwrap()).unwrap();
        let c = Client::connect(&addr, "replay-right", Identity::generate().unwrap()).unwrap();
        for observer in [&b, &c] {
            assert!(wait_for(observer, |v| v.id.is_some()).id.is_some());
        }
        for (peer, x) in [(&a, 0.0), (&b, -1.0), (&c, 1.0)] {
            peer.send_state(PlayerState { seq: 1, pos: [x, 0.0, 0.0], ..PlayerState::default() });
        }
        for observer in [&b, &c] {
            assert_eq!(wait_for(observer, |v| v.population_leader == Some(aid)).population_leader, Some(aid));
        }
        a.share(ObjectKind::Ped, 99, [0.0, 1.0, 0.0], 0.0, 1);
        a.share(ObjectKind::Vehicle, 77, [-8.0, 1.0, 0.0], 0.0, crate::proto::PARKED_TAG | 2);
        let initial = wait_for(&b, |v| v.objects.len() == 2);
        let moving = initial.objects.values().find(|o| o.kind == ObjectKind::Ped).unwrap().id;
        let parked = initial.objects.values().find(|o| o.kind == ObjectKind::Vehicle).unwrap().id;
        assert_ne!(moving, parked);
        a.send_object_state(parked, PlayerState { seq: 1, pos: [-8.0, 1.0, 0.0], vehicle: 77, ..PlayerState::default() });
        for seq in 1..=36 {
            // Follow the same source through a turn and stop across 350m.
            let y = (seq-1) as f32 * 10.0;
            let x = if seq < 20 { 0.0 } else { (seq-20) as f32 * 1.25 };
            let (speed, vx) = if seq == 36 { (0.0, 0.0) } else if seq < 20 { (14.0, 0.0) } else { (14.0, 1.75) };
            for (peer, offset) in [(&a, 0.0), (&b, -1.0), (&c, 1.0)] {
                peer.send_state(PlayerState { seq: seq+1, pos: [x+offset, y, 0.0], ..PlayerState::default() });
            }
            let s = PlayerState { seq, time: seq*720, pos: [x,y,0.0], speed, seat: -1, vehicle: 77,
                flags: flags::IN_VEHICLE|flags::DRIVER, velocity: [vx,speed,0.0], ..PlayerState::default() };
            for _ in 0..2 {
                a.send_object_state(moving, s);
            }
            for observer in [&b, &c] {
                let v = wait_for(observer, |v| v.object_states.get(&moving).is_some_and(|(q,_)| q.time == s.time));
                assert_eq!(v.objects.len(), 2);
                assert_eq!(v.objects[&moving].owner, aid);
                assert_eq!(v.objects[&parked].pos, [-8.0,1.0,0.0]);
                let received = &v.object_states[&moving].0;
                assert_eq!(received.time, s.time);
                assert_eq!(received.pos, s.pos);
                assert_eq!(received.velocity, s.velocity);
                assert_eq!(received.speed, s.speed);
            }
        }
        a.remove_object(moving);
        for observer in [&b, &c] {
            let v = wait_for(observer, |v| !v.objects.contains_key(&moving));
            assert_eq!(v.objects.keys().copied().collect::<Vec<_>>(), vec![parked]);
            assert!(!v.object_history.contains_key(&moving));
        }
    }

    /// A zone told to be quiet takes none of its games' street life: what
    /// was shared there goes, nobody there leads a population, and a new
    /// share of a ped or a parked car is refused. A player's own car is
    /// shared as anywhere. Turned on again, it is a zone like any other.
    #[test]
    fn a_quiet_zone_shares_no_street_life() {
        let (_rt, server, addr) = serve();
        let handle = server.handle();
        let a = Client::connect(&addr, "quiet-source", Identity::generate().unwrap()).unwrap();
        let aid = wait_for(&a, |v| v.id.is_some()).id.unwrap();
        let b = Client::connect(&addr, "quiet-other", Identity::generate().unwrap()).unwrap();
        let bid = wait_for(&b, |v| v.id.is_some()).id.unwrap();
        assert!(handle.set_zone(aid, 7) && handle.set_zone(bid, 7));
        let place = |seq| {
            a.send_state(PlayerState { seq, pos: [0.0, 0.0, 0.0], ..Default::default() });
            b.send_state(PlayerState { seq, pos: [10.0, 0.0, 0.0], ..Default::default() });
        };
        place(1);
        assert_eq!(wait_for(&b, |v| v.population_leader == Some(aid)).population_leader, Some(aid));
        a.share(ObjectKind::Ped, 99, [0.0, 1.0, 0.0], 0.0, 1);
        a.share(ObjectKind::Vehicle, 77, [-8.0, 1.0, 0.0], 0.0, crate::proto::PARKED_TAG | 2);
        assert_eq!(wait_for(&b, |v| v.objects.len() == 2).objects.len(), 2);

        handle.set_zone_ambient(7, false);
        for c in [&a, &b] {
            let v = wait_for(c, |v| v.objects.is_empty() && v.population_leader.is_none() && v.population_followers == 0);
            assert!(v.objects.is_empty(), "the street life goes: {:?}", v.objects);
            assert_eq!((v.population_leader, v.population_followers), (None, 0));
        }
        place(2);
        a.share(ObjectKind::Ped, 99, [0.0, 1.0, 0.0], 0.0, 3);
        a.share(ObjectKind::Vehicle, 77, [-8.0, 1.0, 0.0], 0.0, crate::proto::PARKED_TAG | 4);
        a.spawn_object(ObjectKind::Vehicle, 55, [0.0, 3.0, 0.0], 0.0);
        let v = wait_for(&b, |v| !v.objects.is_empty());
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(v.objects.values().map(|o| o.model).collect::<Vec<_>>(), vec![55]);
        assert_eq!(b.view().objects.len(), 1, "only the car a player made");
        std::thread::sleep(Duration::from_millis(1200));
        assert_eq!(b.view().population_leader, None, "no leader while it is quiet");

        handle.set_zone_ambient(7, true);
        place(3);
        assert_eq!(wait_for(&b, |v| v.population_leader == Some(aid)).population_leader, Some(aid));
        a.share(ObjectKind::Ped, 99, [0.0, 1.0, 0.0], 0.0, 5);
        assert_eq!(wait_for(&b, |v| v.objects.len() == 2).objects.len(), 2);
    }

    #[test]
    fn local_population_is_shared_even_when_the_group_leader_is_far_away() {
        let (_rt, _server, addr) = serve();
        let join = |name| Client::connect(&addr, name, Identity::generate().unwrap()).unwrap();
        let far = join("far");
        let first = id_of(&far);
        let source = join("near");
        let second = id_of(&source);
        let viewer = join("viewer");
        let third = id_of(&viewer);
        let send = |seq| {
            for (client, x) in [(&far, 0.), (&source, 300.), (&viewer, 310.)] {
                client.send_state(PlayerState { health: 200, seq, pos: [x, 0., 0.], ..Default::default() });
            }
        };
        send(1);
        until(|| viewer.view().population_source == Some(second) && source.view().population_source == Some(second));
        assert_eq!(viewer.view().population_leader, Some(first));
        send(2);
        until(|| source.view().states.get(&third).is_some_and(|(s, _)| s.seq == 2)
            && viewer.view().states.get(&second).is_some_and(|(s, _)| s.seq == 2));

        for (c, model) in [(&source, 10), (&viewer, 20)] {
            c.share(ObjectKind::Ped, model, [306., 0., 0.], 0., 1);
            c.share(ObjectKind::Vehicle, model + 1, [309., 0., 0.], 0., PARKED_TAG | 1);
            // An ordinary object is a barrier on this connection's reliable stream.
            c.spawn_object(ObjectKind::Vehicle, model + 2, [301., 0., 0.], 0.);
        }
        let ready = |v: &View| [12, 22].iter().all(|model| v.objects.values().any(|o| o.model == *model));
        for client in [&source, &viewer] {
            let view = wait_for(client, ready);
            let mut models: Vec<_> = view.objects.values().map(|o| o.model).collect();
            models.sort_unstable();
            assert_eq!(models, [10, 11, 12, 22]);
        }
        let late = join("late");
        let view = wait_for(&late, ready);
        assert!(ready(&view));
        assert_eq!(view.objects, viewer.view().objects);
        // Keep the existing IDs when the game that supplied them leaves.
        let ids: Vec<_> = view.objects.values().filter(|o| o.model == 10 || o.model == 11).map(|o| o.id).collect();
        assert_eq!(ids.len(), 2);
        source.close();
        until(|| ids.iter().all(|id| viewer.view().objects.get(id).is_some_and(|o| o.owner == third && o.owner_epoch == 1)));
    }

    #[test]
    fn local_population_removes_a_culled_ped_from_both_games_on_the_same_street() {
        let (_rt, _server, addr) = serve();
        let source = Client::connect(&addr, "source", Identity::generate().unwrap()).unwrap();
        let owner = id_of(&source);
        let viewer = Client::connect(&addr, "viewer", Identity::generate().unwrap()).unwrap();
        let state = PlayerState { health: 200, seq: 1, ..Default::default() };
        source.send_state(state);
        viewer.send_state(PlayerState { pos: [10., 0., 0.], ..state });
        until(|| source.view().population_source == Some(owner) && viewer.view().population_source == Some(owner));

        source.share(ObjectKind::Ped, 10, [5., 0., 0.], 0., 1);
        let shared = wait_for(&viewer, |v| !v.objects.is_empty());
        let id = shared.objects.values().next().unwrap().id;
        source.send_object_state(id, PlayerState { model: 10, pos: [5., 0., 0.], ..state });
        until(|| viewer.view().object_states.contains_key(&id));
        source.culled_object(id);
        // A reliable message after the cull distinguishes removal from transfer.
        source.spawn_object(ObjectKind::Vehicle, 12, [12., 0., 0.], 0.);
        for game in [&source, &viewer] {
            let view = wait_for(game, |v| v.objects.values().any(|o| o.model == 12));
            assert!(view.objects.values().any(|o| o.model == 12));
            assert!(!view.objects.contains_key(&id) && !view.object_states.contains_key(&id));
        }
    }

    #[test]
    fn local_population_hands_a_culled_ped_to_the_source_of_its_new_street() {
        let (_rt, _server, addr) = serve();
        let join = |name| Client::connect(&addr, name, Identity::generate().unwrap()).unwrap();
        let west = join("west");
        let owner = id_of(&west);
        let viewer = join("viewer");
        let follower = id_of(&viewer);
        let east = join("east");
        let next = id_of(&east);
        assert!(follower < next);
        let state = PlayerState { health: 200, seq: 1, ..Default::default() };
        for (c, x) in [(&west, 0.), (&viewer, 20.), (&east, 150.)] {
            c.send_state(PlayerState { pos: [x, 0., 0.], ..state });
        }
        until(|| west.view().population_source == Some(owner) && viewer.view().population_source == Some(owner)
            && east.view().population_source == Some(next));
        // The follower is closer and joined earlier, but the ped crossed into the east street.
        west.share(ObjectKind::Ped, 10, [70., 0., 0.], 0., 1);
        let shared = wait_for(&east, |v| !v.objects.is_empty());
        let id = shared.objects.values().next().unwrap().id;
        west.send_object_state(id, PlayerState { model: 10, pos: [80., 0., 0.], ..state });
        until(|| east.view().object_states.contains_key(&id));
        west.culled_object(id);
        let view = wait_for(&viewer, |v| v.objects.get(&id).is_some_and(|o| o.owner != owner));
        assert_eq!(view.objects.get(&id).map(|o| (o.owner, o.owner_epoch)), Some((next, 1)));
    }

    #[test]
    fn local_population_sources_receive_the_same_junction_assignment() {
        let (_rt, _server, addr) = serve();
        let a = Client::connect(&addr, "west", Identity::generate().unwrap()).unwrap();
        let west = id_of(&a);
        let b = Client::connect(&addr, "east", Identity::generate().unwrap()).unwrap();
        let east = id_of(&b);
        let state = PlayerState { health: 200, seq: 1, ..Default::default() };
        a.send_state(state);
        b.send_state(PlayerState { pos: [150., 0., 0.], ..state });
        until(|| a.view().population_adjacent == [east] && b.view().population_adjacent == [west]);
        assert_eq!(a.view().population_source, Some(west));
        assert_eq!(b.view().population_source, Some(east));
        for (c, model) in [(&a, 10), (&b, 20)] {
            c.share(ObjectKind::Ped, model, [75., 0., 0.], 0., 1);
            c.share(ObjectKind::Vehicle, model + 1, [80., 0., 0.], 0., PARKED_TAG | 1);
            c.spawn_object(ObjectKind::Vehicle, model + 2, [55., 0., 0.], 0.);
        }
        let ready = |v: &View| [12, 22].iter().all(|model| v.objects.values().any(|o| o.model == *model));
        let v = wait_for(&a, ready);
        assert!(ready(&v));
        let mut models: Vec<_> = v.objects.values().map(|o| o.model).collect();
        models.sort_unstable();
        assert_eq!(models, [10, 12, 21, 22]);
        assert_eq!(wait_for(&b, ready).objects, v.objects);
    }

    #[test]
    fn local_population_returns_to_group_rules_with_an_older_player() {
        let (_rt, _server, addr) = serve();
        let a = Client::connect(&addr, "first", Identity::generate().unwrap()).unwrap();
        let first = id_of(&a);
        let b = Client::connect(&addr, "second", Identity::generate().unwrap()).unwrap();
        let state = PlayerState { health: 200, seq: 1, ..Default::default() };
        a.send_state(state);
        b.send_state(state);
        until(|| b.view().population_source == Some(first));
        let old = Client::connect_without_local_population(&addr, "older", Identity::generate().unwrap()).unwrap();
        let old_id = id_of(&old);
        assert_eq!(old.view().mod_bits & world::LOCAL_POPULATION, 0);
        old.send_state(state);
        a.send_state(PlayerState { seq: 2, ..state });
        b.send_state(PlayerState { seq: 2, ..state });
        until(|| old.view().population_leader == Some(first)
            && a.view().population_followers == 2 && b.view().population_source.is_none());
        assert_eq!(old.view().population_source, None);
        assert_eq!(a.view().population_source, None);
        assert_eq!(b.view().population_leader, Some(first));
        old.close();
        until(|| !a.view().players.contains_key(&old_id));
        a.send_state(PlayerState { seq: 3, ..state });
        b.send_state(PlayerState { seq: 3, ..state });
        until(|| b.view().population_source == Some(first));
    }

    #[test]
    fn overlapping_follower_does_not_publish_an_independent_ambient_population() {
        let (_rt, _server, addr) = serve();
        let a = Client::connect(&addr, "population-source", Identity::generate().unwrap()).unwrap();
        let aid = wait_for(&a, |v| v.id.is_some()).id.unwrap();
        let b = Client::connect(&addr, "population-follower", Identity::generate().unwrap()).unwrap();
        let bid = wait_for(&b, |v| v.id.is_some()).id.unwrap();
        a.send_state(PlayerState { seq: 1, pos: [0.0, 0.0, 0.0], ..Default::default() });
        b.send_state(PlayerState { seq: 1, pos: [10.0, 0.0, 0.0], ..Default::default() });
        assert_eq!(wait_for(&b, |v| v.population_leader == Some(aid)).population_leader, Some(aid));
        a.send_state(PlayerState { seq: 2, pos: [0.0, 0.0, 0.0], ..Default::default() });
        b.send_state(PlayerState { seq: 2, pos: [10.0, 0.0, 0.0], ..Default::default() });
        wait_for(&b, |v| v.states.get(&aid).is_some_and(|(s, _)| s.seq == 2));
        wait_for(&a, |v| v.states.get(&bid).is_some_and(|(s, _)| s.seq == 2));
        b.share(ObjectKind::Ped, 50, [10.0, 5.0, 0.0], 0.0, 1);
        b.share(ObjectKind::Vehicle, 51, [10.0, 6.0, 0.0], 0.0, PARKED_TAG | 1);
        b.share(ObjectKind::Ped, 52, [10.0, 5.0, 9.0], 0.0, 2);
        b.share(ObjectKind::Vehicle, 53, [75.0, 0.0, 0.0], 0.0, PARKED_TAG | 2);
        b.spawn_object(ObjectKind::Vehicle, 54, [10.0, 7.0, 0.0], 0.0);
        a.share(ObjectKind::Ped, 55, [10.0, 8.0, 0.0], 0.0, 1);
        let v = wait_for(&b, |v| v.objects.values().any(|o| o.model == 54) && v.objects.values().any(|o| o.model == 55));
        let models: std::collections::BTreeSet<_> = v.objects.values().map(|o| o.model).collect();
        assert_eq!(models, [52, 53, 54, 55].into_iter().collect());
    }

    #[test]
    fn ambient_share_replay_cannot_duplicate_or_revive_vehicle() {
        let (_rt, _server, addr)=serve();
        let a=Client::connect(&addr,"owner",Identity::generate().unwrap()).unwrap();
        let b=Client::connect(&addr,"observer",Identity::generate().unwrap()).unwrap();
        let share=|tag| a.share(ObjectKind::Vehicle,99,[1.0,2.0,3.0],0.0,crate::proto::PARKED_TAG|tag);
        share(1);
        let first=wait_for(&b,|v|!v.objects.is_empty()).objects.into_values().next().unwrap();
        share(1);
        // The fresh command is the ordering barrier on the reliable stream.
        share(2);
        let v=wait_for(&b,|v|v.objects.values().any(|o|o.tag==crate::proto::PARKED_TAG|2));
        assert_eq!(v.objects.len(),2);
        a.remove_object(first.id);
        wait_for(&b,|v|!v.objects.contains_key(&first.id));
        share(1);
        share(3);
        let v=wait_for(&b,|v|v.objects.values().any(|o|o.tag==crate::proto::PARKED_TAG|3));
        assert_eq!(v.objects.len(),2);
        assert!(!v.objects.values().any(|o|o.tag==crate::proto::PARKED_TAG|1));
    }

    #[test]
    fn resources_see_traffic_drivers_and_parked_cars_apart() {
        let (_rt, server, addr) = serve();
        let a = Client::connect(&addr, "owner", Identity::generate().unwrap()).unwrap();
        let b = Client::connect(&addr, "observer", Identity::generate().unwrap()).unwrap();
        let aid = wait_for(&a, |v| v.id.is_some()).id.unwrap();
        a.share(ObjectKind::Vehicle, 99, [1.0, 2.0, 3.0], 0.0, crate::proto::PARKED_TAG | 1);
        a.share(ObjectKind::Ped, 0x1111, [10.0, 0.0, 0.0], 0.0, 2);
        let v = wait_for(&b, |v| v.objects.len() == 2);
        let npc = v.objects.values().find(|o| o.kind == ObjectKind::Ped).unwrap().id;
        let view = |id| server.handle().objects().into_iter().find(|o| o.id == id).unwrap();
        // Nothing said yet: not known to drive.
        let before = view(npc);
        assert!(before.ambient && !before.parked && !before.driving && before.quiet.is_none());
        assert_eq!((before.owner, before.riders), (aid, 0));
        let parked = v.objects.values().find(|o| o.kind == ObjectKind::Vehicle).unwrap().id;
        let car = view(parked);
        assert!(car.ambient && car.parked && !car.driving);
        // At the wheel of a car: moving traffic, where it says it is.
        let at_wheel = PlayerState { seq: 1, vehicle: 0x5555, seat: -1, flags: flags::DRIVER | flags::IN_VEHICLE, pos: [40.0, 0.0, 0.0], ..Default::default() };
        let deadline = Instant::now() + Duration::from_secs(5);
        while !view(npc).driving {
            assert!(Instant::now() < deadline, "the driver's state never arrived");
            a.send_object_state(npc, at_wheel.clone());
            std::thread::sleep(Duration::from_millis(50));
        }
        let after = view(npc);
        assert_eq!(after.pos, [40.0, 0.0, 0.0]);
        assert!(after.quiet.is_some_and(|s| s < 5.0));
        // A car a player made is nobody's traffic.
        let mine = server.handle().spawn_car(aid, 0x77, 5.0);
        if let Some(mine) = mine {
            assert!(!view(mine).ambient && !view(mine).parked);
        }
    }

    #[test]
    fn inherited_parked_grant_never_redeems_the_new_owners_local_tag() {
        for modern_origin in [true,false] {
            let (_rt,_server,addr)=serve();
            let a=Client::connect_caps(&addr,"source",Identity::generate().unwrap(),None,Some(true),modern_origin).unwrap();
            let b=Client::connect(&addr,"successor",Identity::generate().unwrap()).unwrap();
            let av=wait_for(&a,|v|v.players.len()==1);
            let aid=av.id.unwrap(); let bid=wait_for(&b,|v|v.id.is_some()).id.unwrap();
            a.share(ObjectKind::Vehicle,99,[1.,2.,3.],0.,crate::proto::PARKED_TAG|1);
            let v=wait_for(&b,|v|!v.objects.is_empty());
            let object=v.objects.values().next().unwrap();
            let oid=object.id;
            assert_eq!(object.parked_source,Some((aid,av.street_session.unwrap_or(0))));
            assert!(object.claims_local_parked(aid,av.street_session));
            a.close(); // successor game has not bound a single native handle
            let v=wait_for(&b,|v|v.objects.get(&oid).is_some_and(|o|o.owner==bid));
            let inherited=&v.objects[&oid];
            assert_eq!(inherited.owner,bid); assert_eq!(v.objects.len(),1);
            assert_eq!(inherited.parked_source,object.parked_source);
            assert!(!inherited.claims_local_parked(bid,v.street_session));
            // Same per-source serial is valid for another, distinct car.
            b.share(ObjectKind::Vehicle,99,[12.,2.,3.],0.,crate::proto::PARKED_TAG|1);
            let v=wait_for(&b,|v|v.objects.len()==2);
            assert_eq!(v.objects.len(),2);
            assert_eq!(v.objects.values().filter(|o|o.claims_local_parked(bid,v.street_session)).count(),1);
        }
    }
    #[test]
    fn reconnect_cannot_redeem_parked_tag_from_previous_connection() {
        let (_rt,_server,addr)=serve();
        let key=Identity::generate().unwrap();
        let connect=||Client::connect(&addr,"owner",Identity::from_pkcs8(key.pkcs8()).unwrap()).unwrap();
        let a=connect(); let av=wait_for(&a,|v|v.id.is_some());
        a.share(ObjectKind::Vehicle,99,[1.,2.,3.],0.,crate::proto::PARKED_TAG|1);
        let v=wait_for(&a,|v|!v.objects.is_empty()); let o=v.objects.values().next().unwrap();
        assert!(o.claims_local_parked(av.id.unwrap(),av.street_session));
        let b=connect(); let bv=wait_for(&b,|v|v.id.is_some());
        assert_eq!(bv.id,av.id); assert_ne!(bv.street_session,av.street_session);
        assert_eq!(bv.objects[&o.id].parked_source,o.parked_source);
        assert!(!bv.objects[&o.id].claims_local_parked(bv.id.unwrap(),bv.street_session));
    }

    #[test]
    fn occupied_parked_identity_survives_retirement_until_exit() {
        let (_rt,_server,addr)=serve();
        let a=Client::connect(&addr,"owner",Identity::generate().unwrap()).unwrap();
        let b=Client::connect(&addr,"observer",Identity::generate().unwrap()).unwrap();
        let aid=wait_for(&a,|v|v.players.len()==1).id.unwrap();
        let share=|i|a.share(ObjectKind::Vehicle,99,[1.,2.,3.],0.,crate::proto::PARKED_TAG|i);
        share(1);
        let oid=wait_for(&b,|v|!v.objects.is_empty()).objects.into_values().next().unwrap().id;
        let seat=PlayerState{seq:1,seat:-1,seat_parent:oid,vehicle:99,pos:[1.,2.,3.],
            flags:flags::IN_VEHICLE|flags::DRIVER,..Default::default()};
        a.send_state(seat);
        assert_eq!(wait_for(&b,|v|v.states.get(&aid).is_some_and(|s|s.0.seat_parent==oid)).states[&aid].0.seat_parent,oid);
        a.remove_object(oid); share(2);
        let v=wait_for(&b,|v|v.objects.values().any(|o|o.tag==crate::proto::PARKED_TAG|2));
        assert!(v.objects.contains_key(&oid));
        a.send_state(PlayerState{seq:2,pos:seat.pos,..Default::default()});
        assert_eq!(wait_for(&b,|v|v.states.get(&aid).is_some_and(|s|s.0.seq==2)).states[&aid].0.seat_parent,0);
        // Production scans retry periodically; the client coalesces identical
        // removals for five seconds, including ones declined while occupied.
        let until=Instant::now()+Duration::from_secs(8);
        while b.view().objects.contains_key(&oid) && Instant::now()<until {
            a.remove_object(oid);
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(!wait_for(&b,|v|!v.objects.contains_key(&oid)).objects.contains_key(&oid));
    }

    #[test]
    fn objects_change_hands() {
        let (_rt, server, addr) = serve();
        let a = Client::connect(&addr, "a", Identity::generate().unwrap()).unwrap();
        let b = Client::connect(&addr, "b", Identity::generate().unwrap()).unwrap();
        let c = Client::connect(&addr, "c", Identity::generate().unwrap()).unwrap();
        let ia = wait_for(&a, |v| v.players.len() == 2).id.unwrap();
        let ib = wait_for(&b, |v| v.players.len() == 2).id.unwrap();
        let ic = wait_for(&c, |v| v.players.len() == 2).id.unwrap();
        // b near the car, c far.
        b.send_state(PlayerState { seq: 1, pos: [10.0, 0.0, 0.0], ..PlayerState::default() });
        c.send_state(PlayerState { seq: 1, pos: [900.0, 0.0, 0.0], ..PlayerState::default() });
        a.spawn_object(ObjectKind::Vehicle, 0x3d45, [12.0, 0.0, 0.0], 90.0);
        let Some(Event::Object(o)) = event(&b, |e| matches!(e, Event::Object(_))) else { panic!("b saw the object") };
        assert_eq!((o.owner, o.model), (ia, 0x3d45));
        a.send_object_state(o.id, PlayerState { seq: 1, pos: [13.0, 0.0, 0.0], ..PlayerState::default() });
        assert_eq!(wait_for(&b, |v| v.object_states.contains_key(&o.id)).object_states[&o.id].0.pos, [13.0, 0.0, 0.0]);
        // Not c's to move.
        c.send_object_state(o.id, PlayerState { seq: 9, pos: [99.0, 0.0, 0.0], ..PlayerState::default() });
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(b.view().object_states[&o.id].0.pos, [13.0, 0.0, 0.0], "c's state was dropped");
        // c is too far to take it.
        c.take(o.id);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(server.objects()[0].owner, ia);
        a.close();
        let Some(Event::Object(o)) = event(&c, |e| matches!(e, Event::Object(o) if o.owner != ia)) else { panic!("handed on") };
        assert_eq!(o.owner, ib, "the nearest player got it");
        c.send_state(PlayerState { seq: 2, pos: [14.0, 0.0, 0.0], seat:-1,seat_parent:o.id,vehicle:o.model,flags:flags::DRIVER|flags::IN_VEHICLE, ..PlayerState::default() });
        std::thread::sleep(Duration::from_millis(200));
        c.take(o.id);
        let Some(Event::Object(o)) = event(&b, |e| matches!(e, Event::Object(o) if o.owner == ic)) else { panic!("c took it") };
        assert_eq!(o.owner, ic);
        c.remove_object(o.id);
        assert_eq!(event(&b, |e| matches!(e, Event::Removed(_))), Some(Event::Removed(o.id)));
        drop((b, c, server));
    }

    #[test]
    fn vehicle_lights_and_siren_relay_over_player_and_object_states() {
        let (_rt, server, addr) = serve();
        let a = Client::connect(&addr, "driver", Identity::generate().unwrap()).unwrap();
        let b = Client::connect(&addr, "watcher", Identity::generate().unwrap()).unwrap();
        let ia = wait_for(&a, |v| v.players.len() == 1).id.unwrap();
        let _ib = wait_for(&b, |v| v.players.len() == 1).id.unwrap();
        let lights = VehicleLights {
            flags: light_flags::HEADLIGHTS
                | light_flags::HIGH_BEAMS
                | light_flags::BRAKE_LIGHTS
                | light_flags::INDICATOR_LEFT
                | light_flags::SIREN
                | light_flags::HORN,
            siren: 3,
        };
        b.send_state(PlayerState { seq: 1, pos: [10.0, 0.0, 0.0], ..PlayerState::default() });
        a.send_state(PlayerState {
            seq: 1,
            pos: [12.0, 0.0, 0.0],
            vehicle: 0x3d45,
            seat: -1,
            flags: flags::IN_VEHICLE | flags::DRIVER | flags::ENGINE,
            doors: 0b0000_0001,
            lights: Some(lights),
            ..PlayerState::default()
        });
        let seen_player =
            wait_for(&b, |v| v.states.get(&ia).is_some_and(|(s, _)| s.lights == Some(lights)));
        assert_eq!(seen_player.states[&ia].0.doors, 0b0000_0001);
        assert_eq!(seen_player.states[&ia].0.lights, Some(lights));

        // Explicit all-off ("VL01\0\0") survives server relay as Some(default), not None.
        let all_off = VehicleLights::default();
        a.send_state(PlayerState {
            seq: 2,
            pos: [12.0, 0.0, 0.0],
            vehicle: 0x3d45,
            seat: -1,
            flags: flags::IN_VEHICLE | flags::DRIVER | flags::ENGINE,
            doors: 0,
            lights: Some(all_off),
            ..PlayerState::default()
        });
        let seen_off =
            wait_for(&b, |v| v.states.get(&ia).is_some_and(|(s, _)| s.lights == Some(all_off)));
        assert_eq!(seen_off.states[&ia].0.lights, Some(all_off));

        a.spawn_object(ObjectKind::Vehicle, 0x3d45, [12.0, 0.0, 0.0], 90.0);
        let Some(Event::Object(o)) = event(&b, |e| matches!(e, Event::Object(_))) else {
            panic!("watcher saw spawned vehicle");
        };
        let hazards = VehicleLights {
            flags: light_flags::HEADLIGHTS
                | light_flags::INDICATOR_LEFT
                | light_flags::INDICATOR_RIGHT
                | light_flags::SIREN,
            siren: 5,
        };
        a.send_object_state(
            o.id,
            PlayerState {
                seq: 1,
                pos: [12.0, 0.0, 0.0],
                vehicle: 0x3d45,
                flags: flags::ENGINE,
                doors: 0b0001_0010,
                lights: Some(hazards),
                ..PlayerState::default()
            },
        );
        let seen_obj = wait_for(&b, |v| {
            v.object_states.get(&o.id).is_some_and(|(s, _)| s.lights == Some(hazards))
        });
        assert_eq!(seen_obj.object_states[&o.id].0.doors, 0b0001_0010);
        assert_eq!(seen_obj.object_states[&o.id].0.lights, Some(hazards));
        drop((a, b, server));
    }

    fn id_bytes(id: &Identity) -> Vec<u8> {
        id.pkcs8().to_vec()
    }

    /// Who runs whose population: the earliest player of a group near each
    /// other; one who walks off far enough runs their own; a leader is kept
    /// within the wider leave range.
    #[test]
    fn populations_group_and_split() {
        use std::collections::BTreeMap;
        use server::populations;
        let none = BTreeMap::new();
        let p = populations(&[(1, [0.0, 0.0, 0.0]), (2, [50.0, 0.0, 0.0]), (3, [1000.0, 0.0, 0.0])], &none);
        assert_eq!(p[&1], None);
        assert_eq!(p[&2], Some(1));
        assert_eq!(p[&3], None);
        // 450 m: too far to join, near enough to stay.
        let fresh = populations(&[(1, [0.0, 0.0, 0.0]), (2, [450.0, 0.0, 0.0])], &none);
        assert_eq!(fresh[&2], None);
        let kept = populations(&[(1, [0.0, 0.0, 0.0]), (2, [450.0, 0.0, 0.0])], &p);
        assert_eq!(kept[&2], Some(1));
        let left = populations(&[(1, [0.0, 0.0, 0.0]), (2, [600.0, 0.0, 0.0])], &p);
        assert_eq!(left[&2], None);
        // The leader gone: the next earliest leads.
        let after = populations(&[(2, [50.0, 0.0, 0.0]), (4, [60.0, 0.0, 0.0])], &p);
        assert_eq!(after[&2], None);
        assert_eq!(after[&4], Some(2));
    }

    #[test]
    fn a_passenger_shows_their_drivers_population() {
        use crate::server::{populations_riding, rides};
        let none = std::collections::BTreeMap::new();
        // #1 joined first and rides with #2 (a player's own car: no shared
        // object, the same model 12 m away); #3 is nearby on foot.
        let cars = [(1, [0.0, 12.0, 0.0], 7u64, false, 0i8, None), (2, [0.0, 0.0, 0.0], 7, true, -1, None)];
        let r = rides(&cars);
        assert_eq!(r.get(&1), Some(&2));
        let at = [(1, [0.0, 12.0, 0.0]), (2, [0.0, 0.0, 0.0]), (3, [30.0, 0.0, 0.0])];
        let p = populations_riding(&at, &none, &r);
        assert_eq!(p[&2], None, "the driver runs their own");
        assert_eq!(p[&1], Some(2), "the passenger shows the driver's");
        assert_eq!(p[&3], Some(2), "others nearby too, not a passenger's");
        // A driver who shows another's: the passenger shows that one too.
        let at = [(1, [0.0, 12.0, 0.0]), (2, [0.0, 0.0, 0.0]), (0, [50.0, 0.0, 0.0])];
        let p = populations_riding(&at, &none, &r);
        assert_eq!((p[&2], p[&1]), (Some(0), Some(0)));
        // Another model, or too far, is no ride; nor is a driver who left.
        assert!(rides(&[(1, [0.0, 12.0, 0.0], 8, false, 0, None), (2, [0.0; 3], 7, true, -1, None)]).is_empty());
        assert!(rides(&[(1, [0.0, 90.0, 0.0], 7, false, 0, None), (2, [0.0; 3], 7, true, -1, None)]).is_empty());
        let p = populations_riding(&[(1, [0.0; 3]), (3, [30.0, 0.0, 0.0])], &none, &r);
        assert_eq!((p[&1], p[&3]), (None, Some(1)));
        // The same shared car wins over a nearer driver of the same model.
        let r = rides(&[(1, [0.0; 3], 7, false, 1, Some(9)), (2, [1.0, 0.0, 0.0], 7, true, -1, None), (4, [20.0, 0.0, 0.0], 7, true, -1, Some(9))]);
        assert_eq!(r.get(&1), Some(&4));
    }

    #[test]
    fn driver_inputs_survive_live_relay_on_player_and_object_states() {
        let (_rt, _server, addr) = serve();
        let a = Client::connect(&addr, "alice", Identity::generate().unwrap()).unwrap();
        let b = Client::connect(&addr, "bob", Identity::generate().unwrap()).unwrap();
        let ia = wait_for(&a, |v| v.id.is_some()).id.unwrap();
        assert!(wait_for(&b, |v| v.players.contains_key(&ia)).players.contains_key(&ia));

        a.spawn_object(ObjectKind::Vehicle, 0x3d45_e1e6_9ec0_9232, [0.0, 0.0, 0.0], 0.0);
        let oid = *wait_for(&b, |v| !v.objects.is_empty()).objects.keys().next().unwrap();

        let inputs = DriverInputs { steer: -1.0, throttle: 1.0, brake: 0.0, handbrake: true };
        a.send_state(PlayerState {
            seq: 1,
            pos: [1.0, 2.0, 3.0],
            vehicle: 0x3d45_e1e6_9ec0_9232,
            seat_parent: oid,
            seat: -1,
            flags: flags::IN_VEHICLE | flags::DRIVER | flags::ENGINE,
            aim: [0.0, 257.0, 0.0],
            driver_inputs: Some(inputs),
            ..PlayerState::default()
        });
        let vb = wait_for(&b, |v| v.states.get(&ia).is_some_and(|(s, _)| s.driver_inputs.is_some()));
        let got = vb.states[&ia].0;
        assert_eq!(got.driver_inputs, Some(inputs));
        assert_eq!(got.seat_parent, oid);
        assert_eq!(got.aim[1], 257.0);

        let obj_inputs = DriverInputs { steer: 1.0, throttle: 0.0, brake: 1.0, handbrake: false };
        a.send_object_state(oid, PlayerState {
            seq: 1,
            pos: [1.0, 2.0, 3.0],
            vehicle: 0x3d45_e1e6_9ec0_9232,
            aim: [0.0, 257.0, 0.0],
            driver_inputs: Some(obj_inputs),
            ..PlayerState::default()
        });
        let vb = wait_for(&b, |v| v.object_states.get(&oid).is_some_and(|(s, _)| s.driver_inputs.is_some()));
        assert_eq!(vb.object_states[&oid].0.driver_inputs, Some(obj_inputs));
        assert_eq!(vb.object_states[&oid].0.aim[1], 257.0);

        drop((a, b));
    }

    /// Car radio datagrams reach nearby peers in the same zone for both a
    /// player's own car and a shared vehicle, enforcing ownership and zones.
    #[test]
    fn radio_reaches_nearby_peers_and_enforces_ownership_and_zones() {
        let (_rt, server, addr) = serve();
        let a = Client::connect(&addr, "alice", Identity::generate().unwrap()).unwrap();
        let near = Client::connect(&addr, "near", Identity::generate().unwrap()).unwrap();
        let far = Client::connect(&addr, "far", Identity::generate().unwrap()).unwrap();
        let ia = wait_for(&a, |v| v.players.len() == 2).id.unwrap();
        wait_for(&near, |v| v.players.len() == 2);
        let ifar = wait_for(&far, |v| v.players.len() == 2).id.unwrap();

        let drive_a = PlayerState {
            seq: 1,
            pos: [0.0, 0.0, 0.0],
            vehicle: 0xABC,
            seat: -1,
            flags: flags::IN_VEHICLE | flags::DRIVER,
            ..PlayerState::default()
        };
        a.send_state(drive_a);
        near.send_state(PlayerState { seq: 1, pos: [15.0, 0.0, 0.0], ..PlayerState::default() });
        far.send_state(PlayerState { seq: 1, pos: [server::RELEVANT + 200.0, 0.0, 0.0], ..PlayerState::default() });
        wait_for(&a, |v| v.states.len() == 2);
        wait_for(&near, |v| v.states.contains_key(&ia));

        let song = VehicleRadio {
            flags: RADIO_ENABLED | RADIO_HAS_TRACK,
            station_hash: 0x1111_2222,
            track_list_hash: 0x3333_4444,
            track_sound_hash: 0x5555_6666,
            track_time_ms: 12_500,
        };
        // Absurd track timestamp is dropped by the server relay.
        let absurd = VehicleRadio { track_time_ms: u32::MAX, ..song };
        a.send_radio(EntityRef::Player(0), 1, absurd);
        std::thread::sleep(Duration::from_millis(200));
        assert!(!near.view().player_radios.contains_key(&ia), "absurd track_time_ms dropped");

        // Player car radio: sender passes 0 and server stamps ia.
        a.send_radio(EntityRef::Player(0), 2, song);
        let vn = wait_for(&near, |v| v.player_radios.contains_key(&ia));
        assert_eq!(vn.player_radios[&ia].0, 2);
        assert_eq!(vn.player_radios[&ia].1, song);
        std::thread::sleep(Duration::from_millis(200));
        assert!(!far.view().player_radios.contains_key(&ia), "far peer out of range");

        // Shared vehicle radio: owner relays; non-owner spoof is dropped.
        a.spawn_object(ObjectKind::Vehicle, 0xABC, [5.0, 0.0, 0.0], 0.0);
        let car_id = wait_for(&near, |v| !v.objects.is_empty()).objects.keys().next().copied().unwrap();
        a.send_radio(EntityRef::Object(car_id), 10, song);
        let vn = wait_for(&near, |v| v.object_radios.contains_key(&car_id));
        assert_eq!(vn.object_radios[&car_id].1, song);

        let spoof = VehicleRadio { station_hash: 0xDEAD_BEEF, ..song };
        near.send_radio(EntityRef::Object(car_id), 11, spoof);
        std::thread::sleep(Duration::from_millis(200));
        assert!(!a.view().object_radios.contains_key(&car_id), "non-owner radio spoof dropped");

        // Zone isolation: a peer in another zone never sees zone 0 radio.
        assert!(server.handle().set_zone(ifar, 2));
        far.send_state(PlayerState { seq: 2, pos: [5.0, 0.0, 0.0], ..PlayerState::default() });
        std::thread::sleep(Duration::from_millis(100));
        let song2 = VehicleRadio { station_hash: 0x7777_8888, ..song };
        a.send_radio(EntityRef::Player(0), 3, song2);
        let vn = wait_for(&near, |v| v.player_radios.get(&ia).is_some_and(|r| r.0 == 3));
        assert_eq!(vn.player_radios[&ia].1, song2);
        std::thread::sleep(Duration::from_millis(200));
        assert!(!far.view().player_radios.contains_key(&ia), "other zone stays isolated");

        // Stopping driving (riding as a passenger) clears player_radios and blocks new relays.
        a.send_state(PlayerState {
            seq: 2,
            pos: [0.0, 0.0, 0.0],
            vehicle: 0xABC,
            seat: 0,
            flags: flags::IN_VEHICLE,
            ..PlayerState::default()
        });
        wait_for(&near, |v| !v.player_radios.contains_key(&ia));
        a.send_radio(EntityRef::Player(0), 4, song);
        std::thread::sleep(Duration::from_millis(200));
        assert!(!near.view().player_radios.contains_key(&ia), "passenger cannot publish player radio");

        drop((a, near, far, server));
    }

    /// The server's own station: its name reaches the games that take it, and
    /// its audio goes only to those in or near a car whose radio names it.
    #[test]
    fn station_audio_goes_to_those_near_a_tuned_car() {
        use crate::proto::SERVER_STATION_HASH;
        let (_rt, server, addr) = serve();
        let h = server.handle();
        let join = |n| Client::connect(&addr, n, Identity::generate().unwrap()).unwrap();
        let (a, near, far) = (join("driver"), join("near"), join("far"));
        // A bot takes no station; nor does a player who turned server radio off.
        let bot = Client::connect_bot(&addr, "bot", Identity::generate().unwrap()).unwrap();
        let ia = wait_for(&a, |v| v.players.len() == 3).id.unwrap();
        for c in [&near, &far, &bot] {
            wait_for(c, |v| v.players.len() == 3);
        }
        assert_ne!(a.view().mod_bits & world::STATION_AUDIO, 0);
        assert_eq!(bot.view().mod_bits & world::STATION_AUDIO, 0);
        let told = |c: &Client, want: serde_json::Value| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if c.events().iter().any(|e| matches!(e, Event::Script { name, args } if name == crate::station::STATION_EVENT && args == &vec![want.clone()])) {
                    return true;
                }
                if Instant::now() > deadline { return false; }
                std::thread::sleep(Duration::from_millis(20));
            }
        };

        a.send_state(PlayerState { seq: 1, pos: [0.0; 3], vehicle: 0xABC, seat: -1, flags: flags::IN_VEHICLE | flags::DRIVER, ..PlayerState::default() });
        near.send_state(PlayerState { seq: 1, pos: [12.0, 0.0, 0.0], ..PlayerState::default() });
        far.send_state(PlayerState { seq: 1, pos: [crate::station::STATION_RANGE + 40.0, 0.0, 0.0], ..PlayerState::default() });
        bot.send_state(PlayerState { seq: 1, pos: [3.0, 0.0, 0.0], ..PlayerState::default() });
        wait_for(&near, |v| v.states.contains_key(&ia));
        wait_for(&far, |v| v.states.len() == 3);

        // No station on the air: nothing is heard, whatever a car says.
        let tuned = VehicleRadio { flags: RADIO_ENABLED, station_hash: SERVER_STATION_HASH, ..Default::default() };
        a.send_radio(EntityRef::Player(0), 1, tuned);
        wait_for(&near, |v| v.player_radios.contains_key(&ia));
        assert!(!h.station_heard());
        assert_eq!(h.send_station_audio(1, &[0x78, 1, 2]), 0);

        h.set_station(Some("Test FM".into()));
        assert!(told(&near, serde_json::json!("Test FM")));
        assert!(told(&far, serde_json::json!("Test FM")), "everyone who takes it is told, near a car or not");
        std::thread::sleep(Duration::from_millis(300));
        assert!(!bot.events().iter().any(|e| matches!(e, Event::Script { name, .. } if name == crate::station::STATION_EVENT)));

        // The driver and the one near hear it; the far one and the bot don't.
        // (A player's own car plays only while their state says they drive it.)
        a.send_state(PlayerState { seq: 2, pos: [0.0; 3], vehicle: 0xABC, seat: -1, flags: flags::IN_VEHICLE | flags::DRIVER, ..PlayerState::default() });
        std::thread::sleep(Duration::from_millis(150));
        assert!(h.station_heard());
        let mut sent = 0;
        for seq in 0..5 {
            sent = h.send_station_audio(seq, &[0x78, seq as u8, 9]);
        }
        assert_eq!(sent, 2);
        let heard = |c: &Client| {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut got = Vec::new();
            while got.len() < 5 && Instant::now() < deadline {
                got.extend(c.take_station_audio().into_iter().map(|(seq, opus, _)| (seq, opus.to_vec())));
                std::thread::sleep(Duration::from_millis(10));
            }
            got
        };
        let got = heard(&near);
        assert_eq!(got.len(), 5, "datagrams on loopback");
        assert!(got.contains(&(4, vec![0x78, 4, 9])));
        assert_eq!(heard(&a).len(), 5);
        std::thread::sleep(Duration::from_millis(200));
        assert!(far.take_station_audio().is_empty());
        assert!(bot.take_station_audio().is_empty());

        // Another station on the car: no one hears the server's any more
        // (once the audience is worked out again).
        a.send_radio(EntityRef::Player(0), 2, VehicleRadio { station_hash: 0x1111_2222, ..tuned });
        wait_for(&near, |v| v.player_radios.get(&ia).is_some_and(|r| r.0 == 2));
        std::thread::sleep(crate::station::AUDIENCE_EVERY + Duration::from_millis(50));
        assert!(!h.station_heard());

        // Off the air: games are told so.
        h.set_station(None);
        assert!(told(&near, serde_json::Value::Null));
        drop((a, near, far, bot, server));
    }

    #[test]
    fn only_a_held_peer_keeps_the_zone() {
        let (_rt, server, addr) = serve();
        let h = server.handle();
        let key = Identity::generate().unwrap();
        let join = || Client::connect(&addr, "returning", Identity::from_pkcs8(key.pkcs8()).unwrap()).unwrap();
        let mut a = join();
        let id = wait_for(&a, |v| v.id.is_some()).id.unwrap();
        for zone in [1000 + id, 5] {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !h.set_zone(id, zone) {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(10));
            }
            a.close_for_now();
            let b = join();
            assert_eq!(wait_for(&b, |v| v.id.is_some()).id, Some(id));
            assert_eq!(h.zone(id), Some(zone));
            b.close();
            let end = std::time::Instant::now() + Duration::from_secs(5);
            while h.zone(id).is_some() {
                assert!(std::time::Instant::now() < end);
                std::thread::sleep(Duration::from_millis(10));
            }
            let c = join();
            assert_eq!(wait_for(&c, |v| v.id.is_some()).id, Some(id));
            assert_eq!(h.zone(id), Some(0));
            a = c;
        }
        drop(a);
    }

    /// A server that has chosen a start zone keeps new players out of zone 0:
    /// nobody there is told they joined, and their own Welcome holds nobody
    /// from there. Zone 0 is back with `set_join_zone(0)`, and a script's
    /// `set_zone` moves them in as before.
    #[test]
    fn a_chosen_start_zone_keeps_new_players_out_of_zone_0() {
        let (_rt, server, addr) = serve();
        let h = server.handle();
        let holder = Arc::new(());
        let a = Client::connect(&addr, "alice", Identity::generate().unwrap()).unwrap();
        let ia = wait_for(&a, |v| v.id.is_some()).id.unwrap();
        a.spawn_object(ObjectKind::Vehicle, 7, [0.0; 3], 0.0);
        wait_for(&a, |v| v.objects.len() == 1);

        assert!(h.set_join_zone(&holder, 50, false));
        let b = Client::connect(&addr, "bob", Identity::generate().unwrap()).unwrap();
        let vb = wait_for(&b, |v| v.id.is_some());
        let ib = vb.id.unwrap();
        assert_eq!(h.zone(ib), Some(50));
        assert!(
            vb.players.is_empty() && vb.objects.is_empty(),
            "b's Welcome holds nobody from zone 0: {vb:?}"
        );

        // Zone 0 again: the next player is told about alice only, and alice,
        // who hears of them, never heard of bob (the same stream, in order).
        h.stop_join_zone(&holder);
        let c = Client::connect(&addr, "cara", Identity::generate().unwrap()).unwrap();
        let vc = wait_for(&c, |v| v.id.is_some());
        let ic = vc.id.unwrap();
        assert_eq!(h.zone(ic), Some(0));
        assert_eq!(
            vc.players.keys().copied().collect::<Vec<_>>(),
            vec![ia],
            "{vc:?}"
        );
        let va = wait_for(&a, |v| v.players.contains_key(&ic));
        assert!(!va.players.contains_key(&ib), "a never heard of b: {va:?}");
        assert!(
            b.view().players.is_empty(),
            "b, in zone 50, sees nobody from zone 0"
        );

        // The script that placed them moves them on, as it does today.
        assert!(h.set_zone(ib, 0));
        assert!(
            wait_for(&a, |v| v.players.contains_key(&ib))
                .players
                .contains_key(&ib)
        );
        let vb = wait_for(&b, |v| v.players.len() == 2 && v.objects.len() == 1);
        assert_eq!((vb.players.len(), vb.objects.len()), (2, 1), "{vb:?}");
    }

    /// `own`: each new player gets a zone of their own, `n` + their number,
    /// and one that would not fit is refused.
    #[test]
    fn a_start_zone_of_their_own_is_the_number_plus_the_id() {
        let (_rt, server, addr) = serve();
        let h = server.handle();
        let holder = Arc::new(());
        assert!(
            !h.set_join_zone(&holder, u32::MAX, true),
            "n + id overflows"
        );
        assert!(h.set_join_zone(&holder, 1000, true));
        let a = Client::connect(&addr, "alice", Identity::generate().unwrap()).unwrap();
        let ia = wait_for(&a, |v| v.id.is_some()).id.unwrap();
        let b = Client::connect(&addr, "bob", Identity::generate().unwrap()).unwrap();
        let vb = wait_for(&b, |v| v.id.is_some());
        let ib = vb.id.unwrap();
        assert_eq!((h.zone(ia), h.zone(ib)), (Some(1000 + ia), Some(1000 + ib)));
        assert!(
            vb.players.is_empty(),
            "alone in a zone of their own: {vb:?}"
        );
        // 0 is today's behaviour, also without own.
        assert!(h.set_join_zone(&holder, 0, false));
        let c = Client::connect(&addr, "cara", Identity::generate().unwrap()).unwrap();
        let ic = wait_for(&c, |v| v.id.is_some()).id.unwrap();
        assert_eq!(h.zone(ic), Some(0));
    }

    /// A player who comes back while their place is held keeps the zone
    /// they were in, not the start zone; one who left for good is new.
    #[test]
    fn a_reconnect_keeps_its_zone_whatever_the_start_zone_is() {
        let (_rt, server, addr) = serve();
        let h = server.handle();
        let holder = Arc::new(());
        assert!(h.set_join_zone(&holder, 2000, true));
        let key = Identity::generate().unwrap();
        let join = || {
            Client::connect(
                &addr,
                "returning",
                Identity::from_pkcs8(key.pkcs8()).unwrap(),
            )
            .unwrap()
        };
        let a = join();
        let id = wait_for(&a, |v| v.id.is_some()).id.unwrap();
        assert_eq!(h.zone(id), Some(2000 + id));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !h.set_zone(id, 5) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(h.set_join_zone(&holder, 3000, false));
        a.close_for_now();
        let b = join();
        assert_eq!(wait_for(&b, |v| v.id.is_some()).id, Some(id));
        assert_eq!(h.zone(id), Some(5), "held: the zone it was in");
        b.close();
        let end = Instant::now() + Duration::from_secs(5);
        while h.zone(id).is_some() {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(10));
        }
        let c = join();
        assert_eq!(wait_for(&c, |v| v.id.is_some()).id, Some(id));
        assert_eq!(h.zone(id), Some(3000), "gone for good: new");
    }

    /// The last resource to set the start zone holds it; one that did not
    /// set it last cannot take it back, and it is 0 again when the holder does.
    #[test]
    fn only_the_last_to_set_the_start_zone_gives_it_up() {
        let (_rt, server, addr) = serve();
        let h = server.handle();
        let (first, second) = (Arc::new(()), Arc::new(()));
        let zone_of_next = |name: &str| {
            let c = Client::connect(&addr, name, Identity::generate().unwrap()).unwrap();
            let id = wait_for(&c, |v| v.id.is_some()).id.unwrap();
            (h.zone(id), c)
        };
        assert!(h.set_join_zone(&first, 10, false));
        assert!(h.set_join_zone(&second, 20, false));
        h.stop_join_zone(&first);
        let (zone, _a) = zone_of_next("alice");
        assert_eq!(zone, Some(20), "the first stopping leaves the second's");
        h.stop_join_zone(&second);
        let (zone, _b) = zone_of_next("bob");
        assert_eq!(zone, Some(0));
        // Setting 0 gives up what another held.
        assert!(h.set_join_zone(&first, 10, false));
        assert!(h.set_join_zone(&second, 0, false));
        let (zone, _c) = zone_of_next("cara");
        assert_eq!(zone, Some(0));
    }

    #[derive(Default)]
    struct WantedRecorder(std::sync::Mutex<Vec<String>>);

    impl server::Scripts for WantedRecorder {
        fn joined(&self, _: &PlayerInfo) {}
        fn left(&self, _: &PlayerInfo, _: &'static str) {}
        fn event(&self, _: u32, _: String, _: Vec<serde_json::Value>) {}
        fn command(&self, _: u32, line: String) {
            self.0.lock().unwrap().push(format!("cmd {line}"));
        }
        fn wanted_changed(&self, player: &PlayerInfo, level: u8, previous: u8) {
            self.0
                .lock()
                .unwrap()
                .push(format!("wanted {} {level}<-{previous}", player.id));
        }
        fn busted(&self, player: &PlayerInfo, pos: [f32; 3], wanted: u8) {
            self.0
                .lock()
                .unwrap()
                .push(format!("busted {} {pos:?} {wanted}", player.id));
        }
        fn ped_killed(
            &self,
            player: &PlayerInfo,
            model: u64,
            weapon: u64,
            pos: [f32; 3],
            is_law: bool,
        ) {
            self.0.lock().unwrap().push(format!(
                "ped {} {model} {weapon} {pos:?} {is_law}",
                player.id
            ));
        }
    }

    #[test]
    fn wanted_off_clamps_or_ignores_reports_while_default_enables_wanted() {
        let (_rt_def, def_server, def_addr) = serve();
        let def_client =
            Client::connect(&def_addr, "default", Identity::generate().unwrap()).unwrap();
        let def_w = wait_for(&def_client, |v| v.world.is_some())
            .world
            .unwrap()
            .0;
        assert!(def_w.effective_wanted());
        assert_eq!(def_w.effective_max_wanted(), MAX_WANTED_LEVEL);
        drop((def_client, def_server));

        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = server::ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            max_players: 8,
            wanted: false,
            ..Default::default()
        };
        let server = rt.block_on(server::start(options, |_| {})).unwrap();
        let rec = std::sync::Arc::new(WantedRecorder::default());
        server.set_scripts(rec.clone());
        let handle = server.handle();

        let a = Client::connect(
            &server.addr.to_string(),
            "alice",
            Identity::generate().unwrap(),
        )
        .unwrap();
        let id = id_of(&a);
        let w = wait_for(&a, |v| v.world.is_some()).world.unwrap().0;
        assert!(!w.effective_wanted());
        assert_eq!(w.effective_max_wanted(), 0);
        assert_eq!(handle.wanted_level(id), Some(0));
        assert_eq!(handle.wanted_level(999), None);
        assert!(!handle.set_wanted(id, 2));

        a.send_state(PlayerState {
            seq: 1,
            pos: [1.0, 2.0, 3.0],
            ..PlayerState::default()
        });
        until(|| handle.player(id).is_some_and(|p| p.1.is_some()));

        a.wanted_changed(3);
        a.busted([1.0, 2.0, 3.0], 2);
        a.ped_killed(0x42, 0x99, [1.0, 2.0, 3.0], true);
        a.command("barrier");
        until(|| rec.0.lock().unwrap().iter().any(|s| s == "cmd barrier"));
        assert_eq!(*rec.0.lock().unwrap(), vec!["cmd barrier".to_owned()]);
        assert_eq!(handle.wanted_level(id), Some(0));

        assert!(handle.clear_wanted(id));
        assert_eq!(
            event(&a, |e| matches!(e, Event::WantedClear)),
            Some(Event::WantedClear)
        );
        assert!(handle.set_wanted(id, 0));
        assert_eq!(
            event(&a, |e| matches!(e, Event::WantedClear)),
            Some(Event::WantedClear)
        );
        drop((a, server));
    }

    #[test]
    fn wanted_ai_enabled_clamps_notifies_scripts_and_delivers_commands() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = server::ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            max_players: 8,
            world: World {
                wanted: Some(true),
                max_wanted: Some(3),
                ..World::default()
            },
            ..Default::default()
        };
        let server = rt.block_on(server::start(options, |_| {})).unwrap();
        let rec = std::sync::Arc::new(WantedRecorder::default());
        server.set_scripts(rec.clone());
        let handle = server.handle();

        let a = Client::connect(
            &server.addr.to_string(),
            "alice",
            Identity::generate().unwrap(),
        )
        .unwrap();
        let id = id_of(&a);
        let w = wait_for(&a, |v| v.world.is_some()).world.unwrap().0;
        assert!(w.effective_wanted());
        assert_eq!(w.effective_max_wanted(), 3);

        a.send_state(PlayerState {
            seq: 1,
            pos: [10.0, 20.0, 30.0],
            ..PlayerState::default()
        });
        until(|| handle.player(id).is_some_and(|p| p.1.is_some()));

        // WantedChanged clamps to max_wanted (3) and fires only on actual changes.
        a.wanted_changed(5);
        a.wanted_changed(4);
        a.wanted_changed(3);
        a.wanted_changed(1);
        a.wanted_changed(0);

        // Busted validates active stars and finite/in-reach pos, clamps to zone max_wanted,
        // resets wanted_level to 0, and enforces cooldown.
        a.wanted_changed(3);
        a.busted([200_000.0, 0.0, 0.0], 3);
        a.busted([f32::NAN, 0.0, 0.0], 3);
        a.busted([10.0, 20.0, 30.0], 9);
        a.wanted_changed(2);
        a.busted([11.0, 22.0, 33.0], 2);

        // PedKilled validates non-zero model and finite/in-reach pos.
        a.ped_killed(0, 7, [1.0, 2.0, 3.0], true);
        a.ped_killed(99, 7, [150_000.0, 0.0, 0.0], false);
        a.ped_killed(99, 7, [f32::INFINITY, 0.0, 0.0], false);
        a.ped_killed(0x42, 0x99, [5.0, -6.0, 7.0], true);

        a.command("barrier1");
        until(|| rec.0.lock().unwrap().iter().any(|s| s == "cmd barrier1"));
        assert_eq!(
            *rec.0.lock().unwrap(),
            vec![
                format!("wanted {id} 3<-0"),
                format!("wanted {id} 1<-3"),
                format!("wanted {id} 0<-1"),
                format!("wanted {id} 3<-0"),
                format!("busted {id} [10.0, 20.0, 30.0] 3"),
                format!("wanted {id} 0<-3"),
                format!("wanted {id} 2<-0"),
                format!("ped {id} 66 153 [5.0, -6.0, 7.0] true"),
                "cmd barrier1".to_owned(),
            ],
        );
        assert_eq!(handle.wanted_level(id), Some(2));

        // After the 2 s busted cooldown, a subsequent Busted report is accepted and resets stars.
        std::thread::sleep(Duration::from_millis(2100));
        a.busted([1.0, 2.0, 3.0], 2);
        a.command("barrier2");
        until(|| rec.0.lock().unwrap().iter().any(|s| s == "cmd barrier2"));
        assert!(
            rec.0
                .lock()
                .unwrap()
                .contains(&format!("busted {id} [1.0, 2.0, 3.0] 2"))
        );
        assert!(
            rec.0
                .lock()
                .unwrap()
                .contains(&format!("wanted {id} 0<-2"))
        );
        assert_eq!(handle.wanted_level(id), Some(0));

        // Server-initiated set_wanted (clamped to max_wanted) and clear_wanted do not
        // optimistically mutate server wanted_level until the client confirms via WantedChanged.
        assert!(handle.set_wanted(id, 5));
        assert_eq!(handle.wanted_level(id), Some(0));
        assert_eq!(
            event(&a, |e| matches!(e, Event::WantedSet(_))),
            Some(Event::WantedSet(3))
        );
        a.wanted_changed(3);
        until(|| handle.wanted_level(id) == Some(3));
        assert!(handle.clear_wanted(id));
        assert_eq!(handle.wanted_level(id), Some(3));
        assert_eq!(
            event(&a, |e| matches!(e, Event::WantedClear)),
            Some(Event::WantedClear)
        );
        a.wanted_changed(0);
        until(|| handle.wanted_level(id) == Some(0));
        drop((a, server));
    }

    #[test]
    fn throttled_wanted_zero_after_rejected_busted_flushes_on_refill() {
        let (_rt, server, addr) = serve();
        let rec = std::sync::Arc::new(WantedRecorder::default());
        server.set_scripts(rec.clone());
        let handle = server.handle();

        let a = Client::connect(&addr, "alice", Identity::generate().unwrap()).unwrap();
        let id = id_of(&a);

        // Exhaust the 10-message wanted_limit burst, ending on 2 stars.
        for i in 0..10 {
            a.wanted_changed(if i % 2 == 0 { 1 } else { 2 });
        }
        // Immediately follow with a rejected Busted (no position reported yet)
        // plus a throttled differing transition (3 then 0): the latest level (0)
        // stays pending and flushes once the allowance refills.
        a.busted([100.0, 200.0, 300.0], 2);
        a.wanted_changed(3);
        a.wanted_changed(0);

        until(|| {
            handle.wanted_level(id) == Some(0)
                && rec
                    .0
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|e| e == &format!("wanted {id} 0<-2"))
        });
        let seen = rec.0.lock().unwrap().clone();
        assert!(
            !seen.iter().any(|e| e.starts_with(&format!("busted {id}"))),
            "rejected bust must not fire script callback: {seen:?}"
        );
        drop((a, server));
    }

    #[test]
    fn zone_wanted_overrides_and_world_updates_sync_and_clear() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = server::ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            max_players: 8,
            world: World {
                wanted: Some(true),
                max_wanted: Some(4),
                ..World::default()
            },
            ..Default::default()
        };
        let server = rt.block_on(server::start(options, |_| {})).unwrap();
        let handle = server.handle();
        let addr = server.addr.to_string();

        let a = Client::connect(&addr, "alice", Identity::generate().unwrap()).unwrap();
        let b = Client::connect(&addr, "bob", Identity::generate().unwrap()).unwrap();
        let (ia, ib) = (id_of(&a), id_of(&b));
        until(|| handle.set_zone(ia, 7));

        assert!(handle.set_wanted(ia, 3));
        assert!(handle.set_wanted(ib, 3));
        assert_eq!(
            event(&a, |e| matches!(e, Event::WantedSet(_))),
            Some(Event::WantedSet(3))
        );
        assert_eq!(
            event(&b, |e| matches!(e, Event::WantedSet(_))),
            Some(Event::WantedSet(3))
        );
        a.wanted_changed(3);
        b.wanted_changed(3);
        until(|| handle.wanted_level(ia) == Some(3) && handle.wanted_level(ib) == Some(3));
        assert_eq!(handle.zone_wanted(7), None);

        // Disabling wanted in zone 7 updates zone 7 only and sends WantedClear.
        handle.set_zone_wanted(7, Some(false));
        assert_eq!(handle.zone_wanted(7), Some(false));
        assert_eq!(handle.wanted_level(ia), Some(0));
        assert_eq!(handle.wanted_level(ib), Some(3));
        let va = wait_for(&a, |v| v.world.is_some_and(|(w, _)| !w.effective_wanted()));
        assert!(!va.world.unwrap().0.effective_wanted());
        assert_eq!(va.world.unwrap().0.effective_max_wanted(), 0);
        assert_eq!(
            event(&a, |e| matches!(e, Event::WantedClear)),
            Some(Event::WantedClear)
        );
        assert!(!handle.set_wanted(ia, 2));
        assert!(b.view().world.unwrap().0.effective_wanted());

        // Moving b into zone 7 also updates its World and clears its wanted level.
        until(|| handle.set_zone(ib, 7));
        assert_eq!(handle.wanted_level(ib), Some(0));
        let vb = wait_for(&b, |v| v.world.is_some_and(|(w, _)| !w.effective_wanted()));
        assert!(!vb.world.unwrap().0.effective_wanted());
        assert_eq!(
            event(&b, |e| matches!(e, Event::WantedClear)),
            Some(Event::WantedClear)
        );

        // Clearing the zone override restores inheritance of global wanted = true.
        handle.set_zone_wanted(7, None);
        assert_eq!(handle.zone_wanted(7), None);
        for c in [&a, &b] {
            let v = wait_for(c, |v| v.world.is_some_and(|(w, _)| w.effective_wanted()));
            assert_eq!(v.world.unwrap().0.effective_max_wanted(), 4);
        }
        assert!(handle.set_wanted(ia, 4));
        assert_eq!(
            event(&a, |e| matches!(e, Event::WantedSet(_))),
            Some(Event::WantedSet(4))
        );
        a.wanted_changed(4);
        until(|| handle.wanted_level(ia) == Some(4));

        // Global set_world lowering max_wanted clamps server state; disabling clears and notifies.
        handle.set_world(|w| w.max_wanted = Some(2));
        assert_eq!(handle.wanted_level(ia), Some(2));
        handle.set_world(|w| w.wanted = Some(false));
        assert_eq!(handle.wanted_level(ia), Some(0));
        assert_eq!(
            event(&a, |e| matches!(e, Event::WantedClear)),
            Some(Event::WantedClear)
        );
        drop((a, b, server));
    }

    #[test]
    fn legacy_client_without_wanted_bit_never_receives_wanted_messages() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = server::ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            max_players: 8,
            world: World {
                wanted: Some(true),
                max_wanted: Some(3),
                ..World::default()
            },
            ..Default::default()
        };
        let server = rt.block_on(server::start(options, |_| {})).unwrap();
        let handle = server.handle();
        let addr = server.addr.to_string();

        let old_none =
            Client::connect_with_mod_bits(&addr, "old-none", Identity::generate().unwrap(), None)
                .unwrap();
        let old_b193 = Client::connect_with_mod_bits(
            &addr,
            "old-b193",
            Identity::generate().unwrap(),
            Some(world::COMPACT_POSE | world::COMPACT_STATE | world::SHARED_WANTED),
        )
        .unwrap();

        for c in [&old_none, &old_b193] {
            let id = id_of(c);
            let v = wait_for(c, |v| v.world.is_some());
            assert!(v.world.unwrap().0.effective_wanted());
            assert_eq!(v.mod_bits & world::WANTED, 0);
            assert!(!handle.set_wanted(id, 2));
            assert!(!handle.set_wanted(id, 0));
            assert!(!handle.clear_wanted(id));
            assert_eq!(handle.wanted_level(id), Some(0));
        }

        // Trigger every server path that would emit WantedClear for WANTED-capable peers.
        handle.set_zone_wanted(0, Some(false));
        let id_none = id_of(&old_none);
        until(|| handle.set_zone(id_none, 4));
        handle.set_world(|w| w.wanted = Some(false));

        for c in [&old_none, &old_b193] {
            let mut seen = Vec::new();
            c.command("barrier");
            until(|| {
                seen.extend(c.events());
                seen.iter()
                    .any(|e| matches!(e, Event::Notice(t) if t == "this server runs no resources"))
            });
            assert!(
                !seen
                    .iter()
                    .any(|e| matches!(e, Event::WantedSet(_) | Event::WantedClear)),
                "legacy client received wanted message: {seen:?}",
            );
            assert!(c.joined());
        }
        drop((old_none, old_b193, server));
    }

    #[test]
    fn modern_client_drops_wanted_messages_against_legacy_server() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let (config, _, _) = tls::server_config(None, false).unwrap();
        let endpoint = rt
            .block_on(async { quinn::Endpoint::server(config, "127.0.0.1:0".parse().unwrap()) })
            .unwrap();
        let at = endpoint.local_addr().unwrap();
        rt.spawn(async move {
            let conn = endpoint.accept().await.unwrap().await.unwrap();
            let (mut send, mut recv) = conn.accept_bi().await.unwrap();
            assert!(matches!(
                proto::read_msg::<proto::ClientMsg>(&mut recv).await,
                Ok(Some(proto::ClientMsg::Hello { .. })),
            ));
            let challenge = proto::ServerMsg::Challenge {
                nonce: tls::hex(&[7; 32]),
                fluxer_required: None,
                catalogue: None,
            };
            proto::write_msg(&mut send, &challenge).await.unwrap();
            assert!(matches!(
                proto::read_msg::<proto::ClientMsg>(&mut recv).await,
                Ok(Some(proto::ClientMsg::Proof { .. })),
            ));
            let welcome = proto::ServerMsg::Welcome {
                id: 1,
                players: Vec::new(),
                world: World::default(),
                objects: Vec::new(),
                resources: Vec::new(),
                street_session: None,
                vehicle_looks: Some(true),
                mod_v1: Some(world::COMPACT_POSE | world::COMPACT_STATE | world::SHARED_WANTED),
                things: None,
                same_build: None,
                console: None,
                discord: None,
            };
            proto::write_msg(&mut send, &welcome).await.unwrap();
            let next = proto::read_msg::<proto::ClientMsg>(&mut recv)
                .await
                .unwrap();
            assert_eq!(
                next,
                Some(proto::ClientMsg::Command {
                    line: "barrier".into()
                })
            );
            let notice = proto::ServerMsg::Notice { text: "ok".into() };
            proto::write_msg(&mut send, &notice).await.unwrap();
            conn.closed().await;
        });

        let c = Client::connect(&at.to_string(), "modern", Identity::generate().unwrap()).unwrap();
        let v = wait_for(&c, |v| v.id.is_some());
        assert_eq!(v.mod_bits & world::WANTED, 0);
        assert_ne!(v.mod_bits & world::SHARED_WANTED, 0);
        c.wanted_changed(3);
        c.busted([1.0, 2.0, 3.0], 3);
        c.ped_killed(7, 9, [1.0, 2.0, 3.0], true);
        c.command("barrier");
        assert_eq!(
            event(&c, |e| matches!(e, Event::Notice(t) if t == "ok")),
            Some(Event::Notice("ok".into())),
        );
        drop(c);
    }

    #[test]
    fn shared_wanted_supports_six_stars_respects_max_wanted_and_quiet_zones() {
        let (_rt, server, addr) = serve();
        let h = server.handle();
        let driver = Client::connect(&addr, "driver", Identity::generate().unwrap()).unwrap();
        let rider = Client::connect(&addr, "rider", Identity::generate().unwrap()).unwrap();
        let a = wait_for(&driver, |v| v.players.len() == 1).id.unwrap();
        let b = id_of(&rider);
        driver.spawn_object(ObjectKind::Vehicle, 99, [0.0; 3], 0.0);
        let car = *wait_for(&rider, |v| v.objects.len() == 1)
            .objects
            .keys()
            .next()
            .unwrap();
        let driving = PlayerState {
            seq: 1,
            health: 100,
            seat: -1,
            vehicle: 99,
            seat_parent: car,
            flags: flags::DRIVER | flags::IN_VEHICLE,
            ..Default::default()
        };
        driver.send_state(driving);
        rider.send_state(PlayerState {
            seat: 0,
            flags: flags::IN_VEHICLE,
            ..driving
        });
        until(|| h.seat(a) == Some(Some((car, true))) && h.seat(b) == Some(Some((car, false))));

        // Omitting World::max_wanted preserves full 6-star shared rides (MAX_WANTED_LEVEL == 6).
        driver.report_wanted(car, 6);
        driver.spawn_object(ObjectKind::Vehicle, 100, [0.0; 3], 0.0);
        wait_for(&rider, |v| v.objects.len() == 2);
        rider.report_wanted(car, 0);
        let v = wait_for(&rider, |v| v.shared_wanted.is_some());
        assert_eq!(
            v.shared_wanted.map(|(o, from, n, _)| (o, from, n)),
            Some((car, a, 6)),
        );

        // Lowering World::max_wanted clamps shared stars to the new cap.
        h.set_world(|w| w.max_wanted = Some(4));
        wait_for(&rider, |v| {
            v.world.is_some_and(|(w, _)| w.effective_max_wanted() == 4)
        });
        // Reset ride peak to 0, then report 6 again: passenger receives 4.
        driver.report_wanted(car, 0);
        driver.spawn_object(ObjectKind::Vehicle, 104, [0.0; 3], 0.0);
        wait_for(&rider, |v| v.objects.len() == 3);
        rider.report_wanted(car, 0);
        rider.report_wanted(car, 6);
        rider.spawn_object(ObjectKind::Vehicle, 103, [0.0; 3], 0.0);
        wait_for(&driver, |v| v.objects.len() == 4);
        driver.report_wanted(car, 0);
        let dv = wait_for(&driver, |v| v.shared_wanted.is_some());
        assert_eq!(
            dv.shared_wanted.map(|(o, from, n, _)| (o, from, n)),
            Some((car, b, 4)),
        );

        // Turning zone 0 quiet stops shared stars too.
        h.set_zone_ambient(0, false);
        wait_for(&rider, |v| {
            v.world.is_some_and(|(w, _)| !w.effective_wanted())
        });
        rider.report_wanted(car, 4);
        rider.spawn_object(ObjectKind::Vehicle, 101, [0.0; 3], 0.0);
        wait_for(&driver, |v| v.objects.len() == 5);
        driver.report_wanted(car, 0);
        driver.spawn_object(ObjectKind::Vehicle, 102, [0.0; 3], 0.0);
        wait_for(&rider, |v| v.objects.len() == 6);
        assert_eq!(
            driver.view().shared_wanted.map(|(o, from, n, _)| (o, from, n)),
            Some((car, b, 4)),
        );
        drop((driver, rider, server));
    }

    #[test]
    fn wanted_busted_and_ped_killed_enforce_server_authority() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = server::ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            max_players: 8,
            world: World {
                wanted: Some(true),
                max_wanted: Some(3),
                ..World::default()
            },
            ..Default::default()
        };
        let server = rt.block_on(server::start(options, |_| {})).unwrap();
        let rec = std::sync::Arc::new(WantedRecorder::default());
        server.set_scripts(rec.clone());
        let handle = server.handle();

        let a = Client::connect(
            &server.addr.to_string(),
            "wanted-client",
            Identity::generate().unwrap(),
        )
        .unwrap();
        let id = id_of(&a);
        wait_for(&a, |v| v.world.is_some());

        // Before the client reports any PlayerState (p.pos == None), both Busted and PedKilled
        // are rejected even when wanted_level > 0.
        a.wanted_changed(3);
        a.busted([0.0, 0.0, 0.0], 3);
        a.ped_killed(0x42, 0x99, [0.0, 0.0, 0.0], true);
        a.command("no_pos");
        until(|| rec.0.lock().unwrap().iter().any(|s| s == "cmd no_pos"));
        assert_eq!(
            *rec.0.lock().unwrap(),
            vec![format!("wanted {id} 3<-0"), "cmd no_pos".to_owned()],
        );
        assert_eq!(handle.wanted_level(id), Some(3));

        // Report a position at the origin, then verify reach bounds (>50 m / >150 m) and wanted==0.
        a.send_state(PlayerState {
            seq: 1,
            pos: [0.0, 0.0, 0.0],
            ..PlayerState::default()
        });
        until(|| {
            handle
                .player(id)
                .is_some_and(|p| p.1 == Some([0.0, 0.0, 0.0]))
        });
        rec.0.lock().unwrap().clear();

        a.busted([50.5, 0.0, 0.0], 3);
        a.busted([5.0, 0.0, 0.0], 0);
        a.ped_killed(0x42, 0x99, [150.5, 0.0, 0.0], false);
        a.command("out_of_reach");
        until(|| {
            rec.0
                .lock()
                .unwrap()
                .iter()
                .any(|s| s == "cmd out_of_reach")
        });
        assert_eq!(*rec.0.lock().unwrap(), vec!["cmd out_of_reach".to_owned()]);
        assert_eq!(handle.wanted_level(id), Some(3));

        // Valid Busted followed by the client's normal WantedChanged(0) edge:
        // Busted fires once, wanted_changed(0<-2) fires once (trailing 0 is a no-op).
        rec.0.lock().unwrap().clear();
        a.wanted_changed(2);
        a.busted([49.0, 0.0, 0.0], 5);
        a.wanted_changed(0);
        a.ped_killed(0x42, 0x99, [149.0, 0.0, 0.0], true);
        a.command("valid_clamped");
        until(|| {
            rec.0
                .lock()
                .unwrap()
                .iter()
                .any(|s| s == "cmd valid_clamped")
        });
        assert_eq!(
            *rec.0.lock().unwrap(),
            vec![
                format!("wanted {id} 2<-3"),
                format!("busted {id} [49.0, 0.0, 0.0] 2"),
                format!("wanted {id} 0<-2"),
                format!("ped {id} 66 153 [149.0, 0.0, 0.0] true"),
                "cmd valid_clamped".to_owned(),
            ],
        );
        assert_eq!(handle.wanted_level(id), Some(0));

        // Cooldown-rejected Busted followed by the normal WantedChanged(0) edge must NOT
        // leave the server's wanted_level stale: no busted event, wanted_level clears to 0.
        rec.0.lock().unwrap().clear();
        a.wanted_changed(2);
        a.busted([0.0, 0.0, 0.0], 2);
        a.wanted_changed(0);
        a.command("rejected_cooldown");
        until(|| {
            rec.0
                .lock()
                .unwrap()
                .iter()
                .any(|s| s == "cmd rejected_cooldown")
        });
        assert_eq!(
            *rec.0.lock().unwrap(),
            vec![
                format!("wanted {id} 2<-0"),
                format!("wanted {id} 0<-2"),
                "cmd rejected_cooldown".to_owned(),
            ],
        );
        assert_eq!(handle.wanted_level(id), Some(0));

        // Position-rejected Busted followed by WantedChanged(0) likewise clears server state.
        rec.0.lock().unwrap().clear();
        a.wanted_changed(3);
        a.busted([80.0, 0.0, 0.0], 3);
        a.wanted_changed(0);
        a.command("rejected_pos");
        until(|| {
            rec.0
                .lock()
                .unwrap()
                .iter()
                .any(|s| s == "cmd rejected_pos")
        });
        assert_eq!(
            *rec.0.lock().unwrap(),
            vec![
                format!("wanted {id} 3<-0"),
                format!("wanted {id} 0<-3"),
                "cmd rejected_pos".to_owned(),
            ],
        );
        assert_eq!(handle.wanted_level(id), Some(0));

        // Even after the 2 s cooldown, Busted is rejected while wanted_level == 0; raising stars
        // lets a valid bust clamp to zone_max_wanted (3) and reset wanted_level to 0.
        std::thread::sleep(Duration::from_millis(2100));
        rec.0.lock().unwrap().clear();
        a.busted([0.0, 0.0, 0.0], 2);
        a.command("zero_stars");
        until(|| rec.0.lock().unwrap().iter().any(|s| s == "cmd zero_stars"));
        assert_eq!(*rec.0.lock().unwrap(), vec!["cmd zero_stars".to_owned()]);

        rec.0.lock().unwrap().clear();
        assert!(handle.set_wanted(id, 5));
        assert_eq!(handle.wanted_level(id), Some(0));
        a.wanted_changed(5);
        until(|| handle.wanted_level(id) == Some(3));
        a.busted([0.0, 0.0, 0.0], 5);
        a.command("zone_cap");
        until(|| rec.0.lock().unwrap().iter().any(|s| s == "cmd zone_cap"));
        assert_eq!(
            *rec.0.lock().unwrap(),
            vec![
                format!("wanted {id} 3<-0"),
                format!("busted {id} [0.0, 0.0, 0.0] 3"),
                format!("wanted {id} 0<-3"),
                "cmd zone_cap".to_owned(),
            ],
        );
        assert_eq!(handle.wanted_level(id), Some(0));
        drop((a, server));

        // When wanted = true but max_wanted = 0, both Busted and PedKilled are rejected.
        let zero_opts = server::ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            max_players: 8,
            world: World {
                wanted: Some(true),
                max_wanted: Some(0),
                ..World::default()
            },
            ..Default::default()
        };
        let zero_server = rt.block_on(server::start(zero_opts, |_| {})).unwrap();
        let zero_rec = std::sync::Arc::new(WantedRecorder::default());
        zero_server.set_scripts(zero_rec.clone());
        let zero_handle = zero_server.handle();

        let z = Client::connect(
            &zero_server.addr.to_string(),
            "wanted-client",
            Identity::generate().unwrap(),
        )
        .unwrap();
        let zid = id_of(&z);
        let zw = wait_for(&z, |v| v.world.is_some()).world.unwrap().0;
        assert!(zw.effective_wanted());
        assert_eq!(zw.effective_max_wanted(), 0);
        z.send_state(PlayerState {
            seq: 1,
            pos: [0.0, 0.0, 0.0],
            ..PlayerState::default()
        });
        until(|| zero_handle.player(zid).is_some_and(|p| p.1.is_some()));

        assert!(!zero_handle.set_wanted(zid, 2));
        z.wanted_changed(2);
        z.busted([0.0, 0.0, 0.0], 2);
        z.ped_killed(0x42, 0x99, [0.0, 0.0, 0.0], true);
        z.command("max_zero");
        until(|| {
            zero_rec
                .0
                .lock()
                .unwrap()
                .iter()
                .any(|s| s == "cmd max_zero")
        });
        assert_eq!(*zero_rec.0.lock().unwrap(), vec!["cmd max_zero".to_owned()]);
        drop((z, zero_server));
    }

    #[test]
    fn quiet_zone_disables_wanted_unless_explicitly_opted_in() {
        let (_rt, server, addr) = serve();
        let rec = std::sync::Arc::new(WantedRecorder::default());
        server.set_scripts(rec.clone());
        let handle = server.handle();

        let a = Client::connect(&addr, "wanted-client", Identity::generate().unwrap()).unwrap();
        let b = Client::connect(&addr, "other-zone", Identity::generate().unwrap()).unwrap();
        let (ia, ib) = (id_of(&a), id_of(&b));
        until(|| handle.set_zone(ia, 7));
        a.send_state(PlayerState {
            seq: 1,
            pos: [0.0, 0.0, 0.0],
            ..PlayerState::default()
        });
        until(|| handle.player(ia).is_some_and(|p| p.1.is_some()));

        assert!(handle.set_wanted(ia, 3));
        assert!(handle.set_wanted(ib, 3));
        assert_eq!(
            event(&a, |e| matches!(e, Event::WantedSet(_))),
            Some(Event::WantedSet(3))
        );
        assert_eq!(
            event(&b, |e| matches!(e, Event::WantedSet(_))),
            Some(Event::WantedSet(3))
        );
        a.wanted_changed(3);
        b.wanted_changed(3);
        until(|| handle.wanted_level(ia) == Some(3) && handle.wanted_level(ib) == Some(3));

        // Making zone 7 quiet disables wanted there, clears stars, and leaves zone 0 intact.
        handle.set_zone_ambient(7, false);
        assert_eq!(handle.wanted_level(ia), Some(0));
        assert_eq!(handle.wanted_level(ib), Some(3));
        let va = wait_for(&a, |v| v.world.is_some_and(|(w, _)| !w.effective_wanted()));
        assert_eq!(va.world.unwrap().0.effective_max_wanted(), 0);
        assert_eq!(
            event(&a, |e| matches!(e, Event::WantedClear)),
            Some(Event::WantedClear)
        );
        assert!(b.view().world.unwrap().0.effective_wanted());
        assert!(!handle.set_wanted(ia, 2));

        rec.0.lock().unwrap().clear();
        a.wanted_changed(3);
        a.busted([0.0, 0.0, 0.0], 2);
        a.ped_killed(0x42, 0x99, [0.0, 0.0, 0.0], true);
        a.command("quiet_off");
        until(|| rec.0.lock().unwrap().iter().any(|s| s == "cmd quiet_off"));
        assert_eq!(*rec.0.lock().unwrap(), vec!["cmd quiet_off".to_owned()]);
        assert_eq!(handle.wanted_level(ia), Some(0));

        // Explicit opt-in re-enables wanted even while zone 7 remains quiet.
        handle.set_zone_wanted(7, Some(true));
        let va = wait_for(&a, |v| v.world.is_some_and(|(w, _)| w.effective_wanted()));
        assert_eq!(va.world.unwrap().0.effective_max_wanted(), MAX_WANTED_LEVEL);
        assert!(handle.set_wanted(ia, 2));
        assert_eq!(
            event(&a, |e| matches!(e, Event::WantedSet(_))),
            Some(Event::WantedSet(2))
        );
        a.wanted_changed(2);
        until(|| handle.wanted_level(ia) == Some(2));

        rec.0.lock().unwrap().clear();
        a.wanted_changed(3);
        a.ped_killed(0x42, 0x99, [1.0, 0.0, 0.0], true);
        a.busted([1.0, 0.0, 0.0], 3);
        a.command("quiet_optin");
        until(|| rec.0.lock().unwrap().iter().any(|s| s == "cmd quiet_optin"));
        assert_eq!(
            *rec.0.lock().unwrap(),
            vec![
                format!("wanted {ia} 3<-2"),
                format!("ped {ia} 66 153 [1.0, 0.0, 0.0] true"),
                format!("busted {ia} [1.0, 0.0, 0.0] 3"),
                format!("wanted {ia} 0<-3"),
                "cmd quiet_optin".to_owned(),
            ],
        );
        assert_eq!(handle.wanted_level(ia), Some(0));

        // Toggling ambient while explicitly opted in preserves stars.
        assert!(handle.set_wanted(ia, 2));
        a.wanted_changed(2);
        until(|| handle.wanted_level(ia) == Some(2));
        handle.set_zone_ambient(7, true);
        handle.set_zone_ambient(7, false);
        assert_eq!(handle.wanted_level(ia), Some(2));

        // Dropping the explicit override falls back to quiet-zone disabled and clears stars.
        handle.set_zone_wanted(7, None);
        assert_eq!(handle.wanted_level(ia), Some(0));
        wait_for(&a, |v| v.world.is_some_and(|(w, _)| !w.effective_wanted()));
        assert_eq!(
            event(&a, |e| matches!(e, Event::WantedClear)),
            Some(Event::WantedClear)
        );

        // Re-enabling ambient restores inherited wanted = true.
        handle.set_zone_ambient(7, true);
        wait_for(&a, |v| v.world.is_some_and(|(w, _)| w.effective_wanted()));
        assert!(handle.set_wanted(ia, 1));
        a.wanted_changed(1);
        until(|| handle.wanted_level(ia) == Some(1));
        drop((a, b, server));
    }

    #[test]
    fn quiet_start_zone_keeps_shared_wanted_once_players_enter_a_wanted_zone() {
        let (_rt, server, addr) = serve();
        let handle = server.handle();
        let holder = std::sync::Arc::new(());
        assert!(handle.set_join_zone(&holder, 10, false));
        handle.set_zone_wanted(10, Some(false));

        let driver = Client::connect(&addr, "lobby-driver", Identity::generate().unwrap()).unwrap();
        let rider = Client::connect(&addr, "lobby-rider", Identity::generate().unwrap()).unwrap();
        let (a, b) = (id_of(&driver), id_of(&rider));
        let vd = wait_for(&driver, |v| v.world.is_some());
        assert!(!vd.world.unwrap().0.effective_wanted());
        assert_ne!(vd.mod_bits & world::SHARED_WANTED, 0);

        // Move both players out of the quiet lobby into zone 0 (wanted enabled).
        until(|| handle.set_zone(a, 0) && handle.set_zone(b, 0));
        wait_for(&driver, |v| v.world.is_some_and(|(w, _)| w.effective_wanted()));
        wait_for(&rider, |v| v.world.is_some_and(|(w, _)| w.effective_wanted()));

        driver.spawn_object(ObjectKind::Vehicle, 0xC0DE, [0.0; 3], 0.0);
        let car = wait_for(&rider, |v| !v.objects.is_empty())
            .objects
            .values()
            .next()
            .unwrap()
            .id;
        driver.send_state(PlayerState {
            seq: 1,
            vehicle: 0xC0DE,
            seat_parent: car,
            seat: -1,
            health: 100,
            flags: flags::DRIVER | flags::IN_VEHICLE,
            ..Default::default()
        });
        rider.send_state(PlayerState {
            seq: 1,
            vehicle: 0xC0DE,
            seat_parent: car,
            seat: 0,
            health: 100,
            flags: flags::IN_VEHICLE,
            ..Default::default()
        });
        until(|| handle.seat(a) == Some(Some((car, true))) && handle.seat(b) == Some(Some((car, false))));

        driver.report_wanted(car, 4);
        driver.spawn_object(ObjectKind::Vehicle, 0xC0DF, [0.0; 3], 0.0);
        wait_for(&rider, |v| v.objects.len() == 2);
        rider.report_wanted(car, 0);
        let shared = wait_for(&rider, |v| v.shared_wanted.is_some());
        assert_eq!(
            shared.shared_wanted.map(|(o, from, n, _)| (o, from, n)),
            Some((car, a, 4))
        );
        drop((driver, rider, server));
    }

    #[test]
    fn script_wanted_rate_limit_and_zone_wanted_deduplication() {
        let (_rt, server, addr) = serve();
        let handle = server.handle();
        let a = Client::connect(&addr, "wanted-client", Identity::generate().unwrap()).unwrap();
        let id = id_of(&a);
        wait_for(&a, |v| v.world.is_some());

        let barrier = |c: &Client| {
            let mut seen = Vec::new();
            c.command("barrier");
            until(|| {
                seen.extend(c.events());
                seen.iter()
                    .any(|e| matches!(e, Event::Notice(t) if t == "this server runs no resources"))
            });
            seen
        };

        // Rapid set_wanted / clear_wanted calls succeed up to the 10/1 s burst, then throttle.
        for i in 0..10u8 {
            if i % 2 == 0 {
                assert!(
                    handle.set_wanted(id, (i % MAX_WANTED_LEVEL) + 1),
                    "call {i}"
                );
            } else {
                assert!(handle.clear_wanted(id), "call {i}");
            }
        }
        assert_eq!(handle.wanted_level(id), Some(0));
        assert!(!handle.set_wanted(id, 4), "11th call throttled");
        assert!(
            !handle.clear_wanted(id),
            "clear_wanted shares the same allowance"
        );
        assert_eq!(handle.wanted_level(id), Some(0));

        // After one refill interval (>100 ms), calls succeed again.
        std::thread::sleep(Duration::from_millis(150));
        assert!(handle.set_wanted(id, 3));
        assert_eq!(handle.wanted_level(id), Some(0));

        // Drain earlier events before testing set_zone_wanted deduplication.
        let drained = barrier(&a);
        assert!(
            drained.contains(&Event::WantedSet(3)),
            "refilled set_wanted did not reach client: {drained:?}"
        );

        // Unchanged None is a no-op (no World or WantedClear broadcast).
        handle.set_zone_wanted(0, None);
        let seen = barrier(&a);
        assert!(
            !seen
                .iter()
                .any(|e| matches!(e, Event::World(_) | Event::WantedClear)),
            "unchanged None sent redundant messages: {seen:?}",
        );

        // Transitioning to Some(false) sends one World update and one WantedClear.
        handle.set_zone_wanted(0, Some(false));
        let seen = barrier(&a);
        assert_eq!(
            seen.iter().filter(|e| matches!(e, Event::World(_))).count(),
            1,
            "{seen:?}"
        );
        assert_eq!(
            seen.iter()
                .filter(|e| matches!(e, Event::WantedClear))
                .count(),
            1,
            "{seen:?}"
        );

        // Repeating Some(false) is a no-op.
        handle.set_zone_wanted(0, Some(false));
        let seen = barrier(&a);
        assert!(
            !seen
                .iter()
                .any(|e| matches!(e, Event::World(_) | Event::WantedClear)),
            "unchanged Some(false) sent redundant messages: {seen:?}",
        );

        // Transitioning to Some(true) sends one World update and no WantedClear; repeating is a no-op.
        handle.set_zone_wanted(0, Some(true));
        let seen = barrier(&a);
        assert_eq!(
            seen.iter().filter(|e| matches!(e, Event::World(_))).count(),
            1,
            "{seen:?}"
        );
        assert!(
            !seen.iter().any(|e| matches!(e, Event::WantedClear)),
            "{seen:?}"
        );

        handle.set_zone_wanted(0, Some(true));
        let seen = barrier(&a);
        assert!(
            !seen
                .iter()
                .any(|e| matches!(e, Event::World(_) | Event::WantedClear)),
            "unchanged Some(true) sent redundant messages: {seen:?}",
        );
        drop((a, server));
    }

    #[test]
    fn anticheat_kicks_god_mode_and_can_be_disabled() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (log_tx, log_rx) = std::sync::mpsc::channel();
        let admin_id = Identity::generate().unwrap();
        let admins = std::sync::Arc::new(std::sync::RwLock::new(std::collections::HashSet::from([admin_id.public_hex()])));
        let options = server::ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, anticheat: server::AnticheatMode::Kick, ..Default::default() };
        assert_eq!(server::ServerOptions::default().anticheat, server::AnticheatMode::Off, "anticheat must be opt-in by default");
        let server = rt.block_on(server::start_with_admins(options, None, admins, move |line| { let _ = log_tx.send(line); })).unwrap();
        server.handle().start_resource(Bundle::new("chat", vec![], Default::default()));
        let addr = server.addr.to_string();

        // When enabled: a non-admin absorbing PvP damage without losing HP/armour is kicked;
        // a legit player, an armoured player, a resource-exempt non-admin, and an admin all stay connected.
        let attacker = Client::connect(&addr, "attacker", Identity::generate().unwrap()).unwrap();
        let cheater = Client::connect(&addr, "cheater", Identity::generate().unwrap()).unwrap();
        let legit = Client::connect(&addr, "legit", Identity::generate().unwrap()).unwrap();
        let armoured = Client::connect(&addr, "armoured", Identity::generate().unwrap()).unwrap();
        let protected = Client::connect(&addr, "protected", Identity::generate().unwrap()).unwrap();
        let admin = Client::connect(&addr, "admin", admin_id).unwrap();
        let ic = wait_for(&cheater, |v| v.players.len() == 5).id.unwrap();
        let il = wait_for(&legit, |v| v.players.len() == 5).id.unwrap();
        let iarm = wait_for(&armoured, |v| v.players.len() == 5).id.unwrap();
        let iprot = wait_for(&protected, |v| v.players.len() == 5).id.unwrap();
        let iadmin = wait_for(&admin, |v| v.players.len() == 5).id.unwrap();
        wait_for(&attacker, |v| v.players.len() == 5);
        let res_token = std::sync::Arc::new(());
        assert!(server.handle().set_anticheat_exempt(&res_token, iprot, true));

        // Wait past JOIN_GRACE (2s) while sending initial living states.
        let mut seq = 1u32;
        for _ in 0..5 {
            attacker.send_state(PlayerState { seq, pos: [0.0, 0.0, 0.0], health: 200, ..PlayerState::default() });
            cheater.send_state(PlayerState { seq, pos: [2.0, 0.0, 0.0], health: 200, ..PlayerState::default() });
            legit.send_state(PlayerState { seq, pos: [2.0, 0.0, 0.0], health: 200, ..PlayerState::default() });
            armoured.send_state(PlayerState { seq, pos: [2.0, 0.0, 0.0], health: 200, armour: Some(200.0), ..PlayerState::default() });
            protected.send_state(PlayerState { seq, pos: [2.0, 0.0, 0.0], health: 200, ..PlayerState::default() });
            admin.send_state(PlayerState { seq, pos: [2.0, 0.0, 0.0], health: 5000, ..PlayerState::default() });
            seq += 1;
            std::thread::sleep(Duration::from_millis(500));
        }

        // Hit all five targets: cheater (stays at 200 HP), legit (loses HP),
        // armoured (loses armour while HP stays 200), protected (resource-exempt non-admin),
        // and admin (god mode + 5000 HP).
        let mut legit_hp = 200i16;
        let mut arm_val = 200.0f32;
        for _ in 0..3 {
            attacker.impact(Impact::hit(ic, ImpactKind::Bullet, 65, 0x1234, [2.0, 0.0, 0.0]));
            attacker.impact(Impact::hit(il, ImpactKind::Bullet, 65, 0x1234, [2.0, 0.0, 0.0]));
            attacker.impact(Impact::hit(iarm, ImpactKind::Bullet, 65, 0x1234, [2.0, 0.0, 0.0]));
            attacker.impact(Impact::hit(iprot, ImpactKind::Bullet, 65, 0x1234, [2.0, 0.0, 0.0]));
            attacker.impact(Impact::hit(iadmin, ImpactKind::Bullet, 65, 0x1234, [2.0, 0.0, 0.0]));
            legit_hp = (legit_hp - 65).max(1);
            arm_val = (arm_val - 65.0).max(0.0);
            for _ in 0..9 {
                cheater.send_state(PlayerState { seq, pos: [2.0, 0.0, 0.0], health: 200, ..PlayerState::default() });
                legit.send_state(PlayerState { seq, pos: [2.0, 0.0, 0.0], health: legit_hp, ..PlayerState::default() });
                armoured.send_state(PlayerState { seq, pos: [2.0, 0.0, 0.0], health: 200, armour: Some(arm_val), ..PlayerState::default() });
                protected.send_state(PlayerState { seq, pos: [2.0, 0.0, 0.0], health: 200, ..PlayerState::default() });
                admin.send_state(PlayerState { seq, pos: [2.0, 0.0, 0.0], health: 5000, ..PlayerState::default() });
                seq += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
        }

        // Keep streaming states until the 3rd hit settles and triggers the kick.
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        let mut kicked_reason = None;
        while std::time::Instant::now() < deadline {
            cheater.send_state(PlayerState { seq, pos: [2.0, 0.0, 0.0], health: 200, ..PlayerState::default() });
            legit.send_state(PlayerState { seq, pos: [2.0, 0.0, 0.0], health: legit_hp, ..PlayerState::default() });
            armoured.send_state(PlayerState { seq, pos: [2.0, 0.0, 0.0], health: 200, armour: Some(arm_val), ..PlayerState::default() });
            protected.send_state(PlayerState { seq, pos: [2.0, 0.0, 0.0], health: 200, ..PlayerState::default() });
            admin.send_state(PlayerState { seq, pos: [2.0, 0.0, 0.0], health: 5000, ..PlayerState::default() });
            seq += 1;
            if let Some(why) = cheater.events().into_iter().find_map(|e| match e {
                Event::Disconnected(why) => Some(why),
                _ => None,
            }) {
                kicked_reason = Some(why);
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(
            kicked_reason.as_deref().is_some_and(|w| w.contains("god mode detected")),
            "expected god mode kick, got {kicked_reason:?}"
        );
        assert!(legit.view().status.starts_with("connected"), "legit player must stay connected: {}", legit.view().status);
        assert!(armoured.view().status.starts_with("connected"), "armoured player must stay connected: {}", armoured.view().status);
        assert!(protected.view().status.starts_with("connected"), "resource-exempt non-admin must stay connected: {}", protected.view().status);
        assert!(admin.view().status.starts_with("connected"), "admin must bypass anticheat: {}", admin.view().status);
        server.handle().stop_anticheat_exempt(&res_token);
        let announced = event(&legit, |e| matches!(e, Event::Script { name, .. } if name == "chat:add"));
        assert_eq!(
            announced,
            Some(Event::Script {
                name: "chat:add".into(),
                args: vec![serde_json::json!({ "kind": "server", "text": "cheater was kicked by anticheat for god mode" })],
            }),
            "other players must see the chat announcement"
        );
        let logs: Vec<String> = log_rx.try_iter().collect();
        let kick_line = logs.iter().find(|l| l.starts_with("ev=anticheat action=kick "));
        assert!(
            kick_line.is_some_and(|l| l.contains(&format!("player={ic} "))
                && l.contains("kind=invincible ")
                && l.contains("hp_lost=0 ")
                && l.contains("armour_lost=0 ")
                && l.contains("ping_ms=")
                && l.contains("state_gap_ms=")
                && !l.contains("cheater")
                && !l.contains("127.0.0.1")),
            "server log must record structured ev=anticheat kick line without name or IP: {logs:?}"
        );
        assert!(
            logs.iter().any(|l| l.starts_with("ev=anticheat action=near_miss ") && l.contains(&format!("player={ic} "))),
            "server log must record near-miss telemetry before full kick: {logs:?}"
        );

        // Log-only mode: records `action=would_kick` once per trigger, never kicks, never announces.
        server.set_anticheat(server::AnticheatMode::Log);
        assert_eq!(server.anticheat(), server::AnticheatMode::Log);
        let god_log = Client::connect(&addr, "godlog", Identity::generate().unwrap()).unwrap();
        let ig_log = wait_for(&god_log, |v| v.players.len() >= 2).id.unwrap();
        for _ in 0..5 {
            god_log.send_state(PlayerState { seq, pos: [2.0, 0.0, 0.0], health: 200, ..PlayerState::default() });
            seq += 1;
            std::thread::sleep(Duration::from_millis(500));
        }
        for _ in 0..3 {
            attacker.impact(Impact::hit(ig_log, ImpactKind::Bullet, 70, 0x1234, [2.0, 0.0, 0.0]));
            for _ in 0..9 {
                god_log.send_state(PlayerState { seq, pos: [2.0, 0.0, 0.0], health: 200, ..PlayerState::default() });
                seq += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        for _ in 0..16 {
            god_log.send_state(PlayerState { seq, pos: [2.0, 0.0, 0.0], health: 200, ..PlayerState::default() });
            seq += 1;
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(god_log.view().status.starts_with("connected"), "log-only mode must not kick: {}", god_log.view().status);
        let log_mode_lines: Vec<String> = log_rx.try_iter().collect();
        let would_kicks: Vec<_> = log_mode_lines
            .iter()
            .filter(|l| l.starts_with("ev=anticheat action=would_kick ") && l.contains(&format!("player={ig_log} ")))
            .collect();
        assert_eq!(would_kicks.len(), 1, "log-only mode must emit exactly one would_kick line per trigger: {log_mode_lines:?}");
        assert!(!would_kicks[0].contains("godlog") && !would_kicks[0].contains("127.0.0.1"));
        assert_eq!(
            event(&legit, |e| matches!(e, Event::Script { name, .. } if name == "chat:add")),
            None,
            "log-only mode must not broadcast chat announcements"
        );

        // Turning anticheat off lets a player stay connected with no anticheat events logged.
        server.set_anticheat(server::AnticheatMode::Off);
        assert_eq!(server.anticheat(), server::AnticheatMode::Off);
        let god2 = Client::connect(&addr, "god2", Identity::generate().unwrap()).unwrap();
        let ig2 = wait_for(&god2, |v| v.players.len() >= 2).id.unwrap();
        for _ in 0..5 {
            god2.send_state(PlayerState { seq, pos: [2.0, 0.0, 0.0], health: 200, ..PlayerState::default() });
            seq += 1;
            std::thread::sleep(Duration::from_millis(500));
        }
        for _ in 0..3 {
            attacker.impact(Impact::hit(ig2, ImpactKind::Bullet, 70, 0x1234, [2.0, 0.0, 0.0]));
            for _ in 0..9 {
                god2.send_state(PlayerState { seq, pos: [2.0, 0.0, 0.0], health: 200, ..PlayerState::default() });
                seq += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        for _ in 0..16 {
            god2.send_state(PlayerState { seq, pos: [2.0, 0.0, 0.0], health: 200, ..PlayerState::default() });
            seq += 1;
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(god2.view().status.starts_with("connected"), "disabled anticheat must not kick: {}", god2.view().status);
        let off_lines: Vec<String> = log_rx.try_iter().filter(|l| l.starts_with("ev=anticheat")).collect();
        assert!(off_lines.is_empty(), "off mode must emit no anticheat events: {off_lines:?}");

        drop((attacker, cheater, legit, armoured, protected, admin, god_log, god2, server));
    }
}
