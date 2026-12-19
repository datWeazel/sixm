#![allow(unused_imports)]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Value, Variadic};
use serde_json::json;

use super::super::*;
use super::helpers::*;
use crate::to_json;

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

/// FiveM's questions about what kind of vehicle a ped is in read the
/// model of the game's own vehicle of that ped.
#[test]
fn the_kind_of_vehicle_is_asked_as_fivem_scripts_do() {
    let (vm, _) = vm_with("radar", false, &Info::default(), None, |vm, _| {
        vm.function("", "__log", |_, _: Variadic<Value>| Ok(())).unwrap();
        vm.function("input", "has_key", |_, _: String| Ok(true)).unwrap();
        vm.load("mocks", GAME_MOCKS).unwrap();
        vm.load(
            "kinds",
            r#"
        local models = { [22] = 1, [23] = 2, [24] = 3, [25] = 4, [26] = 5, [27] = 6 }
        local g = __fivem.game
        g.GetEntityModel = function(e) return models[e] or 0 end
        g.IsThisModelAHeli = function(m) return m == 1 end
        g.IsThisModelAPlane = function(m) return m == 2 end
        g.IsThisModelABoat = function(m) return m == 3 end
        g.IsThisModelAJetski = function(m) return m == 4 end
        g.GetVehicleClass = function(v) return if v == 26 then 8 elseif v == 27 then 13 else 1 end
        g.GetPlayerPed = function(p) return if p == 3 or p == -1 then 11 else 0 end
        g.IsEntityDead = function(e) return e == 11 and dead == true end
        "#,
        )
        .unwrap();
    });
    vm.load_fivem(
        "c.lua",
        r#"
        local me = PlayerPedId()
        local function ask() return { IsPedInAnyHeli(me), IsPedInAnyPlane(me), IsPedInAnyBoat(me), IsPedOnAnyBike(me) } end
        seen = { ask() }
        for _, v in { 22, 23, 24, 25, 26, 27, 33 } do
            in_car = v
            table.insert(seen, ask())
        end
        playing = { IsPlayerPlaying(PlayerId()), IsPlayerPlaying(5) }
        dead = true
        table.insert(playing, IsPlayerPlaying(PlayerId()))
        "#,
    )
    .unwrap();
    let no = json!([false, false, false, false]);
    assert_eq!(
        vm.eval("return seen").unwrap(),
        json!([
            no,
            [true, false, false, false],
            [false, true, false, false],
            [false, false, true, false],
            [false, false, true, false],
            [false, false, false, true],
            [false, false, false, true],
            no
        ])
    );
    assert_eq!(vm.eval("return playing").unwrap(), json!([true, false, false]));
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
