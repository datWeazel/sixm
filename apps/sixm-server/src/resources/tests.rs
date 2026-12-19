//! The default chat resource, run for real: its server script in this
//! host with a live server and clients, its client script in a VM with the
//! game's functions stood in for.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use larp_net::server::{ServerOptions, start};
use larp_net::{Client, Event, Identity, PlayerState};
use serde_json::json;

use super::*;

#[test]
fn player_queue_budget_is_bounded_and_released() {
    let (budget, _) = PlayerQueueBudget::new();
    assert!(budget.reserve(0, usize::MAX).is_none());
    let permits: Vec<_> = (0..15).map(|id| budget.reserve(id, PLAYER_SHARE).unwrap()).collect();
    assert!(budget.reserve(17, FIRST_ITEM + 1).is_none());
    let first: Vec<_> = (100..356).map(|id| budget.reserve(id, FIRST_ITEM).unwrap()).collect();
    assert_eq!(budget.charges().total, PLAYER_QUEUE_BYTES);
    assert!(budget.reserve(17, 1).is_none());
    drop(first);
    drop(permits);
    assert_eq!(budget.charges().total, 0);
    assert!(budget.charges().players.is_empty());
    assert!(budget.reserve(17, 1).is_some());
}

#[test]
fn one_players_full_queue_still_serves_another() {
    let (player_queue, warnings) = PlayerQueueBudget::new();
    let (tx, rx) = mpsc::channel();
    let scripts = ToThread { tx, player_queue, pending_wanted: Mutex::default(), connecting: Default::default(), admitted: Default::default() };
    let name = "chat:message";
    let args = vec![json!("hello")];
    let charge = event_queue_bytes(name, &args);
    let held = scripts.player_queue.reserve(1, PLAYER_SHARE - charge).unwrap();
    scripts.event(1, name.into(), args.clone());
    scripts.session_command(1, 1, "first".into());
    scripts.session_command(1, 2, "reconnect".into());
    scripts.event(2, name.into(), args);
    scripts.session_command(2, 3, "normal".into());
    assert_eq!(warnings.try_iter().collect::<Vec<_>>(), [1]);
    assert!(matches!(rx.try_recv(), Ok(In::Event { from: 1, .. })));
    assert!(matches!(rx.try_recv(), Ok(In::Event { from: 2, .. })));
    assert!(matches!(rx.try_recv(), Ok(In::Command { from: 2, .. })));
    assert!(rx.try_recv().is_err());
    drop(held);
    assert_eq!(scripts.player_queue.charges().total, 0);
    drop(rx);
    scripts.session_command(2, 3, "closed".into());
    assert_eq!(scripts.player_queue.charges().total, 0);
}

/// A join turned away at the scripts' queue was never seen there: its end
/// is not told. One that got in is told once.
#[test]
fn only_joins_the_thread_took_have_their_end_told() {
    let (player_queue, _) = PlayerQueueBudget::new();
    let (tx, rx) = mpsc::channel();
    let scripts = ToThread { tx, player_queue, pending_wanted: Mutex::default(), connecting: Default::default(), admitted: Default::default() };
    let who = |attempt| larp_net::server::Joining { attempt, name: "p".into(), key: None, fluxer: None };
    let mut answers = Vec::new();
    for n in 1..=connecting::MOST_QUEUED as u32 + 1 {
        let (verdict, answer) = tokio::sync::oneshot::channel();
        scripts.connecting(who(n), verdict);
        answers.push(answer);
    }
    let busy = answers.pop().unwrap().try_recv();
    assert_eq!(busy, Ok(Err(connecting::BUSY.into())), "the queue is full");
    let queued: Vec<_> = rx.try_iter().collect();
    assert_eq!(queued.len(), connecting::MOST_QUEUED);
    scripts.connect_ended(connecting::MOST_QUEUED as u32 + 1);
    assert!(rx.try_recv().is_err(), "never taken: no end told");
    scripts.connect_ended(1);
    assert!(matches!(rx.try_recv(), Ok(In::ConnectEnded(1))));
    scripts.connect_ended(1);
    assert!(rx.try_recv().is_err(), "told once");
    let p = larp_net::PlayerInfo { id: 5, name: "p".into(), key: "k5".into(), fluxer: None };
    scripts.joined_after(&p, Some(2));
    assert!(matches!(rx.try_recv(), Ok(In::Joined(_, Some(2)))));
    scripts.joined_after(&p, Some(999));
    assert!(matches!(rx.try_recv(), Ok(In::Joined(_, None))), "a join the thread never had has no number");
}

#[test]
fn retired_guest_work_stays_charged_until_dropped() {
    let (budget, _) = PlayerQueueBudget::new();
    let mut held = Vec::new();
    for id in 0..7 {
        budget.charges().guests.insert(id);
        held.push(budget.reserve(id, PLAYER_SHARE).unwrap());
        budget.charges().guests.remove(&id);
    }
    budget.charges().guests.insert(8);
    held.push(budget.reserve(8, PLAYER_SHARE / 2).unwrap());
    budget.charges().guests.insert(9);
    assert!(budget.reserve(9, FIRST_ITEM + 1).is_none());
    assert!(budget.reserve(9, 1).is_some());
    assert!(budget.reserve(10, 1).is_some());
    drop(held);
    assert!(budget.reserve(9, 1).is_some());
}

#[test]
fn unknown_event_logs_are_escaped_and_sampled() {
    assert_eq!(log_event_name("forged\nline"), "\"forged\\nline\"");
    let now = Instant::now();
    let mut sample = UnknownEventLog::new(now);
    for _ in 0..UNKNOWN_EVENT_LOG_BURST {
        assert_eq!(sample.sample(now), (true, None));
    }
    assert_eq!(sample.sample(now), (false, None));
    assert_eq!(sample.sample(now + UNKNOWN_EVENT_LOG_WINDOW), (true, Some(1)));
}

#[test]
fn door_policy_reaches_late_join_and_clears_on_stop() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    server.set_world(|w| w.empty_world = true);
    let dir = std::env::temp_dir().join(format!("sixm-doors-{}-{}", std::process::id(), server.addr.port()));
    std::fs::create_dir(&dir).unwrap();
    let resource = dir.join("building");
    std::fs::create_dir(&resource).unwrap();
    std::fs::write(resource.join("resource.toml"), r#"server_scripts = ["server.luau"]"#).unwrap();
    std::fs::write(resource.join("server.luau"), "SixM.SetDoorLocked('6812ab5a722ab8ad', true)").unwrap();
    let host = Resources::start(&server, dir.clone(), Admins::default(), |line| println!("{line}"));
    assert!(host.console("resources").contains("building"));
    let client = Client::connect(&server.addr.to_string(), "alice", Identity::generate().unwrap()).unwrap();
    let received = |expected: Json| {
        let until = Instant::now() + Duration::from_secs(4);
        while Instant::now() < until {
            if wait(&client, 50).iter().any(|e| matches!(e, Event::Script { name, args }
                if name == "sixm:doors1" && args.first() == Some(&expected))) { return true; }
        }
        false
    };
    assert!(received(json!({"6812ab5a722ab8ad":true})));
    host.console("stop building");
    assert!(received(json!({})));
    drop(client);
    drop(host);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn door_open_policy_reaches_late_join_and_clears_on_stop() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    server.set_world(|w| w.empty_world = true);
    let dir = std::env::temp_dir().join(format!("sixm-doors-open-{}-{}", std::process::id(), server.addr.port()));
    std::fs::create_dir(&dir).unwrap();
    let resource = dir.join("gate");
    std::fs::create_dir(&resource).unwrap();
    std::fs::write(resource.join("resource.toml"), r#"server_scripts = ["server.luau"]"#).unwrap();
    std::fs::write(resource.join("server.luau"), "SixM.SetDoorOpen('6812ab5a722ab8ad', 1.0)").unwrap();
    let host = Resources::start(&server, dir.clone(), Admins::default(), |line| println!("{line}"));
    assert!(host.console("resources").contains("gate"));
    let client = Client::connect(&server.addr.to_string(), "alice", Identity::generate().unwrap()).unwrap();
    let received = |expected: Json| {
        let until = Instant::now() + Duration::from_secs(4);
        while Instant::now() < until {
            if wait(&client, 50).iter().any(|e| matches!(e, Event::Script { name, args }
                if name == "sixm:doors_open1" && args.first() == Some(&expected))) { return true; }
        }
        false
    };
    assert!(received(json!({"6812ab5a722ab8ad": 1.0})));
    host.console("stop gate");
    assert!(received(json!({})));
    drop(client);
    drop(host);
    std::fs::remove_dir_all(dir).unwrap();
}
fn shipped() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources")
}

fn wait(c: &Client, ms: u64) -> Vec<Event> {
    let until = Instant::now() + Duration::from_millis(ms);
    let mut out = Vec::new();
    while Instant::now() < until {
        out.extend(c.events());
        std::thread::sleep(Duration::from_millis(10));
    }
    out
}

/// The chat lines (`chat:add`) among `events`: (kind, author, text).
fn said(events: &[Event]) -> Vec<(String, String, String)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Script { name, args } if name == "chat:add" => {
                let m = &args[0];
                Some((m["kind"].as_str()?.to_owned(), m["author"].as_str().unwrap_or("").to_owned(), m["text"].as_str()?.to_owned()))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn the_chat_resource_routes_lines() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l = log.clone();
    let resources = Resources::start(&server, shipped(), Admins::default(), move |line| l.lock().unwrap().push(line));
    assert!(resources.console("resources").contains("chat 1.7: running, sent to players"), "{}", resources.console("resources"));
    let addr = server.addr.to_string();

    let a = Client::connect(&addr, "alice", Identity::generate().unwrap()).unwrap();
    let e = wait(&a, 500);
    assert!(e.iter().any(|e| matches!(e, Event::Resources(r) if r.iter().any(|r| r.name == "chat"))), "told to run chat: {e:?}");
    let sugg = e.iter().find_map(|e| match e {
        Event::Script { name, args } if name == "chat:suggestions" => Some(args[0].clone()),
        _ => None,
    });
    let sugg = sugg.expect("suggestions at join");
    let names: Vec<&str> = sugg.as_array().unwrap().iter().filter_map(|s| s["name"].as_str()).collect();
    assert!(names.contains(&"me") && names.contains(&"w") && !names.contains(&"say"), "the restricted /say is not suggested: {names:?}");
    // /help <command> has something to say for every one of them.
    let bare: Vec<&str> = sugg.as_array().unwrap().iter()
        .filter(|s| s["usage"].as_str().is_none_or(str::is_empty) || s["details"].as_array().is_none_or(Vec::is_empty))
        .filter_map(|s| s["name"].as_str()).collect();
    assert!(bare.is_empty(), "every command says how it is typed and what its values mean: {bare:?}");

    let b = Client::connect(&addr, "bob", Identity::generate().unwrap()).unwrap();
    let c = Client::connect(&addr, "carol", Identity::generate().unwrap()).unwrap();
    std::thread::sleep(Duration::from_millis(400));
    let ib = b.view().id.unwrap();
    for (cl, x) in [(&a, 0.0), (&b, 10.0), (&c, 500.0)] {
        cl.send_state(PlayerState { seq: 1, pos: [x, 0.0, 0.0], ..PlayerState::default() });
    }
    std::thread::sleep(Duration::from_millis(300));
    a.events();
    b.events();
    c.events();

    a.emit("chat:message", vec![json!("  hello\u{7} all  ")]);
    a.command("me waves");
    a.command("l close by");
    a.command(&format!("w #{ib} just you"));
    let (la, lb, lc) = (said(&wait(&a, 500)), said(&wait(&b, 10)), said(&wait(&c, 10)));
    let all = ("say".to_owned(), "alice".to_owned(), "hello all".to_owned());
    let me = ("me".to_owned(), "alice".to_owned(), "waves".to_owned());
    let near = ("near".to_owned(), "alice".to_owned(), "close by".to_owned());
    let whisper = ("whisper".to_owned(), "alice".to_owned(), "just you".to_owned());
    assert_eq!(lb, vec![all.clone(), me.clone(), near.clone(), whisper.clone()]);
    assert_eq!(la, lb, "the sender sees its own lines");
    assert_eq!(lc, vec![all, me], "carol is far, and not whispered to");

    // b answers with /r; a sees it.
    b.command("r got it");
    assert!(said(&wait(&a, 400)).contains(&("whisper".to_owned(), "bob".to_owned(), "got it".to_owned())));

    // A burst past the limit: five pass (one was used above), then a line.
    for i in 0..8 {
        c.emit("chat:message", vec![json!(format!("line {i}"))]);
    }
    let lc = said(&wait(&c, 500));
    assert_eq!(lc.iter().filter(|l| l.0 == "say").count(), 5, "{lc:?}");
    assert!(lc.iter().any(|l| l.0 == "system" && l.2.contains("too fast")));

    // Not for players: /say (restricted). For the console: yes.
    c.command("say hi");
    assert!(wait(&c, 300).iter().any(|e| matches!(e, Event::Notice(t) if t.contains("admin"))));
    assert_eq!(resources.console("say from the console"), "");
    assert!(said(&wait(&a, 300)).contains(&("server".to_owned(), "server".to_owned(), "from the console".to_owned())));
    c.command("nothing here");
    assert!(wait(&c, 300).iter().any(|e| matches!(e, Event::Notice(t) if t.contains("unknown command /nothing"))));

    // A leave is said.
    drop(c);
    std::thread::sleep(Duration::from_millis(200));
    assert!(said(&wait(&a, 1500)).iter().any(|l| l.2 == "carol left"));

    // A restart sends the same files again: nothing changes for players.
    assert!(resources.console("restart chat").contains("restarted"));
    assert!(!wait(&a, 300).iter().any(|e| matches!(e, Event::Started(_))));
    assert!(resources.console("stop chat").contains("stopped"));
    assert!(wait(&a, 300).contains(&Event::Stopped("chat".into())));
    drop((a, b, server));
}

#[test]
fn voice_resource_controls_range_and_live_start_stop() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let opts = ServerOptions { bind:"127.0.0.1:0".parse().unwrap(), max_players:8, ..Default::default() };
    let server = rt.block_on(start(opts, |_| {})).unwrap();
    let host = Resources::start(&server, shipped(), Admins::default(), |l| eprintln!("{l}"));
    assert!(host.console("resources").contains("voice 1.8: running, sent to players"));
    let join = |name, x| {
        let c = Client::connect(&server.addr.to_string(), name, Identity::generate().unwrap()).unwrap();
        let events = wait(&c, 350);
        assert!(events.iter().any(|e|matches!(e, Event::Resources(r) if r.iter().any(|r|r.name=="voice"))));
        c.send_state(PlayerState { seq:1, pos:[x,0.0,0.0], ..PlayerState::default() });
        c
    };
    let (a, b) = (join("voice talker", 0.0), join("voice listener", 10.0));
    let _ = wait(&b, 350);
    a.command("voicerange whisper");
    let notices = wait(&a, 350);
    assert!(notices.iter().any(|e|matches!(e, Event::Notice(t) if t.contains("whisper (8 m)"))));
    a.send_voice(1, vec![0x61, 128]);
    let _ = wait(&b, 250);
    assert!(b.take_voice().is_empty());
    a.command("voicerange shout");
    let notices = wait(&a, 350);
    assert!(notices.iter().any(|e|matches!(e, Event::Notice(t) if t.contains("shout (60 m)"))));
    a.send_voice(2, vec![0x61, 128]);
    let _ = wait(&b, 350);
    assert_eq!(b.take_voice().len(), 1);
    assert!(host.console("stop voice").contains("stopped"));
    a.send_voice(3, vec![0x61, 128]);
    let events = wait(&b, 350);
    assert!(events.contains(&Event::Stopped("voice".into())));
    assert!(b.take_voice().is_empty());
    assert!(host.console("start voice").contains("started"));
    let events = wait(&b, 350);
    assert!(events.iter().any(|e|matches!(e, Event::Started(r) if r.name=="voice")));
    a.send_voice(4, vec![0x61, 128]);
    let _ = wait(&b, 350);
    assert_eq!(b.take_voice().len(), 1);
}

/// Another resource puts players on a voice channel by event; a player's
/// client cannot, and stopping voice clears the channels.
#[test]
fn another_resource_joins_players_to_voice_channels() {
    let root = std::env::temp_dir().join(format!("sixm-voice-channels-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("voice")).unwrap();
    std::fs::create_dir_all(root.join("radio")).unwrap();
    for file in ["resource.toml", "server.luau", "client.luau"] {
        std::fs::copy(shipped().join("voice").join(file), root.join("voice").join(file)).unwrap();
    }
    std::fs::write(root.join("radio/resource.toml"), "server_scripts = [\"server.luau\"]\n").unwrap();
    let script = "register_command(\"tune\", function(src, args) emit(\"voice:join\", src, tonumber(args[1])) end)\n\
        register_command(\"untune\", function(src, args) emit(\"voice:leave\", src, tonumber(args[1])) end)\n";
    std::fs::write(root.join("radio/server.luau"), script).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l = log.clone();
    let host = Resources::start(&server, root.clone(), Admins::default(), move |line| l.lock().unwrap().push(line));
    assert!(host.console("resources").contains("radio") && host.console("resources").contains("voice"));
    let join = |name: &str, x: f32| {
        let c = Client::connect(&server.addr.to_string(), name, Identity::generate().unwrap()).unwrap();
        until("joined", || c.view().id.is_some());
        c.send_state(PlayerState { seq: 1, pos: [x, 0.0, 0.0], ..PlayerState::default() });
        c
    };
    let (talker, far, near) = (join("talker", 0.0), join("far", 100.0), join("near", 5.0));
    let handle = server.handle();
    let id = |c: &Client| c.view().id.unwrap();
    until("positions", || [&talker, &far, &near].iter().all(|c| handle.player(id(c)).is_some_and(|p| p.1.is_some())));
    // Waits for `near`, who is always in range, to hear the frame sent after `seq`.
    let heard_by_near = |seq: u32| {
        talker.send_voice(seq, vec![0x61, 128]);
        until("near hears", || near.view().voice.iter().any(|v| v.1 == seq));
        near.take_voice();
    };

    // A player's client cannot put itself on a channel: only scripts' `emit` reaches the handler.
    far.emit("voice:join", vec![json!(id(&far)), json!(1)]);
    until("the event is dropped", || log.lock().unwrap().iter().any(|l| l.contains("sent event \"voice:join\"")));
    talker.command("tune 1");
    heard_by_near(1);
    assert!(far.take_voice().is_empty(), "the client's own join did nothing");

    // A resource's join does.
    far.command("tune 1");
    until("far on the channel", || { talker.send_voice(2, vec![0x61, 128]); std::thread::sleep(Duration::from_millis(20)); !far.view().voice.is_empty() });
    far.take_voice();
    // Not a channel they did not join, nor after they leave.
    far.command("untune 1");
    let mut seq = 10;
    until("far off the channel", || {
        far.take_voice();
        seq += 1;
        heard_by_near(seq);
        far.take_voice().is_empty()
    });

    // Stopping voice clears the channels: after a restart they are not on one.
    far.command("tune 1");
    until("far on again", || { talker.send_voice(4, vec![0x61, 128]); std::thread::sleep(Duration::from_millis(20)); !far.view().voice.is_empty() });
    assert!(host.console("restart voice").contains("restarted"));
    far.take_voice();
    near.take_voice();
    heard_by_near(5);
    assert!(far.take_voice().is_empty(), "the restart cleared the channel");
    drop((talker, far, near));
    let _ = std::fs::remove_dir_all(root);
}

/// `voice:join` takes a third word: with none it is what it was ("talk"), a
/// radio member's plain frames stay near and its radio frames reach the
/// channel, a word that is not one joins no one, and the player is told when
/// the Radio key is live. A player's client cannot join itself.
#[test]
fn voice_join_takes_a_word_for_how_they_are_on_the_channel() {
    let root = std::env::temp_dir().join(format!("sixm-voice-words-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("voice")).unwrap();
    std::fs::create_dir_all(root.join("radio")).unwrap();
    for file in ["resource.toml", "server.luau", "client.luau"] {
        std::fs::copy(
            shipped().join("voice").join(file),
            root.join("voice").join(file),
        )
        .unwrap();
    }
    std::fs::write(
        root.join("radio/resource.toml"),
        "server_scripts = [\"server.luau\"]\n",
    )
    .unwrap();
    let script = "register_command(\"tune\", function(src, args) emit(\"voice:join\", src, tonumber(args[1]), args[2]) end)\n";
    std::fs::write(root.join("radio/server.luau"), script).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions {
        bind: "127.0.0.1:0".parse().unwrap(),
        max_players: 8,
        ..Default::default()
    };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let host = Resources::start(&server, root.clone(), Admins::default(), |_| {});
    let join = |name: &str, x: f32| {
        let c = Client::connect(
            &server.addr.to_string(),
            name,
            Identity::generate().unwrap(),
        )
        .unwrap();
        until("joined", || c.view().id.is_some());
        c.send_state(PlayerState {
            seq: 1,
            pos: [x, 0.0, 0.0],
            ..PlayerState::default()
        });
        c
    };
    let (talker, far, near, beside) = (
        join("talker", 0.0),
        join("far", 100.0),
        join("near", 5.0),
        join("beside far", 105.0),
    );
    let handle = server.handle();
    let id = |c: &Client| c.view().id.unwrap();
    until("positions", || {
        [&talker, &far, &near, &beside]
            .iter()
            .all(|c| handle.player(id(c)).is_some_and(|p| p.1.is_some()))
    });
    // Waits for `near`, always in range of the talker, to hear frame `seq`: the server has routed it by then.
    let near_hears = |seq: u32| {
        until("near hears", || {
            near.take_voice().iter().any(|v| v.1 == seq)
        })
    };
    // What the server has told `c` about its radio since the last call.
    let told = |c: &Client| {
        c.events()
            .iter()
            .filter_map(|e| match e {
                Event::Script { name, args } if name == "sixm:voice:radio" => args[0].as_bool(),
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    // A player's client cannot put itself on a channel with a word, and a word that is not one joins no one.
    far.emit(
        "voice:join",
        vec![json!(id(&far)), json!(1), json!("radio")],
    );
    far.command("tune 1 shout");
    talker.command("tune 1 radio");
    let mut said = Vec::new();
    until("talker is told", || {
        said.extend(told(&talker));
        !said.is_empty()
    });
    assert_eq!(said, [true]);
    talker.send_voice_radio(1, vec![0x61, 128]);
    near_hears(1);
    assert!(
        far.take_voice().is_empty(),
        "neither the client's own join nor an unknown word joined it"
    );
    assert!(told(&far).is_empty());

    // On as a radio member: a radio frame reaches it, a plain frame from a radio member does not.
    far.command("tune 1 radio");
    let mut said = Vec::new();
    until("far is told", || {
        said.extend(told(&far));
        !said.is_empty()
    });
    assert_eq!(said, [true]);
    talker.send_voice(2, vec![0x61, 128]);
    near_hears(2);
    assert!(
        far.take_voice().is_empty(),
        "a plain frame from a radio member stays near"
    );
    until("far hears the radio frame", || {
        talker.send_voice_radio(3, vec![0x61, 128]);
        std::thread::sleep(Duration::from_millis(20));
        !far.view().voice.is_empty()
    });
    far.take_voice();

    // No word is what it was before there were words: a talk member's plain frames reach the channel.
    talker.command("tune 1");
    until("far hears a plain frame", || {
        talker.send_voice(4, vec![0x61, 128]);
        std::thread::sleep(Duration::from_millis(20));
        !far.view().voice.is_empty()
    });
    // A listener hears and is not heard; its radio is not live.
    far.command("tune 1 listen");
    let mut said = Vec::new();
    until("far is told it has none", || {
        said.extend(told(&far));
        !said.is_empty()
    });
    assert_eq!(said, [false]);
    far.take_voice();
    // The frame with the key held is dropped, a listener having no radio: beside hears the others.
    far.send_voice(5, vec![0x61, 128]);
    far.send_voice_radio(6, vec![0x61, 128]);
    far.send_voice(7, vec![0x61, 128]);
    let mut beside_heard = Vec::new();
    until("beside hears", || {
        beside_heard.extend(beside.take_voice().iter().map(|v| v.1));
        beside_heard.contains(&7)
    });
    assert_eq!(beside_heard, [5, 7]);
    assert!(
        talker.take_voice().is_empty(),
        "a listener reaches no one far"
    );

    // Stopping voice tells a radio member its key is not live.
    far.command("tune 1 radio");
    let mut said = Vec::new();
    until("far is told again", || {
        said.extend(told(&far));
        !said.is_empty()
    });
    assert_eq!(said, [true]);
    assert!(host.console("restart voice").contains("restarted"));
    let mut said = Vec::new();
    until("far is told it has none", || {
        said.extend(told(&far));
        !said.is_empty()
    });
    assert_eq!(said, [false]);

    // The second Radio key: "radio2" is a word too, and its channel hears only that key's frames.
    // What the server tells is the first key's boolean and then the second's.
    let told_both = |c: &Client| {
        c.events()
            .iter()
            .filter_map(|e| match e {
                Event::Script { name, args } if name == "sixm:voice:radio" => {
                    Some((args[0].as_bool()?, args[1].as_bool()?))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    far.command("tune 3 radio2");
    talker.command("tune 3 radio2");
    let mut said = Vec::new();
    until("far is told of its second key", || {
        said.extend(told_both(&far));
        !said.is_empty()
    });
    assert_eq!(said, [(false, true)], "not a radio channel, a radio2 one");
    until("talker is told of its second key", || {
        !told_both(&talker).is_empty()
    });
    far.take_voice();
    talker.send_voice(8, vec![0x61, 128]);
    // A frame with the first key has no radio channel to go by: dropped, even to those near.
    talker.send_voice_radio(9, vec![0x61, 128]);
    talker.send_voice(10, vec![0x61, 128]);
    near_hears(10);
    assert!(
        far.take_voice().is_empty(),
        "a plain frame stays near, and the first key opens no radio2 channel"
    );
    until("far hears the second key's frame", || {
        talker.send_voice_radio2(11, vec![0x61, 128]);
        std::thread::sleep(Duration::from_millis(20));
        !far.view().voice.is_empty()
    });
    drop((talker, far, near, beside));
    let _ = std::fs::remove_dir_all(root);
}

/// A script reads the weapon a player holds from `player(id).weapon` and
/// `players()`: hex, as their last state said it, absent when none is known.
#[test]
fn scripts_read_the_weapon_a_player_holds() {
    let root = std::env::temp_dir().join(format!("sixm-held-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("held")).unwrap();
    std::fs::write(root.join("held/resource.toml"), "server_scripts = [\"server.luau\"]\n").unwrap();
    let script = r#"register_command("held", function(src, args)
    local of = tonumber(args[1])
    local listed = nil
    for _, p in ipairs(players()) do if p.id == of then listed = p.weapon end end
    net.emit(src, "held:is", tostring(player(of).weapon), tostring(listed))
end)
"#;
    std::fs::write(root.join("held/server.luau"), script).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let _host = Resources::start(&server, root.clone(), Admins::default(), |_| {});
    let handle = server.handle();
    let join = |name: &str| {
        let c = Client::connect(&server.addr.to_string(), name, Identity::generate().unwrap()).unwrap();
        until("joined", || c.view().id.is_some());
        c
    };
    let (asker, holder) = (join("asker"), join("holder"));
    let holder_id = holder.view().id.unwrap();
    // What `player(id).weapon` and the `players()` entry gave for `holder`.
    let ask = || {
        asker.command(&format!("held {holder_id}"));
        let mut answer = None;
        until("an answer", || {
            for e in asker.events() {
                if let Event::Script { name, args } = e {
                    if name == "held:is" {
                        answer = Some((args[0].as_str().unwrap().to_owned(), args[1].as_str().unwrap().to_owned()));
                    }
                }
            }
            answer.is_some()
        });
        answer.unwrap()
    };
    let nothing = || ("nil".to_owned(), "nil".to_owned());
    assert_eq!(ask(), nothing(), "no state yet");
    holder.send_state(PlayerState { seq: 1, weapon: 0x362c_337e, ..PlayerState::default() });
    until("the weapon", || handle.weapon(holder_id).is_some());
    assert_eq!(ask(), ("362c337e".to_owned(), "362c337e".to_owned()), "hex, no prefix, in both");
    // Their game can say any 64 bits; a Lua number could not hold them, so it is text.
    holder.send_state(PlayerState { seq: 2, weapon: u64::MAX, ..PlayerState::default() });
    until("any bits", || handle.weapon(holder_id) == Some(u64::MAX));
    assert_eq!(ask().0, "ffffffffffffffff");
    holder.send_state(PlayerState { seq: 3, weapon: 0, ..PlayerState::default() });
    until("none known", || handle.weapon(holder_id).is_none());
    assert_eq!(ask(), nothing(), "0 is none known: absent");
    drop((asker, holder));
    let _ = std::fs::remove_dir_all(root);
}

/// A script reads a player's ping from `player(id).ping` and `players()`: a
/// whole number of milliseconds, there for anyone connected.
#[test]
fn scripts_read_the_ping_of_a_player() {
    let root = std::env::temp_dir().join(format!("sixm-ping-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("ping")).unwrap();
    std::fs::write(root.join("ping/resource.toml"), "server_scripts = [\"server.luau\"]\n").unwrap();
    let script = r#"register_command("ping", function(src, args)
    local of = tonumber(args[1])
    local listed = nil
    for _, p in ipairs(players()) do if p.id == of then listed = p.ping end end
    net.emit(src, "ping:is", type(player(of).ping), type(listed), player(of).ping)
end)
"#;
    std::fs::write(root.join("ping/server.luau"), script).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let _host = Resources::start(&server, root.clone(), Admins::default(), |_| {});
    let c = Client::connect(&server.addr.to_string(), "p", Identity::generate().unwrap()).unwrap();
    until("joined", || c.view().id.is_some());
    c.command(&format!("ping {}", c.view().id.unwrap()));
    let mut answer = None;
    until("an answer", || {
        for e in c.events() {
            if let Event::Script { name, args } = e {
                if name == "ping:is" {
                    answer = Some((args[0].as_str().unwrap().to_owned(), args[1].as_str().unwrap().to_owned(), args[2].as_f64().unwrap()));
                }
            }
        }
        answer.is_some()
    });
    let (own, listed, ms) = answer.unwrap();
    assert_eq!((own.as_str(), listed.as_str()), ("number", "number"), "in both");
    assert!(ms.fract() == 0.0 && (0.0..5000.0).contains(&ms), "whole milliseconds: {ms}");
    drop(c);
    let _ = std::fs::remove_dir_all(root);
}

/// Only `player` and `players` carry the ping: a record built without it, as
/// the events' are, has none.
#[test]
fn the_ping_is_added_only_where_it_is_read() {
    let info = larp_net::PlayerInfo { id: 3, name: "n".into(), key: "k".into(), fluxer: None };
    let mut record = player_json(&info, None, Some(0), None, None);
    assert!(record.get("ping").is_none(), "an event's record");
    with_ping(&mut record, None);
    assert!(record.get("ping").is_none(), "no such player");
    with_ping(&mut record, Some(0));
    assert_eq!(record["ping"], json!(0), "0 ms is a ping");
    with_ping(&mut record, Some(48));
    assert_eq!(record["ping"], json!(48));
}

/// Only `player` and `players` carry the weapon: a player record built
/// without it, as the events' are, has none, and nothing is added for 0.
#[test]
fn the_weapon_is_added_only_where_it_is_read() {
    let info = larp_net::PlayerInfo { id: 3, name: "n".into(), key: "k".into(), fluxer: None };
    let mut record = player_json(&info, None, Some(0), None, None);
    assert!(record.get("weapon").is_none(), "an event's record");
    with_weapon(&mut record, None);
    assert!(record.get("weapon").is_none(), "none known");
    with_weapon(&mut record, Some(0x362c_337e));
    assert_eq!(record["weapon"], json!("362c337e"));
}

/// The client script with the game's functions stood in for: what it drew
/// and sent.
#[derive(Default)]
struct Game {
    pressed: Vec<String>,
    typed: String,
    shown: Vec<String>,
    hidden: bool,
    emitted: Vec<(String, Vec<Json>)>,
    executed: Vec<String>,
    capture: bool,
    text: bool,
    /// What the box sent its page, each as the game's page takes it.
    page: Vec<Json>,
}

fn client_vm() -> (Vm, Rc<RefCell<Game>>) {
    client_vm_with("")
}

/// The same, with `setup` run first: for what the game's page and clock add.
fn client_vm_with(setup: &str) -> (Vm, Rc<RefCell<Game>>) {
    let dir = shipped().join("chat");
    let vm = Vm::new("chat", Limits::CLIENT, |l| eprintln!("{l}")).unwrap();
    let g = Rc::new(RefCell::new(Game::default()));
    let s = g.clone();
    vm.function("input", "pressed", move |_, k: String| Ok(s.borrow().pressed.contains(&k))).unwrap();
    let s = g.clone();
    vm.function("input", "typed", move |_, ()| Ok(std::mem::take(&mut s.borrow_mut().typed))).unwrap();
    let s = g.clone();
    vm.function("input", "capture", move |_, on: bool| {
        s.borrow_mut().capture = on;
        Ok(())
    })
    .unwrap();
    let s = g.clone();
    vm.function("input", "text", move |_, on: bool| {
        s.borrow_mut().text = on;
        Ok(())
    })
    .unwrap();
    let s = g.clone();
    vm.function("ui", "show", move |_, (surface, columns, rows): (String, u16, mlua::Table)| {
        assert_eq!((surface.as_str(), columns), ("left", 64));
        let mut lines = Vec::new();
        for row in rows.sequence_values::<mlua::Table>() {
            let row = row?;
            let mut line = String::new();
            for span in row.raw_get::<mlua::Table>("spans")?.sequence_values::<mlua::Table>() {
                let span = span?;
                let col = span.raw_get::<f64>(1)? as usize;
                while line.chars().count() < col {
                    line.push(' ');
                }
                line.push_str(&span.raw_get::<String>(2)?);
            }
            lines.push(line);
        }
        s.borrow_mut().shown = lines;
        Ok(true)
    })
    .unwrap();
    let s = g.clone();
    vm.function("ui", "hide", move |_, _: String| {
        s.borrow_mut().hidden = true;
        Ok(())
    })
    .unwrap();
    let s = g.clone();
    vm.function("net", "emit", move |lua, (name, args): (String, Variadic<Value>)| {
        s.borrow_mut().emitted.push((name, to_json(lua, args)?));
        Ok(())
    })
    .unwrap();
    let s = g.clone();
    vm.function("", "execute", move |_, line: String| {
        s.borrow_mut().executed.push(line);
        Ok(())
    })
    .unwrap();
    vm.function("", "me", |lua, ()| sixm_script::to_lua(lua, &json!({"id": 1, "name": "alice"}))).unwrap();
    // The game's own check of a message to a page, so one too big is an error.
    let s = g.clone();
    vm.function("", "SendNUIMessage", move |_, v: Value| {
        s.borrow_mut().page.push(sixm_script::nui::message(v)?);
        Ok(true)
    })
    .unwrap();
    if !setup.is_empty() {
        vm.load("setup", setup).unwrap();
    }
    vm.load("client.luau", &std::fs::read_to_string(dir.join("client.luau")).unwrap()).unwrap();
    (vm, g)
}

fn tick(vm: &Vm, g: &Rc<RefCell<Game>>, pressed: &[&str], typed: &str) {
    {
        let mut g = g.borrow_mut();
        g.pressed = pressed.iter().map(|s| s.to_string()).collect();
        g.typed = typed.to_owned();
    }
    let errors = vm.fire("tick", &[]);
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn the_chat_box_types_sends_and_shows() {
    let (vm, g) = client_vm();
    tick(&vm, &g, &[], "");
    assert!(g.borrow().shown.is_empty(), "nothing to show yet");

    // T opens it: keys held, text typed; Backspace mends; Enter sends.
    tick(&vm, &g, &["t"], "");
    assert!(g.borrow().capture && g.borrow().text);
    tick(&vm, &g, &[], "helo");
    tick(&vm, &g, &[], "\u{8}lo wörld");
    assert!(g.borrow().shown.iter().any(|l| l.starts_with("> hello wörld")), "{:?}", g.borrow().shown);
    tick(&vm, &g, &[], "\r");
    assert_eq!(g.borrow().emitted, vec![("chat:message".to_owned(), vec![json!("hello wörld")])]);
    assert!(!g.borrow().capture && !g.borrow().text, "closed: the keys are the game's again");

    // / opens it with a /; commands are suggested; a command line runs.
    vm.fire_net("chat:suggestions", None, &[json!([{"name": "me", "help": "an action"}, {"name": "w", "help": "whisper"}])]);
    tick(&vm, &g, &["slash"], "");
    tick(&vm, &g, &[], "m");
    assert!(g.borrow().shown.iter().any(|l| l.contains("/me") && l.contains("an action")), "{:?}", g.borrow().shown);
    tick(&vm, &g, &[], "e waves\r");
    assert_eq!(g.borrow().executed, vec!["me waves"]);

    // Up brings back what was sent; Esc closes without sending.
    tick(&vm, &g, &["t"], "");
    tick(&vm, &g, &["up"], "");
    assert!(g.borrow().shown.iter().any(|l| l.starts_with("> /me waves")), "{:?}", g.borrow().shown);
    tick(&vm, &g, &[], "\u{1b}");
    assert_eq!(g.borrow().executed.len(), 1);

    // Lines from the server, wrapped to the box, coloured by kind.
    let long = "word ".repeat(30);
    vm.fire_net("chat:add", None, &[json!({"kind": "say", "author": "bob", "author_id": 2, "color": [1, 2, 3], "text": long.trim()})]);
    vm.fire_net("chat:add", None, &[json!({"kind": "whisper", "author": "alice", "author_id": 1, "to_name": "bob", "text": "psst"})]);
    tick(&vm, &g, &[], "");
    let shown = g.borrow().shown.clone();
    assert!(shown[0].starts_with("bob: word word"), "{shown:?}");
    assert!(shown.iter().all(|l| l.chars().count() <= 64), "{shown:?}");
    assert!(shown.iter().any(|l| l == "(to bob) psst"), "our own whisper: {shown:?}");

    // /clear is the box's own; the server's commands go on.
    assert!(vm.command("clear", 1, &[], "clear").is_some());
    tick(&vm, &g, &[], "");
    assert!(g.borrow().hidden, "nothing left to show");
}

/// A page that is ready and takes the box's focus, and a clock the test
/// moves (`CLOCK`), for the box in its page form.
const PAGE: &str = r#"
    CLOCK = 0
    function now() return CLOCK end
    local callbacks = {}
    function IsNuiReady() return true end
    function SetNuiFocus() return true end
    function SetNuiFocusKeepInput() end
    function RegisterNUICallback(name, f) callbacks[name] = f end
    function page_call(name, data) local out; callbacks[name](data, function(r) out = r end); return out end
"#;

/// Closes the box and opens it again with the page, so it sends all it has;
/// gives what it sent.
fn reopen(vm: &Vm, g: &Rc<RefCell<Game>>) -> Json {
    vm.eval("return page_call('server-chat', {action = 'close'})").unwrap();
    vm.eval("CLOCK = CLOCK + 1").unwrap();
    tick(vm, g, &["t"], "");
    g.borrow().page.last().unwrap().clone()
}

/// The names the page was told of, in order.
fn page_commands(sent: &Json) -> Vec<String> {
    sent["commands"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap().to_owned()).collect()
}

/// What another script's `TriggerEvent("chat:addSuggestion", ...)` does here.
fn suggest(vm: &Vm, args: Json) {
    let errors = vm.fire("chat:addSuggestion", args.as_array().unwrap());
    assert!(errors.is_empty(), "{errors:?}");
}

/// What `/help <name>` writes, read back from the box emptied first: its
/// twelve rows from the top, or the last twelve.
fn help_rows(vm: &Vm, g: &Rc<RefCell<Game>>, name: &str, from_top: bool) -> Vec<String> {
    assert!(vm.fire("chat:clear", &[]).is_empty());
    assert!(vm.command("help", 1, &[name.into()], &format!("help {name}")).unwrap().is_ok());
    tick(vm, g, &["t"], "");
    for _ in 0..if from_top { 10 } else { 0 } {
        tick(vm, g, &["pageup"], "");
    }
    let shown = g.borrow().shown.clone();
    tick(vm, g, &[], "\u{1b}");
    // Without its title row and the line being typed.
    shown[1..shown.len() - 1].to_vec()
}

fn help_for(vm: &Vm, g: &Rc<RefCell<Game>>, name: &str) -> Vec<String> {
    help_rows(vm, g, name, true)
}

#[test]
fn scripts_suggest_commands_in_the_chat_box() {
    // The game's `commands()` is the running resources' own: here, /help.
    let (vm, g) = client_vm_with("function commands() return { { name = 'help', help = 'real', usage = '/help [command]' } } end");
    vm.fire_net("chat:suggestions", None, &[json!([{"name": "me", "help": "an action"}])]);
    // FiveM's call: a slash and capitals are allowed; parameters are words
    // with a help each.
    suggest(&vm, json!(["/Heal", "revive a player", [{"name": "id", "help": "who"}, {"name": "amount"}]]));
    tick(&vm, &g, &["slash"], "");
    tick(&vm, &g, &[], "he");
    let shown = g.borrow().shown.clone();
    assert!(shown.iter().any(|l| l.contains("/heal") && l.contains("revive a player")), "{shown:?}");
    // The server's list is there next to it, and the server's list arriving
    // again does not take the suggestion away.
    tick(&vm, &g, &[], "\u{8}\u{8}m");
    assert!(g.borrow().shown.iter().any(|l| l.contains("/me") && l.contains("an action")), "{:?}", g.borrow().shown);
    vm.fire_net("chat:suggestions", None, &[json!([{"name": "w", "help": "whisper"}])]);
    tick(&vm, &g, &[], "\u{8}h");
    assert!(g.borrow().shown.iter().any(|l| l.contains("/heal")), "{:?}", g.borrow().shown);
    tick(&vm, &g, &[], "\u{1b}");
    // /help says how to type it.
    assert_eq!(help_for(&vm, &g, "heal"), ["/heal <id> <amount>", "  revive a player", "  id: who", "  amount"]);

    // The same name again says it anew; taking it back removes it; taking
    // back what is not there changes nothing.
    suggest(&vm, json!(["heal", "bring someone round"]));
    assert_eq!(help_for(&vm, &g, "heal"), ["/heal", "  bring someone round"]);
    for name in ["/HEAL", "/heal", "never-added"] {
        assert!(vm.fire("chat:removeSuggestion", &[json!(name)]).is_empty());
    }
    assert_eq!(help_for(&vm, &g, "heal").last().unwrap(), "No command /heal. /help lists them.");

    // It replaces the server's entry of its name, but not a command a script
    // here registers (/help is the box's own).
    vm.fire_net("chat:suggestions", None, &[json!([{"name": "kit", "help": "the server's"}])]);
    suggest(&vm, json!(["kit", "the script's"]));
    suggest(&vm, json!(["help", "not the real one"]));
    assert_eq!(help_for(&vm, &g, "kit"), ["/kit", "  the script's"]);
    assert_eq!(help_for(&vm, &g, "help")[0], "/help [command]");

    // The server's script can send the same events to this game.
    vm.fire_net("chat:addSuggestion", None, &[json!("/warp"), json!("go to a place")]);
    assert_eq!(help_for(&vm, &g, "warp"), ["/warp", "  go to a place"]);
    vm.fire_net("chat:removeSuggestion", None, &[json!("warp")]);
    assert_eq!(help_for(&vm, &g, "warp").last().unwrap(), "No command /warp. /help lists them.");
}

#[test]
fn what_is_not_a_usable_suggestion_is_ignored() {
    let (vm, g) = client_vm_with(PAGE);
    tick(&vm, &g, &["t"], "");
    let own = page_commands(g.borrow().page.last().unwrap());
    // Not a name: empty, two words, a control character, too long, not text.
    for name in [json!(""), json!("/"), json!("two words"), json!("a\tb"), json!("x".repeat(49)), json!(5), json!(null), json!(["a"])] {
        suggest(&vm, json!([name, "help"]));
    }
    assert_eq!(page_commands(&reopen(&vm, &g)), own);
    // The longest name fits, and is not case sensitive.
    suggest(&vm, json!(["X".repeat(48), "help"]));
    assert!(page_commands(&reopen(&vm, &g)).contains(&"x".repeat(48)));
}

#[test]
fn a_suggestions_text_is_cut_to_size() {
    let (vm, g) = client_vm();
    // The box wraps a long line into rows: compare them without spaces.
    let joined = |rows: &[String]| rows.concat().replace(' ', "");
    // Help is cut to 128 characters (not bytes).
    suggest(&vm, json!(["wordy", "é".repeat(200)]));
    let rows = help_for(&vm, &g, "wordy");
    assert_eq!((rows[0].as_str(), joined(&rows[1..])), ("/wordy", "é".repeat(128)));
    // Parameters are cut to 16, and the list of them is what /help lists.
    let params: Vec<Json> = (0..20).map(|i| json!({"name": format!("p{i}")})).collect();
    suggest(&vm, json!(["many", "x", params]));
    let top = joined(&help_for(&vm, &g, "many"));
    let usage = (0..16).map(|i| format!("<p{i}>")).collect::<String>();
    assert!(top.starts_with(&format!("/many{usage}x")), "{top}");
    let end = help_rows(&vm, &g, "many", false);
    assert_eq!(end.last().unwrap(), "  p15", "{end:?}");
    assert!(!end.concat().contains("p16"), "{end:?}");
    // A parameter's name is cut to 32 characters and its help to 128; one
    // that is not a table or has no name is left out; control characters
    // become spaces.
    suggest(&vm, json!(["odd", "a\nb", ["text", 7, {"help": "no name"}, {"name": "ü".repeat(40), "help": "h".repeat(300)}]]));
    let rows = help_for(&vm, &g, "odd");
    assert_eq!(joined(&rows), format!("/odd<{u}>ab{u}:{h}", u = "ü".repeat(32), h = "h".repeat(128)), "{rows:?}");
    assert_eq!(rows[1], "  a b");
    // Not a list of parameters: none.
    suggest(&vm, json!(["plain", "no parameters", "not a list"]));
    assert_eq!(help_for(&vm, &g, "plain"), ["/plain", "  no parameters"]);
}

#[test]
fn help_with_multibyte_text_reaches_the_page_cut_on_a_whole_character() {
    let (vm, g) = client_vm_with(PAGE);
    // The page's message must be valid text: a cut inside a character makes
    // the game refuse it on every tick (tick() fails on that error).
    let mixed = format!("a{}", "é".repeat(100)); // 201 bytes: byte 120 is inside a character
    let russian = "п".repeat(64) + " " + &"р".repeat(63); // 128 characters, 255 bytes
    suggest(&vm, json!(["cut", mixed]));
    suggest(&vm, json!(["russian", russian]));
    let wide = "😀".repeat(128);
    suggest(&vm, json!(["wide", wide]));
    let sent = reopen(&vm, &g);
    let help = |name: &str| {
        let c = sent["commands"].as_array().unwrap().iter().find(|c| c["name"] == name).unwrap_or_else(|| panic!("{name} not sent"));
        c["help"].as_str().unwrap().to_owned()
    };
    // Cut to 120 characters, never inside one.
    for (name, whole) in [("cut", mixed.as_str()), ("russian", russian.as_str()), ("wide", wide.as_str())] {
        let h = help(name);
        assert!(!h.is_empty() && whole.starts_with(&h) && h.chars().count() <= 120, "{name}: {} bytes", h.len());
    }
    // A name of the server's own list is cut on a whole character too.
    vm.fire_net("chat:suggestions", None, &[json!([{"name": "é".repeat(60), "help": "ü".repeat(70)}])]);
    let sent = reopen(&vm, &g);
    assert!(sent["commands"].as_array().unwrap().iter().any(|c| c["name"].as_str().unwrap().starts_with("éé")));
}

#[test]
fn a_system_line_shows_in_its_own_colour_when_it_has_one() {
    let (vm, g) = client_vm_with(PAGE);
    vm.fire_net("chat:add", None, &[json!({"kind": "system", "text": "plain"})]);
    vm.fire_net("chat:add", None, &[json!({"kind": "system", "text": "yellow", "color": [255, 214, 0]})]);
    // A colour that isn't one is left out, and the line still shows.
    for bad in [json!([255, 214]), json!([300, 0, 0]), json!("yellow"), json!([1, "2", 3])] {
        vm.fire_net("chat:add", None, &[json!({"kind": "system", "text": "bad", "color": bad})]);
    }
    let sent = reopen(&vm, &g);
    let colours: Vec<(Json, Json)> = sent["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| (l[0]["text"].clone(), l[0]["color"].clone()))
        .collect();
    let line = |text: &str, color: Json| (json!(text), color);
    assert_eq!(
        colours,
        [
            line("plain", json!("dim")),
            line("yellow", json!([255, 214, 0])),
            line("bad", json!("dim")),
            line("bad", json!("dim")),
            line("bad", json!("dim")),
            line("bad", json!("dim")),
        ]
    );
}

#[test]
fn no_more_than_256_suggestions_are_kept_and_the_page_is_told_what_fits() {
    let (vm, g) = client_vm_with(PAGE);
    tick(&vm, &g, &["t"], "");
    let own = page_commands(g.borrow().page.last().unwrap()).len();
    for i in 0..300 {
        suggest(&vm, json!([format!("c{i:03}"), "x"]));
    }
    let names = page_commands(&reopen(&vm, &g));
    assert_eq!(names.len(), own + 256, "{names:?}");
    assert!(names.contains(&"c255".to_owned()) && !names.contains(&"c256".to_owned()));
    // One already there can still change when the list is full; taking one
    // back makes room for a new one.
    suggest(&vm, json!(["c000", "changed"]));
    let sent = reopen(&vm, &g);
    assert_eq!(page_commands(&sent).len(), own + 256);
    assert_eq!(sent["commands"].as_array().unwrap().iter().find(|c| c["name"] == "c000").unwrap()["help"], "changed");
    assert!(vm.fire("chat:removeSuggestion", &[json!("c000")]).is_empty());
    suggest(&vm, json!(["c300", "x"]));
    let names = page_commands(&reopen(&vm, &g));
    assert!(names.contains(&"c300".to_owned()) && !names.contains(&"c000".to_owned()));

    // The page takes 32 KiB a message (the stand-in refuses a bigger one with
    // an error): 256 suggestions with the longest help do not all fit, and
    // what is sent starts at the start of the alphabet.
    let (vm, g) = client_vm_with(PAGE);
    for i in 0..256 {
        suggest(&vm, json!([format!("{}{i:03}", "n".repeat(44)), "h".repeat(128)]));
    }
    tick(&vm, &g, &["t"], "");
    let sent = g.borrow().page.last().unwrap().clone();
    let names = page_commands(&sent);
    assert!(names.len() > 60 && names.len() < own + 256, "{}", names.len());
    assert!(serde_json::to_string(&sent).unwrap().len() < sixm_script::nui::MAX_MESSAGE);
    assert!(names.windows(2).all(|w| w[0] < w[1]), "in order");
}

#[test]
fn a_script_calling_every_frame_adds_neither_work_nor_memory() {
    let (vm, g) = client_vm_with(PAGE);
    suggest(&vm, json!(["heal", "revive"]));
    tick(&vm, &g, &["t"], "");
    let before = g.borrow().page.len();
    // The same suggestion, the removal of one not there and the clearing of
    // an empty box, a thousand times: the page is not sent a thing.
    for _ in 0..1000 {
        suggest(&vm, json!(["/HEAL", "revive"]));
        assert!(vm.fire("chat:removeSuggestion", &[json!("nothere")]).is_empty());
        assert!(vm.fire("chat:clear", &[]).is_empty());
    }
    vm.eval("CLOCK = CLOCK + 1").unwrap();
    tick(&vm, &g, &[], "");
    assert_eq!(g.borrow().page.len(), before);
    // One that says something new is sent once, and replaces the old one.
    suggest(&vm, json!(["heal", "revive them"]));
    vm.eval("CLOCK = CLOCK + 1").unwrap();
    tick(&vm, &g, &[], "");
    assert_eq!(g.borrow().page.len(), before + 1);
    let last = g.borrow().page.last().unwrap().clone();
    let heals: Vec<&Json> = last["commands"].as_array().unwrap().iter().filter(|c| c["name"] == "heal").collect();
    assert_eq!(heals, [&json!({"name": "heal", "help": "revive them"})]);
}

#[test]
fn chat_clear_empties_the_box_and_nothing_else() {
    let (vm, g) = client_vm();
    vm.fire_net("chat:add", None, &[json!({"kind": "system", "text": "one"})]);
    vm.fire_net("chat:add", None, &[json!({"kind": "system", "text": "two"})]);
    tick(&vm, &g, &[], "");
    assert_eq!(g.borrow().shown, ["one", "two"]);
    // From another script here.
    assert!(vm.fire("chat:clear", &[]).is_empty());
    g.borrow_mut().hidden = false;
    tick(&vm, &g, &[], "");
    assert!(g.borrow().hidden, "nothing left to show");
    // From the server's script.
    vm.fire_net("chat:add", None, &[json!({"kind": "system", "text": "three"})]);
    tick(&vm, &g, &[], "");
    assert_eq!(g.borrow().shown, ["three"]);
    vm.fire_net("chat:clear", None, &[]);
    g.borrow_mut().hidden = false;
    tick(&vm, &g, &[], "");
    assert!(g.borrow().hidden);
    // What was sent is still there for Up, and a line after the clear shows.
    tick(&vm, &g, &["t"], "");
    tick(&vm, &g, &[], "hello\r");
    tick(&vm, &g, &["t"], "");
    tick(&vm, &g, &["up"], "");
    assert!(g.borrow().shown.iter().any(|l| l.starts_with("> hello")), "{:?}", g.borrow().shown);
}

#[test]
fn story_players_get_their_own_zone() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let _resources = Resources::start(&server, shipped(), Admins::default(), |_| {});
    let handle = server.handle();
    let addr = server.addr.to_string();
    let free = Client::connect(&addr, "free", Identity::generate().unwrap()).unwrap();
    let story = Client::connect(&addr, "story", Identity::generate().unwrap()).unwrap();
    wait(&free, 500);
    let (f, s) = (free.view().id.unwrap(), story.view().id.unwrap());
    free.emit("sixm:mode", vec![json!(false)]);
    story.emit("sixm:mode", vec![json!(true)]);
    wait(&free, 500);
    assert_eq!((handle.zone(f), handle.zone(s)), (Some(0), Some(1)));
    // Neither crosses over.
    free.command("zone 1");
    story.command("zone 0");
    wait(&free, 500);
    assert_eq!((handle.zone(f), handle.zone(s)), (Some(0), Some(1)));
    // A cutscene is watched alone; free roam has no such zone.
    free.emit("sixm:scene", vec![json!(true)]);
    story.emit("sixm:scene", vec![json!(true)]);
    wait(&free, 500);
    assert_eq!((handle.zone(f), handle.zone(s)), (Some(0), Some(1000 + s)));
    story.emit("sixm:scene", vec![json!(false)]);
    wait(&free, 500);
    assert_eq!(handle.zone(s), Some(1));
    // Story off: back to free roam.
    story.emit("sixm:mode", vec![json!(false)]);
    wait(&free, 500);
    assert_eq!(handle.zone(s), Some(0));
}

#[test]
fn nui_manifest_builds_a_ui_only_hashed_bundle() {
    let dir = std::env::temp_dir().join(format!("sixm-nui-manifest-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let unique = dir.join("first.html");
    std::fs::write(&unique, "<p>Hello FasterMP</p>").unwrap();
    let manifest: Manifest = toml::from_str("ui_page='first.html'\nfiles=['first.html']").unwrap();
    let bundle = client_bundle("welcome", &dir, &manifest, None, &Default::default()).unwrap();
    assert!(bundle.is_whole());
    assert!(bundle.scripts.is_empty());
    let (page, assets) = sixm_script::nui::unpack(&bundle.files, &bundle.scripts)
        .unwrap()
        .unwrap();
    assert_eq!(page, "first.html");
    assert_eq!(assets[&page], b"<p>Hello FasterMP</p>");
    let wrong: Manifest = toml::from_str("ui_page='../first.html'").unwrap();
    assert!(client_bundle("welcome", &dir, &wrong, None, &Default::default()).is_err());
    std::fs::remove_file(unique).unwrap();
    let _ = std::fs::remove_dir(dir);
}

/// The same manifest, assets, script, slash command and echo route shipped to authors.
#[test]
fn nui_demo_resource_runs_command_and_callback() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/nui_demo");
    let manifest: Manifest = toml::from_str(&std::fs::read_to_string(dir.join("resource.toml")).unwrap()).unwrap();
    let bundle = client_bundle("nui_demo", &dir, &manifest, None, &Default::default()).unwrap();
    let (entry, assets) = sixm_script::nui::unpack(&bundle.files, &bundle.scripts).unwrap().unwrap();
    assert_eq!(entry, "ui/index.html");
    assert!(assets.contains_key("ui/main.js") && assets.contains_key("ui/main.css"));
    assert!(!assets.contains_key("client.luau"));
    let vm = Vm::new("nui_demo", Limits::CLIENT, |_| {}).unwrap();
    vm.enable_nui_callbacks().unwrap();
    let events = Rc::new(RefCell::new(Vec::<Json>::new()));
    let trace = events.clone();
    vm.function("", "SendNUIMessage", move |_, v:Value| {trace.borrow_mut().push(sixm_script::nui::message(v)?); Ok(true)}).unwrap();
    vm.function("", "SetNuiFocus", |_, _: (bool,bool)| Ok(true)).unwrap();
    vm.function("", "SetNuiFocusKeepInput", |_, _: bool| Ok(true)).unwrap();
    for file in &bundle.scripts {vm.load(file, &bundle.files[file]).unwrap();}
    vm.command("nuidemo", 0, &[], "nuidemo").unwrap().unwrap();
    assert_eq!(events.borrow()[0]["action"], "open");
    let echoed=Rc::new(RefCell::new(None)); let reply=echoed.clone();
    vm.dispatch_nui("echo", &json!({"value":"Trai"}),move |answer| *reply.borrow_mut()=Some(answer.unwrap())).unwrap();
    assert_eq!(echoed.borrow().as_ref().unwrap(), &json!({"ok":true,"value":"Trai"}));
    vm.dispatch_nui("close",&Json::Null,|r|assert_eq!(r.unwrap()["ok"],true)).unwrap();
    assert_eq!(events.borrow().last().unwrap()["action"],"close");
}

/// A resource as FiveM's servers have them, in a folder of its own.
fn fivem_folder(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sixm-fx-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("demo");
    for d in ["ui/img", "stream", "secret"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    for (path, text) in [
        (
            "fxmanifest.lua",
            r#"fx_version 'cerulean'
game 'gta5'
version '2.1'
shared_script 'config.lua'
client_scripts { 'client/*.lua', 'client.lua', '@other/lib.lua' }
server_scripts { 'server.lua' }
files { 'ui/**/*', 'locale.json', 'stream/car.yft', '*.lua' }
ui_page 'ui/index.html'
dependency 'other'"#,
        ),
        ("config.lua", "Config = { name = 'demo' }"),
        ("client.lua", "RegisterNetEvent('demo:hi', function(v) got = v end)"),
        (
            "server.lua",
            r#"RegisterNetEvent('demo:ask', function(a)
                local src = source
                SetResourceKvpInt('asked', GetResourceKvpInt('asked') + 1)
                Wait(10)
                TriggerClientEvent('demo:hi', src, { name = Config.name, a = a, times = GetResourceKvpInt('asked'), version = GetResourceMetadata(GetCurrentResourceName(), 'version') })
            end)
            RegisterCommand('demo', function(source, args) print('from ' .. source .. ' ' .. args[1]); SaveResourceFile(GetCurrentResourceName(), 'out.json', json.encode(args)) end)
            print(LoadResourceFile(GetCurrentResourceName(), '../../x'), LoadResourceFile(GetCurrentResourceName(), 'locale.json'), SaveResourceFile(GetCurrentResourceName(), 'server.lua', 'x'))
            function never() ESXGetThing() end"#,
        ),
        ("locale.json", "{}"),
        ("ui/index.html", "<p>hi</p>"),
    ] {
        std::fs::write(dir.join(path), text).unwrap();
    }
    std::fs::write(dir.join("ui/img/a.png"), [0x89u8, 0xff, 0, 1]).unwrap();
    std::fs::write(dir.join("stream/car.yft"), [0u8, 0xff, 0xfe]).unwrap();
    root
}

#[test]
fn a_fivem_folder_becomes_a_bundle_without_its_server_code() {
    let root = fivem_folder("bundle");
    let dir = root.join("demo");
    let (m, fx) = fivem::load(&dir, "fxmanifest.lua").unwrap();
    assert_eq!(m.client_scripts, ["config.lua", "client.lua"]);
    assert_eq!(m.server_scripts, ["config.lua", "server.lua"]);
    let b = client_bundle("demo", &dir, &m, Some(&fx), &Default::default()).unwrap();
    assert!(b.files.contains_key("locale.json") && b.files.contains_key("ui/img/a.png"));
    assert!(!b.files.contains_key("server.lua"), "{:?}", b.files.keys());
    let notes = fx.notes.join("\n");
    for n in ["@other/lib.lua", "client/*.lua", "depends on other"] {
        assert!(notes.contains(n), "{n} in {notes}");
    }
    let (page, assets) = sixm_script::nui::unpack(&b.files, &b.scripts).unwrap().unwrap();
    assert_eq!((page.as_str(), assets["ui/img/a.png"].as_slice()), ("ui/index.html", &[0x89u8, 0xff, 0, 1][..]));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_fivem_resource_runs_on_the_server() {
    let root = fivem_folder("run");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l = lines.clone();
    let r = Resources::start(&server, root.clone(), Admins::default(), move |line| l.lock().unwrap().push(line));
    let a = Client::connect(&server.addr.to_string(), "alice", Identity::generate().unwrap()).unwrap();
    wait(&a, 500);
    a.emit("demo:ask", vec![serde_json::json!(5)]);
    let e = wait(&a, 500);
    let got = e.iter().find_map(|e| match e {
        Event::Script { name, args } if name == "demo:hi" => Some(args[0].clone()),
        _ => None,
    });
    assert_eq!(got, Some(serde_json::json!({"name": "demo", "a": 5, "times": 1, "version": "2.1"})), "{e:?}");
    r.console("demo one two");
    let said = lines.lock().unwrap().join("\n");
    assert!(said.contains("from 0 one") && said.contains("nil {} false"), "{said}");
    assert!(said.contains("doesn't have: ESXGetThing"), "{said}");
    assert_eq!(std::fs::read_to_string(root.join("demo/out.json")).unwrap(), r#"["one","two"]"#);
    a.close();
    let _ = std::fs::remove_dir_all(root);
}

/// `[convars]` is for the server's scripts alone; the copy a player's game is
/// sent holds `[convars_players]` and nothing else, whatever a name looks like
/// and whatever the player's game asks for.
#[test]
fn a_server_setting_never_reaches_a_players_game_unless_the_host_lists_it_for_players() {
    let root = fivem_folder("convars");
    std::fs::write(
        root.join("demo/server.lua"),
        "print('read ' .. GetConvar('mysql_connection_string', 'none') .. ' ' .. GetConvar('sv_hostname', 'none') .. ' ' .. GetConvar('shop_name', 'none') .. ' ' .. GetConvarInt('shop_cap', 0) .. ' ' .. tostring(GetConvarBool('shop_open', false)))",
    )
    .unwrap();
    let convars = toml::from_str::<crate::config::Config>(
        "[convars]\nmysql_connection_string = \"the-private-value\"\nsv_hostname = \"the-sv-value\"\nSV_Token = \"another-private-value\"\n[convars_players]\nshop_name = \"Corner\"\nshop_cap = 12\nshop_open = true\n",
    )
    .unwrap()
    .convars()
    .unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions {
        bind: "127.0.0.1:0".parse().unwrap(),
        max_players: 8,
        ..Default::default()
    };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l = lines.clone();
    let _r = Resources::configured(
        crate::database::Engine::new(root.join("data"), Default::default()),
        Default::default(),
        &server,
        root.clone(),
        Admins::default(),
        (Default::default(), convars),
        false,
        move |line| l.lock().unwrap().push(line),
    );
    let a = Client::connect(
        &server.addr.to_string(),
        "alice",
        Identity::generate().unwrap(),
    )
    .unwrap();
    wait(&a, 500);
    let said = lines.lock().unwrap().join("\n");
    assert!(
        said.contains("read the-private-value the-sv-value Corner 12 true"),
        "the server reads every setting: {said}"
    );
    a.fetch("demo");
    let got = wait(&a, 1000);
    let bundle = got.iter().find_map(|e| match e {
        Event::Bundle(b) if b.name == "demo" => Some(b),
        _ => None,
    });
    let bundle = bundle.unwrap_or_else(|| panic!("the bundle came: {got:?}"));
    let info: sixm_script::fivem::Info =
        serde_json::from_str(&bundle.files[sixm_script::fivem::INDEX]).unwrap();
    let want: BTreeMap<String, String> = [
        ("shop_name", "Corner"),
        ("shop_cap", "12"),
        ("shop_open", "true"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();
    assert_eq!(info.convars, want);
    for (path, text) in &bundle.files {
        assert!(
            !text.contains("private-value")
                && !text.contains("the-sv-value")
                && !text.to_lowercase().contains("mysql_connection_string")
                && !text.to_lowercase().contains("sv_"),
            "{path}"
        );
    }
    // The server prints no setting's value except what the script itself printed.
    assert!(
        !said.contains("another-private-value"),
        "the server's lines leak a setting: {said}"
    );
    a.close();
    let _ = std::fs::remove_dir_all(root);
}

/// How many `name` events are among `events`, and the first argument of each.
fn heard(events: &[Event], name: &str) -> Vec<Json> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Script { name: n, args } if n == name => Some(args.first().cloned().unwrap_or(Json::Null)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_script_limits_how_often_each_player_sends_an_event() {
    let root = std::env::temp_dir().join(format!("sixm-limits-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("shop");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("resource.toml"), "server_scripts = [\"server.luau\"]\n").unwrap();
    std::fs::write(dir.join("server.luau"), r#"
        net.limit("shop:buy", 3, 3000)
        net.limit("shop:ping", 1, 300)
        net.on("shop:buy", function(src) net.emit(src, "shop:done", 1) end)
        net.on("shop:ping", function(src) net.emit(src, "shop:pong", 1) end)
        on("net_limited", function(src, name) net.emit(src, "shop:limited", name) end)
        register_command("unlimit", function() print("cleared", net.limit("shop:buy", nil)) end, {restricted = true})
        for _, bad in {{"shop:buy", 0, 10}, {"shop:buy", 1.5, 10}, {"shop:buy", 1, 3600001}, {"", 1, 10}, {5, 1, 10}} do
            local ok, why = pcall(net.limit, bad[1], bad[2], bad[3])
            print("bad", ok, why)
        end
    "#).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l = lines.clone();
    let r = Resources::start(&server, root.clone(), Admins::default(), move |line| l.lock().unwrap().push(line));
    let addr = server.addr.to_string();
    let a = Client::connect(&addr, "alice", Identity::generate().unwrap()).unwrap();
    let b = Client::connect(&addr, "bob", Identity::generate().unwrap()).unwrap();
    wait(&a, 400);
    wait(&b, 10);
    {
        let said = lines.lock().unwrap().join("\n");
        assert_eq!(said.matches("bad false").count(), 5, "{said}");
        assert_eq!(said.matches("net.limit: ").count(), 5, "every refusal says where it is from: {said}");
    }

    // Eight in a burst: three pass, the rest are dropped, and the resource is told once.
    for _ in 0..8 {
        a.emit("shop:buy", vec![]);
    }
    let e = wait(&a, 600);
    assert_eq!(heard(&e, "shop:done").len(), 3, "{e:?}");
    assert_eq!(heard(&e, "shop:limited"), [json!("shop:buy")]);
    assert!(!e.iter().any(|e| matches!(e, Event::Disconnected(_))), "nobody is kicked");
    // Another player has counts of their own.
    for _ in 0..2 {
        b.emit("shop:buy", vec![]);
    }
    let e = wait(&b, 400);
    assert_eq!((heard(&e, "shop:done").len(), heard(&e, "shop:limited").len()), (2, 0));

    // A short window frees up again.
    a.emit("shop:ping", vec![]);
    a.emit("shop:ping", vec![]);
    assert_eq!(heard(&wait(&a, 400), "shop:pong").len(), 1);
    a.emit("shop:ping", vec![]);
    assert_eq!(heard(&wait(&a, 400), "shop:pong").len(), 1, "the window has moved on");

    // A restart starts its limits, and everyone's counts, over.
    assert!(r.console("restart shop").contains("restarted"));
    for _ in 0..4 {
        a.emit("shop:buy", vec![]);
    }
    let e = wait(&a, 500);
    assert_eq!((heard(&e, "shop:done").len(), heard(&e, "shop:limited").len()), (3, 1));

    // Taken away, the event is not limited.
    r.console("unlimit");
    assert!(lines.lock().unwrap().iter().any(|l| l.contains("cleared true")));
    for _ in 0..6 {
        a.emit("shop:buy", vec![]);
    }
    let e = wait(&a, 500);
    assert_eq!((heard(&e, "shop:done").len(), heard(&e, "shop:limited").len()), (6, 0));

    a.close();
    b.close();
    drop(r);
    let _ = std::fs::remove_dir_all(root);
}

/// A limit set in a resource's last callback (`resource_stopping`) goes
/// with it, on a stop and on a restart: nothing is left throttling the
/// resources that are still running.
#[test]
fn a_limit_set_while_stopping_goes_with_the_resource() {
    let root = std::env::temp_dir().join(format!("sixm-limits-stop-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (name, script) in [
        ("listener", r#"net.on("shop:buy", function(src) net.emit(src, "shop:done", 1) end)"#),
        ("parting", r#"on("resource_stopping", function() print("parting", net.limit("shop:buy", 1, 3600000)) end)"#),
    ] {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("resource.toml"), "server_scripts = [\"server.luau\"]\n").unwrap();
        std::fs::write(dir.join("server.luau"), script).unwrap();
    }
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l = lines.clone();
    let r = Resources::start(&server, root.clone(), Admins::default(), move |line| l.lock().unwrap().push(line));
    let a = Client::connect(&server.addr.to_string(), "alice", Identity::generate().unwrap()).unwrap();
    wait(&a, 400);
    for console in ["restart parting", "stop parting"] {
        assert!(!r.console(console).contains("not"), "{console}");
        assert!(lines.lock().unwrap().iter().any(|l| l.contains("parting true")), "the callback set its limit");
        lines.lock().unwrap().clear();
        for _ in 0..3 {
            a.emit("shop:buy", vec![]);
        }
        assert_eq!(heard(&wait(&a, 500), "shop:done").len(), 3, "after {console}: no limit left");
    }
    a.close();
    drop(r);
    let _ = std::fs::remove_dir_all(root);
}

/// What a script stores when a player leaves is on the disk before a server
/// that stops has ended.
#[test]
fn a_stopping_server_keeps_what_player_left_stores() {
    let root = std::env::temp_dir().join(format!("sixm-goodbye-{}", std::process::id()));
    let dir = root.join("keeper");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("resource.toml"), "server_scripts = [\"server.luau\"]\n").unwrap();
    let script = "on(\"player_left\", function(p)\n\
        local till = os.clock() + 0.05\n\
        while os.clock() < till do end\n\
        store.set(\"last\", p.name)\nend)\n";
    std::fs::write(dir.join("server.luau"), script).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let mut server = rt.block_on(start(options, |_| {})).unwrap();
    let r = Resources::start(&server, root.clone(), Admins::default(), |l| eprintln!("{l}"));
    let a = Client::connect(&server.addr.to_string(), "alice", Identity::generate().unwrap()).unwrap();
    wait(&a, 500);
    assert!(a.joined());
    assert!(rt.block_on(server.goodbye()) && r.settle(Duration::from_secs(2)));
    assert!(crate::store::flush(Duration::from_secs(2)));
    let kept = std::fs::read_to_string(dir.join("store.json")).unwrap();
    assert!(kept.contains("alice"), "{kept}");
    a.close();
    let _ = std::fs::remove_dir_all(root);
}

/// `examples/fivem_port`, as the porting guide has it: the script as FiveM
/// has it, ported with the bridge, and written anew.
#[test]
fn the_porting_guides_examples_run() {
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
    let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    for version in ["original", "quick_port", "full_port"] {
        let root = std::env::temp_dir().join(format!("sixm-port-{version}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        copy(&examples.join("fivem_port").join(version), &root.join("meetup"));
        copy(&examples.join("sixm_bridge"), &root.join("sixm_bridge"));
        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
        let server = rt.block_on(start(options, |_| {})).unwrap();
        let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let l = lines.clone();
        let owner = Identity::generate().unwrap();
        let admins = Admins::default();
        admins.write().unwrap().insert(owner.public_hex());
        let _r = Resources::start(&server, root.clone(), admins, move |line| l.lock().unwrap().push(line));
        let a = Client::connect(&server.addr.to_string(), "alice", owner).unwrap();
        let b = Client::connect(&server.addr.to_string(), "bob", Identity::generate().unwrap()).unwrap();
        wait(&a, 400);
        for (c, x) in [(&a, 10.0), (&b, 300.0)] {
            c.send_state(PlayerState { seq: 1, pos: [x, 20.0, 30.0], ..PlayerState::default() });
        }
        wait(&a, 300);
        let log = || lines.lock().unwrap().join("\n");
        assert!(log().contains("meetup 1.0 started") && !log().contains("doesn't have"), "{version}: {}", log());

        let heard = |e: &[Event], text: &str| said(e).iter().any(|(_, _, t)| t.contains(text));
        b.command("meet");
        assert!(heard(&wait(&b, 400), "No meet is set yet."), "{version}");
        // Admins only.
        b.command("setmeet");
        assert!(!heard(&wait(&b, 400), "The meet has moved."), "{version}");
        a.command("setmeet");
        assert!(heard(&wait(&b, 400), "The meet has moved."), "{version}: {}", log());

        b.command("meet");
        let e = wait(&b, 400);
        let go = |wanted: &str, e: &[Event]| e.iter().find_map(|e| match e {
            Event::Script { name, args } if name == wanted => Some(args.clone()),
            _ => None,
        });
        match version {
            "quick_port" => assert_eq!(go("sixm_bridge:teleport", &e).map(|a| a.iter().filter_map(Json::as_f64).collect::<Vec<_>>()), Some(vec![10.0, 20.0, 30.0]), "{e:?}"),
            _ => assert_eq!(go("meetup:go", &e).map(|a| (a[0]["x"].as_f64(), a[0]["z"].as_f64())), Some((Some(10.0), Some(30.0))), "{e:?}"),
        }
        b.command("meetcar");
        let e = wait(&b, 400);
        let cars = e.iter().filter(|e| matches!(e, Event::Object(_))).count();
        // The script as it was asks the game for the car, which has no such function yet.
        assert_eq!(cars, usize::from(version != "original"), "{version}: {e:?} {}", log());
        assert!(!log().contains("error"), "{version}: {}", log());
        a.close();
        b.close();
        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn equipment_grants_are_local_to_one_recipient_and_limited() {
    for (policy, granted) in [("admins", false), ("everyone", true), ("nobody", false), ("bad", false)] {
        let vm = Vm::new("weapons", Limits::SERVER, |_| {}).unwrap();
        vm.set("weapon_list", "pistol 362c337e\nspistol 362c337e\n").unwrap();
        vm.load("fixture", r#"
            clock, count, admin = 0, 0, false
            function now() return clock end
            function is_admin(id) return admin end
            function player(id) return if id == 7 then {pos={}} else nil end
            function net.emit(id, event, key)
                assert(id == 7)
                if event == "weapons:apply" then
                    assert(key == "362c337e")
                    count += 1
                end
            end
        "#).unwrap();
        let src = include_str!("../../resources/weapons/server.luau")
            .replace("local access = \"admins\"", &format!("local access = \"{policy}\""));
        vm.load("server.luau", &src).unwrap();
        let run = |query: &str| {
            vm.load("advance", "clock += 3").unwrap();
            vm.command("weapon", 7, &[query.to_owned()], "").unwrap().unwrap();
        };
        run("pis");
        run(".*");
        run("");
        assert!(vm.fire_net("weapons:script", Some(7), &[json!(7), json!("pistol")]).is_empty());
        assert!(vm.fire_net("weapons:pick", Some(7), &[json!("pistol"), json!(8)]).is_empty());
        assert_eq!(vm.eval("return count").unwrap(), json!(0));
        run("PISTOL");
        assert!(vm.fire("weapons:script", &[json!(7), json!("pistol")]).is_empty());
        assert_eq!(vm.eval("return count").unwrap(), json!(u8::from(granted)));
        vm.load("admin", "admin = true; clock += 3").unwrap();
        assert!(vm.fire("weapons:script", &[json!(7), json!("spis")]).is_empty());
        let extra = u8::from(policy == "admins" || granted);
        assert_eq!(vm.eval("return count").unwrap(), json!(u8::from(granted) + extra));
    }
}

#[test]
fn equipment_polls_once_and_older_clients_do_not_need_the_bridge() {
    let vm = Vm::new("weapons", Limits::CLIENT, |_| {}).unwrap();
    vm.load("fixture", "ui = { notify = function(text) notice = text end }; starts, polls = 0, 0").unwrap();
    vm.load("client.luau", include_str!("../../resources/weapons/client.luau")).unwrap();
    let receive = || assert!(vm.fire_net("weapons:apply", None, &[json!("362c337e")]).is_empty());
    receive();
    vm.load("bridge", r#"
        function weapon_step(key)
            if key then starts += 1; return "waiting" end
            polls += 1
            return "done"
        end
    "#).unwrap();
    receive();
    assert!(vm.fire_net("weapons:apply", None, &[json!("ccca787d")]).is_empty());
    assert_eq!(vm.eval("return notice").unwrap(), json!("Still waiting for your last choice. Try again when it finishes."));
    for _ in 0..3 { assert!(vm.fire("tick", &[]).is_empty()); }
    assert_eq!(vm.eval("return {starts, polls}").unwrap(), json!([1, 1]));
}

/// Runs `resources/weapons/server.luau` with the world stood in for: players
/// 7 and 8 are here, 9 is not. `taken` collects what `weapons:taken` raised
/// and `asked` what was sent to a player's game.
fn take_fixture(timeout_ms: u32) -> Vm {
    let vm = Vm::new("weapons", Limits::SERVER, |_| {}).unwrap();
    vm.set("weapon_list", "pistol 362c337e\n").unwrap();
    vm.load("fixture", r#"
        taken, asked, admin = {}, {}, false
        function now() return 0 end
        function is_admin(id) return admin end
        function player(id) return if id == 7 or id == 8 then {pos={}} else nil end
        function emit(event, id, hash, ok, why) taken[#taken + 1] = {event, id, hash, ok, why} end
        function net.emit(id, event, hash) asked[#asked + 1] = {id, event, hash} end
        function report()
            local r = {}
            for _, t in taken do
                assert(t[1] == "weapons:taken")
                r[#r + 1] = {t[2], t[3], t[4], t[5] or "-"}
            end
            return r
        end
    "#).unwrap();
    let src = include_str!("../../resources/weapons/server.luau")
        .replace("local answer_ms = 5000", &format!("local answer_ms = {timeout_ms}"));
    vm.load("server.luau", &src).unwrap();
    vm
}

/// What `weapons:taken` raised so far, as (id, hash, ok, why or "-").
fn reported(vm: &Vm) -> Vec<serde_json::Value> {
    vm.eval("return report()").unwrap().as_array().cloned().unwrap_or_default()
}

/// What was asked of players' games, as (id, event, hash).
fn asked(vm: &Vm) -> Vec<serde_json::Value> {
    vm.eval("return asked").unwrap().as_array().cloned().unwrap_or_default()
}

/// Taking is not limited by the target's admin status or the host's `access`
/// choice, only a server script starts it, and the answer is checked.
#[test]
fn a_server_script_takes_a_weapon_from_any_player() {
    for admin in [false, true] {
        let vm = take_fixture(5000);
        vm.load("admin", &format!("admin = {admin}")).unwrap();
        assert!(vm.fire("weapons:take", &[json!(7), json!("362C337E")]).is_empty());
        // Asked once, in lower case; nothing is reported until the game answers.
        assert_eq!(asked(&vm), [json!([7, "weapons:remove", "362c337e"])]);
        assert!(reported(&vm).is_empty());
        // A client cannot start a take, for itself or anyone.
        assert!(vm.fire_net("weapons:take", Some(7), &[json!(7), json!("362c337e")]).is_empty());
        assert_eq!(asked(&vm).len(), 1);
        // Another player's answer, another weapon's and malformed ones are ignored.
        assert!(vm.fire_net("weapons:removed", Some(8), &[json!("362c337e"), json!(true), json!("")]).is_empty());
        assert!(vm.fire_net("weapons:removed", Some(7), &[json!("13a8dc79"), json!(true), json!("")]).is_empty());
        assert!(vm.fire_net("weapons:removed", Some(7), &[json!("362c337e"), json!("yes"), json!("")]).is_empty());
        assert!(vm.fire_net("weapons:removed", Some(7), &[json!("362c337e"), json!(true), json!(""), json!(1)]).is_empty());
        assert!(reported(&vm).is_empty());
        assert!(vm.fire_net("weapons:removed", Some(7), &[json!("362c337e"), json!(true), json!("")]).is_empty());
        assert_eq!(reported(&vm), [json!([7, "362c337e", true, "-"])]);
        // The same answer twice raises nothing more, and the player can be asked again.
        assert!(vm.fire_net("weapons:removed", Some(7), &[json!("362c337e"), json!(true), json!("")]).is_empty());
        assert_eq!(reported(&vm).len(), 1);
        assert!(vm.fire("weapons:take", &[json!(7), json!("362c337e")]).is_empty());
        assert_eq!(asked(&vm).len(), 2);
    }
}

/// The refusals: each says why on `weapons:taken` and asks nobody.
#[test]
fn taking_a_weapon_refuses_what_it_cannot_do() {
    let vm = take_fixture(5000);
    for (id, hash, why) in [
        (9, "362c337e", "no such player"),
        (7, "pistol", "not a weapon"),
        (7, "0", "not a weapon"),
        (7, "000000000", "not a weapon"),
        (7, "", "not a weapon"),
    ] {
        assert!(vm.fire("weapons:take", &[json!(id), json!(hash)]).is_empty());
        let last = reported(&vm).pop().unwrap();
        assert_eq!((&last[0], &last[2], &last[3]), (&json!(id), &json!(false), &json!(why)), "{hash:?}");
        assert!(asked(&vm).is_empty(), "{hash:?} asks nobody");
    }
    // One take at a time for a player, so a script calling it every frame costs one message.
    let before = reported(&vm).len();
    assert!(vm.fire("weapons:take", &[json!(7), json!("362c337e")]).is_empty());
    for _ in 0..3 {
        assert!(vm.fire("weapons:take", &[json!(7), json!("13a8dc79")]).is_empty());
    }
    assert_eq!(asked(&vm).len(), 1);
    let busy = reported(&vm).iter().filter(|t| t[3] == json!("busy")).count();
    assert_eq!((busy, reported(&vm).len() - before), (3, 3));
    // Not a number or not a string: dropped, not an error.
    assert!(vm.fire("weapons:take", &[json!("8"), json!("362c337e")]).is_empty());
    assert!(vm.fire("weapons:take", &[json!(8), json!(5)]).is_empty());
    assert_eq!(asked(&vm).len(), 1);
    assert_eq!(reported(&vm).len() - before, 3);
}

/// What the player's game says it could not do is passed on if it is a reason
/// the client knows and as "refused" if not; a game that never answers, or a
/// player who leaves, is reported too.
#[test]
fn a_take_reports_the_reason_the_game_gave_and_the_ones_that_never_answer() {
    let vm = take_fixture(0);
    let ask = |vm: &Vm, id: u32| vm.fire("weapons:take", &[json!(id), json!("362c337e")]);
    let answer = |vm: &Vm, id: u32, ok: bool, why: &str| {
        vm.fire_net("weapons:removed", Some(id), &[json!("362c337e"), json!(ok), json!(why)])
    };
    for (said, passed_on) in [("not carried", "not carried"), ("in car", "in car"), ("<b>x</b>", "refused"), ("", "refused")] {
        assert!(ask(&vm, 7).is_empty());
        assert!(answer(&vm, 7, false, said).is_empty());
        assert_eq!(reported(&vm).pop().unwrap(), json!([7, "362c337e", false, passed_on]));
    }
    // No answer: the timer (here 0 ms) reports it and frees the player for the next take.
    assert!(ask(&vm, 7).is_empty());
    assert!(vm.tick().is_empty());
    assert_eq!(reported(&vm).pop().unwrap(), json!([7, "362c337e", false, "no answer"]));
    // A late answer to a take already reported is ignored.
    let before = reported(&vm).len();
    assert!(answer(&vm, 7, true, "").is_empty());
    assert_eq!(reported(&vm).len(), before);
    assert!(ask(&vm, 7).is_empty());
    assert_eq!(asked(&vm).len(), 6, "free to be asked again");
    // A player who leaves while asked.
    let vm = take_fixture(5000);
    assert!(ask(&vm, 8).is_empty());
    assert!(vm.fire("player_left", &[json!({"id": 8, "name": "b"})]).is_empty());
    assert_eq!(reported(&vm), [json!([8, "362c337e", false, "left"])]);
    assert!(vm.tick().is_empty());
    assert_eq!(reported(&vm).len(), 1, "nothing left for the timer to report");
}

/// The client asks its game with `weapon.remove` and says what it answered;
/// without that function (an older FasterMP) it says so instead of raising.
#[test]
fn the_client_removes_what_the_server_asks_and_answers() {
    let vm = Vm::new("weapons", Limits::CLIENT, |_| {}).unwrap();
    vm.load("fixture", r#"
        ui = { notify = function(text) end }
        sent, removed = {}, {}
        function net.emit(event, ...) sent[#sent + 1] = {event, ...} end
    "#).unwrap();
    vm.load("client.luau", include_str!("../../resources/weapons/client.luau")).unwrap();
    let ask = |hash: &str| assert!(vm.fire_net("weapons:remove", None, &[json!(hash)]).is_empty());
    ask("362c337e");
    assert_eq!(vm.eval("return sent").unwrap(), json!([["weapons:removed", "362c337e", false, "update FasterMP"]]));
    vm.load("game", r#"
        weapon = { remove = function(hash)
            removed[#removed + 1] = hash
            if hash == "362c337e" then return true end
            if hash == "13a8dc79" then return false, "in car" end
            error("raised")
        end }
        sent = {}
    "#).unwrap();
    ask("362c337e");
    ask("13a8dc79");
    ask("0208ac5f");
    // Not a hash: never reaches the game and is not answered.
    ask("pistol");
    assert!(vm.fire_net("weapons:remove", None, &[json!(5)]).is_empty());
    assert_eq!(vm.eval("return removed").unwrap(), json!(["362c337e", "13a8dc79", "0208ac5f"]));
    assert_eq!(vm.eval("return sent").unwrap(), json!([
        ["weapons:removed", "362c337e", true, ""],
        ["weapons:removed", "13a8dc79", false, "in car"],
        ["weapons:removed", "0208ac5f", false, "the game would not take it"],
    ]));
}

/// Through a real server: a second resource calls `take_weapon`, the target's
/// game is asked, its answer is passed to `weapons:taken`, and a client that
/// was never asked cannot make one.
#[test]
fn take_weapon_asks_the_players_game_and_reports_its_answer() {
    let root = std::env::temp_dir().join(format!("sixm-take-weapon-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("weapons")).unwrap();
    std::fs::create_dir_all(root.join("police")).unwrap();
    for file in ["resource.toml", "server.luau", "client.luau", "weapons.txt"] {
        std::fs::copy(shipped().join("weapons").join(file), root.join("weapons").join(file)).unwrap();
    }
    std::fs::write(root.join("police/resource.toml"), "server_scripts = [\"server.luau\"]\n").unwrap();
    let script = r#"
        register_command("seize", function(src, args) take_weapon(tonumber(args[1]), args[2]) end)
        on("weapons:taken", function(id, hash, ok, why)
            net.emit(-1, "police:taken", {id = id, hash = hash, ok = ok, why = why})
        end)
    "#;
    std::fs::write(root.join("police/server.luau"), script).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let host = Resources::start(&server, root.clone(), Admins::default(), |l| eprintln!("{l}"));
    assert!(host.console("resources").contains("police") && host.console("resources").contains("weapons"));
    let addr = server.addr.to_string();
    let a = Client::connect(&addr, "alice", Identity::generate().unwrap()).unwrap();
    let b = Client::connect(&addr, "bob", Identity::generate().unwrap()).unwrap();
    until("joined", || a.view().id.is_some() && b.view().id.is_some());
    let (ia, ib) = (a.view().id.unwrap(), b.view().id.unwrap());
    // The next script event called `name` that `c` hears (or 10 s).
    let next = |c: &Client, name: &str| {
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            let found = c.events().into_iter().find_map(|e| match e {
                Event::Script { name: n, args } if n == name => Some(args),
                _ => None,
            });
            if found.is_some() {
                return found;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    };
    // Neither player is an admin: alice's command still takes from bob.
    a.command(&format!("seize {ib} 13A8DC79"));
    assert_eq!(next(&b, "weapons:remove"), Some(vec![json!("13a8dc79")]));
    // A client that was not asked cannot report a take, and cannot start one.
    a.emit("weapons:removed", vec![json!("13a8dc79"), json!(true), json!("")]);
    a.emit("weapons:take", vec![json!(ib), json!("362c337e")]);
    b.emit("weapons:removed", vec![json!("362c337e"), json!(true), json!("")]);
    b.emit("weapons:removed", vec![json!("13a8dc79"), json!(false), json!("not carried")]);
    assert_eq!(
        next(&a, "police:taken"),
        Some(vec![json!({"id": ib, "hash": "13a8dc79", "ok": false, "why": "not carried"})])
    );
    a.command(&format!("seize {ia} 362c337e"));
    assert_eq!(next(&a, "weapons:remove"), Some(vec![json!("362c337e")]));
    a.emit("weapons:removed", vec![json!("362c337e"), json!(true), json!("")]);
    assert_eq!(next(&a, "police:taken"), Some(vec![json!({"id": ia, "hash": "362c337e", "ok": true})]));
    a.command("seize 999 362c337e");
    assert_eq!(
        next(&a, "police:taken"),
        Some(vec![json!({"id": 999, "hash": "362c337e", "ok": false, "why": "no such player"})])
    );
}

#[test]
fn equipment_categories_are_navigation_not_grants() {
    let vm = Vm::new("weapons", Limits::SERVER, |_| {}).unwrap();
    vm.set("weapon_list", include_str!("../../resources/weapons/weapons.txt")).unwrap();
    vm.load("fixture", r#"
        clock, grants = 0, 0
        function now() return clock end
        function is_admin(id) return id == 7 end
        function player(id) return {pos={}} end
        function net.emit(id, event, data, restricted)
            assert(id == 7)
            if event == "weapons:apply" then
                assert(data == "ccca787d")
                grants += 1
            elseif event == "weapons:page" then
                assert(restricted and table.find(data.tools, "fishing-rod"))
                assert(not table.find(data.tools, "camera"))
            else
                assert(event == "chat:add")
            end
        end
    "#).unwrap();
    vm.load("server.luau", include_str!("../../resources/weapons/server.luau")).unwrap();
    assert!(vm.fire_net("weapons:list", Some(7), &[]).is_empty());
    for query in ["", "tools", "camera", "grenade", "ccca787d", "fishing-rod"] {
        vm.load("advance", "clock += 3").unwrap();
        vm.command("weapon", 7, &[query.to_owned()], "").unwrap().unwrap();
    }
    vm.load("advance", "clock += 2").unwrap();
    assert!(vm.fire_net("weapons:pick", Some(7), &[json!("fishing-rod")]).is_empty());
    assert_eq!(vm.eval("return grants").unwrap(), json!(1));
}

/// Waits until `ok`, 10 s at most.
fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !ok() {
        assert!(Instant::now() < end, "never: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// `/time` and `/weather`: an admin's change reaches every player, another
/// player's is refused, and a wrong value changes nothing.
#[test]
fn admins_set_the_time_and_weather() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    server.set_world(|w| w.ms_per_minute = 0);
    let boss = Identity::generate().unwrap();
    let admins = Admins::default();
    admins.write().unwrap().insert(boss.public_hex());
    let resources = Resources::start(&server, shipped(), admins, |_| {});
    let addr = server.addr.to_string();
    let a = Client::connect(&addr, "alice", boss).unwrap();
    let b = Client::connect(&addr, "bob", Identity::generate().unwrap()).unwrap();
    until("both in", || server.players().len() == 2);
    // Types a line and waits for the server's answer with `part` in it.
    let says = |c: &Client, line: &str, part: &str| {
        c.command(line);
        until(&format!("`{part}` after /{line}"), || c.events().iter().any(|e| matches!(e, Event::Notice(t) if t.contains(part))));
    };
    let clock = || { let w = server.world(); (w.hour, w.minute, w.ms_per_minute) };
    let seen = |h, m| until("bob sees the time", || b.view().world_now().is_some_and(|w| (w.hour, w.minute) == (h, m)));
    let seen_weather = |name| until("bob sees the weather", || b.view().world_now().is_some_and(|w| w.weather == crate::joaat(name)));

    says(&b, "time 03:00", "admin");
    says(&b, "weather thunder now", "admin");
    assert_eq!((clock(), server.world().weather), ((12, 0, 0), 0));

    says(&a, "time 21:30", "21:30");
    assert_eq!(clock(), (21, 30, 0));
    seen(21, 30);
    says(&a, "time 25:00", "didn't work");
    assert_eq!(clock(), (21, 30, 0));

    // Run starts a stopped clock, and leaves a running one's pace alone.
    says(&a, "time run", "now.");
    assert_eq!(clock().2, 2000);
    server.set_world(|w| w.ms_per_minute = 5000);
    says(&a, "time run", "now.");
    assert_eq!(clock().2, 5000);
    says(&a, "time freeze", "stopped");
    assert_eq!(clock().2, 0);
    says(&a, "time run", "now.");
    assert_eq!(clock().2, 5000, "back to the pace before the freeze");

    says(&a, "weather Rain now", "Weather: rain.");
    assert_eq!(server.world().weather, crate::joaat("rain"));
    seen_weather("rain");
    says(&a, "weather snowstorm", "no weather");
    assert_eq!(server.world().weather, crate::joaat("rain"), "a wrong name changes nothing");
    says(&a, "weather fog", "Weather: fog");
    says(&a, "weather clear", "Next weather");
    assert_eq!(server.world().weather, crate::joaat("fog"), "a blend is not cut short");
    // The server's beat leaves the waiting one alone while the blend runs.
    assert!(crate::weather::beat(&server.handle()).is_none());
    assert_eq!(server.world().weather, crate::joaat("fog"));
    // And a newer one replaces it.
    says(&a, "weather rain now", "Weather: rain.");
    assert!(crate::weather::beat(&server.handle()).is_none());
    assert_eq!(server.world().weather, crate::joaat("rain"));
    drop((a, b, resources, server));
}

/// Admins' tags in chat: on an admin's lines only, as `[admin_tag]` sets
/// them; each admin changes their own with /tag, kept by their key through a
/// restart; and a server with tags off has none to change.
#[test]
fn admins_lines_carry_their_tag_and_each_admin_sets_their_own() {
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            if e.path().is_dir() {
                copy(&e.path(), &to.join(e.file_name()))
            } else {
                std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
            }
        }
    }
    let root = std::env::temp_dir().join(format!("sixm-admin-tags-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    copy(
        &shipped().join("chat"),
        &root.join("resources").join("chat"),
    );
    let dir = root.join("resources");
    let boss = Identity::generate().unwrap().pkcs8().to_vec();
    let bo_key = Identity::generate().unwrap().pkcs8().to_vec();
    let bo_hex = Identity::from_pkcs8(&bo_key).unwrap().public_hex();
    let admins = Admins::default();
    let rt = tokio::runtime::Runtime::new().unwrap();
    // A server with its chat, an admin (boss) and a player in: (server, resources, boss, player).
    let run = |tag: crate::config::AdminTag| {
        let options = ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            max_players: 8,
            ..Default::default()
        };
        let server = rt.block_on(start(options, |_| {})).unwrap();
        let id = Identity::from_pkcs8(&boss).unwrap();
        admins.write().unwrap().insert(id.public_hex());
        let db = crate::database::Engine::new(root.join("data"), Default::default());
        let resources = Resources::configured(
            db,
            Default::default(),
            &server,
            dir.clone(),
            admins.clone(),
            (tag, Default::default()),
            false,
            |_| {},
        );
        let addr = server.addr.to_string();
        let a = Client::connect(&addr, "Ann", id).unwrap();
        let b = Client::connect(&addr, "Bo", Identity::from_pkcs8(&bo_key).unwrap()).unwrap();
        until("both in", || server.players().len() == 2);
        // The admin's /tag, with Tab's values for each of its words.
        let joined = wait(&a, 300);
        let listed = joined.iter().find_map(|e| match e {
            Event::Script { name, args } if name == "chat:suggestions" => {
                args[0].as_array().cloned()
            }
            _ => None,
        });
        let tag = listed
            .unwrap_or_default()
            .into_iter()
            .find(|c| c["name"] == "tag")
            .expect("/tag listed");
        assert!(
            tag["after"]["colour"]
                .as_array()
                .is_some_and(|c| c.contains(&json!("red"))),
            "{tag}"
        );
        assert_eq!(tag["after"]["bold"], json!(["on", "off"]));
        assert_eq!(tag["after"]["text"], json!(null));
        wait(&b, 300);
        (server, resources, a, b)
    };
    // The first `chat:add` `c` gets after `send` that `ok` takes: (text, tag).
    let next = |c: &Client, send: &dyn Fn(), ok: &dyn Fn(&serde_json::Value) -> bool| {
        wait(c, 100);
        send();
        let mut got = None;
        until("a chat line", || {
            got = c.events().into_iter().find_map(|e| match e {
                Event::Script { name, mut args } if name == "chat:add" && ok(&args[0]) => {
                    Some(args.remove(0))
                }
                _ => None,
            });
            got.is_some()
        });
        let m = got.unwrap();
        (
            m["text"].as_str().unwrap_or("").to_owned(),
            m["tag"].clone(),
        )
    };
    let says = |from: &Client, to: &Client, text: &str| {
        next(to, &|| from.emit("chat:message", vec![json!(text)]), &|m| {
            m["text"] == text
        })
        .1
    };
    let tag = |from: &Client, line: &str| {
        next(from, &|| from.command(line), &|m| m["kind"] == "system").0
    };
    let red = json!({"text": "[Admin]", "color": [230, 60, 60], "bold": false});

    let (server, resources, a, b) = run(Default::default());
    assert_eq!(says(&a, &b, "hi"), red, "the admin's line");
    assert_eq!(says(&b, &a, "hey"), json!(null), "a player's line has none");
    assert_eq!(
        next(&b, &|| a.command("me waves"), &|m| m["kind"] == "me").1,
        red
    );
    assert!(
        tag(&a, "tag").starts_with("Your tag: [Admin], red."),
        "{}",
        tag(&a, "tag")
    );
    assert!(tag(&a, "tag text Dev Team").contains("[Dev Team]"));
    assert!(tag(&a, "tag colour #3080FF").contains("#3080ff"));
    assert!(tag(&a, "tag bold on").ends_with("bold."));
    assert!(
        tag(&a, "tag text ABCDEFGHIJKLMNOPQ").contains("1 to 16"),
        "too long changes nothing"
    );
    assert!(tag(&a, "tag colour crimson").contains("#rrggbb"));
    let dev = json!({"text": "[Dev Team]", "color": [0x30, 0x80, 0xff], "bold": true});
    assert_eq!(says(&a, &b, "hi"), dev);
    // A player has no tag to change: the server refuses before the chat sees it.
    b.command("tag off");
    until("bo refused", || {
        b.events()
            .iter()
            .any(|e| matches!(e, Event::Notice(t) if t.contains("only an admin")))
    });
    assert_eq!(says(&a, &b, "hi"), dev);
    drop((a, b, resources, server));

    // Kept by the admin's key, past a restart.
    let (server, resources, a, b) = run(Default::default());
    assert_eq!(says(&a, &b, "back"), dev);
    // Every game is told the admins' tags, for nameplates, when they change.
    let tags = |c: &Client, ok: &dyn Fn(&serde_json::Value) -> bool| {
        until("the tags", || {
            c.events().iter().any(|e| matches!(e, Event::Script { name, args } if name == "chat:tags" && ok(&args[0])))
        })
    };
    let none = |v: &serde_json::Value| {
        v.as_array().is_some_and(|a| a.is_empty()) || v.as_object().is_some_and(|o| o.is_empty())
    };
    assert!(tag(&a, "tag off").contains("off"));
    tags(&b, &none);
    // Hidden, a change still says what it keeps.
    assert_eq!(
        tag(&a, "tag bold on"),
        "Your tag is off: [Dev Team], #3080ff, bold (/tag on shows it)."
    );
    assert_eq!(says(&a, &b, "hidden"), json!(null));
    assert!(tag(&a, "tag on").contains("[Dev Team]"));
    let ann = server
        .players()
        .into_iter()
        .find(|p| p.name == "Ann")
        .unwrap()
        .id;
    let listed = json!([{"id": ann, "name": "Ann", "text": "[Dev Team]", "color": [0x30, 0x80, 0xff], "bold": true}]);
    tags(&b, &|v| *v == listed);
    assert!(tag(&a, "tag reset").starts_with("Your tag: [Admin], red."));
    assert_eq!(says(&a, &b, "plain"), red);
    assert!(tag(&a, "tag colour blue").contains("blue"));
    // An admin changes another admin's tag by their #id; a player has none.
    let bo = server
        .players()
        .into_iter()
        .find(|p| p.name == "Bo")
        .unwrap()
        .id;
    assert!(tag(&a, &format!("tag #{bo} text Bot")).contains("isn't an admin"));
    assert!(tag(&a, "tag #99 off").contains("nobody is #99"));
    admins.write().unwrap().insert(bo_hex.clone());
    let told = next(&b, &|| a.command(&format!("tag #{bo} text Bot")), &|m| {
        m["text"]
            .as_str()
            .is_some_and(|t| t.contains("changed your tag"))
    });
    assert_eq!(told.0, "Ann changed your tag. Your tag: [Bot], red.");
    assert_eq!(
        says(&b, &a, "beep"),
        json!({"text": "[Bot]", "color": [230, 60, 60], "bold": false})
    );
    assert!(tag(&a, &format!("tag #{bo} colour green")).starts_with("Bo's tag: [Bot], green."));
    assert!(tag(&a, &format!("tag #{bo} brackets off")).contains("every admin's"));
    assert!(
        tag(&a, "tag").starts_with("Your tag: [Admin], blue."),
        "Ann's own kept"
    );
    assert!(tag(&a, &format!("tag #{bo} reset")).starts_with("Bo's tag: [Admin], red."));
    admins.write().unwrap().remove(&bo_hex);
    drop((a, b, resources, server));

    // server.toml's own look, and tags off.
    let set = crate::config::AdminTag {
        text: "Staff".into(),
        brackets: false,
        bold: true,
        ..Default::default()
    };
    let (server, resources, a, b) = run(set);
    assert_eq!(
        says(&a, &b, "hi"),
        json!({"text": "Staff", "color": [80, 150, 255], "bold": true}),
        "the admin's colour over the server's look"
    );
    // Brackets are every admin's: kept in the store over server.toml's.
    let blue = |text: &str| json!({"text": text, "color": [80, 150, 255], "bold": true});
    assert!(tag(&a, "tag brackets on").contains("Brackets on every admin's tag: on."));
    assert_eq!(says(&a, &b, "hi"), blue("[Staff]"));
    assert!(tag(&a, "tag brackets maybe").contains("on|off|default"));
    // A word said is kept, though it was server.toml's then.
    assert!(tag(&a, "tag text Staff").contains("[Staff]"));
    drop((a, b, resources, server));
    let (server, resources, a, b) = run(crate::config::AdminTag {
        bold: true,
        ..Default::default()
    });
    assert_eq!(says(&a, &b, "kept"), blue("[Staff]"));
    assert!(tag(&a, "tag text Admin").contains("[Admin]"));
    assert!(tag(&a, "tag brackets off").contains(": off."));
    assert_eq!(says(&a, &b, "hi"), blue("Admin"));
    assert!(
        tag(&a, "tag brackets default").contains(": on."),
        "server.toml's again"
    );
    assert_eq!(says(&a, &b, "hi"), blue("[Admin]"));
    drop((a, b, resources, server));
    let (server, resources, a, b) = run(crate::config::AdminTag {
        enabled: false,
        ..Default::default()
    });
    assert_eq!(says(&a, &b, "hi"), json!(null));
    assert!(tag(&a, "tag text Dev").contains("off on this server"));
    drop((a, b, resources, server));
    let _ = std::fs::remove_dir_all(root);
}

/// Changing the world often must not hold its clock up.
#[test]
fn the_clock_runs_on_through_many_changes() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    // A game second every 83 ms, a change about every 20.
    let first = server.set_world(|w| w.ms_per_minute = 5000).day_seconds();
    let from = Instant::now();
    while from.elapsed() < Duration::from_secs(2) {
        server.set_world(|w| w.ambient = !w.ambient);
        std::thread::sleep(Duration::from_millis(20));
    }
    let ran = server.world().day_seconds() - first;
    let real = from.elapsed().as_millis() as u32 * 60 / 5000;
    assert!(ran.abs_diff(real) <= 2, "{ran} game seconds, {real} expected");
}

#[test]
fn reconnect_and_chat_restart_keep_scenes_private_and_allow_exit() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let server = rt.block_on(start(ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), ..Default::default() }, |_| {})).unwrap();
    let resources = Resources::start(&server, shipped(), Admins::default(), |_| {});
    let addr = server.addr.to_string();
    let key = Identity::generate().unwrap();
    let join = || {
        let c = Client::connect(&addr, "scene", Identity::from_pkcs8(key.pkcs8()).unwrap()).unwrap();
        until("joined", || c.view().id.is_some());
        c
    };
    let a = join();
    let id = a.view().id.unwrap();
    let zone = |n| until("expected zone", || server.zone(id) == Some(n));
    let scene = |c: &Client| {
        c.emit("sixm:mode", vec![json!(true)]);
        zone(1);
        c.emit("sixm:scene", vec![json!(true)]);
        zone(1000 + id);
    };
    scene(&a);
    let b = Client::connect(&addr, "second", Identity::generate().unwrap()).unwrap();
    until("second joined", || b.view().id.is_some());
    let other = b.view().id.unwrap();
    assert_ne!(id, other);
    assert_eq!(server.zone(other), Some(0));
    b.emit("sixm:mode", vec![json!(true)]);
    b.emit("sixm:scene", vec![json!(true)]);
    until("two separate scenes", || server.zone(other) == Some(1000 + other));
    a.close_for_now();
    let mut a = join();
    zone(1000 + id);
    a.emit("sixm:mode", vec![json!(true)]);
    a.command("players");
    until("mode processed", || said(&a.events()).iter().any(|m| m.2.contains(" in: ")));
    zone(1000 + id);
    a.emit("sixm:scene", vec![json!(true)]);
    zone(1000 + id);
    a.emit("sixm:mode", vec![json!(false)]);
    zone(0);
    for story in [false, true] {
        scene(&a);
        a.close();
        until("really left", || server.zone(id).is_none());
        a = join();
        assert_eq!(a.view().id, Some(id));
        zone(0);
        if story {
            scene(&a);
            assert!(resources.console("restart chat").contains("restarted"));
            a.emit("sixm:scene", vec![json!(false)]);
            zone(1);
        } else {
            a.emit("sixm:mode", vec![json!(false)]);
            zone(0);
        }
    }
    assert_eq!(server.zone(other), Some(1000 + other));
}

#[test]
fn only_admins_move_players_and_respect_the_targets_mode() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let server = rt.block_on(start(ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), ..Default::default() }, |_| {})).unwrap();
    let boss = Identity::generate().unwrap();
    let admins = Admins::default();
    admins.write().unwrap().insert(boss.public_hex());
    let resources = Resources::start(&server, shipped(), admins, |_| {});
    let addr = server.addr.to_string();
    let a = Client::connect(&addr, "admin", boss).unwrap();
    let b = Client::connect(&addr, "player", Identity::generate().unwrap()).unwrap();
    until("suggestions without zone", || b.events().iter().any(|e| matches!(e,
        Event::Script { name, args } if name == "chat:suggestions"
            && args[0].as_array().unwrap().iter().all(|s| s["name"] != "zone"))));
    // An admin's include the admins' own, with how to type them.
    until("an admin's suggestions with zone and time", || a.events().iter().any(|e| matches!(e,
        Event::Script { name, args } if name == "chat:suggestions"
            && args[0].as_array().unwrap().iter().any(|s| s["name"] == "zone")
            && args[0].as_array().unwrap().iter().any(|s| s["name"] == "time" && s["usage"].as_str().is_some_and(|u| u.starts_with("/time"))))));
    let id = b.view().id.unwrap();
    b.command("zone 5");
    until("admin only", || b.events().iter().any(|e| matches!(e, Event::Notice(t) if t.contains("admin"))));
    let command = |args: &str, reply: &str| {
        a.command(&format!("zone {args}"));
        until(reply, || said(&a.events()).iter().any(|m| m.2.contains(reply)));
    };
    command("7", "you are in zone 7");
    command("#bad 0", "player number");
    command("#99999 0", "no player");
    command(&format!("#{id} 1000"), "0 to 999");
    command(&format!("#{id} 1e2"), "0 to 999");
    command(&format!("#{id} 1"), "is for story mode");
    assert_eq!(server.zone(id), Some(0));
    command(&format!("#{id} 8"), "is in zone 8");
    command(&format!("#{id} 0"), "is in zone 0");
    b.emit("sixm:mode", vec![json!(true)]);
    b.emit("sixm:scene", vec![json!(true)]);
    until("private scene", || server.zone(id) == Some(1000 + id));
    assert!(resources.console("restart chat").contains("restarted"));
    command(&format!("#{id} 0"), "story mode stays");
    command(&format!("#{id} 1"), "is in zone 1");
    assert_eq!(server.zone(id), Some(1));
    assert_eq!(server.zone(a.view().id.unwrap()), Some(7));
    let grid = 0x5243_0001;
    assert!(server.handle().set_zone(id, grid));
    b.emit("sixm:mode", vec![json!(true)]);
    b.command("players");
    until("still on the grid", || said(&b.events()).iter().any(|m| m.2.contains(" in: ")));
    assert_eq!(server.zone(id), Some(grid));
    assert!(resources.console("restart chat").contains("restarted"));
    command(&format!("#{id} 0"), "mode unknown");
    assert_eq!(server.zone(id), Some(grid));
}

/// Two story players lose their connection in a cutscene and come back while
/// their places are held. One's cutscene still runs: they are never among the
/// others, not for a moment. The other's ended meanwhile, which their game
/// never says: they are back with the others by themselves. And the wait for
/// that word undoes nothing that happens to other players during it.
#[test]
fn a_lost_connection_neither_exposes_a_running_scene_nor_keeps_an_ended_one() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let log = lines.clone();
    let server = rt
        .block_on(start(ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), ..Default::default() }, move |l| {
            log.lock().unwrap().push(l.to_string())
        }))
        .unwrap();
    let resources = Resources::start(&server, shipped(), Admins::default(), |_| {});
    let addr = server.addr.to_string();
    let join = |key: &Identity| {
        let c = Client::connect(&addr, "scene", Identity::from_pkcs8(key.pkcs8()).unwrap()).unwrap();
        until("joined", || c.view().id.is_some());
        c
    };
    let into_scene = |key: &Identity| {
        let c = join(key);
        let id = c.view().id.unwrap();
        c.emit("sixm:mode", vec![json!(true)]);
        c.emit("sixm:scene", vec![json!(true)]);
        until("alone", || server.zone(id) == Some(1000 + id));
        (c, id)
    };
    let (running, ended) = (Identity::generate().unwrap(), Identity::generate().unwrap());
    let (a, on) = into_scene(&running);
    let (b, over) = into_scene(&ended);
    // Five more who come back in the same way, each to something else.
    let keys: Vec<Identity> = (0..5).map(|_| Identity::generate().unwrap()).collect();
    let more: Vec<(Client, u32)> = keys.iter().map(into_scene).collect();
    let ids: Vec<u32> = more.iter().map(|m| m.1).collect();
    a.close_for_now();
    b.close_for_now();
    more.into_iter().for_each(|(c, _)| c.close_for_now());
    let seen = lines.lock().unwrap().len();
    let (a, b) = (join(&running), join(&ended));
    let mut more: Vec<Client> = keys.iter().map(join).collect();
    a.emit("sixm:mode", vec![json!(true)]);
    b.emit("sixm:mode", vec![json!(true)]);
    for c in &more {
        c.emit("sixm:mode", vec![json!(true)]);
        c.command("players");
    }
    for c in &more {
        until("waiting", || said(&c.events()).iter().any(|m| m.2.contains(" in: ")));
    }
    let grid = 0x5243_0001;
    // 0 goes to free roam, 1 is put on a race's grid, 2 is moved by an admin.
    more[0].emit("sixm:mode", vec![json!(false)]);
    until("free roam at once", || server.zone(ids[0]) == Some(0));
    assert!(server.handle().set_zone(ids[1], grid));
    resources.console(&format!("zone #{} 1", ids[2]));
    until("moved by an admin", || server.zone(ids[2]) == Some(1));
    // 3 leaves for good and is in a new cutscene; 4 is lost and back again.
    more.remove(3).close();
    until("left", || server.zone(ids[3]).is_none());
    let (again, same) = into_scene(&keys[3]);
    assert_eq!(same, ids[3]);
    more.remove(3).close_for_now();
    let back = join(&keys[4]);
    back.emit("sixm:mode", vec![json!(true)]);
    back.emit("sixm:scene", vec![json!(true)]);
    // The game sees its cutscene a little later.
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(server.zone(on), Some(1000 + on));
    a.emit("sixm:scene", vec![json!(true)]);
    let end = Instant::now() + Duration::from_secs(20);
    while server.zone(over) != Some(1) {
        assert!(Instant::now() < end, "still alone after a cutscene that is over");
        std::thread::sleep(Duration::from_millis(50));
    }
    // Well past the wait: a cutscene that runs is never cut short.
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(server.zone(on), Some(1000 + on));
    let want = [0, grid, 1, 1000 + ids[3], 1000 + ids[4]];
    assert_eq!(ids.iter().map(|&i| server.zone(i).unwrap()).collect::<Vec<_>>(), want);
    for id in [on, ids[4]] {
        let moved = format!("#{id} is in zone");
        assert!(!lines.lock().unwrap()[seen..].iter().any(|l| l.contains(&moved)), "moved during a cutscene");
    }
    drop((again, back, more));
    a.emit("sixm:scene", vec![json!(false)]);
    until("the cutscene is over", || server.zone(on) == Some(1));
}

/// `set_car_looks` and `car_looks` from a resource: what a script sets is
/// what everyone is told, and every refusal says why.
#[test]
fn a_resource_sets_a_cars_looks_and_reads_them_back() {
    let root = std::env::temp_dir().join(format!("sixm-looks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("looks");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resource.toml"),
        "version = \"1.0\"\nserver_scripts = [\"server.luau\"]\n",
    )
    .unwrap();
    std::fs::write(dir.join("server.luau"), r#"
        register_command("paint", function(src, args)
            local looks = { kit = "5", parts = { { "fdb508cb", "c3a1" }, { "0x8cb81681", "2002" } }, dirt = 0.5 }
            local how = args[2]
            if how == "hash" then looks.parts[1][2] = "zz"
            elseif how == "long" then looks.kit = "123456789"
            elseif how == "dirt" then looks.dirt = 2
            elseif how == "typo" then looks.part, looks.parts = looks.parts, nil
            elseif how == "shape" then looks = 3
            elseif how == "twice" then looks.parts[2][2] = "c3a1"
            elseif how == "slots" then looks.parts[2][1] = "fdb508cb"
            elseif how == "nokit" then looks.kit = nil
            elseif how == "zerokit" then looks.kit = "0"
            elseif how == "preset" then looks.preset = "9"
            elseif how == "empty" then looks = {}
            elseif how == "many" then
                looks.parts = {}
                for i = 1, 257 do looks.parts[i] = { string.format("%x", i), string.format("%x", i) } end
            end
            print("paint", set_car_looks(tonumber(args[1]), looks))
        end)
        register_command("readback", function(src, args)
            local l = car_looks(tonumber(args[1]))
            if not l then return print("readback none") end
            print("readback", l.kit, #l.parts, l.parts[1][1], l.parts[1][2], l.parts[2][1], l.parts[2][2], string.format("%.2f", l.dirt))
        end)
    "#).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions {
        bind: "127.0.0.1:0".parse().unwrap(),
        max_players: 8,
        ..Default::default()
    };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l = lines.clone();
    let r = Resources::start(&server, root.clone(), Admins::default(), move |line| {
        l.lock().unwrap().push(line)
    });
    let a = Client::connect(
        &server.addr.to_string(),
        "painter",
        Identity::generate().unwrap(),
    )
    .unwrap();
    until("joined", || a.view().id.is_some());
    a.spawn_object(larp_net::ObjectKind::Vehicle, 0x3d45, [0.0; 3], 0.0);
    until("a car", || !server.objects().is_empty());
    let car = server.objects()[0].id;
    let say = |line: String| {
        lines.lock().unwrap().clear();
        r.console(&line);
        let said = lines.lock().unwrap().join("\n");
        said
    };

    assert!(say(format!("readback {car}")).contains("readback none"));
    assert!(say(format!("paint {car}")).contains("paint true"));
    // Hashes come back as hex, paint first, dirt as the number it was.
    let back = say(format!("readback {car}"));
    assert!(
        back.contains("readback 5 2 fdb508cb c3a1 8cb81681 2002 0.50"),
        "{back}"
    );
    until("the owner is told", || {
        a.view()
            .objects
            .get(&car)
            .and_then(|o| o.looks.as_ref())
            .is_some_and(|l| l.kit == 5)
    });
    // What they hand back is what they were given: an equal set is no revision.
    assert!(say(format!("paint {car}")).contains("paint true"));
    assert_eq!(server.handle().car_looks(car).map(|l| l.version), Some(1));

    for (how, why) in [
        ("hash", "a hash is not up to 8 hex digits"),
        ("long", "a hash is not up to 8 hex digits"),
        ("dirt", "dirt is a number from 0 to 1"),
        ("typo", "give {kit, parts"),
        ("shape", "give {kit, parts"),
        ("preset", "give {kit, parts"),
        ("twice", "an item is listed twice"),
        ("slots", "a slot is listed twice"),
        ("nokit", "a kit is needed"),
        ("zerokit", "a kit is needed"),
        ("empty", "a kit is needed"),
        ("many", "too many parts"),
    ] {
        let said = say(format!("paint {car} {how}"));
        assert!(
            said.contains("paint false") && said.contains(why),
            "{how}: {said}"
        );
    }
    let said = say("paint 9999".into());
    assert!(
        said.contains("paint false") && said.contains("no such object"),
        "{said}"
    );
    assert_eq!(
        server.handle().car_looks(car).map(|l| l.version),
        Some(1),
        "no refusal changed the car"
    );
    a.close();
    let _ = std::fs::remove_dir_all(root);
}

/// `world.set_nameplates` hides players' names in every game that reads the
/// world, `world.get()` says so, a repeat changes nothing, and a game that
/// joins later is told in its `Welcome`.
#[test]
fn a_resource_hides_and_shows_names_over_heads() {
    let root = std::env::temp_dir().join(format!("sixm-names-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("names");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("resource.toml"), "version = \"1.0\"\nserver_scripts = [\"server.luau\"]\n").unwrap();
    std::fs::write(dir.join("server.luau"), r#"
        register_command("names", function(src, args)
            if args[1] == "get" then return print("names", tostring(world.get().nameplates)) end
            print("names", world.set_nameplates(args[1] == "on"))
        end)
    "#).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    assert_eq!(server.world().nameplates, None, "a server that never says leaves each player's own setting");
    let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l = lines.clone();
    let r = Resources::start(&server, root.clone(), Admins::default(), move |line| l.lock().unwrap().push(line));
    let a = Client::connect(&server.addr.to_string(), "first", Identity::generate().unwrap()).unwrap();
    until("joined", || a.view().id.is_some());
    let say = |line: &str| {
        lines.lock().unwrap().clear();
        r.console(line);
        lines.lock().unwrap().join("\n")
    };
    let hidden = |c: &Client| c.view().world_now().is_some_and(|w| w.nameplates == Some(false));
    assert!(say("names get").contains("names true"), "names are on until told");

    assert!(say("names off").contains("names true"));
    assert_eq!(server.world().nameplates, Some(false));
    until("the first game is told", || hidden(&a));
    assert!(say("names get").contains("names false"));
    // Nothing changes, so nothing is sent: a script may call it every tick.
    // `server.world()` is the world as of now, so its clock moves between two
    // reads: compare everything but the clock.
    let still = |w: larp_net::World| larp_net::World { hour: 0, minute: 0, second: 0, weather_segment: None, ..w };
    let before = still(server.world());
    assert!(say("names off").contains("names true"));
    assert_eq!(still(server.world()), before);

    let b = Client::connect(&server.addr.to_string(), "second", Identity::generate().unwrap()).unwrap();
    until("the second joined", || b.view().id.is_some());
    until("a game that joins later is told", || hidden(&b));

    assert!(say("names on").contains("names true"));
    until("names come back", || !hidden(&a) && !hidden(&b));
    assert!(say("names get").contains("names true"));
    a.close();
    b.close();
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn local_status_json_reports_roster_and_resource_state() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let admins = crate::Admins { keys: Admins::default(), file: "admins.txt".into() };
    let host = Resources::start(&server, shipped(), admins.keys.clone(), |_| {});
    let players = || {
        let line = crate::admin(&server, &admins, "players --json").unwrap();
        serde_json::from_str::<serde_json::Value>(&line).unwrap()
    };
    assert_eq!(players(), serde_json::json!({"sixm_status": 1, "players": []}));
    let client = Client::connect(&server.addr.to_string(), "river", Identity::generate().unwrap()).unwrap();
    let _ = wait(&client, 350);
    let status = players();
    let row = &status["players"][0];
    assert_eq!(row["name"], "river");
    assert_eq!(row["key"].as_str().unwrap().len(), 8);
    assert_eq!(row.as_object().unwrap().len(), 3);
    let chat = || {
        let line = host.console("resources --json");
        let value: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(value["sixm_status"], 1);
        value["resources"].as_array().unwrap().iter().find(|r| r["name"] == "chat").unwrap().clone()
    };
    assert_eq!(chat()["running"], true);
    assert!(chat()["kib"].is_number());
    host.console("stop chat");
    assert_eq!(chat()["running"], false);
    assert!(chat()["kib"].is_null());
    assert!(host.console("resources").contains("chat: stopped"));
}

/// A resource hears `player_died` and `player_respawned` with the documented
/// fields: the killer only when the game named another player who is in.
#[test]
fn resources_hear_deaths_and_respawns() {
    let root = std::env::temp_dir().join(format!("sixm-deaths-{}", std::process::id()));
    let dir = root.join("graves");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("resource.toml"), "server_scripts = [\"server.luau\"]\n").unwrap();
    let script = "on(\"player_died\", function(p, d)\n\
        net.emit(-1, \"graves:died\", {id = p.id, name = p.name, killer = d.killer, weapon = d.weapon})\nend)\n\
        on(\"player_respawned\", function(p)\n\
        net.emit(-1, \"graves:back\", {id = p.id, name = p.name})\nend)\n";
    std::fs::write(dir.join("server.luau"), script).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let _r = Resources::start(&server, root.clone(), Admins::default(), |l| eprintln!("{l}"));
    let addr = server.addr.to_string();
    let a = Client::connect(&addr, "alice", Identity::generate().unwrap()).unwrap();
    let b = Client::connect(&addr, "bob", Identity::generate().unwrap()).unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    while (a.view().players.len() < 1 || b.view().id.is_none()) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    let (ia, ib) = (a.view().id.unwrap(), b.view().id.unwrap());
    // The next script event called `name` that `a` hears (or 10 s).
    let next = |name: &str| {
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            let found = a.events().into_iter().find_map(|e| match e {
                Event::Script { name: n, args } if n == name => Some(args[0].clone()),
                _ => None,
            });
            if found.is_some() {
                return found;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    };
    b.died(Some(ia), 7);
    assert_eq!(next("graves:died"), Some(json!({"id": ib, "name": "bob", "killer": ia, "weapon": 7})));
    b.respawned();
    assert_eq!(next("graves:back"), Some(json!({"id": ib, "name": "bob"})));
    // Nobody named, themselves, or someone who isn't here: no killer.
    for who in [None, Some(ib), Some(999)] {
        b.died(who, 0);
        assert_eq!(next("graves:died"), Some(json!({"id": ib, "name": "bob", "weapon": 0})), "killer {who:?}");
        b.respawned();
        assert_eq!(next("graves:back"), Some(json!({"id": ib, "name": "bob"})), "killer {who:?}");
    }
    drop((a, b, server));
    let _ = std::fs::remove_dir_all(root);
}

/// Resources call each other's functions through the server: what a
/// resource provides is reachable once it has started well, and not after it
/// stops, restarts badly-or-well, or when its start failed.
#[test]
fn resources_call_each_other_while_they_run() {
    let root = std::env::temp_dir().join(format!("sixm-calls-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let write = |name: &str, manifest: &str, file: &str, script: &str| {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(manifest),
            if manifest == "resource.toml" {
                format!("server_scripts = [\"{file}\"]\n")
            } else {
                "fx_version 'cerulean'\ngame 'gta5'\nserver_scripts { 'g.lua' }".into()
            },
        )
        .unwrap();
        std::fs::write(dir.join(file), script).unwrap();
    };
    write(
        "bank",
        "resource.toml",
        "s.luau",
        "provide('balance', function(who) return 40, who end)\non('resource_stopping', function() print('stopping:', call('shop', 'peek')) end)",
    );
    write(
        "garage",
        "fxmanifest.lua",
        "g.lua",
        "exports('count', function(n) return n + 1 end)",
    );
    write(
        "shop",
        "resource.toml",
        "s.luau",
        r#"
        local function ask(name, res, fn, arg)
            register_command(name, function()
                local a, b = call(res, fn, arg)
                print(name .. ":", a, b)
            end)
        end
        ask("ask", "bank", "balance", "ann")
        ask("askgarage", "garage", "count", 4)
        ask("asklate", "late", "hi")
        -- What a stopping resource sees of itself from another: it is not there to be called.
        provide("peek", function() local _, why = call("bank", "balance") return why or "answered" end)
    "#,
    );
    write(
        "late",
        "resource.toml",
        "s.luau",
        "provide('hi', function() return 1 end)\nerror('not today')",
    );
    std::fs::write(
        root.join("late/resource.toml"),
        "autostart = false\nserver_scripts = [\"s.luau\"]\n",
    )
    .unwrap();

    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions {
        bind: "127.0.0.1:0".parse().unwrap(),
        max_players: 4,
        ..Default::default()
    };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l = lines.clone();
    let r = Resources::start(&server, root.clone(), Admins::default(), move |line| {
        l.lock().unwrap().push(line)
    });
    let ask = |command: &str| -> String {
        lines.lock().unwrap().clear();
        r.console(command);
        lines.lock().unwrap().join("\n")
    };
    // They start in name order: when the last has, all have.
    until("the resources start", || {
        lines
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.starts_with("shop ") && l.contains("started"))
    });

    // A native resource and a FiveM one are both reachable.
    assert!(
        ask("ask").contains("ask: 40 ann"),
        "{:?}",
        lines.lock().unwrap()
    );
    assert!(
        ask("askgarage").contains("askgarage: 5 nil"),
        "{:?}",
        lines.lock().unwrap()
    );
    // A resource whose start failed was never reachable, though it provided before it failed.
    assert!(r.console("start late").contains("late not started"));
    assert!(
        ask("asklate").contains("asklate: nil late is not running"),
        "{:?}",
        lines.lock().unwrap()
    );
    // Stopped: not reachable. Started again: reachable.
    assert!(
        ask("stop bank").contains("stopping: bank is not running"),
        "not called, not even while it stops: {:?}",
        lines.lock().unwrap()
    );
    assert!(
        ask("ask").contains("ask: nil bank is not running"),
        "{:?}",
        lines.lock().unwrap()
    );
    r.console("start bank");
    assert!(ask("ask").contains("ask: 40 ann"));
    // A restart is the new code, at once.
    std::fs::write(
        root.join("bank/s.luau"),
        "provide('balance', function(who) return 41, who end)",
    )
    .unwrap();
    assert!(r.console("restart bank").contains("restarted"));
    assert!(ask("ask").contains("ask: 41 ann"));
    // A restart that fails leaves the one that runs.
    std::fs::write(root.join("bank/s.luau"), "this is not a script").unwrap();
    assert!(r.console("restart bank").contains("not started"));
    assert!(
        ask("ask").contains("ask: 41 ann"),
        "{:?}",
        lines.lock().unwrap()
    );
    drop((r, server));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn start_order_respects_dependencies_ties_and_cycles() {
    let entries = vec![
        ("app_jobs".into(), true, vec!["z_core".into(), "oxmysql".into()]),
        ("late_off".into(), false, vec![]),
        ("mid_ui".into(), true, vec!["z_core".into(), "late_off".into()]),
        ("z_core".into(), true, vec![]),
    ];
    let (order, warnings) = start_order(&entries);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(order, ["z_core", "app_jobs", "mid_ui"]);

    let cyclic = vec![
        ("a".into(), true, vec!["b".into()]),
        ("b".into(), true, vec!["a".into()]),
        ("c".into(), true, vec![]),
    ];
    let (order, warnings) = start_order(&cyclic);
    assert_eq!(order, ["c", "a", "b"]);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("a, b"), "{warnings:?}");
}

#[test]
fn autostart_runs_dependencies_before_dependents() {
    struct OwnedTempDir(PathBuf);
    impl Drop for OwnedTempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    static NEXT_TEMP_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let unique = NEXT_TEMP_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root_path = std::env::temp_dir().join(format!(
        "sixm-deps-order-{}-{nanos}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir(&root_path).unwrap();
    let root = OwnedTempDir(root_path);
    let write = |name: &str, manifest: &str, file: &str, body: &str| {
        let dir = root.0.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("fxmanifest.lua"), manifest).unwrap();
        std::fs::write(dir.join(file), body).unwrap();
    };
    write(
        "app_jobs",
        "fx_version 'cerulean'\ngame 'gta5'\ndependencies { 'z_core', 'oxmysql' }\nserver_script 's.lua'\n",
        "s.lua",
        "local v = exports.z_core:version()\nRegisterCommand('dep_ver', function() print('DEP:' .. v) end)",
    );
    write(
        "z_core",
        "fx_version 'cerulean'\ngame 'gta5'\nserver_script 's.lua'\n",
        "s.lua",
        "exports('version', function() return 'core-9' end)",
    );

    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 4, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l = lines.clone();
    let r = Resources::start(&server, root.0.clone(), Admins::default(), move |line| l.lock().unwrap().push(line));
    until("both start", || {
        lines.lock().unwrap().iter().any(|l| l.starts_with("app_jobs ") && l.contains("started"))
    });
    lines.lock().unwrap().clear();
    r.console("dep_ver");
    let out = lines.lock().unwrap().join("\n");
    assert!(out.contains("DEP:core-9"), "{out}");

    drop((r, server));
}

#[test]
fn fivem_loads_cross_resource_scripts_and_reads_running_resource_files() {
    struct OwnedTempDir(PathBuf);
    impl Drop for OwnedTempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    static NEXT_TEMP_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let unique = NEXT_TEMP_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root_path = std::env::temp_dir().join(format!(
        "sixm-cross-files-{}-{nanos}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir(&root_path).unwrap();
    let root = OwnedTempDir(root_path);

    let lib = root.0.join("lib");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::write(
        lib.join("fxmanifest.lua"),
        "fx_version 'cerulean'\ngame 'gta5'\nshared_script 'shared.lua'\nclient_scripts { '@app/c.lua', 'client_helper.lua' }\nserver_script 's.lua'\nfile 'data.json'\n",
    )
    .unwrap();
    std::fs::write(lib.join("s.lua"), "-- lib server-only").unwrap();
    std::fs::write(lib.join("shared.lua"), "LIB_VAL = 'from-lib'").unwrap();
    std::fs::write(lib.join("client_helper.lua"), "CLIENT_HELPER = true").unwrap();
    std::fs::write(lib.join("undeclared.lua"), "SECRET_UNDECLARED = true").unwrap();
    std::fs::write(lib.join("data.json"), "{\"ok\":true}").unwrap();
    std::fs::write(lib.join(".secret"), "hidden").unwrap();

    let app = root.0.join("app");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(
        app.join("fxmanifest.lua"),
        r#"fx_version 'cerulean'
game 'gta5'
shared_script '@lib/shared.lua'
client_scripts { '@lib/client_helper.lua', '@lib/s.lua', '@lib/undeclared.lua', 'c.lua' }
server_scripts { '@lib/data.json', '@lib/undeclared.lua', '@missing/x.lua', 's.lua' }
"#,
    )
    .unwrap();
    std::fs::write(app.join("c.lua"), "print(CLIENT_HELPER)").unwrap();
    std::fs::write(
        app.join("s.lua"),
        r#"
        RegisterCommand("probe_files", function()
            local data = LoadResourceFile("lib", "data.json")
            local srv = LoadResourceFile("lib", "s.lua")
            local und = LoadResourceFile("lib", "undeclared.lua")
            local hidden = LoadResourceFile("lib", ".secret")
            local trav = LoadResourceFile("lib", "../app/s.lua")
            local saved = SaveResourceFile("lib", "out.json", "{}")
            print("PROBE:" .. tostring(LIB_VAL) .. "|" .. tostring(data) .. "|" .. tostring(srv == nil) .. "|" .. tostring(und == nil) .. "|" .. tostring(hidden == nil) .. "|" .. tostring(trav == nil) .. "|" .. tostring(saved))
        end)
        RegisterCommand("probe_stopped", function()
            print("AFTER_STOP:" .. tostring(LoadResourceFile("lib", "data.json") == nil))
        end)
        "#,
    )
    .unwrap();

    // Verify client bundle includes only publicly client-readable @lib scripts, never server-only or undeclared files.
    let (m, fx) = fivem::load(&app, "fxmanifest.lua").unwrap();
    assert_eq!(m.client_scripts, ["@lib/shared.lua", "@lib/client_helper.lua", "c.lua"]);
    assert_eq!(m.server_scripts, ["@lib/shared.lua", "s.lua"]);
    assert!(fx.notes.iter().any(|n| n.contains("@lib/s.lua")));
    assert!(fx.notes.iter().any(|n| n.contains("@lib/undeclared.lua")));
    assert!(fx.notes.iter().any(|n| n.contains("@lib/data.json")));
    assert!(fx.notes.iter().any(|n| n.contains("@missing/x.lua")));
    let b = client_bundle("app", &app, &m, Some(&fx), &Default::default()).unwrap();
    assert_eq!(b.files.get("@lib/shared.lua").map(String::as_str), Some("LIB_VAL = 'from-lib'"));
    assert_eq!(b.files.get("@lib/client_helper.lua").map(String::as_str), Some("CLIENT_HELPER = true"));
    assert!(!b.files.contains_key("@lib/s.lua"));
    assert!(!b.files.contains_key("@lib/undeclared.lua"));

    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 4, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l = lines.clone();
    let r = Resources::start(&server, root.0.clone(), Admins::default(), move |line| l.lock().unwrap().push(line));
    until("lib starts before app", || {
        lines.lock().unwrap().iter().any(|l| l.starts_with("lib ") && l.contains("started"))
    });

    lines.lock().unwrap().clear();
    r.console("probe_files");
    let out = lines.lock().unwrap().join("\n");
    assert!(out.contains("PROBE:from-lib|{\"ok\":true}|true|true|true|true|false"), "{out}");

    assert!(r.console("stop lib").contains("stopped"));
    lines.lock().unwrap().clear();
    r.console("probe_stopped");
    let stopped_out = lines.lock().unwrap().join("\n");
    assert!(stopped_out.contains("AFTER_STOP:true"), "{stopped_out}");

    drop((r, server));
}

/// What `c` is sent until `done` says it has all it needs (or 10 s), in order: script events as
/// (name, first argument), notices as ("notice", text). A batch is kept whole.
fn collect(c: &Client, done: impl Fn(&[(String, serde_json::Value)]) -> bool) -> Vec<(String, serde_json::Value)> {
    let end = Instant::now() + Duration::from_secs(10);
    let mut out = Vec::new();
    while Instant::now() < end {
        for e in c.events() {
            match e {
                Event::Script { name, args } => out.push((name, args.first().cloned().unwrap_or_default())),
                Event::Notice(text) => out.push(("notice".into(), json!(text))),
                _ => {}
            }
        }
        if done(&out) {
            return out;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("not all of it came: {out:?}");
}

#[test]
fn a_resource_can_refuse_a_players_command_and_say_why() {
    let root = std::env::temp_dir().join(format!("sixm-veto-{}", std::process::id()));
    for (name, script) in [
        ("gate", r#"
            for _, name in {"hello", "bare", "long", "boom", "spin", "late", "both", "plain"} do
                register_command(name, function(src, args) net.emit(-1, "gate:ran", {name = name, src = src, args = args}) end)
            end
            net.on("gate:say", function(src) net.emit(-1, "gate:ran", {name = "said", src = src}) end)
            register_command("staff", function(src) net.emit(-1, "gate:ran", {name = "staff", src = src}) end, {restricted = true})
            on("command", function(src, name, args)
                net.emit(-1, "gate:asked", {src = src, name = name, args = args})
                if name == "hello" and args[1] == "no" then return false, "not \nnow" end
                if name == "late" then return false, "first reason" end
                if name == "bare" then return false end
                if name == "long" then return false, string.rep("x", 500) end
                if name == "boom" then error("handler broke") end
                if name == "spin" then while true do end end
                if name == "staff" then return false, "never read" end
            end)
            on("command", function(_, name)
                if name == "late" then return false, "second reason" end
            end)
        "#),
        ("also", r#"
            on("command", function(src, name) if name == "both" then return false, "also no" end end)
            on("command", function(src, name) if name == "late" then return false, "second handler" end end)
        "#),
    ] {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("resource.toml"), "server_scripts = [\"server.luau\"]\n").unwrap();
        std::fs::write(dir.join("server.luau"), script).unwrap();
    }
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l = log.clone();
    let resources = Resources::start(&server, root.clone(), Admins::default(), move |line| { eprintln!("{line}"); l.lock().unwrap().push(line) });
    let a = Client::connect(&server.addr.to_string(), "alice", Identity::generate().unwrap()).unwrap();
    until("alice is in", || a.view().id.is_some());
    let ia = a.view().id.unwrap();
    // Events reach a player once the server has their first state: ask until one does, then take the rest.
    a.send_state(PlayerState { seq: 1, pos: [0.0, 0.0, 0.0], ..PlayerState::default() });
    let mut heard = false;
    until("a first answer", || {
        a.command("plain warm");
        std::thread::sleep(Duration::from_millis(20));
        heard |= a.events().iter().any(|e| matches!(e, Event::Script { name, .. } if name == "gate:ran"));
        heard
    });
    // What the asking left behind comes before this one's answer: drop it all.
    a.command("plain drained");
    until("the last of it", || {
        a.events().iter().any(|e| matches!(e, Event::Script { name, args } if name == "gate:ran" && args[0]["args"] == json!(["drained"])))
    });
    // Sends `line`, then a command nothing refuses, and gives what came up to that one's answer.
    let run = |line: &str| {
        a.command(line);
        a.command("plain end");
        collect(&a, |seen| seen.iter().any(|(n, v)| n == "gate:ran" && v["args"] == json!(["end"])))
    };
    let names = |seen: &[(String, serde_json::Value)], what: &str| -> Vec<serde_json::Value> {
        seen.iter().filter(|(n, _)| n == what).map(|(_, v)| v.clone()).collect()
    };

    // Allowed: asked with who, the lower-case name and the words, then run.
    let seen = run("/HELLO Yes there");
    assert_eq!(names(&seen, "gate:asked")[0], json!({"src": ia, "name": "hello", "args": ["Yes", "there"]}));
    assert_eq!(names(&seen, "gate:ran")[0], json!({"name": "hello", "src": ia, "args": ["Yes", "there"]}));
    assert!(names(&seen, "notice").is_empty());

    // Refused with a reason: they see the reason, and the command did not run.
    let seen = run("hello no");
    assert_eq!(names(&seen, "notice"), vec![json!("not now")]);
    assert_eq!(names(&seen, "gate:ran").len(), 1, "only the command after it ran: {seen:?}");

    // Refused without one: the plain text. A reason too long is cut.
    let seen = run("bare");
    assert_eq!(names(&seen, "notice"), vec![json!("/bare is not allowed right now")]);
    assert_eq!(names(&seen, "gate:ran").len(), 1);
    let seen = run("long");
    assert_eq!(names(&seen, "notice"), vec![json!("x".repeat(200))]);
    assert_eq!(names(&seen, "gate:ran").len(), 1);

    // A handler that errors lets the command run, and the error is logged.
    let seen = run("boom");
    assert!(names(&seen, "notice").is_empty());
    assert_eq!(names(&seen, "gate:ran").len(), 2, "boom ran: {seen:?}");
    assert!(log.lock().unwrap().iter().any(|l| l.contains("[gate]") && l.contains("handler broke")), "{:?}", log.lock().unwrap());

    // A handler that never ends is stopped at the scripts' time limit, and the command runs.
    let seen = run("spin");
    assert!(names(&seen, "notice").is_empty());
    assert_eq!(names(&seen, "gate:ran").len(), 2, "spin ran: {seen:?}");
    assert!(log.lock().unwrap().iter().any(|l| l.contains("[gate]") && l.contains("took longer")), "{:?}", log.lock().unwrap());

    // A different resource cannot veto the owner's command.
    let seen = run("both");
    assert!(names(&seen, "notice").is_empty());
    assert_eq!(names(&seen, "gate:ran").len(), 2);
    // The first handler in the command's own resource wins.
    let seen = run("late");
    assert_eq!(names(&seen, "notice"), [json!("first reason")]);
    assert_eq!(names(&seen, "gate:ran").len(), 1);
    assert!(log.lock().unwrap().iter().any(|l| l.contains("[gate] refused command /hello")));

    // Not asked at all: a command nobody has, and a restricted one a player may not run.
    let seen = run("nothing");
    assert_eq!(names(&seen, "notice").len(), 1);
    assert!(names(&seen, "notice")[0].as_str().unwrap().contains("unknown command /nothing"));
    assert_eq!(names(&seen, "gate:asked").len(), 1, "only the command after it: {seen:?}");
    let seen = run("staff");
    assert!(names(&seen, "notice")[0].as_str().unwrap().contains("only an admin may"), "{seen:?}");
    assert_eq!(names(&seen, "gate:asked").len(), 1, "{seen:?}");

    // A net event from the player (chat text is one) is not a command: nothing is asked.
    a.emit("gate:say", vec![]);
    let seen = run("plain after");
    assert_eq!(names(&seen, "gate:ran").iter().filter(|v| v["name"] == "said").count(), 1, "{seen:?}");
    let asked: Vec<_> = names(&seen, "gate:asked").iter().map(|v| v["name"].clone()).collect();
    assert_eq!(asked, vec![json!("plain"), json!("plain")], "only the two commands were asked: {seen:?}");

    // The console is never asked, so a handler cannot lock the server's owner out, whatever it says.
    assert_eq!(resources.console("both"), "");
    assert_eq!(resources.console("staff"), "");
    let seen = run("plain again");
    assert_eq!(names(&seen, "gate:ran").iter().filter(|v| v["src"] == 0).count(), 2, "both ran as the console: {seen:?}");
    let asked = names(&seen, "gate:asked");
    assert!(asked.len() == 2 && asked.iter().all(|v| v["src"] == ia), "only the two player commands were asked: {seen:?}");

    drop((a, server));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn refusal_audit_is_bounded_and_strips_control_characters() {
    let now = Instant::now();
    let mut log = super::RefusalLog::default();
    for _ in 0..8 {
        assert_eq!(log.note(now), (true, 0));
    }
    for _ in 0..5 {
        assert_eq!(log.note(now), (false, 0));
    }
    assert_eq!(log.note(now + Duration::from_secs(1)), (true, 5));
    assert_eq!(super::refusal_text(" hi\nthere\x07 ", 20), "hithere");
}

/// A lobby resource starts every new player in a zone of their own, so
/// nobody in zone 0 sees them, and moves them to zone 0 when it chooses. The
/// setting is the resource's: a restart keeps it, a stop gives it up.
#[test]
fn a_resource_chooses_where_new_players_start() {
    let root = std::env::temp_dir().join(format!("sixm-lobby-{}", std::process::id()));
    let dir = root.join("lobby");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resource.toml"),
        "server_scripts = [\"server.luau\"]\n",
    )
    .unwrap();
    let script = "assert(set_join_zone(500, true) == true)\n\
        assert(set_join_zone(4294967295, true) == false)\n\
        on(\"player_joined\", function(p)\n\
        net.emit(p.id, \"lobby:in\", {zone = p.zone})\n\
        if p.name == \"chosen\" then set_zone(p.id, 0) end\nend)\n";
    std::fs::write(dir.join("server.luau"), script).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions {
        bind: "127.0.0.1:0".parse().unwrap(),
        max_players: 8,
        ..Default::default()
    };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let resources = Resources::start(&server, root.clone(), Admins::default(), |l| {
        eprintln!("{l}")
    });
    let addr = server.addr.to_string();
    let join = |name: &str| {
        let c = Client::connect(&addr, name, Identity::generate().unwrap()).unwrap();
        until("joined", || c.view().id.is_some());
        (c.view().id.unwrap(), c)
    };
    // In zone 0 before the lobby asked (the resource starts with the server,
    // so stop it, as a server without one would be).
    assert!(resources.console("stop lobby").contains("stopped"));
    let (i0, a) = join("early");
    assert_eq!(server.zone(i0), Some(0));
    assert!(resources.console("start lobby").contains("started"));

    let (ib, b) = join("visitor");
    assert_eq!(server.zone(ib), Some(500 + ib));
    assert!(
        b.view().players.is_empty(),
        "the visitor's Welcome holds nobody from zone 0"
    );
    until("told its zone", || {
        b.events().iter().any(|e| {
            matches!(e,
        Event::Script { name, args } if name == "lobby:in" && args[0]["zone"] == json!(500 + ib))
        })
    });
    // Their join was not announced in zone 0.
    assert!(!a.view().players.contains_key(&ib));
    // A script moves a player on from player_joined, as it can today.
    let (ic, c) = join("chosen");
    until("moved to zone 0", || server.zone(ic) == Some(0));
    until("seen in zone 0", || a.view().players.contains_key(&ic));
    until("sees zone 0", || c.view().players.contains_key(&i0));
    // A restart holds it; a stop gives it up.
    assert!(resources.console("restart lobby").contains("restarted"));
    let (id, _d) = join("again");
    assert_eq!(server.zone(id), Some(500 + id));
    assert!(resources.console("stop lobby").contains("stopped"));
    let (ie, _e) = join("last");
    assert_eq!(server.zone(ie), Some(0));
    drop((a, b, c, server));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn preflight_reads_server_scripts_as_text_even_if_bundled_as_ui_assets() {
    let root = std::env::temp_dir().join(format!("sixm-preflight-{}", Identity::generate().unwrap().public_hex()));
    let resource = root.join("fixture");
    std::fs::create_dir_all(&resource).unwrap();
    let assets: [(&str, &[u8]); 3] = [
        ("resource.toml", br#"
            server_scripts = ["part.png"]
            ui_page = "index.html"
            files = ["part.png"]
        "#),
        ("index.html", b"<!doctype html><title>fixture</title>"),
        ("part.png", b"\xff"),
    ];
    for (path, bytes) in assets {
        std::fs::write(resource.join(path), bytes).unwrap();
    }
    let errors = check_declarations(&root, false);
    for (path, _) in assets {
        std::fs::remove_file(resource.join(path)).unwrap();
    }
    std::fs::remove_dir(resource).unwrap();
    std::fs::remove_dir(root).unwrap();
    assert_eq!(errors, ["fixture: part.png: server source is not UTF-8"]);
}

mod online;
mod roster;

/// The shipped `save` resource keeps a player's record in the database: the
/// restored clothes survive a death until the game confirms re-dressing.
#[test]
fn the_save_resource_keeps_a_players_record() {
    let base = std::env::temp_dir().join(format!("sixm-record-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("resources");
    std::fs::create_dir_all(root.join("save")).unwrap();
    for e in std::fs::read_dir(shipped().join("save")).unwrap().flatten() {
        std::fs::copy(e.path(), root.join("save").join(e.file_name())).unwrap();
    }
    let key = base.join("player.key");
    let owner = Identity::load_or_create(&key).unwrap().public_hex();
    let old = json!({"x": 17, "y": 22, "z": 6, "ped": "abc"});
    let store = root.join("save/store.json");
    std::fs::write(&store, json!({(owner.clone()): old}).to_string()).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l = lines.clone();
    let r = Resources::start(&server, root.clone(), Admins::default(), move |line| l.lock().unwrap().push(line));
    let join = || {
        let c = Client::connect(&server.addr.to_string(), "racer", Identity::load_or_create(&key).unwrap()).unwrap();
        until("joined", || c.view().id.is_some());
        c
    };
    // The next script event called `name` that `c` hears; what else it hears
    // waits in `heard`.
    let next = |c: &Client, heard: &mut Vec<Event>, name: &str| {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            heard.extend(c.events());
            let at = heard.iter().position(|e| matches!(e, Event::Script { name: n, .. } if n == name));
            if let Some(Event::Script { args, .. }) = at.map(|i| heard.remove(i)) {
                return args[0].clone();
            }
            assert!(Instant::now() < end, "never: {name}\n{}", lines.lock().unwrap().join("\n"));
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let outfit = json!({"items": ["1a2b3c4d", "5e6f7a8b"], "variants": [["1a2b3c4d", "2"]]});

    let (mut ha, mut hb) = (Vec::new(), Vec::new());
    let a = join();
    a.emit("save:hello", vec![]);
    let first = next(&a, &mut ha, "save:restore");
    assert_eq!(first["x"].as_f64(), Some(17.0));
    assert_eq!(first["ped"], "abc");
    a.emit("save:look", vec![json!({"ped": false, "preset": false, "outfit": outfit})]);
    // A death holds the clothes until the game says they are on again.
    a.died(None, 0);
    a.emit("save:look", vec![json!({"ped": false, "preset": false, "outfit": {"items": ["99"], "variants": []}})]);
    a.respawned();
    assert_eq!(next(&a, &mut ha, "save:dress"), outfit);
    a.close();
    until("left", || server.players().is_empty());

    let b = join();
    b.emit("save:hello", vec![]);
    let back = next(&b, &mut hb, "save:restore");
    assert_eq!(back["outfit"], outfit, "{back}");
    assert_eq!(back["x"].as_f64(), Some(17.0));
    assert!(base.join("data/db/save.db").is_file());
    b.emit("save:look", vec![json!({"ped": "bb", "preset": "ff"})]);
    b.close();
    until("left again", || server.players().is_empty());
    let c = join();
    c.emit("save:hello", vec![]);
    let ped = next(&c, &mut Vec::new(), "save:restore");
    assert_eq!(ped["ped"], "bb");
    assert_eq!(ped["preset"], "ff");
    assert!(ped.get("outfit").is_none());
    c.close();
    drop((r, server));
    // store.set writes on the store's own thread: wait for it before reading.
    assert!(crate::store::flush(Duration::from_secs(10)));
    let remaining: serde_json::Value = serde_json::from_slice(&std::fs::read(store).unwrap()).unwrap();
    assert!(remaining.get(owner.as_str()).is_none());
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn retired_resources_remain_host_owned_and_keep_their_startup_policy() {
    use crate::bundled::{HISTORY, When, update};
    let base = std::env::temp_dir().join(format!("sixm-retired-{}", std::process::id()));
    let root = base.join("resources");
    let manifest = "version = '1'
server_scripts = ['server.luau']
";
    let previous = [
        ("jobs/resource.toml", manifest),
        ("garage/resource.toml", manifest),
        ("progress/resource.toml", "autostart = false
"),
        ("jobs/server.luau", "print('legacy')"),
        ("garage/server.luau", "print('original')"),
    ];
    update(&root, 193, &previous, "", true, When::Init).unwrap();
    std::fs::write(root.join("garage/server.luau"), "print('host')").unwrap();
    std::fs::write(root.join("jobs/store.json"), "{}").unwrap();
    for name in ["jobs/", "garage/", "progress/"] {
        assert!(!crate::config::bundled_files().iter().any(|(p, _)| p.starts_with(name)));
        assert!(!HISTORY.lines().any(|l| l.starts_with(name)));
    }
    update(&root, 194, &[("generic/resource.toml", "version = '1'")], HISTORY, true, When::Start).unwrap();
    for (file, original) in previous {
        let expected = if file == "garage/server.luau" { "print('host')" } else { original };
        assert_eq!(std::fs::read_to_string(root.join(file)).unwrap(), expected);
    }
    assert_eq!(std::fs::read_to_string(root.join("jobs/store.json")).unwrap(), "{}");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let host = Resources::start(&server, root, Admins::default(), |_| {});
    let list = host.console("resources");
    for expected in ["jobs 1: running", "garage 1: running", "progress: stopped (autostart off)"] {
        assert!(list.contains(expected), "{list}");
    }
    drop((host, server));
    let _ = std::fs::remove_dir_all(base);
}

/// The stock traffic-cleanup resource with the server stood in for: a jam
/// far from everyone is cleared by the games running it, a jam beside a
/// player is not, and an abandoned car goes only once it has stood for long.
#[test]
fn traffic_cleanup_clears_far_jams_and_old_abandoned_cars_only() {
    let (_, source) = crate::config::bundled_files()
        .iter()
        .find(|(p, _)| *p == "traffic-cleanup/server.luau")
        .expect("the traffic-cleanup resource");
    let vm = sixm_script::Vm::new("traffic-cleanup", sixm_script::Limits::SERVER, |_| {}).unwrap();
    // The server, faked: the clock, the players and objects, and what was done.
    vm.load("fake.luau", r#"
        clock = 0
        now = function() return clock end
        set_interval = function(_, f) pass = f return 1 end
        saved = {}
        store = { get = function(k) return saved[k] end, set = function(k, v) saved[k] = v end }
        is_admin = function() return true end
        notice = function() end
        print = function() end
        people = { { id = 1, zone = 0, pos = { x = 0, y = 0, z = 0 } } }
        players = function() return people end
        things = {}
        objects = function() return things end
        asked, removed = {}, {}
        net = { emit = function(to, name, ids) table.insert(asked, { to = to, name = name, ids = ids }) end }
        remove_object = function(id) table.insert(removed, id) return true end
        traffic = 0.6
        world = { get = function() return { traffic = traffic } end,
                  set_traffic = function(v) traffic = v return true end }
        local function driver(id, owner, x)
            return { id = id, owner = owner, zone = 0, kind = "ped", model = "1", pos = { x = x, y = 0, z = 0 },
                     ambient = true, parked = false, driving = true, riders = 0, quiet = 0.1 }
        end
        -- A jam of five 500 m off, and one of five 50 m from the player.
        for i = 1, 5 do table.insert(things, driver(100 + i, 2, 500 + i * 6)) end
        for i = 1, 5 do table.insert(things, driver(200 + i, 3, 50 + i * 6)) end
        -- A player's car left 600 m off.
        table.insert(things, { id = 300, owner = 4, zone = 0, kind = "vehicle", model = "2", pos = { x = 600, y = 0, z = 0 },
                               ambient = false, parked = false, driving = false, riders = 0, quiet = 0.1 })
        -- A car someone sat in until 500 s: its empty clock starts then.
        table.insert(things, { id = 301, owner = 4, zone = 0, kind = "vehicle", model = "2", pos = { x = 700, y = 0, z = 0 },
                               ambient = false, parked = false, driving = false, riders = 1, quiet = 0.1 })
    "#).unwrap();
    vm.load("server.luau", source).unwrap();
    let run = |at: u32| -> serde_json::Value {
        vm.eval(&format!("clock = {at}; pass(); return {{ asked = asked, removed = removed, traffic = traffic }}")).unwrap()
    };
    let did = run(0);
    assert!(did["asked"].as_array().is_none_or(|a| a.is_empty()), "off by default: {did}");
    assert!(vm.command("trafficclean", 0, &["on".into()], "trafficclean on").unwrap().is_ok());
    run(0);
    // Standing 40 s: not yet a jam's 45.
    let did = run(40);
    assert!(did["asked"].as_array().is_none_or(|a| a.is_empty()), "too soon: {did}");
    let did = run(50);
    let asked = did["asked"].as_array().unwrap();
    assert_eq!(asked.len(), 1, "only the far jam's game is asked: {did}");
    assert_eq!(asked[0]["to"], 2);
    assert_eq!(asked[0]["name"], "sixm:traffic_clear");
    assert_eq!(asked[0]["ids"].as_array().unwrap().len(), 5);
    // Not asked again straight away; the abandoned car only after ten minutes.
    let did = run(55);
    assert_eq!(did["asked"].as_array().unwrap().len(), 1);
    assert!(did["removed"].as_array().is_none_or(|a| a.is_empty()));
    vm.eval("things[#things].riders = 0").unwrap();
    run(500);
    let did = run(601);
    assert_eq!(did["removed"], serde_json::json!([300]), "301 has been empty only 101 s: {did}");
    // A busy line of 1-3 is refused: traffic could never go back.
    assert!(vm.command("trafficclean", 0, &["set".into(), "busy_players".into(), "2".into()], "trafficclean set busy_players 2").unwrap().is_ok());
    assert_eq!(vm.eval("return saved.settings.busy_players").unwrap(), serde_json::json!(24));
    // Busy: traffic lowered while 24 are in, back when they go.
    vm.eval("for i = 2, 24 do table.insert(people, { id = i, zone = 1, pos = { x = 0, y = 0, z = 0 } }) end").unwrap();
    let did = run(610);
    assert!((did["traffic"].as_f64().unwrap() - 0.36).abs() < 1e-6, "{did}");
    vm.eval("for i = 1, 10 do table.remove(people) end").unwrap();
    let did = run(615);
    assert!((did["traffic"].as_f64().unwrap() - 0.6).abs() < 1e-6, "{did}");
    // Kept between restarts.
    assert_eq!(vm.eval("return saved.settings.enabled").unwrap(), serde_json::json!(true));
}

/// The shipped radio resource is off until started; started, its station is
/// on the air and players' games are told its name; stopped, it goes off the
/// air. A script's bad station is refused with why. Nobody is near a tuned
/// car here, so nothing is fetched.
#[test]
fn the_radio_resource_puts_its_station_on_and_off_the_air() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let base = std::env::temp_dir().join(format!("sixm-radio-{}-{}", std::process::id(), server.addr.port()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    for (path, text) in crate::config::bundled_files().iter().filter(|(p, _)| p.starts_with("radio/")) {
        let to = base.join(path);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    }
    let bad = base.join("badradio");
    std::fs::create_dir(&bad).unwrap();
    std::fs::write(bad.join("resource.toml"), "autostart = false\nserver_scripts = [\"server.luau\"]").unwrap();
    std::fs::write(bad.join("server.luau"), r#"
        local ok, why = station.set("Home", "http://2130706433/", 0.5)
        print("bad: " .. tostring(ok) .. " " .. tostring(why))
        ok, why = station.set("Home", "ftp://example.org/", 0.5)
        print("bad: " .. tostring(ok) .. " " .. tostring(why))
        ok, why = station.set("Home", "http://example.org/", 3)
        print("bad: " .. tostring(ok) .. " " .. tostring(why))
    "#).unwrap();
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l = log.clone();
    let host = Resources::start(&server, base.clone(), Admins::default(), move |line| l.lock().unwrap().push(line));
    assert!(host.console("resources").contains("radio: stopped (autostart off)"), "{}", host.console("resources"));
    let c = Client::connect(&server.addr.to_string(), "alice", Identity::generate().unwrap()).unwrap();
    let told = |want: serde_json::Value| {
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until {
            if wait(&c, 50).iter().any(|e| matches!(e, Event::Script { name, args } if name == "sixm:station" && args.first() == Some(&want))) {
                return true;
            }
        }
        false
    };
    // A script's bad stations: refused, and why.
    host.console("start badradio");
    let lines = log.lock().unwrap().join("\n");
    assert_eq!(lines.matches("bad: false").count(), 3, "{lines}");
    assert!(lines.contains("four numbers") && lines.contains("http://") && lines.contains("0 to 1"), "{lines}");
    // The shipped one, started: on the air with its placeholder.
    host.console("start radio");
    assert!(told(json!("FasterMP Radio")));
    let status = host.console("station");
    assert!(log.lock().unwrap().iter().any(|l| l.contains("FasterMP Radio: idle, 0 listening")), "{status} {:?}", log.lock().unwrap());
    // Stopped: off the air, and the games are told.
    host.console("stop radio");
    assert!(told(serde_json::Value::Null));
    drop((c, host, server));
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn anticheat_resource_api_exempts_and_notes_heal() {
    let base = std::env::temp_dir().join(format!("sixm-ac-api-{}", std::process::id()));
    let root = base.join("resources");
    let res = root.join("guard");
    std::fs::create_dir_all(&res).unwrap();
    std::fs::write(res.join("resource.toml"), "version = '1'\nserver_scripts = ['server.luau']\n").unwrap();
    std::fs::write(
        res.join("server.luau"),
        "assert(anticheat.exempt(9999, true) == false)\n\
         assert(anticheat.note_heal(9999) == false)\n\
         on('player_joined', function(p)\n\
             assert(anticheat.exempt(p.id, true) == true)\n\
             assert(anticheat.note_heal(p.id) == true)\n\
             net.emit(p.id, 'guard:ok', true)\n\
         end)\n",
    )
    .unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), anticheat: larp_net::server::AnticheatMode::Kick, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let host = Resources::start(&server, root, Admins::default(), |_| {});
    let addr = server.addr.to_string();
    let c = Client::connect(&addr, "protected", Identity::generate().unwrap()).unwrap();
    until("guard:ok", || {
        c.events().into_iter().any(|e| matches!(e, Event::Script { name, .. } if name == "guard:ok"))
    });
    // Stopping the resource releases its exemptions cleanly.
    assert!(host.console("stop guard").contains("stopped"));
    c.close();
    drop((host, server));
    let _ = std::fs::remove_dir_all(base);
}

/// The player data in `events`: (owner, key, value) of each `set`, and the
/// owners of each `gone`.
fn player_data_in(events: &[Event]) -> (Vec<(u64, String, Json)>, Vec<u64>) {
    let (mut sets, mut gone) = (Vec::new(), Vec::new());
    for e in events {
        if let Event::Script { name, args } = e
            && name == player_data::EVENT
        {
            match args.first().and_then(Json::as_str) {
                Some("set") => sets.push((args[1].as_u64().unwrap(), args[2].as_str().unwrap().to_owned(), args[3].clone())),
                Some("gone") => gone.push(args[1].as_u64().unwrap()),
                other => panic!("unknown player data message {other:?}"),
            }
        }
    }
    (sets, gone)
}

/// Player 0's data is the server's own: every game gets it, a game that
/// joins later too, and it can't be made private.
#[test]
fn the_servers_own_data_reaches_every_game() {
    /// A folder this test made, new, and so may remove.
    struct Own(std::path::PathBuf);
    impl Drop for Own {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let own = {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let path = std::env::temp_dir().join(format!("sixm-gdata-{}-{nanos}", std::process::id()));
        // `create_dir` fails on a folder that is there: that one isn't ours.
        std::fs::create_dir(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        Own(path)
    };
    let root = own.0.clone();
    let dir = root.join("world");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("resource.toml"), "server_scripts = [\"server.luau\"]\n").unwrap();
    std::fs::write(dir.join("server.luau"), r#"
        print("set", player_data.set(0, "weather", "rain"))
        print("private", pcall(player_data.private, 0, "weather"))
    "#).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l = lines.clone();
    let _r = Resources::start(&server, root.clone(), Admins::default(), move |line| l.lock().unwrap().push(line));
    let addr = server.addr.to_string();
    let a = Client::connect(&addr, "alice", Identity::generate().unwrap()).unwrap();
    assert_eq!(player_data_in(&wait(&a, 400)).0, [(0, "weather".into(), json!("rain"))]);
    let b = Client::connect(&addr, "bob", Identity::generate().unwrap()).unwrap();
    assert_eq!(player_data_in(&wait(&b, 400)).0, [(0, "weather".into(), json!("rain"))], "a later game gets it too");
    let said = lines.lock().unwrap().join("\n");
    assert!(said.contains("set true") && said.contains("private false"), "{said}");
    drop((a, b, own));
}

/// A line said in the chat reaches FiveM's server scripts as `chatMessage`
/// (source, author, text), cleaned as the chat shows it; /me does not.
#[test]
fn fivem_server_scripts_hear_the_chat() {
    /// A folder this test made, new, and so may remove.
    struct Own(std::path::PathBuf);
    impl Drop for Own {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let own = {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let path = std::env::temp_dir().join(format!("sixm-fxchat-{}-{nanos}", std::process::id()));
        // `create_dir` fails on a folder that is there: that one isn't ours.
        std::fs::create_dir(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        Own(path)
    };
    let chat = own.0.join("chat");
    std::fs::create_dir(&chat).unwrap();
    for f in ["resource.toml", "server.luau", "client.luau"] {
        std::fs::copy(shipped().join("chat").join(f), chat.join(f)).unwrap();
    }
    let toml = std::fs::read_to_string(chat.join("resource.toml")).unwrap();
    let toml: String = toml.lines().filter(|l| !l.starts_with("ui_page") && !l.starts_with("files")).collect::<Vec<_>>().join("\n");
    std::fs::write(chat.join("resource.toml"), toml).unwrap();
    let fx = own.0.join("fxchat");
    std::fs::create_dir(&fx).unwrap();
    std::fs::write(fx.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta5'\nserver_script 'server.lua'").unwrap();
    std::fs::write(fx.join("server.lua"), r#"
        AddEventHandler('chatMessage', function(src, author, text)
            print(('heard %s %s [%s] %s'):format(tostring(src == source), author, text, type(src)))
        end)
    "#).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l = lines.clone();
    let _r = Resources::start(&server, own.0.clone(), Admins::default(), move |line| l.lock().unwrap().push(line));
    let a = Client::connect(&server.addr.to_string(), "alice", Identity::generate().unwrap()).unwrap();
    wait(&a, 400);
    a.emit("chat:message", vec![json!("  hello\u{7} all  ")]);
    a.command("me waves");
    let until = Instant::now() + Duration::from_secs(5);
    let said = loop {
        let all = lines.lock().unwrap().join("\n");
        if all.contains("heard") || Instant::now() > until {
            break all;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    std::thread::sleep(Duration::from_millis(300));
    let said = said + &lines.lock().unwrap().join("\n");
    assert!(said.contains("heard true alice [hello all] number"), "{said}");
    assert!(!said.contains("waves]"), "/me is not chatMessage: {said}");
    drop((a, own));
}

/// A shared car that comes and goes is `object_created` and
/// `object_removed` for sixm's scripts, and entityCreated / entityRemoved
/// for FiveM's, once a handler listens.
#[test]
fn a_car_coming_and_going_is_heard() {
    /// A folder this test made, new, and so may remove.
    struct Own(std::path::PathBuf);
    impl Drop for Own {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let own = {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let path = std::env::temp_dir().join(format!("sixm-spawns-{}-{nanos}", std::process::id()));
        // `create_dir` fails on a folder that is there: that one isn't ours.
        std::fs::create_dir(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        Own(path)
    };
    let root = own.0.clone();
    for d in ["objs", "fxobjs"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    std::fs::write(root.join("objs/resource.toml"), "server_scripts = [\"server.luau\"]\n").unwrap();
    std::fs::write(root.join("objs/server.luau"), r#"
        on("object_created", function(o) print(`created {o.id} {o.kind} {o.model} {o.owner}`) end)
        on("object_removed", function(id, kind) print(`removed {id} {kind}`) end)
    "#).unwrap();
    std::fs::write(root.join("fxobjs/fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta5'\nserver_script 'server.lua'").unwrap();
    std::fs::write(root.join("fxobjs/server.lua"), r#"
        AddEventHandler('entityCreated', function(e)
            print('fx created ' .. NetworkGetNetworkIdFromEntity(e) .. ' ' .. GetEntityType(e))
        end)
        AddEventHandler('entityRemoved', function(e) print('fx removed ' .. (e - 0x40000000)) end)
    "#).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l = lines.clone();
    let _r = Resources::start(&server, root.clone(), Admins::default(), move |line| l.lock().unwrap().push(line));
    let addr = server.addr.to_string();
    let a = Client::connect(&addr, "alice", Identity::generate().unwrap()).unwrap();
    wait(&a, 400);
    a.send_state(PlayerState { seq: 1, pos: [1., 0., 0.], ..Default::default() });
    // The first look only learns what is there.
    std::thread::sleep(Duration::from_millis(500));
    a.spawn_object(larp_net::ObjectKind::Vehicle, 0x3d45, [1., 0., 0.], 0.);
    let until = Instant::now() + Duration::from_secs(5);
    let car = loop {
        if let Some(id) = a.view().objects.keys().next().copied() {
            break id;
        }
        assert!(Instant::now() < until, "no car");
        std::thread::sleep(Duration::from_millis(20));
    };
    let said = |what: &str| {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let all = lines.lock().unwrap().join("\n");
            if all.contains(what) || Instant::now() > until {
                return all;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let all = said(&format!("fx created {car} 2"));
    assert!(all.contains(&format!("created {car} vehicle 0000000000003d45")), "{all}");
    assert!(all.contains(&format!("fx created {car} 2")), "{all}");
    assert!(server.handle().remove_object(car));
    let all = said(&format!("fx removed {car}"));
    assert!(all.contains(&format!("removed {car} vehicle")), "{all}");
    assert!(all.contains(&format!("fx removed {car}")), "{all}");
    assert_eq!(all.matches("fx created").count(), 1, "{all}");
}

/// A player getting into a shared car, taking the wheel and getting out is
/// `player_car` for sixm's scripts and baseevents' car events for FiveM's.
#[test]
fn getting_in_and_out_of_a_car_is_heard() {
    /// A folder this test made, new, and so may remove.
    struct Own(std::path::PathBuf);
    impl Drop for Own {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let own = {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let path = std::env::temp_dir().join(format!("sixm-seats-{}-{nanos}", std::process::id()));
        // `create_dir` fails on a folder that is there: that one isn't ours.
        std::fs::create_dir(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        Own(path)
    };
    let root = own.0.clone();
    for d in ["cars", "fxcars"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    std::fs::write(root.join("cars/resource.toml"), "server_scripts = [\"server.luau\"]\n").unwrap();
    std::fs::write(root.join("cars/server.luau"), r#"
        on("player_car", function(p, now, before)
            local function s(x) return if x then `{x.object}/{tostring(x.driver)}` else "none" end
            print(`car {p.name} {s(now)} was {s(before)} {tostring(p.car and p.car.object)}`)
        end)
    "#).unwrap();
    std::fs::write(root.join("fxcars/fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta5'\nserver_script 'server.lua'").unwrap();
    std::fs::write(root.join("fxcars/server.lua"), r#"
        AddEventHandler('baseevents:enteredVehicle', function(veh, seat, name, net)
            print('entered ' .. GetPlayerName(source) .. ' ' .. net .. ' ' .. seat .. ' ' .. tostring(veh == 0x40000000 + net))
        end)
        AddEventHandler('baseevents:leftVehicle', function(veh, seat, _, net)
            print('left ' .. GetPlayerName(source) .. ' ' .. (veh - 0x40000000) .. ' ' .. seat)
        end)
    "#).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l = lines.clone();
    let _r = Resources::start(&server, root.clone(), Admins::default(), move |line| l.lock().unwrap().push(line));
    let addr = server.addr.to_string();
    let a = Client::connect(&addr, "alice", Identity::generate().unwrap()).unwrap();
    wait(&a, 400);
    a.send_state(PlayerState { seq: 1, pos: [1., 0., 0.], ..Default::default() });
    a.spawn_object(larp_net::ObjectKind::Vehicle, 0x3d45, [1., 0., 0.], 0.);
    let until = Instant::now() + Duration::from_secs(5);
    let car = loop {
        if let Some(id) = a.view().objects.keys().next().copied() {
            break id;
        }
        assert!(Instant::now() < until, "no car");
        std::thread::sleep(Duration::from_millis(20));
    };
    let said = |what: &str| {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let all = lines.lock().unwrap().join("\n");
            if all.contains(what) || Instant::now() > until {
                return all;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let seated = |seq, seat: i8, flags| PlayerState { seq, seat, seat_parent: car, vehicle: 0x3d45, pos: [1., 0., 0.], flags, ..Default::default() };
    a.send_state(seated(2, 0, larp_net::flags::IN_VEHICLE));
    let all = said(&format!("entered alice {car} 0 true"));
    assert!(all.contains(&format!("car alice {car}/false was none {car}")), "{all}");
    assert!(all.contains(&format!("entered alice {car} 0 true")), "{all}");
    a.send_state(seated(3, -1, larp_net::flags::IN_VEHICLE | larp_net::flags::DRIVER));
    let all = said(&format!("car alice {car}/true was {car}/false"));
    assert!(all.contains(&format!("car alice {car}/true was {car}/false")), "{all}");
    a.send_state(PlayerState { seq: 4, pos: [3., 0., 0.], ..Default::default() });
    let all = said(&format!("left alice {car} -1"));
    assert!(all.contains(&format!("car alice none was {car}/true false")), "{all}");
    assert!(all.contains(&format!("left alice {car} -1")), "{all}");
    assert_eq!(all.matches("entered alice").count(), 1, "taking the wheel is no second entry: {all}");
    drop((a, own));
}

#[test]
fn a_private_player_data_key_reaches_only_its_owner() {
    let root = std::env::temp_dir().join(format!("sixm-pdata-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("jobs");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("resource.toml"), "server_scripts = [\"server.luau\"]\n").unwrap();
    std::fs::write(dir.join("server.luau"), r#"
        register_command("pd", function(_, a)
            local id = tonumber(a[2])
            if a[1] == "set" then print("set", player_data.set(id, a[3], tonumber(a[4]) or a[4]))
            elseif a[1] == "secret" then
                -- Written first, marked after, in one call: still nobody else's.
                player_data.set(id, a[3], tonumber(a[4]))
                print("private", player_data.private(id, a[3]))
            elseif a[1] == "public" then print("public", player_data.private(id, a[3], false))
            elseif a[1] == "private" then print("private", player_data.private(id, a[3], true))
            elseif a[1] == "get" then print("get", player_data.get(id, a[3]), player_data.is_private(id, a[3]))
            end
        end, {restricted = true})
        print("forged", pcall(net.emit, -1, "sixm:pdata", "set", 1, "salary", 1))
        print("bad key", pcall(player_data.set, 1, "", 1))
    "#).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l = lines.clone();
    let r = Resources::start(&server, root.clone(), Admins::default(), move |line| l.lock().unwrap().push(line));
    let addr = server.addr.to_string();
    let a = Client::connect(&addr, "alice", Identity::generate().unwrap()).unwrap();
    let b = Client::connect(&addr, "bob", Identity::generate().unwrap()).unwrap();
    wait(&a, 400);
    wait(&b, 10);
    let ia = a.view().id.unwrap() as u64;
    {
        let said = lines.lock().unwrap().join("\n");
        assert!(said.contains("forged false") && said.contains("player_data.set: a key"), "{said}");
    }

    r.console(&format!("pd secret {ia} salary 4200"));
    r.console(&format!("pd set {ia} job taxi"));
    let (on_a, on_b) = (player_data_in(&wait(&a, 400)).0, player_data_in(&wait(&b, 10)).0);
    assert!(on_a.contains(&(ia, "salary".into(), json!(4200))) && on_a.contains(&(ia, "job".into(), json!("taxi"))), "{on_a:?}");
    assert_eq!(on_b, [(ia, "job".into(), json!("taxi"))], "bob gets the public key only");

    // A late joiner's first snapshot has the public key only.
    let c = Client::connect(&addr, "carol", Identity::generate().unwrap()).unwrap();
    let on_c = player_data_in(&wait(&c, 500)).0;
    assert_eq!(on_c, [(ia, "job".into(), json!("taxi"))]);

    // Public again: the value as it is goes to the others; private again: they are told to drop it.
    r.console(&format!("pd public {ia} salary"));
    for cl in [&b, &c] {
        assert_eq!(player_data_in(&wait(cl, 300)).0, [(ia, "salary".into(), json!(4200))]);
    }
    r.console(&format!("pd private {ia} salary"));
    for cl in [&b, &c] {
        assert_eq!(player_data_in(&wait(cl, 300)).0, [(ia, "salary".into(), Json::Null)]);
    }
    // Later writes stay private; the server reads them as before.
    a.events();
    r.console(&format!("pd set {ia} salary 5000"));
    r.console(&format!("pd get {ia} salary"));
    assert_eq!(player_data_in(&wait(&a, 300)).0, [(ia, "salary".into(), json!(5000))]);
    assert!(lines.lock().unwrap().iter().any(|l| l.contains("get 5000 true")));
    let d = Client::connect(&addr, "dave", Identity::generate().unwrap()).unwrap();
    let mut others = wait(&d, 500);
    others.extend(wait(&b, 10));
    others.extend(wait(&c, 10));
    let (sets, _) = player_data_in(&others);
    assert!(!sets.iter().any(|s| s.2 == json!(5000)), "{sets:?}");
    assert!(sets.contains(&(ia, "job".into(), json!("taxi"))), "dave's snapshot: {sets:?}");

    // Alice leaves: everyone forgets her data, and the server keeps none.
    a.close();
    let (_, gone) = player_data_in(&wait(&b, 800));
    assert_eq!(gone, [ia]);
    r.console(&format!("pd get {ia} salary"));
    assert!(lines.lock().unwrap().iter().any(|l| l.contains("get nil false")));
    r.console(&format!("pd set {ia} salary 1"));
    assert!(lines.lock().unwrap().iter().any(|l| l.contains("set false no such player")));

    b.close();
    c.close();
    d.close();
    drop(r);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_round_starts_after_the_resource_served_last() {
    let running: BTreeMap<String, ()> = ["a", "b", "c"].map(|n| (n.to_owned(), ())).into();
    let names = |after: Option<&str>| {
        round(&running, after)
            .map(|(n, _)| n.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(None), ["a", "b", "c"]);
    // `a` used up the time: `b` and `c` go first next tick.
    assert_eq!(names(Some("a")), ["b", "c", "a"]);
    assert_eq!(names(Some("c")), ["a", "b", "c"]);
    // The last one served has stopped since: the round goes on after its name.
    assert_eq!(names(Some("bb")), ["c", "a", "b"]);
    assert_eq!(round(&BTreeMap::<String, ()>::new(), Some("a")).count(), 0);
}

/// Which way a player faces and how fast they move, by their last state,
/// reach server scripts: `player(id).heading` and `.velocity`, and FiveM's
/// GetEntityHeading, GetEntityVelocity and GetEntitySpeed on their ped.
#[test]
fn server_scripts_read_heading_and_velocity() {
    /// A folder this test made, new, and so may remove.
    struct Own(std::path::PathBuf);
    impl Drop for Own {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let own = {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let path = std::env::temp_dir().join(format!("sixm-motion-{}-{nanos}", std::process::id()));
        // `create_dir` fails on a folder that is there: that one isn't ours.
        std::fs::create_dir(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        Own(path)
    };
    let fx = own.0.join("fxmotion");
    std::fs::create_dir(&fx).unwrap();
    std::fs::write(fx.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta5'\nserver_script 'server.lua'").unwrap();
    std::fs::write(fx.join("server.lua"), r#"
        RegisterCommand('motion', function(_, args)
            local id = tonumber(args[1])
            local ped = GetPlayerPed(id)
            local v = GetEntityVelocity(ped)
            print(('motion %s %s %s %s'):format(tostring(GetEntityHeading(ped)), tostring(v.x), tostring(GetEntitySpeed(ped)),
                tostring(GetEntityHeading(GetPlayerPed(999)))))
            print(('online %s %s'):format(tostring(GetPlayerTimeOnline(id) >= 1), tostring(GetPlayerTimeOnline(999))))
        end, true)
    "#).unwrap();
    let own_dir = own.0.join("motion");
    std::fs::create_dir(&own_dir).unwrap();
    std::fs::write(own_dir.join("resource.toml"), "server_scripts = [\"server.luau\"]\n").unwrap();
    std::fs::write(own_dir.join("server.luau"), r#"
        register_command("sixmmotion", function(_, args)
            local p = player(tonumber(args[1]))
            print(`sixm {p.heading} {p.velocity.y} {p.online >= 1}`)
        end, { restricted = true })
    "#).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l = lines.clone();
    let r = Resources::start(&server, own.0.clone(), Admins::default(), move |line| l.lock().unwrap().push(line));
    let a = Client::connect(&server.addr.to_string(), "alice", Identity::generate().unwrap()).unwrap();
    wait(&a, 400);
    let id = a.view().id.unwrap();
    a.send_state(PlayerState { seq: 1, pos: [1., 0., 0.], heading: 450.0, velocity: [3., 4., 0.], ..Default::default() });
    let until = Instant::now() + Duration::from_secs(5);
    while server.handle().motion(id).is_none() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    // Past a whole second since alice came in, for `online`.
    std::thread::sleep(Duration::from_millis(1100));
    r.console(&format!("motion {id}"));
    r.console(&format!("sixmmotion {id}"));
    std::thread::sleep(Duration::from_millis(200));
    let said = lines.lock().unwrap().join("\n");
    assert!(said.contains("motion 90 3 5 0"), "{said}");
    assert!(said.contains("sixm 90 4 true"), "{said}");
    assert!(said.contains("online true 0"), "{said}");
    drop((a, r, own));
}

/// FiveM's server scripts see shared cars as entities: found from their
/// network ID, the one a player sits in, its owner and place, all of them,
/// and deleted.
#[test]
fn fivem_server_scripts_see_shared_cars() {
    /// A folder this test made, new, and so may remove.
    struct Own(std::path::PathBuf);
    impl Drop for Own {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let own = {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let path = std::env::temp_dir().join(format!("sixm-fxcars-{}-{nanos}", std::process::id()));
        // `create_dir` fails on a folder that is there: that one isn't ours.
        std::fs::create_dir(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        Own(path)
    };
    let dir = own.0.join("fxcars");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta5'\nserver_script 'server.lua'").unwrap();
    std::fs::write(dir.join("server.lua"), r#"
        RegisterCommand('cars', function(_, args)
            local id = tonumber(args[1])
            local ped = GetPlayerPed(id)
            local veh = GetVehiclePedIsIn(ped, false)
            local net = NetworkGetNetworkIdFromEntity(veh)
            local at = GetEntityCoords(veh)
            print(('cars %d %s %s %s %s %s %s %s %s'):format(#GetAllVehicles(), tostring(veh ~= 0), tostring(NetworkGetEntityFromNetworkId(net) == veh),
                tostring(DoesEntityExist(veh)), tostring(GetEntityType(veh)), tostring(NetworkGetEntityOwner(veh) == id),
                tostring(GetPedInVehicleSeat(veh, -1) == ped), tostring(at.x), tostring(#GetAllPeds())))
            if args[2] == 'delete' then DeleteEntity(veh) end
        end, true)
    "#).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l = lines.clone();
    let r = Resources::start(&server, own.0.clone(), Admins::default(), move |line| l.lock().unwrap().push(line));
    let addr = server.addr.to_string();
    let a = Client::connect(&addr, "alice", Identity::generate().unwrap()).unwrap();
    wait(&a, 400);
    let ia = a.view().id.unwrap();
    a.send_state(PlayerState { seq: 1, pos: [1., 0., 0.], ..Default::default() });
    a.spawn_object(larp_net::ObjectKind::Vehicle, 0x3d45, [7., 0., 0.], 0.);
    let until = Instant::now() + Duration::from_secs(5);
    let car = loop {
        if let Some(id) = a.view().objects.keys().next().copied() {
            break id;
        }
        assert!(Instant::now() < until, "no car");
        std::thread::sleep(Duration::from_millis(20));
    };
    let flags = larp_net::flags::IN_VEHICLE | larp_net::flags::DRIVER;
    a.send_state(PlayerState { seq: 2, seat: -1, seat_parent: car, vehicle: 0x3d45, pos: [7., 0., 0.], flags, ..Default::default() });
    let until = Instant::now() + Duration::from_secs(5);
    while server.handle().seat(ia).flatten().is_none() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    r.console(&format!("cars {ia} delete"));
    std::thread::sleep(Duration::from_millis(200));
    let said = lines.lock().unwrap().join("\n");
    assert!(said.contains("cars 1 true true true 2 true true 7 1"), "{said}");
    assert!(server.handle().object(car).is_none(), "deleted");
    // Their last report still has them in it: a car that is gone is none.
    r.console(&format!("cars {ia}"));
    std::thread::sleep(Duration::from_millis(200));
    let said = lines.lock().unwrap().join("\n");
    assert!(said.contains("cars 0 false"), "{said}");
    drop((a, r, own));
}

/// Resources decide who comes in: a native one with `player_connecting`
/// (refusing, or holding until `connecting.done`), and a FiveM one with
/// `playerConnecting` (CancelEvent and deferrals), together on one server.
#[test]
fn resources_decide_who_comes_in() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let options = ServerOptions { bind: "127.0.0.1:0".parse().unwrap(), max_players: 8, ..Default::default() };
    let server = rt.block_on(start(options, |_| {})).unwrap();
    /// A folder this test made, new, and so may remove.
    struct Own(std::path::PathBuf);
    impl Drop for Own {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let own = {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let path = std::env::temp_dir().join(format!("sixm-connecting-{}-{nanos}", std::process::id()));
        // `create_dir` fails on a folder that is there: that one isn't ours.
        std::fs::create_dir(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        Own(path)
    };
    let dir = own.0.clone();
    for d in ["gate", "fxgate"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    std::fs::write(dir.join("gate/resource.toml"), r#"server_scripts = ["server.luau"]"#).unwrap();
    std::fs::write(
        dir.join("gate/server.luau"),
        r#"on("player_connecting", function(p)
            if p.name == "mallory" then return false, "not on the list" end
            if p.name == "bob" then
                connecting.hold(p)
                set_timeout(300, function() connecting.done(p) end)
            end
        end)"#,
    )
    .unwrap();
    std::fs::write(dir.join("fxgate/fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta5'\nserver_script 'server.lua'").unwrap();
    std::fs::write(
        dir.join("fxgate/server.lua"),
        r#"local seen = {}
        AddEventHandler('playerConnecting', function(name, setKickReason, deferrals)
            local src = source
            seen[name] = src
            print('connecting ' .. name .. ' ' .. #GetPlayerIdentifiers(src) .. ' ' .. tostring(GetPlayerName(src)) .. ' ' .. tostring(src > 65535))
            if name == 'eve' then setKickReason('eve is banned'); CancelEvent(); return end
            if name == 'carol' then
                deferrals.defer()
                Wait(200)
                deferrals.done('carol must wait for tomorrow')
            elseif name == 'dave' or name == 'frank' or name == 'gina' then
                deferrals.defer()
                Wait(if name == 'dave' then 200 else 50)
                deferrals.done()
            end
        end)
        -- A second handler: its deferral is its own, and the join waits for it.
        AddEventHandler('playerConnecting', function(name, _, deferrals)
            if name ~= 'frank' and name ~= 'gina' then return end
            deferrals.defer()
            Wait(400)
            if name == 'frank' then deferrals.done('frank failed the second check') else deferrals.done() end
        end)
        AddEventHandler('playerJoining', function(old)
            local name = GetPlayerName(source)
            print('joining ' .. name .. ' was ' .. tostring(tonumber(old) > 65535) .. ' same ' .. tostring(tonumber(old) == seen[name]))
        end)"#,
    )
    .unwrap();
    let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l = lines.clone();
    let host = Resources::start(&server, dir.clone(), Admins::default(), move |line| l.lock().unwrap().push(line));
    let addr = server.addr.to_string();
    let join = |name: &str| Client::connect(&addr, name, Identity::generate().unwrap()).unwrap();
    let outcome = |c: &Client| {
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            for e in c.events() {
                if let Event::Refused(why) = e {
                    return Err(why);
                }
            }
            if c.view().id.is_some() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Err("no answer".into())
    };
    let alice = join("alice");
    assert_eq!(outcome(&alice), Ok(()));
    let mallory = join("mallory");
    assert_eq!(outcome(&mallory), Err("not on the list".into()));
    let bob = join("bob");
    std::thread::sleep(Duration::from_millis(100));
    assert!(bob.view().id.is_none(), "bob is held");
    assert_eq!(outcome(&bob), Ok(()));
    let eve = join("eve");
    assert_eq!(outcome(&eve), Err("eve is banned".into()));
    let carol = join("carol");
    assert_eq!(outcome(&carol), Err("carol must wait for tomorrow".into()));
    let dave = join("dave");
    assert_eq!(outcome(&dave), Ok(()));
    // One handler done doesn't end another's check.
    let frank = join("frank");
    assert_eq!(outcome(&frank), Err("frank failed the second check".into()));
    let gina = join("gina");
    std::thread::sleep(Duration::from_millis(250));
    assert!(gina.view().id.is_none(), "gina waits for the second handler");
    assert_eq!(outcome(&gina), Ok(()));
    assert_eq!(server.players().len(), 4);
    std::thread::sleep(Duration::from_millis(200));
    let said = lines.lock().unwrap().join("\n");
    assert!(said.contains("connecting alice 1 alice true"), "{said}");
    // Their `oldID` is the very `source` they had while joining, held or not.
    for name in ["alice", "dave", "gina"] {
        assert!(said.contains(&format!("joining {name} was true same true")), "{said}");
    }
    assert!(said.contains("[gate] refused \"mallory\" joining"), "{said}");
    drop((alice, mallory, bob, eve, carol, dave, frank, gina));
    drop((host, own));
}
