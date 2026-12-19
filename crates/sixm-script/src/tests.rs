use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde_json::json;

use super::*;

fn vm() -> (Vm, Rc<RefCell<Vec<String>>>) {
    let printed = Rc::new(RefCell::new(Vec::new()));
    let p = printed.clone();
    (Vm::new("test", Limits { memory: 16 << 20, per_call: Duration::from_millis(200) }, move |l| p.borrow_mut().push(l)).unwrap(), printed)
}

#[test]
fn scripts_are_source_text() {
    let code = mlua::chunk::Compiler::new().compile("reached = 7").unwrap();
    let code = std::str::from_utf8(&code).unwrap().to_owned();
    let (vm, _) = vm();
    assert!(vm.lua().load(&code).set_mode(mlua::chunk::ChunkMode::Binary).into_function().is_ok(), "it is whole");
    assert!(vm.load("t", &code).is_err());
    assert!(vm.eval(&code).is_err());
    assert!(vm.load_fivem("t", &code).is_err());
    assert!(fivem::Manifest::read(&code).is_err());
    assert_eq!(vm.eval("return reached == nil").unwrap(), json!(true));
    // Its source runs as ever, also after a tab or with a comment first.
    for (i, source) in ["reached = 7", "\treached = 7", "-- note\nreached = 7", "--!strict\nreached = 7"].iter().enumerate() {
        vm.load(&i.to_string(), source).unwrap();
        assert_eq!(vm.eval("return reached").unwrap(), json!(7));
        vm.load("again", "reached = nil").unwrap();
    }
}

#[test]
fn the_sandbox_has_no_way_out() {
    let (vm, _) = vm();
    for gone in ["require", "loadstring", "getfenv", "setfenv", "io", "debug", "collectgarbage", "dofile", "load"] {
        assert_eq!(vm.eval(&format!("return {gone} == nil")).unwrap(), json!(true), "{gone} is out");
    }
    assert_eq!(vm.eval("return os.execute == nil and os.getenv == nil and os.remove == nil").unwrap(), json!(true));
    // The built-ins can't be changed (each resource's own globals can).
    assert!(vm.load("t", "string.format = nil").is_err(), "built-ins are read-only");
    vm.load("t", "mine = 5").unwrap();
    assert_eq!(vm.eval("return mine").unwrap(), json!(5));
}

#[test]
fn a_loop_that_never_ends_is_stopped() {
    let (vm, _) = vm();
    let e = vm.load("t", "while true do end").unwrap_err();
    assert!(e.contains("took longer"), "{e}");
    // The resource still works after.
    assert_eq!(vm.eval("return 1 + 1").unwrap(), json!(2));
    // Also inside an event handler.
    vm.load("t", "on('spin', function() while true do end end)").unwrap();
    let errors = vm.fire("spin", &[]);
    assert!(errors.len() == 1 && errors[0].contains("took longer"), "{errors:?}");
}

#[test]
fn memory_is_limited() {
    let (vm, _) = vm();
    let e = vm.load("t", "local t = {} for i = 1, 1e8 do t[i] = string.rep('x', 64) .. i end").unwrap_err();
    assert!(e.contains("memory"), "{e}");
}

#[test]
fn events_reach_every_handler() {
    let (vm, printed) = vm();
    vm.load(
        "t",
        "on('hello', function(a, b) print('one', a, b.x) end)
         on('hello', function() error('boom') end)
         on('hello', function(a) print('three', a) end)",
    )
    .unwrap();
    let errors = vm.fire("hello", &[json!("hi"), json!({"x": 3})]);
    assert_eq!(errors.len(), 1, "one failed: {errors:?}");
    assert!(errors[0].contains("boom"));
    assert_eq!(*printed.borrow(), vec!["[test] one hi 3", "[test] three hi"], "the others still ran");
    assert!(vm.fire("nobody", &[]).is_empty());
}

#[test]
fn net_events_carry_their_source_and_must_be_listened_for() {
    let (vm, printed) = vm();
    vm.load("t", "net.on('chat:message', function(src, text) print(src, text) end)").unwrap();
    assert!(vm.listens("chat:message"));
    assert!(!vm.listens("other"));
    assert!(vm.fire_net("chat:message", Some(7), &[json!("hey")]).is_empty());
    assert_eq!(*printed.borrow(), vec!["[test] 7 hey"]);
}

#[test]
fn null_is_nil_and_json_round_trips() {
    let (vm, _) = vm();
    vm.load("t", "on('n', function(a, b, c) seen = {a == nil, b, c == nil} end)").unwrap();
    vm.fire("n", &[json!(null), json!(2), json!(null)]);
    assert_eq!(vm.eval("return seen").unwrap(), json!([true, 2, true]));
    assert_eq!(vm.eval(r#"return json.decode(json.encode({a = {1, 2}, b = "x"}))"#).unwrap(), json!({"a": [1, 2], "b": "x"}));
}

#[test]
fn commands_run_with_their_arguments() {
    let (vm, printed) = vm();
    vm.load(
        "t",
        "register_command('Kick', function(src, args, raw) print(src, #args, args[1], raw) end, {help = 'kicks', restricted = true})
         register_command('me', function(src, args, raw) print('me', raw) end)",
    )
    .unwrap();
    assert_eq!(
        vm.command_info("kick"),
        Some(CommandInfo {
            name: "kick".into(),
            help: "kicks".into(),
            restricted: true,
            usage: String::new(),
            details: vec![],
            complete: vec![]
        })
    );
    assert_eq!(vm.commands().len(), 2);
    assert_eq!(vm.command("kick", 3, &["4".into(), "bye".into()], "kick 4 bye"), Some(Ok(())));
    assert_eq!(vm.command("nope", 0, &[], "nope"), None);
    assert_eq!(*printed.borrow(), vec!["[test] 3 2 4 kick 4 bye"]);
    assert!(vm.load("t", "register_command('two words', function() end)").is_err());
}

#[test]
fn a_command_says_how_it_is_typed_and_what_its_values_mean() {
    let (vm, _) = vm();
    vm.load(
        "t",
        "register_command('tp', function() end, {help = 'go', usage = '/tp [name]', details = {'name: a player', 'none: your waypoint'}})
         register_command('odd', function() end, {usage = 5, details = 'not a list'})
         register_command('mixed', function() end, {details = {'one', 2, 'three'}})",
    )
    .unwrap();
    let tp = vm.command_info("tp").unwrap();
    assert_eq!(
        (tp.usage.as_str(), tp.details),
        (
            "/tp [name]",
            vec![
                "name: a player".to_owned(),
                "none: your waypoint".to_owned()
            ]
        )
    );
    // A number is taken as text; any other wrong type is left out, not an error.
    let odd = vm.command_info("odd").unwrap();
    assert_eq!((odd.usage.as_str(), odd.details.len()), ("5", 0));
    assert_eq!(
        vm.command_info("mixed").unwrap().details,
        ["one", "2", "three"]
    );
    // Kept short.
    vm.load("long", "register_command('long', function() end, {usage = string.rep('x', 500), details = table.create(40, string.rep('y', 500))})").unwrap();
    let long = vm.command_info("long").unwrap();
    assert_eq!(
        (
            long.usage.chars().count(),
            long.details.len(),
            long.details[0].chars().count()
        ),
        (120, 12, 160)
    );
}

#[test]
fn a_command_lists_the_words_tab_offers_for_its_values() {
    let (vm, _) = vm();
    vm.load(
        "t",
        "register_command('weather', function() end, {complete = {{'rain', 'sunny'}, {'now'}}})
         register_command('blips', function() end, {complete = {'on', 'off'}})
         register_command('odd', function() end, {complete = {{'two words', '', 5, 'ok'}, 'not a list', {'fine'}}})
         register_command('bad', function() end, {complete = 'rain'})",
    )
    .unwrap();
    let words = |name: &str| vm.command_info(name).unwrap().complete;
    assert_eq!(words("weather"), [vec!["rain", "sunny"], vec!["now"]]);
    assert_eq!(
        words("blips"),
        [vec!["on", "off"]],
        "one list: the first value's"
    );
    // Only single words; a list that isn't one stands for no words there.
    assert_eq!(
        words("odd"),
        [vec!["ok".to_owned()], vec![], vec!["fine".to_owned()]]
    );
    assert!(words("bad").is_empty());
    vm.load(
        "long",
        "register_command('long', function() end, {complete = {table.create(200, 'w'), {string.rep('x', 40), 'y'}}})",
    )
    .unwrap();
    assert_eq!(
        words("long").iter().map(Vec::len).collect::<Vec<_>>(),
        [128, 1]
    );
}

#[test]
fn timers_fire_when_due() {
    let (vm, _) = vm();
    let started = Instant::now();
    vm.load(
        "t",
        "count = 0 once = 0
         local id
         id = set_interval(10, function() count = count + 1 if count == 3 then clear_timer(id) end end)
         set_timeout(0, function() once = once + 1 end)",
    )
    .unwrap();
    let count = || vm.eval("return count").unwrap().as_i64().unwrap();
    // As long as it takes: a busy machine may leave long gaps between ticks.
    let limit = Duration::from_secs(10);
    while count() < 3 {
        assert!(started.elapsed() < limit, "the interval fired {} times", count());
        assert!(vm.tick().is_empty());
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(started.elapsed() >= Duration::from_millis(20), "it waited between two runs");
    // Cleared: several more intervals pass without a run.
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(15));
        assert!(vm.tick().is_empty());
    }
    assert_eq!(count(), 3, "the interval ran until cleared");
    assert_eq!(vm.eval("return once").unwrap(), json!(1));
}

/// Script work under the time limit: not a pass or fail.
/// `cargo test --release -- --ignored --nocapture`.
#[test]
#[ignore]
fn the_time_limit_costs_little() {
    let (vm, _) = vm();
    vm.load("t", "function work() local n = 0 for i = 1, 1000000 do n += i % 7 end return n end
        local function f(x) return x + 1 end
        function calls() local n = 0 for i = 1, 1000000 do n = f(n) end return n end").unwrap();
    for name in ["work", "calls"] {
        let t = Instant::now();
        for _ in 0..5 {
            vm.eval(&format!("return {name}()")).unwrap();
        }
        println!("{name}: {:6.2} ms a run", t.elapsed().as_secs_f64() * 1e3 / 5.0);
    }
}

#[test]
fn hosts_add_functions() {
    let (vm, _) = vm();
    let got = Rc::new(RefCell::new(Vec::new()));
    let g = got.clone();
    vm.function("net", "emit", move |lua, (name, args): (String, Variadic<Value>)| {
        g.borrow_mut().push((name, to_json(lua, args)?));
        Ok(())
    })
    .unwrap();
    vm.load("t", "net.emit('chat:message', 'hi', nil, {1, 2})").unwrap();
    assert_eq!(*got.borrow(), vec![("chat:message".to_owned(), vec![json!("hi"), json!(null), json!([1, 2])])]);
    // net.on is still there beside the host's emit.
    assert_eq!(vm.eval("return type(net.on)").unwrap(), json!("function"));
}

/// What crosses into the host as JSON is walked first: the conversion itself recurses with no limit.
#[test]
fn a_value_too_deep_or_too_shared_is_not_turned_into_json() {
    let (vm, _) = vm();
    let nest = |levels: usize| format!("(function() local t = 1 for i = 1, {levels} do t = {{t}} end return t end)()");
    let written = |levels: usize| format!("{}1{}", "[".repeat(levels), "]".repeat(levels));
    // As deep as a page's messages may be.
    let deep = nest(32);
    let expected = written(32);
    assert_eq!(vm.eval(&format!("return json.encode({deep})")).unwrap(), json!(expected));
    // Deeper, or a table that holds itself: said, where before the process ended.
    let deeper = nest(64);
    let e = vm.eval(&format!("return json.encode({deeper})")).unwrap_err();
    assert!(e.contains("nested too deeply"), "{e}");
    assert!(vm.eval(&format!("return {deeper}")).unwrap_err().contains("nested too deeply"));
    vm.load("t", "ring = {} ring.self = ring").unwrap();
    assert!(vm.eval("return json.encode(ring)").unwrap_err().contains("nested too deeply"));
    // One table shared so often that writing it out in full has no end: twenty levels of two make
    // three million values, and none of it is deeper than the limit.
    vm.load("t", "shared = {1} for i = 1, 20 do shared = {shared, shared} end").unwrap();
    let e = vm.eval("return json.encode(shared)").unwrap_err();
    assert!(e.contains("too much"), "{e}");
    // Shared a few times is fine, as ever.
    assert_eq!(vm.eval("local p = {x = 1} return json.encode({p, p, p})").unwrap(), json!(r#"[{"x":1},{"x":1},{"x":1}]"#));
}

#[test]
fn resources_do_not_share_globals() {
    let (a, _) = vm();
    let (b, _) = vm();
    a.load("t", "shared = 1").unwrap();
    assert_eq!(b.eval("return shared").unwrap(), json!(null));
}

#[test]
fn a_handler_may_say_no() {
    let vm = Vm::new("t", Limits::SERVER, |_| {}).unwrap();
    assert!(!vm.handles("impact"));
    assert_eq!(vm.ask("impact", &[serde_json::json!(5)]), (true, vec![]), "no handler: yes");
    vm.load("t", "on('impact', function(n) return n < 10 end) on('impact', function() end)").unwrap();
    assert!(vm.handles("impact"));
    assert!(vm.ask("impact", &[serde_json::json!(5)]).0);
    assert!(!vm.ask("impact", &[serde_json::json!(50)]).0, "one false cancels");
    vm.load("u", "on('impact', function() error('oops') end)").unwrap();
    let (yes, errors) = vm.ask("impact", &[serde_json::json!(5)]);
    assert!(yes && errors.len() == 1, "an error doesn't cancel");
}

/// `refusal` is `ask` with the reason: the first handler that says no gives it.
#[test]
fn a_handler_may_say_no_and_why() {
    let (vm, _) = vm();
    let args = [json!(5), json!("hello"), json!(["a"])];
    assert_eq!(vm.refusal("command", &args), (None, vec![]), "no handler: goes on");
    vm.load("t", r#"
        seen = {}
        on('command', function(from, name, args) seen[#seen + 1] = name .. ':' .. args[1] if name == 'hello' then return false, 'not now' end end)
        on('command', function() seen[#seen + 1] = 'second' return false, 'later' end)
        on('command', function() return nil end)
        on('command', function() return true, 'text without a no' end)
    "#).unwrap();
    let (why, errors) = vm.refusal("command", &args);
    assert_eq!((why.as_deref(), errors.len()), (Some("not now"), 0), "the first reason");
    assert_eq!(vm.eval("return table.concat(seen, ',')").unwrap(), json!("hello:a,second"), "every handler is asked");
    // Not a refusal: another name, so only the second handler says no.
    let (why, _) = vm.refusal("command", &[json!(5), json!("other"), json!(["a"])]);
    assert_eq!(why.as_deref(), Some("later"));
}

#[test]
fn a_refusal_without_text_is_still_a_refusal() {
    let (vm, _) = vm();
    vm.load("t", "on('e', function() return false end)").unwrap();
    assert_eq!(vm.refusal("e", &[]).0.as_deref(), Some(""));
    for (i, ret) in ["false, 7", "false, nil", "false, {}", "false, true"].iter().enumerate() {
        vm.load(&format!("u{i}"), &format!("on('f{i}', function() return {ret} end)")).unwrap();
        assert_eq!(vm.refusal(&format!("f{i}"), &[]).0.as_deref(), Some(""), "{ret}");
    }
    // Only `false` is no: nil, 0, "" and a missing return all go on.
    for (i, ret) in ["nil", "0", "''", "true"].iter().enumerate() {
        vm.load(&format!("v{i}"), &format!("on('g{i}', function() return {ret} end)")).unwrap();
        assert_eq!(vm.refusal(&format!("g{i}"), &[]).0, None, "{ret}");
    }
    vm.load("w", "on('h', function() end)").unwrap();
    assert_eq!(vm.refusal("h", &[]).0, None);
}

#[test]
fn a_handler_that_fails_or_never_ends_does_not_refuse() {
    let (vm, _) = vm();
    vm.load("t", "on('e', function() error('oops') end)").unwrap();
    let (why, errors) = vm.refusal("e", &[]);
    assert!(why.is_none() && errors.len() == 1 && errors[0].contains("oops"), "{why:?} {errors:?}");
    vm.load("u", "on('s', function() while true do end end)").unwrap();
    let (why, errors) = vm.refusal("s", &[]);
    assert!(why.is_none() && errors.len() == 1 && errors[0].contains("took longer"), "{why:?} {errors:?}");
    // A no said before it stays a no, and the resource works after.
    vm.load("v", "on('t', function() return false, 'stop' end) on('t', function() while true do end end)").unwrap();
    let (why, errors) = vm.refusal("t", &[]);
    assert_eq!(why.as_deref(), Some("stop"));
    assert!(errors.len() == 1 && errors[0].contains("took longer"), "{errors:?}");
    assert_eq!(vm.eval("return 1 + 1").unwrap(), json!(2));
}

/// Every script in the repository is source text that loads.
#[test]
fn every_script_we_ship_loads() {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for f in std::fs::read_dir(dir).unwrap().flatten() {
            let path = f.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "luau" || e == "lua") {
                out.push(path);
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut all = Vec::new();
    for dir in ["apps/sixm-server/resources", "examples"] {
        walk(&root.join(dir), &mut all);
    }
    assert!(all.len() > 20, "{}", all.len());
    let (vm, _) = vm();
    for path in all {
        let source = std::fs::read_to_string(&path).unwrap();
        let source = if path.extension().is_some_and(|e| e == "lua") { fivem::translate(&source).0 } else { source };
        if let Err(e) = text(vm.lua(), &source).into_function() {
            panic!("{}: {e}", path.display());
        }
    }
}

// Calls between resources: `provide` and `call`.

fn quick() -> Limits {
    Limits {
        memory: 16 << 20,
        per_call: Duration::from_millis(200),
    }
}

/// A resource as a host makes it: joined to the side's `Calls` when it is made.
fn resource(calls: &Calls, name: &str, limits: Limits) -> Rc<Vm> {
    let vm = Vm::new(name, limits, |_| {}).unwrap();
    vm.join(calls);
    Rc::new(vm)
}

/// Two running resources: `bank` and `shop`.
fn bank_and_shop(bank_limits: Limits, shop_limits: Limits) -> (Calls, Rc<Vm>, Rc<Vm>) {
    let calls = Calls::default();
    let (bank, shop) = (
        resource(&calls, "bank", bank_limits),
        resource(&calls, "shop", shop_limits),
    );
    calls.publish(&bank);
    calls.publish(&shop);
    (calls, bank, shop)
}

/// What `call(...)` in `vm` says when it fails: `[true, why]`; the text.
fn refused(vm: &Vm, call: &str) -> String {
    let said = vm
        .eval(&format!("local r, why = {call} return {{ r == nil, why }}"))
        .unwrap();
    assert_eq!(said[0], json!(true), "{call} was not refused: {said}");
    said[1].as_str().unwrap().to_owned()
}

#[test]
fn a_resource_calls_what_another_provides() {
    let (_calls, bank, shop) = bank_and_shop(quick(), quick());
    bank.load(
        "t",
        "local cash = { ann = 40 }
         provide('balance', function(who) return cash[who], who end)
         provide('nothing', function() end)
         provide('echo', function(...) return ... end)",
    )
    .unwrap();
    // The function's results come back, all of them.
    assert_eq!(
        shop.eval("return { call('bank', 'balance', 'ann') }")
            .unwrap(),
        json!([40, "ann"])
    );
    assert_eq!(
        shop.eval("return select('#', call('bank', 'nothing'))")
            .unwrap(),
        json!(0)
    );
    // Values cross as JSON: tables are copies, null is nil.
    assert_eq!(
        shop.eval("return (call('bank', 'echo', { a = { 1, 2 }, b = 'x' }))")
            .unwrap(),
        json!({"a": [1, 2], "b": "x"})
    );
    shop.load(
        "t",
        "local t = { n = 1 } local back = call('bank', 'echo', t) back.n = 2 same = t.n == 1",
    )
    .unwrap();
    assert_eq!(shop.eval("return same").unwrap(), json!(true));
    // Either way round, and a resource may call itself once it is running.
    shop.load(
        "t",
        "provide('hello', function(who) return 'hello ' .. who end)",
    )
    .unwrap();
    assert_eq!(
        bank.eval("return call('shop', 'hello', 'bank')").unwrap(),
        json!("hello bank")
    );
    assert_eq!(
        shop.eval("return call('shop', 'hello', 'me')").unwrap(),
        json!("hello me")
    );
}

#[test]
fn a_call_that_cannot_be_answered_says_why() {
    let calls = Calls::default();
    let bank = resource(&calls, "bank", quick());
    let shop = resource(&calls, "shop", quick());
    let late = resource(&calls, "late", quick());
    late.load("t", "provide('hi', function() return 1 end)")
        .unwrap();
    bank.load(
        "t",
        "provide('boom', function() error('no money') end)
         provide('long', function() error(string.rep('x', 5000)) end)
         provide('ok', function() return 1 end)
         provide('waits', function() coroutine.yield() return 1 end)",
    )
    .unwrap();
    calls.publish(&bank);
    calls.publish(&shop);

    assert_eq!(
        refused(&shop, "call('ghost', 'ok')"),
        "ghost is not running"
    );
    // A resource that has not started well is not published: nothing reaches it.
    assert_eq!(refused(&shop, "call('late', 'hi')"), "late is not running");
    assert_eq!(
        refused(&shop, "call('bank', 'missing')"),
        "bank provides no missing"
    );
    let boom = refused(&shop, "call('bank', 'boom')");
    assert!(
        boom.starts_with("bank.boom: ") && boom.contains("no money") && !boom.contains('\n'),
        "{boom}"
    );
    // A provided function can't wait: said in words a script author can act on.
    assert_eq!(
        refused(&shop, "call('bank', 'waits')"),
        "bank.waits: a provided function can't wait (Wait, an await or any yield)"
    );
    // The same when the caller itself runs in a coroutine (a FiveM thread).
    assert_eq!(
        shop.eval(
            "local co = coroutine.create(function() return call('bank', 'waits') end)
             local _, r, why = coroutine.resume(co) return { r == nil, why }"
        )
        .unwrap(),
        json!([true, "bank.waits: a provided function can't wait (Wait, an await or any yield)"])
    );
    assert!(
        refused(&shop, "call('bank', 'long')").len() < 300,
        "an error's text is cut"
    );
    let name = "n".repeat(5000);
    assert!(
        refused(&shop, &format!("call('bank', '{name}')")).len() < 300,
        "so is a name's"
    );
    // The caller is not stopped, and nothing is left to report.
    assert_eq!(shop.eval("return 1 + 1").unwrap(), json!(2));
    assert!(shop.take_errors().is_empty() && bank.take_errors().is_empty());

    // Once it is published it answers; once it is withdrawn (stopped) it does not.
    calls.publish(&late);
    assert_eq!(shop.eval("return call('late', 'hi')").unwrap(), json!(1));
    calls.withdraw("late");
    assert_eq!(refused(&shop, "call('late', 'hi')"), "late is not running");
    // A resource that is gone without being withdrawn is not called either.
    calls.publish(&late);
    drop(late);
    assert_eq!(refused(&shop, "call('late', 'hi')"), "late is not running");
    // A restart takes the place of the one before it.
    let again = resource(&calls, "bank", quick());
    again
        .load("t", "provide('ok', function() return 2 end)")
        .unwrap();
    calls.publish(&again);
    assert_eq!(shop.eval("return call('bank', 'ok')").unwrap(), json!(2));
    drop(bank);
    assert_eq!(shop.eval("return call('bank', 'ok')").unwrap(), json!(2));
}

#[test]
fn only_what_is_data_crosses() {
    let (_calls, bank, shop) = bank_and_shop(quick(), quick());
    bank.load(
        "t",
        "provide('echo', function(...) return ... end)
         provide('gives_function', function() return function() end end)
         provide('gives_loop', function() local t = {} t.t = t return t end)",
    )
    .unwrap();
    for (what, setup) in [
        ("a function", "local v = function() end"),
        ("a coroutine", "local v = coroutine.create(function() end)"),
        ("a table that holds itself", "local v = {} v.v = v"),
        ("a buffer", "local v = buffer.create(4)"),
    ] {
        let why = refused(
            &shop,
            &format!("(function() {setup} return call('bank', 'echo', v) end)()"),
        );
        assert!(why.contains("can't be passed"), "{what}: {why}");
        // Nor inside a table.
        let why = refused(
            &shop,
            &format!(
                "(function() {setup} return call('bank', 'echo', {{ list = {{ v }} }}) end)()"
            ),
        );
        assert!(why.contains("can't be passed"), "{what} in a table: {why}");
    }
    // What the callee answers is held to the same.
    assert!(refused(&shop, "call('bank', 'gives_function')").starts_with("bank.gives_function: "));
    assert!(refused(&shop, "call('bank', 'gives_loop')").starts_with("bank.gives_loop: "));
    // Both go on working after the refusals.
    assert_eq!(
        shop.eval("return call('bank', 'echo', 7)").unwrap(),
        json!(7)
    );
}

#[test]
fn what_a_resource_may_provide_is_limited() {
    let (_calls, bank, shop) = bank_and_shop(quick(), quick());
    for bad in [
        "''",
        "string.rep('n', 65)",
        "'two words'",
        "'tab\\there'",
        "'line\\nbreak'",
    ] {
        let e = bank
            .load("t", &format!("provide({bad}, function() end)"))
            .unwrap_err();
        assert!(
            e.contains("a provided name is 1 to 64 characters"),
            "{bad}: {e}"
        );
    }
    let e = bank.load("t", "provide('x', 5)").unwrap_err();
    assert!(e.contains("to function"), "a function is needed: {e}");
    bank.load("t", "provide(string.rep('n', 64), function() end)")
        .unwrap();
    // 256 names, no more. The 64-character one above is the first.
    bank.load(
        "t",
        "for i = 2, 256 do provide('f' .. i, function() return i end) end",
    )
    .unwrap();
    let e = bank
        .load("t", "provide('one_more', function() end)")
        .unwrap_err();
    assert!(e.contains("at most 256"), "{e}");
    // A name given again takes the new function, also when the resource is full.
    assert_eq!(shop.eval("return call('bank', 'f2')").unwrap(), json!(2));
    bank.load("t", "provide('f2', function() return 'new' end)")
        .unwrap();
    assert_eq!(
        shop.eval("return call('bank', 'f2')").unwrap(),
        json!("new")
    );
}

#[test]
fn a_provided_function_can_call_back_but_only_so_deep() {
    let (calls, a, b) = bank_and_shop(quick(), quick());
    // `a` is `bank` and `b` is `shop`: each hands the count on to the other.
    a.load("t", "provide('ping', function(n) if n == 0 then return 'done' end return call('shop', 'pong', n - 1) end)").unwrap();
    b.load(
        "t",
        "provide('pong', function(n) return call('bank', 'ping', n) end)",
    )
    .unwrap();
    // a -> b -> a -> b -> ...: exactly 8 calls waiting on each other.
    assert_eq!(
        a.eval("return call('shop', 'pong', 3)").unwrap(),
        json!("done")
    );
    // One more is refused, at the call that would be the ninth, and the answer comes back up.
    let why = refused(&a, "call('shop', 'pong', 4)");
    assert!(
        why.contains("nested too deeply") && why.contains("at most 8"),
        "{why}"
    );
    // From the other side the same chain is one call shorter at the top: the ninth is refused
    // here too, so a cap of 9 would not pass, while `ping 3` (exactly 8) still does.
    let why = refused(&b, "call('bank', 'ping', 4)");
    assert!(why.contains("nested too deeply"), "{why}");
    assert_eq!(
        b.eval("return call('bank', 'ping', 3)").unwrap(),
        json!("done")
    );
    assert_eq!(calls.0.depth.get(), 0, "every call gave its place back");
    // The chain can go again, and the count was not left raised by the refusal or by an error.
    assert_eq!(
        a.eval("return call('shop', 'pong', 3)").unwrap(),
        json!("done")
    );
    a.load(
        "t",
        "provide('fail', function() call('shop', 'pong', 2) error('late') end)",
    )
    .unwrap();
    assert!(refused(&b, "call('bank', 'fail')").contains("late"));
    assert_eq!(calls.0.depth.get(), 0);
    assert_eq!(
        a.eval("return call('shop', 'pong', 3)").unwrap(),
        json!("done")
    );
}

#[test]
fn the_callee_runs_on_the_callers_time_if_that_is_less() {
    // The caller has 100 ms, the callee 3 s: the callee stops when the caller's time does.
    let (_calls, bank, shop) = bank_and_shop(
        Limits {
            memory: 16 << 20,
            per_call: Duration::from_secs(3),
        },
        Limits {
            memory: 16 << 20,
            per_call: Duration::from_millis(100),
        },
    );
    bank.load("t", "provide('spin', function() while true do end end) provide('quick', function() return 1 end)").unwrap();
    let start = Instant::now();
    let e = shop.eval("return call('bank', 'spin')").unwrap_err();
    assert!(
        e.contains("took longer than 100 ms"),
        "the caller is out of time too: {e}"
    );
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "the callee did not get its own 3 s: {:?}",
        start.elapsed()
    );
    // Each has its time back for the next call, and neither is left with the limit raised.
    assert!(bank.deadline.get().is_none() && shop.deadline.get().is_none());
    assert_eq!(shop.eval("return call('bank', 'quick')").unwrap(), json!(1));

    // The callee's own limit is not extended by a caller that has more: 3 s for the caller, 50 ms for the callee.
    let (_calls, bank, shop) = bank_and_shop(
        Limits {
            memory: 16 << 20,
            per_call: Duration::from_millis(50),
        },
        Limits {
            memory: 16 << 20,
            per_call: Duration::from_secs(3),
        },
    );
    bank.load("t", "provide('spin', function() while true do end end)")
        .unwrap();
    let start = Instant::now();
    let why = refused(&shop, "call('bank', 'spin')");
    assert!(why.contains("took longer than 50 ms"), "{why}");
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    );
    // The caller's time was not touched: it goes on.
    assert_eq!(shop.eval("return 1").unwrap(), json!(1));
    assert!(bank.deadline.get().is_none());
}

#[test]
fn a_script_that_calls_every_frame_for_hours_costs_nothing_that_stays() {
    let big = Limits {
        memory: 16 << 20,
        per_call: Duration::from_secs(5),
    };
    let (calls, bank, shop) = bank_and_shop(big, big);
    bank.load(
        "t",
        "provide('add', function(a, b) return a + b end)
         provide('boom', function() error('no') end)
         provide('list', function() local t = {} for i = 1, 50 do t[i] = { n = i, s = 'x' } end return t end)",
    )
    .unwrap();
    // One frame: answered calls, refused calls, a call that errors, big values, and a script that provides again.
    shop.load(
        "t",
        "function frame(i)
             call('bank', 'add', i, 1)
             call('bank', 'list')
             call('bank', 'boom')
             call('bank', 'missing')
             call('ghost', 'x')
             call('bank', 'add', function() end, 1)
             provide('tick', function() return i end)
         end
         function frames(n) for i = 1, n do frame(i) end end",
    )
    .unwrap();
    let run = |n: u32| shop.eval(&format!("frames({n}) return true")).unwrap();
    for _ in 0..2 {
        run(500);
    }
    let (shop_before, bank_before) = (shop.memory(), bank.memory());
    // 60 000 calls more: a leak of even 100 bytes in each would show.
    for _ in 0..20 {
        run(500);
    }
    let (shop_after, bank_after) = (shop.memory(), bank.memory());
    let grew = |before: usize, after: usize| after.saturating_sub(before);
    assert!(
        grew(shop_before, shop_after) < 256 << 10,
        "the caller grew by {} bytes",
        grew(shop_before, shop_after)
    );
    assert!(
        grew(bank_before, bank_after) < 256 << 10,
        "the callee grew by {} bytes",
        grew(bank_before, bank_after)
    );
    // No error was queued for the host to carry, no place was left taken, no entry was added.
    assert!(shop.take_errors().is_empty() && bank.take_errors().is_empty());
    assert_eq!(calls.0.depth.get(), 0);
    assert_eq!(calls.0.running.borrow().len(), 2);
    assert_eq!(
        shop.provided.clone().pairs::<Value, Value>().count(),
        1,
        "providing a name again is one name"
    );
}

#[test]
fn a_call_passes_a_bounded_amount_each_way() {
    let (_calls, bank, shop) = bank_and_shop(quick(), quick());
    bank.load(
        "t",
        "provide('echo', function(t) return t end)
         provide('grow', function(n) local t = {} for i = 1, n do t[i] = i end return t end)",
    )
    .unwrap();
    // A table counts one and each value in it one: 4095 numbers is 4096.
    assert_eq!(
        shop.eval("local t = {} for i = 1, 4095 do t[i] = i end return #call('bank', 'echo', t)")
            .unwrap(),
        json!(4095)
    );
    let why = refused(
        &shop,
        "(function() local t = {} for i = 1, 4096 do t[i] = i end return call('bank', 'echo', t) end)()",
    );
    assert!(
        why.contains("can't be passed") && why.contains("at most 4096 values"),
        "{why}"
    );
    // Together, not each: two tables of 2048 are too many.
    let why = refused(
        &shop,
        "(function() local t = {} for i = 1, 2048 do t[i] = i end return call('bank', 'echo', t, t) end)()",
    );
    assert!(why.contains("at most 4096 values"), "{why}");
    // The same going back.
    assert_eq!(
        shop.eval("return #call('bank', 'grow', 4095)").unwrap(),
        json!(4095)
    );
    let why = refused(&shop, "call('bank', 'grow', 4096)");
    assert!(
        why.starts_with("bank.grow: ") && why.contains("at most 4096 values"),
        "{why}"
    );
    // A table that holds the same table many times is counted each time.
    let why = refused(
        &shop,
        "(function() local one = { 1, 2, 3 } local t = {} for i = 1, 2000 do t[i] = one end return call('bank', 'echo', t) end)()",
    );
    assert!(why.contains("at most 4096 values"), "{why}");
    assert_eq!(
        shop.eval("return call('bank', 'echo', 1)").unwrap(),
        json!(1)
    );
}

#[test]
fn too_many_timers_at_once_are_refused_until_some_are_gone() {
    let (vm, _) = vm();
    // As many as a busy page may want.
    vm.load(
        "t",
        "for i = 1, 1024 do set_timeout(60000, function() end) end",
    )
    .unwrap();
    // One more is refused, and says why.
    let e = vm
        .eval("return set_timeout(60000, function() end)")
        .unwrap_err();
    assert!(e.contains("too many timers at once (1024)"), "{e}");
    // One cleared opens room for one more.
    vm.eval("clear_timer(1)").unwrap();
    assert_eq!(
        vm.eval("return set_timeout(0, function() end)").unwrap(),
        json!(1025)
    );
    // Clearing one that is not there opens nothing.
    vm.eval("clear_timer(1)").unwrap();
    assert!(vm.eval("return set_interval(10, function() end)").is_err());
    // One that ran frees its place too.
    assert!(vm.tick().is_empty());
    assert_eq!(
        vm.eval("return set_interval(10, function() end)").unwrap(),
        json!(1026)
    );
    // An interval keeps its place until it is cleared.
    assert!(vm.tick().is_empty());
    assert!(vm.eval("return set_timeout(0, function() end)").is_err());
    vm.eval("clear_timer(1026)").unwrap();
    assert_eq!(
        vm.eval("return set_timeout(0, function() end)").unwrap(),
        json!(1027)
    );
}

/// So a resource may give a newer function's extra argument to an older game.
#[test]
fn a_function_ignores_arguments_it_does_not_know() {
    let (vm, _) = vm();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let s = seen.clone();
    vm.function("teleport", "to", move |_, (x, ground): (f32, Option<bool>)| {
        s.borrow_mut().push((x, ground));
        Ok(())
    })
    .unwrap();
    vm.load("t", "teleport.to(1, true, {direct = true}) teleport.to(2)")
        .unwrap();
    assert_eq!(*seen.borrow(), vec![(1.0, Some(true)), (2.0, None)]);
}
