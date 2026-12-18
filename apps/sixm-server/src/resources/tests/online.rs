//! Optional, non-shipped economy fixture, using only a scratch copy and a loopback test client.
use super::*;

#[test]
fn optional_online_fixture() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("optional/online");
    let base = std::env::temp_dir().join(format!("sixm-online-{}-{}", std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    let root = base.join("resources");
    let online = root.join("online");
    std::fs::create_dir_all(&online).unwrap();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let entry = entry.unwrap();
        if matches!(entry.path().extension().and_then(|s| s.to_str()), Some("toml" | "luau")) {
            std::fs::copy(entry.path(), online.join(entry.file_name())).unwrap();
        }
    }
    // The rank bar's page (ui/) is listed in resource.toml, so it has to be there.
    let ui = online.join("ui");
    std::fs::create_dir_all(&ui).unwrap();
    for entry in std::fs::read_dir(dir.join("ui")).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), ui.join(entry.file_name())).unwrap();
    }
    let key = base.join("player.key");
    let owner = Identity::load_or_create(&key).unwrap().public_hex();
    let legacy = json!({"legacy_count":1,"legacy_id":"fixture","legacy:1":{
        "owner":owner, "cash":41000,"xp":10,"daily":{
            "day":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()/86400,
            "done":{"1":true,"2":true,"3":true}},
        "cars":[{"model":"9132b1fa6b156c7c","name":"emerus","paid":35000,"looks":{"paint":42}}]
    }});
    std::fs::write(online.join("store.json"), legacy.to_string()).unwrap();
    let racer = root.join("racer");
    std::fs::create_dir_all(&racer).unwrap();
    std::fs::write(racer.join("resource.toml"), "server_scripts = [\"server.luau\"]\n").unwrap();
    std::fs::write(racer.join("server.luau"), r#"
        register_command("fixture", function(_, args)
            local id = tonumber(args[1])
            emit("race:finished", id, 1, 1, "solo", "a")
            for i=1,2 do emit("race:finished", id, 2, 3, "airport", "b") end
            emit("sprint:finished", id, 1, 1, 300, "c")
            emit("sprint:finished", id, 1, 1, 300, "c")
            -- 3 kills: claimed $250+150 and 200+150 XP, survived $500+150 and
            -- 300+150 XP; 210 XP + 800 reaches level 2, which pays $200.
            emit("bounty:claimed", id, 3)
            emit("bounty:survived", id, 3)
        end)
    "#).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    for round in 0..2 {
        let options = ServerOptions { bind:"127.0.0.1:0".parse().unwrap(), max_players:8, ..Default::default() };
        let server = rt.block_on(start(options, |_| {})).unwrap();
        let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let l = lines.clone();
        let r = Resources::configured(crate::database::Engine::new(base.join("data"), Default::default()),
            Default::default(), &server, root.clone(), Admins::default(), Default::default(), true, move |s| l.lock().unwrap().push(s));
        let c = Client::connect(&server.addr.to_string(), "racer", Identity::load_or_create(&key).unwrap()).unwrap();
        until("joined", || c.view().id.is_some());
        let await_cash = |expected: i64| {
            let end = Instant::now() + Duration::from_secs(10);
            loop {
                for ev in c.events() {
                    if let Event::Script { name, args, .. } = ev {
                        if name == "wallet:balance" && args[0].as_f64() == Some(expected as f64) { return; }
                    }
                }
                assert!(Instant::now() < end, "missing {expected}: {}", lines.lock().unwrap().join("\n"));
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        c.emit("online:hello", vec![]);
        if round == 0 {
            await_cash(41000);
            c.emit("wallet:spent", vec![json!(10), json!("shop")]);
            await_cash(40990);
            c.emit("wallet:spent", vec![json!(-5), json!("invalid")]);
            r.console(&format!("fixture {}", c.view().id.unwrap()));
            await_cash(42540);
        } else {
            await_cash(42540);
        }
        c.close();
        drop((r, server));
        let conn = rusqlite::Connection::open(base.join("data/db/online.db")).unwrap();
        let row: (i64,i64) = conn.query_row("SELECT cash,xp FROM wallets WHERE owner=?", [&owner],
            |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
        assert_eq!(row,(42540,1010));
        let looks: String = conn.query_row("SELECT looks FROM cars WHERE owner=?", [&owner], |r| r.get(0)).unwrap();
        assert_eq!(serde_json::from_str::<serde_json::Value>(&looks).unwrap()["paint"], 42);
    }
    // The resource worker and SQLite close asynchronously, and on Windows the
    // database file can stay open until the process ends: best effort, as the
    // other scratch tests do.
    let until = Instant::now() + Duration::from_secs(10);
    while std::fs::remove_dir_all(&base).is_err() && base.exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn online_is_off_unless_the_server_lists_it() {
    // Only the exact lowercase name, and only when listed.
    assert!(!enabled("online", false));
    assert!(enabled("online", true));
    assert!(!enabled("Online", true) && !enabled("ONLINE", false));
    assert!(enabled("chat", false) && enabled("onlinefoo", false));
    // A folder left from an earlier `optional = ["online"]` is not even checked
    // when the server no longer lists it: a broken manifest there says nothing.
    let root = std::env::temp_dir().join(format!("sixm-online-off-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("online")).unwrap();
    std::fs::write(root.join("online/resource.toml"), "not = [valid").unwrap();
    assert!(check_declarations(&root, false).is_empty(), "{:?}", check_declarations(&root, false));
    assert!(!check_declarations(&root, true).is_empty());
    let _ = std::fs::remove_dir_all(&root);
}
