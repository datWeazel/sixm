use std::sync::atomic::AtomicUsize;

// Hold the quota until both the worker ticket and undelivered VM result are gone.
// A reload inherits the previous resource counter while old writes finish.
struct Admission {
    global: Arc<AtomicUsize>,
    local: Arc<AtomicUsize>,
}
impl Drop for Admission {
    fn drop(&mut self) {
        self.global.fetch_sub(1, Ordering::AcqRel);
        self.local.fetch_sub(1, Ordering::AcqRel);
    }
}
fn reserve(counter: &AtomicUsize, limit: usize) -> bool {
    counter
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < limit).then_some(n + 1))
        .is_ok()
}
struct WriteCount(Arc<AtomicUsize>);
impl Drop for WriteCount {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}
enum Work {
    Owner(owner::Job),
    Request(Ticket),
    Fence(mpsc::Sender<()>),
    #[cfg(test)]
    Block(mpsc::Sender<()>, mpsc::Receiver<()>),
}
enum Daily {
    Stop(mpsc::Sender<()>),
    #[cfg(test)]
    Pause(String, mpsc::Sender<()>, mpsc::Receiver<()>, mpsc::Sender<()>),
}
fn lower_backup_priority() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentThread() -> *mut std::ffi::c_void;
            fn SetThreadPriority(thread: *mut std::ffi::c_void, priority: i32) -> i32;
        }
        // SAFETY: pseudo handle to this worker only, not owned.
        if unsafe { SetThreadPriority(GetCurrentThread(), -2) } == 0 {
            eprintln!("db: could not lower backup priority");
        }
    }
    #[cfg(target_os = "linux")]
    {
        unsafe extern "C" { fn nice(increment: i32) -> i32; }
        // SAFETY: Linux nice affects the calling thread only.
        if unsafe { nice(10) } == -1 {
            eprintln!("db: could not confirm backup priority");
        }
    }
}
pub struct Engine {
    daily: Option<mpsc::Sender<Daily>>,
    gates: maintenance::Gates,
    pub pending_writes: Arc<AtomicUsize>,
    admitted: Arc<AtomicUsize>,
    quotas: std::sync::Mutex<BTreeMap<String, std::sync::Weak<AtomicUsize>>>,
    closing: Arc<AtomicBool>,
    tx: Vec<mpsc::Sender<Work>>,
    pub pending: Arc<std::sync::atomic::AtomicUsize>,
    settings: Arc<Settings>,
    /// Said whenever an answer is ready for a script, so its callback need
    /// not wait for the resources' next look.
    wake: crate::network::Wake,
}
impl Engine {
    pub fn wake(&self) -> &crate::network::Wake { &self.wake }
    pub fn new(root: PathBuf, mut settings: Settings) -> Self {
        if settings.enabled && let Some(url) = &settings.url {
            match pg::Postgres::new(url, settings.ca.as_deref()) {
                Ok(backend) => {
                    // The owner backs PostgreSQL up with its own tools.
                    settings.daily_backup = false;
                    return Self::with(Arc::new(backend), root, settings);
                }
                // Never SQLite instead: the players' data would seem gone.
                Err(e) => {
                    eprintln!("database disabled: {e}");
                    settings.enabled = false;
                }
            }
        }
        let backend = Arc::new(store::Sqlite::new(root.clone()));
        Self::with(backend, root, settings)
    }
    /// The requests of scripts go to `backend`. Owner jobs and the daily
    /// backup work on the SQLite files under `root`.
    fn with(backend: Arc<dyn store::Backend>, root: PathBuf, settings: Settings) -> Self {
        let pending = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let settings = Arc::new(settings);
        let mut tx = vec![];
        let closing = Arc::new(AtomicBool::new(false));
        let wake = crate::network::Wake::default();
        let gates = maintenance::Gates::default();
        let daily = if settings.enabled && settings.daily_backup && !root.as_os_str().is_empty() {
            let (tx, rx) = mpsc::channel();
            let (root, config, gates, closing) = (root.clone(), settings.clone(), gates.clone(), closing.clone());
            std::thread::Builder::new().name("db-daily".into()).spawn(move || {
                lower_backup_priority();
                let copy = |file: String| {
                    if let Some((_guard, stop)) = maintenance::Automatic::take(&gates, &file, &closing)
                        && let Err(e) = owner::Job::daily(stop, file.clone()).one(&root, &config, &file)
                    {
                        eprintln!("db daily {file}: {e}");
                    }
                };
                loop {
                    match rx.recv_timeout(Duration::from_secs(60)) {
                        Ok(Daily::Stop(done)) => { let _ = done.send(()); break; }
                        #[cfg(test)]
                        Ok(Daily::Pause(file, ack, wait, done)) => {
                            owner::PAUSE.with(|p| *p.borrow_mut() = Some((ack, wait)));
                            copy(file);
                            let _ = done.send(());
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if closing.load(Ordering::Acquire) { continue; }
                            match owner::schedule(&root, &closing) {
                                Ok(files) => for file in files {
                                    if closing.load(Ordering::Acquire) { break; }
                                    copy(file);
                                },
                                Err(e) => eprintln!("db automatic backup: {e}"),
                            }
                        }
                    }
                }
            }).map(|_| tx).map_err(|e| eprintln!("db automatic backup unavailable: {e}")).ok()
        } else { None };
        for shard in 0..4 {
            let gates = gates.clone();
            let (lane, rx) = mpsc::channel();
            tx.push(lane);
            let config = settings.clone();
            let root = root.clone();
            let backend = backend.clone();
            let count = pending.clone();
            let wake = wake.clone();
            std::thread::spawn(move || {
                let mut quarantined = std::collections::HashSet::<String>::new();
                let mut pool = store::Pool::new();
                let mut imports = owner::Imports::default();
                while let Ok(work) = rx.recv() {
                    match work {
                        Work::Owner(job) => {
                            job.run(shard, &root, &config, &mut pool, &mut quarantined, &mut imports, &gates)
                        }
                        Work::Request(ticket) => {
                            imports.poll(Some(&ticket.file), &mut quarantined, false);
                            let result = if quarantined.contains(&ticket.file) {
                                Err("database quarantined until restart".into())
                            } else if !ticket.transaction
                                && ticket
                                    .queries
                                    .iter()
                                    .all(|q| matches!(q.kind.as_str(), "all" | "one" | "scalar"))
                                && ticket.at.elapsed().as_millis() > config.wait_ms as u128
                            {
                                Err("read queue expired".into())
                            } else {
                                (|| -> DatabaseResult<Answer> {
                                    let mut db = if let Some((_, db)) = pool.remove(&ticket.file) {
                                        db
                                    } else {
                                        if pool.len() >= 8
                                            && let Some(old) =
                                                pool.iter().min_by_key(|(_, v)| v.0).map(|(k, _)| k.clone())
                                        {
                                            pool.remove(&old);
                                        }
                                        backend.open(&config, &ticket)?
                                    };
                                    let answer = db.perform(&config, &ticket);
                                    if answer.is_ok() && db.idle() {
                                        pool.insert(ticket.file.clone(), (Instant::now(), db));
                                    } else {
                                        // Drop even after a successful rollback; never reuse uncertain state.
                                        db.abandon();
                                    }
                                    answer
                                })()
                            };
                            if result.as_ref().is_err_and(|e| {
                                e.starts_with("database corrupt") || e.starts_with("database commit")
                            }) {
                                eprintln!(
                                    "database {}: quarantined until restart. Nothing deleted. Preserve the file and journal; verify storage, then restart the server",
                                    ticket.file
                                );
                                maintenance::quarantine(&gates, &ticket.file);
                                quarantined.insert(ticket.file.clone());
                            }
                            if let Err(reason) = &result {
                                eprintln!("database {}: {}", ticket.owner, reason);
                            }
                            let _ = ticket.reply.send(result);
                            wake.now();
                            count.fetch_sub(1, Ordering::AcqRel);
                        }
                        #[cfg(test)]
                        Work::Block(ack, gate) => {
                            imports.poll(None, &mut quarantined, true);
                            let _ = ack.send(());
                            let _ = gate.recv_timeout(Duration::from_secs(5));
                        }
                        Work::Fence(done) => {
                            imports.poll(None, &mut quarantined, true);
                            pool.clear();
                            let _ = done.send(());
                            break;
                        }
                    }
                }
            });
        }
        Self {
            wake,
            pending_writes: Default::default(),
            admitted: Default::default(),
            gates,
            daily,
            quotas: Default::default(),
            tx,
            settings,
            pending,
            closing,
        }
    }
    pub fn settle(&self, done: mpsc::Sender<()>) {
        self.cancel_daily();
        let daily = self.daily.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let (signal, stopped) = mpsc::channel();
            if let Some(daily) = daily {
                let _ = daily.send(Daily::Stop(signal));
                let _ = stopped.recv();
            }
            for lane in tx {
                let (ack, wait) = mpsc::channel();
                if lane.send(Work::Fence(ack)).is_err() || wait.recv().is_err() {
                    return;
                }
            }
            let _ = done.send(());
        });
    }
}

impl Engine {
    fn cancel_daily(&self) {
        self.closing.store(true, Ordering::Release);
        if let Ok(state) = self.gates.lock() { state.cancel(None); }
    }
}
impl Drop for Engine {
    fn drop(&mut self) { self.cancel_daily(); }
}
