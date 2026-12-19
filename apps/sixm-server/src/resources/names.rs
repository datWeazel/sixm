//! Models of a name of their own. A model file with a `name` and no stock fingerprints is given a
//! donor: a stock prop that the free-roam world never places ([`DONORS`], from a census of the
//! whole map). Its parts get the donor's fingerprints, and map entries that use the name get the
//! donor's key, so every player's game sees an ordinary model file and map. The donor is the free
//! one whose box is nearest the shape's, so its collision is about the shape's size.
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::Mutex;

/// The donor table: built in, written by `tools/model-donors.py` from the census.
const DONORS: &str = include_str!("donors.json");

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Donor {
    pub key: String,
    pub parts: Vec<DonorPart>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DonorPart {
    pub part: u16,
    pub lod: u8,
    pub low: [f32; 3],
    pub high: [f32; 3],
    pub points: (u32, String),
    pub triangles: (u32, String),
}

impl Donor {
    pub(super) fn key(&self) -> u64 {
        self.key.strip_prefix("0x").and_then(|k| u64::from_str_radix(k, 16).ok()).unwrap_or(0)
    }
    /// Whether it is one part at its finest detail. A named model is one part, put on the donor's
    /// first: on a donor of several, the others stay stock and the model never grows (seen live
    /// 2026-12-18 on 0x917f06f7a1a40d45, four parts: nothing grown, at any triangle count).
    fn one_part(&self) -> bool {
        self.parts.iter().filter(|p| p.lod == 0).count() == 1
    }
    /// The box of its first part at its finest detail: where its collision is.
    fn main_box(&self) -> Option<([f32; 3], [f32; 3])> {
        self.parts.iter().min_by_key(|p| (p.lod, p.part)).map(|p| (p.low, p.high))
    }
}

/// Donors left out of the table: the game never hands their blocks over while a server's models
/// are on (a live pass, 2026-12-18), so a model on one never grows. Shared with
/// `tools/model-donors.py`, which leaves them out of the table it writes.
const LEFT_OUT: &str = include_str!("donors-left-out.txt");

fn left_out(key: u64) -> bool {
    LEFT_OUT
        .lines()
        .filter_map(|l| l.trim().strip_prefix("0x"))
        .filter_map(|k| u64::from_str_radix(k, 16).ok())
        .any(|k| k == key)
}


pub(super) fn table() -> &'static [Donor] {
    static TABLE: std::sync::OnceLock<Vec<Donor>> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let list: Vec<Donor> = serde_json::from_str(DONORS).unwrap_or_default();
        list.into_iter().filter(|d| d.key() != 0 && d.main_box().is_some() && d.one_part() && !left_out(d.key())).collect()
    })
}

/// A name a model file may take: 1-48 of a-z, 0-9 and `_`, not a key.
pub(super) fn valid(name: &str) -> bool {
    (1..=48).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        && !name.starts_with("0x")
}

/// A donor handed out: to which resource, for which name, and whether that resource runs it now.
/// One a model gave up (its resource stopped, or a restart left it out or renamed it) stays with
/// that resource and name, not running, until the server restarts: players who were there may
/// still have its old shape on that donor, and a server restart is when every one of them joins
/// again. Only the same model of the same resource gets it back.
#[derive(Clone, Debug, PartialEq)]
struct Held {
    resource: String,
    name: String,
    running: bool,
}
type Book = BTreeMap<u64, Held>;
static TAKEN: Mutex<Book> = Mutex::new(BTreeMap::new());

fn book() -> std::sync::MutexGuard<'static, Book> {
    TAKEN.lock().unwrap_or_else(|e| e.into_inner())
}

/// `resource`'s running named models and the donor key each is on, by name.
pub(super) fn given(resource: &str) -> Vec<(String, u64)> {
    let mut v: Vec<_> = book().iter().filter(|(_, h)| h.running && h.resource == resource).map(|(k, h)| (h.name.clone(), *k)).collect();
    v.sort();
    v
}

/// `resource` started with these picks (name -> key, from its bundle): they run from now on, and
/// any other donor it ran is given up (kept for it until the server restarts).
pub(super) fn commit(resource: &str, picks: &BTreeMap<String, u64>) {
    commit_into(&mut book(), resource, picks);
}
fn commit_into(book: &mut Book, resource: &str, picks: &BTreeMap<String, u64>) {
    give_up(book, resource);
    for (name, key) in picks {
        book.insert(*key, Held { resource: resource.to_owned(), name: name.clone(), running: true });
    }
}
fn give_up(book: &mut Book, resource: &str) {
    for h in book.values_mut().filter(|h| h.resource == resource) {
        h.running = false;
    }
}

/// `resource` stopped: its donors stay with it, not running, until the server restarts.
pub(super) fn release(resource: &str) {
    give_up(&mut book(), resource);
}

#[cfg(test)]
pub(super) fn test_table() -> Vec<Donor> {
    let sha = |c: char| std::iter::repeat_n(c, 64).collect::<String>();
    let donor = |key: &str, high: f32, c: char| Donor {
        key: key.into(),
        parts: vec![
            DonorPart { part: 0, lod: 0, low: [-high, -high, 0.], high: [high, high, 2. * high], points: (2400, sha(c)), triangles: (672, sha(c)) },
            DonorPart { part: 0, lod: 1, low: [-high, -high, 0.], high: [high, high, 2. * high], points: (800, sha(c)), triangles: (96, sha(c)) },
        ],
    };
    vec![donor("0x00000000000000a1", 0.5, 'a'), donor("0x00000000000000b2", 2.0, 'b'), donor("0x00000000000000c3", 8.0, 'c')]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_plain() {
        assert!(valid("my_bench_2"));
        for bad in ["", "0x29d36e3922988b3d", "Bench", "a-b", "a b", &"x".repeat(49)] {
            assert!(!valid(bad), "{bad}");
        }
    }

    #[test]
    fn the_built_in_table_reads() {
        assert!(table().len() >= 32, "a donor table of {}", table().len());
        assert!(table().iter().all(Donor::one_part), "only donors of one part at their finest detail");
        assert!(table().iter().all(|d| d.key() != 0x917f_06f7_a1a4_0d45), "the four-part donor that never grew");
        assert!(table().iter().all(|d| !left_out(d.key())), "no donor the game never offered");
        assert_eq!(LEFT_OUT.lines().filter(|l| l.starts_with("0x")).count(), 23);
        assert!(left_out(0x98af_6f1f_b7f1_69df), "the one-part donor a TIE fighter never grew on");
        assert!(table().len() >= 39, "the donors that grew in the live pass: {}", table().len());
        assert!(table().iter().all(|d| d.key() != 0 && d.main_box().is_some()));
        let mut keys: Vec<u64> = table().iter().map(Donor::key).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), table().len(), "no donor twice");
        // The template every named model is shaped like until its own shape goes in.
        assert!(table().iter().any(|d| d.key() == 0x441b_6c55_5b26_8ee6 && d.one_part()));
    }
}
