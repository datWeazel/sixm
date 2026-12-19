//! Workers own SQLite handles. The script thread owns all VM references.
use mlua::Function;
use mlua::Table;
use mlua::Value;
use rusqlite::Connection;
use rusqlite::hooks::AuthAction as Action;
use rusqlite::hooks::AuthContext;
use rusqlite::hooks::Authorization;
use rusqlite::types::Value as SqlValue;
use sixm_script::Vm;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::Duration;
use std::time::Instant;
type DatabaseResult<T> = Result<T, String>;
mod translate;
mod typed;
mod owner;
mod dump;
mod dump_ddl;
mod maintenance;
mod store;
mod pg;
mod pg_sql;
use typed::Cell;
use typed::Declared;
include!("settings.rs");
include!("sql.rs");
include!("worker.rs");
include!("script.rs");
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_and_groups() {
        let mut c = Settings::default();
        assert!(c.file("../a").is_err());
        assert_ne!(c.file("a"), c.file("b"));
        c.groups
            .insert("group".into(), vec!["a".into(), "b".into()]);
        assert_eq!(c.file("a"), c.file("b"));
        assert_ne!(c.file("a"), c.file("group"));
    }
    #[test]
    fn closed_engine_seals_new_calls() {
        let db = Engine::new(PathBuf::new(), Settings::default());
        let (tx, rx) = mpsc::channel();
        db.settle(tx);
        assert!(db.closing.load(Ordering::Acquire));
        assert!(rx.recv_timeout(Duration::from_secs(2)).is_ok());
    }
    #[test]
    fn ordinary_sql_is_bounded() {
        let mut d = Connection::open_in_memory().unwrap();
        harden(&d).unwrap();
        d.authorizer(Some(authorize)).unwrap();
        let q = |s: &str, kind: &str| {
            execute(
                &d,
                &Settings {
                    rows: 1,
                    ..Default::default()
                },
                &query(kind, s.into(), None, &Settings::default()).unwrap(),
                false,
            )
        };
        q(
            "create table notes(id integer primary key, body text)",
            "run",
        )
        .unwrap();
        assert!(q("insert into notes values(1,'x'); delete from notes", "run").is_err());
        q("insert into notes values(1,'x')", "insert").unwrap();
        assert!(q("select * from notes union all select * from notes", "all").is_err());
        assert!(q("SELECT 1,2 WHERE 0", "scalar").is_err());
        assert!(q("SELECT 1 AS x,2 AS x WHERE 0", "all").is_err());
        assert!(q("pragma writable_schema=on", "run").is_err());
        assert!(q("select load_extension(NULL)", "scalar").is_err());
        assert!(q("begin", "run").is_err());
        assert!(matches!(
            q("select sum(id) from notes", "scalar"),
            Ok(Answer::Scalar(Cell::Plain(SqlValue::Integer(1))))
        ));
        // Neither takes an ordinary column: SQLite asks for these without a database.
        for sql in ["select count(*) from notes", "select id from notes", "select 1 from main.notes"] {
            assert!(matches!(
                q(sql, "scalar"),
                Ok(Answer::Scalar(Cell::Plain(SqlValue::Integer(1))))
            ), "{sql}");
        }
    }
}

#[cfg(test)]
mod transaction_tests {
    use super::*;
    #[test]
    fn mysql_names_installed() {
        let vm = Vm::new("garage", sixm_script::Limits::SERVER, |_| {}).unwrap();
        let db = Engine::new(PathBuf::new(), Settings::default());
        let _s = db.bind(&vm).unwrap();
        vm.load("mysql", include_str!("../mysql.luau")).unwrap();
        vm.load("probe","assert(MySQL.Async.fetchAll and MySQL.Sync.insert and MySQL.query.await); local calls=0; MySQL.transaction(false,function(ok) assert(ok==false); calls+=1 end); assert(calls==1)").unwrap();
    }
    #[test]
    fn invalid_batch_rejected_before_execution() {
        let lua = mlua::Lua::new();
        for s in [
            "{}",
            "{true}",
            "{[2]='DELETE FROM t'}",
            "{{query='UPDATE t SET x=1'},false}",
        ] {
            let list = lua.load(format!("return {s}")).eval::<Value>().unwrap();
            assert!(transaction(list, &Settings::default()).is_err());
        }
    }
}
#[cfg(test)]
mod regression {
    use super::*;
    use std::fs;

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "sixm-db-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn owner_fifo_backup_restore_and_atomic_import() {
        let tmp = Scratch::new();
        let engine = Engine::new(tmp.0.clone(), Settings::default());
        let command = engine.owner_console();
        let owner = |line:&str| {
            let reply=command(line);
            if reply.contains("queued"){barrier(&engine,"x.db");}
            reply
        };
        for invalid in ["db backup ../x", "db restore x ../a.db", "db import x ../a.sql", "db import x con.sql"] {
            assert!(!owner(invalid).contains("queued"));
        }
        let path = tmp.0.join("import");
        fs::create_dir(&path).unwrap();
        fs::write(path.join("a.sql"), "CREATE TABLE t(v VARCHAR(20)); INSERT INTO t VALUES ('a;b');").unwrap();
        let count = |n| assert!(matches!(read(&engine,"x","SELECT count(*) FROM t"),
            Ok(Answer::Scalar(Cell::Plain(SqlValue::Integer(i)))) if i == n));
        assert!(owner("db import x a.sql").contains("queued"));
        count(1);
        let dir = tmp.0.join("backups/x.db");
        let reader=Connection::open(tmp.0.join("db/x.db")).unwrap();
        reader.execute_batch("BEGIN;SELECT * FROM t;").unwrap();
        assert!(submit(&engine,"x",&[("run","UPDATE t SET v='wal'")]).recv().unwrap().is_ok());
        assert!(owner("db backup x").contains("queued"));
        count(1);
        let find = |p:&str| fs::read_dir(&dir).unwrap().map(|e|e.unwrap().file_name().into_string().unwrap()).find(|n|n.starts_with(p)).unwrap();
        drop(reader);
        let saved = find("manual-");
        let snapshot=Connection::open(dir.join(&saved)).unwrap();
        assert_eq!(snapshot.query_row("SELECT v FROM t",[],|r|r.get::<_,String>(0)).unwrap(),"wal");
        drop(snapshot);
        fs::write(dir.join("manual-1.db"),vec![9u8;1024]).unwrap();
        assert!(owner("db restore x manual-1.db").contains("queued"));
        count(1);
        fs::write(path.join("a.sql"), "INSERT INTO t VALUES ('x');INSERT INTO missing VALUES (1);").unwrap();
        assert!(owner("db import x a.sql").contains("queued"));
        count(1);
        assert!(submit(&engine,"x",&[("run","INSERT INTO t VALUES ('ok')")]).recv().unwrap().is_ok());
        count(2);
        assert!(owner(&format!("db restore x {saved}")).contains("queued"));
        count(1);
        assert!(fs::read_dir(&dir).unwrap().filter(|e|e.as_ref().unwrap().file_name().to_string_lossy().starts_with("before-")).count()>=2);
        for n in 1..=9 { fs::copy(dir.join(&saved), dir.join(format!("day-{n}.db"))).unwrap(); }
        flush(&engine);
        fs::write(dir.join("day-10.db"),vec![9u8;1024]).unwrap();
        owner::Job::daily(Default::default(),"x.db".into()).one(&tmp.0,&Settings::default(),"x.db").unwrap();
        assert!(dir.join(saved).is_file());
        assert!(!dir.join("day-3.db").exists());
        for day in 4..=9 { assert!(dir.join(format!("day-{day}.db")).is_file()); }
        assert_eq!(fs::read(dir.join("day-10.db")).unwrap(), vec![9u8; 1024]);
    }

    // A snapshot can go bad after publication and still have its SQLite header.
    fn rotate_with_damage(day: u8, damage: impl FnOnce(&mut Vec<u8>)) {
        let tmp = Scratch::new();
        fs::create_dir(tmp.0.join("db")).unwrap();
        let db = Connection::open(tmp.0.join("db/x.db")).unwrap();
        db.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE t(x); INSERT INTO t VALUES (42)")
            .unwrap();
        let daily = owner::Job::daily(Default::default(), "x.db".into());
        let cfg = Settings::default();
        daily.one(&tmp.0, &cfg, "x.db").unwrap();
        let dir = tmp.0.join("backups/x.db");
        let first = fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
        let good = fs::read(&first).unwrap();
        fs::rename(first, dir.join("day-1.db")).unwrap();
        for n in 2..=7 {
            fs::write(dir.join(format!("day-{n}.db")), &good).unwrap();
        }
        let mut damaged = good.clone();
        damage(&mut damaged);
        fs::write(dir.join(format!("day-{day}.db")), &damaged).unwrap();

        // Six old copies still restore. Keep all six, today's, and the damaged file.
        daily.one(&tmp.0, &cfg, "x.db").unwrap();
        for n in 1..=7 {
            let path = dir.join(format!("day-{n}.db"));
            assert!(path.is_file(), "lost day {n}");
            let expected = if n == day { &damaged } else { &good };
            assert_eq!(&fs::read(path).unwrap(), expected);
        }
        assert_eq!(fs::read_dir(dir).unwrap().count(), 8);
    }

    #[test]
    fn a_short_daily_copy_does_not_displace_a_good_one() {
        rotate_with_damage(7, |bytes| bytes.truncate(512));
    }

    #[test]
    fn a_damaged_daily_copy_of_the_right_size_does_not_displace_a_good_one() {
        rotate_with_damage(7, |bytes| bytes[512..].fill(0));
    }

    #[test]
    fn a_damaged_daily_copy_past_the_cutoff_is_kept_for_inspection() {
        rotate_with_damage(1, |bytes| bytes[512..].fill(0));
    }

    #[test]
    fn daily_reader_does_not_block_either_file_in_the_lane() {
        let tmp = Scratch::new();
        let engine = Engine::new(tmp.0.clone(), Settings::default());
        assert_eq!(owner::shard("a.db"), owner::shard("e.db"));
        for name in ["a", "e"] {
            submit(&engine, name, &[("run","CREATE TABLE t(x INTEGER)")]).recv().unwrap().unwrap();
        }
        let (ack, started) = mpsc::channel();
        let (resume, wait) = mpsc::channel();
        let (done, finished) = mpsc::channel();
        engine.daily.as_ref().unwrap().send(Daily::Pause("a.db".into(), ack, wait, done)).unwrap();
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        for name in ["a", "e"] {
            let save = submit(&engine, name, &[("run","INSERT INTO t VALUES (42)")]);
            let read = submit(&engine, name, &[("scalar","SELECT x FROM t")]);
            save.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
            assert!(matches!(read.recv_timeout(Duration::from_secs(5)).unwrap(),
                Ok(Answer::Scalar(Cell::Plain(SqlValue::Integer(42))))));
        }
        resume.send(()).unwrap();
        finished.recv_timeout(Duration::from_secs(5)).unwrap();
        let path = fs::read_dir(tmp.0.join("backups/a.db")).unwrap().next().unwrap().unwrap().path();
        let snapshot = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let n: i64 = snapshot.query_row("SELECT count(*) FROM t", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
        flush(&engine);
    }
    fn pause(engine:&Engine,file:&str)->mpsc::Sender<()>{
        let (ack,rx)=mpsc::channel();
        let (go,wait)=mpsc::channel();
        engine.tx[owner::shard(file)].send(Work::Block(ack,wait)).unwrap();
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        go
    }
    fn barrier(engine:&Engine,file:&str){drop(pause(engine,file))}
    #[test]
    fn exclusive_owner_blocks_group_restart_and_queues_after_final_save(){
        let tmp=Scratch::new();
        let mut cfg=Settings::default();
        cfg.groups.insert("shared".into(),vec!["bank".into(),"shop".into()]);
        let db=Engine::new(tmp.0.clone(),cfg);
        let cmd=db.owner_console();
        let bank=db.bind(&vm("bank")).unwrap();
        let old=db.bind(&vm("shop")).unwrap();
        let reload=db.bind(&vm("shop")).unwrap();
        let msg=cmd("db import bank a.sql");
        assert!(msg.contains("stop bank")&&msg.contains("stop shop"));
        bank.stop();
        old.stop();
        assert!(cmd("db restore group.shared day-1.db").contains("stop shop"));
        let hold=pause(&db,"group.shared.db");
        let save=submit(&db,"shop",&[("run","CREATE TABLE t(x INTEGER)")]);
        reload.stop();
        fs::create_dir(tmp.0.join("import")).unwrap();
        fs::write(tmp.0.join("import/a.sql"),"INSERT INTO t VALUES (42)").unwrap();
        assert!(cmd("db import bank a.sql").contains("queued"));
        assert!(db.bind(&vm("shop")).is_err());
        drop(hold);
        barrier(&db,"group.shared.db");
        assert!(save.recv().unwrap().is_ok());
        assert!(matches!(read(&db,"bank","SELECT x FROM t"),Ok(Answer::Scalar(Cell::Plain(SqlValue::Integer(42))))));
        flush(&db);
    }
    fn flush(engine: &Engine) {
        let (send, recv) = mpsc::channel();
        engine.settle(send);
        recv.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(engine.pending.load(Ordering::Acquire), 0);
    }
    fn vm(name: &str) -> Vm {
        Vm::new(name, sixm_script::Limits::SERVER, |_| {}).unwrap()
    }
    fn submit(
        engine: &Engine,
        owner: &str,
        commands: &[(&str, &str)],
    ) -> mpsc::Receiver<DatabaseResult<Answer>> {
        let session = engine.bind(&vm(owner)).unwrap();
        let (reply, receive) = mpsc::channel();
        let queries = commands
            .iter()
            .map(|(kind, sql)| query(kind, sql.to_string(), None, &engine.settings).unwrap())
            .collect();
        engine.pending.fetch_add(1, Ordering::AcqRel);
        assert!(
            session
                .lane
                .send(Work::Request(Ticket {
                    _admission: None,
                    _write: None,
                    owner: owner.into(),
                    transaction: commands.len() > 1,
                    at: Instant::now(),
                    file: engine.settings.file(owner).unwrap(),
                    queries,
                    reply
                }))
                .is_ok()
        );
        receive
    }
    fn read(engine: &Engine, owner: &str, sql: &str) -> DatabaseResult<Answer> {
        submit(engine, owner, &[("scalar", sql)])
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
    }
    /// The id of a save with several rows is the first new one's, as in
    /// MySQL: never a count, which could be another row's id.
    #[test]
    fn several_rows_answer_the_first_new_id() {
        let tmp = Scratch::new();
        let engine = Engine::new(tmp.0.clone(), Settings::default());
        let last = |commands: &[(&str, &str)]| {
            submit(&engine, "ids", commands).recv_timeout(Duration::from_secs(5)).unwrap().unwrap()
        };
        last(&[
            ("run", "CREATE TABLE t(id INTEGER PRIMARY KEY, n INTEGER UNIQUE)"),
            ("run", "INSERT INTO t VALUES(40, 1)"),
        ]);
        for (sql, id) in [
            ("INSERT INTO t(n) VALUES(2),(3),(4)", 41),
            ("INSERT INTO t(n) VALUES(5)", 44),
            ("INSERT OR IGNORE INTO t(n) VALUES(5),(1)", 0),
            ("INSERT INTO t(n) VALUES(5) ON CONFLICT(n) DO UPDATE SET n=n", 0),
        ] {
            let answer = last(&[("insert", sql)]);
            assert!(matches!(answer, Answer::Count(n) if n == id), "{sql}");
        }
    }
    /// Many statements that are each quick enough still share one limit.
    #[test]
    fn a_long_transaction_ends_at_the_time_limit() {
        let tmp = Scratch::new();
        let config = Settings { run_ms: 300, ..Default::default() };
        let engine = Engine::new(tmp.0.clone(), config);
        submit(&engine, "slow", &[("run", "CREATE TABLE t(n INTEGER)")])
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        let work = "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM c WHERE x<200000) SELECT count(*) FROM c";
        let mut commands = vec![("scalar", work); 60];
        commands.insert(0, ("run", "INSERT INTO t VALUES(1)"));
        let at = Instant::now();
        let answer = submit(&engine, "slow", &commands).recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(answer.is_err());
        assert!(at.elapsed() < Duration::from_secs(5));
        assert!(matches!(
            read(&engine, "slow", "SELECT count(*) FROM t"),
            Ok(Answer::Scalar(Cell::Plain(SqlValue::Integer(0))))
        ));
    }
    #[test]
    fn separate_files_shared_group_and_aborted_third() {
        let tmp = Scratch::new();
        let mut config = Settings::default();
        config
            .groups
            .insert("common".into(), vec!["a".into(), "b".into()]);
        let engine = Engine::new(tmp.0.clone(), config);
        for (owner, n) in [("a", 7), ("c", 9)] {
            submit(
                &engine,
                owner,
                &[
                    ("run", "CREATE TABLE t(n INTEGER UNIQUE)"),
                    ("run", &format!("INSERT INTO t VALUES({n})")),
                ],
            )
            .recv()
            .unwrap()
            .unwrap();
        }
        assert!(
            submit(
                &engine,
                "b",
                &[
                    ("run", "INSERT INTO t VALUES(1)"),
                    ("run", "INSERT INTO t VALUES(2)"),
                    ("run", "INSERT INTO t VALUES(7)")
                ]
            )
            .recv()
            .unwrap()
            .is_err()
        );
        for (owner, n) in [("a", 7), ("b", 7), ("c", 9)] {
            assert!(
                matches!(read(&engine,owner,"SELECT sum(n) FROM t"),Ok(Answer::Scalar(Cell::Plain(SqlValue::Integer(i)))) if i==n)
            );
        }
        flush(&engine);
    }
    #[test]
    fn activation_and_last_save() {
        let tmp = Scratch::new();
        let engine = Engine::new(tmp.0.clone(), Settings::default());
        {
            let broken = vm("broken");
            let _session = engine.bind(&broken).unwrap();
            assert!(
                broken
                    .load(
                        "bad",
                        r#"db.run("CREATE TABLE lost(n)"); error("bad start")"#
                    )
                    .is_err()
            );
        }
        let running = vm("ok");
        let session = engine.bind(&running).unwrap();
        running
            .load(
                "save",
                r#"db.run("CREATE TABLE t(n)")
on("resource_stopping",function() db.run("INSERT INTO t VALUES(8)") end)"#,
            )
            .unwrap();
        session.activate();
        assert!(running.fire("resource_stopping", &[]).is_empty());
        session.stop();
        flush(&engine);
        assert!(!tmp.0.join("db/broken.db").exists());
        let count: i64 = Connection::open(tmp.0.join("db/ok.db"))
            .unwrap()
            .query_row("SELECT n FROM t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 8);
    }
    #[test]
    fn limits_and_corrupt_file() {
        let tmp = Scratch::new();
        fs::create_dir(tmp.0.join("db")).unwrap();
        let file = tmp.0.join("db/broken.db");
        let bytes = [71u8; 512];
        fs::write(&file, bytes).unwrap();
        let engine = Engine::new(tmp.0.clone(), Settings::default());
        assert!(read(&engine, "broken", "SELECT 1").is_err());
        assert_eq!(fs::read(file).unwrap(), bytes);
        for sql in [
            "ATTACH ':memory:' AS other",
            "VACUUM INTO ':memory:'",
            "PRAGMA journal_mode",
            "UPDATE sqlite_master SET sql=NULL",
        ] {
            assert!(
                submit(&engine, "a", &[("run", sql)])
                    .recv()
                    .unwrap()
                    .is_err()
            );
        }
        assert!(submit(&engine,"a",&[("all","WITH RECURSIVE x(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM x WHERE i<1001) SELECT i FROM x")]).recv().unwrap().err().unwrap().contains("too many rows"));
        flush(&engine);
    }
    #[test]
    fn slow_file_does_not_hold_another_worker() {
        let tmp = Scratch::new();
        let engine = Engine::new(
            tmp.0.clone(),
            Settings {
                run_ms: 200,
                ..Default::default()
            },
        );
        let slow = submit(
            &engine,
            "a",
            &[(
                "scalar",
                "WITH RECURSIVE x(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM x WHERE i<10000000) SELECT SUM(i) FROM x",
            )],
        );
        assert!(read(&engine, "b", "SELECT 1").is_ok());
        let why = slow
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .err()
            .unwrap();
        assert!(why.contains("interrupted") || why.contains("timeout"));
        flush(&engine);
    }
    #[test]
    fn confirmed_commit_survives_abrupt_child_exit() {
        const CHILD: &str = "SIXM_DB_TEST_CHILD_DIR";
        if let Some(dir) = std::env::var_os(CHILD) {
            let engine = Engine::new(PathBuf::from(dir), Settings::default());
            submit(
                &engine,
                "a",
                &[
                    ("run", "CREATE TABLE t(n)"),
                    ("run", "INSERT INTO t VALUES(42)"),
                ],
            )
            .recv()
            .unwrap()
            .unwrap();
            std::process::exit(0); // Intentionally skip every destructor, including SQLite close.
        }
        let tmp = Scratch::new();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "database::regression::confirmed_commit_survives_abrupt_child_exit",
            ])
            .env(CHILD, &tmp.0)
            .status()
            .unwrap();
        assert!(result.success());
        let engine = Engine::new(tmp.0.clone(), Settings::default());
        assert!(matches!(
            read(&engine, "a", "SELECT n FROM t"),
            Ok(Answer::Scalar(Cell::Plain(SqlValue::Integer(42))))
        ));
        flush(&engine);
    }
    #[test]
    fn failed_commit_keeps_the_file_available() {
        let dir = Scratch::new();
        let engine = Engine::new(dir.0.clone(), Settings::default());
        submit(&engine,"child",&[
            ("run","CREATE TABLE parent(id INTEGER PRIMARY KEY)"),
            ("run","CREATE TABLE children(parent_id INTEGER REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED)"),
        ]).recv().unwrap().unwrap();
        let reason = submit(
            &engine,
            "child",
            &[("run", "INSERT INTO children VALUES(77)")],
        )
        .recv()
        .unwrap()
        .err()
        .unwrap();
        assert!(reason.contains("FOREIGN KEY constraint failed"), "{reason}");
        assert!(matches!(
            read(&engine, "child", "SELECT count(*) FROM children"),
            Ok(Answer::Scalar(Cell::Plain(SqlValue::Integer(0))))
        ));
        submit(
            &engine,
            "child",
            &[
                ("run", "INSERT INTO children VALUES(77)"),
                ("run", "INSERT INTO parent VALUES(77)"),
            ],
        )
        .recv()
        .unwrap()
        .unwrap();
        flush(&engine);
    }
    #[test]
    fn mysql_reads_expire_but_writes_survive_the_same_wait() {
        let db = Connection::open_in_memory().unwrap();
        let settings = Settings::default();
        for kind in ["query", "prepare", "rawExecute"] {
            let mysql = |sql: &str| Query {
                mysql: true,
                kind: kind.into(),
                sql: sql.into(),
                params: Default::default(),
            };
            assert!(
                run_query(
                    &db,
                    &settings,
                    &mysql("SELECT 1"),
                    true,
                    &mut Expansion::new(&settings)
                )
                .err()
                .unwrap()
                .contains("expired")
            );
            run_query(
                &db,
                &settings,
                &mysql("CREATE TABLE IF NOT EXISTS notes (id INT PRIMARY KEY)"),
                true,
                &mut Expansion::new(&settings),
            )
            .unwrap();
        }
    }
    #[test]
    fn repeated_table_creation_never_changes_existing_schema_and_expansion_is_shared() {
        let db = Connection::open_in_memory().unwrap();
        let settings = Settings {
            statements: 3,
            ..Default::default()
        };
        let mut budget = Expansion::new(&settings);
        db.execute("CREATE TABLE t(name TEXT)", []).unwrap();
        let q = Query {
            mysql: true,
            kind: "query".into(),
            params: Default::default(),
            sql: "CREATE TABLE IF NOT EXISTS T(name VARCHAR(50),UNIQUE KEY by_name(name))".into(),
        };
        run_query(&db, &settings, &q, false, &mut budget).unwrap();
        db.execute("INSERT INTO t VALUES('same'),('same')", [])
            .unwrap();
        assert!(run_query(&db, &settings, &q, false, &mut budget).is_err());
        let mut tiny = Expansion { count: 2, bytes: 8 };
        assert!(run_query(&db, &settings, &q, false, &mut tiny).is_err());
    }
    #[test]
    fn mysql_index_failure_rolls_back_table() {
        let tmp = Scratch::new();
        let engine = Engine::new(tmp.0.clone(), Settings::default());
        let script = vm("schema");
        let session = engine.bind(&script).unwrap();
        session.activate();
        script
            .load(
                "invalid-index",
                r#"db.mysql_query("CREATE TABLE broken(id INT, KEY by_missing(missing))")"#,
            )
            .unwrap();
        assert!(matches!(
            read(
                &engine,
                "schema",
                "SELECT count(*) FROM sqlite_master WHERE name='broken'"
            ),
            Ok(Answer::Scalar(Cell::Plain(SqlValue::Integer(0))))
        ));
        script
            .load(
                "valid-index",
                r#"db.mysql_query("CREATE TABLE fixed(id INT, KEY by_id(id))")"#,
            )
            .unwrap();
        assert!(matches!(
            read(
                &engine,
                "schema",
                "SELECT count(*) FROM sqlite_master WHERE tbl_name='fixed'"
            ),
            Ok(Answer::Scalar(Cell::Plain(SqlValue::Integer(2))))
        ));
        flush(&engine);
    }
    #[test]
    fn a_busy_lane_does_not_serialize_other_files() {
        let tmp = Scratch::new();
        let engine = Engine::new(tmp.0.clone(), Settings::default());
        let lane = engine.bind(&vm("a")).unwrap();
        let (ack, waiting) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        assert!(lane.lane.send(Work::Block(ack, gate)).is_ok());
        waiting.recv_timeout(Duration::from_secs(2)).unwrap();
        let first = submit(&engine, "a", &[("scalar", "SELECT 1")]);
        let other = submit(&engine, "b", &[("scalar", "SELECT 2")]);
        assert!(matches!(
            other.recv_timeout(Duration::from_secs(2)),
            Ok(Ok(Answer::Scalar(Cell::Plain(SqlValue::Integer(2)))))
        ));
        assert!(matches!(first.try_recv(), Err(mpsc::TryRecvError::Empty)));
        release.send(()).unwrap();
        assert!(first.recv_timeout(Duration::from_secs(2)).unwrap().is_ok());
        flush(&engine);
    }
    #[test]
    fn whole_server_stop_saves_resource_rows() {
        use crate::resources::Resources;
        use larp_net::server::ServerOptions;
        let tmp = Scratch::new();
        let folder = tmp.0.join("resources");
        for owner in ["a", "b"] {
            let dir = folder.join(owner);
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join("resource.toml"),
                r#"server_scripts = ["server.luau"]"#,
            )
            .unwrap();
            fs::write(
                dir.join("server.luau"),
                r#"db.run("CREATE TABLE saves(value INTEGER)")
on("resource_stopping",function() db.run("INSERT INTO saves VALUES(8)") end)"#,
            )
            .unwrap();
        }
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let options = ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            max_players: 8,
            ..Default::default()
        };
        let mut server = runtime
            .block_on(larp_net::server::start(options, |_| {}))
            .unwrap();
        let engine = Engine::new(tmp.0.clone(), Settings::default());
        let resources = Resources::configured(
            engine,
            Default::default(),
            &server,
            folder,
            Default::default(),
            Default::default(),
            false,
            |line| eprintln!("{line}"),
        );
        let _ = resources.console("resources");
        assert!(runtime.block_on(server.goodbye()));
        assert!(resources.settle(Duration::from_secs(10)));
        for owner in ["a", "b"] {
            let db = Connection::open(tmp.0.join(format!("db/{owner}.db"))).unwrap();
            let total: i64 = db
                .query_row("SELECT sum(value) FROM saves", [], |row| row.get(0))
                .unwrap();
            assert_eq!(total, 8);
        }
    }
    include!("exports_test.rs");
    #[test]
    fn ported_resource() {
        let tmp = Scratch::new();
        let engine = Engine::new(tmp.0.clone(), Settings::default());
        let vm = vm("wallet");
        vm.set("SERVER", true).unwrap();
        let session = engine.bind(&vm).unwrap();
        vm.enable_fivem(&Default::default()).unwrap();
        vm.load("mysql", include_str!("../mysql.luau")).unwrap();
        let fixture = r#"
MySQL.query("CREATE TABLE money(id INT PRIMARY KEY AUTO_INCREMENT, note VARCHAR(128), extra TEXT, cash BIGINT, KEY by_note(note)) ENGINE=InnoDB")
MySQL.ready(function()
    local text = "O'Neil: ä 🎮"
    assert(MySQL.insert.await("INSERT INTO money VALUES(?,?,?,?)", {1,text,nil,"9007199254740993"}) == 1)
    local row = MySQL.single.await("SELECT * FROM money WHERE id=? UNION ALL SELECT * FROM money", {1})
    assert(row.note == text and row.extra == nil and row.cash == "9007199254740993")
    assert(MySQL.scalar.await("SELECT 3 AS a,4 AS a UNION ALL SELECT 8,9")==3)
    CreateThread(function()
        assert(MySQL.update.await("UPDATE money SET cash=5 WHERE id=?", {1})==1)
        assert(MySQL.transaction.await({"UPDATE money SET cash=cash+2"}))
        MySQL.execute("SELECT cash FROM money",function(rows)
            assert(rows[1].cash==7)
            exports.oxmysql:execute("SELECT cash FROM money",function(result)
                assert(result[1].cash==7)
                db.run("UPDATE money SET cash=8")
            end)
        end)
    end)
end)
"#;
        let dir = tmp.0.join("wallet");
        fs::create_dir(&dir).unwrap();
        fs::write(
            dir.join("fxmanifest.lua"),
            r#"server_script "@oxmysql/lib/MySQL.lua"
server_script "server.lua""#,
        )
        .unwrap();
        fs::write(dir.join("server.lua"), fixture).unwrap();
        let scripts = crate::resources::database_fixture(&dir).unwrap();
        assert_eq!(scripts, vec!["server.lua"]);
        for name in scripts {
            vm.load_fivem(&name, &fs::read_to_string(dir.join(&name)).unwrap())
                .unwrap();
        }
        session.activate();
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until {
            let errors = vm.tick();
            assert!(errors.is_empty(), "{errors:?}");
            session.pump_until(&vm, until).unwrap();
            if session.queue.borrow().is_empty()
                && matches!(
                    read(&engine, "wallet", "SELECT cash FROM money"),
                    Ok(Answer::Scalar(Cell::Plain(SqlValue::Integer(8))))
                )
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(matches!(
            read(&engine, "wallet", "SELECT cash FROM money"),
            Ok(Answer::Scalar(Cell::Plain(SqlValue::Integer(8))))
        ));
        flush(&engine);
    }
}
