# Teleport state progression

`tp_update` reconstructs the inlined `teleport_tick` block 0xa33a–0xade8, including its internal out-of-line branch targets. The earlier teleport request dispatcher, including saving and restoring `g_tpSaved`, setting `g_tpHasSaved`, and selecting `g_tpSeat`, is outside this block; it initializes the state through the start helpers or constructs the same initial state. This block does not read those globals.

## State fields and Foundation rename request

The split globals are logically one `TeleportState`. Suggested names, preserving types and order in `src/globals.h`:

| Current | Suggested | Meaning |
|---|---|---|
| `active` | `active` | Exactly 1 enables progression; cleared if the player entity is unavailable or on finish. |
| `phase` | `phase` | 1 waits for the destination scene; all other values probe ground. |
| `field3` | `collision_ready_frames` | Consecutive positive collision-ready observations during probing. |
| `field4` | `phase_frames` | Failed ground-probe count or scene-wait count, reset on entry to phase 1. |
| `field5` | `scene_handle` | Scene request handle returned by 0x6fd8050. |
| `field6`, `field7` | `target_x`, `target_y` | Requested XY; may be replaced by a vehicle-node result. |
| `field8` | `heading` | Heading passed to the position handler; node heading is converted from degrees to radians. Start helpers may use 1e9 as a sentinel. |
| `field9` | `probe_z` | Ground query height; retries at 1000 after collision is ready, or at node Z + 3. |
| `field10` | `stream_z` | Height used for collision/streaming requests and temporary positioning. |
| `x`, `y`, `z` | `fallback_x`, `fallback_y`, `fallback_z` | Fallback position selected by the start helper; not always the player's original location. |
| `field14` | `ground_z` | Most recently accepted ground height, used after scene loading. |

## Phases

* Inactive: no calls. If active, fetch the player, issue the entity-coordinate query, and select the current vehicle if present. A null player cancels silently.
* Ground probing (phase != 1): query ground at target XY and `probe_z`. A nonzero result usually accepts the returned Z. Result 1 in a vehicle first attempts a vehicle-node lookup, except for resolved vehicle class bytes 9 or 10. A successful node lookup replaces target XY, probe height, and heading, then waits until the next frame.
* A ground hit starts a scene at XY and ground Z + 1. A nonzero handle is activated and enters phase 1 with its frame counter reset. A zero handle finishes immediately at that position.
* On ground miss, increment the phase counter; at 901 failures, finish at the fallback and play sound 6. Otherwise sample collision readiness at the streaming position. Sixteen consecutive ready results cause a second probe from Z 1000 if the prior height was below 999, or fallback with sound 6 otherwise. Continue requesting streaming and repositioning the selected entity at the streaming position each frame.
* Scene wait (phase 1): check the scene handle. While not ready, increment the counter and reposition at the streaming position for counts below 151. On readiness or timeout, finish at ground Z + 1.

`tp_finish` performs the same final entity positioning, vehicle motion reset when applicable, scene stop, and active clear as the duplicated inlined sequences. The timeout failure's original inline queue operation uses the same sound hash as `sound(6)`.

## Open questions

The native database does not identify the semantics of several scene and collision handlers; names in `offsets.h` describe their observed use, not confirmed engine names. The resolved entity bytes at +0x30 and +0xfa classify vehicles, but the precise categories represented by 9 and 10 remain unverified.
