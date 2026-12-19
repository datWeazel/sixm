//! `http.request` for a resource's scripts, and the answers back in its tick.
//!
//! `http.request(options, callback)`: `options` is an address (a GET) or a
//! table with `url`, and `method`, `headers`, `body` and `redirect` if
//! needed. The callback gets `(status, body, headers, error)`; a request that
//! was refused or failed before a reply gets status 0, no body and the reason,
//! as FiveM scripts expect. Every callback comes in a later tick, never during the call.
//!
//! `ws.connect(url, options?, handlers)`: a WebSocket, returned at once as
//! `{send, close}`. `options` may have `headers`; `handlers` may have `open`,
//! `message(text)`, `close(code, reason)` and `error(err)`, all called in a
//! later tick. `send(text)` gives `true`, or `false` and why.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use hyper::Method;
use hyper::header::{HeaderName, HeaderValue};
use mlua::{Function, Table, Value};
use sixm_script::Vm;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};

use super::http::{Redirect, Request, Response};
use super::policy::{self, Scheme};
use super::ws::{self, Event};
use super::{Budget, Engine, HEAD, Hold, LINE, LINK, MOST_SOCKETS, On, Paid, QUEUED, clip};

/// The most headers one request may send.
const MOST_HEADERS: usize = 64;
/// Callbacks one resource may have waiting: of requests that started,
/// answered or not, and as many again of requests that were refused. And
/// the sockets it may have, refused or not. Past it, a call is an error in
/// the script at once: a loop that never yields can't fill the server's
/// memory with refusals.
const MOST_WAITING: usize = 256;
/// What one socket may have waiting for its script before it stops reading.
const SOCKET_EVENTS: usize = 64;
/// The headers a request sets itself; a script's are dropped.
const HTTP_OURS: &[&str] = &["host", "content-length", "transfer-encoding", "connection"];
/// The headers a WebSocket handshake sets itself.
const WS_OURS: &[&str] = &[
    "host",
    "content-length",
    "transfer-encoding",
    "connection",
    "upgrade",
    "sec-websocket-key",
    "sec-websocket-version",
    "sec-websocket-extensions",
];

type Outcome = (Result<Response, String>, Vec<String>);

/// The kinds of callback a session runs, in turn.
const ANSWERS: usize = 0;
const SOCKETS: usize = 1;
/// Then refusals.
const KINDS: usize = 3;

enum State {
    Ready(Outcome),
    Waiting(oneshot::Receiver<Outcome>, tokio::task::AbortHandle),
}

type Queue = Rc<RefCell<VecDeque<(Function, State)>>>;
/// Requests that were refused before they started, with why. Apart from
/// the queue, so they take their own turn: a script that asks for more
/// than it may slows down what it did get by one callback in three at most,
/// and a refusal never waits for the answers and sockets to run dry.
type Refused = Rc<RefCell<VecDeque<(Function, String)>>>;

/// One running resource's requests and sockets.
pub struct Session {
    queue: Queue,
    refused: Refused,
    socks: Socks,
    /// The socket asked first next time, so a busy one doesn't hold the rest.
    turn: Cell<usize>,
    /// The kind of callback asked first next time (`ANSWERS`, `SOCKETS`
    /// or refusals), so no kind holds up the others.
    kind_next: Cell<usize>,
    /// None with the network off. Only the tests look at it.
    #[cfg_attr(not(test), allow(dead_code))]
    budget: Option<Budget>,
    /// The bytes of its requests that wait in line. Only the tests look
    /// at it.
    #[cfg_attr(not(test), allow(dead_code))]
    line: Option<Budget>,
}

impl Session {
    /// Calls its requests off and closes its sockets (1001): their callbacks
    /// never come.
    pub fn stop(&self) {
        for (_, state) in self.queue.borrow_mut().drain(..) {
            if let State::Waiting(_, task) = state {
                task.abort();
            }
        }
        self.refused.borrow_mut().clear();
        for sock in self.socks.borrow_mut().drain(..) {
            let mut sock = sock.borrow_mut();
            if let Some(shut) = sock.shut.take() {
                let _ = shut.send(ws::Shut {
                    code: 1001,
                    reason: String::new(),
                    going_away: true,
                });
            }
            sock.end();
        }
    }

    /// Runs callbacks until `until`, or until nothing is ready. Time is the
    /// only limit: how many fit depends on what the script does in them.
    /// Answers, sockets and refusals take turns, so none waits for the
    /// others to run dry. Returns the lines for the owner's log, whether
    /// the time ended it, so that more may be ready, and whether any
    /// callback ran.
    pub fn pump(&self, vm: &Vm, until: Instant) -> (Vec<String>, bool, bool) {
        let mut lines = Vec::new();
        let mut ran = false;
        // Whether each kind may still have something in this turn. One
        // that had nothing is asked again in the next: what comes meanwhile
        // wakes the loop.
        let mut open = [true; KINDS];
        // Only the refusals there are now: one that a callback here earns
        // comes in a later turn, never during the call that earned it.
        let mut refusals = self.refused.borrow().len();
        loop {
            if Instant::now() >= until {
                return (lines, true, ran);
            }
            let first = self.kind_next.get();
            let Some(kind) = (0..KINDS).map(|k| (first + k) % KINDS).find(|&k| open[k]) else {
                return (lines, false, ran);
            };
            match kind {
                ANSWERS => {
                    let Some((cb, (result, notes))) = self.next() else {
                        open[kind] = false;
                        continue;
                    };
                    lines.extend(notes);
                    if let Err(e) = deliver(vm, cb, result) {
                        lines.push(format!("http callback: {e}"));
                    }
                }
                SOCKETS => {
                    let Some((sock, event)) = self.next_event() else {
                        open[kind] = false;
                        continue;
                    };
                    if let Event::Log(line) = event {
                        lines.push(line);
                        continue;
                    }
                    if let Err(e) = dispatch(vm, &sock, event) {
                        lines.push(format!("ws callback: {e}"));
                    }
                }
                _refusals => {
                    let next = (refusals > 0)
                        .then(|| self.refused.borrow_mut().pop_front())
                        .flatten();
                    let Some((cb, why)) = next else {
                        open[kind] = false;
                        continue;
                    };
                    refusals -= 1;
                    if let Err(e) = deliver(vm, cb, Err(why)) {
                        lines.push(format!("http callback: {e}"));
                    }
                }
            }
            ran = true;
            self.kind_next.set((kind + 1) % KINDS);
        }
    }

    /// The next thing a socket brought, taking turns between sockets.
    /// Sockets that ended leave the list.
    fn next_event(&self) -> Option<(Rc<RefCell<Sock>>, Event)> {
        let mut socks = self.socks.borrow_mut();
        let n = socks.len();
        for k in 0..n {
            let i = (self.turn.get() + k) % n;
            let mut s = socks[i].borrow_mut();
            let event = if let Some(e) = s.refused.take() {
                Some(Event::Error(e))
            } else if let Some(rx) = s.events.as_mut() {
                match rx.try_recv() {
                    Ok(event) => Some(event),
                    Err(mpsc::error::TryRecvError::Empty) => None,
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        s.events = None;
                        None
                    }
                }
            } else {
                None
            };
            if let Some(event) = event {
                drop(s);
                self.turn.set(i + 1);
                return Some((socks[i].clone(), event));
            }
        }
        socks.retain(|s| {
            let mut s = s.borrow_mut();
            let live = s.events.is_some() || s.refused.is_some();
            if !live {
                s.end();
            }
            live
        });
        None
    }

    fn next(&self) -> Option<(Function, Outcome)> {
        let mut queue = self.queue.borrow_mut();
        let i = queue.iter_mut().position(|(_, state)| match state {
            State::Ready(_) => true,
            State::Waiting(rx, _) => match rx.try_recv() {
                Ok(outcome) => {
                    *state = State::Ready(outcome);
                    true
                }
                Err(oneshot::error::TryRecvError::Empty) => false,
                Err(oneshot::error::TryRecvError::Closed) => {
                    *state = State::Ready((Err("the network stopped".into()), Vec::new()));
                    true
                }
            },
        })?;
        match queue.remove(i) {
            Some((cb, State::Ready(outcome))) => Some((cb, outcome)),
            _ => None,
        }
    }
}

/// Runs the callbacks of all of `all` for `time` at most, and shares it:
/// each gets an equal part of what is left, and what one does not need
/// goes to those that still have something, again in equal parts. So a
/// resource with answers waiting always gets its part of every turn,
/// however busy the others are, and none of the time is lost while anyone
/// has work.
///
/// A callback is not cut short, so a part may be one callback more or less.
/// To even that out, the caller starts the next turn behind `last`.
pub fn share<'a>(
    all: impl Iterator<Item = (&'a str, &'a Session, &'a Vm)>,
    time: Duration,
) -> Shared {
    let until = Instant::now() + time;
    let mut shared = Shared::default();
    let mut busy: Vec<_> = all.collect();
    while !busy.is_empty() {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            shared.more = true;
            break;
        }
        let part = left / busy.len() as u32;
        busy.retain(|(name, session, vm)| {
            let (said, more, ran) = session.pump(vm, (Instant::now() + part).min(until));
            if ran {
                shared.last = Some((*name).to_owned());
            }
            shared
                .lines
                .extend(said.into_iter().map(|line| ((*name).to_owned(), line)));
            more
        });
    }
    shared
}

/// What a turn of [`share`] did.
#[derive(Default)]
pub struct Shared {
    /// For the owner's log, with their resource.
    pub lines: Vec<(String, String)>,
    /// The time ended it: more may be ready.
    pub more: bool,
    /// The resource whose callback ran last, if any ran.
    pub last: Option<String>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop()
    }
}

fn deliver(vm: &Vm, cb: Function, result: Result<Response, String>) -> Result<(), String> {
    vm.guarded(|| {
        let lua = vm.lua();
        let made = result.and_then(|r| {
            (|| -> mlua::Result<_> {
                let headers = lua.create_table()?;
                for (k, v) in &r.headers {
                    headers.raw_set(k.as_str(), v.as_str())?;
                }
                let body = lua.create_string(&r.body)?;
                Ok((r.status, body, headers))
            })()
            .map_err(|_| "the reply exceeds the resource's memory".to_owned())
            // In the script's memory now: `r` ends here, its bytes and
            // then their room.
        });
        match made {
            Ok((status, body, headers)) => cb.call::<()>((status, body, headers, Value::Nil)),
            Err(e) => cb.call::<()>((0, Value::Nil, lua.create_table()?, e)),
        }
    })
}

/// A request or socket open on the whole server, given back when it ends.
struct Open(Arc<AtomicUsize>);

impl Open {
    fn take(count: &Arc<AtomicUsize>, most: usize) -> Option<Open> {
        count
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < most).then_some(n + 1)
            })
            .ok()
            .map(|_| Open(count.clone()))
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// What a resource may start or send in a second, filled up again over
/// time.
struct Bucket {
    rate: u32,
    /// The setting it is, for the refusal.
    name: &'static str,
    left: Cell<f64>,
    at: Cell<Instant>,
}

impl Bucket {
    fn new(rate: u32, name: &'static str) -> Bucket {
        Bucket {
            rate,
            name,
            left: Cell::new(f64::from(rate)),
            at: Cell::new(Instant::now()),
        }
    }

    fn take(&self) -> bool {
        let now = Instant::now();
        let rate = f64::from(self.rate);
        let left =
            (self.left.get() + now.duration_since(self.at.get()).as_secs_f64() * rate).min(rate);
        self.at.set(now);
        let ok = left >= 1.0;
        self.left.set(if ok { left - 1.0 } else { left });
        ok
    }
}

/// A resource's two rates. Local and private addresses are the owner's own
/// services, where a core beside the server may be asked for every player's
/// every step. Any other host is somebody else's, and a script that runs
/// away must not flood it. Which of the two a host is shows in its address
/// alone: `[network]` takes a local or private one only as the address
/// itself, never by a name.
struct Rates {
    local: Bucket,
    other: Bucket,
}

impl Rates {
    /// Takes one from the rate for a host that is `local` or not, or says
    /// why not. `what`: "requests" or "messages".
    fn take(&self, local: bool, what: &str) -> Result<(), String> {
        let bucket = if local { &self.local } else { &self.other };
        if bucket.take() {
            return Ok(());
        }
        Err(format!(
            "rate limited: more than {} {what} a second ([network] {})",
            bucket.rate, bucket.name
        ))
    }
}

/// A script's own text for an error message: never more than a few words
/// of it, since errors wait for their callback uncounted.
fn short(text: &str) -> &str {
    let mut end = text.len().min(64);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Reads `http.request`'s options into a request of at most `most` bytes.
/// `room` gives the room for a head and a body of that many bytes, or the
/// reason there is none. It is asked before the headers and the body are
/// copied out of the script: for the most the headers may be, and what
/// they don't take is given back.
fn request(
    options: Value,
    most: usize,
    room: impl FnOnce(usize) -> Result<Hold, String>,
) -> Result<(Request, Hold), String> {
    let bad = |_: mlua::Error| {
        "http.request: give a url, or a table with url, method, headers, body and redirect"
            .to_owned()
    };
    let (url, method, headers, body, redirect) = match options {
        Value::String(s) => (s.to_str().map_err(bad)?.to_owned(), None, None, None, None),
        Value::Table(t) => (
            t.raw_get::<Option<String>>("url")
                .map_err(bad)?
                .ok_or("http.request: give a url")?,
            t.raw_get::<Option<String>>("method").map_err(bad)?,
            t.raw_get::<Option<Table>>("headers").map_err(bad)?,
            t.raw_get::<Option<mlua::LuaString>>("body")
                .map_err(|_| "http.request: the body must be a string")?,
            t.raw_get::<Option<String>>("redirect").map_err(bad)?,
        ),
        _ => return Err(bad(mlua::Error::runtime(""))),
    };
    let url = policy::url(&url, &[Scheme::Http, Scheme::Https])?;
    let method = match method.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
        None => Method::GET,
        // No longer than any there is: LINE counts it.
        Some(m) => Some(m)
            .filter(|m| m.len() <= 32)
            .and_then(|m| Method::from_bytes(m.to_ascii_uppercase().as_bytes()).ok())
            .filter(|m| *m != Method::CONNECT && *m != Method::TRACE)
            .ok_or_else(|| format!("http.request: {} is not a method", short(m)))?,
    };
    let redirect = match redirect.as_deref() {
        None => Redirect::default(),
        Some(r) => Redirect::read(r).ok_or_else(|| {
            format!(
                "http.request: redirect is same-origin, follow or manual, not {}",
                short(r)
            )
        })?,
    };
    let size = body.as_ref().map_or(0, |b| b.as_bytes().len());
    let large = || {
        format!("http.request: the request is larger than {most} bytes ([network] request_bytes)")
    };
    if url.path.len() + url.host_header().len() + size > most {
        return Err(large());
    }
    // Before the headers: what is declared last is dropped first.
    let mut hold = room(HEAD + LINE + size)?;
    let (headers, head) = read_headers(headers, "http.request", HTTP_OURS)?;
    if head + url.path.len() + url.host_header().len() + size > most {
        return Err(large());
    }
    drop(hold.split(HEAD - head));
    let body = body
        .map(|b| super::counted(|| Bytes::copy_from_slice(&b.as_bytes())))
        .unwrap_or_default();
    Ok((
        Request {
            method,
            url,
            headers,
            body,
            redirect,
        },
        hold,
    ))
}

/// Reads a script's `headers` table for `what`, leaving out `ours`. Returns
/// them and the bytes they take, at most HEAD: a larger one is refused
/// before it is copied out of the script.
fn read_headers(
    headers: Option<Table>,
    what: &str,
    ours: &[&str],
) -> Result<(Vec<(HeaderName, HeaderValue)>, usize), String> {
    let mut size = 0;
    let mut list = Vec::new();
    let Some(headers) = headers else {
        return Ok((list, size));
    };
    let strings = || format!("{what}: header names and values are strings");
    let large = || format!("{what}: the headers are larger than {HEAD} bytes");
    let fits = |size: usize, more: usize| size + more + 4 <= HEAD;
    for pair in headers.pairs::<Value, Value>() {
        let (name, value) = pair.map_err(|_| strings())?;
        let name = match &name {
            Value::String(s) if !fits(size, s.as_bytes().len()) => return Err(large()),
            Value::String(s) => s.to_str().map_err(|_| strings())?.to_owned(),
            Value::Integer(n) => n.to_string(),
            Value::Number(n) => n.to_string(),
            _ => return Err(strings()),
        };
        let value = match &value {
            Value::String(s) if !fits(size, name.len() + s.as_bytes().len()) => {
                return Err(large());
            }
            Value::String(s) => s.as_bytes().to_vec(),
            Value::Integer(n) => n.to_string().into_bytes(),
            Value::Number(n) => n.to_string().into_bytes(),
            Value::Boolean(b) => b.to_string().into_bytes(),
            _ => {
                return Err(format!("{what}: header {} is not a string", short(&name)));
            }
        };
        let name = HeaderName::from_bytes(name.trim().to_ascii_lowercase().as_bytes())
            .map_err(|_| format!("{what}: {} is not a header name", short(&name)))?;
        // Ours to set: the framing and where it goes.
        if ours.contains(&name.as_str()) {
            continue;
        }
        let value = super::counted(|| HeaderValue::from_bytes(&value))
            .map_err(|_| format!("{what}: header {name} has a line break or control character"))?;
        if !fits(size, name.as_str().len() + value.len()) {
            return Err(large());
        }
        size += name.as_str().len() + value.len() + 4;
        list.push((name, value));
        if list.len() > MOST_HEADERS {
            return Err(format!("{what}: more than {MOST_HEADERS} headers"));
        }
    }
    Ok((list, size))
}

/// Starts a request: waiting for its answer, or refused at once.
/// A resource's requests on their way to a connection. More than may be
/// open wait in line, and start in the order they were called: the places are given in the order they are asked for, and the
/// network's one thread asks in call order.
struct Line {
    /// This resource's places: `[network] open`.
    own: Arc<Semaphore>,
    /// Its requests that wait: for a place, or for room for their
    /// connection.
    behind: Arc<AtomicUsize>,
    /// What its waiting requests may hold ([`Settings::line`]).
    bytes: Budget,
}

/// What one request has of its way to a connection, and what it still
/// waits for.
struct Way {
    own: Arc<Semaphore>,
    all: Arc<Semaphore>,
    /// Its place among its resource's requests, and among the server's.
    got: (Option<OwnedSemaphorePermit>, Option<OwnedSemaphorePermit>),
    /// Counted while it waits.
    behind: Option<Behind>,
    /// While it waits: its bytes in the line, and no room for a
    /// connection yet.
    waits: Option<Hold>,
}

/// One request that waits in line.
struct Behind(Arc<AtomicUsize>);

impl Behind {
    fn new(count: &Arc<AtomicUsize>) -> Behind {
        count.fetch_add(1, Ordering::AcqRel);
        Behind(count.clone())
    }
}

impl Drop for Behind {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Way {
    /// A place for the resource, then one of the server's, then room for
    /// the connection, added to `hold`. The resource's first: a resource
    /// with many waiting stands in the server's line with no more than may
    /// be open for it, so another resource's request is never behind all
    /// of them.
    async fn open(
        self,
        mut hold: Hold,
        budget: &Budget,
    ) -> (Hold, (OwnedSemaphorePermit, OwnedSemaphorePermit)) {
        let own = match self.got.0 {
            Some(place) => place,
            None => self.own.acquire_owned().await.expect("never closed"),
        };
        let all = match self.got.1 {
            Some(place) => place,
            None => self.all.acquire_owned().await.expect("never closed"),
        };
        if let Some(waits) = self.waits {
            hold.merge(budget.take(LINK).await);
            drop(waits);
        }
        drop(self.behind);
        (hold, (own, all))
    }
}

fn start(
    on: &On,
    resource: &str,
    line: &Line,
    rates: &Rates,
    budget: &Budget,
    options: Value,
) -> Result<State, String> {
    let mut way = Way {
        own: line.own.clone(),
        all: on.open.clone(),
        got: (None, None),
        behind: None,
        waits: None,
    };
    let (req, hold) = request(options, on.settings.request_bytes, |bytes| {
        // A free place and room for its connection: it starts at once. Not
        // past one that waits, though: what came free is the next in
        // line's, also before that one has asked for it.
        if line.behind.load(Ordering::Acquire) == 0 {
            way.got.0 = line.own.clone().try_acquire_owned().ok();
        }
        if way.got.0.is_some() {
            way.got.1 = on.open.clone().try_acquire_owned().ok();
        }
        if way.got.1.is_some()
            && let Some(hold) = budget.try_take(bytes + LINK)
        {
            return Ok(hold);
        }
        // It waits in line, and owns its bytes from here on.
        let hold = budget.try_take(bytes).ok_or_else(|| full(on))?;
        way.waits = Some(line.bytes.try_take(bytes).ok_or_else(|| {
            format!(
                "busy: {} requests open and no room for more to wait ([network] queued_bytes)",
                on.settings.open
            )
        })?);
        Ok(hold)
    })?;
    if let Some(waits) = &mut way.waits {
        // What the request turned out to take.
        waits.keep(hold.bytes());
        way.behind = Some(Behind::new(&line.behind));
    }
    rates.take(req.url.target.host.local(), "requests")?;
    let runtime = on.runtime.as_ref().ok_or("the network stopped")?;
    let (tx, rx) = oneshot::channel();
    let (net, limits, resource) = (on.net.clone(), on.settings.limits(), resource.to_owned());
    let budget = budget.clone();
    let wake = on.wake.clone();
    let open = on.settings.open;
    // Its time runs from the call, in line or not.
    let until = tokio::time::Instant::now() + limits.timeout;
    let task = runtime.spawn(async move {
        let mut notes = Vec::new();
        // A place that comes free at the very end is no use any more.
        let got = tokio::time::timeout_at(until, way.open(hold, &budget)).await;
        let result = match got.ok().filter(|_| tokio::time::Instant::now() < until) {
            None => Err(format!(
                "no free connection within {} s: {open} requests open ([network] open)",
                limits.timeout.as_secs_f32()
            )),
            // Open until its connection is gone, not until its callback
            // ran: an answer that waits for the script holds no connection.
            // In a box of its own, made only now and freed here: while the
            // request waits it must be small, and so must the task once it
            // is done, until its callback ran.
            Some((hold, _open)) => {
                Box::pin(net.perform(&resource, req, hold, &limits, until, &budget, &mut notes))
                    .await
            }
        };
        let notes = notes.into_iter().map(clip).collect();
        let _ = tx.send((result.map_err(clip), notes));
        wake.now();
    });
    Ok(State::Waiting(rx, task.abort_handle()))
}

fn full(on: &On) -> String {
    format!(
        "busy: the resource has {} bytes waiting ([network] queued_bytes)",
        on.settings.queued_bytes
    )
}

impl Engine {
    /// Gives `vm` its `http` table, and the session its answers come through.
    pub fn bind(&self, vm: &Vm) -> Result<Session, String> {
        let queue: Queue = Default::default();
        let budget = self.on.as_ref().map(|on| {
            Budget::new(
                on.settings.queued_bytes,
                on.queued.clone(),
                on.settings.server_queued_bytes - on.settings.scratch(),
            )
        });
        let on = self.on.clone();
        let resource = vm.name().to_owned();
        // Off, the rates are never asked.
        let set = on.as_ref().map(|on| &on.settings);
        let rates = Rates {
            local: Bucket::new(set.map_or(1, |s| s.local_per_second), "local_per_second"),
            other: Bucket::new(set.map_or(1, |s| s.per_second), "per_second"),
        };
        let mine = queue.clone();
        let refused: Refused = Default::default();
        let (told, wake) = (refused.clone(), self.wake.clone());
        let line = on.as_ref().map(|on| Line {
            own: Arc::new(Semaphore::new(on.settings.open)),
            behind: Default::default(),
            bytes: Budget::new(on.settings.line().0, on.line.clone(), on.settings.line().1),
        });
        let waiting = line.as_ref().map(|line| line.bytes.clone());
        let mut bytes = budget.clone();
        vm.function(
            "http",
            "request",
            move |_, (options, cb): (Value, Option<Function>)| {
                let cb = cb.ok_or_else(|| mlua::Error::runtime("http.request: give a callback"))?;
                let full = || {
                    mlua::Error::runtime(format!(
                        "http.request: {MOST_WAITING} callbacks are waiting already"
                    ))
                };
                let started = match (&on, &bytes, &line) {
                    _ if mine.borrow().len() >= MOST_WAITING => Err(format!(
                        "busy: {MOST_WAITING} requests are under way or wait already"
                    )),
                    (Some(on), Some(budget), Some(line)) => {
                        start(on, &resource, line, &rates, budget, options)
                    }
                    _ => Err("network off: server.toml has no [network]".to_owned()),
                };
                match started {
                    Ok(state) => mine.borrow_mut().push_back((cb, state)),
                    Err(e) => {
                        // Counted apart from the requests under way: these
                        // are what stops a loop that never yields.
                        if told.borrow().len() >= MOST_WAITING {
                            return Err(full());
                        }
                        told.borrow_mut().push_back((cb, clip(e)));
                        // Ready at once, for a later tick.
                        wake.now();
                    }
                }
                Ok(())
            },
        )?;
        let socks: Socks = Default::default();
        let on = self.on.clone();
        let resource = vm.name().to_owned();
        let set = on.as_ref().map(|on| &on.settings);
        let rates = Rc::new(Rates {
            local: Bucket::new(
                set.map_or(1, |s| s.local_messages_per_second),
                "local_messages_per_second",
            ),
            other: Bucket::new(
                set.map_or(1, |s| s.messages_per_second),
                "messages_per_second",
            ),
        });
        let message_bytes = on.as_ref().map_or(0, |on| on.settings.message_bytes);
        let mine = socks.clone();
        let wake = self.wake.clone();
        bytes = budget.clone();
        vm.function(
            "ws",
            "connect",
            move |lua, (url, a, b): (Value, Value, Value)| {
                let (options, handlers) = match (a, b) {
                    (Value::Table(h), Value::Nil) => (Value::Nil, h),
                    (o @ (Value::Nil | Value::Table(_)), Value::Table(h)) => (o, h),
                    _ => {
                        return Err(mlua::Error::runtime(
                            "ws.connect: give handlers: a table with open, message, close and error",
                        ));
                    }
                };
                if mine.borrow().len() >= MOST_WAITING {
                    return Err(mlua::Error::runtime(format!(
                        "ws.connect: {MOST_WAITING} sockets are open or waiting already"
                    )));
                }
                let mut sock = Sock {
                    handlers: Some(handlers),
                    events: None,
                    refused: None,
                    out: None,
                    shut: None,
                    local: false,
                };
                let started = match (&on, &bytes) {
                    (Some(on), Some(budget)) => connect(on, &resource, &mine, budget, url, options),
                    _ => Err("network off: server.toml has no [network]".to_owned()),
                };
                match started {
                    Ok((events, out, shut, local)) => {
                        sock.local = local;
                        sock.events = Some(events);
                        sock.out = Some(out);
                        sock.shut = Some(shut);
                    }
                    Err(e) => {
                        sock.refused = Some(clip(e));
                        wake.now();
                    }
                }
                let sock = Rc::new(RefCell::new(sock));
                mine.borrow_mut().push(sock.clone());
                handle(lua, sock, rates.clone(), message_bytes, on.clone(), bytes.clone())
            },
        )?;
        Ok(Session {
            queue,
            refused,
            socks,
            turn: Cell::new(0),
            kind_next: Cell::new(ANSWERS),
            budget,
            line: waiting,
        })
    }
}

type Socks = Rc<RefCell<Vec<Rc<RefCell<Sock>>>>>;

/// A socket as its script sees it.
struct Sock {
    /// Let go when it ends: they may hold the socket's own handle.
    handlers: Option<Table>,
    /// What the socket brings; none once it ended.
    events: Option<mpsc::Receiver<Event>>,
    /// Refused before it started: the error to give.
    refused: Option<String>,
    /// None once closed.
    out: Option<mpsc::Sender<ws::Out>>,
    shut: Option<oneshot::Sender<ws::Shut>>,
    /// Its host is on the server's own network: which rate its messages
    /// count for.
    local: bool,
}

impl Sock {
    fn end(&mut self) {
        self.handlers = None;
        self.events = None;
        self.out = None;
        self.shut = None;
    }
}

/// Starts a socket: its events, its messages out and its close.
#[allow(clippy::type_complexity)]
fn connect(
    on: &On,
    resource: &str,
    socks: &Socks,
    budget: &Budget,
    url: Value,
    options: Value,
) -> Result<
    (
        mpsc::Receiver<Event>,
        mpsc::Sender<ws::Out>,
        oneshot::Sender<ws::Shut>,
        bool,
    ),
    String,
> {
    let url = match url {
        Value::String(s) => s.to_str().map(|s| s.to_owned()).ok(),
        _ => None,
    }
    .ok_or("ws.connect: give an address")?;
    let url = policy::url(&url, &[Scheme::Ws, Scheme::Wss])?;
    let local = url.target.host.local();
    let headers = match options {
        Value::Nil => None,
        Value::Table(t) => t
            .raw_get::<Option<Table>>("headers")
            .map_err(|_| "ws.connect: options.headers is a table")?,
        _ => return Err("ws.connect: options is a table".into()),
    };
    let live = socks
        .borrow()
        .iter()
        .filter(|s| s.borrow().events.is_some())
        .count();
    if live >= on.settings.sockets {
        return Err(format!(
            "busy: {} sockets open ([network] sockets)",
            on.settings.sockets
        ));
    }
    // The socket's own from here until its connection is gone, and the
    // handshake's headers: taken before they are copied out of the script,
    // for the most they may be. What they don't take is given back.
    let mut room = budget
        .try_take(HEAD + LINE + on.settings.socket())
        .ok_or_else(|| full(on))?;
    let mut asked = room.split(HEAD + LINE);
    let (headers, head) = read_headers(headers, "ws.connect", WS_OURS)?;
    let most = on.settings.request_bytes;
    if head + url.path.len() + url.host_header().len() > most {
        return Err(format!(
            "ws.connect: the handshake is larger than {most} bytes ([network] request_bytes)"
        ));
    }
    asked.keep(head + LINE);
    let open = Open::take(&on.sockets, MOST_SOCKETS)
        .ok_or_else(|| format!("busy: the server has {MOST_SOCKETS} sockets open"))?;
    let runtime = on.runtime.as_ref().ok_or("the network stopped")?;
    let (events, heard) = mpsc::channel(SOCKET_EVENTS);
    let (out, sent) = mpsc::channel(on.settings.send_queue);
    let (shut, shut_rx) = oneshot::channel();
    let ask = ws::Ask { url, headers };
    let (net, limits, resource, budget) = (
        on.net.clone(),
        on.settings.ws_limits(on.beat),
        resource.to_owned(),
        budget.clone(),
    );
    let wake = on.wake.clone();
    runtime.spawn(async move {
        let _open = open;
        ws::run(
            room,
            net,
            resource,
            (ask, asked),
            limits,
            budget,
            ws::Told::new(events, wake),
            sent,
            shut_rx,
        )
        .await;
    });
    Ok((heard, out, shut, local))
}

/// The table a script gets for a socket: `send` and `close`.
fn handle(
    lua: &mlua::Lua,
    sock: Rc<RefCell<Sock>>,
    rates: Rc<Rates>,
    message_bytes: usize,
    on: Option<Arc<On>>,
    budget: Option<Budget>,
) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    let mine = sock.clone();
    t.raw_set(
        "send",
        lua.create_function(move |_, text: Value| {
            let Value::String(text) = text else {
                return Err(mlua::Error::runtime("sock.send: give a string"));
            };
            let no = |why: String| Ok((false, Some(why)));
            let sock = mine.borrow();
            let Some(out) = sock.out.as_ref() else {
                return no("closed".into());
            };
            let Ok(text) = text.to_str() else {
                return no("the message is not UTF-8 text".into());
            };
            if text.len() > message_bytes {
                return no(format!(
                    "the message is larger than {message_bytes} bytes ([network] message_bytes)"
                ));
            }
            let (Some(on), Some(budget)) = (&on, &budget) else {
                return no("closed".into());
            };
            // Before it is copied out of the script, with its place in the
            // queue. Its copy in the write buffer is the socket's.
            let Some(hold) = budget.try_take(text.len() + QUEUED) else {
                return no(full(on));
            };
            if let Err(why) = rates.take(sock.local, "messages") {
                return no(why);
            }
            // Its copy and its place in the queue: both are what was counted.
            let sent = super::counted(|| out.try_send(Paid::new(text.to_owned(), hold)));
            match sent {
                Ok(()) => Ok((true, None)),
                Err(mpsc::error::TrySendError::Full(_)) => {
                    no("the send queue is full ([network] send_queue)".into())
                }
                Err(mpsc::error::TrySendError::Closed(_)) => no("closed".into()),
            }
        })?,
    )?;
    t.raw_set(
        "close",
        lua.create_function(move |_, (code, reason): (Option<u16>, Option<String>)| {
            let code = code.unwrap_or(1000);
            if code != 1000 && !(3000..=4999).contains(&code) {
                return Err(mlua::Error::runtime(
                    "sock.close: the code is 1000, or 3000 to 4999",
                ));
            }
            let reason = reason.unwrap_or_default();
            if reason.len() > ws::MOST_REASON {
                return Err(mlua::Error::runtime(format!(
                    "sock.close: the reason is longer than {} bytes",
                    ws::MOST_REASON
                )));
            }
            let mut sock = sock.borrow_mut();
            // The close first: what is queued still goes out before it.
            if let Some(shut) = sock.shut.take() {
                let _ = shut.send(ws::Shut {
                    code,
                    reason,
                    going_away: false,
                });
            }
            sock.out = None;
            Ok(())
        })?,
    )?;
    Ok(t)
}

/// Calls the handler for `event`, if the script gave one.
fn dispatch(vm: &Vm, sock: &Rc<RefCell<Sock>>, event: Event) -> Result<(), String> {
    let Some(handlers) = sock.borrow().handlers.clone() else {
        return Ok(());
    };
    let name = match &event {
        Event::Open => "open",
        Event::Message(..) => "message",
        Event::Close(..) => "close",
        Event::Error(_) => "error",
        Event::Log(_) => return Ok(()),
    };
    vm.guarded(|| {
        let Value::Function(f) = handlers.raw_get::<Value>(name)? else {
            return Ok(());
        };
        match event {
            // `m` ends with the call: its bytes, then their room.
            Event::Message(m) => f.call::<()>(vm.lua().create_string(m.as_str())?),
            Event::Close(code, reason) => f.call::<()>((code, reason)),
            Event::Error(e) => f.call::<()>(e),
            _ => f.call::<()>(()),
        }
    })
}

// Below the functions: tools/check_docs.py reads this file up to here.
#[cfg(test)]
impl Session {
    /// Bytes held: the resource's and the server's.
    pub fn held(&self) -> (usize, usize) {
        self.budget.as_ref().map_or((0, 0), Budget::held)
    }

    /// Bytes of requests that wait in line: the resource's and the
    /// server's.
    pub fn waiting(&self) -> (usize, usize) {
        self.line.as_ref().map_or((0, 0), Budget::held)
    }

    /// Runs the callbacks of answers and messages that came, until `until`.
    /// Returns the lines for the owner's log.
    pub fn pump_until(&self, vm: &Vm, until: Instant) -> Vec<String> {
        self.pump(vm, until).0
    }
}
