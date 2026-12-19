//! The race organizers: a person standing at each spot the race script asks
//! for (`race.organizers`), where races are browsed and opened. Each game
//! makes its own, near its player only: a script's ped, which the shared
//! population leaves alone (`npcs::ambient`). Held where it stands, unhurt,
//! deaf to the world, and made again if the game takes it away. Once held,
//! each has the game's own interaction with the script's words
//! (`race.organizer_prompt`), shown by the game as on its own people.
//!
//! Any other resource can stand people the same way (`peds.place`), each in
//! its own set of organizers ([`Placed`]), without the prompts. The sets
//! share the game's one count of 64 and take care not to take each other's
//! people: only one of them asks the game for a person at a time, and none
//! looks at, or removes, a person another holds.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

use larp_mod_api::natives as n;
use larp_mod_api::{Args, Guid, Mod, Vector3, game};
use mlua::{Table, Value};

use crate::world;

/// A raceway visitor (`a_m_x_aa_racewayambrosia_sport_mixed_mid_00`), when
/// the script names no model.
pub(crate) const DEFAULT_MODEL: u64 = 0x0c61_2b03_bf8b_de40;
/// The most organizers asked for at once, all resources together.
pub(crate) const MOST: usize = 64;
/// Cap for the new general API. The original race API keeps its historical
/// allowance so existing courses are not truncated; it still takes from the
/// same shared 64, with no separate pool or privileged allocation.
pub(crate) const PER_RESOURCE: usize = 16;
/// How often one resource may change what it places: a person is made and
/// removed with each change, so this bounds native creation and retirement
/// work instead of letting a script move its set every frame.
pub(crate) const CHANGE_EVERY: Duration = Duration::from_secs(1);
/// How often one resource may change only what its people wear: they are
/// dressed again, not made again.
pub(crate) const DRESS_EVERY: Duration = Duration::from_millis(250);
/// Made within this many metres of the player, taken away past `FAR`.
const NEAR: f32 = 120.0;
const FAR: f32 = 160.0;
/// How long a made ped is looked for, and how long before a failed one is
/// asked for again.
const FIND_FOR: Duration = Duration::from_secs(6);
const RETRY_AFTER: Duration = Duration::from_secs(5);
/// How far from its spot a new ped of the model is taken to be ours.
const FOUND_WITHIN: f32 = 1.5;
/// Left free this long once found, to settle on the ground, then held.
const SETTLE: Duration = Duration::from_millis(1500);
/// How far someone made to measure may be from their spot before they are
/// put back: a camera is on them.
const OFF_BY: f32 = 0.02;
/// Whether a ped looks at what goes on around it: (ped, on). Tried live.
const AMBIENT_LOOKS: u64 = 0xED71_1D80_4A7D_349C;
/// How long before an interaction the game would not make is tried again.
const RETRY_PROMPT: Duration = Duration::from_secs(2);
/// The longest a placed person in clothes of the script's stays out of sight
/// while they go on: then it shows, dressed or not.
const VEIL_FOR: Duration = Duration::from_secs(10);
/// The longest a person no longer asked for stays in sight while the people
/// asked for instead are on their way, and the longest in all when others
/// still are asked for meanwhile.
const NEXT_FOR: Duration = Duration::from_secs(8);
const NEXT_AT_MOST: Duration = Duration::from_secs(30);

/// One organizer the script asked for: where, facing which way (degrees,
/// 0 north, counter-clockwise), and who.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Want {
    pub at: [f32; 3],
    pub heading: f32,
    pub model: u64,
    /// The key of its look (`skin.preset`): the same clothes and face. None:
    /// the game picks a look.
    pub preset: Option<u32>,
    /// Dressed in clothes of the script's (`items`): its own come off. What
    /// it is dressed in can change without it being made again; being
    /// dressed or not can't, as its own clothes don't come back.
    pub dressed: bool,
    /// A look made to measure (`pieces`): its key with `tailor`.
    pub look: Option<u64>,
}

impl Want {
    /// The same person in the same place, whichever way they face: they are
    /// turned, not made again.
    fn same_person(&self, other: &Want) -> bool {
        Want { heading: other.heading, ..*self } == *other
    }
}

/// Whether two lists ask for the same people, whichever way each faces.
pub(crate) fn same_people(a: &[Want], b: &[Want]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.same_person(b))
}

/// `race.organizers({{x=, y=, z=, heading=, model="hex"}, ...})`.
/// At most `room` of them are kept: the game's 64 are shared with the people
/// other resources placed.
pub(crate) fn parse(list: &Table, room: usize) -> mlua::Result<Vec<Want>> {
    parse_within(list, room, Some(DEFAULT_MODEL))
}

/// `peds.place({{x=, y=, z=, heading=, model="hex"}, ...})`: the model is
/// asked for, and a long list is refused rather than cut.
pub(crate) fn parse_placed(list: &Table) -> mlua::Result<Vec<Want>> {
    let want = parse_within(list, PER_RESOURCE + 1, None)?;
    if want.len() > PER_RESOURCE {
        return Err(mlua::Error::runtime(format!("peds.place takes at most {PER_RESOURCE} people")));
    }
    Ok(want)
}

/// The list as a script gave it, up to `most` of it (the rest is left out);
/// a person with no `model` has `default`, or the list is refused.
fn parse_within(
    list: &Table,
    most: usize,
    default: Option<u64>,
) -> mlua::Result<Vec<Want>> {
    let mut out = Vec::new();
    for item in list.sequence_values::<Table>() {
        let t = item?;
        let num = |k: &str| -> mlua::Result<f32> {
            match t.get::<Value>(k)? {
                Value::Number(v) => Ok(v as f32),
                Value::Integer(v) => Ok(v as f32),
                _ => Err(mlua::Error::runtime(format!("an organizer needs a number {k}"))),
            }
        };
        let at = [num("x")?, num("y")?, num("z")?];
        let heading = match t.get::<Value>("heading")? {
            Value::Nil => 0.0,
            _ => num("heading")?,
        };
        if !at.iter().chain([&heading]).all(|v| v.is_finite()) {
            return Err(mlua::Error::runtime("an organizer's place is not a number"));
        }
        let model = match t.get::<Value>("model")? {
            Value::String(s) => {
                let s = s.to_str()?;
                u64::from_str_radix(s.trim_start_matches("0x"), 16)
                    .map_err(|_| mlua::Error::runtime(format!("model {s} is not a hex hash")))?
            }
            Value::Nil => {
                default.ok_or_else(|| mlua::Error::runtime("a person needs a model (a hex hash)"))?
            }
            _ => return Err(mlua::Error::runtime("an organizer's model is a hex string")),
        };
        let preset = match t.get::<Value>("preset")? {
            Value::Nil => None,
            Value::String(s) => Some(preset_key(&s.to_str()?)?),
            _ => return Err(mlua::Error::runtime("a preset is 8 hex digits, as skin.preset gives it")),
        };
        let look = match t.get::<Value>("pieces")? {
            Value::Nil => None,
            Value::Table(list) => {
                Some(crate::outfit::made::pieces_of(&list).map_err(|e| mlua::Error::runtime(format!("pieces: {e}")))?)
            }
            _ => return Err(mlua::Error::runtime("pieces is a list of hex names")),
        };
        if look.is_some() && preset.is_some() {
            return Err(mlua::Error::runtime("a person has a preset or pieces, not both"));
        }
        if out.len() < most {
            let dressed = !matches!(t.get::<Value>("items")?, Value::Nil);
            let look = look.map(|pieces| crate::tailor::order(model, pieces));
            out.push(Want { at, heading: heading.rem_euclid(360.0), model, preset, dressed, look });
        }
    }
    Ok(out)
}

/// A look's key as `skin.preset` writes it: 8 hex digits.
fn preset_key(text: &str) -> mlua::Result<u32> {
    let bad = || mlua::Error::runtime(format!("preset {text} is not 8 hex digits"));
    if text.len() != 8 {
        return Err(bad());
    }
    u32::from_str_radix(text, 16).map_err(|_| bad())
}

/// Whether `asked` more people fit with those already asked for by the race
/// (`race`) and by other resources (`others`): the game's 64 are shared.
pub(crate) fn fits(race: usize, others: usize, asked: usize) -> bool {
    race + others + asked <= MOST
}

/// Whether a resource whose list last changed at `last` may change it at
/// `now`. A first change always may.
pub(crate) fn may_change(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|t| now.saturating_duration_since(t) >= CHANGE_EVERY)
}

enum State {
    /// Not here: too far, or waiting its turn.
    Away,
    /// Asked of the game; the peds there before, and the number of the
    /// request with `tailor` for a look made to measure.
    Asked { before: HashSet<Guid>, since: Instant, request: Option<u64> },
    /// Here, since; held once settled.
    Here { ped: Guid, since: Instant, held: bool },
    Failed { since: Instant },
}

/// The game's interaction on an organizer: its id, words, and whether it
/// read as pressed last frame.
struct Prompt {
    id: i32,
    words: String,
    down: bool,
}

struct Organizer {
    want: Want,
    state: State,
    prompt: Option<Prompt>,
    tried: Option<Instant>,
    /// The last try at its interaction failed (until one works).
    prompt_failed: bool,
    /// Why it could not be asked for has been logged: once is enough.
    told: bool,
    /// Asked to face another way since it was last turned.
    turn: bool,
}

impl Organizer {
    fn new(want: Want) -> Self {
        Organizer {
            want,
            state: State::Away,
            prompt: None,
            tried: None,
            prompt_failed: false,
            told: false,
            turn: false,
        }
    }

    /// Gone from the list: its person and interaction removed. A person
    /// still on the way is given back, to be looked out for and removed
    /// when they come.
    fn take_away(self, m: &Mod, shown: bool) -> Option<Orphan> {
        if let Some(p) = self.prompt {
            crate::game_interaction::remove(m, p.id);
        }
        let orphan = leave(self.want, self.state);
        if shown {
            // In sight: it stays until those asked for instead are.
            orphan.map(Orphan::waiting)
        } else {
            orphan
        }
    }
}

/// A person whose organizer is no longer wanted, to be removed: still on the
/// way (looked for until `FIND_FOR`), or found then (removed once `SETTLE`
/// has passed since, unless another part of sixm has them by then). `touched`:
/// they stood as an organizer, so there is something of ours to undo.
/// `waits`: it was in sight when its set changed, and stays in sight while the
/// people asked for instead come (see [`stays`]); `hidden`:
/// taken out of sight, to be removed.
enum Orphan {
    Asked { want: Want, before: HashSet<Guid>, since: Instant, request: Option<u64> },
    Found { ped: Guid, found: Instant, touched: bool, waits: Option<Waits>, hidden: bool },
}

/// How long one in sight waits for those asked for instead.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Waits {
    since: Instant,
    until: Instant,
}

impl Waits {
    fn from(now: Instant) -> Waits {
        Waits { since: now, until: now + NEXT_FOR }
    }

    /// Someone else is asked for: their time begins again, but not for ever.
    fn renewed(self, now: Instant) -> Waits {
        Waits { until: (now + NEXT_FOR).min(self.since + NEXT_AT_MOST), ..self }
    }
}

impl Orphan {
    fn waiting(self) -> Orphan {
        match self {
            Orphan::Found { ped, found, touched, hidden, .. } => {
                Orphan::Found { ped, found, touched, waits: Some(Waits::from(Instant::now())), hidden }
            }
            asked => asked,
        }
    }
}

/// An organizer's state given up: what is left to remove.
fn leave(want: Want, state: State) -> Option<Orphan> {
    match state {
        State::Asked { before, since, request } => Some(Orphan::Asked { want, before, since, request }),
        State::Here { ped, since, .. } => {
            Some(Orphan::Found { ped, found: since, touched: true, waits: None, hidden: false })
        }
        State::Away | State::Failed { .. } => None,
    }
}

/// Whether a person no longer asked for, in sight when its set changed, stays
/// in sight now: while the people asked for instead are still `coming`, for
/// as long as it `waits`. Then it goes the moment they show, so
/// the old and the new never stand there together, and nobody is left with an
/// empty spot while the new one is made and dressed.
fn stays(waits: Option<Waits>, coming: bool, now: Instant) -> bool {
    waits.is_some_and(|w| coming && now < w.until)
}

/// What to do with a person taken for an organizer.
#[derive(Debug, PartialEq)]
enum Verdict {
    /// Another part of sixm has them (another player's copy, a spawned
    /// one): freed as they were, never deleted.
    LetGo,
    /// Found too lately to be sure no copy is registered for them yet.
    Wait,
    Delete,
}

fn verdict(claimed: bool, since_found: Duration) -> Verdict {
    if claimed {
        Verdict::LetGo
    } else if since_found < SETTLE {
        Verdict::Wait
    } else {
        Verdict::Delete
    }
}

/// Whether another part of sixm has this person: a player's copy, a shared
/// person, one spawned. Such a copy can be registered a moment after the
/// ped is made, so this is asked again for as long as it is held.
fn claimed(ped: Guid) -> bool {
    crate::puppets::is_puppet(ped) || crate::is_ours(ped)
}

/// The list in the order asked for, each one already there kept (the first
/// with that place, once): the list, those no longer asked for, and whether
/// any organizer's place in it changed.
fn arrange(old: Vec<Organizer>, want: &[Want]) -> (Vec<Organizer>, Vec<Organizer>, bool) {
    let before: Vec<Want> = old.iter().map(|o| o.want).collect();
    let mut left: Vec<Option<Organizer>> = old.into_iter().map(Some).collect();
    let mut list = Vec::with_capacity(want.len());
    for w in want {
        let found = left.iter_mut().find(|o| o.as_ref().is_some_and(|o| o.want.same_person(w))).and_then(Option::take);
        let mut o = found.unwrap_or_else(|| Organizer::new(*w));
        o.turn |= o.want.heading != w.heading;
        o.want = *w;
        list.push(o);
    }
    let gone: Vec<Organizer> = left.into_iter().flatten().collect();
    let changed = before.len() != want.len() || before.iter().zip(want).any(|(a, b)| a != b);
    (list, gone, changed)
}

/// What the other sets of organizers hold, as last seen: their people, which
/// this set neither looks at nor removes, and whether one of them has a
/// request with the game in flight (two at once could not be told apart).
#[derive(Default, Clone, Debug, PartialEq)]
pub(crate) struct Others {
    held: HashSet<Guid>,
    asking: bool,
}

#[derive(Default)]
pub(crate) struct Organizers {
    list: Vec<Organizer>,
    others: Others,
    /// People asked for whose organizer went before they came.
    orphans: Vec<Orphan>,
    made: u32,
    failed: u32,
    prompts_failed: u32,
    /// The organizer whose interaction was pressed, until taken.
    pressed: Option<usize>,
    /// People here kept out of sight until they are dressed ([`Placed`]
    /// shows them with [`Organizers::reveal`]).
    veiled: HashSet<Guid>,
}

fn distance(a: [f32; 3], b: Vector3) -> f32 {
    ((a[0] - b.x).powi(2) + (a[1] - b.y).powi(2) + (a[2] - b.z).powi(2)).sqrt()
}

impl Organizers {
    pub(crate) fn tick(&mut self, m: &Mod, enabled: bool, want: &[Want], words: Option<&str>) {
        if !enabled {
            self.clear(m);
            self.orphans(m);
            return;
        }
        // In the order asked for, as the script numbers them: those no longer
        // asked for go, new ones join. A press is the script's number for
        // one, so one from before a change is dropped.
        let others = want.iter().any(|w| !self.list.iter().any(|o| o.want.same_person(w)));
        let (list, gone, changed) = arrange(std::mem::take(&mut self.list), want);
        self.list = list;
        if changed {
            self.pressed = None;
        }
        if others {
            // Others are asked for again before the last ones came: who is in
            // sight waits for these now. Not for one only turned.
            for o in &mut self.orphans {
                if let Orphan::Found { waits: Some(w), .. } = o {
                    *w = w.renewed(Instant::now());
                }
            }
        }
        for o in gone {
            let shown = matches!(o.state, State::Here { ped, .. } if !self.veiled.contains(&ped));
            if let Some(orphan) = o.take_away(m, shown) {
                self.orphans.push(orphan);
            }
        }
        self.orphans(m);
        if self.list.is_empty() {
            self.veiled.clear();
            return;
        }
        let Some(me) = game::player_ped(m).and_then(|p| game::coords(m, p)) else { return };
        // One request in flight at a time: two near each other could not be
        // told apart.
        let mut asking = self.others.asking || self.asking() || crate::tailor::asking() || crate::skin::asking();
        let held = self.held_with_others();
        let mut leaving = Vec::new();
        let mut came = false;
        for o in &mut self.list {
            let gap = distance(o.want.at, me);
            o.state = match std::mem::replace(&mut o.state, State::Away) {
                State::Here { ped, .. } if claimed(ped) => {
                    // Not ours after all: let go, as it was, and not deleted.
                    if let Some(p) = o.prompt.take() {
                        crate::game_interaction::remove(m, p.id);
                    }
                    if self.veiled.remove(&ped) {
                        seen(m, ped, true);
                    }
                    let_go(m, ped);
                    self.failed += 1;
                    m.log(&format!("race: the organizer at {:?} is another part of sixm's: let go", o.want.at));
                    State::Failed { since: Instant::now() }
                }
                State::Here { ped, since, held } if gap > FAR || world::existence(m, ped) == Some(false) => {
                    if let Some(orphan) = leave(o.want, State::Here { ped, since, held }) {
                        leaving.push(orphan);
                    }
                    State::Away
                }
                State::Here { ped, since, held } => {
                    if !held && since.elapsed() >= SETTLE {
                        hold(m, ped, o.want.heading);
                    }
                    if !held && o.want.look.is_some() {
                        keep_in_place(m, ped, o.want.at);
                    }
                    if std::mem::take(&mut o.turn) {
                        let _ = world::set_heading(m, ped, o.want.heading);
                    }
                    if since.elapsed() >= VEIL_FOR && self.veiled.remove(&ped) {
                        // Its clothes are taking too long: shown as it is.
                        seen(m, ped, true);
                        came = true;
                        m.log(&format!("people: a placed person at {:?} shown before it was dressed", o.want.at));
                    }
                    State::Here { ped, since, held: held || since.elapsed() >= SETTLE }
                }
                State::Away if gap <= NEAR && !asking => match ask(m, &o.want).holding(&mut asking, crate::tailor::asking) {
                    Ask::Asked(before, request) => {
                        if request.is_some() {
                            // The two would push each other off the spot.
                            self.orphans.iter().for_each(|o| step_aside(m, o));
                        }
                        State::Asked { before, since: Instant::now(), request }
                    }
                    Ask::Loading => State::Away,
                    Ask::Refused(why) => {
                        // Not asked again for a while: a script's model that
                        // is not one, or a game with no room, is not a thing
                        // to ask about every frame.
                        self.failed += 1;
                        if !std::mem::replace(&mut o.told, true) {
                            m.log(&format!(
                                "race: no person at {:?} (model {:016x}): {why}",
                                o.want.at, o.want.model
                            ));
                        }
                        State::Failed { since: Instant::now() }
                    }
                },
                State::Asked { before, since, request } => match find(m, &o.want, &before, &held, request) {
                    Found::One(ped) => {
                        settle(m, ped, o.want.heading);
                        if let Some(request) = request {
                            crate::tailor::worn_by(request, ped);
                            look_ahead(m, ped);
                        }
                        o.turn = false;
                        if o.want.dressed {
                            // Its own clothes come off before the script's go
                            // on: out of sight until it is dressed.
                            seen(m, ped, false);
                            self.veiled.insert(ped);
                        } else {
                            came = true;
                        }
                        self.made += 1;
                        asking = false;
                        State::Here { ped, since: Instant::now(), held: false }
                    }
                    Found::Unsure(n) => {
                        // Not certain which is ours: none is touched.
                        self.failed += 1;
                        asking = false;
                        request.map(crate::tailor::not_found);
                        m.log(&format!("race: {n} people could be the organizer at {:?}: left out for now", o.want.at));
                        State::Failed { since: Instant::now() }
                    }
                    Found::None if since.elapsed() > FIND_FOR => {
                        self.failed += 1;
                        asking = false;
                        request.map(crate::tailor::not_found);
                        m.log(&format!("race: no organizer came at {:?} (model {:016x})", o.want.at, o.want.model));
                        State::Failed { since: Instant::now() }
                    }
                    Found::None => State::Asked { before, since, request },
                },
                State::Failed { since } if retry_due(since.elapsed()) => State::Away,
                other => other,
            };
        }
        self.orphans.extend(leaving);
        let here = self.held();
        self.veiled.retain(|ped| here.contains(ped));
        if came {
            // Someone came into sight: those they take the place of go now,
            // not a turn later.
            self.orphans(m);
        }
        self.prompts(m, words);
    }

    /// Shows a person kept out of sight until it was dressed; those it takes
    /// the place of go at once.
    pub(crate) fn reveal(&mut self, m: &Mod, ped: Guid) {
        if self.veiled.remove(&ped) {
            seen(m, ped, true);
            self.orphans(m);
        }
    }

    /// Whether `ped` is here but kept out of sight.
    pub(crate) fn veiled(&self, ped: Guid) -> bool {
        self.veiled.contains(&ped)
    }

    /// Whether some person asked for isn't in sight yet: on its way, waiting
    /// its turn, or here but still being dressed.
    fn coming(&self) -> bool {
        self.list.iter().any(|o| match o.state {
            State::Away | State::Asked { .. } => true,
            State::Here { ped, .. } => self.veiled.contains(&ped),
            State::Failed { .. } => false,
        })
    }

    /// The people standing as organizers now.
    pub(crate) fn held(&self) -> HashSet<Guid> {
        self.list.iter().filter_map(|o| if let State::Here { ped, .. } = o.state { Some(ped) } else { None }).collect()
    }

    /// The person for each one asked for, in the order asked: none while
    /// not here yet.
    fn peds(&self) -> Vec<Option<Guid>> {
        self.list.iter().map(|o| if let State::Here { ped, .. } = o.state { Some(ped) } else { None }).collect()
    }

    /// Those, and the other sets' people: none of them is looked for or
    /// removed here.
    fn held_with_others(&self) -> HashSet<Guid> {
        let mut held = self.held();
        held.extend(self.others.held.iter().copied());
        held
    }

    /// Whether a person is being asked of the game for this set.
    pub(crate) fn asking(&self) -> bool {
        self.orphans.iter().any(|o| matches!(o, Orphan::Asked { .. }))
            || self.list.iter().any(|o| matches!(o.state, State::Asked { .. }))
    }

    /// What the other sets hold, before this one's turn.
    pub(crate) fn see(&mut self, others: Others) {
        self.others = others;
    }

    /// Nothing asked for, nobody left to remove.
    fn idle(&self) -> bool {
        self.list.is_empty() && self.orphans.is_empty()
    }

    /// People asked for whose organizer went: removed as they come.
    fn orphans(&mut self, m: &Mod) {
        if self.orphans.is_empty() {
            return;
        }
        let held = self.held_with_others();
        let coming = self.coming();
        let now = Instant::now();
        for o in std::mem::take(&mut self.orphans) {
            let keep = match o {
                Orphan::Asked { want, before, since, request } => match find(m, &want, &before, &held, request) {
                    // Found: kept a while, in case it is a copy not yet
                    // registered; out of sight, as nobody asks for it now.
                    Found::One(ped) => {
                        if let Some(request) = request {
                            crate::tailor::worn_by(request, ped);
                        }
                        seen(m, ped, false);
                        Some(Orphan::Found { ped, found: now, touched: false, waits: None, hidden: true })
                    }
                    Found::Unsure(n) => {
                        // Not certain which: none is touched.
                        request.map(crate::tailor::not_found);
                        m.log(&format!("race: {n} people could be an organizer no longer wanted at {:?}: left", want.at));
                        None
                    }
                    Found::None if since.elapsed() > FIND_FOR => {
                        request.map(crate::tailor::not_found);
                        None
                    }
                    Found::None => Some(Orphan::Asked { want, before, since, request }),
                },
                Orphan::Found { ped, found, touched, waits, hidden } => {
                    if world::existence(m, ped) == Some(false) || held.contains(&ped) {
                        None
                    } else if stays(waits, coming, now) && !claimed(ped) {
                        Some(Orphan::Found { ped, found, touched, waits, hidden })
                    } else {
                        let claimed = claimed(ped);
                        if !hidden && !claimed {
                            seen(m, ped, false);
                        }
                        let hidden = !claimed;
                        match verdict(claimed, found.elapsed()) {
                            Verdict::LetGo => {
                                // Another part of sixm's after all: in sight, as it was.
                                seen(m, ped, true);
                                // Never stood as one: their owner's settings stay.
                                if touched {
                                    let_go(m, ped);
                                }
                                None
                            }
                            Verdict::Wait => Some(Orphan::Found { ped, found, touched, waits: None, hidden }),
                            Verdict::Delete => {
                                world::delete(m, ped, false);
                                None
                            }
                        }
                    }
                }
            };
            self.orphans.extend(keep);
        }
    }

    /// Each held organizer's interaction, with these words (none without);
    /// made again when the game drops it; a press noted once.
    fn prompts(&mut self, m: &Mod, words: Option<&str>) {
        for (i, o) in self.list.iter_mut().enumerate() {
            let ped = match o.state {
                State::Here { ped, held: true, .. } => Some(ped),
                _ => None,
            };
            if let Some(p) = &o.prompt
                && (ped.is_none() || words != Some(p.words.as_str()) || !crate::game_interaction::live(m, p.id))
            {
                crate::game_interaction::remove(m, p.id);
                o.prompt = None;
            }
            if o.prompt.is_none()
                && let (Some(ped), Some(w)) = (ped, words)
                && o.tried.is_none_or(|t| t.elapsed() >= RETRY_PROMPT)
            {
                o.tried = Some(Instant::now());
                o.prompt_failed = false;
                match crate::game_interaction::on(m, ped, w) {
                    Some(id) => o.prompt = Some(Prompt { id, words: w.to_owned(), down: false }),
                    None => {
                        o.prompt_failed = true;
                        self.prompts_failed += 1;
                        if self.prompts_failed == 1 {
                            m.log("race: the game's interaction could not be put on an organizer");
                        }
                    }
                }
            }
            if let Some(p) = &mut o.prompt {
                let now = crate::game_interaction::completed(m, p.id);
                if now && !p.down {
                    m.log(&format!("race: organizer {} pressed", i + 1));
                    self.pressed = Some(i);
                }
                p.down = now;
            }
        }
    }

    /// Each organizer asked for, in order: `"ready"` (standing, held, and
    /// with its interaction where one is asked for), `"failed"` (the person
    /// did not come, or the interaction could not be put on them), or
    /// `"waiting"` (not made yet: far off, or on the way).
    pub(crate) fn states(&self, words: bool) -> Vec<&'static str> {
        self.list
            .iter()
            .map(|o| state_name(&o.state, words, o.prompt.is_some(), o.prompt_failed))
            .collect()
    }

    /// The organizer (its place in the list asked for) whose interaction
    /// was pressed since the last call.
    pub(crate) fn take_pressed(&mut self) -> Option<usize> {
        self.pressed.take()
    }

    /// Which organizer (its place in the list asked for) the player is
    /// focused on now, with how that was seen: the game's interaction
    /// target, its lock-on target, or free aim.
    pub(crate) fn focused(&self, m: &Mod) -> Option<(usize, &'static str)> {
        let peds: Vec<(usize, Guid)> = self
            .list
            .iter()
            .enumerate()
            .filter_map(|(i, o)| if let State::Here { ped, .. } = o.state { Some((i, ped)) } else { None })
            .collect();
        if peds.is_empty() {
            return None;
        }
        let mut target = [0u64; 2];
        let interacting = m
            .call(n::GET_PLAYER_INTERACTION_TARGET_ENTITY, &Args::new().int(0).ptr(target.as_mut_ptr()).bool(false).bool(false))
            .is_some_and(|r| r.bool());
        for &(i, ped) in &peds {
            if interacting && target[0] == ped.low && target[1] == ped.high {
                return Some((i, "interaction"));
            }
            if m.call(n::IS_PLAYER_TARGETTING_ENTITY, &Args::new().int(0).guid(ped).int(0)).is_some_and(|r| r.bool()) {
                return Some((i, "target"));
            }
            if m.call(n::IS_PLAYER_FREE_AIMING_AT_ENTITY, &Args::new().int(0).guid(ped)).is_some_and(|r| r.bool()) {
                return Some((i, "aim"));
            }
        }
        None
    }

    /// Every organizer given up. Those who have stood their time go now:
    /// sixm unloading (as on every update) has no next tick to do it.
    pub(crate) fn clear(&mut self, m: &Mod) {
        for o in std::mem::take(&mut self.list) {
            // Nothing comes instead: out of sight at once.
            if let Some(orphan) = o.take_away(m, false) {
                self.orphans.push(orphan);
            }
        }
        self.veiled.clear();
        self.pressed = None;
        self.orphans(m);
    }

    /// FasterMP unloading: no tick comes after this, so those still waiting out
    /// `SETTLE` are decided now. Copies of other players go with sixm too.
    /// One still on the way in a look made to measure is known by its look, and
    /// taken away, by the FasterMP loaded next (`tailor::adopt`).
    pub(crate) fn unload(&mut self, m: &Mod) {
        self.clear(m);
        for o in std::mem::take(&mut self.orphans) {
            let Orphan::Found { ped, touched, .. } = o else { continue };
            match verdict(claimed(ped), SETTLE) {
                Verdict::LetGo if touched => let_go(m, ped),
                Verdict::Delete if world::existence(m, ped) == Some(true) => {
                    world::delete(m, ped, false);
                }
                _ => {}
            }
        }
    }

    pub(crate) fn report(&self) -> String {
        let here = self.list.iter().filter(|o| matches!(o.state, State::Here { .. })).count();
        let prompts = self.list.iter().filter(|o| o.prompt.is_some()).count();
        format!(
            "Race organizers: asked {} | here {} | on the way, no longer wanted {} | made {} | failed {} | interactions {} (failed {})",
            self.list.len(),
            here,
            self.orphans.len(),
            self.made,
            self.failed,
            prompts,
            self.prompts_failed
        )
    }
}

/// The people other resources placed (`peds.place`): a set of organizers for
/// each resource, none with an interaction. They are the race's organizers
/// by another name, so a resource that stops, fails to start or is left
/// takes its people away the way the race does.
#[derive(Default)]
pub(crate) struct Placed {
    by_owner: BTreeMap<String, Organizers>,
    /// The look read of each person here, once it could be read: a person
    /// just made may not have one yet, so a failed read is tried again.
    looks: HashMap<Guid, u32>,
    /// What each person here who has clothes of the script's was dressed in.
    dressing: HashMap<Guid, Dressing>,
    /// Each resource's people whose clothes couldn't be put on, by place in
    /// its list: the clothes, and the key of the person's own look.
    fallen: BTreeMap<String, HashMap<usize, Fallen>>,
}

/// How long a placed person's clothes may take to go on before it is made
/// again in its own look: as long as `skin.outfit` gives a look.
const DRESS_FOR: Duration = Duration::from_secs(30);
/// How long the key of a placed person's look is waited for before its
/// clothes come off without it (a fallback is then a look the game picks).
const KEY_FOR: Duration = Duration::from_secs(5);

/// Where a placed person's clothes are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stage {
    /// The look asked for is to be checked, since then.
    #[default]
    Check,
    /// The look is going on, since then.
    Dressing(Instant),
    /// The look doesn't fit and nothing came off for it: the person stays as
    /// it is until another look is asked for.
    Refused,
}

/// What a turn of dressing a placed person came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Turn {
    Fine,
    /// Its clothes came off and the look can't be put on: make the person
    /// again, undressed, with this look key (`None`: the game picks one).
    MakeAgain(Option<u32>),
}

/// One placed person's clothes. Nothing comes off before every item asked
/// for is known to fit its model, and the key of its own look is read first:
/// a look that can't be put on after that makes the person again in its own
/// look, which FasterMP can always do for a person it made. Nothing about the
/// person's own pieces is asked of the game.
#[derive(Default)]
struct Dressing {
    stage: Stage,
    /// The look this stage is for, and when it was first asked.
    asked: Option<(crate::outfit::Look, Option<Instant>)>,
    /// The key of its own look, once read (`Some(None)`: it has no named
    /// one, or it couldn't be read in [`KEY_FOR`]).
    key: Option<Option<u32>>,
    /// Whether its own clothes came off.
    stripped: bool,
    dressed: crate::outfit::Dressed,
    /// How many of the items asked for were on, at the last turn.
    on: usize,
}

/// What dressing a placed person asks of the game: implemented by it, and by
/// the tests' stand-in.
trait Wardrobe {
    fn now(&mut self) -> Instant;
    /// Whether every item and colour of `look` fits `model` on `ped`: `None`
    /// while that can't be told yet.
    fn fits(&mut self, ped: Guid, model: u64, look: &crate::outfit::Look) -> Option<Result<(), String>>;
    /// The key of `ped`'s look, as `peds.presets` reads it: `None` while it
    /// can't be read, `Some(None)` for a look with no named key.
    fn look_key(&mut self, ped: Guid) -> Option<Option<u32>>;
    /// Takes the clothing and accessories off `ped`.
    fn strip(&mut self, ped: Guid) -> Result<crate::outfit::Stripped, String>;
    /// One turn of putting `look` on: how many of its items are on.
    fn dress(&mut self, dressed: &mut crate::outfit::Dressed, ped: Guid, model: u64, look: &crate::outfit::Look) -> usize;
    fn log(&mut self, line: String);
}

struct GameWardrobe<'a>(&'a Mod);

impl Wardrobe for GameWardrobe<'_> {
    fn now(&mut self) -> Instant {
        Instant::now()
    }
    fn fits(&mut self, ped: Guid, model: u64, look: &crate::outfit::Look) -> Option<Result<(), String>> {
        crate::outfit::fits(ped, model, look)
    }
    fn look_key(&mut self, ped: Guid) -> Option<Option<u32>> {
        crate::outfit::preset_of(ped)
    }
    fn strip(&mut self, ped: Guid) -> Result<crate::outfit::Stripped, String> {
        crate::outfit::strip_ped(ped)
    }
    fn dress(&mut self, dressed: &mut crate::outfit::Dressed, ped: Guid, model: u64, look: &crate::outfit::Look) -> usize {
        crate::outfit::dress_placed(self.0, dressed, ped, model, &look.items, &look.variants);
        dressed.count()
    }
    fn log(&mut self, line: String) {
        self.0.log(&line);
    }
}

impl Dressing {
    /// One turn for a person asked to wear `look`.
    fn step(&mut self, w: &mut impl Wardrobe, ped: Guid, model: u64, look: &crate::outfit::Look) -> Turn {
        if self.asked.as_ref().map(|a| &a.0) != Some(look) {
            // Another look: checked again, whatever became of the last one.
            self.asked = Some((look.clone(), None));
            self.stage = Stage::Check;
        }
        let now = w.now();
        match self.stage {
            Stage::Refused => Turn::Fine,
            Stage::Check => self.check(w, now, ped, model, look),
            Stage::Dressing(since) => {
                let on = w.dress(&mut self.dressed, ped, model, look);
                self.on = on;
                if on < look.items.len() && now.saturating_duration_since(since) >= DRESS_FOR {
                    w.log(format!(
                        "people: a placed person's clothes didn't go on ({on} of {}); it is made again in its own",
                        look.items.len()
                    ));
                    crate::stats::event(format!("ev=placed_outfit_back want={} on={on}", look.items.len()));
                    return Turn::MakeAgain(self.key.flatten());
                }
                Turn::Fine
            }
        }
    }

    fn check(&mut self, w: &mut impl Wardrobe, now: Instant, ped: Guid, model: u64, look: &crate::outfit::Look) -> Turn {
        let first = match &mut self.asked {
            Some((_, at)) => *at.get_or_insert(now),
            None => now,
        };
        match w.fits(ped, model, look) {
            // Not known yet (a person just made): tried again next turn.
            None => return Turn::Fine,
            Some(Err(why)) => {
                w.log(format!("people: a placed person's clothes not taken: {why}"));
                crate::stats::event("ev=placed_outfit_refused".to_owned());
                if self.stripped {
                    // A dressed person asked for clothes that don't fit: its
                    // own come back the one sure way.
                    return Turn::MakeAgain(self.key.flatten());
                }
                self.stage = Stage::Refused;
                return Turn::Fine;
            }
            Some(Ok(())) => {}
        }
        if !self.stripped {
            // The key of its own look, before anything comes off: what it is
            // made again in if the look can't be put on.
            if self.key.is_none() {
                match w.look_key(ped) {
                    Some(key) => self.key = Some(key),
                    None if now.saturating_duration_since(first) < KEY_FOR => return Turn::Fine,
                    None => {
                        w.log("people: a placed person's look can't be read; a fallback would be a look the game picks".into());
                        self.key = Some(None);
                    }
                }
            }
            match w.strip(ped) {
                // Read again next turn: a person just made may not be drawn yet.
                Err(why) if why.contains("cannot be read now") => return Turn::Fine,
                // Nothing came off (a model whose clothes are its skin): the
                // look goes on over them, as before.
                Err(why) => w.log(format!("people: clothes of a placed person not taken off: {why}")),
                Ok(_) => {}
            }
            self.stripped = true;
        }
        self.stage = Stage::Dressing(now);
        self.on = w.dress(&mut self.dressed, ped, model, look);
        Turn::Fine
    }

    /// Whether there is nothing more to wait for before `look` is seen: all
    /// of it is on, or it was refused and the person keeps its own clothes.
    fn done(&self, look: &crate::outfit::Look) -> bool {
        let current = self.asked.as_ref().is_some_and(|a| &a.0 == look);
        match self.stage {
            Stage::Refused => current,
            Stage::Dressing(_) => current && self.on >= look.items.len(),
            Stage::Check => false,
        }
    }
}

/// A placed person whose clothes couldn't be put on: the person and the
/// clothes asked for it then, and the key of its own look.
#[derive(Clone, Debug, PartialEq)]
struct Fallen {
    asked: Want,
    look: crate::outfit::Look,
    key: Option<u32>,
}

/// `want` as it is to be made: a person whose clothes couldn't be put on
/// (`fallen`, by its place in the list) is made undressed in its own look for
/// as long as the same person is asked for in the same clothes. Another
/// person in that place, other clothes, or none, and it's forgotten there.
fn as_made(want: &[Want], looks: &[Option<crate::outfit::Look>], fallen: &mut HashMap<usize, Fallen>) -> Vec<Want> {
    fallen.retain(|&i, f| want.get(i) == Some(&f.asked) && looks.get(i).and_then(Option::as_ref) == Some(&f.look));
    want.iter()
        .enumerate()
        .map(|(i, w)| match fallen.get(&i) {
            Some(f) => Want { dressed: false, preset: w.preset.or(f.key), ..*w },
            None => *w,
        })
        .collect()
}

/// Each person here, of those asked for, to dress: its place in the list,
/// its ped, its model and the clothes asked for it (`clothes`, in the order
/// of `want`).
pub(crate) fn to_dress<'a>(
    peds: &[Option<Guid>],
    want: &[Want],
    clothes: &'a [Option<crate::outfit::Look>],
) -> Vec<(usize, Guid, u64, &'a crate::outfit::Look)> {
    peds.iter()
        .zip(want)
        .zip(clothes)
        .enumerate()
        .filter_map(|(i, ((ped, w), look))| Some((i, (*ped)?, w.model, look.as_ref().filter(|_| w.dressed)?)))
        .collect()
}

impl Placed {
    /// What these sets hold, for the race's own set to keep away from.
    pub(crate) fn others(&self) -> Others {
        self.others_of(None)
    }

    /// Whether a person is being asked of the game for one of these sets.
    pub(crate) fn asking(&self) -> bool {
        self.by_owner.values().any(Organizers::asking)
    }

    /// What every set but `except`'s holds.
    fn others_of(&self, except: Option<&str>) -> Others {
        let mut others = Others::default();
        for (owner, set) in &self.by_owner {
            if Some(owner.as_str()) != except {
                others.held.extend(set.held());
                others.asking |= set.asking();
            }
        }
        others
    }

    /// One turn for every resource's set: those it asks for (`wants`, from
    /// the resources `running`), and those it no longer does, whose people
    /// are taken away.
    pub(crate) fn tick(
        &mut self,
        m: &Mod,
        race: &Organizers,
        wants: &BTreeMap<String, Vec<Want>>,
        clothes: &BTreeMap<String, Vec<Option<crate::outfit::Look>>>,
        running: impl Fn(&str) -> bool,
    ) {
        for owner in wants.keys() {
            if !self.by_owner.contains_key(owner) && running(owner) {
                self.by_owner.insert(owner.clone(), Organizers::default());
            }
        }
        let owners: Vec<String> = self.by_owner.keys().cloned().collect();
        let mut made = BTreeMap::new();
        for owner in owners {
            let mut others = self.others_of(Some(&owner));
            others.held.extend(race.held());
            others.asking |= race.asking();
            let asked = wants.get(&owner).map(Vec::as_slice).unwrap_or(&[]);
            let looks = clothes.get(&owner).map(Vec::as_slice).unwrap_or(&[]);
            let want = as_made(asked, looks, self.fallen.entry(owner.clone()).or_default());
            let enabled = running(&owner) && !want.is_empty();
            if let Some(set) = self.by_owner.get_mut(&owner) {
                set.see(others);
                set.tick(m, enabled, &want, None);
            }
            made.insert(owner, want);
        }
        self.by_owner.retain(|_, set| !set.idle());
        self.fallen.retain(|owner, f| self.by_owner.contains_key(owner) && !f.is_empty());
        self.dress(m, &made, clothes);
    }

    /// Dresses each person here that has clothes of its script's, and
    /// forgets those gone.
    fn dress(
        &mut self,
        m: &Mod,
        wants: &BTreeMap<String, Vec<Want>>,
        clothes: &BTreeMap<String, Vec<Option<crate::outfit::Look>>>,
    ) {
        let mut here = HashSet::new();
        for (owner, set) in &mut self.by_owner {
            let (Some(want), Some(looks)) = (wants.get(owner), clothes.get(owner)) else { continue };
            for (i, ped, model, look) in to_dress(&set.peds(), want, looks) {
                here.insert(ped);
                let d = self.dressing.entry(ped).or_default();
                if let Turn::MakeAgain(key) = d.step(&mut GameWardrobe(m), ped, model, look) {
                    // A person being dressed is made as asked: `want[i]` is the script's.
                    let f = Fallen { asked: want[i], look: look.clone(), key };
                    self.fallen.entry(owner.clone()).or_default().insert(i, f);
                } else if set.veiled(ped) && d.done(look) {
                    // Dressed: seen only now, never in its own clothes or bare.
                    set.reveal(m, ped);
                }
            }
        }
        self.dressing.retain(|ped, _| {
            let keep = here.contains(ped);
            if !keep {
                crate::outfit::retire_look(*ped);
            }
            keep
        });
        crate::outfit::set_placed(here);
    }

    /// How each person every resource placed is doing, in the order it asked
    /// for them (`peds.states`).
    pub(crate) fn states(&self) -> BTreeMap<String, Vec<PlacedState>> {
        self.by_owner.iter().map(|(owner, set)| (owner.clone(), set.list.iter().map(placed_state).collect())).collect()
    }

    /// The look of each person every resource placed, in the order it asked
    /// for them (`peds.presets`): the key `skin.preset` gives, or none while
    /// a person isn't here yet or its look can't be read. `read` is
    /// [`crate::outfit::preset_of`] in the game.
    pub(crate) fn looks(
        &mut self,
        read: impl Fn(Guid) -> Option<Option<u32>>,
    ) -> BTreeMap<String, Vec<Option<u32>>> {
        let mut here = HashSet::new();
        let mut out = BTreeMap::new();
        for (owner, set) in &self.by_owner {
            let looks = set
                .peds()
                .into_iter()
                .map(|ped| {
                    let ped = ped?;
                    here.insert(ped);
                    if set.veiled(ped) {
                        // Out of sight while its clothes go on: not here yet.
                        return None;
                    }
                    if let Some(&key) = self.looks.get(&ped) {
                        return Some(key);
                    }
                    let key = read(ped).flatten()?;
                    self.looks.insert(ped, key);
                    Some(key)
                })
                .collect();
            out.insert(owner.clone(), looks);
        }
        self.looks.retain(|ped, _| here.contains(ped));
        out
    }

    /// `owner`'s people given up now, at once where they have stood their
    /// time; the rest on the next turns.
    pub(crate) fn clear_owner(&mut self, m: &Mod, owner: &str) {
        if let Some(set) = self.by_owner.get_mut(owner) {
            set.clear(m);
        }
        self.forget_failures(owner);
    }

    /// `owner`'s clothes that couldn't be put on are forgotten: it stopped,
    /// and if it starts again before its people are gone, the same people in
    /// the same clothes are tried again rather than made undressed.
    fn forget_failures(&mut self, owner: &str) {
        self.fallen.remove(owner);
    }

    /// Everyone's people given up: a server left.
    pub(crate) fn clear(&mut self, m: &Mod) {
        for set in self.by_owner.values_mut() {
            set.clear(m);
        }
        self.fallen.clear();
        self.undress();
    }

    /// Nothing more goes on the people that are going.
    fn undress(&mut self) {
        for ped in std::mem::take(&mut self.dressing).into_keys() {
            crate::outfit::retire_look(ped);
        }
        crate::outfit::set_placed(HashSet::new());
    }

    /// FasterMP unloading: no turn comes after this.
    pub(crate) fn unload(&mut self, m: &Mod) {
        for set in self.by_owner.values_mut() {
            set.unload(m);
        }
        self.by_owner.clear();
        self.undress();
    }

    pub(crate) fn report(&self) -> String {
        let here: usize = self.by_owner.values().map(|s| s.held().len()).sum();
        format!("Placed people: resources {} | here {}", self.by_owner.len(), here)
    }
}

/// What came of asking for a person.
enum Ask {
    /// Asked of the game; the peds there before, and the number of the
    /// request with `tailor` for a look made to measure.
    Asked(HashSet<Guid>, Option<u64>),
    /// The model is still on its way: try again next frame.
    Loading,
    /// Not to be asked again for a while, and why.
    Refused(&'static str),
}

impl Ask {
    /// Notes in `asking` whether the game has a request in flight after this:
    /// this one, or for a look still to come, that of its `helper`.
    fn holding(self, asking: &mut bool, helper: impl FnOnce() -> bool) -> Ask {
        *asking = match self {
            Ask::Asked(..) => true,
            Ask::Loading | Ask::Refused(_) => helper(),
        };
        self
    }
}

/// The model loaded, the peds here noted, and the ped asked for. A model
/// that is not one is refused before it is requested, so a script's wrong
/// hash costs one call every few seconds, not every frame.
fn ask(m: &Mod, w: &Want) -> Ask {
    let at = Vector3::new(w.at[0], w.at[1], w.at[2]);
    // A look made to measure may not be ready, or not be one.
    let (mut look, mut request) = (None, None);
    let asked = choose(
        world::model_validity(m, w.model),
        || m.call(larp_mod_api::natives::IS_MODEL_A_PED, &larp_mod_api::Args::new().u64(w.model)).map(|r| r.bool()),
        || world::load_model(m, w.model),
        crate::pool::ped_snapshot,
        || match w.look {
            None => world::request_ped_with_preset(m, w.model, at, w.heading, w.preset).0,
            Some(key) => match crate::tailor::step(m, w.model, key, at) {
                crate::tailor::Step::Ready(number, name) => {
                    let asked = world::request_ped_made(m, w.model, at, w.heading, name);
                    if asked {
                        request = Some(number);
                    } else {
                        crate::tailor::refused(m, number);
                    }
                    asked
                }
                crate::tailor::Step::Wait => {
                    look = Some(Ask::Loading);
                    false
                }
                crate::tailor::Step::Failed(why) => {
                    look = Some(Ask::Refused(why));
                    false
                }
            },
        },
    );
    match look.unwrap_or(asked) {
        Ask::Asked(before, _) => Ask::Asked(before, request),
        other => other,
    }
}

/// What to do about a person asked for, given the game's answers, each asked
/// only when the one before allows it: a model the game says is not one is
/// refused (`valid`), one still loading is waited for next frame (`load`), and
/// a game that cannot list its people (`snapshot`) or make one (`request`) is
/// refused.
fn choose(
    valid: Option<bool>,
    is_ped: impl FnOnce() -> Option<bool>,
    load: impl FnOnce() -> bool,
    snapshot: impl FnOnce() -> Option<Vec<Guid>>,
    request: impl FnOnce() -> bool,
) -> Ask {
    if valid == Some(false) {
        return Ask::Refused("not a model");
    }
    match is_ped() {
        Some(true) => (),
        Some(false) => return Ask::Refused("not a person's model"),
        None => return Ask::Refused("the model's kind could not be read"),
    }
    if !load() {
        return Ask::Loading;
    }
    let Some(snapshot) = snapshot() else {
        return Ask::Refused("the game's people could not be read");
    };
    let before: HashSet<Guid> = snapshot.into_iter().collect();
    if request() {
        Ask::Asked(before, None)
    } else {
        Ask::Refused("the game would not make one")
    }
}

/// Whether a request the game refused, `since` ago, may be asked again.
fn retry_due(since: Duration) -> bool {
    since > RETRY_AFTER
}

fn state_name(state: &State, words: bool, prompted: bool, prompt_failed: bool) -> &'static str {
    match state {
        State::Here { held: true, .. } if !words || prompted => "ready",
        State::Here { .. } if prompt_failed => "failed",
        State::Failed { .. } => "failed",
        _ => "waiting",
    }
}

/// How a placed person is doing, for its script.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PlacedState {
    /// Not yet, or too far away to be made.
    Waiting,
    Here,
    /// Asked for again in a few seconds, and why if it is the look: the
    /// pieces its model doesn't have.
    Failed(Option<crate::tailor::Failed>),
}

fn placed_state(o: &Organizer) -> PlacedState {
    let look = o.want.look.and_then(crate::tailor::failed);
    match o.state {
        State::Here { .. } => PlacedState::Here,
        _ if look.is_some() => PlacedState::Failed(look),
        State::Failed { .. } => PlacedState::Failed(None),
        _ => PlacedState::Waiting,
    }
}

/// What the search for the ped asked for found.
#[derive(Debug, PartialEq)]
enum Found {
    None,
    One(Guid),
    /// More than one could be it.
    Unsure(usize),
}

/// The ped asked for: new since the request, of the model, at the spot, made
/// by this script and by no other part of sixm (another player's copy, the
/// shared people, a spawned one). Only when exactly one is: a passer-by is
/// never this script's, and two that could be are both left alone. One made to
/// measure, by this `request`, is also known by the look it was made from.
fn find(m: &Mod, w: &Want, before: &HashSet<Guid>, held: &HashSet<Guid>, request: Option<u64>) -> Found {
    let Some(now) = crate::pool::ped_snapshot() else { return Found::None };
    let candidates: Vec<Guid> = fresh(now, before, held)
        .into_iter()
        .filter(|&g| {
            world::model_of(m, g) == Some(w.model)
                && game::coords(m, g).is_some_and(|c| distance(w.at, c) <= FOUND_WITHIN)
                && m.call(n::DOES_ENTITY_BELONG_TO_THIS_SCRIPT, &Args::new().guid(g).bool(false)).is_some_and(|r| r.bool())
                && !crate::puppets::is_puppet(g)
                && !crate::is_ours(g)
                && request.is_none_or(|r| crate::tailor::made_by(r, g))
        })
        .collect();
    pick(&candidates)
}

/// The people there now that were not there when the request was made and
/// that no set of organizers holds already (this one's or another's).
fn fresh(now: Vec<Guid>, before: &HashSet<Guid>, held: &HashSet<Guid>) -> Vec<Guid> {
    now.into_iter().filter(|g| !before.contains(g) && !held.contains(g)).collect()
}

fn pick(candidates: &[Guid]) -> Found {
    match candidates {
        [] => Found::None,
        [one] => Found::One(*one),
        more => Found::Unsure(more.len()),
    }
}

/// Just found: ours, unhurt, keeping to itself, facing its way.
fn settle(m: &Mod, ped: Guid, heading: f32) {
    world::make_obedient(m, ped);
    let _ = game::set_invincible(m, ped, true);
    let _ = m.call(n::SET_PED_CAN_RAGDOLL, &Args::new().guid(ped).int(0));
    let _ = world::set_heading(m, ped, heading);
}

/// Settled on the ground: held there, so no car or player moves it.
fn hold(m: &Mod, ped: Guid, heading: f32) {
    let _ = world::set_heading(m, ped, heading);
    let _ = m.call(n::FREEZE_ENTITY_POSITION, &Args::new().guid(ped).bool(true));
}

/// In sight, or out of it (and still there).
fn seen(m: &Mod, ped: Guid, on: bool) {
    if world::existence(m, ped) == Some(true) {
        let _ = m.call(n::SET_ENTITY_VISIBLE, &Args::new().guid(ped).bool(on).bool(false));
    }
}

/// While they come down on their feet: over their spot, where whoever took
/// their place, or they themselves shifting their weight, would move them.
fn keep_in_place(m: &Mod, ped: Guid, at: [f32; 3]) {
    if let Some(c) = game::coords(m, ped)
        && ((c.x - at[0]).powi(2) + (c.y - at[1]).powi(2)).sqrt() > OFF_BY
    {
        let _ = world::set_coords_no_offset(m, ped, Vector3::new(at[0], at[1], c.z));
    }
}

/// Someone shown for their face looks straight ahead, not at passers-by.
fn look_ahead(m: &Mod, ped: Guid) {
    let _ = m.call(AMBIENT_LOOKS, &Args::new().guid(ped).bool(false));
    let _ = m.call(n::TASK_CLEAR_LOOK_AT, &Args::new().guid(ped));
}

/// One still in sight until the next has come, on the same spot: nothing runs
/// into them meanwhile. They are sent away after, or let go solid again.
fn step_aside(m: &Mod, o: &Orphan) {
    if let Orphan::Found { ped, waits: Some(_), .. } = o {
        let _ = m.call(n::SET_ENTITY_COLLISION, &Args::new().guid(*ped).bool(false).bool(false));
        let _ = m.call(n::FREEZE_ENTITY_POSITION, &Args::new().guid(*ped).bool(true));
    }
}

/// Freed as the game had them: moving, hurt like anyone, falling.
fn let_go(m: &Mod, ped: Guid) {
    if world::existence(m, ped) != Some(true) {
        return;
    }
    let _ = m.call(n::SET_ENTITY_COLLISION, &Args::new().guid(ped).bool(true).bool(true));
    let _ = m.call(n::FREEZE_ENTITY_POSITION, &Args::new().guid(ped).bool(false));
    let _ = game::set_invincible(m, ped, false);
    let _ = m.call(n::SET_PED_CAN_RAGDOLL, &Args::new().guid(ped).int(1));
}

#[cfg(test)]
impl Organizers {
    /// An organizer standing and held, as if found.
    pub(crate) fn stand(&mut self, want: Want, ped: Guid) {
        let mut o = Organizer::new(want);
        o.state = State::Here { ped, since: Instant::now(), held: true };
        self.list.push(o);
    }

    /// An organizer whose person is being asked of the game.
    pub(crate) fn ask_for_test(&mut self, want: Want) {
        let mut o = Organizer::new(want);
        o.state = State::Asked { before: HashSet::new(), since: Instant::now(), request: None };
        self.list.push(o);
    }
}

#[cfg(test)]
impl Placed {
    pub(crate) fn stand(&mut self, owner: &str, want: Want, ped: Guid) {
        self.by_owner.entry(owner.to_owned()).or_default().stand(want, ped);
    }

    /// Until when each of `owner`'s people no longer asked for waits for others.
    pub(crate) fn waiting_until(&self, owner: &str) -> Vec<Instant> {
        let until = |o: &Orphan| if let Orphan::Found { waits: Some(w), .. } = o { Some(w.until) } else { None };
        self.by_owner.get(owner).map_or(Vec::new(), |s| s.orphans.iter().filter_map(until).collect())
    }

    /// How many of `owner`'s people stand, and how many are on their way to
    /// being removed.
    pub(crate) fn counts(&self, owner: &str) -> (usize, usize) {
        self.by_owner.get(owner).map_or((0, 0), |s| (s.held().len(), s.orphans.len()))
    }

    /// What `owner`'s set was last told the other sets hold (none when it
    /// has no set).
    pub(crate) fn told_of(&self, owner: &str) -> Option<(HashSet<Guid>, bool)> {
        self.by_owner.get(owner).map(|s| (s.others.held.clone(), s.others.asking))
    }

    /// Whether `owner` has a set of its own.
    pub(crate) fn has_set(&self, owner: &str) -> bool {
        self.by_owner.contains_key(owner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facing_another_way_is_the_same_person() {
        let mut a = Organizer::new(spot(0.0));
        a.state = State::Here { ped: Guid { low: 1, high: 1 }, since: Instant::now(), held: true };
        let turned = Want { heading: 90.0, ..spot(0.0) };
        assert!(same_people(&[spot(0.0)], &[turned]) && !same_people(&[spot(0.0)], &[spot(1.0)]));
        let (list, gone, _) = arrange(vec![a], &[turned]);
        assert!(gone.is_empty() && list[0].turn && list[0].want == turned);
        assert!(matches!(list[0].state, State::Here { .. }));
    }

    #[test]
    fn only_people_here_and_asked_to_be_dressed_are_dressed() {
        let look = crate::outfit::Look::asked(vec![0x1a], vec![]).unwrap();
        let (a, b, c) = (Guid { low: 1, high: 1 }, Guid { low: 2, high: 2 }, Guid { low: 3, high: 3 });
        let dressed = |x| Want { dressed: true, model: 7, ..spot(x) };
        let want = [dressed(0.0), spot(1.0), dressed(2.0), dressed(3.0)];
        let clothes = [Some(look.clone()), None, Some(look.clone()), Some(look.clone())];
        // The second has no clothes, the third isn't here yet.
        let got = to_dress(&[Some(a), Some(b), None, Some(c)], &want, &clothes);
        assert_eq!(got.iter().map(|(i, ped, model, _)| (*i, *ped, *model)).collect::<Vec<_>>(), vec![(0, a, 7), (3, c, 7)]);
        // Clothes for a person not asked to be dressed are never put on it.
        assert!(to_dress(&[Some(b)], &[spot(1.0)], &[Some(look)]).is_empty());
    }

    #[test]
    fn a_person_with_items_is_asked_to_be_dressed() {
        let w = lua_list("return {{x=1, y=2, z=3, model='0c5b4035', items={'0000001a'}}, {x=4, y=5, z=6, model='0c5b4035'}}").unwrap();
        assert!(w[0].dressed && !w[1].dressed);
    }

    #[test]
    fn the_look_of_each_placed_person_is_read_until_it_can_be_and_then_kept() {
        let ped = |low| Guid { low, high: 1 };
        let mut placed = Placed::default();
        placed.stand("shop", spot(1.0), ped(1));
        placed.stand("shop", spot(2.0), ped(2));
        placed.by_owner.get_mut("shop").unwrap().list.push(Organizer::new(spot(3.0)));
        // The first has a look, the second none yet, the third isn't here.
        let reads = std::cell::Cell::new(0);
        let read = |g: Guid| {
            reads.set(reads.get() + 1);
            (g == ped(1)).then_some(Some(0xc3cf_4581))
        };
        assert_eq!(placed.looks(read)["shop"], [Some(0xc3cf_4581), None, None]);
        assert_eq!(reads.get(), 2);
        // Kept once read; the one not read yet is asked again, and now has one.
        let later = |g: Guid| (g == ped(2)).then_some(Some(7));
        assert_eq!(placed.looks(later)["shop"], [Some(0xc3cf_4581), Some(7), None]);
        // A person gone takes its look with it.
        placed.by_owner.get_mut("shop").unwrap().list.remove(0);
        assert_eq!(placed.looks(|_| None)["shop"], [Some(7), None]);
        assert!(!placed.looks.contains_key(&ped(1)));
    }

    fn spot(x: f32) -> Want {
        Want { at: [x, 0.0, 0.0], heading: 0.0, model: DEFAULT_MODEL, preset: None, dressed: false, look: None }
    }

    fn lua_list(code: &str) -> mlua::Result<Vec<Want>> {
        let lua = mlua::Lua::new();
        let list: Table = lua.load(code).eval().unwrap();
        parse_placed(&list)
    }

    #[test]
    fn a_placed_person_needs_a_model_and_a_list_has_at_most_sixteen() {
        let w = lua_list("return {{x=1, y=2, z=3, heading=-90, model='0c5b4035'}}").unwrap();
        assert_eq!(w, [Want { at: [1.0, 2.0, 3.0], heading: 270.0, model: 0x0c5b_4035, preset: None, dressed: false, look: None }]);
        assert!(lua_list("return {{x=1, y=2, z=3}}").is_err(), "no model is refused, not made a visitor");
        assert!(lua_list("return {{x=1, y=2, z=3, model='zz'}}").is_err());
        assert!(lua_list("return {{x=1, y=2, z=3, model=5}}").is_err());
        assert!(lua_list("return {{x=1, y=2, z=0/0, model='1'}}").is_err());
        assert!(lua_list("return {{x=1, y=2, model='1'}}").is_err());
        let many = |n: usize| format!("local t = {{}} for i = 1, {n} do t[i] = {{x=i, y=0, z=0, model='1'}} end return t");
        assert_eq!(lua_list(&many(PER_RESOURCE)).unwrap().len(), PER_RESOURCE);
        // A list too long is refused whole, not cut to what fits.
        assert!(lua_list(&many(PER_RESOURCE + 1)).is_err());
        assert!(lua_list("return {}").unwrap().is_empty());
    }

    #[test]
    fn a_placed_person_keeps_the_look_it_is_given() {
        let w = lua_list("return {{x=1, y=2, z=3, model='0c5b4035', preset='C3CF4581'}}").unwrap();
        assert_eq!(w[0].preset, Some(0xc3cf_4581));
        // A different look is a different list: the person is made again.
        let other = lua_list("return {{x=1, y=2, z=3, model='0c5b4035', preset='00000001'}}").unwrap();
        assert_ne!(w, other);
        assert!(lua_list("return {{x=1, y=2, z=3, model='1', preset='c3cf458'}}").is_err(), "7 digits");
        assert!(lua_list("return {{x=1, y=2, z=3, model='1', preset='c3cf45811'}}").is_err(), "9 digits");
        assert!(lua_list("return {{x=1, y=2, z=3, model='1', preset='zzzzzzzz'}}").is_err());
        assert!(lua_list("return {{x=1, y=2, z=3, model='1', preset=5}}").is_err());
    }

    #[test]
    fn the_races_list_keeps_its_default_model_and_its_room() {
        let lua = mlua::Lua::new();
        let list: Table = lua.load("return {{x=1, y=0, z=0}, {x=2, y=0, z=0}, {x=3, y=0, z=0}}").eval().unwrap();
        let w = parse(&list, 2).unwrap();
        assert_eq!(w.iter().map(|w| w.at[0]).collect::<Vec<_>>(), [1.0, 2.0]);
        assert!(w.iter().all(|w| w.model == DEFAULT_MODEL));
        assert_eq!(parse(&list, MOST).unwrap().len(), 3);
    }

    #[test]
    fn the_games_sixty_four_are_shared_by_the_race_and_every_resource() {
        assert!(fits(0, 0, 16));
        assert!(fits(40, 8, 16));
        assert!(!fits(40, 9, 16));
        assert!(!fits(0, MOST, 1));
        assert!(fits(MOST, 0, 0), "asking for none always fits");
    }

    #[test]
    fn a_resource_may_change_its_people_once_a_second() {
        let t = Instant::now();
        assert!(may_change(None, t), "the first change");
        assert!(!may_change(Some(t), t));
        assert!(!may_change(Some(t), t + CHANGE_EVERY - Duration::from_millis(1)));
        assert!(may_change(Some(t), t + CHANGE_EVERY));
        // A clock that reads earlier than the change is not a way round it.
        assert!(!may_change(Some(t + CHANGE_EVERY), t));
    }

    #[test]
    fn two_resources_at_one_spot_never_take_each_others_people() {
        let (a, b) = (Guid { low: 1, high: 0 }, Guid { low: 2, high: 0 });
        let mut placed = Placed::default();
        placed.stand("shop", spot(0.0), a);
        placed.stand("guard", spot(0.0), b);
        // Each set is told of the other's person, and of the race's.
        let mut race = Organizers::default();
        let c = Guid { low: 3, high: 0 };
        race.stand(spot(0.0), c);
        let for_shop = placed.others_of(Some("shop"));
        assert_eq!(for_shop.held, HashSet::from([b]));
        assert_eq!(placed.others().held, HashSet::from([a, b]));
        let mut shop = Organizers::default();
        shop.stand(spot(0.0), a);
        shop.see(Others { held: HashSet::from([b, c]), asking: false });
        assert_eq!(shop.held_with_others(), HashSet::from([a, b, c]));
        // Two people made at the one spot: only a new one that nobody holds
        // can be this set's.
        let (new, before) = (Guid { low: 9, high: 0 }, HashSet::new());
        let now = vec![a, b, c, new];
        assert_eq!(fresh(now.clone(), &before, &shop.held_with_others()), [new]);
        // Without the others' people, the other resource's would be taken.
        assert_eq!(fresh(now, &before, &shop.held()), [b, c, new]);
    }

    #[test]
    fn only_one_set_asks_the_game_for_a_person_at_a_time() {
        let mut placed = Placed::default();
        assert!(!placed.others().asking);
        placed.by_owner.entry("shop".into()).or_default().ask_for_test(spot(0.0));
        assert!(placed.others().asking);
        assert!(!placed.others_of(Some("shop")).asking, "a set's own request is its own to follow");
        // The race waiting on its own request holds the placed ones back, and
        // a request left behind by a set that was given up counts too.
        let mut race = Organizers::default();
        race.ask_for_test(spot(1.0));
        assert!(race.asking());
        let mut gone = Organizers::default();
        let since = Instant::now();
        gone.orphans.push(Orphan::Asked { want: spot(2.0), before: HashSet::new(), since, request: None });
        assert!(gone.asking());
        assert!(!Organizers::default().asking());
    }

    #[test]
    fn a_set_with_nobody_left_is_dropped() {
        let mut set = Organizers::default();
        assert!(set.idle());
        set.stand(spot(0.0), Guid { low: 1, high: 0 });
        assert!(!set.idle());
        set.list.clear();
        let ped = Guid { low: 1, high: 0 };
        set.orphans.push(Orphan::Found { ped, found: Instant::now(), touched: true, waits: None, hidden: false });
        assert!(!set.idle(), "a person still to be removed keeps the set");
    }

    #[test]
    fn a_person_in_sight_stays_only_while_the_new_ones_come_and_not_for_long() {
        let now = Instant::now();
        let changed = Waits::from(now - Duration::from_secs(2));
        assert!(stays(Some(changed), true, now), "the new one isn't in sight yet");
        assert!(!stays(Some(changed), false, now), "the new one is in sight: it goes at once");
        assert!(!stays(Some(Waits::from(now - NEXT_FOR)), true, now), "not for longer than NEXT_FOR");
        assert!(!stays(None, true, now), "never in sight, or nothing came instead: it goes");
    }

    #[test]
    fn a_person_in_sight_waits_again_for_others_but_not_for_ever() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut waits = Waits::from(start);
        // Others asked for every 5 s, and none of them ever comes.
        for s in [5, 10, 15, 20, 25] {
            waits = waits.renewed(at(s));
            assert!(stays(Some(waits), true, at(s + 4)));
        }
        assert!(!stays(Some(waits), true, start + NEXT_AT_MOST));
        assert!(!stays(Some(waits.renewed(at(60))), true, at(60)), "its time is over for good");
    }

    #[test]
    fn nobody_else_is_asked_for_once_a_helper_is_on_its_way() {
        let after = |answer: Ask, helper| {
            let mut asking = false;
            answer.holding(&mut asking, || helper);
            asking
        };
        assert!(after(Ask::Loading, true), "the next in the list would be asked for beside the helper");
        assert!(!after(Ask::Loading, false), "a model on its way holds nobody back");
        assert!(!after(Ask::Refused(""), false));
        assert!(after(Ask::Asked(HashSet::new(), None), false));
    }

    #[test]
    fn only_a_person_in_sight_waits_for_the_one_taking_its_place() {
        let ped = Guid { low: 1, high: 2 };
        let here = || {
            let mut o = Organizer::new(spot(0.0));
            o.state = State::Here { ped, since: Instant::now(), held: true };
            o
        };
        let waits = |o: Option<Orphan>| matches!(o, Some(Orphan::Found { waits: Some(_), .. }));
        assert!(waits(leave(spot(0.0), here().state).map(Orphan::waiting)));
        assert!(!waits(leave(spot(0.0), here().state)), "out of sight: nothing to wait for");
        let asked = leave(spot(0.0), State::Asked { before: HashSet::new(), since: Instant::now(), request: None }).map(Orphan::waiting);
        assert!(matches!(asked, Some(Orphan::Asked { .. })), "one still on its way is never waited for");
    }

    #[test]
    fn a_set_is_coming_until_each_person_asked_for_is_in_sight() {
        let ped = Guid { low: 1, high: 0 };
        let mut set = Organizers::default();
        assert!(!set.coming(), "nobody asked for: nothing comes");
        set.ask_for_test(spot(0.0));
        assert!(set.coming());
        let mut set = Organizers::default();
        set.stand(spot(0.0), ped);
        assert!(!set.coming());
        set.veiled.insert(ped);
        assert!(set.coming(), "here but still being dressed");
        assert!(set.veiled(ped));
    }

    #[test]
    fn a_person_another_part_of_sixm_has_is_let_go_and_never_deleted() {
        let settled = SETTLE + Duration::from_millis(1);
        assert_eq!(verdict(true, Duration::ZERO), Verdict::LetGo);
        assert_eq!(verdict(true, settled), Verdict::LetGo);
        // Just found: a copy may not be registered yet.
        assert_eq!(verdict(false, Duration::from_millis(100)), Verdict::Wait);
        assert_eq!(verdict(false, settled), Verdict::Delete);
    }

    #[test]
    fn an_organizer_given_up_leaves_its_person_to_be_decided() {
        let ped = Guid { low: 1, high: 2 };
        let found = Instant::now();
        assert!(matches!(leave(spot(0.0), State::Here { ped, since: found, held: true }), Some(Orphan::Found { ped: p, found: f, touched: true, waits: None, hidden: false }) if p == ped && f == found));
        assert!(matches!(leave(spot(0.0), State::Asked { before: HashSet::new(), since: found, request: None }), Some(Orphan::Asked { .. })));
        assert!(leave(spot(0.0), State::Away).is_none());
        assert!(leave(spot(0.0), State::Failed { since: found }).is_none());
    }

    #[test]
    fn the_organizers_keep_the_order_asked_for() {
        let mut old = vec![Organizer::new(spot(1.0)), Organizer::new(spot(2.0))];
        old[1].state = State::Failed { since: Instant::now() };
        // A race saved that sorts first: a new one in front.
        let (list, gone, changed) = arrange(old, &[spot(0.0), spot(1.0), spot(2.0)]);
        let at: Vec<f32> = list.iter().map(|o| o.want.at[0]).collect();
        assert_eq!(at, [0.0, 1.0, 2.0]);
        assert!(matches!(list[2].state, State::Failed { .. }), "each keeps its own state");
        assert!(gone.is_empty());
        assert!(changed);
        // One goes: the rest close up; the same list again changes nothing.
        let (list, gone, changed) = arrange(list, &[spot(0.0), spot(2.0)]);
        assert_eq!((list.len(), gone.len(), gone[0].want.at[0], changed), (2, 1, 1.0, true));
        let (_, gone, changed) = arrange(list, &[spot(0.0), spot(2.0)]);
        assert!(gone.is_empty() && !changed);
    }

    #[test]
    fn an_organizer_is_ready_only_standing_with_its_interaction() {
        let ped = Guid { low: 1, high: 2 };
        let now = Instant::now();
        let held = State::Here { ped, since: now, held: true };
        assert_eq!(state_name(&held, true, true, false), "ready");
        assert_eq!(state_name(&held, false, false, false), "ready");
        assert_eq!(state_name(&held, true, false, false), "waiting");
        assert_eq!(state_name(&held, true, false, true), "failed");
        assert_eq!(state_name(&State::Here { ped, since: now, held: false }, false, false, false), "waiting");
        assert_eq!(state_name(&State::Failed { since: now }, false, false, false), "failed");
        assert_eq!(state_name(&State::Away, false, false, false), "waiting");
    }

    #[test]
    fn an_organizer_is_taken_only_when_exactly_one_could_be_it() {
        let a = Guid { low: 1, high: 2 };
        let b = Guid { low: 3, high: 4 };
        assert_eq!(pick(&[]), Found::None);
        assert_eq!(pick(&[a]), Found::One(a));
        assert_eq!(pick(&[a, b]), Found::Unsure(2));
    }

    #[test]
    fn a_model_that_is_not_one_or_a_refused_request_is_not_asked_again_for_a_while() {
        use std::cell::Cell;
        let guid = Guid { low: 1, high: 2 };
        let people = || Some(vec![guid]);
        // Not a model: refused at once, and the game is asked nothing more.
        let calls = Cell::new(0);
        let out = choose(
            Some(false),
            || panic!("a known invalid model is not classified"),
            || {
                calls.set(calls.get() + 1);
                true
            },
            || {
                calls.set(calls.get() + 1);
                people()
            },
            || {
                calls.set(calls.get() + 1);
                true
            },
        );
        assert!(matches!(out, Ask::Refused("not a model")));
        assert_eq!(calls.get(), 0);
        // Still loading: asked again next frame, so not a refusal.
        assert!(matches!(choose(Some(true), || Some(true), || false, people, || true), Ask::Loading));
        assert!(matches!(choose(None, || Some(true), || false, people, || true), Ask::Loading));
        // Model validity cannot substitute for a positive ped classification.
        for (kind, reason) in [(Some(false), "not a person's model"), (None, "the model's kind could not be read")] {
            let out = choose(Some(true), || kind,
                || panic!("refused model cannot load"),
                || panic!("refused model cannot snapshot"),
                || panic!("refused model cannot create"));
            assert!(matches!(out, Ask::Refused(why) if why == reason));
        }
        // A game that cannot list its people, or will not make one: refused.
        assert!(matches!(choose(Some(true), || Some(true), || true, || None, || true), Ask::Refused(_)));
        assert!(matches!(choose(None, || Some(true), || true, people, || false), Ask::Refused("the game would not make one")));
        // Loaded and made: asked, with the people there before.
        let Ask::Asked(before, None) = choose(Some(true), || Some(true), || true, people, || true) else { panic!("not asked") };
        assert_eq!(before, HashSet::from([guid]));
        // A refused request waits out `RETRY_AFTER` and then is asked again.
        assert!(!retry_due(Duration::ZERO));
        assert!(!retry_due(RETRY_AFTER));
        assert!(retry_due(RETRY_AFTER + Duration::from_millis(1)));
    }

    #[test]
    fn organizers_are_read_with_a_default_model_and_heading() {
        let lua = mlua::Lua::new();
        let list: Table = lua
            .load("return {{x=1, y=2, z=3}, {x=4, y=5, z=6, heading=-90, model='0c5b4035'}}")
            .eval()
            .unwrap();
        let w = parse(&list, MOST).unwrap();
        assert_eq!(w[0], Want { at: [1.0, 2.0, 3.0], heading: 0.0, model: DEFAULT_MODEL, preset: None, dressed: false, look: None });
        assert_eq!(w[1], Want { at: [4.0, 5.0, 6.0], heading: 270.0, model: 0x0c5b_4035, preset: None, dressed: false, look: None });
        let bad: Table = lua.load("return {{x=1, y=2}}").eval().unwrap();
        assert!(parse(&bad, MOST).is_err());
        let bad: Table = lua.load("return {{x=1, y=2, z=3, model='zz'}}").eval().unwrap();
        assert!(parse(&bad, MOST).is_err());
    }

    // --- a placed person's clothes: never left bare -------------------------

    struct FakeWardrobe {
        t: Instant,
        fits: Option<Result<(), String>>,
        key: Option<Option<u32>>,
        worn: HashSet<u32>,
        /// Items that never show as on.
        stuck: HashSet<u32>,
        strips: usize,
        said: Vec<String>,
    }

    const OWN: [u32; 3] = [0x11, 0x12, 0x13];
    const SHIRT: u32 = 0x21;
    const HAT: u32 = 0x22;
    const PED: Guid = Guid { low: 5, high: 5 };
    const KEY: u32 = 0xc3cf_4581;

    impl FakeWardrobe {
        fn new() -> FakeWardrobe {
            FakeWardrobe {
                t: Instant::now(),
                fits: Some(Ok(())),
                key: Some(Some(KEY)),
                worn: HashSet::from(OWN),
                stuck: HashSet::new(),
                strips: 0,
                said: Vec::new(),
            }
        }
    }

    impl Wardrobe for FakeWardrobe {
        fn now(&mut self) -> Instant {
            self.t
        }
        fn fits(&mut self, _: Guid, _: u64, _: &crate::outfit::Look) -> Option<Result<(), String>> {
            self.fits.clone()
        }
        fn look_key(&mut self, _: Guid) -> Option<Option<u32>> {
            self.key
        }
        fn strip(&mut self, _: Guid) -> Result<crate::outfit::Stripped, String> {
            self.strips += 1;
            let off = self.worn.len();
            self.worn.clear();
            Ok(crate::outfit::Stripped { off, kept: 0 })
        }
        fn dress(&mut self, _: &mut crate::outfit::Dressed, _: Guid, _: u64, look: &crate::outfit::Look) -> usize {
            self.worn.retain(|i| look.items.contains(i));
            self.worn.extend(look.items.iter().filter(|i| !self.stuck.contains(i)));
            look.items.iter().filter(|i| self.worn.contains(i)).count()
        }
        fn log(&mut self, line: String) {
            self.said.push(line);
        }
    }

    fn clothes(items: &[u32]) -> crate::outfit::Look {
        crate::outfit::Look::asked(items.to_vec(), vec![]).unwrap()
    }

    /// Turns a quarter of a second apart, for `secs` seconds: the first that
    /// asks for the person to be made again, if one does.
    fn turns(d: &mut Dressing, w: &mut FakeWardrobe, look: &crate::outfit::Look, secs: u64) -> Option<Option<u32>> {
        for _ in 0..secs * 4 {
            let turn = d.step(w, PED, 7, look);
            w.t += DRESS_EVERY;
            if let Turn::MakeAgain(key) = turn {
                return Some(key);
            }
        }
        None
    }

    #[test]
    fn a_placed_person_is_done_only_once_every_item_is_on_or_its_look_was_refused() {
        let (mut d, mut w) = (Dressing::default(), FakeWardrobe::new());
        let look = clothes(&[SHIRT, HAT]);
        assert!(!d.done(&look), "nothing asked yet");
        w.stuck.insert(HAT);
        turns(&mut d, &mut w, &look, 2);
        assert!(!d.done(&look), "one of two on: still out of sight");
        w.stuck.clear();
        turns(&mut d, &mut w, &look, 1);
        assert!(d.done(&look));
        assert!(!d.done(&clothes(&[SHIRT])), "done with another look, not this one");
        let (mut d, mut w) = (Dressing::default(), FakeWardrobe::new());
        w.fits = Some(Err("not clothing for this model".into()));
        turns(&mut d, &mut w, &look, 1);
        assert!(d.done(&look), "refused: it keeps its own clothes and is seen in them");
    }

    #[test]
    fn a_placed_person_is_dressed_once_its_look_key_is_read_and_its_clothes_are_off() {
        let (mut d, mut w) = (Dressing::default(), FakeWardrobe::new());
        assert_eq!(turns(&mut d, &mut w, &clothes(&[SHIRT, HAT]), 3), None);
        assert_eq!(w.strips, 1, "its own came off once");
        assert_eq!(w.worn, HashSet::from([SHIRT, HAT]));
        assert_eq!(d.key, Some(Some(KEY)));
    }

    #[test]
    fn clothes_that_dont_fit_its_model_take_nothing_off_and_stay_refused() {
        let (mut d, mut w) = (Dressing::default(), FakeWardrobe::new());
        w.fits = Some(Err("00000021 is not clothing for this model".into()));
        let look = clothes(&[SHIRT]);
        assert_eq!(turns(&mut d, &mut w, &look, 3), None, "nothing came off: nothing to make again");
        // The same clothes every turn for a minute, even once they'd fit: refused.
        w.fits = Some(Ok(()));
        assert_eq!(turns(&mut d, &mut w, &look, 60), None);
        assert_eq!(w.strips, 0);
        assert_eq!(w.worn, HashSet::from(OWN));
        assert_eq!(w.said.iter().filter(|l| l.contains("not taken")).count(), 1, "{:?}", w.said);
        // Other clothes are a new ask.
        turns(&mut d, &mut w, &clothes(&[HAT]), 2);
        assert_eq!(w.worn, HashSet::from([HAT]));
    }

    #[test]
    fn nothing_comes_off_while_the_fit_or_its_look_key_cant_be_read() {
        let (mut d, mut w) = (Dressing::default(), FakeWardrobe::new());
        let look = clothes(&[SHIRT]);
        w.fits = None;
        turns(&mut d, &mut w, &look, 2);
        w.fits = Some(Ok(()));
        w.key = None;
        turns(&mut d, &mut w, &look, 2);
        assert_eq!(w.strips, 0);
        assert_eq!(w.worn, HashSet::from(OWN));
        // Once the key is read, it goes ahead.
        w.key = Some(Some(KEY));
        turns(&mut d, &mut w, &look, 2);
        assert_eq!(w.worn, HashSet::from([SHIRT]));
    }

    #[test]
    fn a_look_key_that_never_comes_is_waited_for_a_while_only() {
        let (mut d, mut w) = (Dressing::default(), FakeWardrobe::new());
        w.key = None;
        let look = clothes(&[SHIRT]);
        turns(&mut d, &mut w, &look, KEY_FOR.as_secs() - 1);
        assert_eq!(w.strips, 0);
        turns(&mut d, &mut w, &look, 2);
        assert_eq!(w.worn, HashSet::from([SHIRT]));
        assert_eq!(d.key, Some(None));
        assert!(w.said.iter().any(|l| l.contains("can't be read")), "{:?}", w.said);
    }

    #[test]
    fn clothes_that_dont_go_on_in_time_make_it_again_in_its_own_look() {
        let (mut d, mut w) = (Dressing::default(), FakeWardrobe::new());
        w.stuck.insert(HAT);
        let look = clothes(&[SHIRT, HAT]);
        assert_eq!(turns(&mut d, &mut w, &look, DRESS_FOR.as_secs() - 1), None, "still trying");
        assert_eq!(turns(&mut d, &mut w, &look, 3), Some(Some(KEY)));
        assert!(w.said.iter().any(|l| l.contains("made again")), "{:?}", w.said);
    }

    #[test]
    fn a_new_look_on_a_dressed_person_takes_nothing_more_off() {
        let (mut d, mut w) = (Dressing::default(), FakeWardrobe::new());
        turns(&mut d, &mut w, &clothes(&[SHIRT]), 2);
        assert_eq!(turns(&mut d, &mut w, &clothes(&[HAT]), 2), None);
        assert_eq!(w.strips, 1);
        assert_eq!(w.worn, HashSet::from([HAT]));
    }

    #[test]
    fn a_new_look_that_doesnt_fit_a_dressed_person_makes_it_again() {
        let (mut d, mut w) = (Dressing::default(), FakeWardrobe::new());
        turns(&mut d, &mut w, &clothes(&[SHIRT]), 2);
        w.fits = Some(Err("00000022 has no colour 00000009 on this model".into()));
        assert_eq!(turns(&mut d, &mut w, &clothes(&[HAT]), 2), Some(Some(KEY)));
        assert_eq!(w.strips, 1);
    }

    #[test]
    fn a_person_whose_clothes_failed_is_made_undressed_until_they_change() {
        let dressed = |x| Want { dressed: true, model: 7, ..spot(x) };
        let want = [dressed(0.0), dressed(1.0)];
        let (shirt, hat) = (clothes(&[SHIRT]), clothes(&[HAT]));
        let fell = |asked: Want, look: &crate::outfit::Look| Fallen { asked, look: look.clone(), key: Some(KEY) };
        let mut fallen = HashMap::from([(1, fell(want[1], &shirt))]);
        // The second's shirt failed: made undressed, in its own look.
        let made = as_made(&want, &[Some(hat.clone()), Some(shirt.clone())], &mut fallen);
        assert_eq!(made[0], want[0]);
        assert_eq!(made[1], Want { dressed: false, preset: Some(KEY), ..want[1] });
        // The same again: the same person, not made again.
        assert_eq!(as_made(&want, &[Some(hat.clone()), Some(shirt.clone())], &mut fallen), made);
        // A look of the script's own wins over the read key.
        let keyed = [dressed(0.0), Want { preset: Some(7), ..dressed(1.0) }];
        let mut once = HashMap::from([(1, fell(keyed[1], &shirt))]);
        assert_eq!(as_made(&keyed, &[None, Some(shirt.clone())], &mut once)[1].preset, Some(7));
        // Other clothes: dressed again, and forgotten.
        let made = as_made(&want, &[Some(hat.clone()), Some(hat)], &mut fallen);
        assert_eq!(made[1], want[1]);
        assert!(fallen.is_empty());
    }

    #[test]
    fn a_failure_stays_with_the_person_it_was_for() {
        let dressed = |x| Want { dressed: true, model: 7, ..spot(x) };
        let shirt = clothes(&[SHIRT]);
        let looks = [Some(shirt.clone())];
        let fell = Fallen { asked: dressed(0.0), look: shirt.clone(), key: Some(KEY) };
        // Another model in that place, in the same clothes: dressed, not undressed.
        let mut fallen = HashMap::from([(0, fell.clone())]);
        let other = [Want { model: 8, ..dressed(0.0) }];
        assert_eq!(as_made(&other, &looks, &mut fallen), other);
        assert!(fallen.is_empty());
        // Somewhere else, or with another look of its own: the same.
        for moved in [dressed(5.0), Want { preset: Some(9), ..dressed(0.0) }] {
            let mut fallen = HashMap::from([(0, fell.clone())]);
            assert_eq!(as_made(&[moved], &looks, &mut fallen), [moved]);
            assert!(fallen.is_empty());
        }
        // The same person as before: still made undressed.
        let mut fallen = HashMap::from([(0, fell)]);
        assert!(!as_made(&[dressed(0.0)], &looks, &mut fallen)[0].dressed);
    }

    #[test]
    fn a_resource_that_stops_takes_its_failures_with_it() {
        let dressed = Want { dressed: true, model: 7, ..spot(0.0) };
        let shirt = clothes(&[SHIRT]);
        let fell = Fallen { asked: dressed, look: shirt.clone(), key: Some(KEY) };
        let mut placed = Placed::default();
        let a = Guid { low: 1, high: 0 };
        placed.stand("shop", dressed, a);
        placed.stand("guard", dressed, Guid { low: 2, high: 0 });
        for owner in ["shop", "guard"] {
            placed.fallen.entry(owner.to_owned()).or_default().insert(0, fell.clone());
        }
        // The shop stops while its person is still here: its failure goes,
        // the guard's stays.
        placed.forget_failures("shop");
        assert!(placed.has_set("shop"), "its people go on later turns");
        assert!(!placed.fallen.contains_key("shop"));
        assert!(placed.fallen.contains_key("guard"));
        // Started again with the same person in the same clothes: dressed.
        let mut none = placed.fallen.remove("shop").unwrap_or_default();
        assert_eq!(as_made(&[dressed], &[Some(shirt)], &mut none), [dressed]);
    }
}
