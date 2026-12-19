//! Playing as another ped (`skin.set` in a server's client script; the `peds`
//! resource is the menu for it).
//!
//! The game's own model change does nothing here (checked live), so as mod
//! menus do: a ped of the model is made where we stand and the player is moved
//! into it. Our own character is hidden where it was, to come back to. The
//! others see the new model: a player's state carries it.
//!
//! `skin.make` makes the ped in a look made to measure ([`crate::tailor`],
//! as `peds.place` with `pieces`): the look is the tailor's, and so are the
//! rules on it. The ped is known by the look it was made from, never by
//! where it stands, and only one ped is asked of the game at a time: none
//! while a placed person is ([`people_asking`]), and no placed person while
//! ours is ([`asking`]).

use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use larp_mod_api::{Args, Guid, Mod, Vector3, game, natives as n};

use larp_mod_api::script::{entity, ped};

use crate::{npcs, objects, puppets, world};

/// `CHANGE_PLAYER_PED(player, ped, p2, p3, p4)`; checked live.
const CHANGE_PLAYER_PED: u64 = 0x0AB7_68C9_0340_657C;
/// A model not in, or a ped not made, after this long is given up on.
const WAIT: Duration = Duration::from_secs(10);
const FIND_RADIUS: f32 = 3.0;

#[derive(Clone, Copy)]
enum Ask {
    /// A model, and the preset key of its look (the game picks one at random without).
    Become(u64, Option<u32>),
    /// A model, and its look made to measure (a key of `tailor`).
    Make(u64, u64),
    Back,
}

/// How the last [`make`] went, for the script that asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Making {
    UnderWay,
    Made,
    Failed { why: &'static str, unknown: Vec<u32> },
}

struct Pending {
    model: u64,
    preset: Option<u32>,
    since: Instant,
    /// Where the ped was asked for, and who stood nearest before.
    made: Option<(Vector3, Option<Guid>)>,
    /// With a look made to measure, how far it is.
    fitting: Option<Fitting>,
}

impl Pending {
    fn new(model: u64, preset: Option<u32>, fitting: Option<Fitting>) -> Self {
        Pending { model, preset, since: Instant::now(), made: None, fitting }
    }
}

/// Our own ped in a look made to measure, on its way.
#[derive(Default)]
struct Fitting {
    /// Its key with `tailor`.
    key: u64,
    /// Whether the tailor was asked: from then on nobody else is asked of the
    /// game until our ped is found or given up on.
    started: bool,
    /// The tailor's number of the request, once CREATE_PED took it, and the
    /// people there before.
    request: Option<u64>,
    before: HashSet<Guid>,
    /// The ped that came in it, not played yet.
    found: Option<Guid>,
}

/// What is left to do with a look made to measure that is given up on.
#[derive(Debug, PartialEq)]
enum LetGo {
    Nothing,
    /// The tailor is told nobody looks out for it: if it comes after all, the
    /// tailor knows it by its look and takes it away.
    NotFound(u64),
    /// It came: the tailor takes it away until the game says it is gone, and
    /// holds its look till then.
    Delete(Guid),
}

impl Fitting {
    fn let_go(&self) -> LetGo {
        match (self.found, self.request) {
            (Some(ped), _) => LetGo::Delete(ped),
            (None, Some(request)) => LetGo::NotFound(request),
            (None, None) => LetGo::Nothing,
        }
    }

    /// Whether ours is the one request the game has in flight.
    fn in_flight(&self) -> bool {
        self.started && self.found.is_none()
    }
}

struct State {
    asked: Option<Ask>,
    pending: Option<Pending>,
    active: Option<Skin>,
    /// When the last change was done: a run of quick ones froze the game for 20 s
    /// and then crashed it (2026-12-09, four changes in 14 s).
    last: Option<Instant>,
    making: Option<Making>,
    /// When a placed person was last seen being asked of the game
    /// ([`people_asking`]).
    people: Option<Instant>,
    /// The health the body we are in now is to keep ([`even_out`]).
    even: Option<Even>,
}

impl State {
    /// Asks for `ask` instead of what was asked before: a look made to
    /// measure that is not begun yet is given up.
    fn ask(&mut self, ask: Option<Ask>) {
        if let Some(Ask::Make(..)) = std::mem::replace(&mut self.asked, ask) {
            self.making = Some(Making::Failed { why: "given up", unknown: Vec::new() });
        }
    }

    /// Whether a look made to measure may be asked for now.
    fn may_make(&self, now: Instant) -> Result<(), &'static str> {
        if self.asked.is_some() || self.pending.is_some() {
            return Err("changing already");
        }
        if self.last.is_some_and(|at| now.saturating_duration_since(at) < BETWEEN) {
            return Err("too soon");
        }
        Ok(())
    }

    /// Whether our own player is to be made in the look `key`.
    fn wants(&self, key: u64) -> bool {
        matches!(self.asked, Some(Ask::Make(_, look)) if look == key)
            || self.pending.as_ref().and_then(|p| p.fitting.as_ref()).is_some_and(|f| f.key == key)
    }

    /// Whether a placed person is being asked of the game: seen in the last
    /// [`PEOPLE_SEEN`], as the people tell it each of their turns.
    fn people_asking(&self, now: Instant) -> bool {
        self.people.is_some_and(|at| now.saturating_duration_since(at) < PEOPLE_SEEN)
    }
}

/// How long a placed person seen being asked for holds ours back: their turns
/// come every frame while FasterMP runs its resources; with none for this
/// long, nobody is asking.
const PEOPLE_SEEN: Duration = Duration::from_secs(1);

#[derive(Clone, Copy)]
struct Skin {
    own: Guid,
    borrowed: Guid,
    model: u64,
    style: Option<i32>,
    checked: Instant,
    /// The last check saw us in our own character, in ordinary play.
    home: bool,
}

impl Skin {
    fn matches(&self, player: Guid, model: Option<u64>) -> bool {
        player != self.own && model == Some(self.model)
    }

    /// Whether we are home for good: in our own character at two checks one
    /// after the other, both in ordinary play. Around a death, a loading
    /// screen or a scene the game may put us there for a moment only.
    fn settled(&mut self, at_home: bool, calm: bool) -> bool {
        let before = self.home;
        self.home = at_home && calm;
        before && self.home
    }

    /// Whether `now` is the character we left our own for. The very ped we
    /// made is, even when its model cannot be read: our own must not stay
    /// hidden for that.
    fn may_leave(&self, now: Guid, model: impl FnOnce() -> Option<u64>) -> bool {
        now == self.borrowed || self.matches(now, model())
    }
}

/// The least time between two changes.
const BETWEEN: Duration = Duration::from_secs(8);

static STATE: Mutex<State> =
    Mutex::new(State { asked: None, pending: None, active: None, last: None, making: None, people: None, even: None });

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Done at the next [`tick`] (a script asks while the connection is locked).
pub fn become_model(model: u64, preset: Option<u32>) {
    state().ask(Some(Ask::Become(model, preset)));
}

pub fn back() {
    state().ask(Some(Ask::Back));
}

/// Our own player made again as `model` in the look `look` (`tailor::order`).
/// Refused while another change is asked for, or right after one; how it went
/// is [`making`]'s to say.
pub(crate) fn make(model: u64, look: u64) -> Result<(), &'static str> {
    let mut s = state();
    s.may_make(Instant::now())?;
    s.asked = Some(Ask::Make(model, look));
    s.making = Some(Making::UnderWay);
    Ok(())
}

pub(crate) fn making() -> Option<Making> {
    state().making.clone()
}

/// Whether our own player is to be made in the look `key` (of `tailor`): its
/// order is kept meanwhile.
pub(crate) fn wants_look(key: u64) -> bool {
    state().wants(key)
}

/// Whether our ped made to measure is being asked of the game: no placed
/// person is asked for meanwhile, as the tailor follows one request at a time.
pub(crate) fn asking() -> bool {
    state().pending.as_ref().and_then(|p| p.fitting.as_ref()).is_some_and(Fitting::in_flight)
}

/// The placed people tell, each of their turns, whether one of them is being
/// asked of the game: ours is not asked for meanwhile.
pub(crate) fn people_asking(asking: bool) {
    state().people = asking.then(Instant::now);
}

/// Whether a change of the model we play as is asked for or under way.
pub(crate) fn changing() -> bool {
    let s = state();
    s.asked.is_some() || s.pending.is_some()
}

/// The model we play as; `None` as ourselves.
pub fn current() -> Option<u64> {
    state().active.map(|s| s.model)
}

/// The preset key of the look we play in: `Some(None)` when the ped has
/// none (our own character), `None` when it can't be read on this build.
pub fn preset(m: &Mod) -> Option<Option<u32>> {
    crate::outfit::preset_of(game::player_ped(m)?)
}

/// Our hidden character is not one of the crowd, nor a puppet's; nor are the
/// hidden peds looks are made with, nor the one made for us.
pub fn is_own(g: Guid) -> bool {
    let mine = {
        let s = state();
        // The one made to measure for us, from when it is found until we play it.
        s.active.is_some_and(|s| s.own == g)
            || s.pending.as_ref().and_then(|p| p.fitting.as_ref()).is_some_and(|f| f.found == Some(g))
    };
    mine || crate::tailor::is_helper(g)
}

/// Whether `g` is our own character, hidden here (unseen, no collision,
/// held still) while we play another. Not once we are in it again, even
/// before the skin is tidied up: then it is shown and moves as ever.
pub fn hides(m: &Mod, g: Guid) -> bool {
    is_own(g) && game::player_ped(m) != Some(g)
}

fn living(m: &Mod, g: Guid) -> bool {
    world::exists(m, g) && entity::is_entity_a_ped(m, g) == Some(true)
        && ped::is_ped_dead_or_dying(m, g, 1) == Some(false)
}

// Style is a hash, not a positive rank. Keep the sign bit.
fn style(m: &Mod, g: Guid) -> Option<i32> {
    ped::get_ped_brawling_style(m, g).filter(|&v| v != 0)
}

// A failed source read is not a failed swap. Only retry against the
// original GUID, never a borrowed ped (even on human -> animal -> human).
fn source(previous: Option<Skin>, player: Guid, read: impl FnOnce(Guid) -> Option<i32>) -> (Guid, Option<i32>) {
    let own = previous.map_or(player, |s| s.own);
    let wanted = previous.and_then(|s| s.style).or_else(|| read(own).filter(|&v| v != 0));
    (own, wanted)
}

// Retire exactly the displaced skin, independently of any style result.
// A same-model replacement from elsewhere is not ours to delete.
fn retire(previous: Option<Skin>, player: Guid, hide: impl FnOnce(Guid), delete: impl FnOnce(Guid)) {
    if previous.is_none() {
        hide(player);
    } else if previous.is_some_and(|s| s.borrowed == player) {
        hide(player);
        delete(player);
    }
}

/// `health` out of `was` as the same share of `most`, at least 1 (the
/// player is alive); `health` as it is when `was` is unknown.
fn carried(health: i32, was: Option<i32>, most: i32) -> i32 {
    let share = was.filter(|&w| w > 0).map_or(i64::from(health), |w| {
        i64::from(health) * i64::from(most) / i64::from(w)
    });
    share.clamp(1, i64::from(most)) as i32
}

/// The health a new body is to have, and since when it is the player's.
#[derive(Clone, Copy)]
struct Even {
    ped: Guid,
    most: i32,
    health: i32,
    since: Instant,
    tries: u32,
}

/// The game takes a moment to count a body as its player's, and changes its
/// health then: a made body given 199 of 200 read 50 of 130 0.3 s later
/// (bench, 2026-12-18), and the next change handed on that share (76 of
/// 200), so every change after the first took more than half the player's
/// health. 130 is 65 % of 200: the maximum the player's body reads is a part
/// of what is set ([`made_up`]).
const COUNTED_AFTER: Duration = Duration::from_millis(300);
/// How many times it is set again, each [`COUNTED_AFTER`] apart.
const EVEN_TRIES: u32 = 3;

/// Gives the body we are in now, once the game counts it as its player's,
/// the health it was given at the change. Only in the second after it: a
/// hurt later is the player's own.
fn even_out(m: &Mod) {
    let Some(e) = state().even.filter(|e| e.since.elapsed() >= COUNTED_AFTER) else { return };
    state().even = None;
    if game::player_ped(m) != Some(e.ped) || world::is_dead(m, e.ped) { return; }
    let (max, health) = (world::max_health(m, e.ped), world::health(m, e.ped));
    let Some((more, h)) = evened(e.most, e.health, max, health) else { return };
    if let Some(more) = more {
        world::set_max_health(m, e.ped, more);
    }
    world::set_health(m, e.ped, h);
    // The maximum is set in the game's own units: for its player it reads a
    // part of it (130 for 200, bench 2026-12-18), so 308 is set to read 200.
    m.log(&format!(
        "skin: health read {health:?} of {max:?} once the game counted the body as ours; set {h} of {} (raw), reads {:?} of {:?} now (was given {} of {})",
        more.unwrap_or(e.most),
        world::health(m, e.ped),
        world::max_health(m, e.ped),
        e.health,
        e.most
    ));
    if e.tries + 1 < EVEN_TRIES {
        state().even = Some(Even { since: Instant::now(), tries: e.tries + 1, ..e });
    }
}

/// What to set so that the body reads `most` health at most and `target` at
/// least, given what it reads (`max`, `health`): the maximum, if it must
/// change, and the health. `None` when it reads right, or can't be read, or
/// it is dead.
fn evened(most: i32, target: i32, max: Option<i32>, health: Option<i32>) -> Option<(Option<i32>, i32)> {
    let (max, health) = (max?, health?);
    if max <= 0 || health <= 0 { return None; }
    let more = if max < most { made_up(most, max) } else if max > most { Some(most) } else { None };
    if more.is_none() && health >= target { return None; }
    Some((more, if health < target { target } else { health.min(most) }))
}

/// What to set so that `most` is read, when setting `most` reads as `read`
/// (the game may give its player a part of what is set).
fn made_up(most: i32, read: i32) -> Option<i32> {
    if read <= 0 || read >= most { return None; }
    let (most, read) = (i64::from(most), i64::from(read));
    // Up: a point too many rather than one lost at each change.
    i32::try_from((most * most + read - 1) / read).ok()
}

fn own_style(m: &Mod, g: Guid) -> Option<i32> {
    if living(m, g) && ped::is_ped_human(m, g) == Some(true) { style(m, g) } else { None }
}

// The story character's style for this model's sex (`moves`), the one the
// copy in other games gets too; our own character's when that's unknown (sex
// unread, or not human).
fn style_for(human: Option<bool>, model: Option<i32>, own: Option<i32>) -> Option<i32> {
    if human == Some(true) { model.or(own) } else { own }
}

// None: no event (animal, or ordinary successful maintenance).
fn verify(human: Option<bool>, wanted: Option<i32>, initial: bool,
    mut read: impl FnMut() -> Option<i32>, write: impl FnOnce(i32) -> bool) -> Option<bool>
{
    if human == Some(false) { return None; }
    let (Some(true), Some(wanted)) = (human, wanted) else { return initial.then_some(false) };
    let Some(current) = read() else { return initial.then_some(false) };
    if current == wanted { return initial.then_some(true); }
    Some(write(wanted) && read() == Some(wanted))
}

fn apply_style(m: &Mod, g: Guid, wanted: Option<i32>, initial: bool) {
    let human = if game::player_ped(m) == Some(g) && living(m, g) { ped::is_ped_human(m, g) } else { None };
    // Aiming and the first move need the personalities too: once a second,
    // as a respawn can put the model's back. The writers skip a value already set.
    if human == Some(true) && !crate::moves::apply_player(m, g) && initial {
        crate::stats::event("ev=skin_moves failed".into());
    }
    let wanted = style_for(human, crate::moves::brawl(m, g), wanted);
    if let Some(ok) = verify(human, wanted, initial, || style(m, g), |v| ped::set_ped_brawling_style(m, g, v).is_some()) {
        crate::stats::event(if ok { "ev=skin_style ok" } else { "ev=skin_style failed" }.into());
    }
}

// Respawn can reset the style without changing the handle. A replacement
// with the same model can receive style but is never ours to delete.
fn maintain(m: &Mod) {
    let skin = {
        let mut s = state();
        let Some(active) = &mut s.active else { return };
        if active.checked.elapsed() < Duration::from_secs(1) { return; }
        active.checked = Instant::now();
        *active
    };
    let Some(g) = game::player_ped(m) else {
        // Nobody to ask about (a loading screen): not two checks in a row.
        if let Some(active) = &mut state().active { active.settled(false, false); }
        return;
    };
    let calm = g == skin.own && in_play(m, g);
    if state().active.as_mut().is_some_and(|s| s.settled(g == skin.own, calm)) {
        came_home(m, skin);
    } else if g != skin.own && living(m, g) && skin.matches(g, world::model_of(m, g)) {
        let (_, wanted) = source(Some(skin), g, |own| own_style(m, own));
        if wanted != skin.style {
            let mut s = state();
            if let Some(active) = &mut s.active && active.checked == skin.checked {
                active.style = wanted;
            }
        }
        apply_style(m, g, wanted, false);
    }
}

fn shown(m: &Mod, ped: Guid, on: bool) {
    m.call(n::SET_ENTITY_VISIBLE, &Args::new().guid(ped).bool(on).bool(false));
    m.call(n::SET_ENTITY_COLLISION, &Args::new().guid(ped).bool(on).bool(on));
    m.call(n::FREEZE_ENTITY_POSITION, &Args::new().guid(ped).bool(!on));
}

fn take(m: &Mod, ped: Guid) -> bool {
    m.call(CHANGE_PLAYER_PED, &Args::new().int(0).guid(ped).bool(true).bool(false).bool(false));
    game::player_ped(m) == Some(ped)
}

/// Moves the player into `ped` where `from` stands.
fn move_into(m: &Mod, from: Guid, ped: Guid) -> bool {
    let at = game::coords(m, from);
    let heading = world::heading(m, from);
    shown(m, ped, true);
    if !take(m, ped) {
        return false;
    }
    if let (Some(at), Some(h)) = (at, heading) {
        world::set_coords(m, ped, at);
        world::set_heading(m, ped, h);
    }
    true
}

/// Alive, the picture there and the game's own camera on: no death, loading
/// screen or scene that still has its own plans for the character.
fn in_play(m: &Mod, player: Guid) -> bool {
    ped::is_ped_dead_or_dying(m, player, 1) == Some(false)
        && world::screen_faded_in(m)
        && m.call(n::IS_GAMEPLAY_CAM_RENDERING, &Args::new()).is_some_and(|r| r.bool())
}

/// The game put us back into our own character by itself: it is shown and
/// moves again, and the ped we played goes.
fn came_home(m: &Mod, skin: Skin) {
    shown(m, skin.own, true);
    // Keep the old skin for maintain to retry after protection::tick.
    if crate::protection::pending_for(skin.borrowed) { return; }
    state().active = None;
    if world::exists(m, skin.borrowed) {
        shown(m, skin.borrowed, false);
        world::delete(m, skin.borrowed, false);
    }
}

/// Back into our own character; the ped we played goes.
fn restore(m: &Mod, unloading: bool) {
    let Some(skin) = state().active else { return };
    let own = skin.own;
    let Some(now) = game::player_ped(m) else { return };
    if now == own {
        // Otherwise `maintain` does it once play goes on.
        if in_play(m, own) { came_home(m, skin); }
        return;
    }
    if world::existence(m, own) == Some(false) {
        state().active = None;
        return;
    }
    if !world::exists(m, own) { return; }
    if !skin.may_leave(now, || world::model_of(m, now)) { return; }
    if !crate::protection::drain(m) && !unloading {
        state().asked = Some(Ask::Back);
        return;
    }
    if move_into(m, now, own) {
        state().active = None;
        if skin.borrowed != now { return; }
        shown(m, now, false);
        world::delete(m, now, false);
    } else {
        shown(m, own, false);
        crate::ui::notify(&m, "could not switch back", 4000);
    }
}

/// Back to ourselves at once (the mod is going).
pub fn stop(m: &Mod) {
    state().ask(None);
    let given_up = state().pending.take();
    if let Some(p) = given_up { give_up(m, p, "given up"); }
    let skin = state().active;
    if let Some(skin) = skin && game::player_ped(m) == Some(skin.own) {
        // No later check comes: the mod is going.
        came_home(m, skin);
        return;
    }
    restore(m, true);
}

/// Moves an asked change on.
pub fn tick(m: &Mod) {
    maintain(m);
    even_out(m);
    let asked = state().asked.take();
    match asked {
        Some(Ask::Back) => {
            let given_up = state().pending.take();
            if let Some(p) = given_up { give_up(m, p, "given up"); }
            restore(m, false);
        }
        Some(Ask::Become(model, preset)) => {
            if state().last.is_some_and(|at| at.elapsed() < BETWEEN) {
                crate::ui::notify(&m, "wait a few seconds between ped changes", 3000);
                crate::stats::event("ev=skin_too_fast".into());
            } else if world::model_valid(m, model) {
                let given_up = state().pending.take();
                if let Some(p) = given_up { give_up(m, p, "given up"); }
                state().pending = Some(Pending::new(model, preset, None));
            } else {
                crate::ui::notify(&m, "the game has no such ped", 4000);
            }
        }
        Some(Ask::Make(model, key)) => {
            // `make` refuses while anything else is under way.
            if world::model_valid(m, model) {
                state().pending = Some(Pending::new(model, None, Some(Fitting { key, ..Fitting::default() })));
            } else {
                failed("no such ped", Vec::new());
            }
        }
        None => {}
    }
    let Some(mut p) = state().pending.take() else { return };
    let Some(player) = game::player_ped(m) else {
        give_up(m, p, "no player");
        return;
    };
    // With a look, its model's catalogue is loaded first, and others asked
    // for may go before.
    if p.since.elapsed() > if p.fitting.is_some() { WAIT * 2 } else { WAIT } {
        give_up(m, p, "did not appear");
        return;
    }
    // Not in a car: the new ped would be left outside it.
    if game::in_any_vehicle(m, player).unwrap_or(true) || world::is_dead(m, player) {
        give_up(m, p, "not on foot");
        return;
    }
    if p.fitting.is_some() {
        if let Some(p) = fit(m, player, p) {
            state().pending = Some(p);
        }
        return;
    }
    match p.made {
        None => {
            if world::load_model(m, p.model)
                && let Some((mut at, heading)) = world::ahead_of(m, player, 1.0)
            {
                at.z += 0.5;
                let before = world::closest_ped(m, at, FIND_RADIUS);
                // A preset that isn't one of this model's is left out: a look at random, as before.
                if world::request_ped_with_preset(m, p.model, at, heading, p.preset).0 {
                    p.made = Some((at, before));
                }
            }
        }
        Some((at, before)) => {
            let new = world::closest_ped(m, at, FIND_RADIUS).filter(|&g| {
                Some(g) != before && g != player && !is_own(g)
                    && !puppets::is_puppet(g) && !objects::is_object(g) && !npcs::is_shared(g)
                    && world::model_of(m, g) == Some(p.model)
            });
            if let Some(ped) = new {
                match go_into(m, player, ped, p.model, |g| _ = world::delete(m, g, false)) {
                    None => state().pending = Some(p),
                    Some(true) => {}
                    Some(false) => crate::ui::notify(&m, "the game did not switch", 4000),
                }
                return;
            }
        }
    }
    state().pending = Some(p);
}

/// A change given up on. With a look made to measure, the script is told why
/// and what came for it is let go of ([`Fitting::let_go`]); without, the
/// player is told as before.
fn give_up(m: &Mod, p: Pending, why: &'static str) {
    let Some(f) = p.fitting else {
        let words = match why {
            "did not appear" => "that ped did not appear",
            "not on foot" => "get on your feet first",
            _ => return,
        };
        crate::ui::notify(&m, words, 4000);
        return;
    };
    match f.let_go() {
        LetGo::Nothing => {}
        LetGo::NotFound(request) => crate::tailor::not_found(request),
        LetGo::Delete(ped) => crate::tailor::take_away(ped),
    }
    failed(why, Vec::new());
}

fn failed(why: &'static str, unknown: Vec<u32>) {
    crate::stats::event(format!("ev=skin_make_failed why={} unknown={}", why.replace(' ', "_"), unknown.len()));
    state().making = Some(Making::Failed { why, unknown });
}

/// One step of our ped in a look made to measure (`p.fitting`): the tailor
/// asked until the look is ready, the ped asked for in it, found by the look
/// it was made from, and played. Gives what is still pending.
fn fit(m: &Mod, player: Guid, mut p: Pending) -> Option<Pending> {
    let f = p.fitting.as_mut()?;
    if let Some(ped) = f.found {
        return match go_into(m, player, ped, p.model, crate::tailor::take_away) {
            None => Some(p),
            Some(true) => {
                state().making = Some(Making::Made);
                None
            }
            Some(false) => {
                failed("the game did not switch", Vec::new());
                None
            }
        };
    }
    if let (Some(request), Some((at, _))) = (f.request, p.made) {
        let Some(now) = crate::pool::ped_snapshot() else { return Some(p) };
        let near = |c: Vector3| ((c.x - at.x).powi(2) + (c.y - at.y).powi(2) + (c.z - at.z).powi(2)).sqrt() <= FIND_RADIUS;
        let ours: Vec<Guid> = now
            .into_iter()
            .filter(|&g| {
                !f.before.contains(&g)
                    && g != player
                    && world::model_of(m, g) == Some(p.model)
                    && game::coords(m, g).is_some_and(near)
                    && m.call(n::DOES_ENTITY_BELONG_TO_THIS_SCRIPT, &Args::new().guid(g).bool(false)).is_some_and(|r| r.bool())
                    && !puppets::is_puppet(g)
                    && !crate::is_ours(g)
                    && crate::tailor::made_by(request, g)
            })
            .collect();
        match ours[..] {
            [] => return Some(p),
            [ped] => {
                crate::tailor::worn_by(request, ped);
                m.call(n::SET_ENTITY_AS_MISSION_ENTITY, &Args::new().guid(ped).bool(true).bool(true));
                f.found = Some(ped);
                return fit(m, player, p);
            }
            // An earlier request in the same look came too: neither is taken.
            _ => {
                give_up(m, p, "not certain which ped is ours");
                return None;
            }
        }
    }
    // One request in flight at a time: a placed person's goes first.
    if !f.started && (state().people_asking(Instant::now()) || crate::tailor::asking()) {
        return Some(p);
    }
    if !world::load_model(m, p.model) {
        return Some(p);
    }
    let Some((mut at, heading)) = world::ahead_of(m, player, 1.0) else { return Some(p) };
    at.z += 0.5;
    let Some(before) = crate::pool::ped_snapshot() else { return Some(p) };
    f.started = true;
    match crate::tailor::step(m, p.model, f.key, at) {
        crate::tailor::Step::Wait => {}
        crate::tailor::Step::Failed(why) => {
            failed(why, crate::tailor::failed(f.key).map_or_else(Vec::new, |f| f.unknown));
            return None;
        }
        crate::tailor::Step::Ready(request, name) => {
            if world::request_ped_made(m, p.model, at, heading, name) {
                f.request = Some(request);
                f.before = before.into_iter().collect();
                p.made = Some((at, None));
            } else {
                // Its look goes back at once; asked again next tick, until
                // the wait is over.
                crate::tailor::refused(m, request);
            }
        }
    }
    Some(p)
}

/// Plays `ped` instead of `player`: `None` while the melee protection is not
/// done with the body we leave (try again next tick), else whether the game
/// switched. A ped the game did not switch to is given to `discard`.
fn go_into(m: &Mod, player: Guid, ped: Guid, model: u64, discard: impl FnOnce(Guid)) -> Option<bool> {
    if !crate::protection::drain(m) {
        return None;
    }
    // Home again a moment ago and not yet tidied up: the old
    // borrowed ped must not stay behind.
    let home = state().active.filter(|s| s.own == player);
    if let Some(old) = home { came_home(m, old); }
    let previous = state().active;
    let (own, wanted) = source(previous, player, |g| own_style(m, g));
    m.call(n::SET_ENTITY_AS_MISSION_ENTITY, &Args::new().guid(ped).bool(true).bool(true));
    let health = world::health(m, player);
    let was = world::max_health(m, player);
    // Our own character's: a borrowed ped made before may hold less.
    let most = world::max_health(m, own).filter(|&h| h > 0);
    if !move_into(m, player, ped) {
        if game::player_ped(m) == Some(player) { discard(ped); }
        return Some(false);
    }
    // A made ped holds very little (10): ours first, or the health
    // is capped at its own. The same natives as health.set's cap
    // (with GET/SET_PED_MAX_HEALTH it stayed at about 10 in the game).
    if let Some(most) = most {
        world::set_max_health(m, ped, most);
    }
    let target = health.map(|h| most.map_or(h, |most| carried(h, was, most)));
    if let Some(h) = target {
        world::set_health(m, ped, h);
    }
    {
        let mut s = state();
        let checked = Instant::now();
        // And again once the game counts it as the player's.
        s.even = most.zip(target).map(|(most, health)| Even { ped, most, health, since: checked, tries: 0 });
        s.active = Some(Skin {
            own,
            borrowed: ped, model, style: wanted, checked, home: false,
        });
        s.last = Some(checked);
    }
    retire(previous, player, |g| shown(m, g, false), |g| { world::delete(m, g, false); });
    crate::stats::event("ev=skin_changed".into());
    // Finish the swap even on native failure. A second rapid
    // CHANGE_PLAYER_PED is unsafe; maintain retries in place.
    apply_style(m, ped, wanted, true);
    m.log(&format!(
        "skin: now {:x} ({ped}), health {:?} of {:?} (the body before read {health:?} of {was:?})",
        model,
        world::health(m, ped),
        world::max_health(m, ped)
    ));
    Some(true)
}

/// The state as it is when nothing was asked, for tests that touch it.
#[cfg(test)]
pub(crate) fn reset_for_test() {
    *state() = State { asked: None, pending: None, active: None, last: None, making: None, people: None, even: None };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank() -> State {
        State { asked: None, pending: None, active: None, last: None, making: None, people: None, even: None }
    }

    fn making(key: u64) -> Pending {
        Pending::new(7, None, Some(Fitting { key, ..Fitting::default() }))
    }

    #[test]
    fn health_is_set_again_once_the_game_has_changed_it() {
        // Read right: nothing to do.
        assert_eq!(evened(200, 199, Some(200), Some(199)), None);
        assert_eq!(evened(200, 150, Some(200), Some(180)), None, "healed meanwhile: kept");
        // The game took health off (the bench: 76 of 200 for 199).
        assert_eq!(evened(200, 199, Some(200), Some(76)), Some((None, 199)));
        // It gave a part of the maximum: set so that the whole is read.
        assert_eq!(evened(200, 199, Some(130), Some(130)), Some((Some(308), 199)));
        // More than ours: ours, and no more health than that.
        assert_eq!(evened(200, 150, Some(500), Some(400)), Some((Some(200), 200)));
        // Unread or dead: left alone.
        assert_eq!(evened(200, 199, None, Some(76)), None);
        assert_eq!(evened(200, 199, Some(200), None), None);
        assert_eq!(evened(200, 199, Some(200), Some(0)), None);
    }

    #[test]
    fn the_most_health_is_the_same_after_any_number_of_changes() {
        // A game that gives its player 65 % of what is set.
        let game = |set: i32| set * 65 / 100;
        for start in [200, 130, 100, 65, 10] {
            let mut most = start;
            for _ in 0..20 {
                most = game(made_up(most, game(most)).unwrap_or(most));
            }
            assert!((start..=start + 2).contains(&most), "{start} became {most}");
        }
        assert_eq!(made_up(100, 100), None);
        assert_eq!(made_up(100, 120), None);
        assert_eq!(made_up(100, 0), None, "unread, or dead: left as set");
        // As on the bench: 200 set read as 130; 308 set reads as 200 again.
        assert_eq!(made_up(200, 130), Some(308));
        assert_eq!(game(308), 200);
    }

    #[test]
    fn a_look_made_to_measure_waits_for_any_change_under_way_and_the_time_between() {
        let now = Instant::now();
        let mut s = blank();
        assert_eq!(s.may_make(now), Ok(()));
        s.asked = Some(Ask::Back);
        assert_eq!(s.may_make(now), Err("changing already"));
        s.asked = None;
        s.pending = Some(Pending::new(7, None, None));
        assert_eq!(s.may_make(now), Err("changing already"));
        s.pending = None;
        // The same time between two changes as `skin.set`'s.
        s.last = Some(now);
        assert_eq!(s.may_make(now + BETWEEN / 2), Err("too soon"));
        assert_eq!(s.may_make(now + BETWEEN), Ok(()));
    }

    #[test]
    fn a_look_not_begun_is_failed_when_something_else_is_asked() {
        let mut s = blank();
        s.ask(Some(Ask::Make(7, 1)));
        s.making = Some(Making::UnderWay);
        s.ask(Some(Ask::Become(7, None)));
        assert_eq!(s.making, Some(Making::Failed { why: "given up", unknown: vec![] }));
        // Another change, and nothing made: nothing to tell.
        s.making = None;
        s.ask(Some(Ask::Back));
        s.ask(None);
        assert_eq!(s.making, None);
    }

    #[test]
    fn the_look_is_wanted_from_the_ask_until_it_is_worn_or_given_up() {
        let mut s = blank();
        assert!(!s.wants(1));
        s.asked = Some(Ask::Make(7, 1));
        assert!(s.wants(1) && !s.wants(2));
        s.asked = None;
        s.pending = Some(making(1));
        assert!(s.wants(1) && !s.wants(2));
        // Played, or given up: the tailor may forget it.
        s.pending = None;
        assert!(!s.wants(1));
        s.pending = Some(Pending::new(7, None, None));
        assert!(!s.wants(1), "skin.set has no look of the tailor's");
    }

    #[test]
    fn what_is_given_up_tells_the_tailor_or_deletes_what_came() {
        let ped = Guid { low: 3, high: 0 };
        let mut f = Fitting { key: 1, ..Fitting::default() };
        assert_eq!(f.let_go(), LetGo::Nothing);
        assert!(!f.in_flight(), "nothing asked of the game yet: placed people go first");
        f.started = true;
        assert!(f.in_flight(), "the helper may be on its way");
        assert_eq!(f.let_go(), LetGo::Nothing);
        f.request = Some(9);
        assert!(f.in_flight());
        // Never found: if it comes after all, the tailor takes it away.
        assert_eq!(f.let_go(), LetGo::NotFound(9));
        f.found = Some(ped);
        assert!(!f.in_flight());
        // Found and not played: deleted, its look kept until it is gone.
        assert_eq!(f.let_go(), LetGo::Delete(ped));
    }

    #[test]
    fn placed_people_asking_hold_ours_back_only_while_they_say_so() {
        let now = Instant::now();
        let mut s = blank();
        assert!(!s.people_asking(now));
        s.people = Some(now);
        assert!(s.people_asking(now + PEOPLE_SEEN / 2));
        // Their turns stopped (no resources run): nobody asks any more.
        assert!(!s.people_asking(now + PEOPLE_SEEN));
    }

    #[test]
    fn carried_health_keeps_its_share_of_the_new_maximum() {
        assert_eq!(carried(170, Some(170), 170), 170);
        assert_eq!(carried(7, Some(10), 170), 119);
        assert_eq!(carried(85, None, 170), 85);
        assert_eq!(carried(500, None, 170), 170);
        assert_eq!(carried(1, Some(1000), 170), 1);
        assert_eq!(carried(50, Some(0), 170), 50);
    }

    #[test]
    fn same_model_respawn_can_receive_style_but_is_not_our_borrowed_ped() {
        let own = Guid { low: 1, high: 0 };
        let borrowed = Guid { low: 2, high: 0 };
        let new = Guid { low: 2, high: 1 };
        let skin = Skin { own, borrowed, model: 3, style: Some(4), checked: Instant::now(), home: false };
        assert!(skin.matches(new, Some(3)));
        assert_ne!(skin.borrowed, new);
        assert!(!skin.matches(own, Some(3)));
        assert!(!skin.matches(borrowed, None));
        assert!(!skin.matches(new, Some(5)));
        // The way back: our own ped always, another only with its model.
        assert!(skin.may_leave(borrowed, || None));
        assert!(skin.may_leave(new, || Some(3)));
        assert!(!skin.may_leave(new, || None) && !skin.may_leave(new, || Some(5)));
    }

    #[test]
    fn home_only_after_two_calm_checks_in_a_row() {
        let g = |low| Guid { low, high: 0 };
        let mut s = Skin { own: g(1), borrowed: g(2), model: 3, style: None, checked: Instant::now(), home: false };
        // A moment at home, then back in the borrowed one.
        assert!(!s.settled(true, true) && !s.settled(false, false));
        // Dead or loading between.
        assert!(!s.settled(true, true) && !s.settled(true, false) && !s.settled(true, true));
        assert!(s.settled(true, true));
        // No player at all for a check, as on a loading screen.
        assert!(!s.settled(false, false) && !s.settled(true, true) && s.settled(true, true));
    }

    #[test]
    fn missing_style_keeps_the_swap_and_retries_only_the_original() {
        let own = Guid { low: 1, high: 0 };
        let borrowed = Guid { low: 2, high: 0 };
        let (original, style) = source(None, own, |_| Some(0));
        assert_eq!((original, style), (own, None));
        let mut skin = Skin { own, borrowed, model: 3, style, checked: Instant::now(), home: false };
        assert_eq!(verify(Some(true), style, true, || panic!(), |_| panic!()), Some(false));
        let wanted = 0x802c604du32 as i32;
        skin.style = source(Some(skin), borrowed, |g| { assert_eq!(g, own); Some(wanted) }).1;
        assert_eq!(source(Some(skin), borrowed, |_| panic!()), (own, Some(wanted)));
    }

    #[test]
    fn exactly_one_retirement_with_or_without_style() {
        let own = Guid { low: 1, high: 0 };
        let borrowed = Guid { low: 2, high: 0 };
        let fresh = Guid { low: 2, high: 1 };
        for style in [None, Some(9)] {
            let skin = Skin { own, borrowed, model: 3, style, checked: Instant::now(), home: false };
            let mut hidden = Vec::new();
            let mut deleted = Vec::new();
            retire(None, own, |g| hidden.push(g), |_| panic!());
            retire(Some(skin), borrowed, |g| hidden.push(g), |g| deleted.push(g));
            retire(Some(skin), fresh, |_| panic!(), |_| panic!());
            assert_eq!(hidden, [own, borrowed]);
            assert_eq!(deleted, [borrowed]);
        }
    }

    #[test]
    fn an_unread_sex_keeps_our_own_style() {
        use crate::moves::{JASON, LUCIA, pick};
        let own = Some(0x1234);
        let model = |male| pick(Some(true), male).map(|m| m.brawl as i32);
        assert_eq!(style_for(Some(true), model(Some(true)), own), Some(JASON.brawl as i32));
        assert_eq!(style_for(Some(true), model(Some(false)), own), Some(LUCIA.brawl as i32));
        // Sex unread: no story style, so our own, never a guess.
        assert_eq!(style_for(Some(true), model(None), own), own);
        assert_eq!(style_for(None, Some(JASON.brawl as i32), own), own);
    }

    #[test]
    fn verify_once_and_never_write_to_animals_or_unknown_types() {
        let mut reads = [Some(9), Some(4)].into_iter();
        assert_eq!(verify(Some(true), Some(4), true, || reads.next().unwrap(), |v| v == 4), Some(true));
        assert_eq!(verify(Some(true), Some(4), false, || Some(4), |_| panic!()), None);
        assert_eq!(verify(Some(true), Some(4), true, || Some(9), |_| true), Some(false));
        assert_eq!(verify(Some(true), Some(4), true, || None, |_| panic!()), Some(false));
        assert_eq!(verify(None, Some(4), true, || panic!(), |_| panic!()), Some(false));
        assert_eq!(verify(Some(false), Some(4), true, || panic!(), |_| panic!()), None);
    }
}
