use larp_net::update::{Extras, FROM, Manifest, check_with, sha256_hex};
#[cfg(windows)]
mod gui;
mod portable_host;
mod runners;

/// Where the launcher's lines go: the console, or the window's log.
static SINK: std::sync::Mutex<Option<std::sync::mpsc::Sender<String>>> =
    std::sync::Mutex::new(None);
fn say_line(line: String) {
    let sink = SINK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match sink.as_ref() {
        Some(tx) => {
            let _ = tx.send(line);
        }
        // Not `say!`: that comes back here.
        None => println!("{line}"),
    }
}
macro_rules! say {
    ($($t:tt)*) => { $crate::say_line(format!($($t)*)) };
}
use runners::{Family, Found};
pub(crate) use say;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    env,
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, IsTerminal, Read, Write},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

const RELEASE_KEY: &str = "4ff860b1fac61cad8bddc5d74929ec740df2a81506e20d71ad8309efe26e0377";
const JSON_LIMIT: u64 = 1024 * 1024;
const DLL_LIMIT: u64 = 64 * 1024 * 1024;

#[derive(Clone, Default, Deserialize, Serialize)]
struct Profile {
    larp: Option<PathBuf>,
    game: Option<PathBuf>,
    local_app_data: Option<PathBuf>,
    mods: Option<PathBuf>,
    data: Option<PathBuf>,
    cache: Option<PathBuf>,
    shader_replace: Option<PathBuf>,
    skip_pipeline_replay: Option<bool>,
}
fn path(p: Option<PathBuf>) -> Option<PathBuf> {
    p.filter(|p| p.is_absolute())
}
fn env_path(key: &str) -> Option<PathBuf> {
    path(env::var_os(key).map(PathBuf::from))
}

fn read(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let mut bs = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut bs)?;
    if bs.len() as u64 > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file exceeds size limit",
        ));
    }
    Ok(bs)
}
fn json<T: serde::de::DeserializeOwned>(p: &Path) -> Result<T, String> {
    let text = read(p, JSON_LIMIT).map_err(|e| format!("{}: {e}", p.display()))?;
    serde_json::from_slice(text.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&text))
        .map_err(|e| format!("{}: {e}", p.display()))
}
fn atomic(dest: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(
        dest.parent()
            .ok_or_else(|| io::Error::other("missing destination folder"))?,
    )?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(dest).map_err(|e| e.error)?;
    Ok(())
}
fn is_exe(p: &Path) -> bool {
    p.is_absolute() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")) && p.is_file()
}
fn is_larp(p: &Path) -> bool {
    is_exe(p)
        && p.file_name()
            .is_some_and(|x| x.eq_ignore_ascii_case("larp.exe"))
}
fn safe_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
fn str_field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}
fn text_path(v: &Value, key: &str) -> Option<PathBuf> {
    path(str_field(v, key).map(PathBuf::from))
}
fn resolve_game(v: &Value) -> Option<PathBuf> {
    let folder = text_path(v, "GameFolder");
    let req = str_field(v, "GameExe").map(PathBuf::from);
    let absolute = match (req, &folder) {
        (Some(p), _) if p.is_absolute() => Some(p),
        (Some(p), Some(root)) if p.components().count() == 1 => Some(root.join(p)),
        _ => None,
    };
    absolute.filter(|p| is_exe(p)).or_else(|| {
        folder
            .map(|p| p.join("game_scarlett_master.exe"))
            .filter(|p| is_exe(p))
    })
}
#[derive(Clone)]
struct Americas {
    dir: PathBuf,
    config: Value,
    options: Value,
}
impl Americas {
    fn load(dir: PathBuf) -> Self {
        let config = json(&dir.join("config.json")).unwrap_or_default();
        let options = json(&dir.join("launch-options.json")).unwrap_or_default();
        Self {
            dir,
            config,
            options,
        }
    }
    fn runner_in(&self, id: &str) -> Option<PathBuf> {
        let sources = text_path(&self.config, "CustomRunnersDir")
            .unwrap_or_else(|| self.dir.clone())
            .join("sources");
        let dir = sources.join(id);
        ["target/release/larp.exe", "larp.exe", "bin/larp.exe"]
            .iter()
            .map(|part| dir.join(part))
            .find(|p| is_larp(p))
    }
    fn installed_larp(&self) -> Result<Option<(PathBuf, String)>, String> {
        let ids = ["SelectedRunnerId", "OneClickRunnerId"];
        for key in ids {
            if let Some(id) = str_field(&self.config, key).filter(|s| safe_id(s))
                && let Some(exe) = self.runner_in(id)
            {
                return Ok(Some((exe, id.to_owned())));
            }
        }
        let mut known = vec!["larp", "larpcity", "custom", "custom2", "custom3"];
        if let Some(v) = self.config["InstalledVersions"].as_object() {
            known.extend(v.keys().map(String::as_str).filter(|s| safe_id(s)));
        }
        known.sort_unstable();
        known.dedup();
        let mut matches = known
            .into_iter()
            .filter_map(|id| self.runner_in(id).map(|p| (p, id.to_owned())));
        let found = matches.next();
        if matches.next().is_some() {
            return Err(
                "Several LARP runners found; run launcher.bat --setup to choose one.".into(),
            );
        }
        Ok(found)
    }
    fn env(&self, id: &str) -> BTreeMap<String, String> {
        const ALLOWED: &[&str] = &[
            "LARP_MODS",
            "LARP_MODS_DIR",
            "LARP_DATA_DIR",
            "LARP_CACHE_DIR",
            "LARP_SHADER_REPLACE",
            "LARP_FSR_PATH",
            "LARP_RESOLUTION",
            "LARP_FRAME_RATE",
            "LARP_UPSCALER",
            "LARP_UPSCALER_SCALE",
            "LARP_SHARPENING",
            "LARP_REFLEX",
            "LARP_FRAME_GENERATION",
            "LARP_FRAME_GENERATOR",
            "LARP_PIPELINES_LISTED",
        ];
        self.options["runners"]
            .as_object()
            .and_then(|v| v.iter().find(|(key, _)| key.eq_ignore_ascii_case(id)))
            .and_then(|(_, runner)| runner["env"].as_object())
            .map(|v| {
                v.iter()
                    .filter_map(|(k, v)| {
                        let key = k.to_ascii_uppercase();
                        if !ALLOWED.contains(&key.as_str()) {
                            return None;
                        }
                        let val = v.as_str()?.trim().to_owned();
                        if val.is_empty() || val.contains('\0') {
                            return None;
                        }
                        Some((key, val))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}
struct Plan {
    larp: PathBuf,
    family: Family,
    game: PathBuf,
    local: PathBuf,
    /// Where sixm.dll goes; the host goes to `host_dir`. The same folder unless
    /// the player picked a mods folder the runner doesn't read itself.
    mods: PathBuf,
    host_dir: PathBuf,
    /// Copies in folders read later: never loaded.
    hidden: Vec<PathBuf>,
    data: Option<PathBuf>,
    cache: Option<PathBuf>,
    options: BTreeMap<String, String>,
    runner: Option<(String, String)>,
    /// VODKA: its own launcher, started with `--play`, so the game gets the
    /// player's VODKA settings (resolution, upscaler, frame rate...). None when
    /// a choice of ours would be lost that way.
    quick_play: Option<PathBuf>,
}
fn neo_root(runner: &Path) -> Option<PathBuf> {
    let root = runner.parent()?.parent()?;
    root.join("README-NEO.txt")
        .is_file()
        .then(|| root.to_owned())
}

/// Every runner found on this PC: the launchers' settings first, then the
/// folders around this launcher.
fn discover(a: &Americas, adjacent: &Path) -> Vec<Found> {
    let mut out = Vec::new();
    if let Ok(Some((exe, id))) = a.installed_larp() {
        runners::push(&mut out, exe, &format!("AmericasLauncher ({id})"), None);
    }
    runners::from_settings(&a.config, "AmericasLauncher", &mut out);
    let vodka_settings =
        env_path("APPDATA").map(|d| d.join("app.skuza.vodka/launcher-config.json"));
    if let Some(file) = vodka_settings.filter(|f| f.is_file()) {
        runners::vodka_launcher(&file, &mut out);
    }
    runners::near(adjacent, "beside this launcher", &mut out);
    if let Some(up) = adjacent.parent() {
        runners::near(up, "next to this launcher's folder", &mut out);
    }
    // A portable VODKA launcher keeps its settings beside vodka.exe.
    let portable: Vec<PathBuf> = out
        .iter()
        .filter_map(|f| f.exe.parent().map(|d| d.join("launcher-config.json")))
        .filter(|f| f.is_file())
        .collect();
    for file in portable {
        runners::vodka_launcher(&file, &mut out);
    }
    // LarpNeo.exe is Neo's launcher; bin\larp.exe is the runner.
    out.retain(|f| runners::known_exe(&f.exe));
    out
}

fn plan(p: Profile, a: &Americas, local: &Path, found: &[Found]) -> Result<Plan, String> {
    let detected = a.installed_larp();
    let explicit = path(p.larp).or_else(|| env_path("LARP_EXE"));
    if let Some(p) = explicit.as_ref().filter(|p| !is_exe(p)) {
        return Err(format!("Not a runner program: {}", p.display()));
    }
    let runner = if explicit.is_some() {
        detected.ok().flatten()
    } else {
        detected?
    };
    let active_id = match (&explicit, &runner) {
        (Some(x), Some((found, id))) if x == found => Some(id.as_str()),
        (None, Some((_, id))) => Some(id.as_str()),
        _ => None,
    };
    let mut options = active_id.map(|id| a.env(id)).unwrap_or_default();
    // Folders the player chose in our settings (VODKA's Quick Play would drop them).
    let own_folders = p.local_app_data.is_some() || p.data.is_some() || p.cache.is_some();
    if let Some(shaders) = path(p.shader_replace) {
        options.insert(
            "LARP_SHADER_REPLACE".into(),
            shaders.to_string_lossy().into_owned(),
        );
    }
    if p.skip_pipeline_replay == Some(true) {
        options.insert("LARP_PIPELINES_LISTED".into(), "0".into());
    }
    let opt_path = |k: &str| path(options.get(k).map(PathBuf::from));
    let larp = match explicit.or_else(|| runner.as_ref().map(|(p, _)| p.clone())) {
        Some(exe) => exe,
        None => match found {
            [one] => one.exe.clone(),
            [] => return Err("No runner found. Run launcher.bat --setup and pick your runner's program (larp.exe, vodka.exe, victory.exe...).".into()),
            _ => return Err("Several runners found; run launcher.bat --setup to choose one.".into()),
        },
    };
    let seen = found.iter().find(|f| f.exe == larp);
    let family = runners::family(&larp)?;
    if !family.loads_mods() {
        return Err(format!(
            "{}: {}",
            larp.display(),
            family.note().unwrap_or_default()
        ));
    }
    let game = path(p.game)
        .or_else(|| env_path("LARP_GAME_DIR").map(|p| p.join("game_scarlett_master.exe")))
        .or_else(|| seen.and_then(|f| f.game.clone()))
        .or_else(|| resolve_game(&a.config))
        .or_else(|| {
            larp.parent()
                .map(|p| p.join("game_scarlett_master.exe"))
                .filter(|p| is_exe(p))
        })
        .ok_or("No game executable found. Select your existing game EXE.")?;
    if !is_exe(&game) || runners::known_exe(&game) {
        return Err(format!("Invalid game executable: {}", game.display()));
    }
    let neo = neo_root(&larp);
    let local = path(p.local_app_data).unwrap_or_else(|| {
        neo.as_ref()
            .map_or_else(|| local.to_owned(), |root| root.join("Local"))
    });
    let d = local.join("larp");
    // A mods folder the player or their launcher named.
    let named = path(p.mods)
        .or_else(|| env_path("LARP_MODS"))
        .or_else(|| env_path("LARP_MODS_DIR"))
        .or_else(|| opt_path("LARP_MODS"))
        .or_else(|| opt_path("LARP_MODS_DIR"))
        .or_else(|| seen.and_then(|f| f.extra.clone()));
    let extra = matches!(family, Family::Vodka | Family::LarpApi)
        .then_some(named.as_deref())
        .flatten();
    let list = runners::folders(family, &larp, Some(&game), &local, extra);
    let host_dir =
        runners::install_folder(family, &larp, &list).ok_or("This runner reads no mods folder.")?;
    // A folder the runner doesn't read itself only works when we start it
    // (the host is told where sixm.dll is).
    let mods = named
        .filter(|n| family == Family::Larp && !list.contains(n))
        .unwrap_or_else(|| host_dir.clone());
    let hidden = runners::hidden_copies(&list, &host_dir);
    let larp_like = matches!(family, Family::Larp | Family::LarpApi);
    // LarpCity's own scripts keep saves and shaders beside bin\ (Neo too).
    let home = neo.clone().or_else(|| {
        let root = larp.parent()?.parent()?;
        (family == Family::Larp && root.join("data").is_dir()).then(|| root.to_owned())
    });
    let data = path(p.data)
        .or_else(|| env_path("LARP_DATA_DIR"))
        .or_else(|| opt_path("LARP_DATA_DIR"))
        .or_else(|| {
            larp_like.then(|| {
                home.as_ref()
                    .map_or_else(|| d.join("data"), |root| root.join("data"))
            })
        });
    let cache = path(p.cache)
        .or_else(|| env_path("LARP_CACHE_DIR"))
        .or_else(|| opt_path("LARP_CACHE_DIR"))
        .or_else(|| {
            (larp_like && neo.is_none())
                .then(|| text_path(&a.config, "CustomCacheDir"))
                .flatten()
                .filter(|dir| dir.join("pipelines/created-pipelines.bin").is_file())
        })
        .or_else(|| {
            larp_like.then(|| {
                home.as_ref()
                    .map_or_else(|| d.join("cache"), |root| root.join("cache"))
            })
        });
    // VODKA's launcher turns its settings into the game's start settings; started
    // straight, vodka.exe gets none of them (4K, default upscaler). Hand over to it
    // when it would start the same game with the same folders.
    let ours = own_folders
        || !options.is_empty()
        || env_path("LARP_DATA_DIR").is_some()
        || env_path("LARP_CACHE_DIR").is_some();
    let quick_play = (family == Family::Vodka && !ours && mods == host_dir)
        .then(|| runners::vodka_quick_play(&larp, &game, &mods, env_path("APPDATA").as_deref()))
        .flatten();
    let version = active_id.map(|id| {
        (
            id.to_owned(),
            str_field(&a.config["InstalledVersions"], id)
                .unwrap_or("not reported")
                .to_owned(),
        )
    });
    Ok(Plan {
        larp,
        family,
        game,
        local,
        mods,
        host_dir,
        hidden,
        data,
        cache,
        options,
        runner: version,
        quick_play,
    })
}

fn prepare_port_profile(selected: &Plan) -> Result<(), String> {
    if neo_root(&selected.larp).is_some() {
        let keys = selected.local.join("larp/mods-data/sixm/keys.txt");
        fs::create_dir_all(keys.parent().unwrap()).map_err(|e| e.to_string())?;
        match OpenOptions::new().write(true).create_new(true).open(&keys) {
            Ok(mut file) => file
                .write_all(b"menu=HOME\nconsole=F8\n")
                .map_err(|e| e.to_string())?,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("Cannot prepare the Neo menu binding: {e}")),
        }
        say!("Neo: Home opens FasterMP for new profiles; existing key bindings are preserved.");
    }
    Ok(())
}
fn parse_input(label: &str) -> Result<PathBuf, String> {
    print!("{label}: ");
    io::stdout().flush().map_err(|e| e.to_string())?;
    let mut line = String::new();
    io::stdin()
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    let p = PathBuf::from(line.trim().trim_matches('"'));
    if !p.is_absolute() {
        return Err("An absolute file path is required.".into());
    }
    Ok(p)
}
fn save_profile(p: &Profile, file: &Path) -> Result<(), String> {
    fs::create_dir_all(file.parent().unwrap()).map_err(|e| e.to_string())?;
    atomic(
        file,
        &serde_json::to_vec_pretty(p).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())
}
fn update(mods: &Path, game_is_running: impl Fn() -> Result<bool, String>) -> Result<(), String> {
    #[cfg(windows)]
    use std::os::windows::fs::OpenOptionsExt;
    fs::create_dir_all(mods).map_err(|e| format!("{}: {e}", mods.display()))?;
    let mut open = OpenOptions::new();
    open.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    open.share_mode(0);
    let _lock = open
        .open(mods.join(".sixm-launcher.lock"))
        .map_err(|e| format!("Could not lock the mods folder: {e}"))?;
    let target = mods.join("sixm.dll");
    let state = mods.join(".sixm-launcher-state.json");
    let old = match read(&target, DLL_LIMIT) {
        Ok(b) => Some(b),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("Cannot read existing FasterMP DLL: {e}")),
    };
    // The game changed FasterMP to the build of the server the player plays on
    // (a server can let in only its own): the latest release would only be
    // changed back at the next join. Install takes the note away first.
    if let Some(build) = old.as_ref().and_then(|_| larp_net::same_build::pinned(mods)) {
        say!("The server you play on runs FasterMP build {build}: FasterMP is left as it is, not replaced by the latest release. Run the launcher with --install-only to put the latest release in.");
        return Ok(());
    }
    let old_hash = old.as_deref().map(sha256_hex);
    let known = json::<Manifest>(&state)
        .ok()
        .filter(|m| old_hash.as_ref() == Some(&m.sha256));
    let have = known.as_ref().map_or(0, |m| m.build);
    say!("Checking the signed FasterMP release...");
    let extras = Extras { host_receipts: Some(mods), ..Extras::default() };
    let offer = match check_with(FROM, RELEASE_KEY, have, None, extras).map_err(|e| e.message) {
        Ok(r) => r.asset,
        Err(e) if have > 0 => {
            say!("Update unavailable ({e}); keeping verified FasterMP build {have}.");
            return Ok(());
        }
        Err(e) => {
            return Err(format!(
                "Could not verify the FasterMP download: {e}. No DLL was changed."
            ));
        }
    };
    let Some((build, dll)) = offer else {
        if have == 0 {
            return Err("No verified installation found.".into());
        }
        say!("FasterMP build {have} is up to date.");
        return Ok(());
    };
    if !dll.starts_with(b"MZ") {
        return Err("The signed download is not a Windows DLL.".into());
    }
    let sha256 = sha256_hex(&dll);
    if old_hash.as_ref() != Some(&sha256) {
        if game_is_running()? {
            return Err("LARP started during the download. Close it and rerun the launcher; the DLL was not changed.".into());
        }
        if let Some(bytes) = old {
            atomic(&mods.join("sixm.dll.before-launcher.bak"), &bytes)
                .map_err(|e| format!("Could not back up FasterMP: {e}"))?;
        }
        atomic(&target, &dll)
            .map_err(|e| format!("Could not install FasterMP (is LARP closed?): {e}"))?;
    }
    let s = serde_json::to_vec(&Manifest { build, sha256 }).map_err(|e| e.to_string())?;
    atomic(&state, &s)
        .map_err(|e| format!("FasterMP installed, but version record could not be written: {e}"))?;
    say!("FasterMP build {build} verified and ready.");
    Ok(())
}
#[cfg(windows)]
fn game_running() -> Result<bool, String> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::*,
    };
    unsafe {
        let s = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if s == INVALID_HANDLE_VALUE {
            return Err("Could not check for a running runner.".into());
        }
        let mut p = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut okay = Process32FirstW(s, &mut p);
        if okay == 0 {
            CloseHandle(s);
            return Err("Could not read the Windows process list.".into());
        }
        let mut running = false;
        while okay != 0 {
            let n = p
                .szExeFile
                .iter()
                .position(|x| *x == 0)
                .unwrap_or(p.szExeFile.len());
            let name = String::from_utf16_lossy(&p.szExeFile[..n]).to_ascii_lowercase();
            if runners::EXES.contains(&name.as_str()) {
                running = true;
                break;
            }
            okay = Process32NextW(s, &mut p);
        }
        CloseHandle(s);
        Ok(running)
    }
}
#[cfg(not(windows))]
fn game_running() -> Result<bool, String> {
    Err("This launcher requires Windows.".into())
}

#[cfg(windows)]
fn open_mods_folder(folder: &Path) -> Result<(), String> {
    fs::create_dir_all(folder)
        .map_err(|e| format!("Could not create mods folder {}: {e}", folder.display()))?;
    let windows = env_path("SystemRoot").ok_or("Windows SystemRoot is unavailable.")?;
    Command::new(windows.join("explorer.exe"))
        .arg(folder)
        .spawn()
        .map_err(|e| format!("Could not open mods folder {}: {e}", folder.display()))?;
    Ok(())
}

#[cfg(not(windows))]
fn open_mods_folder(_: &Path) -> Result<(), String> {
    Err("Opening the mods folder requires Windows.".into())
}

/// Asks which runner, from a numbered list; 0 or nothing found = paste a path.
fn pick(found: &[Found]) -> Result<PathBuf, String> {
    if !found.is_empty() {
        say!("Runners found on this PC:");
        for (i, f) in found.iter().enumerate() {
            let kind = runners::family(&f.exe).map_or("unknown", Family::name);
            say!("  {}. {} ({kind}, from {})", i + 1, f.exe.display(), f.from);
        }
        print!("Type the number of the runner you play with, or 0 to paste another: ");
        io::stdout().flush().map_err(|e| e.to_string())?;
        let mut line = String::new();
        io::stdin()
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        match line.trim().parse::<usize>() {
            Ok(n) if (1..=found.len()).contains(&n) => return Ok(found[n - 1].exe.clone()),
            Ok(0) => {}
            _ => return Err("That isn't a number from the list.".into()),
        }
    }
    parse_input("Runner program (larp.exe, vodka.exe, victory.exe, MiniXS.exe, darner.exe...)")
}

fn run() -> Result<(), String> {
    let mut args = env::args_os().skip(1);
    let mut check = false;
    let mut install_only = false;
    let mut setup = false;
    let mut open_mods = false;
    let mut list = false;
    let mut mods_arg = None;
    let mut profile_arg = None;
    let mut americas_arg = None;
    let mut runner_arg = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--verify-host-package") => {
                portable_host::verify()?;
                say!("Bundled FasterMP host verified (API v4).");
                return Ok(());
            }
            Some("--help" | "-h" | "/?") => {
                say!(
                    "launcher.bat [--check | --install-only | --setup | --open-mods | --list] [--runner EXE] [--profile FILE] [--mods-dir FOLDER]"
                );
                return Ok(());
            }
            Some("--check") => check = true,
            Some("--install-only") => install_only = true,
            Some("--setup") => setup = true,
            Some("--open-mods") => open_mods = true,
            Some("--list") => list = true,
            Some("--mods-dir") => {
                let arg = args.next().ok_or("--mods-dir requires a folder")?;
                let mut folder = env::current_dir().map_err(|e| e.to_string())?;
                folder.push(arg);
                mods_arg = Some(folder);
            }
            Some("--runner") => {
                let arg = args
                    .next()
                    .ok_or("--runner requires the runner's program")?;
                let mut exe = env::current_dir().map_err(|e| e.to_string())?;
                exe.push(arg);
                runner_arg = Some(exe);
            }
            Some("--profile") => {
                profile_arg = Some(PathBuf::from(
                    args.next().ok_or("--profile requires a file")?,
                ))
            }
            Some("--americas-dir") => {
                americas_arg = Some(PathBuf::from(
                    args.next().ok_or("--americas-dir requires a folder")?,
                ))
            }
            _ => return Err(format!("Unknown option: {}", arg.to_string_lossy())),
        }
    }
    if open_mods && (check || setup || install_only) {
        return Err(
            "--open-mods cannot be combined with --check, --setup or --install-only.".into(),
        );
    }
    if check && setup {
        return Err("--check and --setup cannot be combined.".into());
    }
    let local = env_path("LOCALAPPDATA").ok_or("Windows LOCALAPPDATA is unavailable.")?;
    let default_profile = local.join("SixMLauncher/settings.json");
    let mut p = match profile_arg.as_ref() {
        Some(f) => json(f)?,
        None if default_profile.exists() => json(&default_profile)?,
        None => Profile::default(),
    };
    let saved_mods = p.mods.clone();
    if let Some(folder) = mods_arg {
        p.mods = Some(folder);
    }
    let a = Americas::load(americas_arg.unwrap_or_else(|| local.join("AmericasLauncher")));
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let adjacent = exe.parent().ok_or("Missing launcher folder")?;
    let found = discover(&a, adjacent);
    if list {
        if found.is_empty() {
            say!("No runners found. Run launcher.bat --setup and pick your runner's program.");
        }
        for f in &found {
            match runners::family(&f.exe) {
                Ok(k) => say!(
                    "{} | {} | from {}{}",
                    k.name(),
                    f.exe.display(),
                    f.from,
                    k.note().map(|n| format!(" | {n}")).unwrap_or_default()
                ),
                Err(e) => say!("{e}"),
            }
        }
        return Ok(());
    }
    if let Some(exe) = runner_arg {
        p.larp = Some(exe);
    }
    let chosen = plan(p.clone(), &a, &local, &found);
    let selected = if setup
        || (chosen.is_err() && !check && profile_arg.is_none() && io::stdin().is_terminal())
    {
        if let Err(e) = chosen.as_ref() {
            say!("{e}");
        }
        say!("Only the FasterMP launcher's own settings are saved.");
        p.larp = Some(pick(&found)?);
        let no_game = plan(p.clone(), &a, &local, &found)
            .err()
            .is_some_and(|e| e.contains("game executable"));
        if no_game {
            p.game = Some(parse_input("Game executable (game_scarlett_master.exe)")?);
        }
        let selected = plan(p.clone(), &a, &local, &found)?;
        // A per-launch override must not replace the saved mods preference.
        p.mods = saved_mods;
        save_profile(&p, &default_profile)?;
        selected
    } else {
        chosen?
    };
    describe(&selected);
    if check {
        return Ok(());
    }
    act(
        &selected,
        if open_mods {
            Act::OpenMods
        } else if install_only {
            Act::Install
        } else {
            Act::Play
        },
    )
}

#[derive(Clone, Copy, PartialEq)]
enum Act {
    Play,
    Install,
    OpenMods,
}

/// Prints what was chosen: runner, game and folders.
fn describe(selected: &Plan) {
    if let Some((id, rev)) = &selected.runner {
        say!("Americas runner: {id} ({rev})");
    }
    let own = |p: &Option<PathBuf>| {
        p.as_ref()
            .map_or("the runner's own".to_owned(), |p| p.display().to_string())
    };
    say!(
        "Runner: {} ({})\nGame: {}\nMods: {}\nSave data: {}\nShader cache: {}",
        selected.larp.display(),
        selected.family.name(),
        selected.game.display(),
        selected.mods.display(),
        own(&selected.data),
        own(&selected.cache),
    );
    say!(
        "Host: {}",
        selected.host_dir.join("sixm_host.dll").display()
    );
    for copy in &selected.hidden {
        say!(
            "Older copy, not loaded by this runner (an earlier folder wins): {}",
            copy.display()
        );
    }
    if let Some(note) = selected.family.note() {
        say!("{note}");
    }
}

/// An install (`--install-only`) is asked for by name, to put the release in
/// or to mend a broken file, so it goes ahead: the note that keeps the build of the server
/// played on is taken away. Play leaves that build in place.
fn forget_server_build(what: Act, mods: &Path) {
    if what == Act::Install {
        larp_net::same_build::unpin(mods);
    }
}

/// Installs or updates FasterMP for this runner, then starts it (or opens the
/// mods folder).
fn act(selected: &Plan, what: Act) -> Result<(), String> {
    let install_only = what == Act::Install;
    if what == Act::OpenMods {
        return open_mods_folder(&selected.mods);
    }
    if game_running()? {
        return Err(
            "Close the game and its runner before installing or launching FasterMP. No files were changed.".into(),
        );
    }
    portable_host::verify()?;
    forget_server_build(what, &selected.mods);
    update(&selected.mods, game_running)?;
    portable_host::install_in(&selected.host_dir, game_running)?;
    prepare_port_profile(selected)?;
    let Some(verb) = selected.family.start_verb() else {
        say!("FasterMP is installed in this runner's mods folder.");
        return Ok(());
    };
    if install_only {
        if selected.mods == selected.host_dir {
            say!(
                "FasterMP is installed. You can start the game from your usual launcher too; press F8 in game for FasterMP."
            );
        }
        return Ok(());
    }
    let folder = selected.game.parent().ok_or("Missing game folder")?;
    let work = selected.larp.parent().ok_or("Missing runner folder")?;
    if let Some(launcher) = &selected.quick_play {
        let mut child = Command::new(launcher);
        child
            .current_dir(work)
            .arg("--play")
            .env("SIXM_RUNNER", selected.family.word())
            .env(
                "SIXM_HOST_LOG",
                selected.local.join("larp/logs/sixm-host.log"),
            );
        child
            .spawn()
            .map_err(|e| format!("Could not start the VODKA launcher: {e}"))?;
        say!(
            "Started through the VODKA launcher (Quick Play), with your VODKA settings. Startup errors: {}",
            selected.local.join("larp/logs/sixm-host.log").display()
        );
        return Ok(());
    }
    let opts = selected
        .options
        .iter()
        .filter(|(k, _)| {
            !matches!(
                k.as_str(),
                "LARP_CACHE_DIR" | "LARP_MODS" | "LARP_MODS_DIR" | "LARP_DATA_DIR"
            )
        })
        .filter(|(k, _)| env::var_os(k).is_none());
    let mut child = Command::new(&selected.larp);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let logs = selected.local.join("larp/logs");
        fs::create_dir_all(&logs).map_err(|e| format!("Could not prepare the game log: {e}"))?;
        let mut log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(logs.join("sixm-launcher.log"))
            .map_err(|e| format!("Could not open the game log: {e}"))?;
        writeln!(
            log,
            "\n[FasterMP Launcher] Runner: {} | mods folder: {}",
            selected.family.word(),
            selected.mods.display()
        )
        .map_err(|e| format!("Could not write the game log: {e}"))?;
        child
            .creation_flags(0x08000000)
            .stdin(std::process::Stdio::null())
            .stdout(log.try_clone().map_err(|e| e.to_string())?)
            .stderr(log);
    }
    child
        .current_dir(work)
        .arg(OsStr::new(verb))
        .arg(&selected.game);
    if verb == "run" {
        child.arg("--execute");
    }
    let (on, off) = selected.family.mods_on();
    for key in off {
        child.env_remove(key);
    }
    child
        .envs(opts)
        .envs(on.iter().copied())
        .env("LOCALAPPDATA", &selected.local)
        .env("LARP_GAME_DIR", folder)
        .env("LARP_GAME_EXE", &selected.game)
        .env("SIXM_CLIENT_DLL", selected.mods.join("sixm.dll"))
        .env("SIXM_RUNNER", selected.family.word())
        .env(
            "SIXM_HOST_LOG",
            selected.local.join("larp/logs/sixm-host.log"),
        );
    match selected.family {
        Family::Larp | Family::LarpApi => {
            child
                .env("LARP_MODS", &selected.mods)
                .env("LARP_MODS_DIR", &selected.mods);
        }
        // VODKA reads one extra folder from LARP_MODS_DIR.
        Family::Vodka => {
            child.env("LARP_MODS_DIR", &selected.mods);
        }
        _ => {}
    }
    if let Some(data) = &selected.data {
        child.env("LARP_DATA_DIR", data);
    }
    if let Some(cache) = &selected.cache {
        child.env("LARP_CACHE_DIR", cache);
    }
    child
        .spawn()
        .map_err(|e| format!("Could not start the runner: {e}"))?;
    say!(
        "Runner started with the bundled FasterMP host. Startup errors: {}",
        selected.local.join("larp/logs/sixm-host.log").display()
    );
    Ok(())
}
fn main() -> ExitCode {
    #[cfg(windows)]
    if env::args_os().len() == 1 {
        return gui::run();
    }
    if let Err(e) = run() {
        eprintln!("FasterMP Launcher: {e}");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn picks_selected_larp_and_real_game_with_spaces() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let cache = root.join("Warm Cache");
        let source = root.join("runner root/sources/custom2/target/release");
        fs::create_dir_all(&source).unwrap();
        let larp = source.join("larp.exe");
        fs::write(&larp, []).unwrap();
        let folder = root.join("Game Content");
        fs::create_dir_all(&folder).unwrap();
        let game = folder.join("Game.exe");
        fs::write(&game, []).unwrap();
        let a = Americas {
            dir: root.into(),
            config: serde_json::json!({"SelectedRunnerId":"custom2","CustomRunnersDir":root.join("runner root"),
                "GameFolder":folder,"GameExe":"Game.exe","InstalledVersions":{"custom2":"r42"}}),
            options: serde_json::json!({"runners":{"custom2":{"env":{"LARP_CACHE_DIR":cache,"PATH":"denied"}}}}),
        };
        let got = plan(Profile::default(), &a, root, &[]).unwrap();
        assert_eq!(got.larp, larp);
        assert_eq!(got.game, game);
        assert_eq!(got.cache, Some(cache));
        assert_eq!(got.runner.unwrap(), ("custom2".into(), "r42".into()));
        assert!(!got.options.contains_key("PATH"));
        assert!(!got.mods.exists());
        assert!(!got.data.unwrap().exists());
    }
    /// Ticket 0056: started straight, vodka.exe got none of the VODKA launcher's
    /// settings (4K instead of the player's 2560x1440). Quick Play is used only
    /// when VODKA's saved settings start the same vodka.exe, game and mods folder
    /// (PR 799 review: `--play` takes no paths).
    #[test]
    fn vodka_starts_through_its_own_launcher_only_when_its_settings_match() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("VODKA");
        fs::create_dir_all(&dir).unwrap();
        let vodka = dir.join("vodka.exe");
        let launcher = dir.join("vodka-launcher.exe");
        let mut big = vec![0u8; 70 * 1024];
        fs::write(&vodka, &big).unwrap();
        big.extend_from_slice(b"Reading the desktop shortcut\0--play\0Play VODKA");
        fs::write(&launcher, &big).unwrap();
        // Portable: its settings beside it, so the test never reads this PC's.
        fs::write(dir.join("vodka-portable.txt"), "").unwrap();
        let games = t.path().join("Game");
        fs::create_dir_all(&games).unwrap();
        let game = games.join("game_scarlett_master.exe");
        fs::write(&game, []).unwrap();
        let other = t.path().join("Other/game_scarlett_master.exe");
        fs::create_dir_all(other.parent().unwrap()).unwrap();
        fs::write(&other, []).unwrap();
        let settings = |game_dir: &Path, mods: Option<&Path>| {
            let mut paths = serde_json::json!({"larpExe": vodka, "gameDir": game_dir});
            if let Some(m) = mods {
                paths["modsDir"] = serde_json::json!(m);
            }
            fs::write(
                dir.join("launcher-config.json"),
                serde_json::json!({ "paths": paths }).to_string(),
            )
            .unwrap();
        };
        let a = Americas {
            dir: t.path().into(),
            config: Value::Null,
            options: Value::Null,
        };
        let p = |game: &Path| Profile {
            larp: Some(vodka.clone()),
            game: Some(game.to_owned()),
            ..Default::default()
        };
        let local = t.path().join("local");
        let qp = |p: Profile| plan(p, &a, &local, &[]).unwrap().quick_play;
        // No settings at all: nothing proves what --play would start.
        assert_eq!(qp(p(&game)), None);
        // Its settings start this game with mods beside vodka.exe, where we install.
        settings(&games, None);
        let got = plan(p(&game), &a, &local, &[]).unwrap();
        assert_eq!(got.family, Family::Vodka);
        assert_eq!(got.mods, dir.join("mods"));
        assert_eq!(got.quick_play, Some(launcher.clone()));
        // The player picked another game here: VODKA would start its saved one.
        assert_eq!(qp(p(&other)), None);
        // VODKA loads from an extra mods folder we don't install to.
        settings(&games, Some(&t.path().join("Elsewhere")));
        assert_eq!(qp(p(&game)), None);
        // The player picked a mods folder here that VODKA's settings don't name.
        settings(&games, None);
        let picked = Profile {
            mods: Some(t.path().join("Picked")),
            ..p(&game)
        };
        assert_eq!(qp(picked), None);
        // Our own data folder: VODKA's launcher would use its own.
        let ours = Profile {
            data: Some(t.path().join("D")),
            ..p(&game)
        };
        assert_eq!(qp(ours), None);
        // A launcher from before Quick Play.
        fs::write(&launcher, vec![0u8; 70 * 1024]).unwrap();
        assert_eq!(qp(p(&game)), None);
    }

    #[test]
    fn larpcity_keeps_its_own_saves_and_gets_sixm_beside_bin() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("Larp");
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::create_dir_all(root.join("data")).unwrap();
        let larp = root.join("bin/larp.exe");
        fs::write(&larp, []).unwrap();
        let game = t.path().join("game.exe");
        fs::write(&game, []).unwrap();
        let a = Americas {
            dir: t.path().into(),
            config: Value::Null,
            options: Value::Null,
        };
        let p = Profile {
            larp: Some(larp),
            game: Some(game),
            ..Default::default()
        };
        let got = plan(p, &a, &t.path().join("local"), &[]).unwrap();
        assert_eq!(got.data, Some(root.join("data")));
        assert_eq!(got.cache, Some(root.join("cache")));
        assert_eq!(got.mods, root.join("mods"));
        assert_eq!(got.host_dir, root.join("mods"));
    }

    #[test]
    fn does_not_use_another_americas_runner_or_traverse_id() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let other = root.join("sources/custom/target/release");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("victory.exe"), []).unwrap();
        let a = Americas {
            dir: root.into(),
            config: serde_json::json!({"SelectedRunnerId":"../custom","InstalledVersions":{"../custom":"x"}}),
            options: Value::Null,
        };
        assert!(a.installed_larp().unwrap().is_none());
    }
    #[test]
    fn neo_defaults_keep_cache_separate_and_preserve_existing_bindings() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let neo = root.join("LarpNeo");
        fs::create_dir_all(neo.join("bin")).unwrap();
        let larp = neo.join("bin/larp.exe");
        let game = root.join("game.exe");
        fs::write(&larp, []).unwrap();
        fs::write(&game, []).unwrap();
        fs::write(neo.join("README-NEO.txt"), "Neo").unwrap();
        let regular_cache = root.join("regular-cache");
        fs::create_dir_all(regular_cache.join("pipelines")).unwrap();
        fs::write(
            regular_cache.join("pipelines/created-pipelines.bin"),
            "keep",
        )
        .unwrap();
        let a = Americas {
            dir: root.into(),
            config: serde_json::json!({"CustomCacheDir":regular_cache}),
            options: Value::Null,
        };
        let selected = plan(
            Profile {
                larp: Some(larp),
                game: Some(game),
                ..Default::default()
            },
            &a,
            root,
            &[],
        )
        .unwrap();
        assert_eq!(selected.cache, Some(neo.join("cache")));
        assert_eq!(selected.data, Some(neo.join("data")));
        assert_eq!(selected.local, neo.join("Local"));
        prepare_port_profile(&selected).unwrap();
        let keys = selected.local.join("larp/mods-data/sixm/keys.txt");
        assert!(fs::read_to_string(&keys).unwrap().contains("menu=HOME"));
        fs::write(&keys, "menu=F9\n").unwrap();
        prepare_port_profile(&selected).unwrap();
        assert_eq!(fs::read_to_string(keys).unwrap(), "menu=F9\n");
        assert_eq!(
            fs::read(regular_cache.join("pipelines/created-pipelines.bin")).unwrap(),
            b"keep"
        );
    }
    #[test]
    fn the_build_of_the_server_played_on_is_left_in_place() {
        let root = tempfile::tempdir().unwrap();
        let mods = root.path().join("mods");
        fs::create_dir(&mods).unwrap();
        let dll = mods.join("sixm.dll");
        fs::write(&dll, b"The server's build").unwrap();
        larp_net::same_build::pin(&mods, 200).unwrap();
        // Nothing is asked of the release page, and nothing is installed.
        update(&mods, || panic!("no install while the note is there")).unwrap();
        assert_eq!(fs::read(&dll).unwrap(), b"The server's build");
        assert!(!mods.join(".sixm-launcher-state.json").exists());
        // Play keeps the note. Install takes it away, so the release is
        // checked and put in as ever, over a broken file too.
        forget_server_build(Act::Play, &mods);
        assert_eq!(larp_net::same_build::pinned(&mods), Some(200));
        forget_server_build(Act::Install, &mods);
        assert_eq!(larp_net::same_build::pinned(&mods), None);
    }
    #[test]
    #[ignore = "downloads the current signed FasterMP release, without changing the real game"]
    fn signed_install_second_launch_is_noop_and_preserves_files() {
        let root = tempfile::tempdir().unwrap();
        let mods = root.path().join("mods");
        let data = root.path().join("data");
        let cache = root.path().join("cache");
        for dir in [&mods, &data, &cache] {
            fs::create_dir(dir).unwrap();
        }
        let save = data.join("save.bin");
        fs::write(&save, b"Existing save").unwrap();
        let shader = cache.join("pipelines.bin");
        fs::write(&shader, b"Existing shader cache").unwrap();
        let dll = mods.join("sixm.dll");
        fs::write(&dll, b"Old local copy").unwrap();
        let other = mods.join("another.dll");
        fs::write(&other, b"Separate mod").unwrap();
        update(&mods, || Ok(false)).unwrap();
        let bytes = fs::read(&dll).unwrap();
        assert!(bytes.starts_with(b"MZ"));
        let stamp = fs::metadata(&dll).unwrap().modified().unwrap();
        let marker = json::<Manifest>(&mods.join(".sixm-launcher-state.json")).unwrap();
        assert!(marker.build >= 56);
        assert_eq!(marker.sha256, sha256_hex(&bytes));
        assert_eq!(
            fs::read(mods.join("sixm.dll.before-launcher.bak")).unwrap(),
            b"Old local copy"
        );
        update(&mods, || {
            panic!("Already current: no install should be attempted")
        })
        .unwrap();
        assert_eq!(fs::metadata(&dll).unwrap().modified().unwrap(), stamp);
        assert_eq!(fs::read(save).unwrap(), b"Existing save");
        assert_eq!(fs::read(shader).unwrap(), b"Existing shader cache");
        assert_eq!(fs::read(other).unwrap(), b"Separate mod");
    }
}
