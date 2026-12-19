# Teleport tick

`teleport_tick` (0x6260–0xc392) executes the following in order. Addresses are payload VAs; game addresses below are absolute runtime addresses for PPSA38500 01.002.001.

- `outfit_tick` (0x6260–0x6639, 0x6c3f–0x6d3f): consumes outfit requests, starts the appearance operation, polls it for up to 301 ticks, applies it to the current ped, releases it and sounds success or failure. Game calls: 0x707c1d0 PLAYER_PED_ID, 0x6f5d2e0 GET_ENTITY_COORDS, 0xaccc70 entity-to-object, 0x2ec0430 create appearance request, 0x1d07e80 start request, 0x6fadd30 test request, 0x6facbf0 apply request, 0x2eee7d0 release request.
- `wd_tick` (0x663a–0x6f7b, including cold branches): applies wardrobe items and variants and polls the appearance request. Game calls and offsets are identified in `offsets.h`; it also uses the shared player/appearance natives above.
- `wv_scan` (0x6f7c–0x7800 plus cold branches): scans clothing variant choices, labels them and queues changes on page 0x1a. Game calls and data are identified in `offsets.h`.
- `bs_scan` (0x7801–0x79d9, 0x7c96–0x7ffb, 0x800e–0x8b3e, interspersed cold branches): scans and sorts body-style categories and queues page 0x1b selections. Static storage is the original `bs_scan.key` and `bs_scan.n`; game addresses are in `offsets.h`.
- `model_tick` (0x79da–0x7c91, 0x88a2–0x94d4): requests and loads models, creates or switches peds, and handles retries and model release. `model_entity_pointer` (0x8d03–0x8e09) resolves entity handles; `model_registry_index` (0x88c0–0x8f31) resolves the model registry; `create_ped` (0x8f31–0x91aa) fills the static ped-creation request. Game addresses are in `offsets.h`.
- `preview_refresh_state` and `preview_refresh` (0x94d5–0xa18f): initialize the preview scratch area and refresh changed localized preview names; game 0x3d1dc90 looks up a label by hash.
- `label_refresh` (0xa194–0xa339): resolves pending cached label hashes via 0x3d1dc90, escapes XML special characters, truncates at UTF-8 boundaries and marks updated entries.
- `tp_update` (0xa33a–0xade7): progresses collision/ground and scene streaming, relocates the player or current vehicle, and finishes or times out. Handler addresses are in `offsets.h`; `tp_finish` is in runtime.c.
- `warp_tick` (0xade8–0xb44d): maintains the no-shuffle flag, checks seat occupancy, displaces an existing occupant after 15 ticks and falls back to floor teleport after 30 ticks. Game calls: 0x707c1d0 PLAYER_PED_ID, 0x6eeeb50 GET_VEHICLE_PED_IS_IN, 0x703ee80 SET_PED_CONFIG_FLAG, 0x4029d0 vehicle occupancy lookup, 0xc962f0 object-to-entity, 0x6eed140 seat operation, 0x6f753e0 entity positioning; data pointers 0xe0dbcb0 and 0xe0ece80.
- `teleport_request` (0xb44e–0xc392): saves/restores position, raycasts forward, finds an eligible vehicle/seat, chooses hero or preview vehicles, and handles waypoint, objective, place and secret requests. Runtime helpers: `hero_vehicle`, `pv_alive`, `vehicle_at`, `free_seat`, `warp_seat`, `tp_start_floor`, `tp_start_street`, `objective_pos`, `tp_start_place`, `sound`. Game calls: 0x707c1d0 PLAYER_PED_ID, 0x6f5d2e0 GET_ENTITY_COORDS, 0x6eeeb50 GET_VEHICLE_PED_IS_IN, 0xaccc70 entity lookup, 0x70d06f0 start raycast, 0x70cf0a0 raycast result; data pointers 0xe0dbcb0, 0xdc27180 and 0xb392958.

## Fidelity and uncertainties

The implementation follows the disassembled state transitions and original native slot ABI, with game object and registry offsets specific to this binary build. Several internal game-call semantic names are inferred from use, not debug information. The static inlined routines are separated into include files to preserve their ownership while compiling as one translation unit. Exact structure typing and ABI details of internal appearance operations remain inferred; no live-game validation has been performed.

## Foundation requests

None pending for this module. `LabelEntry` requires hash, ready and 48-byte text; `WarpState` requires x/y/z at +0x18/+0x1c/+0x20, as supplied by Foundation.
