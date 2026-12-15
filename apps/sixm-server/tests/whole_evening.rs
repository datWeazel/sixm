//! Exercise the packaged defaults over loopback, not a mock of the server.
//! The fixed seed determines fixture positions, never authentication keys.
use larp_net::{Client, Event, HISTORY, Identity, NO_SEAT, ObjectKind, PlayerState, flags};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

const EXE: &str = env!("CARGO_BIN_EXE_sixm-server");
const MODEL: u64 = 0x3d45_e1e6_9ec0_9232; // the stock bot's shared vehicle
const SEED: u32 = 187;
const N: usize = 6;

struct Sandbox(PathBuf);
impl Drop for Sandbox {
    fn drop(&mut self) {
        // Created exclusively by this test; never use a pre-existing directory.
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn until(deadline: Instant, phase: &str, mut ready: impl FnMut() -> bool) {
    let stop = deadline.min(Instant::now() + Duration::from_secs(8));
    while !ready() {
        assert!(Instant::now() < stop, "{phase}: did not converge");
        thread::sleep(Duration::from_millis(30));
    }
}

fn init(deadline: Instant) -> Sandbox {
    assert!(std::env::var_os("SIXM_INTRODUCER").is_none(), "requires ordinary loopback");
    let path = std::env::temp_dir().join(format!("sixm-evening-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let temp = Sandbox(path);
    let mut init = Process(
        Command::new(EXE).arg("init").current_dir(&temp.0).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap(),
    );
    until(deadline, "init", || {
        init.0.try_wait().unwrap().is_some_and(|s| {
            assert!(s.success(), "init failed");
            true
        })
    });
    temp
}

struct Host {
    process: Process,
    lines: Receiver<String>,
    endpoint: String,
    deadline: Instant,
}

impl Host {
    fn start(dir: &Path, deadline: Instant) -> Self {
        let bind = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let mut process = Process(
            Command::new(EXE)
                .current_dir(dir)
                .args(["--who", "home", "--no-open-port", "--no-ambient", "--bind"])
                .arg(bind.to_string())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let stdout = process.0.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        let _reader = thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut host = Self { process, lines, endpoint: String::new(), deadline };
        let line = host.output("sixm-server on ");
        let addr: SocketAddr = line.split_once("sixm-server on ").unwrap().1.split_whitespace().next().unwrap().parse().unwrap();
        assert!(addr.ip().is_loopback() && addr.port() != 0);
        host.endpoint = addr.to_string();
        // Wait for all fresh defaults before sending any console command.

        // Some defaults, like races, only run once the host starts them.
        let starts: Vec<bool> = fs::read_dir(dir.join("resources"))
            .unwrap()
            .filter_map(|e| fs::read_to_string(e.unwrap().path().join("resource.toml")).ok())
            .map(|toml| !toml.lines().any(|l| l.split('#').next().unwrap().replace(' ', "").trim() == "autostart=false"))
            .collect();
        let (expected, running) = (starts.len(), starts.iter().filter(|s| **s).count());
        assert!(running > 0);
        for _ in 0..running {
            host.output(" started:");
        }
        host.console("resources");
        host.output(&format!("{expected} resources in "));
        // They come by name, so the running and the stopped ones are mixed.
        let states: Vec<String> = (0..expected).map(|_| host.output("  ")).collect();
        let count = |word: &str| states.iter().filter(|l| l.contains(word)).count();
        assert_eq!((count(": running"), count(": stopped (autostart off)")), (running, expected - running), "{states:?}");
        host
    }

    fn output(&self, needle: &str) -> String {
        let stop = self.deadline.min(Instant::now() + Duration::from_secs(8));
        loop {
            assert!(Instant::now() < stop, "console deadline: {needle}");
            let line = self
                .lines
                .recv_timeout(stop.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|_| panic!("missing console response: {needle}"));
            if line.contains(needle) {
                return line;
            }
        }
    }

    fn console(&mut self, line: &str) {
        writeln!(self.process.0.stdin.as_mut().unwrap(), "{line}").unwrap();
    }
}

struct Crowd {
    keys: [Identity; N],
    clients: [Option<Client>; N],
    ids: [u32; N],
    seats: [i8; N],
    away: Option<usize>,
    /// Standing 500 m off the others.
    far: Option<usize>,
    car: Option<(u32, usize)>,
    seq: u32,
    deadline: Instant,
}

impl Crowd {
    fn client(&self, i: usize) -> &Client {
        self.clients[i].as_ref().unwrap()
    }

    fn connect(&self, h: &Host, i: usize) -> Client {
        // Numeric loopback without a pin or invite: no discovery or introduction.
        Client::connect_build(
            &h.endpoint,
            &format!("fixture{i}"),
            Identity::from_pkcs8(self.keys[i].pkcs8()).unwrap(),
            None,
            Some(larp_net::BUILD),
        )
        .unwrap()
    }

    fn join(&mut self, h: &Host, i: usize) {
        let c = self.connect(h, i);
        until(self.deadline, "join", || c.view().id.is_some());
        self.ids[i] = c.view().id.unwrap();
        self.clients[i] = Some(c);
    }

    fn refused(&self, h: &Host, i: usize, reason: &str) {
        let c = self.connect(h, i);
        until(self.deadline, "refusal", || {
            assert!(c.view().id.is_none(), "unexpected admission");
            c.events().iter().any(|e| matches!(e, Event::Refused(s) if s.starts_with(reason)))
        });
    }

    fn leave(&mut self, i: usize) {
        self.seats[i] = NO_SEAT;
        self.clients[i].take().unwrap().close();
    }

    fn state(&self, i: usize) -> PlayerState {
        let mut state = PlayerState {
            seq: self.seq,
            time: self.seq * 30,
            health: 100,
            pos: [4. + ((SEED + i as u32 * 7) % 23) as f32, 0., 0.],
            ..Default::default()
        };
        if self.far == Some(i) {
            state.pos[0] += 500.;
        }
        if self.seats[i] != NO_SEAT {
            state.pos = [0.; 3];
            state.seat_parent = self.car.unwrap().0;
            state.vehicle = MODEL;
            state.seat = self.seats[i];
            state.flags = flags::IN_VEHICLE;
            if state.seat == -1 {
                state.flags |= flags::DRIVER;
            }
        }
        state
    }

    fn agrees(&self, i: usize, floor: u32) -> bool {
        let v = self.client(i).view();
        let peer = |j: usize| i != j && self.clients[j].is_some() && self.away != Some(i) && self.away != Some(j);
        let n = (0..N).filter(|&j| peer(j)).count();
        if v.id != Some(self.ids[i]) || v.players.len() != n || v.states.len() != n || v.history.len() != n || v.departed.len() > 256 {
            return false;
        }
        for j in (0..N).filter(|&j| peer(j)) {
            let id = &self.ids[j];
            let Some((s, _)) = v.states.get(id) else { return false };
            let want = self.state(j);
            if !v.players.contains_key(id)
                || s.seq < floor
                || s.seat_parent != want.seat_parent
                || s.vehicle != want.vehicle
                || s.seat != want.seat
                || s.flags != want.flags
                || !v.history.get(id).is_some_and(|h| !h.is_empty() && h.len() <= HISTORY)
            {
                return false;
            }
        }
        match self.car.filter(|_| self.away != Some(i)) {
            None => v.objects.is_empty(),
            Some((id, owner)) => {
                v.objects.len() == 1
                    && v.objects.get(&id).is_some_and(|o| o.owner == self.ids[owner] && o.kind == ObjectKind::Vehicle && o.model == MODEL)
            }
        }
    }

    fn check(&mut self, phase: &str) {
        let floor = self.seq + 1;
        until(self.deadline, phase, || {
            self.seq += 1;
            for (i, c) in self.clients.iter().enumerate() {
                if let Some(c) = c {
                    c.send_state(self.state(i));
                }
            }
            self.clients.iter().enumerate().all(|(i, c)| c.is_none() || self.agrees(i, floor))
        });
    }

    fn remove(&mut self, host: &mut Host, i: usize, verb: &str) {
        host.console(&format!("{verb} #{} fixture", self.ids[i]));
        until(self.deadline, verb, || self.client(i).view().id.is_none());
        self.leave(i);
        self.check(verb);
    }
}

#[test]
fn whole_evening() {
    let started = Instant::now();
    let deadline = started + Duration::from_secs(50);
    let dir = init(deadline);
    let mut h = Host::start(&dir.0, deadline);
    let mut p = Crowd {
        keys: std::array::from_fn(|_| Identity::generate().unwrap()),
        clients: std::array::from_fn(|_| None),
        ids: [0; N],
        seats: [NO_SEAT; N],
        away: None,
        far: None,
        car: None,
        seq: 0,
        deadline,
    };
    for i in 0..N {
        p.join(&h, i);
        p.check("initial roster");
    }
    p.client(0).spawn_object(ObjectKind::Vehicle, MODEL, [0.; 3], 0.);
    until(deadline, "stock vehicle", || !p.client(0).view().objects.is_empty());
    let car = *p.client(0).view().objects.keys().next().unwrap();
    p.car = Some((car, 0));
    p.check("vehicle broadcast");
    p.seats[0] = -1;
    p.seats[1] = 0;
    p.seats[2] = 1;
    p.check("driver and two riders");

    h.console(&format!("zone #{} 7", p.ids[5]));
    p.away = Some(5);
    p.check("isolated zone");
    h.console(&format!("zone #{} 0", p.ids[5]));
    p.away = None;
    p.check("zone restored");

    p.seats[0] = NO_SEAT;
    p.check("driver out");
    p.seats[1] = -1;
    p.check("new driver seated");
    p.client(1).take(car);
    p.car = Some((car, 1));
    p.check("new owner");
    // Only the remaining passenger is at zero distance.
    p.leave(1);
    p.car = Some((car, 2));
    p.check("driver left");
    p.join(&h, 1);
    p.check("returned driver");

    p.remove(&mut h, 5, "kick");
    p.join(&h, 5);
    p.check("kick not a ban");
    p.remove(&mut h, 4, "ban");
    p.refused(&h, 4, "Banned:");
    p.check("ban enforced");
    p.leave(5);
    p.check("outside invitation set");
    h.console("whitelist on");
    h.output("Whitelist on. Added 4 current players.");
    p.refused(&h, 5, "This server is for invited players only.");
    p.check("invitation required");

    p.client(0).emit("waypoint:ask", vec!["share".into(), p.ids[1].into(), 1.into(), 14.into(), 12.into(), 10.into()]);
    until(deadline, "marker delivered", || {
        p.client(1).events().iter().any(|e| {
            matches!(e, Event::Script { name, args } if name == "waypoint:invite"
            && args.len() == 6 && args[1].as_f64() == Some(f64::from(p.ids[0]))
            && args[3].as_f64() == Some(14.))
        })
    });
    p.check("marker");
    // The stock equipment menu is admin-only. A regular player gets no choices.
    for pass in 0..2 {
        if pass == 1 {
            h.console("restart weapons");
            h.output("weapons 1.0 restarted:");
        }
        p.client(0).emit("weapons:list", vec![]);
        until(deadline, "stock menu policy", || {
            p.client(0).events().iter().any(|e| {
                matches!(e, Event::Script { name, args } if name == "weapons:page"
                && args.len() == 2 && args[1].as_bool() == Some(true)
                && (args[0].as_array().is_some_and(Vec::is_empty)
                    || args[0].as_object().is_some_and(serde_json::Map::is_empty)))
            })
        });
        p.check("menu and resource lifecycle");
    }

    // An admin moves a player at once (/tp <who> <to> is /move on the
    // server). Both must be in Free Roam; a player who isn't an admin can't.
    for i in 0..3 {
        p.client(i).emit("sixm:mode", vec![false.into()]);
    }
    h.console(&format!("admin add #{}", p.ids[0]));
    h.output("fixture0 is an admin");
    // Made an admin while in: their game is told, without a rejoin.
    let (mut told, mut listed) = (false, false);
    until(deadline, "a new admin is told", || {
        for e in p.client(0).events() {
            if let Event::Script { name, args } = e {
                told |=
                    name == "waypoint:access" && args.first().is_some_and(|r| r["admin"] == true);
                listed |= name == "chat:suggestions"
                    && args
                        .first()
                        .and_then(|l| l.as_array())
                        .is_some_and(|l| l.iter().any(|c| c["name"] == "time"));
            }
        }
        told && listed
    });
    p.check("free roam");
    p.client(2).command(&format!("move #{} @s", p.ids[1]));
    until(deadline, "only an admin moves others", || {
        p.client(2)
            .events()
            .iter()
            .any(|e| matches!(e, Event::Notice(t) if t.to_lowercase().contains("only an admin")))
    });
    p.check("refused");
    // Far off when asked, so being seen at the spot later means they came.
    p.far = Some(1);
    p.check("far off");
    p.client(0).command(&format!("move #{} @s", p.ids[1]));
    until(deadline, "moved at once", || {
        p.client(1).events().iter().any(|e| {
            matches!(e, Event::Script { name, args } if name == "moderation:move"
            && args.first().and_then(|a| a.as_str()) == Some("summon")
            && args.get(3).and_then(serde_json::Value::as_f64) == Some(f64::from(p.ids[0])))
        })
    });
    // What the admin is told, kept: reading events takes them.
    let mut told_admin: Vec<String> = Vec::new();
    let mut admin_notices = |p: &Crowd| {
        for e in p.client(0).events() {
            if let Event::Notice(text) = e {
                told_admin.push(text);
            }
        }
        told_admin.clone()
    };
    until(
        deadline,
        "dispatch is reported without claiming arrival",
        || admin_notices(&p).iter().any(|t| t == "Move request sent."),
    );
    // The server sees them at the spot (the states below are near it): told.
    p.far = None;
    p.check("move requested");
    let (admin, moved) = (p.ids[0], p.ids[1]);
    until(
        deadline,
        "arrival is confirmed from where the server sees them",
        || {
            admin_notices(&p)
                .iter()
                .any(|t| *t == format!("Moved #{moved} to #{admin}."))
        },
    );
    // A game that refuses says why, and the admin is told it in its words.
    p.client(0).command(&format!("move #{moved} @s"));
    until(deadline, "asked again", || {
        p.client(1)
            .events()
            .iter()
            .any(|e| matches!(e, Event::Script { name, .. } if name == "moderation:move"))
    });
    p.client(1)
        .emit("moderation:refused", vec!["still teleporting".into()]);
    until(deadline, "a refusal reaches the admin", || {
        admin_notices(&p)
            .iter()
            .any(|t| *t == format!("#{moved} couldn't move: still teleporting."))
    });
    p.check("move refused");
    // Already beside the admin when asked: told so, not that they moved.
    p.client(0).command(&format!("move #{moved} @s"));
    until(deadline, "asked while there", || {
        p.client(1)
            .events()
            .iter()
            .any(|e| matches!(e, Event::Script { name, .. } if name == "moderation:move"))
    });
    p.check("seen while there");
    until(deadline, "being there already is not called a move", || {
        admin_notices(&p)
            .iter()
            .any(|t| *t == format!("#{moved} is already at #{admin}."))
    });

    // A fresh server process must preserve policy, not transient cars or seats.
    drop(h);
    for i in 0..4 {
        p.leave(i);
    }
    p.car = None;
    let h = Host::start(&dir.0, deadline);
    for i in 0..4 {
        p.join(&h, i);
        p.check("invited after restart");
    }
    p.refused(&h, 4, "Banned:");
    p.check("ban persisted");
    p.refused(&h, 5, "This server is for invited players only.");
    p.check("whitelist persisted");
    drop(p);
    drop(h);
    assert!(started.elapsed() < Duration::from_secs(60));
}
