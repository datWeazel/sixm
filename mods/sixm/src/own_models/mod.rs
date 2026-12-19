//! Our own models in the game: a shape of ours in the place of a stock one,
//! swapped while the title loads it. Off until a player turns it on.

mod commands;
mod fit;
mod bounds;
mod collision;
mod format;
mod grow;
mod hook;
mod keys;
mod key_budget;
mod key_stage;
mod pictures;
pub(crate) mod script_tracker;

pub(crate) fn keyed_model_support() -> bool {
    keys::supported()
}
mod slots;
mod swaps;
mod watch;

use commands::Command;
use format::{Fingerprint, MAX_BYTES, MAX_PARTS, Stock, Target};
use std::{
    io::Read,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::*},
    },
    time::{Duration, Instant},
};
use swaps::Swaps;
use watch::Watch;

#[derive(serde::Deserialize)]
struct Row {
    lod: u8,
    part: u16,
    low: [f32; 3],
    high: [f32; 3],
    points: (u32, String),
    triangles: (u32, String),
}
fn fp((len, h): (u32, String)) -> Result<Fingerprint, String> {
    if len == 0
        || len as usize > MAX_BYTES
        || h.len() != 64
        || !h.bytes().all(|x| x.is_ascii_hexdigit())
    {
        return Err("invalid fingerprint".into());
    }
    let sha256 = std::array::from_fn(|i| u8::from_str_radix(&h[2 * i..2 * i + 2], 16).unwrap());
    Ok(Fingerprint { len, sha256 })
}
fn read(path: &Path, max: usize) -> Result<Vec<u8>, String> {
    let meta = path
        .symlink_metadata()
        .map_err(|_| "missing local model file")?;
    if !meta.is_file() || meta.len() > max as u64 {
        return Err("not a regular file or too large".into());
    }
    let mut b = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(max as u64 + 1).read_to_end(&mut b))
        .map_err(|_| "model read failed")?;
    if b.len() > max {
        return Err("model file too large".into());
    }
    Ok(b)
}
// Catalogue is local operator input only. Never install it from a model.
fn catalogue(dir: &Path) -> Result<(Vec<Stock>, Vec<Fingerprint>), String> {
    let path = dir.join("targets.json");
    if !path.try_exists().map_err(|_| "catalogue error")? {
        return Ok((vec![], vec![]));
    }
    let rows: Vec<Row> =
        serde_json::from_slice(&read(&path, 65536)?).map_err(|_| "invalid targets.json")?;
    if !(1..=MAX_PARTS).contains(&rows.len()) {
        return Err("invalid target count".into());
    }
    let mut keys = Vec::new();
    let mut stocks: Vec<Stock> = Vec::new();
    let mut total = 0usize;
    for r in rows {
        let target = Target {
            part: r.part,
            lod: r.lod,
            vertices: fp(r.points)?,
            indices: fp(r.triangles)?,
        };
        if r.lod > 3
            || stocks
                .iter()
                .any(|s| (s.target.lod, s.target.part) == (r.lod, r.part))
        {
            return Err("duplicate or invalid LOD".into());
        }
        for k in [target.vertices, target.indices] {
            total += k.len as usize;
            if total > MAX_BYTES || keys.contains(&k) {
                return Err("ambiguous or oversized stock set".into());
            }
            keys.push(k);
        }
        stocks.push(Stock {
            target,
            low: r.low,
            high: r.high,
        });
    }
    Ok((stocks, keys))
}
fn load(dir: &Path, mut add: impl FnMut(&format::Part, Stock) -> Result<(), String>) -> Result<(), String> {
    let (mut stock, _) = catalogue(dir)?;
    if stock.is_empty() {
        return Err("need local targets.json".into());
    }
    let mut room = MAX_BYTES;
    for (i, item) in std::fs::read_dir(dir)
        .map_err(|_| "models folder inaccessible")?
        .enumerate()
    {
        if i >= 256 {
            return Err("too many folder entries".into());
        }
        let path = item.map_err(|_| "directory read failed")?.path();
        if path.extension().and_then(|x| x.to_str()) != Some("s6mo") {
            continue;
        }
        let b = read(&path, room)?;
        room -= b.len();
        for p in format::decode(&b, &stock)? {
            let i = stock
                .iter()
                .position(|x| x.target == p.target)
                .ok_or("duplicate target")?;
            let s = stock.swap_remove(i);
            add(&p, s)?;
        }
    }
    if !stock.is_empty() {
        return Err("missing model or detail level".into());
    }
    Ok(())
}

/// What `models on` switched on: swaps from a capture, or fitted as the game loads.
trait Live: hook::Find {
    fn disable(&self);
    fn status(&self) -> String;
    /// Grown shapes whose boxes the game must hold ([`bounds`]).
    fn shapes(&self) -> Vec<bounds::Shape> {
        Vec::new()
    }
    /// The digests of keyed model `key`'s parts ([`grow::digest`]).
    fn keyed_digests(&self, _key: u64) -> Vec<u64> {
        Vec::new()
    }
    /// Keyed parts' grown shapes seen loading (`key`, or every key): (key, digest, shape).
    fn keyed_grown(&self, _key: Option<u64>) -> Vec<(u64, u64, bounds::Shape)> {
        Vec::new()
    }
}
impl Live for Swaps {
    fn disable(&self) {
        Swaps::disable(self)
    }
    fn status(&self) -> String {
        Swaps::status(self)
    }
}
impl Live for swaps::Lazy {
    fn disable(&self) {
        swaps::Lazy::disable(self)
    }
    fn status(&self) -> String {
        swaps::Lazy::status(self)
    }
    fn shapes(&self) -> Vec<bounds::Shape> {
        swaps::Lazy::shapes(self)
    }
    fn keyed_digests(&self, key: u64) -> Vec<u64> {
        swaps::Lazy::keyed_digests(self, key)
    }
    fn keyed_grown(&self, key: Option<u64>) -> Vec<(u64, u64, bounds::Shape)> {
        swaps::Lazy::keyed_grown(self, key)
    }
}

/// Keyed parts' grown shapes, by key: (the part's digest, its shape). A finder sees a model's
/// blocks only when the game loads them, and a keyed model's slot stays loaded past a stop of its
/// resource: a restart's new finder never sees it load, so without these its map objects would
/// wait for a shape forever. Kept past every finder (a stop, a mode switch); a part is known
/// again by its digest only, so a changed file never takes an old shape, and [`bounds::fit`]
/// still finds each one in the loaded model before it counts.
type Kept = std::collections::BTreeMap<u64, Vec<(u64, bounds::Shape)>>;
static KEPT: Mutex<Kept> = Mutex::new(std::collections::BTreeMap::new());

/// Keeps `grown` (key, digest, shape): a newer shape of a part replaces its older one.
fn keep(kept: &mut Kept, grown: Vec<(u64, u64, bounds::Shape)>) {
    for (key, digest, shape) in grown {
        let row = kept.entry(key).or_default();
        match row.iter_mut().find(|(d, _)| *d == digest) {
            Some(at) => at.1 = shape,
            None => row.push((digest, shape)),
        }
    }
}

/// `key`'s shapes for its parts now (`digests`): those just seen (`fresh`, kept from now on),
/// else those kept for the same part. Shapes of parts it no longer has go.
fn kept_shapes(kept: &mut Kept, key: u64, digests: &[u64], fresh: Vec<(u64, bounds::Shape)>) -> Vec<bounds::Shape> {
    keep(kept, fresh.into_iter().map(|(d, s)| (key, d, s)).collect());
    let Some(row) = kept.get_mut(&key) else { return Vec::new() };
    row.retain(|(d, _)| digests.contains(d));
    let shapes = row.iter().map(|(_, s)| s.clone()).collect();
    if row.is_empty() {
        kept.remove(&key);
    }
    shapes
}

struct State {
    capture: Option<Arc<Watch>>,
    observing: bool,
    active: Option<Arc<dyn Live>>,
    /// Whether `active` holds the server's models rather than the player's own.
    from_server: bool,
    /// The models each running resource of the server sent, checked, with their plans.
    served: key_stage::Sources,
    registration: key_stage::Progress,
    reading: std::collections::BTreeMap<String, u64>,
    declared_keys: std::collections::BTreeMap<String, key_stage::KeySet>,
    /// The player's switch for the server's models (`models server off`).
    server_off: bool,
    picture_routes: Option<Arc<Vec<pictures::Route>>>,
    /// The loader wouldn't take the server's models (the hook isn't in): not tried again every
    /// tick, only once something changes (a resource starts or stops, `models server on`).
    stuck: bool,
}
static STATE: Mutex<State> = Mutex::new(State {
    capture: None,
    observing: false,
    active: None,
    from_server: false,
    served: Vec::new(),
    server_off: false,
    picture_routes: None,
    registration: key_stage::Progress::new(),
    reading: std::collections::BTreeMap::new(),
    declared_keys: std::collections::BTreeMap::new(),
    stuck: false,
});
/// A part the server sent, its stock part, and its plan (made off the game's thread).
type Served = (format::Part, Stock, Result<grow::Plan, &'static str>, Option<Own>, Option<Arc<pictures::Source>>);
/// A model under a key of its own ([`keys`]): (key, template key).
type Own = (u64, u64);

/// Resources' models read and planned by a worker, for the tick to take up: owner, the ask's
/// number, the parts, what to log.
type Ready = (String, u64, Vec<Served>, Vec<String>, key_stage::KeySet);
static READY: Mutex<Vec<Ready>> = Mutex::new(Vec::new());
/// The latest start per running resource, and whether its models were taken: a worker's result
/// for an older one is dropped. A stop or leaving the server takes the entry out.
static ASKS: Mutex<Vec<(String, u64, bool)>> = Mutex::new(Vec::new());
static NEXT_ASK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
/// Resources' model files waiting for the worker: owner, the ask's number, (path, text). One per
/// resource: a newer start replaces the one waiting.
type Job = (String, u64, Vec<(String, String)>);
static JOBS: Mutex<std::collections::VecDeque<Job>> = Mutex::new(std::collections::VecDeque::new());
/// The most resources waiting at once. Never reached: one wait per resource whose models are
/// taken ([`ask_in`]); kept as a guard.
const MOST_JOBS: usize = sixm_script::content::MAX_MODEL_RESOURCES;

/// Takes `job` in the queue: in place of the same resource's wait, else at the end while there
/// is room. Back again when there is none.
fn enqueue(jobs: &mut std::collections::VecDeque<Job>, job: Job) -> Result<(), Job> {
    if let Some(at) = jobs.iter().position(|(o, _, _)| *o == job.0) {
        jobs[at] = job;
        return Ok(());
    }
    if jobs.len() >= MOST_JOBS {
        return Err(job);
    }
    jobs.push_back(job);
    Ok(())
}

/// What a stop takes out of the queue at once: that resource's wait (`None`: every one).
fn unqueue(jobs: &mut std::collections::VecDeque<Job>, owner: Option<&str>) {
    jobs.retain(|(o, _, _)| owner.is_some_and(|w| w != o));
}
/// The one worker, while it runs: joined before the mod goes.
static WORKER: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);

/// The player's own models (`models on` without a full watch), read and planned off the game's
/// thread: the latest `models on`'s number (0: none wanted), its result once done, its thread.
static LOCAL_WANTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
type LocalParts = Result<Vec<Served>, String>;
static LOCAL_READY: Mutex<Option<(u64, LocalParts)>> = Mutex::new(None);
static LOCAL_WORKER: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);

/// The latest `models on` waiting for the local worker (folder, its number): a newer one
/// replaces it. `LOCAL_RUNNING` is set and cleared under this lock.
static LOCAL_JOB: Mutex<Option<(std::path::PathBuf, u64)>> = Mutex::new(None);
static LOCAL_RUNNING: AtomicBool = AtomicBool::new(false);

/// Reads and plans the player's own models in `dir` off the game's thread; the tick takes them
/// up ([`take_local`]) unless a newer `models on` or a `models off` came first. Never waits for
/// work: the request is left for the one local worker, which is started if none runs.
fn plan_local(dir: std::path::PathBuf) -> Result<(), String> {
    let n = NEXT_ASK.fetch_add(1, AcqRel);
    // Work for an older one stops at its next part.
    LOCAL_WANTED.store(n, Release);
    let start = {
        let mut job = LOCAL_JOB.lock().unwrap_or_else(|e| e.into_inner());
        *job = Some((dir, n));
        !LOCAL_RUNNING.swap(true, AcqRel)
    };
    if !start {
        return Ok(());
    }
    let mut worker = LOCAL_WORKER.lock().unwrap_or_else(|e| e.into_inner());
    // The last worker said it's done (under the job lock): it ends now, no work left in it.
    if let Some(h) = worker.take() {
        let _ = h.join();
    }
    match std::thread::Builder::new().name("sixm-models-own".into()).spawn(local_work) {
        Ok(h) => {
            *worker = Some(h);
            Ok(())
        }
        Err(_) => {
            LOCAL_RUNNING.store(false, Release);
            Err("no thread to read your models on".into())
        }
    }
}

/// The local worker: the latest request, then the one after it, until none waits.
fn local_work() {
    loop {
        let job = {
            let mut job = LOCAL_JOB.lock().unwrap_or_else(|e| e.into_inner());
            let next = job.take();
            if next.is_none() {
                LOCAL_RUNNING.store(false, Release);
            }
            next
        };
        let Some((dir, n)) = job else { return };
        let live = || !UNLOADING.load(Acquire) && LOCAL_WANTED.load(Acquire) == n;
        let mut parts = Vec::new();
        let r = load(&dir, |p, st| {
            if !live() {
                return Err("no longer wanted".into());
            }
            parts.push((p.clone(), st, grow::plan(p), None, None));
            Ok(())
        });
        if live() {
            *LOCAL_READY.lock().unwrap_or_else(|e| e.into_inner()) = Some((n, r.map(|()| parts)));
            result_ready();
        }
    }
}

/// The player's own models, planned: in use from now on, if still wanted and nothing else is.
fn take_local(m: &larp_mod_api::Mod, s: &mut State) {
    let Some((n, r)) = LOCAL_READY.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    if LOCAL_WANTED.load(Acquire) != n {
        return;
    }
    LOCAL_WANTED.store(0, Release);
    let parts = match r {
        Ok(p) => p,
        Err(e) => return m.log(&format!("models: yours can't be used: {e}")),
    };
    if s.active.is_some() || s.observing || !allowed(m) {
        return m.log("models: yours were read, but the server's models, a watch or leaving free roam came first; models on again");
    }
    let mut lazy = swaps::Lazy::default();
    for (p, st, plan, _, _) in &parts {
        if let Err(e) = lazy.add_planned(p, *st, plan.clone(), None) {
            return m.log(&format!("models: yours can't be used: {e}"));
        }
    }
    let a: Arc<dyn Live> = Arc::new(lazy);
    match hook::set(Some(a.clone() as Arc<dyn hook::Find>)) {
        Ok(()) => {
            s.active = Some(a);
            m.log(&format!("models: yours are on for loads from now on ({} part(s))", parts.len()));
        }
        Err(e) => m.log(&format!("models: yours can't be used: {e}")),
    }
}
/// A worker takes jobs: set and cleared only with [`JOBS`] held, so no job waits without one.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// A start of `owner` (`models`: it has some): its number, and whether its models are taken.
fn ask(owner: &str, models: bool) -> (u64, bool) {
    let n = NEXT_ASK.fetch_add(1, AcqRel);
    let taken = ask_in(&mut ASKS.lock().unwrap_or_else(|e| e.into_inner()), owner, models, n);
    (n, taken)
}

/// Models are taken while fewer than [`sixm_script::content::MAX_MODEL_RESOURCES`] other running
/// resources have theirs: by what started and stopped, never by how fast they were read, so
/// every game takes the same ones (and a server never starts more).
fn ask_in(asks: &mut Vec<(String, u64, bool)>, owner: &str, models: bool, n: u64) -> bool {
    asks.retain(|(o, _, _)| o != owner);
    let others = asks.iter().filter(|(_, _, m)| *m).count();
    let taken = models && others < sixm_script::content::MAX_MODEL_RESOURCES;
    asks.push((owner.to_owned(), n, taken));
    taken
}

/// A stop (`None`: the player left): its entries go, and whatever is still read for them with.
fn retire(owner: Option<&str>) {
    ASKS.lock().unwrap_or_else(|e| e.into_inner()).retain(|(o, _, _)| owner.is_some_and(|w| w != o));
}

fn current(owner: &str, n: u64) -> bool {
    ASKS.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(o, a, _)| o == owner && *a == n)
}

/// What a resource's model files come to: parts with their plans, and what to log. None once
/// `live` says the work is no longer wanted (asked before each file and each part).
fn read_served(owner: &str, files: &[(String, String)], live: &dyn Fn() -> bool) -> Option<(Vec<Served>, Vec<String>)> {
    use sixm_script::model_picture as pic;
    let (mut parts, mut said) = (Vec::new(), Vec::new());
    let mut pictures = std::collections::BTreeMap::new();
    let cap = sixm_script::content::MAX_MODEL_PARTS;
    let sidecars: std::collections::BTreeMap<_, _> = files.iter()
        .filter(|(p, _)| p.starts_with(pic::SIDECAR_PREFIX))
        .map(|(p, text)| (p.as_str(), text.as_str())).collect();
    for (path, text) in files {
        if path.starts_with(pic::SIDECAR_PREFIX) { continue; }
        if !live() {
            return None;
        }
        match sent(text) {
            Ok((mut p, own)) if parts.len() + p.len() <= cap => {
                let sidecar = pic::sidecar_for(path);
                let picture = if let Some(&meta) = sidecars.get(sidecar.as_str()) {
                    match picture_parts(&p, own, meta, &mut pictures) {
                        Ok((grown, source)) => { p = grown; Some(source) }
                        Err(e) => {
                            said.push(format!("models: [{owner}] {path}: picture refused ({e}); keeping untextured geometry"));
                            None
                        }
                    }
                } else { None };
                for (part, stock) in p {
                    if !live() {
                        return None;
                    }
                    let plan = grow::plan(&part);
                    parts.push((part, stock, plan, own, picture.clone()));
                }
            }
            Ok(_) => said.push(format!("models: [{owner}] {path}: more than {cap} parts in all, left out")),
            Err(e) => said.push(format!("models: [{owner}] {path}: {e}")),
        }
    }
    Some((parts, said))
}

type ShapedParts = Vec<(format::Part, Stock)>;

fn picture_parts(
    original: &[(format::Part, Stock)], own: Option<Own>, meta: &str,
    cache: &mut std::collections::BTreeMap<String, Arc<pictures::Source>>,
) -> Result<(ShapedParts, Arc<pictures::Source>), String> {
    use sixm_script::model_picture as pic;
    use base64::Engine as _;
    let (key, _) = own.ok_or("a picture needs a model key of its own")?;
    if meta.len() > pic::MAX_SIDECAR_BYTES { return Err("picture sidecar exceeds its limit".into()); }
    let data: pic::Sidecar = serde_json::from_str(meta).map_err(|e| e.to_string())?;
    if key != data.key || data.uv.is_empty() || data.uv.len() > original.len() {
        return Err("picture sidecar isn't for this model".into());
    }
    let mut parts = original.to_vec();
    let mut seen = std::collections::BTreeSet::new();
    for uv in data.uv {
        if !seen.insert((uv.part,uv.lod)) { return Err("UV part listed twice".into()); }
        let (part, _) = parts.iter_mut().find(|(p, _)| p.target.part == uv.part && p.target.lod == uv.lod)
            .ok_or("UV names an unknown part")?;
        if part.corners.len() != uv.uv.len() { return Err("UV count does not match the model".into()); }
        let vertices: Vec<_> = part.corners.iter().zip(uv.uv).map(|(c, uv)| {
            let [x,y,z] = c.position;
            let [nx,ny,nz] = c.normal;
            [x,y,z,nx,ny,nz,uv[0],uv[1]]
        }).collect();
        let (corners, faces) = pic::split(&vertices, &part.triangles)?;
        part.corners = corners.into_iter().map(|[x,y,z,nx,ny,nz,u,v]| {
            format::Corner { position: [x,y,z], normal: [nx,ny,nz], rgba: [255;4], uv: Some([u,v]) }
        }).collect();
        part.triangles = faces;
        // Cluster and padded-corner limits also apply after the seam split.
        grow::plan(part)?;
    }
    // Only the donor's blank padding parts may omit UV.
    if parts.iter().any(|(p, _)| !seen.contains(&(p.target.part,p.target.lod))
        && p.corners.iter().any(|c| c.position != [0.; 3])) {
        return Err("UVs are missing on a nonblank part".into());
    }
    if data.png.len() > pic::MAX_PNG_BYTES.div_ceil(3)*4 { return Err("encoded PNG over the limit".into()); }
    let png = base64::engine::general_purpose::STANDARD.decode(data.png).map_err(|e| e.to_string())?;
    let digest = larp_net::update::sha256_hex(&png);
    let source = match cache.get(&digest) {
        Some(a) => a.clone(),
        None => {
            let a = Arc::new(pictures::Source::decode(digest.clone(), &png)?);
            cache.insert(digest,a.clone());
            a
        }
    };
    Ok((parts,source))
}

/// The worker: takes the waiting jobs one by one, skipping any a newer ask replaced, and ends
/// when none is left (or the mod goes).
fn work() {
    loop {
        let job = {
            let mut jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
            let job = jobs.pop_front();
            if job.is_none() {
                RUNNING.store(false, Release);
            }
            job
        };
        let Some((owner, n, files)) = job else { return };
        let live = || !UNLOADING.load(Acquire) && current(&owner, n);
        let Some((parts, said)) = read_served(&owner, &files, &live) else { continue };
        if UNLOADING.load(Acquire) {
            return;
        }
        let keys = parts.iter().filter_map(|row| row.3.map(|(key, _)| key)).collect();
        READY.lock().unwrap_or_else(|e| e.into_inner()).push((owner, n, parts, said, keys));
        result_ready();
    }
}

/// Puts a resource's models in `served`, in name order: when two resources change the same stock
/// part, the one first by name has it, in every game alike, whatever order they started or were
/// read in.
fn place(served: &mut key_stage::Sources, owner: String, parts: Vec<Served>) {
    served.retain(|(o, _)| *o != owner);
    if !parts.is_empty() {
        let at = served.partition_point(|(o, _)| *o < owner);
        served.insert(at, (owner, Arc::new(parts)));
    }
}

/// The tick takes up what the workers read.
fn take_ready(m: &larp_mod_api::Mod, s: &mut State) {
    let ready = std::mem::take(&mut *READY.lock().unwrap_or_else(|e| e.into_inner()));
    for (owner, n, parts, said, keys) in ready {
        if !current(&owner, n) {
            continue;
        }
        s.reading.remove(&owner);
        s.declared_keys.remove(&owner);
        if !keys.is_empty() { s.declared_keys.insert(owner.clone(), keys); }
        let omitted = said.len().saturating_sub(16);
        for l in said.into_iter().take(16) {
            m.log(&l);
        }
        if omitted != 0 { m.log(&format!("models: [{owner}] {omitted} more validation messages suppressed")); }
        let had = s.served.iter().any(|(o, _)| *o == owner);
        if parts.is_empty() && !had {
            continue;
        }
        if !parts.is_empty() {
            m.log(&format!("models: [{owner}] {} part(s) from the server", parts.len()));
        }
        place(&mut s.served, owner, parts);
        // Even when it can't be used now (mid mode switch, say): taken up on a later tick.
        s.stuck = false;
        DIRTY.store(true, Release);
    }
}

static UNLOADING: AtomicBool = AtomicBool::new(false);
/// Something for the tick to do with what is installed (a watch, the server's models, a switch).
/// `off` may clear it; [`RESULTS`] is apart so it never loses a worker's result.
static BUSY: AtomicBool = AtomicBool::new(false);
/// A worker's result waits ([`READY`], [`LOCAL_READY`]): set by workers, cleared only by the tick,
/// right before it takes them.
static RESULTS: AtomicBool = AtomicBool::new(false);
fn result_ready() {
    RESULTS.store(true, Release);
}
/// Whether the tick has anything to do.
fn wants_tick() -> bool {
    BUSY.load(Acquire) || RESULTS.load(Acquire)
}
/// The tick's start: whether results wait, taken off the flag before they are taken (one that
/// lands from then on sets it again). Taken results mean work on what is installed: busy.
fn begin_tick() -> bool {
    let results = RESULTS.swap(false, AcqRel);
    if results {
        BUSY.store(true, Release);
    }
    results
}
fn allowed(m: &larp_mod_api::Mod) -> bool {
    !crate::modeswitch::busy() && crate::story::free(m)
}
fn off(s: &mut State) -> Result<(), String> {
    if let Some(a) = &s.active {
        a.disable();
        hook::set(None)?;
        // What it grew stays known: its models stay loaded past it.
        keep(&mut KEPT.lock().unwrap_or_else(|e| e.into_inner()), a.keyed_grown(None));
        s.active = None
    }
    if s.observing {
        hook::watch(None)?;
        s.observing = false
    }
    s.capture = None;
    s.from_server = false;
    s.picture_routes = None;
    s.registration.cancel();
    BUSY.store(!s.served.is_empty(), Release);
    Ok(())
}
pub(super) fn command(m: &larp_mod_api::Mod, line: &str) -> Result<String, String> {
    let cmd = commands::parse(line)?;
    // Placement takes its lock before consulting the model state, never the reverse.
    let map_status = matches!(&cmd, Command::Status).then(crate::map_objects::headroom_status);
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if UNLOADING.load(Acquire) {
        return Err("unloading".into());
    }
    match cmd {
        Command::Status => {
            return Ok(format!(
                "models {} watch={} collision={} ({} model(s)) {:?} places={:?} {}{}{}{}{}",
                match (&s.active, s.from_server) {
                    (Some(_), true) => "on (the server's)",
                    (Some(_), false) => "on (yours)",
                    _ => "off",
                },
                s.observing,
                if collision::ON.load(Relaxed) { "on" } else { "off" },
                collision::count(),
                hook::counts(),
                slots::placed(),
                s.active.as_ref().map(|x| x.status()).unwrap_or_default(),
                served(&s),
                s.registration.status(),
                pictures::status(),
                map_status.as_deref().unwrap_or_default()
            ));
        }
        Command::Enable(false) => {
            // Your models still being read: no longer wanted.
            LOCAL_WANTED.store(0, Release);
            // The server's models in use: off means the server's too, or the tick would bring them
            // straight back.
            let server = s.from_server || s.registration.pending();
            off(&mut s)?;
            if server {
                s.server_off = true;
                return Ok("off for future loads, the server's too (models server on brings those back)".into());
            }
            return Ok("off for future loads".into());
        }
        Command::Find(_) => return Err("no proven name mapping; use models watch".into()),
        Command::Registered => {
            let base = crate::pool::title_at_hand().ok_or("the game isn't found")?;
            let all = slots::registered(base);
            let dir = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("no LOCALAPPDATA")?)
                .join("larp/mods-data/sixm/models");
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let path = dir.join("registered.txt");
            let text: String = all.iter().map(|(k, kind, slot)| format!("{k:016x} {kind} {slot}\n")).collect();
            std::fs::write(&path, text).map_err(|e| e.to_string())?;
            return Ok(format!("{} models with a shape slot written to models/registered.txt", all.len()));
        }
        Command::Keys => return Ok(keys::report()),
        Command::Slot(key) => {
            let base = crate::pool::title_at_hand().ok_or("the game isn't found")?;
            return slots::slot_of(base, key)
                .map(|(kind, slot)| format!("model {key:#018x}: store kind {kind}, slot {slot}"))
                .ok_or_else(|| format!("model {key:#018x}: not in the model store"));
        }
        Command::Collision(on) => {
            collision::ON.store(on, Release);
            return Ok(format!("collision from shapes {} for models not done yet", if on { "on" } else { "off" }));
        }
        Command::Grow(on) => {
            hook::GROW_ON.store(on, Release);
            return Ok(format!(
                "growing {} for future loads{}",
                if on { "on" } else { "off" },
                if on { "" } else { ": larger parts stay stock, others are fitted in place" }
            ));
        }
        Command::Server(on) => {
            s.server_off = !on;
            s.stuck = false;
            if !on && (s.from_server || s.registration.pending()) {
                off(&mut s)?;
            }
            DIRTY.store(true, Release);
            BUSY.store(true, Release);
            return Ok(format!("server models {}", if on { "on" } else { "off for future loads" }));
        }
        _ => {}
    }
    if !allowed(m) {
        return Err("free roam only".into());
    }
    if s.from_server || s.registration.pending() {
        return Err("the server's models are in use: models server off first".into());
    }
    if s.active.is_some() || s.observing {
        return Err("finish watch or use models off first".into());
    }
    let dir = m.data_dir().join("models");
    std::fs::create_dir_all(&dir).map_err(|_| "cannot create models folder")?;
    let msg = match cmd {
        Command::Watch(t) => {
            let w = Arc::new(Watch::new(t.0.into(), catalogue(&dir)?.1));
            hook::watch(Some(w.clone()))?;
            s.capture = Some(w);
            s.observing = true;
            "watching; stock only"
        }
        Command::Enable(true) => {
            // A watch that caught every listed block gives checked swaps; anything less (a first
            // watch before targets.json, a part not loaded while watching) fits on first sight.
            let captured = s.capture.as_ref().and_then(|w| {
                let mut x = Swaps::default();
                load(&dir, |p, st| {
                    x.add(p, st, w.get(st.target.vertices)?, w.get(st.target.indices)?).map_err(String::from)
                })
                .ok()
                .map(|()| Arc::new(x) as Arc<dyn Live>)
            });
            let a: Arc<dyn Live> = match captured {
                Some(x) => x,
                None => {
                    // Planning a large part takes a while: never on the game's thread.
                    plan_local(dir)?;
                    BUSY.store(true, Release);
                    return Ok("reading your models off the game's thread; they're used for loads once ready (see the log)".into());
                }
            };
            if !allowed(m) {
                return Err("left free roam".into());
            }
            hook::set(Some(a.clone() as Arc<dyn hook::Find>))?;
            s.active = Some(a);
            "enabled for loads from now on; keeps materials and extra streams"
        }
        _ => return Err("unknown command".into()),
    };
    BUSY.store(true, Release);
    Ok(msg.into())
}
/// The game was found, by a thread of its own ([`hook`]): the next tick tries again. Flags only:
/// the state is the game thread's.
pub(super) fn wake() {
    WOKEN.store(true, Release);
    DIRTY.store(true, Release);
    BUSY.store(true, Release);
}
static WOKEN: AtomicBool = AtomicBool::new(false);

pub(super) fn unloading() -> bool {
    UNLOADING.load(Acquire)
}
pub(super) fn tick(m: &larp_mod_api::Mod) {
    if !wants_tick() {
        return;
    }
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    begin_tick();
    take_ready(m, &mut s);
    take_local(m, &mut s);
    if WOKEN.swap(false, AcqRel) {
        s.stuck = false;
    }
    let dirty = DIRTY.swap(false, AcqRel);
    let in_mode = allowed(m);
    let needs = in_mode && s.active.is_none() && !s.registration.pending() && !s.observing
        && !s.served.is_empty() && !s.server_off && !s.stuck;
    let ready = !(dirty || needs) || refresh(m, &mut s);
    if !ready {
        // Do not run stale queued registrations while old callbacks drain.
        DIRTY.store(true, Release);
    }
    if !in_mode {
        if (s.active.is_some() || s.registration.pending()) && off(&mut s).is_err() {
            m.log("models: stop pending")
        }
    } else if s.observing && s.capture.as_ref().is_some_and(|w| w.expired()) {
        if hook::watch(None).is_err() {
            return;
        }
        s.observing = false;
        let path = m.data_dir().join("models").join(format!(
            "watch-{}.txt",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
        ));
        if let Some(w) = &s.capture {
            use std::io::Write;
            match std::fs::File::create_new(path).and_then(|f| {
                let mut out = std::io::BufWriter::new(f);
                w.save(&mut out)?;
                out.flush()
            }) {
                Ok(()) => m.log("models: watch saved in models folder"),
                Err(_) => m.log("models: cannot save watch"),
            }
        }
    }
    if in_mode && ready && !s.server_off && !UNLOADING.load(Acquire) {
        key_stage::advance(m, &mut s);
    }
    if in_mode && let Some(a) = s.active.clone() {
        let routes = s.picture_routes.clone();
        drop(s);
        fit_bounds(m, a.as_ref());
        if let Some(routes) = routes { pictures::tick(&routes); }
    }
}

/// Every half second: the boxes of models placed by map files grown around their grown parts
/// ([`bounds`]), for objects the game makes itself. Map objects fit their model right before
/// they are made ([`fit_model`]): an object keeps the box it was made with.
fn fit_bounds(m: &larp_mod_api::Mod, a: &dyn Live) {
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(500)) {
            return;
        }
        *last = Some(std::time::Instant::now());
    }
    let shapes = a.shapes();
    let Some(base) = (!shapes.is_empty()).then(crate::pool::title_at_hand).flatten() else { return };
    for key in crate::map_objects::models() {
        let f = bounds::fit(base, key, &shapes);
        if f.info_grew || f.drawable_grew || f.buffer_grew {
            m.log(&format!("models: {key:016x} loaded: {} grown part(s), its boxes grown to hold them", f.parts));
        }
    }
}

/// The range reserved by the server for keyed models. Do not use the stock
/// placement fallback for keys in this range, even after a client reload.
pub(crate) fn is_keyed(key: u64) -> bool {
    key >> 48 == 0x5a5a
}

/// A reserved key may be unknown to the title until its registration slice runs.
/// While this owner's files are read, defer only the server's dedicated key
/// namespace. Afterwards the worker's validated key set narrows that answer.
pub(crate) fn placement_key_pending(owner: &str, key: u64) -> bool {
    if !is_keyed(key) { return false; }
    let s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    !s.server_off && (s.reading.contains_key(owner)
        || (!s.stuck && s.registration.placement_pending(
            key,
            s.declared_keys.get(owner).is_some_and(|keys| keys.contains(&key)),
            !s.from_server || DIRTY.load(Acquire),
        )))
}

/// Grows model `key`'s boxes around its grown parts now ([`bounds`]), if it has any.
/// Whether the model has grown parts (its collision then comes from their shape).
pub(crate) fn fit_model(m: &larp_mod_api::Mod, key: u64) -> bool {
    let Some(a) = STATE.lock().unwrap_or_else(|e| e.into_inner()).active.clone() else { return false };
    let shapes = if is_keyed(key) {
        if keys::known_slot(key).is_none() {
            return false;
        }
        let fresh = a.keyed_grown(Some(key)).into_iter().map(|(_, d, s)| (d, s)).collect();
        kept_shapes(&mut KEPT.lock().unwrap_or_else(|e| e.into_inner()), key, &a.keyed_digests(key), fresh)
    } else {
        a.shapes()
    };
    if let Some(base) = (!shapes.is_empty()).then(crate::pool::title_at_hand).flatten() {
        let f = bounds::fit(base, key, &shapes);
        if f.info_grew || f.drawable_grew || f.buffer_grew {
            m.log(&format!("models: {key:016x} boxes grown before its object is made ({} grown part(s))", f.parts));
        }
        // Its shape made solid, before its first object (objects made before keep none).
        if f.drawable != 0 && !f.pieces.is_empty() {
            match collision::install(base, key, f.info, f.drawable, &f.pieces) {
                Ok(what) => m.log(&format!("models: {key:016x} collision from its shape: {what}")),
                Err("off" | "done") => {}
                Err(why) => m.log(&format!("models: {key:016x} {why}")),
            }
        }
        return f.parts > 0;
    }
    false
}

/// A stock model a map file places solid gets collision from its own parts' boxes before each of
/// its objects is made ([`bounds::stock_pieces`]): placed objects have none otherwise. A grown model
/// got its own from its shape in [`fit_model`] (never call this for one: other boxes would replace
/// its shape's), and one with collision of its own keeps it.
///
/// [`collision::install`] decides each time from what is on the model now (its bound, its
/// archetype and our flags, under the native lock): done, put on again after a reload, retried
/// after a failed maker, or refused. Only the boxes are kept here, per model, once a walk saw the
/// whole model or found it past a fixed limit: a stock model's own boxes and part counts don't
/// change (a bounded walk; nothing is sampled or built on the game's thread). A walk that found
/// parts not read yet is kept a while too ([`Retry`]), so more of the model's objects reuse its
/// whole box instead of walking it again. Each outcome is logged when it differs from the model's
/// last one.
pub(crate) fn solid_stock(m: &larp_mod_api::Mod, key: u64) {
    static BOXES: Mutex<Vec<(u64, Arc<Vec<collision::Piece>>)>> = Mutex::new(Vec::new());
    static RETRY: Mutex<Retry> = Mutex::new(Retry::new());
    static SAID: Mutex<Vec<(u64, String)>> = Mutex::new(Vec::new());
    if !collision::ON.load(Relaxed) {
        return;
    }
    let Some(base) = crate::pool::title_at_hand() else { return };
    let (info, drawable) = bounds::stock_drawable(base, key);
    if drawable == 0 {
        return;
    }
    let known = BOXES.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|b| b.0 == key).map(|b| b.1.clone());
    let pieces = match known {
        Some(p) => p,
        None => {
            let now = Instant::now();
            let waiting = RETRY.lock().unwrap_or_else(|e| e.into_inner()).waiting(key, drawable, now);
            match waiting {
                Some(p) => p,
                None => {
                    // Kept when the walk saw the whole model, or found it past a fixed limit (its
                    // whole box for good); else (parts not all in yet) its whole box is used now
                    // and for a while, then the model is walked again.
                    let (p, walk) = bounds::stock_pieces(drawable);
                    let p = Arc::new(p);
                    let mut retry = RETRY.lock().unwrap_or_else(|e| e.into_inner());
                    if walk == bounds::Walk::NotYet {
                        retry.not_yet(key, drawable, p.clone(), now);
                    } else {
                        retry.done(key);
                        if !p.is_empty() {
                            BOXES.lock().unwrap_or_else(|e| e.into_inner()).push((key, p.clone()));
                        }
                    }
                    p
                }
            }
        }
    };
    if pieces.is_empty() {
        return;
    }
    let said = match collision::install(base, key, info, drawable, &pieces) {
        Ok(what) => format!("collision from its stock boxes: {what}"),
        Err("off" | "done") => return,
        Err(why) => why.to_string(),
    };
    let mut last = SAID.lock().unwrap_or_else(|e| e.into_inner());
    match last.iter_mut().find(|l| l.0 == key) {
        Some(l) if l.1 == said => {}
        Some(l) => {
            l.1 = said.clone();
            m.log(&format!("models: {key:016x} {said}"));
        }
        None => {
            last.push((key, said.clone()));
            m.log(&format!("models: {key:016x} {said}"));
        }
    }
}

/// Stock models whose last walk found parts not read yet: their whole box (or nothing, when they
/// have none) stands in until their next walk is due, so a pass placing many of their objects
/// walks them once. The wait doubles with each walk that still finds them not ready, from
/// [`Retry::FIRST`] to [`Retry::LONGEST`]; at most [`Retry::MOST_PER_SECOND`] such walks run a
/// second over all models. A new drawable (the model loaded again) is walked at once.
struct Retry {
    models: Vec<Waiting>,
    /// When the current second of walks began, and how many ran in it.
    second: Option<(Instant, u32)>,
}

struct Waiting {
    key: u64,
    drawable: usize,
    pieces: Arc<Vec<collision::Piece>>,
    due: Instant,
    walks: u32,
}

impl Retry {
    const FIRST: Duration = Duration::from_millis(500);
    const LONGEST: Duration = Duration::from_secs(30);
    const MOST_PER_SECOND: u32 = 4;
    /// At most this many models wait at once; the one due soonest makes way.
    const MOST_MODELS: usize = 512;

    const fn new() -> Self {
        Retry { models: Vec::new(), second: None }
    }

    /// The pieces to use for `key` now without walking it, or None when it should be walked.
    fn waiting(&mut self, key: u64, drawable: usize, now: Instant) -> Option<Arc<Vec<collision::Piece>>> {
        let w = self.models.iter().find(|w| w.key == key && w.drawable == drawable)?;
        if now < w.due {
            return Some(w.pieces.clone());
        }
        // Due: walked again, unless this second's walks are spent.
        match &mut self.second {
            Some((began, n)) if now.duration_since(*began) < Duration::from_secs(1) => {
                if *n >= Self::MOST_PER_SECOND {
                    return Some(w.pieces.clone());
                }
                *n += 1;
            }
            second => *second = Some((now, 1)),
        }
        None
    }

    /// `key`'s walk found parts not read yet: `pieces` stand in until its next walk.
    fn not_yet(&mut self, key: u64, drawable: usize, pieces: Arc<Vec<collision::Piece>>, now: Instant) {
        let walks = match self.models.iter().position(|w| w.key == key) {
            Some(i) => {
                let w = self.models.swap_remove(i);
                if w.drawable == drawable { w.walks + 1 } else { 1 }
            }
            None => 1,
        };
        if self.models.len() >= Self::MOST_MODELS
            && let Some(i) = (0..self.models.len()).min_by_key(|&i| self.models[i].due)
        {
            self.models.swap_remove(i);
        }
        let wait = Self::FIRST.saturating_mul(1 << (walks - 1).min(16)).min(Self::LONGEST);
        self.models.push(Waiting { key, drawable, pieces, due: now + wait, walks });
    }

    /// `key` was walked whole (or found past a limit): it waits no more.
    fn done(&mut self, key: u64) {
        self.models.retain(|w| w.key != key);
    }
}

pub(super) fn stop() {
    UNLOADING.store(true, Release);
    // No search thread may run in this DLL after it is gone: joined, or the DLL is pinned.
    hook::join_search();
    // Nor the worker reading resources' models: nothing more is taken, and what it reads now
    // stops at the next file or part.
    JOBS.lock().unwrap_or_else(|e| e.into_inner()).clear();
    LOCAL_JOB.lock().unwrap_or_else(|e| e.into_inner()).take();
    let workers = [WORKER.lock().unwrap_or_else(|e| e.into_inner()).take(), LOCAL_WORKER.lock().unwrap_or_else(|e| e.into_inner()).take()];
    for h in workers.into_iter().flatten() {
        if let Err(h) = hook::join_within(h, std::time::Duration::from_secs(2))
            && !hook::pin_this_dll()
        {
            let _ = h.join();
        }
    }
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    // Calling stop directly consumes the page even on timeout. First detach
    // using the retryable API: the only failure for an active page is a drain
    // timeout. Never return to the unloader while this DLL is still in use.
    while off(&mut s).is_err() {
        std::thread::yield_now()
    }
    // With the callback disabled, WORK empty and all previous users drained,
    // a timeout here can only concern the permanent pass-through stub.
    let _stub_idle = hook::stop();
    slots::unhook();
    hook::forget_key_regions();
    pictures::stop();
}

/// The maker for now (no maker tool yet): `OWN_MODELS_DIR=<folder with targets.json> cargo test -p sixm
/// --lib own_models::maker -- --ignored` writes `diamond.s6mo` there, a diamond filling each listed
/// part's box, in place of every listed stock part.
#[cfg(test)]
mod maker {
    use super::format::{Corner, Part, encode};

    fn diamond(low: [f32; 3], high: [f32; 3]) -> (Vec<Corner>, Vec<[u32; 3]>) {
        let c = [(low[0] + high[0]) / 2., (low[1] + high[1]) / 2.];
        let r = 0.95 * ((high[0] - low[0]).min(high[1] - low[1])) / 2.;
        let mid = (low[2] + high[2]) / 2.;
        let ring: Vec<[f32; 3]> = (0..4)
            .map(|i| {
                let a = i as f32 * std::f32::consts::FRAC_PI_2;
                [c[0] + r * a.cos(), c[1] + r * a.sin(), mid]
            })
            .collect();
        let (top, bottom) = ([c[0], c[1], high[2]], [c[0], c[1], low[2]]);
        let mut corners = Vec::new();
        let mut triangles = Vec::new();
        for i in 0..4 {
            let (a, b) = (ring[i], ring[(i + 1) % 4]);
            for (tip, up) in [(top, true), (bottom, false)] {
                let tri = if up { [a, b, tip] } else { [b, a, tip] };
                let u = [0, 1, 2].map(|k| tri[1][k] - tri[0][k]);
                let v = [0, 1, 2].map(|k| tri[2][k] - tri[0][k]);
                let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
                let len = n.iter().map(|x| x * x).sum::<f32>().sqrt();
                let normal = n.map(|x| x / len);
                let first = corners.len() as u32;
                for position in tri {
                    corners.push(Corner { position, normal, rgba: [230, 40, 160, 255], uv: None });
                }
                triangles.push([first, first + 1, first + 2]);
            }
        }
        (corners, triangles)
    }

    #[test]
    #[ignore]
    fn make_diamond() {
        let dir = std::path::PathBuf::from(std::env::var("OWN_MODELS_DIR").expect("OWN_MODELS_DIR"));
        let (stock, _) = super::catalogue(&dir).unwrap();
        assert!(!stock.is_empty(), "no targets.json");
        let parts: Vec<Part> = stock
            .iter()
            .map(|s| {
                let (corners, triangles) = diamond(s.low, s.high);
                Part { target: s.target, corners, triangles }
            })
            .collect();
        let bytes = encode(&parts, &stock).unwrap();
        assert_eq!(super::format::decode(&bytes, &stock).unwrap(), parts);
        std::fs::write(dir.join("diamond.s6mo"), bytes).unwrap();
    }

    #[test]
    fn diamond_stays_in_its_box() {
        let (c, t) = diamond([-0.418, -0.418, 0.], [0.418, 0.418, 2.234]);
        assert_eq!((c.len(), t.len()), (24, 8));
        assert!(c.iter().all(|c| c.position.iter().zip([-0.418, -0.418, 0.]).zip([0.418, 0.418, 2.234])
            .all(|((v, lo), hi)| (lo..=hi).contains(v))));
    }
}

// The server's models: `models/*.model.json` of a running resource, checked in the server and
// again here, used while the player is in free roam unless they said `models server off`.

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Sent {
    version: u8,
    /// A model of a key of its own ([`keys`]), shaped like the template `like` until ours goes in.
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    like: Option<String>,
    parts: Vec<SentPart>,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SentPart {
    part: u16,
    lod: u8,
    low: [f32; 3],
    high: [f32; 3],
    points: (u32, String),
    triangles: (u32, String),
    corners: Vec<[f32; 6]>,
    faces: Vec<[u32; 3]>,
}

/// One model file the server sent, as parts ready for the loader, every rule of `.s6mo` applied.
fn sent(text: &str) -> Result<(Vec<(format::Part, Stock)>, Option<Own>), String> {
    let m: Sent = serde_json::from_str(text).map_err(|_| "not a model file")?;
    if m.version != 1 || !(1..=MAX_PARTS).contains(&m.parts.len()) {
        return Err("expected version 1 and 1..64 parts".into());
    }
    let hex = |k: &str| u64::from_str_radix(k.strip_prefix("0x").unwrap_or(k), 16).ok().filter(|&k| k != 0);
    let own = match (m.key.as_deref(), m.like.as_deref()) {
        (None, None) => None,
        (Some(k), Some(l)) => Some((hex(k).filter(|&key| is_keyed(key)).ok_or("a bad key")?, hex(l).ok_or("a bad template key")?)),
        _ => return Err("a key without its template, or a template without its key".into()),
    };
    let mut out = Vec::new();
    for p in m.parts {
        let target = Target { part: p.part, lod: p.lod, vertices: fp(p.points)?, indices: fp(p.triangles)? };
        let stock = Stock { target, low: p.low, high: p.high };
        let part = format::Part {
            target,
            corners: p
                .corners
                .iter()
                .map(|c| format::Corner { position: [c[0], c[1], c[2]], normal: [c[3], c[4], c[5]], rgba: [255; 4], uv: None })
                .collect(),
            triangles: p.faces,
        };
        out.push((part, stock));
    }
    let (parts, stocks): (Vec<_>, Vec<_>) = out.iter().cloned().unzip();
    format::encode(&parts, &stocks).map_err(String::from)?;
    Ok((out, own))
}

fn served(s: &State) -> String {
    if s.served.is_empty() {
        return String::new();
    }
    let parts: usize = s.served.iter().map(|(_, p)| p.len()).sum();
    let owners: Vec<_> = s.served.iter().map(|(o, _)| o.as_str()).collect();
    format!(
        "; server sent {parts} part(s) from [{}], {} model(s) of their own keys{}",
        owners.join(", "),
        keys::made(),
        if s.server_off { ", off by you" } else { "" }
    )
}

/// Uses what the server sent, unless the player's own models are on, they switched the server's
/// off, or they're not in free roam. The first resource to list a stock part wins it.
/// `false` while the server's old models couldn't be taken out yet (retry later).
fn refresh(m: &larp_mod_api::Mod, s: &mut State) -> bool {
    s.registration.cancel();
    if (s.active.is_some() && !s.from_server) || s.observing {
        return true;
    }
    if s.from_server && off(s).is_err() {
        m.log("models: stop pending");
        return false;
    }
    if s.served.is_empty() || s.server_off || !allowed(m) {
        return true;
    }
    s.registration.stage = Some(key_stage::Stage::new(s.served.clone()));
    BUSY.store(true, Release);
    true
}

fn after_shape_hook<E>(
    install: impl FnOnce() -> Result<(), E>,
    register: impl FnOnce(),
) -> Result<(), E> {
    install()?;
    register();
    Ok(())
}

#[cfg(test)]
#[test]
fn refused_shape_hook_never_starts_key_registration() {
    let called = std::cell::Cell::new(false);
    assert_eq!(
        after_shape_hook(|| Err("shape hook refused"), || called.set(true)),
        Err("shape hook refused"),
    );
    assert!(!called.get());
    assert_eq!(
        after_shape_hook(|| Ok::<(), &str>(()), || called.set(true)),
        Ok(()),
    );
    assert!(called.get());
}

/// A resource started: take its declared model files (path, text), if any. At most
/// `MAX_MODEL_PARTS` parts per resource; a file that would pass that is left out whole.
/// Read and planned by a worker thread, never on the game's: a large model takes a while. The
/// tick takes the result up ([`take_ready`]) unless the resource changed or stopped meanwhile.
pub(crate) fn serve(m: &larp_mod_api::Mod, owner: &str, files: &[(&String, &String)],
    bundle: &std::collections::BTreeMap<String, String>) {
    if UNLOADING.load(Acquire) {
        return;
    }
    let (n, taken) = ask(owner, !files.is_empty());
    {
        let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
        s.reading.remove(owner);
        if taken { s.reading.insert(owner.to_owned(), n); }
    }
    let owner = owner.to_owned();
    let mut jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    // Nothing to read (most resources): done here, no copy, no thread. A full queue: this one is
    // refused aloud, its earlier models go, and a restart of it tries again.
    let done = |said: Vec<String>| {
        READY.lock().unwrap_or_else(|e| e.into_inner()).push((owner.clone(), n, Vec::new(), said, Default::default()));
        result_ready();
    };
    if files.is_empty() || !taken {
        unqueue(&mut jobs, Some(&owner));
        drop(jobs);
        let most = sixm_script::content::MAX_MODEL_RESOURCES;
        done(if files.is_empty() { Vec::new() } else { vec![format!("models: [{owner}] not used: {most} running resources have models already")] });
        return;
    }
    let mut input: Vec<_> = files.iter().map(|(p, t)| ((*p).clone(), (*t).clone())).collect();
    let mut bytes = 0usize;
    for (p, _) in files {
        let path = sixm_script::model_picture::sidecar_for(p);
        if let Some(text) = bundle.get(&path) {
            if text.len() <= sixm_script::model_picture::MAX_SIDECAR_BYTES && bytes + text.len() <= MAX_BYTES {
                bytes += text.len();
                input.push((path, text.clone()));
            } else {
                m.log(&format!("models: [{owner}] {p}: picture is over the bundle limit"));
            }
        }
    }
    let job = (owner.clone(), n, input);
    if enqueue(&mut jobs, job).is_err() {
        drop(jobs);
        done(vec![format!("models: [{owner}] not used: {MOST_JOBS} resources' models are being read already; restart it to try again")]);
        return;
    }
    let start = !RUNNING.swap(true, AcqRel);
    drop(jobs);
    if !start {
        return;
    }
    let mut worker = WORKER.lock().unwrap_or_else(|e| e.into_inner());
    // The last worker said it's done: it ends now.
    if let Some(h) = worker.take() {
        let _ = h.join();
    }
    match std::thread::Builder::new().name("sixm-models".into()).spawn(work) {
        Ok(h) => *worker = Some(h),
        Err(_) => {
            // Settle every job admitted while this worker was starting.
            let mut jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
            let mut ready = READY.lock().unwrap_or_else(|e| e.into_inner());
            for (owner, n, _) in jobs.drain(..) {
                let why = format!("models: [{owner}] can't read models (no worker thread)");
                ready.push((owner, n, Vec::new(), vec![why], Default::default()));
            }
            RUNNING.store(false, Release);
            result_ready();
        }
    }
}

/// A resource stopped (`None`: the player left the server): its models are no longer used.
pub(crate) fn release(owner: Option<&str>) {
    // Anything still being read for it is dropped when it's ready, and its wait now.
    retire(owner);
    unqueue(&mut JOBS.lock().unwrap_or_else(|e| e.into_inner()), owner);
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    s.reading.retain(|o, _| owner.is_some_and(|w| w != o));
    s.declared_keys.retain(|o, _| owner.is_some_and(|w| w != o));
    let before = s.served.len();
    s.served.retain(|(o, _)| owner.is_some_and(|w| w != o));
    if s.served.len() != before {
        // The next tick takes them out of the loader.
        s.stuck = false;
        DIRTY.store(true, Release);
        BUSY.store(true, Release);
    }
}
static DIRTY: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
mod sent_tests {
    const SHA: &str = "4505b9a7a2643c1d017b13a71b1fdec6a2c374cb7f70a3795dc7a8e48cd8c9f2";
    pub(super) fn data() -> String {
        format!(r#"{{"version":1,"parts":[{{"part":0,"lod":0,"low":[-1,-1,0],"high":[1,1,2],
            "points":[2400,"{SHA}"],"triangles":[672,"{SHA}"],
            "corners":[[0,0,0,0,0,1],[1,0,0,0,0,1],[0,1,2,0,0,1]],"faces":[[0,1,2]]}}]}}"#)
    }
    #[test]
    fn worker_keeps_exactly_4096_parts_in_a_city_pack() {
        let files: Vec<_> = (0..=4096).map(|i| (format!("models/{i}.model.json"), data())).collect();
        let (parts, said) = super::read_served("city", &files, &|| true).unwrap();
        assert_eq!(parts.len(), 4096);
        assert_eq!(said.len(), 1);
        assert!(said[0].contains("more than 4096 parts"));
    }

    #[test]
    fn a_shared_part_goes_by_name_whatever_order_the_work_ends_in() {
        let parts = || super::sent(&data()).unwrap().0.into_iter().map(|(p, st)| { let plan = super::grow::plan(&p); (p, st, plan, None, None) }).collect::<Vec<_>>();
        let order = |first: &str, second: &str| {
            let mut served = Vec::new();
            super::place(&mut served, first.to_owned(), parts());
            super::place(&mut served, second.to_owned(), parts());
            served.iter().map(|(o, _)| o.clone()).collect::<Vec<_>>()
        };
        // Both change the same stock part: the first in `served` has it (refresh), "alpha" here
        // in every game, whichever worker finished first.
        assert_eq!(order("beta", "alpha"), ["alpha", "beta"]);
        assert_eq!(order("alpha", "beta"), ["alpha", "beta"]);
        // Read again (restarted): still by name; nothing read takes it out.
        let mut served = Vec::new();
        for o in ["gamma", "alpha", "beta", "alpha"] {
            super::place(&mut served, o.to_owned(), parts());
        }
        super::place(&mut served, "beta".to_owned(), Vec::new());
        assert_eq!(served.iter().map(|(o, _)| o.as_str()).collect::<Vec<_>>(), ["alpha", "gamma"]);
    }

    #[test]
    fn a_full_queue_refuses_the_newcomer_and_stops_free_their_room() {
        let job = |o: &str| (o.to_owned(), 1, Vec::new());
        let mut q = std::collections::VecDeque::new();
        for i in 0..super::MOST_JOBS {
            assert!(super::enqueue(&mut q, job(&format!("r{i}"))).is_ok());
        }
        // Full: the newcomer comes back, nobody waiting is dropped.
        assert_eq!(super::enqueue(&mut q, job("late")).map_err(|j| j.0), Err("late".to_owned()));
        assert_eq!((q.len(), q[0].0.as_str()), (super::MOST_JOBS, "r0"));
        // A restart of one waiting takes its place, not a new one.
        let mut newer = job("r5");
        newer.1 = 2;
        assert!(super::enqueue(&mut q, newer).is_ok());
        assert_eq!((q.len(), q[5].1), (super::MOST_JOBS, 2));
        // A stop frees its room at once; then the newcomer fits.
        super::unqueue(&mut q, Some("r7"));
        assert_eq!(q.len(), super::MOST_JOBS - 1);
        assert!(super::enqueue(&mut q, job("late")).is_ok());
        super::unqueue(&mut q, None);
        assert!(q.is_empty());
    }

    #[test]
    fn a_result_that_lands_while_the_last_resource_stops_is_still_taken() {
        // The tick drained the queue; a worker's result lands; then the last resource stops,
        // and its `off` clears the installed-model activity.
        super::result_ready();
        super::BUSY.store(false, std::sync::atomic::Ordering::Release);
        assert!(super::wants_tick(), "the result still wakes the tick");
        assert!(super::begin_tick(), "and the tick sees it waits");
        assert!(super::BUSY.load(std::sync::atomic::Ordering::Acquire), "taken results keep the tick going");
    }

    #[test]
    fn a_newer_models_on_never_waits_for_the_one_being_read() {
        // A request is left for the running worker, never joined on the command path.
        let dir = std::env::temp_dir().join("sixm-own-models-coalesce-test");
        let _ = std::fs::create_dir_all(&dir);
        super::LOCAL_RUNNING.store(true, std::sync::atomic::Ordering::Release);
        let t = std::time::Instant::now();
        super::plan_local(dir.clone()).unwrap();
        super::plan_local(dir.clone()).unwrap();
        assert!(t.elapsed() < std::time::Duration::from_millis(500));
        let (_, n) = super::LOCAL_JOB.lock().unwrap().take().expect("the latest waits");
        assert_eq!(n, super::LOCAL_WANTED.load(std::sync::atomic::Ordering::Acquire), "only the latest is kept");
        super::LOCAL_RUNNING.store(false, std::sync::atomic::Ordering::Release);
    }

    #[test]
    fn which_resources_models_are_taken_goes_by_starts_and_stops_only() {
        let most = sixm_script::content::MAX_MODEL_RESOURCES;
        let mut asks = Vec::new();
        for i in 0..most {
            assert!(super::ask_in(&mut asks, &format!("r{i}"), true, i as u64));
        }
        // Resources without models never count, and are never refused.
        assert!(!super::ask_in(&mut asks, "plain", false, 100));
        // One more with models: refused, in every game alike.
        assert!(!super::ask_in(&mut asks, "late", true, 101));
        // A restart of one taken keeps its place.
        assert!(super::ask_in(&mut asks, "r3", true, 102));
        // One stops: the next start of the refused one is taken.
        asks.retain(|(o, _, _)| o != "r7");
        assert!(super::ask_in(&mut asks, "late", true, 103));
        assert_eq!(asks.iter().filter(|(_, _, m)| *m).count(), most);
    }

    #[test]
    fn work_a_newer_ask_replaced_stops() {
        let (first, _) = super::ask("own-models-test", true);
        assert!(super::current("own-models-test", first));
        let (second, _) = super::ask("own-models-test", true);
        assert!(!super::current("own-models-test", first) && super::current("own-models-test", second));
        let files = vec![("a.model.json".to_owned(), data()), ("b.model.json".to_owned(), data())];
        // Replaced before it starts, or between files: nothing comes of it.
        assert!(super::read_served("own-models-test", &files, &|| super::current("own-models-test", first)).is_none());
        let asked = std::cell::Cell::new(0);
        let live = || { asked.set(asked.get() + 1); asked.get() < 3 };
        assert!(super::read_served("own-models-test", &files, &live).is_none(), "stopped at the second file");
        assert_eq!(asked.get(), 3);
        let (parts, said) = super::read_served("own-models-test", &files, &|| true).unwrap();
        assert_eq!((parts.len(), said.len()), (2, 0));
        // A stop retires it: nothing read for it is taken up, and the table keeps nothing of it.
        super::retire(Some("own-models-test"));
        assert!(!super::current("own-models-test", second));
        assert!(!super::ASKS.lock().unwrap().iter().any(|(o, _, _)| o == "own-models-test"));
    }

    #[test]
    fn server_files_meet_the_loader_rules() {
        let (parts, own) = super::sent(&data()).unwrap();
        assert_eq!((parts.len(), own), (1, None));
        let keyed = data().replacen("\"version\":1,", "\"version\":1,\"key\":\"0x5a5a000000000001\",\"like\":\"0x441b6c555b268ee6\",", 1);
        assert_eq!(super::sent(&keyed).unwrap().1, Some((0x5a5a_0000_0000_0001, 0x441b_6c55_5b26_8ee6)));
        for half in ["\"key\":\"0x5a5a000000000001\",", "\"like\":\"0x441b6c555b268ee6\","] {
            assert!(super::sent(&keyed.replacen(half, "", 1)).is_err(), "{half}");
        }
        assert!(super::sent(&keyed.replacen("0x5a5a000000000001", "0xzz", 1)).is_err());
        assert_eq!(parts[0].0.corners[2].position, [0., 1., 2.]);
        for (from, to) in [("[0,1,2,0,0,1]", "[0,1,3000,0,0,1]"), ("[[0,1,2]]", "[[0,1,5]]"), ("\"version\":1", "\"version\":2"), (SHA, "x")] {
            assert!(super::sent(&data().replacen(from, to, 1)).is_err(), "{to}");
        }
    }
}

#[cfg(test)]
mod retry_tests {
    use super::{Duration, Instant, Retry, collision::Piece};
    use std::sync::Arc;

    fn boxes() -> Arc<Vec<Piece>> {
        Arc::new(vec![Piece { low: [-1.; 3], high: [1.; 3] }])
    }

    #[test]
    fn a_model_not_ready_reuses_its_box_until_its_walk_is_due() {
        let (mut r, t) = (Retry::new(), Instant::now());
        assert!(r.waiting(1, 0x100, t).is_none(), "never walked: walk it");
        r.not_yet(1, 0x100, boxes(), t);
        // Four asks in the same pass, and more before it is due: none walks.
        for ms in [0, 0, 0, 0, 100, 499] {
            assert_eq!(r.waiting(1, 0x100, t + Duration::from_millis(ms)), Some(boxes()), "{ms}");
        }
        let due = t + Retry::FIRST;
        assert!(r.waiting(1, 0x100, due).is_none(), "due: walked again");
        // Still not ready: twice as long, then longer, never past LONGEST.
        r.not_yet(1, 0x100, boxes(), due);
        assert!(r.waiting(1, 0x100, due + Retry::FIRST).is_some());
        assert!(r.waiting(1, 0x100, due + Retry::FIRST * 2).is_none());
        let mut at = due;
        for _ in 0..20 {
            r.not_yet(1, 0x100, boxes(), at);
            at += Retry::LONGEST;
            assert!(r.waiting(1, 0x100, at).is_none(), "never waits past LONGEST");
        }
    }

    #[test]
    fn a_model_read_whole_later_waits_no_more_and_a_reload_walks_at_once() {
        let (mut r, t) = (Retry::new(), Instant::now());
        r.not_yet(1, 0x100, boxes(), t);
        assert!(r.waiting(1, 0x200, t).is_none(), "loaded again at another address: walk it");
        r.not_yet(1, 0x200, boxes(), t);
        assert_eq!(r.models[0].walks, 1, "a new drawable starts over");
        r.done(1);
        assert!(r.waiting(1, 0x200, t).is_none());
        assert!(r.models.is_empty());
    }

    #[test]
    fn nothing_to_stand_in_is_kept_too() {
        let (mut r, t) = (Retry::new(), Instant::now());
        r.not_yet(1, 0x100, Arc::new(Vec::new()), t);
        assert_eq!(r.waiting(1, 0x100, t).map(|p| p.len()), Some(0), "no box yet: skipped, not walked");
    }

    #[test]
    fn walks_again_are_budgeted_over_all_models() {
        let (mut r, t) = (Retry::new(), Instant::now());
        for key in 0..10 {
            r.not_yet(key, 0x100, boxes(), t);
        }
        let due = t + Retry::FIRST;
        let walked = (0..10).filter(|&k| r.waiting(k, 0x100, due).is_none()).count();
        assert_eq!(walked as u32, Retry::MOST_PER_SECOND);
        // The others reuse their box, and walk in the next second.
        assert!(r.waiting(9, 0x100, due).is_some());
        assert!(r.waiting(9, 0x100, due + Duration::from_secs(1)).is_none());
    }

    #[test]
    fn at_most_so_many_models_wait() {
        let (mut r, t) = (Retry::new(), Instant::now());
        for key in 0..Retry::MOST_MODELS as u64 + 10 {
            r.not_yet(key, 0x100, boxes(), t + Duration::from_millis(key));
        }
        assert_eq!(r.models.len(), Retry::MOST_MODELS);
        assert!(r.models.iter().all(|w| w.key >= 10), "the ones due soonest made way");
    }
}
