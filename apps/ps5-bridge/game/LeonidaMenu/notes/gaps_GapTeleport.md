# GapTeleport — teleport_tick size gap analysis

Scope: `teleport_tick` 0x6260 + all inlined statics. Files: `src/teleport.c`,
`src/teleport_*.inc`. Walked against `raw/LeonidaMenu.disasm.txt` (0x6260–0xc392) and rebuilt in
private copies (full LTO, same toolchain/flags).

## Result

| build | teleport_tick | vs original 24882 |
|---|---|---|
| before this pass (vector `memset`/`memcpy`, cached preview pointer) | 22422 | −9.9 % |
| repo after Main's loop `memset`/`memcpy` + GapScan's inline `preview_get` | 25304 | +1.7 % |
| **+ this pass' second `preview_get()` in case 15** | **25880** | **+4.0 %** |
| same, with `hero_vehicle`/`objective_pos` kept out of line (original codegen) | **25481** | **+2.4 %** |

The last row is the faithful one: the original emits both helpers as separate functions
(0x12c90 / 0x13330) and calls them; LTO inlines them into the rebuild.

## Changes made (my files)

**`teleport_request` case 15: fetch the preview state twice.** The original calls the accessor
once for the count guard and again for the row pointer, so it carries two inline copies of the
magic check + 0x550 clear (0xbb64 → clear at 0xbbac; 0xbd17 → clear at 0xbd31). The C cached
`PreviewState* preview` in a local, so the rebuild had 9 of the original's 10 clear copies
(counted by the `[+ 0x540]` 16-byte tail store: orig 10 — 8 in `preview_refresh`
0x967c…0xa17c, 2 in case 15; rebuild was 9, now 10). New code:

```c
if (g_tpPlace < 0) break;
if ((uint32_t)g_tpPlace >= (uint32_t)preview_get()->count) break;
uint8_t* record = (uint8_t*)preview_get() + 0x10 + (intptr_t)g_tpPlace * 0x28;
```

This is a real logic/wire-up fix, not cosmetics: the second call re-runs the magic check, i.e.
the row pointer is taken from a *re-validated* state, as in the original.

`clang-format` applied to `src/teleport.c` and `src/teleport_model.inc` (only function-pointer
cast spacing was off).

## Remaining +4.0 % → +2.4 %: `hero_vehicle` / `objective_pos` inlining

`compare_consts` reports for `teleport_tick`: extra `0x719f040`, `0x6f5d2e0`, `0x1857a152`,
and for the two helpers "rebuilt 0" with exactly those immediates missing — i.e. the helpers
ceased to exist as symbols.

Evidence that the original did **not** inline them:
- `hero_vehicle` @0x12c90 (291 B), one call site: 0xba3a inside `teleport_tick`.
- `objective_pos` @0x13330 (279 B), one call site: 0xbed4 inside `teleport_tick`.
- no address-taken reference anywhere (`grep '12c90|13330'` in the disassembly finds only the
  two calls and the definition labels).

Verified by experiment (private copy, nothing else changed):

```c
__attribute__((noinline)) uint64_t hero_vehicle(uint64_t* position, uint64_t* vehicle);
__attribute__((noinline)) uint64_t objective_pos(uint32_t* out);   /* runtime.c, both `t` after link */
```

→ `teleport_tick` 25880 → **25481 (+2.4 %)**, `hero_vehicle` 285 B, `objective_pos` 216 B.
Requested from Main (runtime.c is not mine). `objective_pos` is 216 B vs the original's 279 B —
a separate Runtime-side shape question, but it does not affect `teleport_tick`.

An instruction-level LCS of the two functions (anchored on the 121 game-handler immediates)
confirms the accounting: total +270 instructions, of which +233 sit in the two hunks that
contain the inlined `hero_vehicle`/`objective_pos` bodies (new 0x1e19a hunk +156, new 0x1cf29
hunk +77); matched gaps sum to ~0. No other region of the function is materially larger.
`preview_refresh` matches to +6 B over its 0xb00-byte span (8 clear anchors in both).

## Blocks re-verified in this pass (no change needed)

Order of blocks at entry (0x6260) is outfit → wd → wv → bs → model → preview → label → tp_update
→ warp → teleport_request, confirmed by the state predicates at each boundary
(0x663a `g_wd.active`, 0x6f7c `g_wvScan`, 0x7801 `g_bsScan`, 0x79da `g_mdl.state`,
0x94d5 preview rows, 0xa194 `g_lbl`, 0xa33a `g_tp.active`, 0xade8 `g_warp.active`,
0xb44e `g_tpReq`).

- `tp_update`: `active == 1` gate → PLAYER_PED_ID → GET_ENTITY_COORDS(…,1) →
  GET_VEHICLE_PED_IS_IN(…,0) → entity swap (`r12/r13`) and `in_vehicle = (ent != ped)`
  (0xa49b–0xa4b1); `phase == 1` → SCENE_READY; `!ready && ++phase_frames < 0x97` →
  8-arg SET_ENTITY_POSITION `{target, stream_z, heading}` (0xab50); else `tp_finish`
  (inlined at 0xa52b in the original, called here). Probe path: GROUND_PROBE
  `{x, y, probe_z}`; `found == 1 && in_vehicle` → `obj->0x30 == 2 && (obj->0xfa-9) < 2` +
  VEHICLE_NODE retry `heading *= 0.01745329f`, `probe_z = node.z + 3`; else
  SCENE_START/SCENE_LOAD, `phase = 1`; 901-frame fallback + `sound(6)`;
  COLLISION_READY ≥ 16 frames → `probe_z >= 999` fallback with `sound(6)`, else
  `probe_z = 1000`, counter reset; REQUEST_STREAMING.
- `warp_tick`: early-out via `g_noShuffle` SET_PED_CONFIG_FLAG(0x33, in-vehicle) refresh
  (0xb024–0xb15d); `attempts` → 0x61E3F9C208A4F29D only when `seat > 14 || !seats ||
  (seats[0x88+4*seat] & 0x1ffff) == 0x1ffff`; `active == 15 && occupant != 0x1ffff &&
  occupant != local_ped[0x9c] & 0x1ffff` → ped-pool HANDLE_FROM_ENTITY + coordinates
  `pos + cell*32 ∓ forward*3` (0x2fb90 = {−3.0, +3.0}) + `z + 1.0f` + 0x6f753e0(…, 1e9),
  then `attempts = 1`; else-if occupant == local → `active = 0`; `++active >= 0x1f` →
  `tp_start_floor(x, y, z + 1)`.
- `teleport_request`: two jump tables (6..9 at 0x2fcc8, 10..15 at 0x2fcd8); case 6 stores
  `g_tpSaved` + `sound(3)` (0x45021b6f = kMenuSound[3]); case 7 inlined `tp_start_floor`
  with the 1e9 heading reset; case 8 `sqrt(fx²+fy²) < 0.01` abort, 25 m ray,
  `dist − 1 < 1` abort; case 9 inline nearest-vehicle/seat search; case 10 `hero_vehicle`;
  case 11 waypoint blip (`+0x14a` hidden, `+0xd0` coords); case 12 `objective_pos`;
  case 13 `kPlaces` (`> 0x60d` reject, stride 0x20), case 14 `kSecrets` (`> 0x235` reject,
  stride 0x20); `vehicle->0x30 != 2` → `tp_start_floor(loc[2] + 1)`;
  `free_seat(vehicle, g_tpSeat == 1, 0) == -99` → `sound(6)`, else `warp_seat`.
- `label_refresh`: `&amp;`/`&lt;`/`&gt;` expansion with the `n + len > 47` cap and the UTF-8
  tail trim (walk back over [0x80,0xBF], drop the lead byte if still ≥0x80, keep `n` if the walk
  reaches 0). The rebuild's `0x706d6126` extra is clang folding the 5-byte `"&amp;"` copy into a
  dword store — same bytes written.
- `wd_tick`: `0x44e21c9000000000` base-variant pair (0x6de3), `remove[]` loop (0x6fb1940),
  category record `+0x20` duplicate cancel (0x6d3e), `REQUEST_VALID` (0x60383b0) gate,
  token read back from the slot (0x6e8a), single shared release + 0x8D7FC24751107432 tail.

## compare_consts residuals for teleport_tick (current tree)

orig 230 / rebuilt 237 (shared build). All accounted:

- `0x6f5d2e0`, `0x719f040`, `0x1857a152` (and the helpers' own "missing" entries): the
  `hero_vehicle`/`objective_pos` inlining above — vanishes with `noinline`.
- `0x71b2690`, `0x70d0b30`, `0x6f753e0` counts: `tp_finish` is inlined twice in the original
  (0xa52b, 0xa8a8) and called three times in the rebuild (0xad96 also present in the original).
- `0x2eee7d0` ×1: the identical state-3-timeout / state-2-retry `release + failed` tails are
  merged by clang (orig kept 0x897e and 0x92e3 apart).
- `0xc9206cac` ×4, `0x45021b6f` ×3: `sound()` sites. Counts differ only because the original
  tail-merges all four queue slots into one store block (0xba5f) while the rebuild keeps them
  per site; both have 20 `sound()` uses (16 inlined + 4 calls, orig 17 + 3 — the difference is
  merged tails, verified by the `0x2312970` direct-play count being 10 in both).
- `0xb506570` vs `0xb5065bc`: same address (slots / slots+0x4c); the rebuild folds the base into
  the displacement (`mov eax, [rcx+0xb5065bc]`).
- `0x1ffff` ×1: register-pressure CSE of the warp occupant mask (orig reloads it 7×,
  rebuild 4×); the pool loop `not eax; test eax, 0x1ffff` is identical.
- `0xffffeeef` vs `0xeeeeeeef` + `0x8888888`: `m->ticks % 30 == 0` strength reduction
  (orig 0x7a9f `imul −0x1111; ror ax; cmp 0x888`, rebuild `imul 0xeeeeeeef; add 0x8888888`).
- `0x3ffffff`, `0x7fffffe0` family: vectoriser tail masks of the same wv/bs dedupe loops.
- `0x7fffeffffe` (+ `lea rdi, [rdi-0x100001]`): `create_ped`'s
  `ref > 0x100000 && !(ref >> 39)` vtable guard compiled as a range test.
- `0xffffff9d` (−99): `cmp eax, -0x63` after `free_seat`; present in both, one path uses the
  8-bit form.

## Remaining uncertainty

Only the `noinline` request; no open logic questions in this group. (At the time of writing the
shared tree did not build — `src/gfx.c`: 3 errors — so the numbers above are from a private copy
of the tree as of GapScan's `preview_get` change plus this pass' edit.)
