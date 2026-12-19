# script_hook / esp_line gap analysis (GapHook)

## Result

| symbol | original | rebuild | delta |
|---|---|---|---|
| `script_hook` 0x1d0 | 24714 B (0x608a) | 24141 B (0x5e4d) | −2.3 % |
| `esp_line` 0x15790 | 744 B (0x2e8) | 719 B (0x2cf) | −3.4 % (see rationale) |

Started at 23668 B for `script_hook` (−4.2 %, and with three debug globals
entirely missing from the link).

## Real bugs found and fixed

1. **LTO deleted the write-only debug state.** The original is one translation
   unit, so `g_evt`, `g_hookLog`, `g_dbgOn`, `g_padTsc`, `g_dbgSig` … have
   external linkage at compile time and their stores survive. Under full LTO
   nothing *reads* them, so the stores (including both inlined `dbg_log`
   bodies in `script_hook`) were removed and the globals vanished from the
   ELF. Fixed globally by adding the names to `KEEP` in the Makefile
   (`script_hook` +110 B on its own; also restores `dbg_sample`, `pad_hook`,
   `go`, `change`, `gfx_tick` hook-log/event writes).

2. **`g_vsReq` was const-folded to 0** (`hook_vehicle.inc`, `veh_spawn_tick`).
   The original does `lea rax,[g_vsReq]; mov rcx,[rax]` and stores 0 back
   through the same pointer; nothing in the menu ever writes it (the loader
   does), so LTO folded the read to the zero initialiser and dropped the
   symbol — vehicle spawning was dead. Now read/written through
   `volatile uint64_t* request = &g_vsReq;`.

3. **`notification_request` did not match the original:** the HUD-ready byte
   was hoisted into one local `bool ready`, so only one volatile read of
   `0xb3a9500` existed; the original re-tests `hud && [0xb3a9500]` per case
   (6 tests, and 5 separate `[0xb3b1b18]` loads). Also the notification sound
   append was kept out of line in a helper (`notification_sound`) instead of
   being inlined at the switch tail (0xe1d). Both are now per-case
   (`hud_if_ready()`), and `hook_sound(0x45021b6f)` is inlined at the tail;
   cases 7/8 also store the explicit `data.d[11] = 0` the original emits.
   (`notification` region instruction count: was −19, now 0.)

4. **`flood_tick` hoisted the scratch pointer.** The original re-reads
   `*(uint64_t*)0x9200000800` before *every* field of the flood save block
   (`mov rdx,[rax]` 47× in 0xeae–0x1677); the rebuild cached it (23×). Now
   `FLOOD_SAVE()` is a macro that re-reads the control-page pointer at each
   use, and the two 8-byte bounds saves go through `flood_save_bounds()`, a
   byte-wise copy (the original emits 8 byte load/stores there because the
   packed save block may overlap the quad array). Flood's own span (from
   `flood_tick.shown` to `water_tick.on`) grew from 1281 B to 1388 B against
   the original's 2048 B with the same stores in the same order.

## Remaining residuals (all explained, behaviour identical)

The 573-byte shortfall is code-shape, not logic. Blocks were verified against
the disassembly one by one (state machine, request struct, projection maths,
angle polynomial, sound queue, notification payloads):

* `0xe0c84xx` / `0xc752900` "missing" and `0xc7528f8/8fc/90c` "extra": the ESP
  camera base `0xe0c83d0` is materialised in a register in the rebuild instead
  of being used as a displacement (`mov esi,0xe0c83d0`), and the 32-byte anchor
  slot is written as 8B+4B+16B+4B instead of two 16-byte stores. Same bytes.
* `0x30d3e/0x30d3f/0xfffcf2c1/0x30d40` and `0xffffb400/b600/be00/0xbc000000`:
  algebraically equal forms of the flood cell bounds (`x=(c/68)*512-0x4c00`,
  `y=(c%68)*512-0x4400`, `(c+64)%68` incremental form) and of the
  `n∈[1,199999]` registry bound (`n-1<=0x30d3e` vs `n<0x30d40`).
* `0x19999999` vs `0x1999999a`: reciprocal-multiply encoding for the same
  `/60` in `time_tick`.
* `0x40c0000000000003` vs `or rcx,2`: the banner's `q[8]` constant is
  rematerialised from the central-message constant. Same value.
* `0x50[6-a]00000000` extras: the water-parameter `{id,value,extra}` triples
  are written as combined 8-byte stores (`extra=0` + next `id`) instead of
  separate 4-byte stores.
* `0xc9206cac` queue-store copies: three of the four vehicle "no vehicle"
  sound sites were tail-merged into one `hook_sound` body (the `mov
  esi,0xc9206cac` fallback still exists at all four sites). Behaviour
  identical; LLVM tail merging.
* `0xa515b30` (4 vs 3): `veh_item_category`'s item-vtable test is inlined at
  four places in the original, three in the rebuild (two `veh_paint_token`
  call sites share one copy).
* Flood cold loops keep ~24 fewer `[ext]` re-reads than the original because
  the original also re-evaluates `save->added_count` / `save->count` for each
  *field* of `added[i]`, not just the base pointer. Same stores in the same
  order.

`esp_line` (−3.4 %, 25 B): the early-out range test is the only real
difference — the original SLP-vectorises it as two `vcmpltps` + pack/blend +
`vpmovmskb` (21 insns), the rebuild as one `vcmpltps` + `vtestps` (17 insns).
Both compute `len<0.0005 || x0/x1/y0/y1 outside [-2,3] || g_espLeft<=0`; the
SLP lane grouping depends on the comparison order and regrouping the source
(lower bounds first, all four) did not change the result.
