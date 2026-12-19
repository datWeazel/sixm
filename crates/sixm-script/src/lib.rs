//! sixm's resource scripts: the code a server runs, and sends its players
//! to run, to make its game (chat, rules, modes). FiveM's resources, in
//! sixm's own way.
//!
//! A resource's scripts run in a [`Vm`] of their own: Luau (Roblox's Lua,
//! made to run code no one vetted), sandboxed:
//! - no files, no network, no processes: Luau has no `io` and no `os` but
//!   the clock; mlua's `require` (which reads files), `loadstring`,
//!   `getfenv`/`setfenv`, `collectgarbage` and the `debug` library are
//!   taken out;
//! - scripts are read as source text ([`text`]);
//! - the built-in libraries are read-only (`luaL_sandbox`); a resource's
//!   globals are its own table;
//! - a memory limit ([`Limits::memory`]) and a time limit on every call
//!   into the scripts ([`Limits::per_call`]): a loop that never ends is
//!   stopped with an error instead of freezing the game or the server.
//!
//! What every resource has, on both sides (the server and the game add
//! their own, see `docs` in `resources/README.md`):
//! - `print(...)`, `now()` (seconds since the resource started),
//!   `resource` (its name);
//! - `on(name, fn)`: a local event (`player_joined`, `tick`, ...);
//!   `emit(name, ...)` fires one in this resource;
//! - `net.on(name, fn)`: an event from the other side (on the server the
//!   handler gets the sending player's id first); only events a resource
//!   listens for are taken, as FiveM's `RegisterNetEvent` asks;
//! - `register_command(name, fn, {help = "...", restricted = false})`:
//!   `/name` typed in chat or a console runs `fn(source, args, raw)`;
//! - `set_timeout(ms, fn)`, `set_interval(ms, fn)`, `clear_timer(id)`;
//! - `json.encode(v)`, `json.decode(s)`;
//! - `provide(name, fn)` and `call(resource, name, ...)`: a resource's
//!   functions for the other resources on the same side ([`Calls`]).
//!
//! Values cross between scripts, sides and the host as JSON
//! ([`serde_json::Value`]); JSON's null is Lua's nil.

pub mod content;
pub mod fivem;
pub mod model_picture;
pub mod nui;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Function, Lua, LuaOptions, LuaSerdeExt, MultiValue, StdLib, Table, Value, Variadic, VmState};
pub use serde_json::Value as Json;

/// How much a resource may take.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Bytes of memory its scripts may hold.
    pub memory: usize,
    /// How long one call into its scripts (loading a file, an event, a
    /// timer, a command) may run.
    pub per_call: Duration,
}

impl Limits {
    /// For a player's game: a resource must not slow the frame.
    pub const CLIENT: Limits = Limits { memory: 64 << 20, per_call: Duration::from_millis(100) };
    /// For the server.
    pub const SERVER: Limits = Limits { memory: 256 << 20, per_call: Duration::from_millis(500) };
}

/// A command a resource registered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandInfo {
    pub name: String,
    pub help: String,
    /// Only the server's console and its admins may run it (on the server).
    pub restricted: bool,
    /// How it is typed, as `/tp [name or #id]`, for `/help <command>`.
    pub usage: String,
    /// What each of its values means, a line each, for `/help <command>`.
    pub details: Vec<String>,
    /// The words Tab offers for each of its values in turn (the first
    /// list for the first value), as weather names for `/weather`.
    pub complete: Vec<Vec<String>>,
}

/// The longest `usage` and detail line kept, and the most detail lines.
const USAGE_MAX: usize = 120;
const DETAIL_MAX: usize = 160;
const DETAILS_MAX: usize = 12;
/// The most values `complete` lists words for, words for each, and letters
/// in a word.
const COMPLETE_ARGS: usize = 8;
const COMPLETE_WORDS: usize = 128;
const WORD_MAX: usize = 32;

/// `complete`'s words: a list of lists, one for each value, or one list of
/// words for the first. A word is one word, kept as it is; anything else
/// is left out.
fn complete_words(list: &Table) -> Vec<Vec<String>> {
    let word = |v: &mlua::Value| match v {
        mlua::Value::String(s) => s.to_str().ok().map(|s| s.to_string()).filter(|w| {
            !w.is_empty() && w.chars().count() <= WORD_MAX && !w.contains(char::is_whitespace)
        }),
        _ => None,
    };
    let words = |t: &Table| -> Vec<String> {
        t.clone()
            .sequence_values::<mlua::Value>()
            .flatten()
            .filter_map(|v| word(&v))
            .take(COMPLETE_WORDS)
            .collect()
    };
    let first: Vec<mlua::Value> = list
        .clone()
        .sequence_values::<mlua::Value>()
        .flatten()
        .collect();
    if matches!(first.first(), Some(mlua::Value::String(_))) {
        return vec![words(list)];
    }
    first
        .iter()
        .take(COMPLETE_ARGS)
        .map(|v| {
            if let mlua::Value::Table(t) = v {
                words(t)
            } else {
                Vec::new()
            }
        })
        .collect()
}

/// [`complete_words`] as the table a script reads back.
fn complete_table(lua: &Lua, lists: &[Vec<String>]) -> mlua::Result<Table> {
    let out = lua.create_table()?;
    for words in lists {
        out.raw_push(lua.create_sequence_from(words.iter().cloned())?)?;
    }
    Ok(out)
}

/// `s` cut to at most `max` characters.
fn clip(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// `source` as a chunk of source text. Every script is loaded through here.
pub(crate) fn text<'a>(lua: &Lua, source: &'a str) -> mlua::chunk::Chunk<'a> {
    lua.load(source).set_mode(mlua::chunk::ChunkMode::Text)
}

/// One resource's scripts.
pub struct Vm {
    name: String,
    lua: Lua,
    env: Table,
    /// Its local events' handlers: name -> list of functions.
    handlers: Table,
    /// Its net events' handlers.
    net_handlers: Table,
    /// Its commands: name -> { fn, help, restricted }.
    commands: Table,
    /// Its timers: id -> { at, every, fn } (at: seconds on its clock).
    timers: Table,
    /// What it provides to the other resources: name -> function.
    provided: Table,
    /// Where the other resources are found, and who is asking for what.
    calls: Rc<RefCell<Calls>>,
    next_timer: Rc<Cell<i64>>,
    /// How many of its timers are live, so one more can be refused without
    /// counting the table (cleared ones leave holes).
    live_timers: Rc<Cell<i64>>,
    deadline: Rc<Cell<Option<Instant>>>,
    strict_nui_deadline: Rc<Cell<bool>>,
    limits: Limits,
    start: Instant,
    log: Rc<dyn Fn(String)>,
    /// Errors from calls the host did not wait on (timers, `emit` inside
    /// scripts), until [`Vm::take_errors`].
    errors: Rc<RefCell<Vec<String>>>,
    /// FiveM manifest metadata for cross-resource `GetResourceMetadata`.
    fivem_meta: RefCell<std::collections::BTreeMap<String, Vec<String>>>,
}

/// Globals mlua or Luau give that a sandboxed script must not have.
const TAKEN_OUT: &[&str] = &["require", "loadstring", "getfenv", "setfenv", "collectgarbage", "gcinfo", "debug", "load", "dofile", "loadfile"];

fn err(e: mlua::Error) -> String {
    // A Lua error's message, without the Rust side's wrapping.
    match e {
        mlua::Error::CallbackError { traceback, cause } => format!("{}\n{traceback}", err((*cause).clone())),
        mlua::Error::RuntimeError(s) | mlua::Error::SyntaxError { message: s, .. } => s,
        mlua::Error::MemoryError(s) => format!("out of memory ({s})"),
        other => other.to_string(),
    }
}

impl Vm {
    /// A new, empty resource `name`; `log` gets its `print`s.
    pub fn new(name: &str, limits: Limits, log: impl Fn(String) + 'static) -> Result<Vm, String> {
        let libs = StdLib::COROUTINE | StdLib::TABLE | StdLib::OS | StdLib::STRING | StdLib::UTF8 | StdLib::BIT | StdLib::MATH | StdLib::BUFFER;
        let lua = Lua::new_with(libs, LuaOptions::new()).map_err(err)?;
        let g = lua.globals();
        for name in TAKEN_OUT {
            g.raw_remove(*name).map_err(err)?;
        }
        lua.sandbox(true).map_err(err)?;
        lua.set_memory_limit(limits.memory).map_err(err)?;

        let deadline: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
        let d = deadline.clone();
        let strict_nui_deadline=Rc::new(Cell::new(false));
        let strict=strict_nui_deadline.clone();
        let per_call = limits.per_call;
        // Luau asks at every call and loop turn: reading the clock each
        // time cost more than most scripts' own work, so it is read every
        // CLOCK_EVERY asks (a few microseconds of script apart).
        // A limit once seen passed stays passed, for every VM on that same
        // limit (a callee runs on its caller's), with no clock to read.
        let asks = Cell::new(0u32);
        lua.set_interrupt(move |_| {
            let Some(at) = d.get() else { return Ok(VmState::Continue) };
            let passed = PASSED.with(|p| p.get() == Some(at)) || {
                let n = asks.get().wrapping_add(1);
                asks.set(n);
                n.is_multiple_of(CLOCK_EVERY) && Instant::now() > at
            };
            if passed {
                PASSED.with(|p| p.set(Some(at)));
                if strict.get() { return Err(mlua::Error::runtime("NUI callback exceeded its time budget")); }
                // The limit stays passed until the call ends: a script that
                // catches this error gets no time of its own.
                return Err(mlua::Error::runtime(format!("took longer than {} ms: stopped", per_call.as_millis())));
            }
            Ok(VmState::Continue)
        });

        // The resource's own globals, falling back to the (read-only) built-ins.
        let env = lua.create_table().map_err(err)?;
        let meta = lua.create_table().map_err(err)?;
        meta.raw_set("__index", lua.globals()).map_err(err)?;
        env.set_metatable(Some(meta)).map_err(err)?;

        let log: Rc<dyn Fn(String)> = Rc::new(log);
        let vm = Vm {
            name: name.to_owned(),
            handlers: lua.create_table().map_err(err)?,
            net_handlers: lua.create_table().map_err(err)?,
            commands: lua.create_table().map_err(err)?,
            timers: lua.create_table().map_err(err)?,
            provided: lua.create_table().map_err(err)?,
            calls: Rc::new(RefCell::new(Calls::default())),
            next_timer: Rc::new(Cell::new(1)),
            live_timers: Rc::new(Cell::new(0)),
            deadline,
            strict_nui_deadline,
            limits,
            start: Instant::now(),
            log,
            errors: Rc::new(RefCell::new(Vec::new())),
            fivem_meta: RefCell::default(),
            env,
            lua,
        };
        vm.builtins().map_err(err)?;
        Ok(vm)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn lua(&self) -> &Lua {
        &self.lua
    }

    /// The resource's global `name`, a table made if missing: where a host
    /// puts its functions (`net`, `ui`, `input`, ...).
    pub fn api(&self, name: &str) -> Table {
        if let Ok(Value::Table(t)) = self.env.raw_get::<Value>(name) {
            return t;
        }
        let t = self.lua.create_table().expect("a table");
        let _ = self.env.raw_set(name, t.clone());
        t
    }

    /// Sets the resource's global `name`.
    pub fn set(&self, name: &str, value: impl mlua::IntoLua) -> Result<(), String> {
        self.env.raw_set(name, value).map_err(err)
    }

    /// Adds a host function as the resource's global `table.name` (or
    /// `name` if `table` is empty).
    pub fn function<A, R, F>(&self, table: &str, name: &str, f: F) -> Result<(), String>
    where
        A: mlua::FromLuaMulti,
        R: mlua::IntoLuaMulti,
        F: Fn(&Lua, A) -> mlua::Result<R> + 'static,
    {
        let f = self.lua.create_function(f).map_err(err)?;
        if table.is_empty() { self.env.raw_set(name, f) } else { self.api(table).raw_set(name, f) }.map_err(err)
    }

    fn now(start: Instant) -> f64 {
        start.elapsed().as_secs_f64()
    }

    fn builtins(&self) -> mlua::Result<()> {
        let lua = &self.lua;
        self.env.raw_set("resource", self.name.clone())?;
        // Internal to bundled chat and the FiveM compatibility bridge:
        // validate and canonicalise before counting the same name.
        self.env.raw_set("__chat_suggestion_name", lua.create_function(|_, value: Value| {
            let Value::String(value) = value else { return Ok(None) };
            let Ok(value) = value.to_str() else { return Ok(None) };
            let name = value.strip_prefix('/').unwrap_or(&value);
            Ok((!name.is_empty() && name.len() <= 48
                && !name.bytes().any(|c| c.is_ascii_whitespace() || c.is_ascii_control()))
                .then(|| name.to_ascii_lowercase()))
        })?)?;
        let (log, name) = (self.log.clone(), self.name.clone());
        self.env.raw_set(
            "print",
            lua.create_function(move |_, args: Variadic<Value>| {
                let parts: Vec<String> = args.iter().map(|v| v.to_string().unwrap_or_else(|_| format!("{v:?}"))).collect();
                log(format!("[{name}] {}", parts.join(" ")));
                Ok(())
            })?,
        )?;
        let start = self.start;
        self.env.raw_set("now", lua.create_function(move |_, ()| Ok(Self::now(start)))?)?;

        let handlers = self.handlers.clone();
        self.env.raw_set("on", lua.create_function(move |lua, (event, f): (String, Function)| add_handler(lua, &handlers, &event, f))?)?;
        let net = lua.create_table()?;
        let net_handlers = self.net_handlers.clone();
        net.raw_set("on", lua.create_function(move |lua, (event, f): (String, Function)| add_handler(lua, &net_handlers, &event, f))?)?;
        self.env.raw_set("net", net)?;
        let (handlers, errors) = (self.handlers.clone(), self.errors.clone());
        self.env.raw_set(
            "emit",
            lua.create_function(move |_, (event, args): (String, MultiValue)| {
                for e in call_all(&handlers, &event, &args) {
                    errors.borrow_mut().push(e);
                }
                Ok(())
            })?,
        )?;

        let commands = self.commands.clone();
        self.env.raw_set(
            "register_command",
            lua.create_function(move |lua, (name, f, opts): (String, Function, Option<Table>)| {
                let name = name.trim_start_matches('/').to_lowercase();
                if name.is_empty() || name.contains(char::is_whitespace) {
                    return Err(mlua::Error::runtime("a command's name is one word"));
                }
                let c = lua.create_table()?;
                c.raw_set("fn", f)?;
                c.raw_set("help", opts.as_ref().and_then(|o| o.raw_get::<Option<String>>("help").ok().flatten()).unwrap_or_default())?;
                c.raw_set("restricted", opts.as_ref().and_then(|o| o.raw_get::<Option<bool>>("restricted").ok().flatten()).unwrap_or(false))?;
                // Help text only: a wrong type is left out, not an error.
                let usage = opts.as_ref().and_then(|o| o.raw_get::<Option<String>>("usage").ok().flatten()).unwrap_or_default();
                c.raw_set("usage", clip(&usage, USAGE_MAX))?;
                let details = lua.create_table()?;
                if let Some(list) = opts.as_ref().and_then(|o| o.raw_get::<Option<Table>>("details").ok().flatten()) {
                    for line in list.sequence_values::<String>().flatten().take(DETAILS_MAX) {
                        details.raw_push(clip(&line, DETAIL_MAX))?;
                    }
                }
                c.raw_set("details", details)?;
                let complete = opts.as_ref().and_then(|o| o.raw_get::<Option<Table>>("complete").ok().flatten());
                c.raw_set("complete", complete_table(lua, &complete.as_ref().map(complete_words).unwrap_or_default())?)?;
                commands.raw_set(name, c)
            })?,
        )?;

        for (name, repeat) in [("set_timeout", false), ("set_interval", true)] {
            let (timers, next, live) = (
                self.timers.clone(),
                self.next_timer.clone(),
                self.live_timers.clone(),
            );
            self.env.raw_set(
                name,
                lua.create_function(move |lua, (ms, f): (f64, Function)| {
                    if live.get() >= MOST_TIMERS {
                        return Err(mlua::Error::runtime(format!(
                            "too many timers at once ({MOST_TIMERS}); clear one first"
                        )));
                    }
                    let id = next.get();
                    next.set(id + 1);
                    let secs = (ms / 1000.0).max(0.0);
                    let t = lua.create_table()?;
                    t.raw_set("at", Self::now(start) + secs)?;
                    t.raw_set("every", if repeat { secs.max(0.001) } else { 0.0 })?;
                    t.raw_set("fn", f)?;
                    timers.raw_set(id, t)?;
                    live.set(live.get() + 1);
                    Ok(id)
                })?,
            )?;
        }
        let (timers, live) = (self.timers.clone(), self.live_timers.clone());
        self.env.raw_set(
            "clear_timer",
            lua.create_function(move |_, id: i64| {
                if !matches!(timers.raw_get::<Value>(id)?, Value::Nil) {
                    timers.raw_set(id, Value::Nil)?;
                    live.set(live.get() - 1);
                }
                Ok(())
            })?,
        )?;

        let json = lua.create_table()?;
        json.raw_set(
            "encode",
            lua.create_function(|lua, v: Value| {
                within_json(&v)?;
                let j: Json = lua.from_value(v)?;
                serde_json::to_string(&j).map_err(mlua::Error::external)
            })?,
        )?;
        json.raw_set(
            "decode",
            lua.create_function(|lua, s: String| {
                let j: Json = serde_json::from_str(&s).map_err(mlua::Error::external)?;
                to_lua(lua, &j)
            })?,
        )?;
        self.env.raw_set("json", json)?;

        let provided = self.provided.clone();
        self.env.raw_set(
            "provide",
            lua.create_function(move |_, (name, f): (String, Function)| {
                if !good_provided_name(&name) {
                    return Err(mlua::Error::runtime(format!(
                        "a provided name is 1 to {PROVIDED_NAME_MAX} characters, with no spaces"
                    )));
                }
                // A name given again takes the new function; only a new name counts.
                let known = !matches!(provided.raw_get::<Value>(name.as_str())?, Value::Nil);
                if !known
                    && provided
                        .clone()
                        .pairs::<Value, Value>()
                        .take(PROVIDED_MAX)
                        .count()
                        >= PROVIDED_MAX
                {
                    return Err(mlua::Error::runtime(format!(
                        "a resource provides at most {PROVIDED_MAX} functions"
                    )));
                }
                provided.raw_set(name, f)
            })?,
        )?;
        let (calls, deadline, caller) = (self.calls.clone(), self.deadline.clone(), self.name.clone());
        self.env.raw_set(
            "call",
            lua.create_function(
                move |lua, (resource, name, args): (String, String, Variadic<Value>)| {
                    let hub = calls.borrow().clone();
                    Ok(
                        match hub.call(lua, deadline.get(), &caller, &resource, &name, args) {
                            Ok(results) => results,
                            // Not an error in the caller: it asks what it has no say over.
                            Err(why) => MultiValue::from_iter([
                                Value::Nil,
                                Value::String(lua.create_string(why)?),
                            ]),
                        },
                    )
                },
            )?,
        )?;
        Ok(())
    }

    /// Lets this resource's `call` find the resources `calls` holds. A host
    /// gives every resource on its side the same [`Calls`].
    pub fn join(&self, calls: &Calls) {
        *self.calls.borrow_mut() = calls.clone();
    }

    /// Runs the function this resource provides as `name` for another
    /// resource's `call`. It gets what time is left of the caller's, if that
    /// is less than its own: a call may shorten the time of a callee, never
    /// extend it. Errors come back as text for the caller.
    fn call_provided(
        &self,
        name: &str,
        args: &[Json],
        until: Option<Instant>,
    ) -> Result<Vec<Json>, String> {
        let Ok(Value::Function(f)) = self.provided.raw_get::<Value>(name) else {
            return Err(format!(
                "{} provides no {}",
                self.name,
                clip(name, PROVIDED_NAME_MAX)
            ));
        };
        let args = self.args(None, args)?;
        let outer = self.deadline.get();
        let own = outer.unwrap_or_else(|| Instant::now() + self.limits.per_call);
        self.deadline.set(Some(until.map_or(own, |at| at.min(own))));
        let results = f.call::<MultiValue>(args).and_then(|r| {
            within_call(r.iter()).map_err(mlua::Error::runtime)?;
            to_json(&self.lua, r.into_iter().collect())
        });
        self.deadline.set(outer);
        results.map_err(|e| {
            let mut why = first_line(&err(e));
            // Luau's own words say nothing a script author can act on.
            if why.contains("attempt to yield") {
                why = "a provided function can't wait (Wait, an await or any yield)".into();
            }
            format!(
                "{}.{}: {}",
                self.name,
                clip(name, PROVIDED_NAME_MAX),
                why
            )
        })
    }

    /// Runs `f` with the time limit armed.
    /// Capture only the unused portion of this turn. A continuation may shorten,
    /// but never extend, the deadline of its callback.
    pub fn database_budget(&self) -> Result<(), String> {
        let deadline = self.deadline.clone();
        let no_turn = || mlua::Error::runtime("outside VM turn");
        let budget = self
            .lua
            .create_function(move |lua, (): ()| {
                let left = deadline.get().ok_or_else(no_turn)?.saturating_duration_since(Instant::now());
                let deadline = deadline.clone();
                lua.create_function(move |_, (): ()| {
                    let outer = deadline.get().ok_or_else(no_turn)?;
                    deadline.set(Some(outer.min(Instant::now() + left)));
                    Ok(())
                })
            })
            .map_err(err)?;
        // Not for scripts: database.luau takes it and removes it before any of them runs.
        self.api("db").raw_set("_budget", budget).map_err(err)
    }

    pub fn guarded<R>(&self, f: impl FnOnce() -> mlua::Result<R>) -> Result<R, String> {
        // Nested calls (an event fired from a script) keep the outer limit.
        let outer = self.deadline.get();
        if outer.is_none() {
            self.deadline.set(Some(Instant::now() + self.limits.per_call));
        }
        let r = f();
        if outer.is_none() {
            self.deadline.set(None);
        }
        r.map_err(err)
    }

    /// Installs the page callback registry only in a VM with a declared UI page.
    pub fn enable_nui_callbacks(&self) -> Result<(), String> {
        let handlers = self.lua.create_table().map_err(err)?;
        self.lua
            .set_named_registry_value("sixm:nui:handlers", handlers.clone())
            .map_err(err)?;
        self.function(
            "",
            "RegisterNUICallback",
            move |_, (name, f): (String, Function)| {
                if !nui::valid_callback(&name) {
                    return Err(mlua::Error::runtime("invalid NUI callback name"));
                }
                let exists = handlers
                    .raw_get::<Option<Function>>(name.as_str())?
                    .is_some();
                if !exists && handlers.clone().pairs::<Value, Value>().take(128).count() >= 128 {
                    return Err(mlua::Error::runtime("too many NUI callbacks"));
                }
                handlers.raw_set(name, f)
            },
        )
    }

    /// Invokes this VM's callback, under the same per-call budget as resource ticks.
    /// A script may retain cb (e.g. for a timer). It may answer exactly once;
    /// the transport independently expires the request and rejects stale IDs.
    pub fn dispatch_nui(
        &self,
        name: &str,
        data: &Json,
        reply: impl Fn(Result<Json, String>) + 'static,
    ) -> Result<(), String> {
        if !nui::valid_callback(name) {
            return Err("invalid callback".into());
        }
        // Shorter than the general script allowance; nested calls cannot extend it.
        let outer = self.deadline.get();
        let strict = self.strict_nui_deadline.replace(true);
        let cutoff = Instant::now() + self.limits.per_call.min(Duration::from_millis(8));
        self.deadline.set(Some(outer.map_or(cutoff, |d| d.min(cutoff))));
        let result = self.guarded(|| {
            let handlers: Table = self.lua.named_registry_value("sixm:nui:handlers")?;
            let f = handlers
                .raw_get::<Option<Function>>(name)?
                .ok_or_else(|| mlua::Error::runtime("unregistered NUI callback"))?;
            let answered = Cell::new(false);
            let cb = self.lua.create_function(move |_, v: Value| {
                if answered.replace(true) {
                    return Err(mlua::Error::runtime("NUI callback already answered"));
                }
                match nui::message(v) {
                    Ok(j) => reply(Ok(j)),
                    Err(_) => reply(Err("invalid callback response".into())),
                }
                Ok(())
            })?;
            f.call::<()>((to_lua(&self.lua, data)?, cb))
        });
        self.deadline.set(outer);
        self.strict_nui_deadline.set(strict);
        result
    }

    /// Runs a script file of the resource (`chunk` names it in errors).
    pub fn load(&self, chunk: &str, source: &str) -> Result<(), String> {
        self.guarded(|| text(&self.lua, source).set_name(format!("@{}/{chunk}", self.name)).set_environment(self.env.clone()).exec())
    }

    /// Runs `source` and returns its value as JSON (tests, the console).
    pub fn eval(&self, source: &str) -> Result<Json, String> {
        self.guarded(|| {
            let v: Value = text(&self.lua, source).set_name(format!("={}", self.name)).set_environment(self.env.clone()).eval()?;
            within_json(&v)?;
            self.lua.from_value(v)
        })
    }

    fn args(&self, first: Option<Json>, args: &[Json]) -> Result<MultiValue, String> {
        let mut out = MultiValue::new();
        for a in first.iter().chain(args) {
            out.push_back(to_lua(&self.lua, a).map_err(err)?);
        }
        Ok(out)
    }

    /// Separate from script emit/net events. Host supplies only committed crossings.
    pub fn dispatch_place(&self, kind: &str, args: &[Json]) -> Result<(), String> {
        let a = self.args(None, args)?;
        self.guarded(|| {
            let f: Option<Function> = self.lua.named_registry_value(kind)?;
            if let Some(f) = f { f.call::<()>(a)?; }
            Ok(())
        })
    }

    /// Fires local event `event` with `args`. Returns the handlers' errors.
    pub fn fire(&self, event: &str, args: &[Json]) -> Vec<String> {
        self.fire_with_rollback(event, args, || || ())
    }

    /// As `fire`, with a host checkpoint before each handler. Run the
    /// returned rollback only if that handler fails, before its next sibling.
    pub fn fire_with_rollback<F: FnOnce()>(&self, event: &str, args: &[Json], checkpoint: impl FnMut() -> F) -> Vec<String> {
        let args = match self.args(None, args) {
            Ok(a) => a,
            Err(e) => return vec![e],
        };
        self.guarded(|| Ok(call_each(&self.handlers, event, &args, checkpoint))).unwrap_or_else(|e| vec![e])
    }

    /// Fires local event `event` with `args` as a question: `false` if a
    /// handler returned `false` (it cancels what the event is about), else
    /// `true`. A handler's error doesn't cancel. Also gives the errors.
    pub fn ask(&self, event: &str, args: &[Json]) -> (bool, Vec<String>) {
        let args = match self.args(None, args) {
            Ok(a) => a,
            Err(e) => return (true, vec![e]),
        };
        self.guarded(|| Ok(ask_all(&self.handlers, event, &args))).unwrap_or_else(|e| (true, vec![e]))
    }

    /// As `ask`, but also gives why: the text a handler returned after its
    /// `false` (`return false, "why"`), the first one given. `Some("")` is a
    /// refusal that gave none (or not text); `None` lets it go on.
    pub fn refusal(&self, event: &str, args: &[Json]) -> (Option<String>, Vec<String>) {
        let args = match self.args(None, args) {
            Ok(a) => a,
            Err(e) => return (None, vec![e]),
        };
        self.guarded(|| Ok(refusal_of(&self.handlers, event, &args))).unwrap_or_else(|e| (None, vec![e]))
    }

    /// Whether the resource listens for local event `event`.
    pub fn handles(&self, event: &str) -> bool {
        matches!(self.handlers.raw_get::<Value>(event), Ok(Value::Table(_)))
    }

    /// Whether the resource listens for net event `event`.
    pub fn listens(&self, event: &str) -> bool {
        matches!(self.net_handlers.raw_get::<Value>(event), Ok(Value::Table(_)))
    }

    /// Fires net event `event` from the other side: `source` (the sending
    /// player, on the server) comes first.
    pub fn fire_net(&self, event: &str, source: Option<u32>, args: &[Json]) -> Vec<String> {
        let args = match self.args(source.map(Json::from), args) {
            Ok(a) => a,
            Err(e) => return vec![e],
        };
        self.guarded(|| Ok(call_all(&self.net_handlers, event, &args))).unwrap_or_else(|e| vec![e])
    }

    /// The resource's commands.
    pub fn commands(&self) -> Vec<CommandInfo> {
        let mut out = Vec::new();
        for (name, c) in self.commands.clone().pairs::<String, Table>().flatten() {
            let details = c.raw_get::<Table>("details").map(|t| t.sequence_values::<String>().flatten().collect()).unwrap_or_default();
            out.push(CommandInfo {
                name,
                help: c.raw_get("help").unwrap_or_default(),
                restricted: c.raw_get("restricted").unwrap_or(false),
                usage: c.raw_get("usage").unwrap_or_default(),
                details,
                complete: c
                    .raw_get::<Table>("complete")
                    .map(|t| {
                        t.sequence_values::<Table>()
                            .flatten()
                            .map(|w| w.sequence_values::<String>().flatten().collect())
                            .collect()
                    })
                    .unwrap_or_default(),
            });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    pub fn command_info(&self, name: &str) -> Option<CommandInfo> {
        self.commands().into_iter().find(|c| c.name == name.to_lowercase())
    }

    /// Runs command `name` for `source` (0: the console or the player
    /// themself) with `args`; `None` if the resource has no such command.
    pub fn command(&self, name: &str, source: u32, args: &[String], raw: &str) -> Option<Result<(), String>> {
        let c: Table = match self.commands.raw_get::<Value>(name.to_lowercase()) {
            Ok(Value::Table(t)) => t,
            _ => return None,
        };
        Some(self.guarded(|| {
            let f: Function = c.raw_get("fn")?;
            let list = self.lua.create_sequence_from(args.iter().cloned())?;
            f.call::<()>((source, list, raw.to_owned()))
        }))
    }

    /// Runs the timers that are due. Returns their errors and those of
    /// calls the host did not wait on.
    pub fn tick(&self) -> Vec<String> {
        let now = Self::now(self.start);
        let mut due: Vec<(i64, Table)> = Vec::new();
        for (id, t) in self.timers.clone().pairs::<i64, Table>().flatten() {
            if t.raw_get::<f64>("at").unwrap_or(f64::MAX) <= now {
                due.push((id, t));
            }
        }
        due.sort_by_key(|(id, _)| *id);
        let mut errors = self.take_errors();
        for (id, t) in due {
            let every: f64 = t.raw_get("every").unwrap_or(0.0);
            if every > 0.0 {
                let _ = t.raw_set("at", now + every);
            } else {
                // One an earlier timer's call cleared meanwhile still runs, as ever; it is not counted twice.
                if !matches!(self.timers.raw_get::<Value>(id), Ok(Value::Nil)) {
                    let _ = self.timers.raw_set(id, Value::Nil);
                    self.live_timers.set(self.live_timers.get() - 1);
                }
            }
            let r = self.guarded(|| t.raw_get::<Function>("fn")?.call::<()>(()));
            if let Err(e) = r {
                errors.push(e);
            }
        }
        errors
    }

    /// Errors from calls the host did not wait on.
    pub fn take_errors(&self) -> Vec<String> {
        std::mem::take(&mut *self.errors.borrow_mut())
    }

    /// Bytes its scripts hold now.
    pub fn memory(&self) -> usize {
        self.lua.used_memory()
    }
}

/// The longest name a resource may provide, and how many.
const PROVIDED_NAME_MAX: usize = 64;
const PROVIDED_MAX: usize = 256;
/// How many calls between resources may wait on each other at once (`a`
/// calls `b` calls `a` is 2). One more is refused.
pub const CALL_DEPTH_MAX: u32 = 8;
/// The longest reason a refused call gives.
const WHY_MAX: usize = 200;
/// How many values a call passes each way (a table and each value in it
/// count one). Turning values into JSON and back is not stopped by the time
/// limit, so a script that calls every frame pays at most for this many.
pub const CALL_VALUES_MAX: usize = 4096;

/// Whether `values` are few enough, and shallow enough, to pass in a call.
fn within_call<'a>(values: impl IntoIterator<Item = &'a Value>) -> Result<(), String> {
    let mut left = CALL_VALUES_MAX;
    for v in values {
        nested(v, 0, &mut left).map_err(|e| {
            format!(
                "{} (a call passes at most {CALL_VALUES_MAX} values, {MOST_DEPTH} levels deep)",
                first_line(&err(e))
            )
        })?;
    }
    Ok(())
}

fn good_provided_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= PROVIDED_NAME_MAX
        && !name.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn first_line(text: &str) -> String {
    clip(text.lines().next().unwrap_or_default(), WHY_MAX)
}

/// The resources of one side that can be called, for their `call`. The host
/// makes one, gives it to every VM ([`Vm::join`]), and [`publish`]es a VM
/// once it has started well and [`withdraw`]s it when it stops. It holds no
/// VM alive: a resource that is gone cannot be called, whatever is left here.
///
/// [`publish`]: Calls::publish
/// [`withdraw`]: Calls::withdraw
#[derive(Clone, Default)]
pub struct Calls(Rc<CallsState>);

#[derive(Default)]
struct CallsState {
    running: RefCell<std::collections::BTreeMap<String, std::rc::Weak<Vm>>>,
    /// Calls between resources now waiting for their answer.
    depth: Cell<u32>,
    /// Active cross-resource `(caller, callee, callee_thread)` stack for `GetInvokingResource()`.
    invokers: RefCell<Vec<(String, String, usize)>>,
}

/// One call's place in [`CallsState::depth`], given back however it ends.
struct InCall<'a>(&'a Cell<u32>);

impl Drop for InCall<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get().saturating_sub(1));
    }
}

struct InInvoker<'a>(&'a RefCell<Vec<(String, String, usize)>>);

impl Drop for InInvoker<'_> {
    fn drop(&mut self) {
        self.0.borrow_mut().pop();
    }
}

impl Calls {
    /// Makes `vm` callable under its name, in place of any before it.
    pub fn publish(&self, vm: &Rc<Vm>) {
        self.0
            .running
            .borrow_mut()
            .insert(vm.name.clone(), Rc::downgrade(vm));
    }

    /// Makes the resource `name` not callable.
    pub fn withdraw(&self, name: &str) {
        self.0.running.borrow_mut().remove(name);
    }

    /// Whether `name` is currently running on this side.
    pub fn has(&self, name: &str) -> bool {
        self.upgrade(name).is_some()
    }

    /// The resource currently calling into `callee` on `thread` via an export,
    /// and the current cross-resource call stack depth.
    pub fn invoker_for(&self, callee: &str, thread: usize) -> (Option<String>, u32) {
        let stack = self.0.invokers.borrow();
        let caller = stack
            .last()
            .filter(|(_, target, target_thread)| target == callee && *target_thread == thread)
            .map(|(from, _, _)| from.clone());
        (caller, stack.len() as u32)
    }
    /// Number of running resources on this side.
    pub fn count(&self) -> usize {
        self.0
            .running
            .borrow()
            .values()
            .filter(|vm| vm.upgrade().is_some())
            .count()
    }

    /// The `index`th (0-based) running resource name on this side, in name order.
    pub fn by_index(&self, index: usize) -> Option<String> {
        self.0
            .running
            .borrow()
            .iter()
            .filter(|(_, vm)| vm.upgrade().is_some())
            .nth(index)
            .map(|(name, _)| name.clone())
    }

    fn upgrade(&self, resource: &str) -> Option<Rc<Vm>> {
        self.0
            .running
            .borrow()
            .get(resource)
            .and_then(std::rc::Weak::upgrade)
    }

    /// Reads manifest metadata `key` at 0-based `index` from a running resource.
    pub fn metadata(&self, resource: &str, key: &str, index: usize) -> Option<String> {
        let vm = self.upgrade(resource)?;
        vm.fivem_meta.borrow().get(key).and_then(|list| list.get(index)).cloned()
    }

    /// Number of manifest metadata entries under `key` on a running resource.
    pub fn metadata_count(&self, resource: &str, key: &str) -> usize {
        let Some(vm) = self.upgrade(resource) else {
            return 0;
        };
        vm.fivem_meta.borrow().get(key).map_or(0, Vec::len)
    }
    /// `resource`'s function `name` called with `args` (the values of the
    /// caller's `lua`), for a caller whose time ends at `until`. The values
    /// cross as JSON. The answer, or why not.
    fn call(
        &self,
        lua: &Lua,
        until: Option<Instant>,
        caller: &str,
        resource: &str,
        name: &str,
        args: Variadic<Value>,
    ) -> Result<MultiValue, String> {
        let cant = |e: String| format!("these values can't be passed: {e}");
        within_call(args.iter()).map_err(cant)?;
        let args = to_json(lua, args).map_err(|e| cant(first_line(&err(e))))?;
        let callee = self
            .0
            .running
            .borrow()
            .get(resource)
            .and_then(std::rc::Weak::upgrade);
        let Some(callee) = callee else {
            return Err(format!("{} is not running", clip(resource, 64)));
        };
        let depth = &self.0.depth;
        if depth.get() >= CALL_DEPTH_MAX {
            return Err(format!(
                "calls between resources are nested too deeply (at most {CALL_DEPTH_MAX})"
            ));
        }
        depth.set(depth.get() + 1);
        let _in_call = InCall(depth);
        let callee_thread = callee.lua.current_thread().to_pointer() as usize;
        self.0
            .invokers
            .borrow_mut()
            .push((caller.to_owned(), resource.to_owned(), callee_thread));
        let _in_invoker = InInvoker(&self.0.invokers);
        let results = callee.call_provided(name, &args, until)?;
        let mut out = MultiValue::new();
        for r in &results {
            out.push_back(to_lua(lua, r).map_err(|e| first_line(&err(e)))?);
        }
        Ok(out)
    }
}

fn add_handler(lua: &Lua, handlers: &Table, event: &str, f: Function) -> mlua::Result<()> {
    let list: Table = match handlers.raw_get::<Value>(event)? {
        Value::Table(t) => t,
        _ => {
            let t = lua.create_table()?;
            handlers.raw_set(event, t.clone())?;
            t
        }
    };
    list.raw_push(f)
}

/// Calls each handler of `event` with `args`; one failing does not stop
/// the others. Returns their errors.
fn call_all(handlers: &Table, event: &str, args: &MultiValue) -> Vec<String> {
    call_each(handlers, event, args, || || ())
}

fn call_each<F: FnOnce()>(handlers: &Table, event: &str, args: &MultiValue, mut checkpoint: impl FnMut() -> F) -> Vec<String> {
    let Ok(Value::Table(list)) = handlers.raw_get::<Value>(event) else { return Vec::new() };
    let mut errors = Vec::new();
    for f in list.sequence_values::<Function>().flatten() {
        let rollback = checkpoint();
        if let Err(e) = f.call::<()>(args.clone()) {
            rollback();
            errors.push(format!("{event}: {}", err(e)));
        }
    }
    errors
}

fn ask_all(handlers: &Table, event: &str, args: &MultiValue) -> (bool, Vec<String>) {
    let (refused, errors) = refusal_of(handlers, event, args);
    (refused.is_none(), errors)
}

/// Every handler of `event` is asked, so none is skipped because another said no. The reason comes
/// from the first that refused; a handler's error is not a refusal.
fn refusal_of(handlers: &Table, event: &str, args: &MultiValue) -> (Option<String>, Vec<String>) {
    let Ok(Value::Table(list)) = handlers.raw_get::<Value>(event) else { return (None, Vec::new()) };
    let (mut refused, mut errors) = (None::<String>, Vec::new());
    for f in list.sequence_values::<Function>().flatten() {
        match f.call::<(Value, Value)>(args.clone()) {
            Ok((Value::Boolean(false), why)) => {
                let why = match why {
                    Value::String(s) => s.to_string_lossy(),
                    _ => String::new(),
                };
                refused.get_or_insert(why);
            }
            Ok(_) => {}
            Err(e) => errors.push(format!("{event}: {}", err(e))),
        }
    }
    (refused, errors)
}

/// JSON as a Lua value: null is nil, arrays and objects plain tables.
pub fn to_lua(lua: &Lua, v: &Json) -> mlua::Result<Value> {
    Ok(match v {
        Json::Null => Value::Nil,
        Json::Bool(b) => Value::Boolean(*b),
        // Luau's numbers are doubles.
        Json::Number(n) => Value::Number(n.as_f64().unwrap_or(0.0)),
        Json::String(s) => Value::String(lua.create_string(s)?),
        Json::Array(a) => {
            let t = lua.create_table_with_capacity(a.len(), 0)?;
            for (i, x) in a.iter().enumerate() {
                t.raw_set(i + 1, to_lua(lua, x)?)?;
            }
            Value::Table(t)
        }
        Json::Object(o) => {
            let t = lua.create_table_with_capacity(0, o.len())?;
            for (k, x) in o {
                t.raw_set(k.as_str(), to_lua(lua, x)?)?;
            }
            Value::Table(t)
        }
    })
}

/// How deep a script's value may nest to cross into the host as JSON. The conversion recurses in Rust with
/// no limit of its own, so a table nested far enough, or one that holds itself, would end the process.
/// A page's messages are checked the same way (`nui::message`).
const MOST_DEPTH: usize = 32;
/// How many values it may hold, each written out wherever it is shared (so a flat list of about a million
/// numbers, more JSON than a message carries anyway).
const MOST_TO_JSON: usize = 1 << 20;

thread_local! {
    /// The last time limit seen passed on this thread.
    static PASSED: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// How many of Luau's interrupt asks (calls and loop turns) pass between
/// two looks at the clock for the time limit.
const CLOCK_EVERY: u32 = 64;

/// How many timers a script may have at once. Each is a table and a function
/// that live until they run or are cleared, and nothing bounded them: a loop
/// of `set_interval`s grew a resource for as long as it ran. One more is
/// refused with an error until some have run or are cleared.
const MOST_TIMERS: i64 = 1024;

/// Whether `v` can be turned into JSON: not nested past [`MOST_DEPTH`], and not one whose tables are shared
/// so often that writing each out in full has no end (`local t = {1} for i = 1, 20 do t = {t, t} end`).
/// Walked here first, within those two; what follows converts it as ever. The walk is not stopped by the
/// time limit (it is not script): at the second limit it takes about a tenth of a second.
fn within_json(v: &Value) -> mlua::Result<()> {
    let mut left = MOST_TO_JSON;
    nested(v, 0, &mut left)
}

fn nested(v: &Value, depth: usize, left: &mut usize) -> mlua::Result<()> {
    *left = left.checked_sub(1).ok_or_else(|| mlua::Error::runtime("too much to turn into JSON"))?;
    if depth > MOST_DEPTH {
        return Err(mlua::Error::runtime("nested too deeply to turn into JSON"));
    }
    if let Value::Table(t) = v {
        for pair in t.pairs::<Value, Value>() {
            let (k, v) = pair?;
            // A key is hardly ever a table; where one is, it is walked like any other.
            if matches!(k, Value::Table(_)) {
                nested(&k, depth + 1, left)?;
            }
            nested(&v, depth + 1, left)?;
        }
    }
    Ok(())
}

/// A script's values (a host function's arguments) as JSON.
pub fn to_json(lua: &Lua, args: Variadic<Value>) -> mlua::Result<Vec<Json>> {
    args.into_iter()
        .map(|v| if v.is_nil() { Ok(Json::Null) } else {
            within_json(&v)?;
            lua.from_value(v)
        })
        .collect()
}

#[cfg(test)]
mod tests;
