#![allow(unused_imports)]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Value, Variadic};
use serde_json::json;

use super::super::*;
use super::helpers::*;
use crate::to_json;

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
fn entity_matrix_and_world_to_local_offset_match_rotation() {
    let (vm, _) = vm_with("mat", false, &Info::default(), None, |vm, _| {
        vm.load(
            "mocks",
            r#"
            __fivem.game = {
                GetEntityCoords = function() return 10, 20, 5 end,
                GetEntityRotation = function() return 0, 0, 90 end,
            }
            "#,
        )
        .unwrap();
    });
    vm.load_fivem(
        "mat.lua",
        r#"
        local f, r, u, p = GetEntityMatrix(1)
        local off = GetOffsetFromEntityGivenWorldCoords(1, 8, 23, 7)
        local function close(a, b) return math.abs(a - b) < 1e-5 end
        assert(close(f.x, -1) and close(f.y, 0) and close(f.z, 0))
        assert(close(r.x, 0) and close(r.y, 1) and close(r.z, 0))
        assert(close(u.x, 0) and close(u.y, 0) and close(u.z, 1))
        assert(close(p.x, 10) and close(p.y, 20) and close(p.z, 5))
        -- World (8, 23, 7) minus (10, 20, 5) = (-2, 3, 2); right=(0,1,0)->3, forward=(-1,0,0)->2, up=(0,0,1)->2
        assert(close(off.x, 3) and close(off.y, 2) and close(off.z, 2))
        "#,
    )
    .unwrap();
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
