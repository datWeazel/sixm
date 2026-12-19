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

#[test]
fn a_caught_time_limit_gives_no_more_time() {
    let vm = Vm::new("r", Limits { memory: 8 << 20, per_call: Duration::from_millis(30) }, |_| {}).unwrap();
    let start = Instant::now();
    assert!(vm.load("t", "while true do pcall(function() while true do end end) end").is_err());
    assert!(start.elapsed() < Duration::from_secs(2));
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
fn flush_resource_kvp_is_callable_after_nosync_writes() {
    let store: std::rc::Rc<std::cell::RefCell<std::collections::HashMap<String, String>>> = Default::default();
    let s1 = store.clone();
    let s2 = store.clone();
    let (vm, _) = vm_with("kvp", true, &Info::default(), None, move |vm, _| {
        let s1 = s1.clone();
        let s2 = s2.clone();
        vm.function("__fivem", "kvp_set", move |_, (k, v): (String, Option<String>)| {
            if let Some(v) = v { s1.borrow_mut().insert(k, v); } else { s1.borrow_mut().remove(&k); }
            Ok(())
        }).unwrap();
        vm.function("__fivem", "kvp_get", move |_, k: String| {
            Ok(s2.borrow().get(&k).cloned())
        }).unwrap();
    });
    vm.load_fivem(
        "kvp.lua",
        r#"
        SetResourceKvpNoSync("k", "v")
        FlushResourceKvp()
        GOT = GetResourceKvpString("k")
        "#,
    )
    .unwrap();
    assert_eq!(vm.eval("return GOT").unwrap(), json!("v"));
}
