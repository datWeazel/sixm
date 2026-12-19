use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Value, Variadic};
use serde_json::json;

use super::*;
use crate::to_json;

const MANIFEST_TEXT: &str = r#"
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

type Said = Rc<RefCell<Vec<(String, Vec<Json>)>>>;

/// A VM with FiveM's side on, its messages kept.
fn vm(server: bool, info: &Info) -> (Vm, Said) {
    vm_named("radar", server, info, None)
}

/// The same, a resource of another name, found by the others in `calls`.
fn vm_named(name: &str, server: bool, info: &Info, calls: Option<&crate::Calls>) -> (Vm, Said) {
    vm_with(name, server, info, calls, |_, _| {})
}

/// The same, with `before` giving the VM more of the host before the layer starts.
fn vm_with(name: &str, server: bool, info: &Info, calls: Option<&crate::Calls>, before: impl FnOnce(&Vm, &Said)) -> (Vm, Said) {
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
const FEWEST_FRAMES: u32 = 3;

/// Frames for `ms` of wall time, and never fewer than [`FEWEST_FRAMES`]: a
/// busy machine can let a few milliseconds pass in one frame, and a test
/// that waits for "the next frame" must see it.
fn run_for(vm: &Vm, ms: u64) -> Vec<String> {
    let (start, mut errors, mut frames) = (Instant::now(), Vec::new(), 0);
    while frames < FEWEST_FRAMES || start.elapsed() < Duration::from_millis(ms) {
        frames += 1;
        errors.extend(vm.fire("tick", &[]));
        errors.extend(vm.tick());
        std::thread::sleep(Duration::from_millis(1));
    }
    errors
}

#[test]
fn a_manifest_is_read_in_order() {
    let m = Manifest::read(MANIFEST_TEXT).unwrap();
    assert_eq!(m.one("fx_version"), Some("cerulean"));
    assert_eq!(m.one("ui_page"), Some("ui/index.html"));
    assert_eq!(m.list("file"), ["ui/*.png", "ui/index.html"]);
    assert_eq!(m.scripts("client"), ["config.lua", "a.lua", "b.lua"]);
    assert_eq!(m.scripts("server"), ["config.lua", "s.lua"]);
    assert_eq!(m.info("server").exports, ["Lock"]);
    assert_eq!(m.info("client").exports, ["One", "Two"]);
    let deps = Manifest::read("dependencies { 'core', 'oxmysql' }\ndependency 'extra'").unwrap();
    assert_eq!(deps.list("dependency"), ["core", "oxmysql", "extra"]);
    assert!(Manifest::read("while true do end").unwrap_err().contains("took longer"));
    assert!(Manifest::read("this is not lua").is_err());
}

#[test]
fn file_patterns_stay_in_their_folder() {
    for (p, s, yes) in [
        ("ui/*.png", "ui/a.png", true),
        ("ui/*.png", "ui/sub/a.png", false),
        ("ui/**/*.png", "ui/sub/deep/a.png", true),
        ("ui/**/*.png", "ui/a.png", true),
        ("**/*.lua", "a.lua", true),
        ("*.lua", "x/a.lua", false),
        ("A.lua", "a.lua", true),
        ("**", "x/y", true),
    ] {
        assert_eq!(matches(p, s), yes, "{p} {s}");
    }
}

#[test]
fn remove_only_the_registered_listener() {
    let (vm, _) = vm(true, &Info::default());
    vm.load_fivem(
        "listeners.lua",
        r#"
        local seen = ""
        local function f() seen = seen .. "F" end
        local first = AddEventHandler("order", f)
        local middle = AddEventHandler("order", function() seen = seen .. "G" end)
        local last = RegisterNetEvent("order", f)
        local function check(expected)
            seen = ""
            TriggerEvent("order")
            assert(seen == expected)
        end
        check("FGF")
        RemoveEventHandler(last)
        check("FG")
        RemoveEventHandler(last)
        check("FG")
        RemoveEventHandler(first)
        check("G")
        RemoveEventHandler(middle)
        check("")
        "#,
    )
    .unwrap();
}

#[test]
fn cfx_words_become_luau_and_lines_stay() {
    assert_eq!(joaat("adder"), -1_216_765_807);
    let (out, _) = translate("local a <const> = `adder` -- `x`\nlocal s = 'a `b`' .. [[ `c`\n ]]\nif a <b then end");
    assert_eq!(out, "local a  = (-1216765807) -- `x`\nlocal s = 'a `b`' .. [[ `c`\n ]]\nif a <b then end");
}

#[test]
fn nested_events_keep_their_own_cancellation() {
    for server in [false, true] {
        let (vm, said) = vm(server, &Info::default());
        vm.load_fivem(
            "nested.lua",
            r#"
            AddEventHandler("inner", function(stop) if stop then CancelEvent() end end)
            AddEventHandler("outer", function(stop)
                if stop then CancelEvent() end
                inner_ok = TriggerEvent("inner", not stop)
                inner_stop = WasEventCanceled()
            end)
            for _, stop in ipairs({true, false}) do
                assert(TriggerEvent("outer", stop) == (not stop))
                assert(WasEventCanceled() == stop)
                assert(inner_ok == stop and inner_stop == (not stop))
            end
            AddEventHandler("later", function() Wait(0); CancelEvent(); resumed = true end)
            assert(TriggerEvent("later") and not WasEventCanceled())
            "#,
        )
        .unwrap();
        assert_eq!(said.borrow().len(), 5);
        assert!(run_for(&vm, 10).is_empty());
        assert_eq!(vm.eval("return resumed").unwrap(), json!(true));
        vm.load_fivem("clean.lua", "assert(TriggerEvent('clean') and not WasEventCanceled())").unwrap();
    }
}

/// sixm's player data as a host keeps it, each set written down.
const PLAYER_DATA: &str = r#"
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

fn data_vm(server: bool) -> (Vm, Said) {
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

/// A player's hit is `weaponDamageEvent` for FiveM's server scripts, and
/// CancelEvent in a handler stops it, as sixm's `impact` veto. Pushes are
/// not weapon damage; nothing listens until a handler is added.
#[test]
fn weapon_damage_is_heard_and_can_be_cancelled() {
    let (vm, _) = vm(true, &Info::default());
    assert!(!vm.handles("impact"), "no handler, nothing to ask");
    vm.load_fivem(
        "s.lua",
        r#"
        heard = {}
        AddEventHandler('weaponDamageEvent', function(sender, data)
            table.insert(heard, { sender, source, data.weaponType, data.weaponDamage, data.hitGlobalId, data.hitPlayer or false, data.hitComponent, data.localPosX })
            if data.weaponDamage > 50 then CancelEvent() end
        end)
        "#,
    )
    .unwrap();
    assert!(vm.handles("impact"));
    let hit = |target: Json, damage: i32| {
        json!({"target": target, "kind": "bullet", "damage": damage, "weapon": 0x1b06d571, "bone": 31086, "at": [1.0, 2.0, 3.0]})
    };
    assert!(vm.ask("impact", &[json!(4), hit(json!({"player": 7}), 20)]).0, "a light hit goes on");
    assert!(!vm.ask("impact", &[json!(4), hit(json!({"object": 900}), 80)]).0, "cancelled");
    assert!(vm.ask("impact", &[json!(4), hit(json!({"player": 7}), 0)]).0, "a push is not weapon damage");
    assert_eq!(
        vm.eval("return heard").unwrap(),
        json!([[4, 4, 0x1b06d571, 20, 0, 7, 31086, 1], [4, 4, 0x1b06d571, 80, 900, false, 31086, 1]])
    );
}

/// A player's state bag is their player data: replicated sets go out, the
/// rest stay in the resource, and handlers hear both.
#[test]
fn a_players_state_bag_is_their_player_data() {
    let (vm, said) = data_vm(true);
    vm.load_fivem(
        "s.lua",
        r#"
        heard = {}
        AddStateBagChangeHandler("job", nil, function(bag, key, value, _, replicated)
            heard[#heard + 1] = { bag, key, value, replicated, GetPlayerFromStateBagName(bag) }
        end)
        local other = AddStateBagChangeHandler(nil, "player:4", function() heard[#heard + 1] = "wrong" end)
        RemoveStateBagChangeHandler(other)
        Player(3).state.job = "police"
        Player("3").state:set("cash", { 1, 2 }, true)
        Player(3).state:set("secret", 5, false)
        Player(-1).state.job = "nobody"
        Player(9).state.job = "refused"
        local list = { 1 }
        Player(3).state:set("list", list, false)
        list[1] = 2
        local back = Player(3).state.list
        back[1] = 3
        AddStateBagChangeHandler("list", nil, function(_, _, v) v[1] = 9 end)
        Player(3).state:set("list", { 5 }, false)
        copies = { Player(3).state.list[1], Player(9).state.job == nil }
        got = { Player(3).state.job, Player(3).state.cash[2], Player(3).state.secret, Player(-1).state.job == nil,
            GetStateBagValue("player:3", "job"), GetStateBagValue("player:x", "job") == nil, GetPlayerFromStateBagName("global") }
        "#,
    )
    .unwrap();
    assert!(run_for(&vm, 3).is_empty());
    assert_eq!(vm.eval("return got").unwrap(), json!(["police", 2, 5, true, "police", true, 0]));
    assert_eq!(vm.eval("return heard").unwrap(), json!([["player:3", "job", "police", true, 3]]), "a refused set is heard by nobody");
    assert!(run_for(&vm, 2).is_empty());
    assert_eq!(vm.eval("return { copies[1], copies[2], Player(3).state.list[1] }").unwrap(), json!([5, true, 5]), "a handler changing its value changes nothing");
    // A player who leaves takes their values with them.
    assert!(vm.fire("player_left", &[json!({"id": 3}), json!("quit")]).is_empty());
    assert_eq!(vm.eval("return Player(3).state.secret == nil").unwrap(), json!(true));
    let sets: Vec<_> = said.borrow().iter().filter(|(x, _)| x == "player_data.set").cloned().collect();
    assert_eq!(
        sets,
        vec![
            ("player_data.set".into(), vec![json!(3), json!("job"), json!("police")]),
            ("player_data.set".into(), vec![json!(3), json!("cash"), json!([1, 2])]),
        ]
    );
}

/// `GlobalState` is the server's own data, player 0's: the server's scripts
/// set it for every game, games read it and hear its changes as bag "global".
#[test]
fn global_state_is_the_servers_own_data() {
    let (server, said) = data_vm(true);
    server
        .load_fivem(
            "s.lua",
            r#"
            heard = {}
            AddStateBagChangeHandler("weather", "global", function(bag, key, value, _, replicated)
                heard[#heard + 1] = { bag, key, value, replicated }
            end)
            GlobalState.weather = "rain"
            GlobalState:set("open", { shops = 3 }, true)
            -- Player 0 is no player: its bag is not the global one.
            Player(0).state.weather = "snow"
            Player("0").state:set("open", false, true)
            got = { GlobalState.weather, GlobalState.open.shops, GetStateBagValue("global", "weather"),
                Player(0).state.weather == nil, GetStateBagValue("player:0", "weather") == nil }
            "#,
        )
        .unwrap();
    assert!(run_for(&server, 3).is_empty());
    assert_eq!(server.eval("return got").unwrap(), json!(["rain", 3, "rain", true, true]));
    assert_eq!(server.eval("return heard").unwrap(), json!([["global", "weather", "rain", true]]));
    let sets: Vec<_> = said.borrow().iter().filter(|(x, _)| x == "player_data.set").cloned().collect();
    assert_eq!(
        sets,
        vec![
            ("player_data.set".into(), vec![json!(0), json!("weather"), json!("rain")]),
            ("player_data.set".into(), vec![json!(0), json!("open"), json!({"shops": 3})]),
        ]
    );

    let (game, _) = data_vm(false);
    game.load("t", "player_data.set(0, 'weather', 'rain')").unwrap();
    game.load_fivem(
        "c.lua",
        r#"
        heard = {}
        AddStateBagChangeHandler("", "global", function(bag, key, value) heard[#heard + 1] = { bag, key, value } end)
        before = GlobalState.weather
        "#,
    )
    .unwrap();
    game.load("t", "player_data.set(0, 'weather', 'sun')").unwrap();
    assert!(game.fire("player_data", &[json!(0), json!("weather"), json!("sun")]).is_empty());
    assert!(run_for(&game, 3).is_empty());
    assert_eq!(game.eval("return { before, GlobalState.weather }").unwrap(), json!(["rain", "sun"]));
    assert_eq!(game.eval("return heard").unwrap(), json!([["global", "weather", "sun"]]));
}

/// A game reads its own bag and the others' as the server set them, and
/// hears the server's changes; its own sets stay in it.
#[test]
fn a_game_hears_the_servers_changes_to_state_bags() {
    let (vm, said) = data_vm(false);
    vm.load("t", "player_data.set(7, 'job', 'medic') player_data.set(8, 'pos', {x = 1, y = 2, z = 3})").unwrap();
    vm.load_fivem(
        "c.lua",
        r#"
        heard = {}
        AddStateBagChangeHandler("", "", function(bag, key, value, _, replicated) heard[#heard + 1] = { bag, key, value, replicated } end)
        LocalPlayer.state:set("mood", "calm", true)
        got = { LocalPlayer.state.job, Player(8).state.pos.y, type(Player(8).state.pos), LocalPlayer.state.mood }
        "#,
    )
    .unwrap();
    assert!(vm.fire("player_data", &[json!(8), json!("job"), json!("taxi")]).is_empty());
    vm.load("t", "player_data.set(7, 'mood', 'busy')").unwrap();
    assert!(vm.fire("player_data", &[json!(7), json!("mood"), json!("busy")]).is_empty());
    assert_eq!(vm.eval("return LocalPlayer.state.mood").unwrap(), json!("busy"), "the server's change replaces the game's own");
    assert!(run_for(&vm, 3).is_empty());
    assert_eq!(vm.eval("return got").unwrap(), json!(["medic", 2, "vector3", "calm"]));
    assert_eq!(
        vm.eval("return heard").unwrap(),
        json!([["player:7", "mood", "calm", false], ["player:8", "job", "taxi", true], ["player:7", "mood", "busy", true]])
    );
    assert_eq!(said.borrow().iter().filter(|(x, _)| x == "player_data.set").count(), 3, "only the test's own sets");
}

#[test]
fn get_player_ping_is_the_players_ping() {
    let (vm, _said) = vm(true, &Info::default());
    vm.load_fivem("ping.lua", "known, by_text, stranger = GetPlayerPing(3), GetPlayerPing('3'), GetPlayerPing(9)").unwrap();
    assert_eq!(vm.eval("return {known, by_text, stranger}").unwrap(), json!([48, 48, 0]), "nil is 0, as FiveM");
}

/// Routing buckets are sixm's zones, a player has no tokens, and a death
/// reaches baseevents' handlers with the player as `source`.
#[test]
fn buckets_commands_and_deaths_on_the_server() {
    let (vm, said) = vm_with("radar", true, &Info::default(), None, |vm, said| {
        let s = said.clone();
        vm.function("", "set_zone", move |_, (id, zone): (u32, u32)| {
            s.borrow_mut().push(("set_zone".into(), vec![json!(id), json!(zone)]));
            Ok(true)
        })
        .unwrap();
        let s = said.clone();
        vm.function("", "set_zone_ambient", move |_, (zone, on): (u32, bool)| {
            s.borrow_mut().push(("set_zone_ambient".into(), vec![json!(zone), json!(on)]));
            Ok(())
        })
        .unwrap();
        vm.function("", "commands", |lua, ()| to_lua(lua, &json!([{"name": "car", "help": "", "restricted": false, "resource": "car"}]))).unwrap();
        vm.function("", "player", |lua, id: u32| {
            let record = if id == 3 {
                json!({"id": 3, "name": "p", "key": "ab", "zone": 4, "weapon": "362c337e", "pos": {"x": 1, "y": 2, "z": 3}})
            } else {
                Json::Null
            };
            to_lua(lua, &record)
        })
        .unwrap();
    });
    vm.load_fivem(
        "s.lua",
        r#"
        SetPlayerRoutingBucket(3, 7)
        SetPlayerRoutingBucket(-1, 7)
        SetEntityRoutingBucket(GetPlayerPed(3), 2)
        refused = { pcall(SetPlayerRoutingBucket, 3, 2.6), pcall(SetPlayerRoutingBucket, 3, nil), pcall(SetPlayerRoutingBucket, 3, "x"),
            pcall(SetRoutingBucketPopulationEnabled, -1, false), (pcall(SetEntityRoutingBucket, GetPlayerPed(3))) }
        SetRoutingBucketPopulationEnabled(7, false)
        SetGameType("race")
        SetMapName("city")
        SetConvarServerInfo("tags", "rp")
        later = { #GetPlayerTokens(3), GetGameBuildNumber() }
        got = { GetPlayerRoutingBucket(3), GetPlayerRoutingBucket(9), GetEntityRoutingBucket(GetPlayerPed(3)), GetNumPlayerTokens(3),
            GetPlayerToken(3, 0) == nil, GetPlayerGuid(3), GetSelectedPedWeapon(GetPlayerPed(3)), GetSelectedPedWeapon(0),
            GetRegisteredCommands()[1].name }
        RegisterNetEvent("baseevents:onPlayerKilled", function(killer, data) TriggerEvent("killed", source, killer, data.weaponhash) end)
        AddEventHandler("baseevents:onPlayerDied", function(kind, at) TriggerEvent("died", source, kind, at) end)
        "#,
    )
    .unwrap();
    assert_eq!(vm.eval("return got").unwrap(), json!([4, 0, 4, 0, true, "ab", 908866430, 0, "car"]));
    assert_eq!(vm.eval("return later").unwrap(), json!([0, 0]), "no tokens, no GTA V build");
    assert_eq!(vm.eval("return refused").unwrap(), json!([false, false, false, false, false]), "a bucket that is no whole number moves nobody");
    assert!(vm.fire("player_died", &[json!({"id": 3, "name": "p"}), json!({"weapon": 5, "killer": 4})]).is_empty());
    assert!(vm.fire("player_died", &[json!({"id": 3, "name": "p"}), json!({"weapon": 0})]).is_empty());
    let said = said.borrow();
    let find = |n: &str| said.iter().find(|(x, _)| x == n).map(|(_, a)| Json::from(a.clone())).unwrap_or_default();
    assert_eq!(find("others killed"), json!([3, 4, 5]));
    assert_eq!(find("others died"), json!([3, -1, [1, 2, 3]]));
    let zones: Vec<_> = said.iter().filter(|(x, _)| x.starts_with("set_zone")).cloned().collect();
    assert_eq!(
        zones,
        vec![
            ("set_zone".into(), vec![json!(3), json!(7)]),
            ("set_zone".into(), vec![json!(3), json!(2)]),
            ("set_zone_ambient".into(), vec![json!(7), json!(false)]),
        ]
    );
}

#[test]
fn threads_wait_and_handlers_have_a_source() {
    let (vm, said) = vm(true, &Info::default());
    vm.load_fivem(
        "s.lua",
        r#"
        steps = {}
        Citizen.CreateThread(function() for i = 1, 3 do steps[#steps + 1] = i; Wait(5) end end)
        CreateThread(function() error("broken") end)
        RegisterNetEvent("hello")
        AddEventHandler("hello", function(pos, list)
            local _source = source
            Wait(1)
            TriggerClientEvent("back", _source, #(pos - vector3(1, 2, 0)), type(pos), list[4], list[1] == nil)
        end)
        RegisterCommand("w", function(source, args) TriggerClientEvent("cmd", source, GetPlayerName(source), args[1], GetEntityCoords(GetPlayerPed(source))) end)
        AddEventHandler("playerDropped", function(reason) TriggerEvent("gone", source, reason) end)
        "#,
    )
    .unwrap();
    assert!(vm.listens("hello") && !vm.listens("gone"));
    let quiet = vm.fire_net("hello", Some(3), &[json!({"x": 1, "y": 2, "z": 4}), json!([null, null, "x", 1])]);
    assert!(quiet.is_empty(), "{quiet:?}");
    vm.command("w", 3, &["one".into()], "w one").unwrap().unwrap();
    // A departure reaches playerDropped with its reason in FiveM's words.
    vm.fire("player_left", &[json!({"id": 3}), json!("timeout")]);
    let errors = run_for(&vm, 60);
    assert!(errors.len() == 1 && errors[0].contains("broken"), "{errors:?}");
    assert_eq!(vm.eval("return steps").unwrap(), json!([1, 2, 3]));
    let said = said.borrow();
    let find = |n: &str| said.iter().find(|(x, _)| x == n).map(|(_, a)| Json::from(a.clone())).unwrap_or_default();
    assert_eq!(find("net 3 back"), json!([4, "vector3", 1, true]));
    assert_eq!(find("net 3 cmd"), json!(["p", "one", {"x": 1, "y": 2, "z": 3}]));
    assert_eq!(find("others gone"), json!([3, "Timed out"]));
}

#[test]
fn closed_kvp_searches_release_their_slots() {
    let vm = Vm::new("search", Limits { per_call: Duration::from_millis(500), ..Limits::CLIENT }, |_| {}).unwrap();
    vm.set("SERVER", true).unwrap();
    vm.function("__fivem", "kvp_keys", |_, ()| Ok(vec!["a1", "b1", "a2"])).unwrap();
    vm.enable_fivem(&Info::default()).unwrap();
    vm.load_fivem(
        "search.lua",
        r#"
        local a, b = StartFindKvp("a"), StartFindKvp("b")
        assert(FindKvp(a) == "a1")
        EndFindKvp(a)
        local c = StartFindKvp("a")
        EndFindKvp(a)
        assert(FindKvp(a) == nil and FindKvp(b) == "b1")
        assert(FindKvp(c) == "a1" and FindKvp(c) == "a2" and FindKvp(c) == nil)
        EndFindKvp(b)
        EndFindKvp(c)
        "#,
    )
    .unwrap();

    let scan = || {
        vm.load_fivem("repeat.lua", "for i = 1, 4096 do EndFindKvp(StartFindKvp('z')) end").unwrap();
        vm.lua().gc_collect().unwrap();
        vm.lua().used_memory()
    };
    let warm = scan();
    // Allow allocator noise, but not thousands of retained empty tables.
    assert!(scan() < warm + 64 * 1024);
}

/// spawnmanager's exports, as FasterMP answers them in the game: points,
/// spawns once the game shows the player there, the hold kept, and the
/// death callback once per death.
#[test]
fn spawnmanagers_exports_are_answered_in_the_game() {
    let (vm, said) = vm_with("radar", false, &Info::default(), None, |vm, said| {
        let s = said.clone();
        vm.function("", "__log", move |lua, (name, args): (String, Variadic<Value>)| {
            s.borrow_mut().push((name, to_json(lua, args)?));
            Ok(())
        })
        .unwrap();
        vm.load(
            "mocks",
            r#"
            local function log(name) return function(...) __log(name, ...) end end
            at = { 0, 0, 0 }
            teleport = { to = function(x, y, z, ...) __log("teleport.to", x, y, z, ...) at = { x, y, z } end, busy = function() return false end }
            health = { revive = function(...) __log("health.revive", ...) return false end,
                hold = function(on) __log("health.hold", on) return ped ~= 0 end }
            dead, ped, gone = false, 0, false
            __fivem.game = {
                PlayerPedId = function() return ped end,
                -- A failed read is what the game's own reads give: false, 0, zeros.
                DoesEntityExist = function() return ped ~= 0 and not gone end,
                IsEntityDead = function() return not gone and dead end,
                GetEntityHealth = function() return if gone or dead then 0 else 200 end,
                GetEntityCoords = function() if gone or unread then return 0, 0, 0 end return at[1], at[2], at[3] end,
                _coords = function() if gone or unread then return nil end return { at[1], at[2], at[3] } end,
            }
            "#,
        )
        .unwrap();
    });
    vm.load_fivem(
        "c.lua",
        r#"
        got = {}
        AddEventHandler("playerSpawned", function(at) got[#got + 1] = at.x or "here" end)
        exports.spawnmanager:setAutoSpawn(false)
        "#,
    )
    .unwrap();
    // No player yet: the hold isn't taken, and is asked again once there is one.
    assert!(vm.fire("tick", &[]).is_empty());
    vm.load("t", "ped = 11").unwrap();
    assert!(vm.fire("tick", &[]).is_empty());
    assert!(vm.fire("tick", &[]).is_empty());
    // One spawn at a time, each heard once the game shows the player there.
    for script in [
        r#"point_i = exports.spawnmanager:addSpawnPoint({ x = 1, y = 2, z = 3, heading = 90 })
           exports.spawnmanager:spawnPlayer(point_i, function(at) got[#got + 1] = "done " .. at.y end)"#,
        r#"exports["spawnmanager"]:spawnPlayer({ x = 4, y = 5, z = 6 })"#,
        r#"exports.spawnmanager:spawnPlayer({ x = 4 })
           exports.spawnmanager:removeSpawnPoint(point_i)
           exports.spawnmanager:spawnPlayer(point_i)
           exports.spawnmanager:spawnPlayer()
           exports.spawnmanager:setAutoSpawn(true)
           ok, why = pcall(function() return exports.other:thing() end)"#,
    ] {
        vm.load_fivem("d.lua", script).unwrap();
        assert!(run_for(&vm, 20).is_empty());
    }
    assert_eq!(vm.eval("return got").unwrap(), json!([1, "done 2", 4, "here"]), "a spawn without x, y and z or with an unknown number is none");
    assert_eq!(vm.eval("return { ok, string.find(tostring(why), 'other is not running', 1, true) ~= nil }").unwrap(), json!([false, true]));

    // The callback: once per death, and a death before it was set isn't one.
    vm.load("t", "dead = true").unwrap();
    assert!(vm.fire("tick", &[]).is_empty());
    vm.load_fivem("e.lua", r#"exports.spawnmanager:setAutoSpawnCallback(function() got[#got + 1] = "died" end)"#).unwrap();
    assert!(vm.fire("tick", &[]).is_empty());
    vm.load("t", "dead = false").unwrap();
    assert!(vm.fire("tick", &[]).is_empty());
    vm.load("t", "dead = true").unwrap();
    assert!(vm.fire("tick", &[]).is_empty());
    assert!(vm.fire("tick", &[]).is_empty());
    assert_eq!(vm.eval("return got").unwrap(), json!([1, "done 2", 4, "here", "died"]));
    // A failed read between two dead samples is no new death.
    vm.load("t", "gone = true").unwrap();
    assert!(vm.fire("tick", &[]).is_empty());
    vm.load("t", "gone = false").unwrap();
    assert!(vm.fire("tick", &[]).is_empty());
    assert_eq!(vm.eval("return #got").unwrap(), json!(5));

    let exact = json!({"exact": true});
    let logged: Vec<_> = said.borrow().iter().filter(|(x, _)| !x.contains(' ')).cloned().collect();
    assert_eq!(
        logged,
        vec![
            ("health.hold".into(), vec![json!(true)]),
            ("health.hold".into(), vec![json!(true)]),
            ("health.hold".into(), vec![json!(true)]),
            ("health.revive".into(), vec![json!(1), json!(2), json!(3)]),
            ("teleport.to".into(), vec![json!(1), json!(2), json!(3), json!(false), exact.clone()]),
            ("health.revive".into(), vec![json!(4), json!(5), json!(6)]),
            ("teleport.to".into(), vec![json!(4), json!(5), json!(6), json!(false), exact]),
            ("health.hold".into(), vec![json!(false)]),
            ("health.revive".into(), vec![]),
            ("health.hold".into(), vec![json!(true)]),
        ]
    );

    // While the game's reads fail, with a ped there, a spawn isn't heard; it
    // is once they come back. A move the game refuses is never heard.
    vm.load("t", "dead, gone, got = false, true, {}").unwrap();
    vm.load_fivem("f.lua", "exports.spawnmanager:spawnPlayer({ x = 7, y = 8, z = 9 })").unwrap();
    assert!(run_for(&vm, 30).is_empty());
    assert_eq!(vm.eval("return #got").unwrap(), json!(0), "unconfirmed: nothing heard");
    vm.load("t", "gone = false").unwrap();
    assert!(run_for(&vm, 30).is_empty());
    assert_eq!(vm.eval("return got").unwrap(), json!([7]));
    vm.load("t", "got = {} teleport.to = function() error('refused') end").unwrap();
    vm.load_fivem("g.lua", "exports.spawnmanager:spawnPlayer({ x = 70, y = 80, z = 90 })").unwrap();
    assert!(run_for(&vm, 30).is_empty());
    assert_eq!(vm.eval("return #got").unwrap(), json!(0), "a refused move is no spawn");

    // The origin is a real place; a newer spawn takes over from one still waiting.
    vm.load("t", "got = {} teleport.to = function(x, y, z) at = { x, y, z } end").unwrap();
    vm.load_fivem("h.lua", "exports.spawnmanager:spawnPlayer({ x = 0, y = 0, z = 0 })").unwrap();
    assert!(run_for(&vm, 30).is_empty());
    assert_eq!(vm.eval("return got").unwrap(), json!([0]));
    // A ped that is there and alive, but whose place the game doesn't give: a
    // spawn near the origin isn't confirmed by the zeros of a failed read.
    vm.load("t", "got, unread = {}, true at = { 40, 40, 40 }").unwrap();
    vm.load_fivem("k.lua", "exports.spawnmanager:spawnPlayer()").unwrap();
    assert!(run_for(&vm, 30).is_empty());
    assert_eq!(vm.eval("return got").unwrap(), json!(["here"]), "no point: alive is enough");
    vm.load("t", "got, teleport.to = {}, function() end").unwrap();
    vm.load_fivem("l.lua", "exports.spawnmanager:spawnPlayer({ x = 1, y = 0, z = 0 })").unwrap();
    assert!(run_for(&vm, 30).is_empty());
    assert_eq!(vm.eval("return #got").unwrap(), json!(0), "a failed read near the origin is no place");
    vm.load("t", "unread, at = false, { 1, 0, 0 }").unwrap();
    assert!(run_for(&vm, 30).is_empty());
    assert_eq!(vm.eval("return got").unwrap(), json!([1]), "heard once the game gives the place");
    vm.load("t", "teleport.to = function(x, y, z) at = { x, y, z } end").unwrap();
    vm.load("t", "got, gone = {}, true").unwrap();
    vm.load_fivem("i.lua", "exports.spawnmanager:spawnPlayer({ x = 1, y = 1, z = 1 }) exports.spawnmanager:spawnPlayer({ x = 30, y = 30, z = 30 })").unwrap();
    assert!(run_for(&vm, 30).is_empty());
    vm.load("t", "gone = false").unwrap();
    assert!(run_for(&vm, 30).is_empty());
    assert_eq!(vm.eval("return got").unwrap(), json!([30]), "only the newer spawn is heard");
    // Two asked before either starts, the newer refused: the older one never moves the player.
    vm.load("t", "got, moved = {}, {} teleport.to = function(x, y, z) if x == 50 then error('refused') end moved[#moved + 1] = x at = { x, y, z } end").unwrap();
    vm.load_fivem("j.lua", "exports.spawnmanager:spawnPlayer({ x = 2, y = 2, z = 2 }) exports.spawnmanager:spawnPlayer({ x = 50, y = 50, z = 50 })").unwrap();
    assert!(run_for(&vm, 30).is_empty());
    assert_eq!(vm.eval("return { #got, #moved }").unwrap(), json!([0, 0]), "the older spawn touched nothing");
}

#[test]
fn the_games_side_has_keys_notices_and_kept_values() {
    let dir = std::env::temp_dir().join(format!("sixm-fivem-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let file = dir.join("radar.json");
    let load = || {
        let (vm, said) = vm(
            false,
            &Info {
                meta: [("version".to_owned(), vec!["1.3".to_owned()])].into(),
                exports: vec!["Lock".into()],
                ..Default::default()
            },
        );
        // Kept values are the host's to give before the scripts: here after.
        (vm, said)
    };
    {
        let raw = Vm::new("radar", Limits::CLIENT, |_| {}).unwrap();
        raw.fivem_kvp(file.clone()).unwrap();
        raw.load("t", "__fivem.kvp_set('a', 'text'); __fivem.kvp_set('n', 3); __fivem.kvp_set('gone', 1); __fivem.kvp_set('gone', nil)").unwrap();
        let again = Vm::new("radar", Limits::CLIENT, |_| {}).unwrap();
        again.fivem_kvp(file.clone()).unwrap();
        assert_eq!(again.eval("return {__fivem.kvp_get('a'), __fivem.kvp_get('n'), #__fivem.kvp_keys()}").unwrap(), json!(["text", 3, 2]));
        assert!(again.load("t", "__fivem.kvp_set('big', string.rep('x', 2000000))").is_err());
        assert_eq!(again.eval("return #__fivem.kvp_keys()").unwrap(), json!(2));
    }
    let _ = std::fs::remove_dir_all(&dir);

    let (vm, said) = load();
    vm.load_fivem(
        "c.lua",
        r#"
        function Lock(a) return a + 1 end
        RegisterCommand("remote", function() TriggerServerEvent("pressed", GetPlayerServerId(PlayerId())) end)
        RegisterKeyMapping("remote", "Open", "keyboard", "F5")
        RegisterKeyMapping("remote2", "Open", "keyboard", "NOSUCH")
        SetNotificationTextEntry("STRING")
        AddTextComponentSubstringPlayerName("plate ~b~SET")
        DrawNotification(false, true)
        got = { GetResourceMetadata(GetCurrentResourceName(), "version"), exports.radar:Lock(4), tostring(vector2(1, 2).yx), #vector2(3, 4),
            json.encode({ vector3(1, 2, 3) }), json.decode("{no") == nil, ("x"):rep(2), type(_G.Lock) }
        TriggerEvent("chat:addMessage", { args = { "a", "b" } })
        "#,
    )
    .unwrap();
    assert_eq!(vm.eval("return got").unwrap(), json!(["1.3", 5, "vector2(2.000000, 1.000000)", 5, r#"[{"x":1,"y":2,"z":3}]"#, true, "xx", "function"]));
    assert!(run_for(&vm, 3).is_empty());
    vm.lua().set_named_registry_value("pressed", "f5").unwrap();
    vm.fire("tick", &[]);
    let said = said.borrow();
    assert!(said.contains(&("notice".into(), vec![json!("plate SET")])), "{said:?}");
    assert!(said.contains(&("net pressed".into(), vec![json!(7)])), "{said:?}");
    assert!(said.contains(&("others chat:add".into(), vec![json!({"kind": "system", "text": "a: b"})])), "{said:?}");
}

/// `GetConvar` and its kin read the settings the host gave the resource, and
/// give the script's own default for what is missing or not of the kind asked.
#[test]
fn convars_are_read_from_what_the_host_gave() {
    let convars = [
        ("name", "Corner"),
        ("cap", "12"),
        ("rate", "1.75"),
        ("on", "true"),
        ("off", "0"),
        ("word", "yes"),
        ("big", "1e999"),
        ("Mixed", "ON"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();
    let info = Info {
        convars,
        ..Default::default()
    };
    for server in [true, false] {
        let (vm, _) = vm(server, &info);
        vm.load_fivem(
            "c.lua",
            r#"
            got = {
                GetConvar("name", "d"), GetConvar("missing", "d"), GetConvar("cap", "d"), GetConvar("NAME", "d"),
                GetConvarInt("cap", 0), GetConvarInt("rate", 0), GetConvarInt("name", 7), GetConvarInt("missing", 7), GetConvarInt("big", 3),
                GetConvarFloat("rate", 0), GetConvarFloat("name", 0.5), GetConvarFloat("missing", 0.5), GetConvarFloat("big", 0.25),
                GetConvarBool("on", false), GetConvarBool("off", true), GetConvarBool("word", true), GetConvarBool("missing", true),
                GetConvarBool("Mixed", false), GetConvarBool("cap", false),
            }
            "#,
        )
        .unwrap();
        let want = json!([
            "Corner", "d", "12", "d", 12, 1, 7, 7, 3, 1.75, 0.5, 0.5, 0.25, true, false, true,
            true, false, false
        ]);
        assert_eq!(vm.eval("return got").unwrap(), want, "server: {server}");
    }
    // A host that gave none: every call is the default, as before.
    let (vm, _) = vm(true, &Info::default());
    vm.load_fivem("c.lua", r#"got = { GetConvar("a", "d"), GetConvarInt("a", 4), GetConvarFloat("a", 1.5), GetConvarBool("a", true) }"#).unwrap();
    assert_eq!(vm.eval("return got").unwrap(), json!(["d", 4, 1.5, true]));
}

/// The info file an older host wrote has no settings: it still reads.
#[test]
fn an_info_file_without_convars_still_reads() {
    let old = r#"{"meta":{"version":["1"]},"exports":["A"]}"#;
    let info: Info = serde_json::from_str(old).unwrap();
    assert!(info.convars.is_empty() && info.exports == ["A"]);
    let new: Info = serde_json::from_str(
        &serde_json::to_string(&Info {
            convars: [("k".into(), "v".into())].into(),
            ..Default::default()
        })
        .unwrap(),
    )
    .unwrap();
    assert_eq!(new.convars["k"], "v");
}

#[test]
fn resource_enumeration_and_cross_resource_metadata_work() {
    let calls = crate::Calls::default();
    let core_info = Info {
        meta: [
            ("version".into(), vec!["2.4".into()]),
            ("tag".into(), vec!["auth".into(), "sql".into()]),
        ]
        .into(),
        ..Default::default()
    };
    let (core_vm, _) = vm_named("core", true, &core_info, Some(&calls));
    let core_vm = Rc::new(core_vm);
    calls.publish(&core_vm);

    let app_info = Info {
        meta: [("version".into(), vec!["1.0".into()])].into(),
        ..Default::default()
    };
    let (app_vm, _) = vm_named("app", true, &app_info, Some(&calls));
    // Own metadata is already readable before `publish`.
    assert_eq!(
        app_vm
            .eval("return GetResourceMetadata('app', 'version')")
            .unwrap(),
        json!("1.0")
    );
    let app_vm = Rc::new(app_vm);
    calls.publish(&app_vm);

    assert_eq!(
        app_vm
            .eval(
                r#"
                local names = {}
                for i = 0, GetNumResources() - 1 do
                    table.insert(names, GetResourceByFindIndex(i))
                end
                return {
                    count = GetNumResources(),
                    names = names,
                    neg = GetResourceByFindIndex(-1) == nil,
                    oob = GetResourceByFindIndex(2) == nil,
                    frac = GetResourceByFindIndex(0.5) == nil,
                    ver = GetResourceMetadata('core', 'version'),
                    tags_n = GetNumResourceMetadata('core', 'tag'),
                    tag0 = GetResourceMetadata('core', 'tag', 0),
                    tag1 = GetResourceMetadata('core', 'tag', 1),
                    tag_oob = GetResourceMetadata('core', 'tag', 2) == nil,
                    tag_neg = GetResourceMetadata('core', 'tag', -1) == nil,
                    missing_n = GetNumResourceMetadata('ghost', 'version'),
                    missing_v = GetResourceMetadata('ghost', 'version') == nil,
                    nil_res = GetResourceMetadata(nil, 'version') == nil,
                    nil_key = GetResourceMetadata('core', nil) == nil,
                    false_idx = GetResourceMetadata('core', 'version', false) == nil,
                    nil_count = GetNumResourceMetadata(nil, 'version'),
                }
                "#
            )
            .unwrap(),
        json!({
            "count": 2,
            "names": ["app", "core"],
            "neg": true,
            "oob": true,
            "frac": true,
            "ver": "2.4",
            "tags_n": 2,
            "tag0": "auth",
            "tag1": "sql",
            "tag_oob": true,
            "tag_neg": true,
            "missing_n": 0,
            "missing_v": true,
            "nil_res": true,
            "nil_key": true,
            "false_idx": true,
            "nil_count": 0,
        })
    );

    calls.withdraw("core");
    assert_eq!(app_vm.eval("return GetNumResources()").unwrap(), json!(1));
    assert_eq!(
        app_vm
            .eval("return { GetNumResourceMetadata('core', 'tag'), GetResourceMetadata('core', 'version') == nil }")
            .unwrap(),
        json!([0, true])
    );
}

#[test]
fn a_fluxer_account_is_an_identifier_of_a_player_signed_in_with_it() {
    let (vm, _) = vm(true, &Info::default());
    vm.load_fivem(
        "i.lua",
        r#"
        got = {
            GetPlayerIdentifiers(3), GetPlayerIdentifiers(4), #GetPlayerIdentifiers(9),
            GetNumPlayerIdentifiers(3), GetNumPlayerIdentifiers(4), GetNumPlayerIdentifiers(9),
            GetPlayerIdentifier(4, 0), GetPlayerIdentifier(4, 1), GetPlayerIdentifier(4, 2) or false,
            GetPlayerIdentifier(3, 1) or false,
        }
        "#,
    )
    .unwrap();
    assert_eq!(
        vm.eval("return got").unwrap(),
        json!([
            ["license:ab"],
            ["license:cd", "fluxer:1234567890123456789"],
            0,
            1,
            2,
            0,
            "license:cd",
            "fluxer:1234567890123456789",
            false,
            false
        ])
    );
}

#[test]
fn an_identifier_is_found_by_type_past_the_first_entry() {
    let (vm, _) = vm(true, &Info::default());
    vm.load_fivem(
        "t.lua",
        r#"
        got = {
            GetPlayerIdentifierByType(4, "license"), GetPlayerIdentifierByType(4, "fluxer"),
            GetPlayerIdentifierByType(3, "license"), GetPlayerIdentifierByType(3, "fluxer") or false,
            GetPlayerIdentifierByType(4, "discord") or false, GetPlayerIdentifierByType(4, "flux") or false,
            GetPlayerIdentifierByType(9, "license") or false, GetPlayerIdentifierByType(9, "fluxer") or false,
        }
        "#,
    )
    .unwrap();
    assert_eq!(
        vm.eval("return got").unwrap(),
        json!([
            "license:cd",
            "fluxer:1234567890123456789",
            "license:ab",
            false,
            false,
            false,
            false,
            false
        ])
    );
}

/// The ban form is `fluxer:` and digits: nothing else is offered as that.
#[test]
fn only_a_plain_account_id_is_offered_as_an_identifier() {
    let (vm, _) = vm(true, &Info::default());
    vm.load_fivem(
        "o.lua",
        "got = { GetPlayerIdentifiers(5), GetPlayerIdentifiers(6) }",
    )
    .unwrap();
    assert_eq!(
        vm.eval("return got").unwrap(),
        json!([["license:ef"], ["license:gh"]])
    );
}

#[test]
fn what_is_missing_is_named() {
    let (vm, _) = vm(false, &Info::default());
    let src = r#"
        local function mine() end
        function mine.each(first, second) first(); second() end
        Other = function() end
        mine(); Other(); Wait(0)
        if (DoesNotExist(1)) then SetPedArmour(1, 2) end
        -- Commented(1)
        x.Field(1); y:Method(2)
    "#;
    assert_eq!(vm.fivem_missing([src].into_iter()), ["DoesNotExist", "SetPedArmour"]);
}

/// The check runs after the scripts, with no time limit: a resource's own
/// `__index` on its globals must not run in it. If it does, the thread spins
/// for the rest of the test run: it is left on purpose, as the timeout is the
/// only way to see a hang.
#[test]
fn what_is_missing_runs_none_of_the_scripts() {
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (vm, _) = vm(false, &Info::default());
        let src = r#"
            local G = getmetatable(_G).__index
            setmetatable(_G, { __index = function(_, k) if k == "Zz" then while true do end end return G[k] end })
            if false then Zz() end
        "#;
        vm.load_fivem("a.lua", src).unwrap();
        let _ = done.send(vm.fivem_missing([src].into_iter()));
    });
    let missing = finished.recv_timeout(Duration::from_secs(10)).expect("the check ran the resource's own __index");
    assert_eq!(missing, ["Zz"]);
}

#[test]
fn a_caught_time_limit_gives_no_more_time() {
    let vm = Vm::new("r", Limits { memory: 8 << 20, per_call: Duration::from_millis(30) }, |_| {}).unwrap();
    let start = Instant::now();
    assert!(vm.load("t", "while true do pcall(function() while true do end end) end").is_err());
    assert!(start.elapsed() < Duration::from_secs(2));
}

/// A FiveM resource of the server, running: its scripts loaded, then published.
fn running(calls: &crate::Calls, name: &str, exports: &[&str], script: &str) -> Rc<Vm> {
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

#[test]
fn exports_reach_the_other_resources_of_the_side() {
    let calls = crate::Calls::default();
    let garage = running(
        &calls,
        "garage",
        &["Lock"],
        r#"
        function Lock(plate) return "locked " .. plate end
        exports("count", function(n) return n + 1, "cars" end)
        exports("fails", function() error("no room") end)
        exports("two words", function() return 1 end)
        "#,
    );
    let radar = running(
        &calls,
        "radar",
        &[],
        "exports('mine', function() return 'own' end) early = exports.radar:mine()",
    );
    // Its own, before anything else is published.
    assert_eq!(radar.eval("return early").unwrap(), json!("own"));
    // An export of another resource: set with `exports(name, fn)`, or declared in its manifest.
    assert_eq!(
        radar.eval("return { exports.garage:count(4) }").unwrap(),
        json!([5, "cars"])
    );
    assert_eq!(
        radar.eval("return exports.garage:Lock('ab')").unwrap(),
        json!("locked ab")
    );
    assert_eq!(
        radar
            .eval("return exports['garage'].count(exports.garage, 1)")
            .unwrap(),
        json!(2)
    );
    // As in FiveM, what can't be answered is an error in the caller.
    let e = radar.eval("return exports.ghost:count(1)").unwrap_err();
    assert!(e.contains("ghost is not running"), "{e}");
    let e = radar.eval("return exports.garage:nothing()").unwrap_err();
    assert!(e.contains("garage provides no nothing"), "{e}");
    let e = radar.eval("return exports.garage:fails()").unwrap_err();
    assert!(e.contains("no room"), "{e}");
    assert_eq!(
        radar
            .eval("return pcall(function() return exports.garage:fails() end)")
            .unwrap(),
        json!(false)
    );
    // A name the others can't be given stays the resource's own, and it is said.
    assert_eq!(
        garage.eval("return exports.garage['two words']()").unwrap(),
        json!(1)
    );
    let said = garage.take_errors();
    assert!(
        said.iter()
            .any(|e| e.contains("two words") && e.contains("this resource only")),
        "{said:?}"
    );
    assert!(radar.eval("return exports.garage['two words']()").is_err());
    // A stopped resource is not called.
    calls.withdraw("garage");
    assert!(
        radar
            .eval("return exports.garage:count(1)")
            .unwrap_err()
            .contains("garage is not running")
    );
    // The plain names are not in a FiveM resource's globals: it has `exports`.
    assert_eq!(
        radar.eval("return provide == nil and call == nil").unwrap(),
        json!(true)
    );
}

#[test]
fn an_export_that_is_declared_but_not_defined_is_an_error_for_its_caller() {
    let calls = crate::Calls::default();
    let _garage = running(&calls, "garage", &["Lock"], "-- Lock is never defined");
    let radar = running(&calls, "radar", &[], "");
    let e = radar.eval("return exports.garage:Lock()").unwrap_err();
    assert!(e.contains("Lock is not defined"), "{e}");
}

#[test]
fn invoking_resource_and_resource_state_track_cross_resource_exports() {
    let calls = crate::Calls::default();
    let _core = running(
        &calls,
        "core",
        &[],
        "exports('who', function() return GetInvokingResource() end)",
    );
    let _mid = running(
        &calls,
        "mid",
        &[],
        r#"
        exports('inner_self', function()
            return GetInvokingResource(), exports.core:who()
        end)
        exports('reentered', function()
            return GetInvokingResource()
        end)
        exports('with_self_and_reentry', function()
            local a = GetInvokingResource()
            local s1, c1 = exports.mid:inner_self()
            local b = GetInvokingResource()
            local ok = pcall(function() exports.mid:boom() end)
            local c = GetInvokingResource()
            local r = exports.app:call_mid_reentered()
            local d = GetInvokingResource()
            return a, s1, c1, b, ok, c, r, d
        end)
        exports('boom', function()
            assert(GetInvokingResource() == 'mid')
            error('self boom')
        end)
        exports('thread_now', function()
            local outer_before = GetInvokingResource()
            local inside_thread, self_in_thread, deeper_in_thread
            Citizen.CreateThreadNow(function()
                inside_thread = GetInvokingResource()
                self_in_thread = exports.mid:reentered()
                deeper_in_thread = exports.core:who()
            end)
            local outer_after = GetInvokingResource()
            return outer_before, inside_thread == nil, self_in_thread, deeper_in_thread, outer_after
        end)
        exports('bounce', function() return GetInvokingResource(), exports.core:who(), GetInvokingResource() end)
        "#,
    );
    let app = running(
        &calls,
        "app",
        &[],
        r#"
        exports('local_who', function() return GetInvokingResource() end)
        exports('call_mid_reentered', function() return exports.mid:reentered() end)
        exports('none', function() end)
        exports('tuple_with_nils', function()
            return 1, nil, 'three', nil, 5, nil
        end)
        exports('waits', function()
            local before = GetInvokingResource()
            Wait(5)
            local after = GetInvokingResource()
            return nil, before, after, nil
        end)
        "#,
    );

    assert_eq!(
        app.eval("return GetInvokingResource() == nil").unwrap(),
        json!(true)
    );
    assert_eq!(
        app.eval("return { GetResourceState('app'), GetResourceState('core'), GetResourceState('missing_res') }")
            .unwrap(),
        json!(["started", "started", "missing"])
    );
    assert_eq!(
        app.eval("return exports.app:local_who()").unwrap(),
        json!("app")
    );
    // Exact return arity and nil preservation on self-exports (0 values and >4 values with nils).
    assert_eq!(
        app.eval("return select('#', exports.app:none())").unwrap(),
        json!(0)
    );
    assert_eq!(
        app.eval(
            r#"
            local n = select('#', exports.app:tuple_with_nils())
            local a, b, c, d, e, f = exports.app:tuple_with_nils()
            return { n, a == 1, b == nil, c == 'three', d == nil, e == 5, f == nil }
            "#
        )
        .unwrap(),
        json!([6, true, true, true, true, true, true])
    );
    // Self-export called inside a cross-resource export honors the innermost frame,
    // cleans up on error, and yields to deeper cross-resource re-entry.
    assert_eq!(
        app.eval("return { exports.mid:with_self_and_reentry() }")
            .unwrap(),
        json!(["app", "mid", "mid", "app", false, "app", "app", "app"])
    );
    assert_eq!(
        app.eval("return { exports.mid:bounce() }").unwrap(),
        json!(["app", "mid", "app"])
    );
    // An unrelated coroutine started immediately via CreateThreadNow inside a
    // cross-resource export must not inherit the outer cross-resource caller.
    assert_eq!(
        app.eval("return { exports.mid:thread_now() }").unwrap(),
        json!(["app", true, "mid", "mid", "app"])
    );
    // Self-export that waits keeps its caller context only on its own coroutine.
    app.eval(
        r#"
        wait_obs = {}
        Citizen.CreateThread(function()
            wait_obs.entry = GetInvokingResource() == nil
            local n = select('#', exports.app:waits())
            local a, b, c, d = exports.app:waits()
            wait_obs.n = n
            wait_obs.ok = (a == nil and b == 'app' and c == 'app' and d == nil)
            wait_obs.exit = GetInvokingResource() == nil
        end)
        Citizen.CreateThread(function()
            wait_obs.other_before = GetInvokingResource() == nil
            Wait(2)
            wait_obs.other_during = GetInvokingResource() == nil
        end)
        "#,
    )
    .unwrap();
    assert!(app.tick().is_empty());
    assert_eq!(
        app.eval("return GetInvokingResource() == nil").unwrap(),
        json!(true)
    );
    std::thread::sleep(Duration::from_millis(20));
    assert!(app.tick().is_empty());
    std::thread::sleep(Duration::from_millis(20));
    assert!(app.tick().is_empty());
    assert_eq!(
        app.eval("return { wait_obs.entry, wait_obs.n, wait_obs.ok, wait_obs.exit, wait_obs.other_before, wait_obs.other_during }")
            .unwrap(),
        json!([true, 4, true, true, true, true])
    );
    assert_eq!(
        app.eval("return GetInvokingResource() == nil").unwrap(),
        json!(true)
    );

    calls.withdraw("core");
    assert_eq!(
        app.eval("return GetResourceState('core')").unwrap(),
        json!("missing")
    );
}

/// The chat suggestions a resource passed on, in order, of `said`.
fn suggested(said: &Said, event: &str) -> Vec<Json> {
    let name = format!("others {event}");
    said.borrow().iter().filter(|(n, _)| *n == name).map(|(_, a)| a[0].clone()).collect()
}

#[test]
fn chat_suggestions_are_passed_on_and_taken_back_when_the_resource_stops() {
    let (vm, said) = vm(false, &Info::default());
    vm.load_fivem(
        "c.lua",
        r#"
        TriggerEvent("chat:addSuggestion", "/heal", "revive", { { name = "id" } })
        TriggerEvent("chat:addSuggestion", "heal", "again")
        TriggerEvent("chat:addSuggestion", "/gone", "x")
        TriggerEvent("chat:removeSuggestion", "/gone")
        TriggerEvent("chat:removeSuggestion", "/never-added")
        -- Unusable names still reach ordinary listeners, not chat.
        TriggerEvent("chat:addSuggestion", "")
        TriggerEvent("chat:addSuggestion", 5)
        TriggerEvent("chat:addSuggestion", string.rep("x", 49))
        "#,
    )
    .unwrap();
    // Ordinary events preserve the args, and the same canonical name
    // counts once for stopping even if the script used two spellings.
    assert_eq!(suggested(&said, "chat:addSuggestion"), [json!("/heal"), json!("heal"), json!("/gone")]);
    assert_eq!(suggested(&said, "chat:removeSuggestion"), [json!("/gone"), json!("/never-added")]);
    let invalid = said.borrow().iter()
        .filter(|(n, _)| n == "except chat chat:addSuggestion").count();
    assert_eq!(invalid, 3);
    said.borrow_mut().clear();
    assert!(vm.fire("resource_stopping", &[]).is_empty());
    let mut back = suggested(&said, "chat:removeSuggestion");
    back.sort_by_key(|n| n.as_str().unwrap().to_owned());
    assert_eq!(back, [json!("heal")], "what was removed before is not removed again");
}

#[test]
fn a_resource_passes_on_no_more_than_256_chat_suggestions_at_a_time() {
    let (vm, said) = vm(false, &Info::default());
    vm.load_fivem(
        "c.lua",
        r#"
        for i = 1, 300 do TriggerEvent("chat:addSuggestion", "c" .. i, "x") end
        -- Every frame for hours: the same ones again add nothing.
        for _ = 1, 5 do for i = 1, 300 do TriggerEvent("chat:addSuggestion", "c" .. i, "x") end end
        "#,
    )
    .unwrap();
    let passed = suggested(&said, "chat:addSuggestion");
    // 256 new ones, then each of the 256 again 5 times (few enough for a slow runner's 500 ms); none of the 44 over.
    assert_eq!(passed.len(), 256 + 5 * 256);
    assert!(!passed.contains(&json!("c257")));
    assert!(said.borrow().iter().any(|(n, args)| n == "except chat chat:addSuggestion"
        && args.first() == Some(&json!("c257"))));
    // Taking one back frees a place.
    vm.load_fivem("d.lua", r#"TriggerEvent("chat:removeSuggestion", "c1"); TriggerEvent("chat:addSuggestion", "c300", "x")"#).unwrap();
    assert_eq!(suggested(&said, "chat:addSuggestion").last(), Some(&json!("c300")));
    said.borrow_mut().clear();
    assert!(vm.fire("resource_stopping", &[]).is_empty());
    assert_eq!(suggested(&said, "chat:removeSuggestion").len(), 256, "all it had, and no more");
}

#[test]
fn a_server_resource_keeps_no_chat_suggestions_for_the_games() {
    // On the server the event only reaches the other server scripts, as any
    // other event does; there is nothing on a player's game to take back.
    let (vm, said) = vm(true, &Info::default());
    vm.load_fivem("s.lua", r#"TriggerEvent("chat:addSuggestion", "/heal", "revive")"#).unwrap();
    assert_eq!(suggested(&said, "chat:addSuggestion"), [json!("/heal")]);
    said.borrow_mut().clear();
    assert!(vm.fire("resource_stopping", &[]).is_empty());
    assert!(suggested(&said, "chat:removeSuggestion").is_empty());
}

#[test]
fn cfx_hashes_are_case_insensitive_and_only_translate_complete_literals() {
    let src = r#"local h = @AdDeR@
local empty = @@
local quoted = "'@adder@'" .. '"@adder@"'
local long = [=[@adder@ "nested 'quote'"]=]
--[==[@adder@]==]
-- @adder@
local interpolation = @{value}@
local partial = @adder"#.replace('@', "\u{60}");
    let expected = src.replacen("@AdDeR@".replace('@', "\u{60}").as_str(), "(-1216765807)", 1)
        .replacen("@@".replace('@', "\u{60}").as_str(), "(0)", 1);
    assert_eq!(translate(&src).0, expected);
    for server in [false, true] {
        let (vm, _) = vm(server, &Info::default());
        let script = "assert(@ADDER@ == -1216765807); assert(@@ == 0)".replace('@', "\u{60}");
        vm.load_fivem("hash.lua", &script).unwrap();
    }
}
#[test]
fn quoted_hash_like_text_survives_lua_newline_escapes() {
    let bt = '\u{60}';
    let source = format!(
        "local a = \"a\\z \r\n \t {bt}adder{bt}\"\r\nlocal b = 'b\\\r\n{bt}adder{bt}'\r\nlocal c = {bt}ADDER{bt}"
    );
    let expected = format!(
        "local a = \"a\\z \r\n \t {bt}adder{bt}\"\r\nlocal b = 'b\\\r\n{bt}adder{bt}'\r\nlocal c = (-1216765807)"
    );
    assert_eq!(translate(&source).0, expected);
    for server in [false, true] {
        let (vm, _) = vm(server, &Info::default());
        let assertions = format!("\nassert(a == 'a{bt}adder{bt}' and b == 'b\\n{bt}adder{bt}' and c == -1216765807)");
        vm.load_fivem("hash.lua", &(source.clone() + &assertions)).unwrap();
    }
}
#[test]
fn line_comments_end_at_lf_crlf_or_cr() {
    let bt = '\u{60}';
    for end in ["\n", "\r\n", "\r"] {
        let source = format!("-- {bt}in_comment{bt}{end}local h = {bt}adder{bt}");
        assert_eq!(translate(&source).0, format!("-- {bt}in_comment{bt}{end}local h = (-1216765807)"));
    }
}

#[test]
fn distances_are_measured_and_the_height_is_optional() {
    for server in [false, true] {
        let (vm, _) = vm(server, &Info::default());
        vm.load_fivem(
            "d.lua",
            r#"
            got = {
                GetDistanceBetweenCoords(0, 0, 0, 3, 4, 12, true),
                GetDistanceBetweenCoords(0, 0, 0, 3, 4, 12, false),
                GetDistanceBetweenCoords(0, 0, 0, 3, 4, 12),
                GetDistanceBetweenCoords(-1.5, 2, 3, -1.5, 2, 3, true),
                Vdist(1, 2, 3, 3, 5, 9),
                Vdist2(1, 2, 3, 3, 5, 9),
                Vdist2(0.5, 0.5, 0.5, 1, 1, 1),
            }
            "#,
        )
        .unwrap();
        assert_eq!(
            vm.eval("return got").unwrap(),
            json!([13, 5, 5, 0, 7, 49, 0.75])
        );
    }
}

#[test]
fn distances_and_ranges_refuse_what_is_not_a_number() {
    let (vm, _) = vm(true, &Info::default());
    for call in [
        "GetDistanceBetweenCoords(0, 0, 0, 1, 1, '1', true)",
        "GetDistanceBetweenCoords(vector3(0, 0, 0), vector3(1, 1, 1), true)",
        "Vdist(0, 0, 0, 1, 1)",
        "Vdist2(nil, 0, 0, 1, 1, 1)",
        "GetRandomIntInRange(1)",
        "GetRandomIntInRange('1', 5)",
        "GetRandomFloatInRange(0, {})",
    ] {
        let e = vm.load_fivem("bad.lua", call).unwrap_err();
        assert!(e.contains("must be a number"), "{call}: {e}");
    }
    let e = vm
        .load_fivem("bad.lua", "Vdist(0, 0, 0, 1, 1)")
        .unwrap_err();
    assert!(e.contains("Vdist: argument 6"), "{e}");
}

#[test]
fn random_numbers_stay_in_their_range() {
    for server in [false, true] {
        let (vm, _) = vm(server, &Info::default());
        vm.load_fivem(
            "r.lua",
            r#"
            local seen, ok = {}, true
            for _ = 1, 1000 do
                local n = GetRandomIntInRange(3, 6)
                seen[n] = true
                ok = ok and n % 1 == 0 and n >= 3 and n < 6
                local f = GetRandomFloatInRange(-2.5, 2.5)
                ok = ok and f >= -2.5 and f < 2.5
                local m = GetRandomIntInRange(-4, -2)
                ok = ok and m >= -4 and m < -2
            end
            got = { ok, seen[3] == true, seen[4] == true, seen[5] == true, seen[6] == nil,
                GetRandomIntInRange(7, 7), GetRandomFloatInRange(1.5, 1.5),
                GetRandomIntInRange(9, 2), GetRandomFloatInRange(9, 2) }
            "#,
        )
        .unwrap();
        assert_eq!(
            vm.eval("return got").unwrap(),
            json!([true, true, true, true, true, 7, 1.5, 9, 9])
        );
    }
}

#[test]
fn a_player_id_that_is_nobody_finds_nobody() {
    // FiveM scripts pass -1, 0 or nil for "nobody". The host's `player` takes
    // only whole numbers from 0, so those must not reach it and raise.
    let (server, _) = vm(true, &Info::default());
    server.load_fivem("s.lua", "").unwrap();
    let found = server.eval(
        r#"local at = GetEntityCoords(0)
        return {GetPlayerName(-1) == nil, GetPlayerPed(-1), GetPlayerPed(1.5), DoesEntityExist(0),
            at.x == 0 and at.y == 0 and at.z == 0, GetPlayerName("x") == nil, GetPlayerName(3)}"#,
    );
    assert_eq!(found.unwrap(), json!([true, 0, 0, false, true, true, "p"]));
    let (client, _) = vm(false, &Info::default());
    client.load_fivem("c.lua", "").unwrap();
    let found = client.eval(
        r#"return {GetPlayerFromServerId(-1), GetPlayerFromServerId("x"), NetworkIsPlayerActive(-1),
            GetPlayerName(-1), GetPlayerFromServerId(7)}"#,
    );
    assert_eq!(found.unwrap(), json!([-1, -1, false, "**Invalid**", 7]));
}

/// sixm's own functions as a game gives them, each call written down.
const GAME_MOCKS: &str = r#"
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

fn game_vm() -> (Vm, Said) {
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
fn logged(said: &Said) -> Vec<(String, Vec<Json>)> {
    said.borrow().iter().filter(|(name, _)| !name.contains(' ') && name != "notice").cloned().collect()
}

/// FiveM's other ways to ask whether a ped sits in a car read the game's
/// own vehicle of that ped.
#[test]
fn sitting_in_a_car_is_asked_as_fivem_scripts_do() {
    let (vm, _) = game_vm();
    vm.load_fivem(
        "c.lua",
        r#"
        local me = PlayerPedId()
        local function ask() return { IsPedOnFoot(me), IsPedSittingInAnyVehicle(me), IsPedSittingInVehicle(me, 22), IsPedInVehicle(me, 22, false), IsPedSittingInVehicle(me, 33), IsPedOnFoot(99) } end
        on_foot = ask()
        in_car = 22
        seated = ask()
        "#,
    )
    .unwrap();
    assert_eq!(vm.eval("return on_foot").unwrap(), json!([true, false, false, false, false, false]));
    assert_eq!(vm.eval("return seated").unwrap(), json!([false, true, true, true, false, false]));
}

/// FiveM's engine, repair and body health go through sixm's car functions,
/// for the car the player drives (or is in, to read) only.
#[test]
fn car_calls_go_through_sixms_car_functions() {
    let (vm, said) = game_vm();
    vm.load_fivem(
        "c.lua",
        r#"
        in_car, driver, car_body = 22, true, 0.75
        SetVehicleEngineOn(22, false, true, true)
        SetVehicleEngineOn(22, true, false)
        SetVehicleFixed(22)
        SetVehicleEngineOn(33, false, true, true)
        SetVehicleFixed(33)
        got = { GetVehicleBodyHealth(22), GetVehicleBodyHealth(33) }
        driver = false
        SetVehicleEngineOn(22, false, true, true)
        SetVehicleFixed(22)
        table.insert(got, GetVehicleBodyHealth(22))
        in_car = nil
        table.insert(got, GetVehicleBodyHealth(22))
        "#,
    )
    .unwrap();
    assert_eq!(vm.eval("return got").unwrap(), json!([750, 1000, 750, 1000]));
    assert_eq!(
        logged(&said),
        vec![
            ("car.engine".into(), vec![json!(false)]),
            ("car.engine".into(), vec![json!(true)]),
            ("car.repair".into(), vec![]),
        ]
    );
}

/// Freezing, invincibility and heading of the player's own character go
/// through `ped.set` and `ped.face`; another entity or player is left as it
/// is. `PlayerId()` is the prelude's own, from the host's `me`.
#[test]
fn ped_holds_go_through_sixms_ped_functions() {
    let (vm, said) = game_vm();
    vm.load_fivem(
        "c.lua",
        r#"
        local me = PlayerPedId()
        FreezeEntityPosition(me, true)
        FreezeEntityPosition(99, true)
        SetEntityInvincible(me, false)
        SetPlayerInvincible(PlayerId(), 1)
        SetPlayerInvincible(5, true)
        SetPlayerInvincible(-1, false)
        SetEntityHeading(me, 450.5)
        SetEntityHeading(99, 10)
        "#,
    )
    .unwrap();
    assert_eq!(
        logged(&said),
        vec![
            ("ped.set".into(), vec![json!({"frozen": true})]),
            ("ped.set".into(), vec![json!({"invincible": false})]),
            ("ped.set".into(), vec![json!({"invincible": true})]),
            ("ped.set".into(), vec![json!({"invincible": false})]),
            ("ped.face".into(), vec![json!(90.5)]),
        ]
    );
}

/// FiveM's door numbers reach `car.door` as sixm's names, for the car the
/// player is in or a shared car by its network ID; another car is left.
#[test]
fn doors_go_through_sixms_car_door() {
    let (vm, said) = game_vm();
    vm.load_fivem(
        "c.lua",
        r#"
        in_car, open_doors = 33, { "front_right", "hood" }
        SetVehicleDoorOpen(33, 1, false, false)
        SetVehicleDoorShut(33, 2, false)
        SetVehicleDoorOpen(22, 5, false, false)
        SetVehicleDoorOpen(44, 0)
        SetVehicleDoorOpen(33, 9)
        got = { GetVehicleDoorAngleRatio(33, 1), GetVehicleDoorAngleRatio(33, 0), GetVehicleDoorAngleRatio(22, 5), GetVehicleDoorAngleRatio(44, 4) }
        "#,
    )
    .unwrap();
    assert_eq!(vm.eval("return got").unwrap(), json!([1, 0, 1, 0]));
    assert_eq!(
        logged(&said),
        vec![
            ("car.door".into(), vec![Json::Null, json!("front_right"), json!(true)]),
            ("car.door".into(), vec![Json::Null, json!("rear_left"), json!(false)]),
            ("car.door".into(), vec![json!(900), json!("boot"), json!(true)]),
        ]
    );
}

/// FiveM's light calls, one part at a time, reach `car.lights` with every
/// part set so far, for the car the player drives; reads come from it.
#[test]
fn lights_go_through_sixms_car_lights() {
    let (vm, said) = game_vm();
    vm.load_fivem(
        "c.lua",
        r#"
        in_car, driver = 22, true
        SetVehicleIndicatorLights(22, 1, true)
        SetVehicleIndicatorLights(22, 0, true)
        SetVehicleSiren(22, true)
        SetVehicleLights(22, 2)
        SetVehicleIndicatorLights(22, 1, false)
        SetVehicleFullbeam(33, true)
        lights_now = { headlights = true, high_beams = false, siren = 2 }
        got = { IsVehicleSirenOn(22), { GetVehicleLightsState(22) }, IsVehicleSirenOn(33) }
        "#,
    )
    .unwrap();
    assert_eq!(vm.eval("return got").unwrap(), json!([true, [true, true, false], false]));
    assert_eq!(
        logged(&said),
        vec![
            ("car.lights".into(), vec![json!({"indicators": "left"})]),
            ("car.lights".into(), vec![json!({"indicators": "hazard"})]),
            ("car.lights".into(), vec![json!({"indicators": "hazard", "siren": 1})]),
            ("car.lights".into(), vec![json!({"indicators": "hazard", "siren": 1, "headlights": true})]),
            ("car.lights".into(), vec![json!({"indicators": "right", "siren": 1, "headlights": true})]),
        ]
    );

    // A refused call keeps nothing: the next one sends what is held.
    said.borrow_mut().clear();
    vm.load("t", "lights_ok = false SetVehicleSiren(22, false) SetVehicleIndicatorLights(22, 1, true) lights_ok = true SetVehicleFullbeam(22, true)").unwrap();
    assert_eq!(
        logged(&said),
        vec![
            ("car.lights".into(), vec![json!({"indicators": "right", "siren": 0, "headlights": true})]),
            ("car.lights".into(), vec![json!({"indicators": "hazard", "siren": 1, "headlights": true})]),
            ("car.lights".into(), vec![json!({"indicators": "right", "siren": 1, "headlights": true, "high_beams": true})]),
        ]
    );
    // The script lets its lights go with sixm's own call, still driving:
    // the next FiveM call brings nothing back.
    said.borrow_mut().clear();
    vm.load("t", "car.lights({}) SetVehicleIndicatorLights(22, 1, true)").unwrap();
    assert_eq!(logged(&said), vec![("car.lights".into(), vec![json!({})]), ("car.lights".into(), vec![json!({"indicators": "left"})])]);
    // The host's hold ends (the seat left, or a new driver): the same.
    said.borrow_mut().clear();
    vm.load("t", "held_lights = nil SetVehicleSiren(22, true)").unwrap();
    assert_eq!(logged(&said), vec![("car.lights".into(), vec![json!({"siren": 1})])]);
    // The reads are the driver's.
    vm.load("t", "driver = false").unwrap();
    assert_eq!(vm.eval("return { IsVehicleSirenOn(22), GetVehicleLightsState(22) }").unwrap(), json!([false, false, false, false]));
}

/// The player's own death raises baseevents' client events, as FiveM's
/// deathevents does: killed by a player, or died with no one to blame.
#[test]
fn own_deaths_raise_baseevents_on_the_client() {
    let (vm, _) = game_vm();
    vm.load_fivem(
        "c.lua",
        r#"
        seen = {}
        AddEventHandler("baseevents:onPlayerKilled", function(killer, data) table.insert(seen, { "killed", killer, data.weaponhash }) end)
        AddEventHandler("baseevents:onPlayerDied", function(kind, at) table.insert(seen, { "died", kind, at }) end)
        "#,
    )
    .unwrap();
    assert!(vm.fire("own_died", &[json!({"killer": 4, "weapon": 0x1b06d571, "x": 1, "y": 2, "z": 3})]).is_empty());
    assert!(vm.fire("own_died", &[json!({"weapon": 0, "x": 5.5, "y": 6, "z": 7})]).is_empty());
    assert!(vm.fire("own_died", &[json!({"weapon": 0})]).is_empty());
    assert_eq!(
        vm.eval("return seen").unwrap(),
        json!([["killed", 4, 0x1b06d571], ["died", -1, [5.5, 6, 7]], ["died", -1, [0, 0, 0]]])
    );
}

/// What FiveM scripts change in the game goes through sixm's own functions,
/// and only for the player's own character.
#[test]
fn game_calls_go_through_sixms_own_functions() {
    let (vm, said) = game_vm();
    vm.load_fivem(
        "c.lua",
        r#"
        local me = PlayerPedId()
        SetEntityCoords(me, 1.5, 2, 3, false, false, false, true)
        SetEntityCoords(99, 4, 5, 6)
        SetPedIntoVehicle(me, 22, -1)
        TaskWarpPedIntoVehicle(me, 22, -2)
        TaskEnterVehicle(me, 22, 10000, 1, 1.0, 1, 0)
        SetPedIntoVehicle(me, 33, 0)
        SetPedIntoVehicle(99, 22, 0)
        TaskLeaveVehicle(me, 22, 0)
        RequestIpl("int_ufo_1")
        RemoveIpl("int_ufo_1")
        got = { IsIplActive("shown"), IsIplActive("hidden"), GetSelectedPedWeapon(me), GetSelectedPedWeapon(99),
            GetAmmoInPedWeapon(me, 0x362c337e), GetAmmoInPedWeapon(me, 1), true,
            IsWaypointActive(), GetFirstBlipInfoId(8), DoesBlipExist(5), DoesBlipExist(6) }
        RemoveWeaponFromPed(me, -1)
        SetPedAmmo(me, GetSelectedPedWeapon(me), 40)
        AddAmmoToPed(me, 0x362c337e, 5)
        AddAmmoToPed(me, 1, 5)
        SetEntityHealth(me, 150)
        SetEntityHealth(99, 0)
        NetworkResurrectLocalPlayer(7, 8, 9, 0, true, false)
        SetNewWaypoint(100, 200)
        SetWaypointOff()
        "#,
    )
    .unwrap();
    assert_eq!(vm.eval("return got").unwrap(), json!([true, false, 908866430, 0, 12, 0, true, false, 0, true, false]));
    let exact = json!({"exact": true});
    assert_eq!(
        logged(&said),
        vec![
            ("teleport.to".into(), vec![json!(1.5), json!(2), json!(3), json!(false), exact.clone()]),
            ("seat.put".into(), vec![json!(900), json!(-1)]),
            ("seat.put".into(), vec![json!(900), Json::Null]),
            ("seat.put".into(), vec![json!(900), json!(1)]),
            ("seat.leave".into(), vec![]),
            ("map.load".into(), vec![json!("int_ufo_1")]),
            ("map.unload".into(), vec![json!("int_ufo_1")]),
            ("weapon.remove".into(), vec![json!("ffffffff")]),
            ("ammo.fill".into(), vec![json!(40)]),
            ("ammo.fill".into(), vec![json!(17)]),
            ("health.set".into(), vec![json!(150)]),
            ("health.revive".into(), vec![json!(7), json!(8), json!(9)]),
            ("teleport.to".into(), vec![json!(7), json!(8), json!(9), json!(false), exact]),
            ("map.waypoint".into(), vec![json!(100), json!(200), json!(0)]),
            ("map.waypoint".into(), vec![]),
        ]
    );

    // The waypoint is the blip FiveM's scripts look for.
    said.borrow_mut().clear();
    vm.load("t", "wp = true").unwrap();
    assert_eq!(
        vm.eval("local b = GetFirstBlipInfoId(8) return { b, DoesBlipExist(b), GetBlipInfoIdCoord(b), IsWaypointActive() }").unwrap(),
        json!([0x7ffffff8, true, {"x": 10, "y": 20, "z": 30}, true])
    );
    assert_eq!(vm.eval("return { GetBlipInfoIdCoord(6).x, (pcall(GetBlipInfoIdCoord, 5)) }").unwrap(), json!([0, false]));
    vm.load("t", "RemoveBlip(GetFirstBlipInfoId(8)) RemoveBlip(5)").unwrap();
    assert_eq!(logged(&said), vec![("map.waypoint".into(), vec![]), ("RemoveBlip".into(), vec![json!(5)])]);
    assert_eq!(
        vm.fivem_missing(["SetEntityCoords(a) GetSelectedPedWeapon(a) IsControlJustPressed(0, 38) CreateVehicle(a) IsModelValid(m) HasModelLoaded(m)"].into_iter()),
        ["CreateVehicle", "HasModelLoaded", "IsModelValid"]
    );
}

/// FiveM's screen effects and colour filter go through `screen.effect` and
/// `screen.filter`: a timed effect stops by itself unless started again,
/// and the strength set after a filter applies to it.
#[test]
fn screen_effects_and_filters_go_through_sixms_screen() {
    let (vm, said) = game_vm();
    vm.load_fivem(
        "c.lua",
        r#"
        StartScreenEffect("DrugsMichaelAliensFight", 5, false)
        AnimpostfxPlay("Rampage", 0, true)
        StartScreenEffect("", 0, false)
        SetTimecycleModifier("spectator5")
        SetTimecycleModifierStrength(0.5)
        running = { AnimpostfxIsRunning("Rampage"), AnimpostfxIsRunning("Other") }
        "#,
    )
    .unwrap();
    assert!(run_for(&vm, 40).is_empty());
    vm.load("t", "AnimpostfxStop('Rampage') ClearTimecycleModifier() StopAllScreenEffects()").unwrap();
    assert_eq!(vm.eval("return running").unwrap(), json!([true, false]));
    assert_eq!(
        logged(&said),
        vec![
            ("screen.effect".into(), vec![json!("DrugsMichaelAliensFight")]),
            ("screen.effect".into(), vec![json!("Rampage")]),
            ("screen.filter".into(), vec![json!("spectator5"), json!({"strength": 1})]),
            ("screen.filter".into(), vec![json!("spectator5"), json!({"strength": 0.5})]),
            ("screen.effect_stop".into(), vec![json!("DrugsMichaelAliensFight")]),
            ("screen.effect_stop".into(), vec![json!("Rampage")]),
            ("screen.filter".into(), vec![Json::Null]),
            ("screen.effect_stop".into(), vec![]),
        ]
    );

    // A timed effect stopped early and started again, looping: the first
    // timer is not the new one's. The same after stopping them all.
    said.borrow_mut().clear();
    vm.load("t", "AnimpostfxPlay('Rampage', 5, false) AnimpostfxStop('Rampage') AnimpostfxPlay('Rampage', 0, true)").unwrap();
    assert!(run_for(&vm, 40).is_empty());
    assert_eq!(vm.eval("return AnimpostfxIsRunning('Rampage')").unwrap(), json!(true));
    vm.load("t", "AnimpostfxPlay('Dont', 5, false) AnimpostfxStopAll() AnimpostfxPlay('Dont', 0, true)").unwrap();
    assert!(run_for(&vm, 40).is_empty());
    assert_eq!(vm.eval("return AnimpostfxIsRunning('Dont')").unwrap(), json!(true));
    assert!(!said_after_last_play(&said, "Rampage") && !said_after_last_play(&said, "Dont"), "no old timer stopped them");

    // Case doesn't count, as in the host's hash: a timed "Glow" restarted
    // as looping "glow" is the same effect, and its old timer leaves it be;
    // stopped as "GLOW", it is stopped.
    said.borrow_mut().clear();
    vm.load("t", "AnimpostfxPlay('Glow', 5, false) AnimpostfxPlay('glow', 0, true)").unwrap();
    assert!(run_for(&vm, 40).is_empty());
    assert!(!said_after_last_play(&said, "Glow") && !said_after_last_play(&said, "glow"), "no old timer stopped it");
    assert_eq!(vm.eval("return { AnimpostfxIsRunning('GLOW'), AnimpostfxIsRunning('Glow') }").unwrap(), json!([true, true]));
    vm.load("t", "AnimpostfxStop('GLOW')").unwrap();
    assert_eq!(vm.eval("return { AnimpostfxIsRunning('glow'), AnimpostfxIsRunning('Glow') }").unwrap(), json!([false, false]));

    // Refreshed a thousand times, a long effect takes no timers: the
    // resource's own still run. A timed effect ends with no timer at all.
    said.borrow_mut().clear();
    vm.load_fivem("t", "for _ = 1, 1000 do AnimpostfxPlay('Long', 600000, false) end fired = false Citizen.SetTimeout(5, function() fired = true end)").unwrap();
    assert!(run_for(&vm, 40).is_empty());
    assert_eq!(vm.eval("return { fired, AnimpostfxIsRunning('Long') }").unwrap(), json!([true, true]));
    vm.load_fivem("t", "local set = Citizen.SetTimeout Citizen.SetTimeout = function() error('no timers') end AnimpostfxPlay('Short', 5, false) Citizen.SetTimeout = set").unwrap();
    assert!(run_for(&vm, 40).is_empty());
    assert!(said_after_last_play(&said, "Short"), "ended on time");
    assert_eq!(vm.eval("return AnimpostfxIsRunning('Short')").unwrap(), json!(false));
    vm.load("t", "AnimpostfxStopAll()").unwrap();

    // One the host doesn't take isn't running, and a refused filter leaves
    // the strength on the one before it.
    said.borrow_mut().clear();
    vm.load("t", "effects_ok = false AnimpostfxPlay('Nope', 0, true) effects_ok = true").unwrap();
    assert_eq!(vm.eval("return AnimpostfxIsRunning('Nope')").unwrap(), json!(false));
    vm.load("t", "SetTimecycleModifier('kept') filter_ok = false SetTimecycleModifier('refused') filter_ok = true SetTimecycleModifierStrength(0.25)").unwrap();
    assert_eq!(
        logged(&said),
        vec![
            ("screen.effect".into(), vec![json!("Nope")]),
            ("screen.filter".into(), vec![json!("kept"), json!({"strength": 1})]),
            ("screen.filter".into(), vec![json!("refused"), json!({"strength": 1})]),
            ("screen.filter".into(), vec![json!("kept"), json!({"strength": 0.25})]),
        ]
    );
}

/// Whether an `effect_stop` of `name` came after the last `effect` of it.
fn said_after_last_play(said: &Said, name: &str) -> bool {
    let log = logged(said);
    let last_play = log.iter().rposition(|(f, a)| f == "screen.effect" && a.first() == Some(&json!(name)));
    let last_stop = log.iter().rposition(|(f, a)| f == "screen.effect_stop" && a.first() == Some(&json!(name)));
    matches!((last_play, last_stop), (Some(p), Some(s)) if s > p)
}

/// A blip set up the usual FiveM way gets through its name, display and
/// range calls; its place reads back, and a route to it is the waypoint.
#[test]
fn blips_set_up_as_fivem_scripts_do() {
    let (vm, said) = game_vm();
    vm.load_fivem(
        "c.lua",
        r#"
        local blip = AddBlipForCoord(100.0, 200.0, 30.0)
        SetBlipSprite(blip, 52)
        SetBlipDisplay(blip, 4)
        SetBlipScale(blip, 0.8)
        SetBlipColour(blip, 2)
        SetBlipAsShortRange(blip, true)
        BeginTextCommandSetBlipName("STRING")
        AddTextComponentString("Shop")
        EndTextCommandSetBlipName(blip)
        local other = AddBlipForCoord(1, 2, 3)
        SetBlipRoute(blip, true)
        SetBlipRoute(other, false)
        SetBlipRoute(blip, false)
        SetBlipRoute(other, true)
        RemoveBlip(other)
        local at = GetBlipInfoIdCoord(blip)
        got = { blip, at.x, at.y, at.z }
        "#,
    )
    .unwrap();
    assert_eq!(vm.eval("return got").unwrap(), json!([41, 100, 200, 30]));
    assert_eq!(
        logged(&said),
        vec![
            ("map.route".into(), vec![json!(100), json!(200), json!(30)]),
            ("map.waypoint_release".into(), vec![json!(1)]),
            ("map.route".into(), vec![json!(1), json!(2), json!(3)]),
            ("map.waypoint_release".into(), vec![json!(2)]),
            ("RemoveBlip".into(), vec![json!(42)]),
        ]
    );
    // A route the game refused is not this resource's: turning it off or
    // removing the blip leaves the waypoint alone.
    said.borrow_mut().clear();
    vm.load("t", "local b = AddBlipForCoord(5, 6, 7) wp_ok = false SetBlipRoute(b, true) wp_ok = true SetBlipRoute(b, false) RemoveBlip(b)").unwrap();
    assert_eq!(
        logged(&said),
        vec![("map.route".into(), vec![json!(5), json!(6), json!(7)]), ("RemoveBlip".into(), vec![json!(43)])]
    );
    // A route, then the script's own waypoint: removing the old blip lets
    // go of the route's number only, which the host no longer has.
    said.borrow_mut().clear();
    vm.load("t", "local b = AddBlipForCoord(8, 9, 10) SetBlipRoute(b, true) map.waypoint(50, 60, 0) RemoveBlip(b)").unwrap();
    assert_eq!(
        logged(&said),
        vec![
            ("map.route".into(), vec![json!(8), json!(9), json!(10)]),
            ("map.waypoint".into(), vec![json!(50), json!(60), json!(0)]),
            ("map.waypoint_release".into(), vec![json!(3)]),
            ("RemoveBlip".into(), vec![json!(44)]),
        ]
    );
    // A route, the waypoint cleared, then one of the script's own: the
    // route's number is older than the new one's, so removing the blip
    // names only its own.
    said.borrow_mut().clear();
    vm.load("t", "local b = AddBlipForCoord(1, 1, 1) SetBlipRoute(b, true) map.waypoint() map.waypoint(70, 80, 0) mine = wp_token RemoveBlip(b)").unwrap();
    let log = logged(&said);
    let released = log.iter().find(|(f, _)| f == "map.waypoint_release").map(|(_, a)| a[0].clone());
    assert_eq!(released, Some(json!(5)), "{log:?}");
    assert_eq!(vm.eval("return mine").unwrap(), json!(7));
}

/// Animations, fades and the wanted level go through sixm's anim, screen and
/// wanted, for the player's own character; the loading screen needs nothing.
#[test]
fn anims_fades_and_wanted_go_through_sixms_own_functions() {
    let (vm, said) = game_vm();
    vm.load_fivem(
        "c.lua",
        r#"
        local me = PlayerPedId()
        local smoke = "amb@world_human_smoking@male@male_a@idle_a"
        -- What sixm says of each clip: the loop plays, the next one still loads.
        anim_state = { [smoke .. "/idle_a"] = "playing", ["mp_common/givetake1_a"] = "asked" }
        RequestAnimDict(smoke)
        local ready = HasAnimDictLoaded(smoke)
        TaskPlayAnim(me, smoke, "idle_a", 8.0, -8.0, -1, 49, 0, false, false, false)
        local on = IsEntityPlayingAnim(me, smoke, "idle_a", 3)
        local other = IsEntityPlayingAnim(me, smoke, "idle_b", 3)
        TaskPlayAnim(me, "mp_common", "givetake1_a", 8.0, 8.0, 2000, 0, 0, false, false, false)
        local loading = IsEntityPlayingAnim(me, "mp_common", "givetake1_a", 3)
        local still = IsEntityPlayingAnim(me, smoke, "idle_a", 3)
        TaskPlayAnim(99, "mp_common", "givetake1_a", 8.0, 8.0, 2000, 0, 0, false, false, false)
        TaskPlayAnim(me, "", "x", 8.0, 8.0, -1, 1, 0)
        StopAnimTask(me, "mp_common", "givetake1_a", 2.0)
        StopAnimTask(99, smoke, "idle_a", 2.0)
        ClearPedTasksImmediately(me)
        ShutdownLoadingScreen()
        ShutdownLoadingScreenNui()

        -- The cover as sixm draws it: going black, black, lifting by itself.
        local function fade() return { IsScreenFadingOut(), IsScreenFadedOut(), IsScreenFadingIn(), IsScreenFadedIn() } end
        local fades = { fade() }
        DoScreenFadeOut(500)
        cover = { 0.4, 1 }
        fades[2] = fade()
        cover = { 1, 1 }
        fades[3] = fade()
        cover = { 0.6, 0 }
        fades[4] = fade()
        -- Asked again where it can't be drawn: nothing shows, it is not black.
        cover, fade_ok = { 0, 0 }, false
        DoScreenFadeOut(500)
        fades[5] = fade()
        DoScreenFadeIn(0)

        local stars = { GetPlayerWantedLevel(PlayerId()), GetPlayerWantedLevel(99) }
        SetPlayerWantedLevel(PlayerId(), 3, false)
        SetPlayerWantedLevelNow(PlayerId(), false)
        SetPlayerWantedLevel(99, 3, false)
        ClearPlayerWantedLevel(PlayerId())
        SetMaxWantedLevel(0)
        got = { ready, on, other, loading, still, fades, stars }
        "#,
    )
    .unwrap();
    assert_eq!(
        vm.eval("return got").unwrap(),
        json!([
            true, true, false, false, true,
            [
                [false, false, false, true],
                [true, false, false, false],
                [false, true, false, false],
                [false, false, true, false],
                [false, false, false, true]
            ],
            [2, 0]
        ])
    );
    assert_eq!(
        logged(&said),
        vec![
            ("anim.play".into(), vec![json!("amb@world_human_smoking@male@male_a@idle_a"), json!("idle_a"), json!({"mode": "loop"})]),
            ("anim.play".into(), vec![json!("mp_common"), json!("givetake1_a"), json!({"mode": "once", "duration": 2000})]),
            ("anim.stop".into(), vec![json!(2), json!("mp_common"), json!("givetake1_a")]),
            ("anim.stop".into(), vec![json!(0)]),
            ("screen.fade".into(), vec![json!(1), json!(500)]),
            ("screen.fade".into(), vec![json!(1), json!(500)]),
            ("screen.fade".into(), vec![json!(0), json!(0)]),
            ("wanted.set".into(), vec![json!(3)]),
            ("wanted.clear".into(), vec![]),
            ("wanted.set_max".into(), vec![json!(0)]),
        ]
    );
}

/// The weapon in hand, as FiveM's scripts ask: bare hands are not a weapon,
/// and another ped has none known.
#[test]
fn the_weapon_in_hand_is_read_as_fivem_asks() {
    let (vm, _) = game_vm();
    vm.load_fivem(
        "c.lua",
        r#"
        local me = PlayerPedId()
        local function current(p) local ok, w = GetCurrentPedWeapon(p, true) return { ok, w } end
        got = { current(me), IsPedArmed(me, 7), current(99), IsPedArmed(99, 7) }
        held = "5595784f"
        table.insert(got, current(me))
        table.insert(got, IsPedArmed(me, 7))
        "#,
    )
    .unwrap();
    assert_eq!(
        vm.eval("return got").unwrap(),
        json!([[true, 0x362c337e], true, [false, 0x5595784f], false, [false, 0x5595784f], false])
    );
}

/// A control is the key GTA V gives it on a keyboard: pressed, held and let
/// go a frame later. Turning one off holds sixm's block while the script asks.
#[test]
fn controls_are_their_keyboard_keys() {
    let (vm, said) = game_vm();
    let press = |key: &str| vm.lua().set_named_registry_value("pressed", key).unwrap();
    press("e");
    assert_eq!(
        vm.eval("return { IsControlJustPressed(0, 38), IsControlPressed(0, 51), IsControlJustPressed(0, 24), IsControlPressed(0, 999), IsDisabledControlJustPressed(0, 38), IsControlReleased(0, 38) }").unwrap(),
        json!([true, true, false, false, true, false])
    );
    let released = || vm.eval("return IsControlJustReleased(0, 38)").unwrap();
    assert!(vm.fire("tick", &[]).is_empty());
    assert!(vm.fire("tick", &[]).is_empty());
    assert_eq!(released(), json!(false));
    press("none");
    vm.fire("tick", &[]);
    assert_eq!(released(), json!(true));
    vm.fire("tick", &[]);
    assert_eq!(released(), json!(false));

    // A menu that passes whether it is open: false on an idle game asks for nothing.
    let shut = || vm.load("t", "DisableControlAction(0, 24, false)").unwrap();
    shut();
    vm.fire("tick", &[]);
    shut();
    vm.fire("tick", &[]);
    assert!(logged(&said).is_empty(), "false from idle blocks nothing");

    let off = || vm.load("t", "DisableControlAction(0, 24, true) DisableControlAction(0, 999, true)").unwrap();
    off();
    vm.fire("tick", &[]);
    off();
    vm.fire("tick", &[]);
    assert_eq!(logged(&said), vec![("input.block".into(), vec![json!("attack"), json!(true), json!("fivem frame")])]);
    // Then false, still called each frame: let go on the first tick with no
    // true, and only once.
    shut();
    vm.fire("tick", &[]);
    let both = vec![("input.block".into(), vec![json!("attack"), json!(true), json!("fivem frame")]), ("input.block".into(), vec![json!("attack"), json!(false), json!("fivem frame")])];
    assert_eq!(logged(&said), both);
    shut();
    vm.fire("tick", &[]);
    shut();
    vm.fire("tick", &[]);
    assert_eq!(logged(&said), both, "no second release");

    // SetPlayerControl off holds its blocks across frames, a per-frame
    // block of the same control doesn't let it go, and on gives them back.
    said.borrow_mut().clear();
    vm.load("t", "SetPlayerControl(PlayerId() + 1, false) SetPlayerControl(PlayerId(), false) SetPlayerControl(PlayerId(), 0)").unwrap();
    let locked = ["INPUT_MOVE_UD", "INPUT_MOVE_LR", "INPUT_MOVE_UP_ONLY", "attack", "aim", "punch", "jump", "enter"];
    let blocks = |on: bool| locked.iter().map(|n| ("input.block".to_string(), vec![json!(n), json!(on), json!("fivem lock")])).collect::<Vec<_>>();
    assert_eq!(logged(&said), blocks(true), "once, for the player's own id only");
    off();
    vm.fire("tick", &[]);
    shut();
    vm.fire("tick", &[]);
    vm.load("t", "EnableControlAction(0, 24)").unwrap();
    vm.fire("tick", &[]);
    // The per-frame claim comes and goes on its own; the lock's claims stay.
    let frame = |on: bool| ("input.block".to_string(), vec![json!("attack"), json!(on), json!("fivem frame")]);
    assert_eq!(logged(&said), [blocks(true), vec![frame(true), frame(false)]].concat(), "the lock's claims held while control is off");
    assert_eq!(vm.eval("return { IsPlayerControlOn(PlayerId()), IsPlayerControlOn(PlayerId() + 1) }").unwrap(), json!([false, true]));
    said.borrow_mut().clear();
    vm.load("t", "SetPlayerControl(PlayerId(), true)").unwrap();
    assert_eq!(logged(&said), blocks(false));
    assert_eq!(vm.eval("return IsPlayerControlOn(PlayerId())").unwrap(), json!(true));

    press("e");
    assert_eq!(
        vm.eval("return { GetControlNormal(0, 38), GetDisabledControlNormal(0, 38), GetControlUnboundNormal(0, 38), GetDisabledControlUnboundNormal(0, 38), GetControlNormal(0, 24), GetDisabledControlNormal(0, 999) }").unwrap(),
        json!([1, 1, 1, 1, 0, 0])
    );
}

/// `DrawMarker`, called each frame, keeps sixm's markers: the same ones again
/// change nothing, and one not drawn again goes at the next frame.
#[test]
fn draw_marker_keeps_sixms_markers_while_drawn() {
    let (vm, said) = game_vm();
    vm.load_fivem(
        "c.lua",
        r#"
        near = true
        CreateThread(function()
            while true do
                DrawMarker(1, 10.0, 20.0, 30.0, 0, 0, 0, 0, 0, 0, 1.5, 1.5, 1.0, 0, 150, 255, 100, false, true, 2, false)
                if near then DrawMarker(2, 1, 2, 3, 0, 0, 0, 0, 180.0, 0, 0.3, 0.2, 0.15, 255, 255, 0, 255) end
                Wait(0)
            end
        end)
        "#,
    )
    .unwrap();
    let e = run_for(&vm, 5);
    assert!(e.is_empty(), "{e:?}");
    let sets: Vec<_> = logged(&said).into_iter().filter(|(n, _)| n.starts_with("marker")).collect();
    assert_eq!(
        sets[..2],
        [
            ("marker.set".into(), vec![json!("fivem:1"), json!(10), json!("cylinder"), json!("blue"), json!(1.5), json!(100.0 / 255.0)]),
            ("marker.set".into(), vec![json!("fivem:2"), json!(1), json!("chevron"), json!("yellow"), json!(0.3), json!(1)]),
        ]
    );
    vm.load("t", "near = false").unwrap();
    assert!(run_for(&vm, 5).is_empty());
    let clears: Vec<_> = logged(&said).into_iter().filter(|(n, _)| n == "marker.clear").collect();
    assert_eq!(clears, [("marker.clear".into(), vec![json!("fivem:2")])], "only the one not drawn again, once");
}

/// Markers that move every frame keep their last place until their turn:
/// at most two changes go out a frame, the longest waiting first, so none is
/// left behind. A refused draw takes the marker before it down.
#[test]
fn moving_markers_take_turns_and_a_refused_one_goes() {
    let (vm, said) = game_vm();
    vm.load_fivem("c.lua", "function draw(f) for i = 1, 5 do DrawMarker(1, f * 10 + i, 0, 0) end end").unwrap();
    let sets = |said: &Said| logged(said).into_iter().filter(|(n, _)| n == "marker.set").collect::<Vec<_>>();
    let mut before = 0;
    let mut per_slot = [0usize; 5];
    for f in 0..12 {
        vm.load("t", &format!("draw({f})")).unwrap();
        assert!(vm.fire("tick", &[]).is_empty());
        let now = sets(&said);
        let new = &now[before..];
        if f == 0 {
            assert_eq!(new.len(), 5, "new places stand at once");
        } else {
            assert_eq!(new.len(), 2, "frame {f}: two changes a frame");
        }
        for (_, args) in new {
            let slot: usize = args[0].as_str().unwrap()["fivem:".len()..].parse().unwrap();
            per_slot[slot - 1] += 1;
        }
        before = now.len();
    }
    let (low, high) = (per_slot.iter().min().unwrap(), per_slot.iter().max().unwrap());
    assert!(*low >= 4 && high - low <= 3, "each in turn: {per_slot:?}");
    assert!(logged(&said).iter().all(|(n, _)| n != "marker.clear"), "nothing taken down while drawn");

    // A place sixm refuses: the marker before it goes, and it is said once.
    for _ in 0..5 {
        vm.load("t", "DrawMarker(1, 200000, 0, 0)").unwrap();
        assert!(vm.fire("tick", &[]).is_empty());
    }
    let clears: Vec<_> = logged(&said).into_iter().filter(|(n, _)| n == "marker.clear").collect();
    assert_eq!(clears[0], ("marker.clear".into(), vec![json!("fivem:1")]));
    assert_eq!(clears.iter().filter(|(_, a)| a[0] == json!("fivem:1")).count(), 1, "{clears:?}");
}

#[test]
fn does_player_exist_and_is_ped_a_player_on_server() {
    let (vm, _) = vm(true, &Info::default());
    assert_eq!(
        vm.eval(
            r#"
            local ped = GetPlayerPed(3)
            return {
                DoesPlayerExist(3),
                DoesPlayerExist("3"),
                DoesPlayerExist(0),
                DoesPlayerExist(99),
                DoesPlayerExist("nope"),
                DoesPlayerExist(nil),
                IsPedAPlayer(ped),
                IsPedAPlayer(0),
                IsPedAPlayer(0x10000 + 99),
                IsPedAPlayer(nil),
            }
            "#
        )
        .unwrap(),
        json!([true, true, false, false, false, false, true, false, false, false])
    );
}

#[test]
fn msgpack_round_trips_values_and_rejects_bad_inputs() {
    let (vm, _) = vm(true, &Info::default());
    assert_eq!(
        vm.eval(
            r#"
            local t = {
                a = 1,
                b = -33,
                c = 70000,
                d = -70000,
                f = 3.25,
                s = "hello world",
                ok = true,
                no = false,
                arr = { 10, 20, "x" },
            }
            local packed = msgpack.pack(t)
            local back = msgpack.unpack(packed)
            local nil_ok = msgpack.unpack(msgpack.pack(nil)) == nil
            local trunc_ok = pcall(msgpack.unpack, "\x92\x01")
            local cycle = {}
            cycle.self = cycle
            local cycle_ok = pcall(msgpack.pack, cycle)

            local u64_exact = msgpack.unpack("\xcf\x00\x20\x00\x00\x00\x00\x00\x00")
            local u64_over_ok = pcall(msgpack.unpack, "\xcf\x00\x20\x00\x00\x00\x00\x00\x01")
            local i64_pos_exact = msgpack.unpack("\xd3\x00\x20\x00\x00\x00\x00\x00\x00")
            local i64_pos_over_ok = pcall(msgpack.unpack, "\xd3\x00\x20\x00\x00\x00\x00\x00\x01")
            local i64_neg_exact = msgpack.unpack("\xd3\xff\xe0\x00\x00\x00\x00\x00\x00")
            local i64_neg_over_ok = pcall(msgpack.unpack, "\xd3\xff\xdf\xff\xff\xff\xff\xff\xff")
            return {
                type(packed) == "string",
                back.a,
                back.b,
                back.c,
                back.d,
                back.f,
                back.s,
                back.ok,
                back.no,
                back.arr[1],
                back.arr[3],
                nil_ok,
                trunc_ok,
                cycle_ok,
                u64_exact == 9007199254740992,
                u64_over_ok,
                i64_pos_exact == 9007199254740992,
                i64_pos_over_ok,
                i64_neg_exact == -9007199254740992,
                i64_neg_over_ok,
            }
            "#
        )
        .unwrap(),
        json!([true, 1, -33, 70000, -70000, 3.25, "hello world", true, false, 10, "x", true, false, false, true, false, true, false, true, false])
    );
}

#[test]
fn heading_and_angle_from_2d_vectors() {
    let (vm, _) = vm(true, &Info::default());
    assert_eq!(
        vm.eval(
            r#"
            return {
                GetHeadingFromVector_2d(0, 1),
                GetHeadingFromVector_2d(-1, 0),
                GetHeadingFromVector_2d(0, -1),
                GetHeadingFromVector_2d(1, 0),
                GetHeadingFromVector_2d(0, 0),
                math.abs(GetAngleBetween_2dVectors(1, 0, 0, 1) - 90) < 1e-6,
                math.abs(GetAngleBetween_2dVectors(1, 0, -1, 0) - 180) < 1e-6,
                GetAngleBetween_2dVectors(0, 0, 1, 0),
            }
            "#
        )
        .unwrap(),
        json!([0, 90, 180, 270, 0, true, true, 0])
    );
}

#[test]
fn perform_http_request_goes_through_the_hosts_http_request_on_the_server_only() {
    for server in [true, false] {
        let vm = Vm::new("web", Limits::SERVER, |_| {}).unwrap();
        let asked: Rc<RefCell<Vec<Json>>> = Default::default();
        let a = asked.clone();
        // What the server gives: here it answers at once.
        vm.function("http", "request", move |lua, (options, cb): (mlua::Table, mlua::Function)| {
            a.borrow_mut().push(mlua::LuaSerdeExt::from_value(lua, Value::Table(options))?);
            let headers = lua.create_table()?;
            headers.raw_set("content-type", "text/plain")?;
            cb.call::<()>((200, "fine", headers, Value::Nil))
        })
        .unwrap();
        vm.set(if server { "SERVER" } else { "CLIENT" }, true).unwrap();
        if !server {
            vm.function("input", "overlay_busy", |_, ()| Ok(false)).unwrap();
        }
        for name in ["others", "others_except"] {
            vm.function("__fivem", name, |_, _: Variadic<Value>| Ok(())).unwrap();
        }
        vm.enable_fivem(&Info::default()).unwrap();
        vm.load(
            "s.lua",
            r#"
            PerformHttpRequest("https://example.com/hook", function(s, b, h, e)
                posted = { s = s, b = b, t = h["content-type"], e = e }
            end, "POST", '{"a":1}', { ["Content-Type"] = "application/json" })
            PerformHttpRequest("https://example.com/", function(s) got = s end, "GET", "")
            PerformHttpRequest("https://example.com/a", function() end, "GET", "", {}, { followLocation = false })
            PerformHttpRequest("https://example.com/b", function() end, "GET", "", {}, { redirect = "follow" })
            "#,
        )
        .unwrap();
        assert_eq!(vm.eval("return posted").unwrap(), Json::Null, "callbacks come later, in a thread");
        let errors = run_for(&vm, 50);
        assert!(errors.is_empty(), "{:?}", errors.first());
        if server {
            assert_eq!(vm.eval("return posted").unwrap(), json!({"s": 200, "b": "fine", "t": "text/plain"}));
            assert_eq!(vm.eval("return got").unwrap(), json!(200));
            assert_eq!(
                *asked.borrow(),
                vec![
                    json!({"url": "https://example.com/hook", "method": "POST", "body": "{\"a\":1}",
                           "headers": {"Content-Type": "application/json"}}),
                    json!({"url": "https://example.com/", "method": "GET"}),
                    json!({"url": "https://example.com/a", "method": "GET", "headers": {}, "redirect": "manual"}),
                    json!({"url": "https://example.com/b", "method": "GET", "headers": {}, "redirect": "follow"}),
                ]
            );
        } else {
            assert_eq!(vm.eval("return posted").unwrap(), json!({"s": 0}));
            assert!(asked.borrow().is_empty(), "a player's game never asks");
        }
    }
}

#[test]
fn cloud_posix_utc_and_local_time_return_valid_components() {
    let (vm, _) = vm(true, &Info::default());
    assert_eq!(
        vm.eval(
            r#"
            local ts = GetCloudTimeAsInt()
            local py, pm, pd, ph, pmin, ps = GetPosixTime()
            local uy, um, ud, uh, umin, us = GetUtcTime()
            local ly, lm, ld, lh, lmin, ls = GetLocalTime()
            return {
                type(ts) == "number" and ts > 1700000000,
                py >= 2024 and pm >= 1 and pm <= 12 and pd >= 1 and pd <= 31 and ph >= 0 and ph <= 23 and pmin >= 0 and pmin <= 59 and ps >= 0 and ps <= 60,
                uy == py and um == pm and ud == pd,
                ly >= 2024 and lm >= 1 and lm <= 12 and ld >= 1 and ld <= 31 and lh >= 0 and lh <= 23 and lmin >= 0 and lmin <= 59 and ls >= 0 and ls <= 60,
            }
            "#
        )
        .unwrap(),
        json!([true, true, true, true])
    );
}

#[test]
fn shape_test_los_probe_and_material_aliases() {
    let (vm, _) = vm_with("radar", false, &Info::default(), None, |vm, _| {
        vm.load(
            "mocks",
            r#"
            __fivem.game = {
                StartShapeTestRay = function(x1, y1, z1, x2, y2, z2, radius, mask, e)
                    return if radius == 0.25 and mask == 2 and e == 7 then 42 else 0
                end,
                GetShapeTestResult = function(ray)
                    if ray == 42 then return 2, 1, 10, 20, 30, 0, 0, 1, 99 end
                    return 0, 0, 0, 0, 0, 0, 0, 1, 0
                end,
            }
            "#,
        )
        .unwrap();
    });
    assert_eq!(
        vm.eval(
            r#"
            local ray = StartShapeTestLosProbe(0, 0, 0, 10, 20, 30, 0.25, 2, 7)
            local state, hit, pos, up, mat, ent = GetShapeTestResultIncludingMaterial(ray)
            return { ray, state, hit, pos.x, pos.y, pos.z, up.z, mat, ent }
            "#
        )
        .unwrap(),
        json!([42, 2, 1, 10, 20, 30, 1, 0, 99])
    );
}

#[test]
fn promise_all_catch_and_json_encode_options() {
    let (vm, _) = vm(true, &Info::default());
    vm.load_fivem(
        "promise_test.lua",
        r#"
        local p1 = promise.resolved("a")
        local p2 = promise.new()
        SetTimeout(5, function() p2:resolve("b") end)
        local all_res
        promise.all({ p1, p2, "c" }):next(function(v) all_res = v end)

        local caught
        promise.rejected("boom"):catch(function(err) caught = err end)

        local empty_ok
        promise.all({}):next(function(v) empty_ok = (#v == 0) end)

        local reject_err
        promise.all({ promise.resolved(1), promise.rejected("bad") }):catch(function(e) reject_err = e end)

        CreateThread(function()
            Wait(25)
            local pretty = json.encode({ b = 2, a = { 1, 2 } }, { indent = true, sort_keys = true })
            local sorted = json.encode({ b = 2, a = 1 }, { sort_keys = true })
            local empty_same = json.encode({}, { indent = true }) == json.encode({})
            local nan_fmt = json.encode({ x = 0/0 }, { indent = true }) == "{\n  \"x\": null\n}"
            local deep = {}
            local cur = deep
            for _ = 1, 33 do cur.n = {}; cur = cur.n end
            local plain_ok = pcall(json.encode, deep)
            local fmt_ok = pcall(json.encode, deep, { indent = true, sort_keys = true })
            RESULT = {
                all_res[1],
                all_res[2],
                all_res[3],
                caught,
                empty_ok,
                reject_err,
                pretty == "{\n  \"a\": [\n    1,\n    2\n  ],\n  \"b\": 2\n}",
                sorted == "{\"a\":1,\"b\":2}",
                empty_same,
                nan_fmt,
                plain_ok,
                fmt_ok,
            }
        end)
        "#,
    )
    .unwrap();
    run_for(&vm, 60);
    assert_eq!(
        vm.eval("return RESULT").unwrap(),
        json!(["a", "b", "c", "boom", true, "bad", true, true, true, true, false, false])
    );
}
#[test]
fn register_client_event_and_ped_player_dead_aliases() {
    let (vm, _) = vm_with("radar", false, &Info::default(), None, |vm, _| {
        vm.load(
            "mocks",
            "__fivem.game = { PlayerPedId = function() return 77 end, IsEntityDead = function(e) return e == 77 end }",
        )
        .unwrap();
    });
    vm.load_fivem(
        "ev.lua",
        r#"
        local seen
        RegisterClientEvent("demo:ping", function(v) seen = v end)
        TriggerEvent("demo:ping", 42)
        GOT = {
            seen,
            IsPedDeadOrDying(PlayerPedId(), true),
            IsPedDeadOrDying(88, true),
            IsPlayerDead(PlayerId()),
            IsPlayerDead(PlayerId() + 1),
        }
        "#,
    )
    .unwrap();
    assert_eq!(vm.eval("return GOT").unwrap(), json!([42, true, false, true, false]));
}

/// Where the mod gives the game's own `IsPedDeadOrDying` (dying counts), the
/// dead-only alias does not replace it.
#[test]
fn the_games_dead_or_dying_wins_over_the_alias() {
    let (vm, _) = vm_with("radar", false, &Info::default(), None, |vm, _| {
        vm.load(
            "mocks",
            "__fivem.game = { PlayerPedId = function() return 77 end, IsEntityDead = function() return false end, IsPedDeadOrDying = function(e) return e == 77 end }",
        )
        .unwrap();
    });
    vm.load_fivem("d.lua", "GOT = { IsPedDeadOrDying(PlayerPedId(), true), IsPlayerDead(PlayerId()) }").unwrap();
    assert_eq!(vm.eval("return GOT").unwrap(), json!([true, false]));
}

#[test]
fn get_player_invincible_tracks_setters() {
    let (vm, _) = vm_with("inv", false, &Info::default(), None, |vm, _| {
        vm.load("mocks", "__fivem.game = { PlayerPedId = function() return 7 end, PlayerId = function() return 0 end }").unwrap();
        vm.load("ped", "ped = { set = function() end }").unwrap();
    });
    vm.load_fivem(
        "inv.lua",
        r#"
        local a = GetPlayerInvincible(PlayerId())
        SetPlayerInvincible(PlayerId(), true)
        local b = GetPlayerInvincible(PlayerId())
        SetEntityInvincible(PlayerPedId(), false)
        local c = GetPlayerInvincible(PlayerId())
        GOT = { a, b, c }
        "#,
    )
    .unwrap();
    assert_eq!(vm.eval("return GOT").unwrap(), json!([false, true, false]));
}

#[test]
fn quat_type_rotation_inverse_and_slerp() {
    let (vm, _) = vm(true, &Info::default());
    assert_eq!(
        vm.eval(
            r#"
            local id = quat()
            local half = math.pi / 4
            local rz = quat(math.cos(half), 0, 0, math.sin(half))
            local rotated = rz * vector3(1, 0, 0)
            local back = inv(rz) * rotated
            local mid = slerp(id, rz, 0.5)
            local q25_unit = slerp(id, rz, 0.25)
            local q25_scaled = slerp(3 * id, 5 * rz, 0.25)
            local q25_neg_scaled = slerp(3 * id, -5 * rz, 0.25)
            local slerp_zero_ok = pcall(slerp, quat(0, 0, 0, 0), rz, 0.25)
            local from_vecs = quat(vector3(1, 0, 0), vector3(0, 1, 0))
            local rot2 = from_vecs * vector3(1, 0, 0)
            local scaled_rot = (2 * rz) * vector3(1, 0, 0)
            local raw_nonunit = quat(2, 0, 0, 2) * vector3(1, 0, 0)
            local zero_ok = pcall(function() return quat(0, 0, 0, 0) * vector3(1, 0, 0) end)
            return {
                type(rz),
                tostring(id),
                math.abs(rotated.x) < 1e-6 and math.abs(rotated.y - 1) < 1e-6 and math.abs(rotated.z) < 1e-6,
                math.abs(back.x - 1) < 1e-6 and math.abs(back.y) < 1e-6,
                math.abs(#mid - 1) < 1e-6,
                math.abs(rot2.x) < 1e-6 and math.abs(rot2.y - 1) < 1e-6,
                rz * inv(rz) == id or math.abs((rz * inv(rz)).w - 1) < 1e-6,
                math.abs(scaled_rot.x) < 1e-6 and math.abs(scaled_rot.y - 1) < 1e-6 and math.abs(#scaled_rot - 1) < 1e-6,
                math.abs(raw_nonunit.x) < 1e-6 and math.abs(raw_nonunit.y - 1) < 1e-6 and math.abs(#raw_nonunit - 1) < 1e-6,
                zero_ok,
                #(q25_scaled - q25_unit) < 1e-6 and math.abs(#q25_scaled - 1) < 1e-6,
                #(q25_neg_scaled - q25_unit) < 1e-6 and math.abs(#q25_neg_scaled - 1) < 1e-6,
                slerp_zero_ok,
            }
            "#
        )
        .unwrap(),
        json!(["quat", "quat(1, 0, 0, 0)", true, true, true, true, true, true, true, false, true, true, false])
    );
}

#[test]
fn point_in_angled_area_checks_width_length_and_optional_z() {
    let (vm, _) = vm_with("area", true, &Info::default(), None, |_, _| {});
    vm.load_fivem(
        "area.lua",
        r#"
        -- Diagonal segment (0,0,0) -> (10,10,10), width 4 (half-width 2)
        GOT = {
            IsPointInAngledArea(5, 5, 5, 0, 0, 0, 10, 10, 10, 4, false, true),
            IsPointInAngledArea(4, 6, 5, 0, 0, 0, 10, 10, 10, 4, false, true),
            IsPointInAngledArea(2, 8, 5, 0, 0, 0, 10, 10, 10, 4, false, true),
            IsPointInAngledArea(5, 5, 50, 0, 0, 0, 10, 10, 10, 4, false, false),
            IsPointInAngledArea(5, 5, 50, 0, 0, 0, 10, 10, 10, 4, false, true),
            IsPointInAngledArea(-1, -1, 5, 0, 0, 0, 10, 10, 10, 4, false, true),
        }
        "#,
    )
    .unwrap();
    assert_eq!(vm.eval("return GOT").unwrap(), json!([true, true, false, true, false, false]));
}
