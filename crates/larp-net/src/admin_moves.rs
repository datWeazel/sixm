//! VM-owned invitations, and admins moving players (`tp`, at once: the
//! server's owner can turn that off). Always take roles before the admission
//! lock.
use super::{BTreeMap, Duration, Handle, Hub, Instant, Peer, ServerMsg, hub};
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
pub(super) struct Status { pub free: bool, since: Option<Instant>, time: u32, far: [Option<(u32,u32)>;2] }
impl Status {
    pub fn reset(&mut self) { self.since = None; self.far = [None;2]; }
    // Keep the previous broadcast too: the latest can still be in flight.
    pub fn broadcast(&mut self, seq: u32) {
        if self.since.is_some() { self.far = [Some((self.time,seq)),self.far[0]]; }
    }
    pub fn sample(&mut self, time: u32, flags: u16) {
        self.time = time;
        if flags & crate::proto::flags::DEAD != 0 { self.reset(); }
        else { self.since.get_or_insert_with(Instant::now); }
    }
}

impl Handle {
    pub fn role_changed(&self, key: &str) {
        for p in hub(&self.hub).peers.values_mut().filter(|p| p.info.key == key) { p.mobility.reset(); }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Pair { admin: u32, sessions: [u64; 2], since: [Instant; 2] }
struct Entry { pair: Pair, code: String, at: Instant }
impl Entry {
    fn matches(&self, pair: Pair, ttl: u64) -> bool { self.pair == pair && self.at.elapsed() < Duration::from_secs(ttl) }
}
#[derive(Default)]
pub struct Moves {
    invites: BTreeMap<u32, Entry>,
    group: Option<Group>,
    /// Moves asked for and not yet settled, one per player (plus a group's).
    moved: Vec<Pending>,
    /// What a group tells its admin once every member has settled.
    report: Option<Report>,
}

/// How near (m) the player must get to count as arrived: their game lands
/// them up to 14 m from the destination (an aircraft's clearance).
const ARRIVE_WITHIN: f32 = 40.0;
/// A group lands around its centre, up to 70 m out.
const GROUP_ARRIVE_WITHIN: f32 = 80.0;
/// Long enough for the sky-camera trip and the ground to load.
const ARRIVE_BY: Duration = Duration::from_secs(20);

/// A move asked of a player's game, until we see them there, hear their game
/// refuse it, or give up. Only the server's own view counts as arrival.
struct Pending {
    admin: u32,
    admin_session: u64,
    target: u32,
    target_session: u64,
    /// The destination player, for the admin's message.
    to: u32,
    spot: [f32; 3],
    within: f32,
    sent: Instant,
    /// Counted in the group's summary, not told on its own.
    group: bool,
    /// Already within reach when asked: being seen there later says nothing
    /// about their game having moved them, so the admin is told that instead.
    already: bool,
}

/// Whether `at` is within `within` m of `spot`.
fn near(at: [f32; 3], spot: [f32; 3], within: f32) -> bool {
    at.iter()
        .zip(spot)
        .map(|(a, b)| (a - b) * (a - b))
        .sum::<f32>()
        <= within * within
}

enum Outcome {
    Arrived,
    Refused(String),
    Left,
    Late,
}

/// What `p` has come to, given what is seen of the target now: `None` when
/// they are gone or came back as another connection, else their last place
/// and when it was sent. `None` back means keep waiting.
fn judge(p: &Pending, now: Instant, seen: Option<Option<([f32; 3], Instant)>>) -> Option<Outcome> {
    let Some(pose) = seen else {
        return Some(Outcome::Left);
    };
    if let Some((at, when)) = pose
        && when > p.sent
        && near(at, p.spot, p.within)
    {
        return Some(Outcome::Arrived);
    }
    (now.saturating_duration_since(p.sent) >= ARRIVE_BY).then_some(Outcome::Late)
}

/// Which of `src`'s waiting moves their game's refusal answers. A player can
/// wait on two at once, a group's and a single one, and the refusal doesn't
/// say which. The newest: a game refuses as soon as it is asked, so a refusal
/// while the older move goes ahead ("still teleporting") is for the newer one.
/// If it was for the older, the newer one still settles by itself, within 20 s.
fn answered(moved: &[Pending], src: u32, session: u64) -> Option<usize> {
    moved
        .iter()
        .enumerate()
        .filter(|(_, p)| p.target == src && p.target_session == session)
        .max_by_key(|(_, p)| p.sent)
        .map(|(i, _)| i)
}

/// A game's own reason for refusing, safe to show an admin: one line, no
/// control or direction characters, short.
fn clean(reason: &str) -> String {
    let text: String = reason
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(*c, '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        })
        .take(80)
        .collect();
    let text = text.trim().trim_end_matches('.').trim_end();
    if text.is_empty() {
        "no reason given".into()
    } else {
        text.into()
    }
}

fn outcome_text(p: &Pending, o: &Outcome) -> String {
    match o {
        Outcome::Arrived if p.already => format!("#{} is already at #{}.", p.target, p.to),
        Outcome::Arrived => format!("Moved #{} to #{}.", p.target, p.to),
        Outcome::Refused(why) => format!("#{} couldn't move: {why}.", p.target),
        Outcome::Left => format!("#{} left before arriving.", p.target),
        Outcome::Late => format!("#{} didn't arrive.", p.target),
    }
}

/// A group's answer, started with it and told once all have settled.
struct Report {
    admin: u32,
    admin_session: u64,
    /// False until the last batch is out: then `requested` and `skipped` count.
    sent_all: bool,
    stopped: bool,
    requested: usize,
    skipped: usize,
    arrived: usize,
    failed: usize,
}
impl Report {
    fn done(&self) -> bool {
        self.sent_all && self.arrived + self.failed >= self.requested
    }
}

// VM-owned: stopping/reloading moderation drops the queue and its timer.
/// The most slots a game lays out (`GROUP_SLOTS` in sixm's `tp_target`).
const GROUP_LIMIT: usize = 250;
/// The slots builds up to 191 know: they lay out 0 to 63 and refuse the rest.
/// Newer games put those 64 in the very same spots, so a group of old and new
/// games lands apart as long as the old ones only get these.
const OLD_GROUP_SLOTS: usize = 64;
/// The first build that knows all of [`GROUP_LIMIT`].
const ALL_SLOTS_FROM: u32 = 192;

/// Landing slots for a group, in id order: older games first (the low slots
/// are the only ones they know), then the newer ones after them. Older games
/// past the 64 they know are left out; the second number says how many.
fn assign_slots(mut players: Vec<(u32, bool)>) -> (Vec<(u32, usize)>, usize) {
    players.sort_unstable_by_key(|&(id, old)| (!old, id));
    let (mut out, mut left_out, mut next) = (Vec::new(), 0, 0);
    for (id, old) in players {
        if (old && next >= OLD_GROUP_SLOTS) || next >= GROUP_LIMIT {
            left_out += 1;
            continue;
        }
        out.push((id, next));
        next += 1;
    }
    (out, left_out)
}
/// 32 a second: a full server is sent in a few seconds.
const GROUP_BATCH: usize = 16;
const GROUP_INTERVAL: Duration = Duration::from_millis(500);
/// Before the first batch: long enough that everyone in the zone was sent the
/// target's place since the group began (once in `FAR_EVERY`, 1 s), so each
/// game can check the centre it is given against where it sees the target.
const GROUP_SETTLE: Duration = Duration::from_secs(1);
#[derive(Clone, PartialEq, Eq)]
struct Life { session: u64, since: Instant }
fn life(p: &Peer) -> Option<Life> {
    ready(p).then_some(Life { session: p.session, since: p.mobility.since? })
}
struct Group {
    admin: u32,
    admin_session: u64,
    target: u32,
    target_session: u64,
    /// Where the target was when the group began: the one centre everybody's
    /// slot is laid out around.
    origin: [f32;3],
    /// Other admins are moved too (`--force`).
    force: bool,
    pending: std::collections::VecDeque<(u32, Life, usize)>,
    next: Instant,
    requested: usize,
    skipped: usize,
}
impl Group {
    // False means discard this queue, including on cancellation between batches.
    // An admin's move goes on while the admin and the target are here: moving,
    // dying or a late update of theirs doesn't stop it, everyone still goes to
    // `origin`.
    fn advance(&mut self, now: Instant, enabled: bool, admin: bool, target: bool,
               mut send: impl FnMut(u32, Life, usize) -> bool) -> bool {
        if !enabled || !admin || !target {
            return false;
        }
        if now >= self.next {
            for _ in 0..GROUP_BATCH {
                let Some((id, expected, slot)) = self.pending.pop_front() else { break; };
                if send(id, expected, slot) { self.requested += 1; } else { self.skipped += 1; }
            }
            self.next = now + GROUP_INTERVAL;
        }
        !self.pending.is_empty()
    }
}

fn group_text(arrived: usize, requested: usize, skipped: usize, stopped: bool) -> String {
    let mut text = format!(
        "{}Moved {arrived} of {requested}",
        if stopped { "Group stopped. " } else { "" }
    );
    if requested > arrived {
        text += &format!("; {} didn't arrive", requested - arrived);
    }
    if skipped > 0 {
        text += &format!("; {skipped} not sent");
    }
    text.push('.');
    text
}

/// Whether `p` is connected and in main Free Roam.
fn here(p: &Peer) -> bool {
    p.announced && p.conn.close_reason().is_none() && p.zone == 0
}

/// Whether a group goes on for its admin or its destination, as now seen
/// (`session`, [`here`]): the same connection as when it began, still in main
/// free roam. Neither needs to be alive or to have sent their place lately.
fn stays(seen: Option<(u64, bool)>, session: u64) -> bool {
    seen.is_some_and(|(now, here)| now == session && here)
}

/// Whether `p` is in, alive in main Free Roam and sending where they are.
fn ready(p: &Peer) -> bool {
    here(p)
        && p.mobility.free
        && p.mobility.since.is_some()
        && p.raw_pose
            .is_some_and(|(_, at)| at.elapsed() < Duration::from_secs(2))
}

/// `force` lets `id` be an admin too.
fn pair(h: &Hub, roles: &HashSet<String>, admin: u32, id: u32, force: bool) -> Option<Pair> {
    let (a,b) = (h.peers.get(&admin)?, h.peers.get(&id)?);
    if admin == id || !crate::server::is_admin(roles, &a.info.key, a.fluxer.as_ref())
        || (!force && crate::server::is_admin(roles, &b.info.key, b.fluxer.as_ref())) { return None }
    for p in [a,b] {
        if !ready(p) { return None }
    }
    Some(Pair { admin, sessions: [a.session,b.session], since: [a.mobility.since?,b.mobility.since?] })
}

/// The states of `p` to name: the latest, and the last two everyone was sent.
fn anchors(p: &Peer) -> [Option<(u32,u32)>;3] {
    [p.last_state_seq.map(|n| (p.mobility.time,n)),p.mobility.far[0],p.mobility.far[1]]
}

/// What a group's request names: the slot and the centre, as `5 1.5 -20 3`.
fn group_code(slot: usize, [x, y, z]: [f32;3]) -> String { format!("{slot} {x} {y} {z}") }

fn dispatch(p: &Peer, other: &Peer, op: &str, code: &str, anchors: [Option<(u32,u32)>;3]) -> bool {
    p.tx.send(ServerMsg::Event { name: "moderation:move".into(), args: vec![
        op.into(), code.into(), p.mobility.time.into(), other.info.id.into(), serde_json::json!(anchors),
    ] }).is_ok()
}

impl Moves {
    pub fn start_group(
        &mut self,
        server: &Handle,
        roles: &HashSet<String>,
        (session, queued): (Option<u64>, Instant),
        src: u32,
        target: u32,
        force: bool,
    ) -> String {
        if self.group.is_some() || self.report.is_some() {
            return "A group move is already running.".into();
        }
        let h = hub(&server.hub);
        let Some(a) = h.peers.get(&src).filter(|a|
            session == Some(a.session) && crate::server::is_admin(roles, &a.info.key, a.fluxer.as_ref()))
        else { return "Admin access required.".into(); };
        let Some(admin_life) = life(a).filter(|a| a.since <= queued && queued.elapsed() < Duration::from_secs(2))
        else { return "Enter main Free Roam and try again.".into(); };
        let Some((target_life, origin)) = h.peers.get(&target)
            .and_then(|p| Some((life(p)?, p.raw_pose?.0)))
        else { return "The destination must be alive in main Free Roam.".into(); };
        let ready: Vec<(u32, Life, bool)> = h.peers.iter().filter_map(|(&id, p)| {
            if id == src || id == target || (!force && crate::server::is_admin(roles, &p.info.key, p.fluxer.as_ref())) {
                return None;
            }
            Some((id, life(p)?, p.build.is_none_or(|b| b < ALL_SLOTS_FROM)))
        }).collect();
        if ready.is_empty() { return "Nobody else is ready in main Free Roam.".into(); }
        if ready.len() > GROUP_LIMIT { return "Group is too large; use individual moves.".into(); }
        let (slots, left_out) = assign_slots(ready.iter().map(|&(id, _, old)| (id, old)).collect());
        let pending: std::collections::VecDeque<_> = slots.into_iter()
            .filter_map(|(id, slot)| ready.iter().find(|r| r.0 == id).map(|r| (id, r.1.clone(), slot)))
            .collect();
        self.group = Some(Group {
            admin: src,
            admin_session: admin_life.session,
            target,
            target_session: target_life.session,
            origin,
            force,
            pending,
            next: Instant::now() + GROUP_SETTLE,
            requested: 0,
            skipped: left_out,
        });
        self.report = Some(Report {
            admin: src,
            admin_session: admin_life.session,
            sent_all: false,
            stopped: false,
            requested: 0,
            skipped: 0,
            arrived: 0,
            failed: 0,
        });
        "Group move queued.".into()
    }

    /// Called about twice a second while this says there is more: sends the
    /// group's next batch, then settles every move asked of a game (arrived,
    /// refused, gone or late) and tells the admin. True while any is left.
    pub fn step_group(&mut self, server: &Handle, roles: &HashSet<String>, enabled: bool) -> bool {
        self.send_group(server, roles, enabled);
        self.settle(server)
    }

    fn send_group(&mut self, server: &Handle, roles: &HashSet<String>, enabled: bool) {
        let Some(mut g) = self.group.take() else {
            return;
        };
        let h = hub(&server.hub);
        let admin = h
            .peers
            .get(&g.admin)
            .filter(|p| p.session == g.admin_session);
        let destination = h
            .peers
            .get(&g.target)
            .filter(|p| stays(Some((p.session, here(p))), g.target_session));
        let authorised = admin.is_some_and(|a| {
            stays(Some((a.session, here(a))), g.admin_session)
                && crate::server::is_admin(roles, &a.info.key, a.fluxer.as_ref())
        });
        let (centre, force, admin_id, admin_session) =
            (g.origin, g.force, g.admin, g.admin_session);
        let (target, now) = (g.target, Instant::now());
        let mut asked = Vec::new();
        let more = g.advance(
            now,
            enabled,
            authorised,
            destination.is_some(),
            |id, expected, slot| {
                let sent = h.peers.get(&id).is_some_and(|p| {
                    life(p).as_ref() == Some(&expected)
                        && (force
                            || !crate::server::is_admin(roles, &p.info.key, p.fluxer.as_ref()))
                        && destination.is_some_and(|to| {
                            dispatch(
                                p,
                                to,
                                "summon_group",
                                &group_code(slot, centre),
                                anchors(to),
                            )
                        })
                });
                if sent {
                    asked.push(Pending {
                        admin: admin_id,
                        admin_session,
                        target: id,
                        target_session: expected.session,
                        to: target,
                        spot: centre,
                        within: GROUP_ARRIVE_WITHIN,
                        sent: now,
                        group: true,
                        // The summary counts where they ended up.
                        already: false,
                    });
                }
                sent
            },
        );
        self.moved.extend(asked);
        if more {
            self.group = Some(g);
            return;
        }
        if let Some(r) = &mut self.report {
            r.sent_all = true;
            r.stopped = !g.pending.is_empty();
            r.requested = g.requested;
            r.skipped = g.skipped + g.pending.len();
        }
    }

    /// Tells the admin how a move ended, or counts it in its group's summary.
    fn finish(&mut self, h: &Hub, p: &Pending, outcome: &Outcome) {
        if p.group {
            if let Some(r) = &mut self.report {
                if matches!(outcome, Outcome::Arrived) {
                    r.arrived += 1
                } else {
                    r.failed += 1
                }
            }
        } else if let Some(a) = h
            .peers
            .get(&p.admin)
            .filter(|a| a.session == p.admin_session)
        {
            let _ = a.tx.send(ServerMsg::Notice {
                text: outcome_text(p, outcome),
            });
        }
    }

    fn settle(&mut self, server: &Handle) -> bool {
        if self.moved.is_empty() && self.report.is_none() {
            return self.group.is_some();
        }
        let h = hub(&server.hub);
        let now = Instant::now();
        for p in std::mem::take(&mut self.moved) {
            let seen = h
                .peers
                .get(&p.target)
                .filter(|t| t.session == p.target_session)
                .map(|t| t.raw_pose);
            match judge(&p, now, seen) {
                Some(outcome) => self.finish(&h, &p, &outcome),
                None => self.moved.push(p),
            }
        }
        if let Some(r) = &self.report {
            let admin = h
                .peers
                .get(&r.admin)
                .filter(|a| a.session == r.admin_session);
            if admin.is_none() {
                self.report = None; // nobody left to tell
            } else if r.done() {
                let _ = admin.map(|a| {
                    a.tx.send(ServerMsg::Notice {
                        text: group_text(r.arrived, r.requested, r.skipped, r.stopped),
                    })
                });
                self.report = None;
            }
        }
        self.group.is_some() || !self.moved.is_empty() || self.report.is_some()
    }

    /// A game says it won't make the move it was asked for (`reason` is its
    /// own words: not to be trusted, only shown). Only the player asked can
    /// settle it.
    pub fn refused(&mut self, server: &Handle, src: u32, reason: &str) {
        let h = hub(&server.hub);
        let Some(session) = h.peers.get(&src).map(|p| p.session) else {
            return;
        };
        if let Some(i) = answered(&self.moved, src, session) {
            let p = self.moved.remove(i);
            self.finish(&h, &p, &Outcome::Refused(clean(reason)));
        }
    }

    pub fn run(&mut self, server: &Handle, roles: &HashSet<String>, (session,queued): (Option<u64>, Instant),
        src: u32, action: &str, other: u32, code: &str) -> String {
        self.invites.retain(|_,e| e.at.elapsed() < Duration::from_secs(30));
        let (admin,id) = if action == "acceptbring" { (other,src) } else { (src,other) };
        // A forced move (`tp`, code `<to> force`) moves an admin too.
        let (code, force) = match code.strip_suffix(" force") {
            Some(to) if action == "tp" => (to, true),
            _ => (code, false),
        };
        let h = hub(&server.hub);
        let Some(p) = pair(&h, roles, admin, id, force) else {
            let admin_there =
                action == "tp" && admin != id && pair(&h, roles, admin, id, true).is_some();
            return if admin_there {
                "That player is an admin. Add --force to move them.".into()
            } else {
                "Check the player number. Both players must be alive in main Free Roam with one admin.".into()
            };
        };
        if session != Some(h.peers[&src].session) || queued.elapsed() >= Duration::from_secs(2)
            || p.since.iter().any(|t| *t > queued) { return "Please try again.".into() }
        let (a,b) = (&h.peers[&admin], &h.peers[&id]);
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let sent = match action {
            "bring" => {
                let e = Entry { pair: p, code: NEXT.fetch_add(1, Ordering::Relaxed).to_string(), at: Instant::now() };
                let text = format!("An admin invited you over. Type /acceptbring #{admin} {} to go, or ignore to stay.", e.code);
                self.invites.insert(id,e);
                b.tx.send(ServerMsg::Notice { text }).is_ok()
            }
            "acceptbring" => {
                if !self.invites.get(&id).is_some_and(|e| e.matches(p,30) && e.at <= queued && e.code == code) {
                    return "No matching invitation. Ask for a new one.".into()
                }
                self.invites.remove(&id);
                dispatch(b,a,"bring",code,anchors(a))
            }
            "goto" => {
                let _ = b.tx.send(ServerMsg::Notice { text: "An admin requested to visit you.".into() });
                dispatch(a,b,"goto","",anchors(b))
            }
            // Moved at once, to `code`'s player (the admin, or anyone ready).
            "tp" => {
                let Some(to) = code
                    .parse::<u32>()
                    .ok()
                    .filter(|to| *to != id)
                    .and_then(|to| h.peers.get(&to))
                    .filter(|p| ready(p))
                else {
                    return "The player to go to must be alive in main Free Roam.".into();
                };
                let sent = dispatch(b, to, "summon", "", anchors(to));
                if let (true, Some((spot, _))) = (sent, to.raw_pose) {
                    let already = b
                        .raw_pose
                        .is_some_and(|(at, _)| near(at, spot, ARRIVE_WITHIN));
                    // A newer move for the same player replaces an older one.
                    self.moved.retain(|p| p.group || p.target != id);
                    self.moved.push(Pending {
                        admin,
                        admin_session: a.session,
                        target: id,
                        target_session: b.session,
                        to: to.info.id,
                        spot,
                        within: ARRIVE_WITHIN,
                        sent: Instant::now(),
                        group: false,
                        already,
                    });
                }
                sent
            }
            _ => false,
        };
        drop(h);
        (server.log)(format!("#{src} {action} #{other}: queued={sent}"));
        match (sent, action) {
            (true, "tp") => "Move request sent.".into(),
            (true, _) => "Request sent.".into(),
            _ => "Request not sent.".into(),
        }
    }
}

#[test]
fn exact_life_and_connection() {
    let now = Instant::now();
    let p = Pair { admin: 1, sessions: [2,3], since: [now;2] };
    let e = Entry { pair:p, code:"4".into(), at:now };
    assert!(e.matches(p,5));
    assert!(!e.matches(Pair { sessions:[2,4], ..p },5));
    assert!(!e.matches(Pair { since:[now + Duration::from_secs(1);2], ..p },5));
    assert!(!e.matches(p,0));
    let mut s = Status::default(); s.sample(0,0);
    s.broadcast(9); s.sample(1000,0); s.broadcast(29); s.sample(1050,0);
    assert_eq!(s.far,[Some((1000,29)),Some((0,9))]);
    s.sample(1,crate::proto::flags::DEAD);
    assert!(s.since.is_none() && s.far == [None;2]);
}

#[test]
fn group_report_distinguishes_dispatch_from_arrival_and_cancellation() {
    assert_eq!(
        group_text(2, 2, 3, true),
        "Group stopped. Moved 2 of 2; 3 not sent."
    );
    assert_eq!(
        group_text(18, 20, 0, false),
        "Moved 18 of 20; 2 didn't arrive."
    );
    assert_eq!(
        group_text(18, 20, 1, false),
        "Moved 18 of 20; 2 didn't arrive; 1 not sent."
    );
    assert_eq!(group_text(0, 0, 4, false), "Moved 0 of 0; 4 not sent.");
}

#[cfg(test)]
fn pending(sent: Instant) -> Pending {
    Pending {
        admin: 1,
        admin_session: 10,
        target: 20,
        target_session: 200,
        to: 30,
        spot: [100., 0., 5.],
        within: ARRIVE_WITHIN,
        sent,
        group: false,
        already: false,
    }
}

#[test]
fn arrival_is_judged_from_the_position_the_server_sees() {
    let sent = Instant::now();
    let p = pending(sent);
    let later = |s: u64| sent + Duration::from_secs(s);
    let at = |pos: [f32; 3], when| Some(Some((pos, when)));
    // Still at the start, a few seconds in: wait.
    assert!(judge(&p, later(3), at([0.; 3], later(2))).is_none());
    // Near the spot, seen after the request: arrived (up to 40 m away, no further).
    assert!(matches!(
        judge(&p, later(4), at([112., 0., 5.], later(4))),
        Some(Outcome::Arrived)
    ));
    assert!(matches!(
        judge(&p, later(4), at([100., 39., 5.], later(4))),
        Some(Outcome::Arrived)
    ));
    assert!(judge(&p, later(4), at([100., 41., 5.], later(4))).is_none());
    // A place sent before the request says nothing about it.
    assert!(
        judge(
            &p,
            later(4),
            at([100., 0., 5.], sent - Duration::from_secs(1))
        )
        .is_none()
    );
    // No place known yet: wait. Never arrived by the deadline: late.
    assert!(judge(&p, later(4), Some(None)).is_none());
    assert!(judge(&p, later(19), at([0.; 3], later(19))).is_none());
    assert!(matches!(
        judge(&p, later(20), at([0.; 3], later(20))),
        Some(Outcome::Late)
    ));
    // Arriving in the last moment still counts.
    assert!(matches!(
        judge(&p, later(21), at([100., 0., 5.], later(21))),
        Some(Outcome::Arrived)
    ));
    // Gone, or back as another connection.
    assert!(matches!(judge(&p, later(1), None), Some(Outcome::Left)));
}

#[test]
fn what_the_admin_reads() {
    let p = pending(Instant::now());
    assert_eq!(outcome_text(&p, &Outcome::Arrived), "Moved #20 to #30.");
    // Already beside #30 when asked: nothing shows their game moved them.
    let there = Pending {
        already: true,
        ..pending(Instant::now())
    };
    assert_eq!(
        outcome_text(&there, &Outcome::Arrived),
        "#20 is already at #30."
    );
    assert_eq!(outcome_text(&there, &Outcome::Late), "#20 didn't arrive.");
    assert_eq!(outcome_text(&p, &Outcome::Late), "#20 didn't arrive.");
    assert_eq!(
        outcome_text(&p, &Outcome::Left),
        "#20 left before arriving."
    );
    assert_eq!(
        outcome_text(&p, &Outcome::Refused(clean("still teleporting."))),
        "#20 couldn't move: still teleporting."
    );
}

/// A game's reason is its own words: shown short, on one line, without
/// anything that could pass for the server speaking or reorder the text.
#[test]
fn a_games_reason_is_shown_plainly() {
    assert_eq!(
        clean("  wait until they are on the ground. "),
        "wait until they are on the ground"
    );
    assert_eq!(clean("a\nb\u{202E}c\u{0}d"), "abcd");
    assert_eq!(clean(""), "no reason given");
    assert_eq!(clean("...\n"), "no reason given");
    assert_eq!(clean(&"x".repeat(500)).chars().count(), 80);
}

#[test]
fn group_limits_each_batch_and_checks_cancellation_even_before_the_next_tick() {
    let now = Instant::now();
    let life = |session| Life { session, since: now };
    let mut g = Group {
        admin: 1, admin_session: 1, target: 2, target_session: 2, origin: [0.; 3], force: false,
        pending: (0..2 * GROUP_BATCH as u32 + 1).map(|i| (3 + i, life(3 + u64::from(i)), i as usize)).collect(),
        next: now, requested: 0, skipped: 0,
    };
    let mut slots = Vec::new();
    assert!(g.advance(now, true, true, true, |_, _, slot| {
        slots.push(slot);
        slot == 0
    }));
    assert_eq!(slots, (0..GROUP_BATCH).collect::<Vec<_>>());
    assert_eq!(
        (g.requested, g.skipped, g.pending.len()),
        (1, GROUP_BATCH - 1, GROUP_BATCH + 1)
    );
    let early = now + Duration::from_millis(499);
    let never = |_, _, _| -> bool { panic!("unexpected dispatch") };
    assert!(g.advance(early, true, true, true, never));
    assert!(!g.advance(early, false, true, true, never));
    assert!(!g.advance(early, true, false, true, never));
    assert!(!g.advance(early, true, true, false, never));
    assert!(g.advance(now + GROUP_INTERVAL, true, true, true, |_, _, _| true));
    assert_eq!(g.pending.len(), 1);
}

#[test]
fn a_group_stops_when_its_admin_or_destination_leaves_main_free_roam() {
    let now = Instant::now();
    let life = |session| Life {
        session,
        since: now,
    };
    let mut g = Group {
        admin: 1,
        admin_session: 1,
        target: 2,
        target_session: 2,
        origin: [0.; 3],
        force: false,
        pending: (0..2 * GROUP_BATCH as u32)
            .map(|i| (3 + i, life(3 + u64::from(i)), i as usize))
            .collect(),
        next: now,
        requested: 0,
        skipped: 0,
    };
    let (here, elsewhere) = (|s| Some((s, true)), |s| Some((s, false)));
    assert!(stays(here(1), 1));
    assert!(!stays(here(9), 1), "reconnected");
    assert!(!stays(None, 1), "gone");
    // A first batch, then the admin goes to a race while the destination stays.
    assert!(g.advance(
        now,
        true,
        stays(here(1), 1),
        stays(here(2), 2),
        |_, _, _| true
    ));
    let never = |_, _, _| -> bool { panic!("unexpected dispatch") };
    let later = now + GROUP_INTERVAL;
    assert!(!g.advance(
        later,
        true,
        stays(elsewhere(1), 1),
        stays(here(2), 2),
        never
    ));
    assert!(!g.advance(
        later,
        true,
        stays(here(1), 1),
        stays(elsewhere(2), 2),
        never
    ));
    assert_eq!(g.pending.len(), GROUP_BATCH);
}

#[test]
fn a_group_is_told_one_centre() {
    assert_eq!(group_code(5, [1.5, -20.0, 3.25]), "5 1.5 -20 3.25");
    assert!(GROUP_SETTLE >= crate::server::FAR_EVERY);
}

/// A group of old and new games: the old ones only get the 64 slots they
/// know (which newer games lay out in the same spots), the new ones the rest,
/// and nobody shares a slot.
#[test]
fn old_games_get_the_slots_they_know_and_nobody_shares_one() {
    // 70 old games and 100 new ones, ids mixed.
    let players: Vec<(u32, bool)> = (0..170).map(|i| (i * 7 % 1000, i % 17 < 7)).collect();
    let old_count = players.iter().filter(|p| p.1).count();
    let (slots, left_out) = assign_slots(players.clone());
    let old: std::collections::HashSet<u32> = players.iter().filter(|p| p.1).map(|p| p.0).collect();
    for &(id, slot) in &slots {
        if old.contains(&id) { assert!(slot < OLD_GROUP_SLOTS, "old game {id} got slot {slot}"); }
        assert!(slot < GROUP_LIMIT);
    }
    let mut seen: Vec<usize> = slots.iter().map(|s| s.1).collect();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen.len(), slots.len(), "two players in one slot");
    assert_eq!(left_out, old_count.saturating_sub(OLD_GROUP_SLOTS));
    assert_eq!(slots.len() + left_out, players.len());
    // New games only: all 250 slots are used.
    let (slots, left_out) = assign_slots((0..250).map(|i| (i, false)).collect());
    assert_eq!((slots.len(), left_out), (250, 0));
    // Old games only: 64 fit, the rest are told about.
    let (slots, left_out) = assign_slots((0..80).map(|i| (i, true)).collect());
    assert_eq!((slots.len(), left_out), (64, 16));
}

/// A refusal settles the player's newest waiting move, and never another
/// player's or a past connection's.
#[test]
fn a_refusal_answers_the_newest_move_its_player_waits_on() {
    let t = Instant::now();
    let later = |s| t + Duration::from_secs(s);
    let moved = [
        Pending {
            group: true,
            ..pending(t)
        },
        Pending {
            target: 21,
            ..pending(later(2))
        },
        pending(later(1)),
        Pending {
            target_session: 199,
            ..pending(later(3))
        },
    ];
    assert_eq!(answered(&moved, 20, 200), Some(2));
    assert_eq!(answered(&moved[..2], 20, 200), Some(0));
    assert_eq!(answered(&moved, 22, 200), None);
}

/// Every slot a game lands a group in is close enough to count as arrived.
#[test]
fn every_group_slot_is_within_arrival_reach() {
    for slot in 0..crate::group_slots::GROUP_SLOTS {
        let [x, y] = crate::group_slots::group_offset(slot).unwrap();
        assert!(
            near([x, y, 0.0], [0.0; 3], GROUP_ARRIVE_WITHIN),
            "slot {slot}"
        );
    }
    assert_eq!(usize::from(crate::group_slots::GROUP_SLOTS), GROUP_LIMIT);
}
