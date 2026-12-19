//! Requests against small web servers on this machine.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hyper::Method;
use hyper::header::{HeaderName, HeaderValue};
use serde_json::{Value as Json, json};
use sixm_script::{Limits as VmLimits, Vm};

use super::http::{self, Limits, Net, Redirect, Request, Response};
use super::policy::{self, Policy, Scheme};
use super::{Engine, Settings};

/// A web server on 127.0.0.1: every connection gets `answer(request)`, and
/// each request it had is kept, its head and body as text.
pub(super) struct Site {
    pub(super) port: u16,
    pub(super) asked: Arc<Mutex<Vec<String>>>,
}

pub(super) fn site(answer: impl Fn(&str) -> Vec<u8> + Send + 'static) -> Site {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let kept = asked.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let Some(request) = read_request(&mut stream) else {
                continue;
            };
            kept.lock().unwrap().push(request.clone());
            let _ = stream.write_all(&answer(&request));
        }
    });
    Site { port, asked }
}

/// A server that takes connections and never answers.
pub(super) fn silent() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for stream in listener.incoming() {
            held.push(stream);
        }
    });
    port
}

fn read_request(stream: &mut TcpStream) -> Option<String> {
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut got = Vec::new();
    let mut buf = [0; 4096];
    loop {
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        got.extend_from_slice(&buf[..n]);
        let Some(end) = got.windows(4).position(|w| w == b"\r\n\r\n") else {
            continue;
        };
        let head = String::from_utf8_lossy(&got[..end]).to_ascii_lowercase();
        let length = head
            .lines()
            .find_map(|l| l.strip_prefix("content-length:"))
            .and_then(|v| v.trim().parse::<usize>().ok())
            .unwrap_or(0);
        if got.len() >= end + 4 + length {
            return Some(String::from_utf8_lossy(&got).into_owned());
        }
    }
}

pub(super) fn reply(status: &str, headers: &[&str], body: &str) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for h in headers {
        out.push_str(h);
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    out.push_str(body);
    out.into_bytes()
}

fn net(allow: &[String], own: &[(&str, String)]) -> Net {
    let own: BTreeMap<String, Vec<String>> = own
        .iter()
        .map(|(r, e)| (r.to_string(), vec![e.clone()]))
        .collect();
    Net::new(Policy::new(allow, &own).unwrap(), http::tls_roots())
}

fn limits() -> Limits {
    Limits {
        response_bytes: 1 << 20,
        timeout: Duration::from_secs(5),
    }
}

fn ask(
    net: &Net,
    resource: &str,
    method: Method,
    address: &str,
    headers: &[(&str, &str)],
    body: &str,
    limits: &Limits,
) -> (Result<Response, String>, Vec<String>) {
    let req = request(method, address, headers, body);
    perform(net, resource, req, limits)
}

fn request(method: Method, address: &str, headers: &[(&str, &str)], body: &str) -> Request {
    Request {
        method,
        url: policy::url(address, &[Scheme::Http, Scheme::Https]).unwrap(),
        headers: headers
            .iter()
            .map(|(n, v)| {
                (
                    HeaderName::from_bytes(n.as_bytes()).unwrap(),
                    HeaderValue::from_str(v).unwrap(),
                )
            })
            .collect(),
        body: body.to_owned().into(),
        redirect: Redirect::default(),
    }
}

fn perform(
    net: &Net,
    resource: &str,
    req: Request,
    limits: &Limits,
) -> (Result<Response, String>, Vec<String>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut notes = Vec::new();
    let budget = super::Budget::new(
        1 << 30,
        Arc::new(tokio::sync::Semaphore::new(1 << 30)),
        1 << 30,
    );
    // Its connection's, its body's, and the rest for its head.
    let sent = budget
        .try_take(super::LINK + req.body.len() + super::HEAD)
        .unwrap();
    let result = runtime.block_on(async {
        let until = tokio::time::Instant::now() + limits.timeout;
        net.perform(resource, req, sent, limits, until, &budget, &mut notes)
            .await
    });
    (result, notes)
}

fn header<'a>(r: &'a Response, name: &str) -> Option<&'a str> {
    r.headers
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

#[test]
fn a_post_reaches_an_allowed_local_server_and_its_reply_comes_back_whole() {
    let s = site(|_| {
        reply(
            "201 Created",
            &["X-Kind: a", "x-kind: b", "Set-Cookie: k=v"],
            "made",
        )
    });
    let n = net(&[format!("127.0.0.1:{}", s.port)], &[]);
    let (r, notes) = ask(
        &n,
        "panel",
        Method::POST,
        &format!("http://127.0.0.1:{}/hook?x=1", s.port),
        &[("content-type", "application/json")],
        "{\"a\":1}",
        &limits(),
    );
    let r = r.unwrap();
    assert_eq!((r.status, &r.body[..]), (201, &b"made"[..]));
    assert_eq!(
        header(&r, "x-kind"),
        Some("a, b"),
        "names lowercase, values joined"
    );
    assert_eq!(header(&r, "set-cookie"), Some("k=v"));
    let asked = s.asked.lock().unwrap()[0].clone();
    assert!(asked.starts_with("POST /hook?x=1 HTTP/1.1\r\n"), "{asked}");
    assert!(
        asked.contains(&format!("host: 127.0.0.1:{}\r\n", s.port)),
        "{asked}"
    );
    assert!(
        asked.contains("content-type: application/json\r\n")
            && asked.contains("user-agent: FasterMP\r\n"),
        "{asked}"
    );
    assert!(
        asked.contains("content-length: 7\r\n") && asked.ends_with("{\"a\":1}"),
        "{asked}"
    );
    assert_eq!(
        notes,
        [format!("network: first connection to 127.0.0.1:{}", s.port)]
    );
    // Once per resource and host.
    let (_, notes) = ask(
        &n,
        "panel",
        Method::GET,
        &format!("http://127.0.0.1:{}/", s.port),
        &[],
        "",
        &limits(),
    );
    assert!(notes.is_empty(), "{notes:?}");
}

// Small pieces written one after another (a head and then its body under
// TLS, two short WebSocket messages) must each leave at once. Held back
// until the other side confirms the piece before, the second waits for a
// confirmation that is itself held back: 40 ms on Linux, 200 on Windows.
#[test]
fn a_connection_sends_what_is_written_without_waiting() {
    let s = site(|_| reply("200 OK", &[], "ok"));
    let net = net(&[format!("127.0.0.1:{}", s.port)], &[]);
    let url = super::policy::url(
        &format!("http://127.0.0.1:{}/", s.port),
        &[super::policy::Scheme::Http],
    )
    .unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let tcp = rt.block_on(net.dial("r", &url, &mut Vec::new())).unwrap();
    assert!(tcp.nodelay().unwrap());
}

#[test]
fn a_chunked_reply_is_read_and_one_too_large_is_refused() {
    let s = site(|_| {
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n4\r\nwiki\r\n5\r\npedia\r\n0\r\n\r\n".to_vec()
    });
    let n = net(&[format!("127.0.0.1:{}", s.port)], &[]);
    let at = format!("http://127.0.0.1:{}/", s.port);
    assert_eq!(
        &ask(&n, "r", Method::GET, &at, &[], "", &limits())
            .0
            .unwrap()
            .body[..],
        b"wikipedia"
    );
    let small = Limits {
        response_bytes: 8,
        ..limits()
    };
    let e = ask(&n, "r", Method::GET, &at, &[], "", &small)
        .0
        .unwrap_err();
    assert!(e.contains("larger than 8 bytes"), "{e}");
}

#[test]
fn a_silent_host_is_given_up_at_the_timeout() {
    let port = silent();
    let n = net(&[format!("127.0.0.1:{port}")], &[]);
    let short = Limits {
        timeout: Duration::from_millis(300),
        ..limits()
    };
    let start = Instant::now();
    let e = ask(
        &n,
        "r",
        Method::GET,
        &format!("http://127.0.0.1:{port}/"),
        &[],
        "",
        &short,
    )
    .0
    .unwrap_err();
    assert!(e.contains("no answer within"), "{e}");
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn hosts_not_allowed_for_the_resource_are_refused_before_connecting_and_logged_once() {
    let s = site(|_| reply("200 OK", &[], "no"));
    let mine = format!("127.0.0.1:{}", s.port);
    let n = net(&[], &[("bridge", mine.clone())]);
    let at = format!("http://127.0.0.1:{}/", s.port);
    assert!(
        ask(&n, "bridge", Method::GET, &at, &[], "", &limits())
            .0
            .is_ok()
    );
    let (r, notes) = ask(&n, "other", Method::GET, &at, &[], "", &limits());
    assert!(r.unwrap_err().contains("not allowed for this resource"));
    assert_eq!(notes.len(), 1);
    assert!(
        notes[0].starts_with(&format!("network: refused: {mine} is not allowed")),
        "{notes:?}"
    );
    assert!(
        ask(&n, "other", Method::GET, &at, &[], "", &limits())
            .1
            .is_empty(),
        "logged once"
    );
    // `localhost` is its own entry, and so is another port.
    assert!(
        ask(
            &n,
            "bridge",
            Method::GET,
            &format!("http://localhost:{}/", s.port),
            &[],
            "",
            &limits()
        )
        .0
        .is_err()
    );
    assert_eq!(
        s.asked.lock().unwrap().len(),
        1,
        "a refused request never reaches the host"
    );
}

/// Two sites on this machine, both allowed. `first` sends `/same` on to
/// itself, `/cross` (307) and `/post` (303) to `other`, `/scheme` to itself
/// over https, `/away` to a port not allowed, and `/loop` to itself forever.
fn two_sites() -> (Site, Site, Net) {
    let other = site(|_| reply("200 OK", &[], "there"));
    let to = other.port;
    let first = site(move |req| {
        let path = req.split(' ').nth(1).unwrap_or("");
        let me = req
            .lines()
            .find_map(|l| l.strip_prefix("host: "))
            .unwrap_or("")
            .to_owned();
        match path {
            "/same" => reply("307 Temporary Redirect", &["Location: /kept"], ""),
            "/kept" => reply("200 OK", &[], "kept"),
            "/loop" => reply("302 Found", &["Location: /loop"], ""),
            "/away" => reply("302 Found", &["Location: http://127.0.0.1:1/"], ""),
            "/scheme" => reply("302 Found", &[&format!("Location: https://{me}/")], ""),
            "/cross" => reply(
                "307 Temporary Redirect",
                &[&format!("Location: http://127.0.0.1:{to}/there")],
                "",
            ),
            _ => reply(
                "303 See Other",
                &[&format!("Location: http://127.0.0.1:{to}/there")],
                "",
            ),
        }
    });
    let n = net(
        &[
            format!("127.0.0.1:{}", first.port),
            format!("127.0.0.1:{to}"),
        ],
        &[],
    );
    (first, other, n)
}

const SECRET: [(&str, &str); 3] = [
    ("authorization", "Bot secret"),
    ("cookie", "a=b"),
    ("x-other", "stays"),
];

#[test]
fn redirects_stay_on_the_same_origin_unless_the_script_says_follow() {
    let (first, other, n) = two_sites();
    let base = format!("http://127.0.0.1:{}", first.port);
    let to = other.port;

    // 307 on the same origin: the method, the body and the secrets stay.
    let r = ask(
        &n,
        "r",
        Method::POST,
        &format!("{base}/same"),
        &SECRET,
        "data",
        &limits(),
    )
    .0
    .unwrap();
    assert_eq!(&r.body[..], b"kept");
    let kept = first.asked.lock().unwrap().last().unwrap().clone();
    assert!(
        kept.starts_with("POST /kept ")
            && kept.contains("authorization: Bot secret")
            && kept.ends_with("data"),
        "{kept}"
    );

    // To another origin: not followed, the redirect is the reply, said once.
    for (path, status) in [("/cross", 307), ("/post", 303)] {
        let (r, notes) = ask(
            &n,
            "r",
            Method::POST,
            &format!("{base}{path}"),
            &SECRET,
            "data",
            &limits(),
        );
        let r = r.unwrap();
        assert_eq!(r.status, status);
        assert_eq!(
            header(&r, "location"),
            Some(format!("http://127.0.0.1:{to}/there").as_str())
        );
        if path == "/cross" {
            assert_eq!(
                notes,
                [format!(
                    "network: a redirect from http://127.0.0.1:{} to http://127.0.0.1:{to} was not followed: another origin needs redirect = \"follow\"",
                    first.port
                ),]
            );
        } else {
            assert!(notes.is_empty(), "{notes:?}");
        }
    }
    assert!(
        other.asked.lock().unwrap().is_empty(),
        "the other site is never asked"
    );

    // The same host and port over https is another origin too.
    let r = ask(
        &n,
        "r",
        Method::GET,
        &format!("{base}/scheme"),
        &[],
        "",
        &limits(),
    )
    .0
    .unwrap();
    assert_eq!(r.status, 302);

    // `manual`: not even the same origin.
    let mut req = request(Method::POST, &format!("{base}/same"), &[], "data");
    req.redirect = Redirect::Manual;
    let r = perform(&n, "r", req, &limits()).0.unwrap();
    assert_eq!((r.status, header(&r, "location")), (307, Some("/kept")));

    let e = ask(
        &n,
        "r",
        Method::GET,
        &format!("{base}/loop"),
        &[],
        "",
        &limits(),
    )
    .0
    .unwrap_err();
    assert!(e.contains("more than 5 redirects"), "{e}");
}

#[test]
fn with_follow_a_redirect_goes_to_another_allowed_origin_without_what_proves_who_we_are() {
    let (first, other, n) = two_sites();
    let base = format!("http://127.0.0.1:{}", first.port);
    let follow = |path: &str| {
        let mut req = request(Method::POST, &format!("{base}{path}"), &SECRET, "data");
        req.redirect = Redirect::Follow;
        perform(&n, "r", req, &limits()).0
    };

    // 303: a GET without the body.
    assert_eq!(&follow("/post").unwrap().body[..], b"there");
    let there = other.asked.lock().unwrap()[0].clone();
    assert!(there.starts_with("GET /there "), "{there}");
    assert!(
        !there.contains("authorization") && !there.contains("cookie") && !there.contains("data"),
        "{there}"
    );
    assert!(there.contains("x-other: stays"), "{there}");

    // 307: the method and the body go on, the secrets don't.
    assert_eq!(&follow("/cross").unwrap().body[..], b"there");
    let there = other.asked.lock().unwrap()[1].clone();
    assert!(
        there.starts_with("POST /there ") && there.ends_with("data"),
        "{there}"
    );
    assert!(
        !there.contains("authorization") && !there.contains("cookie"),
        "{there}"
    );

    // Each hop is checked.
    let e = follow("/away").unwrap_err();
    assert!(e.contains("127.0.0.1:1 is not allowed"), "{e}");
}

#[test]
fn a_public_host_never_redirects_into_the_servers_own_network() {
    let url = |u: &str| policy::url(u, &[Scheme::Http, Scheme::Https]).unwrap();
    let public = url("https://api.example.com/a");
    let local = url("http://127.0.0.1:3001/admin");
    for mode in [Redirect::SameOrigin, Redirect::Follow] {
        let e = mode.takes(&public, &local).unwrap_err();
        assert!(
            e.contains("api.example.com:443") && e.contains("127.0.0.1:3001"),
            "{e}"
        );
    }
    assert_eq!(Redirect::Manual.takes(&public, &local), Ok(false));
    // Local to local, and public to public, are the script's choice.
    let other_local = url("http://127.0.0.1:3002/");
    let other_public = url("https://cdn.example.com/");
    assert_eq!(Redirect::Follow.takes(&local, &other_local), Ok(true));
    assert_eq!(Redirect::Follow.takes(&public, &other_public), Ok(true));
    assert_eq!(
        Redirect::SameOrigin.takes(&public, &other_public),
        Ok(false)
    );
    assert_eq!(
        Redirect::SameOrigin.takes(&public, &url("https://api.example.com/b")),
        Ok(true)
    );
}

/// A TLS server's setup for `localhost`, and the authority its certificate
/// needs.
pub(super) fn localhost_cert() -> (Arc<rustls::ServerConfig>, rustls::RootCertStore) {
    let made = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
    let cert = made.cert.der().clone();
    let key = rustls::pki_types::PrivateKeyDer::try_from(made.signing_key.serialize_der()).unwrap();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![cert.clone()], key)
    .unwrap();
    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert).unwrap();
    (Arc::new(config), roots)
}

/// An HTTPS server for `localhost`, and the authority its certificate needs.
fn tls_site() -> (u16, rustls::RootCertStore) {
    let (config, roots) = localhost_cert();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut tcp) = stream else { break };
            let Ok(mut conn) = rustls::ServerConnection::new(config.clone()) else {
                continue;
            };
            let mut tls = rustls::Stream::new(&mut conn, &mut tcp);
            let mut buf = [0; 4096];
            if tls.read(&mut buf).is_ok() {
                let _ = tls.write_all(&reply("200 OK", &[], "secret"));
                let _ = tls.flush();
            }
        }
    });
    (port, roots)
}

#[test]
fn https_checks_the_certificate() {
    let (port, roots) = tls_site();
    let entry = format!("localhost:{port}");
    let at = format!("https://localhost:{port}/");
    let trusted = Net::new(
        Policy::new(&[entry.clone()], &BTreeMap::new()).unwrap(),
        roots,
    );
    let r = ask(&trusted, "r", Method::GET, &at, &[], "", &limits())
        .0
        .unwrap();
    assert_eq!(&r.body[..], b"secret");
    // The public authorities never signed it.
    let e = ask(
        &net(&[entry], &[]),
        "r",
        Method::GET,
        &at,
        &[],
        "",
        &limits(),
    )
    .0
    .unwrap_err();
    assert!(e.contains("TLS"), "{e}");
}

// The scripts' side -------------------------------------------------------

pub(super) fn vm(name: &str) -> Vm {
    Vm::new(name, VmLimits::SERVER, |_| {}).unwrap()
}

/// Pumps until `got` is set or a second passed; returns it and the log lines.
fn wait(vm: &Vm, session: &super::Session) -> (Json, Vec<String>) {
    let start = Instant::now();
    let mut lines = Vec::new();
    while start.elapsed() < Duration::from_secs(5) {
        lines.extend(session.pump_until(vm, Instant::now() + Duration::from_millis(5)));
        let got = vm.eval("return got").unwrap();
        if got != Json::Null {
            return (got, lines);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    (Json::Null, lines)
}

const KEEP: &str = "function(s, b, h, e) got = { s = s, b = b, h = h, e = e } end";

pub(super) fn engine(settings: Settings) -> Engine {
    let policy = settings.policy().unwrap();
    Engine::with(settings, Net::new(policy, http::tls_roots())).unwrap()
}

#[test]
fn without_network_a_request_gets_status_0_in_a_later_tick() {
    let vm = vm("panel");
    let session = Engine::default().bind(&vm).unwrap();
    vm.load(
        "s",
        &format!("http.request('https://discord.com/api', {KEEP})"),
    )
    .unwrap();
    assert_eq!(
        vm.eval("return got").unwrap(),
        Json::Null,
        "never during the call"
    );
    let (got, _) = wait(&vm, &session);
    assert_eq!(
        got,
        json!({"s": 0, "h": {}, "e": "network off: server.toml has no [network]"})
    );
    assert!(
        vm.load("t", "http.request('https://discord.com/api')")
            .unwrap_err()
            .contains("give a callback")
    );
    // A loop that never yields is stopped in the script, not in memory.
    let e = vm
        .load(
            "u",
            "for i = 1, 300 do http.request('https://discord.com/', function() end) end",
        )
        .unwrap_err();
    assert!(e.contains("256 callbacks are waiting already"), "{e}");
}

#[test]
fn a_script_gets_a_redirect_to_another_origin_as_its_reply_unless_it_says_follow() {
    let (first, other, _) = two_sites();
    let vm = vm("panel");
    let settings = Settings {
        allow: vec![
            format!("127.0.0.1:{}", first.port),
            format!("127.0.0.1:{}", other.port),
        ],
        ..Settings::default()
    };
    let session = engine(settings).bind(&vm).unwrap();
    let at = format!("http://127.0.0.1:{}/cross", first.port);
    vm.load(
        "s",
        &format!("http.request({{ url = '{at}', method = 'POST', body = 'x' }}, {KEEP})"),
    )
    .unwrap();
    let (got, _) = wait(&vm, &session);
    assert_eq!(got["s"], json!(307), "{got}");
    assert!(other.asked.lock().unwrap().is_empty());
    vm.load(
        "s",
        &format!("got = nil; http.request({{ url = '{at}', method = 'POST', body = 'x', redirect = 'follow' }}, {KEEP})"),
    )
    .unwrap();
    let (got, _) = wait(&vm, &session);
    assert_eq!(
        (&got["s"], &got["b"]),
        (&json!(200), &json!("there")),
        "{got}"
    );
}

#[test]
fn a_script_posts_and_its_callback_gets_status_body_and_headers() {
    let s = site(|_| reply("200 OK", &["Content-Type: text/plain"], "fine"));
    let vm = vm("bridge");
    let settings = Settings {
        resources: BTreeMap::from([("bridge".into(), vec![format!("127.0.0.1:{}", s.port)])]),
        ..Settings::default()
    };
    let session = engine(settings).bind(&vm).unwrap();
    vm.load(
        "s",
        &format!(
            "http.request({{ method = 'post', url = 'http://127.0.0.1:{}/in', headers = {{ ['X-Key'] = 'k', Host = 'evil', ['Content-Length'] = 99 }}, body = 'hello' }}, {KEEP})",
            s.port
        ),
    )
    .unwrap();
    let (got, lines) = wait(&vm, &session);
    assert_eq!(
        got,
        json!({"s": 200, "b": "fine", "h": {"content-type": "text/plain", "content-length": "4", "connection": "close"}})
    );
    assert_eq!(
        lines,
        [format!("network: first connection to 127.0.0.1:{}", s.port)]
    );
    let asked = s.asked.lock().unwrap()[0].clone();
    assert!(
        asked.starts_with("POST /in ") && asked.contains("x-key: k") && asked.ends_with("hello"),
        "{asked}"
    );
    assert!(
        asked.contains(&format!("host: 127.0.0.1:{}", s.port))
            && asked.contains("content-length: 5"),
        "framing is ours: {asked}"
    );
}

#[test]
fn refusals_bad_options_and_limits_come_back_as_status_0() {
    let port = silent();
    let vm = vm("panel");
    let settings = Settings {
        allow: vec![format!("127.0.0.1:{port}")],
        open: 1,
        local_per_second: 1000,
        request_bytes: 1024,
        ..Settings::default()
    };
    let session = engine(settings).bind(&vm).unwrap();
    for (call, why) in [
        ("http.request('http://127.0.0.1:1/', cb)", "not allowed"),
        (
            "http.request('http://discord.com/', cb)",
            "public hosts need https://",
        ),
        ("http.request('ftp://x/', cb)", "http:// or https://"),
        (
            "http.request({ url = 'http://127.0.0.1:1/', method = 'CONNECT' }, cb)",
            "not a method",
        ),
        (
            "http.request({ url = 'http://127.0.0.1:1/', headers = { a = 'x\\r\\nb: y' } }, cb)",
            "line break",
        ),
        (
            "http.request({ url = 'http://127.0.0.1:1/', body = string.rep('a', 2000) }, cb)",
            "larger than 1024",
        ),
        (
            "http.request({ url = 'http://127.0.0.1:1/', body = {} }, cb)",
            "must be a string",
        ),
        (
            "http.request({ url = 'http://127.0.0.1:1/', redirect = 'always' }, cb)",
            "redirect is same-origin, follow or manual",
        ),
        ("http.request(5, cb)", "give a url"),
    ] {
        vm.load("s", &format!("got = nil; local cb = {KEEP}; {call}"))
            .unwrap();
        let (got, _) = wait(&vm, &session);
        assert_eq!(got["s"], json!(0), "{call}");
        assert!(
            got["e"].as_str().unwrap_or_default().contains(why),
            "{call}: {got}"
        );
    }
    // One open at a time: the second waits for the first, and is not
    // refused.
    let at = format!("http://127.0.0.1:{port}/");
    vm.load(
        "s",
        &format!("got = nil; http.request('{at}', function() end); http.request('{at}', {KEEP})"),
    )
    .unwrap();
    session.pump_until(&vm, Instant::now() + Duration::from_millis(50));
    assert_eq!(vm.eval("return got").unwrap(), Json::Null);
    // Calling it off: no callback comes.
    session.stop();
    vm.load("s", "got = nil").unwrap();
    assert_eq!(
        session.pump_until(&vm, Instant::now() + Duration::from_millis(50)),
        Vec::<String>::new()
    );
}

/// Small limits, and `queued_bytes` the least they allow: the connections
/// of 4 requests, a socket, and the largest reply.
pub(super) fn tight(allow: Vec<String>) -> Settings {
    let mut s = Settings {
        allow,
        open: 4,
        sockets: 1,
        message_bytes: 16 << 10,
        request_bytes: 64 << 10,
        response_bytes: 1 << 20,
        ..Settings::default()
    };
    s.queued_bytes = s.need(s.open, s.sockets);
    s
}

/// Waits up to 5 s until what `session` holds (the resource's bytes and
/// the server's) passes `ok`, and returns it as it last was. The network
/// has its own thread: how soon it got there depends on the machine, so a
/// test waits for it rather than for a fixed time.
pub(super) fn held_once(
    session: &super::Session,
    ok: impl Fn(usize, usize) -> bool,
) -> (usize, usize) {
    let start = Instant::now();
    loop {
        let (own, all) = session.held();
        if ok(own, all) || start.elapsed() >= Duration::from_secs(5) {
            return (own, all);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Pumps until the script's `got` has `n` entries or 5 s passed.
fn until_got(vm: &Vm, session: &super::Session, n: usize) -> Json {
    let start = Instant::now();
    while vm.eval("return #got").unwrap() != json!(n) && start.elapsed() < Duration::from_secs(5) {
        session.pump_until(vm, Instant::now() + Duration::from_millis(5));
        std::thread::sleep(Duration::from_millis(5));
    }
    vm.eval("return got").unwrap()
}

#[test]
fn replies_wait_for_room_in_the_byte_budget_and_none_is_lost() {
    let s = site(|_| reply("200 OK", &[], &"x".repeat(1_000_000)));
    let vm = vm("r");
    let session = engine(tight(vec![format!("127.0.0.1:{}", s.port)]))
        .bind(&vm)
        .unwrap();
    vm.load(
        "s",
        &format!(
            "got = {{}}
            for i = 1, 4 do
                http.request('http://127.0.0.1:{}/', function(s, b) table.insert(got, s .. ':' .. #b) end)
            end",
            s.port
        ),
    )
    .unwrap();
    // Nobody pumps. With four connections open there is room for two
    // replies: the others wait until a connection is gone.
    // Once all are read: each counted as it waits for its script, and no
    // connection left.
    let (own, all) = held_once(&session, |own, _| (4_000_000..4_010_000).contains(&own));
    assert!((4_000_000..4_010_000).contains(&own), "{own}");
    assert_eq!(all, own);
    assert_eq!(
        until_got(&vm, &session, 4),
        json!(["200:1000000", "200:1000000", "200:1000000", "200:1000000"])
    );
    assert_eq!(session.held(), (0, 0), "handed over, given back");
}

#[test]
fn a_reply_that_does_not_fit_waits_until_the_script_takes_one() {
    let s = site(|_| reply("200 OK", &[], &"x".repeat(4_000_000)));
    let vm = vm("r");
    let mut settings = tight(vec![format!("127.0.0.1:{}", s.port)]);
    settings.response_bytes = 4 << 20;
    // The least for these limits: with the other connections open, room
    // for one such reply.
    settings.queued_bytes = settings.need(settings.open, settings.sockets);
    let budget = settings.queued_bytes;
    let session = engine(settings).bind(&vm).unwrap();
    vm.load(
        "s",
        &format!(
            "got = {{}}
            for i = 1, 4 do
                http.request('http://127.0.0.1:{}/', function(s, b) table.insert(got, s .. ':' .. #b) end)
            end",
            s.port
        ),
    )
    .unwrap();
    // Nobody pumps: one is read and waits for the script. The others wait
    // for room, for as long as nobody does; the first in line is given what
    // is free in the meantime, so all of the budget shows as held.
    std::thread::sleep(Duration::from_millis(700));
    for _ in 0..2 {
        assert_eq!(session.held().0, budget);
        assert_eq!(vm.eval("return #got").unwrap(), json!(0));
        std::thread::sleep(Duration::from_millis(200));
    }
    assert_eq!(
        until_got(&vm, &session, 4),
        json!(["200:4000000", "200:4000000", "200:4000000", "200:4000000"])
    );
    assert_eq!(session.held(), (0, 0));
}

#[test]
fn requests_that_fill_the_byte_budget_still_get_their_replies() {
    let s = site(|_| reply("200 OK", &[], &"x".repeat(200_000)));
    let vm = vm("r");
    let session = engine(tight(vec![format!("127.0.0.1:{}", s.port)]))
        .bind(&vm)
        .unwrap();
    // Four bodies of 60000 bytes and their connections are counted while
    // they are sent. Each lets go of its request before it waits for room
    // for its reply.
    vm.load(
        "s",
        &format!(
            "got = {{}}
            for i = 1, 4 do
                http.request({{ url = 'http://127.0.0.1:{}/', method = 'POST', body = string.rep('b', 60000) }},
                    function(s, b, h, e) table.insert(got, s .. ':' .. tostring(e)) end)
            end",
            s.port
        ),
    )
    .unwrap();
    assert_eq!(
        until_got(&vm, &session, 4),
        json!(["200:nil", "200:nil", "200:nil", "200:nil"])
    );
}

#[test]
fn reply_headers_count_in_the_byte_budget() {
    let big = format!("X-Big: {}", "h".repeat(30_000));
    let s = site(move |_| reply("200 OK", &[&big], "ok"));
    let vm = vm("r");
    let session = engine(tight(vec![format!("127.0.0.1:{}", s.port)]))
        .bind(&vm)
        .unwrap();
    vm.load(
        "s",
        &format!(
            "got = {{}}
            http.request('http://127.0.0.1:{}/', function(s, b, h) table.insert(got, #h['x-big']) end)",
            s.port
        ),
    )
    .unwrap();
    // Nobody pumps: the reply waits for its script, headers and all.
    let (own, _) = held_once(&session, |own, _| own >= 30_000);
    assert!(own >= 30_000, "{own}");
    assert_eq!(until_got(&vm, &session, 1), json!([30000]));
    assert_eq!(session.held(), (0, 0));
}

#[test]
fn what_a_script_gives_is_refused_before_it_is_copied_or_kept() {
    let port = silent();
    let vm = vm("r");
    let settings = Settings {
        allow: vec![format!("127.0.0.1:{port}")],
        local_per_second: 1000,
        ..Settings::default()
    };
    let session = engine(settings).bind(&vm).unwrap();
    for (call, why, most) in [
        // Headers have a limit of their own, below request_bytes.
        (
            "headers = { a = string.rep('x', 70000) }",
            "http.request: the headers are larger than 65536 bytes",
            100,
        ),
        // An error keeps a few words of the script's own text, never all.
        ("method = string.rep('M', 100000)", "is not a method", 200),
        (
            "headers = { [string.rep('n', 50000) .. '('] = 'x' }",
            "is not a header name",
            200,
        ),
        ("redirect = string.rep('r', 100000)", "redirect is", 200),
    ] {
        vm.load(
            "s",
            &format!(
                "got = nil http.request({{ url = 'http://127.0.0.1:{port}/', {call} }}, {KEEP})"
            ),
        )
        .unwrap();
        let (got, _) = wait(&vm, &session);
        let e = got["e"].as_str().unwrap();
        assert!(e.contains(why) && e.len() < most, "{call}: {e}");
        assert_eq!(session.held(), (0, 0), "{call}");
    }
}

#[test]
fn a_request_body_stays_counted_while_its_connection_holds_it() {
    // Answers before it has read the body, never reads it, and stops half
    // way through its own: the connection keeps the request's body.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let _ = stream.read(&mut [0; 1024]);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nhalf");
            held.push(stream);
        }
    });
    const BODY: usize = 24 << 20;
    let vm = vm("r");
    let settings = Settings {
        allow: vec![format!("127.0.0.1:{port}")],
        request_bytes: 32 << 20,
        queued_bytes: 64 << 20,
        ..Settings::default()
    };
    let session = engine(settings).bind(&vm).unwrap();
    vm.load(
        "s",
        &format!(
            "http.request({{ url = 'http://127.0.0.1:{port}/', method = 'POST', body = string.rep('b', {BODY}) }},
                function() end)"
        ),
    )
    .unwrap();
    // More than the two ends' socket buffers take: most of it can't be sent.
    let (own, all) = held_once(&session, |own, all| own >= BODY && all >= BODY);
    assert!(own >= BODY && all >= BODY, "{own} {all}");
    session.stop();
    let start = Instant::now();
    while session.held() != (0, 0) && start.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(session.held(), (0, 0), "stopping gives everything back");
}

/// A host that answers at once with 1000000 bytes and never reads the
/// request's body.
fn early() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let _ = stream.read(&mut [0; 1024]);
            let _ = stream.write_all(&reply("200 OK", &[], &"e".repeat(1_000_000)));
            held.push(stream);
        }
    });
    port
}

const EARLY_BODY: usize = 6 << 20;

fn early_settings(allow: Vec<String>) -> Settings {
    Settings {
        request_bytes: 8 << 20,
        ..tight(allow)
    }
}

fn post_early(vm: &Vm, port: u16) {
    vm.load(
        "early",
        &format!(
            "http.request({{ url = 'http://127.0.0.1:{port}/', method = 'POST', body = string.rep('b', {EARLY_BODY}) }},
                function(s, b, h, e) table.insert(got, s .. ':' .. (b and #b or tostring(e))) end)"
        ),
    )
    .unwrap();
}

#[test]
fn a_host_that_answers_before_it_took_the_body_gets_its_reply_read() {
    let port = early();
    let vm = vm("r");
    let mut settings = early_settings(vec![format!("127.0.0.1:{port}")]);
    settings.queued_bytes = 16 << 20;
    let session = engine(settings).bind(&vm).unwrap();
    vm.load("s", "got = {}").unwrap();
    post_early(&vm, port);
    assert_eq!(until_got(&vm, &session, 1), json!(["200:1000000"]));
    assert_eq!(session.held(), (0, 0));
}

#[test]
fn a_host_that_answers_early_waits_for_room_like_any_other() {
    let s = site(|_| reply("200 OK", &[], &"x".repeat(1_000_000)));
    let port = early();
    let vm = vm("r");
    let mut settings = early_settings(vec![
        format!("127.0.0.1:{}", s.port),
        format!("127.0.0.1:{port}"),
    ]);
    // Three replies waiting for the script, the request with its body and
    // its connection, and half a reply more: the fourth reply does not fit
    // while its request's body is there.
    settings.queued_bytes = 3 * 1_000_200 + super::LINK + super::LINE + EARLY_BODY + 500_000;
    let session = engine(settings).bind(&vm).unwrap();
    vm.load(
        "s",
        &format!(
            "got = {{}}
            for i = 1, 3 do
                http.request('http://127.0.0.1:{}/', function(s, b) table.insert(got, s .. ':' .. #b) end)
            end",
            s.port
        ),
    )
    .unwrap();
    // Nobody pumps: the three are read and wait, their connections gone.
    let start = Instant::now();
    while !(3_000_000..3_001_000).contains(&session.held().0)
        && start.elapsed() < Duration::from_secs(5)
    {
        std::thread::sleep(Duration::from_millis(5));
    }
    post_early(&vm, port);
    // Still nobody pumps. The body is let go, and the reply fits.
    let start = Instant::now();
    while !(4_000_000..4_002_000).contains(&session.held().0)
        && start.elapsed() < Duration::from_secs(5)
    {
        std::thread::sleep(Duration::from_millis(5));
    }
    let (own, _) = session.held();
    assert!((4_000_000..4_002_000).contains(&own), "{own}");
    assert_eq!(
        until_got(&vm, &session, 4),
        json!(["200:1000000", "200:1000000", "200:1000000", "200:1000000"])
    );
    assert_eq!(session.held(), (0, 0));
}

#[test]
fn a_reply_without_a_length_counts_what_it_holds_once_read() {
    let s = site(|_| {
        let mut out = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        for _ in 0..50 {
            out.extend_from_slice(format!("64\r\n{}\r\n", "x".repeat(100)).as_bytes());
        }
        out.extend_from_slice(b"0\r\n\r\n");
        out
    });
    let vm = vm("r");
    let session = engine(tight(vec![format!("127.0.0.1:{}", s.port)]))
        .bind(&vm)
        .unwrap();
    vm.load(
        "s",
        &format!(
            "got = {{}}
            http.request('http://127.0.0.1:{}/', function(s, b) table.insert(got, #b) end)",
            s.port
        ),
    )
    .unwrap();
    // Nobody pumps. Room for `response_bytes` was taken to read it; what
    // waits for the script is its 5000 bytes and a header.
    let (own, _) = held_once(&session, |own, _| (5000..5200).contains(&own));
    assert!((5000..5200).contains(&own), "{own}");
    assert_eq!(until_got(&vm, &session, 1), json!([5000]));
    assert_eq!(session.held(), (0, 0));
}

#[test]
fn reply_headers_are_counted_as_the_script_gets_them() {
    // 40000 bytes that are not UTF-8: three bytes each for the script.
    let s = site(|_| {
        let mut out =
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\nX-Raw: ".to_vec();
        out.extend(std::iter::repeat_n(0xFF, 40_000));
        out.extend_from_slice(b"\r\n\r\nok");
        out
    });
    let vm = vm("r");
    let session = engine(tight(vec![format!("127.0.0.1:{}", s.port)]))
        .bind(&vm)
        .unwrap();
    vm.load(
        "s",
        &format!(
            "got = {{}}
            http.request('http://127.0.0.1:{}/', function(s, b, h) table.insert(got, #h['x-raw']) end)",
            s.port
        ),
    )
    .unwrap();
    // Nobody pumps: the reply waits for its script.
    let (own, _) = held_once(&session, |own, _| own >= 120_000);
    assert!(own >= 120_000, "{own}");
    assert_eq!(until_got(&vm, &session, 1), json!([120000]));
    assert_eq!(session.held(), (0, 0));
}

#[test]
fn a_resource_starts_at_most_per_second_requests_a_second() {
    let port = silent();
    let vm = vm("panel");
    let settings = Settings {
        allow: vec![format!("127.0.0.1:{port}")],
        local_per_second: 2,
        ..Settings::default()
    };
    let session = engine(settings).bind(&vm).unwrap();
    let at = format!("http://127.0.0.1:{port}/");
    vm.load(
        "s",
        &format!("for i = 1, 3 do http.request('{at}', {KEEP}) end"),
    )
    .unwrap();
    let (got, _) = wait(&vm, &session);
    assert!(
        got["e"]
            .as_str()
            .unwrap()
            .contains("rate limited: more than 2 requests a second ([network] local_per_second)"),
        "{got}"
    );
}

#[test]
fn the_servers_own_network_and_other_hosts_each_have_their_rate() {
    let s = site(|_| reply("200 OK", &[], "ok"));
    let vm = vm("r");
    let settings = Settings {
        allow: vec![format!("127.0.0.1:{}", s.port)],
        per_second: 2,
        local_per_second: 5,
        ..Settings::default()
    };
    let session = engine(settings).bind(&vm).unwrap();
    // Four to a public host (not allowed, so nothing leaves), seven to the
    // local one: neither takes from the other's rate.
    vm.load(
        "s",
        &format!(
            "there, here = {{}}, {{}}
            for i = 1, 4 do
                http.request('https://elsewhere.example/', function(s, b, h, e) table.insert(there, e) end)
            end
            for i = 1, 7 do
                http.request('http://127.0.0.1:{}/', function(s, b, h, e) table.insert(here, e or 'ok') end)
            end",
            s.port
        ),
    )
    .unwrap();
    let start = Instant::now();
    let list = |name: &str| match vm.eval(&format!("return {name}")).unwrap() {
        Json::Array(a) => a.iter().map(|v| v.as_str().unwrap().to_owned()).collect(),
        _ => Vec::<String>::new(),
    };
    while list("there").len() + list("here").len() < 11 && start.elapsed() < Duration::from_secs(5)
    {
        session.pump_until(&vm, Instant::now() + Duration::from_millis(5));
        std::thread::sleep(Duration::from_millis(5));
    }
    let limited = |all: &[String], what: &str| all.iter().filter(|e| e.contains(what)).count();
    let (there, here) = (list("there"), list("here"));
    assert_eq!(there.len(), 4, "{there:?}");
    assert_eq!(
        limited(
            &there,
            "more than 2 requests a second ([network] per_second)"
        ),
        2,
        "{there:?}"
    );
    assert_eq!(limited(&here, "ok"), 5, "{here:?}");
    assert_eq!(
        limited(
            &here,
            "more than 5 requests a second ([network] local_per_second)"
        ),
        2,
        "{here:?}"
    );
}

/// A site that answers `ok`, and a resource free to ask it `open` at once.
fn asking(open: usize) -> (Site, Settings) {
    let s = site(|_| reply("200 OK", &[], "ok"));
    let settings = Settings {
        allow: vec![format!("127.0.0.1:{}", s.port)],
        open,
        local_per_second: 1000,
        queued_bytes: 128 << 20,
        ..Settings::default()
    };
    (s, settings)
}

/// `got` is every callback's status, in the order they ran.
const STATUS: &str = "got = {} function note(s) table.insert(got, s) end";

fn statuses(vm: &Vm) -> Vec<u64> {
    match vm.eval("return got").unwrap() {
        Json::Array(a) => a.iter().map(|v| v.as_u64().unwrap()).collect(),
        _ => Vec::new(),
    }
}

/// Counts what `engine` says is ready for a script. The function it gives
/// waits until `n` were: an answer is ready when the engine says so, not
/// when the site was asked.
fn ready(engine: &Engine) -> impl Fn(usize) + use<> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    engine.wake().set(move || {
        seen.fetch_add(1, Ordering::SeqCst);
    });
    move |n| {
        let start = Instant::now();
        while count.load(Ordering::SeqCst) < n && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(count.load(Ordering::SeqCst) >= n, "{n} ready");
    }
}

#[test]
fn every_answer_that_is_ready_is_delivered_while_there_is_time() {
    let (s, settings) = asking(64);
    let vm = vm("r");
    let engine = engine(settings);
    let ready = ready(&engine);
    let session = engine.bind(&vm).unwrap();
    vm.load(
        "s",
        &format!(
            "{STATUS} for i = 1, 40 do http.request('http://127.0.0.1:{}/', note) end",
            s.port
        ),
    )
    .unwrap();
    // All forty are in; nobody pumped.
    ready(40);
    // One turn with time enough for all of them: no count cuts it short.
    session.pump_until(&vm, Instant::now() + Duration::from_millis(500));
    assert_eq!(statuses(&vm), vec![200; 40]);
}

#[test]
fn an_answer_that_waits_for_its_callback_is_not_an_open_request() {
    let (s, settings) = asking(1);
    let vm = vm("r");
    let engine = engine(settings);
    let ready = ready(&engine);
    let session = engine.bind(&vm).unwrap();
    let ask = format!("http.request('http://127.0.0.1:{}/', note)", s.port);
    vm.load("s", &format!("{STATUS} {ask}")).unwrap();
    // Answered, and its callback has not run: the connection is gone, so
    // the next request is not one too many.
    ready(1);
    vm.load("again", &ask).unwrap();
    let start = Instant::now();
    while statuses(&vm).len() < 2 && start.elapsed() < Duration::from_secs(5) {
        session.pump_until(&vm, Instant::now() + Duration::from_millis(5));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(statuses(&vm), [200, 200]);
}

#[test]
fn a_hundred_refusals_hold_back_an_answer_that_is_ready_by_one_at_most() {
    let (s, settings) = asking(1);
    let vm = vm("r");
    let engine = engine(settings);
    let ready = ready(&engine);
    let session = engine.bind(&vm).unwrap();
    // A hundred refusals (a method that is never sent), then a request that
    // is answered.
    vm.load(
        "s",
        &format!(
            "{STATUS}
            local at = 'http://127.0.0.1:{}/'
            for i = 1, 100 do http.request({{ url = at, method = 'CONNECT' }}, note) end
            http.request(at, note)",
            s.port
        ),
    )
    .unwrap();
    // A hundred refusals and the answer.
    ready(101);
    session.pump_until(&vm, Instant::now() + Duration::from_millis(500));
    let got = statuses(&vm);
    assert_eq!(got.len(), 101, "{got:?}");
    assert!(got[..2].contains(&200), "the answer in its turn: {got:?}");
    assert_eq!(got.iter().filter(|s| **s == 0).count(), 100, "{got:?}");
}

#[test]
fn answers_messages_and_refusals_take_turns_when_all_have_work() {
    let (s, mut settings) = asking(8);
    let p = super::ws_tests::peer(None);
    settings.allow.push(format!("127.0.0.1:{}", p.port));
    let vm = vm("r");
    let engine = engine(settings);
    let ready = ready(&engine);
    let session = engine.bind(&vm).unwrap();
    // A socket with 200 messages, eight answers, and one refusal asked
    // last. 1 is the socket's open or a message, 200 an answer, 0 the
    // refusal.
    vm.load(
        "s",
        &format!(
            "{STATUS}
            ws.connect('ws://127.0.0.1:{}/many', {{ open = function() note(1) end, message = function() note(1) end }})
            local at = 'http://127.0.0.1:{}/'
            for i = 1, 8 do http.request(at, note) end
            http.request({{ url = at, method = 'CONNECT' }}, note)",
            p.port, s.port
        ),
    )
    .unwrap();
    // Ready: each answer and the refusal said so once, and the socket once
    // for each of the 64 events its queue holds (its open and 63 messages).
    ready(8 + 1 + 64);
    // One turn with all three ready: each kind comes within the first
    // three, so none waits for the others to run dry.
    session.pump_until(&vm, Instant::now() + Duration::from_millis(500));
    let got = statuses(&vm);
    for kind in [0, 1, 200] {
        let at = got.iter().position(|s| *s == kind);
        assert!(at.is_some_and(|i| i < 3), "{kind} at {at:?}: {got:?}");
    }
    assert_eq!(got.iter().filter(|s| **s == 200).count(), 8, "{got:?}");
    assert_eq!(got.iter().filter(|s| **s == 0).count(), 1, "{got:?}");
}

#[test]
fn refusals_that_wait_do_not_keep_a_request_from_starting() {
    let (s, settings) = asking(1);
    let vm = vm("r");
    let session = engine(settings).bind(&vm).unwrap();
    // As many refusals as may wait, and nobody runs their callbacks. A
    // request that can start still does. One more refusal is the script's
    // error.
    let at = format!("http://127.0.0.1:{}/", s.port);
    vm.load(
        "s",
        &format!(
            "{STATUS}
            for i = 1, 256 do http.request({{ url = '{at}', method = 'CONNECT' }}, function() end) end
            http.request('{at}', note)"
        ),
    )
    .unwrap();
    let e = vm
        .load(
            "more",
            &format!("http.request({{ url = '{at}', method = 'CONNECT' }}, function() end)"),
        )
        .unwrap_err();
    assert!(e.contains("256 callbacks are waiting already"), "{e}");
    let start = Instant::now();
    while statuses(&vm).is_empty() && start.elapsed() < Duration::from_secs(5) {
        session.pump_until(&vm, Instant::now() + Duration::from_millis(5));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(statuses(&vm), [200]);
}

#[test]
fn a_refusal_earned_in_a_callback_comes_in_a_later_turn() {
    let (s, settings) = asking(1);
    let vm = vm("r");
    let session = engine(settings).bind(&vm).unwrap();
    // Each refusal asks again from its callback: never done.
    vm.load(
        "s",
        &format!(
            "{STATUS}
            local function again(s)
                note(s)
                http.request({{ url = 'http://127.0.0.1:{}/', method = 'CONNECT' }}, again)
            end
            for i = 1, 3 do again(0) end",
            s.port
        ),
    )
    .unwrap();
    assert_eq!(statuses(&vm).len(), 3);
    // One turn runs the three there are and comes back, with time left.
    let start = Instant::now();
    let (_, more, _) = session.pump(&vm, start + Duration::from_secs(2));
    assert!(
        !more && start.elapsed() < Duration::from_secs(1),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(statuses(&vm).len(), 6);
    session.pump(&vm, Instant::now() + Duration::from_secs(2));
    assert_eq!(statuses(&vm).len(), 9);
}

#[test]
fn the_engine_says_when_something_is_ready_for_a_script() {
    let (s, settings) = asking(4);
    let p = super::ws_tests::peer(None);
    let mut settings = settings;
    settings.allow.push(format!("127.0.0.1:{}", p.port));
    let engine = engine(settings);
    let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = woken.clone();
    engine.wake().set(move || {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    let seen = || woken.load(std::sync::atomic::Ordering::SeqCst);
    let until = |least: usize| {
        let start = Instant::now();
        while seen() < least && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(2));
        }
        seen()
    };
    let vm = vm("r");
    let session = engine.bind(&vm).unwrap();
    // A reply that came in: said once, without anybody asking.
    vm.load(
        "s",
        &format!(
            "{STATUS} http.request('http://127.0.0.1:{}/', note)",
            s.port
        ),
    )
    .unwrap();
    assert_eq!(until(1), 1);
    // A refusal is ready at once.
    vm.load(
        "refused",
        "http.request({ url = 'http://127.0.0.1:1/', method = 'CONNECT' }, note)",
    )
    .unwrap();
    assert_eq!(until(2), 2);
    session.pump_until(&vm, Instant::now() + Duration::from_millis(100));
    assert_eq!(statuses(&vm), [200, 0]);
    // A socket that opened, and a message on it.
    let before = seen();
    vm.load(
        "ws",
        &format!(
            "sock = ws.connect('ws://127.0.0.1:{}/echo', {{
                open = function() note(1) sock.send('hi') end,
                message = function() note(2) end,
            }})",
            p.port
        ),
    )
    .unwrap();
    assert!(until(before + 1) > before);
    // Counted before `open` runs and sends: the echo may be back at once.
    let before = seen();
    session.pump_until(&vm, Instant::now() + Duration::from_millis(100));
    assert!(until(before + 1) > before, "the echo");
    session.pump_until(&vm, Instant::now() + Duration::from_millis(100));
    assert_eq!(statuses(&vm), [200, 0, 1, 2]);
}

#[test]
fn busy_resources_share_the_time_and_an_idle_one_takes_none() {
    // One turn of 60 ms for three resources with thirty answers each,
    // whose callbacks work for about 1 ms: twenty each. A turn in which
    // fewer than fifty ran is one this machine took time from, and shows
    // nothing: then once more.
    for attempt in 1.. {
        let (s, settings) = asking(64);
        let engine = engine(settings);
        let ready = ready(&engine);
        let script = format!(
            "{STATUS}
            local function slow(s) local t = now() while now() - t < 0.001 do end note(s) end
            for i = 1, 30 do http.request('http://127.0.0.1:{}/', slow) end",
            s.port
        );
        let vms: Vec<Vm> = ["a", "b", "c", "idle"].iter().map(|n| vm(n)).collect();
        let sessions: Vec<_> = vms.iter().map(|vm| engine.bind(vm).unwrap()).collect();
        for vm in &vms[..3] {
            vm.load("s", &script).unwrap();
        }
        vms[3].load("s", STATUS).unwrap();
        // Every answer is in before anyone looks.
        ready(90);
        let all = || sessions.iter().zip(&vms).map(|(s, vm)| ("r", s, vm));
        let done = || -> Vec<usize> { vms.iter().map(|vm| statuses(vm).len()).collect() };
        let more = super::script::share(all(), Duration::from_millis(60)).more;
        assert!(more, "not all of it fits");
        let ran = done();
        let whole = ran.iter().sum::<usize>() >= 50;
        if !whole && attempt < 5 {
            continue;
        }
        // Each had its part: one after another, the first would have run
        // all thirty of its own and the last none.
        let least = if whole { 10 } else { 1 };
        assert!(ran[..3].iter().all(|n| (least..30).contains(n)), "{ran:?}");
        assert_eq!(ran[3], 0);
        // With all the time they need, nothing is left.
        let more = super::script::share(all(), Duration::from_secs(2)).more;
        assert!(!more);
        assert_eq!(done(), [30, 30, 30, 0]);
        break;
    }
}

/// The errors `http.request` gave its callbacks, in the order they ran;
/// "ok" for an answer.
const ERRORS: &str = "got = {} function note(s, b, h, e) table.insert(got, e or 'ok') end";

fn errors(vm: &Vm) -> Vec<String> {
    match vm.eval("return got").unwrap() {
        Json::Array(a) => a.iter().map(|v| v.as_str().unwrap().to_owned()).collect(),
        _ => Vec::new(),
    }
}

/// Pumps until `n` callbacks ran, 10 s at most.
fn until_ran(vm: &Vm, session: &super::Session, n: usize) -> Vec<String> {
    let start = Instant::now();
    while errors(vm).len() < n && start.elapsed() < Duration::from_secs(10) {
        session.pump_until(vm, Instant::now() + Duration::from_millis(5));
        std::thread::sleep(Duration::from_millis(2));
    }
    errors(vm)
}

#[test]
fn more_requests_than_may_be_open_wait_in_line_and_start_in_call_order() {
    // Sixty in one go with the default of 16 open: none is refused.
    let s = site(|_| reply("200 OK", &[], "ok"));
    let settings = Settings {
        allow: vec![format!("127.0.0.1:{}", s.port)],
        ..Settings::default()
    };
    let vm = vm("r");
    let session = engine(settings.clone()).bind(&vm).unwrap();
    vm.load(
        "s",
        &format!(
            "{ERRORS} for i = 1, 60 do http.request('http://127.0.0.1:{}/', note) end",
            s.port
        ),
    )
    .unwrap();
    assert_eq!(until_ran(&vm, &session, 60), vec!["ok"; 60]);
    // One at a time, they reach the host in the order they were called.
    let s = site(|_| reply("200 OK", &[], "ok"));
    let settings = Settings {
        allow: vec![format!("127.0.0.1:{}", s.port)],
        open: 1,
        ..settings
    };
    let vm = super::tests::vm("one");
    let session = engine(settings).bind(&vm).unwrap();
    vm.load(
        "s",
        &format!(
            "{ERRORS} for i = 1, 20 do http.request('http://127.0.0.1:{}/' .. i, note) end",
            s.port
        ),
    )
    .unwrap();
    assert_eq!(until_ran(&vm, &session, 20), vec!["ok"; 20]);
    let asked: Vec<String> = s
        .asked
        .lock()
        .unwrap()
        .iter()
        .map(|r| r.split(' ').nth(1).unwrap().to_owned())
        .collect();
    let order: Vec<String> = (1..=20).map(|i| format!("/{i}")).collect();
    assert_eq!(asked, order);
}

#[test]
fn a_request_that_waits_in_line_times_out_from_its_call() {
    // The host never answers, and one request may be open: the second
    // never gets to connect. Its time runs from the call all the same.
    let port = silent();
    let settings = Settings {
        allow: vec![format!("127.0.0.1:{port}")],
        open: 1,
        timeout_ms: 1000,
        ..Settings::default()
    };
    let vm = vm("r");
    let session = engine(settings).bind(&vm).unwrap();
    let start = Instant::now();
    vm.load(
        "s",
        &format!("{ERRORS} for i = 1, 2 do http.request('http://127.0.0.1:{port}/', note) end"),
    )
    .unwrap();
    let got = until_ran(&vm, &session, 2);
    let took = start.elapsed();
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(
        got.iter().any(|e| e.contains("no answer within 1 s")),
        "{got:?}"
    );
    assert!(
        got.iter()
            .any(|e| e.contains("no free connection within 1 s") && e.contains("([network] open)")),
        "{got:?}"
    );
    assert!(
        took >= Duration::from_millis(900) && took < Duration::from_millis(1800),
        "both after one second, not one after the other: {took:?}"
    );
}

#[test]
fn stopping_gives_back_what_waits_in_line() {
    let port = silent();
    let settings = Settings {
        allow: vec![format!("127.0.0.1:{port}")],
        open: 1,
        ..Settings::default()
    };
    let vm = vm("r");
    let session = engine(settings).bind(&vm).unwrap();
    vm.load(
        "s",
        &format!(
            "{ERRORS}
            local body = string.rep('x', 100000)
            for i = 1, 6 do
                http.request({{ url = 'http://127.0.0.1:{port}/', method = 'POST', body = body }}, note)
            end"
        ),
    )
    .unwrap();
    // A waiting request owns its body from the call: one connection with
    // its body, and five bodies that wait.
    let (own, all) = session.held();
    let least = super::LINK + 600_000;
    assert!(own >= least && all >= least, "{own} {all}");
    let (own, all) = session.waiting();
    assert!(
        (500_000..600_000).contains(&own) && own == all,
        "{own} {all}"
    );
    assert!(until_ran(&vm, &session, 0).is_empty());
    session.stop();
    let start = Instant::now();
    while session.held() != (0, 0) && start.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(session.held(), (0, 0), "stopping gives everything back");
    assert_eq!(session.waiting(), (0, 0), "and the line's bytes");
}

#[test]
fn the_line_is_full_when_its_bytes_or_its_places_are() {
    // No bytes past what the open connections need: nothing may wait.
    let port = silent();
    let exact = Settings {
        allow: vec![format!("127.0.0.1:{port}")],
        open: 1,
        ..Settings::default()
    };
    let exact = Settings {
        queued_bytes: exact.need(1, exact.sockets),
        ..exact
    };
    assert!(exact.policy().is_ok());
    let vm = vm("r");
    let session = engine(exact.clone()).bind(&vm).unwrap();
    vm.load(
        "s",
        &format!("{ERRORS} for i = 1, 2 do http.request('http://127.0.0.1:{port}/', note) end"),
    )
    .unwrap();
    let got = until_ran(&vm, &session, 1);
    assert!(
        got[0].contains("busy: 1 requests open and no room for more to wait")
            && got[0].contains("([network] queued_bytes)"),
        "{got:?}"
    );
    // With room: 256 are under way or wait, and the next are refused. The
    // script goes on.
    let roomy = Settings {
        queued_bytes: 64 << 20,
        ..exact
    };
    let vm = super::tests::vm("many");
    let session = engine(roomy).bind(&vm).unwrap();
    vm.load(
        "s",
        &format!("{ERRORS} for i = 1, 300 do http.request('http://127.0.0.1:{port}/', note) end"),
    )
    .unwrap();
    let got = until_ran(&vm, &session, 44);
    assert_eq!(got.len(), 44, "{got:?}");
    assert!(
        got.iter()
            .all(|e| e.contains("busy: 256 requests are under way or wait already")),
        "{got:?}"
    );
}

#[test]
fn two_resources_with_requests_waiting_both_get_on() {
    // A host that takes its time, one request after another.
    let s = site(|_| {
        std::thread::sleep(Duration::from_millis(3));
        reply("200 OK", &[], "ok")
    });
    let settings = Settings {
        allow: vec![format!("127.0.0.1:{}", s.port)],
        open: 128,
        queued_bytes: 192 << 20,
        ..Settings::default()
    };
    assert!(settings.policy().is_ok());
    let engine = engine(settings);
    let (large, small) = (vm("large"), vm("small"));
    let (l, m) = (engine.bind(&large).unwrap(), engine.bind(&small).unwrap());
    let ask = |n: usize| {
        format!(
            "{ERRORS} for i = 1, {n} do http.request('http://127.0.0.1:{}/', note) end",
            s.port
        )
    };
    // The first takes every connection the server has, and more wait.
    large.load("s", &ask(250)).unwrap();
    small.load("s", &ask(5)).unwrap();
    // The second's five are answered while the first still has most of its
    // own to go: they did not wait behind all of them.
    let start = Instant::now();
    while errors(&small).len() < 5 && start.elapsed() < Duration::from_secs(10) {
        for (vm, session) in [(&large, &l), (&small, &m)] {
            session.pump_until(vm, Instant::now() + Duration::from_millis(2));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(errors(&small), vec!["ok"; 5]);
    let done = errors(&large).len();
    assert!(done < 200, "the first had {done} of 250 by then");
    assert_eq!(until_ran(&large, &l, 250), vec!["ok"; 250]);
}

// A callback is not cut short, so in a short turn the first resource may
// run one more than the next. Whoever is first must not depend on a third
// resource that has nothing to do.
#[test]
fn two_busy_resources_get_the_same_beside_an_idle_one() {
    let (s, settings) = asking(64);
    let engine = engine(settings);
    let ready = ready(&engine);
    // Each callback works for about 1 ms.
    let script = format!(
        "{STATUS}
        local function slow(s) local t = now() while now() - t < 0.001 do end note(s) end
        for i = 1, 60 do http.request('http://127.0.0.1:{}/', slow) end",
        s.port
    );
    let names = ["a", "b", "idle"];
    let vms: Vec<Vm> = names.iter().map(|n| vm(n)).collect();
    let sessions: Vec<_> = vms.iter().map(|vm| engine.bind(vm).unwrap()).collect();
    for vm in &vms[..2] {
        vm.load("s", &script).unwrap();
    }
    vms[2].load("s", STATUS).unwrap();
    ready(120);
    // Eighteen turns of 2.5 ms: room for three callbacks, so two for
    // whoever is first and one for the other. As the resources' thread
    // does it: each turn starts behind the resource `share` names.
    let mut last = None::<String>;
    for _ in 0..18 {
        let from = last
            .as_deref()
            .map_or(0, |l| names.iter().position(|n| *n == l).unwrap() + 1);
        let order = (0..3).map(|k| (from + k) % 3);
        let all = order.map(|i| (names[i], &sessions[i], &vms[i]));
        let shared = super::script::share(all, Duration::from_micros(2500));
        last = shared.last.or(last);
    }
    let (a, b) = (statuses(&vms[0]).len(), statuses(&vms[1]).len());
    assert!(a.abs_diff(b) <= 2, "a ran {a}, b ran {b}");
}

#[test]
fn settings_are_checked_before_the_start() {
    assert!(Settings::default().policy().is_ok());
    // The numbers the docs give.
    let d = Settings::default();
    assert_eq!((d.per_second, d.local_per_second), (10, 1000));
    assert_eq!(
        (d.messages_per_second, d.local_messages_per_second),
        (50, 10_000)
    );
    // The most that was measured to go through cleanly.
    let most = Settings {
        per_second: 5000,
        local_per_second: 5000,
        messages_per_second: 20_000,
        local_messages_per_second: 20_000,
        ..Settings::default()
    };
    assert!(most.policy().is_ok());
    assert_eq!(super::LINK, 1112 << 10);
    assert_eq!(d.socket(), 1034 << 10);
    assert_eq!(tight(Vec::new()).socket(), 832 << 10);
    assert_eq!(d.need(d.open, d.sockets), 26224 << 10);
    assert_eq!(
        d.need(super::MOST_OPEN, super::MOST_SOCKETS) + d.response_bytes,
        216904 << 10
    );
    for (s, why) in [
        (
            Settings {
                open: 0,
                ..Settings::default()
            },
            "open must be 1 to 128",
        ),
        (
            Settings {
                open: 129,
                ..Settings::default()
            },
            "open must be",
        ),
        (
            Settings {
                timeout_ms: 10,
                ..Settings::default()
            },
            "timeout_ms",
        ),
        (
            Settings {
                per_second: 5001,
                ..Settings::default()
            },
            "per_second must be 1 to 5000",
        ),
        (
            Settings {
                local_per_second: 5001,
                ..Settings::default()
            },
            "local_per_second must be 1 to 5000",
        ),
        (
            Settings {
                local_messages_per_second: 20_001,
                ..Settings::default()
            },
            "local_messages_per_second must be 1 to 20000",
        ),
        (
            Settings {
                allow: vec!["http://example.com".into()],
                ..Settings::default()
            },
            "public hosts always need",
        ),
        (
            Settings {
                queued_bytes: 1000,
                ..Settings::default()
            },
            "queued_bytes must be 65536 to 1073741824",
        ),
        (
            Settings {
                queued_bytes: 1 << 20,
                ..Settings::default()
            },
            "queued_bytes (1048576) must be at least",
        ),
        (
            Settings {
                server_queued_bytes: 16 << 20,
                ..Settings::default()
            },
            "server_queued_bytes (16777216) must be at least queued_bytes",
        ),
    ] {
        let e = s.policy().unwrap_err();
        assert!(e.contains(why), "{e}");
    }
    let text =
        "[network]\nallow = [\"discord.com\"]\n[network.resources]\npanel = [\"discord.com\"]\n";
    let config: crate::config::Config = toml::from_str(text).unwrap();
    assert!(config.network().unwrap_err().contains("discord.com:443"));
    assert!(
        toml::from_str::<crate::config::Config>("[network]\nallowed = []\n").is_err(),
        "a misspelt key stops the start"
    );
    let config: crate::config::Config = toml::from_str("").unwrap();
    assert!(config.network().unwrap().is_none());
}
