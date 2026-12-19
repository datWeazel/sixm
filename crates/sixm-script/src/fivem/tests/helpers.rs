#![allow(unused_imports)]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Value, Variadic};
use serde_json::json;

use super::super::*;
use crate::to_json;

pub(super) const MANIFEST_TEXT: &str = r#"
fx_version "cerulean"
game { 'gta5' }
lua54 'yes'
author 'someone'
version '1.2.3'
files {
    "ui/*.png",
    "ui/index.html"
}
ui_page "ui/index.html"
shared_script 'config.lua'
client_scripts { 'a.lua', 'b.lua' }
server_script { "s.lua" }
server_export "Lock"
exports { 'One', 'Two' }
my_data 'thing' { some = 'table' }
"#;

pub(super) type Said = Rc<RefCell<Vec<(String, Vec<Json>)>>>;

/// A VM with FiveM's side on, its messages kept.
pub(super) fn vm(server: bool, info: &Info) -> (Vm, Said) {
    vm_named("radar", server, info, None)
}

/// The same, a resource of another name, found by the others in `calls`.
pub(super) fn vm_named(name: &str, server: bool, info: &Info, calls: Option<&crate::Calls>) -> (Vm, Said) {
    vm_with(name, server, info, calls, |_, _| {})
}

/// The same, with `before` giving the VM more of the host before the layer starts.
pub(super) fn vm_with(name: &str, server: bool, info: &Info, calls: Option<&crate::Calls>, before: impl FnOnce(&Vm, &Said)) -> (Vm, Said) {
    let vm = Vm::new(
        name,
        Limits {
            memory: 64 << 20,
            per_call: Duration::from_millis(500),
        },
        |_| {},
    )
    .unwrap();
    if let Some(calls) = calls {
        vm.join(calls);
    }
    let said: Said = Default::default();
    let s = said.clone();
    if server {
        vm.function("net", "emit", move |lua, (to, name, args): (i64, String, Variadic<Value>)| {
            s.borrow_mut().push((format!("net {to} {name}"), to_json(lua, args)?));
            Ok(())
        })
        .unwrap();
        vm.function("", "players", |lua, ()| to_lua(lua, &json!([{"id": 3, "name": "p"}]))).unwrap();
        vm.function("", "player", |lua, id: u32| {
            let record = match id {
                3 => json!({"id": 3, "name": "p", "key": "ab", "ping": 48, "pos": {"x": 1, "y": 2, "z": 3}}),
                // Signed in with Fluxer, and two accounts that are not a plain run of digits.
                4 => json!({"id": 4, "name": "q", "key": "cd", "fluxer": {"id": "1234567890123456789", "username": "q", "name": "Q"}}),
                5 => json!({"id": 5, "name": "r", "key": "ef", "fluxer": {"id": "12:34", "username": "r", "name": "R"}}),
                6 => json!({"id": 6, "name": "s", "key": "gh", "fluxer": {"id": "", "username": "s", "name": "S"}}),
                _ => Json::Null,
            };
            to_lua(lua, &record)
        })
        .unwrap();
        vm.function("", "is_admin", |_, id: i64| Ok(id == 3)).unwrap();
        vm.function("", "kick", |_, _: Value| Ok(true)).unwrap();
        vm.set("SERVER", true).unwrap();
    } else {
        vm.function("net", "emit", move |lua, (name, args): (String, Variadic<Value>)| {
            s.borrow_mut().push((format!("net {name}"), to_json(lua, args)?));
            Ok(())
        })
        .unwrap();
        vm.function("", "me", |lua, ()| to_lua(lua, &json!({"id": 7, "name": "me"}))).unwrap();
        vm.function("", "players", |lua, ()| to_lua(lua, &json!([{"id": 7, "name": "me"}]))).unwrap();
        vm.function("", "player", |lua, id: u32| to_lua(lua, &if id == 7 { json!({"id": 7, "name": "me"}) } else { Json::Null })).unwrap();
        let s = said.clone();
        vm.function("ui", "notify", move |_, (text, _): (String, Value)| {
            s.borrow_mut().push(("notice".into(), vec![text.into()]));
            Ok(())
        })
        .unwrap();
        vm.function("input", "overlay_busy", |_, ()| Ok(false)).unwrap();
        vm.function("input", "has_key", |_, k: String| Ok(k == "f5")).unwrap();
        vm.function("input", "pressed", |lua, k: String| Ok(lua.named_registry_value::<Option<String>>("pressed")? == Some(k))).unwrap();
        vm.function("input", "down", |lua, k: String| Ok(lua.named_registry_value::<Option<String>>("pressed")? == Some(k))).unwrap();
        vm.set("CLIENT", true).unwrap();
    }
    let s = said.clone();
    vm.function("__fivem", "others", move |lua, (name, args): (String, Variadic<Value>)| {
        s.borrow_mut().push((format!("others {name}"), to_json(lua, args)?));
        Ok(())
    })
    .unwrap();
    let s = said.clone();
    vm.function("__fivem", "others_except", move |lua, (except, name, args): (String, String, Variadic<Value>)| {
        s.borrow_mut().push((format!("except {except} {name}"), to_json(lua, args)?));
        Ok(())
    })
    .unwrap();
    before(&vm, &said);
    vm.enable_fivem(info).unwrap();
    (vm, said)
}

/// The frames [`run_for`] runs at the least.
pub(super) const FEWEST_FRAMES: u32 = 3;

/// Frames for `ms` of wall time, and never fewer than [`FEWEST_FRAMES`]: a
/// busy machine can let a few milliseconds pass in one frame, and a test
/// that waits for "the next frame" must see it.
pub(super) fn run_for(vm: &Vm, ms: u64) -> Vec<String> {
    let (start, mut errors, mut frames) = (Instant::now(), Vec::new(), 0);
    while frames < FEWEST_FRAMES || start.elapsed() < Duration::from_millis(ms) {
        frames += 1;
        errors.extend(vm.fire("tick", &[]));
        errors.extend(vm.tick());
        std::thread::sleep(Duration::from_millis(1));
    }
    errors
}

/// sixm's player data as a host keeps it, each set written down.
pub(super) const PLAYER_DATA: &str = r#"
local store = {}
player_data = {
    set = function(id, k, v)
        if id == 9 then return false, "no such player" end
        __log("player_data.set", id, k, v)
        store[id .. "/" .. k] = v
        return true
    end,
    get = function(id, k) return store[id .. "/" .. k] end,
}
"#;

pub(super) fn data_vm(server: bool) -> (Vm, Said) {
    vm_with("radar", server, &Info::default(), None, |vm, said| {
        let s = said.clone();
        vm.function("", "__log", move |lua, (name, args): (String, Variadic<Value>)| {
            s.borrow_mut().push((name, to_json(lua, args)?));
            Ok(())
        })
        .unwrap();
        vm.load("data", PLAYER_DATA).unwrap();
    })
}

/// A FiveM resource of the server, running: its scripts loaded, then published.
pub(super) fn running(calls: &crate::Calls, name: &str, exports: &[&str], script: &str) -> Rc<Vm> {
    let info = Info {
        meta: Default::default(),
        exports: exports.iter().map(|e| e.to_string()).collect(),
        convars: Default::default(),
    };
    let (vm, _) = vm_named(name, true, &info, Some(calls));
    vm.load_fivem("s.lua", script).unwrap();
    let vm = Rc::new(vm);
    calls.publish(&vm);
    vm
}

/// The chat suggestions a resource passed on, in order, of `said`.
pub(super) fn suggested(said: &Said, event: &str) -> Vec<Json> {
    let name = format!("others {event}");
    said.borrow().iter().filter(|(n, _)| *n == name).map(|(_, a)| a[0].clone()).collect()
}

/// sixm's own functions as a game gives them, each call written down.
pub(super) const GAME_MOCKS: &str = r#"
local function log(name) return function(...) __log(name, ...) end end
teleport = { to = log("teleport.to"), busy = function() return false end }
seat = { put = log("seat.put"), leave = log("seat.leave") }
marker = {
    set = function(id, spot)
        if spot.x > 1e5 then error("marker.set: x is past 100000") end
        __log("marker.set", id, spot.x, spot.kind, spot.colour, spot.scale, spot.alpha) return true
    end,
    clear = log("marker.clear"),
}
map = { load = log("map.load"), unload = log("map.unload"), loaded = function(n) return n == "shown" end, waypoint = function(...) __log("map.waypoint", ...) if wp_ok == false then return false end wp_token = (wp_token or 0) + 1 return true, wp_token end,
    waypoint_release = function(...) __log("map.waypoint_release", ...) return true end,
    route = function(...) __log("map.route", ...) if wp_ok == false then return false end wp_token = (wp_token or 0) + 1 return true, wp_token end }
waypoint = function() if wp then return 10, 20, 30 end return nil end
weapon = { current = function() return held or "362c337e" end, remove = log("weapon.remove") }
ammo = { count = function() return 12, 250 end, fill = log("ammo.fill") }
health = { set = log("health.set"), revive = function(...) __log("health.revive", ...) return false end }
car = { engine = log("car.engine"), repair = log("car.repair"), health = function() return if car_body then { body = car_body, parts = 0 } else nil end,
    door = function(...) __log("car.door", ...) return true end, doors = function(id) return if id == nil then open_doors or {} else { "boot" } end,
    lights = function(...)
        if select('#', ...) == 0 then return lights_now end
        __log("car.lights", ...)
        if lights_ok == false then return false end
        held_lights = table.clone((...))
        return true
    end,
    lights_held = function() return table.clone(held_lights or {}) end }
anim = { play = function(dict, ...) if dict == "" then error("bad dictionary") end __log("anim.play", dict, ...) end,
    stop = log("anim.stop"), playing = function() return true end,
    is = function(dict, clip) return (anim_state or {})[dict .. "/" .. clip] end }
screen = { fade = function(...) __log("screen.fade", ...) return fade_ok ~= false end,
    effect = function(...) __log("screen.effect", ...) return effects_ok ~= false end, effect_stop = log("screen.effect_stop"),
    filter = function(...) __log("screen.filter", ...) return filter_ok ~= false end,
    faded = function() local c = cover or { 0, 0 } return c[1], c[2] end }
wanted = { get = function() return 2 end, set = log("wanted.set"), clear = log("wanted.clear"), set_max = log("wanted.set_max") }
ped = { set = log("ped.set"), face = log("ped.face") }
me = function() return { id = 3 } end
input.block = log("input.block")
__fivem.game = {
    PlayerPedId = function() return 11 end,
    VehToNet = function(v) return if v == 22 then 900 else 0 end,
    GetVehiclePedIsIn = function(p) return if p == 11 and in_car then in_car else 0 end,
    IsPedInAnyVehicle = function(p) return p == 11 and in_car ~= nil end,
    DoesEntityExist = function(e) return e == 11 or e == 22 end,
    GetPedInVehicleSeat = function(v, s) return if v == in_car and s == -1 and driver then 11 else 0 end,
    DoesBlipExist = function(b) return b == 5 end,
    RemoveBlip = log("RemoveBlip"),
    AddBlipForCoord = function() blips = (blips or 40) + 1 return blips end,
    SetBlipSprite = function() end, SetBlipScale = function() end, SetBlipColour = function() end,
}
"#;

pub(super) fn game_vm() -> (Vm, Said) {
    vm_with("radar", false, &Info::default(), None, |vm, said| {
        let s = said.clone();
        vm.function("", "__log", move |lua, (name, args): (String, Variadic<Value>)| {
            s.borrow_mut().push((name, to_json(lua, args)?));
            Ok(())
        })
        .unwrap();
        vm.function("input", "has_key", |_, _: String| Ok(true)).unwrap();
        vm.load("mocks", GAME_MOCKS).unwrap();
    })
}

/// Only the calls the mocks wrote down, in order.
pub(super) fn logged(said: &Said) -> Vec<(String, Vec<Json>)> {
    said.borrow().iter().filter(|(name, _)| !name.contains(' ') && name != "notice").cloned().collect()
}

/// Whether an `effect_stop` of `name` came after the last `effect` of it.
pub(super) fn said_after_last_play(said: &Said, name: &str) -> bool {
    let log = logged(said);
    let last_play = log.iter().rposition(|(f, a)| f == "screen.effect" && a.first() == Some(&json!(name)));
    let last_stop = log.iter().rposition(|(f, a)| f == "screen.effect_stop" && a.first() == Some(&json!(name)));
    matches!((last_play, last_stop), (Some(p), Some(s)) if s > p)
}
