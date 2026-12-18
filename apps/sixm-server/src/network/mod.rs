//! Server scripts' connections out: `http.request` and `PerformHttpRequest`.
//!
//! Off unless `server.toml` has `[network]`, and then only to the hosts it
//! frees ([`policy`]). Requests run on a thread of their own ([`Engine`]) and
//! their answers reach the script's callback in the resources' tick
//! ([`Session`]), as database answers do. Client scripts and pages never get
//! any of this.

pub mod http;
pub mod policy;
mod script;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

pub use script::Session;

/// Requests open at once on the whole server, all resources together.
pub const MOST_OPEN: usize = 64;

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
        policy::Policy::new(&self.allow, &self.resources)
    }

    fn limits(&self) -> http::Limits {
        http::Limits {
            response_bytes: self.response_bytes,
            timeout: Duration::from_millis(self.timeout_ms),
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
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("sixm-network")
            .enable_all()
            .build()
            .map_err(|e| format!("network: {e}"))?;
        Ok(Engine {
            on: Some(Arc::new(On {
                net: Arc::new(net),
                settings,
                open: Default::default(),
                runtime: Some(runtime),
            })),
        })
    }
}

#[cfg(test)]
mod tests;
