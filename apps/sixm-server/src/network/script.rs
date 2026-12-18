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
use std::time::Instant;

use bytes::Bytes;
use hyper::Method;
use hyper::header::{HeaderName, HeaderValue};
use mlua::{Function, Table, Value};
use sixm_script::Vm;
use tokio::sync::{mpsc, oneshot};

use super::http::{Redirect, Request, Response};
use super::policy::{self, Scheme};
use super::ws::{self, Event};
use super::{Budget, Engine, MOST_OPEN, MOST_SOCKETS, On};

/// The most headers one request may send.
const MOST_HEADERS: usize = 64;
/// Callbacks run in one go, requests' and sockets' together, so many
/// answers at once don't hold the tick.
const PER_PUMP: usize = 8;
/// Callbacks one resource may have waiting, answered or not, and sockets it
/// may have, refused or not. Past it, a call is an error in the script at
/// once: a loop that never yields can't fill the server's memory with
/// refusals.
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

enum State {
    Ready(Outcome),
    Waiting(oneshot::Receiver<Outcome>, tokio::task::AbortHandle),
}

type Queue = Rc<RefCell<VecDeque<(Function, State)>>>;

/// One running resource's requests and sockets.
pub struct Session {
    queue: Queue,
    socks: Socks,
    /// The socket asked first next time, so a busy one doesn't hold the rest.
    turn: Cell<usize>,
    /// Whether a socket's event goes before a request's callback next, so
    /// neither kind holds the other up.
    sockets_next: Cell<bool>,
    /// None with the network off. Only the tests look at it.
    #[cfg_attr(not(test), allow(dead_code))]
    budget: Option<Budget>,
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

    /// Runs the callbacks of answers and messages that came, until `until`.
    /// Returns the lines for the owner's log.
    /// Requests and sockets take turns.
    pub fn pump_until(&self, vm: &Vm, until: Instant) -> Vec<String> {
        let mut lines = Vec::new();
        let mut done = 0;
        // Whether each kind may still have something.
        let (mut requests, mut sockets) = (true, true);
        while done < PER_PUMP && Instant::now() < until && (requests || sockets) {
            if sockets && (self.sockets_next.get() || !requests) {
                let Some((sock, event)) = self.next_event() else {
                    sockets = false;
                    continue;
                };
                if let Event::Log(line) = event {
                    lines.push(line);
                    continue;
                }
                done += 1;
                self.sockets_next.set(false);
                if let Err(e) = dispatch(vm, &sock, event) {
                    lines.push(format!("ws callback: {e}"));
                }
            } else {
                let Some((cb, (result, notes))) = self.next() else {
                    requests = false;
                    continue;
                };
                done += 1;
                self.sockets_next.set(true);
                lines.extend(notes);
                if let Err(e) = deliver(vm, cb, result) {
                    lines.push(format!("http callback: {e}"));
                }
            }
        }
        lines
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
                for (k, v) in r.headers {
                    headers.raw_set(k, v)?;
                }
                let body = lua.create_string(&r.body)?;
                // In the script's memory now.
                drop(r.hold);
                Ok((r.status, body, headers))
            })()
            .map_err(|_| "the reply exceeds the resource's memory".to_owned())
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

/// Requests a resource may start in a second, filled up again over time.
struct Bucket {
    left: Cell<f64>,
    at: Cell<Instant>,
}

impl Bucket {
    fn take(&self, per_second: u32) -> bool {
        let now = Instant::now();
        let rate = f64::from(per_second);
        let left =
            (self.left.get() + now.duration_since(self.at.get()).as_secs_f64() * rate).min(rate);
        self.at.set(now);
        let ok = left >= 1.0;
        self.left.set(if ok { left - 1.0 } else { left });
        ok
    }
}

/// Reads `http.request`'s options into a request of at most `most` bytes.
/// Returns it and its size.
fn request(options: Value, most: usize) -> Result<(Request, usize), String> {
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
        Some(m) => Method::from_bytes(m.to_ascii_uppercase().as_bytes())
            .ok()
            .filter(|m| *m != Method::CONNECT && *m != Method::TRACE)
            .ok_or_else(|| format!("http.request: {m} is not a method"))?,
    };
    let redirect = match redirect.as_deref() {
        None => Redirect::default(),
        Some(r) => Redirect::read(r).ok_or_else(|| {
            format!("http.request: redirect is same-origin, follow or manual, not {r}")
        })?,
    };
    let (headers, mut size) = read_headers(headers, "http.request", HTTP_OURS)?;
    size += url.path.len() + url.host_header().len();
    let body = body
        .map(|b| Bytes::copy_from_slice(&b.as_bytes()))
        .unwrap_or_default();
    size += body.len();
    if size > most {
        return Err(format!(
            "http.request: the request is larger than {most} bytes ([network] request_bytes)"
        ));
    }
    Ok((
        Request {
            method,
            url,
            headers,
            body,
            redirect,
        },
        size,
    ))
}

/// Reads a script's `headers` table for `what`, leaving out `ours`. Returns
/// them and the bytes they take.
fn read_headers(
    headers: Option<Table>,
    what: &str,
    ours: &[&str],
) -> Result<(Vec<(HeaderName, HeaderValue)>, usize), String> {
    let mut size = 0;
    let mut list = Vec::new();
    let pairs: Vec<_> = headers
        .map(|t| t.pairs::<String, Value>().collect())
        .unwrap_or_default();
    for pair in pairs {
        let (name, value) =
            pair.map_err(|_| format!("{what}: header names and values are strings"))?;
        let value = match value {
            Value::String(s) => s.as_bytes().to_vec(),
            Value::Integer(n) => n.to_string().into_bytes(),
            Value::Number(n) => n.to_string().into_bytes(),
            Value::Boolean(b) => b.to_string().into_bytes(),
            _ => return Err(format!("{what}: header {name} is not a string")),
        };
        let name = HeaderName::from_bytes(name.trim().to_ascii_lowercase().as_bytes())
            .map_err(|_| format!("{what}: {name} is not a header name"))?;
        // Ours to set: the framing and where it goes.
        if ours.contains(&name.as_str()) {
            continue;
        }
        let value = HeaderValue::from_bytes(&value)
            .map_err(|_| format!("{what}: header {name} has a line break or control character"))?;
        size += name.as_str().len() + value.len() + 4;
        list.push((name, value));
        if list.len() > MOST_HEADERS {
            return Err(format!("{what}: more than {MOST_HEADERS} headers"));
        }
    }
    Ok((list, size))
}

/// Starts a request: waiting for its answer, or refused at once.
fn start(
    on: &On,
    resource: &str,
    queue: &Queue,
    bucket: &Bucket,
    budget: &Budget,
    options: Value,
) -> Result<State, String> {
    let (req, size) = request(options, on.settings.request_bytes)?;
    let open = queue
        .borrow()
        .iter()
        .filter(|(_, s)| matches!(s, State::Waiting(..)))
        .count();
    if open >= on.settings.open {
        return Err(format!(
            "busy: {} requests open ([network] open)",
            on.settings.open
        ));
    }
    // And what its connection may read before the body.
    let hold = budget
        .try_take(size + super::STAGING)
        .ok_or_else(|| full(on))?;
    if !bucket.take(on.settings.per_second) {
        return Err(format!(
            "rate limited: more than {} requests a second ([network] per_second)",
            on.settings.per_second
        ));
    }
    let open = Open::take(&on.open, MOST_OPEN)
        .ok_or_else(|| format!("busy: the server has {MOST_OPEN} requests open"))?;
    let runtime = on.runtime.as_ref().ok_or("the network stopped")?;
    let (tx, rx) = oneshot::channel();
    let (net, limits, resource) = (on.net.clone(), on.settings.limits(), resource.to_owned());
    let budget = budget.clone();
    let task = runtime.spawn(async move {
        let _open = open;
        let mut notes = Vec::new();
        let result = net
            .perform(&resource, req, hold, &limits, &budget, &mut notes)
            .await;
        let _ = tx.send((result, notes));
    });
    Ok(State::Waiting(rx, task.abort_handle()))
}

/// Why something a script sends is refused: no room in the budget.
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
                on.settings.server_queued_bytes,
            )
        });
        let on = self.on.clone();
        let resource = vm.name().to_owned();
        let per_second = on.as_ref().map_or(1, |on| on.settings.per_second);
        let bucket = Bucket {
            left: Cell::new(f64::from(per_second)),
            at: Cell::new(Instant::now()),
        };
        let mine = queue.clone();
        let mut bytes = budget.clone();
        vm.function(
            "http",
            "request",
            move |_, (options, cb): (Value, Option<Function>)| {
                let cb = cb.ok_or_else(|| mlua::Error::runtime("http.request: give a callback"))?;
                if mine.borrow().len() >= MOST_WAITING {
                    return Err(mlua::Error::runtime(format!(
                        "http.request: {MOST_WAITING} callbacks are waiting already"
                    )));
                }
                let state = match (&on, &bytes) {
                    (Some(on), Some(budget)) => {
                        start(on, &resource, &mine, &bucket, budget, options)
                    }
                    _ => Err("network off: server.toml has no [network]".to_owned()),
                }
                .unwrap_or_else(|e| State::Ready((Err(e), Vec::new())));
                mine.borrow_mut().push_back((cb, state));
                Ok(())
            },
        )?;
        let socks: Socks = Default::default();
        let on = self.on.clone();
        let resource = vm.name().to_owned();
        let rate = on.as_ref().map_or(1, |on| on.settings.messages_per_second);
        let bucket = Rc::new(Bucket {
            left: Cell::new(f64::from(rate)),
            at: Cell::new(Instant::now()),
        });
        let message_bytes = on.as_ref().map_or(0, |on| on.settings.message_bytes);
        let mine = socks.clone();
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
                };
                let started = match (&on, &bytes) {
                    (Some(on), Some(budget)) => connect(on, &resource, &mine, budget, url, options),
                    _ => Err("network off: server.toml has no [network]".to_owned()),
                };
                match started {
                    Ok((events, out, shut)) => {
                        sock.events = Some(events);
                        sock.out = Some(out);
                        sock.shut = Some(shut);
                    }
                    Err(e) => sock.refused = Some(e),
                }
                let sock = Rc::new(RefCell::new(sock));
                mine.borrow_mut().push(sock.clone());
                handle(lua, sock, bucket.clone(), rate, message_bytes, on.clone(), bytes.clone())
            },
        )?;
        Ok(Session {
            queue,
            socks,
            turn: Cell::new(0),
            sockets_next: Cell::new(false),
            budget,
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
    ),
    String,
> {
    let url = match url {
        Value::String(s) => s.to_str().map(|s| s.to_owned()).ok(),
        _ => None,
    }
    .ok_or("ws.connect: give an address")?;
    let url = policy::url(&url, &[Scheme::Ws, Scheme::Wss])?;
    let headers = match options {
        Value::Nil => None,
        Value::Table(t) => t
            .raw_get::<Option<Table>>("headers")
            .map_err(|_| "ws.connect: options.headers is a table")?,
        _ => return Err("ws.connect: options is a table".into()),
    };
    let (headers, size) = read_headers(headers, "ws.connect", WS_OURS)?;
    let most = on.settings.request_bytes;
    let size = size + url.path.len() + url.host_header().len();
    if size > most {
        return Err(format!(
            "ws.connect: the handshake is larger than {most} bytes ([network] request_bytes)"
        ));
    }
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
    // And what the handshake's answer may bring.
    let asked = budget
        .try_take(size + super::STAGING)
        .ok_or_else(|| full(on))?;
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
    runtime.spawn(async move {
        let _open = open;
        ws::run(
            net,
            resource,
            (ask, asked),
            limits,
            budget,
            events,
            sent,
            shut_rx,
        )
        .await;
    });
    Ok((heard, out, shut))
}

/// The table a script gets for a socket: `send` and `close`.
fn handle(
    lua: &mlua::Lua,
    sock: Rc<RefCell<Sock>>,
    bucket: Rc<Bucket>,
    rate: u32,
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
            let Ok(text) = text.to_str().map(|t| t.to_owned()) else {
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
            // The text, and its frame while it is written.
            let Some(hold) = budget.try_take(2 * text.len()) else {
                return no(full(on));
            };
            if !bucket.take(rate) {
                return no(format!(
                    "rate limited: more than {rate} messages a second ([network] messages_per_second)"
                ));
            }
            match out.try_send((text, hold)) {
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
            Event::Message(text, _hold) => f.call::<()>(vm.lua().create_string(&text)?),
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
}
