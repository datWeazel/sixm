//! The mod's own updates: a signed manifest beside the new `sixm.dll` on the
//! latest release. Nothing is taken that the release key did not sign, or
//! that is not newer than what runs.
//!
//! `update.json` is `{"build": N, "sha256": "<of sixm.dll>"}` and
//! `update.sig` the release key's signature of those bytes, in hex.
//!
//! The DLL is tens of megabytes. Its download has no time limit of its own:
//! it stops only when the connection is silent for [`QUIET`], and a download
//! that stopped goes on from where it was at the next try. With a folder to
//! keep things in ([`Extras::keep`]) that holds across starts of the game,
//! and a finished, checked download waits there for a game that closed
//! before it was installed ([`kept`]).

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use ureq::ResponseExt;

use crate::identity::verify;

/// Where the latest release's files are.
pub const FROM: &str = "https://github.com/traidy2222/sixm/releases/latest/download";
/// The release key's public half: what signs `update.json`.
pub const RELEASE_KEY: &str = "4ff860b1fac61cad8bddc5d74929ec740df2a81506e20d71ad8309efe26e0377";
/// The largest files read.
const MOST_DLL: u64 = 64 << 20;
const MOST_TEXT: u64 = 4096;
/// The longest a small file (the manifest, the signature) may take, and the
/// longest wait for a download's first byte.
const TEXT_WITHIN: Duration = Duration::from_secs(30);
/// A download that brings nothing for this long has stopped. It is not a
/// limit on the whole download: 30 s for all of it left everyone below about
/// 7 Mbit/s without updates (the DLL was 25 MB by build 192).
const QUIET: Duration = Duration::from_secs(30);
/// How often one check goes on with a download that was cut off, while each
/// try brings more of it.
const MOST_TRIES: u32 = 8;
/// A finished download in the folder kept between starts, and the signed
/// manifest it was checked against.
const KEPT_DLL: &str = "sixm.dll";
const KEPT_MANIFEST: &str = "update.json";
const KEPT_SIG: &str = "update.sig";

#[derive(Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub build: u32,
    pub sha256: String,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let d = ring::digest::digest(&ring::digest::SHA256, bytes);
    d.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// The manifest, if `key` signed it and it is newer than `have`.
pub fn newer(
    manifest: &[u8],
    signature: &str,
    key: &str,
    have: u32,
) -> Result<Option<Manifest>, String> {
    if !verify(key, manifest, signature.trim()) {
        return Err("the update is not signed with the release key".into());
    }
    let m: Manifest =
        serde_json::from_slice(manifest).map_err(|e| format!("the update's manifest: {e}"))?;
    Ok((m.build > have).then_some(m))
}

/// An ETag is a performance hint only. Never trust it for an installation.
#[derive(Clone, Debug)]
pub struct Validator {
    from: String,
    build: u32,
    tag: String,
}
pub struct Checked {
    pub asset: Option<(u32, Vec<u8>)>,
    pub validator: Option<Validator>,
}
#[derive(Debug)]
pub struct Failure {
    pub message: String,
    pub retry: Duration,
}
fn error(message: impl Into<String>) -> Failure {
    Failure {
        message: message.into(),
        retry: Duration::ZERO,
    }
}

/// How far a download is, for whoever shows it: bytes so far, and in all
/// (0 while not known).
#[derive(Debug, Default)]
pub struct Progress {
    pub got: AtomicU64,
    pub total: AtomicU64,
}
impl Progress {
    pub const fn new() -> Self {
        Self { got: AtomicU64::new(0), total: AtomicU64::new(0) }
    }
    fn set(&self, got: u64, total: u64) {
        self.got.store(got, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
    }
}

/// What a check may use beside the network.
#[derive(Clone, Copy, Default)]
pub struct Extras<'a> {
    /// A folder of the updater's own. An unfinished download waits there for
    /// the next try, a finished one for the next start of the game.
    pub keep: Option<&'a Path>,
    pub progress: Option<&'a Progress>,
}

/// Where a download's bytes go: a file that outlives a failed try, or memory.
enum Sink {
    File(std::fs::File),
    Memory(Vec<u8>),
}
impl Sink {
    fn open(part: Option<&Path>) -> std::io::Result<Self> {
        let Some(part) = part else { return Ok(Self::Memory(Vec::new())) };
        let mut f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(part)?;
        f.seek(SeekFrom::End(0))?;
        Ok(Self::File(f))
    }
    fn len(&self) -> u64 {
        match self {
            Self::File(f) => f.metadata().map_or(0, |m| m.len()),
            Self::Memory(v) => v.len() as u64,
        }
    }
    fn clear(&mut self) -> std::io::Result<()> {
        match self {
            Self::File(f) => {
                f.set_len(0)?;
                f.seek(SeekFrom::Start(0)).map(|_| ())
            }
            Self::Memory(v) => {
                v.clear();
                Ok(())
            }
        }
    }
    fn add(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        match self {
            Self::File(f) => f.write_all(bytes),
            Self::Memory(v) => {
                v.extend_from_slice(bytes);
                Ok(())
            }
        }
    }
    fn all(self) -> std::io::Result<Vec<u8>> {
        match self {
            Self::File(mut f) => {
                let mut all = Vec::new();
                f.seek(SeekFrom::Start(0))?;
                f.read_to_end(&mut all)?;
                Ok(all)
            }
            Self::Memory(v) => Ok(v),
        }
    }
}

/// The first byte a `206` answer carries (`Content-Range: bytes 100-199/200`).
fn range_start(response: &ureq::http::Response<ureq::Body>) -> Option<u64> {
    let range = response.headers().get("content-range")?.to_str().ok()?;
    range.trim().strip_prefix("bytes ")?.split('-').next()?.trim().parse().ok()
}

/// `url`, whole, of `most` bytes at most. What `part` already holds is not
/// asked for again, and a download cut off goes on from there, in this call
/// while each try brings more and in the next call after that. Silence for
/// `limits.quiet` ends a try; the whole has no time limit.
fn download(
    agent: &ureq::Agent,
    url: &str,
    name: &str,
    most: u64,
    part: Option<&Path>,
    progress: Option<&Progress>,
    limits: Limits,
) -> Result<Vec<u8>, Failure> {
    let disk = |e: std::io::Error| error(format!("{name}: the download could not be kept ({e})"));
    let mut sink = Sink::open(part).map_err(disk)?;
    if sink.len() > most {
        sink.clear().map_err(disk)?;
    }
    let mut tries = 0;
    loop {
        let at = sink.len();
        let mut req = agent
            .get(url)
            .config()
            .timeout_global(None)
            .timeout_connect(Some(limits.text))
            .timeout_recv_response(Some(limits.text))
            .timeout_per_read(Some(limits.quiet))
            .build();
        if at > 0 {
            req = req.header("Range", format!("bytes={at}-"));
        }
        let mut res = req.call().map_err(|e| error(format!("{name}: {e}")))?;
        let status = res.status().as_u16();
        if !(status == 206 && at > 0 && range_start(&res) == Some(at)) {
            // Not the rest of what is here: what is here is no use.
            if at > 0 && (status == 206 || status == 416) {
                sink.clear().map_err(disk)?;
                continue;
            }
            if status != 200 {
                return Err(http_error(name, &res));
            }
            if at > 0 {
                sink.clear().map_err(disk)?;
            }
        }
        let start = sink.len();
        let total = res.body().content_length().map(|n| start.saturating_add(n));
        if total.is_some_and(|t| t > most) {
            return Err(error(format!("{name}: larger than {most} bytes")));
        }
        if let Some(p) = progress {
            p.set(start, total.unwrap_or(0));
        }
        let mut body = res.body_mut().with_config().limit(most - start).reader();
        let mut block = vec![0u8; 64 << 10];
        let cut = loop {
            match body.read(&mut block) {
                Ok(0) => break None,
                Ok(n) => {
                    sink.add(&block[..n]).map_err(disk)?;
                    if let Some(p) = progress {
                        p.got.fetch_add(n as u64, Ordering::Relaxed);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => break Some(e.to_string()),
            }
        };
        let now = sink.len();
        if cut.is_none() && total.is_none_or(|t| now == t) {
            return sink.all().map_err(disk);
        }
        tries += 1;
        if now > start && tries < MOST_TRIES {
            continue;
        }
        let why = cut.unwrap_or_else(|| "the connection closed early".into());
        let of = total.map_or(String::new(), |t| format!(" of {t}"));
        let kept = if part.is_some() { "; the next try goes on from there" } else { "" };
        return Err(error(format!("{name}: {why} after {now}{of} bytes{kept}")));
    }
}

fn read_most(file: &Path, most: u64) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(file).and_then(|f| f.take(most + 1).read_to_end(&mut bytes)).ok()?;
    (bytes.len() as u64 <= most).then_some(bytes)
}

/// Where the download of `build`'s DLL waits while unfinished.
fn part_file(dir: &Path, build: u32, sha256: &str) -> std::path::PathBuf {
    let short: String = sha256.chars().filter(char::is_ascii_hexdigit).take(16).collect();
    dir.join(format!("sixm-{build}-{short}.part"))
}

/// The build an unfinished download in the kept folder is of.
fn part_build(file: &Path) -> Option<u32> {
    let name = file.file_name()?.to_str()?;
    name.strip_suffix(".part")?.strip_prefix("sixm-")?.split('-').next()?.parse().ok()
}

/// Removes the unfinished downloads in `dir` that `keep` does not want.
fn drop_parts(dir: &Path, keep: impl Fn(&Path) -> bool) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let file = entry.path();
        if file.extension().is_some_and(|x| x == "part") && !keep(&file) {
            let _ = std::fs::remove_file(file);
        }
    }
}

/// Forgets the finished download kept in `dir`.
pub fn forget(dir: &Path) {
    for name in [KEPT_DLL, KEPT_MANIFEST, KEPT_SIG] {
        let _ = std::fs::remove_file(dir.join(name));
    }
}

/// The finished download an earlier run kept in `dir`, if the release key
/// signed it, it is newer than `running` and its bytes are still the signed
/// ones. Anything else there is removed, with unfinished downloads of builds
/// that are no longer news. Nothing from this folder is trusted unchecked: it
/// is as writable as any other.
pub fn kept(dir: &Path, key: &str, running: u32) -> Option<(u32, Vec<u8>)> {
    let found = (|| {
        let manifest = read_most(&dir.join(KEPT_MANIFEST), MOST_TEXT)?;
        let signature = String::from_utf8(read_most(&dir.join(KEPT_SIG), MOST_TEXT)?).ok()?;
        let m = newer(&manifest, &signature, key, running).ok()??;
        let dll = read_most(&dir.join(KEPT_DLL), MOST_DLL)?;
        (sha256_hex(&dll) == m.sha256).then_some((m.build, dll))
    })();
    if found.is_none() {
        forget(dir);
    }
    drop_parts(dir, |part| part_build(part).is_some_and(|b| b > running));
    found
}

/// Keeps a checked download in `dir` for the next start: the signed bytes
/// first, the DLL (the finished `part`, or `dll` written out) last, so that
/// what [`kept`] finds half done fails its check.
fn keep_finished(dir: &Path, manifest: &[u8], signature: &str, part: &Path, dll: &[u8]) {
    let _ = std::fs::remove_file(dir.join(KEPT_DLL));
    let wrote = std::fs::write(dir.join(KEPT_MANIFEST), manifest).and_then(|()| std::fs::write(dir.join(KEPT_SIG), signature));
    if wrote.is_err() {
        return forget(dir);
    }
    if std::fs::rename(part, dir.join(KEPT_DLL)).is_err() && std::fs::write(dir.join(KEPT_DLL), dll).is_err() {
        forget(dir);
    }
    let _ = std::fs::remove_file(part);
}
fn http_error(name: &str, response: &ureq::http::Response<ureq::Body>) -> Failure {
    let status = response.status().as_u16();
    let get = |field: &str| response.headers().get(field).and_then(|v| v.to_str().ok());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let wait = get("Retry-After")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    let rate = status == 429 || status == 403;
    let reset = if rate {
        get("x-ratelimit-reset")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0)
            .saturating_sub(now)
    } else {
        0
    };
    Failure {
        message: format!("{name}: HTTP {status}"),
        retry: Duration::from_secs(wait.max(reset).max(if rate { 900 } else { 0 })),
    }
}
/// Only the fixed canonical alias may pin to a tagged release. The signature
/// and DLL hash are still verified even when a tag was found in redirects.
fn tagged_release(uri: &ureq::http::Uri) -> Option<String> {
    if uri.scheme_str() != Some("https") || uri.authority()?.as_str() != "github.com" || uri.query().is_some() {
        return None;
    }
    let root = "/traidy2222/sixm/releases/download/";
    let tag = uri.path().strip_prefix(root)?.strip_suffix("/update.json")?;
    if tag.is_empty() || tag.len() > 80 || matches!(tag, "." | "..")
        || !tag.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)) {
        return None;
    }
    Some(format!("https://github.com{root}{tag}"))
}
/// Limit how long a normal request can reuse an old latest-release redirect.
/// Use a shared time bucket, not a unique URL per player, and keep conditional
/// requests and explicit rate limits. Custom sources are left untouched.
fn manifest_url(from: &str, epoch: u64) -> String {
    if from == FROM { format!("{from}/update.json?release_check={}", epoch / 20) }
    else { format!("{from}/update.json") }
}

pub fn check(
    from: &str,
    key: &str,
    have: u32,
    prior: Option<&Validator>,
) -> Result<Checked, Failure> {
    check_with(from, key, have, prior, Extras::default())
}

/// The first check of a run of the game, which may find a finished download
/// an earlier run kept ([`kept`]). The release is still asked: a newer build
/// than the kept one is taken instead, and a release that no longer offers
/// anything newer than `running` (a build withdrawn) drops the kept one.
/// Only when the release cannot be reached is the kept download enough.
pub fn first_check(from: &str, key: &str, running: u32, extras: Extras) -> Result<Checked, Failure> {
    let before = extras.keep.and_then(|dir| kept(dir, key, running));
    match check_with(from, key, running, None, extras) {
        Ok(found) => {
            if found.asset.is_none()
                && before.is_some()
                && let Some(dir) = extras.keep
            {
                forget(dir);
            }
            Ok(found)
        }
        Err(_) if before.is_some() => Ok(Checked { asset: before, validator: None }),
        Err(e) => Err(e),
    }
}

pub fn check_with(
    from: &str,
    key: &str,
    have: u32,
    prior: Option<&Validator>,
    extras: Extras,
) -> Result<Checked, Failure> {
    check_within(from, key, have, prior, extras, Limits { text: TEXT_WITHIN, quiet: QUIET })
}

/// The time limits of a check: for each small file whole and a download's
/// first byte, and for silence in a download.
#[derive(Clone, Copy)]
struct Limits {
    text: Duration,
    quiet: Duration,
}

fn check_within(
    from: &str,
    key: &str,
    have: u32,
    prior: Option<&Validator>,
    extras: Extras,
    limits: Limits,
) -> Result<Checked, Failure> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(limits.text))
        .http_status_as_error(false)
        .save_redirect_history(from == FROM)
        .build()
        .into();
    let prior = prior.filter(|v| v.from == from && v.build <= have);
    let epoch = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    let mut req = agent
        .get(manifest_url(from, epoch))
        .header("Cache-Control", "no-cache");
    if let Some(v) = prior {
        req = req.header("If-None-Match", v.tag.as_str());
    }
    let mut res = req.call().map_err(|e| error(format!("update.json: {e}")))?;
    if res.status().as_u16() == 304 && prior.is_some() {
        return Ok(Checked {
            asset: None,
            validator: prior.cloned(),
        });
    }
    if res.status().as_u16() != 200 {
        return Err(http_error("update.json", &res));
    }
    let tagged = if from == FROM {
        res.get_redirect_history().and_then(|history| history.iter().find_map(tagged_release))
    } else { None };
    // Use the manifest's tagged release for the payload. A publication
    // between lookups must not make signature and binary come from another build.
    let asset_from = tagged.as_deref().unwrap_or(from);
    let tag = res
        .headers()
        .get("etag")
        .and_then(|s| s.to_str().ok())
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .map(str::to_owned);
    let manifest = res
        .body_mut()
        .with_config()
        .limit(MOST_TEXT)
        .read_to_vec()
        .map_err(|e| error(e.to_string()))?;
    // Unauthenticated metadata can only *skip* work, never authorize a build.
    let hint: Manifest =
        serde_json::from_slice(&manifest).map_err(|e| error(format!("update manifest: {e}")))?;
    let validator = tag.map(|tag| Validator {
        from: from.to_owned(),
        build: hint.build,
        tag,
    });
    if hint.build <= have {
        return Ok(Checked {
            asset: None,
            validator,
        });
    }
    let get = |name: &str, most: u64| -> Result<Vec<u8>, Failure> {
        let mut res = agent
            .get(format!("{asset_from}/{name}"))
            .call()
            .map_err(|e| error(format!("{name}: {e}")))?;
        if res.status().as_u16() != 200 {
            return Err(http_error(name, &res));
        }
        res.body_mut()
            .with_config()
            .limit(most)
            .read_to_vec()
            .map_err(|e| error(e.to_string()))
    };
    let sig = String::from_utf8(get("update.sig", MOST_TEXT)?)
        .map_err(|_| error("invalid signature encoding"))?;
    let m = newer(&manifest, &sig, key, have)
        .map_err(error)?
        .ok_or_else(|| error("not a newer signed build"))?;
    let keep = extras.keep.filter(|dir| std::fs::create_dir_all(dir).is_ok());
    // An earlier run's finished download of this very build.
    if let Some(dir) = keep
        && let Some(dll) = read_most(&dir.join(KEPT_DLL), MOST_DLL)
        && sha256_hex(&dll) == m.sha256
    {
        return Ok(Checked { asset: Some((m.build, dll)), validator });
    }
    let part = keep.map(|dir| part_file(dir, m.build, &m.sha256));
    if let (Some(dir), Some(part)) = (keep, &part) {
        drop_parts(dir, |other| other == part.as_path());
    }
    let dll = download(&agent, &format!("{asset_from}/sixm.dll"), "sixm.dll", MOST_DLL, part.as_deref(), extras.progress, limits)?;
    if sha256_hex(&dll) != m.sha256 {
        // Never go on from bytes that were wrong.
        if let Some(part) = &part {
            let _ = std::fs::remove_file(part);
        }
        return Err(error("the downloaded sixm.dll is not the one signed"));
    }
    if let (Some(dir), Some(part)) = (keep, &part) {
        keep_finished(dir, &manifest, &sig, part, &dll);
    }
    Ok(Checked {
        asset: Some((m.build, dll)),
        validator,
    })
}
/// The largest server program read.
const MOST_SERVER: u64 = 128 << 20;

/// The server programs a signed manifest may also name, beside the mod's
/// DLL: `"servers": {"<release file>": "<sha256>"}`. Older readers skip the
/// field, and older manifests have none.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ServerHashes {
    #[serde(default)]
    pub servers: std::collections::BTreeMap<String, String>,
}

/// A newer server program from the latest release.
#[derive(Debug)]
pub struct ServerBinary {
    pub build: u32,
    pub bytes: Vec<u8>,
    /// Its SHA-256, as the signed manifest gives it: kept beside it to check
    /// it again before it runs.
    pub sha256: String,
    pub proof: ServerProof,
}

/// Keep the original signed bytes: a checksum in the same writable folder
/// as the program would not authenticate anything on the next start.
#[derive(Debug, Serialize, Deserialize)]
pub struct ServerProof {
    pub manifest: Vec<u8>,
    pub signature: String,
}

impl ServerProof {
    fn expected(&self, key: &str, have: u32, asset: &str) -> Result<(u32, String), String> {
        let signed = newer(&self.manifest, &self.signature, key, have)?.ok_or("not a newer signed build")?;
        let hashes: ServerHashes = serde_json::from_slice(&self.manifest).map_err(|e| e.to_string())?;
        let hash = hashes.servers.get(asset)
            .filter(|h| h.len() == 64 && h.bytes().all(|c| c.is_ascii_hexdigit()))
            .ok_or_else(|| format!("build {} has no {asset} signed hash", signed.build))?;
        Ok((signed.build, hash.to_ascii_lowercase()))
    }

    pub fn verify_file(&self, key: &str, have: u32, asset: &str, path: &std::path::Path) -> Result<u32, String> {
        use std::io::Read;
        let (build, want) = self.expected(key, have, asset)?;
        let mut bytes = Vec::new();
        std::fs::File::open(path).and_then(|f| f.take(MOST_SERVER + 1).read_to_end(&mut bytes))
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MOST_SERVER || sha256_hex(&bytes) != want {
            return Err(format!("{asset} does not match its signed hash"));
        }
        Ok(build)
    }
}

/// The release file `asset` (a server program), if the latest release is a
/// build newer than `have` that the release key signed. Its bytes must match
/// the hash the signed manifest gives it: a release that signs only the mod
/// has no server update (an unsigned checksum list would let whoever can
/// change the release files run their program on every server). Every file
/// comes from one tagged release, as the mod's update does.
pub fn server_binary(from: &str, key: &str, have: u32, asset: &str) -> Result<Option<ServerBinary>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .http_status_as_error(false)
        .save_redirect_history(from == FROM)
        .build()
        .into();
    let epoch = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    let mut res = agent.get(manifest_url(from, epoch)).header("Cache-Control", "no-cache").call().map_err(|e| format!("update.json: {e}"))?;
    if res.status().as_u16() != 200 {
        return Err(http_error("update.json", &res).message);
    }
    let tagged = if from == FROM { res.get_redirect_history().and_then(|h| h.iter().find_map(tagged_release)) } else { None };
    let asset_from = tagged.as_deref().unwrap_or(from);
    let manifest = res.body_mut().with_config().limit(MOST_TEXT).read_to_vec().map_err(|e| e.to_string())?;
    let hint: Manifest = serde_json::from_slice(&manifest).map_err(|e| format!("update manifest: {e}"))?;
    if hint.build <= have {
        return Ok(None);
    }
    let get = |name: &str, most: u64| -> Result<Vec<u8>, String> {
        let mut res = agent.get(format!("{asset_from}/{name}")).call().map_err(|e| format!("{name}: {e}"))?;
        if res.status().as_u16() != 200 {
            return Err(http_error(name, &res).message);
        }
        res.body_mut().with_config().limit(most).read_to_vec().map_err(|e| format!("{name}: {e}"))
    };
    let sig = String::from_utf8(get("update.sig", MOST_TEXT)?).map_err(|_| "invalid signature encoding".to_owned())?;
    let signed = newer(&manifest, &sig, key, have)?.ok_or("not a newer signed build")?;
    let hashes: ServerHashes = serde_json::from_slice(&manifest).unwrap_or_default();
    let want = hashes
        .servers
        .get(asset)
        .map(|h| h.to_ascii_lowercase())
        .ok_or_else(|| format!("build {} has no signed {asset} for this system", signed.build))?;
    // As the mod's DLL: no limit on the whole, only on silence, and a
    // download cut off goes on within this call.
    let limits = Limits { text: TEXT_WITHIN, quiet: QUIET };
    let bytes = download(&agent, &format!("{asset_from}/{asset}"), asset, MOST_SERVER, None, None, limits).map_err(|e| e.message)?;
    if sha256_hex(&bytes) != want {
        return Err(format!("the downloaded {asset} is not the one the release lists"));
    }
    Ok(Some(ServerBinary { build: signed.build, bytes, sha256: want, proof: ServerProof { manifest, signature: sig } }))
}

pub fn fetch(from: &str, key: &str, have: u32) -> Result<Option<(u32, Vec<u8>)>, String> {
    check(from, key, have, None)
        .map(|r| r.asset)
        .map_err(|e| e.message)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use super::*;
    use crate::identity::Identity;

    /// A web server for `files` on this machine; gives its address.
    fn serve(files: Vec<(&'static str, Vec<u8>)>) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut asked = [0u8; 2048];
                let n = stream.read(&mut asked).unwrap();
                let asked = String::from_utf8_lossy(&asked[..n]).into_owned();
                let body = files
                    .iter()
                    .find(|(name, _)| asked.starts_with(&format!("GET /{name} ")))
                    .map(|(_, b)| b.clone());
                let status = if body.is_some() {
                    "200 OK"
                } else {
                    "404 Not Found"
                };
                let body = body.unwrap_or_default();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(&body);
            }
        });
        at
    }

    fn release(key: &Identity, build: u32, signed_dll: &[u8], served_dll: &[u8]) -> String {
        let manifest = serde_json::to_vec(&Manifest {
            build,
            sha256: sha256_hex(signed_dll),
        })
        .unwrap();
        let signature = key.sign_hex(&manifest).into_bytes();
        serve(vec![
            ("update.json", manifest),
            ("update.sig", signature),
            ("sixm.dll", served_dll.to_vec()),
        ])
    }

    /// A release with the mod signed and, if `signed`, a server program's
    /// hash (of `listed`) in the signed manifest. Its checksum list always
    /// names the program: it must not be enough.
    fn server_release(key: &Identity, build: u32, program: &[u8], signed: bool, listed: &[u8]) -> String {
        let mut manifest = serde_json::json!({"build": build, "sha256": sha256_hex(b"dll")});
        if signed {
            manifest["servers"] = serde_json::json!({"sixm-server.exe": sha256_hex(listed)});
        }
        let manifest = serde_json::to_vec(&manifest).unwrap();
        let sums = format!("{} *sixm.dll\n{} *sixm-server.exe\n", sha256_hex(b"dll"), sha256_hex(listed));
        serve(vec![
            ("update.sig", key.sign_hex(&manifest).into_bytes()),
            ("update.json", manifest),
            ("SHA256SUMS.txt", sums.into_bytes()),
            ("sixm-server.exe", program.to_vec()),
        ])
    }

    #[test]
    fn a_server_takes_only_a_newer_build_whose_hash_is_signed() {
        let key = Identity::generate().unwrap();
        let public = key.public_hex();
        let at = server_release(&key, 9, b"server", true, b"server");
        let got = server_binary(&at, &public, 8, "sixm-server.exe").unwrap().unwrap();
        assert_eq!((got.build, got.bytes.as_slice()), (9, &b"server"[..]));
        assert_eq!(got.sha256, sha256_hex(b"server"));
        assert!(server_binary(&at, &public, 9, "sixm-server.exe").unwrap().is_none(), "not newer");
        let swapped = server_release(&key, 9, b"swapped", true, b"server");
        assert!(server_binary(&swapped, &public, 8, "sixm-server.exe").unwrap_err().contains("not the one"));
        // Listed only in the unsigned checksum list: no update.
        let unsigned = server_release(&key, 9, b"server", false, b"server");
        assert!(server_binary(&unsigned, &public, 8, "sixm-server.exe").unwrap_err().contains("no signed sixm-server.exe"));
        assert!(server_binary(&at, &public, 8, "sixm-server-linux-x86_64").unwrap_err().contains("no signed sixm-server-linux-x86_64"));
        let other = Identity::generate().unwrap();
        let forged = server_release(&other, 9, b"server", true, b"server");
        assert!(server_binary(&forged, &public, 8, "sixm-server.exe").unwrap_err().contains("not signed"));
    }

    #[test]
    fn only_the_canonical_alias_rotates_cache_keys() {
        assert_eq!(manifest_url(FROM,100),manifest_url(FROM,119));
        assert_ne!(manifest_url(FROM,119),manifest_url(FROM,120));
        assert_eq!(manifest_url("http://127.0.0.1:54321",120),"http://127.0.0.1:54321/update.json");
    }

    #[test]
    fn canonical_redirect_can_pin_a_release_but_not_another_origin() {
        let good="https://github.com/traidy2222/sixm/releases/download/p11.109/update.json".parse().unwrap();
        assert_eq!(tagged_release(&good).as_deref(),Some("https://github.com/traidy2222/sixm/releases/download/p11.109"));
        for invalid in [
            "http://github.com/traidy2222/sixm/releases/download/v5/update.json",
            "https://github.com.example/traidy2222/sixm/releases/download/v5/update.json",
            "https://github.com/other/sixm/releases/download/v5/update.json",
            "https://github.com/traidy2222/sixm/releases/download/../update.json",
            "https://github.com/traidy2222/sixm/releases/download/v5/sub/update.json",
            "https://github.com/traidy2222/sixm/releases/download/v5/update.json?q=1"
        ] {
            assert_eq!(tagged_release(&invalid.parse().unwrap()),None);
        }
    }

    #[test]
    fn takes_only_a_newer_signed_update() {
        let key = Identity::generate().unwrap();
        let public = key.public_hex();
        let good = release(&key, 5, b"new", b"new");
        assert_eq!(
            fetch(&good, &public, 4).unwrap(),
            Some((5, b"new".to_vec()))
        );
        assert_eq!(fetch(&good, &public, 5).unwrap(), None, "not newer");
        assert_eq!(fetch(&good, &public, 6).unwrap(), None, "no going back");
        let other = Identity::generate().unwrap();
        assert!(
            fetch(&release(&other, 5, b"new", b"new"), &public, 4)
                .unwrap_err()
                .contains("not signed")
        );
        assert!(
            fetch(&release(&key, 5, b"new", b"swapped"), &public, 4)
                .unwrap_err()
                .contains("not the one signed")
        );
        assert!(
            fetch(&serve(Vec::new()), &public, 4).is_err(),
            "no update files"
        );
    }

    /// How the test release answers for its DLL, try by try.
    #[derive(Clone, Copy)]
    enum Dll {
        /// All that was asked for (the rest, for a `Range`).
        Whole,
        /// So many bytes of what was asked for, then the connection closes.
        Cut(usize),
        /// So many bytes, then nothing for a while with the connection open.
        Stall(usize, Duration),
        /// Everything, whatever range was asked for.
        IgnoreRange,
        /// All that was asked for, so many bytes at a time with a pause
        /// after each: a slow connection.
        Trickle(usize, Duration),
    }

    /// A release whose `sixm.dll` answers as `plan` says, one entry a
    /// request (the last one for the rest). Gives its address and the
    /// `Range` each DLL request carried.
    fn flaky(key: &Identity, build: u32, dll: &[u8], plan: Vec<Dll>) -> (String, std::sync::Arc<std::sync::Mutex<Vec<Option<String>>>>) {
        let manifest = serde_json::to_vec(&Manifest { build, sha256: sha256_hex(dll) }).unwrap();
        let signature = key.sign_hex(&manifest).into_bytes();
        let dll = dll.to_vec();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", listener.local_addr().unwrap());
        let ranges = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = ranges.clone();
        std::thread::spawn(move || {
            let mut asked_dll = 0;
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut asked = [0u8; 2048];
                let n = stream.read(&mut asked).unwrap_or(0);
                let asked = String::from_utf8_lossy(&asked[..n]).to_ascii_lowercase();
                let plain = |stream: &mut std::net::TcpStream, body: &[u8]| {
                    let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                    let _ = stream.write_all(body);
                };
                if asked.starts_with("get /update.json ") {
                    plain(&mut stream, &manifest);
                } else if asked.starts_with("get /update.sig ") {
                    plain(&mut stream, &signature);
                } else if asked.starts_with("get /sixm.dll ") {
                    let range = asked.lines().find_map(|l| l.strip_prefix("range: ")).map(|r| r.trim().to_owned());
                    seen.lock().unwrap().push(range.clone());
                    let how = plan[asked_dll.min(plan.len() - 1)];
                    asked_dll += 1;
                    let from = match (&range, how) {
                        (_, Dll::IgnoreRange) | (None, _) => 0,
                        (Some(r), _) => r.strip_prefix("bytes=").and_then(|r| r.strip_suffix('-')).and_then(|r| r.parse().ok()).unwrap(),
                    };
                    let rest = &dll[from..];
                    let head = if from > 0 {
                        format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{}/{}\r\n", dll.len() - 1, dll.len())
                    } else {
                        "HTTP/1.1 200 OK\r\n".to_owned()
                    };
                    let _ = write!(stream, "{head}Content-Length: {}\r\nConnection: close\r\n\r\n", rest.len());
                    match how {
                        Dll::Whole | Dll::IgnoreRange => {
                            let _ = stream.write_all(rest);
                        }
                        Dll::Cut(n) => {
                            let _ = stream.write_all(&rest[..n.min(rest.len())]);
                        }
                        Dll::Trickle(n, pause) => {
                            for piece in rest.chunks(n) {
                                if stream.write_all(piece).and_then(|()| stream.flush()).is_err() {
                                    break;
                                }
                                std::thread::sleep(pause);
                            }
                        }
                        Dll::Stall(n, wait) => {
                            let _ = stream.write_all(&rest[..n.min(rest.len())]);
                            let _ = stream.flush();
                            // Held open on its own thread: the next try must get through.
                            std::thread::spawn(move || {
                                std::thread::sleep(wait);
                                drop(stream);
                            });
                        }
                    }
                } else {
                    let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                }
            }
        });
        (at, ranges)
    }

    fn keep_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("sixm-kept-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A DLL large enough that a cut can fall anywhere in it.
    fn big() -> Vec<u8> {
        (0..300_000u32).map(|i| (i * 31 % 251) as u8).collect()
    }

    #[test]
    fn a_download_cut_off_goes_on_from_where_it_was() {
        let key = Identity::generate().unwrap();
        let dll = big();
        // Twice cut within one check: each try brought more, so it goes on.
        let (at, ranges) = flaky(&key, 5, &dll, vec![Dll::Cut(100_000), Dll::Cut(50_000), Dll::Whole]);
        let got = check(&at, &key.public_hex(), 4, None).unwrap();
        assert_eq!(got.asset, Some((5, dll.clone())));
        let ranges = ranges.lock().unwrap().clone();
        assert_eq!(ranges, vec![None, Some("bytes=100000-".into()), Some("bytes=150000-".into())], "only the missing rest is asked for");
    }

    #[test]
    fn a_slow_download_is_not_cut_off_by_the_clock() {
        let key = Identity::generate().unwrap();
        let dll = big();
        // The limit that used to hold for the whole download (30 s for 25 MB)
        // is 500 ms here, and this download takes three times that.
        let limits = Limits { text: Duration::from_millis(500), quiet: Duration::from_millis(400) };
        let (at, ranges) = flaky(&key, 5, &dll, vec![Dll::Trickle(10_000, Duration::from_millis(50))]);
        let started = std::time::Instant::now();
        let got = check_within(&at, &key.public_hex(), 4, None, Extras::default(), limits).unwrap();
        assert_eq!(got.asset, Some((5, dll)));
        assert!(started.elapsed() > limits.text * 2, "the download was not slow enough to prove anything");
        assert_eq!(ranges.lock().unwrap().len(), 1, "in one go");
    }

    #[test]
    fn a_silent_connection_ends_the_try() {
        let key = Identity::generate().unwrap();
        let dll = big();
        let limits = Limits { text: Duration::from_secs(5), quiet: Duration::from_millis(300) };
        // Silent for far longer than that after 1000 bytes: the try ends,
        // and the next one fetches the rest.
        let (at, ranges) = flaky(&key, 5, &dll, vec![Dll::Stall(1000, Duration::from_secs(20)), Dll::Whole]);
        let started = std::time::Instant::now();
        let got = check_within(&at, &key.public_hex(), 4, None, Extras::default(), limits).unwrap();
        assert_eq!(got.asset, Some((5, dll)));
        assert!(started.elapsed() < Duration::from_secs(10), "it did not wait the silence out");
        assert_eq!(ranges.lock().unwrap()[1].as_deref(), Some("bytes=1000-"));
    }

    #[test]
    fn a_try_that_brings_nothing_fails_and_the_next_check_goes_on_from_the_kept_part() {
        let key = Identity::generate().unwrap();
        let (dll, dir) = (big(), keep_dir("part"));
        let extras = Extras { keep: Some(&dir), progress: None };
        // 70 000 bytes, then a try that brings nothing: the check fails.
        let (at, ranges) = flaky(&key, 5, &dll, vec![Dll::Cut(70_000), Dll::Cut(0), Dll::Whole]);
        let failed = check_with(&at, &key.public_hex(), 4, None, extras).err().unwrap();
        assert!(failed.message.contains("after 70000 of 300000 bytes"), "{}", failed.message);
        assert!(failed.message.contains("goes on from there"));
        assert!(kept(&dir, &key.public_hex(), 4).is_none(), "nothing finished yet");
        let part = part_file(&dir, 5, &sha256_hex(&dll));
        assert_eq!(std::fs::metadata(&part).unwrap().len(), 70_000, "the part outlives the failed check");
        // The next check (as after a restart of the game) asks for the rest only.
        let progress = Progress::new();
        let got = check_with(&at, &key.public_hex(), 4, None, Extras { keep: Some(&dir), progress: Some(&progress) }).unwrap();
        assert_eq!(got.asset, Some((5, dll.clone())));
        assert_eq!(ranges.lock().unwrap().last().unwrap().as_deref(), Some("bytes=70000-"));
        assert_eq!((progress.got.load(Ordering::Relaxed), progress.total.load(Ordering::Relaxed)), (300_000, 300_000));
        // Finished and checked: it waits for the next start, and the part is gone.
        assert!(!part.exists());
        assert_eq!(kept(&dir, &key.public_hex(), 4), Some((5, dll)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_server_without_ranges_and_a_part_of_other_bytes_start_over() {
        let key = Identity::generate().unwrap();
        let (dll, dir) = (big(), keep_dir("norange"));
        let extras = Extras { keep: Some(&dir), progress: None };
        let part = part_file(&dir, 5, &sha256_hex(&dll));
        // A part that is not the file's beginning: the whole fails its hash
        // and is dropped, never gone on from.
        std::fs::write(&part, vec![7u8; 1000]).unwrap();
        let (at, _) = flaky(&key, 5, &dll, vec![Dll::Whole]);
        let wrong = check_with(&at, &key.public_hex(), 4, None, extras).err().unwrap();
        assert!(wrong.message.contains("not the one signed"));
        assert!(!part.exists());
        // A good part, and a server that sends everything anyway.
        std::fs::write(&part, &dll[..1000]).unwrap();
        let (at, ranges) = flaky(&key, 5, &dll, vec![Dll::IgnoreRange]);
        assert_eq!(check_with(&at, &key.public_hex(), 4, None, extras).unwrap().asset, Some((5, dll)));
        assert_eq!(ranges.lock().unwrap()[0].as_deref(), Some("bytes=1000-"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_kept_download_is_checked_again_and_serves_without_the_release() {
        let key = Identity::generate().unwrap();
        let public = key.public_hex();
        let (dll, dir) = (big(), keep_dir("kept"));
        let extras = Extras { keep: Some(&dir), progress: None };
        let (at, ranges) = flaky(&key, 5, &dll, vec![Dll::Whole]);
        assert!(check_with(&at, &public, 4, None, extras).unwrap().asset.is_some());
        // The release still names it: no second download of the DLL.
        assert_eq!(first_check(&at, &public, 4, extras).unwrap().asset, Some((5, dll.clone())));
        assert_eq!(ranges.lock().unwrap().len(), 1);
        // The release out of reach: the kept one is enough.
        let nowhere = "http://127.0.0.1:1";
        assert_eq!(first_check(nowhere, &public, 4, extras).unwrap().asset, Some((5, dll.clone())));
        assert!(first_check(nowhere, &public, 4, Extras::default()).is_err(), "nothing kept, nothing found");
        // Running it already: not offered, and cleared away.
        assert!(kept(&dir, &public, 5).is_none());
        assert!(!dir.join(KEPT_DLL).exists());
        // Bytes changed on disk, or signed by someone else: refused and removed.
        assert!(check_with(&at, &public, 4, None, extras).unwrap().asset.is_some());
        std::fs::write(dir.join(KEPT_DLL), b"swapped").unwrap();
        assert!(kept(&dir, &public, 4).is_none());
        assert!(!dir.join(KEPT_MANIFEST).exists());
        assert!(check_with(&at, &public, 4, None, extras).unwrap().asset.is_some());
        assert!(kept(&dir, &Identity::generate().unwrap().public_hex(), 4).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_build_the_release_withdrew_is_not_installed_from_the_kept_folder() {
        let key = Identity::generate().unwrap();
        let public = key.public_hex();
        let (dll, dir) = (big(), keep_dir("withdrawn"));
        let extras = Extras { keep: Some(&dir), progress: None };
        let (six, _) = flaky(&key, 6, &dll, vec![Dll::Whole]);
        assert!(check_with(&six, &public, 5, None, extras).unwrap().asset.is_some());
        // Build 6 was kept; the release is back at 5, which runs.
        let (five, _) = flaky(&key, 5, b"old", vec![Dll::Whole]);
        assert!(first_check(&five, &public, 5, extras).unwrap().asset.is_none());
        assert!(kept(&dir, &public, 5).is_none(), "and it is gone from the folder");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unchanged_uses_only_manifest_and_conditional_request() {
        use std::io::{BufRead, BufReader};
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", socket.local_addr().unwrap());
        let waiter = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for i in 0..2 {
                let (mut stream, _) = socket.accept().unwrap();
                let mut buf = BufReader::new(&stream);
                let mut all = String::new();
                loop {
                    let mut line = String::new();
                    if buf.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    all.push_str(&line);
                }
                requests.push(all.to_ascii_lowercase());
                let body = if i == 0 {
                    r#"{"build":5,"sha256":"irrelevant-no-install"}"#
                } else {
                    ""
                };
                let status = if i == 0 { "200 OK" } else { "304 Not Modified" };
                write!(stream,"HTTP/1.1 {status}\r\nETag: \"v5\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            }
            requests
        });
        let first = check(&url, "not needed", 5, None).unwrap();
        assert!(first.asset.is_none());
        let second = check(&url, "not needed", 5, first.validator.as_ref()).unwrap();
        assert!(second.asset.is_none());
        let requests = waiter.join().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests.iter().all(|r| r.starts_with("get /update.json ")));
        assert!(!requests[0].contains("if-none-match"));
        assert!(requests[1].contains("if-none-match: \"v5\""));
    }
    #[test]
    fn rate_limit_respects_server_minimum() {
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", socket.local_addr().unwrap());
        let waiter = std::thread::spawn(move || {
            let (mut s, _) = socket.accept().unwrap();
            let mut b = [0; 2048];
            let _ = s.read(&mut b);
            s.write_all(b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 7200\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        let e = check(&url, "none", 5, None).err().unwrap();
        assert!(e.retry >= Duration::from_secs(7200));
        waiter.join().unwrap();
    }
}
