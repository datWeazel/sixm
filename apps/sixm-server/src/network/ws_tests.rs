//! WebSockets against a small WebSocket server on this machine.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value as Json, json};
use sixm_script::Vm;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

use super::tests::{engine, localhost_cert, reply, silent, site, tight, vm};
use super::ws::Beat;
use super::{Engine, Session, Settings, http};

/// A WebSocket server on 127.0.0.1. What it does depends on the path asked
/// for; `seen` keeps the request's head (lowercase) and the close codes it
/// got (`close 1000`).
struct Peer {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
}

fn peer(tls: Option<Arc<rustls::ServerConfig>>) -> Peer {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = seen.clone();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            while let Ok((tcp, _)) = listener.accept().await {
                let seen = kept.clone();
                match &tls {
                    None => {
                        tokio::spawn(serve(tcp, seen));
                    }
                    Some(config) => {
                        let acceptor = tokio_rustls::TlsAcceptor::from(config.clone());
                        tokio::spawn(async move {
                            if let Ok(s) = acceptor.accept(tcp).await {
                                serve(s, seen).await;
                            }
                        });
                    }
                }
            }
        });
    });
    Peer { port, seen }
}

async fn serve<S: AsyncRead + AsyncWrite + Unpin>(stream: S, seen: Arc<Mutex<Vec<String>>>) {
    let mut path = String::new();
    let head = |req: &Request, res: Response| {
        path = req.uri().path().to_owned();
        let mut s = seen.lock().unwrap();
        s.push(format!("get {path}"));
        for (n, v) in req.headers() {
            s.push(format!("{}: {}", n.as_str(), v.to_str().unwrap_or("?")));
        }
        Ok(res)
    };
    let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(stream, head).await else {
        return;
    };
    match path.as_str() {
        "/binary" => {
            let _ = ws.send(Message::binary(vec![1, 2, 3])).await;
        }
        "/big" => {
            let _ = ws.send(Message::text("x".repeat(2000))).await;
        }
        "/bye" => {
            let _ = ws
                .send(Message::Close(Some(CloseFrame {
                    code: CloseCode::from(4000),
                    reason: "bye".into(),
                })))
                .await;
        }
        "/kilos" => {
            for i in 0..200 {
                let _ = ws
                    .send(Message::text(format!("{i:04}{}", "x".repeat(3996))))
                    .await;
            }
        }
        "/many" => {
            for i in 0..200 {
                let _ = ws.send(Message::text(i.to_string())).await;
            }
        }
        "/mute" => {
            // Never reads again: pings go unanswered.
            tokio::time::sleep(Duration::from_secs(60)).await;
            return;
        }
        _ => {}
    }
    // Echo, and keep what closes.
    while let Some(Ok(m)) = ws.next().await {
        match m {
            Message::Text(t) => {
                let _ = ws.send(Message::text(t)).await;
            }
            Message::Close(f) => {
                let code = f.map_or(1005, |f| u16::from(f.code));
                seen.lock().unwrap().push(format!("close {code}"));
            }
            _ => {}
        }
    }
}

/// What the scripts below record: every callback as a line in `log`.
const H: &str = "log = {}
function H(extra)
    local h = {
        open = function() table.insert(log, 'open') end,
        message = function(t) table.insert(log, 'message:' .. t) end,
        close = function(c, r) table.insert(log, 'close:' .. c .. ':' .. r) end,
        error = function(e) table.insert(log, 'error:' .. e) end,
    }
    for k, f in pairs(extra or {}) do h[k] = f end
    return h
end
";

fn log(vm: &Vm) -> Vec<String> {
    match vm.eval("return log").unwrap() {
        Json::Array(a) => a
            .into_iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect(),
        _ => Vec::new(),
    }
}

/// Pumps until `log` has `want` lines or 5 s passed, then a little longer to
/// catch anything that should not come. Returns `log` and the log lines.
fn run(vm: &Vm, session: &Session, want: usize) -> (Vec<String>, Vec<String>) {
    let start = Instant::now();
    let mut lines = Vec::new();
    let pump = |lines: &mut Vec<String>| {
        lines.extend(session.pump_until(vm, Instant::now() + Duration::from_millis(5)));
        std::thread::sleep(Duration::from_millis(5));
    };
    while log(vm).len() < want && start.elapsed() < Duration::from_secs(5) {
        pump(&mut lines);
    }
    let more = Instant::now();
    while more.elapsed() < Duration::from_millis(150) {
        pump(&mut lines);
    }
    (log(vm), lines)
}

fn allow(port: u16) -> Settings {
    Settings {
        allow: vec![format!("127.0.0.1:{port}")],
        ..Settings::default()
    }
}

fn starts(line: &str, with: &str) -> bool {
    line.starts_with(with)
}

#[test]
fn a_script_talks_to_a_local_websocket_and_hears_back_in_its_tick() {
    let p = peer(None);
    let vm = vm("bridge");
    let settings = Settings {
        resources: BTreeMap::from([("bridge".into(), vec![format!("127.0.0.1:{}", p.port)])]),
        ..Settings::default()
    };
    let session = engine(settings).bind(&vm).unwrap();
    vm.load(
        "s",
        &format!(
            "{H}
            sock = ws.connect('ws://127.0.0.1:{}/echo', {{ headers = {{ ['X-Key'] = 'k', Host = 'evil', ['Sec-WebSocket-Key'] = 'mine' }} }},
                H({{ open = function() table.insert(log, 'open'); sock.send('hi') end }}))
            early = sock.send('early')",
            p.port
        ),
    )
    .unwrap();
    assert!(log(&vm).is_empty(), "never during the call");
    assert_eq!(vm.eval("return early").unwrap(), Json::Bool(true));
    let (got, lines) = run(&vm, &session, 3);
    assert_eq!(got, ["open", "message:early", "message:hi"]);
    assert_eq!(
        lines,
        [format!("network: first connection to 127.0.0.1:{}", p.port)]
    );
    let seen = p.seen.lock().unwrap().clone();
    assert!(seen.contains(&"get /echo".to_owned()), "{seen:?}");
    assert!(seen.contains(&"x-key: k".to_owned()), "{seen:?}");
    assert!(
        seen.contains(&format!("host: 127.0.0.1:{}", p.port)),
        "ours: {seen:?}"
    );
    assert!(
        !seen.iter().any(|l| l.contains("mine")),
        "the key is ours: {seen:?}"
    );
}

#[test]
fn wss_checks_the_certificate() {
    let (config, roots) = localhost_cert();
    let p = peer(Some(config));
    let settings = Settings {
        allow: vec![format!("localhost:{}", p.port)],
        ..Settings::default()
    };
    let script = format!(
        "{H} sock = ws.connect('wss://localhost:{}/echo', H({{ open = function() table.insert(log, 'open'); sock.send('tls') end }}))",
        p.port
    );

    let vm = vm("r");
    let policy = settings.policy().unwrap();
    let trusted = Engine::with(settings.clone(), http::Net::new(policy, roots)).unwrap();
    let session = trusted.bind(&vm).unwrap();
    vm.load("s", &script).unwrap();
    assert_eq!(run(&vm, &session, 2).0, ["open", "message:tls"]);

    // The public authorities never signed it: an error, and no close as it
    // never opened.
    let vm = super::tests::vm("r");
    let session = engine(settings).bind(&vm).unwrap();
    vm.load("s", &script).unwrap();
    let got = run(&vm, &session, 1).0;
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(
        starts(&got[0], "error:") && got[0].contains("certificate"),
        "{got:?}"
    );
}

#[test]
fn refusals_come_as_an_error_in_a_later_tick_and_never_a_close() {
    let p = peer(None);
    let vm = vm("panel");
    let settings = Settings {
        sockets: 1,
        ..allow(p.port)
    };
    let session = engine(settings).bind(&vm).unwrap();
    for (call, why) in [
        ("ws.connect('ws://127.0.0.1:1/', H())", "not allowed"),
        (
            "ws.connect('ws://discord.com/', H())",
            "public hosts need https:// or wss://",
        ),
        (
            "ws.connect('https://discord.com/', H())",
            "must start with ws:// or wss://",
        ),
        (
            "ws.connect('ws://127.0.0.1:1/', { headers = { a = 'x\\r\\nb: y' } }, H())",
            "line break",
        ),
    ] {
        vm.load("s", &format!("{H} {call}")).unwrap();
        assert!(log(&vm).is_empty(), "{call}: never during the call");
        let got = run(&vm, &session, 1).0;
        assert_eq!(got.len(), 1, "{call}: {got:?}");
        assert!(
            starts(&got[0], "error:") && got[0].contains(why),
            "{call}: {got:?}"
        );
    }
    // One socket at a time: the second is busy.
    vm.load(
        "s",
        &format!(
            "{H} a = ws.connect('ws://127.0.0.1:{0}/echo', H()) b = ws.connect('ws://127.0.0.1:{0}/echo', H())",
            p.port
        ),
    )
    .unwrap();
    let got = run(&vm, &session, 2).0;
    assert!(
        got.iter()
            .any(|l| starts(l, "error:") && l.contains("busy: 1 sockets open ([network] sockets)")),
        "{got:?}"
    );
    assert!(got.contains(&"open".to_owned()), "{got:?}");

    // Without [network]: off.
    let vm = super::tests::vm("panel");
    let session = Engine::default().bind(&vm).unwrap();
    vm.load("s", &format!("{H} ws.connect('wss://discord.com/', H())"))
        .unwrap();
    assert_eq!(
        run(&vm, &session, 1).0,
        ["error:network off: server.toml has no [network]"]
    );
    for (call, why) in [
        ("ws.connect('wss://discord.com/')", "give handlers"),
        ("ws.connect('wss://discord.com/', {}, 5)", "give handlers"),
    ] {
        let e = vm.load("t", call).unwrap_err();
        assert!(e.contains(why), "{call}: {e}");
    }
}

#[test]
fn a_redirect_is_not_followed() {
    let s = site(|_| reply("302 Found", &["Location: /else"], ""));
    let vm = vm("r");
    let session = engine(allow(s.port)).bind(&vm).unwrap();
    vm.load(
        "s",
        &format!("{H} ws.connect('ws://127.0.0.1:{}/', H())", s.port),
    )
    .unwrap();
    let got = run(&vm, &session, 1).0;
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].contains("302"), "{got:?}");
    assert_eq!(s.asked.lock().unwrap().len(), 1);
}

#[test]
fn send_says_why_it_could_not() {
    // The handshake never ends: what is sent waits in the queue.
    let port = silent();
    let vm = vm("r");
    let settings = Settings {
        send_queue: 2,
        message_bytes: 1024,
        ..allow(port)
    };
    let session = engine(settings).bind(&vm).unwrap();
    vm.load(
        "s",
        &format!(
            "{H} s = ws.connect('ws://127.0.0.1:{port}/', H())
            r = {{}}
            local function try(m) local ok, why = s.send(m); table.insert(r, tostring(ok) .. ':' .. tostring(why)) end
            try('a'); try('b'); try('c'); try(string.rep('x', 2000))
            s.close(); try('d')"
        ),
    )
    .unwrap();
    let r = vm.eval("return r").unwrap();
    let r: Vec<&str> = r
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(r[..2], ["true:nil", "true:nil"]);
    assert!(
        r[2].starts_with("false:") && r[2].contains("send queue is full ([network] send_queue)"),
        "{r:?}"
    );
    assert!(
        r[3].starts_with("false:")
            && r[3].contains("larger than 1024 bytes ([network] message_bytes)"),
        "{r:?}"
    );
    assert_eq!(r[4], "false:closed");
    assert!(
        vm.load("t", "s.send({})")
            .unwrap_err()
            .contains("give a string"),
        "a wrong type is the script's mistake"
    );
    // Closed before it opened: nothing comes.
    assert!(run(&vm, &session, 1).0.is_empty());
}

#[test]
fn a_resource_sends_at_most_messages_per_second() {
    let p = peer(None);
    let vm = vm("r");
    let settings = Settings {
        messages_per_second: 2,
        ..allow(p.port)
    };
    let session = engine(settings).bind(&vm).unwrap();
    vm.load(
        "s",
        &format!(
            "{H} s = ws.connect('ws://127.0.0.1:{}/echo', H())
            r = {{}}
            for i = 1, 3 do local ok, why = s.send('m' .. i); table.insert(r, tostring(why)) end",
            p.port
        ),
    )
    .unwrap();
    let r = vm.eval("return r").unwrap();
    assert!(
        r[2].as_str().unwrap().contains(
            "rate limited: more than 2 messages a second ([network] messages_per_second)"
        ),
        "{r}"
    );
    assert_eq!(
        run(&vm, &session, 3).0,
        ["open", "message:m1", "message:m2"]
    );
}

#[test]
fn the_server_closing_gives_its_code_and_reason() {
    let p = peer(None);
    let vm = vm("r");
    let session = engine(allow(p.port)).bind(&vm).unwrap();
    vm.load(
        "s",
        &format!("{H} ws.connect('ws://127.0.0.1:{}/bye', H())", p.port),
    )
    .unwrap();
    assert_eq!(run(&vm, &session, 2).0, ["open", "close:4000:bye"]);
}

#[test]
fn the_script_closing_gives_close_once_and_the_server_hears_the_code() {
    let p = peer(None);
    let vm = vm("r");
    let session = engine(allow(p.port)).bind(&vm).unwrap();
    vm.load(
        "s",
        &format!(
            "{H} sock = ws.connect('ws://127.0.0.1:{}/echo', H({{ open = function() table.insert(log, 'open'); sock.send('last'); sock.close(4001, 'done') end }}))",
            p.port
        ),
    )
    .unwrap();
    let got = run(&vm, &session, 2).0;
    assert_eq!(got[0], "open");
    assert_eq!(got.last().unwrap(), "close:4001:done", "{got:?}");
    assert_eq!(
        got.iter().filter(|l| starts(l, "close:")).count(),
        1,
        "{got:?}"
    );
    let seen = p.seen.lock().unwrap().clone();
    assert!(seen.contains(&"close 4001".to_owned()), "{seen:?}");
    // The default is 1000.
    vm.load(
        "t",
        &format!(
            "{H} sock = ws.connect('ws://127.0.0.1:{}/echo', H({{ open = function() table.insert(log, 'open'); sock.close() end }}))",
            p.port
        ),
    )
    .unwrap();
    assert_eq!(run(&vm, &session, 2).0, ["open", "close:1000:"]);
}

#[test]
fn a_binary_message_closes_with_1003() {
    let p = peer(None);
    let vm = vm("r");
    let session = engine(allow(p.port)).bind(&vm).unwrap();
    vm.load(
        "s",
        &format!("{H} ws.connect('ws://127.0.0.1:{}/binary', H())", p.port),
    )
    .unwrap();
    let got = run(&vm, &session, 3).0;
    assert_eq!(got.len(), 3, "{got:?}");
    assert_eq!(got[0], "open");
    assert!(
        got[1].contains("error:binary messages are not supported"),
        "{got:?}"
    );
    assert!(starts(&got[2], "close:1003:"), "{got:?}");
    let seen = p.seen.lock().unwrap().clone();
    assert!(seen.contains(&"close 1003".to_owned()), "{seen:?}");
}

#[test]
fn a_message_too_large_from_the_server_closes_with_1009() {
    let p = peer(None);
    let vm = vm("r");
    let settings = Settings {
        message_bytes: 1024,
        ..allow(p.port)
    };
    let session = engine(settings).bind(&vm).unwrap();
    vm.load(
        "s",
        &format!("{H} ws.connect('ws://127.0.0.1:{}/big', H())", p.port),
    )
    .unwrap();
    let got = run(&vm, &session, 3).0;
    assert_eq!(got.len(), 3, "{got:?}");
    assert!(
        got[1].contains("larger than 1024 bytes ([network] message_bytes)"),
        "{got:?}"
    );
    assert!(starts(&got[2], "close:1009:"), "{got:?}");
}

fn quick(settings: Settings) -> Engine {
    let policy = settings.policy().unwrap();
    Engine::with_beat(
        settings,
        http::Net::new(policy, http::tls_roots()),
        Beat {
            ping_after: Duration::from_millis(100),
            dead_after: Duration::from_millis(300),
        },
    )
    .unwrap()
}

#[test]
fn a_peer_that_never_answers_is_given_up_and_one_that_does_is_kept() {
    let p = peer(None);
    let vm = vm("r");
    let session = quick(allow(p.port)).bind(&vm).unwrap();
    vm.load(
        "s",
        &format!("{H} ws.connect('ws://127.0.0.1:{}/mute', H())", p.port),
    )
    .unwrap();
    let got = run(&vm, &session, 3).0;
    assert_eq!(got.len(), 3, "{got:?}");
    assert!(got[1].contains("error:no answer for 0.3 s"), "{got:?}");
    assert!(starts(&got[2], "close:1006:"), "{got:?}");

    // The echo server answers our pings: still open after twice the limit.
    let vm = super::tests::vm("r");
    let session = quick(allow(p.port)).bind(&vm).unwrap();
    vm.load(
        "s",
        &format!("{H} ws.connect('ws://127.0.0.1:{}/echo', H())", p.port),
    )
    .unwrap();
    assert_eq!(run(&vm, &session, 1).0, ["open"]);
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(700) {
        session.pump_until(&vm, Instant::now() + Duration::from_millis(5));
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(log(&vm), ["open"]);
}

#[test]
fn messages_wait_for_the_script_and_none_are_lost() {
    let p = peer(None);
    let vm = vm("r");
    let session = engine(allow(p.port)).bind(&vm).unwrap();
    vm.load(
        "s",
        &format!(
            "{H} ws.connect('ws://127.0.0.1:{}/many', H({{ message = function(t)
                if t == '0' then error('boom') end
                table.insert(log, t)
            end }}))",
            p.port
        ),
    )
    .unwrap();
    // Nobody pumps for a while: the server has sent everything by then.
    std::thread::sleep(Duration::from_millis(300));
    let (got, lines) = run(&vm, &session, 200);
    let want: Vec<String> = std::iter::once("open".to_owned())
        .chain((1..200).map(|i| i.to_string()))
        .collect();
    assert_eq!(got, want);
    assert!(
        lines
            .iter()
            .any(|l| l.contains("ws callback:") && l.contains("boom")),
        "{lines:?}"
    );
}

#[test]
fn requests_and_sockets_take_turns_in_a_busy_resource() {
    let p = peer(None);
    let vm = vm("r");
    let session = engine(allow(p.port)).bind(&vm).unwrap();
    // Eight refusals that ask again from their callback: there is always a
    // request's callback ready.
    vm.load(
        "s",
        &format!(
            "{H} ws.connect('ws://127.0.0.1:{}/many', H())
            local function again() http.request({{ url = 'http://127.0.0.1:1/', method = 'CONNECT' }}, again) end
            for i = 1, 8 do again() end",
            p.port
        ),
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    for _ in 0..10 {
        session.pump_until(&vm, Instant::now() + Duration::from_secs(1));
    }
    assert!(log(&vm).len() >= 20, "the socket was heard: {:?}", log(&vm));
}

/// What an open socket of `tight` holds to read its next message: two
/// messages of 16 KiB (one being put together, one frame) and 64 KiB.
const READING: usize = 2 * (16 << 10) + (64 << 10);

#[test]
fn messages_wait_for_room_in_the_byte_budget_and_none_are_lost() {
    let p = peer(None);
    let vm = vm("r");
    let session = engine(tight(vec![format!("127.0.0.1:{}", p.port)]))
        .bind(&vm)
        .unwrap();
    vm.load(
        "s",
        &format!(
            "{H} ws.connect('ws://127.0.0.1:{}/kilos', H({{ message = function(t)
                table.insert(log, t:sub(1, 4) .. ':' .. #t)
            end }}))",
            p.port
        ),
    )
    .unwrap();
    // Nobody pumps: 200 messages of 4000 bytes wait, as many as fit.
    std::thread::sleep(Duration::from_millis(300));
    let (own, _) = session.held();
    assert!(own > READING, "{own}");
    let (got, _) = run(&vm, &session, 201);
    let want: Vec<String> = std::iter::once("open".to_owned())
        .chain((0..200).map(|i| format!("{i:04}:4000")))
        .collect();
    assert_eq!(got, want);
    // All handed over; the socket still holds what it may read next.
    assert_eq!(session.held(), (READING, READING));
}

#[test]
fn an_open_socket_counts_what_it_may_read_before_it_reads() {
    let p = peer(None);
    let vm = vm("r");
    let session = engine(tight(vec![format!("127.0.0.1:{}", p.port)]))
        .bind(&vm)
        .unwrap();
    vm.load(
        "s",
        &format!("{H} ws.connect('ws://127.0.0.1:{}/echo', H())", p.port),
    )
    .unwrap();
    assert_eq!(run(&vm, &session, 1).0, ["open"]);
    assert_eq!(session.held(), (READING, READING));
}

#[test]
fn send_is_refused_when_the_byte_budget_is_full() {
    // The handshake never ends: what is sent waits in the queue.
    let port = silent();
    let vm = vm("r");
    let session = engine(tight(vec![format!("127.0.0.1:{port}")]))
        .bind(&vm)
        .unwrap();
    // Each message counts twice: the text, and its frame while it is written.
    vm.load(
        "s",
        &format!(
            "{H} s = ws.connect('ws://127.0.0.1:{port}/', H())
            sent, why = 0, nil
            for i = 1, 40 do
                local ok, w = s.send(string.rep('x', 16000))
                if not ok then why = w break end
                sent += 1
            end"
        ),
    )
    .unwrap();
    // 608 KiB less the handshake's 64 KiB and some, in pieces of 32000.
    assert_eq!(vm.eval("return sent").unwrap(), json!(17));
    let why = vm.eval("return why").unwrap();
    assert!(
        why.as_str().unwrap().contains("([network] queued_bytes)"),
        "{why}"
    );
    session.stop();
    // The socket's task lets go of the queue on the network's thread.
    let start = Instant::now();
    while session.held() != (0, 0) && start.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(session.held(), (0, 0), "stopping gives everything back");
}

#[test]
fn stopping_the_resource_closes_its_sockets_with_1001_and_no_callbacks() {
    let p = peer(None);
    let vm = vm("r");
    let session = engine(allow(p.port)).bind(&vm).unwrap();
    vm.load(
        "s",
        &format!(
            "{H} sock = ws.connect('ws://127.0.0.1:{}/echo', H())",
            p.port
        ),
    )
    .unwrap();
    assert_eq!(run(&vm, &session, 1).0, ["open"]);
    vm.load("t", "sock.send('after')").unwrap();
    session.stop();
    let start = Instant::now();
    while !p.seen.lock().unwrap().contains(&"close 1001".to_owned())
        && start.elapsed() < Duration::from_secs(3)
    {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        p.seen.lock().unwrap().contains(&"close 1001".to_owned()),
        "{:?}",
        p.seen.lock().unwrap()
    );
    assert_eq!(run(&vm, &session, 2).0, ["open"]);
    assert_eq!(
        vm.eval("return select(2, sock.send('x'))").unwrap(),
        Json::from("closed")
    );
}

#[test]
fn socket_settings_are_checked_before_the_start() {
    for (s, why) in [
        (
            Settings {
                sockets: 0,
                ..Settings::default()
            },
            "sockets must be 1 to 16",
        ),
        (
            Settings {
                sockets: 17,
                ..Settings::default()
            },
            "sockets must be",
        ),
        (
            Settings {
                message_bytes: 100,
                ..Settings::default()
            },
            "message_bytes must be 1024 to 16777216",
        ),
        (
            Settings {
                messages_per_second: 0,
                ..Settings::default()
            },
            "messages_per_second must be 1 to 1000",
        ),
        (
            Settings {
                send_queue: 2000,
                ..Settings::default()
            },
            "send_queue must be 1 to 1024",
        ),
    ] {
        let e = s.policy().unwrap_err();
        assert!(e.contains(why), "{e}");
    }
    let d = Settings::default();
    assert_eq!(
        (
            d.sockets,
            d.message_bytes,
            d.messages_per_second,
            d.send_queue
        ),
        (4, 64 << 10, 50, 64)
    );
}
