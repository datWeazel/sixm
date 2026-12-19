//! Shared player data: values server scripts keep on a player
//! (`player_data.set(id, key, value)`) that every player's game gets, for
//! its client scripts to read (`player_data.get(id, key)`). A key marked
//! private (`player_data.private(id, key)`) goes to that player's own game
//! only.
//!
//! Changes are gathered and sent once a turn of the scripts' thread
//! ([`PlayerData::flush`]), from the values and marks as they are then: a
//! script may write a key and mark it private in the same handler, in
//! either order, and nobody else gets it.
//!
//! Every path a value takes goes through here and is checked the same way:
//! - a change: to everyone, or for a private key to its owner alone (and a
//!   removal to the others, if they had it while it was public);
//! - a player joining, or coming back on a new connection: everyone's
//!   public values, and their own private ones;
//! - a player leaving: their data goes, and everyone is told to forget it.
//!
//! What goes out is addressed to a player's number and their key together,
//! and the server sends it only while the connection with that number is
//! that key's ([`larp_net::server::Handle::emit_to_key`]): a number given
//! to someone new never gets what was meant for the one before.
//!
//! Player [`SERVER`] (0, a number no player gets) is the server itself: its
//! values are the server's global data (FiveM's `GlobalState`). They are
//! always public, every game gets them, and they stay until removed.
//!
//! In the game, these come as event [`EVENT`]: `("set", id, key, value)`
//! (a nil value: removed) and `("gone", id)`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use sixm_script::Json;

/// The event the games get player data in; scripts may not send it.
pub const EVENT: &str = "sixm:pdata";
/// The server's own data, global to every game: no player has this number.
pub const SERVER: u32 = 0;
/// Longest key, in bytes.
pub const LONGEST_KEY: usize = 64;
/// Most keys with a value, and most keys marked private, on one player.
pub const MOST_KEYS: usize = 64;
/// Largest value, as JSON.
pub const LARGEST_VALUE: usize = 8 * 1024;

/// One player's data.
struct Bag {
    /// Their key (a public key or a guest's), for addressing what is sent.
    who: String,
    values: BTreeMap<String, Json>,
    private: BTreeSet<String>,
    /// Keys whose value went to the other players while public: they are
    /// told to remove it if it turns private.
    others_have: BTreeSet<String>,
}

/// What to send: player `id` (only while `who` holds that number) gets
/// event [`EVENT`] with `args`.
#[derive(Debug, Clone, PartialEq)]
pub struct Out {
    pub id: u32,
    pub who: String,
    pub args: Vec<Json>,
}

/// Every player's data, on the scripts' thread.
#[derive(Default)]
pub struct PlayerData {
    bags: HashMap<u32, Bag>,
    /// Keys changed (in value or in who may see them) since the last flush.
    dirty: BTreeSet<(u32, String)>,
}

/// Why a key is refused, if it is.
pub fn bad_key(key: &str) -> Option<String> {
    (key.is_empty() || key.len() > LONGEST_KEY || key.chars().any(char::is_control))
        .then(|| format!("a key is 1 to {LONGEST_KEY} bytes, with no control characters"))
}

fn set_args(id: u32, key: &str, value: Json) -> Vec<Json> {
    vec![Json::from("set"), Json::from(id), Json::from(key), value]
}

impl PlayerData {
    /// Player `id` (key `who`) is in: a new connection, or the same player
    /// back on a new one. Their game knows nothing yet, so it gets what it
    /// may see: everyone's public values and its own private ones.
    pub fn joined(&mut self, id: u32, who: &str) -> Vec<Out> {
        if self.bags.get(&id).is_some_and(|b| b.who != who) {
            // A number someone else had: nothing of theirs stays.
            self.forget(id);
        }
        self.bags.entry(id).or_insert_with(|| Bag {
            who: who.to_owned(),
            values: BTreeMap::new(),
            private: BTreeSet::new(),
            others_have: BTreeSet::new(),
        });
        let mut out = Vec::new();
        for (&owner, bag) in &self.bags {
            for (key, value) in &bag.values {
                if owner == id || !bag.private.contains(key) {
                    out.push(Out { id, who: who.to_owned(), args: set_args(owner, key, value.clone()) });
                }
            }
        }
        out
    }

    /// Player `id` (key `who`) left: their data goes, and the others are
    /// told. A leave for a connection the number no longer belongs to
    /// changes nothing.
    pub fn left(&mut self, id: u32, who: &str) -> Vec<Out> {
        if !self.bags.get(&id).is_some_and(|b| b.who == who) {
            return Vec::new();
        }
        self.forget(id);
        let args = vec![Json::from("gone"), Json::from(id)];
        self.bags.iter().filter(|(to, _)| **to != SERVER).map(|(&to, b)| Out { id: to, who: b.who.clone(), args: args.clone() }).collect()
    }

    fn forget(&mut self, id: u32) {
        self.bags.remove(&id);
        self.dirty.retain(|(owner, _)| *owner != id);
    }

    /// Sets (or, with null, removes) `key` on player `id`. Sent at the next
    /// flush. The error says what was wrong.
    pub fn set(&mut self, id: u32, key: &str, value: Json) -> Result<(), String> {
        if let Some(why) = bad_key(key) {
            return Err(why);
        }
        let bag = self.bag(id).ok_or("no such player")?;
        if value.is_null() {
            if bag.values.remove(key).is_some() {
                self.dirty.insert((id, key.to_owned()));
            }
            return Ok(());
        }
        let size = serde_json::to_vec(&value).map_or(usize::MAX, |v| v.len());
        if size > LARGEST_VALUE {
            return Err(format!("a value is at most {LARGEST_VALUE} bytes as JSON"));
        }
        if !bag.values.contains_key(key) && bag.values.len() >= MOST_KEYS {
            return Err(format!("a player holds at most {MOST_KEYS} keys"));
        }
        if bag.values.get(key) != Some(&value) {
            bag.values.insert(key.to_owned(), value);
            self.dirty.insert((id, key.to_owned()));
        }
        Ok(())
    }

    /// Player `id`'s data, made for [`SERVER`] when first needed.
    fn bag(&mut self, id: u32) -> Option<&mut Bag> {
        if id == SERVER {
            return Some(self.bags.entry(SERVER).or_insert_with(|| Bag {
                who: String::new(),
                values: BTreeMap::new(),
                private: BTreeSet::new(),
                others_have: BTreeSet::new(),
            }));
        }
        self.bags.get_mut(&id)
    }

    /// `key`'s value on player `id`, if it has one.
    pub fn get(&self, id: u32, key: &str) -> Option<&Json> {
        self.bags.get(&id)?.values.get(key)
    }

    /// Marks `key` on player `id` private (only their own game gets it) or
    /// public again. It holds for the key, whatever writes it later, until
    /// unmarked or the player leaves; a key may be marked before it has a
    /// value. Sent at the next flush.
    pub fn set_private(&mut self, id: u32, key: &str, private: bool) -> Result<(), String> {
        if let Some(why) = bad_key(key) {
            return Err(why);
        }
        if id == SERVER {
            return Err("the server's own data is for everyone".into());
        }
        let bag = self.bags.get_mut(&id).ok_or("no such player")?;
        let changed = if private {
            if !bag.private.contains(key) && bag.private.len() >= MOST_KEYS {
                return Err(format!("a player has at most {MOST_KEYS} private keys"));
            }
            bag.private.insert(key.to_owned())
        } else {
            bag.private.remove(key)
        };
        if changed {
            self.dirty.insert((id, key.to_owned()));
        }
        Ok(())
    }

    /// Whether `key` on player `id` is private.
    pub fn is_private(&self, id: u32, key: &str) -> bool {
        self.bags.get(&id).is_some_and(|b| b.private.contains(key))
    }

    /// What the changes since the last flush send, as values and marks
    /// are now.
    pub fn flush(&mut self) -> Vec<Out> {
        let mut out = Vec::new();
        for (owner, key) in std::mem::take(&mut self.dirty) {
            let Some(bag) = self.bags.get_mut(&owner) else { continue };
            let value = bag.values.get(&key).cloned().unwrap_or(Json::Null);
            let private = bag.private.contains(&key);
            let tell_others = if private {
                // Others only hear that it is gone, and only if they had it.
                bag.others_have.remove(&key).then_some(Json::Null)
            } else {
                if value.is_null() { bag.others_have.remove(&key) } else { bag.others_have.insert(key.clone()) };
                Some(value.clone())
            };
            let who = bag.who.clone();
            if owner != SERVER {
                out.push(Out { id: owner, who, args: set_args(owner, &key, value) });
            }
            if let Some(v) = tell_others {
                for (&to, b) in &self.bags {
                    if to != owner {
                        out.push(Out { id: to, who: b.who.clone(), args: set_args(owner, &key, v.clone()) });
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The values `id` got in `out`, as (owner, key, value).
    fn got(out: &[Out], id: u32) -> Vec<(u64, String, Json)> {
        out.iter()
            .filter(|o| o.id == id && o.args[0] == "set")
            .map(|o| (o.args[1].as_u64().unwrap(), o.args[2].as_str().unwrap().to_owned(), o.args[3].clone()))
            .collect()
    }

    /// Whether anything in `out` that is not for `owner` carries `value`.
    fn leaked(out: &[Out], owner: u32, value: &Json) -> bool {
        out.iter().any(|o| o.id != owner && o.args.contains(value))
    }

    fn two() -> PlayerData {
        let mut d = PlayerData::default();
        d.joined(1, "alice");
        d.joined(2, "bob");
        d
    }

    /// The server's own data (player 0) reaches every game, those in now and
    /// those who join later; it is never private, and stays when players go.
    #[test]
    fn the_servers_own_data_is_global() {
        let mut d = two();
        d.set(SERVER, "weather", json!("rain")).unwrap();
        let out = d.flush();
        for id in [1, 2] {
            assert_eq!(got(&out, id), [(0, "weather".into(), json!("rain"))]);
        }
        assert!(out.iter().all(|o| o.id != SERVER), "nobody is player 0");
        assert!(d.set_private(SERVER, "weather", true).is_err());
        let late = d.joined(3, "carol");
        assert_eq!(got(&late, 3), [(0, "weather".into(), json!("rain"))]);
        let gone = d.left(1, "alice");
        assert!(gone.iter().all(|o| o.id != SERVER));
        assert_eq!(d.get(SERVER, "weather"), Some(&json!("rain")));
        d.set(SERVER, "weather", Json::Null).unwrap();
        let out = d.flush();
        assert_eq!(got(&out, 2), [(0, "weather".into(), Json::Null)]);
        assert_eq!(d.get(SERVER, "weather"), None);
    }

    #[test]
    fn a_public_value_reaches_everyone_and_a_private_one_its_owner_only() {
        let mut d = two();
        d.set(1, "job", json!("taxi")).unwrap();
        d.set(1, "salary", json!(4200)).unwrap();
        d.set_private(1, "salary", true).unwrap();
        let out = d.flush();
        assert!(got(&out, 1).contains(&(1, "salary".into(), json!(4200))));
        assert!(got(&out, 1).contains(&(1, "job".into(), json!("taxi"))));
        assert_eq!(got(&out, 2), [(1, "job".into(), json!("taxi"))]);
        assert!(!leaked(&out, 1, &json!(4200)));
        assert!(d.flush().is_empty(), "nothing twice");
        // Later writes stay private, whoever writes.
        d.set(1, "salary", json!(5000)).unwrap();
        let out = d.flush();
        assert_eq!(got(&out, 1), [(1, "salary".into(), json!(5000))]);
        assert!(got(&out, 2).is_empty());
        assert_eq!(d.get(1, "salary"), Some(&json!(5000)), "the server reads it as before");
    }

    #[test]
    fn marking_after_the_write_in_the_same_turn_still_keeps_it_private() {
        let mut d = two();
        d.set(1, "phone", json!("555-0100")).unwrap();
        d.set_private(1, "phone", true).unwrap();
        let out = d.flush();
        assert!(!leaked(&out, 1, &json!("555-0100")));
        assert!(got(&out, 2).is_empty(), "the others never had it, so they get no removal either");
    }

    #[test]
    fn a_joiner_and_a_player_back_on_a_new_connection_get_only_what_they_may_see() {
        let mut d = two();
        d.set(1, "salary", json!(4200)).unwrap();
        d.set_private(1, "salary", true).unwrap();
        d.set(1, "job", json!("taxi")).unwrap();
        d.set(2, "rank", json!(3)).unwrap();
        d.set_private(2, "pin", true).unwrap();
        d.set(2, "pin", json!(1234)).unwrap();
        d.flush();
        let late = d.joined(3, "carol");
        assert!(late.iter().all(|o| o.id == 3 && o.who == "carol"));
        let mut seen = got(&late, 3);
        seen.sort_by(|a, b| a.1.cmp(&b.1));
        assert_eq!(seen, [(1, "job".into(), json!("taxi")), (2, "rank".into(), json!(3))]);
        // Alice's game reconnects (the same key takes the number over): it
        // gets her private values again, and bob's public one only.
        let back = d.joined(1, "alice");
        let back = got(&back, 1);
        assert!(back.contains(&(1, "salary".into(), json!(4200))));
        assert!(!back.iter().any(|(_, _, v)| *v == json!(1234)));
        assert_eq!(d.get(1, "salary"), Some(&json!(4200)), "the same player keeps their data");
    }

    #[test]
    fn public_to_private_takes_it_back_and_private_to_public_sends_it() {
        let mut d = two();
        d.joined(3, "carol");
        d.set(1, "cash", json!(10)).unwrap();
        d.flush();
        d.set_private(1, "cash", true).unwrap();
        let out = d.flush();
        assert_eq!(got(&out, 1), [(1, "cash".into(), json!(10))]);
        assert_eq!(got(&out, 2), [(1, "cash".into(), Json::Null)]);
        assert_eq!(got(&out, 3), [(1, "cash".into(), Json::Null)]);
        d.set(1, "cash", json!(20)).unwrap();
        assert!(!leaked(&d.flush(), 1, &json!(20)));
        // Public again: the value as it is now goes to everyone.
        d.set_private(1, "cash", false).unwrap();
        let out = d.flush();
        for id in 1..=3 {
            assert_eq!(got(&out, id), [(1, "cash".into(), json!(20))]);
        }
        assert!(!d.is_private(1, "cash"));
        // Private, public and private again in one turn: nobody else gets the value.
        d.set_private(1, "cash", true).unwrap();
        d.set(1, "cash", json!(30)).unwrap();
        d.set_private(1, "cash", false).unwrap();
        d.set_private(1, "cash", true).unwrap();
        let out = d.flush();
        assert!(!leaked(&out, 1, &json!(30)));
        assert_eq!(got(&out, 2), [(1, "cash".into(), Json::Null)], "they had 20: it is taken back");
    }

    #[test]
    fn a_leaver_takes_their_data_and_a_new_player_on_the_number_inherits_nothing() {
        let mut d = two();
        d.set(1, "salary", json!(4200)).unwrap();
        d.set_private(1, "salary", true).unwrap();
        d.set(1, "job", json!("taxi")).unwrap();
        d.flush();
        d.set(1, "salary", json!(9999)).unwrap();
        let gone = d.left(1, "alice");
        assert_eq!(gone, [Out { id: 2, who: "bob".into(), args: vec![json!("gone"), json!(1)] }]);
        assert!(d.flush().is_empty(), "what was waiting for the leaver is dropped");
        assert_eq!(d.set(1, "salary", json!(1)), Err("no such player".into()), "a late write goes nowhere");
        assert!(d.set_private(1, "salary", false).is_err());
        let fresh = d.joined(1, "dave");
        assert!(got(&fresh, 1).is_empty());
        assert!(!d.is_private(1, "salary"));
        assert_eq!(d.get(1, "job"), None);
    }

    #[test]
    fn a_number_taken_over_before_the_old_leave_is_heard_keeps_the_new_player() {
        let mut d = two();
        d.set(1, "salary", json!(4200)).unwrap();
        d.set_private(1, "salary", true).unwrap();
        d.flush();
        // Another player gets number 1 before alice's leave reaches the scripts.
        let fresh = d.joined(1, "erin");
        assert!(!leaked(&fresh, 99, &json!(4200)) && got(&fresh, 1).is_empty(), "erin gets nothing of alice's");
        d.set(1, "job", json!("cook")).unwrap();
        assert!(d.left(1, "alice").is_empty(), "alice's late leave is not erin's");
        assert_eq!(d.get(1, "job"), Some(&json!("cook")));
        // Everything is addressed to the key it is for.
        assert!(d.flush().iter().all(|o| (o.id, o.who.as_str()) == (1, "erin") || (o.id, o.who.as_str()) == (2, "bob")));
    }

    #[test]
    fn keys_values_and_counts_are_bounded() {
        let mut d = two();
        assert!(d.set(1, "", json!(1)).is_err());
        assert!(d.set(1, &"k".repeat(LONGEST_KEY + 1), json!(1)).is_err());
        assert!(d.set(1, "a\nb", json!(1)).is_err());
        assert!(d.set(1, "big", json!("x".repeat(LARGEST_VALUE))).is_err());
        assert!(d.set(9, "k", json!(1)).is_err(), "no such player");
        for i in 0..MOST_KEYS {
            d.set(1, &format!("k{i}"), json!(i)).unwrap();
            d.set_private(1, &format!("p{i}"), true).unwrap();
        }
        assert!(d.set(1, "one-more", json!(1)).is_err());
        assert!(d.set_private(1, "one-more", true).is_err());
        d.set(1, "k0", json!("changed")).unwrap();
        d.set(1, "k0", Json::Null).unwrap();
        d.set(1, "one-more", json!(1)).unwrap();
    }
}
