//! One WebSocket: checked and connected like a web request ([`Net::dial`]),
//! then text messages both ways until one side closes.
//!
//! The handshake and the frames are `tokio-tungstenite`'s, over the connection
//! we opened to the checked addresses: it never looks a name up itself. TLS is
//! ours too (rustls, ring, the public authorities). Only text messages: a
//! binary one closes the socket with 1003. Redirects are not followed.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use futures_util::{Sink, SinkExt, Stream, StreamExt};
use hyper::header::{HeaderName, HeaderValue};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, timeout};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::{Connector, WebSocketStream, client_async_tls_with_config};

use super::http::Net;
use super::policy::Url;
use super::{Budget, Hold, Paid, WS_READ, Wake, clip, counted};

/// How long the script waits for the other side's answer to its close.
const CLOSE_WAIT: Duration = Duration::from_secs(5);
/// How long a stopping resource's close may take to go out. Nothing waits
/// for the answer.
const GOING_AWAY: Duration = Duration::from_secs(1);
/// The longest reason a close frame carries.
pub const MOST_REASON: usize = 123;

/// When a quiet socket is pinged, and when one that stays quiet is given up.
#[derive(Clone, Copy, Debug)]
pub struct Beat {
    pub ping_after: Duration,
    pub dead_after: Duration,
}

impl Default for Beat {
    fn default() -> Self {
        Beat {
            ping_after: Duration::from_secs(20),
            dead_after: Duration::from_secs(60),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub message_bytes: usize,
    /// For all of opening: finding the host, connecting, TLS and handshake.
    pub timeout: Duration,
    pub beat: Beat,
}

/// What the script hears of a socket, in order.
#[derive(Debug)]
pub enum Event {
    Open,
    /// With its room in the resource's budget, until the script has it.
    Message(Paid<String>),
    /// The end of a socket that opened, always last.
    Close(u16, String),
    /// Before `Open`: the end of the socket. After it: followed by `Close`.
    Error(String),
    /// A line for the owner's log, not for the script.
    Log(String),
}

/// Where a socket puts what the script hears. Whatever is put there is
/// said to be ready ([`Wake`]), so its callback need not wait for the next
/// look.
pub struct Told {
    events: mpsc::Sender<Event>,
    wake: Wake,
}

impl Told {
    pub fn new(events: mpsc::Sender<Event>, wake: Wake) -> Told {
        Told { events, wake }
    }

    async fn send(&self, event: Event) -> Result<(), mpsc::error::SendError<Event>> {
        let sent = self.events.send(event).await;
        self.wake.now();
        sent
    }

    /// Room for one event; say `told` once it is sent.
    async fn reserve(&self) -> Result<mpsc::Permit<'_, Event>, mpsc::error::SendError<()>> {
        self.events.reserve().await
    }

    fn told(&self) {
        self.wake.now();
    }
}

/// The script closes the socket, or its resource stops.
#[derive(Debug)]
pub struct Shut {
    pub code: u16,
    pub reason: String,
    /// The resource stops: no one hears what follows.
    pub going_away: bool,
}

#[derive(Clone, Debug)]
pub struct Ask {
    pub url: Url,
    /// Checked by the caller; never the handshake's own.
    pub headers: Vec<(HeaderName, HeaderValue)>,
}

#[derive(Debug)]
pub(super) enum End {
    Shut(Shut),
    /// The script's side is gone.
    Gone,
    /// The other side closed.
    Closed(u16, String),
    /// We end it: with a close code sent, or the connection is broken.
    Fail(String, Option<u16>),
}

/// What a script gives a socket to send, with its room in the resource's
/// budget until it went out. Its copy in the write buffer is the socket's.
pub type Out = Paid<String>;

/// Runs one socket for `resource` until it ends. `events` are the script's,
/// `out` its messages to send. `room` is the socket's in the budget
/// (`Settings::socket`): for the connection and every buffer on it, from
/// before it connects until all of it is freed. `asked` is the handshake's
/// headers and their room. A message that came in waits for room in `budget`
/// for the script's copy.
#[allow(clippy::too_many_arguments)]
pub async fn run(
    room: Hold,
    net: Arc<Net>,
    resource: String,
    asked: (Ask, Hold),
    limits: Limits,
    budget: Budget,
    events: Told,
    out: mpsc::Receiver<Out>,
    shut: oneshot::Receiver<Shut>,
) {
    live(net, resource, asked, limits, budget, events, out, shut).await;
    // Only now: the connection is freed.
    drop(room);
}

#[allow(clippy::too_many_arguments)]
async fn live(
    net: Arc<Net>,
    resource: String,
    asked: (Ask, Hold),
    limits: Limits,
    budget: Budget,
    events: Told,
    mut out: mpsc::Receiver<Out>,
    mut shut: oneshot::Receiver<Shut>,
) {
    let mut notes = Vec::new();
    let opened = tokio::select! {
        r = timeout(limits.timeout, open(&net, &resource, &asked.0, &limits, &mut notes)) => Some(r),
        // Closed or stopped before it opened: nothing more to say.
        _ = &mut shut => None,
    };
    drop(asked);
    for line in notes {
        let _ = events.send(Event::Log(clip(line))).await;
    }
    let mut ws = match opened {
        None => return,
        Some(Err(_)) => {
            let seconds = limits.timeout.as_secs_f32();
            let _ = events
                .send(Event::Error(format!("no answer within {seconds} s")))
                .await;
            return;
        }
        Some(Ok(Err(e))) => {
            let _ = events.send(Event::Error(clip(e))).await;
            return;
        }
        Some(Ok(Ok(ws))) => ws,
    };
    let end = match events.send(Event::Open).await {
        Ok(()) => talk(&mut ws, &limits, &budget, &events, &mut out, &mut shut).await,
        Err(_) => End::Gone,
    };
    match end {
        End::Closed(code, reason) => {
            // tungstenite answered the close; let it finish.
            let _ = timeout(CLOSE_WAIT, async { while ws.next().await.is_some() {} }).await;
            let _ = events.send(Event::Close(code, reason)).await;
        }
        End::Gone => close(&mut ws, 1001, "", false).await,
        End::Shut(s) if s.going_away => close(&mut ws, s.code, &s.reason, false).await,
        End::Shut(s) => {
            // What the script sent before it closed goes first.
            let _ = timeout(CLOSE_WAIT, async {
                while let Ok(m) = out.try_recv() {
                    let (text, hold) = m.open();
                    let sent = ws.send(Message::text(text)).await;
                    drop(hold);
                    if sent.is_err() {
                        break;
                    }
                }
            })
            .await;
            close(&mut ws, s.code, &s.reason, true).await;
            let _ = events.send(Event::Close(s.code, s.reason)).await;
        }
        End::Fail(error, sent) => {
            let error = clip(error);
            if let Some(code) = sent {
                close(&mut ws, code, &error, true).await;
            }
            let _ = events.send(Event::Error(error.clone())).await;
            let _ = events.send(Event::Close(sent.unwrap_or(1006), error)).await;
        }
    }
}

/// A WebSocket over a watched connection, with TLS or without.
pub(super) type Over<T> = WebSocketStream<tokio_tungstenite::MaybeTlsStream<Watched<T>>>;
type Socket = Over<tokio::net::TcpStream>;

/// A connection that keeps when bytes last left it and last came: the signs
/// that the other side is there, whether or not a whole message got through
/// yet. Around the TCP connection, under TLS: a write to TLS is done once
/// rustls has the bytes, which says nothing of the other side; here a write
/// is done once the system took them to send, which it does only as the
/// other side takes what went before.
pub(super) struct Watched<S> {
    inner: S,
    wrote: Instant,
    read: Instant,
}

impl<S> Watched<S> {
    pub(super) fn new(inner: S) -> Self {
        let now = Instant::now();
        Watched {
            inner,
            wrote: now,
            read: now,
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Watched<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let done = Pin::new(&mut self.inner).poll_read(cx, buf);
        if buf.filled().len() > before {
            self.read = Instant::now();
        }
        done
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Watched<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let done = Pin::new(&mut self.inner).poll_write(cx, buf);
        if matches!(done, Poll::Ready(Ok(n)) if n > 0) {
            self.wrote = Instant::now();
        }
        done
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let done = Pin::new(&mut self.inner).poll_write_vectored(cx, bufs);
        if matches!(done, Poll::Ready(Ok(n)) if n > 0) {
            self.wrote = Instant::now();
        }
        done
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

async fn open(
    net: &Net,
    resource: &str,
    ask: &Ask,
    limits: &Limits,
    notes: &mut Vec<String>,
) -> Result<Socket, String> {
    let tcp = Watched::new(net.dial(resource, &ask.url, notes).await?);
    let target = &ask.url.target;
    let mut req = ask
        .url
        .to_string()
        .into_client_request()
        .map_err(|e| format!("{} is not an address: {e}", ask.url))?;
    for (n, v) in &ask.headers {
        req.headers_mut().append(n.clone(), v.clone());
    }
    // The limits `Settings::socket` counts on. A message is written as soon
    // as it is in the write buffer, so that holds one, and a pong.
    let config = WebSocketConfig::default()
        .max_message_size(Some(limits.message_bytes))
        .max_frame_size(Some(limits.message_bytes))
        .read_buffer_size(WS_READ)
        .write_buffer_size(0)
        .max_write_buffer_size(limits.message_bytes + 1024);
    let (ws, _) =
        client_async_tls_with_config(req, tcp, Some(config), Some(Connector::Rustls(net.tls())))
            .await
            .map_err(|e| match e {
                tungstenite::Error::Http(r) => {
                    format!("{target} answered {}, not a WebSocket", r.status())
                }
                e => format!("WebSocket with {target}: {e}"),
            })?;
    Ok(ws)
}

type Paying = Pin<Box<dyn Future<Output = Hold> + Send>>;

pub(super) async fn talk<T>(
    ws: &mut Over<T>,
    limits: &Limits,
    budget: &Budget,
    events: &Told,
    out: &mut mpsc::Receiver<Out>,
    shut: &mut oneshot::Receiver<Shut>,
) -> End
where
    T: AsyncRead + AsyncWrite + Unpin,
{
    let beat = limits.beat;
    // A message read is the connection's, counted in the socket's room,
    // until the budget has room for the script's copy (`read`, `paying`).
    // The copy then waits for room in the script's queue (`waiting`).
    // Nothing more is read meanwhile, so a slow script slows the other side
    // instead of filling memory.
    let mut read: Option<tungstenite::Utf8Bytes> = None;
    let mut paying: Option<Paying> = None;
    let mut waiting: Option<Event> = None;
    // When the other side last showed it is there: a message or a pong
    // came, any bytes came, or it took bytes of a message of ours.
    let mut heard = Instant::now();
    let mut pinged = false;
    // A message or a ping on its way out, with what it counts and when it
    // began. It goes while the other side's messages come in: a peer that
    // sends all it has before it reads would otherwise wait for us while we
    // wait for it. One at a time, so the connection never holds more to
    // write than the socket's room counts.
    let mut going: Option<(Option<Hold>, Instant)> = None;
    let broken = |e: tungstenite::Error| End::Fail(format!("the connection broke: {e}"), None);
    loop {
        let reading = read.is_none() && waiting.is_none();
        // Bytes that came are a sign, and so are bytes of a message that
        // left: the system sends more only as the other side takes them. A
        // ping that left is not: it is the question, not the answer.
        let sign = moved(ws, &going);
        if sign > heard {
            heard = sign;
            pinged = false;
        }
        // Given up when nothing of it is taken for `dead_after` in which
        // nothing came from the other side either.
        let stuck = going.as_ref().map_or(heard, |(_, since)| heard.max(*since)) + beat.dead_after;
        let quiet = heard
            + if pinged {
                beat.dead_after
            } else {
                beat.ping_after
            };
        tokio::select! {
            biased;
            s = &mut *shut => return s.map_or(End::Gone, End::Shut),
            hold = async { paying.as_mut().expect("paying").await }, if paying.is_some() => {
                paying = None;
                let text = read.take().expect("read");
                // Exactly its size, and the connection's copy let go.
                let copy = counted(|| text.as_str().to_owned());
                drop(text);
                waiting = Some(Event::Message(Paid::new(copy, hold)));
                // Not read while waiting: the quiet starts again.
                heard = Instant::now();
                pinged = false;
            },
            room = events.reserve(), if waiting.is_some() => match room {
                Ok(room) => {
                    room.send(waiting.take().expect("waiting"));
                    events.told();
                    // Not read while waiting: the quiet starts again.
                    heard = Instant::now();
                    pinged = false;
                }
                Err(_) => return End::Gone,
            },
            _ = tokio::time::sleep_until(stuck), if going.is_some() => {
                // Unless bytes moved meanwhile, which no turn of this loop
                // saw: then the time starts again from there.
                if moved(ws, &going) <= heard {
                    return quiet_end(beat);
                }
            },
            text = out.recv(), if going.is_none() => match text {
                Some(m) => {
                    let (text, hold) = m.open();
                    if let Err(e) = Pin::new(&mut *ws).start_send(Message::text(text)) {
                        return broken(e);
                    }
                    going = Some((Some(hold), Instant::now()));
                }
                None => return End::Gone,
            },
            (gone, came) = both(ws, going.is_some(), reading), if going.is_some() || reading => {
                // What came first: a close that came says more than the
                // write that failed after it.
                if let Some(m) = came {
                heard = Instant::now();
                pinged = false;
                match m {
                    Some(Ok(Message::Text(t))) => {
                        paying = Some(Box::pin(budget.take(t.len())));
                        read = Some(t);
                    }
                    Some(Ok(Message::Binary(_))) => {
                        return End::Fail("binary messages are not supported".into(), Some(1003));
                    }
                    Some(Ok(Message::Close(f))) => {
                        return match f {
                            Some(f) => End::Closed(f.code.into(), f.reason.to_string()),
                            None => End::Closed(1005, String::new()),
                        };
                    }
                    Some(Ok(_)) => {}
                    Some(Err(tungstenite::Error::Capacity(_))) => {
                        return End::Fail(
                            format!(
                                "a message is larger than {} bytes ([network] message_bytes)",
                                limits.message_bytes
                            ),
                            Some(1009),
                        );
                    }
                    Some(Err(e)) => return broken(e),
                    None => return End::Fail("the connection ended without a close".into(), None),
                }
                }
                match gone {
                    Some(Ok(())) => {
                        // Its last bytes left just now.
                        let sign = moved(ws, &going);
                        if sign > heard {
                            heard = sign;
                            pinged = false;
                        }
                        going = None;
                    }
                    Some(Err(e)) => return broken(e),
                    None => {}
                }
            },
            _ = tokio::time::sleep_until(quiet), if reading => {
                if moved(ws, &going) > heard {
                    continue;
                }
                if pinged {
                    return quiet_end(beat);
                }
                // With a message still on its way out, that is the question
                // asked: no ping behind it.
                if going.is_none() {
                    if let Err(e) = Pin::new(&mut *ws).start_send(Message::Ping(Default::default())) {
                        return broken(e);
                    }
                    going = Some((None, Instant::now()));
                }
                pinged = true;
            }
        }
    }
}

/// When bytes last showed the other side is there: any that came, and
/// those that left while a message, not a ping, is on its way out.
fn moved<T>(ws: &Over<T>, going: &Option<(Option<Hold>, Instant)>) -> Instant
where
    T: AsyncRead + AsyncWrite + Unpin,
{
    let tcp = ws.get_ref().get_ref();
    match going {
        Some((Some(_), _)) => tcp.read.max(tcp.wrote),
        _ => tcp.read,
    }
}

type Came = Option<Result<Message, tungstenite::Error>>;

/// Writes what is on its way out (`going`) and reads (`reading`), both each
/// time, so neither waits for the other: reading goes on while a write
/// waits for the other side, and a write goes on however much comes in.
/// Returns whether the write is done, and what came.
async fn both<S>(
    ws: &mut WebSocketStream<S>,
    going: bool,
    reading: bool,
) -> (Option<Result<(), tungstenite::Error>>, Option<Came>)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    std::future::poll_fn(|cx| {
        let gone = match going.then(|| Pin::new(&mut *ws).poll_flush(cx)) {
            Some(Poll::Ready(gone)) => Some(gone),
            _ => None,
        };
        let came = match reading.then(|| Pin::new(&mut *ws).poll_next(cx)) {
            Some(Poll::Ready(came)) => Some(came),
            _ => None,
        };
        if gone.is_none() && came.is_none() {
            return Poll::Pending;
        }
        Poll::Ready((gone, came))
    })
    .await
}

fn quiet_end(beat: Beat) -> End {
    let seconds = beat.dead_after.as_secs_f32();
    End::Fail(format!("no answer for {seconds} s"), None)
}

/// Sends a close; with `answer`, waits a while for the other side's.
async fn close<S>(ws: &mut WebSocketStream<S>, code: u16, reason: &str, answer: bool)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut end = reason.len().min(MOST_REASON);
    while !reason.is_char_boundary(end) {
        end -= 1;
    }
    let frame = CloseFrame {
        code: CloseCode::from(code),
        reason: reason[..end].to_owned().into(),
    };
    let wait = if answer { CLOSE_WAIT } else { GOING_AWAY };
    let _ = timeout(wait, async {
        if ws.close(Some(frame)).await.is_ok() && answer {
            while let Some(Ok(_)) = ws.next().await {}
        }
    })
    .await;
}
