//! What a resource may connect to: the entries of `[network]`, the addresses
//! a script asks for, and the checks between them.
//!
//! An entry frees a host and a port. A scheme only gives the port (`http://`
//! and `ws://` 80, `https://` and `wss://` 443); a name with neither is 443.
//! `allow` is for every resource, `[network.resources]` only for the resource
//! it is listed under, and a resource may reach both. The same host and port
//! in both stops the start, so no one has to guess which one wins.
//!
//! A name must only ever find public addresses: a public name that leads into
//! the server's own network is refused. Local and private addresses are only
//! reached when an entry names them word for word (`127.0.0.1:4000`,
//! `localhost:4000`, `[fd00::5]:8080`), and only they may go unencrypted.
//! Every name is looked up once and the connection goes to the addresses that
//! were checked, never to a name looked up again (no DNS rebinding).

use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use crate::station::fetch::public;

/// The longest address a script may ask for.
pub const MAX_URL: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Host {
    /// A name, lowercase and without a final dot. Never `localhost`.
    Name(String),
    Ip(IpAddr),
    /// `localhost`: 127.0.0.1 and ::1, never looked up.
    Localhost,
}

impl Host {
    /// Whether this host is on the server's own machine or network: only
    /// those are reached unencrypted.
    pub fn local(&self) -> bool {
        match self {
            Host::Name(_) => false,
            Host::Ip(ip) => !public(*ip),
            Host::Localhost => true,
        }
    }
}

impl std::fmt::Display for Host {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Host::Name(n) => f.write_str(n),
            Host::Ip(IpAddr::V4(a)) => write!(f, "{a}"),
            Host::Ip(IpAddr::V6(a)) => write!(f, "[{a}]"),
            Host::Localhost => f.write_str("localhost"),
        }
    }
}

/// A host and a port: what one entry frees.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Target {
    pub host: Host,
    pub port: u16,
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.host, self.port)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    Http,
    Https,
    Ws,
    Wss,
}

impl Scheme {
    fn read(text: &str) -> Option<Scheme> {
        Some(match text {
            "http" => Scheme::Http,
            "https" => Scheme::Https,
            "ws" => Scheme::Ws,
            "wss" => Scheme::Wss,
            _ => return None,
        })
    }
    pub fn tls(self) -> bool {
        matches!(self, Scheme::Https | Scheme::Wss)
    }
    pub fn port(self) -> u16 {
        if self.tls() { 443 } else { 80 }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Scheme::Http => "http",
            Scheme::Https => "https",
            Scheme::Ws => "ws",
            Scheme::Wss => "wss",
        }
    }
}

/// An address a script asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Url {
    pub scheme: Scheme,
    pub target: Target,
    /// From the first `/`, the query included, the fragment left out.
    pub path: String,
}

impl Url {
    /// The `Host` header: the port only when it is not the scheme's own.
    pub fn host_header(&self) -> String {
        let host = self.target.host.to_string();
        if self.target.port == self.scheme.port() {
            host
        } else {
            format!("{host}:{}", self.target.port)
        }
    }

    /// Whether `other` has the same scheme, host and port.
    pub fn same_origin(&self, other: &Url) -> bool {
        self.scheme == other.scheme && self.target == other.target
    }
}

impl std::fmt::Display for Url {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}://{}{}",
            self.scheme.as_str(),
            self.host_header(),
            self.path
        )
    }
}

fn plain(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_graphic())
}

/// A host as written in an entry or an address: an IPv4 address, an IPv6
/// address in brackets, `localhost` or a name. Names are made lowercase and
/// lose a final dot. Returns the host and what follows it.
fn host_and_rest(text: &str) -> Result<(Host, &str), String> {
    if let Some(v6) = text.strip_prefix('[') {
        let (inside, after) = v6
            .split_once(']')
            .ok_or("an IPv6 address needs its closing ]")?;
        let ip: Ipv6Addr = inside.parse().map_err(|_| "not an IPv6 address")?;
        return Ok((Host::Ip(IpAddr::V6(ip)), after));
    }
    let end = text.find(':').unwrap_or(text.len());
    let (name, after) = text.split_at(end);
    if after.len() > 1 && after[1..].contains(':') {
        return Err("write an IPv6 address in brackets, like [::1]:4000".into());
    }
    if name.is_empty() || name.len() > 253 {
        return Err("no host".into());
    }
    if let Ok(ip) = name.parse::<Ipv4Addr>() {
        return Ok((Host::Ip(IpAddr::V4(ip)), after));
    }
    let name = name.trim_end_matches('.').to_ascii_lowercase();
    if name == "localhost" {
        return Ok((Host::Localhost, after));
    }
    let labels: Vec<&str> = name.split('.').collect();
    let ok = labels.iter().all(|l| {
        !l.is_empty()
            && l.len() <= 63
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    if !ok {
        return Err("not a host name".into());
    }
    // A name ending in a number (`2130706433`, `127.1`, `0x7f.1`) is an
    // address in another form that name lookups would take.
    let last = labels.last().copied().unwrap_or_default();
    if last.bytes().all(|b| b.is_ascii_digit())
        || (last.starts_with("0x") && last[2..].bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err("write an IPv4 address as four numbers a.b.c.d".into());
    }
    if name.ends_with(".localhost") {
        return Err("only localhost itself is the local machine".into());
    }
    Ok((Host::Name(name), after))
}

fn port(after: &str) -> Result<Option<u16>, String> {
    match after {
        "" => Ok(None),
        p => p
            .strip_prefix(':')
            .and_then(|n| n.parse::<u16>().ok())
            .filter(|n| *n != 0)
            .map(Some)
            .ok_or_else(|| "not a port".into()),
    }
}

/// Reads one entry of `[network]`.
pub fn entry(text: &str) -> Result<Target, String> {
    let fail = |why: &str| format!("[network] entry `{text}`: {why}");
    if !plain(text) || text.len() > 300 {
        return Err(fail(
            "write a host, with a port or a scheme if needed, without spaces",
        ));
    }
    let (scheme, rest) = match text.split_once("://") {
        Some((s, rest)) => {
            let s = Scheme::read(&s.to_ascii_lowercase())
                .ok_or_else(|| fail("only http://, https://, ws:// and wss:// entries; the scheme only gives the port"))?;
            (Some(s), rest.strip_suffix('/').unwrap_or(rest))
        }
        None => (None, text),
    };
    if rest.contains(['/', '?', '#']) {
        return Err(fail(
            "entries name a host and a port, not a path; give each service its own port or host name",
        ));
    }
    if rest.contains('@') {
        return Err(fail("no user name or password in an entry"));
    }
    let (host, after) = host_and_rest(rest).map_err(|e| fail(&e))?;
    let port = match (port(after).map_err(|e| fail(&e))?, scheme) {
        (Some(p), _) => p,
        (None, Some(s)) => s.port(),
        (None, None) if !host.local() => 443,
        (None, None) => {
            return Err(fail(
                "a local or private address needs its port, like 127.0.0.1:4000",
            ));
        }
    };
    if scheme.is_some_and(|s| !s.tls()) && !host.local() {
        return Err(fail(
            "unencrypted connections only go to local or private addresses; public hosts always need https:// or wss://",
        ));
    }
    Ok(Target { host, port })
}

/// Reads an address a script asked for, with one of `schemes`.
pub fn url(text: &str, schemes: &[Scheme]) -> Result<Url, String> {
    if text.is_empty() || text.len() > MAX_URL {
        return Err(format!("give an address of 1 to {MAX_URL} characters"));
    }
    if !plain(text) {
        return Err("the address has spaces, control or non-ASCII characters: encode them".into());
    }
    let (scheme, rest) = text
        .split_once("://")
        .and_then(|(s, rest)| Some((Scheme::read(&s.to_ascii_lowercase())?, rest)))
        .filter(|(s, _)| schemes.contains(s))
        .ok_or_else(|| {
            let names: Vec<String> = schemes
                .iter()
                .map(|s| format!("{}://", s.as_str()))
                .collect();
            format!("the address must start with {}", names.join(" or "))
        })?;
    let rest = rest.split('#').next().unwrap_or_default();
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    if authority.contains('@') {
        return Err("no user name or password in the address".into());
    }
    let (host, after) = host_and_rest(authority)?;
    let port = port(after)?.unwrap_or(scheme.port());
    let path = if path.is_empty() {
        "/".to_owned()
    } else if path.starts_with('?') {
        format!("/{path}")
    } else {
        path.to_owned()
    };
    Ok(Url {
        scheme,
        target: Target { host, port },
        path,
    })
}

/// Where a redirect from `base` to `location` goes.
pub fn redirect(base: &Url, location: &str) -> Result<Url, String> {
    let location = location.trim();
    let schemes = [
        base.scheme,
        if base.scheme.tls() {
            Scheme::Http
        } else {
            Scheme::Https
        },
    ];
    if location.contains("://") {
        return url(location, &schemes);
    }
    if let Some(rest) = location.strip_prefix("//") {
        return url(&format!("{}://{rest}", base.scheme.as_str()), &schemes);
    }
    let path = if location.starts_with('/') {
        location.to_owned()
    } else {
        let dir = base.path.split('?').next().unwrap_or("/");
        let dir = &dir[..dir.rfind('/').map_or(0, |i| i + 1)];
        format!("{dir}{location}")
    };
    url(
        &format!("{}://{}{path}", base.scheme.as_str(), base.host_header()),
        &schemes,
    )
}

/// `[network]`, read and checked: who may reach what.
#[derive(Clone, Debug, Default)]
pub struct Policy {
    all: BTreeSet<Target>,
    own: BTreeMap<String, BTreeSet<Target>>,
}

impl Policy {
    pub fn new(
        allow: &[String],
        resources: &BTreeMap<String, Vec<String>>,
    ) -> Result<Policy, String> {
        let mut policy = Policy::default();
        for text in allow {
            policy.all.insert(entry(text)?);
        }
        for (name, list) in resources {
            let own = policy.own.entry(name.clone()).or_default();
            for text in list {
                let target = entry(text)?;
                if policy.all.contains(&target) {
                    return Err(format!(
                        "[network] {target} is in allow and under [network.resources] {name}: allow already lets every resource reach it, so keep it in one place"
                    ));
                }
                own.insert(target);
            }
        }
        Ok(policy)
    }

    /// Whether `resource` may reach `target`.
    pub fn allows(&self, resource: &str, target: &Target) -> bool {
        self.all.contains(target)
            || self
                .own
                .get(resource)
                .is_some_and(|own| own.contains(target))
    }

    /// Checks `url` for `resource` before anything is looked up: the entry,
    /// and that a public host is encrypted.
    pub fn check(&self, resource: &str, url: &Url) -> Result<(), String> {
        // First, so `http://` for a public host is told what is wrong: no
        // entry could free it, and it says nothing about what is freed.
        if !url.scheme.tls() && !url.target.host.local() {
            return Err(format!(
                "{}: public hosts need https:// or wss://",
                url.target
            ));
        }
        if !self.allows(resource, &url.target) {
            return Err(format!(
                "{} is not allowed for this resource: add it to [network] in server.toml",
                url.target
            ));
        }
        Ok(())
    }
}

/// The addresses to connect to for `target`: `found`, the addresses its name
/// has, for a name. A name must only have public ones.
pub fn addresses(
    target: &Target,
    found: impl FnOnce() -> Result<Vec<SocketAddr>, String>,
) -> Result<Vec<SocketAddr>, String> {
    let port = target.port;
    match &target.host {
        Host::Ip(ip) => Ok(vec![SocketAddr::new(*ip, port)]),
        Host::Localhost => Ok(vec![
            SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port),
            SocketAddr::new(Ipv6Addr::LOCALHOST.into(), port),
        ]),
        Host::Name(name) => {
            let found = found()?;
            if found.is_empty() {
                return Err(format!("{name} has no address"));
            }
            if found.iter().any(|a| !public(a.ip())) {
                return Err(format!(
                    "{name} leads to a local or private address: a name must be public; write the address itself in [network]"
                ));
            }
            Ok(found
                .into_iter()
                .map(|a| SocketAddr::new(a.ip(), port))
                .collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(host: Host, port: u16) -> Target {
        Target { host, port }
    }
    fn name(n: &str) -> Host {
        Host::Name(n.into())
    }
    fn ip(text: &str) -> Host {
        Host::Ip(text.parse().unwrap())
    }

    #[test]
    fn an_entry_frees_a_host_and_a_port_the_scheme_only_gives_the_port() {
        assert_eq!(entry("discord.com"), Ok(t(name("discord.com"), 443)));
        assert_eq!(entry("Discord.COM."), Ok(t(name("discord.com"), 443)));
        assert_eq!(
            entry("api.example.com:8443"),
            Ok(t(name("api.example.com"), 8443))
        );
        assert_eq!(
            entry("https://api.example.com"),
            Ok(t(name("api.example.com"), 443))
        );
        assert_eq!(
            entry("wss://api.example.com/"),
            Ok(t(name("api.example.com"), 443))
        );
        assert_eq!(
            entry("https://api.example.com:8443"),
            Ok(t(name("api.example.com"), 8443))
        );
        assert_eq!(entry("http://192.168.1.5"), Ok(t(ip("192.168.1.5"), 80)));
        assert_eq!(entry("ws://127.0.0.1:4000"), Ok(t(ip("127.0.0.1"), 4000)));
        assert_eq!(entry("127.0.0.1:4000"), Ok(t(ip("127.0.0.1"), 4000)));
        assert_eq!(entry("localhost:4000"), Ok(t(Host::Localhost, 4000)));
        assert_eq!(entry("[::1]:4000"), Ok(t(ip("::1"), 4000)));
        assert_eq!(entry("http://[fd00::5]:8080"), Ok(t(ip("fd00::5"), 8080)));
        // A public address may be written as a number too, and is 443.
        assert_eq!(entry("1.1.1.1"), Ok(t(ip("1.1.1.1"), 443)));
    }

    #[test]
    fn entries_that_cannot_mean_one_thing_stop_the_start() {
        for (text, why) in [
            ("ssh://example.com", "only http://"),
            (
                "http://example.com",
                "public hosts always need https:// or wss://",
            ),
            ("ws://example.com:4000", "public hosts always need"),
            ("http://1.1.1.1", "public hosts always need"),
            ("127.0.0.1", "needs its port"),
            ("localhost", "needs its port"),
            ("[fd00::5]", "needs its port"),
            ("https://example.com/panel/", "not a path"),
            ("example.com/panel", "not a path"),
            ("user@example.com", "no user name"),
            ("::1:4000", "in brackets"),
            ("*.example.com", "not a host name"),
            ("2130706433", "four numbers"),
            ("example.localhost:80", "only localhost itself"),
            ("example.com:0", "not a port"),
            ("example.com:http", "not a port"),
            ("", "without spaces"),
            ("exa mple.com", "without spaces"),
        ] {
            let e = entry(text).expect_err(text);
            assert!(e.contains(why), "{text}: {e}");
            assert!(
                e.contains(&format!("`{text}`")),
                "{text}: the entry is named: {e}"
            );
        }
    }

    #[test]
    fn a_resource_reaches_allow_and_its_own_entries_only() {
        let resources = BTreeMap::from([
            ("panel".to_owned(), vec!["api.example.com".to_owned()]),
            ("bridge".to_owned(), vec!["127.0.0.1:4000".to_owned()]),
        ]);
        let p = Policy::new(&["discord.com".into()], &resources).unwrap();
        let discord = t(name("discord.com"), 443);
        let api = t(name("api.example.com"), 443);
        let bridge = t(ip("127.0.0.1"), 4000);
        assert!(
            p.allows("panel", &discord) && p.allows("panel", &api) && !p.allows("panel", &bridge)
        );
        assert!(
            p.allows("bridge", &discord)
                && !p.allows("bridge", &api)
                && p.allows("bridge", &bridge)
        );
        assert!(
            p.allows("other", &discord) && !p.allows("other", &api) && !p.allows("other", &bridge)
        );
        // The port is part of what is freed.
        assert!(!p.allows("panel", &t(name("discord.com"), 8443)));
        // `localhost` and 127.0.0.1 are different entries.
        assert!(!p.allows("bridge", &t(Host::Localhost, 4000)));
    }

    #[test]
    fn the_same_host_and_port_in_allow_and_a_resource_stops_the_start_other_ports_do_not() {
        // A reverse proxy: 3003 for everyone, 3001 and 3002 for one resource each.
        let resources = BTreeMap::from([
            ("panel".to_owned(), vec!["127.0.0.1:3001".to_owned()]),
            ("bridge".to_owned(), vec!["127.0.0.1:3002".to_owned()]),
        ]);
        let p = Policy::new(&["127.0.0.1:3003".into()], &resources).unwrap();
        assert!(
            p.allows("panel", &t(ip("127.0.0.1"), 3001))
                && !p.allows("bridge", &t(ip("127.0.0.1"), 3001))
        );
        assert!(p.allows("bridge", &t(ip("127.0.0.1"), 3003)));

        let both = BTreeMap::from([("panel".to_owned(), vec!["https://Discord.com".to_owned()])]);
        let e = Policy::new(&["discord.com".into()], &both).unwrap_err();
        assert!(e.contains("discord.com:443") && e.contains("panel"), "{e}");
    }

    #[test]
    fn a_request_is_checked_against_the_entries_and_must_be_encrypted_when_public() {
        let resources = BTreeMap::from([("bridge".to_owned(), vec!["127.0.0.1:4000".to_owned()])]);
        let p = Policy::new(&["discord.com".into()], &resources).unwrap();
        let web = [Scheme::Http, Scheme::Https];
        assert_eq!(
            p.check(
                "x",
                &url("https://discord.com/api/webhooks/1", &web).unwrap()
            ),
            Ok(())
        );
        // `discord.com` frees 443, but not unencrypted.
        let e = p
            .check("x", &url("http://discord.com:443/", &web).unwrap())
            .unwrap_err();
        assert!(e.contains("https://"), "{e}");
        // The usual mistake, `http://` for a public host: told to use https,
        // not to free port 80 (which would stop the start).
        for address in ["http://discord.com/", "http://example.com/"] {
            let e = p.check("x", &url(address, &web).unwrap()).unwrap_err();
            assert!(e.contains("public hosts need https://"), "{address}: {e}");
        }
        assert!(
            p.check("x", &url("https://discord.com:8443/", &web).unwrap())
                .unwrap_err()
                .contains("not allowed")
        );
        assert_eq!(
            p.check("bridge", &url("http://127.0.0.1:4000/x", &web).unwrap()),
            Ok(())
        );
        assert!(
            p.check("other", &url("http://127.0.0.1:4000/x", &web).unwrap())
                .is_err()
        );
    }

    #[test]
    fn addresses_are_read_and_written_back_the_same_way() {
        let web = [Scheme::Http, Scheme::Https];
        let u = url("HTTPS://Discord.com./api?x=1#top", &web).unwrap();
        assert_eq!(u.target, t(name("discord.com"), 443));
        assert_eq!(u.path, "/api?x=1");
        assert_eq!(u.to_string(), "https://discord.com/api?x=1");
        let u = url("http://[::1]:4000?x", &web).unwrap();
        assert_eq!(
            (u.host_header(), u.path.as_str()),
            ("[::1]:4000".to_owned(), "/?x")
        );
        assert!(
            url("ws://127.0.0.1:4000", &web)
                .unwrap_err()
                .contains("http:// or https://")
        );
        assert!(url("https://exa mple.com", &web).is_err());
        assert!(url("https://ex\u{e4}mple.com", &web).is_err());
        assert!(url("https://u:p@example.com", &web).is_err());
        assert!(
            url(
                &format!("https://example.com/{}", "a".repeat(MAX_URL)),
                &web
            )
            .is_err()
        );
    }

    #[test]
    fn redirects_resolve_against_where_they_came_from() {
        let base = url("https://example.com/a/b?q", &[Scheme::Https]).unwrap();
        assert_eq!(
            redirect(&base, "c").unwrap().to_string(),
            "https://example.com/a/c"
        );
        assert_eq!(
            redirect(&base, "/d").unwrap().to_string(),
            "https://example.com/d"
        );
        assert_eq!(
            redirect(&base, "//other.example.com/e")
                .unwrap()
                .to_string(),
            "https://other.example.com/e"
        );
        assert_eq!(
            redirect(&base, "http://127.0.0.1:4000/")
                .unwrap()
                .to_string(),
            "http://127.0.0.1:4000/"
        );
        assert!(redirect(&base, "ftp://example.com/").is_err());
    }

    #[test]
    fn a_name_must_lead_only_to_public_addresses() {
        let at = |text: &str| -> SocketAddr { text.parse().unwrap() };
        let discord = t(name("discord.com"), 443);
        assert_eq!(
            addresses(&discord, || Ok(vec![at("162.159.0.1:0")])),
            Ok(vec![at("162.159.0.1:443")])
        );
        let e = addresses(&discord, || {
            Ok(vec![at("162.159.0.1:0"), at("192.168.1.5:0")])
        })
        .unwrap_err();
        assert!(e.contains("local or private"), "{e}");
        assert!(addresses(&discord, || Ok(vec![at("[::ffff:127.0.0.1]:0")])).is_err());
        assert!(addresses(&discord, || Ok(vec![])).is_err());
        // Addresses written in an entry are taken as they are, and never looked up.
        let never = || -> Result<Vec<SocketAddr>, String> { panic!("looked up") };
        assert_eq!(
            addresses(&t(ip("192.168.1.5"), 80), never),
            Ok(vec![at("192.168.1.5:80")])
        );
        assert_eq!(
            addresses(&t(Host::Localhost, 4000), never),
            Ok(vec![at("127.0.0.1:4000"), at("[::1]:4000")])
        );
    }
}
