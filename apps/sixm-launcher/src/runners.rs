//! The runners players already use, and where each one loads mods from.
//!
//! Every runner below loads `.dll` files from fixed `mods` folders before the
//! title runs, skipping a file name it has already seen in an earlier folder.
//! Only our own larp gives a mod the larp mod API; everywhere else
//! `sixm_host.dll` brings it, and it finds `sixm.dll` beside itself. So both
//! files go into one folder: the first folder the runner reads that already
//! holds either of them (an update in place, also of a copy another installer
//! made), else the runner's own folder. A copy in a later folder is never
//! loaded, because the earlier name wins.
//!
//! Facts from each runner's public source (read 2026-12-15); no code taken.

use serde_json::Value;
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    /// larp, LarpCity, larp-amd, dilih, Frontier, Nerr, GTX, Neo's bin\larp.exe.
    Larp,
    /// The original FasterMP runner (our larp, with the mod API): mods only from
    /// the folder LARP_MODS names, off when it isn't set.
    LarpApi,
    /// larp.exe builds without a mod loader (CNF Larp, Gimzzy).
    NoLoader,
    Vodka,
    MiniXs,
    Darner,
    Jaxe,
    /// ReVIctory's victory.exe: mods only with VICTORY_MODS=1.
    ReVictory,
    /// OceanDrive, kilo-nvidia, FoxHound: %LOCALAPPDATA%\victory\mods only.
    Victory,
    /// A program we don't know by name or by what it reads, beside a mods
    /// folder that already holds mods (LMB, new forks): install only.
    Other,
}

impl Family {
    pub fn name(self) -> &'static str {
        match self {
            Family::Larp => "LarpCity / larp",
            Family::LarpApi => "larp with the FasterMP mod API",
            Family::NoLoader => "a larp build without a mod loader (CNF Larp, Gimzzy)",
            Family::Vodka => "VODKA",
            Family::MiniXs => "MiniXS",
            Family::Darner => "Darner",
            Family::Jaxe => "Jaxe",
            Family::ReVictory => "ReVIctory",
            Family::Victory => "OceanDrive / kilo-nvidia / FoxHound",
            Family::Other => "a runner with its own mods folder",
        }
    }
    /// One short word for the server's join stats and the log.
    pub fn word(self) -> &'static str {
        match self {
            Family::Larp | Family::LarpApi => "larp",
            Family::NoLoader => "noloader",
            Family::Vodka => "vodka",
            Family::MiniXs => "minixs",
            Family::Darner => "darner",
            Family::Jaxe => "jaxe",
            Family::ReVictory => "revictory",
            Family::Victory => "victory",
            Family::Other => "other",
        }
    }
    pub fn loads_mods(self) -> bool {
        self != Family::NoLoader
    }
    /// Starting it ourselves: the word before the game's path. Jaxe's command
    /// line isn't known: install only.
    pub fn start_verb(self) -> Option<&'static str> {
        match self {
            Family::MiniXs => Some("play"),
            Family::Jaxe | Family::NoLoader | Family::Other => None,
            _ => Some("run"),
        }
    }
    /// Variables to set and to clear so this start loads mods.
    pub fn mods_on(
        self,
    ) -> (
        &'static [(&'static str, &'static str)],
        &'static [&'static str],
    ) {
        match self {
            Family::Larp | Family::LarpApi | Family::Vodka | Family::MiniXs => {
                (&[("LARP_NO_MODS", "0")], &[])
            }
            Family::Darner => (&[], &["DARNER_NO_MODS"]),
            Family::Jaxe => (&[], &["JAXE_NO_MODS"]),
            Family::ReVictory => (&[("VICTORY_MODS", "1")], &["VICTORY_NO_MODS"]),
            Family::Victory => (&[], &["VICTORY_NO_MODS"]),
            Family::NoLoader | Family::Other => (&[], &[]),
        }
    }
    /// A plain line for players about anything special.
    pub fn note(self) -> Option<&'static str> {
        match self {
            Family::NoLoader => Some(
                "This runner can't load mods, so FasterMP can't run on it. Use LarpCity, VODKA or another runner from the list in the README.",
            ),
            Family::ReVictory => Some(
                "ReVIctory loads mods only when VICTORY_MODS=1 is set, and its own launcher clears it: start the game from the FasterMP launcher.",
            ),
            Family::Jaxe => Some(
                "Start Jaxe the way you always do, with mods turned on in its launcher's settings.",
            ),
            Family::Other => Some(
                "FasterMP goes into this runner's mods folder: start the game the way you always do, with mods turned on.",
            ),
            Family::LarpApi => Some(
                "This larp loads mods only from the folder LARP_MODS names: start it from the FasterMP launcher, which sets it.",
            ),
            _ => None,
        }
    }
}

/// Program names we know, lower case.
pub const EXES: &[&str] = &[
    "larp.exe",
    "vodka.exe",
    "minixs.exe",
    "darner.exe",
    "jaxe.exe",
    "victory.exe",
    "foxhound.exe",
];

pub fn known_exe(p: &Path) -> bool {
    p.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| EXES.contains(&n.to_ascii_lowercase().as_str()))
}

/// What a program file says about itself: the names of the variables it reads.
#[derive(Default)]
struct Marks {
    read: bool,
    larp_no_mods: bool,
    larp_mods: bool,
    larp_mods_dir: bool,
    darner: bool,
    jaxe: bool,
    victory_mods: bool,
    revictory: bool,
    victory: bool,
}

const MARK_LIMIT: u64 = 512 * 1024 * 1024;

fn marks(exe: &Path) -> Marks {
    let mut bytes = Vec::new();
    let read = File::open(exe)
        .and_then(|f| f.take(MARK_LIMIT).read_to_end(&mut bytes))
        .is_ok();
    // An empty or tiny file (a test's stand-in) tells nothing.
    if !read || bytes.len() < 64 * 1024 {
        return Marks::default();
    }
    let has = |needle: &[u8]| memfind(&bytes, needle);
    Marks {
        read: true,
        larp_no_mods: has(b"LARP_NO_MODS"),
        larp_mods: has(b"LARP_MODS"),
        larp_mods_dir: has(b"LARP_MODS_DIR"),
        darner: has(b"DARNER_NO_MODS"),
        jaxe: has(b"JAXE_NO_MODS"),
        victory_mods: has(b"VICTORY_MODS"),
        revictory: has(b"revictory"),
        victory: has(b"VICTORY_DATA_DIR") || has(b"VICTORY_HOME"),
    }
}

fn memfind(hay: &[u8], needle: &[u8]) -> bool {
    let first = needle[0];
    let mut at = 0;
    while let Some(i) = hay[at..].iter().position(|b| *b == first) {
        let s = at + i;
        if hay[s..].starts_with(needle) {
            return true;
        }
        at = s + 1;
    }
    false
}

/// A `mods` folder beside the program (or beside its `bin\`) that holds a
/// mod or the host's log: proof the runner loads mods, whatever it reads.
fn mods_in_use(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    [Some(dir.join("mods")), dir.parent().map(|r| r.join("mods"))]
        .into_iter()
        .flatten()
        .find(|m| {
            std::fs::read_dir(m).is_ok_and(|rd| {
                rd.flatten().take(500).any(|e| {
                    let n = e.file_name().to_string_lossy().to_ascii_lowercase();
                    n.ends_with(".dll") || n == "sixm-host.log"
                })
            })
        })
}

/// What the launcher looks for, for messages.
pub const LOOKED_FOR: &str = "larp.exe, vodka.exe, MiniXS.exe, darner.exe, jaxe.exe, victory.exe or Foxhound.exe, or another program beside a mods folder that holds mods";

/// Which runner a program is: by its name, then by what it reads. Remembered,
/// so the window can ask again for free.
pub fn family(exe: &Path) -> Result<Family, String> {
    static SEEN: std::sync::Mutex<Vec<(PathBuf, Result<Family, String>)>> =
        std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((_, f)) = seen.iter().find(|(p, _)| p == exe) {
        return f.clone();
    }
    let f = family_of(exe);
    seen.push((exe.to_owned(), f.clone()));
    f
}

fn family_of(exe: &Path) -> Result<Family, String> {
    let name = exe
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let m = marks(exe);
    Ok(match name.as_str() {
        "vodka.exe" => Family::Vodka,
        "minixs.exe" => Family::MiniXs,
        "darner.exe" => Family::Darner,
        "jaxe.exe" => Family::Jaxe,
        "foxhound.exe" => Family::Victory,
        "victory.exe" if m.revictory && m.victory_mods => Family::ReVictory,
        "victory.exe" => Family::Victory,
        "larp.exe" if m.read && !m.larp_no_mods && m.larp_mods => Family::LarpApi,
        // A build without LARP_NO_MODS whose mods folder is in use loads mods
        // some other way (LMB): not "can't load mods".
        "larp.exe" if m.read && !m.larp_no_mods && mods_in_use(exe).is_none() => Family::NoLoader,
        "larp.exe" => Family::Larp,
        _ if m.darner => Family::Darner,
        _ if m.jaxe => Family::Jaxe,
        _ if m.revictory && m.victory_mods => Family::ReVictory,
        _ if m.victory => Family::Victory,
        // VODKA reads LARP_MODS_DIR and only the folder beside itself.
        _ if m.larp_no_mods && m.larp_mods_dir => Family::Vodka,
        _ if m.larp_no_mods => Family::Larp,
        _ if mods_in_use(exe).is_some() => Family::Other,
        _ => {
            return Err(format!(
                "{} isn't a runner FasterMP knows, and there's no mods folder with mods beside it. Looked for {LOOKED_FOR}.",
                exe.display()
            ));
        }
    })
}

/// The folders a runner reads mods from, in its order. `extra` is a folder its
/// launcher passes (VODKA's LARP_MODS_DIR); `game` the game's program.
pub fn folders(
    f: Family,
    exe: &Path,
    game: Option<&Path>,
    local: &Path,
    extra: Option<&Path>,
) -> Vec<PathBuf> {
    let dir = exe.parent().unwrap_or(Path::new(""));
    // The folder above the program's: larp's `bin\` layout.
    let root = dir.parent().map(|r| r.join("mods"));
    let mut out = Vec::new();
    match f {
        Family::Larp | Family::MiniXs => {
            out.extend(root);
            out.push(dir.join("mods"));
            out.push(local.join("larp/mods"));
        }
        Family::Darner | Family::Jaxe => {
            out.extend(root);
            out.push(dir.join("mods"));
            out.push(local.join(if f == Family::Darner {
                "darner/mods"
            } else {
                "jaxe/mods"
            }));
        }
        Family::Vodka => {
            out.extend(extra.map(Path::to_owned));
            out.push(dir.join("mods"));
        }
        Family::ReVictory => {
            out.extend(game.and_then(Path::parent).map(|g| g.join("mods")));
            out.push(local.join("revictory/mods"));
        }
        Family::Victory => out.push(local.join("victory/mods")),
        // Whatever we name in LARP_MODS; the usual folder otherwise.
        Family::LarpApi => out.push(extra.map_or_else(|| local.join("larp/mods"), Path::to_owned)),
        Family::Other => out.extend(mods_in_use(exe)),
        Family::NoLoader => {}
    }
    let mut seen = Vec::<String>::new();
    out.retain(|p| {
        let k = p.to_string_lossy().to_ascii_lowercase().replace('/', "\\");
        let new = !seen.contains(&k);
        seen.push(k);
        new
    });
    out
}

/// The folder a fresh install goes to: the runner's own, next to it.
fn preferred(f: Family, exe: &Path, list: &[PathBuf]) -> Option<PathBuf> {
    let dir = exe.parent()?;
    let in_bin = dir
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("bin"));
    match f {
        // Beside bin\, where AmericasLauncher puts it too.
        Family::Larp | Family::MiniXs | Family::Darner | Family::Jaxe if in_bin => {
            dir.parent().map(|r| r.join("mods"))
        }
        Family::Larp | Family::MiniXs | Family::Darner | Family::Jaxe => Some(dir.join("mods")),
        // The player's own LARP_MODS_DIR comes first, else beside vodka.exe.
        Family::Vodka => list.first().cloned(),
        // Not the game's own folder: it may be read-only.
        Family::ReVictory | Family::Victory | Family::LarpApi => list.last().cloned(),
        Family::Other => list.first().cloned(),
        Family::NoLoader => None,
    }
}

/// Where both DLLs go: the first folder read that already has a copy, else the
/// preferred one.
pub fn install_folder(f: Family, exe: &Path, list: &[PathBuf]) -> Option<PathBuf> {
    list.iter()
        .find(|d| d.join("sixm.dll").is_file() || d.join("sixm_host.dll").is_file())
        .cloned()
        .or_else(|| preferred(f, exe, list))
}

/// Copies in folders read after `chosen`: never loaded, left alone, but named.
pub fn hidden_copies(list: &[PathBuf], chosen: &Path) -> Vec<PathBuf> {
    list.iter()
        .skip_while(|d| d.as_path() != chosen)
        .skip(1)
        .flat_map(|d| [d.join("sixm.dll"), d.join("sixm_host.dll")])
        .filter(|p| p.is_file())
        .collect()
}

/// A runner found on this PC.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub exe: PathBuf,
    /// Where we heard of it.
    pub from: String,
    /// A mods folder its launcher passes (VODKA's LARP_MODS_DIR).
    pub extra: Option<PathBuf>,
    /// The game its launcher starts, when the settings say.
    pub game: Option<PathBuf>,
}

/// The programs in `dir`, `dir\bin` and `dir\target\release`.
fn exes_in(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for sub in ["", "bin", "target/release"] {
        let d = if sub.is_empty() {
            dir.to_owned()
        } else {
            dir.join(sub)
        };
        for name in [
            "larp.exe",
            "vodka.exe",
            "MiniXS.exe",
            "darner.exe",
            "jaxe.exe",
            "victory.exe",
            "Foxhound.exe",
        ] {
            let p = d.join(name);
            if p.is_file() {
                out.push(p);
            }
        }
    }
    out
}

/// Runners in a folder the player picked: the programs we know by name in it,
/// `bin\` or `target\release`, else any other program there that says what
/// it is or sits beside a mods folder in use (not the game, not uninstallers).
pub fn in_folder(dir: &Path) -> Vec<PathBuf> {
    let known = exes_in(dir);
    if !known.is_empty() {
        return known;
    }
    let mut out: Vec<(bool, PathBuf)> = ["", "bin", "target/release"]
        .iter()
        .filter_map(|s| std::fs::read_dir(dir.join(s)).ok())
        .flat_map(|rd| rd.flatten().take(200).map(|e| e.path()))
        .filter(|p| {
            let n = p.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
            n.ends_with(".exe")
                && !["game_scarlett", "unins", "sixm", "crash", "setup"]
                    .iter()
                    .any(|w| n.contains(w))
        })
        .filter_map(|p| family(&p).ok().map(|f| (f == Family::Other, p)))
        .collect();
    // Programs that say what they are first; launchers last.
    out.sort_by_key(|(other, p)| {
        let n = p.to_string_lossy().to_ascii_lowercase();
        (*other, n.contains("launcher"))
    });
    out.into_iter().map(|(_, p)| p).collect()
}

/// The runner the player means by a path: the program itself, or one found in
/// the folder picked (or the folder of any file in it, like its launcher).
pub fn resolve_pick(p: &Path) -> Result<PathBuf, String> {
    if p.is_file() && known_exe(p) {
        return Ok(p.to_owned());
    }
    let dir = if p.is_dir() { p } else { p.parent().unwrap_or(p) };
    // A runner we know by name beside it wins over the file itself (its launcher).
    if let Some(exe) = exes_in(dir).into_iter().next() {
        return Ok(exe);
    }
    let exe = p.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe"));
    if exe && p.is_file() && family(p).is_ok() {
        return Ok(p.to_owned());
    }
    let mut found = in_folder(dir);
    // A file in bin\ or the runner's own launcher one level up.
    if found.is_empty()
        && let Some(up) = dir.parent()
    {
        found = in_folder(up);
    }
    found.into_iter().next().ok_or_else(|| {
        format!(
            "No runner in {}. Looked for {LOOKED_FOR}. Pick the folder your runner is in.",
            dir.display()
        )
    })
}

/// Runners named anywhere in a launcher's settings: any absolute path to a
/// known program, or a folder holding one.
pub fn from_settings(v: &Value, from: &str, out: &mut Vec<Found>) {
    fn walk(v: &Value, depth: u32, from: &str, out: &mut Vec<Found>) {
        if depth > 6 {
            return;
        }
        match v {
            Value::String(s) => {
                let p = PathBuf::from(s.trim());
                if !p.is_absolute() || s.contains('\0') {
                    return;
                }
                if known_exe(&p) && p.is_file() {
                    push(out, p, from, None);
                } else if p.is_dir() {
                    for exe in exes_in(&p) {
                        push(out, exe, from, None);
                    }
                }
            }
            Value::Array(a) => a.iter().for_each(|v| walk(v, depth + 1, from, out)),
            Value::Object(o) => o.values().for_each(|v| walk(v, depth + 1, from, out)),
            _ => {}
        }
    }
    walk(v, 0, from, out);
}

pub fn push(out: &mut Vec<Found>, exe: PathBuf, from: &str, extra: Option<PathBuf>) {
    let key = |p: &Path| p.to_string_lossy().to_ascii_lowercase().replace('/', "\\");
    if let Some(have) = out.iter_mut().find(|f| key(&f.exe) == key(&exe)) {
        if have.extra.is_none() {
            have.extra = extra;
        }
        return;
    }
    out.push(Found {
        exe,
        from: from.to_owned(),
        extra,
        game: None,
    });
}

/// Where a runner found in the VODKA launcher's settings came from.
pub const VODKA_LAUNCHER: &str = "the VODKA launcher";

/// The VODKA launcher beside `vodka`, if it has Quick Play (`--play`, since
/// VODKA 0.7.2) and its saved settings start this very `vodka`, `game` and
/// mods folder. `--play` takes no paths: it starts what the launcher has
/// saved, so anything we can't prove the same keeps the direct start.
/// `roaming` is %APPDATA% (the launcher's settings unless it is portable).
pub fn vodka_quick_play(
    vodka: &Path,
    game: &Path,
    mods: &Path,
    roaming: Option<&Path>,
) -> Option<PathBuf> {
    let dir = vodka.parent()?;
    let launcher = dir.join("vodka-launcher.exe");
    let mut bytes = Vec::new();
    File::open(&launcher)
        .and_then(|f| f.take(MARK_LIMIT).read_to_end(&mut bytes))
        .ok()?;
    if bytes.len() < 64 * 1024 || !memfind(&bytes, b"--play") {
        return None;
    }
    // A portable VODKA keeps its settings beside the launcher.
    let config = if dir.join("vodka-portable.txt").is_file() {
        dir.join("launcher-config.json")
    } else {
        roaming?.join("app.skuza.vodka/launcher-config.json")
    };
    let v = crate::json::<Value>(&config).ok()?;
    let paths = &v["paths"];
    let text = |k: &str| {
        paths[k]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    };
    // The vodka.exe it starts: the one named, else the one beside it.
    let exe = text("larpExe").unwrap_or_else(|| dir.join("vodka.exe"));
    let its_game = text("gameDir")?.join("game_scarlett_master.exe");
    // Where it loads mods from first: its extra folder, else mods beside vodka.exe.
    let its_mods = text("modsDir").unwrap_or_else(|| dir.join("mods"));
    (same_path(&exe, vodka) && same_path(&its_game, game) && same_path(&its_mods, mods))
        .then_some(launcher)
}

/// The same file or folder, as Windows compares names: any case, either slash.
pub fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    a.is_absolute() && b.is_absolute() && norm(a) == norm(b)
}

/// The VODKA launcher's settings: `launcher-config.json` beside it (portable)
/// or in its settings folder. Gives its vodka.exe and its extra mods folder.
pub fn vodka_launcher(file: &Path, out: &mut Vec<Found>) {
    let Ok(v) = crate::json::<Value>(file) else {
        return;
    };
    let paths = &v["paths"];
    let text = |k: &str| {
        paths[k]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let extra = text("modsDir");
    let exe = text("larpExe").filter(|p| p.is_file()).or_else(|| {
        file.parent()
            .map(|d| d.join("vodka.exe"))
            .filter(|p| p.is_file())
    });
    if let Some(exe) = exe {
        let game = text("gameDir")
            .map(|d| d.join("game_scarlett_master.exe"))
            .filter(|p| p.is_file());
        push(out, exe.clone(), VODKA_LAUNCHER, extra);
        if let Some(f) = out.iter_mut().find(|f| f.exe == exe) {
            f.game = f.game.take().or(game);
        }
    }
}

/// Programs near a folder: in it, `bin\`, and one level of folders below it.
pub fn near(dir: &Path, from: &str, out: &mut Vec<Found>) {
    for exe in exes_in(dir) {
        push(out, exe, from, None);
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten().take(200) {
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            for exe in exes_in(&e.path()) {
                push(out, exe, from, None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn exe(path: &Path, marks: &[&str]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut bytes = vec![0u8; 70 * 1024];
        for m in marks {
            bytes.extend_from_slice(m.as_bytes());
            bytes.push(0);
        }
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn tells_runners_apart_by_name_and_by_what_they_read() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        exe(&p("a/larp.exe"), &["LARP_NO_MODS", "LARP_DATA_DIR"]);
        exe(&p("cnf/larp.exe"), &["LARP_DATA_DIR"]);
        exe(&p("api/larp.exe"), &["LARP_MODS", "LARP_MODS_WATCH"]);
        exe(
            &p("r/victory.exe"),
            &["VICTORY_MODS", "VICTORY_NO_MODS", "revictory"],
        );
        exe(&p("o/victory.exe"), &["VICTORY_DATA_DIR"]);
        exe(&p("x/fork.exe"), &["DARNER_NO_MODS"]);
        exe(&p("y/vodka2.exe"), &["LARP_NO_MODS", "LARP_MODS_DIR"]);
        exe(&p("z/other.exe"), &["nothing"]);
        assert_eq!(family(&p("a/larp.exe")).unwrap(), Family::Larp);
        assert_eq!(family(&p("cnf/larp.exe")).unwrap(), Family::NoLoader);
        assert_eq!(family(&p("api/larp.exe")).unwrap(), Family::LarpApi);
        assert_eq!(family(&p("r/victory.exe")).unwrap(), Family::ReVictory);
        assert_eq!(family(&p("o/victory.exe")).unwrap(), Family::Victory);
        assert_eq!(family(&p("x/fork.exe")).unwrap(), Family::Darner);
        assert_eq!(family(&p("y/vodka2.exe")).unwrap(), Family::Vodka);
        assert!(family(&p("z/other.exe")).is_err());
        // A stand-in with nothing in it goes by its name.
        fs::create_dir_all(p("e")).unwrap();
        fs::write(p("e/larp.exe"), []).unwrap();
        assert_eq!(family(&p("e/larp.exe")).unwrap(), Family::Larp);
        assert!(!Family::NoLoader.loads_mods());
        assert_eq!(Family::ReVictory.mods_on().0, &[("VICTORY_MODS", "1")]);
    }

    #[test]
    fn folders_follow_each_runner_and_installs_land_where_it_reads() {
        let t = tempfile::tempdir().unwrap();
        let local = t.path().join("local");
        let city = t.path().join("Larp/bin/larp.exe");
        let list = folders(Family::Larp, &city, None, &local, None);
        assert_eq!(
            list,
            vec![
                t.path().join("Larp/mods"),
                t.path().join("Larp/bin/mods"),
                local.join("larp/mods")
            ]
        );
        assert_eq!(
            install_folder(Family::Larp, &city, &list).unwrap(),
            t.path().join("Larp/mods")
        );
        // An older launcher put the host in bin\mods: both go there now.
        fs::create_dir_all(t.path().join("Larp/bin/mods")).unwrap();
        fs::write(t.path().join("Larp/bin/mods/sixm_host.dll"), b"old").unwrap();
        fs::create_dir_all(local.join("larp/mods")).unwrap();
        fs::write(local.join("larp/mods/sixm.dll"), b"old").unwrap();
        let chosen = install_folder(Family::Larp, &city, &list).unwrap();
        assert_eq!(chosen, t.path().join("Larp/bin/mods"));
        assert_eq!(
            hidden_copies(&list, &chosen),
            vec![local.join("larp/mods/sixm.dll")]
        );

        let vodka = t.path().join("VODKA/vodka.exe");
        let extra = t.path().join("VODKA mods");
        let list = folders(Family::Vodka, &vodka, None, &local, Some(&extra));
        assert_eq!(list, vec![extra.clone(), t.path().join("VODKA/mods")]);
        assert_eq!(install_folder(Family::Vodka, &vodka, &list).unwrap(), extra);
        let list = folders(Family::Vodka, &vodka, None, &local, None);
        assert_eq!(
            install_folder(Family::Vodka, &vodka, &list).unwrap(),
            t.path().join("VODKA/mods")
        );

        let game = t.path().join("Game/game_scarlett_master.exe");
        let rv = t.path().join("Game/victory.exe");
        let list = folders(Family::ReVictory, &rv, Some(&game), &local, None);
        assert_eq!(
            list,
            vec![t.path().join("Game/mods"), local.join("revictory/mods")]
        );
        assert_eq!(
            install_folder(Family::ReVictory, &rv, &list).unwrap(),
            local.join("revictory/mods")
        );
        let list = folders(Family::Victory, &rv, Some(&game), &local, None);
        assert_eq!(list, vec![local.join("victory/mods")]);
        assert!(install_folder(Family::NoLoader, &city, &[]).is_none());
    }

    /// Install complaints 12-16..12-19: runners not found (LMB, forks), a
    /// larp build called "can't load mods" though its mods folder was in use.
    #[test]
    fn a_runner_is_found_by_its_mods_folder_and_by_a_picked_folder() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        // A fork with a name we don't know, beside a mods folder with a mod.
        exe(&p("LMB/LMB.exe"), &["nothing"]);
        fs::create_dir_all(p("LMB/mods")).unwrap();
        fs::write(p("LMB/mods/trainer.dll"), b"MZ").unwrap();
        assert_eq!(family(&p("LMB/LMB.exe")).unwrap(), Family::Other);
        let list = folders(Family::Other, &p("LMB/LMB.exe"), None, t.path(), None);
        assert_eq!(list, vec![p("LMB/mods")]);
        assert_eq!(
            install_folder(Family::Other, &p("LMB/LMB.exe"), &list),
            Some(p("LMB/mods"))
        );
        assert!(Family::Other.start_verb().is_none());
        // A larp.exe that doesn't read LARP_NO_MODS but whose mods are in use.
        exe(&p("fork/bin/larp.exe"), &["LARP_DATA_DIR"]);
        fs::create_dir_all(p("fork/mods")).unwrap();
        fs::write(p("fork/mods/sixm-host.log"), b"host: DLL loaded").unwrap();
        assert_eq!(family(&p("fork/bin/larp.exe")).unwrap(), Family::Larp);
        // Picking a folder, or any file in it, finds the runner; the runner's
        // own launcher beside it isn't taken for the runner.
        exe(&p("V/vodka.exe"), &[]);
        exe(&p("V/vodka-launcher.exe"), &["LARP_NO_MODS", "LARP_MODS_DIR"]);
        assert_eq!(resolve_pick(&p("V")).unwrap(), p("V/vodka.exe"));
        assert_eq!(resolve_pick(&p("V/vodka-launcher.exe")).unwrap(), p("V/vodka.exe"));
        assert_eq!(resolve_pick(&p("LMB")).unwrap(), p("LMB/LMB.exe"));
        assert_eq!(resolve_pick(&p("fork")).unwrap(), p("fork/bin/larp.exe"));
        fs::write(p("LMB/readme.txt"), b"").unwrap();
        assert_eq!(resolve_pick(&p("LMB/readme.txt")).unwrap(), p("LMB/LMB.exe"));
        fs::create_dir_all(p("empty")).unwrap();
        let e = resolve_pick(&p("empty")).unwrap_err();
        assert!(e.contains("Looked for") && e.contains("vodka.exe"), "{e}");
    }

    #[test]
    fn finds_runners_in_launcher_settings_without_doubles() {
        let t = tempfile::tempdir().unwrap();
        let vodka = t.path().join("VODKA/vodka.exe");
        exe(&vodka, &[]);
        let city = t.path().join("City/bin/larp.exe");
        exe(&city, &[]);
        let mut out = Vec::new();
        let config = serde_json::json!({"CnfCommunityFolder": t.path().join("City"), "Nested": {"list": [vodka.clone(), "relative\\larp.exe", 4]}});
        from_settings(&config, "AmericasLauncher", &mut out);
        assert_eq!(out.len(), 2);
        let cfg = t.path().join("VODKA/launcher-config.json");
        fs::write(
            &cfg,
            serde_json::json!({"paths": {"larpExe": vodka, "modsDir": t.path().join("M")}})
                .to_string(),
        )
        .unwrap();
        vodka_launcher(&cfg, &mut out);
        assert_eq!(out.len(), 2);
        assert_eq!(
            out.iter().find(|f| f.exe == vodka).unwrap().extra,
            Some(t.path().join("M"))
        );
        let mut near_out = Vec::new();
        near(t.path(), "beside the launcher", &mut near_out);
        assert_eq!(near_out.len(), 2);
    }
}
