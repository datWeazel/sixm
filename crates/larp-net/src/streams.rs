//! Passive binary content only. No filesystem path ever goes in a request.
//!
//! What a server may send, in a resource's `stream/` folder:
//! - a texture dictionary (`.ztd`). The game reads it with its own code, so only its header can be
//!   checked here, and a file that passes every check can still crash the game;
//! - a sound (`.opus`, [`sound`]): FasterMP's own plain format. The game never reads it. FasterMP
//!   reads it with the checks in this crate, all of each file, on the server before it is offered
//!   and in the player's game before it is used.
//!
//! Game files of any other kind (models, cars, clothes, archives, sounds) are never sent: the
//! game's own parsers are not built for files from strangers. Any other file in `stream/` stays on
//! the server, a model file too: a server's models go through the resource's `models` list.
//! Sounds go only to a game that said it takes them ([`crate::world::STREAM_SOUNDS`]): any other
//! game gets the textures.
//!
//! The download is the owner's own (hash-pinned, resumable, one cache, per-server consent).
use std::{collections::{BTreeMap, BTreeSet}, fs, io::{self, Read}, path::{Path, PathBuf},
    sync::{Arc, Mutex}, time::{Duration, Instant, SystemTime}};
use ring::digest::{Context, SHA256};
use tokio::time::timeout;
use crate::{Error, tls};
mod cache;
pub mod sound;
pub use cache::{Downloads, NOT_OURS, Prompt};

/// A file that came whole, matched its hash and passed its check: ready for the game (a texture)
/// or for FasterMP (a sound).
#[derive(Clone, Debug)]
pub struct Staged {
    pub resource: String,
    /// Where the server keeps it, under its `stream/` folder.
    pub path: String,
    /// Its SHA-256 (lower-case hex), and the name it has in the cache.
    pub hash: String,
    pub file: PathBuf,
}

const COUNT: usize = 1024;
const MAX: u64 = 2_000_000_000;
/// The most one texture dictionary may take.
const ZTD_MAX: u64 = 128 << 20;
const TOTAL: u64 = 16_000_000_000;
const CHUNK: usize = 16384;
const DEADLINE: Duration = Duration::from_secs(45);

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Row { resource: String, path: String, size: u64, hash: String, required: bool }

pub fn reserved(p: &str) -> bool {
    p.split(['/', '\\']).find(|s| !s.is_empty() && *s != ".")
        .is_some_and(|s| s.trim_end_matches([' ', '.']).eq_ignore_ascii_case("stream"))
}

fn component(s: &str) -> bool {
    let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    !stem.is_empty() && !s.ends_with('.') && s.len() <= 80 &&
        s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) &&
        !matches!(stem.as_str(), "CON"|"PRN"|"AUX"|"NUL") &&
        !(stem.len()==4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit())
}

/// The kinds of file a server may send. Only a texture dictionary is given to the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Ztd,
    /// An Ogg Opus sound, [`sound`].
    Sound,
}

impl Kind {
    /// The most one file of this kind may take.
    pub fn max(self) -> u64 {
        match self {
            Kind::Ztd => ZTD_MAX,
            Kind::Sound => sound::MAX_BYTES as u64,
        }
    }
}

/// Which of FasterMP's own kinds a game takes, besides textures: from the bits it agreed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Takes {
    pub sounds: bool,
}

impl Takes {
    pub const ALL: Takes = Takes { sounds: true };
    pub const TEXTURES: Takes = Takes { sounds: false };
    /// From the bits agreed with a game.
    pub fn of(bits: u32) -> Takes {
        Takes { sounds: bits & crate::world::STREAM_SOUNDS != 0 }
    }
    pub fn takes(self, kind: Kind) -> bool {
        match kind { Kind::Ztd => true, Kind::Sound => self.sounds }
    }
    fn index(self) -> usize {
        usize::from(self.sounds)
    }
}

/// The kind of file a path names, if it is one that may be sent.
pub fn kind(p: &str) -> Option<Kind> {
    match p.to_ascii_lowercase().rsplit('.').next() {
        Some("ztd") => Some(Kind::Ztd),
        Some("opus") => Some(Kind::Sound),
        _ => None,
    }
}

fn allowed(p: &str) -> bool {
    p.len() <= 180 && p.split('/').count() <= 8 && p.split('/').all(component)
        && kind(p).is_some()
        && p.rsplit('/').next().is_some_and(|s| s.matches('.').count()==1)
}

/// The size of one section of a resource file above which it must be a whole number of blocks.
const BLOCK: u64 = 64 * 1024;
/// The versions of a texture dictionary's header that have been seen to load: `0x1F00` with the
/// system and graphics page-size nibbles (`0` and `3`).
const ZTD_VERSIONS: [u32; 1] = [0x1F03];

/// Whether a file's first 16 bytes and its length are those of a resource the game takes: the
/// `RSC8` magic, a version allowed for its type, section sizes that add up to the file's length,
/// and every section above 64 KB a whole number of 64 KB blocks (a loose file with one that is
/// not has crashed the game). Nothing past the header is read.
pub fn check_header(kind: Kind, head: &[u8], len: u64) -> Result<(), &'static str> {
    let word = |i: usize| head.get(i * 4..i * 4 + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    let (Some(magic), Some(version), Some(system), Some(graphics)) = (word(0), word(1), word(2), word(3)) else {
        return Err("shorter than a resource header");
    };
    if magic != u32::from_le_bytes(*b"RSC8") { return Err("not a resource file"); }
    match kind {
        Kind::Ztd => {
            if !ZTD_VERSIONS.contains(&version) { return Err("a header version that is not allowed"); }
            if len > ZTD_MAX { return Err("larger than a texture dictionary may be"); }
        }
        Kind::Sound => return Err("not a resource file kind"),
    }
    let (system, graphics) = ((system & 0x7FFF_FFF0) as u64, (graphics & 0xFFFF_FFF0) as u64);
    if 16 + system + graphics != len { return Err("section sizes that do not add up to the file"); }
    if [system, graphics].iter().any(|&s| s > BLOCK && s % BLOCK != 0) {
        return Err("a section above 64 KB that is not a whole number of 64 KB blocks");
    }
    Ok(())
}

/// Checks a file on disk: a texture dictionary by its header, a sound whole. The server
/// checks what it sends, and the player's game checks again what it receives before it is used: a
/// server can be modified.
pub fn check_file(path: &str, file: &Path) -> io::Result<()> {
    let kind = kind(path).ok_or_else(|| io::Error::other("not a file type that may be sent"))?;
    let mut f = fs::File::open(file)?;
    let len = f.metadata()?.len();
    if kind == Kind::Ztd {
        let mut head = [0u8; 16];
        let n = f.read(&mut head)?;
        return check_header(kind, &head[..n], len).map_err(io::Error::other);
    }
    if len > kind.max() { return Err(io::Error::other("larger than a file of its kind may be")); }
    let bytes = read_all(f, len)?;
    match kind {
        Kind::Sound => sound::check(&bytes).map(drop),
        Kind::Ztd => unreachable!(),
    }.map_err(io::Error::other)
}

/// The whole of a file of `len` bytes, refusing one that has grown since.
fn read_all(f: fs::File, len: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(len as usize);
    f.take(len + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != len { return Err(io::Error::other("a file that changed while it was read")); }
    Ok(bytes)
}

// Hashes of files the game has been given. A cache that makes room never removes one: the game
// may ask for the file again at any moment until it is restarted.
static MOUNTED: Mutex<BTreeMap<String, usize>> = Mutex::new(BTreeMap::new());

/// Marks a cached file (by its hash) as in the game's hands: the cache neither removes nor replaces it.
pub fn pin(hash: &str) {
    *MOUNTED.lock().unwrap_or_else(|e| e.into_inner()).entry(hash.to_owned()).or_default() += 1;
}

/// Lets go of one [`pin`] of this hash.
pub fn unpin(hash: &str) {
    let mut m = MOUNTED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(n) = m.get_mut(hash) {
        *n -= 1;
        if *n == 0 { m.remove(hash); }
    }
}

/// Whether a cached file is in the game's hands.
pub fn pinned(hash: &str) -> bool {
    MOUNTED.lock().unwrap_or_else(|e| e.into_inner()).contains_key(hash)
}

fn validate(rows: &[Row]) -> Result<u64, String> {
    if rows.len() > COUNT { return Err("too many stream files".into()); }
    let mut paths = BTreeSet::new();
    let mut sizes = BTreeMap::new();
    let mut total = 0;
    for r in rows {
        if !component(&r.resource) || r.resource.contains('.') || !allowed(&r.path) ||
            !paths.insert((r.resource.to_ascii_lowercase(), r.path.to_ascii_lowercase())) ||
            r.hash.len()!=64 || !r.hash.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) ||
            !(1..=MAX).contains(&r.size) || kind(&r.path).is_some_and(|k| r.size > k.max()) ||
            sizes.insert(&r.hash,r.size).is_some_and(|n| n!=r.size) {
            return Err("invalid stream catalogue".into());
        }
        total += r.size;
        if total > TOTAL { return Err("stream size limit".into()); }
    }
    Ok(total)
}

fn plain(p: &Path) -> io::Result<fs::Metadata> {
    let m = fs::symlink_metadata(p)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 { return Err(io::Error::other("reparse point")); }
    }
    if !m.is_dir() && !m.is_file() { return Err(io::Error::other("not regular")); }
    Ok(m)
}

fn digest(file: fs::File, size: u64) -> io::Result<String> {
    let mut h = Context::new(&SHA256);
    let mut bytes = [0; CHUNK];
    let mut f = file.take(size+1);
    loop {
        let n = f.read(&mut bytes)?;
        if n==0 { break; }
        h.update(&bytes[..n]);
    }
    if f.limit()!=1 { return Err(io::Error::other("wrong length")); }
    Ok(tls::hex(h.finish().as_ref()))
}

#[derive(Clone)]
struct Source { root: PathBuf, row: Row, modified: SystemTime }
impl Source {
    fn open(&self) -> io::Result<fs::File> {
        plain(&self.root)?;
        let mut p = self.root.join("stream");
        plain(&p)?;
        for c in self.row.path.split('/') { p.push(c); plain(&p)?; }
        let f = fs::File::open(p)?;
        let m = f.metadata()?;
        if !m.is_file() || m.len()!=self.row.size || m.modified()?!=self.modified {
            return Err(io::Error::other("restart resource"));
        }
        Ok(f)
    }
}

pub struct Files(Vec<Source>);
pub struct Publication(Option<Arc<Offer>>,Option<Arc<Offer>>);
pub(crate) struct Offer {
    pub json: String,
    files: Vec<Source>,
    required: bool,
    /// What a game that takes fewer kinds is offered, by [`Takes::index`] (all kinds: this one).
    narrower: [Narrower; 1],
}

enum Narrower {
    /// Every file is of a kind that game takes: it gets this offer.
    Same,
    /// It gets this one (none when no file is of a kind it takes).
    Other(Option<Arc<Offer>>),
}

impl Offer {
    fn of(files: Vec<Source>) -> Result<Option<Arc<Offer>>, String> {
        if files.is_empty() { return Ok(None); }
        let rows: Vec<_> = files.iter().map(|f| f.row.clone()).collect();
        validate(&rows)?;
        let json = serde_json::to_string(&rows).map_err(|e| e.to_string())?;
        let required = rows.iter().any(|r| r.required);
        let narrow = |takes: Takes| -> Result<Narrower, String> {
            let taken = |f: &&Source| kind(&f.row.path).is_some_and(|k| takes.takes(k));
            if files.iter().all(|f| taken(&f)) { return Ok(Narrower::Same); }
            Ok(Narrower::Other(Offer::narrow(files.iter().filter(taken).cloned().collect())?))
        };
        let narrower = [narrow(Takes::TEXTURES)?];
        Ok(Some(Arc::new(Offer { json, files, required, narrower })))
    }
    /// An offer of part of another's files, for a game that takes fewer kinds.
    fn narrow(files: Vec<Source>) -> Result<Option<Arc<Offer>>, String> {
        if files.is_empty() { return Ok(None); }
        let rows: Vec<_> = files.iter().map(|f| f.row.clone()).collect();
        let json = serde_json::to_string(&rows).map_err(|e| e.to_string())?;
        let required = rows.iter().any(|r| r.required);
        Ok(Some(Arc::new(Offer { json, files, required, narrower: [Narrower::Same] })))
    }
    /// The offer a game gets: the files of the kinds it takes.
    fn view(self: &Arc<Self>, takes: Takes) -> Option<Arc<Offer>> {
        match self.narrower.get(takes.index()) {
            Some(Narrower::Other(o)) => o.clone(),
            _ => Some(self.clone()),
        }
    }
    /// Whether `o` is this offer or one a game that takes fewer kinds gets of it.
    fn holds(self: &Arc<Self>, o: &Arc<Offer>) -> bool {
        Arc::ptr_eq(self, o) || self.narrower.iter().any(|n| matches!(n, Narrower::Other(Some(x)) if Arc::ptr_eq(x, o)))
    }
}

#[derive(Default)]
pub struct Store {
    current: Mutex<Option<Arc<Offer>>>,
    rates: Mutex<(u32,u32)>,
    global: Pace,
    active: Mutex<BTreeMap<(usize,u16),String>>,
    joining: Mutex<BTreeSet<String>>,
}
impl Store {
    pub fn scan(&self, name: &str, dir: &Path, enabled: bool, required: bool) -> Result<Files,String> {
        let old = self.current.lock().unwrap().clone();
        let mut files = Vec::new();
        let root = dir.join("stream");
        if enabled && root.try_exists().map_err(|e| e.to_string())? {
            plain(dir).map_err(|e| e.to_string())?;
            let mut todo = vec![root.clone()];
            let mut total = 0;
            let mut entries = 0;
            let mut walk = || -> io::Result<()> {
                while let Some(folder) = todo.pop() {
                    plain(&folder)?;
                    for entry in fs::read_dir(folder)? {
                        entries += 1;
                        if entries > COUNT*2 { return Err(io::Error::other("too many entries")); }
                        let p = entry?.path();
                        let part = p.strip_prefix(&root).map_err(io::Error::other)?;
                        let path = part.to_str().filter(|s| s.is_ascii()).ok_or(io::Error::other("non ASCII"))?
                            .replace(std::path::MAIN_SEPARATOR,"/");
                        let m = plain(&p)?;
                        if m.is_dir() && path.split('/').count()<8 && path.split('/').all(component) {
                            todo.push(p);
                            continue;
                        }
                        // Only the kinds above are sent. Another kind a resource has (a FiveM
                        // resource's cars, say) stays on the server and is not an error.
                        if m.is_file() && kind(&path).is_none() { continue; }
                        let size = m.len();
                        if !m.is_file() || !allowed(&path) || !(1..=MAX).contains(&size) ||
                            files.len()>=COUNT || total+size>TOTAL { return Err(io::Error::other("invalid stream file or limit")); }
                        total += size;
                        let modified = m.modified()?;
                        let mut src = Source { root: dir.into(), modified, row: Row {
                            resource: name.into(), path, required, size, hash: String::new()
                        }};
                        src.row.hash = match old.as_ref().and_then(|o| o.files.iter().find(|s|
                            s.root==dir && s.row.path==src.row.path && s.modified==modified && s.row.size==size)) {
                            Some(s) => s.row.hash.clone(),
                            None => digest(src.open()?,size)?,
                        };
                        // A file the game would be given is refused here, where the host sees why.
                        check_file(&src.row.path, &src.root.join("stream").join(&src.row.path))?;
                        files.push(src);
                    }
                }
                Ok(())
            };
            walk().map_err(|e| format!("stream: {e}"))?;
        }
        if required && files.is_empty() { return Err("missing required stream".into()); }
        Ok(Files(files))
    }

    pub fn preflight(&self, name: &str, Files(mut files): Files) -> Result<Publication,String> {
        let current = self.current.lock().unwrap().clone();
        if let Some(old) = &current {
            files.extend(old.files.iter().filter(|f| f.row.resource!=name).cloned());
        }
        files.sort_by(|a,b| (&a.row.resource,&a.row.path).cmp(&(&b.row.resource,&b.row.path)));
        let rows: Vec<_> = files.iter().map(|f| f.row.clone()).collect();
        validate(&rows)?;
        let json = serde_json::to_string(&rows).map_err(|e| e.to_string())?;
        if current.as_ref().is_some_and(|o| o.json==json &&
            o.files.iter().zip(&files).all(|(x,y)| x.modified==y.modified && x.root==y.root)) { return Ok(Publication(current.clone(),current)); }
        Ok(Publication(current,Offer::of(files)?))
    }
    pub fn publish(&self, Publication(previous,next):Publication)->Result<(),String> {
        let mut current=self.current.lock().unwrap();
        if previous.as_ref().map(Arc::as_ptr)!=current.as_ref().map(Arc::as_ptr) {
            return Err("catalogue changed during resource start".into());
        }
        *current=next;
        Ok(())
    }
    pub fn remove(&self, name: &str) {
        if let Ok(change)=self.preflight(name,Files(Vec::new())) { let _=self.publish(change); }
    }
    pub fn rates(&self, rates: (u32,u32)) { *self.rates.lock().unwrap() = rates; }
    pub fn status(&self) -> String {
        let a = self.active.lock().unwrap();
        format!("{} downloads: {}",a.len(),a.values().cloned().collect::<Vec<_>>().join(", "))
    }
    /// The offer for a game: none unless it takes files at all, then the files of the kinds it takes.
    pub(crate) fn offer(&self, capable: bool, takes: Takes) -> Option<Arc<Offer>> {
        if !capable { return None; }
        self.current.lock().unwrap().as_ref().and_then(|o| o.view(takes))
    }
    /// The catalogue as it stands, if `expected` (what the game was offered) is still part of it.
    pub(crate) fn admission(&self,expected:&Option<Arc<Offer>>, takes: Takes)
        ->Result<std::sync::MutexGuard<'_,Option<Arc<Offer>>>,String> {
        let current=self.current.lock().unwrap();
        let now = current.as_ref().and_then(|o| o.view(takes));
        if now.as_ref().map(Arc::as_ptr)!=expected.as_ref().map(Arc::as_ptr) {
            return Err("stream catalogue changed; reconnect".into());
        }
        Ok(current)
    }
    fn live(&self,o:&Arc<Offer>) -> bool {
        self.current.lock().unwrap().as_ref().is_some_and(|x| x.holds(o))
    }
}

// At most two tasks per player, 128 total. Queue only eligible peers.
// No reservation for a cancelled wait, and no I/O while holding either clock.
#[derive(Default)]
struct Pace(tokio::sync::Mutex<Option<Instant>>);
fn quantum((player,server):(u32,u32))->usize {
    CHUNK.min((player.max(1) as usize).saturating_mul(1024))
        .min((server.max(1) as usize).saturating_mul(128))
}
fn cost(n:usize,rate:u32)->Duration {
    Duration::from_secs_f64(n as f64 / (1024.0 * rate.max(1) as f64))
}
async fn reserve(peer:&Pace, global:&Pace, rates:(u32,u32), bytes:usize) {
    let mut p=peer.0.lock().await;
    if let Some(next)=*p && next>Instant::now() { tokio::time::sleep_until(next.into()).await; }
    let mut g=global.0.lock().await;
    if let Some(next)=*g && next>Instant::now() { tokio::time::sleep_until(next.into()).await; }
    let now=Instant::now();
    *p=Some(now+cost(bytes,rates.0));
    *g=Some(now+cost(bytes,rates.1));
}

pub(crate) struct Serving(tokio::task::JoinHandle<()>);
impl Drop for Serving { fn drop(&mut self) { self.0.abort(); } }
struct Joining(Arc<Store>,String);
impl Drop for Joining { fn drop(&mut self) { self.0.joining.lock().unwrap().remove(&self.1); } }
struct Active(Arc<Store>,(usize,u16));
impl Drop for Active { fn drop(&mut self) { self.0.active.lock().unwrap().remove(&self.1); } }

impl Store {
    pub(crate) async fn begin(self:&Arc<Self>, conn:&quinn::Connection, recv:&mut quinn::RecvStream,
        offer:Arc<Offer>, key:&str) -> Result<Serving,Error> {
        let busy = || Error::Refused("stream session unavailable".into());
        let _joining = if offer.required {
            let mut j = self.joining.lock().unwrap();
            if j.len()>=32 || !j.insert(key.into()) { return Err(busy()); }
            Some(Joining(self.clone(),key.into()))
        } else { None };
        let (store,c,o) = (self.clone(),conn.clone(),offer.clone());
        let label = key.chars().take(12).collect::<String>();
        let serving = Serving(tokio::spawn(async move {
            let peer = Arc::new(Pace::default());
            let mut jobs = tokio::task::JoinSet::new();
            for _ in 0..o.files.len() {
                if jobs.len()>=2 { let _=jobs.join_next().await; }
                let Ok((mut send,mut request)) = c.accept_bi().await else { break };
                let (store,o,peer,label,id) = (store.clone(),o.clone(),peer.clone(),label.clone(),c.stable_id());
                jobs.spawn(async move {
                    let _ = send.set_priority(-2);
                    let Ok(Ok(buf)) = timeout(DEADLINE,request.read_to_end(10)).await else { return };
                    if buf.len()!=10 || !store.live(&o) { return; }
                    let i = u16::from_be_bytes([buf[0],buf[1]]);
                    let mut at = u64::from_be_bytes(buf[2..].try_into().unwrap());
                    let Some(s) = o.files.get(i as usize).cloned() else { return };
                    let size = s.row.size;
                    if at>=size { return; }
                    {
                        let mut a=store.active.lock().unwrap();
                        if a.len()>=128 || a.contains_key(&(id,i)) { return; }
                        a.insert((id,i),format!("{label} {}/{}",s.row.resource,s.row.path));
                    }
                    let _active = Active(store.clone(),(id,i));
                    let Ok(Ok(mut f)) = tokio::task::spawn_blocking(move || {
                        use std::io::Seek;
                        let mut f=s.open()?;
                        f.seek(io::SeekFrom::Start(at))?;
                        Ok::<_,io::Error>(f)
                    }).await else { return };
                    let mut buf=vec![0;CHUNK];
                    while at<size {
                        let rates = *store.rates.lock().unwrap();
                        let n = quantum(rates).min((size-at) as usize);
                        reserve(&peer,&store.global,rates,n).await;
                        if !store.live(&o) { return; }
                        let Ok(Ok(pair))=tokio::task::spawn_blocking(move || {
                            f.read_exact(&mut buf[..n])?;
                            Ok::<_,io::Error>((f,buf))
                        }).await else { return };
                        (f,buf)=pair;
                        if !matches!(timeout(DEADLINE,send.write_all(&buf[..n])).await,Ok(Ok(()))) { return; }
                        at+=n as u64;
                    }
                    if send.finish().is_ok() { let _=timeout(DEADLINE,send.stopped()).await; }
                });
            }
            while jobs.join_next().await.is_some() {}
        }));
        if offer.required {
            let mut ready=[0];
            if !matches!(timeout(Duration::from_secs(86400),recv.read_exact(&mut ready)).await,Ok(Ok(())))
                || ready!=[1] { return Err(busy()); }
        }
        Ok(serving)
    }
}

#[cfg(test)]
mod checks {
    use super::*;
    #[test]
    fn data_only_and_bounded() {
        for bad in ["../a.ztd","/a.ztd","x\\a.ztd","con.ztd","a.exe","a.lua.ztd","x:y.ztd","a//b.ztd","a/b/c/d/e/f/g/h/i.ztd","a.ztd.zdr","a.ztd."] {
            assert!(!allowed(bad), "{bad}");
        }
        for ok in ["a.ztd","A.ZTD","liveries/one.ztd","a/b/c/d/e/f/g/h.ztd","music/intro.opus"] {
            assert!(allowed(ok), "{ok}");
        }
        let mut r=Row { resource:"map".into(),path:"data/one.ztd".into(),size:ZTD_MAX,
            hash:"0".repeat(64), required:false };
        assert!(validate(&[r.clone()]).is_ok());
        assert!(validate(&vec![r.clone();COUNT+1]).is_err());
        r.size+=1;
        assert!(validate(&[r.clone()]).is_err(), "over what a texture dictionary may be");
        r.path="music/a.opus".into();
        r.size=Kind::Sound.max();
        assert!(validate(&[r.clone()]).is_ok());
        r.size=Kind::Sound.max()+1;
        assert!(validate(&[r.clone()]).is_err(), "over what a sound may be");
        // A model file goes through the resource's `models` list, never `stream/`.
        r.path="a.s6mo".into();
        r.size=10;
        assert!(validate(&[r]).is_err(), "a model file");
    }
    #[test]
    fn no_game_file_but_a_texture_dictionary_may_be_sent() {
        // The game's models, fragments, clothes, sounds, archives, data files and scripts are not
        // sent by this: the game's own code would read them.
        for other in ["a.ydr","a.yft","a.ytd","a.zft","a.zdr","a.zdd","a.ztyp","a.rpf","a.meta","a.xml","a.lua","a.luau","a.dll","a.asi","a.exe","a.ztd.exe","a.ztd.zdr","a.awc","a.zawc","a.ogg","a.wav","a.mp3","a.opus.zdr","a.s6mo","a.s6mo.exe","a"] {
            assert!(!allowed(other), "{other}");
        }
        assert_eq!(kind("x/y.ZTD"), Some(Kind::Ztd));
        assert_eq!(kind("x/y.zdr"), None);
        assert_eq!(kind("x/y.S6MO"), None);
        assert_eq!(kind("x/y.opus"), Some(Kind::Sound));
    }
    #[test]
    fn a_sound_is_checked_whole_on_disk() {
        let dir = std::env::temp_dir().join(format!("sixm-stream-whole-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let sound = sound::tests::tone(1, 0.2);
        for (name, bytes) in [("a.opus", &sound)] {
            let at = dir.join(name);
            fs::write(&at, bytes).unwrap();
            assert!(check_file(name, &at).is_ok(), "{name}");
            // A byte changed past any header: found, because the whole file is read.
            let mut bad = bytes.clone();
            let last = bad.len() - 2;
            bad[last] ^= 0xFF;
            fs::write(&at, &bad).unwrap();
            assert!(check_file(name, &at).is_err(), "{name} changed");
        }
        // The name decides what the bytes must be.
        let at = dir.join("swap");
        fs::write(&at, b"not a sound").unwrap();
        assert!(check_file("a.opus", &at).is_err());
        fs::write(&at, &sound).unwrap();
        assert!(check_file("a.s6mo", &at).is_err());
        assert!(check_file("a.ztd", &at).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn an_older_game_is_offered_the_textures_alone() {
        let src = |path: &str| Source { root: PathBuf::from("r"), modified: SystemTime::UNIX_EPOCH,
            row: Row { resource: "res".into(), path: path.into(), size: 10, hash: "0".repeat(64), required: true } };
        let rows = |o: &Option<Arc<Offer>>| o.as_ref().map(|o| o.files.iter().map(|f| f.row.path.clone()).collect::<Vec<_>>());
        let store = Store::default();
        let publish = |files: Vec<Source>| {
            let p = store.preflight("res", Files(files)).unwrap();
            store.publish(p).unwrap();
        };
        publish(vec![src("a.ztd"), src("c.opus")]);
        let (new, old) = (store.offer(true, Takes::ALL), store.offer(true, Takes::TEXTURES));
        assert_eq!(rows(&new).unwrap(), ["a.ztd", "c.opus"]);
        assert_eq!(rows(&old).unwrap(), ["a.ztd"]);
        assert!(old.as_ref().unwrap().json.contains("a.ztd") && !old.as_ref().unwrap().json.contains("opus"));
        // Each is admitted against what it was offered, and both are live.
        assert!(store.admission(&new, Takes::ALL).is_ok() && store.admission(&old, Takes::TEXTURES).is_ok());
        assert!(store.admission(&new, Takes::TEXTURES).is_err() && store.admission(&old, Takes::ALL).is_err());
        assert!(store.live(new.as_ref().unwrap()) && store.live(old.as_ref().unwrap()));
        // Sounds alone: an older game gets no offer and joins as before.
        publish(vec![src("c.opus")]);
        assert!(store.offer(true, Takes::TEXTURES).is_none());
        assert!(store.admission(&None, Takes::TEXTURES).is_ok());
        assert!(!store.live(old.as_ref().unwrap()), "an earlier catalogue is over");
        // Textures alone: both get the same offer.
        publish(vec![src("a.ztd")]);
        assert!(Arc::ptr_eq(&store.offer(true, Takes::TEXTURES).unwrap(), &store.offer(true, Takes::ALL).unwrap()));
    }
    /// The header of a resource file of 16 bytes: made up here, from the sizes alone.
    fn header(version: u32, system: u32, graphics: u32) -> [u8; 16] {
        let mut h = [0; 16];
        h[..4].copy_from_slice(b"RSC8");
        h[4..8].copy_from_slice(&version.to_le_bytes());
        h[8..12].copy_from_slice(&system.to_le_bytes());
        h[12..].copy_from_slice(&graphics.to_le_bytes());
        h
    }
    #[test]
    fn a_header_that_adds_up_is_accepted() {
        // Both sections whole 64 KB blocks, and one under a block of any size.
        assert!(check_header(Kind::Ztd, &header(0x1F03, 0x3_0000, 0x52_0003), 16 + 0x3_0000 + 0x52_0000).is_ok());
        assert!(check_header(Kind::Ztd, &header(0x1F03, 0xB10, 0x15_0003), 16 + 0xB10 + 0x15_0000).is_ok(), "a section under 64 KB, any size");
        assert!(check_header(Kind::Ztd, &header(0x1F03, 0x1_0000, 0x1_0003), 16 + 0x1_0000 + 0x1_0000).is_ok(), "exactly 64 KB");
        assert!(check_header(Kind::Ztd, &header(0x1F03, 0x10, 0x3), 16 + 0x10).is_ok());
    }
    #[test]
    fn a_section_above_64_kb_is_a_whole_number_of_blocks() {
        // A body whose graphics section was 0x149C00 crashed the game; padded to 0x150000 it drew.
        assert!(check_header(Kind::Ztd, &header(0x1F03, 0xB10, 0x14_9C03), 16 + 0xB10 + 0x14_9C00).is_err());
        assert!(check_header(Kind::Ztd, &header(0x1F03, 0xB10, 0x15_0003), 16 + 0xB10 + 0x15_0000).is_ok());
        assert!(check_header(Kind::Ztd, &header(0x1F03, 0x2_EEF0, 0x15_0003), 16 + 0x2_EEF0 + 0x15_0000).is_err(), "the system section as well");
        assert!(check_header(Kind::Ztd, &header(0x1F03, 0x1_0010, 0x1_0003), 16 + 0x1_0010 + 0x1_0000).is_err(), "just over one block");
    }
    #[test]
    fn a_header_that_does_not_add_up_is_refused() {
        let good = header(0x1F03, 0x3_0000, 0x52_0003);
        let len = 16 + 0x3_0000 + 0x52_0000;
        assert!(check_header(Kind::Ztd, &good, len).is_ok());
        assert!(check_header(Kind::Ztd, &good, len + 1).is_err(), "a byte too many");
        assert!(check_header(Kind::Ztd, &good, len - 1).is_err(), "a byte too few: a partial file");
        let mut bad = good;
        bad[0] = b'r';
        assert!(check_header(Kind::Ztd, &bad, len).is_err(), "the magic");
        assert!(check_header(Kind::Ztd, &good[..15], len).is_err(), "shorter than a header");
        assert!(check_header(Kind::Ztd, &[], 0).is_err());
        for version in [0, 3, 0x1F00, 0x1F13, 0x2003, 0x1F03_0000, u32::MAX] {
            assert!(check_header(Kind::Ztd, &header(version, 0x3_0000, 0x52_0003), len).is_err(), "version {version:#x}");
        }
        // The flag bits of the sizes are not sizes.
        assert!(check_header(Kind::Ztd, &header(0x1F03, 0x8003_0000, 0x52_0003), len).is_ok(), "the top bit of the system word is a flag");
        assert!(check_header(Kind::Ztd, &header(0x1F03, 0x3_0000, 0xF052_0003), len).is_err());
        // Over what a texture dictionary may be, even when it adds up.
        let big = ZTD_MAX + BLOCK;
        let graphics = (big - 16 - 0x3_0000) as u32;
        assert!(check_header(Kind::Ztd, &header(0x1F03, 0x3_0000, graphics | 3), big).is_err());
    }
    #[test]
    fn a_file_is_checked_by_its_header_on_disk() {
        let dir = std::env::temp_dir().join(format!("sixm-stream-head-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut bytes = header(0x1F03, 0x1_0000, 0x1_0003).to_vec();
        bytes.resize(16 + 0x2_0000, 0);
        let good = dir.join("good.ztd");
        fs::write(&good, &bytes).unwrap();
        assert!(check_file("good.ztd", &good).is_ok());
        bytes.push(0);
        let long = dir.join("long.ztd");
        fs::write(&long, &bytes).unwrap();
        assert!(check_file("long.ztd", &long).is_err());
        assert!(check_file("good.zdr", &good).is_err(), "the name decides what it must be");
        fs::write(dir.join("empty.ztd"), []).unwrap();
        assert!(check_file("empty.ztd", &dir.join("empty.ztd")).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn a_pinned_file_stays_pinned_until_every_pin_is_let_go() {
        let hash = "e".repeat(64);
        assert!(!pinned(&hash));
        pin(&hash);
        pin(&hash);
        unpin(&hash);
        assert!(pinned(&hash));
        unpin(&hash);
        assert!(!pinned(&hash));
        unpin(&hash);
        assert!(!pinned(&hash), "letting go of what is not held changes nothing");
    }
    #[test]
    fn old_peers_get_nothing_even_if_required() {
        let store=Store::default();
        *store.current.lock().unwrap()=Some(Arc::new(Offer {json:"[]".into(),files:vec![],required:true,narrower:[Narrower::Same]}));
        assert!(store.offer(false, Takes::ALL).is_none());
        assert!(store.offer(true, Takes::TEXTURES).is_some());
        assert!(store.admission(&None, Takes::TEXTURES).is_err());
        let snapshot=store.offer(true, Takes::TEXTURES);
        assert!(store.admission(&snapshot, Takes::TEXTURES).is_ok());
        *store.current.lock().unwrap()=None;
        assert!(store.admission(&snapshot, Takes::TEXTURES).is_err());
    }
    #[test]
    fn slow_reader_budget_stays_below_timeout() {
        for rates in [(1,1),(1,512),(512,1),(512,4096)] {
            let n=quantum(rates);
            let wait=cost(n,rates.0)+128*cost(n,rates.1);
            assert!(wait*2<DEADLINE);
        }
    }

    #[tokio::test]
    async fn a_pending_peer_does_not_claim_global_credit() {
        let (peer,global)=(Pace::default(),Pace::default());
        *peer.0.lock().await=Some(Instant::now()+Duration::from_secs(10));
        assert!(timeout(Duration::from_millis(10),reserve(&peer,&global,(1,1),128)).await.is_err());
        assert!(global.0.try_lock().unwrap().is_none());
        assert!(peer.0.try_lock().is_ok());
    }
}
