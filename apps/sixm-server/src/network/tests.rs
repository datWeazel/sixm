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
    let sent = budget.try_take(0).unwrap();
    let result = runtime.block_on(net.perform(resource, req, sent, limits, &budget, &mut notes));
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
        per_second: 1000,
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
    // One open at a time: the second is busy at once.
    let at = format!("http://127.0.0.1:{port}/");
    vm.load(
        "s",
        &format!("got = nil; http.request('{at}', function() end); http.request('{at}', {KEEP})"),
    )
    .unwrap();
    let (got, _) = wait(&vm, &session);
    assert!(got["e"].as_str().unwrap().contains("busy"), "{got}");
    // Calling it off: no callback comes.
    session.stop();
    vm.load("s", "got = nil").unwrap();
    assert_eq!(
        session.pump_until(&vm, Instant::now() + Duration::from_millis(50)),
        Vec::<String>::new()
    );
}

/// Small limits, so a few replies or messages fill the byte budget:
/// `queued_bytes` is the least they allow, 608 KiB (4 requests and a socket
/// reading, 4 × 64 KiB + 2 × 16 KiB + 64 KiB, and a reply of 256 KiB).
pub(super) fn tight(allow: Vec<String>) -> Settings {
    Settings {
        allow,
        open: 4,
        sockets: 1,
        message_bytes: 16 << 10,
        request_bytes: 64 << 10,
        response_bytes: 256 << 10,
        queued_bytes: 608 << 10,
        ..Settings::default()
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
    let s = site(|_| reply("200 OK", &[], &"x".repeat(200_000)));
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
    // Nobody pumps: one reply fits, the others wait to be read.
    std::thread::sleep(Duration::from_millis(300));
    let (own, all) = session.held();
    assert!(own >= 200_000, "{own}");
    // The server's count has the replies read; the resource's also what is
    // set aside for the ones waiting.
    assert!(all > 0 && all <= own, "{all}");
    assert_eq!(
        until_got(&vm, &session, 4),
        json!(["200:200000", "200:200000", "200:200000", "200:200000"])
    );
    assert_eq!(session.held(), (0, 0), "handed over, given back");
}

#[test]
fn requests_that_fill_the_byte_budget_still_get_their_replies() {
    let s = site(|_| reply("200 OK", &[], &"x".repeat(200_000)));
    let vm = vm("r");
    let session = engine(tight(vec![format!("127.0.0.1:{}", s.port)]))
        .bind(&vm)
        .unwrap();
    // Four bodies of 60000 bytes, and what each connection may read at once,
    // leave less than one reply needs: it only fits once the requests let go
    // of their own bytes.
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
    std::thread::sleep(Duration::from_millis(300));
    let (own, _) = session.held();
    assert!(own >= 30_000, "{own}");
    assert_eq!(until_got(&vm, &session, 1), json!([30000]));
    assert_eq!(session.held(), (0, 0));
}

#[test]
fn a_resource_starts_at_most_per_second_requests_a_second() {
    let port = silent();
    let vm = vm("panel");
    let settings = Settings {
        allow: vec![format!("127.0.0.1:{port}")],
        per_second: 2,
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
            .contains("rate limited: more than 2 requests a second"),
        "{got}"
    );
}

#[test]
fn settings_are_checked_before_the_start() {
    assert!(Settings::default().policy().is_ok());
    for (s, why) in [
        (
            Settings {
                open: 0,
                ..Settings::default()
            },
            "open must be 1 to 64",
        ),
        (
            Settings {
                open: 65,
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
