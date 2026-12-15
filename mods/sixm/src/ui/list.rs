//! Which servers the browser shows, and in what order.

use larp_net::list::Listed;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    /// Fullest first.
    #[default]
    Players,
    Name,
    /// Heard from most recently first.
    Seen,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Any,
    Story,
    Free,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub search: String,
    pub sort: Sort,
    pub mode: Mode,
    pub hide_empty: bool,
    pub hide_full: bool,
    /// Hide servers that speak another protocol.
    pub hide_other: bool,
}

/// The mode a server's entry is for (`true`: story), and its name without that.
pub fn mode(name: &str) -> (Option<bool>, &str) {
    if let Some(n) = name.strip_suffix(" (story mode)") {
        (Some(true), n)
    } else if let Some(n) = name.strip_suffix(" (free roam)") {
        (Some(false), n)
    } else {
        (None, name)
    }
}

pub fn full(server: &Listed) -> bool {
    let l = &server.listing;
    l.max_players > 0 && l.occupancy() >= l.max_players as usize
}

fn matches(server: &Listed, filter: &Filter, version: u32) -> bool {
    let l = &server.listing;
    if filter.hide_empty && l.occupancy() == 0
        || filter.hide_full && full(server)
        || filter.hide_other && l.version != version
    {
        return false;
    }
    let story = mode(&l.name).0;
    if filter.mode == Mode::Story && story == Some(false)
        || filter.mode == Mode::Free && story == Some(true)
    {
        return false;
    }
    let words = filter.search.to_lowercase();
    words.split_whitespace().all(|word| {
        l.name.to_lowercase().contains(word)
            || l.description.to_lowercase().contains(word)
            || l.tags.iter().any(|t| t.to_lowercase().contains(word))
    })
}

/// The server the game is in, or is joining or rejoining: the address it
/// was joined at and, if it was checked, its certificate's fingerprint.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Connected<'a> {
    pub address: &'a str,
    pub pin: Option<&'a str>,
}

impl Connected<'_> {
    /// Whether the server listed (or visited) at `join` with `fingerprint` is
    /// this one. The fingerprint names a server wherever it is reached, so
    /// it decides when both are known; otherwise the addresses must agree.
    pub fn is(&self, fingerprint: &str, join: &str) -> bool {
        let fingerprint = fingerprint.trim();
        if let Some(pin) = self.pin.map(str::trim).filter(|p| !p.is_empty())
            && !fingerprint.is_empty()
        {
            return pin.eq_ignore_ascii_case(fingerprint);
        }
        // An invite code also names the server by its certificate.
        if larp_net::meet::read_code(self.address).is_some() {
            return !fingerprint.is_empty() && larp_net::meet::means(self.address, fingerprint);
        }
        address(self.address).is_some_and(|a| address(join) == Some(a))
    }
}

/// `host`, `host:port` or `ip:port` as one spelling: the host in lower case
/// (an IP address written the usual way, `localhost` as 127.0.0.1) and the
/// port, the default one if none is given. Names are not looked up.
fn address(text: &str) -> Option<(String, u16)> {
    let text = text.trim();
    let (host, port) = match text.parse::<std::net::SocketAddr>() {
        Ok(at) => (at.ip().to_string(), at.port()),
        Err(_) => match text.rsplit_once(':') {
            // As `larp_net::client::resolve` reads it: one colon, then a port.
            Some((host, port)) if !host.contains(':') => (host.to_owned(), port.parse().ok()?),
            _ => (text.to_owned(), larp_net::proto::DEFAULT_PORT),
        },
    };
    let host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.');
    if host.is_empty() {
        return None;
    }
    let host = match host.parse::<std::net::IpAddr>() {
        Ok(ip) => ip.to_canonical().to_string(),
        Err(_) if host.eq_ignore_ascii_case("localhost") => "127.0.0.1".to_owned(),
        Err(_) => host.to_ascii_lowercase(),
    };
    Some((host, port))
}

/// The places in `servers` of those `filter` shows, in its order. `version`
/// is the protocol this game speaks.
pub fn shown(servers: &[Listed], filter: &Filter, version: u32) -> Vec<usize> {
    let mut places: Vec<usize> = (0..servers.len())
        .filter(|&i| matches(&servers[i], filter, version))
        .collect();
    places.sort_by(|&a, &b| {
        let (a, b) = (&servers[a], &servers[b]);
        let by_name = || {
            mode(&a.listing.name)
                .1
                .to_lowercase()
                .cmp(&mode(&b.listing.name).1.to_lowercase())
        };
        match filter.sort {
            Sort::Players => b
                .listing
                .occupancy()
                .cmp(&a.listing.occupancy())
                .then_with(by_name),
            Sort::Name => by_name(),
            Sort::Seen => b.seen.cmp(&a.seen).then_with(by_name),
        }
    });
    places
}

#[cfg(test)]
mod tests {
    use super::*;
    use larp_net::list::Listing;

    fn server(name: &str, players: usize, most: u32, version: u32, seen: u64) -> Listed {
        Listed {
            listing: Listing {
                name: name.into(),
                description: format!("{name} described"),
                tags: vec!["drift".into()],
                players: (0..players).map(|i| format!("p{i}")).collect(),
                max_players: most,
                version,
                ..Listing::default()
            },
            key: name.into(),
            join: "host:1".into(),
            seen,
        }
    }

    fn names(servers: &[Listed], filter: &Filter) -> Vec<String> {
        shown(servers, filter, 11)
            .into_iter()
            .map(|i| servers[i].listing.name.clone())
            .collect()
    }

    #[test]
    fn a_partial_roster_is_still_full() {
        let mut busy = server("Busy", 0, 64, 11, 20);
        busy.listing.player_count = Some(64);
        let servers = [busy, server("Quiet", 1, 64, 11, 20)];
        let mut filter = Filter {
            hide_empty: true,
            ..Filter::default()
        };
        assert!(full(&servers[0]));
        assert_eq!(names(&servers, &filter), ["Busy", "Quiet"]);
        filter.hide_full = true;
        assert_eq!(names(&servers, &filter), ["Quiet"]);
    }

    #[test]
    fn servers_are_searched_filtered_and_sorted() {
        let servers = [
            server("Beta (story mode)", 0, 8, 11, 30),
            server("alpha (free roam)", 8, 8, 11, 10),
            server("Gamma", 3, 8, 10, 20),
            server("delta", 5, 0, 11, 40),
        ];
        let all = Filter::default();
        assert_eq!(
            names(&servers, &all),
            ["alpha (free roam)", "delta", "Gamma", "Beta (story mode)"]
        );
        assert_eq!(
            names(
                &servers,
                &Filter {
                    sort: Sort::Name,
                    ..all.clone()
                }
            ),
            ["alpha (free roam)", "Beta (story mode)", "delta", "Gamma"]
        );
        assert_eq!(
            names(
                &servers,
                &Filter {
                    sort: Sort::Seen,
                    ..all.clone()
                }
            ),
            ["delta", "Beta (story mode)", "Gamma", "alpha (free roam)"]
        );
        assert_eq!(
            names(
                &servers,
                &Filter {
                    hide_empty: true,
                    hide_full: true,
                    ..all.clone()
                }
            ),
            ["delta", "Gamma"]
        );
        assert_eq!(
            names(
                &servers,
                &Filter {
                    hide_other: true,
                    ..all.clone()
                }
            ),
            ["alpha (free roam)", "delta", "Beta (story mode)"]
        );
        assert_eq!(
            names(
                &servers,
                &Filter {
                    mode: Mode::Story,
                    ..all.clone()
                }
            ),
            ["delta", "Gamma", "Beta (story mode)"]
        );
        assert_eq!(
            names(
                &servers,
                &Filter {
                    mode: Mode::Free,
                    ..all.clone()
                }
            ),
            ["alpha (free roam)", "delta", "Gamma"]
        );
        assert_eq!(
            names(
                &servers,
                &Filter {
                    search: "GAM desc".into(),
                    ..all.clone()
                }
            ),
            ["Gamma"]
        );
        assert_eq!(
            names(
                &servers,
                &Filter {
                    search: "drift".into(),
                    ..all.clone()
                }
            )
            .len(),
            4
        );
        assert!(
            names(
                &servers,
                &Filter {
                    search: "nothing".into(),
                    ..all
                }
            )
            .is_empty()
        );
        // A server with no limit is never full.
        assert!(!full(&servers[3]));
        assert!(full(&servers[1]));
    }

    #[test]
    fn the_server_joined_is_known_by_its_fingerprint_or_its_address() {
        let print = "ab".repeat(32);
        let other = "cd".repeat(32);
        // Joined from the list: the fingerprint decides, whatever the address.
        let listed = Connected {
            address: "play.example.org:30120",
            pin: Some(&print),
        };
        assert!(listed.is(&print.to_uppercase(), "203.0.113.5:30120"));
        assert!(!listed.is(&other, "play.example.org:30120"));
        // A listing without one is matched by address.
        assert!(listed.is("", "Play.Example.org"));
        // Joined by address alone: the same place, however it is written.
        let typed = |address| Connected { address, pin: None };
        assert!(typed("203.0.113.5").is(&print, "203.0.113.5:30120"));
        assert!(typed(" 203.0.113.5:30120 ").is("", "203.0.113.5"));
        assert!(typed("localhost:30121").is("", "127.0.0.1:30121"));
        assert!(typed("[::ffff:203.0.113.5]:30120").is("", "203.0.113.5:30120"));
        assert!(typed("[::1]").is("", "[::1]:30120"));
        assert!(typed("PLAY.example.org.:7777").is("", "play.example.org:7777"));
        assert!(!typed("203.0.113.5:30121").is("", "203.0.113.5:30120"));
        assert!(!typed("203.0.113.6").is("", "203.0.113.5"));
        assert!(!typed("").is("", ""));
        assert!(!typed("203.0.113.5:port").is("", "203.0.113.5:port"));
        // Joined by invite code: the code names the certificate.
        let code = larp_net::meet::code(&print);
        assert!(typed(&code).is(&print, "203.0.113.5:30120"));
        assert!(!typed(&code).is(&other, "203.0.113.5:30120"));
        assert!(!typed(&code).is("", &code));
    }
}
