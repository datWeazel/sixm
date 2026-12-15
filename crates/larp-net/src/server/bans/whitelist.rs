use super::*;
use std::time::Instant;

const DENIED: &str = "This server is for invited players only.";

#[derive(Clone, Default)]
struct Policy {
    list: Bans,
    switch: PathBuf,
    original: Option<Vec<u8>>,
    on: bool,
    unknown: bool,
}

#[derive(Default)]
pub(in crate::server) struct Whitelist {
    policy: Policy,
    pending: Option<bool>,
    refused: Bans,
    noted: Option<Instant>,
}

pub(in crate::server) struct Change(Policy, String);

impl Change {
    pub(in crate::server) fn save(mut self) -> Result<Self, ()> {
        let p = &mut self.0;
        let bytes = p.on.to_string().into_bytes();
        if read(&p.switch)? != p.original { return Err(()) }
        if p.original.is_none() {
            replace(&p.switch, &mut p.original, b"false".to_vec())?;
        }
        if p.list.dirty {
            // Keep the committed snapshot independent if only the list
            // write succeeds. A stale retry must fail the disk comparison.
            let original = p.list.original.lock().map_err(|_| ())?.clone();
            p.list.original = Arc::new(Mutex::new(original));
            p.list.save()?;
            p.list.dirty = false;
        }
        if p.original.as_ref() != Some(&bytes) {
            replace(&p.switch, &mut p.original, bytes)?;
        }
        Ok(self)
    }
}

#[test]
fn guests_require_an_open_server() {
    let mut w = Whitelist::default();
    assert!(!w.requires_identity());
    w.pending = Some(true);
    assert!(w.requires_identity());
    w.policy.on = true;
    w.pending = Some(false);
    assert!(w.requires_identity());
}

impl Whitelist {
    pub(in crate::server) fn open(base: &Path) -> Self {
        let switch = base.with_file_name("whitelist-enabled.json");
        let mut list = Bans::open(base.with_file_name("whitelist.json"));
        let (original, on, unknown) = match read(&switch) {
            Ok(None) if !list.broken && list.original.lock().unwrap().is_none() => (None, false, false),
            Ok(Some(v)) if v == b"false" => (Some(v), false, false),
            Ok(Some(v)) if v == b"true" => (Some(v), true, false),
            _ => (None, true, true),
        };
        if on && list.original.lock().unwrap().is_none() { list.broken = true }
        Self { policy: Policy { list, switch, original, on, unknown }, ..Self::default() }
    }

    pub(in crate::server) fn warning(&self) -> Option<&'static str> {
        match &self.policy {
            p if p.unknown || p.on && p.list.broken =>
                Some("WARNING: Cannot read invitations or their setting. Only admins can join. Repair and restart."),
            p if p.list.broken => Some("WARNING: Invitations unreadable. Whitelist off. Repair and restart."),
            _ => None,
        }
    }

    pub(in crate::server) fn requires_identity(&self) -> bool {
        self.policy.on || self.pending == Some(true)
    }

    pub(in crate::server) fn admit(
        &mut self,
        bans: &Bans,
        key: &str,
        fluxer: Option<&str>,
        name: &str,
        admin: bool,
    ) -> Result<(), String> {
        bans.check_signed(key, fluxer)?;
        let p = &self.policy;
        if admin || !self.requires_identity() { return Ok(()) }
        if !p.unknown && !p.list.broken && p.list.records.rows.iter().any(|r| r.key == key) { return Ok(()) }
        if self.noted.is_none_or(|at| at.elapsed().as_secs() >= 3)
            && self.refused.add(key.into(), name, "", "refused").is_some() {
            self.noted = Some(Instant::now());
            if self.refused.records.rows.len() > 10 { self.refused.records.rows.remove(0); }
        }
        Err(DENIED.into())
    }

    pub(in crate::server) fn finish(&mut self, saved: Result<Change, ()>) -> String {
        self.pending = None;
        match saved {
            Ok(Change(policy, reply)) => {
                self.policy = policy;
                reply
            }
            Err(()) => "Could not save invitations. Previous rules still apply here. Check storage and restart.".into(),
        }
    }

    pub(in crate::server) fn command<'a>(&mut self, input: &str,
        online: impl Iterator<Item = (u32, &'a str, &'a str, bool)>) -> Result<Change, Vec<String>> {
        let args: Vec<_> = input.split_whitespace().collect();
        let mut lines = vec![if self.policy.on { "Whitelist on." } else { "Whitelist off." }.to_string()];
        if let Some(w) = self.warning() { lines.push(w.into()) }
        if args == ["refused"] {
            for r in self.refused.records.rows.iter().rev() {
                lines.push(format!("r{}: {} ({} {:02}:{:02}:{:02} UTC)", r.number, r.name,
                    date(r.unix), r.unix / 3600 % 24, r.unix / 60 % 60, r.unix % 60));
            }
            if self.refused.records.rows.is_empty() { lines.push("No recent refusals.".into()) }
            return Err(lines)
        }
        if self.warning().is_some() || self.pending.is_some() { return Err(lines) }
        if args.is_empty() || args.len() == 1 && args[0].parse::<u32>().is_ok() {
            let after = input.trim().parse::<u32>().unwrap_or_default();
            let mut page = self.policy.list.records.rows.iter().filter(|r| r.number > after);
            let mut last = after;
            for r in page.by_ref().take(5) {
                lines.push(format!("Invitation {}: {}", r.number, r.name));
                last = r.number;
            }
            if last == after { lines.push("No invitations to show.".into()) }
            if page.next().is_some() { lines.push(format!("More: whitelist {last}")) }
            return Err(lines)
        }
        let mut p = self.policy.clone();
        let mut online = online;
        let reply = match args.as_slice() {
            ["on"] if !p.on => {
                let mut added = 0;
                for (_, key, name, _) in online {
                    if p.list.check(key).is_ok() {
                        if p.list.add(key.into(), name, "", "invited").is_none() {
                            return Err(vec!["No more invitation numbers.".into()])
                        }
                        added += 1;
                    }
                }
                p.list.dirty = true;
                p.on = true;
                format!("Whitelist on. Added {added} current players.")
            }
            ["off"] if p.on => {
                p.on = false;
                "Whitelist off.".into()
            }
            ["on" | "off"] => return Err(lines),
            ["remove", number] => {
                let n = number.parse::<u32>().unwrap_or_default();
                let Some(row) = p.list.records.rows.iter().find(|r| r.number == n) else {
                    return Err(vec!["No such invitation.".into()])
                };
                let here = online.any(|(_, key, _, _)| row.key == key);
                p.list.remove(n);
                let note = if here { " They stay until they leave." } else { "" };
                format!("Removed invitation {n}.{note}")
            }
            ["add", target, label @ ..] => {
                let found = if target.len() == 64 && target.bytes().all(|c| c.is_ascii_hexdigit()) {
                    Some((target.to_ascii_lowercase(), "Unnamed"))
                } else if let Some(id) = target.strip_prefix('#').and_then(|s| s.parse::<u32>().ok()) {
                    online.find(|&(i, _, _, live)| live && i == id).map(|(_, k, n, _)| (k.to_owned(), n))
                } else {
                    let n = target.strip_prefix('r').and_then(|s| s.parse::<u32>().ok());
                    self.refused.records.rows.iter().find(|r| Some(r.number) == n).map(|r| (r.key.clone(), r.name.as_str()))
                };
                let Some((key, name)) = found else { return Err(vec!["Check the player, refusal number or key.".into()]) };
                let label = label.join(" ");
                let name = if label.is_empty() { name } else { &label };
                let Some(n) = p.list.add(key, name, "", "invited") else { return Err(vec!["Already invited or list full.".into()]) };
                format!("Added invitation {n}.")
            }
            _ => return Err(vec!["Use whitelist [on|off|add #id/key/rnumber [name]|remove number|refused].".into()]),
        };
        // Serialize changes on the resource thread. During activation do not
        // let new uninvited peers slip between the online snapshot and save.
        self.pending = Some(p.on);
        Ok(Change(p, reply))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(w: &mut Whitelist, cmd: &str, online: &str) -> String {
        let next = w.command(cmd, [(1, online, "online", true)].into_iter()).unwrap();
        w.finish(next.save())
    }

    #[test]
    fn invitation_lifecycle() {
        let dir = std::env::temp_dir().join(format!("invites-{}-{}", std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&dir).unwrap();
        let base = dir.join("bans.json");
        let (a, b) = ("a".repeat(64), "b".repeat(64));
        let mut bans = Bans::default();
        let mut w = Whitelist::open(&base);
        assert!(w.admit(&bans, &b, None, "", false).is_ok());
        let next = w.command("add #1", [(1, &a[..], "test", true)].into_iter()).unwrap();
        assert!(w.admit(&bans, &b, None, "", false).is_ok());
        w.finish(next.save());
        change(&mut w, "remove 1", &a);
        assert!(change(&mut w, "on", &a).contains("Added 1"));
        let mut w = Whitelist::open(&base);
        assert!(w.admit(&bans, &a, None, "", false).is_ok());
        assert!(w.admit(&bans, &b, None, "", true).is_ok());
        assert_eq!(w.admit(&bans, &b, None, "one\n", false), Err(DENIED.into()));
        let refused = w.command("refused", std::iter::empty()).err().unwrap().join("");
        assert!(refused.contains("r1: one (") && !refused.contains(&b));
        change(&mut w, "add r1", &a);
        assert!(w.admit(&bans, &b, None, "", false).is_ok());
        assert!(change(&mut w, "remove 2", &a).contains("stay until"));
        assert!(w.admit(&bans, &a, None, "", false).is_err());
        bans.add(b.clone(), "", "", "reason").unwrap();
        assert_eq!(
            w.admit(&bans, &b, None, "", true),
            Err("Banned: reason".into())
        );
        change(&mut w, "off", &a);
        let mut w = Whitelist::open(&base);
        assert!(w.admit(&bans, &a, None, "", false).is_ok());
        change(&mut w, "on", &a);
        let file = dir.join("whitelist.json");
        let switch = dir.join("whitelist-enabled.json");
        fs::write(&switch, b"bad").unwrap();
        let mut unknown = Whitelist::open(&base);
        assert!(unknown.warning().is_some());
        assert!(unknown.admit(&bans, &a, None, "", false).is_err());
        assert!(unknown.admit(&bans, &a, None, "", true).is_ok());
        assert!(change(&mut w, "off", &a).contains("Could not save"));
        assert!(w.admit(&bans, &"d".repeat(64), None, "", false).is_err());
        fs::write(&switch, b"true").unwrap();
        fs::write(&file, b"broken").unwrap();
        for _ in 0..2 {
            let mut w = Whitelist::open(&base);
            assert!(w.warning().is_some());
            assert!(w.admit(&bans, &a, None, "", false).is_err());
            assert!(w.admit(&bans, &a, None, "", true).is_ok());
            if file.exists() { fs::remove_file(&file).unwrap(); }
        }
        fs::remove_file(dir.join("whitelist-enabled.json")).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn bounded_and_throttled() {
        let mut w = Whitelist::default();
        w.policy.on = true;
        let bans = Bans::default();
        for i in 0..12 {
            let key = format!("{i:064x}");
            w.noted = None;
            assert!(w.admit(&bans, &key, None, "", false).is_err());
            assert!(w.admit(&bans, &"f".repeat(64), None, "", false).is_err());
            w.noted = None;
            assert!(w.admit(&bans, &key, None, "", false).is_err());
        }
        assert_eq!(w.refused.records.rows.len(), 10);
        assert_eq!(w.refused.records.rows[0].number, 3);
    }
}
