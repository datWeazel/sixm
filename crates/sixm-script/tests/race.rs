use serde_json::{Value as Json, json};
use sixm_script::{Limits, Vm};

const SERVER: &str = include_str!("../../../apps/sixm-server/resources/race/server.luau");
const BUNDLED: &str = include_str!("../../../apps/sixm-server/resources/race/races.luau");
const CLIENT: &str = include_str!("../../../apps/sixm-server/resources/race/client.luau");

const SERVER_FIXTURE: &str = r#"
    clock, sent, said, people, saved, zones, cars, removed = 0, {}, {}, {}, {}, {}, {}, {}
    for i = 1, 3 do people[i] = {id=i, name="P" .. i, key="k" .. i, pos={x=0, y=0, z=0}, zone=if i == 3 then 1 else 0} end
    function now() return clock end
    function player(id) return people[id] end
    function players() local out = {} for _, p in people do table.insert(out, p) end return out end
    -- P1 is an admin.
    function is_admin(id) return id == 0 or id == 1 end
    function notice(id, text) table.insert(said, {id, text}) end
    function set_interval(_, f) every = f end
    function net.emit(...) table.insert(sent, {...}) end
    function set_zone(id, zone) table.insert(zones, {id, zone}) people[id].zone = zone return true end
    function spawn_car(id, model, o) table.insert(cars, {id, model, o.handoff, o.at, o.heading}) return 100 + id end
    function remove_held_car(id) table.insert(removed, id) return true end
    store = {get=function(k) return saved[k] end, set=function(k, v) saved[k] = v end}
    function at(id, x, y) people[id].pos = {x=x, y=y, z=0} end
    function sent_named(name)
        local out = {}
        for _, s in sent do if s[2] == name then table.insert(out, s) end end
        return out
    end
    function chat()
        local out = {}
        for _, s in sent do if s[2] == "chat:add" then table.insert(out, s[3].text) end end
        return out
    end
"#;

const ZONE: u64 = 0x5243_0000;

fn server() -> Vm {
    let vm = Vm::new("race", Limits::SERVER, |_| {}).unwrap();
    vm.load("fixture", SERVER_FIXTURE).unwrap();
    vm.load("server.luau", SERVER).unwrap();
    vm
}

/// A server with the races that come with it (`races.luau`), as the
/// resource's manifest loads them.
fn server_with_bundled() -> Vm {
    let vm = Vm::new("race", Limits::SERVER, |_| {}).unwrap();
    vm.load("fixture", SERVER_FIXTURE).unwrap();
    vm.load("races.luau", BUNDLED).unwrap();
    vm.load("server.luau", SERVER).unwrap();
    vm
}

fn run(vm: &Vm, src: u32, line: &str) {
    let args: Vec<String> = line.split_whitespace().map(ToString::to_string).collect();
    vm.command("race", src, &args, line).unwrap().unwrap();
}

fn last_said(vm: &Vm, id: u32) -> String {
    let v = vm
        .eval(&format!(
            "for i = #said, 1, -1 do if said[i][1] == {id} then return said[i][2] end end return ''"
        ))
        .unwrap();
    v.as_str().unwrap().to_owned()
}

fn hit(vm: &Vm, src: u32, serial: u32, index: u32) {
    let errors = vm.fire_net("race:hit", Some(src), &[json!(serial), json!(index)]);
    assert!(errors.is_empty(), "{errors:?}");
}

fn open(vm: &Vm, src: u32, name: &str) {
    let errors = vm.fire_net("race:open", Some(src), &[json!(name)]);
    assert!(errors.is_empty(), "{errors:?}");
}

fn tick(vm: &Vm, clock: f64) {
    vm.load("tick", &format!("clock = {clock}; every()"))
        .unwrap();
}

/// P1 (an admin) defines the "airport" race: a start line and two checkpoints.
fn define(vm: &Vm) {
    run(vm, 1, "new airport");
    run(vm, 1, "cp 0 0 0");
    run(vm, 1, "cp 0 100 0");
    run(vm, 1, "cp 0 200 0");
    run(vm, 1, "car 0xABC123");
    run(vm, 1, "time 21:30");
    run(vm, 1, "weather rain");
    run(vm, 1, "save");
}

#[test]
fn rejoining_a_lobby_keeps_one_entry_per_racer() {
    let vm = server();
    define(&vm);
    open(&vm, 2, "airport");
    run(&vm, 3, "join");
    run(&vm, 3, "leave");
    run(&vm, 3, "join");
    run(&vm, 2, "start");
    assert_eq!(vm.eval("return #sent_named('race:countdown')").unwrap(), json!(2));
    run(&vm, 2, "end");
    assert_eq!(vm.eval("return removed").unwrap(), json!([3, 2, 3]));
}

#[test]
fn only_admins_define_races_and_they_are_kept() {
    let vm = server();
    run(&vm, 2, "new airport");
    assert_eq!(last_said(&vm, 2), "Only admins can define races.");
    run(&vm, 1, "new airport");
    run(&vm, 1, "cp");
    run(&vm, 1, "cp");
    assert!(last_said(&vm, 1).contains("Too close"));
    run(&vm, 1, "save");
    assert!(last_said(&vm, 1).contains("at least one checkpoint"));
    run(&vm, 1, "time 25:00");
    assert!(last_said(&vm, 1).contains("hh:mm"));
    run(&vm, 1, "weather snow");
    assert!(last_said(&vm, 1).starts_with("Weathers: sunny"));
    run(&vm, 1, "cp 0 100 0");
    run(&vm, 1, "cp 0 200 0");
    run(&vm, 1, "car 0xABC123");
    run(&vm, 1, "time 21:30");
    run(&vm, 1, "weather rain");
    run(&vm, 1, "save");
    assert_eq!(last_said(&vm, 1), "Saved airport: 2 checkpoints, car abc123, 21:30, rain. Its start is on everyone's map.");
    assert_eq!(
        vm.eval("return saved.races.airport").unwrap(),
        json!({"points": [[0, 0, 0], [0, 100, 0], [0, 200, 0]], "car": "abc123", "hour": 21, "minute": 30, "weather": "rain"})
    );
    // Everyone is told where it starts, and nothing is open.
    assert_eq!(
        vm.eval("local s = sent_named('race:starts') return {s[#s][1], s[#s][3], s[#s][4]}").unwrap(),
        json!([-1, [{"name": "airport", "x": 0, "y": 0, "z": 0,
            // Its organizer stands to the right of the start line as the race
            // sets off, facing it, with what is shown of the race there.
            "organizer": {"x": 6, "y": 0, "z": 0, "heading": 90},
            "checkpoints": 2, "car": "abc123", "ghost": false, "time": "21:30", "weather": "rain"}], false])
    );
    // A track saved by the first version is a race too, with the defaults.
    vm.load("old", "saved.tracks = {docks = {{0, 500, 0}, {0, 700, 0}}}").unwrap();
    run(&vm, 2, "list");
    assert_eq!(last_said(&vm, 2), "Races: airport, docks. Go to one's start on the map to open it.");
    run(&vm, 1, "edit docks");
    assert_eq!(last_said(&vm, 1), "Editing docks: 1 checkpoints, car 3d45e1e69ec09232, 12:00, clear. /race save when done.");
    // A client that asks is told them.
    assert!(vm.fire_net("race:ask", Some(3), &[]).is_empty());
    assert_eq!(vm.eval("local s = sent_named('race:starts') return {s[#s][1], #s[#s][3]}").unwrap(), json!([3, 2]));
    // A player joining later is told the starts.
    assert!(vm.fire("player_joined", &[json!({"id": 2, "name": "P2", "key": "k2"})]).is_empty());
    assert_eq!(
        vm.eval("local s = sent_named('race:starts') return {s[#s][1], #s[#s][3]}").unwrap(),
        json!([2, 2])
    );
    run(&vm, 2, "delete airport");
    assert_eq!(last_said(&vm, 2), "Only admins can define races.");
    run(&vm, 1, "delete airport");
    assert_eq!(vm.eval("return saved.races.airport == nil").unwrap(), json!(true));
}

#[test]
fn a_ghost_race_is_kept_and_sent_to_the_racers() {
    let vm = server();
    run(&vm, 1, "new oval");
    run(&vm, 1, "cp 0 0 0");
    run(&vm, 1, "cp 0 100 0");
    run(&vm, 1, "ghost maybe");
    assert!(last_said(&vm, 1).starts_with("/race ghost on:"));
    run(&vm, 1, "ghost on");
    assert_eq!(last_said(&vm, 1), "Ghost race: no collisions between the cars.");
    run(&vm, 1, "save");
    assert_eq!(
        last_said(&vm, 1),
        "Saved oval: 1 checkpoints, car tulip, 12:00, clear, no collisions. Its start is on everyone's map."
    );
    assert_eq!(vm.eval("return saved.races.oval.ghost").unwrap(), json!(true));
    // Edited, it stays one until turned off.
    run(&vm, 1, "edit oval");
    assert!(last_said(&vm, 1).contains(", no collisions."));
    run(&vm, 1, "ghost off");
    run(&vm, 1, "save");
    assert_eq!(vm.eval("return saved.races.oval.ghost == nil").unwrap(), json!(true));
    run(&vm, 1, "edit oval");
    run(&vm, 1, "ghost on");
    run(&vm, 1, "save");
    // The racers are told with the track.
    vm.load("m", "at(2, 3, 2)").unwrap();
    open(&vm, 2, "oval");
    assert_eq!(
        vm.eval("local t = sent_named('race:track') return t[1][8].ghost").unwrap(),
        json!(true)
    );
}

#[test]
fn a_race_opened_at_its_start_runs_in_its_own_world() {
    let vm = server();
    define(&vm);
    // Too far from the start: nothing opens.
    vm.load("m", "at(2, 0, 300)").unwrap();
    open(&vm, 2, "airport");
    assert_eq!(last_said(&vm, 2), "Go to the race's organizer to open it.");
    // P2 at the start opens it: the chat tells everyone, P2 is in the race's world.
    vm.load("m", "at(2, 3, 2)").unwrap();
    open(&vm, 2, "airport");
    assert_eq!(
        vm.eval("return chat()").unwrap(),
        json!(["P2 is starting the airport race! Type /race join in the next 60 seconds to take part."])
    );
    assert_eq!(vm.eval("return zones").unwrap(), json!([[2, ZONE + 1]]));
    let track = vm.eval("local t = sent_named('race:track') return {t[1][1], t[1][6], t[1][7], t[1][8]}").unwrap();
    assert_eq!(
        track,
        json!([2, [-2.5, -6, 0], "airport", {"hour": 21, "minute": 30, "weather": "rain", "traffic": false, "ghost": false}])
    );
    assert_eq!(vm.eval("local s = sent_named('race:starts') return s[#s][4]").unwrap(), json!("airport"));
    // P3 is in another part of the world and joins by command: the spot beside P2's.
    run(&vm, 3, "join");
    assert_eq!(vm.eval("return zones[2]").unwrap(), json!([3, ZONE + 1]));
    assert_eq!(vm.eval("local t = sent_named('race:track') return t[#t][6]").unwrap(), json!([2.5, -6, 0]));
    // A car each, facing up the track, once near enough that their game has
    // the world there (150 m), and each racer told which is theirs. P3,
    // 700 m off, waits.
    vm.load("m", "at(2, -3, -6); at(3, 500, 500)").unwrap();
    tick(&vm, 1.0);
    assert_eq!(
        vm.eval("return cars").unwrap(),
        json!([[2, "abc123", true, [-2.5, -6, 0], 0]])
    );
    assert_eq!(vm.eval("return sent_named('race:car')").unwrap(), json!([[2, "race:car", 1, 102]]));
    // P3's game says it has put them at the grid, before their position does.
    let errors = vm.fire_net("race:here", Some(3), &[json!(1)]);
    assert!(errors.is_empty(), "{errors:?}");
    tick(&vm, 1.25);
    tick(&vm, 2.5);
    // Each on a spot of its own: a game makes no shared car where another stands.
    assert_eq!(vm.eval("return {#cars, cars[2][4]}").unwrap(), json!([2, [2.5, -6, 0]]));
    assert_eq!(vm.eval("local c = sent_named('race:car') return c[#c]").unwrap(), json!([3, "race:car", 1, 103]));
    // Every racer is told the race's cars, the only ones made ghosts.
    assert_eq!(vm.eval("local c = sent_named('race:cars') return {c[#c - 1], c[#c]}").unwrap(), json!([[2, "race:cars", 1, [102, 103]], [3, "race:cars", 1, [102, 103]]]));
    let told = vm.eval("return #sent_named('race:cars')").unwrap();
    tick(&vm, 2.75);
    assert_eq!(vm.eval("return #sent_named('race:cars')").unwrap(), told, "only when they change");
    // A reminder, then the count by itself after the wait.
    tick(&vm, 46.0);
    assert_eq!(
        vm.eval("local c = chat() return c[#c]").unwrap(),
        json!("The airport race starts in 15 seconds. /race join to take part.")
    );
    tick(&vm, 60.0);
    assert_eq!(vm.eval("return #sent_named('race:countdown')").unwrap(), json!(2));
    run(&vm, 1, "join");
    assert!(last_said(&vm, 1).contains("has started"));
    tick(&vm, 65.0);
    assert_eq!(last_said(&vm, 2), "Go!");
    // P2 drives through both checkpoints and wins; P3 never moves.
    vm.load("m", "at(2, 0, 100)").unwrap();
    hit(&vm, 2, 1, 2);
    vm.load("m", "at(2, 0, 200)").unwrap();
    tick(&vm, 125.0);
    hit(&vm, 2, 1, 3);
    assert_eq!(last_said(&vm, 3), "P2 finished 1st in 1:00.0.");
    // P3 leaves: back in their own part of the world, the race's car gone.
    // That leaves only P2, who has finished, so the race is over too.
    run(&vm, 3, "leave");
    assert_eq!(
        vm.eval("return {zones[#zones - 1], removed}").unwrap(),
        json!([[3, 1], [3, 2]])
    );
    // Everyone is out, so it ends: results in the chat, P2 sent home too.
    assert_eq!(
        vm.eval("local c = chat() return c[#c]").unwrap(),
        json!("airport race results: 1st P2 1:00.0")
    );
    assert_eq!(vm.eval("return zones[#zones]").unwrap(), json!([2, 0]));
    run(&vm, 2, "status");
    assert!(last_said(&vm, 2).contains("No race is on"));
}

/// A race's world takes none of its racers' street life, from before the
/// first racer is moved there until the race is over. A server without
/// the switch (the fixture has none) runs races as before.
#[test]
fn a_races_world_shares_no_street_life() {
    let vm = Vm::new("race", Limits::SERVER, |_| {}).unwrap();
    vm.load("fixture", SERVER_FIXTURE).unwrap();
    vm.load(
        "switch",
        "quiet = {} function set_zone_ambient(zone, on) table.insert(quiet, {zone, on, #zones}) end",
    )
    .unwrap();
    vm.load("server.luau", SERVER).unwrap();
    define(&vm);
    open(&vm, 1, "airport");
    // Off before anyone was moved there.
    assert_eq!(vm.eval("return quiet").unwrap(), json!([[ZONE + 1, false, 0]]));
    assert_eq!(vm.eval("return zones[1]").unwrap(), json!([1, ZONE + 1]));
    run(&vm, 1, "end");
    assert_eq!(vm.eval("return {quiet[2][1], quiet[2][2]}").unwrap(), json!([ZONE + 1, true]));
    assert_eq!(vm.eval("return #quiet").unwrap(), json!(2));
}

#[test]
fn one_race_at_a_time_and_a_racer_who_drops_comes_back_home() {
    let vm = server();
    define(&vm);
    open(&vm, 1, "airport");
    run(&vm, 1, "new docks");
    run(&vm, 1, "cp 0 500 0");
    run(&vm, 1, "cp 0 700 0");
    run(&vm, 1, "save");
    vm.load("m", "at(2, 0, 500)").unwrap();
    open(&vm, 2, "docks");
    assert_eq!(last_said(&vm, 2), "The airport race is on. Wait for it to end.");
    // At the open race's start, E joins it.
    vm.load("m", "at(2, 0, 0)").unwrap();
    open(&vm, 2, "airport");
    assert!(last_said(&vm, 1).contains("P2 joined"));
    // Only the opener (or an admin) starts early.
    run(&vm, 2, "start");
    assert!(last_said(&vm, 2).contains("Only whoever opened"));
    run(&vm, 1, "start");
    assert_eq!(vm.eval("return #sent_named('race:countdown')").unwrap(), json!(2));
    // P2 drops off the server mid-race; back on, they are in the shared world.
    vm.load("m", "people[2] = nil").unwrap();
    assert!(vm.fire("player_left", &[json!({"id": 2, "name": "P2", "key": "k2"})]).is_empty());
    vm.load("m", "people[2] = {id=2, name='P2', key='k2', pos={x=0, y=0, z=0}, zone=0x52430001}").unwrap();
    assert!(vm.fire("player_joined", &[json!({"id": 2, "name": "P2", "key": "k2"})]).is_empty());
    assert_eq!(vm.eval("return zones[#zones]").unwrap(), json!([2, 0]));
    // A racer moved out of the race's world is out of the race.
    vm.load("m", "people[1].zone = 0").unwrap();
    tick(&vm, 1.0);
    let ended = vm
        .eval("local e = sent_named('race:end') return {e[#e][1], e[#e][4]}")
        .unwrap();
    assert_eq!(ended, json!([1, "You left the race's part of the world."]));
}

#[test]
fn an_admin_adds_points_where_they_are_with_a_key() {
    let vm = server();
    let draft = "local s = sent_named('race:draft') local l = s[#s] return {l[1], l[3], l[4], l[5]}";
    run(&vm, 1, "new docks");
    assert_eq!(vm.eval(draft).unwrap(), json!([1, "docks", 0, false]));
    // E (race:cp): a point where the server has them, the start line first.
    vm.load("p", "at(1, 0, 500)").unwrap();
    assert!(vm.fire_net("race:cp", Some(1), &[]).is_empty());
    assert!(last_said(&vm, 1).starts_with("Start line set."));
    assert_eq!(vm.eval(draft).unwrap(), json!([1, "docks", 0, true]));
    // Too close is refused as with /race cp; further on, a checkpoint.
    assert!(vm.fire_net("race:cp", Some(1), &[]).is_empty());
    assert!(last_said(&vm, 1).contains("Too close"));
    vm.load("p", "at(1, 0, 600)").unwrap();
    assert!(vm.fire_net("race:cp", Some(1), &[]).is_empty());
    assert_eq!(last_said(&vm, 1), "Checkpoint 1 added.");
    assert_eq!(vm.eval(draft).unwrap(), json!([1, "docks", 1, true]));
    // Not someone else's, nor anyone's not defining a race.
    vm.load("p", "at(2, 0, 900)").unwrap();
    assert!(vm.fire_net("race:cp", Some(2), &[]).is_empty());
    // Saved: done defining, and the button adds nothing more.
    run(&vm, 1, "save");
    assert_eq!(vm.eval("local s = sent_named('race:draft') return {#s[#s], s[#s][1]}").unwrap(), json!([2, 1]));
    vm.load("p", "at(1, 0, 800)").unwrap();
    assert!(vm.fire_net("race:cp", Some(1), &[]).is_empty());
    assert_eq!(
        vm.eval("return saved.races.docks.points").unwrap(),
        json!([[0, 500, 0], [0, 600, 0]])
    );
    run(&vm, 1, "cp");
    assert!(last_said(&vm, 1).starts_with("Start with /race new"));
}

#[test]
fn racers_are_sent_back_for_teleports_and_for_leaving_the_race_car() {
    let vm = server();
    define(&vm);
    vm.load("m", "at(2, 3, 2)").unwrap();
    open(&vm, 2, "airport");
    vm.load("m", "at(2, -3, -6)").unwrap();
    tick(&vm, 1.0);
    run(&vm, 2, "start");
    // A game that never says it is in the race's car (too old to) is let be.
    vm.load("m", "people[2].car = false").unwrap();
    tick(&vm, 7.0);
    tick(&vm, 11.0);
    assert_eq!(vm.eval("return #sent_named('race:back')").unwrap(), json!(0));
    vm.load("m", "people[2].car = {object=102, driver=true}").unwrap();
    tick(&vm, 17.0);
    tick(&vm, 18.0);
    let backs = "local b = sent_named('race:back') return b";
    // A teleport up the track: sent back to the grid (next checkpoint 2).
    vm.load("m", "at(2, 0, 2000)").unwrap();
    tick(&vm, 19.0);
    assert_eq!(vm.eval(backs).unwrap(), json!([[2, "race:back", 1, 2]]));
    assert_eq!(last_said(&vm, 2), "Sent back to your last checkpoint: moved 2006 m in 1.0 s.");
    // Their game puts them back on the grid: a jump back is no gain, and fine.
    vm.load("m", "at(2, 0, -6)").unwrap();
    tick(&vm, 23.0);
    vm.load("m", "at(2, 0, 1500)").unwrap();
    vm.load("m", "at(2, 0, -5)").unwrap();
    tick(&vm, 24.0);
    assert_eq!(vm.eval("return #sent_named('race:back')").unwrap(), json!(1));
    // A checkpoint claimed out of the race's car is refused; in it, taken.
    let progress = "local p = sent_named('race:progress') return p[#p]";
    vm.load("m", "people[2].car = false; at(2, 0, 100)").unwrap();
    hit(&vm, 2, 1, 2);
    assert_eq!(vm.eval(progress).unwrap(), json!([2, "race:progress", 1, 2, false]));
    vm.load("m", "people[2].car = {object=102, driver=false}").unwrap();
    hit(&vm, 2, 1, 2);
    assert_eq!(vm.eval(progress).unwrap(), json!([2, "race:progress", 1, 2, false]));
    vm.load("m", "people[2].car = {object=102, driver=true}").unwrap();
    hit(&vm, 2, 1, 2);
    assert_eq!(vm.eval(progress).unwrap(), json!([2, "race:progress", 1, 3, true]));
    // Out of the race's car for 3 s: sent back to checkpoint 1 (next 3).
    vm.load("m", "people[2].car = false").unwrap();
    tick(&vm, 25.0);
    tick(&vm, 27.0);
    assert_eq!(vm.eval("return #sent_named('race:back')").unwrap(), json!(1));
    tick(&vm, 28.0);
    assert_eq!(vm.eval("local b = sent_named('race:back') return b[#b]").unwrap(), json!([2, "race:back", 1, 3]));
    assert_eq!(last_said(&vm, 2), "Sent back to your last checkpoint: out of the race's car.");
    // In another car: the same.
    vm.load("m", "people[2].car = {object=999, driver=true}").unwrap();
    tick(&vm, 32.0);
    tick(&vm, 35.0);
    assert_eq!(last_said(&vm, 2), "Sent back to your last checkpoint: in another car.");
    // Wrecked: a new car at their last checkpoint, once the server has them there.
    vm.load("m", "people[2].car = false; at(2, 50, 500)").unwrap();
    assert!(vm.fire_net("race:wrecked", Some(2), &[json!(1)]).is_empty());
    tick(&vm, 40.0);
    assert_eq!(vm.eval("return #cars").unwrap(), json!(1));
    vm.load("m", "at(2, 1, 101)").unwrap();
    tick(&vm, 41.0);
    assert_eq!(vm.eval("return cars[#cars]").unwrap(), json!([2, "abc123", true, [0, 100, 0], 0]));
    assert_eq!(vm.eval("local c = sent_named('race:car') return #c").unwrap(), json!(2));
    // Not again right away.
    assert!(vm.fire_net("race:wrecked", Some(2), &[json!(1)]).is_empty());
    tick(&vm, 42.0);
    assert_eq!(vm.eval("return #cars").unwrap(), json!(2));
}

const CLIENT_FIXTURE: &str = r#"
    clock, notes, marks, emitted, hud = 0, {}, {}, {}, nil
    pos = {x=0, y=0, z=0}
    function now() return clock end
    function me() return {id=1, name="P1"} end
    function player(id) return {id=id, name="P1", pos=pos} end
    function roster_session() return {mode="free", latency=100} end
    ui = {notify=function(t) table.insert(notes, t) end, show=function(_, _, rows) hud = rows end, hide=function() hud = nil end}
    function net.emit(...) table.insert(emitted, {...}) end
    teleports, pressed, world = {}, false, nil
    teleport = {to=function(x, y, z) table.insert(teleports, {x, y, z}) end}
    pad = nil
    input = {pressed=function(k) return k == "e" and pressed end, overlay_busy=function() return false end,
        pad_pressed=function(b) return b == pad end}
"#;

fn client(with_engine: bool) -> Vm {
    client_with(with_engine, "")
}

/// A client whose engine has `extra` on top (more `race` bindings).
fn client_with(with_engine: bool, extra: &str) -> Vm {
    let vm = Vm::new("race", Limits::CLIENT, |_| {}).unwrap();
    vm.load("fixture", CLIENT_FIXTURE).unwrap();
    if with_engine {
        vm.load(
            "engine",
            "seats, ghosts, holds = {}, {}, {}
            race = {marks=function(l) table.insert(marks, l) return true end, world=function(w) world = w return true end,
                seat=function(c) table.insert(seats, c or false) return true end,
                ghost=function(on) table.insert(ghosts, on) return true end,
                hold=function(on) table.insert(holds, on) return true end}",
        )
        .unwrap();
        vm.load("extra", extra).unwrap();
    }
    vm.load("client.luau", CLIENT).unwrap();
    // What the script sent as it started, kept apart from what it sends after.
    vm.load("asked", "asked = emitted emitted = {}").unwrap();
    vm
}

fn tell(vm: &Vm, event: &str, args: &[Json]) {
    let errors = vm.fire_net(event, None, args);
    assert!(errors.is_empty(), "{errors:?}");
}

fn frame(vm: &Vm, clock: f64) {
    vm.load("t", &format!("clock = {clock}")).unwrap();
    let errors = vm.fire("tick", &[]);
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn the_client_counts_down_marks_checkpoints_and_claims_them() {
    let vm = client(true);
    // Joined from 700 m away: moved to the grid.
    vm.load("p", "pos = {x=500, y=500, z=0}").unwrap();
    let track = json!([[0, 0, 0], [0, 100, 0], [0, 200, 0]]);
    tell(
        &vm,
        "race:track",
        &[
            json!(1),
            track,
            json!(12),
            json!([0, -6, 0]),
            json!("airport"),
            json!({"hour": 21, "minute": 30, "weather": "rain", "traffic": false}),
        ],
    );
    // Moved once, beside the grid spot by the car's door, and the race's world held.
    assert_eq!(vm.eval("return teleports").unwrap(), json!([[-3, -6, 0]]));
    // The cars on the grid spot are ghosts to each other from now.
    assert_eq!(vm.eval("return ghosts").unwrap(), json!([true]));
    // The race's car comes: the player is put in it, once, and it is held
    // still until GO.
    tell(&vm, "race:car", &[json!(1), json!(102)]);
    tell(&vm, "race:car", &[json!(1), json!(102)]);
    tell(&vm, "race:car", &[json!(9), json!(555)]);
    // Put in it at once (the game waits for the move to land), and the
    // server told once the move to the grid has landed.
    assert_eq!(vm.eval("return seats").unwrap(), json!([102]));
    vm.load("p", "pos = {x=-3, y=-6, z=0}").unwrap();
    frame(&vm, 0.5);
    assert_eq!(vm.eval("return {seats, emitted}").unwrap(), json!([[102], [["race:here", 1]]]));
    // (The rest of this test counts from the clock at 0, at the start.)
    vm.load("p", "emitted = {} clock = 0 pos = {x=0, y=0, z=0}").unwrap();
    // Only the race's cars are ghosts to it, as the server says which they are.
    vm.load("p", "only = {} race.ghost_only = function(c) table.insert(only, c or false) return true end").unwrap();
    tell(&vm, "race:cars", &[json!(1), json!([102, 103])]);
    tell(&vm, "race:cars", &[json!(9), json!([555])]);
    assert_eq!(vm.eval("return only").unwrap(), json!([[102, 103]]));
    assert_eq!(vm.eval("return holds").unwrap(), json!([true]));
    assert_eq!(
        vm.eval("return world").unwrap(),
        json!({"hour": 21, "minute": 30, "weather": "rain", "traffic": false})
    );
    // Before the start: the grid spot, the first checkpoint as the one beam,
    // and the rest on the map.
    let kinds = "local l = marks[#marks] local k = {} for i, m in l do k[i] = m.kind end return k";
    assert_eq!(vm.eval(kinds).unwrap(), json!(["grid", "next", "after"]));
    // Counting down: the server started half a round trip (50 ms) earlier.
    tell(&vm, "race:countdown", &[json!(1), json!(3000)]);
    frame(&vm, 0.0);
    frame(&vm, 1.0);
    frame(&vm, 2.0);
    assert_eq!(
        vm.eval("return notes").unwrap(),
        json!(["You joined the airport race.", "3", "2", "1"])
    );
    assert_eq!(vm.eval("return holds").unwrap(), json!([true]));
    frame(&vm, 2.96);
    assert_eq!(vm.eval("return notes[#notes]").unwrap(), json!("GO!"));
    // Let go at GO, once.
    frame(&vm, 3.5);
    assert_eq!(vm.eval("return holds").unwrap(), json!([true, false]));
    // The finish is the one after: on the map, not yet a beam.
    assert_eq!(vm.eval(kinds).unwrap(), json!(["next", "after"]));
    // Through the first checkpoint: claimed once, and the marks move on.
    vm.load("p", "pos = {x=3, y=95, z=1}").unwrap();
    frame(&vm, 10.0);
    frame(&vm, 10.1);
    assert_eq!(
        vm.eval("return emitted").unwrap(),
        json!([["race:hit", 1, 2]])
    );
    assert_eq!(vm.eval(kinds).unwrap(), json!(["finish"]));
    // A late acknowledgement changes nothing; a refusal puts us back.
    tell(&vm, "race:progress", &[json!(1), json!(3), json!(true)]);
    assert_eq!(vm.eval(kinds).unwrap(), json!(["finish"]));
    tell(&vm, "race:progress", &[json!(1), json!(2), json!(false)]);
    assert_eq!(vm.eval(kinds).unwrap(), json!(["next", "after"]));
    frame(&vm, 10.2);
    assert_eq!(vm.eval("return #emitted").unwrap(), json!(2));
    // Ghosts until ten seconds after GO, then each car solid once apart.
    assert_eq!(vm.eval("return ghosts").unwrap(), json!([true]));
    // The server says we finished: no marks left, the result in the HUD.
    tell(
        &vm,
        "race:finish",
        &[json!(1), json!(1), json!("P1"), json!(1), json!(61250)],
    );
    assert_eq!(vm.eval("return #marks[#marks]").unwrap(), json!(0));
    assert_eq!(
        vm.eval("return notes[#notes]").unwrap(),
        json!("You finished 1st in 1:01.2!")
    );
    // Finished: free to leave the car.
    assert_eq!(vm.eval("return seats").unwrap(), json!([102, false]));
    frame(&vm, 11.0);
    assert_eq!(
        vm.eval("return hud[2].spans[2][2]").unwrap(),
        json!("1st 1:01.2")
    );
    assert_eq!(vm.eval("return ghosts").unwrap(), json!([true]));
    frame(&vm, 12.97);
    assert_eq!(vm.eval("return ghosts").unwrap(), json!([true, false]));
    // Another race's end is not ours; ours clears everything (the car forgotten).
    tell(&vm, "race:end", &[json!(9), json!("x")]);
    assert!(vm.eval("return hud ~= nil").unwrap().as_bool().unwrap());
    tell(
        &vm,
        "race:end",
        &[json!(1), json!("Everyone has finished.")],
    );
    assert_eq!(
        vm.eval("return {hud == nil, notes[#notes], world == nil, seats[#seats]}").unwrap(),
        json!([true, "Everyone has finished.", true, false])
    );
}

#[test]
fn a_racer_who_gets_out_goes_back_to_their_last_checkpoint() {
    let vm = client_with(
        true,
        "respawns, done, wrecked = {}, 0, 0
        race.respawn = function(at, now) table.insert(respawns, {at or false, now or false}) return true end
        race.resets = function() return done, wrecked end",
    );
    let track = json!([[0, 0, 0], [0, 100, 0], [0, 200, 0]]);
    tell(&vm, "race:track", &[json!(1), track, json!(12), json!([0, -6, 0]), json!("airport"), json!(false)]);
    tell(&vm, "race:car", &[json!(1), json!(102)]);
    tell(&vm, "race:countdown", &[json!(1), json!(1000)]);
    frame(&vm, 0.0);
    // Before GO: no reset point (out of the car, they are put back in it where it is).
    assert_eq!(vm.eval("return #respawns").unwrap(), json!(0));
    frame(&vm, 1.0);
    // From GO: the grid, facing up the track.
    assert_eq!(
        vm.eval("return respawns").unwrap(),
        json!([[{"x": 0, "y": -6, "z": 0, "heading": 0}, false]])
    );
    // Once the server agrees the first checkpoint: there, facing the next.
    tell(&vm, "race:progress", &[json!(1), json!(3), json!(true)]);
    assert_eq!(
        vm.eval("return respawns[#respawns]").unwrap(),
        json!([{"x": 0, "y": 100, "z": 0, "heading": 0}, false])
    );
    // The host put us back: a ghost for a moment.
    vm.load("p", "done = 1").unwrap();
    frame(&vm, 2.0);
    assert_eq!(vm.eval("return {ghosts[#ghosts], notes[#notes]}").unwrap(), json!([true, "Back at your last checkpoint."]));
    // Wrecked: the server is asked for a new car, once.
    vm.load("p", "done, wrecked = 2, 1").unwrap();
    frame(&vm, 2.5);
    frame(&vm, 2.6);
    assert_eq!(
        vm.eval("local out = {} for _, e in emitted do if e[1] == 'race:wrecked' then table.insert(out, e) end end return out").unwrap(),
        json!([["race:wrecked", 1]])
    );
    // The server sends us back: at once, to the point it names.
    tell(&vm, "race:back", &[json!(1), json!(2)]);
    assert_eq!(
        vm.eval("return respawns[#respawns]").unwrap(),
        json!([{"x": 0, "y": -6, "z": 0, "heading": 0}, true])
    );
    // The race over: no reset point.
    tell(&vm, "race:end", &[json!(1), json!("Everyone has finished.")]);
    assert_eq!(vm.eval("return respawns[#respawns]").unwrap(), json!([false, false]));
}

#[test]
fn in_a_ghost_race_the_cars_never_turn_solid() {
    let vm = client_with(
        true,
        "respawns, done, wrecked = {}, 0, 0
        race.respawn = function(at, now) table.insert(respawns, {at or false, now or false}) return true end
        race.resets = function() return done, wrecked end",
    );
    let track = json!([[0, 0, 0], [0, 100, 0], [0, 200, 0]]);
    tell(
        &vm,
        "race:track",
        &[json!(1), track, json!(12), json!([0, -6, 0]), json!("airport"), json!({"hour": 12, "minute": 0, "weather": "clear", "ghost": true})],
    );
    tell(&vm, "race:car", &[json!(1), json!(102)]);
    tell(&vm, "race:countdown", &[json!(1), json!(1000)]);
    frame(&vm, 0.0);
    frame(&vm, 1.0);
    // Long past the ten seconds, and after a reset's moment: still ghosts.
    frame(&vm, 20.0);
    vm.load("p", "done = 1").unwrap();
    frame(&vm, 21.0);
    frame(&vm, 30.0);
    assert_eq!(vm.eval("return ghosts").unwrap(), json!([true, true]));
    // The race over: solid again.
    tell(&vm, "race:end", &[json!(1), json!("Everyone has finished.")]);
    assert_eq!(vm.eval("return ghosts[#ghosts]").unwrap(), json!(false));
}

#[test]
fn the_client_draws_the_race_in_the_games_look_where_the_host_can() {
    let vm = client_with(true, "drawing = true race.hud = function(t) look = t return drawing end");
    let track = json!([[0, 0, 0], [0, 100, 0], [0, 200, 0]]);
    tell(&vm, "race:track", &[json!(1), track, json!(12), json!([0, -6, 0]), json!("airport"), json!(false)]);
    // In the lobby: the text panel.
    frame(&vm, 0.0);
    assert_eq!(vm.eval("return hud ~= nil").unwrap(), json!(true));
    // Counting down: the look, at nothing yet, and no text panel.
    tell(&vm, "race:countdown", &[json!(1), json!(1000)]);
    // (The panel is redrawn five times a second.)
    frame(&vm, 0.3);
    assert_eq!(
        vm.eval("return look").unwrap(),
        json!({"progress": 0, "place": 1, "racers": 1, "ms": 0, "running": false})
    );
    assert_eq!(vm.eval("return hud").unwrap(), json!(null));
    // Racing, halfway to the first of two equal legs: a quarter of the way,
    // the clock running; second of two by the standings.
    frame(&vm, 1.0);
    tell(
        &vm,
        "race:standings",
        &[json!(1), json!("running"), json!([{"place": 1, "id": 7, "name": "P7", "cp": 2}, {"place": 2, "id": 1, "name": "P1", "cp": 2}])],
    );
    vm.load("p", "pos = {x=0, y=50, z=0}").unwrap();
    frame(&vm, 2.0);
    assert_eq!(vm.eval("return {look.progress, look.place, look.racers, look.running}").unwrap(), json!([0.25, 2, 2, true]));
    assert_eq!(vm.eval("return look.ms > 0").unwrap(), json!(true));
    // Finished: all the way, the time stopped at the server's.
    tell(&vm, "race:finish", &[json!(1), json!(1), json!("P1"), json!(2), json!(61250)]);
    frame(&vm, 3.0);
    assert_eq!(vm.eval("return {look.progress, look.place, look.ms, look.running}").unwrap(), json!([1, 2, 61250, false]));
    // A host that stops drawing it: the text panel again.
    vm.load("d", "drawing = false").unwrap();
    frame(&vm, 4.0);
    assert_eq!(vm.eval("return hud ~= nil").unwrap(), json!(true));
    // Over: taken away.
    tell(&vm, "race:end", &[json!(1), json!("Everyone has finished.")]);
    assert_eq!(vm.eval("return look").unwrap(), json!(null));
}

#[test]
fn the_client_uses_the_games_own_notices_where_there_are_some() {
    let vm = client_with(
        true,
        "said = {}
        ui.game_notice = function(kind, title, line, seconds) table.insert(said, {kind, title, line or false, seconds}) return true end",
    );
    let track = json!([[0, 0, 0], [0, 100, 0], [0, 200, 0]]);
    tell(&vm, "race:track", &[json!(1), track, json!(12), json!([0, -6, 0]), json!("airport"), json!(false)]);
    tell(&vm, "race:countdown", &[json!(1), json!(1000)]);
    frame(&vm, 0.0);
    frame(&vm, 1.0);
    // Through the checkpoint: a tip, for the game's sound; the finish line
    // has its own notice.
    vm.load("p", "pos = {x=3, y=95, z=1}").unwrap();
    frame(&vm, 2.0);
    vm.load("p", "pos = {x=0, y=198, z=1}").unwrap();
    frame(&vm, 3.0);
    tell(&vm, "race:finish", &[json!(1), json!(1), json!("P1"), json!(1), json!(61250)]);
    assert_eq!(
        vm.eval("return said").unwrap(),
        json!([
            ["tip", "You joined the airport race. Get out of the car to go back to your last checkpoint.", false, 6],
            ["big", "1", false, 0.9],
            ["big", "GO!", "airport", 1.5],
            ["tip", "Checkpoint 1 / 1", false, 2],
            ["big", "1st", "1:01.2", 8]
        ])
    );
    // None of it in sixm's own.
    assert_eq!(vm.eval("return #notes").unwrap(), json!(0));
    // A game without them: sixm's own.
    vm.load("p", "ui.game_notice = function() return false end").unwrap();
    tell(&vm, "race:end", &[json!(1), json!("Everyone has finished.")]);
    assert_eq!(vm.eval("return notes").unwrap(), json!(["Everyone has finished."]));
}

#[test]
fn an_admin_places_a_races_organizer_and_can_put_them_back() {
    let vm = server();
    define(&vm);
    run(&vm, 1, "edit airport");
    vm.load("p", "at(1, -10, 0)").unwrap();
    run(&vm, 1, "organizer");
    assert_eq!(last_said(&vm, 1), "The organizer stands here, facing the start line. /race organizer start puts them back beside it.");
    run(&vm, 1, "save");
    assert_eq!(vm.eval("return saved.races.airport.organizer").unwrap(), json!([-10, 0, 0]));
    // Facing the start line, to the east.
    assert_eq!(
        vm.eval("local s = sent_named('race:starts') return s[#s][3][1].organizer").unwrap(),
        json!({"x": -10, "y": 0, "z": 0, "heading": 270})
    );
    run(&vm, 1, "edit airport");
    assert!(last_said(&vm, 1).contains(", its organizer placed."));
    run(&vm, 1, "organizer start");
    run(&vm, 1, "save");
    assert_eq!(vm.eval("return saved.races.airport.organizer == nil").unwrap(), json!(true));
    // Only while defining a race.
    run(&vm, 1, "organizer");
    assert!(last_said(&vm, 1).contains("/race new"));
}

#[test]
fn a_race_opens_at_its_organizer_far_from_the_start() {
    let vm = server();
    define(&vm);
    run(&vm, 1, "edit airport");
    vm.load("p", "at(1, 500, 0)").unwrap();
    run(&vm, 1, "organizer");
    run(&vm, 1, "save");
    // Neither at the start nor the organizer: nothing opens.
    vm.load("m", "at(2, 250, 0)").unwrap();
    open(&vm, 2, "airport");
    assert_eq!(last_said(&vm, 2), "Go to the race's organizer to open it.");
    // At the organizer: it opens.
    vm.load("m", "at(2, 503, 2)").unwrap();
    open(&vm, 2, "airport");
    assert_eq!(
        vm.eval("return chat()").unwrap(),
        json!(["P2 is starting the airport race! Type /race join in the next 60 seconds to take part."])
    );
}

/// A client whose host makes organizers, with every key it reads faked.
fn organizer_client() -> Vm {
    client_with(
        true,
        "organizers, keys, captured = {}, {}, false
        race.organizers = function(l) table.insert(organizers, l) return true end
        input.pressed = function(k) return keys[k] == true end
        input.capture = function(on) captured = on end",
    )
}

#[test]
fn the_client_stands_organizers_and_browses_their_races() {
    let vm = organizer_client();
    tell(
        &vm,
        "race:starts",
        &[
            json!([
                {"name": "airport", "x": 0, "y": 50, "z": 0, "organizer": {"x": 6, "y": 50, "z": 0, "heading": 90},
                    "checkpoints": 3, "car": "tulip", "time": "21:30", "weather": "rain", "ghost": true},
                {"name": "docks", "x": 0, "y": 60, "z": 0, "organizer": {"x": 7, "y": 51, "z": 0, "heading": 0},
                    "checkpoints": 5, "car": "tulip", "time": "12:00", "weather": "clear"},
                {"name": "hills", "x": 500, "y": 0, "z": 0, "organizer": {"x": 505, "y": 0, "z": 0, "heading": 180}}
            ]),
            json!(false),
        ],
    );
    // One person for the two races whose organizers stand close, one for the other.
    assert_eq!(
        vm.eval("return organizers[#organizers]").unwrap(),
        json!([{"x": 6, "y": 50, "z": 0, "heading": 90}, {"x": 505, "y": 0, "z": 0, "heading": 180}])
    );
    // At the start line, not the organizer: nothing.
    vm.load("p", "pos = {x=0, y=50, z=0}").unwrap();
    frame(&vm, 1.0);
    assert_eq!(vm.eval("return hud == nil").unwrap(), json!(true));
    // At the organizer: the prompt; E opens their races, and the game loses its keys.
    vm.load("p", "pos = {x=6, y=48, z=0}").unwrap();
    frame(&vm, 2.0);
    assert_eq!(vm.eval("return {hud[2].spans[1][2], hud[3].spans[1][2]}").unwrap(), json!(["Press E to browse races", "2 races here"]));
    vm.load("p", "keys.e = true").unwrap();
    frame(&vm, 3.0);
    assert_eq!(vm.eval("return captured").unwrap(), json!(true));
    vm.load("p", "keys.e = false").unwrap();
    frame(&vm, 3.1);
    let rows = "local out = {} for i, r in hud do local line = '' for _, s in r.spans do line ..= s[2] end out[i] = line end return out";
    assert_eq!(
        vm.eval(rows).unwrap(),
        json!(["Race organizer", "> airport", "  docks", "", "Checkpoints3", "Cartulip", "Time21:30, rain", "No collisions", "",
            "E to start it", "Up/Down to choose, Esc to leave"])
    );
    // Down chooses the next; E starts it, and gives the keys back.
    vm.load("p", "keys.down = true").unwrap();
    frame(&vm, 3.5);
    vm.load("p", "keys.down = false").unwrap();
    frame(&vm, 3.6);
    assert_eq!(vm.eval("return {hud[2].spans[1][2], hud[3].spans[1][2], hud[5].spans[2][2]}").unwrap(), json!(["  airport", "> docks", "5"]));
    vm.load("p", "keys.e = true").unwrap();
    frame(&vm, 4.0);
    assert_eq!(vm.eval("return emitted").unwrap(), json!([["race:open", "docks"]]));
    assert_eq!(vm.eval("return captured").unwrap(), json!(false));
    // Open: browsing starts on it, and says so; Esc leaves.
    vm.load("p", "keys.e = false").unwrap();
    tell(&vm, "race:starts", &[vm.eval("return {}").unwrap(), json!(false)]);
    tell(
        &vm,
        "race:starts",
        &[
            json!([
                {"name": "airport", "x": 0, "y": 50, "z": 0, "organizer": {"x": 6, "y": 50, "z": 0, "heading": 90}},
                {"name": "docks", "x": 0, "y": 60, "z": 0, "organizer": {"x": 7, "y": 51, "z": 0, "heading": 0}}
            ]),
            json!("docks"),
        ],
    );
    frame(&vm, 5.0);
    assert_eq!(vm.eval("return hud[3].spans[1][2]").unwrap(), json!("The docks race is open"));
    vm.load("p", "keys.e = true").unwrap();
    frame(&vm, 6.0);
    vm.load("p", "keys.e = false").unwrap();
    frame(&vm, 6.1);
    assert_eq!(vm.eval("return {hud[3].spans[1][2], hud[3].spans[2][2], hud[7].spans[1][2]}").unwrap(), json!(["> docks", "open", "E to join it"]));
    vm.load("p", "keys.escape = true").unwrap();
    frame(&vm, 6.5);
    assert_eq!(vm.eval("return captured").unwrap(), json!(false));
    // Walking away while browsing gives the keys back too.
    vm.load("p", "keys.escape = false keys.e = true").unwrap();
    frame(&vm, 7.0);
    assert_eq!(vm.eval("return captured").unwrap(), json!(true));
    vm.load("p", "keys.e = false pos = {x=40, y=48, z=0}").unwrap();
    frame(&vm, 7.5);
    assert_eq!(vm.eval("return {captured, hud == nil}").unwrap(), json!([false, true]));
}

/// The out-of-race marks last sent, as `kind x label`.
const MARK_LIST: &str = "local out = {} for i, m in marks[#marks] do out[i] = m.kind .. ' ' .. m.x .. ' ' .. m.label end return out";

#[test]
fn a_races_blip_is_on_its_organizer_and_a_start_without_one_keeps_its_marker() {
    let starts = json!([
        {"name": "airport", "x": 0, "y": 50, "z": 0, "organizer": {"x": 6, "y": 50, "z": 0, "heading": 90}},
        {"name": "docks", "x": 0, "y": 60, "z": 0, "organizer": {"x": 7, "y": 51, "z": 0, "heading": 0}},
        {"name": "hills", "x": 500, "y": 0, "z": 0, "organizer": {"x": 505, "y": 0, "z": 0, "heading": 180}},
        {"name": "pier", "x": 900, "y": 0, "z": 0}
    ]);
    // Organizers standing: one blip each, the person the marker; a race
    // without one keeps its start's.
    let vm = organizer_client();
    tell(&vm, "race:starts", &[starts.clone(), json!(false)]);
    assert_eq!(
        vm.eval(MARK_LIST).unwrap(),
        json!(["organizer 6 Races: 2", "organizer 505 Race: hills", "start 900 Race: pier"])
    );
    // A host that cannot stand them: every start marked, as before.
    let vm = client_with(true, "race.organizers = function() return false end");
    tell(&vm, "race:starts", &[starts.clone(), json!(false)]);
    assert_eq!(
        vm.eval(MARK_LIST).unwrap(),
        json!(["start 0 Race: airport", "start 0 Race: docks", "start 500 Race: hills", "start 900 Race: pier"])
    );
    // A host that stands them but has no organizer marks: the starts, once asked.
    let vm = client_with(
        true,
        "race.organizers = function() return true end
        race.marks = function(l) for _, m in l do if m.kind == 'organizer' then error('unknown kind') end end table.insert(marks, l) return true end",
    );
    tell(&vm, "race:starts", &[starts, json!(false)]);
    assert_eq!(vm.eval("return #marks").unwrap(), json!(1));
    assert_eq!(vm.eval("return marks[1][1].kind").unwrap(), json!("start"));
}

#[test]
fn a_client_that_makes_organizers_still_opens_races_from_an_older_server() {
    let vm = organizer_client();
    tell(&vm, "race:starts", &[json!([{"name": "airport", "x": 0, "y": 50, "z": 0}]), json!(false)]);
    assert_eq!(vm.eval("return #organizers[#organizers]").unwrap(), json!(0));
    vm.load("p", "pos = {x=2, y=47, z=0} keys.e = true").unwrap();
    frame(&vm, 2.0);
    assert_eq!(vm.eval("return hud[2].spans[1][2]").unwrap(), json!("Press E to start it"));
    assert_eq!(vm.eval("return emitted").unwrap(), json!([["race:open", "airport"]]));
}

#[test]
fn the_client_shows_race_starts_and_opens_one_at_its_start() {
    let vm = client(true);
    tell(&vm, "race:starts", &[json!([{"name": "airport", "x": 0, "y": 50, "z": 0}]), json!(false)]);
    assert_eq!(
        vm.eval("local m = marks[#marks][1] return {#marks[#marks], m.kind, m.label}").unwrap(),
        json!([1, "start", "Race: airport"])
    );
    // The script asked for the starts when it started.
    assert_eq!(vm.eval("return asked").unwrap(), json!([["race:ask"]]));
    // Away from it: no prompt.
    frame(&vm, 1.0);
    assert_eq!(vm.eval("return hud == nil").unwrap(), json!(true));
    // At it: the prompt, and E asks the server to open it, once.
    vm.load("p", "pos = {x=2, y=47, z=0}; pressed = true").unwrap();
    frame(&vm, 2.0);
    frame(&vm, 2.5);
    assert_eq!(vm.eval("return hud[2].spans[1][2]").unwrap(), json!("Press E to start it"));
    assert_eq!(vm.eval("return emitted").unwrap(), json!([["race:open", "airport"]]));
    // Open to join: the prompt says so.
    tell(&vm, "race:starts", &[json!([{"name": "airport", "x": 0, "y": 50, "z": 0}]), json!("airport")]);
    frame(&vm, 5.0);
    assert_eq!(vm.eval("return hud[2].spans[1][2]").unwrap(), json!("Press E to join it"));
    // In a race, the starts leave the map.
    tell(&vm, "race:track", &[json!(4), json!([[0, 50, 0], [0, 150, 0]]), json!(12), json!([0, 44, 0]), json!("airport"), json!(false)]);
    assert_eq!(vm.eval("local k = {} for i, m in marks[#marks] do k[i] = m.kind end return k").unwrap(), json!(["grid", "finish"]));
}

#[test]
fn defining_a_race_shows_it_and_e_or_d_pad_left_adds_a_point() {
    let vm = client(true);
    tell(&vm, "race:draft", &[json!("docks"), json!(0), json!(false)]);
    frame(&vm, 1.0);
    assert_eq!(vm.eval("return hud[2].spans[1][2]").unwrap(), json!("E: set the start line"));
    // A press asks once, however long it is seen.
    vm.load("p", "pressed = true").unwrap();
    frame(&vm, 2.0);
    frame(&vm, 2.1);
    assert_eq!(vm.eval("return emitted").unwrap(), json!([["race:cp"]]));
    vm.load("p", "pressed = false").unwrap();
    tell(&vm, "race:draft", &[json!("docks"), json!(3), json!(true)]);
    frame(&vm, 3.0);
    assert_eq!(vm.eval("return {hud[2].spans[2][2], hud[3].spans[1][2]}").unwrap(), json!(["3", "E: add a checkpoint"]));
    // D-pad left does the same, on a pad sixm reads.
    vm.load("p", "pad = 'left'").unwrap();
    frame(&vm, 4.0);
    vm.load("p", "pad = nil").unwrap();
    assert_eq!(vm.eval("return #emitted").unwrap(), json!(2));
    // Done: the panel goes, and E is the game's again.
    tell(&vm, "race:draft", &[json!(null)]);
    assert_eq!(vm.eval("return hud == nil").unwrap(), json!(true));
    vm.load("p", "pressed = true").unwrap();
    frame(&vm, 5.0);
    assert_eq!(vm.eval("return #emitted").unwrap(), json!(2));
}

#[test]
fn an_older_host_gets_the_race_marks_without_starts() {
    let vm = Vm::new("race", Limits::CLIENT, |_| {}).unwrap();
    vm.load("fixture", CLIENT_FIXTURE).unwrap();
    vm.load(
        "engine",
        "race = {marks=function(l) if #l > 4 then error('at most 4 race marks') end for _, m in l do if m.kind == 'start' then error('unknown kind') end end table.insert(marks, l) return true end}",
    )
    .unwrap();
    vm.load("client.luau", CLIENT).unwrap();
    tell(&vm, "race:starts", &[json!([{"name": "airport", "x": 0, "y": 50, "z": 0}]), json!(false)]);
    assert_eq!(vm.eval("return #marks").unwrap(), json!(1));
    assert_eq!(vm.eval("return #marks[1]").unwrap(), json!(0));
}

#[test]
fn a_race_does_not_restore_a_finished_scene_or_override_a_fresh_join() {
    let vm = server();
    define(&vm);
    vm.load("scene", "people[2].zone = 1002").unwrap();
    open(&vm, 2, "airport");
    run(&vm, 2, "leave");
    assert_eq!(vm.eval("return people[2].zone").unwrap(), json!(1));
    open(&vm, 2, "airport");
    assert!(vm.fire_net("sixm:mode", Some(2), &[json!(false)]).is_empty());
    assert_eq!(vm.eval("return people[2].zone").unwrap(), json!(ZONE + 2));
    run(&vm, 2, "leave");
    assert_eq!(vm.eval("return people[2].zone").unwrap(), json!(0));
    vm.load("home", "people[2].zone = 7").unwrap();
    open(&vm, 2, "airport");
    vm.load("drop", "away = people[2]; people[2] = nil").unwrap();
    let p = json!({"id":2, "key":"k2"});
    assert!(vm.fire("player_left", std::slice::from_ref(&p)).is_empty());
    vm.load("back", "people[2] = away; people[2].zone = 0").unwrap();
    assert!(vm.fire("player_joined", &[p]).is_empty());
    assert_eq!(vm.eval("return people[2].zone").unwrap(), json!(0));
}

#[test]
fn an_older_client_races_without_map_marks() {
    let vm = client(false);
    tell(
        &vm,
        "race:track",
        &[
            json!(1),
            json!([[0, 0, 0], [0, 100, 0]]),
            json!(12),
            json!(false),
            json!("P1"),
        ],
    );
    tell(&vm, "race:countdown", &[json!(1), json!(3000)]);
    frame(&vm, 3.0);
    frame(&vm, 4.0);
    assert_eq!(
        vm.eval("return {hud[3].spans[2][2], hud[4].spans[2][2]}").unwrap(),
        json!(["0/1", "100 m"])
    );
    vm.load("p", "pos = {x=0, y=100, z=0}").unwrap();
    frame(&vm, 5.0);
    frame(&vm, 5.5);
    // Through it: one of one, counted at once.
    assert_eq!(vm.eval("return hud[3].spans[2][2]").unwrap(), json!("1/1"));
    assert_eq!(
        vm.eval("return emitted").unwrap(),
        json!([["race:hit", 1, 2]])
    );
}

#[test]
fn the_client_browses_an_organizers_races_in_the_games_own_menu() {
    let vm = client_with(
        true,
        "organizers, keys, captured, menus, lit = {}, {}, false, {}, {}
        race.organizers = function(l) table.insert(organizers, l) return true end
        race.menu = function(rows, hl) table.insert(menus, {rows = rows, hl = hl}) return true end
        race.menu_highlight = function(n) table.insert(lit, n) return true end
        race.menu_ok = function() return true end
        input.pressed = function(k) return keys[k] == true end
        input.capture = function(on) captured = on end",
    );
    tell(
        &vm,
        "race:starts",
        &[
            json!([
                {"name": "airport", "x": 0, "y": 50, "z": 0, "organizer": {"x": 6, "y": 50, "z": 0, "heading": 90},
                    "checkpoints": 3, "car": "tulip"},
                {"name": "docks", "x": 0, "y": 60, "z": 0, "organizer": {"x": 7, "y": 51, "z": 0, "heading": 0},
                    "checkpoints": 5}
            ]),
            json!(false),
        ],
    );
    vm.load("p", "pos = {x=6, y=48, z=0}").unwrap();
    frame(&vm, 2.0);
    vm.load("p", "keys.e = true").unwrap();
    frame(&vm, 3.0);
    vm.load("p", "keys.e = false").unwrap();
    frame(&vm, 3.1);
    // The races in the game's menu, once; the card beside it has the chosen one's details.
    assert_eq!(vm.eval("return menus").unwrap(), json!([{"rows": ["airport", "docks"], "hl": 1}]));
    let rows = "local out = {} for i, r in hud do local line = '' for _, s in r.spans do line ..= s[2] end out[i] = line end return out";
    assert_eq!(
        vm.eval(rows).unwrap(),
        json!(["airport", "Checkpoints3", "Cartulip", "", "E to start it", "Up/Down to choose, Esc to leave"])
    );
    // Down moves the game's highlight, not the rows.
    vm.load("p", "keys.down = true").unwrap();
    frame(&vm, 3.5);
    vm.load("p", "keys.down = false").unwrap();
    frame(&vm, 3.6);
    assert_eq!(vm.eval("return {#menus, lit}").unwrap(), json!([1, [2]]));
    assert_eq!(vm.eval("return hud[1].spans[1][2]").unwrap(), json!("docks"));
    // E starts it and closes the menu.
    vm.load("p", "keys.e = true").unwrap();
    frame(&vm, 4.0);
    assert_eq!(vm.eval("return emitted").unwrap(), json!([["race:open", "docks"]]));
    assert_eq!(vm.eval("return {#menus, menus[2].rows == nil, captured}").unwrap(), json!([2, true, false]));
}

#[test]
fn the_client_talks_to_an_organizer_the_games_way() {
    let vm = client_with(
        true,
        "organizers, keys, captured, menus, lit, prompts, tips = {}, {}, false, {}, {}, {}, {}
        focus, hit, button = nil, false, nil
        race.organizers = function(l) table.insert(organizers, l) return true end
        race.menu = function(rows, hl) table.insert(menus, {rows = rows, hl = hl}) return true end
        race.menu_highlight = function(n) table.insert(lit, n) return true end
        race.menu_ok = function() return true end
        race.focused = function() return focus end
        race.prompt = function(w, b) table.insert(prompts, {w or false, b or false}) return true end
        race.prompt_pressed = function() local h = hit hit = false return h end
        race.menu_pressed = function() local b = button button = nil return b end
        ui.game_notice = function(kind, title, line) table.insert(tips, {kind, title, line or false}) return true end
        input.pressed = function(k) return keys[k] == true end
        input.capture = function(on) captured = on end",
    );
    tell(
        &vm,
        "race:starts",
        &[
            json!([
                {"name": "airport", "x": 0, "y": 50, "z": 0, "organizer": {"x": 6, "y": 50, "z": 0, "heading": 90},
                    "checkpoints": 3, "car": "tulip"},
                {"name": "docks", "x": 0, "y": 60, "z": 0, "organizer": {"x": 7, "y": 51, "z": 0, "heading": 0},
                    "checkpoints": 5, "car": "98616824b640027a"}
            ]),
            json!(false),
        ],
    );
    // Near: the game's prompt to focus on them, and none of sixm's panel.
    vm.load("p", "pos = {x=6, y=48, z=0}").unwrap();
    frame(&vm, 2.0);
    assert_eq!(vm.eval("return {prompts, hud == nil}").unwrap(), json!([[["Race organizer", "focus"]], true]));
    // E does nothing until they are focused on; focused, the prompt is to browse.
    vm.load("p", "keys.e = true").unwrap();
    frame(&vm, 2.5);
    vm.load("p", "keys.e = false focus = 1").unwrap();
    frame(&vm, 3.0);
    assert_eq!(vm.eval("return {#menus, prompts[#prompts]}").unwrap(), json!([0, ["Browse races", false]]));
    // Its button opens their races in the game's menu, the details in its tip; the game keeps its keys.
    vm.load("p", "hit = true").unwrap();
    frame(&vm, 3.2);
    frame(&vm, 3.3);
    assert_eq!(vm.eval("return {menus[1].rows, prompts[#prompts][1], captured}").unwrap(), json!([["airport", "docks"], false, false]));
    assert_eq!(vm.eval("return tips[#tips]").unwrap(), json!(["tip", "airport", "3 checkpoints · tulip"]));
    // The game's down button moves the highlight; a car known only by its hash is left out.
    vm.load("p", "button = 'down'").unwrap();
    frame(&vm, 3.5);
    assert_eq!(vm.eval("return {lit, tips[#tips]}").unwrap(), json!([[2], ["tip", "docks", "5 checkpoints"]]));
    // Accept starts it, closing the menu and the tip.
    vm.load("p", "button = 'accept'").unwrap();
    frame(&vm, 4.0);
    assert_eq!(vm.eval("return emitted").unwrap(), json!([["race:open", "docks"]]));
    assert_eq!(vm.eval("return {menus[#menus].rows == nil, tips[#tips]}").unwrap(), json!([true, ["tip", "", false]]));
    // Walking away takes the prompt down.
    vm.load("p", "pos = {x=60, y=48, z=0}").unwrap();
    frame(&vm, 5.0);
    assert_eq!(vm.eval("return prompts[#prompts]").unwrap(), json!([false, false]));
}

#[test]
fn an_organizers_own_interaction_opens_their_races() {
    let vm = client_with(
        true,
        "organizers, keys, captured, menus, prompts, offered = {}, {}, false, {}, {}, {}
        pressed_on, button = nil, nil
        race.organizers = function(l) table.insert(organizers, l) return true end
        race.menu = function(rows, hl) table.insert(menus, {rows = rows, hl = hl}) return true end
        race.menu_highlight = function(n) return true end
        race.menu_ok = function() return true end
        race.focused = function() return nil end
        race.prompt = function(w, b) table.insert(prompts, {w or false, b or false}) return true end
        race.prompt_pressed = function() return false end
        race.menu_pressed = function() local b = button button = nil return b end
        race.organizer_prompt = function(w) table.insert(offered, w or false) return true end
        race.organizer_pressed = function() local p = pressed_on pressed_on = nil return p end
        input.pressed = function(k) return keys[k] == true end
        input.capture = function(on) captured = on end",
    );
    tell(
        &vm,
        "race:starts",
        &[
            json!([
                {"name": "airport", "x": 0, "y": 50, "z": 0, "organizer": {"x": 6, "y": 50, "z": 0, "heading": 90}},
                {"name": "hills", "x": 500, "y": 0, "z": 0, "organizer": {"x": 505, "y": 0, "z": 0, "heading": 180}}
            ]),
            json!(false),
        ],
    );
    // Every organizer has the game's interaction, asked for once; no prompt of sixm's own.
    vm.load("p", "pos = {x=6, y=46, z=0}").unwrap();
    frame(&vm, 1.0);
    frame(&vm, 1.5);
    assert_eq!(vm.eval("return {offered, #prompts, hud == nil}").unwrap(), json!([["Browse races"], 0, true]));
    // Pressed (5 m off, as near as the game shows it): their races in the game's menu.
    vm.load("p", "pressed_on = 1").unwrap();
    frame(&vm, 2.0);
    assert_eq!(vm.eval("return {menus[1].rows, captured}").unwrap(), json!([["airport"], false]));
    vm.load("p", "button = 'accept'").unwrap();
    frame(&vm, 3.0);
    assert_eq!(vm.eval("return emitted").unwrap(), json!([["race:open", "airport"]]));
    // In a race the organizers have none.
    tell(&vm, "race:track", &[json!(4), json!([[0, 50, 0], [0, 150, 0]]), json!(12), json!([0, 44, 0]), json!("airport"), json!(false)]);
    frame(&vm, 4.0);
    assert_eq!(vm.eval("return offered[#offered]").unwrap(), json!(false));
}

#[test]
fn the_lobby_is_shown_in_the_games_look_with_when_it_starts() {
    let vm = client_with(
        true,
        "tips = {}
        race.hud = function(t) look = t return true end
        race.lobby = function(t) lobby = t return true end
        ui.game_notice = function(kind, title, line) if kind == 'tip' then table.insert(tips, title) end return true end",
    );
    let track = json!([[0, 0, 0], [0, 100, 0], [0, 200, 0]]);
    tell(&vm, "race:track", &[json!(1), track, json!(12), json!([0, -6, 0]), json!("airport"), json!(false)]);
    // Before the server says when it starts: who is in, no time.
    frame(&vm, 0.5);
    assert_eq!(vm.eval("return {lobby.title, lobby.racers, lobby.ms == nil, hud == nil}").unwrap(), json!(["airport", 1, true, true]));
    let rows = json!([{"place": 1, "id": 7, "name": "P7", "cp": 0}, {"place": 2, "id": 1, "name": "P1", "cp": 0}]);
    tell(&vm, "race:standings", &[json!(1), json!("lobby"), rows, json!(43)]);
    // Then the time to the start, of how long it is open; no text panel, and
    // only the one tip, the one that said you joined.
    frame(&vm, 7.0);
    assert_eq!(vm.eval("return {lobby.racers, lobby.ms, lobby.total, hud == nil, #tips}").unwrap(), json!([2, 36500, 43000, true, 1]));
    // Counting down: the race HUD instead.
    tell(&vm, "race:countdown", &[json!(1), json!(3000)]);
    frame(&vm, 7.3);
    assert_eq!(vm.eval("return look.place").unwrap(), json!(2));
}

#[test]
fn the_lobby_standings_say_when_it_closes() {
    let vm = server();
    define(&vm);
    vm.load("m", "at(2, 3, 2)").unwrap();
    open(&vm, 2, "airport");
    tick(&vm, 15.0);
    tick(&vm, 16.0);
    tick(&vm, 17.0);
    tick(&vm, 18.0);
    let last = vm.eval("local s = sent_named('race:standings') local e = s[#s] return {e[4], e[6]}").unwrap();
    assert_eq!(last[0], json!("lobby"));
    let left = last[1].as_f64().unwrap();
    assert!(left > 0.0 && left <= 60.0, "{left}");
}

#[test]
fn the_server_comes_with_the_gellhorn_race_which_can_be_changed_or_deleted() {
    let vm = server_with_bundled();
    // On a new server, with nothing stored.
    run(&vm, 1, "list");
    assert!(last_said(&vm, 1).starts_with("Races: gellhorn."), "{}", last_said(&vm, 1));
    assert_eq!(
        vm.eval("for _, s in sent_named('race:starts') do for _, r in s[3] do if r.name == 'gellhorn' then return {r.checkpoints, r.ghost, r.organizer.x} end end end").unwrap(),
        json!([49, true, -6729.33])
    );
    // Saved again under its name, the saved one is used.
    run(&vm, 1, "edit gellhorn");
    run(&vm, 1, "time 21:00");
    run(&vm, 1, "save");
    assert_eq!(vm.eval("return saved.races.gellhorn.hour").unwrap(), json!(21));
    // Deleted, it stays deleted on this server.
    run(&vm, 1, "delete gellhorn");
    assert_eq!(vm.eval("return saved.races.gellhorn").unwrap(), json!(false));
    run(&vm, 1, "list");
    assert!(!last_said(&vm, 1).contains("gellhorn"), "{}", last_said(&vm, 1));
    // And a new one can take its name.
    run(&vm, 1, "new gellhorn");
    assert!(last_said(&vm, 1).starts_with("Defining the gellhorn race"), "{}", last_said(&vm, 1));
}

#[test]
fn a_race_stays_open_at_its_start_until_its_organizer_works() {
    let vm = client_with(
        true,
        "organizers, keys, captured, states = {}, {}, false, {'waiting'}
        race.organizers = function(l) table.insert(organizers, l) return true end
        race.organizer_states = function() return states end
        input.pressed = function(k) return keys[k] == true end
        input.capture = function(on) captured = on end",
    );
    tell(
        &vm,
        "race:starts",
        &[json!([{"name": "airport", "x": 0, "y": 50, "z": 0, "organizer": {"x": 40, "y": 50, "z": 0, "heading": 90}}]), json!(false)],
    );
    // Not made yet: E at the start line opens it, as without organizers.
    vm.load("p", "pos = {x=2, y=48, z=0}").unwrap();
    frame(&vm, 1.0);
    assert_eq!(vm.eval("return hud[2].spans[1][2]").unwrap(), json!("Press E to start it"));
    // Could not be made: the same, and the race is marked at its start again.
    vm.load("p", "states = {'failed'}").unwrap();
    frame(&vm, 2.0);
    assert_eq!(vm.eval("return hud[2].spans[1][2]").unwrap(), json!("Press E to start it"));
    assert_eq!(vm.eval(MARK_LIST).unwrap(), json!(["start 0 Race: airport"]));
    // Standing and working: they are the way in, and the start line asks nothing.
    vm.load("p", "states = {'ready'}").unwrap();
    frame(&vm, 3.0);
    assert_eq!(vm.eval("return hud == nil").unwrap(), json!(true));
    assert_eq!(vm.eval(MARK_LIST).unwrap(), json!(["organizer 40 Race: airport"]));
    vm.load("p", "pos = {x=40, y=48, z=0}").unwrap();
    frame(&vm, 4.0);
    assert_eq!(vm.eval("return hud[2].spans[1][2]").unwrap(), json!("Press E to browse races"));
}

const MENU_CLIENT: &str = "organizers, keys, captured, menus, lit, offered = {}, {}, false, {}, {}, {}
    pressed_on, button = nil, nil
    race.organizers = function(l) table.insert(organizers, l) return true end
    race.menu = function(rows, hl) table.insert(menus, {rows = rows, hl = hl}) return true end
    race.menu_highlight = function(n) table.insert(lit, n) return true end
    race.menu_ok = function() return true end
    race.focused = function() return nil end
    race.prompt = function() return true end
    race.prompt_pressed = function() return false end
    race.menu_pressed = function() local b = button button = nil return b end
    race.organizer_prompt = function(w) table.insert(offered, w or false) return true end
    race.organizer_pressed = function() local p = pressed_on pressed_on = nil return p end
    input.pressed = function(k) return keys[k] == true end
    input.capture = function(on) captured = on end";

fn races_at_one_organizer(n: usize) -> Json {
    Json::Array(
        (0..n)
            .map(|i| json!({"name": format!("r{i:02}"), "x": i as f64 * 20.0, "y": 50, "z": 0, "organizer": {"x": 6, "y": 50, "z": 0, "heading": 90}}))
            .collect(),
    )
}

#[test]
fn one_press_in_the_games_menu_counts_once() {
    let vm = client_with(true, MENU_CLIENT);
    tell(&vm, "race:starts", &[races_at_one_organizer(3), json!(false)]);
    vm.load("p", "pos = {x=6, y=46, z=0}").unwrap();
    frame(&vm, 1.0);
    vm.load("p", "pressed_on = 1").unwrap();
    frame(&vm, 2.0);
    assert_eq!(vm.eval("return menus[1].hl").unwrap(), json!(1));
    // The menu's button, then the same press read as the key a frame later.
    vm.load("p", "button = 'down'").unwrap();
    frame(&vm, 3.0);
    vm.load("p", "keys = {down = true}").unwrap();
    frame(&vm, 3.03);
    vm.load("p", "keys = {}").unwrap();
    frame(&vm, 3.06);
    assert_eq!(vm.eval("return lit").unwrap(), json!([2]));
    // A press of its own, later, counts.
    vm.load("p", "keys = {down = true}").unwrap();
    frame(&vm, 4.0);
    assert_eq!(vm.eval("return lit").unwrap(), json!([2, 3]));
}

#[test]
fn more_races_than_the_games_menu_shows_are_all_listed_in_the_panel() {
    let vm = client_with(true, MENU_CLIENT);
    tell(&vm, "race:starts", &[races_at_one_organizer(13), json!(false)]);
    vm.load("p", "pos = {x=6, y=46, z=0}").unwrap();
    frame(&vm, 1.0);
    vm.load("p", "pressed_on = 1").unwrap();
    frame(&vm, 2.0);
    // Not the game's menu, which would show 12: the panel, with all 13
    // (title, 13 races, a gap, checkpoints, a gap, what E does, the keys).
    assert_eq!(vm.eval("return {#menus, captured, #hud}").unwrap(), json!([0, true, 19]));
    // The last one can be chosen, and is the one seen.
    vm.load("p", "keys = {up = true}").unwrap();
    frame(&vm, 3.0);
    vm.load("p", "keys = {e = true}").unwrap();
    frame(&vm, 4.0);
    assert_eq!(vm.eval("return emitted").unwrap(), json!([["race:open", "r12"]]));
}

#[test]
fn a_hosts_own_races_come_before_the_ones_that_came_with_the_server() {
    // Sixteen of the host's own, all named after gellhorn in the list's order.
    let vm = Vm::new("race", Limits::SERVER, |_| {}).unwrap();
    vm.load("fixture", SERVER_FIXTURE).unwrap();
    vm.load(
        "p",
        "saved.races = {}
        for i = 1, 16 do saved.races[string.format('z%02d', i)] = {points = {{0, i * 10, 0}, {0, i * 10 + 100, 0}}, hour = 12, minute = 0} end",
    )
    .unwrap();
    vm.load("races.luau", BUNDLED).unwrap();
    vm.load("server.luau", SERVER).unwrap();
    run(&vm, 1, "list");
    let shown = vm.eval("local s = sent_named('race:starts') local out = {} for i, r in s[#s][3] do out[i] = r.name end return out").unwrap();
    let shown: Vec<String> = serde_json::from_value(shown).unwrap();
    assert_eq!(shown.len(), 16);
    assert!(shown.iter().all(|n| n.starts_with('z')), "{shown:?}");
    // The list and opening are the same 16: the one that came with the
    // server, not on the map, is in neither.
    assert!(!last_said(&vm, 1).contains("gellhorn"), "{}", last_said(&vm, 1));
    vm.load("p", "at(1, -6723, 2211)").unwrap();
    open(&vm, 1, "gellhorn");
    assert_eq!(last_said(&vm, 1), "There is no race by that name.");
    // The one that came with the server doesn't stop them changing their own.
    run(&vm, 1, "edit z01");
    run(&vm, 1, "time 21:00");
    run(&vm, 1, "save");
    assert_eq!(vm.eval("return saved.races.z01.hour").unwrap(), json!(21));
}

#[test]
fn an_organizers_list_that_outgrows_the_games_menu_moves_to_the_panel() {
    let vm = client_with(true, MENU_CLIENT);
    tell(&vm, "race:starts", &[races_at_one_organizer(12), json!(false)]);
    vm.load("p", "pos = {x=6, y=46, z=0}").unwrap();
    frame(&vm, 1.0);
    vm.load("p", "pressed_on = 1").unwrap();
    frame(&vm, 2.0);
    assert_eq!(vm.eval("return {#menus[1].rows, captured}").unwrap(), json!([12, false]));
    // A thirteenth saved while it is open: the menu closes, the panel lists all.
    tell(&vm, "race:starts", &[races_at_one_organizer(13), json!(false)]);
    frame(&vm, 3.0);
    assert_eq!(vm.eval("return {menus[#menus].rows == nil, #menus, captured, #hud}").unwrap(), json!([true, 2, true, 19]));
    // And the game's menu is still there for the next organizer that fits it.
    tell(&vm, "race:starts", &[races_at_one_organizer(3), json!(false)]);
    vm.load("p", "keys = {escape = true}").unwrap();
    frame(&vm, 4.0);
    vm.load("p", "keys = {} pressed_on = 1").unwrap();
    frame(&vm, 5.0);
    assert_eq!(vm.eval("return #menus[#menus].rows").unwrap(), json!(3));
}

#[test]
fn the_games_menu_leaves_presses_to_a_panel_over_it_and_never_opens_the_wrong_race() {
    let vm = client_with(true, MENU_CLIENT);
    let at = json!({"x": 6, "y": 50, "z": 0, "heading": 90});
    let races = |names: &[&str]| {
        Json::Array(names.iter().enumerate().map(|(i, n)| json!({"name": n, "x": i as f64 * 20.0, "y": 50, "z": 0, "organizer": at.clone()})).collect())
    };
    let opened = "local l = '' for _, e in emitted do if e[1] == 'race:open' then l = l .. e[2] end end return l";
    tell(&vm, "race:starts", &[races(&["b", "c"]), json!(false)]);
    vm.load("p", "busy = false input.overlay_busy = function() return busy end pos = {x=6, y=46, z=0}").unwrap();
    frame(&vm, 1.0);
    vm.load("p", "pressed_on = 1").unwrap();
    frame(&vm, 2.0);
    // Another resource's panel over the menu: its keys do nothing here.
    vm.load("p", "busy = true keys = {down = true, [\"return\"] = true} button = 'accept'").unwrap();
    frame(&vm, 3.0);
    vm.load("p", "keys = {}").unwrap();
    frame(&vm, 3.5);
    assert_eq!(vm.eval("return #lit").unwrap(), json!(0));
    assert_eq!(vm.eval(opened).unwrap(), json!(""));
    // A race saved in front just as `b` is accepted: that press is dropped,
    // and `b` is still the one chosen.
    vm.load("p", "busy = false button = 'accept'").unwrap();
    tell(&vm, "race:starts", &[races(&["a", "b", "c"]), json!(false)]);
    frame(&vm, 4.0);
    assert_eq!(vm.eval(opened).unwrap(), json!(""));
    assert_eq!(vm.eval("return menus[#menus].hl").unwrap(), json!(2));
    vm.load("p", "button = 'accept'").unwrap();
    frame(&vm, 5.0);
    assert_eq!(vm.eval(opened).unwrap(), json!("b"));
}

#[test]
fn every_racer_has_a_grid_spot_of_their_own_and_keeps_it() {
    let vm = server();
    vm.load(
        "p",
        "saved.races = {airport = {points = {{0, 0, 0}, {0, 100, 0}}, hour = 12, minute = 0}}
        for i = 2, 6 do people[i] = {name = 'P' .. i, key = 'k' .. i, zone = 0, pos = {x = 0, y = 0, z = 0}} end",
    )
    .unwrap();
    vm.load("m", "at(2, 3, 2)").unwrap();
    open(&vm, 2, "airport");
    for id in 3..=6 {
        run(&vm, id, "join");
    }
    let spot = |id: u32| vm.eval(&format!("local s for _, t in sent_named('race:track') do if t[1] == {id} then s = t[6] end end return s")).unwrap();
    // Two columns, a row every 8 m back from the first, 6 m behind the line.
    assert_eq!(
        [spot(2), spot(3), spot(4), spot(5), spot(6)],
        [json!([-2.5, -6, 0]), json!([2.5, -6, 0]), json!([-2.5, -14, 0]), json!([2.5, -14, 0]), json!([-2.5, -22, 0])]
    );
    // One leaves: the others keep their spots, and the next to join takes the free one.
    run(&vm, 3, "leave");
    vm.load("p", "people[7] = {name = 'P7', key = 'k7', zone = 0, pos = {x = 0, y = 0, z = 0}}").unwrap();
    run(&vm, 7, "join");
    assert_eq!([spot(4), spot(7)], [json!([-2.5, -14, 0]), json!([2.5, -6, 0])]);
}

#[test]
fn the_start_waits_for_racers_still_getting_into_their_cars() {
    let vm = server();
    vm.load("p", "saved.races = {airport = {points = {{0, 0, 0}, {0, 100, 0}}, hour = 12, minute = 0}}").unwrap();
    vm.load("m", "at(2, 3, 2)").unwrap();
    open(&vm, 2, "airport");
    // P3 joins from 700 m away: no car for them yet.
    vm.load("m", "at(3, 500, 500)").unwrap();
    run(&vm, 3, "join");
    tick(&vm, 1.0);
    assert_eq!(vm.eval("return #cars").unwrap(), json!(1));
    // The lobby closes: the start waits for P3, and says so.
    tick(&vm, 60.0);
    assert_eq!(vm.eval("return #sent_named('race:countdown')").unwrap(), json!(0));
    assert_eq!(last_said(&vm, 2), "Waiting up to 20 seconds for 1 racer to get into their car.");
    let closes = vm.eval("local s = sent_named('race:standings') return s[#s][6]").unwrap();
    assert_eq!(closes, json!(20));
    // P3 gets there: their car comes, and the count begins at once.
    let errors = vm.fire_net("race:here", Some(3), &[json!(1)]);
    assert!(errors.is_empty(), "{errors:?}");
    tick(&vm, 64.0);
    tick(&vm, 64.25);
    assert_eq!(vm.eval("return {#cars, #sent_named('race:countdown')}").unwrap(), json!([2, 2]));
}

#[test]
fn no_one_joins_while_the_start_waits_for_racers() {
    let vm = server();
    vm.load("p", "saved.races = {airport = {points = {{0, 0, 0}, {0, 100, 0}}, hour = 12, minute = 0}}").unwrap();
    vm.load("m", "at(2, 3, 2)").unwrap();
    open(&vm, 2, "airport");
    vm.load("m", "at(3, 500, 500)").unwrap();
    run(&vm, 3, "join");
    tick(&vm, 1.0);
    let open_race = |vm: &Vm| vm.eval("local s = sent_named('race:starts') return s[#s][4]").unwrap();
    assert_eq!(open_race(&vm), json!("airport"));
    // The lobby closes and the start waits for P3: the race takes no one else.
    tick(&vm, 60.0);
    assert_eq!(last_said(&vm, 2), "Waiting up to 20 seconds for 1 racer to get into their car.");
    assert_eq!(open_race(&vm), json!(false));
    vm.load("p", "people[7] = {name = 'P7', key = 'k7', zone = 0, pos = {x = 0, y = 0, z = 0}}").unwrap();
    run(&vm, 7, "join");
    assert_eq!(last_said(&vm, 7), "This race is no longer taking racers. Wait for the next one.");
    let errors = vm.fire_net("race:open", Some(7), &[json!("airport")]);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(last_said(&vm, 7), "This race is no longer taking racers. Wait for the next one.");
    // P7 stays in the rest of the world.
    assert_eq!(vm.eval("return people[7].zone").unwrap(), json!(0));
}

#[test]
fn the_start_waits_no_longer_than_twenty_seconds() {
    let vm = server();
    vm.load("p", "saved.races = {airport = {points = {{0, 0, 0}, {0, 100, 0}}, hour = 12, minute = 0}}").unwrap();
    vm.load("m", "at(2, 3, 2)").unwrap();
    open(&vm, 2, "airport");
    vm.load("m", "at(3, 500, 500)").unwrap();
    run(&vm, 3, "join");
    tick(&vm, 60.0);
    tick(&vm, 79.0);
    assert_eq!(vm.eval("return #sent_named('race:countdown')").unwrap(), json!(0));
    tick(&vm, 80.0);
    assert_eq!(vm.eval("return #sent_named('race:countdown')").unwrap(), json!(2));
}

fn join_track(vm: &Vm) {
    tell(
        vm,
        "race:track",
        &[json!(1), json!([[0, 0, 0], [0, 100, 0]]), json!(12), json!([0, -6, 0]), json!("airport"), json!({})],
    );
}

#[test]
fn a_racer_near_the_grid_is_put_in_the_car_where_they_are() {
    let vm = client(true);
    // At the organizer, 100 m from the grid spot: no move, and the server
    // told at once.
    vm.load("p", "pos = {x=0, y=-106, z=2}").unwrap();
    join_track(&vm);
    assert_eq!(vm.eval("return {#teleports, emitted}").unwrap(), json!([0, [["race:here", 1]]]));
    // The car comes: in it at once.
    tell(&vm, "race:car", &[json!(1), json!(102)]);
    assert_eq!(vm.eval("return seats").unwrap(), json!([102]));
    // Seated (at the grid): never moved.
    vm.load("p", "pos = {x=0, y=-6, z=0}").unwrap();
    frame(&vm, 7.0);
    assert_eq!(vm.eval("return #teleports").unwrap(), json!(0));
}

#[test]
fn a_racer_near_the_grid_not_in_the_car_is_moved_to_it() {
    let vm = client(true);
    vm.load("p", "pos = {x=0, y=-106, z=2}").unwrap();
    join_track(&vm);
    tell(&vm, "race:car", &[json!(1), json!(102)]);
    frame(&vm, 5.0);
    assert_eq!(vm.eval("return #teleports").unwrap(), json!(0));
    // Still where they were 6 s after the car came: moved beside it, then
    // put in it once there.
    frame(&vm, 6.0);
    assert_eq!(vm.eval("return teleports").unwrap(), json!([[-3, -6, 0]]));
    vm.load("p", "pos = {x=-3, y=-6, z=0}").unwrap();
    frame(&vm, 6.5);
    assert_eq!(vm.eval("return seats").unwrap(), json!([102, 102]));
}

#[test]
fn a_move_to_the_grid_that_does_not_start_is_asked_again() {
    let vm = client(true);
    vm.load("p", "pos = {x=500, y=500, z=0}").unwrap();
    join_track(&vm);
    assert_eq!(vm.eval("return #teleports").unwrap(), json!(1));
    // Under way: not asked again.
    vm.load("p", "teleport.busy = function() return true end").unwrap();
    frame(&vm, 3.0);
    assert_eq!(vm.eval("return #teleports").unwrap(), json!(1));
    // It never started (refused): asked again every 2 s, six times in all,
    // then the racer is told what to do.
    vm.load("p", "teleport.busy = function() return false end").unwrap();
    for t in [3.0, 3.5, 5.0, 7.0, 9.0, 11.0, 13.0, 15.0] {
        frame(&vm, t);
    }
    assert_eq!(vm.eval("return #teleports").unwrap(), json!(6));
    assert_eq!(
        vm.eval("return notes[#notes]").unwrap(),
        json!("You could not be moved to the grid. Type /race leave, get out of any car, then /race join again.")
    );
}

#[test]
fn a_racer_near_the_grid_with_no_car_is_moved_to_it() {
    let vm = client(true);
    // A server from before places a car only within 30 m: none comes.
    vm.load("p", "pos = {x=0, y=-106, z=2}").unwrap();
    join_track(&vm);
    frame(&vm, 2.0);
    assert_eq!(vm.eval("return #teleports").unwrap(), json!(0));
    frame(&vm, 3.0);
    assert_eq!(vm.eval("return teleports").unwrap(), json!([[-3, -6, 0]]));
    // It comes once they are there: in it at once.
    tell(&vm, "race:car", &[json!(1), json!(102)]);
    assert_eq!(vm.eval("return seats").unwrap(), json!([102]));
}

#[test]
fn a_server_program_that_will_not_place_the_car_so_far_has_the_racer_moved() {
    let vm = server();
    vm.load("p", "saved.races = {airport = {points = {{0, 0, 0}, {0, 100, 0}}, hour = 12, minute = 0}}").unwrap();
    // As a server program from before: no car more than 30 m from the player.
    vm.load("p", "function spawn_car() return nil end").unwrap();
    vm.load("m", "at(2, 3, 2)").unwrap();
    open(&vm, 2, "airport");
    // At the organizer, 100 m from the grid.
    vm.load("m", "at(2, 0, -106)").unwrap();
    tick(&vm, 1.0);
    tick(&vm, 2.5);
    // Told once to move to the grid.
    assert_eq!(vm.eval("return sent_named('race:move')").unwrap(), json!([[2, "race:move", 1]]));
}

#[test]
fn the_client_moves_to_the_grid_when_the_server_says_so() {
    let vm = client(true);
    vm.load("p", "pos = {x=0, y=-106, z=2}").unwrap();
    join_track(&vm);
    assert_eq!(vm.eval("return #teleports").unwrap(), json!(0));
    tell(&vm, "race:move", &[json!(1)]);
    tell(&vm, "race:move", &[json!(1)]);
    assert_eq!(vm.eval("return teleports").unwrap(), json!([[-3, -6, 0]]));
}

#[test]
fn a_racer_who_arrived_while_the_move_settles_is_not_moved_back_after_go() {
    let vm = client(true);
    vm.load("p", "pos = {x=500, y=500, z=0}").unwrap();
    join_track(&vm);
    assert_eq!(vm.eval("return #teleports").unwrap(), json!(1));
    tell(&vm, "race:car", &[json!(1), json!(102)]);
    // There, still settling: the move is done.
    vm.load("p", "teleport.busy = function() return true end pos = {x=-3, y=-6, z=0}").unwrap();
    frame(&vm, 1.0);
    // GO, and away up the track while it still settles.
    tell(&vm, "race:countdown", &[json!(1), json!(0)]);
    frame(&vm, 2.0);
    vm.load("p", "pos = {x=0, y=80, z=0}").unwrap();
    frame(&vm, 3.0);
    // Settled: no second move.
    vm.load("p", "teleport.busy = function() return false end").unwrap();
    frame(&vm, 6.0);
    frame(&vm, 9.0);
    assert_eq!(vm.eval("return #teleports").unwrap(), json!(1));
}

#[test]
fn a_move_still_asked_for_at_go_is_dropped() {
    let vm = client(true);
    vm.load("p", "pos = {x=500, y=500, z=0}").unwrap();
    join_track(&vm);
    // Never arrived; GO comes: no more moves to the start.
    tell(&vm, "race:countdown", &[json!(1), json!(0)]);
    frame(&vm, 1.0);
    frame(&vm, 4.0);
    frame(&vm, 7.0);
    assert_eq!(vm.eval("return #teleports").unwrap(), json!(1));
}

#[test]
fn a_retry_due_on_the_tick_of_go_is_not_made() {
    let vm = client(true);
    vm.load("p", "pos = {x=500, y=500, z=0}").unwrap();
    join_track(&vm);
    assert_eq!(vm.eval("return #teleports").unwrap(), json!(1));
    // The move never started; GO falls at 2 s, the very tick the retry is
    // due (and before this tick has made the count running).
    vm.load("p", "roster_session = function() return {mode='free', latency=0} end").unwrap();
    tell(&vm, "race:countdown", &[json!(1), json!(2000)]);
    frame(&vm, 2.0);
    frame(&vm, 5.0);
    assert_eq!(vm.eval("return #teleports").unwrap(), json!(1));
}

fn impact(vm: &Vm, from: u32, target: Json, kind: &str) -> bool {
    let hit = json!({"target": target, "kind": kind, "damage": 20, "weapon": 0, "bone": -1, "at": [0, 0, 0], "impulse": [0, 0, 0], "ragdoll": true});
    let (yes, errors) = vm.ask("impact", &[json!(from), hit]);
    assert!(errors.is_empty(), "{errors:?}");
    yes
}

#[test]
fn no_one_shoots_a_racer_or_a_race_car() {
    let vm = server();
    vm.load("p", "saved.races = {airport = {points = {{0, 0, 0}, {0, 100, 0}}, hour = 12, minute = 0}}").unwrap();
    vm.load("m", "at(1, 3, 2) at(2, 3, 2)").unwrap();
    open(&vm, 1, "airport");
    run(&vm, 2, "join");
    tick(&vm, 1.0);
    let car = vm.eval("return #cars > 0 and cars[1][1]").unwrap();
    assert_eq!(car, json!(1), "P1's car was asked for");
    // P3 is not racing: neither a racer nor a race car may be hit by them.
    assert!(!impact(&vm, 3, json!({"player": 1}), "bullet"));
    assert!(!impact(&vm, 3, json!({"player": 1}), "vehicle"));
    assert!(!impact(&vm, 3, json!({"object": 101}), "explosion"));
    // Racers do not shoot each other either, but their cars bump and push.
    assert!(!impact(&vm, 2, json!({"player": 1}), "bullet"));
    assert!(!impact(&vm, 2, json!({"player": 1}), "melee"));
    assert!(impact(&vm, 2, json!({"player": 1}), "vehicle"));
    assert!(impact(&vm, 2, json!({"object": 101}), "push"));
    // Anyone else, and anything else, is left alone.
    assert!(impact(&vm, 1, json!({"player": 3}), "bullet"));
    assert!(impact(&vm, 3, json!({"object": 999}), "bullet"));
}

#[test]
fn a_player_left_in_a_races_world_is_put_back() {
    let vm = server();
    vm.load("p", "saved.races = {airport = {points = {{0, 0, 0}, {0, 100, 0}}, hour = 12, minute = 0}}").unwrap();
    vm.load("m", "at(1, 3, 2)").unwrap();
    open(&vm, 1, "airport");
    // P2 was left in a world with the race's number (by a race before a
    // restart of races, say); P3 is in another copy of the world.
    vm.load("m", &format!("people[2].zone = {}", ZONE + 1)).unwrap();
    for t in 1..=4 {
        tick(&vm, f64::from(t) * 0.25);
    }
    assert_eq!(vm.eval("return {people[1].zone, people[2].zone, people[3].zone}").unwrap(), json!([ZONE + 1, 0, 1]));
    assert!(last_said(&vm, 2).contains("back to the rest of the world"));
}
