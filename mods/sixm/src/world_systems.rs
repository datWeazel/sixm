//! The game's own ATMs, scooter rentals and car trunk storage, off in an
//! empty world (#640): each spends or hands out the game's money and items
//! outside the server's own economy.
//!
//! ATMs and rentals: the story (`story000`) switches named world systems on
//! with native 0x6DA2FD9E44C7B556 `(name hash, on)` (title+0x3CD75A0; the
//! names are from a public decompile of the story script: "ATMs", "Rentals").
//! From IDA: the handler keeps (script id, name) pairs and a set of names
//! that are on. `true` adds the calling script's pair and the name; `false`
//! takes the calling script's pair away, and the name too unless another
//! script still holds it (title+0x3CDDA00). A script that ends loses its
//! pairs the same way (title+0x18E8BE0). 0x47B44F3D493AC37E `(name)` reads
//! the set (title+0x3CE1F70). FasterMP's natives answer as the story's
//! thread, so our `false` takes the story's own pair away. The story may
//! switch a name on again, so this looks twice a second.
//!
//! Car storage: no world system name for it is known. Its stock items are
//! the car's loot table, which SCRIPT_OVERRIDE_ENTITY_LOOT_TABLE_PERMANENT
//! empties (`joaat("EMPTY")`). This is done once for each car in the
//! game's vehicle pool. The trunk's prompt and lid stay. The override is
//! permanent, so it stays when the part is turned off.
//!
//! None of this is live-tested yet. The log says what each step did.
use larp_mod_api::{Args, Guid, Mod, natives as n};
use std::collections::HashSet;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const SWITCH: u64 = n::_SET_WORLD_SYSTEM_ENABLED;
const IS_ON: u64 = n::_IS_WORLD_SYSTEM_ENABLED;
/// `(car, loot table hash)`: a guid and a 32-bit hash (IDA, title+0x3C12190).
const OVERRIDE_LOOT: u64 = n::SCRIPT_OVERRIDE_ENTITY_LOOT_TABLE_PERMANENT;
/// `joaat("ATMs")`, `joaat("Rentals")`, `joaat("EMPTY")`.
const ATMS: u32 = 0x1C7A_8485;
const RENTALS: u32 = 0x2C71_251F;
const EMPTY_LOOT: u32 = 0xBBD5_7BED;
const EVERY: Duration = Duration::from_millis(500);
/// Cars emptied in one look; the rest wait for the next.
const MOST_AT_ONCE: usize = 32;

/// What one named system has had from us.
#[derive(Default)]
struct Held {
    /// We switched it off: it goes back on when the part does.
    off: bool,
    switched: u32,
    said_stuck: bool,
}

#[derive(Default)]
struct State {
    next: Option<Instant>,
    wants: [bool; 3],
    systems: [Held; 2],
    said_unreadable: bool,
    cars: HashSet<Guid>,
    emptied: u32,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// The natives this needs, so the steps can be tested without a game.
trait Game {
    fn is_on(&mut self, name: u32) -> Option<bool>;
    fn switch(&mut self, name: u32, on: bool);
    fn log(&mut self, text: &str);
}

struct Live<'a>(&'a Mod);

impl Game for Live<'_> {
    fn is_on(&mut self, name: u32) -> Option<bool> {
        self.0.call(IS_ON, &Args::new().hash(name)).map(|r| r.bool())
    }
    fn switch(&mut self, name: u32, on: bool) {
        self.0.call(SWITCH, &Args::new().hash(name).bool(on));
    }
    fn log(&mut self, text: &str) {
        self.0.log(text);
    }
}

/// Every tick while connected: which parts are on (all false outside an
/// empty world in free roam).
pub(crate) fn tick(m: &Mod, atms: bool, rentals: bool, car_storage: bool) {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let s = guard.get_or_insert_with(State::default);
    let wants = [atms, rentals, car_storage];
    let now = Instant::now();
    if s.wants == wants && s.next.is_some_and(|next| now < next) {
        return;
    }
    s.next = Some(now + EVERY);
    s.wants = wants;
    systems(&mut Live(m), s, [atms, rentals]);
    if car_storage {
        empty_new_cars(m, s);
    } else {
        s.cars.clear();
    }
}

/// On leaving a server: what we switched off goes back on.
pub(crate) fn clear(m: &Mod) {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = guard.as_mut() {
        systems(&mut Live(m), s, [false, false]);
        s.cars.clear();
        s.next = None;
        s.wants = [false; 3];
    }
}

fn systems(game: &mut impl Game, s: &mut State, want_off: [bool; 2]) {
    for ((name, label), (held, want)) in [(ATMS, "ATMs"), (RENTALS, "scooter rentals")]
        .into_iter()
        .zip(s.systems.iter_mut().zip(want_off))
    {
        if !want && !held.off {
            continue;
        }
        let Some(on) = game.is_on(name) else {
            if !s.said_unreadable {
                s.said_unreadable = true;
                game.log("empty world: can't read the game's world systems (yet): ATMs and rentals stay as they are until it can");
            }
            continue;
        };
        match (want, on) {
            (true, true) => {
                game.switch(name, false);
                held.off = true;
                held.switched += 1;
                if game.is_on(name) == Some(true) {
                    if !held.said_stuck {
                        held.said_stuck = true;
                        game.log(&format!(
                            "empty world: the game's {label} ({name:08x}) are still on after switching them off: another script holds them"
                        ));
                    }
                } else if held.switched == 1 {
                    game.log(&format!("empty world: the game's {label} switched off (world system {name:08x})"));
                } else if held.switched.is_power_of_two() {
                    game.log(&format!(
                        "empty world: the story switched the game's {label} on again: off again ({} times)",
                        held.switched
                    ));
                }
            }
            (false, false) => {
                game.switch(name, true);
                *held = Held::default();
                game.log(&format!("empty world: the game's {label} switched back on"));
            }
            // Already off, or on again by the game's own doing.
            (true, false) => {}
            (false, true) => *held = Held::default(),
        }
    }
}

fn empty_new_cars(m: &Mod, s: &mut State) {
    let Some(cars) = crate::pool::vehicles() else { return };
    for car in fresh(&mut s.cars, &cars) {
        let done = m.call(OVERRIDE_LOOT, &Args::new().guid(car).hash(EMPTY_LOOT)).map(|r| r.bool());
        s.emptied += 1;
        if s.emptied.is_power_of_two() {
            m.log(&format!(
                "empty world: car storage: emptied the stock trunk loot of {} cars (last {:x}:{:x}: {done:?})",
                s.emptied, car.high, car.low
            ));
        }
    }
}

/// The cars in the game's pool not yet in `done` (at most [`MOST_AT_ONCE`]),
/// now in it; `done` keeps only cars still in the pool.
fn fresh(done: &mut HashSet<Guid>, cars: &[Guid]) -> Vec<Guid> {
    let pool: HashSet<&Guid> = cars.iter().collect();
    done.retain(|car| pool.contains(car));
    let new: Vec<Guid> = cars.iter().copied().filter(|car| !done.contains(car)).take(MOST_AT_ONCE).collect();
    done.extend(&new);
    new
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The handler's bookkeeping as IDA shows it, with the story holding
    /// the names it switched on.
    #[derive(Default)]
    struct Title {
        /// (script, name) pairs.
        pairs: Vec<(u32, u32)>,
        on: HashSet<u32>,
        calls: Vec<(u32, bool)>,
        said: Vec<String>,
        unreadable: bool,
    }
    const STORY: u32 = 7;
    const OTHER: u32 = 9;

    impl Title {
        fn switch_as(&mut self, script: u32, name: u32, on: bool) {
            let had = self.pairs.contains(&(script, name));
            if on && !had {
                self.pairs.push((script, name));
                self.on.insert(name);
            } else if !on && had {
                self.pairs.retain(|p| *p != (script, name));
                if !self.pairs.iter().any(|p| p.1 == name) {
                    self.on.remove(&name);
                }
            }
        }
    }

    impl Game for Title {
        fn is_on(&mut self, name: u32) -> Option<bool> {
            (!self.unreadable).then(|| self.on.contains(&name))
        }
        fn switch(&mut self, name: u32, on: bool) {
            self.calls.push((name, on));
            self.switch_as(STORY, name, on);
        }
        fn log(&mut self, text: &str) {
            self.said.push(text.to_owned());
        }
    }

    #[test]
    fn atms_and_rentals_go_off_stay_off_and_come_back() {
        let mut t = Title::default();
        t.switch_as(STORY, ATMS, true);
        t.switch_as(STORY, RENTALS, true);
        let mut s = State::default();
        // Outside an empty world nothing is called at all.
        systems(&mut t, &mut s, [false, false]);
        assert!(t.calls.is_empty() && t.said.is_empty());
        systems(&mut t, &mut s, [true, false]);
        assert_eq!(t.calls, [(ATMS, false)]);
        assert!(!t.on.contains(&ATMS) && t.on.contains(&RENTALS), "only the ATMs part is on");
        assert!(t.said[0].contains("ATMs switched off"));
        systems(&mut t, &mut s, [true, false]);
        assert_eq!(t.calls.len(), 1, "already off: nothing more");
        // The story switches them on again: off again.
        t.switch_as(STORY, ATMS, true);
        systems(&mut t, &mut s, [true, true]);
        assert_eq!(t.calls[1..], [(ATMS, false), (RENTALS, false)]);
        assert!(t.said.iter().any(|l| l.contains("on again: off again (2 times)")));
        assert!(t.on.is_empty());
        // The parts go off (or the player leaves): both come back.
        systems(&mut t, &mut s, [false, false]);
        assert_eq!(t.calls[3..], [(ATMS, true), (RENTALS, true)]);
        assert!(t.on.contains(&ATMS) && t.on.contains(&RENTALS));
        let calls = t.calls.len();
        systems(&mut t, &mut s, [false, false]);
        assert_eq!(t.calls.len(), calls, "nothing held: nothing to give back");
    }

    #[test]
    fn a_name_another_script_holds_is_said_once_and_one_never_on_is_left() {
        let mut t = Title::default();
        t.switch_as(STORY, ATMS, true);
        t.switch_as(OTHER, ATMS, true);
        let mut s = State::default();
        systems(&mut t, &mut s, [true, true]);
        systems(&mut t, &mut s, [true, true]);
        assert_eq!(t.calls, [(ATMS, false), (ATMS, false)], "tried each look; rentals never on: untouched");
        assert_eq!(t.said.iter().filter(|l| l.contains("another script holds them")).count(), 1);
        let mut t = Title { unreadable: true, ..Title::default() };
        systems(&mut t, &mut s, [true, true]);
        assert!(t.calls.is_empty());
        assert_eq!(t.said.len(), 1, "unreadable is said once for both");
    }

    #[test]
    fn each_car_is_emptied_once_a_few_at_a_time() {
        let car = |low| Guid { low, high: 1 };
        let mut done = HashSet::new();
        let pool: Vec<Guid> = (1..=40).map(car).collect();
        assert_eq!(fresh(&mut done, &pool).len(), MOST_AT_ONCE);
        assert_eq!(fresh(&mut done, &pool), (33..=40).map(car).collect::<Vec<_>>());
        assert!(fresh(&mut done, &pool).is_empty(), "each car once");
        // Cars that left the pool are forgotten; a new one is emptied.
        assert_eq!(fresh(&mut done, &[car(1), car(41)]), [car(41)]);
        assert_eq!(done.len(), 2);
    }
}
