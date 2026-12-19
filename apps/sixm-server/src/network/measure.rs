//! The byte budget against the allocator: what the network really has in
//! memory, next to what the budget counts for it at the same moment.
//!
//! The test binary's allocator counts the bytes allocated by the network's
//! own threads and by the few places a script's call copies something for
//! the network ([`Mine`]), wherever they are freed. Each scenario runs alone
//! in a child process (this binary again), so nothing else is counted, and
//! the parent checks what the child prints.
//!
//! Not seen: kernel socket buffers, which are not heap; and a script's own
//! copies (the Lua strings), which its VM's limit counts.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio::sync::Semaphore;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::frame::Frame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::{Data, OpCode};

use super::tests::{localhost_cert, reply, silent, vm};
use super::{Engine, Settings, http};

thread_local! {
    /// 0: not counted. LINK: a connection's own. PAYLOAD: what `counted`
    /// allocates, a script's.
    static MINE: Cell<usize> = const { Cell::new(0) };
}

const LINKS: usize = 1;
const PAYLOAD: usize = 2;

/// Bytes live that were allocated as the network's.
static LIVE: AtomicIsize = AtomicIsize::new(0);
/// Those of them that are the connections' own, and the most they were:
/// what LINK and `Settings::socket` stand for.
static OWN: AtomicIsize = AtomicIsize::new(0);
static OWN_PEAK: AtomicIsize = AtomicIsize::new(0);
/// The sizes of the connections' own blocks of `LARGE` bytes and more, in
/// no order, and what they were when `OWN` was at its most: which buffers
/// the most is made of.
static SIZES: [AtomicIsize; 512] = [const { AtomicIsize::new(0) }; 512];
static PEAK_SIZES: [AtomicIsize; 512] = [const { AtomicIsize::new(0) }; 512];
const LARGE: isize = 8192;
/// The most `LIVE` was.
static PEAK: AtomicIsize = AtomicIsize::new(0);
/// What the budget held when it was.
static HELD: AtomicIsize = AtomicIsize::new(0);
/// The most `LIVE` was past what the budget held at that moment.
static OVER: AtomicIsize = AtomicIsize::new(isize::MIN);
/// The server's budget and its size, in a child.
static WATCH: OnceLock<(Arc<Semaphore>, usize)> = OnceLock::new();

/// In front of every block: whether it was counted.
const TAG: usize = 16;

pub struct Counting;

#[global_allocator]
static COUNTING: Counting = Counting;

fn outer(layout: Layout) -> (Layout, usize) {
    let off = layout.align().max(TAG);
    // SAFETY: `off` is a power of two and a multiple of the alignment asked
    // for; the size was already a valid one, plus a few bytes.
    let outer = unsafe { Layout::from_size_align_unchecked(layout.size() + off, off) };
    (outer, off)
}

fn note(change: isize, kind: usize) {
    if kind == LINKS {
        // A block of this size comes or goes; which one of them is all the
        // same.
        let (from, to) = if change > 0 {
            (0, change)
        } else {
            (-change, 0)
        };
        if from.max(to) >= LARGE {
            let _ = SIZES.iter().find(|s| {
                s.compare_exchange(from, to, Ordering::Relaxed, Ordering::Relaxed)
                    .is_ok()
            });
        }
        let own = OWN.fetch_add(change, Ordering::Relaxed) + change;
        if OWN_PEAK.fetch_max(own, Ordering::Relaxed) < own {
            for (at, size) in PEAK_SIZES.iter().zip(&SIZES) {
                at.store(size.load(Ordering::Relaxed), Ordering::Relaxed);
            }
        }
    }
    // On every change, a block freed too: a count given back while its
    // bytes stay shows at the next one.
    let live = LIVE.fetch_add(change, Ordering::Relaxed) + change;
    let held = WATCH
        .get()
        .map_or(0, |(s, size)| (size - s.available_permits()) as isize);
    if PEAK.fetch_max(live, Ordering::Relaxed) < live {
        HELD.store(held, Ordering::Relaxed);
    }
    OVER.fetch_max(live - held, Ordering::Relaxed);
}

// SAFETY: every block is the system's, with TAG bytes or its alignment in
// front, which hold whether it was counted.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let (outer, off) = outer(layout);
        let base = unsafe { System.alloc(outer) };
        unsafe { tag(base, off, layout.size()) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let (outer, off) = outer(layout);
        let base = unsafe { System.alloc_zeroed(outer) };
        unsafe { tag(base, off, layout.size()) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let (outer, off) = outer(layout);
        let base = unsafe { ptr.sub(off) };
        let kind = unsafe { base.cast::<usize>().read() };
        if kind != 0 {
            note(-(layout.size() as isize), kind);
        }
        unsafe { System.dealloc(base, outer) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let (outer, off) = outer(layout);
        let base = unsafe { ptr.sub(off) };
        let kind = unsafe { base.cast::<usize>().read() };
        let new = unsafe { System.realloc(base, outer, size + off) };
        if new.is_null() {
            return new;
        }
        if kind != 0 {
            // As the worst an allocator does: the new block is there before
            // the old one goes.
            note(size as isize, kind);
            note(-(layout.size() as isize), kind);
        }
        unsafe { new.add(off) }
    }
}

unsafe fn tag(base: *mut u8, off: usize, size: usize) -> *mut u8 {
    if base.is_null() {
        return base;
    }
    let kind = MINE.try_with(Cell::get).unwrap_or(0);
    unsafe { base.cast::<usize>().write(kind) };
    if kind != 0 {
        note(size as isize, kind);
    }
    unsafe { base.add(off) }
}

/// What this thread allocates from here on is the network's.
pub fn mine() {
    MINE.with(|m| m.set(LINKS));
}

/// What this thread allocates while this lives is a script's, kept for the
/// network.
pub struct Mine(usize);

impl Mine {
    pub fn on() -> Mine {
        Mine(MINE.with(|m| m.replace(PAYLOAD)))
    }
}

impl Drop for Mine {
    fn drop(&mut self) {
        MINE.with(|m| m.set(self.0));
    }
}

/// The server's budget, for a child to compare with.
pub fn watch(budget: &Arc<Semaphore>, size: usize) {
    if std::env::var_os(CHILD).is_some() {
        let _ = WATCH.set((budget.clone(), size));
    }
}

const CHILD: &str = "SIXM_NETWORK_MEASURE";

// The other side ----------------------------------------------------------

trait Stream: Read + Write {}
impl<T: Read + Write> Stream for T {}

/// A web server on 127.0.0.1, a thread per connection, with TLS when asked:
/// `answer` gets each connection once its request is read, head and body.
fn web(
    tls: Option<Arc<rustls::ServerConfig>>,
    answer: impl Fn(&mut dyn Stream, &str) + Send + Sync + 'static,
) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let answer = Arc::new(answer);
    std::thread::spawn(move || {
        for tcp in listener.incoming() {
            let Ok(mut tcp) = tcp else { break };
            let (tls, answer) = (tls.clone(), answer.clone());
            std::thread::spawn(move || {
                let _ = tcp.set_nodelay(true);
                let serve = |s: &mut dyn Stream| {
                    if let Some(head) = request(s) {
                        answer(s, &head);
                        let _ = s.flush();
                    }
                };
                match tls {
                    None => serve(&mut tcp),
                    Some(config) => {
                        let mut conn = rustls::ServerConnection::new(config).unwrap();
                        serve(&mut rustls::Stream::new(&mut conn, &mut tcp));
                        conn.send_close_notify();
                        let _ = conn.complete_io(&mut tcp);
                    }
                }
                // Until the other side has read it all and closed.
                let _ = tcp.shutdown(std::net::Shutdown::Write);
                let _ = tcp.set_read_timeout(Some(Duration::from_secs(30)));
                while matches!(tcp.read(&mut [0; 4096]), Ok(n) if n > 0) {}
            });
        }
    });
    port
}

/// Reads a request, its body too. Returns its head.
fn request(s: &mut dyn Stream) -> Option<String> {
    let mut got = Vec::new();
    let mut buf = vec![0; 64 << 10];
    let (end, length) = loop {
        let n = s.read(&mut buf).ok().filter(|n| *n > 0)?;
        got.extend_from_slice(&buf[..n]);
        if let Some(end) = got.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&got[..end]).to_ascii_lowercase();
            let length = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(0);
            break (end, length);
        }
    };
    let mut left = (end + 4 + length).saturating_sub(got.len());
    while left > 0 {
        let n = s.read(&mut buf).ok().filter(|n| *n > 0)?;
        left = left.saturating_sub(n);
    }
    Some(String::from_utf8_lossy(&got[..end]).into_owned())
}

/// A WebSocket server on 127.0.0.1 that sends what `path` says, then reads
/// and drops what comes.
fn sockets(tls: Option<Arc<rustls::ServerConfig>>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            while let Ok((tcp, _)) = listener.accept().await {
                let _ = tcp.set_nodelay(true);
                match &tls {
                    None => drop(tokio::spawn(socket(tcp))),
                    Some(config) => {
                        let acceptor = tokio_rustls::TlsAcceptor::from(config.clone());
                        tokio::spawn(async move {
                            if let Ok(s) = acceptor.accept(tcp).await {
                                socket(s).await;
                            }
                        });
                    }
                }
            }
        });
    });
    port
}

async fn socket<S>(stream: S)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
    let mut path = String::new();
    let head = |req: &Request, res: Response| {
        path = req.uri().path().to_owned();
        Ok(res)
    };
    let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(stream, head).await else {
        return;
    };
    match path.as_str() {
        // 300 messages of 60000 bytes, each in one frame.
        "/flood" => {
            for _ in 0..300 {
                let _ = ws.send(Message::text("m".repeat(60_000))).await;
            }
        }
        // 100 messages of 60000 bytes, each in 60 frames.
        "/pieces" => {
            for _ in 0..100 {
                for i in 0..60 {
                    let code = if i == 0 { Data::Text } else { Data::Continue };
                    let frame = Frame::message("p".repeat(1000), OpCode::Data(code), i == 59);
                    let _ = ws.send(Message::Frame(frame)).await;
                }
            }
        }
        // 2000 short messages, a frame each.
        "/short" => {
            for _ in 0..2000 {
                let _ = ws.send(Message::text("s")).await;
            }
        }
        // Never reads: what is sent to it stays where it is.
        "/deaf" => {
            tokio::time::sleep(Duration::from_secs(60)).await;
            return;
        }
        _ => {}
    }
    while let Some(Ok(m)) = ws.next().await {
        if path == "/echo" && m.is_text() {
            let _ = ws.send(m).await;
        }
    }
}

// The scenarios -------------------------------------------------------------

const MIB: usize = 1 << 20;

/// What one scenario is: the limits, the script every one of `vms`
/// resources runs (`n` counts its callbacks), how long nobody pumps, and how
/// many callbacks there are in the end.
struct Scenario {
    settings: Settings,
    roots: rustls::RootCertStore,
    vms: usize,
    script: String,
    quiet: Duration,
    want: usize,
    /// Requests and sockets open at once at the most: what their own
    /// buffers may take is that many LINK and `Settings::socket`.
    open: (usize, usize),
    /// Whether it reads replies without a length: only those are copied as
    /// they grow, one at a time, in the room the server sets aside for it
    /// (`Settings::scratch`), which no budget shows as held.
    grows: bool,
}

fn local(port: u16) -> Settings {
    Settings {
        allow: vec![format!("127.0.0.1:{port}"), format!("localhost:{port}")],
        local_per_second: 1000,
        local_messages_per_second: 1000,
        ..Settings::default()
    }
}

fn plain(port: u16, vms: usize, script: (String, (usize, usize)), want: usize) -> Scenario {
    let (script, open) = script;
    Scenario {
        settings: local(port),
        roots: http::tls_roots(),
        vms,
        script,
        quiet: Duration::from_millis(1500),
        want,
        open: (open.0 * vms, open.1 * vms),
        grows: false,
    }
}

/// `count` requests like `options` (a Lua table's inside) to `at`.
fn requests(count: usize, at: &str, options: &str) -> (String, (usize, usize)) {
    let script = format!(
        "n = 0
        for i = 1, {count} do
            http.request({{ url = '{at}', {options} }}, function(s, b, h, e)
                -- Full is an answer too: a reply that waits for room has the
                -- next of the budget, whichever came first.
                local full = s == 0 and e:find('^busy') ~= nil
                if s ~= 200 and not full then error(tostring(s) .. ' ' .. tostring(e)) end
                n += 1
            end)
        end"
    );
    (script, (count, 0))
}

/// `count` sockets to `at` that count their messages, and `then` once each
/// is made (`s` is the socket).
fn connects(count: usize, at: &str, then: &str) -> (String, (usize, usize)) {
    let script = format!(
        "n = 0
        for i = 1, {count} do
            local s = ws.connect('{at}', {{
                message = function() n += 1 end,
                error = function(e) error(e) end,
            }})
            {then}
        end"
    );
    (script, (0, count))
}

fn chunked(pieces: usize, piece: &str) -> Vec<u8> {
    let mut out = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    for _ in 0..pieces {
        out.extend_from_slice(format!("{:x}\r\n{piece}\r\n", piece.len()).as_bytes());
    }
    out.extend_from_slice(b"0\r\n\r\n");
    out
}

/// Writes `bytes` one at a time, each its own packet.
fn drip(s: &mut dyn Stream, bytes: &[u8]) {
    for b in bytes {
        if s.write_all(&[*b]).and_then(|_| s.flush()).is_err() {
            return;
        }
    }
}

/// Every scenario, and the limit it is aimed at when it is one built to
/// reach it.
const NAMES: &[(&str, &str)] = &[
    ("replies with a length", ""),
    ("replies in chunks", ""),
    ("replies of unknown length over https", ""),
    ("a reply dripped a byte at a time", ""),
    ("a chunked reply dripped a byte at a time", ""),
    ("reply headers that are not UTF-8", ""),
    ("posts through five redirects", ""),
    ("posts and replies over https", ""),
    ("a host that answers before it read the body", ""),
    ("sockets flooded with large messages", ""),
    ("sockets flooded over wss", ""),
    ("sockets flooded with messages in pieces", ""),
    ("sockets flooded with short messages", ""),
    ("large sends to a socket that never opens", ""),
    ("large sends to a peer that never reads", ""),
    ("short sends to a socket that never opens", ""),
    ("large messages sent and echoed over wss", ""),
    ("posts that wait in line for a free connection", ""),
    ("the longest requests that wait in line", ""),
    ("64 idle sockets", ""),
    ("64 idle sockets over wss", ""),
    (
        "the worst of a request and a reply over https",
        "LINK (read buffer at its most, a head of 64 KiB written and read, body pieces), TLS (a certificate of 50 KiB, full buffers), REPLY_HEAD (a head of 64 KiB that is not UTF-8, names repeated)",
    ),
    (
        "the worst of a request and a reply without a length",
        "LINK as above without TLS, REPLY_HEAD, and a reply that grows to exactly response_bytes",
    ),
    (
        "the worst of a socket over wss",
        "socket(): a handshake answered with 60 KiB of headers, frames right behind it, messages of exactly message_bytes whole, in 16-byte pieces and split 1 + 65535, pings, a full send queue to a peer that never reads; TLS",
    ),
    (
        "the worst of a request and a reply over https, one alone",
        "",
    ),
    (
        "the worst of a request and a reply without a length, one alone",
        "",
    ),
    ("the worst of a socket over wss, one alone", ""),
    (
        "the worst of a host that reads nothing and answers at once",
        "LINK with all of it at once: the written head and body pieces cannot leave (the host's window is closed) while the largest reply head and body come in; TLS with its outgoing buffer full",
    ),
    (
        "the worst of a host that reads nothing and answers at once, one alone",
        "",
    ),
];

/// After a name: the same with one request or socket, to see what one
/// takes.
const ALONE: &str = ", one alone";

fn scenario(name: &str) -> Scenario {
    let alone = name.ends_with(ALONE);
    let name = name.trim_end_matches(ALONE);
    let many = |count: usize| if alone { 1 } else { count };
    let (config, roots) = localhost_cert();
    let post = "method = 'POST', body = string.rep('b', 1000000)";
    match name {
        "replies with a length" => {
            let port = web(None, |s, _| {
                let _ = s.write_all(&reply("200 OK", &[], &"x".repeat(4 * MIB)));
            });
            plain(
                port,
                1,
                requests(16, &format!("http://127.0.0.1:{port}/"), ""),
                16,
            )
        }
        "replies in chunks" => {
            let port = web(None, |s, _| {
                let _ = s.write_all(&chunked(256, &"x".repeat(8192)));
            });
            Scenario {
                grows: true,
                ..plain(
                    port,
                    1,
                    requests(16, &format!("http://127.0.0.1:{port}/"), ""),
                    16,
                )
            }
        }
        "replies of unknown length over https" => {
            let port = web(Some(config), |s, _| {
                let _ = s.write_all(&chunked(1000, &"x".repeat(3000)));
            });
            Scenario {
                roots,
                grows: true,
                ..plain(
                    port,
                    1,
                    requests(16, &format!("https://localhost:{port}/"), ""),
                    16,
                )
            }
        }
        "a reply dripped a byte at a time" => {
            let port = web(None, |s, _| {
                let all = reply("200 OK", &[], &"d".repeat(30_000));
                drip(s, &all);
            });
            plain(
                port,
                1,
                requests(16, &format!("http://127.0.0.1:{port}/"), ""),
                16,
            )
        }
        "a chunked reply dripped a byte at a time" => {
            let port = web(None, |s, _| drip(s, &chunked(10_000, "d")));
            Scenario {
                grows: true,
                ..plain(
                    port,
                    1,
                    requests(16, &format!("http://127.0.0.1:{port}/"), ""),
                    16,
                )
            }
        }
        "reply headers that are not UTF-8" => {
            let port = web(None, |s, _| {
                let mut out = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n".to_vec();
                for i in 0..90 {
                    out.extend_from_slice(format!("X-{i}: ").as_bytes());
                    out.extend(std::iter::repeat_n(0xFF, 700));
                    out.extend_from_slice(b"\r\n");
                }
                out.extend_from_slice(b"\r\nok");
                let _ = s.write_all(&out);
            });
            plain(
                port,
                1,
                requests(16, &format!("http://127.0.0.1:{port}/"), ""),
                16,
            )
        }
        "posts through five redirects" => {
            let port = web(None, |s, head| {
                let hop: usize = head
                    .lines()
                    .next()
                    .and_then(|l| l.split("/hop").nth(1))
                    .and_then(|l| l.split(' ').next())
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(5);
                let _ = s.write_all(&if hop < 5 {
                    let to = format!("Location: /hop{}", hop + 1);
                    reply("307 Temporary Redirect", &[&to], "")
                } else {
                    reply("200 OK", &[], &"x".repeat(MIB))
                });
            });
            plain(
                port,
                1,
                requests(12, &format!("http://127.0.0.1:{port}/hop0"), post),
                12,
            )
        }
        "posts and replies over https" => {
            let port = web(Some(config), |s, _| {
                let _ = s.write_all(&reply("200 OK", &[], &"x".repeat(4 * MIB)));
            });
            Scenario {
                roots,
                ..plain(
                    port,
                    1,
                    requests(12, &format!("https://localhost:{port}/"), post),
                    12,
                )
            }
        }
        "a host that answers before it read the body" => {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            std::thread::spawn(move || {
                let mut held: Vec<TcpStream> = Vec::new();
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { break };
                    let _ = stream.read(&mut [0; 1024]);
                    let _ = stream.write_all(&reply("200 OK", &[], &"e".repeat(MIB)));
                    held.push(stream);
                }
            });
            // Made once: a script has half a second for all it does at once.
            let big = "method = 'POST', body = B";
            let mut s = plain(
                port,
                1,
                requests(4, &format!("http://127.0.0.1:{port}/"), big),
                4,
            );
            s.script = format!("B = string.rep('b', {})\n{}", 6 * MIB, s.script);
            s.settings.request_bytes = 8 * MIB;
            s
        }
        "sockets flooded with large messages" => {
            let port = sockets(None);
            plain(
                port,
                1,
                connects(4, &format!("ws://127.0.0.1:{port}/flood"), ""),
                1200,
            )
        }
        "sockets flooded over wss" => {
            let port = sockets(Some(config));
            Scenario {
                roots,
                ..plain(
                    port,
                    1,
                    connects(4, &format!("wss://localhost:{port}/flood"), ""),
                    1200,
                )
            }
        }
        "sockets flooded with messages in pieces" => {
            let port = sockets(None);
            plain(
                port,
                1,
                connects(4, &format!("ws://127.0.0.1:{port}/pieces"), ""),
                400,
            )
        }
        "sockets flooded with short messages" => {
            let port = sockets(None);
            plain(
                port,
                1,
                connects(4, &format!("ws://127.0.0.1:{port}/short"), ""),
                8000,
            )
        }
        "large sends to a socket that never opens" => {
            let port = silent();
            let send = "for j = 1, 64 do assert(s.send(string.rep('o', 65536))) end";
            plain(
                port,
                1,
                connects(4, &format!("ws://127.0.0.1:{port}/"), send),
                0,
            )
        }
        "short sends to a socket that never opens" => {
            // A thousand of one byte wait (the rate lets no more start):
            // what they take is their places in the queue.
            let port = silent();
            let send = "for j = 1, 1024 do s.send('o') end";
            plain(
                port,
                1,
                connects(4, &format!("ws://127.0.0.1:{port}/"), send),
                0,
            )
        }
        "posts that wait in line for a free connection" => {
            // Sixteen are open, to a host that never answers. The rest
            // wait with their bodies, until the line's bytes are full.
            let port = silent();
            let post = "method = 'POST', body = string.rep('b', 100000)";
            let (script, _) = requests(256, &format!("http://127.0.0.1:{port}/"), post);
            plain(port, 1, (script, (16, 0)), 0)
        }
        "the longest requests that wait in line" => {
            // 240 wait, each with the longest address and close to the
            // most headers: what a waiting request takes besides its body.
            let port = silent();
            let at = format!("http://127.0.0.1:{port}/{}", "a".repeat(4000));
            let script = format!(
                "n = 0
                local headers = {{}}
                for i = 1, 30 do headers['x-pad-' .. i] = string.rep('h', 1000) end
                for i = 1, 256 do
                    http.request({{ url = '{at}', headers = headers }}, function(s, b, h, e)
                        error(tostring(s) .. ' ' .. tostring(e))
                    end)
                end"
            );
            plain(port, 1, (script, (16, 0)), 0)
        }
        "large sends to a peer that never reads" => {
            let port = sockets(None);
            let send = "for j = 1, 64 do assert(s.send(string.rep('o', 65536))) end";
            plain(
                port,
                1,
                connects(4, &format!("ws://127.0.0.1:{port}/deaf"), send),
                0,
            )
        }
        "large messages sent and echoed over wss" => {
            let port = sockets(Some(config));
            let send = "for j = 1, 64 do assert(s.send(string.rep('o', 65536))) end";
            Scenario {
                roots,
                ..plain(
                    port,
                    1,
                    connects(4, &format!("wss://localhost:{port}/echo"), send),
                    256,
                )
            }
        }
        "64 idle sockets" => {
            let port = sockets(None);
            plain(
                port,
                16,
                connects(4, &format!("ws://127.0.0.1:{port}/quiet"), ""),
                0,
            )
        }
        "64 idle sockets over wss" => {
            let port = sockets(Some(config));
            Scenario {
                roots,
                ..plain(
                    port,
                    16,
                    connects(4, &format!("wss://localhost:{port}/quiet"), ""),
                    0,
                )
            }
        }
        "the worst of a request and a reply over https" => {
            let (config, roots) = large_cert();
            let port = web(Some(config), |s, head| {
                let _ = s.write_all(&worst_reply(head, false));
            });
            Scenario {
                roots,
                ..plain(
                    port,
                    1,
                    (
                        worst_requests(&format!("https://localhost:{port}/hop0"), many(8)),
                        (many(8), 0),
                    ),
                    many(8),
                )
            }
        }
        "the worst of a request and a reply without a length" => {
            let port = web(None, |s, head| {
                let _ = s.write_all(&worst_reply(head, true));
            });
            Scenario {
                grows: true,
                ..plain(
                    port,
                    1,
                    (
                        worst_requests(&format!("http://127.0.0.1:{port}/hop0"), many(8)),
                        (many(8), 0),
                    ),
                    many(8),
                )
            }
        }
        "the worst of a host that reads nothing and answers at once" => {
            let (config, roots) = large_cert();
            let port = closed(config);
            Scenario {
                roots,
                ..plain(
                    port,
                    1,
                    (
                        worst_requests(&format!("https://localhost:{port}/"), many(4)),
                        (many(4), 0),
                    ),
                    many(4),
                )
            }
        }
        "the worst of a socket over wss" => {
            let (config, roots) = large_cert();
            let port = worst_sockets(config);
            // Nobody pumps at first: each socket reads until the script's
            // queue is full. Then its first message fills its send queue, to
            // a peer that never reads.
            let script = format!(
                "n = 0
                for i = 1, {} do
                    local s, sent
                    s = ws.connect('wss://localhost:{port}/', {{
                        message = function()
                            n += 1
                            if sent then return end
                            sent = true
                            -- Until it is refused: the queue is full, or the
                            -- budget is.
                            for j = 1, 64 do
                                if not s.send(string.rep('o', 65536)) then break end
                            end
                        end,
                        error = function(e) error(e) end,
                    }})
                end",
                many(4)
            );
            Scenario {
                roots,
                ..plain(port, 1, (script, (0, many(4))), many(4) * 50)
            }
        }
        _ => panic!("no scenario {name}"),
    }
}

/// A certificate for localhost near the most a handshake carries: 50 KiB of
/// other names.
fn large_cert() -> (Arc<rustls::ServerConfig>, rustls::RootCertStore) {
    let names = std::iter::once("localhost".to_owned())
        .chain((0..1900).map(|i| format!("name-{i:05}.padding.example")))
        .collect::<Vec<_>>();
    let made = rcgen::generate_simple_self_signed(names).unwrap();
    let cert = made.cert.der().clone();
    assert!((45_000..65_000).contains(&cert.len()), "{}", cert.len());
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

/// Eight posts at the most a request may be: 64 headers of 64 KiB together,
/// and a body up to `request_bytes`.
fn worst_requests(at: &str, count: usize) -> String {
    format!(
        "n = 0
        local headers = {{}}
        for i = 1, 64 do headers['x-pad-' .. i] = string.rep('h', 1000) end
        local body = string.rep('b', 975000)
        for i = 1, {count} do
            http.request({{ url = '{at}', method = 'POST', headers = headers,
                body = body }}, function(s, b, h, e)
                local full = s == 0 and e:find('^busy') ~= nil
                if not full and (s ~= 200 or #b ~= 4194304 or #h['x-a'] < 90000) then
                    error(tostring(s) .. ' ' .. tostring(e))
                end
                n += 1
            end)
        end"
    )
}

/// Five redirects that make the request go out again, then a reply at the
/// most one may be: a head just under 64 KiB in 99 headers, none of it
/// UTF-8 and half under one name, and 4 MiB of body right behind it in the
/// same write, with or without its length.
fn worst_reply(head: &str, chunks: bool) -> Vec<u8> {
    let hop: usize = head
        .lines()
        .next()
        .and_then(|l| l.split("/hop").nth(1))
        .and_then(|l| l.split(' ').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or(5);
    if hop < 5 {
        let to = format!("Location: /hop{}", hop + 1);
        return reply("307 Temporary Redirect", &[&to], "");
    }
    let mut out = b"HTTP/1.1 200 OK\r\n".to_vec();
    out.extend_from_slice(if chunks {
        b"Transfer-Encoding: chunked\r\n"
    } else {
        b"Content-Length: 4194304\r\n"
    });
    for i in 0..98 {
        let name = if i % 2 == 0 {
            "X-A".to_owned()
        } else {
            format!("X-{i}")
        };
        out.extend_from_slice(format!("{name}: ").as_bytes());
        out.extend(std::iter::repeat_n(0xFF, 659));
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"\r\n");
    assert!((65_000..65_536).contains(&out.len()), "{}", out.len());
    if chunks {
        // In chunks of 64 KiB, the size of the read buffer.
        for _ in 0..64 {
            out.extend_from_slice(b"10000\r\n");
            out.extend(std::iter::repeat_n(b'x', 65536));
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(b"0\r\n\r\n");
    } else {
        out.extend(std::iter::repeat_n(b'x', 4 * MIB));
    }
    out
}

/// A listener whose connections take almost nothing they do not read: what
/// is sent to a peer that does not read stays with the sender, not in the
/// kernel of a peer on the same machine.
fn narrow() -> TcpListener {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    socket2::SockRef::from(&listener)
        .set_recv_buffer_size(4096)
        .unwrap();
    listener
}

/// A host over TLS that reads nothing of a request, not its first line, and
/// answers at once with the most a reply may be.
fn closed(config: Arc<rustls::ServerConfig>) -> u16 {
    let listener = narrow();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for tcp in listener.incoming() {
            let Ok(mut tcp) = tcp else { break };
            let config = config.clone();
            std::thread::spawn(move || {
                let mut conn = rustls::ServerConnection::new(config).unwrap();
                while conn.is_handshaking() {
                    if conn.complete_io(&mut tcp).is_err() {
                        return;
                    }
                }
                let mut s = rustls::Stream::new(&mut conn, &mut tcp);
                let _ = s.write_all(&worst_reply("GET /hop5 HTTP/1.1", false));
                let _ = s.flush();
                std::thread::sleep(Duration::from_secs(20));
            });
        }
    });
    port
}

/// A WebSocket server over TLS that does all it may to fill a socket's
/// buffers, and never reads after the handshake. It answers with 60 KiB of
/// headers and the first frames in the same write, then sends messages of
/// exactly 65536 bytes for as long as they are taken: whole, in pieces of
/// 16 bytes, and as one byte and the rest, with a ping between.
fn worst_sockets(config: Arc<rustls::ServerConfig>) -> u16 {
    let listener = narrow();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for tcp in listener.incoming() {
            let Ok(mut tcp) = tcp else { break };
            let config = config.clone();
            std::thread::spawn(move || {
                let _ = tcp.set_nodelay(true);
                let mut conn = rustls::ServerConnection::new(config).unwrap();
                let mut s = rustls::Stream::new(&mut conn, &mut tcp);
                let Some(head) = request(&mut s) else { return };
                let key = head
                    .lines()
                    .find(|l| l.to_ascii_lowercase().starts_with("sec-websocket-key:"))
                    .and_then(|l| l.split(':').nth(1))
                    .map(|k| k.trim().to_owned())
                    .unwrap_or_default();
                let accept =
                    tokio_tungstenite::tungstenite::handshake::derive_accept_key(key.as_bytes());
                let mut out = format!(
                    "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: {accept}\r\n"
                )
                .into_bytes();
                for i in 0..100 {
                    out.extend_from_slice(format!("X-Pad-{i}: {}\r\n", "p".repeat(590)).as_bytes());
                }
                out.extend_from_slice(b"\r\n");
                assert!((60_000..61_400).contains(&out.len()), "{}", out.len());
                // A frame: whether it ends its message, what it is, its bytes.
                let frame = |out: &mut Vec<u8>, last: bool, code: u8, size: usize| {
                    out.push(code | if last { 0x80 } else { 0 });
                    match size {
                        0..126 => out.push(size as u8),
                        126..65536 => {
                            out.push(126);
                            out.extend_from_slice(&(size as u16).to_be_bytes());
                        }
                        _ => {
                            out.push(127);
                            out.extend_from_slice(&(size as u64).to_be_bytes());
                        }
                    }
                    out.extend(std::iter::repeat_n(b'w', size));
                };
                loop {
                    frame(&mut out, true, 1, 65536);
                    frame(&mut out, true, 9, 100);
                    for i in 0..4096 {
                        frame(&mut out, i == 4095, if i == 0 { 1 } else { 0 }, 16);
                    }
                    frame(&mut out, true, 9, 100);
                    frame(&mut out, false, 1, 1);
                    frame(&mut out, true, 0, 65535);
                    if s.write_all(&out).and_then(|_| s.flush()).is_err() {
                        return;
                    }
                    out.clear();
                }
            });
        }
    });
    port
}

/// In a child: runs the scenario named and prints what the allocator saw.
/// Otherwise nothing.
#[test]
fn child() {
    let Ok(name) = std::env::var(CHILD) else {
        return;
    };
    let s = scenario(&name);
    let allowed = SLACK + if s.grows { s.settings.scratch() } else { 0 } as isize;
    let own = s.open.0 * super::LINK + s.open.1 * s.settings.socket();
    let policy = s.settings.policy().unwrap();
    let engine = Engine::with(s.settings, http::Net::new(policy, s.roots)).unwrap();
    let vms: Vec<_> = (0..s.vms).map(|i| vm(&format!("r{i}"))).collect();
    let sessions: Vec<_> = vms.iter().map(|vm| engine.bind(vm).unwrap()).collect();
    for vm in &vms {
        vm.load("s", &s.script).unwrap();
    }
    // Nobody pumps: everything that comes waits. Until no more comes, however
    // long this machine takes for it: what a script does at its first
    // callback then finds the same queues full everywhere.
    std::thread::sleep(s.quiet);
    let held = || {
        WATCH
            .get()
            .map_or(0, |(b, size)| size - b.available_permits())
    };
    let (mut last, mut since, begun) = (held(), Instant::now(), Instant::now());
    while since.elapsed() < Duration::from_millis(500) && begun.elapsed() < Duration::from_secs(20)
    {
        std::thread::sleep(Duration::from_millis(20));
        if held() != last {
            (last, since) = (held(), Instant::now());
        }
    }
    let quiet = (
        LIVE.load(Ordering::Relaxed),
        WATCH
            .get()
            .map_or(0, |(b, size)| size - b.available_permits()),
    );
    let done = || -> usize {
        vms.iter()
            .map(|vm| vm.eval("return n").unwrap().as_u64().unwrap() as usize)
            .sum()
    };
    let start = Instant::now();
    while done() < s.want && start.elapsed() < Duration::from_secs(60) {
        for (vm, session) in vms.iter().zip(&sessions) {
            for line in session.pump_until(vm, Instant::now() + Duration::from_millis(5)) {
                assert!(!line.contains("callback:"), "{line}");
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(done() >= s.want, "{name}: {} of {}", done(), s.want);
    let mut sizes: Vec<isize> = PEAK_SIZES
        .iter()
        .map(|s| s.load(Ordering::Relaxed))
        .filter(|s| *s > 0)
        .collect();
    sizes.sort_unstable_by(|a, b| b.cmp(a));
    println!(
        "{}",
        json!({
            "measured": name,
            "peak": PEAK.load(Ordering::Relaxed),
            "held": HELD.load(Ordering::Relaxed),
            "over": OVER.load(Ordering::Relaxed),
            "allowed": allowed,
            "own": OWN_PEAK.load(Ordering::Relaxed),
            "sizes": sizes,
            "own_counted": own,
            "quiet": quiet.0,
            "quiet_held": quiet.1,
        })
    );
}

/// What may be live past what the budget holds, whatever the scenario: what
/// a request's task is itself. While it runs, its own state (3744 bytes when
/// this was written), which is freed just after its connection's count is
/// given back; once it is done and until its callback ran, a few hundred
/// bytes. A resource has at most `open` of those running, the server 128.
/// A request that waits in line has no such state yet: it is made when the
/// request starts, and what waits is within what the request counts (the
/// two scenarios with a full line).
/// The scenarios here stay under half of this.
const SLACK: isize = 16 << 10;

#[test]
fn the_budget_holds_more_than_the_allocator_sees() {
    if std::env::var_os(CHILD).is_some() {
        return;
    }
    let exe = std::env::current_exe().unwrap();
    // As many at once as this machine has processors, so that none waits
    // long for one: a script that is slow to load is stopped, and what a
    // child measures is not what its neighbours do.
    let at_once = std::thread::available_parallelism().map_or(2, |n| n.get());
    let mut runs = Vec::new();
    for names in NAMES.chunks(at_once) {
        let started: Vec<_> = names
            .iter()
            .map(|(name, _)| {
                let exe = exe.clone();
                std::thread::spawn(move || {
                    let out = std::process::Command::new(exe)
                        .args(["network::measure::child", "--exact", "--nocapture"])
                        .env(CHILD, name)
                        .output()
                        .unwrap();
                    let text = String::from_utf8_lossy(&out.stdout).into_owned();
                    let line = text.lines().find(|l| l.contains("\"measured\""));
                    let Some(line) = line else {
                        panic!("{name}: {text}\n{}", String::from_utf8_lossy(&out.stderr));
                    };
                    serde_json::from_str::<serde_json::Value>(line).unwrap()
                })
            })
            .collect();
        runs.extend(started.into_iter().map(|run| run.join().unwrap()));
    }
    let mut bad = Vec::new();
    println!(
        "| scenario | peak in memory | counted then | most past the count, of allowed | connections' own at most | counted for them | used |"
    );
    println!("|---|---|---|---|---|---|---|");
    let mut sizes = Vec::new();
    for m in runs {
        let n = |k: &str| m[k].as_i64().unwrap() as isize;
        println!(
            "| {} | {} | {} | {} of {} | {} | {} | {:.1} % |",
            m["measured"].as_str().unwrap(),
            n("peak"),
            n("held"),
            n("over"),
            n("allowed"),
            n("own"),
            n("own_counted"),
            100.0 * n("own") as f64 / n("own_counted").max(1) as f64,
        );
        if m["measured"].as_str().unwrap().ends_with(ALONE) {
            sizes.push(format!("{}: {}", m["measured"], m["sizes"]));
        }
        // Both ways: nothing past what is counted, and the connections'
        // own buffers within what stands for them.
        if n("over") > n("allowed") || n("own") > n("own_counted") + SLACK {
            bad.push(m);
        }
    }
    for line in sizes {
        println!("{line}");
    }
    for (name, aim) in NAMES.iter().filter(|(_, aim)| !aim.is_empty()) {
        println!("{name}: aimed at {aim}");
    }
    assert!(bad.is_empty(), "more in memory than counted: {bad:#?}");
}
