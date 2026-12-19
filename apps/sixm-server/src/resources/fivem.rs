//! A FiveM resource's folder (one with an `fxmanifest.lua` and no
//! `resource.toml`) as sixm's: its patterns become files, and what sixm
//! can't use is left out and named.

use std::collections::BTreeSet;
use std::path::{Component, Path};

use mlua::Value;
use sixm_script::{Vm, fivem, nui};

use super::{Manifest, inside, read};

pub const FILE: &str = "fxmanifest.lua";
const OLD_FILE: &str = "__resource.lua";
const MOST_FILES: usize = 4096;
/// What a script may read or write of its folder at once.
const MOST_TEXT: u64 = 4 * 1024 * 1024;

pub struct Fx {
    pub said: fivem::Manifest,
    /// Text for the client's scripts that is no page's asset.
    pub texts: Vec<String>,
    /// What was left out, and why.
    pub notes: Vec<String>,
}

pub fn file(dir: &Path) -> Option<&'static str> {
    if dir.join("resource.toml").exists() {
        return None;
    }
    [FILE, OLD_FILE].into_iter().find(|f| dir.join(f).is_file())
}

/// Every file of the folder, with `/` between the parts; no links, nothing
/// hidden.
fn walk(dir: &Path, under: &str, depth: usize, out: &mut Vec<String>) -> Result<(), String> {
    let mut all: Vec<_> = std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten().collect();
    all.sort_by_key(std::fs::DirEntry::file_name);
    for e in all {
        let Ok(kind) = e.file_type() else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        if (under.is_empty() && larp_net::streams::reserved(&name)) || kind.is_symlink() || name.starts_with('.') || name == "node_modules" {
            continue;
        }
        let path = if under.is_empty() { name } else { format!("{under}/{name}") };
        if kind.is_dir() && depth < 12 {
            walk(&e.path(), &path, depth + 1, out)?;
        } else if kind.is_file() {
            if out.len() >= MOST_FILES {
                return Err(format!("more than {MOST_FILES} files in its folder"));
            }
            out.push(path);
        }
    }
    Ok(())
}

struct Expand<'a> {
    files: &'a [String],
    notes: Vec<String>,
}

impl Expand<'_> {
    /// The files `patterns` name, in their order, each once.
    fn all(&mut self, patterns: &[String]) -> Vec<String> {
        let (mut seen, mut out) = (BTreeSet::new(), Vec::new());
        for raw in patterns {
            let p = raw.replace('\\', "/");
            let p = p.trim_start_matches("./").trim_start_matches('/');
            if p.starts_with('@') {
                self.notes.push(format!("{raw}: another resource's file, not loaded"));
                continue;
            }
            let found: Vec<&String> = self.files.iter().filter(|f| fivem::matches(p, f)).collect();
            if found.is_empty() {
                self.notes.push(format!("{raw}: no such file"));
            }
            for f in found {
                if seen.insert(f.clone()) {
                    out.push(f.clone());
                }
            }
        }
        out
    }

    fn scripts(&mut self, patterns: &[String]) -> Vec<String> {
        let all = self.all(patterns);
        all.into_iter()
            .filter(|f| {
                let lua = f.to_ascii_lowercase().ends_with(".lua");
                if !lua {
                    self.notes.push(format!("{f}: only Lua scripts run in sixm"));
                }
                lua
            })
            .collect()
    }
}

/// The resource in `dir` as sixm's manifest, and what FiveM adds to it.
pub fn load(dir: &Path, name: &str) -> Result<(Manifest, Fx), String> {
    load_mode(dir, name, false)
}

pub(super) fn load_for_check(dir: &Path, name: &str) -> Result<(Manifest, Fx), String> {
    load_mode(dir, name, true)
}

fn load_mode(dir: &Path, name: &str, checking: bool) -> Result<(Manifest, Fx), String> {
    let said = fivem::Manifest::read(&read(dir, name)?).map_err(|e| format!("{name}: {e}"))?;
    let mut files = Vec::new();
    walk(dir, "", 0, &mut files)?;
    let mut x = Expand { files: &files, notes: Vec::new() };
    let client = x.scripts(&said.scripts("client"));
    // Only server script imports can use the built-in compatibility library.
    let mut server_patterns = said.scripts("server");
    server_patterns.retain(|path| {
        !matches!(path.as_str(), "@oxmysql/lib/MySQL.lua" | "@mysql-async/lib/MySQL.lua")
    });
    let server = x.scripts(&server_patterns);
    let mut named = x.all(said.list("file"));
    let mut page = said.one("ui_page").map(|p| p.replace('\\', "/").trim_start_matches("./").trim_start_matches('/').to_owned());
    if page.as_deref().is_some_and(|p| p.contains("://")) {
        x.notes.push("ui_page: a page on the web, not shown".into());
        page = None;
    }
    if let Some(p) = &page
        && !files.contains(p)
    {
        return Err(format!("ui_page: no file {p}"));
    }
    // The server's own scripts stay on the server whatever a pattern says.
    named.retain(|f| !larp_net::streams::reserved(f) && !client.contains(f) && !server.contains(f) && f != FILE && f != OLD_FILE && Some(f) != page.as_ref());
    let (mut assets, mut texts, mut unused) = (Vec::new(), Vec::new(), BTreeSet::new());
    let mut remaining = larp_net::proto::MAX_BUNDLE as u64;
    for f in named {
        if page.is_some() && nui::valid_path(&f) {
            assets.push(f);
            continue;
        }
        let text = if checking {
            use std::io::Read as _;
            let checked = super::checked_asset(dir, &f);
            match checked.and_then(|file| std::fs::File::open(file).map_err(|e| e.to_string())) {
                Ok(file) => {
                    let mut bytes = Vec::new();
                    match file.take(remaining + 1).read_to_end(&mut bytes) {
                        Ok(_) if bytes.len() as u64 <= remaining => {
                            remaining -= bytes.len() as u64;
                            std::str::from_utf8(&bytes).is_ok()
                        }
                        Ok(_) => {
                            x.notes.push(format!("{f}: declared text asset exceeds the preflight read budget"));
                            remaining = 0;
                            continue;
                        }
                        Err(e) => {
                            x.notes.push(format!("{f}: {e}"));
                            continue;
                        }
                    }
                }
                Err(e) => {
                    x.notes.push(format!("{f}: {e}"));
                    continue;
                }
            }
        } else {
            std::fs::read_to_string(dir.join(&f)).is_ok()
        };
        if text {
            texts.push(f);
        } else {
            unused.insert(f.rsplit_once('.').map_or(f.clone(), |(_, e)| format!(".{e}")));
        }
    }
    if !unused.is_empty() {
        x.notes.push(format!("files sixm can't use (models, maps, sounds made for FiveM): {}", unused.into_iter().collect::<Vec<_>>().join(" ")));
    }
    let mut dependencies = Vec::new();
    for d in said.list("dependency") {
        if d.starts_with('/') {
            continue;
        }
        if !matches!(d.as_str(), "oxmysql" | "mysql-async")
            && !dir.parent().is_some_and(|root| root.join(d).is_dir())
        {
            x.notes.push(format!("depends on {d}: resource folder not found"));
        }
        dependencies.push(d.clone());
    }
    let manifest = Manifest {
        stream: true,
        stream_required: false,
        description: said.one("description").unwrap_or_default().to_owned(),
        version: said.one("version").unwrap_or_default().to_owned(),
        server_scripts: server,
        client_scripts: client,
        files: assets,
        maps: Vec::new(),
        models: Vec::new(),
        ui_page: page,
        autostart: true,
        dependencies,
        voice: None,
    };
    Ok((manifest, Fx { said, texts, notes: x.notes }))
}

/// `LoadResourceFile` and `SaveResourceFile` on the server: the resource's
/// own folder, and only data may be written.
pub fn files_api(vm: &Vm, dir: &Path) -> Result<(), String> {
    let at = |dir: &Path, path: &str| -> Option<std::path::PathBuf> {
        let path = path.replace('\\', "/");
        let full = inside(dir, path.trim_start_matches("./").trim_start_matches('/')).ok()?;
        // Nothing hidden, and no link out of the folder.
        if path.split('/').any(|p| p.starts_with('.') && p != ".") || full.components().any(|c| c == Component::ParentDir) {
            return None;
        }
        let root = dir.canonicalize().ok()?;
        full.parent()?.canonicalize().ok()?.starts_with(&root).then_some(full)
    };
    let d = dir.to_owned();
    vm.function("__fivem", "read", move |lua, path: String| {
        let Some(full) = at(&d, &path) else { return Ok(Value::Nil) };
        let plain = std::fs::symlink_metadata(&full).is_ok_and(|m| m.is_file() && m.len() <= MOST_TEXT);
        match plain.then(|| std::fs::read(&full).ok()).flatten() {
            Some(b) => Ok(Value::String(lua.create_string(b)?)),
            None => Ok(Value::Nil),
        }
    })?;
    let d = dir.to_owned();
    vm.function("__fivem", "write", move |_, (path, text): (String, mlua::LuaString)| {
        const DATA: &[&str] = &["json", "txt", "log", "csv", "md", "cfg", "ini", "xml", "yml", "yaml"];
        let Some(full) = at(&d, &path) else { return Ok(false) };
        let data = full.extension().and_then(|e| e.to_str()).is_some_and(|e| DATA.contains(&e.to_ascii_lowercase().as_str()));
        let new = std::fs::symlink_metadata(&full).map_or(true, |m| m.is_file());
        Ok(data && new && text.as_bytes().len() as u64 <= MOST_TEXT && std::fs::write(&full, &*text.as_bytes()).is_ok())
    })
}
