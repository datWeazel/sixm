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

pub use script::Session;

/// Requests open at once on the whole server, all resources together.
pub const MOST_OPEN: usize = 64;
/// WebSockets open at once on the whole server, all resources together.
pub const MOST_SOCKETS: usize = 64;
/// What one connection may read before we know what it is: `hyper`'s buffer
/// and a reply's head, `tungstenite`'s read buffer and its handshake (which
/// it caps at 64 KiB itself). Counted in the budget from the start.
pub const STAGING: usize = 64 << 10;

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
    /// Requests one resource may start in a second.
    pub per_second: u32,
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
    /// WebSocket messages one resource may send in a second, all its
    /// sockets together.
    pub messages_per_second: u32,
    /// Messages waiting to be sent on one WebSocket.
    pub send_queue: usize,
    /// Bytes one resource may have waiting: requests not yet answered,
    /// replies and messages not yet handed to its scripts, messages not yet
    /// sent.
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
            request_bytes: 1 << 20,
            response_bytes: 4 << 20,
            timeout_ms: 30_000,
            sockets: 4,
            message_bytes: 64 << 10,
            messages_per_second: 50,
            send_queue: 64,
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
        range("per_second", self.per_second.into(), 1, 1000)?;
        range("request_bytes", self.request_bytes as u64, 1024, 64 << 20)?;
        range("response_bytes", self.response_bytes as u64, 1024, 64 << 20)?;
        range("timeout_ms", self.timeout_ms, 1000, 300_000)?;
        range("sockets", self.sockets as u64, 1, 16)?;
        range("message_bytes", self.message_bytes as u64, 1024, 16 << 20)?;
        range(
            "messages_per_second",
            self.messages_per_second.into(),
            1,
            1000,
        )?;
        range("send_queue", self.send_queue as u64, 1, 1024)?;
        range("queued_bytes", self.queued_bytes as u64, 64 << 10, 1 << 30)?;
        range(
            "server_queued_bytes",
            self.server_queued_bytes as u64,
            64 << 10,
            4 << 30,
        )?;
        // Every request waiting for room may hold its connection's STAGING,
        // and every open socket what it may read next. With all of those
        // held, the largest reply must still fit, or it could wait forever.
        let need = |open: usize, sockets: usize| {
            open * STAGING + sockets * self.reading() + self.largest()
        };
        let own = need(self.open, self.sockets);
        if self.queued_bytes < own {
            return Err(format!(
                "[network] queued_bytes ({}) must be at least {own} for these limits: open × 65536, sockets × (2 × message_bytes + 65536), and the largest request or reply",
                self.queued_bytes
            ));
        }
        let all = need(MOST_OPEN, MOST_SOCKETS).max(self.queued_bytes);
        if self.server_queued_bytes < all {
            return Err(format!(
                "[network] server_queued_bytes ({}) must be at least queued_bytes and {all}: the server's {MOST_OPEN} requests and {MOST_SOCKETS} sockets, and the largest request or reply",
                self.server_queued_bytes
            ));
        }
        policy::Policy::new(&self.allow, &self.resources)
    }

    /// What an open socket holds to read its next message: one being put
    /// together, the frame being read, and the read buffer.
    fn reading(&self) -> usize {
        2 * self.message_bytes + STAGING
    }

    /// The most one request, reply or message sent may take at once.
    fn largest(&self) -> usize {
        (self.request_bytes + STAGING)
            .max(self.response_bytes)
            .max(2 * self.message_bytes)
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
            reading: self.reading(),
            timeout: Duration::from_millis(self.timeout_ms),
            beat,
        }
    }
}

/// The network for all resources: off, or a thread with the requests.
#[derive(Clone, Default)]
pub struct Engine {
    on: Option<Arc<On>>,
}

struct On {
    net: Arc<http::Net>,
    settings: Settings,
    /// Requests open on the whole server.
    open: Arc<AtomicUsize>,
    /// WebSockets open on the whole server.
    sockets: Arc<AtomicUsize>,
    /// Bytes waiting on the whole server.
    queued: Arc<Semaphore>,
    beat: ws::Beat,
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

    fn with(settings: Settings, net: http::Net) -> Result<Engine, String> {
        Self::with_beat(settings, net, ws::Beat::default())
    }

    fn with_beat(settings: Settings, net: http::Net, beat: ws::Beat) -> Result<Engine, String> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("sixm-network")
            .enable_all()
            .build()
            .map_err(|e| format!("network: {e}"))?;
        let queued = Arc::new(Semaphore::new(settings.server_queued_bytes));
        Ok(Engine {
            on: Some(Arc::new(On {
                net: Arc::new(net),
                settings,
                open: Default::default(),
                sockets: Default::default(),
                queued,
                beat,
                runtime: Some(runtime),
            })),
        })
    }
}

/// The bytes a resource has waiting between the network and its scripts,
/// counted for it and for the whole server. Each part holds its bytes
/// ([`Hold`]) until it is handed over or sent. What comes in waits for room,
/// which slows the other side; what a script sends is refused when there is
/// none.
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

    /// Adds `other`'s bytes to these.
    pub fn merge(&mut self, other: Hold) {
        self.0.merge(other.0);
        self.1.merge(other.1);
    }

    /// Gives back all but `bytes`.
    pub fn keep(&mut self, bytes: usize) {
        let extra = self.0.num_permits().saturating_sub(bytes);
        drop(self.0.split(extra));
        drop(self.1.split(extra));
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod ws_tests;
