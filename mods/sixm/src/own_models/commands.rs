//! Local model commands.
#![forbid(unsafe_code)]

#[derive(Debug, PartialEq, Eq)]
pub enum Command<'a> {
    Status,
    Enable(bool),
    Find(&'a str),
    Watch(Seconds),
    Server(bool),
    Grow(bool),
    Collision(bool),
    Slot(u64),
    Registered,
    /// `models keys`: the models of their own keys made this session, and their shapes' state.
    Keys,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seconds(pub(super) u16);

pub fn parse(line: &str) -> Result<Command<'_>, &'static str> {
    const USAGE: &str = "models [status | on | off | server on|off | grow on|off | collision on|off | find <model> | watch <1..300> | slot <0x model key> | registered | keys]";
    if line.len() > 128 || line.bytes().any(|b| !b.is_ascii_graphic() && b != b' ') {
        return Err(USAGE);
    }
    let mut words = line.split_ascii_whitespace();
    if words.next() != Some("models") {
        return Err(USAGE);
    }
    let first = words.next();
    match (first, words.next(), words.next()) {
        (Some("keys"), None, None) => Ok(Command::Keys),
        (None | Some("status"), None, None) => Ok(Command::Status),
        (Some("on"), None, None) => Ok(Command::Enable(true)),
        (Some("off"), None, None) => Ok(Command::Enable(false)),
        (Some("server"), Some("on"), None) => Ok(Command::Server(true)),
        (Some("server"), Some("off"), None) => Ok(Command::Server(false)),
        (Some("grow"), Some("on"), None) => Ok(Command::Grow(true)),
        (Some("grow"), Some("off"), None) => Ok(Command::Grow(false)),
        (Some("collision"), Some("on"), None) => Ok(Command::Collision(true)),
        (Some("collision"), Some("off"), None) => Ok(Command::Collision(false)),
        // Catalogue key only. Never derive a filesystem name from it.
        (Some("find"), Some(name), None)
            if name.len() <= 64 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') =>
        {
            Ok(Command::Find(name))
        }
        (Some("registered"), None, None) => Ok(Command::Registered),
        (Some("slot"), Some(k), None) => k
            .strip_prefix("0x")
            .filter(|h| (1..=16).contains(&h.len()))
            .and_then(|h| u64::from_str_radix(h, 16).ok())
            .map(Command::Slot)
            .ok_or(USAGE),
        (Some("watch"), Some(n), None) if n.bytes().all(|b| b.is_ascii_digit()) => {
            let seconds = n.parse::<u16>().map_err(|_| USAGE)?;
            if !(1..=300).contains(&seconds) {
                return Err(USAGE);
            }
            Ok(Command::Watch(Seconds(seconds)))
        }
        _ => Err(USAGE),
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Metadata {
    pub length: u64,
    pub sha256: [u8; 32],
}

#[cfg(test)]
const LIMIT: usize = 8192;

/// Caller supplies only precomputed metadata and a monotonic elapsed time.
/// Counts include duplicate sightings; missing rows after overflow prove nothing.
#[cfg(test)]
pub struct Report {
    end_ms: u64,
    last_ms: u64,
    rows: std::collections::HashMap<Metadata, u64>,
    dropped: u64,
}

#[cfg(test)]
impl Report {
    pub fn new(seconds: Seconds) -> Result<Self, &'static str> {
        let mut rows = std::collections::HashMap::new();
        rows.try_reserve(LIMIT).map_err(|_| "no room for report")?;
        Ok(Self {
            end_ms: u64::from(seconds.0) * 1000,
            last_ms: 0,
            rows,
            dropped: 0,
        })
    }

    /// Call even when no rows arrive. A backwards step also latches expiry.
    pub fn expired(&mut self, elapsed_ms: u64) -> bool {
        if elapsed_ms >= self.end_ms || elapsed_ms < self.last_ms {
            self.end_ms = 0;
            return true;
        }
        self.last_ms = elapsed_ms;
        false
    }

    pub fn record(&mut self, elapsed_ms: u64, item: Metadata) -> bool {
        if self.expired(elapsed_ms) {
            return false;
        }
        if let Some(count) = self.rows.get_mut(&item) {
            *count = count.saturating_add(1);
        } else if self.rows.len() < LIMIT {
            self.rows.insert(item, 1);
        } else {
            self.dropped = self.dropped.saturating_add(1);
        }
        true
    }

    pub fn rows(&self) -> impl Iterator<Item = (Metadata, u64)> + '_ {
        self.rows.iter().map(|(&key, &count)| (key, count))
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grammar() {
        assert_eq!(parse("models"), Ok(Command::Status));
        assert_eq!(parse("models status"), Ok(Command::Status));
        assert_eq!(parse("models on"), Ok(Command::Enable(true)));
        assert_eq!(parse("models off"), Ok(Command::Enable(false)));
        assert_eq!(parse("models grow off"), Ok(Command::Grow(false)));
        assert_eq!(parse("models collision off"), Ok(Command::Collision(false)));
        assert_eq!(parse("models collision on"), Ok(Command::Collision(true)));
        assert_eq!(parse("models grow on"), Ok(Command::Grow(true)));
        assert_eq!(parse("models find test_1"), Ok(Command::Find("test_1")));
        assert_eq!(parse("models watch 300"), Ok(Command::Watch(Seconds(300))));
        assert_eq!(parse("models find x"), Ok(Command::Find("x")));
        assert_eq!(parse("models keys"), Ok(Command::Keys));
        for bad in [
            "find",
            "on now",
            "find ../x",
            "find x:y",
            "find a\\b",
            "find x.y",
            "watch 0",
            "watch -1",
            "watch 301",
            "watch 65536",
            "watch 1 extra",
            "watch 1\non",
        ] {
            assert!(parse(&format!("models {bad}")).is_err(), "{bad}");
        }
        assert!(parse(&format!("models find {}", "a".repeat(65))).is_err());
    }

    fn item(length: u64) -> Metadata {
        Metadata {
            length,
            sha256: [1; 32],
        }
    }

    #[test]
    fn quiet_expiry_needs_no_rows() {
        let mut report = Report::new(Seconds(1)).unwrap();
        assert!(!report.expired(999));
        assert!(report.expired(1000));
        assert!(report.expired(0));
        assert!(!report.record(5, item(1)));
        assert_eq!(report.rows().count(), 0);
    }

    #[test]
    fn expiry_and_clock_regression_latch_closed() {
        let mut report = Report::new(Seconds(1)).unwrap();
        assert!(report.record(999, item(1)));
        assert!(!report.record(1000, item(1)));
        assert!(!report.record(999, item(1)));
        assert_eq!(report.rows().next(), Some((item(1), 1)));
        let mut report = Report::new(Seconds(1)).unwrap();
        assert!(report.record(1, item(1)));
        assert!(!report.record(0, item(1)));
        assert!(!report.record(2, item(1)));
    }

    #[test]
    fn bounded_and_distinguishes_hash_and_size() {
        let mut report = Report::new(Seconds(1)).unwrap();
        for n in 1..LIMIT as u64 {
            assert!(report.record(1, item(n)));
        }
        let other = Metadata {
            sha256: [2; 32],
            ..item(1)
        };
        assert!(report.record(2, other));
        assert!(report.record(3, item(LIMIT as u64)));
        assert!(report.record(4, item(1)));
        assert_eq!(report.rows().count(), LIMIT);
        assert_eq!(report.dropped(), 1);
        assert!(report.rows().any(|row| row == (item(1), 2)));
        assert!(report.rows().any(|row| row == (other, 1)));
    }
}

