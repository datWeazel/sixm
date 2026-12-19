# Vehicle script ticks

`veh_spawn_tick` (inlined 0x2365–0x345f, with completion paths 0x3ca2–0x3eb9) processes deletion and deferred deletion of the previous vehicle, then requests a model and tracks the vehicle pool while the creation request completes. The pool snapshot contains one bit per slot; timeouts are 300 and 600 ticks. The game creation-request function at 0x71dd370 takes a request buffer, result buffer, and status pointer. Its request-field meanings and result-buffer layout are inferred from call sites rather than a recovered game type.

`veh_item_tick` (0x345f–0x421b, including paths at 0x36af, 0x3fcd and 0x40c1) periodically requests the vehicle text resource, chooses the nearest RGB paint, processes customisation and schedules category/list scans. The RGB channels are weighted 3:4:2 in packed B:G:R order. `vc_rows` and `vc_fill` receive the resolved vehicle object and its data object.

`veh_look_tick` (0x421b–0x4846, including sound queue branches at 0x47de–0x4846) periodically reapplies invincibility and tyre settings and handles dirt changes and wash requests. All three entry points are static `void` functions without arguments, called in spawn, item, look order on the script thread.

Open question: the game-side names and precise types of the vehicle creation request and its status codes are not independently known; their observed offsets and values are retained. The generated vehicle row's first eight bytes are the requested model value, while its flag byte is at offset 0x0d.
