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

fn run_for(vm: &Vm, ms: u64) -> Vec<String> {
    let (start, mut errors) = (Instant::now(), Vec::new());
    while start.elapsed() < Duration::from_millis(ms) {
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
        got = { GetPlayerRoutingBucket(3), GetPlayerRoutingBucket(9), GetEntityRoutingBucket(GetPlayerPed(3)), GetNumPlayerTokens(3),
            GetPlayerToken(3, 0) == nil, GetPlayerGuid(3), GetSelectedPedWeapon(GetPlayerPed(3)), GetSelectedPedWeapon(0),
            GetRegisteredCommands()[1].name }
        RegisterNetEvent("baseevents:onPlayerKilled", function(killer, data) TriggerEvent("killed", source, killer, data.weaponhash) end)
        AddEventHandler("baseevents:onPlayerDied", function(kind, at) TriggerEvent("died", source, kind, at) end)
        "#,
    )
    .unwrap();
    assert_eq!(vm.eval("return got").unwrap(), json!([4, 0, 4, 0, true, "ab", 908866430, 0, "car"]));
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
map = { load = log("map.load"), unload = log("map.unload"), loaded = function(n) return n == "shown" end, waypoint = log("map.waypoint") }
waypoint = function() if wp then return 10, 20, 30 end return nil end
weapon = { current = function() return "362c337e" end, remove = log("weapon.remove") }
ammo = { count = function() return 12, 250 end, fill = log("ammo.fill") }
health = { set = log("health.set"), revive = function(...) __log("health.revive", ...) return false end }
car = { engine = log("car.engine"), repair = log("car.repair"), health = function() return if car_body then { body = car_body, parts = 0 } else nil end }
anim = { play = function(dict, ...) if dict == "" then error("bad dictionary") end __log("anim.play", dict, ...) end,
    stop = log("anim.stop"), playing = function() return true end,
    is = function(dict, clip) return (anim_state or {})[dict .. "/" .. clip] end }
screen = { fade = function(...) __log("screen.fade", ...) return fade_ok ~= false end,
    faded = function() local c = cover or { 0, 0 } return c[1], c[2] end }
wanted = { get = function() return 2 end, set = log("wanted.set"), clear = log("wanted.clear"), set_max = log("wanted.set_max") }
ped = { set = log("ped.set"), face = log("ped.face") }
me = function() return { id = 3 } end
input.block = log("input.block")
__fivem.game = {
    PlayerPedId = function() return 11 end,
    VehToNet = function(v) return if v == 22 then 900 else 0 end,
    GetVehiclePedIsIn = function(p) return if p == 11 and in_car then in_car else 0 end,
    GetPedInVehicleSeat = function(v, s) return if v == in_car and s == -1 and driver then 11 else 0 end,
    DoesBlipExist = function(b) return b == 5 end,
    RemoveBlip = log("RemoveBlip"),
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
    assert_eq!(logged(&said), vec![("input.block".into(), vec![json!("attack"), json!(true)])]);
    // Then false, still called each frame: let go on the first tick with no
    // true, and only once.
    shut();
    vm.fire("tick", &[]);
    let both = vec![("input.block".into(), vec![json!("attack"), json!(true)]), ("input.block".into(), vec![json!("attack"), json!(false)])];
    assert_eq!(logged(&said), both);
    shut();
    vm.fire("tick", &[]);
    shut();
    vm.fire("tick", &[]);
    assert_eq!(logged(&said), both, "no second release");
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
