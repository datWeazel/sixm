# Verification — gfx_tick / rect / txd_ready / anim_make / sep_draw / layout (VerifyGfx)

Group: `gfx_tick` 0xc610, `rect` 0x19550, `txd_ready` 0x19770, `anim_make` 0x19830, `sep_draw` 0x1b630,
and the layout functions `new_field` 0x15a80, `icons_init` 0x15b90, `icons_style` 0x16240,
`pm_init` 0x16620, `rows_layout` 0x16df0, `position_text` 0x17630, `pv_layout` 0x17830,
`draw_row` 0x18060, `icons_layout` 0x18df0, `pm_layout` 0x19280, `center_text` 0x19e00,
`icon_put` 0x1c930, `pm_put` 0x1cbd0. Files owned: `src/gfx.c`, `src/gfx_tick.c`,
`src/gfx_anim.inc`, `src/layout.c`, `src/layout_icons.c`, `src/layout_rows.c` (+ `src/layout.h`).

Every function below was walked instruction by instruction against `raw/LeonidaMenu.disasm.txt`
(and `raw/LeonidaMenu.ghidra.c` as a cross-check). New float constants were decoded from the ELF
(`va + 0x4000` file offset) before being written into the C.

## Before / after (`tools/compare_consts.py`, orig/rebuilt immediates)

| function | before | after | residual |
|---|---|---|---|
| gfx_tick | 91 / 107 | 91 / 101 | 6 missing, 16 extra — codegen (see below) |
| draw_row | 34 / 20 | 34 / 28 | 5 missing, 0 extra — fontapp out of line + register reuse |
| anim_make | 14 / 9 | 14 / 14 | none |
| icons_init | 29 / 34 | 29 / 33 | 0 missing, 4 extra — invoke-constant reuse, memset |
| pm_init | 17 / 20 | 17 / 19 | 5 missing, 7 extra — `ext`/generation addressing codegen |
| pv_layout | 13 / 10 | 13 / 13 | none |
| rows_layout | 22 / 21 | 22 / 24 | 1 missing, 3 extra — SET-constant reuse codegen |
| icons_layout | 5 / 4 | 5 / 4 | 1 missing — `ext` reload codegen |
| position_text | 3 / 3 | 3 / 3 | none |
| rect, txd_ready, sep_draw, center_text, icon_put, pm_put, new_field, icons_style, pm_layout | clean | clean | none |

Whole-tree total moved 268 missing / 139 extra → 193 missing / 121 extra.

## Fixes made (what was wrong)

### gfx_tick.c / gfx_anim.inc (gfx_tick 0xc610)
* `tick_title` case 18 read a hardcoded `0x1b0e119b`; the original loads the hash from
  `kModelCats[g_modelCat].label_hash` (0xf947, table offset +8). Now reads the table (the immediate
  disappears, as in the original).
* `tick_title` was missing case 31; the original's jump table (0x2ff80, 44 entries) sends page 31 to
  the same "Main Menu" string as the default (0xfa9e).
* The `v0.1 beta` title uses `html_c(..., "left", ...)` (0xf3a5 → 0x5014e "left"), not `"center"`.
* The three animation timeline/width reads used an inlined getter; the original calls `num_of`
  (0xe453, 0xe474, 0xe635). Now calls `num_of(movie, field, name)` — note the declared argument
  names in `pad.h` are swapped (`object` is the movie, `movie` is the field), matching the raw ABI
  (`rdi` = movie, `rsi` = field, `rdx` = name). The footer's three gets stay inlined, as in the
  original (0xeb69, 0xef25), which is what keeps the 7 `0x2149810` loads exact.
* The icon/preview loader frame gate reloads the stored frame once and compares both the resync
  store and the "due" test against that old value (0xd726/0xd76b and 0xd8e0/0xd91f); the old C
  re-read the just-updated value, which made the loader run on the first frame after a far-future
  stamp. New helper `tick_resync_frame` reproduces the single reload.
* The `v` scratch pointer is now threaded through `tick_value`/`tick_set`/`tick_number` and the
  animation helpers (`anim_number`/`anim_visible`/`anim_get_number`) instead of each helper
  re-deriving `UI_SCRATCH`; the original keeps it in one register (`r14`).
* `UI_GET(..., "width", tick_value(v, 0, 0), ...)` now reuses the caller's scratch value like the
  original (0xe114/e26e).
* `anim_get_number` is `static inline` so the footer's three getters stay inlined into `gfx_tick`
  (the original has three separate inlined copies, 0xeb47/0xef10/0xef8f).

### gfx.c (rect, txd_ready, anim_make, sep_draw)
* `anim_make`: the original has two complete create → set `visible` → `addChild` sequences — one for
  `index < 34` (with a table class name, 0x19895-0x19910) and one for the loader path
  (0x19954-0x199dc). The old C shared one create call with a conditional class name, which also
  folded away the second copy of the visible/addChild arguments. Split into the two branches;
  `x/y` for the loader path are `-(double)(int)width * 0.5` from the *u16* fields (0x19a8c), and the
  four float caches are written in both branches. `anim_make` now matches exactly.
* `rect`, `txd_ready`, `sep_draw` were already faithful: property order x/y/width/height/
  background/backgroundColor/alpha/htmlText with the empty-string htmlText (0x4b2db), the
  `count-1 < 0x100000` / `index & 0x3fffff` pool bounds, and the 48-entry separator label cache
  with the negative-width early-out.

### layout.c (new_field, position_text, icons_layout, pm_layout, center_text, icon_put, pm_put)
* `icons_layout`: the "hide unused icon" sets use a UiValue at `*(0x9200000800) + 0x8a8`, i.e. a
  scratch slot inside the separate 64 KiB ext allocation, **not** the control-page scratch
  (`0x92000010a8`) — visible at 0x191ae/0x1920d (`[rax+0x8a8]` with `rax = ext`) and the reload at
  0x19248. The old C wrote the control-page scratch, which is a different address at runtime.
* `position_text`: uses the signed integer conversion (`0x66666667`, 0x176e3/0x17753) via
  `layout_iapp`; the loop bound is 11 digits, matching `cmp rax,0xa` + `cmp edx,-0x14`.
* `icon_put`: source-size selection is expressed with the original's unsigned comparisons
  (`(unsigned)index < 0x43`, `(uint8_t)(index - 0x43) >= 0xfb`, `(uint8_t)index == 0x41`), so the
  never-taken negative-index paths agree.
* `center_text`/`pm_put`/`pm_layout`/`new_field` verified unchanged and remain exact.

### layout_rows.c (rows_layout, pv_layout, draw_row)
* `rows_layout`: the scrollbar thumb fill colour is `0x0a0a0a` (immediate `0x4124141400000000` at
  0x172ea), not `0x141414`; the second `beginFill`/`drawRoundRect` pair fully rebuilds both arrays
  (2774 appears twice: 0x173a3 and 0x1752d) instead of mutating the first ones; the scroll block
  calls `page_items` twice (3 calls total, 0x1725a/0x1727f) and gates on `total > min(count,18)`.
* `pv_layout`: the three decimal conversions are unsigned (`0xcccccccd`, 0x17bff/0x17cd8/0x17d4c)
  via `layout_uapp`; the blip detail writes `"id 0x"` as the original does (`0x30206469` + `'x'`,
  0x17e3f/0x17e49) and then eight uppercase hex digits, instead of `"id "` + `hexapp`.
* `draw_row`: `page_items` is only called when `show` is set (0x180a4-0x180bf); the separator label
  and the normal label are two separate `html_c`/`center_text` blocks (0x1812f with `center`/37/
  2804/805 and 0x1855e with `left`/39/2822/769); the `$font`/name handling keeps fontapp's output
  but drops the `$fontN` prefix when the font has a name (0x18613 shows only the name); the choice
  suffix is built in the original's pieces (`" <font color=\""`, colour, `"\">/</font> "`,
  0x189a4-0x18a04) so the split immediates match; the slider/toggle rects, colours, thresholds and
  visibility order were checked against 0x1823e-0x188fc.
* `layout_iapp`/`layout_uapp` in `layout.h` are inline copies of the original's per-call-site
  conversions (the original inlines `iapp`/`uapp` even though the out-of-line copies exist at
  0x1a1a0/…). They are the same loops as `items.c`'s versions.

## Residual differences and justification

All remaining differences were checked one by one; each is a codegen/attribution artifact, not a
behavioural one:

1. **gfx_tick `0x92000010a8` ×15 extra.** The original keeps the scratch base in one callee-saved
   register (`r14`, loaded once at 0xc64e) and reuses it for all ~40 set/get calls. LLVM 19
   rematerialises the `movabs` instead of keeping the register live across the 14 KB function; the
   C now passes one `UiValue*` through every helper, yet the allocator still re-materialises at 22
   sites vs 7. Same address, same stores.
2. **gfx_tick `0x100000`/`0x3fffff` ×2 missing.** The original inlines `txd_ready`'s body at two
   sites (the 7-entry dictionary loop 0xd790-0xd872 and the preview dictionary 0xd93f) and calls
   the out-of-line `txd_ready` once (0xe6b9). The rebuild calls `txd_ready` at every site
   (2 + 7 + 1 calls); the bounds/index logic is identical (`count-1 < 0x100000`, `& 0x3fffff`,
   occupancy bit, non-null slot). No `host_map` entry was added because folding `txd_ready` would
   fold it 9× (its 0x100000 would then appear 9×, not 2×).
3. **gfx_tick `0x214c170` ×2 missing.** The original reuses one loaded pointer for several set
   calls (e.g. `r12d` from 0xebf9 covers eight footer sets); LLVM 19 reuses more aggressively than
   the original's register allocation in two places.
4. **gfx_tick `0x314d494e41584647` ×1 extra.** The original loads the animation magic once into
   `r13` (0xda44) and reuses it for the compare and the store; the rebuild materialises it twice.
5. **draw_row.** Missing `0xffdfe1` (font-availability mask) and `0x6e6f6624` (`"$font"`) and one
   `0x66666667`: the original inlines `fontapp` at 0x185f7-0x18644 and 0x18b34-0x18ba1, using a
   *signed* conversion for the font number there (the out-of-line `fontapp` at 0x1b780 uses the
   unsigned one). The rebuild calls `fontapp` and post-processes its output, so those literals stay
   inside `fontapp`. Missing one `0x214c170` and two `0x92000010a8` are the same register-reuse
   effect as (1)/(3).
6. **icons_init.** Extra `0x21516d0` ×3: the original loads the invoke pointer once (`ebx`, 0x15e31)
   and reuses it for four of the unrolled group creations; LLVM 19 reloads it per site. Extra one
   `0x92000010a8` is register reuse. (The former `0x101010101010101` extra disappeared by zeroing
   with a loop instead of calling `memset`, matching the original's inline zeroing at 0x15d80.)
7. **pm_init.** Missing `0x9200000800` ×5 — the original re-loads the ext pointer (0x16638, 0x16a6e,
   0x16cae, 0x16d2f, 0x16db5) after calls, the rebuild keeps it in a local. Extra `0x9200001008`
   ×6 — the original addresses the generation as `[0x9200000800 + 0x808]` and `[ext + 0x808]`; the
   rebuild uses the equivalent absolute `UI_GENERATION_ADDRESS`. Extra one `0x214f9b0` from the
   2-iteration group loop being unrolled.
8. **rows_layout.** Extra `0x214c170` ×3 / missing `0x92000010a8` ×1: the original keeps the set
   pointer (and scratch) live across the 18-row widget loop; the rebuild reloads them.
9. **icons_layout.** Missing one `0x9200000800`: the original loads `ext` once for the loop's field
   pointers *and* again for the scratch inside the loop body (0x191ae and 0x19248); the rebuild
   keeps the loop's `ext` in a register and only reloads for the scratch.

## Remaining uncertainties about game semantics

* `icons_layout`'s hide-set scratch at `ext+0x8a8` (0x10000-byte allocation) is inferred to be a
  dedicated UiValue scratch slot: it lies outside every array the layout code uses (fields at
  ext+0x430..+0x1120, request/loader fields at ext+0x10/0x430, state at ext+0xc000/0x8000). Its
  only use is passing `{type=2,value=0}` to the member setter.
* `num_of`'s parameter order in `pad.h` (`object`, `movie`) is the raw register order inverted by
  naming; passing `(movie, field, name)` is what the original call sites do (rdi=movie,
  rsi=field, rdx=name).
* `txd_ready`'s five globals (0x0eb923e8/0x0eb92408/0x0eb92428/0x0eb923f0/0x0eb923f4) are treated
  as the texture-dictionary pool (data, occupancy bitmap, entries, stride, count); the exact
  engine name of that pool is unconfirmed but the lookup semantics are fully determined by the code.
* In `anim_tick` the "previous sprite" reset (0x1dc8 = -1) only happens right after the scrollRect
  clip is created or when `anim_tick.s_fresh` is still 0, so the hide-previous branch is reachable
  only once in practice; the C keeps the exact placement.
* `gfx_tick`'s `(uintptr_t)ext != (uintptr_t)-0x8000` guard at 0xd6da is a never-taken wrap check
  for `ext + 0x8000`; kept for fidelity.
