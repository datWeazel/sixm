//! Server scripts' connections out: `http.request`, `PerformHttpRequest` and
//! `ws.connect`.
//!
//! Off unless `server.toml` has `[network]`, and then only to the hosts it
//! frees ([`policy`]). Requests and sockets run on a thread of their own
//! ([`Engine`]) and what they bring reaches the script's callbacks in the
//! resources' tick ([`Session`]), as database answers do. Client scripts and pages never get
//! any of this.

pub mod http;
pub mod policy;
mod script;
pub mod ws;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub use script::{Session, share};

/// Requests open at once on the whole server, all resources together.
pub const MOST_OPEN: usize = 128;
/// WebSockets open at once on the whole server, all resources together.
pub const MOST_SOCKETS: usize = 64;
/// The most the rates may be set to: what one resource was measured to get
/// through with every answer back within a few milliseconds, to a local
/// server that answers at once and with callbacks that do little. Above
/// it the callbacks need more than their part of the resources' thread
/// (a tenth), and answers wait.
const MOST_REQUESTS: u64 = 5000;
const MOST_MESSAGES: u64 = 20_000;
/// The most a head may hold, either way: a request's headers from a script,
/// and a reply's head (`hyper`'s `max_buf_size` and `max_header_size`; a
/// WebSocket handshake's answer, which `tungstenite` caps at 65536 itself).
pub const HEAD: usize = 64 << 10;
/// What a request counts for its address (`policy::MAX_URL`), its first line
/// and the headers we set ourselves, whatever their real length: a redirect
/// may bring a longer address, and it must fit what was counted.
pub const LINE: usize = 8 << 10;
/// What `rustls` may hold for one connection, at its own limits: 64 KiB to
/// send, the records being read (a buffer of at most 64 KiB, which may be
/// twice that as it grows), 16 KiB read and not yet taken plus one read's
/// worth, and the other side's certificates (a handshake message, at most
/// 64 KiB). Counted for every connection, with TLS or not.
const TLS: usize = 6 * HEAD;
/// What a request's connection may hold apart from the request's body, counted
/// for as long as the connection lives. These are `hyper`'s buffers at the
/// limits we set, not measured:
/// - read: its buffer holds at most HEAD, in an allocation of at most twice
///   that, as it doubles when it grows. Up to three live at once: the buffer,
///   and one each kept by the reply's head or a piece of the body on its way
///   to us and the one we are copying.
/// - written: the head as sent, at most HEAD + LINE in a buffer that doubles,
///   and once more while the request is put together; and two pieces of the
///   body, copies of at most HEAD each (`http::Body`).
pub const LINK: usize = 6 * HEAD + 3 * (HEAD + LINE) + 2 * HEAD + TLS;
/// What a reply's headers may take as the script gets them, past its body: a
/// head of HEAD bytes where every byte becomes three (not UTF-8), and the
/// list's own entries.
const REPLY_HEAD: usize = 3 * HEAD + (8 << 10);
/// What a message waiting to go out takes past its text: its place in the
/// socket's queue (the message with its room, in blocks of 32). Counted, so
/// that many short messages waiting are no more than was counted for them.
pub const QUEUED: usize = 64;
/// What a WebSocket reads from its connection in one go.
pub const WS_READ: usize = 16 << 10;

/// `[network]` as written in `server.toml`.
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Hosts every resource may reach.
    pub allow: Vec<String>,
    /// `[network.resources]`: hosts only the resource named may reach.
    pub resources: BTreeMap<String, Vec<String>>,
    /// Requests one resource may have open at once.
    pub open: usize,
    /// Requests one resource may start in a second to hosts that are not
    /// on the server's own network.
    pub per_second: u32,
    /// Requests one resource may start in a second to local and private
    /// addresses: the owner's own services, a core beside the server.
    pub local_per_second: u32,
    /// The most a request may send: its headers and body.
    pub request_bytes: usize,
    /// The most of a reply's body taken.
    pub response_bytes: usize,
    /// The longest a request may take, all of it: finding the host,
    /// connecting, every redirect and the whole reply.
    pub timeout_ms: u64,
    /// WebSockets one resource may have open at once.
    pub sockets: usize,
    /// The most one WebSocket message may hold, sent or received.
    pub message_bytes: usize,
    /// WebSocket messages one resource may send in a second to hosts that
    /// are not on the server's own network, all those sockets together.
    pub messages_per_second: u32,
    /// The same for its sockets to local and private addresses.
    pub local_messages_per_second: u32,
    /// Messages waiting to be sent on one WebSocket.
    pub send_queue: usize,
    /// Bytes one resource may have in memory for the network: its open
    /// connections and their requests, replies and messages not yet handed
    /// to its scripts, messages not yet sent ([`Budget`]).
    pub queued_bytes: usize,
    /// The same for all resources together.
    pub server_queued_bytes: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            allow: Vec::new(),
            resources: BTreeMap::new(),
            open: 16,
            per_second: 10,
            local_per_second: 1000,
            request_bytes: 1 << 20,
            response_bytes: 4 << 20,
            timeout_ms: 30_000,
            sockets: 4,
            message_bytes: 64 << 10,
            messages_per_second: 50,
            local_messages_per_second: 10_000,
            send_queue: 1024,
            queued_bytes: 32 << 20,
            server_queued_bytes: 256 << 20,
        }
    }
}

impl Settings {
    /// The entries read, and the limits checked: an error stops the start.
    pub fn policy(&self) -> Result<policy::Policy, String> {
        let range = |name: &str, v: u64, low: u64, high: u64| {
            if (low..=high).contains(&v) {
                Ok(())
            } else {
                Err(format!("[network] {name} must be {low} to {high}"))
            }
        };
        range("open", self.open as u64, 1, MOST_OPEN as u64)?;
        range("per_second", self.per_second.into(), 1, MOST_REQUESTS)?;
        range(
            "local_per_second",
            self.local_per_second.into(),
            1,
            MOST_REQUESTS,
        )?;
        range("request_bytes", self.request_bytes as u64, 1024, 64 << 20)?;
        range("response_bytes", self.response_bytes as u64, 1024, 64 << 20)?;
        range("timeout_ms", self.timeout_ms, 1000, 300_000)?;
        range("sockets", self.sockets as u64, 1, 16)?;
        range("message_bytes", self.message_bytes as u64, 1024, 16 << 20)?;
        range(
            "messages_per_second",
            self.messages_per_second.into(),
            1,
            MOST_MESSAGES,
        )?;
        range(
            "local_messages_per_second",
            self.local_messages_per_second.into(),
            1,
            MOST_MESSAGES,
        )?;
        range("send_queue", self.send_queue as u64, 1, 1024)?;
        range("queued_bytes", self.queued_bytes as u64, 64 << 10, 1 << 30)?;
        range(
            "server_queued_bytes",
            self.server_queued_bytes as u64,
            64 << 10,
            4 << 30,
        )?;
        // Only a reply or a message that came in waits for room. What it
        // waits behind and can't push out: every request waiting the same way
        // holds its connection (LINK, and nothing else: see `Reader::read`),
        // every open socket its own. With all of those held, the largest
        // must still fit, or it could wait forever.
        let own = self.need(self.open, self.sockets);
        if self.queued_bytes < own {
            return Err(format!(
                "[network] queued_bytes ({}) must be at least {own} for these limits: open × {LINK}, sockets × {}, and the largest reply or message ({})",
                self.queued_bytes,
                self.socket(),
                self.largest()
            ));
        }
        let all = self.need(MOST_OPEN, MOST_SOCKETS).max(self.queued_bytes) + self.scratch();
        if self.server_queued_bytes < all {
            return Err(format!(
                "[network] server_queued_bytes ({}) must be at least queued_bytes and {all}: the server's {MOST_OPEN} requests and {MOST_SOCKETS} sockets, the largest reply or message, and response_bytes more",
                self.server_queued_bytes
            ));
        }
        policy::Policy::new(&self.allow, &self.resources)
    }

    /// The bytes requests may hold while they wait for a free connection:
    /// one resource's, and all resources' together. It is what a budget
    /// has past [`Settings::need`], and no more. A request that waits keeps
    /// its bytes until a connection is free, and a connection is only free
    /// once a reply found room. So what waits must leave that room: with
    /// every connection and socket held and the line full, the largest
    /// reply still fits, and nothing waits for ever.
    fn line(&self) -> (usize, usize) {
        let all = self.server_queued_bytes - self.scratch();
        (
            self.queued_bytes
                .saturating_sub(self.need(self.open, self.sockets)),
            all.saturating_sub(self.need(MOST_OPEN, MOST_SOCKETS)),
        )
    }

    /// The least a budget must hold for `open` requests and `sockets`.
    fn need(&self, open: usize, sockets: usize) -> usize {
        open * LINK + sockets * self.socket() + self.largest()
    }

    /// What an open socket counts from `ws.connect` until it is gone:
    /// `rustls`'s part, and `tungstenite`'s buffers at the limits we set, not
    /// measured. While it opens, the handshake: the request as sent and the
    /// answer as read, each in a buffer that doubles, and their parsed forms
    /// (7 × HEAD). Then, the larger of the two:
    /// - the read buffer: one frame (`message_bytes`), what the handshake
    ///   read past its end (HEAD and a bit) and two reads, in an allocation
    ///   that doubles: 2 × (message_bytes + HEAD + 4096 + 2 × WS_READ);
    /// - a message in pieces being put together, in a buffer that doubles and
    ///   is copied when it does: 3 × message_bytes;
    /// - the write buffer: one message and a pong, doubling:
    ///   2 × (message_bytes + 1024).
    pub(crate) fn socket(&self) -> usize {
        let talking = 7 * self.message_bytes + 2 * HEAD + 4 * WS_READ + (10 << 10);
        TLS + talking.max(7 * HEAD)
    }

    /// The most one thing that waits for room may take at once: a reply with
    /// its headers, or a message.
    fn largest(&self) -> usize {
        (self.response_bytes + REPLY_HEAD).max(self.message_bytes)
    }

    /// Set aside from the server's bytes for the one copy that isn't counted
    /// where it is made: a reply without a length is read into a buffer that
    /// grows, and growing or trimming it may copy it. The network has one
    /// thread and the copy never waits, so there is one at a time.
    fn scratch(&self) -> usize {
        self.response_bytes
    }

    fn limits(&self) -> http::Limits {
        http::Limits {
            response_bytes: self.response_bytes,
            timeout: Duration::from_millis(self.timeout_ms),
        }
    }

    fn ws_limits(&self, beat: ws::Beat) -> ws::Limits {
        ws::Limits {
            message_bytes: self.message_bytes,
            timeout: Duration::from_millis(self.timeout_ms),
            beat,
        }
    }
}

/// The network for all resources: off, or a thread with the requests.
#[derive(Clone, Default)]
pub struct Engine {
    on: Option<Arc<On>>,
    wake: Wake,
}

/// How the network says that something is ready for a script: an answer, a
/// refusal, or what a socket brought. Whoever runs the callbacks sets what
/// it does (`set`); until then it does nothing. Called from any thread, and
/// often: what is set must be cheap and must not wait.
#[derive(Clone, Default)]
pub struct Wake(Arc<std::sync::OnceLock<Box<dyn Fn() + Send + Sync>>>);

impl Wake {
    /// Once: a second call changes nothing.
    pub fn set(&self, wake: impl Fn() + Send + Sync + 'static) {
        let _ = self.0.set(Box::new(wake));
    }

    pub fn now(&self) {
        if let Some(wake) = self.0.get() {
            wake();
        }
    }
}

struct On {
    net: Arc<http::Net>,
    settings: Settings,
    /// Requests open on the whole server: [`MOST_OPEN`] places, given in
    /// the order they are asked for.
    open: Arc<Semaphore>,
    /// Bytes of requests that wait for a place, on the whole server
    /// ([`Settings::line`]).
    line: Arc<Semaphore>,
    /// WebSockets open on the whole server.
    sockets: Arc<AtomicUsize>,
    /// Bytes waiting on the whole server.
    queued: Arc<Semaphore>,
    beat: ws::Beat,
    /// The engine's own: said whenever something is ready for a script.
    wake: Wake,
    runtime: Option<tokio::runtime::Runtime>,
}

impl Drop for On {
    fn drop(&mut self) {
        // Called off, never waited for: a request may hang until its timeout.
        if let Some(r) = self.runtime.take() {
            r.shutdown_background();
        }
    }
}

impl Engine {
    /// Off without `[network]`; with it, the requests' thread.
    pub fn new(settings: Option<Settings>) -> Result<Engine, String> {
        let Some(settings) = settings else {
            return Ok(Engine::default());
        };
        let policy = settings.policy()?;
        Self::with(settings, http::Net::new(policy, http::tls_roots()))
    }

    /// Whether `[network]` is there.
    pub fn on(&self) -> bool {
        self.on.is_some()
    }

    /// Called whenever something is ready for a script, once set.
    pub fn wake(&self) -> &Wake {
        &self.wake
    }

    fn with(settings: Settings, net: http::Net) -> Result<Engine, String> {
        Self::with_beat(settings, net, ws::Beat::default())
    }

    fn with_beat(settings: Settings, net: http::Net, beat: ws::Beat) -> Result<Engine, String> {
        let mut runtime = tokio::runtime::Builder::new_multi_thread();
        runtime
            .worker_threads(1)
            .thread_name("sixm-network")
            .enable_all();
        #[cfg(test)]
        runtime.on_thread_start(measure::mine);
        let runtime = runtime.build().map_err(|e| format!("network: {e}"))?;
        let queued = Arc::new(Semaphore::new(
            settings.server_queued_bytes - settings.scratch(),
        ));
        #[cfg(test)]
        measure::watch(&queued, settings.server_queued_bytes - settings.scratch());
        let wake = Wake::default();
        Ok(Engine {
            wake: wake.clone(),
            on: Some(Arc::new(On {
                wake,
                net: Arc::new(net),
                open: Arc::new(Semaphore::new(MOST_OPEN)),
                line: Arc::new(Semaphore::new(settings.line().1)),
                sockets: Default::default(),
                queued,
                beat,
                settings,
                runtime: Some(runtime),
            })),
        })
    }
}

/// The bytes a resource's requests and sockets have in memory between the
/// network and its scripts, counted for it and for the whole server.
///
/// One rule keeps the count true: a [`Hold`] belongs to what owns the bytes,
/// is taken before they exist and at the most they may become, and is
/// dropped with them, never on its own. A connection's buffers are counted
/// by the task that owns the connection, for as long as it lives ([`LINK`],
/// [`Settings::socket`]); a request's body by its one owner, the request,
/// which lends the connection small copies ([`http::Body`]); a reply, a
/// message and a message to send by the value that carries them
/// ([`http::Response`], [`Paid`]).
///
/// What comes in waits for room, which slows the other side; what a script
/// sends is refused when there is none.
#[derive(Clone)]
pub struct Budget {
    own: Arc<Semaphore>,
    all: Arc<Semaphore>,
    #[cfg(test)]
    sizes: (usize, usize),
}

/// Bytes counted in a [`Budget`], given back when dropped.
pub struct Hold(OwnedSemaphorePermit, OwnedSemaphorePermit);

impl std::fmt::Debug for Hold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Hold({})", self.bytes())
    }
}

impl Budget {
    pub(crate) fn new(own: usize, all: Arc<Semaphore>, _all_size: usize) -> Budget {
        Budget {
            #[cfg(test)]
            sizes: (own, _all_size),
            own: Arc::new(Semaphore::new(own)),
            all,
        }
    }

    /// `bytes`, once there is room. Never more than the settings let one
    /// part be, so there always will be.
    pub fn take(&self, bytes: usize) -> impl Future<Output = Hold> + Send + 'static {
        let (own, all) = (self.own.clone(), self.all.clone());
        async move {
            // Always the resource's first: none waits for the server's while
            // the server's holder waits for its resource's.
            let n = u32::try_from(bytes).expect("checked in the settings");
            let own = own.acquire_many_owned(n).await.expect("never closed");
            let all = all.acquire_many_owned(n).await.expect("never closed");
            Hold(own, all)
        }
    }

    /// `bytes` now, or none.
    pub fn try_take(&self, bytes: usize) -> Option<Hold> {
        let n = u32::try_from(bytes).ok()?;
        let own = self.own.clone().try_acquire_many_owned(n).ok()?;
        let all = self.all.clone().try_acquire_many_owned(n).ok()?;
        Some(Hold(own, all))
    }

    /// Bytes held: the resource's and the server's.
    #[cfg(test)]
    pub fn held(&self) -> (usize, usize) {
        (
            self.sizes.0 - self.own.available_permits(),
            self.sizes.1 - self.all.available_permits(),
        )
    }
}

impl Hold {
    pub fn bytes(&self) -> usize {
        self.0.num_permits()
    }

    /// Takes `bytes` of these out, for a part with a life of its own.
    pub fn split(&mut self, bytes: usize) -> Hold {
        let part = |p: &mut OwnedSemaphorePermit| p.split(bytes).expect("no more than held");
        Hold(part(&mut self.0), part(&mut self.1))
    }

    /// Adds `more` of the same budget.
    pub fn merge(&mut self, more: Hold) {
        self.0.merge(more.0);
        self.1.merge(more.1);
    }

    /// Gives back all but `bytes`. Only for room taken for the most
    /// something may become, once it is there and smaller.
    pub fn keep(&mut self, bytes: usize) {
        let extra = self.0.num_permits().saturating_sub(bytes);
        drop(self.0.split(extra));
        drop(self.1.split(extra));
    }
}

/// The longest a line for a script or the owner's log may be: an error, a
/// note. Those wait for their callback outside the budget, so they are
/// bounded here instead: at most 256 answers, 256 refusals and 64 events a
/// socket wait per resource, each with a line or two.
pub const LINE_TEXT: usize = 512;

/// `text`, cut to [`LINE_TEXT`].
pub fn clip(mut text: String) -> String {
    if text.len() > LINE_TEXT {
        let mut end = LINE_TEXT;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.shrink_to_fit();
    }
    text
}

/// Bytes and their room in the budget as one value. The fields drop in
/// order: the bytes are freed, then the room is given back.
#[derive(Debug)]
pub struct Paid<T> {
    what: T,
    hold: Hold,
}

impl<T> Paid<T> {
    /// `hold` is what `what` takes in memory, all of it.
    pub fn new(what: T, hold: Hold) -> Paid<T> {
        Paid { what, hold }
    }

    /// For handing the bytes on: drop the room only once they are gone.
    pub fn open(self) -> (T, Hold) {
        (self.what, self.hold)
    }
}

impl<T> std::ops::Deref for Paid<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.what
    }
}

/// Runs `f`, which makes room for something of a script's: a request's
/// headers or body, a reply's, a message. In the tests, the allocator counts
/// what it allocates apart from what the connections take themselves
/// (`measure`). Nothing else.
fn counted<T>(f: impl FnOnce() -> T) -> T {
    #[cfg(test)]
    let _mine = measure::Mine::on();
    f()
}

#[cfg(test)]
mod measure;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod ws_tests;
