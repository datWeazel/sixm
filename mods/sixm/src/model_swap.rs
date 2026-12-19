// Portions ported from GotTwoApples (https://github.com/TideOPL/GotTwoApples), mp/src/sync/players/looks.rs and crates/gottwoapples-game/src/ped/looks.rs, by TideOPL, GPL-3.0-or-later.
//! Pre-streaming and single-frame swap state machine for remote player model
//! changes, bounded invalid-model caching, and in-flight swap tracking.

use std::collections::{HashSet, VecDeque};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use larp_mod_api::{Guid, Mod, Vector3, game};
use larp_net::PlayerState;

use super::{
    FIND_RADIUS, PLAYER_SPAWN_PROOF, PlayerSpawnProof, Puppet, Slot, is_puppet, ped_admission,
    ped_identity, ped_request, ped_spawn_distance, ped_spawn_sites_overlap, pending_ped_at,
    retire_for_swap, retired,
};
use crate::world;

/// Maximum time to wait for a replacement ped model to finish streaming in one attempt.
pub(crate) const MODEL_SWAP_TIMEOUT: Duration = Duration::from_secs(10);

/// Back-off after a stream timeout before re-polling the same model so slow
/// city streaming recovers automatically without hammering `REQUEST_MODEL`.
pub(crate) const MODEL_SWAP_RETRY_BACKOFF: Duration = Duration::from_secs(5);

/// Per-puppet cooldown between swap `CREATE_PED` submissions (matches sixm's
/// 3 s `Slot::Failed` cooldown and bounds flapping/malicious peers).
pub(crate) const MODEL_SWAP_COOLDOWN: Duration = Duration::from_secs(3);
/// How long past the spawn proof a plain retry may wait for spawn spacing
/// before the swap falls back to a normal respawn.
pub(crate) const RETRY_PLAIN_WAIT: Duration = Duration::from_secs(2);

/// A plain retry the spawn spacing deferred keeps waiting until `RETRY_PLAIN_WAIT`
/// past the spawn proof, so the player's old ped stays instead of vanishing.
pub(crate) fn retry_plain_may_wait(since_swap: Duration) -> bool {
    since_swap < PLAYER_SPAWN_PROOF + RETRY_PLAIN_WAIT
}

/// Maximum invalid model hashes remembered by a [`BadModelCache`].
const BAD_MODEL_CAP: usize = 256;

/// Maximum orphaned in-flight swap proofs retained across disconnects/purges.
const MAX_ORPHAN_SWAPS: usize = 32;

/// Result of polling a target ped model for streaming readiness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ModelPoll {
    /// Model is resident in memory and ready to spawn.
    Ready,
    /// Model is valid and still streaming asynchronously.
    Loading,
    /// Model hash is not valid in this game build.
    InvalidModel,
    /// The validity check did not run: no answer, asked again on a later tick.
    Unavailable,
}

/// What `IS_MODEL_VALID` says about a model, through the bad-model cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ModelValidity {
    Valid,
    /// The game said no: cached, and not asked again.
    Invalid,
    /// The call did not run. Nothing is cached or changed: try again later.
    Unavailable,
}

/// Decision returned by [`ModelSwapTracker::evaluate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ModelSwapAction {
    /// Current copy already matches the desired model (or target is 0, cached invalid,
    /// cooling down, or backing off after a timeout).
    KeepCurrent,
    /// Caller should poll/request `target_model` asynchronously.
    NeedPoll(u64),
    /// New model is still streaming; keep the existing copy alive and visible.
    Streaming,
    /// New model is loaded and ready — request the replacement ped.
    SwapNow { from_model: u64, to_model: u64 },
    /// Stream attempt hit [`MODEL_SWAP_TIMEOUT`]; backed off and will retry automatically.
    TimedOut { target_model: u64 },
    /// Target model hash failed `IS_MODEL_VALID`; permanently cached and will not be polled again.
    InvalidModel { target_model: u64 },
    /// The validity check did not run: nothing is cached and the copy stays as it
    /// is; the model is polled again on the next tick.
    Unavailable { target_model: u64 },
}

/// Pure decision for advancing an already-submitted [`PendingSwap`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PendingOutcome {
    /// Keep claiming on future ticks until the ped binds or `PLAYER_SPAWN_PROOF` expires.
    KeepWaiting,
    /// Claimed a matching ped while the old copy is live — complete the swap.
    CompleteSwap,
    /// Claimed a matching ped after the old copy disappeared — adopt directly.
    AdoptWithoutOld,
    /// Claimed a ped whose model is now stale (desired reverted or changed) — retire it.
    RetireStaleClaimed,
    /// Preset spawn timed out while still desired with old copy live — retry once plain.
    RetryPlain,
    /// Still desired with old copy live, but ambiguous or timed out without plain retry.
    FallbackToNormalSpawn,
    /// Ambiguous or timed out while stale or with no live old copy — drop and cool down.
    ExpireStale,
}

/// Evaluates how to resolve an in-flight `PendingSwap` without discarding an
/// already-issued `CREATE_PED`.
pub(crate) fn resolve_pending_outcome(
    claimed: bool,
    has_old_ped: bool,
    matches_desired: bool,
    ambiguous: bool,
    timed_out: bool,
    can_retry_plain: bool,
) -> PendingOutcome {
    if claimed {
        return if !matches_desired {
            PendingOutcome::RetireStaleClaimed
        } else if has_old_ped {
            PendingOutcome::CompleteSwap
        } else {
            PendingOutcome::AdoptWithoutOld
        };
    }
    if !ambiguous && !timed_out {
        return PendingOutcome::KeepWaiting;
    }
    if !matches_desired || !has_old_ped {
        return PendingOutcome::ExpireStale;
    }
    if !ambiguous && timed_out && can_retry_plain {
        return PendingOutcome::RetryPlain;
    }
    PendingOutcome::FallbackToNormalSpawn
}

/// Bounded FIFO cache of model hashes known to fail `IS_MODEL_VALID`.
#[derive(Clone, Debug)]
pub(crate) struct BadModelCache {
    cap: usize,
    set: HashSet<u64>,
    order: VecDeque<u64>,
}

impl Default for BadModelCache {
    fn default() -> Self {
        Self::new(BAD_MODEL_CAP)
    }
}

impl BadModelCache {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            set: HashSet::new(),
            order: VecDeque::new(),
        }
    }

    pub(crate) fn contains(&self, model: u64) -> bool {
        model != 0 && self.set.contains(&model)
    }

    pub(crate) fn insert(&mut self, model: u64) -> bool {
        if model == 0 || self.set.contains(&model) {
            return false;
        }
        while self.order.len() >= self.cap {
            if let Some(oldest) = self.order.pop_front() {
                self.set.remove(&oldest);
            }
        }
        self.set.insert(model);
        self.order.push_back(model);
        true
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.set.len()
    }
}

static BAD_MODELS: LazyLock<Mutex<BadModelCache>> =
    LazyLock::new(|| Mutex::new(BadModelCache::default()));

/// Cached `IS_MODEL_VALID`: known bad hashes are invalid without another native call.
pub(crate) fn model_validity_cached(m: &Mod, model: u64) -> ModelValidity {
    cached_validity(&BAD_MODELS, model, |hash| world::model_validity(m, hash))
}

/// `check` is `IS_MODEL_VALID`, `None` when the call did not run. Only a real
/// "no" is cached: a call that did not run says nothing about the model, and
/// caching it would hide the model until the game restarts.
fn cached_validity(
    cache: &Mutex<BadModelCache>,
    model: u64,
    check: impl FnOnce(u64) -> Option<bool>,
) -> ModelValidity {
    if model == 0
        || cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(model)
    {
        return ModelValidity::Invalid;
    }
    match check(model) {
        Some(true) => ModelValidity::Valid,
        None => ModelValidity::Unavailable,
        Some(false) => {
            cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(model);
            ModelValidity::Invalid
        }
    }
}

/// Polls or requests `model`, caching invalid hashes so they are not re-queried.
pub(crate) fn poll_model(m: &Mod, model: u64) -> ModelPoll {
    match model_validity_cached(m, model) {
        ModelValidity::Valid => {}
        ModelValidity::Invalid => return ModelPoll::InvalidModel,
        ModelValidity::Unavailable => return ModelPoll::Unavailable,
    }
    if world::load_model(m, model) {
        ModelPoll::Ready
    } else {
        ModelPoll::Loading
    }
}

/// Tracks pre-streaming, timeout back-off, cooldown rate limiting, and known-bad
/// hashes for mid-session model changes on a live remote player copy.
#[derive(Clone, Debug, Default)]
pub(crate) struct ModelSwapTracker {
    pending: Option<(u64, Instant)>,
    retry_after: Option<(u64, Instant)>,
    cooldown_until: Option<Instant>,
    timeout_logged_for: Option<u64>,
    bad_hashes: BadModelCache,
}

impl ModelSwapTracker {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Resets transient stream progress while preserving known-invalid hashes
    /// and the per-puppet swap cooldown.
    pub(crate) fn reset(&mut self) {
        self.pending = None;
        self.retry_after = None;
        self.timeout_logged_for = None;
    }

    /// Arms the per-puppet cooldown after issuing or retiring a swap request.
    pub(crate) fn arm_cooldown(&mut self, now: Instant) {
        self.pending = None;
        self.retry_after = None;
        self.cooldown_until = Some(now + MODEL_SWAP_COOLDOWN);
    }

    pub(crate) fn in_cooldown(&self, now: Instant) -> bool {
        self.cooldown_until.is_some_and(|until| now < until)
    }

    #[cfg(test)]
    pub(crate) fn is_bad_hash(&self, model: u64) -> bool {
        self.bad_hashes.contains(model)
    }

    /// Records `model` as permanently invalid for this tracker. Returns `true`
    /// only the first time `model` is seen so callers log once.
    pub(crate) fn mark_invalid(&mut self, model: u64) -> bool {
        if self.pending.is_some_and(|(m, _)| m == model) {
            self.pending = None;
        }
        if self.retry_after.is_some_and(|(m, _)| m == model) {
            self.retry_after = None;
        }
        self.bad_hashes.insert(model)
    }

    /// Returns `true` the first time a stream timeout occurs for `model` so logs
    /// do not repeat every back-off cycle while retries keep polling.
    pub(crate) fn should_log_timeout(&mut self, model: u64) -> bool {
        if self.timeout_logged_for == Some(model) {
            false
        } else {
            self.timeout_logged_for = Some(model);
            true
        }
    }

    /// Evaluates whether a live copy with `current_model` should pre-stream or swap
    /// to `desired_model`.
    ///
    /// Pass `poll = None` to ask whether a model poll is needed; if
    /// [`ModelSwapAction::NeedPoll`] is returned, poll the model and call `evaluate`
    /// again with `Some(poll_result)`.
    pub(crate) fn evaluate(
        &mut self,
        current_model: u64,
        desired_model: u64,
        poll: Option<ModelPoll>,
        now: Instant,
    ) -> ModelSwapAction {
        if desired_model == 0 || desired_model == current_model {
            self.pending = None;
            self.retry_after = None;
            self.timeout_logged_for = None;
            return ModelSwapAction::KeepCurrent;
        }
        if self.bad_hashes.contains(desired_model) {
            self.pending = None;
            self.retry_after = None;
            return ModelSwapAction::KeepCurrent;
        }
        if self.in_cooldown(now) {
            self.pending = None;
            return ModelSwapAction::KeepCurrent;
        }
        if let Some((target, until)) = self.retry_after {
            if target == desired_model {
                if now < until {
                    return ModelSwapAction::KeepCurrent;
                }
                self.retry_after = None;
            } else {
                self.retry_after = None;
                self.timeout_logged_for = None;
            }
        }
        let requested_at = match self.pending {
            Some((m, t)) if m == desired_model => t,
            _ => {
                self.pending = Some((desired_model, now));
                if self.timeout_logged_for != Some(desired_model) {
                    self.timeout_logged_for = None;
                }
                now
            }
        };
        match poll {
            None => ModelSwapAction::NeedPoll(desired_model),
            Some(ModelPoll::Ready) => {
                self.pending = None;
                self.retry_after = None;
                self.timeout_logged_for = None;
                ModelSwapAction::SwapNow {
                    from_model: current_model,
                    to_model: desired_model,
                }
            }
            Some(ModelPoll::InvalidModel) => {
                self.pending = None;
                self.retry_after = None;
                self.timeout_logged_for = None;
                self.bad_hashes.insert(desired_model);
                ModelSwapAction::InvalidModel {
                    target_model: desired_model,
                }
            }
            Some(ModelPoll::Unavailable) => {
                // No answer is not "invalid": nothing is cached. A stream window
                // opened by this tick's poll request is dropped too, since no
                // REQUEST_MODEL went out; it starts on the first real poll.
                if requested_at == now {
                    self.pending = None;
                }
                ModelSwapAction::Unavailable {
                    target_model: desired_model,
                }
            }
            Some(ModelPoll::Loading) => {
                if now.saturating_duration_since(requested_at) >= MODEL_SWAP_TIMEOUT {
                    self.pending = None;
                    self.retry_after = Some((desired_model, now + MODEL_SWAP_RETRY_BACKOFF));
                    ModelSwapAction::TimedOut {
                        target_model: desired_model,
                    }
                } else {
                    ModelSwapAction::Streaming
                }
            }
        }
    }
}

/// An in-flight replacement `CREATE_PED` awaiting pool proof.
#[derive(Debug)]
pub(super) struct PendingSwap {
    pub(super) target_model: u64,
    pub(super) at: Vector3,
    pub(super) since: Instant,
    pub(super) used_preset: bool,
    pub(super) retried_plain: bool,
    pub(super) proof: PlayerSpawnProof,
}

static ORPHAN_SWAPS: LazyLock<Mutex<Vec<PendingSwap>>> = LazyLock::new(|| Mutex::new(Vec::new()));

/// Retains an in-flight swap proof across player removal/purge so its late
/// script ped is still claimed and retired instead of leaking into the pool.
pub(super) fn stash_orphan(swap: Option<PendingSwap>) {
    let Some(swap) = swap else { return };
    let mut orphans = ORPHAN_SWAPS.lock().unwrap_or_else(|e| e.into_inner());
    orphans.retain(|sw| !sw.proof.ambiguous && sw.since.elapsed() < PLAYER_SPAWN_PROOF);
    if orphans.len() >= MAX_ORPHAN_SWAPS {
        orphans.remove(0);
    }
    orphans.push(swap);
}

/// Probes orphaned in-flight swap proofs and retires any late peds that arrive.
pub(super) fn drain_orphans(m: &Mod) {
    let batch = {
        let mut orphans = ORPHAN_SWAPS.lock().unwrap_or_else(|e| e.into_inner());
        if orphans.is_empty() {
            return;
        }
        std::mem::take(&mut *orphans)
    };
    let mut keep = Vec::new();
    for mut swap in batch {
        if let Some(late_guid) = claim_swap_ped(m, &mut swap, None) {
            retire_for_swap(m, late_guid);
            continue;
        }
        let timed_out = swap.since.elapsed() >= PLAYER_SPAWN_PROOF;
        if swap.proof.ambiguous || timed_out {
            if timed_out {
                ped_admission::timeout();
            }
            continue;
        }
        keep.push(swap);
    }
    if !keep.is_empty() {
        ORPHAN_SWAPS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend(keep);
    }
}

/// At unload there are no more ticks to wait for: every in-flight swap is
/// probed now (whatever its probe pacing), a replacement already in the pool is
/// retired, and the list is emptied. A replacement the game has not created yet
/// cannot be found any more; that is logged.
pub(super) fn resolve_orphans_at_unload(m: &Mod) {
    let batch = std::mem::take(&mut *ORPHAN_SWAPS.lock().unwrap_or_else(|e| e.into_inner()));
    let missed = resolve_at_unload(batch, |sw| claim_swap_ped(m, sw, None), |g| retire_for_swap(m, g));
    if missed > 0 {
        m.log(&format!("model_swap unload unresolved={missed}"));
    }
}

/// Returns how many swaps had no replacement to retire.
fn resolve_at_unload(
    batch: Vec<PendingSwap>,
    mut claim: impl FnMut(&mut PendingSwap) -> Option<Guid>,
    mut retire: impl FnMut(Guid),
) -> usize {
    let mut missed = 0;
    for mut swap in batch {
        swap.proof.next_probe = None;
        match claim(&mut swap) {
            Some(g) => retire(g),
            None => missed += 1,
        }
    }
    missed
}

pub(super) fn has_pending_player_ped(p: &Puppet, g: Guid, model: u64, at: Vector3) -> bool {
    p.pending_swap
        .as_ref()
        .is_some_and(|sw| swap_matches_player_ped(sw, g, model, at))
}

pub(super) fn orphan_pending_player_ped(g: Guid, model: u64, at: Vector3) -> bool {
    ORPHAN_SWAPS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|sw| swap_matches_player_ped(sw, g, model, at))
}

fn swap_matches_player_ped(sw: &PendingSwap, g: Guid, model: u64, at: Vector3) -> bool {
    sw.target_model == model
        && sw.since.elapsed() <= PLAYER_SPAWN_PROOF
        && !sw.proof.before.contains(&g)
        && ped_spawn_distance(sw.at, at).is_some_and(|(d, _)| d < FIND_RADIUS)
}

pub(super) fn has_pending_at(p: &Puppet, model: u64, at: Vector3) -> bool {
    p.pending_swap
        .as_ref()
        .is_some_and(|sw| swap_overlaps_at(sw, model, at))
}

pub(super) fn orphan_pending_at(model: u64, at: Vector3) -> bool {
    ORPHAN_SWAPS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|sw| swap_overlaps_at(sw, model, at))
}

fn swap_overlaps_at(sw: &PendingSwap, model: u64, at: Vector3) -> bool {
    sw.target_model == model
        && sw.since.elapsed() <= PLAYER_SPAWN_PROOF
        && ped_spawn_sites_overlap(sw.at, at)
}

/// What a remote player's tick runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RemoteModel {
    /// Steer and dress on this model.
    Use(u64),
    /// The advertised model is invalid: the live copy stays on `had`.
    KeepInvalid { had: u64 },
    /// Nothing to use yet: no copy and no valid model, or the validity check did
    /// not run. Wait without changing anything and ask again next tick.
    Wait,
}

/// Decides [`RemoteModel`] from the advertised model, the model of the copy
/// being made or shown (`known`), the live copy's model (`had`) and the cached
/// validity check.
pub(crate) fn remote_model(
    advertised: u64,
    known: Option<u64>,
    had: Option<u64>,
    validity: impl FnOnce(u64) -> ModelValidity,
) -> RemoteModel {
    let mut checked = ModelValidity::Valid;
    let avatar = ped_identity::avatar(advertised, known, |model| {
        checked = validity(model);
        checked == ModelValidity::Valid
    });
    match (avatar, checked, had) {
        (Some(model), _, _) => RemoteModel::Use(model),
        (None, ModelValidity::Invalid, Some(had)) if advertised != 0 => {
            RemoteModel::KeepInvalid { had }
        }
        _ => RemoteModel::Wait,
    }
}

/// Resolves the model to use for a remote player tick.
///
/// Returns `Some((resolved_model, invalid_advertised))`. When a live puppet's
/// player advertises an invalid hash, the existing copy stays steered on its
/// current model (`resolved_model = had`, `invalid_advertised = true`) and the
/// invalid hash is cached so `IS_MODEL_VALID` is not re-queried every tick.
/// When the check did not run, it returns `None`: nothing is recorded and the
/// look is left alone until a later check answers.
pub(super) fn resolve_remote_model(
    m: &Mod,
    p: &mut Puppet,
    id: u32,
    advertised: u64,
) -> Option<(u64, bool)> {
    let known = match p.ped {
        Slot::Have { model, .. } | Slot::Asked { model, .. } => Some(model),
        _ => None,
    };
    let had = match p.ped {
        Slot::Have { model, .. } => Some(model),
        _ => None,
    };
    match remote_model(advertised, known, had, |model| {
        model_validity_cached(m, model)
    }) {
        RemoteModel::Use(model) => Some((model, false)),
        RemoteModel::KeepInvalid { had } => {
            if p.model_swap.mark_invalid(advertised) {
                m.log(&format!(
                    "puppet: #{id} model change skipped target={advertised:016x} (invalid model hash)"
                ));
            }
            Some((had, true))
        }
        RemoteModel::Wait => None,
    }
}

/// Updates `look`, `look_variants`, and `look_preset` while guarding `LookEpoch`
/// across both valid and invalid advertised model changes.
///
/// When `invalid_advertised` is true, `LookEpoch` records the invalid advertised
/// model and clears the active look fields so the kept old rig keeps its last
/// accepted outfit and never queues items belonging to the invalid model — and
/// returning to `resolved_model` later still requires a fresh look snapshot.
#[allow(clippy::too_many_arguments)]
pub(crate) fn update_look_for_model(
    epoch: &mut crate::outfit::LookEpoch,
    advertised: u64,
    resolved_model: u64,
    invalid_advertised: bool,
    arriving: Instant,
    look_received: Option<Instant>,
    view_look: Option<&Vec<u32>>,
    view_variants: Option<&larp_net::proto::LookVariants>,
    look: &mut Option<Vec<u32>>,
    look_variants: &mut Vec<(u32, u32)>,
    look_preset: &mut Option<u32>,
) {
    if invalid_advertised {
        let _ = epoch.allows(advertised, arriving, look_received);
        *look = None;
        look_variants.clear();
        *look_preset = None;
        return;
    }
    *look = if epoch.allows(resolved_model, arriving, look_received) {
        view_look.cloned()
    } else {
        None
    };
    look_variants.clear();
    *look_preset = None;
    if look.is_some()
        && let Some(v) = view_variants.filter(|v| v.model == resolved_model)
    {
        look_variants.extend_from_slice(&v.pairs);
        *look_preset = v.preset.filter(|&k| k != 0);
    }
}

fn claim_swap_ped(m: &Mod, swap: &mut PendingSwap, old_guid: Option<Guid>) -> Option<Guid> {
    swap.proof
        // Never "late" here: a swap that ran out of time is asked for again.
        .claim(m, swap.target_model, swap.at, Duration::ZERO)
        .filter(|&g| {
            Some(g) != old_guid
                && Some(g) != game::player_ped(m)
                && !is_puppet(g)
                && !retired(g)
                && !crate::objects::is_object(g)
                && !crate::is_ours(g)
                && world::model_of(m, g) == Some(swap.target_model)
        })
        .inspect(|_| ped_admission::matched())
}

fn reset_ped_state(m: &Mod, p: &mut Puppet, s: &PlayerState) {
    p.weapon = 0;
    p.armed_at = None;
    p.base = None;
    p.ped_since = None;
    // The walk order was the old ped's; so was its jump, climb or ragdoll.
    p.walk.reset(m, None);
    p.air.reset_active(s.time);
    p.aiming = None;
    p.stale_knockdown = None;
    p.player_floor_attempt = None;
    p.move_refused_at = None;
    p.seat_deferred = false;
    p.player_hard_floor_since = None;
    p.seat_fails = (None, 0);
    p.died_at = None;
    p.dressed.clear_hat(m);
    p.dressed = Default::default();
}

#[allow(clippy::too_many_arguments)]
fn step_pending_swap(
    m: &Mod,
    p: &mut Puppet,
    old: Option<(Guid, u64)>,
    model: u64,
    target: Vector3,
    s: &PlayerState,
    in_vehicle: bool,
    player: u32,
    relation: world::OccupantRelation,
) {
    let Some(mut swap) = p.pending_swap.take() else {
        return;
    };
    let now = Instant::now();
    let old_guid = old.map(|(g, _)| g);
    let claimed = claim_swap_ped(m, &mut swap, old_guid);
    let matches_desired = !ped_request::stale(swap.target_model, model);
    let timed_out = swap.since.elapsed() >= PLAYER_SPAWN_PROOF;
    let outcome = resolve_pending_outcome(
        claimed.is_some(),
        old.is_some(),
        matches_desired,
        swap.proof.ambiguous,
        timed_out,
        swap.used_preset && !swap.retried_plain,
    );
    match outcome {
        PendingOutcome::KeepWaiting => {
            p.pending_swap = Some(swap);
        }
        PendingOutcome::CompleteSwap => {
            let new_guid = claimed.expect("claimed ped present");
            let (old_guid, had) = old.expect("old ped present");
            let swap_pos = game::coords(m, old_guid).unwrap_or(target);
            let swap_heading = world::heading(m, old_guid).unwrap_or(s.heading);
            let preserved_seat = world::vehicle_of(m, old_guid).and_then(|veh| {
                let seat = world::seat_of(m, old_guid, veh)
                    .or_else(|| (in_vehicle && s.seat >= -1).then_some(s.seat))?;
                Some((veh, seat))
            });
            retire_for_swap(m, old_guid);
            world::set_coords(m, new_guid, swap_pos);
            world::set_heading(m, new_guid, swap_heading);
            world::make_obedient(m, new_guid);
            if let Some((veh, seat)) = preserved_seat {
                world::set_occupant(m, new_guid, relation);
                if crate::ride::may_board(world::seat_occupant(m, veh, i32::from(seat))) {
                    world::put_in(m, new_guid, veh, i32::from(seat));
                }
                p.seated_check = None;
                p.boarding = None;
            }
            p.ped = Slot::Have {
                guid: new_guid,
                model: swap.target_model,
            };
            p.model_swap.reset();
            reset_ped_state(m, p, s);
            m.log(&format!(
                "puppet: #{player} swapped model {had:016x} -> {:016x} (seated={})",
                swap.target_model,
                preserved_seat.is_some()
            ));
            crate::stats::event(format!(
                "ev=model_swap from={had:016x} to={:016x} preset={} seated={}",
                swap.target_model,
                u8::from(swap.used_preset),
                u8::from(preserved_seat.is_some())
            ));
        }
        PendingOutcome::AdoptWithoutOld => {
            let new_guid = claimed.expect("claimed ped present");
            world::set_coords(m, new_guid, target);
            world::set_heading(m, new_guid, s.heading);
            world::make_obedient(m, new_guid);
            p.ped = Slot::Have {
                guid: new_guid,
                model: swap.target_model,
            };
            p.model_swap.reset();
            reset_ped_state(m, p, s);
            m.log(&format!(
                "puppet: #{player} adopted in-flight swap ped {:016x}",
                swap.target_model
            ));
        }
        PendingOutcome::RetireStaleClaimed => {
            let new_guid = claimed.expect("claimed ped present");
            retire_for_swap(m, new_guid);
            p.model_swap.arm_cooldown(now);
            if old.is_none() && matches!(p.ped, Slot::None) {
                p.ped = Slot::Failed { since: now };
            }
        }
        PendingOutcome::RetryPlain => {
            let (old_guid, had) = old.expect("old ped present");
            let spawn_pos = game::coords(m, old_guid).unwrap_or(target);
            let spawn_heading = world::heading(m, old_guid).unwrap_or(s.heading);
            let admitted = match crate::pool::ped_snapshot() {
                Some(full) if ped_admission::admit() => Some(full),
                _ => None,
            };
            if admitted.is_none() && retry_plain_may_wait(swap.since.elapsed()) {
                // Held back only by spawn spacing: keep the old ped and try again next tick.
                p.pending_swap = Some(swap);
                return;
            }
            if let Some(full) = admitted {
                let (ok, _) = world::request_ped_with_preset(
                    m,
                    swap.target_model,
                    spawn_pos,
                    spawn_heading,
                    None,
                );
                ped_admission::returned(ok, swap.target_model, spawn_pos, false);
                p.model_swap.arm_cooldown(now);
                if ok {
                    p.pending_swap = Some(PendingSwap {
                        target_model: swap.target_model,
                        at: spawn_pos,
                        since: now,
                        used_preset: false,
                        retried_plain: true,
                        proof: PlayerSpawnProof {
                            before: full.into_iter().collect(),
                            ..Default::default()
                        },
                    });
                    return;
                }
            }
            ped_admission::timeout();
            m.log(&format!(
                "puppet: #{player} model swap spawn unresolved {had:016x} -> {:016x}; falling back",
                swap.target_model
            ));
            retire_for_swap(m, old_guid);
            p.ped = Slot::Failed { since: now };
            p.model_swap.reset();
            p.model_swap.arm_cooldown(now);
        }
        PendingOutcome::FallbackToNormalSpawn => {
            let (old_guid, had) = old.expect("old ped present");
            if timed_out {
                ped_admission::timeout();
            }
            m.log(&format!(
                "puppet: #{player} model swap spawn unresolved {had:016x} -> {:016x}; falling back",
                swap.target_model
            ));
            retire_for_swap(m, old_guid);
            p.ped = Slot::Failed { since: now };
            p.model_swap.reset();
            p.model_swap.arm_cooldown(now);
        }
        PendingOutcome::ExpireStale => {
            if timed_out {
                ped_admission::timeout();
            }
            p.model_swap.arm_cooldown(now);
            if old.is_none() && matches!(p.ped, Slot::None) {
                p.ped = Slot::Failed { since: now };
            }
        }
    }
}

/// Called from `Bound::Keep`: keeps claiming any stale in-flight swap ped so it
/// is cleanly retired instead of leaking, and clears transient stream progress.
#[allow(clippy::too_many_arguments)]
pub(super) fn on_keep(
    m: &Mod,
    p: &mut Puppet,
    old_guid: Guid,
    had: u64,
    model: u64,
    target: Vector3,
    s: &PlayerState,
    in_vehicle: bool,
    player: u32,
    relation: world::OccupantRelation,
) {
    if p.pending_swap.is_some() {
        step_pending_swap(
            m,
            p,
            Some((old_guid, had)),
            model,
            target,
            s,
            in_vehicle,
            player,
            relation,
        );
    }
    p.model_swap.evaluate(had, model, None, Instant::now());
}

/// Advances an in-flight `PendingSwap` when the old ped disappeared (`Slot::None`).
/// Returns `true` when `PendingSwap` handled this tick so the normal spawn path
/// does not issue a duplicate `CREATE_PED`.
pub(super) fn drive_pending_without_old(
    m: &Mod,
    p: &mut Puppet,
    model: u64,
    target: Vector3,
    s: &PlayerState,
    player: u32,
    relation: world::OccupantRelation,
) -> bool {
    if p.pending_swap.is_none() {
        return false;
    }
    step_pending_swap(m, p, None, model, target, s, false, player, relation);
    true
}

/// Pre-streams a replacement remote player model while keeping `old_guid` alive
/// and steered, then swaps to the new ped in one frame preserving live position,
/// heading, initial outfit preset, and vehicle seat.
#[allow(clippy::too_many_arguments)]
pub(super) fn step_model_swap(
    m: &Mod,
    p: &mut Puppet,
    old_guid: Guid,
    had: u64,
    model: u64,
    target: Vector3,
    s: &PlayerState,
    in_vehicle: bool,
    player: u32,
    relation: world::OccupantRelation,
) {
    // 1. If a replacement CREATE_PED is already in flight, always finish resolving it
    //    (even if the desired model changed) so no script ped is ever leaked.
    if p.pending_swap.is_some() {
        step_pending_swap(
            m,
            p,
            Some((old_guid, had)),
            model,
            target,
            s,
            in_vehicle,
            player,
            relation,
        );
        return;
    }

    // 2. Pre-stream the target model via ModelSwapTracker while keeping old_guid alive.
    let now = Instant::now();
    let target_model = match p.model_swap.evaluate(had, model, None, now) {
        ModelSwapAction::NeedPoll(target_model) => target_model,
        _ => return,
    };
    let poll = poll_model(m, target_model);
    match p.model_swap.evaluate(had, target_model, Some(poll), now) {
        ModelSwapAction::SwapNow { to_model, .. } => {
            let spawn_pos = game::coords(m, old_guid).unwrap_or(target);
            let spawn_heading = world::heading(m, old_guid).unwrap_or(s.heading);
            if !crate::crashfix::admits_person(true) || pending_ped_at(to_model, spawn_pos) {
                return;
            }
            let Some(full) = crate::pool::ped_snapshot() else {
                return;
            };
            if !ped_admission::admit() {
                return;
            }
            let (ok, used) = world::request_ped_with_preset(
                m,
                to_model,
                spawn_pos,
                spawn_heading,
                p.look_preset,
            );
            ped_admission::returned(ok, to_model, spawn_pos, false);
            p.model_swap.arm_cooldown(now);
            if ok {
                p.pending_swap = Some(PendingSwap {
                    target_model: to_model,
                    at: spawn_pos,
                    since: now,
                    used_preset: used.is_some(),
                    retried_plain: false,
                    proof: PlayerSpawnProof {
                        before: full.into_iter().collect(),
                        ..Default::default()
                    },
                });
            }
        }
        ModelSwapAction::TimedOut { target_model } => {
            if p.model_swap.should_log_timeout(target_model) {
                m.log(&format!(
                    "puppet: #{player} model stream timed out target={target_model:016x}; retrying after {}s",
                    MODEL_SWAP_RETRY_BACKOFF.as_secs()
                ));
            }
        }
        ModelSwapAction::InvalidModel { target_model } => {
            m.log(&format!(
                "puppet: #{player} model change skipped target={target_model:016x} (invalid model hash)"
            ));
        }
        ModelSwapAction::Streaming
        | ModelSwapAction::KeepCurrent
        | ModelSwapAction::Unavailable { .. }
        | ModelSwapAction::NeedPoll(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn orphan(model: u64) -> PendingSwap {
        PendingSwap {
            target_model: model,
            at: Vector3::new(1.0, 2.0, 3.0),
            since: Instant::now(),
            used_preset: false,
            retried_plain: false,
            proof: Default::default(),
        }
    }

    #[test]
    fn unload_between_creation_and_claim_retires_the_replacement() {
        let _ = ORPHAN_SWAPS.lock().map(|mut o| o.clear());
        // A player leaves (or the mod unloads) after CREATE_PED, before the
        // first claim: the swap goes to the orphan list, which only a tick drains.
        let mut created = orphan(0x11);
        created.proof.next_probe = Some(Instant::now() + Duration::from_secs(60));
        stash_orphan(Some(created));
        stash_orphan(Some(orphan(0x22)));
        let batch = std::mem::take(&mut *ORPHAN_SWAPS.lock().unwrap());
        let mut probed = Vec::new();
        let mut retired = Vec::new();
        let missed = resolve_at_unload(
            batch,
            |sw| {
                // Probed now, though its pacing said wait.
                assert!(sw.proof.next_probe.is_none());
                probed.push(sw.target_model);
                (sw.target_model == 0x11).then_some(Guid { low: 0x5151, high: 0 })
            },
            |g| retired.push(g),
        );
        assert_eq!(probed, vec![0x11, 0x22]);
        assert_eq!(retired, vec![Guid { low: 0x5151, high: 0 }], "the created replacement stayed behind");
        assert_eq!(missed, 1);
        assert!(ORPHAN_SWAPS.lock().unwrap().is_empty());
    }

    #[test]
    fn deferred_plain_retry_waits_a_bounded_time_then_falls_back() {
        // Spawn spacing held the retry back right after the proof expired: keep waiting.
        assert!(retry_plain_may_wait(PLAYER_SPAWN_PROOF));
        assert!(retry_plain_may_wait(
            PLAYER_SPAWN_PROOF + RETRY_PLAIN_WAIT - Duration::from_millis(1)
        ));
        // Past the extra wait, the swap falls back to a normal respawn.
        assert!(!retry_plain_may_wait(PLAYER_SPAWN_PROOF + RETRY_PLAIN_WAIT));
    }

    #[test]
    fn prestreams_without_retiring_then_swaps_once_ready() {
        let mut tracker = ModelSwapTracker::new();
        let t0 = Instant::now();
        let model_a = 0x6b13_b6b4_3f95_9856u64;
        let model_b = 0xfbf1_dae4_1545_b75du64;

        // Same model or zero stays on current copy.
        assert_eq!(
            tracker.evaluate(model_a, model_a, None, t0),
            ModelSwapAction::KeepCurrent
        );
        assert_eq!(
            tracker.evaluate(model_a, 0, None, t0),
            ModelSwapAction::KeepCurrent
        );

        // Switching to model_b requests a poll and streams while keeping model_a alive.
        assert_eq!(
            tracker.evaluate(model_a, model_b, None, t0),
            ModelSwapAction::NeedPoll(model_b)
        );
        assert_eq!(
            tracker.evaluate(
                model_a,
                model_b,
                Some(ModelPoll::Loading),
                t0 + Duration::from_millis(50)
            ),
            ModelSwapAction::Streaming
        );
        assert_eq!(
            tracker.evaluate(model_a, model_b, None, t0 + Duration::from_secs(5)),
            ModelSwapAction::NeedPoll(model_b)
        );
        assert_eq!(
            tracker.evaluate(
                model_a,
                model_b,
                Some(ModelPoll::Loading),
                t0 + Duration::from_secs(5)
            ),
            ModelSwapAction::Streaming
        );

        // Ready triggers single-frame swap.
        assert_eq!(
            tracker.evaluate(
                model_a,
                model_b,
                Some(ModelPoll::Ready),
                t0 + Duration::from_secs(6)
            ),
            ModelSwapAction::SwapNow {
                from_model: model_a,
                to_model: model_b
            }
        );
    }

    #[test]
    fn stream_timeout_backs_off_then_retries_and_swaps_when_loaded() {
        let mut tracker = ModelSwapTracker::new();
        let t0 = Instant::now();
        let model_a = 0x1111u64;
        let model_b = 0x2222u64;

        assert_eq!(
            tracker.evaluate(model_a, model_b, None, t0),
            ModelSwapAction::NeedPoll(model_b)
        );
        assert_eq!(
            tracker.evaluate(
                model_a,
                model_b,
                Some(ModelPoll::Loading),
                t0 + MODEL_SWAP_TIMEOUT - Duration::from_millis(1)
            ),
            ModelSwapAction::Streaming
        );
        // At 10s, times out and enters backoff (NOT permanently cached as bad).
        let t_timeout = t0 + MODEL_SWAP_TIMEOUT;
        assert_eq!(
            tracker.evaluate(model_a, model_b, Some(ModelPoll::Loading), t_timeout),
            ModelSwapAction::TimedOut {
                target_model: model_b
            }
        );
        assert!(!tracker.is_bad_hash(model_b));
        assert!(tracker.should_log_timeout(model_b));
        assert!(!tracker.should_log_timeout(model_b));

        // During backoff, stays on old copy without hammering REQUEST_MODEL.
        assert_eq!(
            tracker.evaluate(
                model_a,
                model_b,
                None,
                t_timeout + MODEL_SWAP_RETRY_BACKOFF - Duration::from_millis(1)
            ),
            ModelSwapAction::KeepCurrent
        );

        // Once backoff elapses, automatically retries even though desired model stayed model_b.
        let t_retry = t_timeout + MODEL_SWAP_RETRY_BACKOFF;
        assert_eq!(
            tracker.evaluate(model_a, model_b, None, t_retry),
            ModelSwapAction::NeedPoll(model_b)
        );
        assert_eq!(
            tracker.evaluate(model_a, model_b, Some(ModelPoll::Ready), t_retry),
            ModelSwapAction::SwapNow {
                from_model: model_a,
                to_model: model_b
            }
        );
    }

    #[test]
    fn invalid_model_hash_is_cached_and_never_polled_again() {
        let mut tracker = ModelSwapTracker::new();
        let t0 = Instant::now();
        let model_a = 0x1111u64;
        let model_b = 0x2222u64;
        let bad = 0xbad0_0001u64;

        assert_eq!(
            tracker.evaluate(model_a, bad, None, t0),
            ModelSwapAction::NeedPoll(bad)
        );
        assert_eq!(
            tracker.evaluate(model_a, bad, Some(ModelPoll::InvalidModel), t0),
            ModelSwapAction::InvalidModel { target_model: bad }
        );
        assert!(tracker.is_bad_hash(bad));
        assert!(!tracker.mark_invalid(bad));
        assert_eq!(
            tracker.evaluate(model_a, bad, None, t0 + Duration::from_secs(1)),
            ModelSwapAction::KeepCurrent
        );

        // Even after switching to another model and resetting, the bad hash stays cached.
        assert_eq!(
            tracker.evaluate(
                model_a,
                model_b,
                Some(ModelPoll::Ready),
                t0 + Duration::from_secs(2)
            ),
            ModelSwapAction::SwapNow {
                from_model: model_a,
                to_model: model_b
            }
        );
        tracker.reset();
        assert_eq!(
            tracker.evaluate(model_b, bad, None, t0 + Duration::from_secs(3)),
            ModelSwapAction::KeepCurrent
        );
    }

    #[test]
    fn unavailable_model_check_caches_nothing_and_a_later_check_recovers() {
        let cache = Mutex::new(BadModelCache::default());
        let model = 0x5151_0001u64;
        let bad = 0xbad0_0002u64;

        // The call did not run: no answer, nothing cached.
        assert_eq!(
            cached_validity(&cache, model, |_| None),
            ModelValidity::Unavailable
        );
        assert!(!cache.lock().unwrap().contains(model));
        // A later check that runs recovers the model.
        assert_eq!(
            cached_validity(&cache, model, |_| Some(true)),
            ModelValidity::Valid
        );

        // A real "no" is cached and never asked again.
        assert_eq!(
            cached_validity(&cache, bad, |_| Some(false)),
            ModelValidity::Invalid
        );
        assert_eq!(
            cached_validity(&cache, bad, |_| panic!("cached hash asked again")),
            ModelValidity::Invalid
        );
        assert_eq!(cache.lock().unwrap().len(), 1);
    }

    #[test]
    fn unavailable_poll_changes_nothing_and_the_swap_goes_ahead_once_checked() {
        let mut tracker = ModelSwapTracker::new();
        let t0 = Instant::now();
        let model_a = 0x1111u64;
        let model_b = 0x2222u64;

        assert_eq!(
            tracker.evaluate(model_a, model_b, None, t0),
            ModelSwapAction::NeedPoll(model_b)
        );
        assert_eq!(
            tracker.evaluate(model_a, model_b, Some(ModelPoll::Unavailable), t0),
            ModelSwapAction::Unavailable {
                target_model: model_b
            }
        );
        assert!(!tracker.is_bad_hash(model_b));

        // Unavailable for longer than a stream timeout: still not cached, and
        // the stream window only starts with the first real poll.
        let t1 = t0 + MODEL_SWAP_TIMEOUT + Duration::from_secs(1);
        assert_eq!(
            tracker.evaluate(model_a, model_b, None, t1),
            ModelSwapAction::NeedPoll(model_b)
        );
        assert_eq!(
            tracker.evaluate(model_a, model_b, Some(ModelPoll::Unavailable), t1),
            ModelSwapAction::Unavailable {
                target_model: model_b
            }
        );
        assert!(!tracker.is_bad_hash(model_b));

        let t2 = t1 + Duration::from_millis(100);
        assert_eq!(
            tracker.evaluate(model_a, model_b, None, t2),
            ModelSwapAction::NeedPoll(model_b)
        );
        assert_eq!(
            tracker.evaluate(model_a, model_b, Some(ModelPoll::Loading), t2),
            ModelSwapAction::Streaming
        );
        // One failed check mid-stream keeps the window that is already open.
        let t3 = t2 + Duration::from_secs(1);
        assert_eq!(
            tracker.evaluate(model_a, model_b, None, t3),
            ModelSwapAction::NeedPoll(model_b)
        );
        assert_eq!(
            tracker.evaluate(model_a, model_b, Some(ModelPoll::Unavailable), t3),
            ModelSwapAction::Unavailable {
                target_model: model_b
            }
        );
        let t4 = t2 + MODEL_SWAP_TIMEOUT - Duration::from_millis(1);
        assert_eq!(
            tracker.evaluate(model_a, model_b, Some(ModelPoll::Loading), t4),
            ModelSwapAction::Streaming
        );
        assert_eq!(
            tracker.evaluate(model_a, model_b, Some(ModelPoll::Ready), t4),
            ModelSwapAction::SwapNow {
                from_model: model_a,
                to_model: model_b
            }
        );
    }

    #[test]
    fn remote_model_waits_on_an_unavailable_check_and_recovers_when_it_answers() {
        let had = 0xaaaa_0001u64;
        let advertised = 0xbbbb_0002u64;

        // Live copy, check did not run: wait, neither invalid nor the old model.
        assert_eq!(
            remote_model(advertised, Some(had), Some(had), |_| {
                ModelValidity::Unavailable
            }),
            RemoteModel::Wait
        );
        // No copy yet: wait too.
        assert_eq!(
            remote_model(advertised, None, None, |_| ModelValidity::Unavailable),
            RemoteModel::Wait
        );
        // A later check answers: the advertised model is used.
        assert_eq!(
            remote_model(advertised, Some(had), Some(had), |_| ModelValidity::Valid),
            RemoteModel::Use(advertised)
        );
        // Only a real "invalid" keeps the live copy on its model.
        assert_eq!(
            remote_model(advertised, Some(had), Some(had), |_| {
                ModelValidity::Invalid
            }),
            RemoteModel::KeepInvalid { had }
        );
        assert_eq!(
            remote_model(advertised, Some(had), None, |_| ModelValidity::Invalid),
            RemoteModel::Wait
        );
        // Nothing advertised: the known model, without a check.
        assert_eq!(
            remote_model(0, Some(had), Some(had), |_| panic!("no check for 0")),
            RemoteModel::Use(had)
        );
    }

    #[test]
    fn swap_cooldown_rate_limits_flapping_and_survives_reset() {
        let mut tracker = ModelSwapTracker::new();
        let t0 = Instant::now();
        let model_a = 0x100u64;
        let model_b = 0x200u64;

        assert_eq!(
            tracker.evaluate(model_a, model_b, Some(ModelPoll::Ready), t0),
            ModelSwapAction::SwapNow {
                from_model: model_a,
                to_model: model_b
            }
        );
        tracker.arm_cooldown(t0);
        // Resetting transient state after swap completion must NOT clear the cooldown.
        tracker.reset();
        assert!(tracker.in_cooldown(t0 + Duration::from_secs(1)));
        assert_eq!(
            tracker.evaluate(
                model_b,
                model_a,
                None,
                t0 + MODEL_SWAP_COOLDOWN - Duration::from_millis(1)
            ),
            ModelSwapAction::KeepCurrent
        );
        // Once cooldown elapses, the next swap is admitted.
        assert_eq!(
            tracker.evaluate(model_b, model_a, None, t0 + MODEL_SWAP_COOLDOWN),
            ModelSwapAction::NeedPoll(model_a)
        );
    }

    #[test]
    fn switching_target_mid_stream_resets_timeout_window() {
        let mut tracker = ModelSwapTracker::new();
        let t0 = Instant::now();
        let model_a = 0x10u64;
        let model_b = 0x20u64;
        let model_c = 0x30u64;

        assert_eq!(
            tracker.evaluate(model_a, model_b, Some(ModelPoll::Loading), t0),
            ModelSwapAction::Streaming
        );
        let t_switch = t0 + MODEL_SWAP_TIMEOUT - Duration::from_secs(1);
        assert_eq!(
            tracker.evaluate(model_a, model_c, Some(ModelPoll::Loading), t_switch),
            ModelSwapAction::Streaming
        );
        // Past model_b's original deadline, model_c is still within its own window.
        assert_eq!(
            tracker.evaluate(
                model_a,
                model_c,
                Some(ModelPoll::Loading),
                t0 + MODEL_SWAP_TIMEOUT + Duration::from_secs(2)
            ),
            ModelSwapAction::Streaming
        );
        assert_eq!(
            tracker.evaluate(
                model_a,
                model_c,
                Some(ModelPoll::Loading),
                t_switch + MODEL_SWAP_TIMEOUT
            ),
            ModelSwapAction::TimedOut {
                target_model: model_c
            }
        );
    }

    #[test]
    fn pending_swap_never_discards_inflight_request_and_retires_stale_claims() {
        // Stale request not yet bound keeps waiting so the arriving ped can be claimed and retired.
        assert_eq!(
            resolve_pending_outcome(false, true, false, false, false, true),
            PendingOutcome::KeepWaiting
        );
        assert_eq!(
            resolve_pending_outcome(false, false, false, false, false, false),
            PendingOutcome::KeepWaiting
        );
        // Once a stale request binds, the late ped is retired (whether old ped is live or gone).
        assert_eq!(
            resolve_pending_outcome(true, true, false, false, false, false),
            PendingOutcome::RetireStaleClaimed
        );
        assert_eq!(
            resolve_pending_outcome(true, false, false, false, false, false),
            PendingOutcome::RetireStaleClaimed
        );
        // Matching request completes swap with live old ped, or adopts directly if old ped is gone.
        assert_eq!(
            resolve_pending_outcome(true, true, true, false, false, false),
            PendingOutcome::CompleteSwap
        );
        assert_eq!(
            resolve_pending_outcome(true, false, true, false, false, false),
            PendingOutcome::AdoptWithoutOld
        );
        // Timeout with preset retries plain; without plain retry falls back; stale expires cleanly.
        assert_eq!(
            resolve_pending_outcome(false, true, true, false, true, true),
            PendingOutcome::RetryPlain
        );
        assert_eq!(
            resolve_pending_outcome(false, true, true, false, true, false),
            PendingOutcome::FallbackToNormalSpawn
        );
        assert_eq!(
            resolve_pending_outcome(false, true, true, true, false, true),
            PendingOutcome::FallbackToNormalSpawn
        );
        assert_eq!(
            resolve_pending_outcome(false, true, false, false, true, true),
            PendingOutcome::ExpireStale
        );
    }

    #[test]
    fn invalid_advertised_model_clears_look_and_advances_epoch_across_revert() {
        let model_a = 0xaaaa_1111u64;
        let bad_x = 0xdead_beefu64;
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_secs(1);
        let t2 = t0 + Duration::from_secs(2);
        let t3 = t0 + Duration::from_secs(3);
        let t4 = t0 + Duration::from_secs(4);

        let mut epoch = crate::outfit::LookEpoch::default();
        let mut look = None;
        let mut look_variants = Vec::new();
        let mut look_preset = None;

        let items_a = vec![10, 20];
        let vars_a = larp_net::proto::LookVariants {
            knocked_off: vec![],
            whole: false,
            model: model_a,
            pairs: vec![(10, 100)],
            preset: Some(7),
        };
        update_look_for_model(
            &mut epoch,
            model_a,
            model_a,
            false,
            t0,
            Some(t0),
            Some(&items_a),
            Some(&vars_a),
            &mut look,
            &mut look_variants,
            &mut look_preset,
        );
        assert_eq!(look, Some(items_a.clone()));
        assert_eq!(look_variants, vec![(10, 100)]);
        assert_eq!(look_preset, Some(7));

        // Peer switches to invalid/DLC model X and sends X's outfit at t2:
        // kept old rig A must NOT receive X's items, variants, or preset.
        let items_x = vec![99];
        let vars_x = larp_net::proto::LookVariants {
            knocked_off: vec![],
            whole: false,
            model: bad_x,
            pairs: vec![(99, 999)],
            preset: Some(88),
        };
        update_look_for_model(
            &mut epoch,
            bad_x,
            model_a,
            true,
            t1,
            Some(t2),
            Some(&items_x),
            Some(&vars_x),
            &mut look,
            &mut look_variants,
            &mut look_preset,
        );
        assert!(look.is_none());
        assert!(look_variants.is_empty());
        assert!(look_preset.is_none());

        // Peer switches back from invalid X to A at t3 while X's look from t2 is still cached:
        // epoch saw X so X's stale look at t2 is blocked until a fresh look arrives at t4 >= t3.
        update_look_for_model(
            &mut epoch,
            model_a,
            model_a,
            false,
            t3,
            Some(t2),
            Some(&items_x),
            Some(&vars_x),
            &mut look,
            &mut look_variants,
            &mut look_preset,
        );
        assert!(look.is_none());

        update_look_for_model(
            &mut epoch,
            model_a,
            model_a,
            false,
            t3,
            Some(t4),
            Some(&items_a),
            Some(&vars_a),
            &mut look,
            &mut look_variants,
            &mut look_preset,
        );
        assert_eq!(look, Some(items_a));
        assert_eq!(look_variants, vec![(10, 100)]);
        assert_eq!(look_preset, Some(7));
    }

    #[test]
    fn bad_model_cache_is_bounded_and_evicts_oldest() {
        let mut cache = BadModelCache::new(3);
        assert!(!cache.insert(0));
        assert!(cache.insert(1));
        assert!(!cache.insert(1));
        assert!(cache.insert(2));
        assert!(cache.insert(3));
        assert_eq!(cache.len(), 3);
        assert!(cache.insert(4));
        assert_eq!(cache.len(), 3);
        assert!(!cache.contains(1));
        assert!(cache.contains(2) && cache.contains(3) && cache.contains(4));
    }

    #[test]
    fn retire_for_swap_hides_peaceful_ped_and_moves_combat_ped_out_of_view() {
        use larp_mod_api::{
            Api, CommandFn, RawPad, RawRow, ScriptStartFn, TickFn, VERSION, natives as n,
        };
        use std::cell::RefCell;
        use std::ffi::{c_char, c_void};

        #[derive(Default)]
        struct Host {
            in_combat: bool,
            unreadable_combat: bool,
            visible_calls: Vec<bool>,
            teleported_z: Vec<f32>,
            cleared_immediately: bool,
            cleared_gracefully: bool,
        }
        thread_local! {
            static HOST: RefCell<Host> = RefCell::new(Host::default());
        }
        extern "C" fn invoke(hash: u64, args: *const u64, count: u32, out: *mut u64) -> bool {
            HOST.with_borrow_mut(|h| {
                let args = unsafe { std::slice::from_raw_parts(args, count as usize) };
                unsafe { std::ptr::write_bytes(out, 0, 4) };
                match hash {
                    n::PLAYER_PED_ID => unsafe {
                        out.write(100);
                        out.add(1).write(200);
                    },
                    n::DOES_ENTITY_EXIST => unsafe { out.write(1) },
                    n::GET_ENTITY_MODEL => unsafe { out.write(42) },
                    n::IS_PED_IN_ANY_VEHICLE => unsafe { out.write(0) },
                    n::IS_PED_IN_COMBAT if h.unreadable_combat => return false,
                    n::IS_PED_IN_COMBAT | n::IS_PED_IN_MELEE_COMBAT => unsafe {
                        out.write(u64::from(h.in_combat));
                    },
                    n::GET_ENTITY_COORDS => unsafe {
                        out.write(
                            u64::from(10.0f32.to_bits()) | (u64::from(20.0f32.to_bits()) << 32),
                        );
                        out.add(1).write(u64::from(30.0f32.to_bits()));
                    },
                    n::SET_ENTITY_VISIBLE => h.visible_calls.push(args[2] != 0),
                    n::SET_ENTITY_COORDS => h.teleported_z.push(f32::from_bits(args[3] as u32)),
                    n::CLEAR_PED_TASKS_IMMEDIATELY => h.cleared_immediately = true,
                    n::CLEAR_PED_TASKS => h.cleared_gracefully = true,
                    n::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS
                    | n::SET_ENTITY_COLLISION
                    | n::FREEZE_ENTITY_POSITION => {}
                    _ => return false,
                }
                true
            })
        }
        macro_rules! unused {
            ($name:ident($($arg:ident: $ty:ty),*) -> $result:ty) => {
                extern "C" fn $name($($arg: $ty),*) -> $result {
                    unreachable!("unexpected host callback")
                }
            };
        }
        unused!(log(_module: *const c_char, _text: *const c_char) -> ());
        unused!(register(_tick: TickFn, _user: *mut c_void) -> ());
        unused!(key(_key: u32) -> bool);
        unused!(native(_hash: u64) -> bool);
        unused!(ticks() -> u64);
        unused!(command(_name: *const c_char, _command: CommandFn, _user: *mut c_void) -> ());
        unused!(reply(_text: *const c_char) -> ());
        unused!(panel(_surface: u32, _columns: u16, _rows: *const RawRow, _count: u32) -> bool);
        unused!(hide(_surface: u32) -> ());
        unused!(notify(_text: *const c_char, _ms: u32) -> ());
        unused!(toggle(_on: bool) -> ());
        unused!(pad(_out: *mut RawPad) -> bool);
        // release_driver asks for the story mode. A root has no sibling
        // freemode folder, so the fixture cannot read a real active.txt.
        extern "C" fn data() -> *const c_char {
            c"/".as_ptr()
        }
        unused!(seconds() -> f64);
        unused!(script(_filter: ScriptStartFn, _user: *mut c_void) -> ());
        unused!(typed(_out: *mut u32, _max: u32) -> u32);
        static API: Api = Api {
            size: std::mem::size_of::<Api>() as u32,
            version: VERSION,
            log,
            on_tick: register,
            invoke,
            key_pressed: key,
            key_down: key,
            native_exists: native,
            tick_count: ticks,
            on_command: command,
            reply,
            show_panel: panel,
            hide_panel: hide,
            notify,
            capture_input: toggle,
            pad,
            pad_pressed: key,
            data_dir: data,
            on_unload: register,
            seconds,
            on_script_start: script,
            bare_content: toggle,
            want_text: toggle,
            typed,
        };
        let m = Mod::new(&API, "swap-retire-test").unwrap();

        // Peaceful ped is hidden immediately and stopped, never left as a statue.
        let peaceful = Guid {
            low: 901,
            high: 901,
        };
        HOST.with_borrow_mut(|h| {
            *h = Host {
                in_combat: false,
                ..Host::default()
            }
        });
        retire_for_swap(&m, peaceful);
        HOST.with_borrow(|h| {
            assert_eq!(h.visible_calls, vec![false]);
            assert!(h.cleared_immediately);
            assert!(h.teleported_z.is_empty());
        });

        // Combat ped is NOT made invisible (combat-task rule), uses graceful task end,
        // and is moved +200 m above out of view until deletion.
        let combat = Guid {
            low: 902,
            high: 902,
        };
        HOST.with_borrow_mut(|h| {
            *h = Host {
                in_combat: true,
                ..Host::default()
            }
        });
        retire_for_swap(&m, combat);
        HOST.with_borrow(|h| {
            assert!(h.visible_calls.is_empty());
            assert!(h.cleared_gracefully);
            assert!(!h.cleared_immediately);
            assert_eq!(h.teleported_z, vec![230.0]);
        });

        // Re-entry may bind a new body immediately. The exact old binding
        // must already be hidden, but still queued for the normal grace.
        let departing = Guid { low: 903, high: 903 };
        let mut p = Puppet::new();
        let remove = |p: &mut Puppet| crate::puppets::remove_player(&m, u32::MAX, p);
        HOST.with_borrow_mut(|h| *h = Host::default());
        p.ped = Slot::Have { guid: departing, model: 43 };
        remove(&mut p);
        assert!(!retired(departing)); // recycled GUID: wrong full model
        HOST.with_borrow(|h| assert!(h.visible_calls.is_empty()));
        p.ped = Slot::Have { guid: departing, model: 42 };
        remove(&mut p);
        assert!(retired(departing));
        HOST.with_borrow(|h| assert_eq!(h.visible_calls, vec![false]));

        // Recovery must not clear tasks immediately or move a limp body.
        let recovering = Guid { low: 904, high: 904 };
        HOST.with_borrow_mut(|h| *h = Host::default());
        crate::puppets::retire_ped(&m, recovering, false, crate::puppets::PedExit::Player);
        HOST.with_borrow(|h| {
            assert_eq!(h.visible_calls, vec![false]);
            assert!(h.cleared_gracefully && !h.cleared_immediately);
            assert!(h.teleported_z.is_empty());
        });
        let unknown = Guid { low: 905, high: 905 };
        HOST.with_borrow_mut(|h| *h = Host { unreadable_combat: true, ..Host::default() });
        p.ped = Slot::Have { guid: unknown, model: 42 };
        remove(&mut p);
        HOST.with_borrow(|h| {
            assert!(h.visible_calls.is_empty() && h.teleported_z.is_empty());
            assert!(h.cleared_gracefully && !h.cleared_immediately);
        });

        // Clean up global RETIRED test entries.
        crate::puppets::RETIRED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(g, ..)| ![peaceful, combat, departing, recovering, unknown].contains(g));
    }
}
