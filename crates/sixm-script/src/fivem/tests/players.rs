#![allow(unused_imports)]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Value, Variadic};
use serde_json::json;

use super::super::*;
use super::helpers::*;
use crate::to_json;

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
