# VerifyTeleport — teleport_tick group (0x6260–0xc392)

Group: `teleport_tick` + its inlined statics, i.e. `src/teleport.c`, `src/teleport_wd.inc`,
`src/teleport_wv.inc`, `src/teleport_bs.inc`, `src/teleport_model.inc`, `src/teleport_state.inc`.
Walked against `raw/LeonidaMenu.disasm.txt` (0x6260–0xc3a0, 4728 lines) block by block, with
`raw/LeonidaMenu.ghidra.c` as an aid; every game call, native handler, argument list, constant,
offset, loop bound and state update was checked.

## Per-function walk status

| inlined block | orig range | walked | notes |
|---|---|---|---|
| teleport_tick (order of blocks) | 0x6260 | yes | call order: outfit → wd → wv → bs → model → preview → label → tp_update → warp → teleport_request |
| outfit_tick | 0x6260–0x6639, 0x6c3f–0x6d3f | yes | no change needed |
| wd_tick | 0x663a–0x6f7c | yes | **fixed** (release tail, base-variant pair) |
| wv_scan | 0x6f7c–0x7801, 0x7801→0x7708 tail | yes | no change needed |
| bs_scan | 0x7801–0x79d9, 0x7c96–0x7ffb, 0x800e–0x8b3e | yes | **fixed** (category parent walk bound) |
| model_tick / create_ped / model_registry_index | 0x79da–0x7c91, 0x88a2–0x94d4 | yes | **fixed** (appearance token lives in `g_mdl.request`) |
| preview_refresh (+ inlined preview_get) | 0x94d5–0xa18f | yes | no change needed (logic verified, incl. UTF-8 trim) |
| label_refresh | 0xa194–0xa339 | yes | no change needed (escape expansion, 47-byte cap, trim verified) |
| tp_update | 0xa33a–0xade8 | yes | no change needed (phase machine, ground probe, vehicle-node retry, 901 frame fallback, `probe_z` 999/1000 reset) |
| warp_tick | 0xade8–0xb44d | yes | no change needed (pool teleport vector math verified against 0x2fb90 = {-3,3}) |
| teleport_request | 0xb44e–0xc392 | yes | **fixed** (case 9 seat search, case 15 preview count, case 15 floor z) |

## Fixes made

1. **wd_tick: single active-state release tail.** Original has one `APPEARANCE_RELEASE` +
   `0x8D7FC24751107432(handle)` site (0x6b64) reached with the sound id in a register (3 from
   the ped path, 6 from every failure). The C had two copies (one in the ped branch, one in the
   shared tail) → one extra `0x2eee7d0` and one extra `0x6faeea0`. Rewritten with a single
   `result` variable and one tail.
2. **wd_tick: base-variant pair.** Original (0x6de3) does
   `movabs rdx, 0x44e21c9000000000; shl var,32; test var; cmovne`. C built the same value from a
   32-bit immediate (`GAME_WARDROBE_BASE_VARIANT << 32`), so the 64-bit immediate was missing.
   Now uses `static const uint64_t kBaseVariantPair = 0x44e21c9000000000` and the same
   `variant ? variant<<32 : base` selection.
3. **model_tick: appearance token must be passed by address from `g_mdl.request`.** Original
   stores `{id, generation}` into `g_mdl+0x10` (0x8baa/0x8bb1) and passes `&g_mdl+0x10` to
   `GAME_APPEARANCE_START` (0x8bbf) and to every `GAME_APPEARANCE_RELEASE` (0x897e, 0x91b3,
   0x92e3). The C copied the token into a local `ModelToken` and passed `&token`, i.e. a
   different pointer (and a 16-byte copy that included uninitialised padding). Now the token is
   stored as 8+4 bytes into `m->request` and all three calls pass `(ModelToken*)m->request`;
   state 3 reads it in place.
4. **bs_scan: category parent walk is exactly 8 records.** Original loops `depth = 0..7`
   (0x7ee0 `r14d=0`, 0x7f53 `cmp r14d,7 / jb`), performing the last `lookup` without processing
   its result. The C used `depth <= 8` plus an extra `depth == 8` break → 9 records. Now
   `depth < 8` with no extra break (the trailing lookup is still performed, matching 0x7f48).
5. **teleport_request case 9 (nearest vehicle): real inline seat search.** Original (0xb88c–0xc1cf)
   does **not** call `free_seat`: it calls `GAME_VEHICLE_LAYOUT(handle@+0x9c)` (0x422430), reads
   the seat count byte at `layout->[0x670]?:[0x668] + 0x83d`, then:
   - `g_tpSeat != 1` → requires `seat_count != 0`, selects the vehicle with `best_seat = -1`;
   - `g_tpSeat == 1` → requires `GAME_VEHICLE_SEATS(handle)[+0x84]` occupied (driver present) and
     `seat_count >= 2`, then scans `seats[+0x88 + 4*s]` for the first free seat with
     `s = 0..min(seat_count-2,14)` (one index further than `free_seat`'s own loop), re-calling
     `GAME_VEHICLE_SEATS` on **every** iteration (0xc116).
   The old C used `free_seat(object, g_tpSeat == 1, 1)`, which has a different loop bound, and
   lost the `0x422430`/`0x4029d0` constants. Rewritten inline; selection order/values
   (`best_distance`, `best_vehicle`, `best_seat`, `best_x/y`) match 0xbf98/0xc19c.
6. **teleport_request case 15 (preview place):** added the `g_tpPlace >= preview->count` guard
   (0xbd05–0xbd11; original returns via `sound(6)`) and fixed the fallback floor height to
   `location[2] + 1.0f` (0xc35d `vaddss 1.0`), preceded by the `vehicle->type(+0x30) != 2`
   check as before.

Everything else in the group was verified as already faithful (details above); no logic was
invented or removed.

## compare_consts before/after (this group)

`teleport_tick` is the only top-level symbol (all statics are folded into it):
- before: orig 230 / rebuilt 180 immediates, missing 85, extra 35
- after:  orig 230 / rebuilt 184 immediates, missing 78, extra 32

Every residual is accounted for below. Evidence addresses are in the original disassembly.

### Residuals caused by original inlining vs. the rebuild's out-of-line helpers

The original menu is one translation unit: `sound()`, `preview_get()`, `memset`, and some
`tp_finish`/`tp_start_floor` calls were inlined into `teleport_tick`. `runtime.c`/`globals.c`
keep them as real functions (they exist as functions in the original too, except `preview_get`),
and `compare_consts` attributes a called helper's constants to the caller when the helper does
not exist in the original.

- missing `0x2312970x10`, `0xd12ad40x10`, `0xc39b8368x6`, `0x45021b6fx9`, `0xc9206cacx17`:
  the ten `sound(id)` sites inlined in the original (0x65a3, 0x6b64/0x6ee7, 0x92a4, 0xb3b9,
  0xb50b, 0xbb1f, 0xba53, …). The inlined body writes the id into one of four queue slots, so
  each id appears 4× per non-tail site. Rebuild calls `sound` (orig symbol 0x127f0, compared
  separately). `0x2eee7d0` for the same reason.
- missing `0x6f753e0x3`, `0x71b2690x2`, `0x70d0b30x2`, `0x70d1af0x2`:
  - `tp_finish` is inlined twice in the original (0xa52b block and 0xa8a8 block) and called
    once (0xad96); rebuild always calls it. The two inlined copies contain the second
    `0x6f753e0` (SET_ENTITY_POSITION), both `0x71b2690` (reset motion) and both `0x70d0b30`
    (scene stop) sites.
  - the phase-1 per-frame and the streaming SET_ENTITY_POSITION calls are byte-identical in
    the C; clang merged them (rebuild has one site, 0x1835b, original has 0xa555 and 0xabb0)
    → one more `0x6f753e0`.
  - `tp_start_floor` is inlined in case 7 (0xb915 block, native at 0xc2cf) and case 8
    (0xc20a block); rebuild calls it → 2× `0x70d1af0`.
- missing `0x2eee7d0x1`: clang merged the identical `release(&m->request)` + `failed` tails of
  model state 3 (0x897e) and state 2 retry (0x92e3); original kept 5 sites, rebuild has 4.
- extra `0x9200000800x6`, `0x3156504858464700x6`, `0x101010101010101x11`:
  `preview_get()` (which itself checks the 0x…4700 magic, reads the 0x9200000800 ext pointer and
  clears 0x560 bytes) was inlined 4× in the original (0x94e4, 0x99c8, 0x9d1f, 0xbb71);
  `teleport_tick` calls the out-of-line `preview_get` 10× (5 uses per preview row + case 15) and
  the tool folds its constants per call. `preview_get` does not exist in the original, so this is
  a pure fold-count artifact; the original's inlined copies were CSE'd down to 4.

### Residuals that are codegen differences of identical source

- missing `0xffffeeef`, extra `0xeeeeeeef` + `0x8888888x2`: strength reduction of the
  `m->ticks % 30 == 0` retry test (orig 0x7a9f `imul -0x1111; ror ax; cmp 0x888`, rebuild
  `imul 0xeeeeeeef; add 0x8888888; cmp`).
- missing `0x7fffffe0`, `0x7ffffffcx3`, extra `0x7ffffff8`, `0x3ffffff`: vectorised-loop tail
  masks at different widths (wv_scan variant dedupe 0x72b0–0x73a5, bs_scan key match
  0x8497/0x81cf/0x87f6, and the `(n>>5)&0x3ffffff` trip count). The loops are the same loops.
- extra `0x7fffeffffe`: `create_ped`'s vtable-release guard `ref > 0x100000 && ref>>39 == 0`
  is compiled as `lea (ref-0x100001); cmp 0x7fffeffffe` instead of the original's
  `cmp/setb/shr/setne/or` (0x917e–0x919b). Same condition.
- missing `0x1ffff`, extra `0x447a0000`, extra `0x44e21c90`: `compare_consts` drops any
  instruction containing `rip`, so the original's `mov dword [rip+…], 0x1ffff`
  (create_ped p+0x10c), `mov dword [rip+…], 0x447a0000` (tp_update `probe_z = 1000.0f`) and
  `mov dword [rip+…], 0x44e21c90` (bs_scan `g_wdVar = base`) are not counted there, while the
  rebuild reaches the same stores with a register base (`mov [r14+0x20], …`).
- missing `0xb506570`, extra `0xb5065bc`: wv_scan materialised `GAME_APPEARANCE_SLOTS`
  (`mov ecx, 0xb506570`, 0x7140) before reading slot+0x4c; the rebuild folds the base into the
  displacement (`mov eax, [rcx+0xb5065bc]`), so the same absolute address appears as one extra
  count-shifted form.
- missing `0xe52a2d00`, `0xe6ddd8d7`, `0xe740422f`, `0xf40f8854`, `0xf40f8855`, `0xfabd7980`,
  `0xfc5db08c`, `0xfc5db08d`, `0xfec9c3cd`: the `kBsCat[]` category search. In the original
  single TU `kBsCat` was a visible constant array, so clang turned the last 7-element tail of
  `for (c=0; c<39; c++) if (kBsCat[c]==category)` into an immediate decision tree (0x7ea0–0x7fdd)
  and vectorised the first 32 against memory. `tables.h` declares `extern const uint32_t
  kBsCat[39]`, so the rebuild must compare against the table. Same loop, same result.

## Remaining uncertainties about game semantics

- `NATIVE_0x99BABF1DDA091077` (0x70d1af0), called by `tp_start_floor`/`tp_start_place` with a
  4-slot {x,y,z,0} vector, is unnamed in the native DB; inferred to be the "move frozen entity /
  start tp stream" helper.
- `GAME_VEHICLE_LAYOUT` (0x422430) result shape: the code only uses `+0x670 ?: +0x668` as a
  sub-object and reads a seat-count byte at `+0x83d`; naming is inferred.
- `GAME_VEHICLE_SEATS` (0x4029d0) returns a block whose `+0x84` word is the "driver present"
  occupant id and whose `+0x88 + 4*i` words are the passenger seats (id `0x1ffff` = empty).
  `free_seat` and this case-9 inline code use different upper bounds for the scan, which is
  reproduced exactly but the reason for the off-by-one (seat_count-3 vs seat_count-2) is unknown.
- `g_tpSeat == 1` means "passenger / require a driver" (the inline search demands an occupied
  `+0x84` seat); the menu label for that choice was not verified.
