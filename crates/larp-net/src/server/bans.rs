//! In-memory admission decisions; only the single resource thread saves snapshots.
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use serde::{Deserialize, Serialize};

const LIMIT: usize = 4 * 1024 * 1024;
pub(super) const WARNING: &str = "WARNING: Cannot read the ban list. Saved bans are not enforced. Changes last only until restart.";

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    number: u32,
    /// Empty only in a ban of a Fluxer account alone, from the console.
    #[serde(default)]
    key: String,
    /// The Fluxer account the player had proved when banned: digits. Not
    /// in files from before accounts were banned, nor in invitations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fluxer: Option<String>,
    name: String,
    by: String,
    unix: u64,
    reason: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Records {
    last: u32,
    rows: Vec<Row>,
}

#[derive(Clone, Default)]
pub(super) struct Bans {
    records: Records,
    path: Option<PathBuf>,
    original: Arc<Mutex<Option<Vec<u8>>>>,
    pub broken: bool,
    pub dirty: bool,
}

fn clean(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control() && !matches!(*c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).take(max).collect()
}

/// The UTC day of a Unix time, as 2026-12-31.
fn date(unix: u64) -> String {
    let z = unix / 86_400 + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{month:02}-{:02}", yoe + era * 400 + u64::from(month <= 2), doy - (153 * mp + 2) / 5 + 1)
}

// Only a missing directory entry means "no bans". Never follow a link or
// treat a failed open, failed read, invalid schema or partial record as empty.
fn read(path: &Path) -> Result<Option<Vec<u8>>, ()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Ok(m) if m.is_file() && m.len() <= LIMIT as u64 => {}
        _ => return Err(()),
    }
    let mut data = Vec::new();
    fs::File::open(path).map_err(|_| ())?.take(LIMIT as u64 + 1).read_to_end(&mut data).map_err(|_| ())?;
    if data.len() > LIMIT { return Err(()) }
    Ok(Some(data))
}

impl Bans {
    pub fn open(path: PathBuf) -> Self {
        let load = || -> Result<_, ()> {
            let original = read(&path)?;
            let records: Records = match &original {
                Some(data) => serde_json::from_slice(data).map_err(|_| ())?,
                None => Records::default(),
            };
            let mut previous = 0;
            let (mut keys, mut accounts) = (
                std::collections::HashSet::new(),
                std::collections::HashSet::new(),
            );
            for r in &records.rows {
                let keyed = !r.key.is_empty();
                if r.number <= previous
                    || r.number > records.last
                    || (keyed && r.key.len() != 64)
                    || !r
                        .key
                        .bytes()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
                    || (keyed && !keys.insert(&r.key))
                    || (!keyed && r.fluxer.is_none())
                    || r.fluxer
                        .as_ref()
                        .is_some_and(|id| !crate::fluxer::valid_id(id) || !accounts.insert(id))
                    || r.name != clean(&r.name, 32)
                    || r.by != clean(&r.by, 48)
                    || r.reason.trim().is_empty()
                    || r.reason != clean(&r.reason, 160)
                {
                    return Err(());
                }
                previous = r.number;
            }
            Ok(Self { records, path: Some(path.clone()), original: Arc::new(Mutex::new(original)), ..Self::default() })
        };
        load().unwrap_or_else(|_| Self { broken: true, ..Self::default() })
    }

    pub fn check(&self, key: &str) -> Result<(), String> {
        self.check_signed(key, None)
    }

    /// Refuses `key`, or Fluxer account `fluxer`. Pass an account only where
    /// the server checked the player's pass for it.
    pub fn check_signed(&self, key: &str, fluxer: Option<&str>) -> Result<(), String> {
        match self.row(key, fluxer) {
            Some(r) => Err(format!("Banned: {}", r.reason)),
            None => Ok(()),
        }
    }

    /// The number of the ban that already holds `key` or account `fluxer`.
    pub fn holding(&self, key: &str, fluxer: Option<&str>) -> Option<u32> {
        self.row(key, fluxer).map(|r| r.number)
    }

    fn row(&self, key: &str, fluxer: Option<&str>) -> Option<&Row> {
        self.records.rows.iter().find(|r| {
            (!r.key.is_empty() && r.key == key)
                || (fluxer.is_some() && r.fluxer.as_deref() == fluxer)
        })
    }

    pub fn add(&mut self, key: String, name: &str, by: &str, reason: &str) -> Option<u32> {
        self.add_signed(key, None, name, by, reason)
    }

    /// Adds a row for `key` and the Fluxer account `fluxer` (digits). The
    /// key may be empty when there is an account.
    pub fn add_signed(
        &mut self,
        key: String,
        fluxer: Option<String>,
        name: &str,
        by: &str,
        reason: &str,
    ) -> Option<u32> {
        if (key.is_empty() && fluxer.is_none())
            || fluxer
                .as_deref()
                .is_some_and(|id| !crate::fluxer::valid_id(id))
            || self.check_signed(&key, fluxer.as_deref()).is_err()
            || reason.trim().is_empty()
            || reason != clean(reason, 160)
        {
            return None;
        }
        let number = self.records.last.checked_add(1)?;
        self.records.last = number;
        let unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        self.records.rows.push(Row {
            number,
            key,
            fluxer,
            name: clean(name, 32),
            by: clean(by, 48),
            unix,
            reason: reason.into(),
        });
        self.dirty = true;
        Some(number)
    }

    pub fn remove(&mut self, number: u32) -> bool {
        let Some(i) = self.records.rows.iter().position(|r| r.number == number) else { return false };
        self.records.rows.remove(i);
        self.dirty = true;
        true
    }

    pub fn list(&self, after: u32) -> Vec<String> {
        let mut lines = Vec::new();
        if self.broken { lines.push(WARNING.into()) }
        else if self.dirty { lines.push("WARNING: Unsaved changes last only until restart.".into()) }
        let mut page = self.records.rows.iter().filter(|r| r.number > after);
        let mut last = after;
        for r in page.by_ref().take(5) {
            let who = match (r.name.as_str(), &r.fluxer) {
                ("", Some(id)) => format!("fluxer:{id}"),
                (name, Some(id)) => format!("{name} (fluxer:{id})"),
                (name, None) => name.into(),
            };
            lines.push(format!(
                "Ban {}: {who}, on {} by {}: {}",
                r.number,
                date(r.unix),
                r.by,
                r.reason
            ));
            last = r.number;
        }
        if last == after { lines.push(if after == 0 { "Nobody is banned." } else { "No more bans." }.into()) }
        if page.next().is_some() { lines.push(format!("There are more: bans {last}")) }
        lines
    }

    pub fn save(&self) -> Result<(), ()> {
        let path = self.path.as_ref().ok_or(())?;
        let mut original = self.original.lock().map_err(|_| ())?;
        let data = serde_json::to_vec(&self.records).map_err(|_| ())?;
        replace(path, &mut *original, data)
    }
}

fn replace(path: &Path, original: &mut Option<Vec<u8>>, data: Vec<u8>) -> Result<(), ()> {
        if data.len() > LIMIT || read(path)? != *original { return Err(()) }
        let temp = path.with_extension("json.new");
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temp).map_err(|_| ())?;
        let written = file.write_all(&data).and_then(|_| file.sync_all());
        drop(file);
        if written.is_err() || !matches!(read(path), Ok(bytes) if bytes == *original) || fs::rename(&temp, path).is_err() {
            let _ = fs::remove_file(&temp);
            return Err(())
        }
        *original = Some(data);
        Ok(())
}

mod whitelist;
pub(super) use whitelist::Whitelist;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        for (unix, day) in [(0, "1970-01-01"), (951_782_400, "2000-02-29"), (1_798_675_199, "2026-12-30"), (1_798_761_600, "2027-01-01")] {
            assert_eq!(date(unix), day);
        }
    }

    #[test]
    fn admission_restart_unban_and_failures() {
        let dir = std::env::temp_dir().join(format!("moderation-{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("bans.json");
        let key = "a".repeat(64);
        let mut b = Bans::open(path.clone());
        assert_eq!(b.add(key.clone(), "test", "console", "test reason"), Some(1));
        assert!(b.check(&key).is_err());
        assert!(!b.list(0).join("").contains(&key));
        b.save().unwrap();
        let mut b = Bans::open(path.clone());
        assert_eq!(b.check(&key), Err("Banned: test reason".into()));
        assert!(b.check(&"b".repeat(64)).is_ok());
        assert!(!b.remove(2));
        assert!(b.remove(1));
        b.save().unwrap();
        let mut b = Bans::open(path.clone());
        assert!(b.check(&key).is_ok());
        assert_eq!(b.add(key.clone(), "test", "console", "test"), Some(2));
        fs::write(&path, b"broken").unwrap();
        assert!(b.save().is_err());
        assert!(b.check(&key).is_err());
        for bad in [b"broken".as_slice(), b"{}", b"{\"last\":0,\"rows\":[{}]}"] {
            fs::write(&path, bad).unwrap();
            let mut broken = Bans::open(path.clone());
            assert!(broken.broken && broken.list(0)[0].starts_with("WARNING"));
            assert!(broken.add(key.clone(), "test", "console", "test").is_some());
            assert!(broken.save().is_err());
            assert_eq!(fs::read(&path).unwrap(), bad);
        }
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(Bans::open(path.clone()).broken);
        fs::remove_dir(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn a_ban_holds_a_fluxer_account() {
        let dir = std::env::temp_dir().join(format!(
            "moderation-fluxer-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("bans.json");
        let (a, b, c) = ("a".repeat(64), "b".repeat(64), "c".repeat(64));
        // A file from before accounts were banned still loads and holds.
        let old = format!(
            r#"{{"last":1,"rows":[{{"number":1,"key":"{a}","name":"old","by":"console","unix":0,"reason":"old reason"}}]}}"#
        );
        fs::write(&path, &old).unwrap();
        let mut bans = Bans::open(path.clone());
        assert!(!bans.broken);
        assert_eq!(
            bans.check_signed(&a, Some("42")),
            Err("Banned: old reason".into())
        );
        assert!(bans.check_signed(&b, Some("42")).is_ok());
        // Banned with account 42: any key signed in with 42 is refused.
        assert_eq!(
            bans.add_signed(b.clone(), Some("42".into()), "sam", "console", "cheating"),
            Some(2)
        );
        assert_eq!(
            bans.check_signed(&c, Some("42")),
            Err("Banned: cheating".into())
        );
        assert!(bans.check_signed(&c, Some("43")).is_ok() && bans.check_signed(&c, None).is_ok());
        assert!(bans.check(&b).is_err(), "the key too, without the account");
        // An account alone, from the console.
        assert_eq!(
            bans.add_signed(String::new(), Some("44".into()), "", "console", "spam"),
            Some(3)
        );
        assert!(bans.check_signed(&c, Some("44")).is_err() && bans.check("").is_ok());
        for (key, fluxer) in [
            (String::new(), None),
            (c.clone(), Some("x1".to_owned())),
            (c.clone(), Some("42".to_owned())),
        ] {
            assert_eq!(bans.add_signed(key, fluxer, "", "console", "reason"), None);
        }
        let list = bans.list(0).join("\n");
        assert!(
            list.contains("Ban 1: old, on")
                && list.contains("Ban 2: sam (fluxer:42)")
                && list.contains("Ban 3: fluxer:44"),
            "{list}"
        );
        bans.save().unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert_eq!(
            saved.matches("fluxer").count(),
            2,
            "rows without an account are written as before"
        );
        let bans = Bans::open(path.clone());
        assert!(
            !bans.broken
                && bans.check_signed(&c, Some("42")).is_err()
                && bans.check_signed(&c, Some("44")).is_err()
        );
        // Accounts are digits, once each, and a row has a key or an account.
        let row = |n: u32, key: &str, fluxer: &str| {
            format!(
                r#"{{"number":{n},"key":"{key}","name":"","by":"","unix":0,"reason":"r"{fluxer}}}"#
            )
        };
        for bad in [
            row(1, &a, r#","fluxer":"4x""#),
            row(1, &a, r#","fluxer":"""#),
            row(1, "", ""),
            format!(
                "{},{}",
                row(1, &a, r#","fluxer":"7""#),
                row(2, &b, r#","fluxer":"7""#)
            ),
        ] {
            fs::write(&path, format!(r#"{{"last":2,"rows":[{bad}]}}"#)).unwrap();
            assert!(Bans::open(path.clone()).broken, "{bad}");
        }
        fs::write(
            &path,
            format!(
                r#"{{"last":1,"rows":[{}]}}"#,
                row(1, "", r#","fluxer":"7""#)
            ),
        )
        .unwrap();
        assert!(
            Bans::open(path.clone())
                .check_signed(&a, Some("7"))
                .is_err()
        );
        fs::remove_file(&path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
