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
fn cfx_words_become_luau_and_lines_stay() {
    assert_eq!(joaat("adder"), -1_216_765_807);
    let (out, _) = translate("local a <const> = `adder` -- `x`\nlocal s = 'a `b`' .. [[ `c`\n ]]\nif a <b then end");
    assert_eq!(out, "local a  = (-1216765807) -- `x`\nlocal s = 'a `b`' .. [[ `c`\n ]]\nif a <b then end");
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
