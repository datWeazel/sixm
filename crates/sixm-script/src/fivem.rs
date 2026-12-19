//! FiveM's resources, as sixm runs them: the manifest (`fxmanifest.lua`),
//! Lua 5.4's few words Luau does not have, and the functions and events a
//! FiveM script expects ([`Vm::enable_fivem`], `fivem/prelude.luau`), made
//! from sixm's own.
//!
//! A FiveM resource stays in the same sandbox as any other: it gets the
//! functions its host gives it and no more. What sixm has no answer for is
//! named when the resource starts ([`Vm::fivem_missing`]).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use mlua::{Table, Value, Variadic};
use serde::{Deserialize, Serialize};

use crate::{Json, Limits, Vm, err, to_lua};

/// The bundle's file that says its scripts are FiveM's: an [`Info`] as JSON.
pub const INDEX: &str = ".sixm-fivem-v1";
/// What a resource may keep with `SetResourceKvp`.
const KVP_MOST: usize = 1024 * 1024;

const PRELUDE: &str = include_str!("fivem/prelude.luau");
const MANIFEST: &str = include_str!("fivem/manifest.luau");

/// What a script may ask about its resource.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Info {
    /// The manifest's lines: a name (singular) and its values in order.
    pub meta: BTreeMap<String, Vec<String>>,
    /// The globals this side exports.
    pub exports: Vec<String>,
    /// The server's settings this side may read (`GetConvar`). A client's
    /// copy holds only the host's `[convars_players]`, never `[convars]`.
    #[serde(default)]
    pub convars: BTreeMap<String, String>,
}

/// A FiveM resource's manifest.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Manifest {
    pub meta: BTreeMap<String, Vec<String>>,
}

impl Manifest {
    /// Runs the manifest's own code, which can do nothing but name things.
    pub fn read(source: &str) -> Result<Manifest, String> {
        let vm = Vm::new("fxmanifest", Limits { memory: 8 << 20, per_call: Duration::from_millis(200) }, |_| {})?;
        let lua = vm.lua();
        let (source, _) = translate(source);
        let lines: Vec<(String, String)> = vm.guarded(|| {
            let (env, out) = (lua.create_table()?, lua.create_table()?);
            crate::text(lua, MANIFEST).set_name("=manifest").call::<()>((env.clone(), lua.globals(), out.clone()))?;
            crate::text(lua, &source).set_name("@fxmanifest.lua").set_environment(env).exec()?;
            out.sequence_values::<Table>().map(|t| t.and_then(|t| Ok((t.raw_get(1)?, t.raw_get(2)?)))).collect()
        })?;
        let mut meta: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (k, v) in lines {
            meta.entry(k).or_default().push(v);
        }
        Ok(Manifest { meta })
    }

    /// The values under `name` (singular).
    pub fn list(&self, name: &str) -> &[String] {
        self.meta.get(name).map_or(&[], Vec::as_slice)
    }

    pub fn one(&self, name: &str) -> Option<&str> {
        self.list(name).first().map(String::as_str)
    }

    /// The scripts of a side (`"client"` or `"server"`), the shared ones first.
    pub fn scripts(&self, side: &str) -> Vec<String> {
        self.list("shared_script").iter().chain(self.list(&format!("{side}_script"))).cloned().collect()
    }

    pub fn info(&self, side: &str) -> Info {
        let exports = if side == "server" {
            self.list("server_export")
        } else {
            self.list("export")
        };
        Info {
            meta: self.meta.clone(),
            exports: exports.to_vec(),
            convars: BTreeMap::new(),
        }
    }
}

/// Whether `path` (with `/`) is one `pattern` names: `*` is any part of a
/// name, `**` any folders.
pub fn matches(pattern: &str, path: &str) -> bool {
    fn part(p: &[u8], s: &[u8]) -> bool {
        match (p.first(), s.first()) {
            (None, None) => true,
            (Some(b'*'), _) => part(&p[1..], s) || (!s.is_empty() && part(p, &s[1..])),
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b) && part(&p[1..], &s[1..]),
            _ => false,
        }
    }
    fn parts(p: &[&str], s: &[&str]) -> bool {
        match (p.first(), s.first()) {
            (None, None) => true,
            (Some(&"**"), _) => parts(&p[1..], s) || (!s.is_empty() && parts(p, &s[1..])),
            (Some(a), Some(b)) => part(a.as_bytes(), b.as_bytes()) && parts(&p[1..], &s[1..]),
            _ => false,
        }
    }
    // A name is short: no pattern here backtracks for long.
    let (p, s): (Vec<&str>, Vec<&str>) = (pattern.split('/').collect(), path.split('/').collect());
    pattern.len() <= 240 && pattern.matches('*').count() <= 8 && parts(&p, &s)
}

/// The game's hash of a name (`GetHashKey`), as scripts see it.
pub fn joaat(name: &str) -> i32 {
    let mut h = 0u32;
    for b in name.bytes() {
        h = h.wrapping_add(b.to_ascii_lowercase().into());
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15) as i32
}

/// What a script calls by a plain name, and the plain names it makes.
#[derive(Default)]
pub(crate) struct Names {
    called: BTreeSet<String>,
    made: BTreeSet<String>,
}

/// CfxLua's source as Luau's: `` `name` `` is the name's hash, and `<const>`
/// and `<close>` go. Lines stay where they are, for errors.
pub(crate) fn translate(source: &str) -> (String, Names) {
    let b = source.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut names = Names::default();
    let mut i = if b.starts_with(&[0xEF, 0xBB, 0xBF]) { 3 } else { 0 };
    // The last word or mark before this one, blanks and comments aside.
    let mut last = String::new();
    // In `function a.b(c, d)`: 1 before the bracket, 2 within it.
    let mut heading = 0;
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    // `[[`, `[=[`...: how many `=`.
    let long = |at: usize| -> Option<usize> {
        let n = b[at + 1..].iter().take_while(|c| **c == b'=').count();
        (b[at] == b'[' && b.get(at + 1 + n) == Some(&b'[')).then_some(n)
    };
    let long_end = |at: usize, n: usize| -> usize {
        let close: Vec<u8> = [&b"]"[..], &vec![b'='; n], &b"]"[..]].concat();
        b[at..].windows(close.len()).position(|w| w == close).map_or(b.len(), |p| at + p + close.len())
    };
    while i < b.len() {
        let c = b[i];
        let from = i;
        if c == b'-' && b.get(i + 1) == Some(&b'-') {
            i = match (b.get(i + 2) == Some(&b'[')).then(|| long(i + 2)).flatten() {
                Some(n) => long_end(i + 4 + n, n),
                None => b[i..].iter().position(|c| matches!(c, b'\r' | b'\n')).map_or(b.len(), |p| i + p),
            };
            out.extend_from_slice(&b[from..i]);
            continue;
        }
        if c.is_ascii_whitespace() {
            out.push(c);
            i += 1;
            continue;
        }
        if c == b'"' || c == b'\'' || c == b'`' {
            i += 1;
            while i < b.len() && b[i] != c {
                if b[i] == b'\\' {
                    i += 1;
                    match b.get(i).copied() {
                        Some(b'z') if c != b'`' => {
                            i += 1;
                            while b.get(i).is_some_and(u8::is_ascii_whitespace) {
                                i += 1;
                            }
                        }
                        Some(first @ (b'\r' | b'\n')) => {
                            i += 1;
                            if b.get(i).is_some_and(|&next| matches!(next, b'\r' | b'\n') && next != first) {
                                i += 1;
                            }
                        }
                        Some(_) => i += 1,
                        None => break,
                    }
                } else if matches!(b[i], b'\r' | b'\n') && c != b'`' {
                    break;
                } else {
                    i += 1;
                }
            }
            let closed = b.get(i) == Some(&c);
            i = (i + 1).min(b.len());
            let inner = &b[from + 1..(i - 1).max(from + 1)];
            // A hash is a plain name: anything else is left to Luau.
            if c == b'`' && closed && !inner.iter().any(|c| matches!(c, b'{' | b'\n' | b'\\')) {
                out.extend_from_slice(format!("({})", joaat(&String::from_utf8_lossy(inner))).as_bytes());
            } else {
                out.extend_from_slice(&b[from..i]);
            }
            last = "\"".into();
            continue;
        }
        if c == b'[' && let Some(n) = long(i) {
            i = long_end(i + 2 + n, n);
            out.extend_from_slice(&b[from..i]);
            last = "\"".into();
            continue;
        }
        if c == b'<' && !last.is_empty() && let Some(w) = [&b"<const>"[..], b"<close>"].iter().find(|w| b[i..].starts_with(w)) {
            i += w.len();
            continue;
        }
        if word(c) {
            while i < b.len() && word(b[i]) {
                i += 1;
            }
            let w = String::from_utf8_lossy(&b[from..i]).into_owned();
            let next = b[i..].iter().copied().find(|c| !c.is_ascii_whitespace());
            let after = |n: usize| b[i..].iter().copied().filter(|c| !c.is_ascii_whitespace()).nth(n);
            let free = last != "." && last != ":" && !c.is_ascii_digit();
            if w == "function" {
                heading = 1;
            }
            if free && (heading == 2 || matches!(last.as_str(), "function" | "local" | "for" | ",") || (next == Some(b'=') && after(1) != Some(b'='))) {
                names.made.insert(w.clone());
            } else if free && matches!(next, Some(b'(' | b'"' | b'\'')) {
                names.called.insert(w.clone());
            }
            out.extend_from_slice(&b[from..i]);
            last = w;
            continue;
        }
        out.push(c);
        heading = match (heading, c) {
            (1, b'(') => 2,
            (1, b'.' | b':') | (2, b',' | b'.') => heading,
            _ => 0,
        };
        // `..` is no field.
        last = if c == b'.' && last == "." { "..".into() } else { (c as char).to_string() };
        i += 1;
    }
    // What goes between whole characters is ASCII: this holds.
    (String::from_utf8_lossy(&out).into_owned(), names)
}

/// Luau's own words that stand before a `(`.
const WORDS: &[&str] =
    &["and", "or", "not", "if", "elseif", "while", "until", "return", "in", "function", "then", "do", "else", "repeat", "end", "for", "local", "nil"];

impl Vm {
    /// Makes this VM one FiveM scripts can run in. The host's own functions
    /// for it are to be in the global `__fivem` already: `others(name, ...)`
    /// (an event for the other resources), `kvp_*` ([`Vm::fivem_kvp`]),
    /// `read(path)` and `write(path, text)` on the server, and `game` (the
    /// table of the game's functions) in the game.
    pub fn enable_fivem(&self, info: &Info) -> Result<(), String> {
        let host = self.api("__fivem");
        let lua = self.lua();
        let errors = self.errors.clone();
        (|| {
            host.raw_set("env", self.env.clone())?;
            host.raw_set("null", Value::NULL)?;
            *self.fivem_meta.borrow_mut() = info.meta.clone();
            let meta = lua.create_table()?;
            for (k, v) in &info.meta {
                meta.raw_set(k.as_str(), lua.create_sequence_from(v.iter().map(String::as_str))?)?;
            }
            host.raw_set("meta", meta)?;
            host.raw_set("exports", lua.create_sequence_from(info.exports.iter().map(String::as_str))?)?;
            let convars = lua.create_table()?;
            for (k, v) in &info.convars {
                convars.raw_set(k.as_str(), v.as_str())?;
            }
            host.raw_set("convars", convars)?;
            host.raw_set("report", lua.create_function(move |_, text: String| {
                let mut e = errors.borrow_mut();
                // A script failing on every frame is told of, not stored.
                if e.len() < 64 {
                    e.push(text);
                }
                Ok(())
            })?)?;
            host.raw_set("string_methods", lua.create_function(|lua, methods: Table| {
                let meta = lua.create_table()?;
                meta.raw_set("__index", methods)?;
                lua.set_type_metatable::<mlua::LuaString>(Some(meta));
                Ok(())
            })?)
        })().map_err(err)?;
        // `exports[res]:name(...)`: `call`, but a refusal is an error, as in FiveM.
        let (calls, deadline, caller) = (self.calls.clone(), self.deadline.clone(), self.name.clone());
        let call = lua.create_function(
            move |lua, (resource, name, args): (String, String, Variadic<Value>)| {
                let hub = calls.borrow().clone();
                hub.call(lua, deadline.get(), &caller, &resource, &name, args)
                    .map_err(mlua::Error::runtime)
            },
        );
        host.raw_set("call", call.map_err(err)?).map_err(err)?;
        let (calls, me) = (self.calls.clone(), self.name.clone());
        host.raw_set(
            "invoking",
            lua.create_function(move |lua, ()| {
                let thread = lua.current_thread().to_pointer() as usize;
                Ok(calls.borrow().invoker_for(&me, thread))
            })
            .map_err(err)?,
        )
        .map_err(err)?;
        let calls = self.calls.clone();
        host.raw_set(
            "resource_state",
            lua.create_function(move |_, resource: String| {
                Ok(if calls.borrow().has(&resource) { "started" } else { "missing" })
            })
            .map_err(err)?,
        )
        .map_err(err)?;
        let calls_count = self.calls.clone();
        host.raw_set(
            "resource_count",
            lua.create_function(move |_, ()| Ok(calls_count.borrow().count())).map_err(err)?,
        )
        .map_err(err)?;
        let calls_index = self.calls.clone();
        host.raw_set(
            "resource_by_index",
            lua.create_function(move |_, index: isize| {
                Ok(usize::try_from(index).ok().and_then(|i| calls_index.borrow().by_index(i)))
            })
            .map_err(err)?,
        )
        .map_err(err)?;
        let calls_meta = self.calls.clone();
        host.raw_set(
            "resource_meta",
            lua.create_function(move |_, (res, key, index): (String, String, isize)| {
                Ok(usize::try_from(index)
                    .ok()
                    .and_then(|i| calls_meta.borrow().metadata(&res, &key, i)))
            })
            .map_err(err)?,
        )
        .map_err(err)?;
        let calls_meta_count = self.calls.clone();
        host.raw_set(
            "resource_meta_count",
            lua.create_function(move |_, (res, key): (String, String)| {
                Ok(calls_meta_count.borrow().metadata_count(&res, &key))
            })
            .map_err(err)?,
        )
        .map_err(err)?;
        self.load("sixm-fivem", PRELUDE)
    }

    /// Runs one of a FiveM resource's files.
    pub fn load_fivem(&self, path: &str, source: &str) -> Result<(), String> {
        self.load(path, &translate(source).0)
    }

    /// The functions `sources` call that neither they nor sixm have.
    pub fn fivem_missing<'a>(&self, sources: impl Iterator<Item = &'a str>) -> Vec<String> {
        let mut all = Names::default();
        for s in sources {
            let n = translate(s).1;
            all.called.extend(n.called);
            all.made.extend(n.made);
        }
        all.called
            .into_iter()
            .filter(|n| !all.made.contains(n) && !WORDS.contains(&n.as_str()))
            .filter(|n| !self.has(n))
            .collect()
    }

    /// Whether the resource or sixm has `name`, by raw lookups only: this runs
    /// with no time limit, so none of the resource's own code (its `__index`
    /// on `_G`) may run in it. The built-ins are followed down their own
    /// `__index` tables, which are sixm's, never a function.
    fn has(&self, name: &str) -> bool {
        let found = |t: &Table| t.raw_get::<Value>(name).is_ok_and(|v| !v.is_nil());
        if found(&self.env) {
            return true;
        }
        // The chain is short: the env's `__index` is these globals, and in
        // sandbox mode they in turn lead by `__index` to the read-only
        // built-ins. 8 is only a bound, far past that, so a loop of tables
        // can't hang it.
        let mut t = self.lua.globals();
        for _ in 0..8 {
            if found(&t) {
                return true;
            }
            match t.metatable().map(|m| m.raw_get::<Value>("__index")) {
                Some(Ok(Value::Table(next))) => t = next,
                _ => return false,
            }
        }
        false
    }

    /// What the resource keeps between runs (`SetResourceKvp`), in `file`.
    pub fn fivem_kvp(&self, file: PathBuf) -> Result<(), String> {
        let all: serde_json::Map<String, Json> = match std::fs::read(&file) {
            // A file that can't be read is not written over.
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("its kept values: {e}"))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
            Err(e) => return Err(format!("its kept values: {e}")),
        };
        let all = Rc::new(RefCell::new(all));
        let a = all.clone();
        self.function("__fivem", "kvp_get", move |lua, key: String| a.borrow().get(&key).map_or(Ok(Value::Nil), |v| to_lua(lua, v)))?;
        let a = all.clone();
        self.function("__fivem", "kvp_keys", move |_, ()| Ok(a.borrow().keys().cloned().collect::<Vec<_>>()))?;
        let set = move |_: &mlua::Lua, (key, value): (String, Value)| {
            let value = match value {
                Value::Nil => None,
                Value::String(s) => Some(Json::from(s.to_str()?.to_string())),
                Value::Integer(i) => Some(Json::from(i)),
                Value::Number(n) => Some(Json::from(n)),
                _ => return Err(mlua::Error::runtime("a kept value is text or a number")),
            };
            let mut all = all.borrow_mut();
            if all.get(&key) == value.as_ref() {
                return Ok(());
            }
            let before = match value {
                Some(v) => all.insert(key.clone(), v),
                None => all.remove(&key),
            };
            // Keep reads in step with the file. Otherwise a retry looks like
            // a no-op and the next unrelated save includes the failed change.
            if let Err(e) = save_kvp(&file, &all) {
                match before {
                    Some(v) => all.insert(key, v),
                    None => all.remove(&key),
                };
                return Err(e);
            }
            Ok(())
        };
        self.function("__fivem", "kvp_set", set)
    }
}

fn save_kvp(file: &Path, all: &serde_json::Map<String, Json>) -> mlua::Result<()> {
    let text = serde_json::to_vec(all).map_err(mlua::Error::external)?;
    if text.len() > KVP_MOST {
        return Err(mlua::Error::runtime("this resource keeps too much"));
    }
    let not_kept = |e| mlua::Error::runtime(format!("not kept: {e}"));
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(not_kept)?;
    }
    let new = file.with_extension("new");
    std::fs::write(&new, text).map_err(not_kept)?;
    std::fs::rename(&new, file).map_err(not_kept)
}

#[cfg(test)]
mod tests;
