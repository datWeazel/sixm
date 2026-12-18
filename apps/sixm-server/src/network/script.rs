//! `http.request` for a resource's scripts, and the answers back in its tick.
//!
//! `http.request(options, callback)`: `options` is an address (a GET) or a
//! table with `url`, and `method`, `headers` and `body` if needed. The
//! callback gets `(status, body, headers, error)`; a request that was refused
//! or failed before a reply gets status 0, no body and the reason, as FiveM
//! scripts expect. Every callback comes in a later tick, never during the call.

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
use tokio::sync::oneshot;

use super::http::{Request, Response};
use super::policy::{self, Scheme};
use super::{Engine, MOST_OPEN, On};

/// The most headers one request may send.
const MOST_HEADERS: usize = 64;
/// Callbacks run in one go, so many answers at once don't hold the tick.
const PER_PUMP: usize = 8;
/// Callbacks one resource may have waiting, answered or not. Past it, a call
/// is an error in the script at once: a loop that never yields can't fill
/// the server's memory with refusals.
const MOST_WAITING: usize = 256;

type Outcome = (Result<Response, String>, Vec<String>);

enum State {
    Ready(Outcome),
    Waiting(oneshot::Receiver<Outcome>, tokio::task::AbortHandle),
}

type Queue = Rc<RefCell<VecDeque<(Function, State)>>>;

/// One running resource's requests.
pub struct Session {
    queue: Queue,
}

impl Session {
    /// Calls its requests off: their callbacks never come.
    pub fn stop(&self) {
        for (_, state) in self.queue.borrow_mut().drain(..) {
            if let State::Waiting(_, task) = state {
                task.abort();
            }
        }
    }

    /// Runs the callbacks of answers that came, until `until`. Returns the
    /// lines for the owner's log.
    pub fn pump_until(&self, vm: &Vm, until: Instant) -> Vec<String> {
        let mut lines = Vec::new();
        for _ in 0..PER_PUMP {
            if Instant::now() >= until {
                break;
            }
            let Some((cb, (result, notes))) = self.next() else {
                break;
            };
            lines.extend(notes);
            if let Err(e) = deliver(vm, cb, result) {
                lines.push(format!("http callback: {e}"));
            }
        }
        lines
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
                Ok((r.status, lua.create_string(&r.body)?, headers))
            })()
            .map_err(|_| "the reply exceeds the resource's memory".to_owned())
        });
        match made {
            Ok((status, body, headers)) => cb.call::<()>((status, body, headers, Value::Nil)),
            Err(e) => cb.call::<()>((0, Value::Nil, lua.create_table()?, e)),
        }
    })
}

/// A request open on the whole server, given back when it ends.
struct Open(Arc<AtomicUsize>);

impl Open {
    fn take(count: &Arc<AtomicUsize>) -> Option<Open> {
        count
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MOST_OPEN).then_some(n + 1)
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
fn request(options: Value, most: usize) -> Result<Request, String> {
    let bad = |_: mlua::Error| {
        "http.request: give a url, or a table with url, method, headers and body".to_owned()
    };
    let (url, method, headers, body) = match options {
        Value::String(s) => (s.to_str().map_err(bad)?.to_owned(), None, None, None),
        Value::Table(t) => (
            t.raw_get::<Option<String>>("url")
                .map_err(bad)?
                .ok_or("http.request: give a url")?,
            t.raw_get::<Option<String>>("method").map_err(bad)?,
            t.raw_get::<Option<Table>>("headers").map_err(bad)?,
            t.raw_get::<Option<mlua::LuaString>>("body")
                .map_err(|_| "http.request: the body must be a string")?,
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
    let mut size = url.path.len() + url.host_header().len();
    let mut list = Vec::new();
    let pairs: Vec<_> = headers
        .map(|t| t.pairs::<String, Value>().collect())
        .unwrap_or_default();
    for pair in pairs {
        let (name, value) =
            pair.map_err(|_| "http.request: header names and values are strings")?;
        let value = match value {
            Value::String(s) => s.as_bytes().to_vec(),
            Value::Integer(n) => n.to_string().into_bytes(),
            Value::Number(n) => n.to_string().into_bytes(),
            Value::Boolean(b) => b.to_string().into_bytes(),
            _ => return Err(format!("http.request: header {name} is not a string")),
        };
        let name = HeaderName::from_bytes(name.trim().to_ascii_lowercase().as_bytes())
            .map_err(|_| format!("http.request: {name} is not a header name"))?;
        // Ours to set: the request's framing and where it goes.
        if matches!(
            name.as_str(),
            "host" | "content-length" | "transfer-encoding" | "connection"
        ) {
            continue;
        }
        let value = HeaderValue::from_bytes(&value).map_err(|_| {
            format!("http.request: header {name} has a line break or control character")
        })?;
        size += name.as_str().len() + value.len() + 4;
        list.push((name, value));
        if list.len() > MOST_HEADERS {
            return Err(format!("http.request: more than {MOST_HEADERS} headers"));
        }
    }
    let body = body
        .map(|b| Bytes::copy_from_slice(&b.as_bytes()))
        .unwrap_or_default();
    size += body.len();
    if size > most {
        return Err(format!(
            "http.request: the request is larger than {most} bytes ([network] request_bytes)"
        ));
    }
    Ok(Request {
        method,
        url,
        headers: list,
        body,
    })
}

/// Starts a request: waiting for its answer, or refused at once.
fn start(
    on: &On,
    resource: &str,
    queue: &Queue,
    bucket: &Bucket,
    options: Value,
) -> Result<State, String> {
    let req = request(options, on.settings.request_bytes)?;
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
    if !bucket.take(on.settings.per_second) {
        return Err(format!(
            "rate limited: more than {} requests a second ([network] per_second)",
            on.settings.per_second
        ));
    }
    let open = Open::take(&on.open)
        .ok_or_else(|| format!("busy: the server has {MOST_OPEN} requests open"))?;
    let runtime = on.runtime.as_ref().ok_or("the network stopped")?;
    let (tx, rx) = oneshot::channel();
    let (net, limits, resource) = (on.net.clone(), on.settings.limits(), resource.to_owned());
    let task = runtime.spawn(async move {
        let _open = open;
        let mut notes = Vec::new();
        let result = net.perform(&resource, req, &limits, &mut notes).await;
        let _ = tx.send((result, notes));
    });
    Ok(State::Waiting(rx, task.abort_handle()))
}

impl Engine {
    /// Gives `vm` its `http` table, and the session its answers come through.
    pub fn bind(&self, vm: &Vm) -> Result<Session, String> {
        let queue: Queue = Default::default();
        let on = self.on.clone();
        let resource = vm.name().to_owned();
        let per_second = on.as_ref().map_or(1, |on| on.settings.per_second);
        let bucket = Bucket {
            left: Cell::new(f64::from(per_second)),
            at: Cell::new(Instant::now()),
        };
        let mine = queue.clone();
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
                let state = match &on {
                    None => Err("network off: server.toml has no [network]".to_owned()),
                    Some(on) => start(on, &resource, &mine, &bucket, options),
                }
                .unwrap_or_else(|e| State::Ready((Err(e), Vec::new())));
                mine.borrow_mut().push_back((cb, state));
                Ok(())
            },
        )?;
        Ok(Session { queue })
    }
}
