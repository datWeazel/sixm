# gfx_tick / rect / txd_ready / anim_make / sep_draw (GapGfx)

Toolchain: Homebrew clang/lld 22.1.8, full LTO, `-O2 -mavx2 -mfma -mbmi -mbmi2`.
All evidence below is from `raw/LeonidaMenu.disasm.txt` vs the rebuild.

## Sizes (bytes, original -> rebuild)

| function | original | rebuild | delta |
|---|---|---|---|
| gfx_tick | 0x388e = 14478 | 0x3629 = 13865 | -613 (-4.2 %) |
| rect | 0x21f = 543 | 0x222 = 546 | +3 (+0.6 %) |
| txd_ready | 0xb7 = 183 | 0xb4 = 180 | -3 (-1.6 %) |
| anim_make | 0x3a6 = 934 | 0x3c3 = 963 | +29 (+3.1 %) |
| sep_draw | 0x145 = 325 | 0x141 = 321 | -4 (-1.2 %) |

`compare_consts.py` now reports **no** residuals for rect, txd_ready, anim_make, sep_draw.
gfx_tick residuals are listed at the end.

## What was fixed in this pass

1. **tick_init field groups are unrolled in the original** (69 out-of-line `new_field`
   calls: the 3 + 11 + 20 + 31 field groups are fully unrolled chains of
   `cmp dword [UI+off+0x18],0 / je cold`, while the two 18-row groups stay rolled
   loops at 0xc6a0 and 0xc957). Reproduced with `_Pragma("clang loop unroll(full)")`
   (`TICK_UNROLL`) on exactly those four groups - 49 extra in-line `new_field`
   call sites, matching the original's 69.
2. **Footer animation name lookup** (0xe7a1-0xe869) is a fully unrolled 27-byte
   compare against immediates: the original compares
   `kAnims[i].name` with `"RelationshipFeedAnimation0"` character by character
   and never materialises the string (`RelationshipFeedAnimation0` is absent from
   the original .rodata). Implemented as a bounded compare against a
   `static const char[]` so clang unrolls it the same way (a `__builtin_strcmp`
   keeps a byte loop and is 200 B short).
3. **`sep_draw` restored out of line** (`__attribute__((noinline))`, 0x1b630 in the
   original, called once from `rows_layout`). Its two scans of the 48 separator
   slots stay scalar in the original; clang 22 otherwise rewrites the
   empty-slot search as a find-first-zero vector loop (vpackssdw/vpextrd,
   +240 B) and 3x-unrolls the label scan. Both loops carry
   `#pragma clang loop ...(disable)` with a comment. Body verified instruction
   for instruction against 0x1b630 (same `UI_SEPARATOR_ADDRESS+0x18` type test,
   same `sepW >= 0` early out, same `textWidth` get, same `(float)` store).
4. **`tick_label` is `always_inline`**: the original has no out-of-line copy
   (it is inlined at all six `tick_title` uses); leaving it inlinable produced
   one out-of-line call (+140 B, and 157→? `je` shape changes).
5. **UiValue stores**: added `UiValueHead` (32-byte constant head) to `layout.h`
   and a shared `ui_value(v, type, bits)` that writes `extra`, `value` first and
   the head last. That is the order the original's code proves (0x1968d/0x19691/
   0x19699 etc.: head as one `vmovupd ymm` from a pool constant, then `+0x28`,
   then `+0x20`). With value-first ordering clang keeps the head as a single
   vector store even when the value is an immediate (`background = 1`);
   head-first left rect +26 B. anim_make's request/loader slots start as an
   `all-ones head + zero tail` (`vpcmpeqd`/`vpxor` + two stores), matching
   0x199f2-0x19a49, and the `url` local is the type-6 head from the pool.
6. `anim_make` keeps `index * 0x30` in one local (`off`) and reuses it for the
   sprite/request/loader records, like the original's single
   `lea r15,[r12+2*r12]; shl r15,4`.

## Remaining / documented gaps

### gfx_tick is 613 B (-4.2 %) smaller - no missing logic

Evidence that the logic is complete:
* call multiset is identical to the instruction level (new_field 69, icons_init 2,
  icons_style 2, pm_init 2, rows_layout 2, position_text 1, pv_layout 1,
  draw_row 3, icons_layout 1, pm_layout 1, rect 5, txd_ready 1, anim_make 1,
  num_of 3, page_items 2, center_text 5, html_c 5, cat_name 1, vc_cat_name 1,
  dbg_log 1) - the only difference is `dbg_log` x2 in the rebuild because the
  shared Makefile marks it `noinline`; the original has one call (0x12760) and
  one **inlined** copy (the g_evt/g_padTsc/rdtsc block at 0xf458). If `noinline`
  is dropped from `dbg_log`, the rebuild reproduces that (say the word and I will
  re-measure).
* every referenced string/rodata datum matches (byte-level multiset diff over all
  rip-relative operands: only the 44.98 constant below and the constant footer
  name differ - the latter is now unrolled into immediates).
* every UI field offset matches; ours just folds the state base differently
  (e.g. original `r13 = ext+0x4000` then `+0x74`; ours `ext` then `+0x4074`).

The 613 B are code-shape, not logic: `mov` 906 original vs 784 rebuild (the
original reloads `g_frame`/`g_iconsOn`/`g_lblNext` from memory where LTO CSEs
ours), the original emits `movabs` immediates for 299.0/598.0 where we load them
from .rodata, and the original keeps some cold blocks duplicated where ours share
a tail. If a second opinion on the 7-iteration `ready[] = txd_ready(...)` loop is
wanted: the original rolls it (0xd790) with one inlined `txd_ready`; letting
clang unroll it 7x gives gfx_tick = 0x38e8 = 14568 (+0.6 %) but with seven
copies of the inlined caller, which the original does not have. The pragma in
`gfx_tick.c` is the only line that selects between the two (-4.2 % vs +0.6 %).

### 44.98 is one ULP different

`center_text(..., 477.72, 44.98)` for field 0x1270: the original loads
0x40467D70A3D70A3E = 44.980000000000004 from 0x2fed8, we emit the literal double
0x40467D70A3D70A3D. Two pool entries exist in the original (0x2fed8 above,
0x2fee0 = exact 44.98 used by `rows_layout`'s clamp), so the value came from an
expression whose exact form is unknown (`18 + 26.98`, `45 - 0.02` and friends all
land on 0x...3e, but none is evidenced). Difference is 4e-15 px in a text-field
height: behaviourally irrelevant, and it is the only rodata value that differs.

### anim_make +29 B (+3.1 %)

Same instructions, different addressing: the original folds the record base into
`lea rsi,[rsi+r15+0x40]` and keeps `index*0x30` in `r15`; clang 22 emits
`add rsi,r15; add rsi,0x40` and recomputes `[rbx+r15+0x40]` for the `addChild`
argument (register pressure on `rsi`). All string/constant references match, and
`index > 33` selects the sprite/loader path as in 0x19888.

## Requests / notes for others

* `layout.h`: added `UiValueHead` (+0x20 static assert) next to `UiValue` -
  purely additive.
* `Makefile` KEEP: `sep_draw` is now emitted (`noinline`) because `rows_layout`
  calls it; no `-u` needed.
* The original has **no** `tick_label` symbol; ours matches now.
