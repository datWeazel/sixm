//! Manual jobs use the file FIFO; daily snapshots have a dedicated reader.
use super::*;
use maintenance::{Lease, Temporary, checkpoint, publish};
use rusqlite::{
    OpenFlags as Flags,
    backup::{Backup, StepResult},
};
use std::{
    fs,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone)]
pub(super) struct Job {
    stop: Arc<AtomicBool>,
    _exclusive: Option<Arc<Lease>>,
    verb: String,
    file: Option<String>,
    arg: String,
    _permit: Option<Arc<WriteCount>>,
}
pub(super) fn shard(file: &str) -> usize {
    file.bytes()
        .fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(b as usize))
        % 4
}
fn valid(file: &str) -> bool {
    file.strip_suffix(".db")
        .is_some_and(|n| name_ok(n.strip_prefix("group.").unwrap_or(n)))
}
impl Engine {
    pub fn owner_console(&self) -> impl Fn(&str) -> String + use<> {
        let tx = self.tx.clone();
        let gates = self.gates.clone();
        let config = self.settings.clone();
        let closing = self.closing.clone();
        let outstanding = Arc::new(AtomicUsize::new(0));
        move |line| {
            if !config.enabled || closing.load(Ordering::Acquire) {
                return "database unavailable".into();
            }
            if config.url.is_some() {
                return "not with PostgreSQL: use its own tools (psql, pg_dump, pg_restore)".into();
            }
            let w: Vec<_> = line.split_whitespace().collect();
            let (file,arg)=match w.as_slice(){
                ["db","list"|"backup"] => (None,""),
                ["db","backup"|"export",n] => (Some(*n),""),
                ["db","import",n,a] if name_ok(n)&&a.strip_suffix(".sql").is_some_and(name_ok)=>(Some(*n),*a),
                ["db","restore",n,a] if a.strip_suffix(".db").is_some_and(name_ok)=>(Some(*n),*a),
                _=>return "db list | backup [name] | export <name> | restore <name> <snapshot.db> | import <resource> <dump.sql>".into()
            };
            let file = match file {
                Some(n) if n.starts_with("group.") && valid(&format!("{n}.db")) => Some(format!("{n}.db")),
                Some(n) => match config.file(n) {
                    Ok(f) => Some(f),
                    Err(e) => return e,
                },
                None => None,
            };
            let exclusive = match (w[1], file.as_deref()) {
                ("restore" | "import", Some(f)) => match Lease::take(&gates, f, "") {
                    Ok(lease) => Some(Arc::new(lease)),
                    Err(e) => return e,
                },
                _ => None,
            };
            if !reserve(&outstanding, 4) {
                return "database maintenance busy".into();
            }
            let job = Job {
                stop: closing.clone(),
                _exclusive: exclusive,
                verb: w[1].into(),
                file,
                arg: arg.into(),
                _permit: Some(Arc::new(WriteCount(outstanding.clone()))),
            };
            for (i, lane) in tx.iter().enumerate() {
                if job.file.as_ref().is_none_or(|name| shard(name) == i)
                    && lane.send(Work::Owner(job.clone())).is_err()
                {
                    return "maintenance worker unavailable".into();
                }
            }
            "database job queued; see server log".into()
        }
    }
}
fn io<T>(res: std::io::Result<T>) -> DatabaseResult<T> {
    res.map_err(|e| format!("database storage: {}", e.kind()))
}
fn entries(dir: &Path) -> DatabaseResult<Vec<String>> {
    no_link(dir)?;
    io(fs::read_dir(dir))?
        .map(|r| Ok(io(r)?.file_name().to_str().unwrap_or("").to_owned()))
        .collect()
}
fn check(db: &mut Connection, stop: &Arc<AtomicBool>) -> DatabaseResult<()> {
    checkpoint(stop)?;
    let signal = stop.clone();
    db.progress_handler(256, Some(move || signal.load(Ordering::Acquire)))
        .map_err(err)?;
    if db
        .query_row("PRAGMA integrity_check(1)", [], |r| r.get::<_, String>(0))
        .map_err(err)?
        != "ok"
    {
        return Err("integrity check failed".into());
    }
    checkpoint(stop)?;
    if db
        .query_row("PRAGMA foreign_key_check", [], |_| Ok(()))
        .optional()
        .map_err(err)?
        .is_some()
    {
        return Err("integrity check failed".into());
    }
    Ok(())
}
use rusqlite::OptionalExtension;
#[cfg(test)]
thread_local! {
    pub(super) static PAUSE: RefCell<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>> = const { RefCell::new(None) };
}
fn transfer(from: &Connection, to: &mut Connection, stop: &AtomicBool) -> DatabaseResult<()> {
    let b = Backup::new(from, to).map_err(|e| format!("backup refused: {}", err(e)))?;
    #[cfg(test)]
    PAUSE.with(|p| {
        if let Some((ack, wait)) = p.borrow_mut().take() {
            let _ = ack.send(());
            let _ = wait.recv_timeout(Duration::from_secs(5));
        }
    });
    loop {
        checkpoint(stop)?;
        match b.step(64).map_err(err)? {
            StepResult::Done => return Ok(()),
            StepResult::More => continue,
            _ => return Err("backup busy".into()),
        }
    }
}
fn standalone(p: &Path) -> DatabaseResult<()> {
    no_link(p)?;
    for ext in ["db-wal", "db-shm", "db-journal"] {
        let sibling = p.with_extension(ext);
        no_link(&sibling)?;
        if io(sibling.try_exists())? {
            return Err("snapshot has sidecar".into());
        }
    }
    Ok(())
}
fn read_snapshot(path: &Path, limit: u64, stop: &Arc<AtomicBool>) -> DatabaseResult<Connection> {
    standalone(path)?;
    let m = io(path.metadata())?;
    if !m.is_file() || m.len() < 512 || m.len() > limit {
        return Err("snapshot size".into());
    }
    let mut src = Connection::open_with_flags(path, Flags::SQLITE_OPEN_READ_ONLY | Flags::SQLITE_OPEN_NOFOLLOW)
        .map_err(err)?;
    harden(&src)?;
    src.execute_batch("PRAGMA trusted_schema=OFF; BEGIN").map_err(err)?;
    check(&mut src, stop)?;
    Ok(src)
}
fn save(db: &Connection, dir: &Path, name: &str, limit: u64, stop: &Arc<AtomicBool>) -> DatabaseResult<()> {
    let final_path = dir.join(name);
    let tmp = dir.join(format!(
        "partial-{}-{name}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "clock error")?
            .as_nanos()
    ));
    standalone(&tmp)?;
    standalone(&final_path)?;
    io(fs::File::create_new(&tmp))?;
    let mut cleanup = Temporary(Some(tmp.clone()));
    let mut dst = Connection::open_with_flags(&tmp, Flags::SQLITE_OPEN_READ_WRITE | Flags::SQLITE_OPEN_NOFOLLOW)
        .map_err(err)?;
    dst.execute_batch("PRAGMA synchronous=FULL").map_err(err)?;
    transfer(db, &mut dst, stop).map_err(|e| format!("backup copy failed: {e}"))?;
    dst.execute_batch("PRAGMA journal_mode=DELETE").map_err(err)?;
    dst.close().map_err(|(_, e)| err(e))?;
    drop(read_snapshot(&tmp, limit, stop).map_err(|e| format!("new snapshot check: {e}"))?);
    checkpoint(stop)?;
    if io(publish(&tmp, &final_path))? {
        cleanup.0 = None;
    }
    drop(cleanup);
    #[cfg(unix)]
    io(io(fs::File::open(dir))?.sync_all())?;
    println!(
        "db snapshot {}/{}",
        dir.file_name().unwrap_or_default().to_string_lossy(),
        name
    );
    Ok(())
}
fn last(root: &Path, file: &str) -> DatabaseResult<Option<SystemTime>> {
    let parent = root.join("backups");
    let dir = parent.join(file);
    no_link(&parent)?;
    no_link(&dir)?;
    if !io(dir.try_exists())? {
        return Ok(None);
    }
    let mut newest = None;
    for name in entries(&dir)? {
        if let Some((kind, num)) = name.strip_suffix(".db").and_then(|s| s.split_once('-'))
            && matches!(kind, "day" | "manual" | "before")
            && num.parse::<u128>().is_ok()
        {
            let p = dir.join(name);
            no_link(&p)?;
            let m = io(p.metadata())?;
            if m.is_file() {
                newest = newest.max(Some(io(m.modified())?));
            }
        }
    }
    Ok(newest)
}
pub(super) fn schedule(
    root: &Path,
    stop: &AtomicBool,
) -> DatabaseResult<Vec<String>> {
    no_link(root)?;
    let dir = root.join("db");
    no_link(&dir)?;
    if !io(dir.try_exists())? {
        return Ok(vec![]);
    }
    let now = SystemTime::now();
    let day = now.duration_since(UNIX_EPOCH).map_err(|_| "clock")?.as_secs() / 86400;
    let mut files = vec![];
    for file in entries(&dir)? {
        checkpoint(stop)?;
        if !valid(&file) {
            continue;
        }
        // This worker is independent of lane occupancy; only check the current day.
        let parent = root.join("backups");
        let dir = parent.join(&file);
        no_link(&parent)?;
        if let Err(e) = no_link(&dir) {
            eprintln!("db {file}: {e}");
            continue;
        }
        match dir.join(format!("day-{day}.db")).try_exists() {
            Ok(false) => files.push(file),
            Ok(true) => (),
            Err(_) => eprintln!("db {file}: backup metadata unavailable"),
        }
    }
    Ok(files)
}
#[derive(Default)]
pub(super) struct Imports(BTreeMap<String, std::thread::JoinHandle<DatabaseResult<()>>>);
impl Imports {
    pub(super) fn poll(&mut self, file: Option<&str>, bad: &mut std::collections::HashSet<String>, drain: bool) {
        let ready: Vec<_> = self
            .0
            .iter()
            .filter(|(f, h)| drain || h.is_finished() || file == Some(f.as_str()))
            .map(|(f, _)| f.clone())
            .collect();
        for f in ready {
            let Some(h) = self.0.remove(&f) else { continue };
            if let Err(e) = h
                .join()
                .unwrap_or_else(|_| Err("database commit uncertain: import worker stopped".into()))
            {
                if e.starts_with("database commit") || e.starts_with("database corrupt") {
                    bad.insert(f.clone());
                }
                if e.starts_with("database commit") {
                    eprintln!("db {f}: reconcile before reopening");
                }
            }
        }
    }
}
impl Job {
    pub(super) fn daily(stop: Arc<AtomicBool>, file: String) -> Self {
        Self {
            stop,
            _exclusive: None,
            verb: "daily".into(),
            file: Some(file),
            arg: String::new(),
            _permit: None,
        }
    }
    pub(super) fn run(
        &self,
        i: usize,
        root: &Path,
        cfg: &Settings,
        pool: &mut store::Pool,
        bad: &mut std::collections::HashSet<String>,
        imports: &mut Imports,
        gates: &maintenance::Gates,
    ) {
        let list = || -> DatabaseResult<Vec<String>> {
            no_link(root)?;
            if let Some(f) = &self.file {
                return Ok(vec![f.clone()]);
            }
            let dir = root.join("db");
            if !io(dir.try_exists())? {
                return Ok(vec![]);
            }
            Ok(entries(&dir)?
                .into_iter()
                .filter(|f| valid(f) && shard(f) == i)
                .collect())
        };
        let names = match list() {
            Ok(v) => v,
            Err(e) => {
                eprintln!("db list: {e}");
                return;
            }
        };
        for f in names {
            if self.stop.load(Ordering::Acquire) {
                break;
            }
            // An exclusive successor cannot exist until the prior lease has retired.
            imports.poll(self._exclusive.as_ref().map(|_| f.as_str()), bad, false);
            if imports.0.contains_key(&f) {
                eprintln!("db {f}: import still running; retry later");
                continue;
            }
            if bad.contains(&f) {
                eprintln!("db {f} quarantined");
                continue;
            }
            pool.remove(&f);
            if self.verb == "import" {
                // This lane has drained older writes. Retain the lease and permit in the new thread.
                let (job, base, settings, key) = (self.clone(), root.to_owned(), cfg.clone(), f.clone());
                let gates = gates.clone();
                match std::thread::Builder::new().spawn(move || {
                    let (completed, rx) = mpsc::channel::<()>();
                    let label = key.clone();
                    let started = Instant::now();
                    let _progress = std::thread::Builder::new().spawn(move || {
                        while matches!(
                            rx.recv_timeout(Duration::from_secs(3)),
                            Err(mpsc::RecvTimeoutError::Timeout)
                        ) {
                            eprintln!("db {label} import still running: {}s", started.elapsed().as_secs());
                        }
                    });
                    // The job, and with it the lease, outlives what is done about a failure.
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        job.one(&base, &settings, &key)
                    }))
                    .unwrap_or_else(|_| Err("database commit uncertain: import worker stopped".into()));
                    drop(completed);
                    if let Err(e) = &result {
                        if e.starts_with("database commit") || e.starts_with("database corrupt") {
                            maintenance::quarantine(&gates, &key);
                        }
                        eprintln!("db import {key}: {e}");
                    }
                    result
                }) {
                    Ok(h) => {
                        imports.0.insert(f, h);
                    }
                    Err(_) => eprintln!("db {f}: cannot start import"),
                }
                return;
            }
            if let Err(e) = self.one(root, cfg, &f) {
                if e.starts_with("database commit") || e.starts_with("database corrupt") {
                    maintenance::quarantine(gates, &f);
                    bad.insert(f.clone());
                }
                eprintln!("db {} {f}: {e}", self.verb);
            }
        }
        if self.verb != "daily" {
            println!("db {} worker {i} finished", self.verb)
        }
    }
    pub(super) fn one(&self, root: &Path, cfg: &Settings, file: &str) -> DatabaseResult<()> {
        let stop = &self.stop;
        checkpoint(stop)?;
        if let Some(lease) = &self._exclusive {
            lease.wait_reader(stop)?;
        }
        no_link(root)?;
        let t = Ticket {
            _admission: None,
            _write: None,
            owner: "console".into(),
            transaction: true,
            at: Instant::now(),
            file: file.into(),
            queries: vec![],
            reply: mpsc::channel().0,
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "clock error")?;
        let path = root.join("db").join(file);
        no_link(&root.join("db"))?;
        no_link(&path)?;
        let exists = io(path.try_exists())?;
        if exists && !io(path.metadata())?.is_file() {
            return Err("not a regular file".into());
        }
        let mut source = if self.verb == "import" {
            let folder = root.join("import");
            no_link(&folder)?;
            let src = folder.join(&self.arg);
            no_link(&src)?;
            Some(dump::Source::parse(&src, stop)?)
        } else if !exists {
            return Err("database missing".into());
        } else {
            None
        };
        let mut db = if self.verb == "daily" {
            for ext in ["db-journal", "db-wal", "db-shm"] {
                no_link(&path.with_extension(ext))?;
            }
            let src = Connection::open_with_flags(&path, Flags::SQLITE_OPEN_READ_ONLY | Flags::SQLITE_OPEN_NOFOLLOW)
                .map_err(err)?;
            harden(&src)?;
            src.busy_timeout(Duration::ZERO).map_err(err)?;
            src.execute_batch("PRAGMA trusted_schema=OFF; BEGIN").map_err(err)?;
            // Pin a WAL snapshot before the first backup step, even on an empty schema.
            src.query_row("SELECT 1 FROM sqlite_schema LIMIT 1", [], |_| Ok(())).optional().map_err(err)?;
            let mode: String = src.query_row("PRAGMA journal_mode", [], |r| r.get(0)).map_err(err)?;
            if !mode.eq_ignore_ascii_case("wal") { return Err("database WAL unavailable".into()); }
            src
        } else {
            open(root, cfg, &t)?
        };
        if self.verb == "list" {
            let size: i64 = db
                .query_row(
                    "SELECT page_count * page_size FROM pragma_page_count(),pragma_page_size()",
                    [],
                    |r| r.get(0),
                )
                .map_err(err)?;
            let mut stmt = db
                .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
                .map_err(err)?;
            let last = last(root, file)?.map_or("never".into(), |time| {
                format!("{} seconds ago", time.elapsed().unwrap_or_default().as_secs())
            });
            println!("db {file} {size} bytes; last backup: {last}");
            for name in stmt.query_map([], |r| r.get::<_, String>(0)).map_err(err)? {
                println!("  {:?}", name.map_err(err)?)
            }
            return Ok(());
        }
        let base = root.join(if self.verb == "export" { "export" } else { "backups" });
        let dir = base.join(file);
        no_link(&base)?;
        no_link(&dir)?;
        io(fs::create_dir_all(&dir))?;
        let backup = |source: &Connection, name: &str| save(source, &dir, name, cfg.file_bytes, stop);
        let id = now.as_nanos();
        match self.verb.as_str() {
            "daily" => {
                let day = now.as_secs() / 86400;
                let name = format!("day-{day}.db");
                if io(dir.join(&name).try_exists())? {
                    return Ok(());
                }
                backup(&db, &name)?;
                db.execute_batch("ROLLBACK").map_err(err)?;
                let mut days: Vec<_> = entries(&dir)?
                    .into_iter()
                    .filter_map(|s| {
                        let n = s.strip_prefix("day-")?.strip_suffix(".db")?.parse::<u64>().ok()?;
                        (s == format!("day-{n}.db") && n <= day).then_some(n)
                    })
                    .collect();
                days.sort_unstable();
                // Start with the newest. Once all remaining copies fit, there's
                // nothing to delete and no need to read them.
                let mut keep = 7;
                while days.len() > keep {
                    checkpoint(stop)?;
                    let old = days.pop().unwrap();
                    let stale = dir.join(format!("day-{old}.db"));
                    // Today's copy was checked in save. Older ones must still
                    // pass the restore checks before we count or delete them.
                    if old != day && read_snapshot(&stale, cfg.file_bytes, stop).is_err() {
                        checkpoint(stop)?;
                        eprintln!(
                            "db {file}: keeping unverified daily snapshot {old} for inspection"
                        );
                        continue;
                    }
                    if keep > 0 {
                        keep -= 1;
                        continue;
                    }
                    standalone(&stale)?;
                    checkpoint(stop)?;
                    io(fs::remove_file(stale))?;
                }
            }
            "restore" => {
                if !["day-", "before-", "manual-"].iter().any(|p| {
                    self.arg
                        .strip_prefix(*p)
                        .and_then(|s| s.strip_suffix(".db"))
                        .and_then(|s| s.parse::<u128>().ok())
                        .is_some_and(|n| {
                            self.arg == format!("{p}{n}.db") && (*p != "day-" || n <= u64::MAX as u128)
                        })
                }) {
                    return Err("not a published backup".into());
                }
                let src = read_snapshot(&dir.join(&self.arg), cfg.file_bytes, stop)
                    .map_err(|e| format!("invalid snapshot: {e}"))?;
                backup(&db, &format!("before-{id}.db"))?;
                transfer(&src, &mut db, stop).map_err(|e| {
                    if e == "maintenance cancelled" || e == "backup busy" || e.starts_with("backup refused:") {
                        e
                    } else {
                        "database commit: restore not confirmed; preimage retained".into()
                    }
                })?;
                check(&mut db, stop).map_err(|_| "database commit: restored file check failed; preimage retained")?;
                println!("db {file} restored")
            }
            "import" => {
                if exists {
                    backup(&db, &format!("before-{id}.db"))?
                }
                checkpoint(stop)?;
                let count = source.as_mut().ok_or("dump missing")?.apply(&mut db, cfg, stop)?;
                println!("db {file} imported {count} statements")
            }
            _ => backup(&db, &format!("manual-{id}.db"))?,
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deadline_and_cancel() {
        let dir = std::env::temp_dir().join(format!("sixm-cancel-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("day-3.db"), "prior").unwrap();
        let db = Connection::open_in_memory().unwrap();
        let stop = Arc::new(AtomicBool::new(true));
        assert!(save(&db, &dir, "day-4.db", 1 << 20, &stop).is_err());
        assert_eq!(entries(&dir).unwrap(), vec!["day-3.db"]);
        // No idle window: a file without any prior backup must still be admitted.
        let root = dir.join("root");
        fs::create_dir_all(root.join("db")).unwrap();
        fs::write(root.join("db/x.db"), "fixture").unwrap();
        assert!(schedule(&root, &stop).is_err());
        stop.store(false, Ordering::Release);
        assert_eq!(schedule(&root, &stop).unwrap(), vec!["x.db"]);
        let dir2 = root.join("backups/x.db");
        fs::create_dir_all(&dir2).unwrap();
        let future = dir2.join("day-9999999.db");
        let f = fs::File::create_new(&future).unwrap();
        f.set_modified(SystemTime::now() + Duration::from_secs(86400)).unwrap();
        drop(f);
        assert_eq!(schedule(&root, &stop).unwrap(), vec!["x.db"]);
        fs::remove_file(future).unwrap();
        fs::remove_dir(dir2).unwrap();
        fs::remove_dir(root.join("backups")).unwrap();
        fs::remove_file(root.join("db/x.db")).unwrap();
        fs::remove_dir(root.join("db")).unwrap();
        fs::remove_dir(root).unwrap();
        assert_eq!(fs::read(dir.join("day-3.db")).unwrap(), b"prior");
        fs::remove_file(dir.join("day-3.db")).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
