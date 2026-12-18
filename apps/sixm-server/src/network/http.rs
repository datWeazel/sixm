//! One web request: checked, connected to the checked addresses, redirects
//! followed by hand and checked the same way, the reply read up to a limit.
//!
//! HTTP/1.1 is `hyper`'s, over connections we open ourselves, so nothing
//! looks a name up behind our back. TLS is rustls with ring and the
//! `webpki-roots` authorities: a certificate is always checked.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::Method;
use hyper::body::Body as _;
use hyper::header::{HOST, HeaderName, HeaderValue, LOCATION, USER_AGENT};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncWrite};

use super::policy::{self, Host, Policy, Target, Url};
use super::{Budget, Hold, STAGING};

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

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    /// Lowercase names; a name sent more than once is one, its values joined
    /// with `, `.
    pub headers: Vec<(String, String)>,
    pub body: Bytes,
    /// The body's bytes in the resource's budget, until it is handed over.
    pub hold: Hold,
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
        Net {
            policy,
            tls: Arc::new(tls),
            seen: Default::default(),
        }
    }

    /// Runs `req` for `resource`, all of it within `limits.timeout`. `sent`
    /// holds its bytes in `budget` until the last reply is in; then they are
    /// given back, and its body is read once `budget` has room. Lines for the
    /// owner's log go to `notes`: the first connection of a resource to a
    /// host, and the first refusal.
    pub async fn perform(
        &self,
        resource: &str,
        req: Request,
        sent: Hold,
        limits: &Limits,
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
        tokio::time::timeout(limits.timeout, self.follow(resource, req, sent, &at, notes))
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
        mut req: Request,
        sent: Hold,
        at: &Reader<'_>,
        notes: &mut Vec<String>,
    ) -> Result<Response, String> {
        let mut hops = 0;
        loop {
            let reply = self.once(resource, &req, notes).await?;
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
                return at.read(reply, sent).await;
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
                return at.read(reply, sent).await;
            }
            drop(reply);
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
                req.body = Bytes::new();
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
        notes: &mut Vec<String>,
    ) -> Result<hyper::Response<hyper::body::Incoming>, String> {
        let target = &req.url.target;
        let tcp = self.dial(resource, &req.url, notes).await?;
        if !req.url.scheme.tls() {
            return exchange(tcp, req).await;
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
        exchange(tls, req).await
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
            Ok(s) => return Ok(s),
            Err(e) => last = e,
        }
    }
    Err(last)
}

async fn exchange<T>(io: T, req: &Request) -> Result<hyper::Response<hyper::body::Incoming>, String>
where
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    // What it reads before the body is ours is held to STAGING, which the
    // request counts.
    let (mut send, conn) = hyper::client::conn::http1::Builder::new()
        .max_buf_size(STAGING)
        .max_header_size(STAGING)
        .handshake(TokioIo::new(io))
        .await
        .map_err(|e| format!("HTTP: {e}"))?;
    // Ends with the request: when the reply is read or dropped.
    tokio::spawn(async move {
        let _ = conn.await;
    });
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
    let out = out
        .body(Full::new(req.body.clone()))
        .map_err(|e| format!("not a request: {e}"))?;
    send.send_request(out)
        .await
        .map_err(|e| format!("HTTP: {e}"))
}

/// Reads replies into the resource's budget.
struct Reader<'a> {
    limits: &'a Limits,
    budget: &'a Budget,
    /// Set while waiting for room, so a timeout says so.
    room: &'a AtomicBool,
}

impl Reader<'_> {
    /// The reply, once the budget has room for all its body may hold: its
    /// length when given, else `response_bytes`. Room taken in one go, so
    /// half-read replies can't hold it all while none can finish.
    /// `sent` holds the request and its connection's STAGING. The request's
    /// part is let go first: one waiting for room must not hold what the
    /// others need. The rest stays for the head and the buffer.
    async fn read(
        &self,
        reply: hyper::Response<hyper::body::Incoming>,
        mut sent: Hold,
    ) -> Result<Response, String> {
        sent.keep(STAGING);
        let most = self.limits.response_bytes;
        let size = match reply.body().size_hint().exact() {
            Some(n) if n > most as u64 => {
                return Err(format!("the reply is larger than {most} bytes"));
            }
            Some(n) => n as usize,
            None => most,
        };
        self.room.store(true, Ordering::Relaxed);
        sent.merge(self.budget.take(size).await);
        self.room.store(false, Ordering::Relaxed);
        read(reply, most, sent).await
    }
}

async fn read(
    reply: hyper::Response<hyper::body::Incoming>,
    most: usize,
    mut hold: Hold,
) -> Result<Response, String> {
    let status = reply.status().as_u16();
    let mut headers: Vec<(String, String)> = Vec::new();
    for (n, v) in reply.headers() {
        let v = String::from_utf8_lossy(v.as_bytes());
        match headers.iter_mut().find(|(k, _)| k == n.as_str()) {
            Some((_, all)) => {
                all.push_str(", ");
                all.push_str(&v);
            }
            None => headers.push((n.as_str().to_owned(), v.into_owned())),
        }
    }
    let body = Limited::new(reply.into_body(), most)
        .collect()
        .await
        .map_err(|e| {
            if e.is::<http_body_util::LengthLimitError>() {
                format!("the reply is larger than {most} bytes")
            } else {
                format!("reading the reply: {e}")
            }
        })?;
    let body = body.to_bytes();
    // What stays until the script has it: the headers and the body.
    let head: usize = headers.iter().map(|(n, v)| n.len() + v.len() + 4).sum();
    hold.keep(head + body.len());
    Ok(Response {
        status,
        headers,
        body,
        hold,
    })
}
