# Script hook reconstruction

- `script_hook` 0x1d0–0x625a: one execution per frame on the script thread. It records the hook visit, samples UI activity, suppresses non-menu control hashes, dispatches queued sounds, teleport and the inlined ticks, runs a triggered probe, and requests UI textures. Game native 0x6fc45c0 determines UI activity; 0x7031c70 suppresses controls; 0x71193b0 requests texture dictionaries. Control arrays retain original order and six excluded hashes.
- `script_sounds` 0x35a–0x466: dispatch due sound slots through game function 0x2312970 and log event 5. The notification queue append is inlined at the tail of `notification_request` (0xe1d–0xeae) exactly as in the original; the queued notification hash is 0x45021b6f.
- `notification_request` 0x4b6–0xeae: handles ten notification examples. Game calls: 0x5712040 help, 0x5712480 timed help, 0x5712b80 ticker, 0x5712bc0 toast, 0x5711eb0 update banner, 0x5711c60 central message, 0x367a5c0 objective text, and native handlers 0x7152620/0x7162180/0x7162260. Payload fields with unknown meaning remain described by offsets in the local storage union.
- `hello_tick` 0x46c–0x4b6; `flood_tick` 0xeae–0x1677; `water_tick` 0x1677–0x174d with cold blocks at 0x21d5 and 0x2df1–0x321c; `wind_tick` 0x174d–0x1b03; `postfx_tick` 0x1b03–0x1ca1; `time_tick` 0x1ca1–0x2365 with cold block 0x2e7a. See the corresponding included source and its author's notes for game addresses and fidelity.
- `veh_spawn_tick` 0x2365–0x345f, with completion paths 0x3ca2–0x3eb9; `veh_item_tick` 0x345f–0x421b, including cold paths 0x36af, 0x3fcd and 0x40c1; `veh_look_tick` 0x421b–0x4846. See `hook_vehicle.md` for game addresses and fidelity.
- `esp_tick` 0x4847–0x60e2, with cold path 0x6246–0x625a; `esp_skel_of` 0x5164–0x527c, 0x58fe–0x594b and 0x5bb3–0x5f3d. See included source for game addresses and fidelity.
- `esp_line` 0x15790–0x15a77: rejects short/out-of-range lines, computes rectangle center, thickness and polynomial angle; native 0x6f7f960 queues the primitive, then writes the optional origin index into the selected game draw buffer. It consumes one line budget even if the draw did not queue.

## Fidelity and uncertainties

The ESP angle polynomial follows the original coefficients; scalar floating-point evaluation and the original fused instructions may differ in last bits. Tick-specific fidelity and any incomplete work must be taken from the individual source and its notes. Buffer layout and engine notification structures are inferred from the exact stores and call sites, not external type information.

## Foundation requests

None for the core hook. Tick-specific dependencies are recorded by their owners.
