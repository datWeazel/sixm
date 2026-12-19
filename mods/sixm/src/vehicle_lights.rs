// Portions ported from GotTwoApples (https://github.com/TideOPL/GotTwoApples),
// crates/gottwoapples-game/src/vehicle/{read,apply}.rs and mp/src/sync/vehicles.rs,
// by TideOPL, GPL-3.0-or-later.

//! Vehicle lighting, indicators/hazards, emergency siren levels (`0..=5`), horn
//! relay, and post-exit grace for doors and lights.
//!
//! The driver's game reads live channel state (stabilising nighttime `AUTO`
//! headlight wipes) and sends [`larp_net::VehicleLights`] alongside
//! [`larp_net::PlayerState`]; receivers apply changes with periodic readback
//! reconciliation and priority-4 channel locks so game AI and steering
//! auto-cancel do not overwrite remote state.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use larp_mod_api::{Args, Guid, Mod, natives as n};
use larp_net::{MAX_SIREN_LEVEL, VehicleLights, light_flags};

// ---------------------------------------------------------------------------
// Verified 1.0.2.1 native hashes (`crates/larp-mod-api/natives/catalog.tsv`)
// ---------------------------------------------------------------------------

/// `int VEHICLE::_GET_HEADLIGHT_STATE(Vehicle)` (handler `0x4a83380` -> `0x4ab2360`).
/// Returns `CVehicleLightsComponent + 0x60 & 7` (`0=auto, 1=off, 2=on, 3=special`).
const GET_HEADLIGHT_STATE: u64 = 0x869C_1F48_18C6_90F1;
/// `bool VEHICLE::_GET_LIGHTS_STATE(Vehicle, Hash light_hash)` (handler `0x4a83f70` -> `0x4ab14c0`).
/// Lock-free query of live light channel bit in `CVehicleLightsComponent + 0x20`.
const GET_LIGHTS_STATE: u64 = 0x67AB_7A08_3869_3A63;
/// `void VEHICLE::_SET_HEADLIGHT_STATE_OF_VEHICLE(Vehicle, int mode, int delay_mode, int delay_ms)`
/// (handler `0x4a8fb40` -> `0x5e8b870`: `2=on, 1=off`, stops auto-headlights on copies).
const SET_HEADLIGHT_STATE_OF_VEHICLE: u64 = 0x4F5D_183C_846C_FE99;
/// `void VEHICLE::_SET_LIGHTS_STATE(Vehicle, Hash light_hash, bool on, int delay_mode, int delay_ms)`
/// (handler `0x4a90310` -> `0x4aa1640`: sets & priority-4 locks a channel in `comp + 0x28`).
const SET_LIGHTS_STATE: u64 = 0x322D_BCF7_D628_E999;
/// `void VEHICLE::SET_VEHICLE_FULLBEAM(Vehicle, bool on)` (handler `0x4a93480` -> `0x4a9d610`).
/// Fallback when [`SET_LIGHTS_STATE`] is unavailable.
const SET_VEHICLE_FULLBEAM: u64 = 0x9408_EC23_8C9C_66B2;
/// `void VEHICLE::SET_VEHICLE_BRAKE_LIGHTS(Vehicle, bool on)` (handler `0x4a92030` -> `0x5a17bc0`).
const SET_VEHICLE_BRAKE_LIGHTS: u64 = 0x50DA_6AD7_E069_1AF6;
/// `void VEHICLE::SET_VEHICLE_INDICATOR_LIGHTS(Vehicle, int is_left, bool on)`
/// (handler `0x4a938a0` -> `0x4a9d340`: `1=left, 0=right`). Fallback when [`SET_LIGHTS_STATE`] is absent.
const SET_VEHICLE_INDICATOR_LIGHTS: u64 = 0x1561_A233_A564_614A;
/// `bool VEHICLE::IS_VEHICLE_SIREN_ON(Vehicle)` (handler `0x4a8a7e0` -> `0x4aa6e70`).
const IS_VEHICLE_SIREN_ON: u64 = 0x2BD8_340A_7E06_12F6;
/// `void VEHICLE::_SET_EMERGENCY_VEHICLE_SIREN_STATE(Vehicle, int state, int delay_mode, int delay_ms)`
/// (handler `0x4a8f360` -> `0x4aa26a0`: sets siren level `0..=5` in `comp + 0x60` bits `3..=5`).
const SET_EMERGENCY_VEHICLE_SIREN_STATE: u64 = 0x23E8_2748_BCEE_97B8;
/// `void VEHICLE::SET_VEHICLE_SIREN(Vehicle, bool on)` (handler `0x4a94660` -> `0x4a9c510`).
const SET_VEHICLE_SIREN: u64 = 0xBF8D_B170_0AE9_3DC1;
/// `bool PED::_IS_PED_PRESSING_HORN(Ped)` (handler `0x4bd1390` -> `0x4be7370`: control `0xC5` 250 ms window).
const IS_PED_PRESSING_HORN: u64 = 0x379E_C409_C764_E2E7;
/// `void VEHICLE::_PLAY_VEHICLE_HORN_FOR_DURATION(Vehicle, int duration_ms)` (handler `0x4a8c540` -> `0x4aa5940`).
const PLAY_VEHICLE_HORN_FOR_DURATION: u64 = 0x7301_8455_AC00_2583;
/// `void VEHICLE::_STOP_VEHICLE_HORN(Vehicle)` (handler `0x4a95a40` -> `0x4a9a770`).
const STOP_VEHICLE_HORN: u64 = 0xF11E_7CCD_193A_47CC;

// ---------------------------------------------------------------------------
// Verified 1.0.2.1 light-channel JOAAT hashes (`CVehicleLightsComponent`)
// ---------------------------------------------------------------------------

/// Headlights / low-beam channel hash (`0x06700B88`).
pub const LIGHT_HASH_HEADLIGHTS: u32 = 0xC6A2_C4F2;
/// High-beams / fullbeam channel hash (`0x06700B8C`).
pub const LIGHT_HASH_HIGH_BEAMS: u32 = 0xE3A0_BAC9;
/// Daytime running / parking lights channel hash (`0x066CEA34`).
pub const LIGHT_HASH_DRL: u32 = 0x3EDD_8F5C;
/// Left turn-signal indicator channel hash (`0x06700B84`).
pub const LIGHT_HASH_INDICATOR_LEFT: u32 = 0xE91D_4563;
/// Right turn-signal indicator channel hash (`0x066CEA30`).
pub const LIGHT_HASH_INDICATOR_RIGHT: u32 = 0xF9C8_D7FC;
/// Hazard lights (both sides flashing) channel hash (`0x06700B80`, mutually exclusive with L/R).
pub const LIGHT_HASH_HAZARD: u32 = 0x4549_7C0D;
/// Brake lights channel hash (`0x06700B7C`).
pub const LIGHT_HASH_BRAKE_LIGHTS: u32 = 0x6D5B_C0DC;

/// Bits `3..=5` of `CVehicleLightsComponent + 0x60`: emergency siren level (`0..=5`).
pub const VEH_SIREN_BITS: u8 = 0x38;
/// Bit 6 (`0x40`) of `CVehicleLightsComponent + 0x60`: light-dirty flush flag (NOT a player toggle).
pub const VEH_LIGHT_DIRTY_BIT: u8 = 0x40;
/// Bitmask for the 6 standard vehicle doors (`0..=5`: front left, rear left, front right, rear right, hood, boot, as this game numbers them).
pub const STANDARD_DOORS_MASK: u8 = (1 << crate::world::DOORS) - 1;

// ---------------------------------------------------------------------------
// Timing constants
// ---------------------------------------------------------------------------

/// Hold duration suppressing brief `mask20 == 0` wipes while the local car remains in `AUTO`
/// (`mode == 0`) at night without affecting instant manual toggle (`mode == 1 / 2`) latency.
pub const AUTO_LIGHTS_DROP_HOLD: Duration = Duration::from_millis(600);
/// Periodic readback interval (ms) to check if AI/auto-light logic reset copy lights/indicators.
pub const STATUS_HOLD_CHECK_MS: f64 = 250.0;
/// Horn slice duration passed to `VEHICLE::_PLAY_VEHICLE_HORN_FOR_DURATION`.
pub const HORN_SLICE_MS: i32 = 300;
/// Minimum interval (ms) between repeated horn slices while held.
pub const HORN_REPEAT_MS: f64 = 250.0;
/// Poll interval for the last-driven parked vehicle during post-exit grace (~10 Hz).
pub const POST_EXIT_POLL_INTERVAL: Duration = Duration::from_millis(100);
/// Low-rate transmit cadence during post-exit grace (~4 Hz; door/lights changes send immediately).
pub const POST_EXIT_SEND_INTERVAL: Duration = Duration::from_millis(250);
/// How long all standard doors (`0..=5`) must remain shut and lights/engine steady before
/// post-exit grace finishes.
pub const POST_EXIT_CLOSED_STEADY: Duration = Duration::from_secs(2);
/// Hard upper bound for post-exit grace (prevents indefinite sending if a door stays open/broken).
pub const POST_EXIT_MAX_DURATION: Duration = Duration::from_secs(15);

/// Light flags tracked for post-exit settle detection (excludes driver-held brake/horn).
pub const POST_EXIT_LIGHTS_MASK: u8 = light_flags::HEADLIGHTS
    | light_flags::HIGH_BEAMS
    | light_flags::INDICATOR_LEFT
    | light_flags::INDICATOR_RIGHT
    | light_flags::SIREN;

// ---------------------------------------------------------------------------
// Exact-build guarded read of `CVehicleLightsComponent` (`0x04E9_DBE0`)
// ---------------------------------------------------------------------------
//
// Confidence notes (the game, Xbox Series 1.0.2.1, PE stamp `0x6af7_83d4`,
// `SizeOfImage 0x0b06_d000`):
// - `RESOLVE` (`0x00D3_5050`): high — verified in `paint_factory.rs` and by
//   every vehicle native (`*const Guid -> CVehicle*`).
// - `GET_LIGHTS_COMP` (`0x04E9_DBE0`): high for offsets `+0x60` (bits 0..=2
//   headlight mode, bits 3..=5 siren level 0..=5, bit 6 dirty flag) and `+0x6C`
//   (streamed light-entry count), verified statically from `IS_VEHICLE_SIREN_ON`
//   (`0x04AA6E70`), `_GET_HEADLIGHT_STATE` (`0x04AB2360`), and live in
//   GotTwoApples. Guarded by exact PE build stamp + vehicle ECS kind-check entry
//   bytes (`mov eax, ecx; and eax, 0x3e0000; cmp eax, ...`); if any check fails
//   at runtime, callers automatically fall back to pure natives
//   (`_GET_HEADLIGHT_STATE` and `IS_VEHICLE_SIREN_ON`).

#[cfg_attr(test, allow(dead_code))]
const PE_TIMESTAMP_1021: u32 = 0x6AF7_83D4;
#[cfg_attr(test, allow(dead_code))]
const PE_IMAGE_SIZE_1021: u32 = 0x0B06_D000;
#[cfg_attr(test, allow(dead_code))]
const RESOLVE_VEH: usize = 0x00D3_5050;
#[cfg_attr(test, allow(dead_code))]
const RESOLVE_VEH_BYTES: [u8; 8] = [0x56, 0x48, 0x83, 0xEC, 0x20, 0xE8, 0x76, 0x22];
#[cfg_attr(test, allow(dead_code))]
const GET_LIGHTS_COMP: usize = 0x04E9_DBE0;
#[cfg_attr(test, allow(dead_code))]
const GET_LIGHTS_COMP_BYTES: [u8; 8] = [0x89, 0xC8, 0x25, 0x00, 0x00, 0x3E, 0x00, 0x3D];
#[cfg_attr(test, allow(dead_code))]
const OFF_ENTITY_TYPE: usize = 0x30;
#[cfg_attr(test, allow(dead_code))]
const OFF_ENTITY_ID: usize = 0x9C;
#[cfg_attr(test, allow(dead_code))]
const OFF_VEH_LIGHT_STATE: usize = 0x60;
#[cfg_attr(test, allow(dead_code))]
const OFF_VEH_LIGHTS_ENTRY_COUNT: usize = 0x6C;

#[cfg_attr(test, allow(dead_code))]
#[repr(C, align(16))]
struct GuidWords([u64; 2]);

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn ReadProcessMemory(
        process: isize,
        at: *const u8,
        to: *mut u8,
        size: usize,
        got: *mut usize,
    ) -> i32;
}

#[cfg(windows)]
#[cfg_attr(test, allow(dead_code))]
fn read_bytes<const N: usize>(at: usize) -> Option<[u8; N]> {
    if at < 0x10000 || at.checked_add(N).is_none() {
        return None;
    }
    let mut out = [0u8; N];
    let mut got = 0;
    // SAFETY: reads only our own process via ReadProcessMemory so unmapped pages return 0.
    let ok = unsafe { ReadProcessMemory(-1, at as *const u8, out.as_mut_ptr(), N, &mut got) };
    (ok != 0 && got == N).then_some(out)
}

#[cfg(not(windows))]
#[cfg_attr(test, allow(dead_code))]
fn read_bytes<const N: usize>(_at: usize) -> Option<[u8; N]> {
    None
}

#[cfg_attr(test, allow(dead_code))]
fn lights_comp_supported(base: usize) -> bool {
    let Some(pe) = base
        .checked_add(0x3C)
        .and_then(read_bytes::<4>)
        .map(u32::from_le_bytes)
        .filter(|off| *off <= 0x300)
        .and_then(|off| base.checked_add(off as usize))
    else {
        return false;
    };
    if read_bytes::<2>(base) != Some(*b"MZ")
        || read_bytes::<4>(pe) != Some(*b"PE\0\0")
        || read_bytes::<4>(pe + 8) != Some(PE_TIMESTAMP_1021.to_le_bytes())
        || read_bytes::<4>(pe + 80) != Some(PE_IMAGE_SIZE_1021.to_le_bytes())
    {
        return false;
    }
    base.checked_add(RESOLVE_VEH).and_then(read_bytes::<8>) == Some(RESOLVE_VEH_BYTES)
        && base.checked_add(GET_LIGHTS_COMP).and_then(read_bytes::<8>)
            == Some(GET_LIGHTS_COMP_BYTES)
}

/// Reads `(state_byte at +0x60, entry_count at +0x6C)` from `CVehicleLightsComponent`
/// (`0x04E9_DBE0`) under the title's native lock. Returns `None` on any unknown build,
/// mismatched entry bytes, or missing component so callers fall back cleanly to natives.
#[cfg(not(test))]
fn read_lights_component(veh: Guid) -> Option<(u8, u32)> {
    if !veh.is_some() {
        return None;
    }
    let words = GuidWords([veh.low, veh.high]);
    crate::pool::with_native_lock(|base| {
        if !lights_comp_supported(base) {
            return None;
        }
        // SAFETY: exact PE stamp and entry bytes for both functions verified above;
        // runs under the native lock with every memory read checked via ReadProcessMemory.
        unsafe {
            let resolve: extern "system" fn(*const GuidWords) -> usize =
                std::mem::transmute(base.checked_add(RESOLVE_VEH)?);
            let get_comp: extern "system" fn(u32) -> usize =
                std::mem::transmute(base.checked_add(GET_LIGHTS_COMP)?);
            let entity = resolve(&words);
            if entity < 0x10000 || read_bytes::<1>(entity.checked_add(OFF_ENTITY_TYPE)?)? != [2] {
                return None;
            }
            let entity_id = u32::from_le_bytes(read_bytes(entity.checked_add(OFF_ENTITY_ID)?)?);
            let comp = get_comp(entity_id);
            if comp < 0x10000 {
                return None;
            }
            let state_byte = read_bytes::<1>(comp.checked_add(OFF_VEH_LIGHT_STATE)?)?[0];
            let entry_count =
                u32::from_le_bytes(read_bytes(comp.checked_add(OFF_VEH_LIGHTS_ENTRY_COUNT)?)?);
            Some((state_byte, entry_count))
        }
    })
    .flatten()
}

/// Unit tests run outside the game process: never scan the test runner's address space
/// via `pool::title()`, exercising the pure-native fallback path instead.
#[cfg(test)]
fn read_lights_component(_veh: Guid) -> Option<(u8, u32)> {
    None
}

// ---------------------------------------------------------------------------
// Pure decoders and data structures
// ---------------------------------------------------------------------------

/// Unified 4-state turn-signal / hazard indicator mode matching both the game's three
/// mutually-exclusive light channels (`INDICATOR_LEFT`, `INDICATOR_RIGHT`, `HAZARD`) and
/// the 2-bit wire encoding (`light_flags::INDICATOR_LEFT | light_flags::INDICATOR_RIGHT`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum IndicatorMode {
    #[default]
    Off,
    Left,
    Right,
    Hazard,
}

impl IndicatorMode {
    /// Decodes `IndicatorMode` from wire [`light_flags`] bits (`LEFT && RIGHT` => `Hazard`).
    #[inline]
    pub const fn from_flags(flags: u8) -> Self {
        Self::from_left_right(
            (flags & light_flags::INDICATOR_LEFT) != 0,
            (flags & light_flags::INDICATOR_RIGHT) != 0,
        )
    }

    /// Decodes `IndicatorMode` from `(left, right)` wire booleans.
    #[inline]
    pub const fn from_left_right(left: bool, right: bool) -> Self {
        match (left, right) {
            (false, false) => Self::Off,
            (true, false) => Self::Left,
            (false, true) => Self::Right,
            (true, true) => Self::Hazard,
        }
    }

    /// Encodes `IndicatorMode` into `(light_flags::INDICATOR_LEFT, light_flags::INDICATOR_RIGHT)`.
    #[inline]
    pub const fn to_left_right(self) -> (bool, bool) {
        match self {
            Self::Off => (false, false),
            Self::Left => (true, false),
            Self::Right => (false, true),
            Self::Hazard => (true, true),
        }
    }
}

/// Explanation of why [`decode_headlights_with_reason`] produced its `(headlights, high_beams)`
/// result.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LightsDecodeReason {
    LiveHighBeam,
    LiveLowBeam,
    AutoHighBeam,
    AutoLowBeam,
    AutoDayDrl,
    AutoOff,
    ModeOnStreaming,
    ModeOnFallback,
    ModeOff,
    ModeOffDirty,
    ModeSpecial,
    LiveOff,
    #[default]
    Unavailable,
}

/// Raw light channels read from `VEHICLE::_GET_LIGHTS_STATE` and `CVehicleLightsComponent`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VehicleLightsRaw {
    pub state_byte: Option<u8>,
    pub low_beam: Option<bool>,
    pub high_beam: Option<bool>,
    pub drl: Option<bool>,
    pub brake_light: Option<bool>,
    pub indicator_left: Option<bool>,
    pub indicator_right: Option<bool>,
    pub hazard: Option<bool>,
    pub entry_count: Option<u32>,
}

impl VehicleLightsRaw {
    /// Headlight switch mode (`comp + 0x60 & 0x07`), if readable.
    #[inline]
    pub const fn switch_mode(&self) -> Option<u8> {
        match self.state_byte {
            Some(b) => Some(b & 0x07),
            None => None,
        }
    }

    /// Returns `true` when light entries have finished streaming (`entry_count != Some(0)`).
    #[inline]
    pub const fn entries_ready(&self) -> bool {
        !matches!(self.entry_count, Some(0))
    }

    /// Decodes `(headlights_on, high_beams_on, reason)`.
    #[inline]
    pub const fn decode_with_reason(&self) -> (Option<bool>, Option<bool>, LightsDecodeReason) {
        decode_headlights_with_reason(
            self.low_beam,
            self.high_beam,
            self.drl,
            self.state_byte,
            self.entry_count,
        )
    }

    /// Decodes `(headlights_on, high_beams_on)`.
    #[inline]
    pub const fn decode(&self) -> (Option<bool>, Option<bool>) {
        let (hl, hb, _) = self.decode_with_reason();
        (hl, hb)
    }

    /// Decodes live indicator/hazard mode from `indicator_left`, `indicator_right`, and `hazard`.
    #[inline]
    pub const fn decode_indicators(&self) -> Option<IndicatorMode> {
        decode_indicators(self.indicator_left, self.indicator_right, self.hazard)
    }
}

/// Decodes `(headlights_on, high_beams_on, reason)` from live `VEHICLE::_GET_LIGHTS_STATE`
/// channel bits combined with `CVehicleLightsComponent + 0x60` and streamed entry count (`+0x6C`).
///
/// Verified `comp + 0x60` bit layout:
/// - bits `0..=2` (`& 0x07`): switch mode (`0=AUTO`, `1=OFF`, `2=ON`, `3=special/parking`)
/// - bits `3..=5` (`& 0x38`): siren state (`0..=5`)
/// - bit `6` (`0x40`): light-dirty flush flag — NEVER a player headlight toggle
/// - bit `7` (`0x80`): stream-in init flag
#[inline]
pub const fn decode_headlights_with_reason(
    low_beam: Option<bool>,
    high_beam: Option<bool>,
    drl: Option<bool>,
    state_byte: Option<u8>,
    entry_count: Option<u32>,
) -> (Option<bool>, Option<bool>, LightsDecodeReason) {
    let mode = match state_byte {
        Some(b) => Some(b & 0x07),
        None => None,
    };
    let dirty = match state_byte {
        Some(b) => (b & VEH_LIGHT_DIRTY_BIT) != 0,
        None => false,
    };

    if low_beam.is_some() || high_beam.is_some() {
        let hb = matches!(high_beam, Some(true));
        let lb = matches!(low_beam, Some(true));
        if hb {
            let reason = if matches!(mode, Some(0)) {
                LightsDecodeReason::AutoHighBeam
            } else {
                LightsDecodeReason::LiveHighBeam
            };
            return (Some(true), Some(true), reason);
        }
        // A high beam that did not read stays unknown, as for the indicators:
        // taking it as "off" would count as a fresh read and bypass the hold.
        let high_known_off = match high_beam {
            Some(false) => Some(false),
            _ => None,
        };
        if lb {
            let reason = if matches!(mode, Some(0)) {
                LightsDecodeReason::AutoLowBeam
            } else {
                LightsDecodeReason::LiveLowBeam
            };
            return (Some(true), high_known_off, reason);
        }
        if matches!(entry_count, Some(0)) && matches!(mode, Some(2)) {
            return (Some(true), high_known_off, LightsDecodeReason::ModeOnStreaming);
        }
        let reason = match mode {
            Some(0) => {
                if matches!(drl, Some(true)) {
                    LightsDecodeReason::AutoDayDrl
                } else {
                    LightsDecodeReason::AutoOff
                }
            }
            Some(1) => {
                if dirty {
                    LightsDecodeReason::ModeOffDirty
                } else {
                    LightsDecodeReason::ModeOff
                }
            }
            Some(3) => LightsDecodeReason::ModeSpecial,
            _ => LightsDecodeReason::LiveOff,
        };
        return (Some(false), Some(false), reason);
    }

    match mode {
        Some(2) => (Some(true), Some(false), LightsDecodeReason::ModeOnFallback),
        Some(1) => (
            Some(false),
            Some(false),
            if dirty {
                LightsDecodeReason::ModeOffDirty
            } else {
                LightsDecodeReason::ModeOff
            },
        ),
        Some(0) => (
            Some(false),
            Some(false),
            if matches!(drl, Some(true)) {
                LightsDecodeReason::AutoDayDrl
            } else {
                LightsDecodeReason::AutoOff
            },
        ),
        Some(3) => (Some(false), Some(false), LightsDecodeReason::ModeSpecial),
        Some(_) => (Some(false), Some(false), LightsDecodeReason::LiveOff),
        None => (None, None, LightsDecodeReason::Unavailable),
    }
}

/// Decodes `(headlights_on, high_beams_on)` using [`decode_headlights_with_reason`].
#[inline]
pub const fn decode_headlights(
    low_beam: Option<bool>,
    high_beam: Option<bool>,
    headlight_mode: Option<u8>,
) -> (Option<bool>, Option<bool>) {
    let (hl, hb, _) =
        decode_headlights_with_reason(low_beam, high_beam, None, headlight_mode, None);
    (hl, hb)
}

/// Decodes the unified 4-state [`IndicatorMode`] from the three mutually-exclusive
/// `CVehicleLightsComponent` channels. Returns `None` (unknown) unless the channels
/// read settle it: an unread channel is never taken as "off".
#[inline]
pub const fn decode_indicators(
    indicator_left: Option<bool>,
    indicator_right: Option<bool>,
    hazard: Option<bool>,
) -> Option<IndicatorMode> {
    match (indicator_left, indicator_right, hazard) {
        (_, _, Some(true)) | (Some(true), Some(true), _) => Some(IndicatorMode::Hazard),
        (Some(left), Some(right), Some(false)) => Some(IndicatorMode::from_left_right(left, right)),
        _ => None,
    }
}

/// Decodes the emergency siren state (`0..=5`) from `CVehicleLightsComponent + 0x60`
/// bits `3..=5`. Values `6` and `7` (never written by the game) return `0`.
#[inline]
pub const fn siren_state_of(state_byte: u8) -> u8 {
    let s = (state_byte & VEH_SIREN_BITS) >> 3;
    if s > MAX_SIREN_LEVEL { 0 } else { s }
}

// ---------------------------------------------------------------------------
// Sender-side headlight stabilizer against nighttime `AUTO` wipes
// ---------------------------------------------------------------------------

/// Maximum per-vehicle entries retained in [`LocalLightsStabilizer`] before stale entries
/// are pruned (explicit [`forget_vehicle`] calls normally remove retired cars immediately).
const STABILIZER_MAX_VEHICLES: usize = 128;
/// Age after which an unsampled vehicle entry is considered stale when pruning.
const STABILIZER_STALE_AFTER: Duration = Duration::from_secs(60);

#[inline]
const fn guid_key(g: Guid) -> (u64, u64) {
    (g.low, g.high)
}

#[derive(Clone, Copy, Debug)]
struct VehicleStabilizer {
    last_lights: bool,
    last_high: bool,
    auto_drop_since: Option<Instant>,
    last_seen: Instant,
}

/// Stabilizes sender-side `(lights, high_beams)` in `AUTO` mode (`mode == 0`) against brief
/// transient `mask20 == 0` drops at night, while passing every manual switch transition
/// (`mode == 1` OFF, `mode == 2` ON, high-beam toggle) through with zero delay.
///
/// Keyed per vehicle so sampling an owned parked car cannot reset the driven car's hold.
#[derive(Clone, Debug, Default)]
pub struct LocalLightsStabilizer {
    by_vehicle: BTreeMap<(u64, u64), VehicleStabilizer>,
}

impl LocalLightsStabilizer {
    pub const fn new() -> Self {
        Self {
            by_vehicle: BTreeMap::new(),
        }
    }

    pub fn reset(&mut self) {
        self.by_vehicle.clear();
    }

    /// Drops stabilization state for a retired or removed vehicle.
    pub fn forget(&mut self, vehicle: Guid) -> bool {
        self.by_vehicle.remove(&guid_key(vehicle)).is_some()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.by_vehicle.len()
    }

    /// [`Self::step`] with a high beam that may not have read: the headlights
    /// are stabilized as usual, and an unread high beam stays `None` while
    /// they are on (its last value is left for the hold to keep).
    pub fn step_partial(
        &mut self,
        vehicle: Guid,
        raw: VehicleLightsRaw,
        raw_lights: bool,
        raw_high: Option<bool>,
        now: Instant,
    ) -> (bool, Option<bool>) {
        let high = raw_high.unwrap_or_else(|| {
            self.by_vehicle
                .get(&guid_key(vehicle))
                .is_some_and(|st| st.last_high)
        });
        let (lights, high) = self.step(vehicle, raw, raw_lights, high, now);
        (lights, if raw_high.is_some() || !lights { Some(high) } else { None })
    }

    pub fn step(
        &mut self,
        vehicle: Guid,
        raw: VehicleLightsRaw,
        raw_lights: bool,
        raw_high: bool,
        now: Instant,
    ) -> (bool, bool) {
        let key = guid_key(vehicle);
        let Some(st) = self.by_vehicle.get_mut(&key) else {
            if self.by_vehicle.len() >= STABILIZER_MAX_VEHICLES {
                self.by_vehicle
                    .retain(|_, v| now.saturating_duration_since(v.last_seen) < STABILIZER_STALE_AFTER);
                if self.by_vehicle.len() >= STABILIZER_MAX_VEHICLES
                    && let Some(oldest) = self
                        .by_vehicle
                        .iter()
                        .min_by_key(|(_, v)| v.last_seen)
                        .map(|(k, _)| *k)
                {
                    self.by_vehicle.remove(&oldest);
                }
            }
            self.by_vehicle.insert(
                key,
                VehicleStabilizer {
                    last_lights: raw_lights,
                    last_high: raw_high,
                    auto_drop_since: None,
                    last_seen: now,
                },
            );
            return (raw_lights, raw_high);
        };

        st.last_seen = now;

        if raw_lights {
            st.last_lights = true;
            st.last_high = raw_high;
            st.auto_drop_since = None;
            return (true, raw_high);
        }

        // Only hold across a brief drop when still in AUTO mode (`mode == 0`) with DRL off
        // (i.e. `mask20 == 0` wipe at night); explicit manual OFF (`mode == 1`), special
        // (`mode == 3`), or daytime DRL (`drl == Some(true)`) drop immediately with 0 ms latency.
        if st.last_lights && raw.switch_mode() == Some(0) && raw.drl != Some(true) {
            let since = *st.auto_drop_since.get_or_insert(now);
            if now.saturating_duration_since(since) < AUTO_LIGHTS_DROP_HOLD {
                return (true, st.last_high);
            }
        }

        st.last_lights = false;
        st.last_high = false;
        st.auto_drop_since = None;
        (false, false)
    }
}

static LOCAL_STABILIZER: Mutex<LocalLightsStabilizer> = Mutex::new(LocalLightsStabilizer::new());

/// Resets sender-side stabilization state (e.g. on disconnect).
pub(crate) fn reset_local() {
    LOCAL_STABILIZER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .reset();
}

/// Drops sender-side stabilization state for a retired or deleted vehicle handle.
pub(crate) fn forget_vehicle(veh: Guid) {
    LOCAL_STABILIZER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .forget(veh);
}

// ---------------------------------------------------------------------------
// Receiver-side discrete status trackers
// ---------------------------------------------------------------------------

/// Edge-triggered boolean state tracker (only applies when value changes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Edge {
    applied: Option<bool>,
}

impl Edge {
    pub fn step(&mut self, want: bool) -> Option<bool> {
        if self.applied == Some(want) {
            return None;
        }
        self.applied = Some(want);
        Some(want)
    }
}

/// Edge-triggered boolean applier with periodic uncapped hold readback (re-applies ONLY
/// when live readback disagrees so copies hold the sender's state indefinitely without
/// hammering natives every frame).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ReassertEdge {
    applied: Option<bool>,
    last_check_ms: f64,
}

impl ReassertEdge {
    #[inline]
    pub fn needs_hold_readback(&self, want: bool, now_ms: f64, check_interval_ms: f64) -> bool {
        self.applied == Some(want) && (now_ms - self.last_check_ms) >= check_interval_ms
    }

    pub fn step_hold(
        &mut self,
        want: bool,
        live: Option<bool>,
        now_ms: f64,
        check_interval_ms: f64,
    ) -> Option<bool> {
        if self.applied != Some(want) {
            self.applied = Some(want);
            self.last_check_ms = now_ms;
            return Some(want);
        }
        if (now_ms - self.last_check_ms) < check_interval_ms {
            return None;
        }
        self.last_check_ms = now_ms;
        match live {
            Some(cur) if cur == want => None,
            Some(_) => Some(want),
            None => None,
        }
    }
}

/// Unified 4-state indicator / hazard tracker (`Off | Left | Right | Hazard`) with
/// edge-triggered apply and uncapped periodic readback hold (re-applies ONLY when live
/// readback differs from `want`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct IndicatorApply {
    applied: Option<IndicatorMode>,
    last_check_ms: f64,
}

impl IndicatorApply {
    #[inline]
    pub fn needs_readback(&self, want: IndicatorMode, now_ms: f64) -> bool {
        self.applied == Some(want) && (now_ms - self.last_check_ms) >= STATUS_HOLD_CHECK_MS
    }

    pub fn step(
        &mut self,
        want: IndicatorMode,
        live: Option<IndicatorMode>,
        now_ms: f64,
    ) -> Option<IndicatorMode> {
        match self.applied {
            None => {
                self.applied = Some(want);
                self.last_check_ms = now_ms;
                (want != IndicatorMode::Off).then_some(want)
            }
            Some(prev) if prev != want => {
                self.applied = Some(want);
                self.last_check_ms = now_ms;
                Some(want)
            }
            Some(_) => {
                if (now_ms - self.last_check_ms) < STATUS_HOLD_CHECK_MS {
                    return None;
                }
                self.last_check_ms = now_ms;
                match live {
                    Some(cur) if cur != want => Some(want),
                    _ => None,
                }
            }
        }
    }
}

/// Horn action for this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HornAction {
    #[default]
    None,
    Play(i32),
    Stop,
}

/// Repeats short 300 ms horn slices while held and stops cleanly when released.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HornRelay {
    on: bool,
    last_play_ms: Option<f64>,
}

impl HornRelay {
    pub fn is_on(&self) -> bool {
        self.on
    }

    pub fn step(&mut self, held: bool, now_ms: f64) -> HornAction {
        if held {
            if !self.on
                || self
                    .last_play_ms
                    .is_none_or(|t| now_ms - t >= HORN_REPEAT_MS)
            {
                self.on = true;
                self.last_play_ms = Some(now_ms);
                return HornAction::Play(HORN_SLICE_MS);
            }
            HornAction::None
        } else if self.on {
            self.on = false;
            self.last_play_ms = None;
            HornAction::Stop
        } else {
            HornAction::None
        }
    }
}

/// Live siren readback: exact `0..=5` level from `CVehicleLightsComponent + 0x60` when
/// available, or boolean active/inactive fallback from `VEHICLE::IS_VEHICLE_SIREN_ON`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SirenReadback {
    /// Exact emergency siren level (`0..=5`) read from `CVehicleLightsComponent`.
    Exact(u8),
    /// Boolean active fallback (`IS_VEHICLE_SIREN_ON`): distinguishes `0` vs `> 0` only.
    Active(bool),
}

impl SirenReadback {
    /// Whether this readback confirms `expected` (`0..=5`).
    #[inline]
    pub const fn matches(self, expected: u8) -> bool {
        match self {
            Self::Exact(got) => got == expected,
            Self::Active(on) => on == (expected != 0),
        }
    }

    /// Converts to a `0..=5` level for wire encoding (`Active(true)` -> `1`).
    #[inline]
    pub const fn level(self) -> u8 {
        match self {
            Self::Exact(level) => level,
            Self::Active(on) => on as u8,
        }
    }
}

/// Retrying emergency siren-state applicator (`0..=5`): some vehicles reject siren state
/// until their lightbar mod part finishes streaming, so this retries [`Self::TRIES`]
/// times at [`Self::RETRY_MS`] intervals, then keeps retrying every
/// [`Self::SLOW_RETRY_MS`] (a lightbar can load much later), and runs a 1 s drift check
/// while active.
///
/// Tracks the last commanded level separately from the confirmed readback so turning the
/// siren off (`0`) always commands level `0` (and clears driverless siren audio) even if
/// a prior non-zero level was never confirmed by readback.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SirenApply {
    want: Option<u8>,
    confirmed: Option<u8>,
    commanded: Option<u8>,
    tries: u8,
    at_ms: f64,
}

impl SirenApply {
    pub const TRIES: u8 = 5;
    pub const RETRY_MS: f64 = 1000.0;
    pub const SLOW_RETRY_MS: f64 = 5000.0;

    pub fn due(&mut self, want: u8, now_ms: f64) -> Option<u8> {
        let want = want.min(MAX_SIREN_LEVEL);
        if self.want != Some(want) {
            self.want = Some(want);
            self.tries = 0;
        }
        if self.confirmed == Some(want) || (want == 0 && self.commanded.is_none()) {
            return None;
        }
        let gap = if self.tries >= Self::TRIES { Self::SLOW_RETRY_MS } else { Self::RETRY_MS };
        if self.tries > 0 && now_ms - self.at_ms < gap {
            return None;
        }
        self.tries = self.tries.saturating_add(1);
        self.at_ms = now_ms;
        Some(want)
    }

    pub fn result(&mut self, state: u8, read_back: SirenReadback) {
        let state = state.min(MAX_SIREN_LEVEL);
        self.commanded = Some(state);
        self.confirmed = read_back.matches(state).then_some(state);
    }

    /// Records a command whose level could not be read back: it stays unconfirmed
    /// (and so is retried), never counted as applied.
    pub fn result_unread(&mut self, state: u8) {
        self.commanded = Some(state.min(MAX_SIREN_LEVEL));
        self.confirmed = None;
    }

    /// [`Self::result`] for an optional readback (`None`: nothing could be read).
    pub fn record(&mut self, state: u8, read_back: Option<SirenReadback>) {
        match read_back {
            Some(rb) => self.result(state, rb),
            None => self.result_unread(state),
        }
    }

    #[inline]
    pub fn needs_drift_check(&self, want: u8, now_ms: f64) -> bool {
        let want = want.min(MAX_SIREN_LEVEL);
        want > 0
            && self.want == Some(want)
            && self.confirmed == Some(want)
            && (now_ms - self.at_ms) >= Self::RETRY_MS
    }

    pub fn check_drift(&mut self, live_state: SirenReadback, now_ms: f64) {
        if let Some(want) = self.want
            && want > 0
            && self.confirmed == Some(want)
            && (now_ms - self.at_ms) >= Self::RETRY_MS
        {
            if !live_state.matches(want) {
                self.confirmed = None;
                self.tries = 0;
            } else {
                self.at_ms = now_ms;
            }
        }
    }

    /// Whether a non-zero siren level was commanded and has not been confirmed off (`0`).
    #[inline]
    pub const fn needs_neutral_reset(&self) -> bool {
        match self.commanded {
            None => false,
            Some(c) if c > 0 => true,
            Some(_) => !matches!(self.confirmed, Some(0)),
        }
    }
}

/// Masks out momentary held inputs (`HORN`) when the owner's state stream is stale, so a
/// stalled or dropped owner cannot leave a shared copy's horn replaying indefinitely.
#[inline]
pub const fn target_for_freshness(
    target: Option<VehicleLights>,
    fresh_owner: bool,
) -> Option<VehicleLights> {
    match target {
        Some(lights) => {
            let mut sanitized = lights.sanitized();
            if !fresh_owner {
                sanitized.flags &= !light_flags::HORN;
            }
            Some(sanitized)
        }
        None => None,
    }
}

/// Per-copy vehicle lighting/siren/horn apply state kept on each remote vehicle puppet.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VehicleLightsApplied {
    vehicle: Option<Guid>,
    epoch: Option<Instant>,
    last_target: Option<VehicleLights>,
    lights: ReassertEdge,
    high_beams: ReassertEdge,
    brake_lights: Edge,
    indicators: IndicatorApply,
    siren: Edge,
    siren_state: SirenApply,
    horn: HornRelay,
    patrol_until: Option<Instant>,
    touched_headlights: bool,
    touched_high_beams: bool,
    touched_indicators: bool,
    siren_no_driver_on: bool,
}

impl VehicleLightsApplied {
    /// Clears all cached state (e.g. when the replica handle is retired or replaced).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Puts every light, indicator/hazard, brake-light, siren, and horn override that
    /// [`apply`] actually set on `veh` back to neutral game control and clears cached state
    /// (e.g. on local takeover, wreck, ownership change, or copy retirement).
    ///
    /// Does nothing on cars [`apply`] never touched (such as locally spawned vehicles or
    /// copies owned by older clients that omit `"VL01"`).
    pub fn stop_horn_and_reset(&mut self, m: &Mod, veh: Guid) {
        if self.vehicle != Some(veh) {
            self.reset();
            return;
        }
        if (self.horn.is_on() || self.patrol_active()) && m.native_exists(STOP_VEHICLE_HORN) {
            m.call(STOP_VEHICLE_HORN, &Args::new().guid(veh));
        }
        if self.touched_headlights {
            release_headlights(m, veh);
        }
        if self.touched_high_beams {
            release_high_beams(m, veh);
        }
        if self.touched_indicators {
            release_indicators(m, veh);
        }
        if self.brake_lights.applied == Some(true) && m.native_exists(SET_VEHICLE_BRAKE_LIGHTS) {
            m.call(
                SET_VEHICLE_BRAKE_LIGHTS,
                &Args::new().guid(veh).bool(false),
            );
        }
        if self.siren_state.needs_neutral_reset()
            && m.native_exists(SET_EMERGENCY_VEHICLE_SIREN_STATE)
        {
            m.call(
                SET_EMERGENCY_VEHICLE_SIREN_STATE,
                &Args::new().guid(veh).uint(0).int(0).int(0),
            );
        }
        if self.siren_no_driver_on && m.native_exists(n::SET_SIREN_WITH_NO_DRIVER) {
            m.call(
                n::SET_SIREN_WITH_NO_DRIVER,
                &Args::new().guid(veh).bool(false),
            );
        }
        if self.siren.applied == Some(true) && m.native_exists(SET_VEHICLE_SIREN) {
            m.call(SET_VEHICLE_SIREN, &Args::new().guid(veh).bool(false));
        }
        self.reset();
    }

    /// Whether the remote vehicle already received and tracked this exact target on `veh`
    /// and has no active horn slice needing refresh or stale-owner stop.
    pub fn matches_target(&self, veh: Guid, target: Option<VehicleLights>) -> bool {
        if self.horn.is_on() || self.patrol_active() {
            return false;
        }
        match target.map(VehicleLights::sanitized) {
            None => true,
            Some(t) => self.vehicle == Some(veh) && self.last_target == Some(t),
        }
    }

    pub(crate) fn patrol_active(&self) -> bool {
        self.patrol_until.is_some()
    }

    /// Keep a responding copy's native control down across steering changes.
    /// Each request expires on its own if the copy stops getting stepped.
    pub(crate) fn patrol_siren(&mut self, m: &Mod, car: Guid, held: bool, now: Instant) -> bool {
        if self.vehicle != Some(car) || self.horn.is_on() {
            return false;
        }
        if !held {
            if self.patrol_until.take().is_some() && m.native_exists(STOP_VEHICLE_HORN) {
                m.call(STOP_VEHICLE_HORN, &Args::new().guid(car));
            }
            return false;
        }
        if self.patrol_until.is_some_and(|until| now < until) {
            return true;
        }
        const HOLD_MS: i32 = 3000;
        let played = m.native_exists(PLAY_VEHICLE_HORN_FOR_DURATION)
            && m.call(
                PLAY_VEHICLE_HORN_FOR_DURATION,
                &Args::new().guid(car).int(HOLD_MS),
            )
            .is_some();
        self.patrol_until = played.then(|| now + Duration::from_millis(HOLD_MS as u64 - 300));
        played
    }

    fn now_ms(&mut self, now: Instant) -> f64 {
        let origin = *self.epoch.get_or_insert(now);
        now.saturating_duration_since(origin).as_secs_f64() * 1000.0
    }
}

// ---------------------------------------------------------------------------
// Post-exit door & lights grace state machine (15 s cap, 2 s closed-steady)
// ---------------------------------------------------------------------------

/// Status fields tracked for post-exit settle detection (engine, lights, high beams,
/// indicators/hazards, siren).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PostExitStatus {
    pub engine: bool,
    pub lights_flags: u8,
    pub siren: u8,
}

impl PostExitStatus {
    /// [`Self::from_sample`], keeping the previous lights fields when the lights could
    /// not be read (so a failed read is not seen as a lights-off edge).
    #[inline]
    pub fn from_read(engine: bool, lights: Option<VehicleLights>, prev: Option<Self>) -> Self {
        match lights {
            Some(l) => Self::from_sample(engine, l),
            None => Self { engine, ..prev.unwrap_or_default() },
        }
    }

    #[inline]
    pub const fn from_sample(engine: bool, lights: VehicleLights) -> Self {
        let sanitized = lights.sanitized();
        Self {
            engine,
            lights_flags: sanitized.flags & POST_EXIT_LIGHTS_MASK,
            siren: sanitized.siren,
        }
    }
}

/// Reason a [`PostExitGrace`] window terminated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PostExitStopReason {
    /// All standard doors (`0..=5`) remained shut and lights/engine/siren steady for 2 s.
    DoorsClosedSteady,
    /// Reached [`POST_EXIT_MAX_DURATION`] (15 s) cap.
    MaxDurationReached,
}

/// Per-tick decision produced by [`PostExitGrace::step`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PostExitAction {
    /// Grace continues; wait until the next send interval or state change.
    Wait,
    /// Transmit a post-exit state now (`changed == true` when doors or lights/engine changed).
    Send { changed: bool },
    /// Grace finished; stop polling and sending at elevated cadence.
    Stop(PostExitStopReason),
}

/// Low-rate post-exit transmit tracker for the local player's last-driven vehicle.
///
/// Keeps transmitting the parked vehicle's doors, lights, engine, indicators, and siren
/// after the local player leaves seat `-1` until all standard doors (`0..=5`) have been shut
/// and status steady for [`POST_EXIT_CLOSED_STEADY`] (2 s), capped at
/// [`POST_EXIT_MAX_DURATION`] (15 s).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PostExitGrace {
    pub vehicle: Guid,
    started_at: Instant,
    last_poll_at: Option<Instant>,
    last_sent_at: Option<Instant>,
    last_doors_mask: Option<u8>,
    last_status: Option<PostExitStatus>,
    all_closed_since: Option<Instant>,
    sent_count: u32,
}

impl PostExitGrace {
    /// Starts a post-exit grace window for `vehicle` at `now`, optionally seeded with the
    /// last doors mask and status observed while driving so any door-shut or lights-off edge
    /// immediately after exit triggers an immediate send.
    pub fn start(
        vehicle: Guid,
        now: Instant,
        initial_doors: Option<u8>,
        initial_status: Option<PostExitStatus>,
    ) -> Self {
        let seeded_doors = initial_doors.map(|d| d & STANDARD_DOORS_MASK);
        Self {
            vehicle,
            started_at: now,
            last_poll_at: None,
            last_sent_at: None,
            last_doors_mask: seeded_doors,
            last_status: initial_status,
            all_closed_since: (seeded_doors == Some(0)).then_some(now),
            sent_count: 0,
        }
    }

    #[cfg(test)]
    #[inline]
    pub const fn sent_count(&self) -> u32 {
        self.sent_count
    }

    #[inline]
    pub fn is_expired(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started_at) >= POST_EXIT_MAX_DURATION
    }

    #[inline]
    pub fn is_poll_due(&self, now: Instant) -> bool {
        self.last_poll_at
            .is_none_or(|t| now.saturating_duration_since(t) >= POST_EXIT_POLL_INTERVAL)
    }

    #[inline]
    pub fn mark_polled(&mut self, now: Instant) {
        self.last_poll_at = Some(now);
    }

    pub fn step(&mut self, doors_open: u8, status: PostExitStatus, now: Instant) -> PostExitAction {
        if self.is_expired(now) {
            return PostExitAction::Stop(PostExitStopReason::MaxDurationReached);
        }

        let doors = doors_open & STANDARD_DOORS_MASK;
        let first_sample = self.last_doors_mask.is_none();
        let doors_changed = self.last_doors_mask.is_some_and(|prev| prev != doors);
        let status_changed = self.last_status.is_some_and(|prev| prev != status);
        let changed = doors_changed || status_changed;

        self.last_doors_mask = Some(doors);
        self.last_status = Some(status);

        if doors != 0 {
            self.all_closed_since = None;
        } else if changed || self.all_closed_since.is_none() {
            self.all_closed_since = Some(now);
        } else if let Some(since) = self.all_closed_since
            && self.sent_count > 0
            && now.saturating_duration_since(since) >= POST_EXIT_CLOSED_STEADY
        {
            return PostExitAction::Stop(PostExitStopReason::DoorsClosedSteady);
        }

        let send_due = first_sample
            || changed
            || self
                .last_sent_at
                .is_none_or(|t| now.saturating_duration_since(t) >= POST_EXIT_SEND_INTERVAL);

        if send_due {
            PostExitAction::Send { changed }
        } else {
            PostExitAction::Wait
        }
    }

    pub fn mark_sent(&mut self, now: Instant) {
        self.last_sent_at = Some(now);
        self.sent_count = self.sent_count.saturating_add(1);
    }
}

/// Snapshot of discrete vehicle switches sampled on the owning client.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VehicleSwitchSample {
    pub doors: u8,
    pub engine: bool,
    /// `None` when the lights could not be read this time.
    pub lights: Option<VehicleLights>,
}

/// Per-owned-object tracker managing the driver -> post-exit grace transition in `objects.rs`.
#[derive(Clone, Copy, Debug, Default)]
pub struct LocalOwnerSync {
    was_driver: bool,
    last_vehicle: Option<Guid>,
    last_doors: Option<u8>,
    last_status: Option<PostExitStatus>,
    grace: Option<PostExitGrace>,
}

impl LocalOwnerSync {
    /// Clears driver memory and cancels any active post-exit grace (e.g. on ownership loss).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Records the latest driven sample while the local player sits in seat `-1`.
    pub fn note_driver_sample(&mut self, veh: Guid, sample: VehicleSwitchSample) {
        self.was_driver = true;
        self.last_vehicle = Some(veh);
        self.last_doors = Some(sample.doors & STANDARD_DOORS_MASK);
        self.last_status = Some(PostExitStatus::from_read(sample.engine, sample.lights, self.last_status));
        self.grace = None;
    }

    /// Advances post-exit grace when the local player is no longer driving `veh`.
    ///
    /// Returns `Some(sample)` when a post-exit packet should be sent immediately (either on
    /// a door/lights/engine/siren edge or at the 250 ms post-exit cadence).
    pub fn poll_post_exit(
        &mut self,
        veh: Guid,
        other_driver_seated: bool,
        now: Instant,
        mut read_sample: impl FnMut() -> VehicleSwitchSample,
    ) -> Option<VehicleSwitchSample> {
        if self.was_driver {
            self.was_driver = false;
            if !other_driver_seated && self.last_vehicle == Some(veh) {
                self.grace = Some(PostExitGrace::start(
                    veh,
                    now,
                    self.last_doors,
                    self.last_status,
                ));
            } else {
                self.grace = None;
            }
        }
        let g = self.grace.as_mut()?;
        if g.vehicle != veh || other_driver_seated || g.is_expired(now) {
            self.grace = None;
            return None;
        }
        if !g.is_poll_due(now) {
            return None;
        }
        g.mark_polled(now);
        let sample = read_sample();
        let status = PostExitStatus::from_read(sample.engine, sample.lights, g.last_status);
        match g.step(sample.doors, status, now) {
            PostExitAction::Send { .. } => {
                g.mark_sent(now);
                Some(sample)
            }
            PostExitAction::Wait => None,
            PostExitAction::Stop(_) => {
                self.grace = None;
                None
            }
        }
    }

    #[cfg(test)]
    pub fn grace_active(&self) -> bool {
        self.grace.is_some()
    }
}

// ---------------------------------------------------------------------------
// Game-thread read and apply helpers
// ---------------------------------------------------------------------------

fn read_lights_channel(m: &Mod, veh: Guid, light_hash: u32) -> Option<bool> {
    if !m.native_exists(GET_LIGHTS_STATE) {
        return None;
    }
    m.call(GET_LIGHTS_STATE, &Args::new().guid(veh).uint(light_hash))
        .map(|r| r.bool())
}

fn read_vehicle_lights_raw_with_comp(m: &Mod, veh: Guid) -> (VehicleLightsRaw, Option<u8>) {
    let comp_info = read_lights_component(veh);
    let comp_state_byte = comp_info.map(|(b, _)| b);
    let state_byte = comp_state_byte.or_else(|| {
        m.native_exists(GET_HEADLIGHT_STATE)
            .then(|| {
                m.call(GET_HEADLIGHT_STATE, &Args::new().guid(veh))
                    .map(|r| (r.uint() as u8) & 0x07)
            })
            .flatten()
    });
    let entry_count = comp_info.map(|(_, count)| count);
    let raw = VehicleLightsRaw {
        state_byte,
        low_beam: read_lights_channel(m, veh, LIGHT_HASH_HEADLIGHTS),
        high_beam: read_lights_channel(m, veh, LIGHT_HASH_HIGH_BEAMS),
        drl: read_lights_channel(m, veh, LIGHT_HASH_DRL),
        brake_light: read_lights_channel(m, veh, LIGHT_HASH_BRAKE_LIGHTS),
        indicator_left: read_lights_channel(m, veh, LIGHT_HASH_INDICATOR_LEFT),
        indicator_right: read_lights_channel(m, veh, LIGHT_HASH_INDICATOR_RIGHT),
        hazard: read_lights_channel(m, veh, LIGHT_HASH_HAZARD),
        entry_count,
    };
    (raw, comp_state_byte)
}

fn read_vehicle_lights_raw(m: &Mod, veh: Guid) -> VehicleLightsRaw {
    read_vehicle_lights_raw_with_comp(m, veh).0
}

fn read_siren_level(m: &Mod, veh: Guid, comp_state_byte: Option<u8>) -> Option<SirenReadback> {
    if let Some(b) = comp_state_byte {
        return Some(SirenReadback::Exact(siren_state_of(b)));
    }
    if let Some((b, _)) = read_lights_component(veh) {
        return Some(SirenReadback::Exact(siren_state_of(b)));
    }
    if m.native_exists(IS_VEHICLE_SIREN_ON) {
        return m
            .call(IS_VEHICLE_SIREN_ON, &Args::new().guid(veh))
            .map(|r| SirenReadback::Active(r.bool()));
    }
    None
}

pub(crate) fn read_ped_pressing_horn(m: &Mod, ped: Guid) -> bool {
    m.native_exists(IS_PED_PRESSING_HORN)
        && m.call(IS_PED_PRESSING_HORN, &Args::new().guid(ped))
            .is_some_and(|r| r.bool())
}

/// Samples the local vehicle's headlights (stabilized against nighttime `AUTO` wipes),
/// high beams, brake lights, left/right indicators & hazards, siren level (`0..=5`),
/// and horn (when `driver_ped` is `Some`).
///
/// Returns `None` when nothing could be read (the packet then carries no lights and
/// receivers keep what they show). A part that failed alone keeps its last read value
/// for [`LIGHTS_PART_HOLD`], so one bad read never switches it off for everyone else.
pub(crate) fn sample_local(
    m: &Mod,
    veh: Guid,
    driver_ped: Option<Guid>,
    now: Instant,
) -> Option<VehicleLights> {
    let (raw, comp_byte) = read_vehicle_lights_raw_with_comp(m, veh);
    let (decoded_lights, decoded_high) = raw.decode();
    let head = match decoded_lights {
        Some(hl) => {
            let (lights, high) = LOCAL_STABILIZER
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .step_partial(veh, raw, hl, decoded_high, now);
            (Some(lights), high)
        }
        None => (None, None),
    };
    let parts = local_parts(
        &raw,
        head,
        read_siren_level(m, veh, comp_byte).map(|rb| rb.level().min(MAX_SIREN_LEVEL)),
    );
    let horn = driver_ped.is_some_and(|ped| read_ped_pressing_horn(m, ped));
    LOCAL_HOLD
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .merge(veh, parts, horn, now)
}

/// The parts of one local read. Each unread part stays `None` (unknown), so the
/// hold keeps its last value instead of publishing "off".
fn local_parts(raw: &VehicleLightsRaw, head: (Option<bool>, Option<bool>), siren: Option<u8>) -> LightsParts {
    LightsParts {
        lights: head.0,
        high: head.1,
        brake: raw.brake_light,
        indicators: raw.decode_indicators().map(IndicatorMode::to_left_right),
        siren,
    }
}

/// How long a part of the local lights that failed to read keeps its last value.
pub const LIGHTS_PART_HOLD: Duration = Duration::from_millis(1500);
const LIGHTS_HOLD_CAP: usize = 32;

/// One local read of a car's lights; `None` where that part could not be read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LightsParts {
    /// Headlights (stabilized).
    pub lights: Option<bool>,
    /// High beams, held on their own: one can read while the other does not.
    pub high: Option<bool>,
    pub brake: Option<bool>,
    /// Left and right indicators.
    pub indicators: Option<(bool, bool)>,
    /// Siren level `0..=5`.
    pub siren: Option<u8>,
}

/// Last good reading of each part of a local car's lights, each with its own time,
/// used to fill in a part that failed to read.
#[derive(Clone, Copy, Debug, Default)]
struct HeldParts {
    lights: Option<(bool, Instant)>,
    high: Option<(bool, Instant)>,
    brake: Option<(bool, Instant)>,
    indicators: Option<((bool, bool), Instant)>,
    siren: Option<(u8, Instant)>,
}

/// Fresh read: remember it; missing: the last good value while it is under
/// [`LIGHTS_PART_HOLD`] old, else `off`.
fn fill<T: Copy>(read: Option<T>, held: &mut Option<(T, Instant)>, off: T, now: Instant) -> T {
    match read {
        Some(v) => {
            *held = Some((v, now));
            v
        }
        None => held
            .filter(|(_, at)| now.saturating_duration_since(*at) <= LIGHTS_PART_HOLD)
            .map_or(off, |(v, _)| v),
    }
}

/// Last good reading per part, per local car.
#[derive(Debug, Default)]
pub struct LightsHold {
    last: Vec<(Guid, HeldParts)>,
}

impl LightsHold {
    pub const fn new() -> Self {
        Self { last: Vec::new() }
    }

    /// Builds the lights to send from `parts`: `None` if no part was read. Each
    /// missing part takes its own last good value while that is under
    /// [`LIGHTS_PART_HOLD`] old, else off; one part failing never ages out another.
    pub fn merge(
        &mut self,
        veh: Guid,
        parts: LightsParts,
        horn: bool,
        now: Instant,
    ) -> Option<VehicleLights> {
        if parts.lights.is_none()
            && parts.high.is_none()
            && parts.brake.is_none()
            && parts.indicators.is_none()
            && parts.siren.is_none()
        {
            return None;
        }
        let at = match self.last.iter().position(|(g, _)| *g == veh) {
            Some(at) => at,
            None => {
                if self.last.len() >= LIGHTS_HOLD_CAP {
                    self.last.remove(0);
                }
                self.last.push((veh, HeldParts::default()));
                self.last.len() - 1
            }
        };
        let held = &mut self.last[at].1;
        let lights_on = fill(parts.lights, &mut held.lights, false, now);
        // Every part is filled (and its read remembered) before combining.
        let high_on = fill(parts.high, &mut held.high, false, now) && lights_on;
        let brake = fill(parts.brake, &mut held.brake, false, now);
        let (left, right) = fill(parts.indicators, &mut held.indicators, (false, false), now);
        let siren = fill(parts.siren, &mut held.siren, 0, now).min(MAX_SIREN_LEVEL);

        let mut flags = 0u8;
        for (on, bit) in [
            (lights_on, light_flags::HEADLIGHTS),
            (high_on, light_flags::HIGH_BEAMS),
            (brake, light_flags::BRAKE_LIGHTS),
            (left, light_flags::INDICATOR_LEFT),
            (right, light_flags::INDICATOR_RIGHT),
            (siren > 0, light_flags::SIREN),
            (horn, light_flags::HORN),
        ] {
            if on {
                flags |= bit;
            }
        }
        Some(VehicleLights { flags, siren }.sanitized())
    }
}

static LOCAL_HOLD: Mutex<LightsHold> = Mutex::new(LightsHold::new());

/// Sets the headlight mode (on or off) and the high-beam channel, by whichever natives
/// exist. Returns whether the mode and whether the high beams were written, so the
/// caller knows what to put back later.
pub(crate) fn write_headlights(m: &Mod, veh: Guid, on: bool, high_beams: bool) -> (bool, bool) {
    (write_low_beams(m, veh, on), write_high_beams(m, veh, high_beams))
}

/// A local script's low-beam hold does not write the high-beam channel.
pub(crate) fn write_low_beams(m: &Mod, veh: Guid, on: bool) -> bool {
    let mode = if on { 2 } else { 1 };
    let mut head = false;
    if m.native_exists(SET_HEADLIGHT_STATE_OF_VEHICLE) {
        m.call(
            SET_HEADLIGHT_STATE_OF_VEHICLE,
            &Args::new().guid(veh).int(mode).int(0).int(0),
        );
        head = true;
    }
    if m.native_exists(n::SET_VEHICLE_LIGHTS) {
        m.call(n::SET_VEHICLE_LIGHTS, &Args::new().guid(veh).int(mode));
        head = true;
    }
    head
}

/// Write only the high-beam channel.
pub(crate) fn write_high_beams(m: &Mod, veh: Guid, high_beams: bool) -> bool {
    let mut high = false;
    if m.native_exists(SET_LIGHTS_STATE) {
        m.call(
            SET_LIGHTS_STATE,
            &Args::new()
                .guid(veh)
                .uint(LIGHT_HASH_HIGH_BEAMS)
                .bool(high_beams)
                .int(0)
                .int(0),
        );
        high = true;
    } else if m.native_exists(SET_VEHICLE_FULLBEAM) {
        m.call(
            SET_VEHICLE_FULLBEAM,
            &Args::new().guid(veh).bool(high_beams),
        );
        high = true;
    }
    high
}

/// Hands the headlight mode back to the game's own (automatic).
pub(crate) fn release_headlights(m: &Mod, veh: Guid) {
    if m.native_exists(SET_HEADLIGHT_STATE_OF_VEHICLE) {
        m.call(
            SET_HEADLIGHT_STATE_OF_VEHICLE,
            &Args::new().guid(veh).int(0).int(0).int(0),
        );
    }
    if m.native_exists(n::SET_VEHICLE_LIGHTS) {
        m.call(n::SET_VEHICLE_LIGHTS, &Args::new().guid(veh).int(0));
    }
}

/// Puts the high-beam channel off.
pub(crate) fn release_high_beams(m: &Mod, veh: Guid) {
    if m.native_exists(SET_LIGHTS_STATE) {
        m.call(
            SET_LIGHTS_STATE,
            &Args::new()
                .guid(veh)
                .uint(LIGHT_HASH_HIGH_BEAMS)
                .bool(false)
                .int(0)
                .int(0),
        );
    }
    if m.native_exists(SET_VEHICLE_FULLBEAM) {
        m.call(SET_VEHICLE_FULLBEAM, &Args::new().guid(veh).bool(false));
    }
}

/// Sets the indicators or hazards: the left, right and hazard channels are exclusive,
/// each written (priority-4 locked against steering auto-cancel). Returns whether any
/// native existed to write them.
pub(crate) fn write_indicators(m: &Mod, veh: Guid, mode: IndicatorMode) -> bool {
    if m.native_exists(SET_LIGHTS_STATE) {
        let set_ch = |hash: u32, on: bool| {
            m.call(
                SET_LIGHTS_STATE,
                &Args::new().guid(veh).uint(hash).bool(on).int(0).int(0),
            );
        };
        match mode {
            IndicatorMode::Off => {
                set_ch(LIGHT_HASH_HAZARD, false);
                set_ch(LIGHT_HASH_INDICATOR_LEFT, false);
                set_ch(LIGHT_HASH_INDICATOR_RIGHT, false);
            }
            IndicatorMode::Left => {
                set_ch(LIGHT_HASH_HAZARD, false);
                set_ch(LIGHT_HASH_INDICATOR_RIGHT, false);
                set_ch(LIGHT_HASH_INDICATOR_LEFT, true);
            }
            IndicatorMode::Right => {
                set_ch(LIGHT_HASH_HAZARD, false);
                set_ch(LIGHT_HASH_INDICATOR_LEFT, false);
                set_ch(LIGHT_HASH_INDICATOR_RIGHT, true);
            }
            IndicatorMode::Hazard => {
                set_ch(LIGHT_HASH_INDICATOR_LEFT, false);
                set_ch(LIGHT_HASH_INDICATOR_RIGHT, false);
                set_ch(LIGHT_HASH_HAZARD, true);
            }
        }
        true
    } else if m.native_exists(SET_VEHICLE_INDICATOR_LIGHTS) {
        let set_ind = |is_left: i32, on: bool| {
            m.call(
                SET_VEHICLE_INDICATOR_LIGHTS,
                &Args::new().guid(veh).int(is_left).bool(on),
            );
        };
        match mode {
            IndicatorMode::Off => {
                set_ind(1, false);
                set_ind(0, false);
            }
            IndicatorMode::Left => {
                set_ind(0, false);
                set_ind(1, true);
            }
            IndicatorMode::Right => {
                set_ind(1, false);
                set_ind(0, true);
            }
            IndicatorMode::Hazard => {
                set_ind(1, true);
                set_ind(0, true);
            }
        }
        true
    } else {
        false
    }
}

/// Puts every indicator and hazard channel off.
pub(crate) fn release_indicators(m: &Mod, veh: Guid) {
    if m.native_exists(SET_LIGHTS_STATE) {
        for hash in [
            LIGHT_HASH_HAZARD,
            LIGHT_HASH_INDICATOR_LEFT,
            LIGHT_HASH_INDICATOR_RIGHT,
        ] {
            m.call(
                SET_LIGHTS_STATE,
                &Args::new().guid(veh).uint(hash).bool(false).int(0).int(0),
            );
        }
    }
    if m.native_exists(SET_VEHICLE_INDICATOR_LIGHTS) {
        m.call(
            SET_VEHICLE_INDICATOR_LIGHTS,
            &Args::new().guid(veh).int(1).bool(false),
        );
        m.call(
            SET_VEHICLE_INDICATOR_LIGHTS,
            &Args::new().guid(veh).int(0).bool(false),
        );
    }
}

/// Sets the emergency light pattern (`0..=5`; 0 is off). The game makes the siren
/// sound with its own button and this does not touch that.
pub(crate) fn write_siren(m: &Mod, veh: Guid, level: u8) {
    if m.native_exists(SET_EMERGENCY_VEHICLE_SIREN_STATE) {
        m.call(
            SET_EMERGENCY_VEHICLE_SIREN_STATE,
            &Args::new()
                .guid(veh)
                .uint(u32::from(level.min(MAX_SIREN_LEVEL)))
                .int(0)
                .int(0),
        );
    }
}

/// The emergency light pattern the game shows now.
pub(crate) fn read_siren(m: &Mod, veh: Guid) -> Option<SirenReadback> {
    read_siren_level(m, veh, None)
}

/// Low beam and indicators as the game shows them, once its light entries have
/// streamed in (before that a read of "off" proves nothing).
pub(crate) fn read_settled(m: &Mod, veh: Guid) -> (Option<bool>, Option<IndicatorMode>) {
    let raw = read_vehicle_lights_raw(m, veh);
    if raw.entries_ready() {
        (raw.low_beam, raw.decode_indicators())
    } else {
        (None, None)
    }
}

pub(crate) fn read_high_settled(m: &Mod, veh: Guid) -> Option<bool> {
    let raw = read_vehicle_lights_raw(m, veh);
    if raw.entries_ready() { raw.high_beam } else { None }
}

/// What `car.lights()` tells a script about the car it drives.
pub(crate) fn read_own(m: &Mod, veh: Guid) -> crate::car_lights::Reading {
    let (raw, comp_byte) = read_vehicle_lights_raw_with_comp(m, veh);
    crate::car_lights::Reading {
        headlights: raw.decode().0,
        high_beams: raw.decode().1,
        indicators: raw.decode_indicators(),
        siren: read_siren_level(m, veh, comp_byte).map(|rb| rb.level().min(MAX_SIREN_LEVEL)),
    }
}

/// Applies remote vehicle lights, high beams, brake lights, indicators/hazards, siren
/// levels (`0..=5`) with lightbar-streaming retries and `SET_SIREN_WITH_NO_DRIVER`, and
/// 300 ms horn slices with clean release.
///
/// When `target` is `None` (older sender omitting `"VL01"`), applies nothing so the copy
/// keeps the game's own automatic headlights at night. When `fresh_owner` is `false`,
/// clears `light_flags::HORN` so a stalled owner cannot leave a shared car's horn stuck on.
pub(crate) fn apply(
    m: &Mod,
    veh: Guid,
    target: Option<VehicleLights>,
    fresh_owner: bool,
    applied: &mut VehicleLightsApplied,
    now: Instant,
) {
    let Some(target) = target_for_freshness(target, fresh_owner) else {
        return;
    };
    if applied.vehicle != Some(veh) {
        applied.reset();
        applied.vehicle = Some(veh);
    }
    applied.last_target = Some(target);
    let now_ms = applied.now_ms(now);

    // 1. Emergency siren level (0..=5) with retry until lightbar streams in + 1 s drift check.
    let want_siren_flag = (target.flags & light_flags::SIREN) != 0;
    let want_siren_state = if target.siren > 0 {
        target.siren.min(MAX_SIREN_LEVEL)
    } else if want_siren_flag {
        1
    } else {
        0
    };
    if applied
        .siren_state
        .needs_drift_check(want_siren_state, now_ms)
        && let Some(live_siren) = read_siren_level(m, veh, None)
    {
        applied.siren_state.check_drift(live_siren, now_ms);
    }
    if let Some(want_state) = applied.siren_state.due(want_siren_state, now_ms) {
        if m.native_exists(SET_EMERGENCY_VEHICLE_SIREN_STATE) {
            m.call(
                SET_EMERGENCY_VEHICLE_SIREN_STATE,
                &Args::new()
                    .guid(veh)
                    .uint(u32::from(want_state))
                    .int(0)
                    .int(0),
            );
            if m.native_exists(n::SET_SIREN_WITH_NO_DRIVER) {
                m.call(
                    n::SET_SIREN_WITH_NO_DRIVER,
                    &Args::new().guid(veh).bool(want_state != 0),
                );
                applied.siren_no_driver_on = want_state != 0;
            }
            applied
                .siren_state
                .record(want_state, read_siren_level(m, veh, None));
        } else {
            if m.native_exists(n::SET_SIREN_WITH_NO_DRIVER) {
                m.call(
                    n::SET_SIREN_WITH_NO_DRIVER,
                    &Args::new().guid(veh).bool(want_state != 0),
                );
                applied.siren_no_driver_on = want_state != 0;
            }
            applied
                .siren_state
                .record(want_state, read_siren_level(m, veh, None));
        }
    }

    // 2. Headlights, high beams & indicators with shared 250 ms hold readback.
    let want_high_beams = (target.flags & light_flags::HIGH_BEAMS) != 0;
    let want_lights = (target.flags & light_flags::HEADLIGHTS) != 0 || want_high_beams;
    let want_ind = IndicatorMode::from_flags(target.flags);

    let need_lights_rb =
        applied
            .lights
            .needs_hold_readback(want_lights, now_ms, STATUS_HOLD_CHECK_MS)
            || applied.high_beams.needs_hold_readback(
                want_high_beams,
                now_ms,
                STATUS_HOLD_CHECK_MS,
            )
            || applied.indicators.needs_readback(want_ind, now_ms);

    let pre_raw = need_lights_rb.then(|| read_vehicle_lights_raw(m, veh));
    // Wait for light entries to stream in before trusting `low=0`/`high=0` readback.
    let (live_lights, live_high_beams, live_ind) = match pre_raw {
        Some(rb) if rb.entries_ready() => (rb.low_beam, rb.high_beam, rb.decode_indicators()),
        _ => (None, None, None),
    };

    let apply_lights =
        applied
            .lights
            .step_hold(want_lights, live_lights, now_ms, STATUS_HOLD_CHECK_MS);
    let apply_high = applied.high_beams.step_hold(
        want_high_beams,
        live_high_beams,
        now_ms,
        STATUS_HOLD_CHECK_MS,
    );
    let apply_ind = applied.indicators.step(want_ind, live_ind, now_ms);

    if apply_lights.is_some() || apply_high.is_some() {
        let (head, high) = write_headlights(m, veh, want_lights, want_high_beams);
        applied.touched_headlights |= head;
        applied.touched_high_beams |= high;
    }

    // 3. Left/right indicators & mutually-exclusive hazards (priority-4 locked against steering auto-cancel).
    if let Some(ind_mode) = apply_ind {
        applied.touched_indicators |= write_indicators(m, veh, ind_mode);
    }

    // 4. Brake lights (edge-triggered, locks/unlocks `LIGHT_HASH_BRAKE_LIGHTS`).
    let want_brake = (target.flags & light_flags::BRAKE_LIGHTS) != 0;
    if let Some(on) = applied.brake_lights.step(want_brake)
        && m.native_exists(SET_VEHICLE_BRAKE_LIGHTS)
    {
        m.call(SET_VEHICLE_BRAKE_LIGHTS, &Args::new().guid(veh).bool(on));
    }

    // 5. Siren boolean flag (`SET_VEHICLE_SIREN`).
    if let Some(on) = applied.siren.step(want_siren_flag || want_siren_state > 0)
        && m.native_exists(SET_VEHICLE_SIREN)
    {
        m.call(SET_VEHICLE_SIREN, &Args::new().guid(veh).bool(on));
    }

    // 6. Horn relay: 300 ms slices every 250 ms while held, clean stop on release.
    match applied
        .horn
        .step((target.flags & light_flags::HORN) != 0, now_ms)
    {
        HornAction::Play(dur) => {
            // The sender's own horn now controls the same channel.
            applied.patrol_until = None;
            if m.native_exists(PLAY_VEHICLE_HORN_FOR_DURATION) {
                m.call(
                    PLAY_VEHICLE_HORN_FOR_DURATION,
                    &Args::new().guid(veh).int(dur),
                );
            }
        }
        HornAction::Stop => {
            if m.native_exists(STOP_VEHICLE_HORN) {
                m.call(STOP_VEHICLE_HORN, &Args::new().guid(veh));
            }
        }
        HornAction::None => {}
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn decode_headlights_handles_manual_auto_dirty_and_streaming() {
        // High beams imply headlights on.
        assert_eq!(
            decode_headlights_with_reason(Some(true), Some(true), Some(false), Some(2), Some(19)),
            (Some(true), Some(true), LightsDecodeReason::LiveHighBeam)
        );
        // Night AUTO low beams.
        assert_eq!(
            decode_headlights_with_reason(Some(true), Some(false), Some(false), Some(0), Some(19)),
            (Some(true), Some(false), LightsDecodeReason::AutoLowBeam)
        );
        // Daytime AUTO DRL is NOT headlights on.
        assert_eq!(
            decode_headlights_with_reason(Some(false), Some(false), Some(true), Some(0), Some(19)),
            (Some(false), Some(false), LightsDecodeReason::AutoDayDrl)
        );
        // Dirty flush bit 0x40 on mode=1 (OFF) is NEVER treated as headlights on.
        assert_eq!(
            decode_headlights_with_reason(
                Some(false),
                Some(false),
                Some(false),
                Some(0x41),
                Some(19)
            ),
            (Some(false), Some(false), LightsDecodeReason::ModeOffDirty)
        );
        // Mode=2 ON while light entries are still streaming (entries=0) reports headlights on.
        assert_eq!(
            decode_headlights_with_reason(Some(false), Some(false), Some(false), Some(2), Some(0)),
            (Some(true), Some(false), LightsDecodeReason::ModeOnStreaming)
        );
        // Fallback when channel reader is unavailable.
        assert_eq!(
            decode_headlights(None, None, Some(2)),
            (Some(true), Some(false))
        );
        assert_eq!(
            decode_headlights(None, None, Some(1)),
            (Some(false), Some(false))
        );
        assert_eq!(decode_headlights(None, None, None), (None, None));
    }

    #[test]
    fn local_lights_stabilizer_holds_night_auto_drops_but_passes_manual_off_instantly() {
        let mut stab = LocalLightsStabilizer::default();
        let car = Guid { low: 1, high: 2 };
        let t0 = Instant::now();
        let auto_on = VehicleLightsRaw {
            state_byte: Some(0x00),
            low_beam: Some(true),
            high_beam: Some(false),
            drl: Some(false),
            ..Default::default()
        };
        assert_eq!(stab.step(car, auto_on, true, false, t0), (true, false));

        // Brief night AUTO wipe (mask20 == 0, drl == false) is held for < 600 ms.
        let auto_wipe = VehicleLightsRaw {
            state_byte: Some(0x40),
            low_beam: Some(false),
            high_beam: Some(false),
            drl: Some(false),
            ..Default::default()
        };
        assert_eq!(
            stab.step(
                car,
                auto_wipe,
                false,
                false,
                t0 + Duration::from_millis(100)
            ),
            (true, false)
        );
        assert_eq!(
            stab.step(
                car,
                auto_wipe,
                false,
                false,
                t0 + Duration::from_millis(550)
            ),
            (true, false)
        );
        // Recovery before 600 ms clears the drop timer.
        assert_eq!(
            stab.step(car, auto_on, true, false, t0 + Duration::from_millis(580)),
            (true, false)
        );
        // Sustained drop >= 600 ms transitions cleanly to OFF.
        assert_eq!(
            stab.step(
                car,
                auto_wipe,
                false,
                false,
                t0 + Duration::from_millis(600)
            ),
            (true, false)
        );
        assert_eq!(
            stab.step(
                car,
                auto_wipe,
                false,
                false,
                t0 + Duration::from_millis(1200)
            ),
            (false, false)
        );

        // Manual OFF (mode == 1) drops with zero delay.
        assert_eq!(
            stab.step(car, auto_on, true, true, t0 + Duration::from_millis(1300)),
            (true, true)
        );
        let manual_off = VehicleLightsRaw {
            state_byte: Some(0x01),
            low_beam: Some(false),
            high_beam: Some(false),
            drl: Some(false),
            ..Default::default()
        };
        assert_eq!(
            stab.step(
                car,
                manual_off,
                false,
                false,
                t0 + Duration::from_millis(1310)
            ),
            (false, false)
        );

        // Daytime DRL (mode == 0, drl == true) drops with zero delay.
        assert_eq!(
            stab.step(car, auto_on, true, false, t0 + Duration::from_millis(1400)),
            (true, false)
        );
        let day_drl = VehicleLightsRaw {
            state_byte: Some(0x00),
            low_beam: Some(false),
            high_beam: Some(false),
            drl: Some(true),
            ..Default::default()
        };
        assert_eq!(
            stab.step(car, day_drl, false, false, t0 + Duration::from_millis(1410)),
            (false, false)
        );
    }

    #[test]
    fn indicators_decode_and_reassert_against_auto_cancel() {
        assert_eq!(decode_indicators(None, None, None), None);
        // A partly unread channel set is unknown, not "off".
        assert_eq!(decode_indicators(None, Some(false), Some(false)), None);
        assert_eq!(decode_indicators(Some(false), Some(false), None), None);
        assert_eq!(decode_indicators(Some(true), Some(false), None), None);
        assert_eq!(decode_indicators(None, None, Some(true)), Some(IndicatorMode::Hazard));
        assert_eq!(
            decode_indicators(Some(false), Some(false), Some(false)),
            Some(IndicatorMode::Off)
        );
        assert_eq!(
            decode_indicators(Some(true), Some(false), Some(false)),
            Some(IndicatorMode::Left)
        );
        assert_eq!(
            decode_indicators(Some(false), Some(true), Some(false)),
            Some(IndicatorMode::Right)
        );
        assert_eq!(
            decode_indicators(Some(false), Some(false), Some(true)),
            Some(IndicatorMode::Hazard)
        );
        assert_eq!(
            decode_indicators(Some(true), Some(true), Some(false)),
            Some(IndicatorMode::Hazard)
        );

        let mut app = IndicatorApply::default();
        // Initial Off emits no call on spawn.
        assert_eq!(app.step(IndicatorMode::Off, None, 0.0), None);
        // Turning Left applies immediately.
        assert_eq!(
            app.step(IndicatorMode::Left, None, 50.0),
            Some(IndicatorMode::Left)
        );
        // Unchanged within 250 ms does not spam.
        assert!(!app.needs_readback(IndicatorMode::Left, 200.0));
        assert_eq!(
            app.step(IndicatorMode::Left, Some(IndicatorMode::Off), 200.0),
            None
        );
        // After 250 ms, if steering cancelled it (live == Off), re-applies Left.
        assert!(app.needs_readback(IndicatorMode::Left, 300.0));
        assert_eq!(
            app.step(IndicatorMode::Left, Some(IndicatorMode::Off), 300.0),
            Some(IndicatorMode::Left)
        );
        // When live matches, does not re-apply.
        assert_eq!(
            app.step(IndicatorMode::Left, Some(IndicatorMode::Left), 600.0),
            None
        );
        // Switching to Hazard applies immediately.
        assert_eq!(
            app.step(IndicatorMode::Hazard, None, 650.0),
            Some(IndicatorMode::Hazard)
        );
    }

    #[test]
    fn siren_keeps_retrying_slowly_after_the_fast_tries() {
        let mut s = SirenApply::default();
        let mut t = 0.0;
        for _ in 0..SirenApply::TRIES {
            assert_eq!(s.due(3, t), Some(3));
            s.result(3, SirenReadback::Exact(0)); // lightbar not loaded yet
            t += SirenApply::RETRY_MS;
        }
        // Past the fast tries: nothing at the fast rate, but a slow retry comes.
        let last = t - SirenApply::RETRY_MS;
        assert_eq!(s.due(3, last + SirenApply::RETRY_MS), None);
        assert_eq!(s.due(3, last + SirenApply::SLOW_RETRY_MS), Some(3));
        // The lightbar has loaded: the slow retry confirms it.
        s.result(3, SirenReadback::Exact(3));
        assert_eq!(s.due(3, last + 2.0 * SirenApply::SLOW_RETRY_MS), None);
        for _ in 0..300 {
            let _ = s.due(3, t);
            t += SirenApply::SLOW_RETRY_MS;
        }
    }

    #[test]
    fn an_unread_siren_level_is_never_confirmed() {
        let mut s = SirenApply::default();
        assert_eq!(s.due(2, 0.0), Some(2));
        s.record(2, None);
        // Not confirmed, so no drift check and it comes back for another try.
        assert!(!s.needs_drift_check(2, 1000.0));
        assert_eq!(s.due(2, 1000.0), Some(2));
        s.record(2, Some(SirenReadback::Exact(2)));
        assert_eq!(s.due(2, 2000.0), None);
        assert!(s.needs_drift_check(2, 2000.0));
    }

    #[test]
    fn a_failed_lights_read_sends_nothing_and_a_partial_one_holds_the_last_value() {
        let car = Guid { low: 7, high: 9 };
        let t0 = Instant::now();
        let mut hold = LightsHold::new();
        let full = LightsParts {
            lights: Some(true),
            high: Some(false),
            brake: Some(false),
            indicators: Some((false, false)),
            siren: Some(3),
        };
        let sent = hold.merge(car, full, false, t0).unwrap();
        assert_eq!(sent.siren, 3);
        assert_ne!(sent.flags & light_flags::SIREN, 0);
        assert_ne!(sent.flags & light_flags::HEADLIGHTS, 0);

        // Nothing could be read: send nothing (receivers keep what they show).
        assert_eq!(hold.merge(car, LightsParts::default(), false, t0 + Duration::from_millis(100)), None);

        // Only the siren failed: it keeps 3 instead of going off.
        let partial = LightsParts { siren: None, ..full };
        let t1 = t0 + Duration::from_millis(200);
        let held = hold.merge(car, partial, false, t1).unwrap();
        assert_eq!(held.siren, 3);
        assert_ne!(held.flags & light_flags::SIREN, 0);

        // The hold is brief: a part that keeps failing past it reads as off.
        let late = t0 + LIGHTS_PART_HOLD + Duration::from_millis(1);
        let expired = hold.merge(car, partial, false, late).unwrap();
        assert_eq!(expired.siren, 0);
        assert_eq!(expired.flags & light_flags::SIREN, 0);
        assert_ne!(expired.flags & light_flags::HEADLIGHTS, 0);
    }

    #[test]
    fn a_partly_unread_indicator_is_held_from_decode_to_publish() {
        let car = Guid { low: 5, high: 4 };
        let t0 = Instant::now();
        let mut hold = LightsHold::new();
        let left_on = VehicleLightsRaw {
            brake_light: Some(false),
            indicator_left: Some(true),
            indicator_right: Some(false),
            hazard: Some(false),
            ..Default::default()
        };
        let out = hold.merge(car, local_parts(&left_on, (Some(false), Some(false)), Some(0)), false, t0).unwrap();
        assert_ne!(out.flags & light_flags::INDICATOR_LEFT, 0);
        // The left channel fails to read while the others read "off": still left.
        let partial = VehicleLightsRaw { indicator_left: None, ..left_on };
        let out = hold
            .merge(car, local_parts(&partial, (Some(false), Some(false)), Some(0)), false, t0 + Duration::from_millis(500))
            .unwrap();
        assert_ne!(out.flags & light_flags::INDICATOR_LEFT, 0, "an unread channel was published as off");
        // A full read of "off" turns it off.
        let off = VehicleLightsRaw { indicator_left: Some(false), ..left_on };
        let out = hold
            .merge(car, local_parts(&off, (Some(false), Some(false)), Some(0)), false, t0 + Duration::from_millis(600))
            .unwrap();
        assert_eq!(out.flags & (light_flags::INDICATOR_LEFT | light_flags::INDICATOR_RIGHT), 0);
    }

    #[test]
    fn consecutive_unread_high_beams_are_held_not_read_as_off() {
        let car = Guid { low: 8, high: 6 };
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut stab = LocalLightsStabilizer::new();
        let mut hold = LightsHold::new();
        let read = |stab: &mut LocalLightsStabilizer, hold: &mut LightsHold, high: Option<bool>, at| {
            let raw = VehicleLightsRaw {
                low_beam: Some(true),
                high_beam: high,
                drl: Some(false),
                state_byte: Some(2),
                entry_count: Some(19),
                brake_light: Some(false),
                indicator_left: Some(false),
                indicator_right: Some(false),
                hazard: Some(false),
                ..Default::default()
            };
            let (hl, hb) = raw.decode();
            assert_eq!(hl, Some(true));
            if high.is_none() {
                assert_eq!(hb, None, "an unread high beam decoded as a value");
            }
            let (lights, high) = stab.step_partial(car, raw, hl.unwrap(), hb, at);
            hold.merge(car, local_parts(&raw, (Some(lights), high), Some(0)), false, at).unwrap()
        };
        // A confirmed high-beam read.
        let out = read(&mut stab, &mut hold, Some(true), ms(0));
        assert_ne!(out.flags & light_flags::HIGH_BEAMS, 0);
        // Then the high beam fails to read on every sample while the low beam
        // reads on: each miss is unknown, so the hold keeps it on.
        for n in [100, 400, 800, 1200, 1450] {
            let out = read(&mut stab, &mut hold, None, ms(n));
            assert_ne!(out.flags & light_flags::HIGH_BEAMS, 0, "dropped at {n} ms");
            assert_ne!(out.flags & light_flags::HEADLIGHTS, 0);
        }
        // Past the hold with no read since 0 ms: off, but the headlights,
        // read fresh each time, stay on.
        let out = read(&mut stab, &mut hold, None, ms(1600));
        assert_eq!(out.flags & light_flags::HIGH_BEAMS, 0);
        assert_ne!(out.flags & light_flags::HEADLIGHTS, 0);
        // A real "off" read is taken at once.
        let _ = read(&mut stab, &mut hold, Some(true), ms(1700));
        let out = read(&mut stab, &mut hold, Some(false), ms(1750));
        assert_eq!(out.flags & light_flags::HIGH_BEAMS, 0);
    }

    #[test]
    fn staggered_missing_reads_never_age_out_a_recently_read_part() {
        let car = Guid { low: 3, high: 4 };
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut hold = LightsHold::new();
        let all = LightsParts {
            lights: Some(true),
            high: Some(false),
            brake: Some(false),
            indicators: Some((true, false)),
            siren: Some(3),
        };
        hold.merge(car, all, false, ms(0)).unwrap();
        // 1.0 s: only the siren is unread; it holds 3, the rest is read fresh.
        let out = hold.merge(car, LightsParts { siren: None, ..all }, false, ms(1000)).unwrap();
        assert_eq!(out.siren, 3);
        // 1.4 s: the siren reads again, the headlights do not.
        let out = hold.merge(car, LightsParts { lights: None, high: None, ..all }, false, ms(1400)).unwrap();
        assert_ne!(out.flags & light_flags::HEADLIGHTS, 0);
        // 2.2 s: the siren is unread again. Its last good read is 0.8 s old, so it
        // still holds, although no read since 0 ms had every part.
        let out = hold.merge(car, LightsParts { siren: None, lights: None, high: None, ..all }, false, ms(2200)).unwrap();
        assert_eq!(out.siren, 3);
        assert_ne!(out.flags & light_flags::SIREN, 0);
        // The headlights were last read at 1.0 s: still held at 2.2 s ...
        assert_ne!(out.flags & light_flags::HEADLIGHTS, 0);
        // ... and off once that read is past the hold, while fresh parts stay.
        let out = hold.merge(car, LightsParts { lights: None, high: None, ..all }, false, ms(2600)).unwrap();
        assert_eq!(out.flags & light_flags::HEADLIGHTS, 0);
        assert_eq!(out.siren, 3);
        assert_ne!(out.flags & light_flags::INDICATOR_LEFT, 0);
    }

    #[test]
    fn an_unread_lights_sample_is_not_a_lights_off_edge_after_exit() {
        let lit = PostExitStatus::from_sample(true, VehicleLights { flags: light_flags::HEADLIGHTS, siren: 0 });
        assert_eq!(PostExitStatus::from_read(true, None, Some(lit)), lit);
        assert_eq!(PostExitStatus::from_read(false, None, Some(lit)).lights_flags, lit.lights_flags);
    }

    #[test]
    fn siren_state_retries_until_lightbar_streams_and_rearms_on_drift() {
        assert_eq!(siren_state_of(0x00), 0);
        assert_eq!(siren_state_of(0x08), 1);
        assert_eq!(siren_state_of(0x28), 5);
        assert_eq!(siren_state_of(0x30), 0); // 6 out of range -> 0
        assert_eq!(siren_state_of(0x38), 0); // 7 out of range -> 0

        let mut s = SirenApply::default();
        // Initial 0 is already satisfied.
        assert_eq!(s.due(0, 0.0), None);
        assert!(!s.needs_neutral_reset());
        // Try 1 at t=100: lightbar not streamed yet, readback returns 0.
        assert_eq!(s.due(3, 100.0), Some(3));
        s.result(3, SirenReadback::Exact(0));
        assert!(s.needs_neutral_reset());
        // Too soon for retry.
        assert_eq!(s.due(3, 500.0), None);
        // Try 2 at t=1100: lightbar streamed in, readback confirms 3.
        assert_eq!(s.due(3, 1100.0), Some(3));
        s.result(3, SirenReadback::Exact(3));
        assert_eq!(s.due(3, 2100.0), None);
        // 1 s drift check detects the game turned siren off and re-arms.
        assert!(s.needs_drift_check(3, 2100.0));
        s.check_drift(SirenReadback::Exact(0), 2100.0);
        assert_eq!(s.due(3, 2100.0), Some(3));
        s.result(3, SirenReadback::Exact(3));
        // Turning siren off applies immediately.
        assert_eq!(s.due(0, 2200.0), Some(0));
        s.result(0, SirenReadback::Exact(0));
        assert_eq!(s.due(0, 3200.0), None);
        assert!(!s.needs_neutral_reset());
    }

    #[test]
    fn siren_set_3_readback_1_then_off_still_commands_zero() {
        // Case 1: Exact readback mismatches (1 != 3), so level 3 never confirms;
        // turning siren off must STILL command 0 because 3 was commanded.
        let mut exact = SirenApply::default();
        assert_eq!(exact.due(3, 100.0), Some(3));
        exact.result(3, SirenReadback::Exact(1));
        assert!(exact.needs_neutral_reset());
        assert_eq!(exact.due(0, 200.0), Some(0));
        exact.result(0, SirenReadback::Exact(0));
        assert_eq!(exact.due(0, 300.0), None);
        assert!(!exact.needs_neutral_reset());

        // Case 2: Boolean fallback (`IS_VEHICLE_SIREN_ON` returning true/1) confirms
        // active status for level 3 without retry spam, catches drift to false, and
        // still commands 0 when turning off.
        let mut fallback = SirenApply::default();
        assert_eq!(fallback.due(3, 100.0), Some(3));
        fallback.result(3, SirenReadback::Active(true));
        assert_eq!(fallback.due(3, 1200.0), None);
        assert!(fallback.needs_drift_check(3, 1200.0));
        fallback.check_drift(SirenReadback::Active(true), 1200.0);
        assert_eq!(fallback.due(3, 1200.0), None);
        assert!(fallback.needs_drift_check(3, 2200.0));
        fallback.check_drift(SirenReadback::Active(false), 2200.0);
        assert_eq!(fallback.due(3, 2200.0), Some(3));
        fallback.result(3, SirenReadback::Active(true));
        // Level change (3 -> 5) still dispatches immediately on boolean fallback.
        assert_eq!(fallback.due(5, 2300.0), Some(5));
        fallback.result(5, SirenReadback::Active(true));
        // Turning siren off sends 0 immediately.
        assert_eq!(fallback.due(0, 2400.0), Some(0));
        fallback.result(0, SirenReadback::Active(false));
        assert_eq!(fallback.due(0, 3400.0), None);
        assert!(!fallback.needs_neutral_reset());
    }

    #[test]
    fn local_lights_stabilizer_is_per_vehicle_and_forgets_on_retire() {
        let mut stab = LocalLightsStabilizer::default();
        let driven = Guid { low: 1, high: 10 };
        let parked = Guid { low: 2, high: 20 };
        let t0 = Instant::now();
        let auto_on = VehicleLightsRaw {
            state_byte: Some(0x00),
            low_beam: Some(true),
            high_beam: Some(false),
            drl: Some(false),
            ..Default::default()
        };
        let auto_wipe = VehicleLightsRaw {
            state_byte: Some(0x40),
            low_beam: Some(false),
            high_beam: Some(false),
            drl: Some(false),
            ..Default::default()
        };
        let parked_off = VehicleLightsRaw {
            state_byte: Some(0x01),
            low_beam: Some(false),
            high_beam: Some(false),
            drl: Some(false),
            ..Default::default()
        };

        assert_eq!(stab.step(driven, auto_on, true, false, t0), (true, false));
        // Sampling an owned parked car must not reset the driven car's stabilizer.
        assert_eq!(
            stab.step(parked, parked_off, false, false, t0 + Duration::from_millis(100)),
            (false, false)
        );
        assert_eq!(stab.len(), 2);
        // Driven car's brief night AUTO wipe is still held!
        assert_eq!(
            stab.step(driven, auto_wipe, false, false, t0 + Duration::from_millis(200)),
            (true, false)
        );
        // Retiring the parked car drops only its entry.
        assert!(stab.forget(parked));
        assert!(!stab.forget(parked));
        assert_eq!(stab.len(), 1);
        assert_eq!(
            stab.step(driven, auto_wipe, false, false, t0 + Duration::from_millis(400)),
            (true, false)
        );
        // Retiring the driven car drops its entry so a later sample starts fresh.
        assert!(stab.forget(driven));
        assert_eq!(stab.len(), 0);
        assert_eq!(
            stab.step(driven, auto_wipe, false, false, t0 + Duration::from_millis(450)),
            (false, false)
        );
    }

    #[test]
    fn horn_relay_plays_300ms_slices_every_250ms_and_stops_cleanly() {
        let mut h = HornRelay::default();
        assert_eq!(h.step(false, 0.0), HornAction::None);
        assert_eq!(h.step(true, 10.0), HornAction::Play(300));
        assert_eq!(h.step(true, 100.0), HornAction::None);
        assert_eq!(h.step(true, 259.0), HornAction::None);
        assert_eq!(h.step(true, 260.0), HornAction::Play(300));
        assert_eq!(h.step(false, 300.0), HornAction::Stop);
        assert_eq!(h.step(false, 350.0), HornAction::None);
    }

    #[test]
    fn reassert_edge_holds_headlights_on_mismatch_only() {
        let mut e = ReassertEdge::default();
        assert_eq!(e.step_hold(true, None, 0.0, 250.0), Some(true));
        assert_eq!(e.step_hold(true, Some(false), 100.0, 250.0), None);
        assert_eq!(e.step_hold(true, Some(true), 250.0, 250.0), None);
        assert_eq!(e.step_hold(true, Some(false), 500.0, 250.0), Some(true));
        assert_eq!(e.step_hold(true, None, 750.0, 250.0), None);
        assert_eq!(e.step_hold(false, None, 800.0, 250.0), Some(false));
    }

    #[test]
    fn post_exit_grace_sends_immediately_on_change_and_stops_after_steady_or_15s() {
        let car = Guid { low: 7, high: 9 };
        let t0 = Instant::now();
        let on = PostExitStatus {
            engine: true,
            lights_flags: light_flags::HEADLIGHTS,
            siren: 0,
        };
        let off = PostExitStatus {
            engine: false,
            lights_flags: 0,
            siren: 0,
        };

        // Case 1: Door open on exit, shuts at 1 s, steady closed for 2 s -> stops at 3 s.
        let mut g = PostExitGrace::start(car, t0, Some(0b0000_0001), Some(on));
        assert!(g.is_poll_due(t0));
        assert_eq!(
            g.step(0b0000_0001, on, t0),
            PostExitAction::Send { changed: false }
        );
        g.mark_sent(t0);
        // Door shuts at 100 ms -> immediate send with changed=true (before 250 ms cadence).
        assert_eq!(
            g.step(0, on, t0 + Duration::from_millis(100)),
            PostExitAction::Send { changed: true }
        );
        g.mark_sent(t0 + Duration::from_millis(100));
        // Lights turn off at 200 ms -> immediate send resets 2 s steady window.
        assert_eq!(
            g.step(0, off, t0 + Duration::from_millis(200)),
            PostExitAction::Send { changed: true }
        );
        g.mark_sent(t0 + Duration::from_millis(200));
        // Still waiting at 1.9 s after last change (2.1 s total).
        assert_eq!(
            g.step(0, off, t0 + Duration::from_millis(2100)),
            PostExitAction::Send { changed: false }
        );
        g.mark_sent(t0 + Duration::from_millis(2100));
        assert_eq!(g.sent_count(), 4);
        // Steady closed >= 2 s after last change (2.2 s total) -> stops cleanly.
        assert_eq!(
            g.step(0, off, t0 + Duration::from_millis(2200)),
            PostExitAction::Stop(PostExitStopReason::DoorsClosedSteady)
        );

        // Case 2: Door stays open -> capped at 15 s.
        let mut g2 = PostExitGrace::start(car, t0, Some(0b0000_0001), Some(on));
        assert_eq!(
            g2.step(0b0000_0001, on, t0 + Duration::from_secs(14)),
            PostExitAction::Send { changed: false }
        );
        assert_eq!(
            g2.step(0b0000_0001, on, t0 + Duration::from_secs(15)),
            PostExitAction::Stop(PostExitStopReason::MaxDurationReached)
        );
    }

    #[test]
    fn local_owner_sync_arms_post_exit_grace_on_exit_and_cancels_on_other_driver() {
        let car = Guid { low: 11, high: 22 };
        let t0 = Instant::now();
        let mut sync = LocalOwnerSync::default();
        let driven = VehicleSwitchSample {
            doors: 0b0000_0001,
            engine: true,
            lights: Some(VehicleLights {
                flags: light_flags::HEADLIGHTS,
                siren: 0,
            }),
        };
        sync.note_driver_sample(car, driven);
        assert!(!sync.grace_active());

        // Driver exits: grace arms and immediately sends on door-shut edge.
        let shut = VehicleSwitchSample {
            doors: 0,
            engine: true,
            lights: Some(VehicleLights::default()),
        };
        let sent = sync.poll_post_exit(car, false, t0, || shut);
        assert_eq!(sent, Some(shut));
        assert!(sync.grace_active());

        // Another driver sits in seat -1 -> grace stops immediately.
        let none = sync.poll_post_exit(car, true, t0 + Duration::from_millis(200), || shut);
        assert_eq!(none, None);
        assert!(!sync.grace_active());
    }

    /// A game host for tests: it records the natives called and answers
    /// each with 0, or with what [`fake_host::answer`] set for it.
    pub(crate) mod fake_host {
        use super::*;
        use std::cell::RefCell;
        use std::ffi::{c_char, c_void};
        use larp_mod_api::{Api, CommandFn, RawPad, RawRow, ScriptStartFn, TickFn, VERSION};

        #[derive(Default)]
        pub struct Host {
            pub siren_on: bool,
            pub calls: Vec<(u64, Vec<u64>)>,
            pub answers: std::collections::HashMap<u64, u64>,
        }

        thread_local! {
            pub static HOST: RefCell<Host> = RefCell::new(Host::default());
        }

        extern "C" fn invoke(hash: u64, args: *const u64, count: u32, out: *mut u64) -> bool {
            HOST.with_borrow_mut(|h| {
                let slice = if count == 0 {
                    &[]
                } else {
                    unsafe { std::slice::from_raw_parts(args, count as usize) }
                };
                h.calls.push((hash, slice.to_vec()));
                unsafe {
                    std::ptr::write_bytes(out, 0, 4);
                }
                if let Some(&value) = h.answers.get(&hash) {
                    unsafe {
                        out.write(value);
                    }
                }
                if hash == IS_VEHICLE_SIREN_ON {
                    unsafe {
                        out.write(u64::from(h.siren_on));
                    }
                }
                true
            })
        }

        extern "C" fn native_exists(_hash: u64) -> bool {
            true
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
        unused!(ticks() -> u64);
        unused!(command(_name: *const c_char, _command: CommandFn, _user: *mut c_void) -> ());
        unused!(reply(_text: *const c_char) -> ());
        unused!(panel(_surface: u32, _columns: u16, _rows: *const RawRow, _count: u32) -> bool);
        unused!(hide(_surface: u32) -> ());
        unused!(notify(_text: *const c_char, _ms: u32) -> ());
        unused!(toggle(_on: bool) -> ());
        unused!(pad(_out: *mut RawPad) -> bool);
        unused!(data() -> *const c_char);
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
            native_exists,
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

        pub fn test_mod() -> Mod {
            HOST.with_borrow_mut(|h| *h = Host::default());
            Mod::new(&API, "vehicle-lights-test").unwrap()
        }

        pub fn take_calls() -> Vec<(u64, Vec<u64>)> {
            HOST.with_borrow_mut(|h| std::mem::take(&mut h.calls))
        }

        /// What the native `hash` gives from now on.
        pub fn answer(hash: u64, value: u64) {
            HOST.with_borrow_mut(|h| h.answers.insert(hash, value));
        }

        pub fn set_siren_on(on: bool) {
            HOST.with_borrow_mut(|h| h.siren_on = on);
        }
    }

    #[test]
    fn takeover_resets_only_applied_overrides_and_leaves_untouched_cars_alone() {
        let m = fake_host::test_mod();
        let car = Guid { low: 41, high: 42 };
        let t0 = Instant::now();

        // Untouched car: stop_horn_and_reset emits zero native calls.
        let mut untouched = VehicleLightsApplied::default();
        untouched.stop_horn_and_reset(&m, car);
        assert!(fake_host::take_calls().is_empty());

        // Daylight all-off copy: apply forced headlights off; takeover restores headlights
        // to neutral (0) and clears high beams without touching indicators/brake/siren/horn.
        let mut day = VehicleLightsApplied::default();
        apply(&m, car, Some(VehicleLights::default()), true, &mut day, t0);
        let _ = fake_host::take_calls();
        day.stop_horn_and_reset(&m, car);
        let calls = fake_host::take_calls();
        assert!(calls.iter().any(|(h, a)| *h == SET_HEADLIGHT_STATE_OF_VEHICLE && a[2] == 0));
        assert!(calls.iter().any(|(h, a)| *h == n::SET_VEHICLE_LIGHTS && a[2] == 0));
        assert!(calls.iter().any(|(h, a)| {
            *h == SET_LIGHTS_STATE && a[2] == u64::from(LIGHT_HASH_HIGH_BEAMS) && a[3] == 0
        }));
        assert!(calls.iter().any(|(h, a)| *h == SET_VEHICLE_FULLBEAM && a[2] == 0));
        assert!(!calls.iter().any(|(h, _)| {
            *h == SET_VEHICLE_INDICATOR_LIGHTS
                || *h == SET_VEHICLE_BRAKE_LIGHTS
                || *h == SET_EMERGENCY_VEHICLE_SIREN_STATE
                || *h == n::SET_SIREN_WITH_NO_DRIVER
                || *h == SET_VEHICLE_SIREN
                || *h == STOP_VEHICLE_HORN
        }));
        // Second call after reset is a complete no-op.
        day.stop_horn_and_reset(&m, car);
        assert!(fake_host::take_calls().is_empty());

        // Fully active copy (lights, high beams, hazards, brake, siren 3, horn):
        // takeover puts every channel back to neutral.
        let mut active = VehicleLightsApplied::default();
        let all = VehicleLights {
            flags: light_flags::HEADLIGHTS
                | light_flags::HIGH_BEAMS
                | light_flags::BRAKE_LIGHTS
                | light_flags::INDICATOR_LEFT
                | light_flags::INDICATOR_RIGHT
                | light_flags::SIREN
                | light_flags::HORN,
            siren: 3,
        };
        fake_host::set_siren_on(false); // unconfirmed siren level 3
        apply(&m, car, Some(all), true, &mut active, t0);
        let _ = fake_host::take_calls();

        active.stop_horn_and_reset(&m, car);
        let reset_calls = fake_host::take_calls();
        assert!(reset_calls.iter().any(|(h, _)| *h == STOP_VEHICLE_HORN));
        assert!(reset_calls.iter().any(|(h, a)| *h == SET_HEADLIGHT_STATE_OF_VEHICLE && a[2] == 0));
        assert!(reset_calls.iter().any(|(h, a)| *h == n::SET_VEHICLE_LIGHTS && a[2] == 0));
        assert!(reset_calls.iter().any(|(h, a)| {
            *h == SET_LIGHTS_STATE && a[2] == u64::from(LIGHT_HASH_HIGH_BEAMS) && a[3] == 0
        }));
        assert!(reset_calls.iter().any(|(h, a)| *h == SET_VEHICLE_FULLBEAM && a[2] == 0));
        for hash in [
            LIGHT_HASH_HAZARD,
            LIGHT_HASH_INDICATOR_LEFT,
            LIGHT_HASH_INDICATOR_RIGHT,
        ] {
            assert!(
                reset_calls.iter().any(|(h, a)| {
                    *h == SET_LIGHTS_STATE && a[2] == u64::from(hash) && a[3] == 0
                }),
                "expected channel {hash:#x} cleared"
            );
        }
        assert!(reset_calls.iter().any(|(h, a)| {
            *h == SET_VEHICLE_INDICATOR_LIGHTS && a[2] == 1 && a[3] == 0
        }));
        assert!(reset_calls.iter().any(|(h, a)| {
            *h == SET_VEHICLE_INDICATOR_LIGHTS && a[2] == 0 && a[3] == 0
        }));
        assert!(reset_calls.iter().any(|(h, a)| *h == SET_VEHICLE_BRAKE_LIGHTS && a[2] == 0));
        assert!(reset_calls.iter().any(|(h, a)| {
            *h == SET_EMERGENCY_VEHICLE_SIREN_STATE && a[2] == 0
        }));
        assert!(reset_calls.iter().any(|(h, a)| *h == n::SET_SIREN_WITH_NO_DRIVER && a[2] == 0));
        assert!(reset_calls.iter().any(|(h, a)| *h == SET_VEHICLE_SIREN && a[2] == 0));
    }

    #[test]
    fn patrol_sirens_continue_independently_and_release_on_exit() {
        let m = fake_host::test_mod();
        let now = Instant::now();
        let lights = VehicleLights {
            flags: light_flags::SIREN,
            siren: 5,
        };
        let mut cars = [VehicleLightsApplied::default(); 5];
        for (i, app) in cars.iter_mut().enumerate() {
            let car = Guid {
                low: i as u64 + 1,
                high: 1,
            };
            apply(&m, car, Some(lights), true, app, now);
            fake_host::take_calls();
            assert!(app.patrol_siren(&m, car, true, now));
            let first = fake_host::take_calls();
            assert_eq!(first.len(), 1);
            assert_eq!(first[0].0, PLAY_VEHICLE_HORN_FOR_DURATION);
            assert_eq!(first[0].1[2], 3000);
            assert!(app.patrol_siren(&m, car, true, now + Duration::from_secs(2)));
            assert!(fake_host::take_calls().is_empty());
        }
        let car = Guid { low: 1, high: 1 };
        let later = now + Duration::from_millis(2750);
        assert!(cars[0].patrol_siren(&m, car, true, later));
        assert_eq!(fake_host::take_calls()[0].0, PLAY_VEHICLE_HORN_FOR_DURATION);
        cars[0].stop_horn_and_reset(&m, car);
        assert!(
            fake_host::take_calls()
                .iter()
                .any(|(h, _)| *h == STOP_VEHICLE_HORN)
        );
        assert!(!cars[0].patrol_active());
        assert!(cars[1..].iter().all(VehicleLightsApplied::patrol_active));
        let other = Guid { low: 2, high: 1 };
        assert!(!cars[1].patrol_siren(&m, other, false, later));
        assert!(!cars[1].patrol_siren(&m, other, false, later));
        let calls = fake_host::take_calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, STOP_VEHICLE_HORN);
    }

    #[test]
    fn patrol_siren_yields_to_an_actual_driver_horn_and_checks_the_handle() {
        let m = fake_host::test_mod();
        let car = Guid { low: 1, high: 1 };
        let other = Guid { low: 2, high: 1 };
        let now = Instant::now();
        let mut app = VehicleLightsApplied::default();
        let lights = VehicleLights {
            flags: light_flags::SIREN,
            siren: 5,
        };
        apply(&m, car, Some(lights), true, &mut app, now);
        fake_host::take_calls();
        assert!(!app.patrol_siren(&m, other, true, now));
        assert!(fake_host::take_calls().is_empty());
        assert!(app.patrol_siren(&m, car, true, now));
        let honk = VehicleLights {
            flags: lights.flags | light_flags::HORN,
            ..lights
        };
        apply(&m, car, Some(honk), true, &mut app, now);
        fake_host::take_calls();
        assert!(!app.patrol_active());
        assert!(!app.patrol_siren(&m, car, true, now));
        assert!(!app.patrol_siren(&m, car, false, now));
        assert!(fake_host::take_calls().is_empty());
    }

    #[test]
    fn stale_owner_clears_horn_and_stops_shared_copy_horn() {
        let horn_on = VehicleLights {
            flags: light_flags::HEADLIGHTS | light_flags::HORN,
            siren: 0,
        };
        assert_eq!(target_for_freshness(Some(horn_on), true), Some(horn_on));
        assert_eq!(
            target_for_freshness(Some(horn_on), false),
            Some(VehicleLights {
                flags: light_flags::HEADLIGHTS,
                siren: 0,
            })
        );
        assert_eq!(target_for_freshness(None, true), None);

        let m = fake_host::test_mod();
        let car = Guid { low: 51, high: 52 };
        let t0 = Instant::now();
        let mut app = VehicleLightsApplied::default();

        // Fresh owner pressing horn plays a 300 ms slice.
        apply(&m, car, Some(horn_on), true, &mut app, t0);
        let first = fake_host::take_calls();
        assert!(first.iter().any(|(h, a)| {
            *h == PLAY_VEHICLE_HORN_FOR_DURATION && a[2] == HORN_SLICE_MS as u64
        }));
        assert!(!app.matches_target(car, Some(horn_on)));

        // Owner stops sending (`fresh_owner = false`) while newest state still has HORN:
        // horn stops cleanly instead of replaying slices forever.
        apply(
            &m,
            car,
            Some(horn_on),
            false,
            &mut app,
            t0 + Duration::from_millis(300),
        );
        let stale1 = fake_host::take_calls();
        assert!(stale1.iter().any(|(h, _)| *h == STOP_VEHICLE_HORN));
        assert!(!stale1.iter().any(|(h, _)| *h == PLAY_VEHICLE_HORN_FOR_DURATION));

        apply(
            &m,
            car,
            Some(horn_on),
            false,
            &mut app,
            t0 + Duration::from_millis(700),
        );
        let stale2 = fake_host::take_calls();
        assert!(!stale2.iter().any(|(h, _)| {
            *h == PLAY_VEHICLE_HORN_FOR_DURATION || *h == STOP_VEHICLE_HORN
        }));
    }

    #[test]
    fn apply_siren_fallback_off_commands_zero_and_clears_driverless() {
        let m = fake_host::test_mod();
        let car = Guid { low: 61, high: 62 };
        let t0 = Instant::now();
        let mut app = VehicleLightsApplied::default();
        let on3 = VehicleLights {
            flags: light_flags::SIREN,
            siren: 3,
        };
        let off = VehicleLights::default();

        // Fallback `IS_VEHICLE_SIREN_ON` returns true (1) when level 3 is applied.
        fake_host::set_siren_on(true);
        apply(&m, car, Some(on3), true, &mut app, t0);
        let set_calls = fake_host::take_calls();
        assert!(set_calls.iter().any(|(h, a)| {
            *h == SET_EMERGENCY_VEHICLE_SIREN_STATE && a[2] == 3
        }));
        assert!(set_calls.iter().any(|(h, a)| *h == n::SET_SIREN_WITH_NO_DRIVER && a[2] == 1));
        assert!(set_calls.iter().any(|(h, a)| *h == SET_VEHICLE_SIREN && a[2] == 1));

        // Turning siren off sends level 0 AND clears SET_SIREN_WITH_NO_DRIVER(false).
        fake_host::set_siren_on(false);
        apply(
            &m,
            car,
            Some(off),
            true,
            &mut app,
            t0 + Duration::from_millis(200),
        );
        let off_calls = fake_host::take_calls();
        assert!(off_calls.iter().any(|(h, a)| {
            *h == SET_EMERGENCY_VEHICLE_SIREN_STATE && a[2] == 0
        }));
        assert!(off_calls.iter().any(|(h, a)| *h == n::SET_SIREN_WITH_NO_DRIVER && a[2] == 0));
        assert!(off_calls.iter().any(|(h, a)| *h == SET_VEHICLE_SIREN && a[2] == 0));

        // Even when level 3 is never confirmed by readback (`IS_VEHICLE_SIREN_ON` stays false),
        // turning siren off STILL commands level 0 and clears SET_SIREN_WITH_NO_DRIVER(false).
        let mut unconfirmed = VehicleLightsApplied::default();
        fake_host::set_siren_on(false);
        apply(&m, car, Some(on3), true, &mut unconfirmed, t0);
        let _ = fake_host::take_calls();
        apply(
            &m,
            car,
            Some(off),
            true,
            &mut unconfirmed,
            t0 + Duration::from_millis(200),
        );
        let unconfirmed_off = fake_host::take_calls();
        assert!(unconfirmed_off.iter().any(|(h, a)| {
            *h == SET_EMERGENCY_VEHICLE_SIREN_STATE && a[2] == 0
        }));
        assert!(unconfirmed_off.iter().any(|(h, a)| {
            *h == n::SET_SIREN_WITH_NO_DRIVER && a[2] == 0
        }));
        assert!(unconfirmed_off.iter().any(|(h, a)| *h == SET_VEHICLE_SIREN && a[2] == 0));
    }

    #[test]
    fn absent_lights_block_from_old_sender_applies_nothing() {
        let m = fake_host::test_mod();
        let car = Guid { low: 71, high: 72 };
        let t0 = Instant::now();
        let mut app = VehicleLightsApplied::default();

        // Old sender omits VL01 -> `None` -> zero native calls (headlights stay under game AUTO).
        apply(&m, car, None, true, &mut app, t0);
        assert!(fake_host::take_calls().is_empty());
        assert!(app.matches_target(car, None));
        app.stop_horn_and_reset(&m, car);
        assert!(fake_host::take_calls().is_empty());

        // New sender sending explicit all-off (`Some(default)`) DOES force lights off.
        apply(
            &m,
            car,
            Some(VehicleLights::default()),
            true,
            &mut app,
            t0 + Duration::from_millis(50),
        );
        let calls = fake_host::take_calls();
        assert!(calls.iter().any(|(h, a)| *h == SET_HEADLIGHT_STATE_OF_VEHICLE && a[2] == 1));
        assert!(calls.iter().any(|(h, a)| *h == n::SET_VEHICLE_LIGHTS && a[2] == 1));
    }
}
