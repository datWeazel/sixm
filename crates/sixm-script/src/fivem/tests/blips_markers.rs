#![allow(unused_imports)]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Value, Variadic};
use serde_json::json;

use super::super::*;
use super::helpers::*;
use crate::to_json;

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
