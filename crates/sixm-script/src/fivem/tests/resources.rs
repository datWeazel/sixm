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
