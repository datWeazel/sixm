#![allow(unused_imports)]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Value, Variadic};
use serde_json::json;

use super::super::*;
use super::helpers::*;
use crate::to_json;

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
