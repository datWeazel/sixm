# Gap2Items — items.c / scan.c second round

`llvm-nm -S` of `raw/LeonidaMenu.elf` vs a clean private build
(`rsync` copy + `make`, current tree).

| function | original | before | after | delta |
|---|---|---|---|---|
| `iapp` 0x1a1a0 | 116 | 233 | 116 | 0.0 % |
| `html_c` 0x1a010 | 389 | 841 | 390 | +0.3 % |
| `fontapp` 0x1b780 | 195 | 375 | 196 | +0.5 % |
| `place_text` 0x1b850 | 500 | 612 | 484 | −3.2 % |
| `outfit_label` 0x1c1d0 | 426 | 720 | 477 | +12.0 % |
| `wd_label` 0x13b10 | 747 | 808 | 783 | +4.8 % |
| `get_item` 0x1a490 | 4498 | 4570 | 4375 | −2.7 % |
| `vc_fill` 0x148e0 | 2234 | 2038 | 2134 | −4.5 % |
| `lbl_text` 0x1a420 | 106 | 156 | 122 | +15.1 % |
| `cat_name` / `game_name` | 130 / 130 | 164 / 164 | 130 / 130 | 0 % |
| `vc_cat_name` 0x1a340 | 216 | 248 | 210 | −2.8 % |
| `hexapp` 0x13e00 | 170 | 171 | 171 | +0.6 % |
| `veh_item_label` 0x1c380 | 250 | 232 | 250 | 0 % |
| `vc_paint_rgb` 0x15260 | 473 | 501 | 472 | −0.2 % |
| `vc_collect` 0x15440 | 471 | 470 | 470 | −0.2 % |
| `vc_rows` 0x14000 | 2266 | 2264 | 2264 | −0.1 % |
| `vc_add_from` 0x15620 | 358 | 382 | 382 | +6.7 % |
| `pv_scan` / `pv_name` / `wd_scan` | — | — | — | ≤ 2.3 % |

Sizes include intra-function alignment `nop` padding, which differs between the
two binaries because every function start is laid out differently. Excluding
nops the same table reads: `iapp` +3 %, `html_c` +2.4 %, `fontapp` −4.2 %,
`place_text` −1.1 %, `outfit_label` +7.7 %, `wd_label` **+1.6 %**,
`get_item` −4.0 %, `vc_fill` −3.9 %. `wd_label`'s +4.8 % is therefore almost
entirely padding (ours inserts 63 nop bytes in the function, the original 42).

## Build-flag finding: the original omits frame pointers in leaf functions

Our target (`x86_64-pc-freebsd12-elf`) emits `push rbp; mov rbp,rsp` in **every**
function, so `iapp`, `lbl_text`, `cat_name`, `html_c`, `fontapp`,
`outfit_label`, `vc_item_def`, `change`, … all carry a frame the original does
not have. Checked prologues of the original:

* frameless: `iapp`, `lbl_text`, `cat_name`, `game_name`, `vc_cat_name`,
  `html_c`, `fontapp`, `place_text`, `change`, `vc_item_def`, `outfit_label`
  (the latter still `push rbp` — as a plain callee-saved GPR, no `mov rbp,rsp`),
* framed: every non-leaf (`script_hook`, `pad_hook`, `gfx_tick`, `wd_label`,
  `get_item`, `go`, `pv_scan`, …).

That is exactly `-momit-leaf-frame-pointer`. Building the current tree with it:

| function | original | default build | with `-momit-leaf-frame-pointer` |
|---|---|---|---|
| `iapp` | 116 | 116 | 115 |
| `html_c` | 389 | 390 | 389 |
| `fontapp` | 195 | 196 | 195 |
| `lbl_text` | 106 | 122 | 104 |
| `gta6_hud_sound_name` | 1195 | 1250 | 1195 |
| `script_hook` | 24714 | 24779 | 24466 |
| `outfit_label` | 426 | 477 | 459 |

The indirect effect is larger than the 5 prologue bytes: without the frame the
register allocator has one more GPR, and some short jumps stay short
(`gta6_hud_sound_name` is exactly 1195 with the flag, 1250 without). Several
other modules' functions match byte-exactly under it too. Worth adding to
`CFLAGS` (Makefile owner's call) — no per-function pragma can reproduce it.

## What was actually wrong (fixed)

1. **clang runtime-unrolled the digit copy-out loops.** `iapp`/`uapp`'s
   `while (n) *out++ = digits[--n];` was vectorised/unrolled 8× by our build
   (+117 B on `iapp` alone, +450 on `html_c`), while the original keeps a plain
   5-instruction loop. The original's source shape cannot be recovered (every
   C spelling I tried — do/while, pointer walk, index walk, int/unsigned —
   unrolls), so the loop now carries
   `#pragma clang loop unroll(disable) vectorize(disable)`. Same for the
   `lbl_text` table scan (`#pragma clang loop unroll(disable)`), which the
   original does not unroll either.
2. **`uapp` digit bound.** The original's loop exits on `value < 10 && n < 11`
   (`cmp r9d,0xa; jb` + `cmp rax,0xa; jb`); ours had no `n` bound. Restored
   (`while (value && n < 11)`, buffer `digits[11]`).
3. **`fontapp` name guard.** The original never loads `names[i]` to test it; it
   tests the literal bitmask `0xffdfe1` (the set of non-null entries 0,5,6,7,
   8,9,10,11,12,14..23) plus `i < 24`. Our `names[font-7]` null test produced a
   different shape. Now:
   `if (font - 7 < 24 && (UINT32_C(0xffdfe1) >> (font - 7)) & 1)`.
4. **`vc_paint_rgb` finish search.** The original compares the 14 hashes in one
   linear `cmp/cmovne` chain (last match wins, no `break`), ours had `break`
   and clang lowered the table search to a binary tree (pivot constants like
   `0x9ed95523`). Dropping the `break` reproduces the chain exactly (473 → 472).
5. **Capacity guards live in the loop condition.** In `vc_paint_rgb` and
   `vc_fill` the original re-tests `count < 10000` / `count < 200000` on every
   iteration and tests `n >= 2560` in the body *after* the category match, i.e.
   the source had them in the loop header, not in a pre-loop `if`. Moving them
   there made `vc_paint_rgb` match (−76 B) and `vc_fill` −132 → −100 B.
6. **`vc_fill` registry loads belong in the branches.**  The original loads
   `GAME_RESOURCE_BASE`/`GAME_VEHICLE_ITEM_REGISTRY` + `entries`/`count` inside
   each of the two branches (and, for the "extra items" loop, only after a
   matching selection was found); ours hoisted them before the `if`. Also
   `category` is computed with an `if` (the original shares one `vc_collect`
   call site), not a ternary (ours got the call duplicated).
7. **`veh_item_label` bound shape.** The original starts with `hi = -1` and only
   computes `count-1` when `hash && rows`; there is no early `return 0`.
   Restructured accordingly → 250 B, exact.
8. **`vc_cat_name` fallback is not a local.** The original recomputes
   `kVehCatNames + kVehCat[cat].name_offset` on each exit path; a named
   `fallback` local made clang hoist it above the bitmask test. Expanded
   in-line → 210 B (−2.8 %).
9. **`wd_label` property scan guard** moved out of the loop condition
   (`if (entries) for (i < count)`) — the original tests `entries` once.

## Remaining deltas (evidenced, not source bugs)

* **`outfit_label` +7.7 % of non-nop code** (+12 % of symbol size):
  the frame pointer (+5 B) plus clang keeping `g_lblQuiet`/`g_lblNext` in
  registers for the whole function (`movzx eax,[g_lblQuiet]`,
  `mov ebx,[g_lblNext]` in the prologue with a write-back), because the
  function is call-free; the original reloads them at the use site. The
  `game_name` merge also became `lea/cmovne` where the original branches
  (`add rbx,r9`). With `-momit-leaf-frame-pointer` the gap is +5.9 %.
  No source spelling of the same logic changes either decision (verified by
  rebuilding variants).
* **`wd_label`**: with padding excluded it is +1.6 %. The residual is
  instruction selection on the hex tails: the original extracts nibbles with
  BMI1 `bextr` (9×) where clang chooses `shr`+`and`, and it stores "Item 0x"
  as immediates while our SLP pass merges the first digits into
  `vmovd/vpinsrb/vmovq`. Spelling the extracts with
  `__builtin_ia32_bextr_u32` reproduces the original's *standalone* `hexapp`
  but made both `hexapp` (+6 B) and `wd_label` (+4 B) worse through the SLP
  interaction, so it was reverted. All constants, calls and control flow match.
* **`vc_fill` −4.5 %**: identical logic; the original's loop uses an indexed
  load plus the re-checked guard form (more instructions) and it hoists the two
  game pointer-table loads across the `vc_item_def` call, while our build
  reloads them per iteration and duplicated the `vc_collect` call site
  (jump-threading on the provably unchanged `g_vcCat`).
* **`get_item` −2.7 %**: same switch, same case bodies, same call set; our
  inliner inlines `iapp` at the two `(N)` label sites (the original calls it
  there — hence the extra `0xcccccccd` unsigned-division magic) and inlines
  `cat_name` at 3 sites (original calls it). `compare_consts` residuals are
  exactly that plus `0xffffffff` (the original materialises `group = -1` as a
  `mov` immediate; our codegen expresses the same `-1` without the immediate).
* **`place_text` −3.2 %** = alignment padding only (−1.1 % of non-nop code).
* **`vc_rows`**: `compare_consts` reports `0x3e34681f`/`0xf225a922` (immediates
  of two `kVehCat[].hash` values) and `0xfffffc01`. In the original those hash
  constants appear as immediates inside the SLP-vectorised 111-category count
  loop; our (equally vectorised) version broadcasts them from memory and folds
  the `counts[j] != 255` compare into `0xfffffc01`. Same behaviour, size −0.1 %.
* **`vc_add_from` +6.7 %** (not in the assigned list): the original ORs the two
  capacity checks as `setae/setge`; ours branches on them separately, plus a
  different dedup-loop rotation. Logic identical; `compare_consts` clean.

## compare_consts

`vc_fill`: `0x30d3e`/`0xfffffff4` — the same predicates as the original's
`0x30d3f` / `-3 - cat` (count-1 vs count-10000 spelling, and paint index kept
scaled by 4). `get_item`: see above. Everything else in `items.c`/`scan.c` is
clean (`hexapp`, `wd_label`, `veh_item_label`, `vc_paint_rgb`, `vc_rows`,
`pv_name`, `pv_scan`, `wd_scan`, `vc_collect`, `vc_item_def`).

## Files touched

`src/items.c`, `src/scan.c` only. No shared header change needed (see the
Makefile note about `-momit-leaf-frame-pointer`, which is the owner's call).
