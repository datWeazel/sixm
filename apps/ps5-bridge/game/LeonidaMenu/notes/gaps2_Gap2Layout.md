# Gap2Layout — layout.c / layout_icons.c / layout_rows.c / layout.h

Toolchain: Homebrew clang/lld 22.1.8, full LTO + version script, `-O2 -mavx2 -mfma -mbmi -mbmi2`.
All evidence from `raw/LeonidaMenu.disasm.txt` vs a clean private rebuild (`rsync` copy, `make`).

## Result

| function | original | before | after | delta |
|---|---|---|---|---|
| `icons_init` 0x15b90 | 1708 | 2736 | 1698 | −10 (−0.6 %) |
| `pv_layout` 0x17830 | 2090 | 2633 | 2094 | +4 (+0.2 %) |
| `position_text` 0x17630 | 500 | 832 | 498 | −2 (−0.4 %) |
| `draw_row` 0x18060 | 3470 | 3637 | 3394 | −76 (−2.2 %) |
| `rows_layout` 0x16df0 | 2098 | 2258 | 2001 | −97 (−4.6 %) |
| `icons_style` 0x16240 | 989 | 840 | 828 | −161 (−16.3 %) |

Unchanged-but-remeasured: `new_field` 269, `pm_init` 1961/1994 (−1.7 %), `icons_layout` 1141/1154,
`pm_layout` 703/715, `center_text` 525/527, `icon_put` 675/667, `pm_put` 432/427.
`layout_iapp`/`layout_uapp` no longer exist as symbols. The original has only `iapp` 0x1a1a0
(0x74 B, items.c's out-of-line copy) and no `uapp` symbol at all, so the unsigned helper must be
`always_inline` everywhere; the rebuild matches (its `iapp` is 0x74 B too).

## Fixes in this pass

**1. `layout_iapp` / `layout_uapp` reversal loop was unrolled ×8** (`layout.h`).
Both helpers end in `while (n) *out++ = digits[--n];`. clang 22 runtime-unrolled it in every
inlined copy (two per `position_text`, `draw_row`, `pv_layout`), while the original keeps the
scalar loop everywhere: `iapp` 0x1a200, `position_text` 0x17730/0x177a0, `pv_layout` 0x17c50,
`draw_row` 0x18a70/0x18b05/0x18b93/0x18cb0, `fontapp` 0x1b7e0 — always
`movzx ecx,[buf+rdx-1]; dec rdx; mov [rax],cl; lea rax,[rax+1]; jne`. Fix: `unroll(disable)` +
`always_inline` (a plain `static inline` still emitted one out-of-line copy at -O2). Effect:
`position_text` 832→498, `pv_layout` 2633→2094, `draw_row` 3637→3161 (then +233 from fix 3).

**2. `icons_init`: the 4536-byte state clear must be a vector loop, not 141 unrolled stores**
(`layout_icons.c`). `for (i = 0; i < 0x11b8; ++i) ext[i] = 0;` was fully expanded into ~141
`vmovups [ext+0xNN], ymm0` (1028 B extra). The original is a 4×32-byte loop plus a 32/16/8-byte
tail: 0x15d80 `vmovups`×4 / `sub rax,-0x80` / `cmp rax,0x11e0` / `jne`, then stores at
0x1180 (ymm), 0x11a0 (xmm), 0x11b0 (qword). Reproduced with
`#pragma clang loop vectorize_width(32) interleave_count(4) unroll(disable) vectorize_predicate(disable)`
on that loop only (the 5-group hide loop before it stays fully unrolled, as in 0x15c03-0x15d6b).
icons_init 2736 → 1698; the remaining −10 B is one less `movabs rcx,0x92000010a8`
re-materialisation per group-hide block.

**3. `draw_row` case 1 (type 1, page 2) was reconstructed from the wrong helper.**
The old code called `fontapp()` and then shifted the `"  <name>"` suffix to the front of the
buffer — that is not what the binary does. 0x185e8-0x18648 shows the real shape:

```
if (!item.value) break;
if (item.page == 2 && (unsigned)(*item.value - 7) < 24 && (0xffdfe1 >> (*item.value - 7)) & 1)
    append(value, kFontNames[*item.value - 7]);       /* the font's own name, no "$font" tag */
else if (item.page == 2)
    layout_iapp(append(value, "$font"), *item.value); /* 0x18b34: "$fon"+"t", then signed iapp */
else
    layout_iapp(value, *item.value);                  /* 0x18abd */
```

Note the signed `iapp` here (`imul ...,0x66666667` at 0x18b55) versus the unsigned `uapp` inside
items.c's `fontapp` (0x1b7a0) — the two are genuinely different code paths, which is why the old
"call fontapp then strip" reconstruction could not match. `kFontNames` (24 entries, five null)
is the table at 0x2f5b0 (right after `kWeather`); items.c's `fontapp` keeps the identical table
and the two are constant-merged into one object (`kFontNames` in .data.rel.ro, both users
reference the same address), as in the original. draw_row 3161 → 3394 (−2.2 % vs the original).

**4. `rows_layout`: row loop split into `valid` / `slider` / `slot`** (`layout_rows.c`).
The original computes `valid = show && row < count` at 0x16ed7-0x16eea, calls `get_item` only
inside it (0x16f09), keeps `slider = get_item() && type == 3` (0x16f12), and then
`WIDGETS[row] = (slider && widgets < 10) ? widgets : 255` (0x16f29-0x16f4e, `cmovne`).
The earlier single `exists = row < count && show && get_item(...)` expression produced three
`setcc`/`and` instructions instead. Also `widgets += slot` reproduces the `add r13d, r14d` at the
loop tail.

**5. `rows_layout`: scrollbar argument arrays are filled in place and scoped.** The original's
stack frame is 0x218 and its item/label scratch is *reused* for the four argument arrays
(`beginFill`×2 at rbp-0x180, `drawRoundRect`×2 at rbp-0x180..-0x60). Four simultaneously-live
`UiValue[]` initialisers pushed the rebuild frame to 0x338, which also widened every later
displacement. Each pair now lives in its own block, and a `kNumberHead` (32-byte
`{-1,-1,0,type 5,pad}`) is copied in so the head stays one pooled vector store, exactly as the
original's 0x172f8-0x17375 and 0x174d0-0x175a8 sequences show (`vmovups ymm` from the 0x2f900
pool, `<value>` as an immediate, `extra` merged with the next head from the 0x2f820 pool).
Frame 0x198; rows_layout 2258 → 2001.

**6. `icons_style`: `*color = *transform` was a struct copy.** 0x1657c-0x1658b stores the *same*
all-ones head twice (`vmovups ymm [color], ymm1`, `[color+0x20] = xmm3`, `[transform], ymm1`,
`[transform+0x20] = xmm3`), i.e. two stores per slot, from a head precomputed once at 0x162bb
(`vpcmpeqd` + `movdqa [rsp+0x1c0]`). The old `*transform = *color;` produced an 8-instruction
copy (ymm+xmm loads from `color`); now both slots are assigned the shared `kOpaqueValue`.

## Remaining residuals (behaviour identical, code shape only)

### `icons_style` −161 B (−16.3 %)
Same call sequence and same constants (compare_consts reports **no** residual for the
function). The rebuild is tighter because the original spills the loop state: `ext` [rsp],
`transforms` [rsp+8], `i` [rsp+0x10], `color` [rsp+0x18], `idx*3` [rsp+0x38], `groups` r12,
`colors` [rsp+0x30], `tint` rdi, `mul` r15, `ui` rbx. Inside the 8-value loop it therefore
re-loads `color` from [rsp+0x18] every iteration (0x163bf) and re-materialises
`lea rdi,[icons_style.tint]`, `lea r15,[icons_style.mul.rel]` and `vxorps xmm3,xmm3,xmm3`
after every call (0x162ee-0x16312, 0x16404-0x16421): 19 instructions/iteration versus 18 in the
rebuild, where `color`/`mul` stay in callee-saved registers. Same difference in the prologue
(the original stores and reloads `ext` three times) and in the create path.
Instruction counts make the accounting exact: 189 (original) vs 164 (rebuild), broken down as
−13 `mov` (spill/reload of `ext`, `color`, `i`, `transforms`, `colors`, `tint`, `mul`),
−3 `lea`/−3 `shl` (per-iteration base and `idx*0x30` re-derivation), −3 `vmovdqa`/−2 `vmovdqu`/
−2 `vmovq`/`vpcmpeqd`/`vpxor` (the all-ones head is rebuilt once in a register instead of
round-tripping through [rsp+0x1c0]), +4 `vmovups`/`+2 vmovsd` (the same arg stores, split
differently). No call, string or constant is missing (compare_consts is empty for the function).
Secondary, cross-module: `icons_style_mul` is a `const char* const[8]` pointer table in the
rebuild, but a rel32-offset table in the original (`movsxd rdx,[rbx+r15]; add rdx,r15` —
5+4 B versus `lea rax,[mul]; mov rdx,[rax+8*r12]` = 7+5 B). Generated by the tables script;
requested below.

### `rows_layout` −97 B (−4.6 %)
Structure verified block for block (row loop, separator clear 0x16fc6-0x17035, widget clear
0x17035-0x171f2, `g_sel` store 0x17204, pv/icons/pm calls 0x1720d-0x17221, scrollbar
0x17226-0x17622). Two causes:
* the rebuild's `page_items` is `readonly`, so the two calls at 0x17267/0x1727f collapse to one
  (value numbering); the original keeps both. pad.c owns `page_items` — the original's body may
  write a cache; requested below.
* the original merges `args[i].extra = 0` with `args[i+1]`'s head into one 32-byte store from
  the `{0,-1,-1,0}` pool (0x17330, 0x17400, ...). The rebuild emits them as separate 8- and
  32-byte stores: same bytes written, ~2 more instructions per array.

### Constant residuals (all constant-materialisation counts, not missing calls)
* `draw_row` missing `0x214c170` ×1, `icon_put`/`pm_put` ×4, `rows_layout` has 3 extra and one
  less `0x21516d0`: the original re-materialises the UI entry-point immediates at every call
  site (`mov eax,0x214c170` before each `call rax`); the rebuild keeps the pointer in a
  callee-saved register (`mov r12d,0x214c170` once, five `call r12` in `icon_put`).
* `pm_init`: the original materialises `0x9200000800` five times and reads the generation field
  as `[base+0x808]`; the rebuild materialises `0x9200001008` (`UI_GENERATION_ADDRESS`) instead.
  Same two addresses, different immediate sharing.
* `icons_layout`/`pm_layout` `0x9200000800`/`0x92000010a8`: control-page base chosen as
  `0x92000010a8 + disp` versus `0x9200000800 + disp`.
* `icons_init` extra `0x92000010a8`: one extra base re-materialisation after a call.

## Requests for other owners (not edited here)

* **pad.c (Gap2Pad):** confirm `page_items` is side-effect free. If the original really does
  have a side effect (it is called twice in `rows_layout` at 0x17267/0x1727f and twice in
  `pv_layout`), the rebuild's LTO-inferred `readonly` attribute is what lets the calls fold.
* **tables generator (Tables):** `icons_style_mul` should be a `int32_t[8]` rel32-offset table
  (`name = base + offsets[i]`), like the original's `icons_style.mul.rel` at 0x98868, rather
  than `const char* const[8]`. Same for `kIconUrl` (already rel32) — the tint table itself
  (`icons_style.tint`, 0x48-byte rows) is right, but the original reads `icon_index` with
  `movzx ecx, byte ptr [tint + i*0x48]` (0x16335), so the row field should be `uint8_t`
  (7 bytes padding) rather than the current `uint64_t icon_index` in `tables.h`.
