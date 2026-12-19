//! Web requests: `PerformHttpRequest` over the host's `http.request`.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{Value, Variadic};
use serde_json::json;

use super::super::*;
use super::helpers::*;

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
