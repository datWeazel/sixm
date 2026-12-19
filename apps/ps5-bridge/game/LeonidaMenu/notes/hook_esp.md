# ESP hook

`esp_tick` is inlined into `script_hook` at 0x4847–0x60e2, with an exit at 0x6246–0x625a. The hook keeps the 40 nearest eligible peds, extrapolates the previous camera frame unless anchoring or a camera discontinuity disables it, projects skeleton joints or fallback bounds, and draws snap lines, boxes, bones and a head ring. `g_espVisible` is a screen intersection filter, not an occlusion test. `esp_line` owns clipping, anchoring and the draw budget.

`esp_skel_of` is inlined at 0x5164–0x527c, 0x58fe–0x594b and 0x5bb3–0x5f9c. Its sixteen-entry round-robin cache keys on the definition pointer, bone array and bone count. It retains up to forty named `SKEL_` bones, walks ancestors to connect each bone to a previously retained one, and records `SKEL_Head` separately. Skeleton definition and pose layouts are inferred from accesses; their game-side type names are unknown.

The camera frame, ped-pool, state-byte and anchor-buffer addresses are specific to PPSA38500 01.002.001 and are listed in `offsets.h`. The 0x0b4f6398 byte table classifies entries 5 and 6 as excluded when dead peds are disabled; its broader meaning is unknown. The model classification value 0xf6a70676 is the human-only filter used when animals are disabled.

## Residual fidelity uncertainties

- Projection is reconstructed from scalarized AVX operations. The camera basis, depth sign and screen coordinates have not been compared against live game output; FMA rounding, unordered floating-point comparisons and signed zero can differ from the original instructions.
- The fallback rectangle is inferred from the projected local Z endpoints (-1.0 and 0.9) and is also used for skeletons with fewer than four projected joints. Edge cases involving invalid joint mappings, non-finite transforms or a partially visible skeleton have not been validated against the original.
- `g_espDepth` retains the last successful projected depth; the head radius separately retains the depth observed while processing the head joint. The exact behavior when a head mapping is valid but behind the camera remains inferred.
- Anchor entries and the head-ring geometry are reconstructed from the vector lane operations and have not been verified in a live frame. Skeleton struct field semantics are inferred from offsets, not game type information.
