//! One web request: checked, connected to the checked addresses, redirects
//! followed by hand and checked the same way, the reply read up to a limit.
//!
//! HTTP/1.1 is `hyper`'s, over connections we open ourselves, so nothing
//! looks a name up behind our back. TLS is rustls with ring and the
//! `webpki-roots` authorities: a certificate is always checked.

use std::collections::HashSet;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::Method;
use hyper::body::{Body as _, Frame, Incoming, SizeHint};
use hyper::header::{HOST, HeaderMap, HeaderName, HeaderValue, LOCATION, USER_AGENT};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncWrite};

use super::policy::{self, Host, Policy, Target, Url};
use super::{Budget, HEAD, Hold, LINK, counted};

/// Redirects followed before giving up.
pub const MAX_REDIRECTS: usize = 5;
/// Targets remembered for the log; past that, no more first-time lines.
const MOST_SEEN: usize = 4096;

#[derive(Clone, Debug)]
pub struct Limits {
    pub response_bytes: usize,
    pub timeout: Duration,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub method: Method,
    pub url: Url,
    /// Checked by the caller; never `Host`, `Content-Length`,
    /// `Transfer-Encoding` or `Connection`.
    pub headers: Vec<(HeaderName, HeaderValue)>,
    pub body: Bytes,
    pub redirect: Redirect,
}

/// Which redirects a request follows. The other side picks where a redirect
/// goes, so by default the script's data only goes on to where it was sent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Redirect {
    /// Only to the same scheme, host and port.
    #[default]
    SameOrigin,
    /// Also to another origin the resource may reach. What proves who we are
    /// stays with the first one; the other headers and the body go on.
    Follow,
    /// None: the redirect is the reply.
    Manual,
}

impl Redirect {
    pub fn read(text: &str) -> Option<Redirect> {
        Some(match text {
            "same-origin" => Redirect::SameOrigin,
            "follow" => Redirect::Follow,
            "manual" => Redirect::Manual,
            _ => return None,
        })
    }

    /// Whether a redirect from `from` to `to` is followed. An error when it
    /// never may be: a public host sending the request into the server's own
    /// network.
    pub fn takes(self, from: &Url, to: &Url) -> Result<bool, String> {
        if self == Redirect::Manual {
            return Ok(false);
        }
        if from.same_origin(to) {
            return Ok(true);
        }
        // The owner's entries for local hosts are for asking them directly.
        if !from.target.host.local() && to.target.host.local() {
            return Err(format!(
                "a redirect from {} to {} is refused: a public host never sends a request into the server's own network",
                from.target, to.target
            ));
        }
        Ok(self == Redirect::Follow)
    }
}

/// A request's body and its room in the budget, ours alone. `hyper` never
/// has it: its connection reads it through a [`Body`], a piece at a time. So
/// it is freed when we say, whatever the connection still has to send.
struct Sent {
    bytes: Bytes,
    /// After the bytes: given back after they are freed.
    _hold: Hold,
}

type Shared = Arc<Mutex<Option<Sent>>>;

/// The owner's end of a [`Sent`]: dropping it frees the body.
struct Owned(Shared, usize);

impl Owned {
    fn new(bytes: Bytes, hold: Hold) -> Owned {
        let size = bytes.len();
        let sent = (size > 0).then_some(Sent { bytes, _hold: hold });
        Owned(Arc::new(Mutex::new(sent)), size)
    }

    /// Frees the body now. A connection still sending it sends no more.
    fn free(&mut self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take();
        self.1 = 0;
    }

    /// The body for one connection to send, from its start.
    fn body(&self) -> Body {
        Body {
            from: self.0.clone(),
            at: 0,
            size: self.1,
        }
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        self.free()
    }
}

/// The most of a request's body `hyper` is given at once, as a copy. It asks
/// for more only while it has less than its `max_buf_size` waiting, so a
/// connection never holds more than two pieces ([`LINK`] counts them).
const PIECE: usize = HEAD;

/// What `hyper` sends as a request's body: copies of a [`Sent`], piece by
/// piece. Once the owner freed it, nothing more comes and nothing ends.
pub struct Body {
    from: Shared,
    at: usize,
    size: usize,
}

impl hyper::body::Body for Body {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        if self.at == self.size {
            return Poll::Ready(None);
        }
        let end = (self.at + PIECE).min(self.size);
        let piece = match &*self.from.lock().unwrap_or_else(|e| e.into_inner()) {
            Some(sent) => Bytes::copy_from_slice(&sent.bytes[self.at..end]),
            // Freed: the reply is in and the rest is not sent. The
            // connection goes on reading, and is closed after.
            None => return Poll::Pending,
        };
        self.at = end;
        Poll::Ready(Some(Ok(Frame::data(piece))))
    }

    fn is_end_stream(&self) -> bool {
        self.at == self.size
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact((self.size - self.at) as u64)
    }
}

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    /// Lowercase names; a name sent more than once is one, its values joined
    /// with `, `.
    pub headers: Vec<(String, String)>,
    pub body: Bytes,
    /// What the headers and the body take, until the script has them. The
    /// last field: given back after they are freed. Held, never read.
    #[allow(dead_code)]
    pub hold: Hold,
}

/// One connection with a reply's head on it, and its room in the budget.
struct Link {
    reply: hyper::Response<Incoming>,
    conn: Conn,
    /// LINK, for as long as the connection lives. The last field: given back
    /// after the connection is freed.
    hold: Hold,
}

/// `hyper`'s side of a connection: it reads and writes only while this is
/// polled ([`drive`]), and owns the connection and every buffer on it. Never
/// a task of its own: it is dropped with the request it serves. None once it
/// ended.
type Conn = Option<Pin<Box<dyn Future<Output = ()> + Send>>>;

impl Link {
    /// Ends the connection. Its room, for the next one.
    fn end(self) -> Hold {
        let Link { reply, conn, hold } = self;
        drop((reply, conn));
        hold
    }
}

/// Runs `work`, and the connection it needs with it.
async fn drive<T>(conn: &mut Conn, work: impl Future<Output = T>) -> T {
    tokio::pin!(work);
    loop {
        let Some(c) = conn.as_mut() else {
            return work.await;
        };
        tokio::select! {
            biased;
            r = &mut work => return r,
            _ = c => {}
        }
        *conn = None;
    }
}

/// The public authorities a certificate must come from.
pub fn tls_roots() -> rustls::RootCertStore {
    rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    }
}

/// What every request shares: the entries, TLS, and who has connected where.
/// What the log said about a resource and a target.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Mark {
    Allowed,
    Refused,
    /// A redirect from it to this target was not followed.
    Stayed(Target),
}

pub struct Net {
    policy: Policy,
    tls: Arc<rustls::ClientConfig>,
    /// (resource, target, what) already in the log.
    seen: Mutex<HashSet<(String, Target, Mark)>>,
}

impl Net {
    pub fn new(policy: Policy, roots: rustls::RootCertStore) -> Net {
        let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .expect("ring has TLS 1.2 and 1.3")
        .with_root_certificates(roots)
        .with_no_client_auth();
        tls.alpn_protocols = vec![b"http/1.1".to_vec()];
        // No sessions kept to take up again: the tickets a host hands out
        // would stay in memory past its connection, at a size the host
        // picks, and no budget would count them. Every connection shakes
        // hands in full.
        tls.resumption = rustls::client::Resumption::disabled();
        Net {
            policy,
            tls: Arc::new(tls),
            seen: Default::default(),
        }
    }

    /// Runs `req` for `resource`, all of it by `until`: the request's time
    /// (`limits.timeout`) runs from its call, and it may have waited for a
    /// free connection since. `sent` is its room in `budget`: LINK for its
    /// connection, its body's length, and the rest for its head. Each part
    /// is given back when what it counts is freed; the reply is read once
    /// `budget` has room for it. Lines for the owner's log go to `notes`:
    /// the first connection of a resource to a host, and the first refusal.
    #[allow(clippy::too_many_arguments)]
    pub async fn perform(
        &self,
        resource: &str,
        req: Request,
        sent: Hold,
        limits: &Limits,
        until: tokio::time::Instant,
        budget: &Budget,
        notes: &mut Vec<String>,
    ) -> Result<Response, String> {
        let seconds = limits.timeout.as_secs_f32();
        let room = AtomicBool::new(false);
        let at = Reader {
            limits,
            budget,
            room: &room,
        };
        tokio::time::timeout_at(until, self.follow(resource, req, sent, &at, notes))
            .await
            .unwrap_or_else(|_| {
                Err(if room.load(Ordering::Relaxed) {
                    format!(
                        "no room for the reply within {seconds} s: the resource's replies and messages fill [network] queued_bytes"
                    )
                } else {
                    format!("no answer within {seconds} s")
                })
            })
    }

    async fn follow(
        &self,
        resource: &str,
        req: Request,
        sent: Hold,
        at: &Reader<'_>,
        notes: &mut Vec<String>,
    ) -> Result<Response, String> {
        // In this order: what is declared last is dropped first, the request
        // before its room.
        let mut sent = sent;
        let mut req = req;
        // One connection at a time: the next takes over the room of the last.
        let mut room = sent.split(LINK);
        let size = req.body.len();
        let mut body = Owned::new(std::mem::take(&mut req.body), sent.split(size));
        // What is left of `sent` is the head's, kept with `req`.
        let mut hops = 0;
        loop {
            let link = self.once(resource, &req, body.body(), room, notes).await?;
            let reply = &link.reply;
            let code = reply.status().as_u16();
            let location = matches!(code, 301 | 302 | 303 | 307 | 308)
                .then(|| {
                    reply
                        .headers()
                        .get(LOCATION)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_owned)
                })
                .flatten();
            let Some(location) = location.filter(|_| req.redirect != Redirect::Manual) else {
                return at.read(link, (req, sent), body).await;
            };
            if hops == MAX_REDIRECTS {
                return Err(format!("more than {MAX_REDIRECTS} redirects"));
            }
            let next = policy::redirect(&req.url, &location)?;
            if !req.redirect.takes(&req.url, &next)? {
                let (from, to) = (origin(&req.url), origin(&next));
                self.note(
                    resource,
                    &req.url.target,
                    Mark::Stayed(next.target.clone()),
                    notes,
                    || format!("network: a redirect from {from} to {to} was not followed: another origin needs redirect = \"follow\""),
                );
                return at.read(link, (req, sent), body).await;
            }
            room = link.end();
            hops += 1;
            if !req.url.same_origin(&next) {
                // Another host: what proves who we are stays with the first one.
                req.headers.retain(|(n, _)| {
                    !matches!(
                        n.as_str(),
                        "authorization" | "proxy-authorization" | "cookie"
                    )
                });
            }
            if (code == 303 && req.method != Method::HEAD)
                || (matches!(code, 301 | 302) && req.method == Method::POST)
            {
                req.method = Method::GET;
                body.free();
                req.headers
                    .retain(|(n, _)| !n.as_str().starts_with("content-"));
            }
            req.url = next;
        }
    }

    async fn once(
        &self,
        resource: &str,
        req: &Request,
        body: Body,
        room: Hold,
        notes: &mut Vec<String>,
    ) -> Result<Link, String> {
        let target = &req.url.target;
        let tcp = self.dial(resource, &req.url, notes).await?;
        if !req.url.scheme.tls() {
            return exchange(tcp, req, body, room).await;
        }
        let name = match &target.host {
            Host::Name(n) => {
                ServerName::try_from(n.clone()).map_err(|_| format!("{n} is not a host name"))?
            }
            Host::Localhost => ServerName::try_from("localhost").expect("a name"),
            Host::Ip(ip) => ServerName::IpAddress((*ip).into()),
        };
        let tls = tokio_rustls::TlsConnector::from(self.tls.clone())
            .connect(name, tcp)
            .await
            .map_err(|e| format!("TLS with {target}: {e}"))?;
        exchange(tls, req, body, room).await
    }

    /// A connection to `url`'s host for `resource`: checked, looked up once,
    /// to the addresses checked. Logs the first connection and the first
    /// refusal of a resource to a host.
    pub async fn dial(
        &self,
        resource: &str,
        url: &Url,
        notes: &mut Vec<String>,
    ) -> Result<tokio::net::TcpStream, String> {
        let target = &url.target;
        let at = match self.reach(resource, url).await {
            Ok(at) => at,
            Err(e) => {
                self.note(resource, target, Mark::Refused, notes, || {
                    format!("network: refused: {e}")
                });
                return Err(e);
            }
        };
        self.note(resource, target, Mark::Allowed, notes, || {
            format!("network: first connection to {target}")
        });
        connect(&at)
            .await
            .map_err(|e| format!("could not connect to {target}: {e}"))
    }

    /// The TLS setup every connection uses.
    pub fn tls(&self) -> Arc<rustls::ClientConfig> {
        self.tls.clone()
    }

    /// The checked addresses for `url`, looked up once.
    async fn reach(&self, resource: &str, url: &Url) -> Result<Vec<SocketAddr>, String> {
        self.policy.check(resource, url)?;
        let found = match &url.target.host {
            Host::Name(n) => Some(
                tokio::net::lookup_host((n.as_str(), url.target.port))
                    .await
                    .map_err(|_| format!("{n} was not found"))?
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        };
        policy::addresses(&url.target, || found.ok_or_else(|| "not looked up".into()))
    }

    fn note(
        &self,
        resource: &str,
        target: &Target,
        mark: Mark,
        notes: &mut Vec<String>,
        line: impl FnOnce() -> String,
    ) {
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        if seen.len() < MOST_SEEN && seen.insert((resource.to_owned(), target.clone(), mark)) {
            notes.push(line());
        }
    }
}

/// `url` without its path: what the log may show of it.
fn origin(url: &Url) -> String {
    format!("{}://{}", url.scheme.as_str(), url.host_header())
}

async fn connect(at: &[SocketAddr]) -> std::io::Result<tokio::net::TcpStream> {
    let mut last = std::io::Error::other("no address");
    for a in at {
        match tokio::net::TcpStream::connect(a).await {
            Ok(s) => {
                // What we write is whole already (a request, a message):
                // nothing is gained by holding a small piece back for more,
                // and a piece held back waits for the other side to confirm
                // the one before, which it may put off for 40 to 200 ms.
                s.set_nodelay(true)?;
                return Ok(s);
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Sends `req` on `io` and waits for the reply's head. `room` is the
/// connection's (LINK), `io` included: it stays with it, error or not.
async fn exchange<T>(io: T, req: &Request, body: Body, room: Hold) -> Result<Link, String>
where
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    // The limits LINK counts on. `writev`: the body's pieces are queued as
    // they are, never copied again into the write buffer.
    let (mut send, conn) = hyper::client::conn::http1::Builder::new()
        .max_buf_size(HEAD)
        .max_header_size(HEAD)
        .writev(true)
        .handshake(TokioIo::new(io))
        .await
        .map_err(|e| format!("HTTP: {e}"))?;
    let mut conn: Conn = Some(Box::pin(async move {
        let _ = conn.await;
    }));
    let mut out = hyper::Request::builder()
        .method(req.method.clone())
        .uri(req.url.path.as_str())
        .header(HOST, req.url.host_header());
    for (n, v) in &req.headers {
        out = out.header(n, v);
    }
    if !req.headers.iter().any(|(n, _)| n == USER_AGENT) {
        out = out.header(USER_AGENT, "FasterMP");
    }
    let out = out.body(body).map_err(|e| format!("not a request: {e}"))?;
    let reply = drive(&mut conn, send.send_request(out))
        .await
        .map_err(|e| format!("HTTP: {e}"))?;
    Ok(Link {
        reply,
        conn,
        hold: room,
    })
}

/// Reads replies into the resource's budget.
struct Reader<'a> {
    limits: &'a Limits,
    budget: &'a Budget,
    /// Set while waiting for room, so a timeout says so.
    room: &'a AtomicBool,
}

impl Reader<'_> {
    /// The reply on `link`, read into room of its own. `asked` is the
    /// request and its head's room, `sent` its body.
    ///
    /// Room is taken in one go for all the reply may become, before any of
    /// it exists: its headers as the script gets them, and its body's length
    /// when given, else `response_bytes`. In one go, so half-read replies
    /// can't hold it all while none can finish.
    ///
    /// A request that has to wait for that room frees its body first, so it
    /// holds nothing the others need but its connection: that is what the
    /// start counted on (`Settings::policy`). The reply is in, so the body
    /// did its work. Only a host that answered before it took all of it
    /// misses the rest, which it showed it does not need for its answer.
    async fn read(
        &self,
        link: Link,
        asked: (Request, Hold),
        mut sent: Owned,
    ) -> Result<Response, String> {
        drop(asked);
        // In this order: what is named last is dropped first, the
        // connection before its room.
        let Link {
            hold: _link,
            reply,
            mut conn,
        } = link;
        let most = self.limits.response_bytes;
        let exact = reply.body().size_hint().exact();
        let size = match exact {
            Some(n) if n > most as u64 => {
                return Err(format!("the reply is larger than {most} bytes"));
            }
            Some(n) => n as usize,
            None => most,
        };
        let (parts, mut body) = reply.into_parts();
        let head = head_size(&parts.headers);
        let mut hold = match self.budget.try_take(head + size) {
            Some(hold) => hold,
            None => {
                sent.free();
                self.room.store(true, Ordering::Relaxed);
                let hold = self.budget.take(head + size).await;
                self.room.store(false, Ordering::Relaxed);
                hold
            }
        };
        let status = parts.status.as_u16();
        let headers = counted(|| headers(&parts.headers));
        drop(parts);
        // Each piece is copied into our buffer and let go at once: a piece
        // keeps `hyper`'s whole read buffer alive, however small it is.
        let mut got: Vec<u8> = counted(|| Vec::with_capacity(exact.map_or(0, |_| size)));
        while let Some(frame) = drive(&mut conn, body.frame()).await {
            let frame = frame.map_err(|e| format!("reading the reply: {e}"))?;
            let Ok(data) = frame.into_data() else {
                continue;
            };
            if data.len() > size - got.len() {
                return Err(format!("the reply is larger than {most} bytes"));
            }
            let free = got.capacity() - got.len();
            if free < data.len() {
                // Doubles, but never past the room taken.
                let more = (data.len() - free).max(got.capacity()).max(8 << 10);
                let most = (got.capacity() + more).min(size);
                counted(|| got.reserve_exact(most - got.len()));
            }
            got.extend_from_slice(&data);
        }
        drop((body, conn, sent));
        counted(|| got.shrink_to_fit());
        hold.keep(head + got.capacity());
        Ok(Response {
            status,
            headers,
            body: got.into(),
            hold,
        })
    }
}

/// What one header name and its value take in [`Response::headers`], past
/// their text.
const PAIR: usize = size_of::<(String, String)>();

/// `value` as text: what isn't UTF-8 becomes U+FFFD, three bytes.
fn text(value: &HeaderValue) -> impl Iterator<Item = &str> {
    value.as_bytes().utf8_chunks().flat_map(|c| {
        let bad = (!c.invalid().is_empty()).then_some("\u{FFFD}");
        std::iter::once(c.valid()).chain(bad)
    })
}

/// The length of all `name`'s values, joined with `, `.
fn joined(all: &HeaderMap, name: &HeaderName) -> usize {
    let values = || all.get_all(name).iter();
    let sum: usize = values().flat_map(text).map(str::len).sum();
    sum + 2 * values().count().saturating_sub(1)
}

/// What [`headers`] will take for `all`, to the byte.
fn head_size(all: &HeaderMap) -> usize {
    all.keys()
        .map(|n| PAIR + n.as_str().len() + joined(all, n))
        .sum()
}

/// A reply's headers for the script, in buffers of exactly their size.
fn headers(all: &HeaderMap) -> Vec<(String, String)> {
    let mut list = Vec::with_capacity(all.keys_len());
    for name in all.keys() {
        let mut value = String::with_capacity(joined(all, name));
        for (i, v) in all.get_all(name).iter().enumerate() {
            if i > 0 {
                value.push_str(", ");
            }
            text(v).for_each(|t| value.push_str(t));
        }
        list.push((name.as_str().to_owned(), value));
    }
    list
}
