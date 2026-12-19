//! One writer per cache; blocking file operations stay off the network tasks.
use super::*;
use std::{fs::{File,OpenOptions},io::Write, sync::atomic::{AtomicBool,AtomicU64,Ordering::Relaxed}};
use quinn::Connection;

#[cfg(windows)]
const LIMIT:u64=20_000_000_000;
// M15b75, the PS5 bridge (sounds alone): what `prepare` always sets aside, and 192 MB of files.
#[cfg(not(windows))]
const LIMIT:u64=2*MAX+(192<<20);
/// What a client that takes sounds alone says of a server whose required files are more than that.
pub const NOT_OURS:&str="server files: needs more than sounds";
const SPARE:u64=256_000_000;

#[cfg(windows)]
fn free(root:&Path)->io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name="kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(dir:*const u16,available:*mut u64,total:*mut u64,free:*mut u64)->i32;
    }
    let path:Vec<u16>=root.as_os_str().encode_wide().chain([0]).collect();
    let mut bytes=0;
    // SAFETY: terminated wide path and a live output; the other outputs are optional.
    if unsafe { GetDiskFreeSpaceExW(path.as_ptr(),&mut bytes,std::ptr::null_mut(),std::ptr::null_mut()) }==0 {
        return Err(io::Error::last_os_error());
    }
    Ok(bytes)
}
#[cfg(not(windows))]
fn free(_: &Path)->io::Result<u64> { Ok(u64::MAX) } // not asked: LIMIT keeps the cache small

fn space(available:u64,needed:u64)->io::Result<()> {
    if available.saturating_sub(SPARE)<needed { return Err(io::Error::other("not enough free space")); }
    Ok(())
}
fn regular(p:&Path)->io::Result<Option<fs::Metadata>> {
    match plain(p) {
        Ok(m) if m.is_file()=>Ok(Some(m)),
        Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(None),
        _=>Err(io::Error::other("unsafe cache entry")),
    }
}

fn cache_name(s:&str)->bool {
    let h=s.strip_suffix(".part").unwrap_or(s);
    h.len()==64 && h.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn lock(root:&Path)->io::Result<File> {
    if !root.try_exists()? { fs::create_dir(root)?; }
    if !plain(root)?.is_dir() { return Err(io::Error::other("not a cache")); }
    let p=root.join(".lock");
    regular(&p)?;
    let mut o=OpenOptions::new();
    #[cfg(windows)] {
        use std::os::windows::fs::OpenOptionsExt;
        o.share_mode(0).custom_flags(0x00200000);
    }
    o.write(true).create(true).truncate(false).open(p)
}

// Never append to an existing inode. Copy the prefix from a handle after
// renaming the old file, bounding both logical occupancy and read length.
fn resume(path:&Path,size:u64,stop:&AtomicBool)->io::Result<(File,u64)> {
    let prior=path.with_extension("prior");
    let old=if let Some(m)=regular(path)? {
        if m.len()>size { fs::remove_file(path)?; None } else {
            fs::rename(path,&prior)?;
            Some((File::open(&prior)?,m.len()))
        }
    } else { None };
    let mut new=OpenOptions::new().write(true).create_new(true).open(path)?;
    let Some((old,n))=old else { return Ok((new,0)) };
    let mut old=old.take(n);
    let mut buf=[0;CHUNK];
    while old.limit()!=0 {
        if stop.load(Relaxed) {return Err(io::Error::other("cancelled"));}
        let count=old.read(&mut buf)?;
        if count==0 {return Err(io::Error::other("short prefix"));}
        new.write_all(&buf[..count])?;
    }
    drop(old);
    fs::remove_file(prior)?;
    Ok((new,n))
}

fn verify(p:&Path,r:&Row,stop:&AtomicBool)->io::Result<bool> {
    let Some(m)=regular(p)? else { return Ok(false) };
    if m.len()==r.size {
        let mut f=File::open(p)?;
        let mut h=Context::new(&SHA256);
        let mut buf=[0;CHUNK];
        let mut left=r.size;
        while left>0 {
            if stop.load(Relaxed) { return Err(io::Error::other("cancelled")); }
            let n=CHUNK.min(left as usize);
            f.read_exact(&mut buf[..n])?;
            h.update(&buf[..n]);
            left-=n as u64;
        }
        if tls::hex(h.finish().as_ref())==r.hash && f.metadata()?.len()==r.size { return Ok(true); }
    }
    // A finished file the game has been given is never taken away, even to fetch it again.
    if p.extension().is_none() && pinned(&r.hash) { return Err(io::Error::other("a file in use by the game does not match")); }
    fs::remove_file(p)?;
    Ok(false)
}

fn prepare(root:&Path,rows:&[Row])->io::Result<File> {
    let held=lock(root)?;
    let wanted:BTreeMap<_,_>=rows.iter().map(|r| (r.hash.as_str(),r.size)).collect();
    let mut reserved:u64=wanted.values().copied().sum();
    reserved+=2*MAX; // temporary prefix copies, two workers
    let mut old=Vec::new();
    for (i,entry) in fs::read_dir(root)?.enumerate() {
        if i>32768 { return Err(io::Error::other("cache entry limit")); }
        let entry=entry?;
        let name=entry.file_name();
        if name.to_str().and_then(|s|s.strip_suffix(".prior")).is_some_and(|h| h.len()==64 && cache_name(h)) {
            let prior=entry.path();
            regular(&prior)?;
            let part=prior.with_extension("part");
            if regular(&part)?.is_some() {fs::remove_file(&part)?;}
            fs::rename(prior,part)?;
            return Err(io::Error::other("prefix restored; reconnect"));
        }
        let Some(s)=name.to_str().filter(|s| cache_name(s)) else {continue};
        let p=entry.path();
        let Some(m)=regular(&p)? else {continue};
        let hash=s.strip_suffix(".part").unwrap_or(s);
        if wanted.contains_key(hash) {
            if m.len()>wanted[hash] {
                if s.ends_with(".part") || !pinned(hash) {fs::remove_file(p)?;}
                continue;
            }
            if s.ends_with(".part") && regular(&root.join(&s[..64]))?.is_some() { fs::remove_file(p)?; }
            continue;
        }
        // Making room never takes a file the game was given: the game may ask for it again until
        // it is restarted. It still counts towards the cache's size.
        if !s.ends_with(".part") && pinned(hash) {
            reserved=reserved.checked_add(m.len()).ok_or(io::Error::other("cache limit"))?;
            continue;
        }
        reserved=reserved.checked_add(m.len()).ok_or(io::Error::other("cache limit"))?;
        old.push((m.modified()?,p,m.len()));
    }
    old.sort();
    let mut needed=0u64;
    for (h,n) in wanted {
        if regular(&root.join(h))?.is_none() { needed+=n; }
    }
    let mut available=free(root)?;
    let mut count=old.len()+rows.len();
    for (_,p,n) in old {
        if reserved<=LIMIT && count<=30000 && space(available,needed).is_ok() {break;}
        fs::remove_file(&p)?;
        reserved-=n;
        count-=1;
        available=free(root)?;
    }
    space(available,needed)?;
    Ok(held)
}

/// A download waiting for the player's yes: what a browser asks them.
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Prompt {
    /// What the answer must name ([`Downloads::answer`]).
    pub code:String,
    /// Needed to join: the player can download them or leave, not join without.
    pub required:bool,
    pub files:usize,
    pub bytes:u64,
}

#[derive(Default)]
struct State {
    prompt:Option<Prompt>,
    approved:bool,
    required:bool,
    activity:Option<(Instant,u64)>,
    note:String,
    changed:bool,
    start:Option<Instant>,
    last:Option<Instant>,
    total:u64,
}

pub struct Downloads {
    root:PathBuf,
    /// M15b75: takes sounds alone, up to this many bytes, without asking (the PS5 bridge).
    sounds:Option<u64>,
    state:Mutex<State>,
    staged:Mutex<Vec<Staged>>,
    stop:AtomicBool,
    received:AtomicU64,
    reused:AtomicU64,
}
impl Downloads {
    pub fn new(root:PathBuf)->Arc<Self> {
        Self::with(root,None)
    }
    /// M15b75: for a client that plays sounds and nothing else: at most `most` bytes of them, its player asked beforehand.
    pub fn sounds(root:PathBuf,most:u64)->Arc<Self> { Self::with(root,Some(most)) }
    fn takes(&self,r:&Row)->bool { self.sounds.is_none() || kind(&r.path)==Some(Kind::Sound) }
    fn with(root:PathBuf,sounds:Option<u64>)->Arc<Self> {
        Arc::new(Self {root,sounds,state:Mutex::default(),staged:Mutex::default(),stop:AtomicBool::new(false),
            received:AtomicU64::new(0),reused:AtomicU64::new(0)})
    }
    pub fn cancel(&self) { self.stop.store(true,Relaxed); }
    /// The files that have been downloaded and checked since the last call, each named as the
    /// server named it and kept in the cache under its hash. Nothing is used without them passing
    /// every check, and none of them is ever used before the player agreed to the download.
    pub fn take_staged(&self)->Vec<Staged> { std::mem::take(&mut *self.staged.lock().unwrap()) }
    /// Refresh browser admission only during an explicit prompt or progress.
    pub fn waiting_to_join(&self)->bool {
        let mut s=self.state.lock().unwrap();
        if !s.required || self.stop.load(Relaxed) {return false;}
        let bytes=self.received.load(Relaxed)+self.reused.load(Relaxed);
        let (since,last)=s.activity.get_or_insert((Instant::now(),bytes));
        if bytes!=*last { *since=Instant::now(); *last=bytes; }
        if since.elapsed()>=Duration::from_secs(180) { self.cancel(); return false; }
        true
    }
    pub fn answer(&self,choice:&str,token:&str)->Result<(),String> {
        let mut s=self.state.lock().unwrap();
        let Some(p)=&s.prompt else {return Err("no pending download".into())};
        if token!=p.code {return Err("use the current download code".into());}
        match choice {
            "download"=>s.approved=true,
            "without" if !p.required=>self.cancel(),
            _=>return Err("required files: download or disconnect".into()),
        }
        s.prompt=None;
        Ok(())
    }
    /// The download the player is asked about now, if any.
    pub fn pending(&self)->Option<Prompt> {
        if self.stop.load(Relaxed) {return None;}
        let s=self.state.lock().unwrap();
        s.prompt.clone().filter(|_|!s.approved)
    }
    /// How far a download the player agreed to has come, while it runs.
    pub fn progress(&self)->Option<String> {
        let running=self.state.lock().unwrap().start.is_some();
        running.then(||self.status(false)).flatten()
    }
    pub fn status(&self,changes_only:bool)->Option<String> {
        let mut s=self.state.lock().unwrap();
        if changes_only && !s.changed {
            if s.start.is_none() || s.last.is_some_and(|t|t.elapsed()<Duration::from_secs(5)) {return None;}
        }
        s.last=Some(Instant::now());
        s.changed=false;
        if let Some(t)=s.start {
            let got=self.received.load(Relaxed);
            let done=got+self.reused.load(Relaxed);
            let rate=(got as f64/t.elapsed().as_secs_f64().max(0.1)) as u64;
            let eta=if rate==0 {"calculating".into()} else {format!("{}s",s.total.saturating_sub(done).div_ceil(rate))};
            return Some(format!("{done}/{} bytes, {} KiB/s, ETA {eta}. streams cancel",s.total,rate/1024));
        }
        (!s.note.is_empty()).then(||s.note.clone())
    }
    fn done(&self,note:String) {
        let mut s=self.state.lock().unwrap();
        s.start=None;
        s.required=false;
        s.prompt=None;
        s.note=note;
        s.changed=true;
    }

    async fn receive(&self,conn:&Connection,i:usize,at:u64)->io::Result<quinn::RecvStream> {
        let (mut send,recv)=conn.open_bi().await.map_err(io::Error::other)?;
        send.set_priority(-2).map_err(io::Error::other)?;
        send.write_all(&(i as u16).to_be_bytes()).await.map_err(io::Error::other)?;
        send.write_all(&at.to_be_bytes()).await.map_err(io::Error::other)?;
        send.finish().map_err(io::Error::other)?;
        Ok(recv)
    }

    async fn interruptible<T>(&self,job:impl Future<Output=io::Result<T>>)->io::Result<T> {
        let stop=async { while !self.stop.load(Relaxed) { tokio::time::sleep(Duration::from_millis(100)).await; } };
        tokio::select! {
            _=stop=>Err(io::Error::other("cancelled")),
            r=timeout(DEADLINE,job)=>r.map_err(io::Error::other)?,
        }
    }

    fn one(&self,conn:&Connection,i:usize,r:&Row)->io::Result<()> {
        let dest=self.root.join(&r.hash);
        if verify(&dest,r,&self.stop)? {
            // Touch a verified cache hit. No server-provided timestamp.
            let touched=File::options().write(true).open(dest.clone())?.set_modified(SystemTime::now());
            if cfg!(windows) {touched?;} // elsewhere only the order files are let go in
            self.reused.fetch_add(r.size,Relaxed);
            check_file(&r.path,&dest)?;
            return Ok(());
        }
        space(free(&self.root)?,r.size)?;
        let tmp=dest.with_extension("part");
        let (mut file,mut at)=resume(&tmp,r.size,&self.stop)?;
        self.reused.fetch_add(at,Relaxed);
        if at<r.size {
            tokio::runtime::Handle::current().block_on(async {
                let mut recv=self.interruptible(self.receive(conn,i,at)).await?;
                let mut buf=[0;CHUNK];
                while at<r.size {
                    let max=CHUNK.min((r.size-at) as usize);
                    let n=self.interruptible(async {recv.read(&mut buf[..max]).await.map_err(io::Error::other)}).await?
                        .ok_or(io::Error::other("interrupted"))?;
                    file.write_all(&buf[..n])?;
                    self.received.fetch_add(n as u64,Relaxed);
                    at+=n as u64;
                }
                if self.interruptible(async {recv.read(&mut buf[..1]).await.map_err(io::Error::other)}).await?.is_some() {
                    return Err(io::Error::other("long response"));
                }
                Ok::<_,io::Error>(())
            })?;
        }
        file.sync_data()?;
        drop(file);
        if !verify(&tmp,r,&self.stop)? {return Err(io::Error::other("hash mismatch"));}
        // Whole and as named: now whether it is a file the game takes. One that is not never leaves
        // the partial name, so it is never mistaken for a finished one.
        check_file(&r.path,&tmp)?;
        fs::rename(tmp,dest)
    }

    async fn transfer(self:Arc<Self>,conn:Connection,rows:Vec<Row>,required:bool)->io::Result<()> {
        let root=self.root.clone();
        let me=self.clone();
        let (held,rows)=tokio::task::spawn_blocking(move || {
            // During admission only budget mandatory files. Optional work must
            // neither consume required space nor evict verified mandatory hits.
            let wanted=rows.iter().filter(|r|me.takes(r) && (!required || r.required)).cloned().collect::<Vec<_>>();
            prepare(&root,&wanted).map(|h|(Arc::new(h),rows))
        })
            .await.map_err(io::Error::other)??;
        let mut seen=BTreeSet::new();
        let mut jobs=tokio::task::JoinSet::<io::Result<()>>::new();
        for (i,r) in rows.into_iter().enumerate() {
            if r.required!=required || !self.takes(&r) || !seen.insert(r.hash.clone()) {continue;}
            if jobs.len()>=2 {jobs.join_next().await.unwrap().map_err(io::Error::other)??;}
            if self.stop.load(Relaxed) {return Err(io::Error::other("cancelled"));}
            let (d,c,guard)=(self.clone(),conn.clone(),held.clone());
            jobs.spawn_blocking(move || {
                let _held=guard;
                d.one(&c,i,&r)
            });
        }
        while let Some(result)=jobs.join_next().await { result.map_err(io::Error::other)??; }
        Ok(())
    }

    async fn run(self:Arc<Self>,conn:Connection,rows:Vec<Row>,token:String,total:u64,required:bool)->Result<(),Error> {
        static GRANTS:Mutex<Vec<String>>=Mutex::new(Vec::new());
        if self.stop.load(Relaxed) {return Err(Error::Refused("download cancelled".into()));}
        self.received.store(0,Relaxed);
        self.reused.store(0,Relaxed);
        let group:u64=rows.iter().filter(|r|r.required==required).map(|r|r.size).sum();
        {
            let mut s=self.state.lock().unwrap();
            s.required=required;
            s.approved=false;
            s.activity=Some((Instant::now(),0));
        }
        if self.sounds.is_none() && !GRANTS.lock().unwrap().contains(&token) {
            let asked=Instant::now();
            {
                let mut s=self.state.lock().unwrap();
                let alternative=if required {"required to join"} else {"optional; Join without: streams without CODE"};
                let short=&token[..12];
                s.note=format!("This server sends files for its resources, not scripts: textures that replace the game's own and sounds its scripts play, while you are on it: {group} of {total} bytes. Download: streams download CODE | {alternative} | Leave: disconnect. CODE {short}");
                let files=rows.iter().filter(|r|r.required==required).map(|r|&r.hash).collect::<BTreeSet<_>>().len();
                s.prompt=Some(Prompt{code:token[..12].to_owned(),required,files,bytes:group});
                s.changed=true;
            }
            while !self.state.lock().unwrap().approved {
                if asked.elapsed()>=Duration::from_secs(180) || self.stop.load(Relaxed) || conn.close_reason().is_some() {
                    self.done("Download cancelled".into());
                    return Err(Error::Refused("download cancelled".into()));
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        {
            let mut s=self.state.lock().unwrap();
            s.activity=Some((Instant::now(),0));
            s.total=rows.iter().filter(|r|r.required==required && self.takes(r)).map(|r|(&r.hash,r.size)).collect::<BTreeMap<_,_>>().values().copied().sum();
            s.start=Some(Instant::now());
            s.changed=true;
        }
        let mine:Vec<Row>=rows.iter().filter(|r|r.required==required && self.takes(r)).cloned().collect();
        if let Err(e)=self.clone().transfer(conn,rows,required).await {
            self.cancel();
            self.done(format!("Download stopped: {e}"));
            return Err(Error::Refused("download failed or cancelled".into()));
        }
        if self.stop.load(Relaxed) {return Err(Error::Refused("download cancelled".into()));}
        {
            let mut grants=GRANTS.lock().unwrap();
            if grants.len()>=64 {grants.remove(0);}
            grants.push(token);
        }
        self.staged.lock().unwrap().extend(mine.into_iter().map(|r| Staged {
            file:self.root.join(&r.hash),resource:r.resource,path:r.path,hash:r.hash,
        }));
        self.done("Download verified and checked.".into());
        Ok(())
    }

    pub(crate) async fn negotiate(self:Arc<Self>,conn:&Connection,send:&mut quinn::SendStream,json:String)
        ->Result<Option<Serving>,Error> {
        let refuse=||Error::Refused("invalid stream catalogue".into());
        if json.len()>450_000 {return Err(refuse());}
        let rows:Vec<Row>=serde_json::from_str(&json).map_err(|_|refuse())?;
        let total=validate(&rows).map_err(|_|refuse())?;
        let required=rows.iter().any(|r|r.required);
        let mut optional_fits=true;
        if let Some(most)=self.sounds {
            // Never says yes to files it doesn't take.
            if rows.iter().any(|r|r.required && !self.takes(r)) {return Err(Error::Refused(NOT_OURS.into()));}
            // The required sounds alone decide the join; optional ones come only with the budget they leave.
            let bytes=|req:bool| rows.iter().filter(|r|r.required==req && self.takes(r)).map(|r|(&r.hash,r.size))
                .collect::<BTreeMap<_,_>>().values().copied().sum::<u64>();
            let need=bytes(true);
            if need>most {return Err(Error::Refused(NOT_OURS.into()));}
            optional_fits=need.saturating_add(bytes(false))<=most;
        }
        let cert=conn.peer_identity().and_then(|v|v.downcast::<Vec<rustls::pki_types::CertificateDer<'static>>>().ok())
            .ok_or_else(refuse)?;
        let peer=tls::fingerprint(cert.first().ok_or_else(refuse)?.as_ref());
        // Process-only approvals scoped to proof of this certificate key and the entire offer.
        let token=|group:&str| tls::fingerprint(format!("{peer}:{group}:{json}").as_bytes());
        if required {
            self.clone().run(conn.clone(),rows.clone(),token("required"),total,true).await?;
            send.write_all(&[1]).await.map_err(|e|Error::Io(e.to_string()))?;
        }
        if !rows.iter().any(|r| !r.required && self.takes(r)) {return Ok(None);}
        if !optional_fits {
            self.done("This server's optional sounds are too big: not downloaded.".into());
            return Ok(None);
        }
        let action=self.run(conn.clone(),rows,token("optional"),total,false);
        Ok(Some(Serving(tokio::spawn(async move {let _=action.await;}))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn required_wait_is_bounded_and_group_scoped() {
        let d=Downloads::new(PathBuf::new());
        assert!(!d.waiting_to_join());
        {
            let mut s=d.state.lock().unwrap();
            s.required=true;
            s.prompt=Some(Prompt{code:"required-code".into(),required:true,files:1,bytes:1});
        }
        assert!(d.waiting_to_join());
        assert!(d.answer("without","required-code").is_err());
        assert!(d.answer("download","optional-code").is_err());
        d.state.lock().unwrap().activity=Some((Instant::now()-Duration::from_secs(181),0));
        assert!(!d.waiting_to_join());
        assert!(d.stop.load(Relaxed));
    }
    #[test]
    fn the_prompt_is_pending_until_answered_or_cancelled() {
        let d=Downloads::new(PathBuf::new());
        assert_eq!(d.pending(),None);
        let p=Prompt{code:"abc".into(),required:false,files:2,bytes:10};
        d.state.lock().unwrap().prompt=Some(p.clone());
        assert_eq!(d.pending(),Some(p.clone()));
        assert!(d.answer("download","xyz").is_err(),"another code");
        assert_eq!(d.pending(),Some(p.clone()));
        d.answer("download","abc").unwrap();
        assert_eq!(d.pending(),None,"agreed");
        let d=Downloads::new(PathBuf::new());
        d.state.lock().unwrap().prompt=Some(p);
        d.answer("without","abc").unwrap();
        assert_eq!(d.pending(),None,"joined without");
        assert_eq!(d.progress(),None,"nothing runs");
    }
    #[test]
    fn disk_floor_and_names() {
        assert!(space(SPARE+5,6).is_err());
        assert!(space(SPARE+6,6).is_ok());
        assert!(!cache_name("example.ytd"));
        assert!(cache_name(&"a".repeat(64)));
    }
    #[test]
    fn resume_and_verify_across_servers() {
        let root=std::env::temp_dir().join(format!("sixm-stream-test-{}",std::process::id()));
        fs::create_dir(&root).unwrap();
        let mut row=Row{resource:"demo".into(),size:6,hash:tls::fingerprint(b"abcdef"),path:"a.ytd".into(),required:false};
        let path=root.join(&row.hash);
        let tmp=path.with_extension("part");
        let stop=AtomicBool::new(false);
        fs::write(&tmp,b"abc").unwrap();
        let (mut f,n)=resume(&tmp,6,&stop).unwrap();
        assert_eq!(n,3);
        f.write_all(b"def").unwrap();
        drop(f);
        assert!(verify(&tmp,&row,&stop).unwrap());
        fs::rename(tmp,&path).unwrap();
        row.resource="another".into();
        assert!(verify(&path,&row,&stop).unwrap());
        fs::write(&path,b"123456").unwrap();
        assert!(!verify(&path,&row,&stop).unwrap());
        assert!(!path.exists());
        fs::remove_dir(root).unwrap();
    }
    #[test]
    fn a_file_the_game_was_given_is_never_taken_away() {
        let root=std::env::temp_dir().join(format!("sixm-stream-pinned-{}",std::process::id()));
        fs::create_dir(&root).unwrap();
        let stop=AtomicBool::new(false);
        let given=tls::fingerprint(b"given");
        let row=Row{resource:"demo".into(),size:5,hash:given.clone(),path:"a.ztd".into(),required:false};
        let path=root.join(&given);
        fs::write(&path,b"given").unwrap();
        pin(&given);
        assert!(verify(&path,&row,&stop).unwrap(), "a match is a match");
        // The file changed under the game: said, and left as it is. Unpinned, it would be removed.
        fs::write(&path,b"other").unwrap();
        assert!(verify(&path,&row,&stop).is_err());
        assert_eq!(fs::read(&path).unwrap(),b"other");
        unpin(&given);
        assert!(!verify(&path,&row,&stop).unwrap());
        assert!(!path.exists());
        fs::remove_dir(root).unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn making_room_leaves_the_files_the_game_was_given() {
        let root=std::env::temp_dir().join(format!("sixm-stream-room-{}",std::process::id()));
        fs::create_dir(&root).unwrap();
        let (given,spare,wanted)=(tls::fingerprint(b"given room"),tls::fingerprint(b"spare room"),tls::fingerprint(b"wanted room"));
        fs::write(root.join(&given),b"in the game").unwrap();
        fs::write(root.join(&spare),b"not in the game").unwrap();
        pin(&given);
        // Asking for more room than there is takes the spare file and stops at the given one.
        let row=Row{resource:"demo".into(),size:1<<50,hash:wanted,path:"a.ztd".into(),required:false};
        assert!(prepare(&root,&[row]).is_err());
        assert!(root.join(&given).exists(),"the file the game was given stays");
        assert!(!root.join(&spare).exists(),"the other is removed to make room");
        unpin(&given);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn checked_files_are_handed_over_once() {
        let d=Downloads::new(PathBuf::new());
        assert!(d.take_staged().is_empty());
        d.staged.lock().unwrap().push(Staged{resource:"r".into(),path:"a.ztd".into(),hash:"h".into(),file:PathBuf::from("f")});
        assert_eq!(d.take_staged().len(),1);
        assert!(d.take_staged().is_empty());
    }
}
