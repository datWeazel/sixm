//! One WebSocket: checked and connected like a web request ([`Net::dial`]),
//! then text messages both ways until one side closes.
//!
//! The handshake and the frames are `tokio-tungstenite`'s, over the connection
//! we opened to the checked addresses: it never looks a name up itself. TLS is
//! ours too (rustls, ring, the public authorities). Only text messages: a
//! binary one closes the socket with 1003. Redirects are not followed.

use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use hyper::header::{HeaderName, HeaderValue};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, timeout};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::{Connector, WebSocketStream, client_async_tls_with_config};

use super::http::Net;
use super::policy::Url;
use super::{Budget, Hold, STAGING};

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
    /// What the socket holds in the budget to read its next message.
    pub reading: usize,
    /// For all of opening: finding the host, connecting, TLS and handshake.
    pub timeout: Duration,
    pub beat: Beat,
}

/// What the script hears of a socket, in order.
#[derive(Debug)]
pub enum Event {
    Open,
    /// With its bytes in the resource's budget, until it is handed over.
    Message(String, Hold),
    /// The end of a socket that opened, always last.
    Close(u16, String),
    /// Before `Open`: the end of the socket. After it: followed by `Close`.
    Error(String),
    /// A line for the owner's log, not for the script.
    Log(String),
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

enum End {
    Shut(Shut),
    /// The script's side is gone.
    Gone,
    /// The other side closed.
    Closed(u16, String),
    /// We end it: with a close code sent, or the connection is broken.
    Fail(String, Option<u16>),
}

/// What a script gives a socket to send: the text, and its bytes in the
/// resource's budget until it went out.
pub type Out = (String, Hold);

/// Runs one socket for `resource` until it ends. `events` are the script's,
/// `out` its messages to send. `asked` holds the handshake's bytes until it
/// is done; what comes in waits for room in `budget`.
#[allow(clippy::too_many_arguments)]
pub async fn run(
    net: Arc<Net>,
    resource: String,
    (ask, asked): (Ask, Hold),
    limits: Limits,
    budget: Budget,
    events: mpsc::Sender<Event>,
    mut out: mpsc::Receiver<Out>,
    mut shut: oneshot::Receiver<Shut>,
) {
    let mut notes = Vec::new();
    let opened = tokio::select! {
        r = timeout(limits.timeout, open(&net, &resource, &ask, &limits, &mut notes)) => Some(r),
        // Closed or stopped before it opened: nothing more to say.
        _ = &mut shut => None,
    };
    drop((ask, asked));
    for line in notes {
        let _ = events.send(Event::Log(line)).await;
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
            let _ = events.send(Event::Error(e)).await;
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
                while let Ok((text, _hold)) = out.try_recv() {
                    if ws.send(Message::text(text)).await.is_err() {
                        break;
                    }
                }
            })
            .await;
            close(&mut ws, s.code, &s.reason, true).await;
            let _ = events.send(Event::Close(s.code, s.reason)).await;
        }
        End::Fail(error, sent) => {
            if let Some(code) = sent {
                close(&mut ws, code, &error, true).await;
            }
            let _ = events.send(Event::Error(error.clone())).await;
            let _ = events.send(Event::Close(sent.unwrap_or(1006), error)).await;
        }
    }
}

type Socket = WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn open(
    net: &Net,
    resource: &str,
    ask: &Ask,
    limits: &Limits,
    notes: &mut Vec<String>,
) -> Result<Socket, String> {
    let tcp = net.dial(resource, &ask.url, notes).await?;
    let target = &ask.url.target;
    let mut req = ask
        .url
        .to_string()
        .into_client_request()
        .map_err(|e| format!("{} is not an address: {e}", ask.url))?;
    for (n, v) in &ask.headers {
        req.headers_mut().append(n.clone(), v.clone());
    }
    let config = WebSocketConfig::default()
        .max_message_size(Some(limits.message_bytes))
        .max_frame_size(Some(limits.message_bytes))
        .read_buffer_size(STAGING);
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

async fn talk<S>(
    ws: &mut WebSocketStream<S>,
    limits: &Limits,
    budget: &Budget,
    events: &mpsc::Sender<Event>,
    out: &mut mpsc::Receiver<Out>,
    shut: &mut oneshot::Receiver<Shut>,
) -> End
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let beat = limits.beat;
    // Before anything is read, the budget has room for all a message may
    // take while it is read (`room`). A message read keeps its own size and
    // waits for room in the script's queue (`waiting`). Nothing more is read
    // until both are there again, so a slow script slows the other side
    // instead of filling memory.
    let mut room: Option<Hold> = None;
    let mut paying: Option<Paying> = None;
    let mut waiting: Option<Event> = None;
    let mut heard = Instant::now();
    let mut pinged = false;
    let broken = |e: tungstenite::Error| End::Fail(format!("the connection broke: {e}"), None);
    loop {
        if room.is_none() && paying.is_none() && waiting.is_none() {
            paying = Some(Box::pin(budget.take(limits.reading)));
        }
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
                room = Some(hold);
                // Not read while waiting: the quiet starts again.
                heard = Instant::now();
                pinged = false;
            },
            room = events.reserve(), if waiting.is_some() => match room {
                Ok(room) => {
                    room.send(waiting.take().expect("waiting"));
                    // Not read while waiting: the quiet starts again.
                    heard = Instant::now();
                    pinged = false;
                }
                Err(_) => return End::Gone,
            },
            text = out.recv() => match text {
                Some((text, _hold)) => match timeout(beat.dead_after, ws.send(Message::text(text))).await {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => return broken(e),
                    Err(_) => return quiet_end(beat),
                },
                None => return End::Gone,
            },
            m = ws.next(), if room.is_some() => {
                heard = Instant::now();
                pinged = false;
                match m {
                    Some(Ok(Message::Text(t))) => {
                        let text = t.to_string();
                        let mut hold = room.take().expect("room");
                        hold.keep(text.len());
                        waiting = Some(Event::Message(text, hold));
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
            _ = tokio::time::sleep_until(quiet), if room.is_some() => {
                if pinged {
                    return quiet_end(beat);
                }
                match timeout(beat.dead_after, ws.send(Message::Ping(Default::default()))).await {
                    Ok(Ok(())) => pinged = true,
                    Ok(Err(e)) => return broken(e),
                    Err(_) => return quiet_end(beat),
                }
            }
        }
    }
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
