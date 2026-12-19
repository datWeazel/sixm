# GapPad — `pad_hook`, `pad_enter`, `change`, `pad_preview.inc`

Sizes from `llvm-nm -S` of the original (`raw/LeonidaMenu.elf`) and of a clean private build with the
original toolchain (Homebrew clang/lld 22.1.8, LTO + version script).

| function | original | before | after | delta vs original |
|---|---|---|---|---|
| `pad_hook` 0x10170 (incl. inlined `pad_enter`, preview helpers) | 9707 | 6108 | 8853 | −854 (−8.8%) |
| `change` 0x1e970 | 557 | 313 | 403 | −154 (−27.6%) |
| `go` 0x1e520 | 290 | 0 (inlined everywhere) | 234 | −56 (−19.3%) |
| `page_items` 0x19c60 | 402 | 402 | 389 | −13 (−3.2%) |
| `run_action` 0x1e650 | 795 | 743 | 743 | −52 (−6.5%) |
| `num_of` 0x19be0 | 113 | — | 117 | +4 (+3.5%) |
| `get_item` 0x1a490 (callers only) | 4498 | 4498 | 4570 | +72 (+1.6%) |

`get_item` callers were re-checked: `pad_hook` calls it from exactly the same four places as the original
(draw row loop 0x10771, ok/back item 0x11cea, pad_enter default-scan loop 0x1219d, nav loop 0x124ec) and it is
never inlined. Its single `preview_get` copy matches the original (one `0x540]` site).

## 1. `preview_get` must be re-entered at every state access (pad_hook 6108 → 8853)

The original `pad_hook` has **8** inlined copies of the 0x550-byte clear (`0x540]` stores), at
0x10bdd, 0x11355, 0x114fe, 0x11673, 0x117e6, 0x11955, 0x11af6, 0x11c6f. They come from calling
`preview_get()` per *individual* access — the magic check has a conditional store, so clang cannot CSE or hoist
them. `pad_preview_refresh` alone re-enters it six times:

- `preview_get()->count` (old count)
- loop bound `preview_get()->count`
- `preview_get()->rows[i].model` (the "tracked record" test)
- `preview_get()->identifiers[i]`
- `preview_get()->rows[i].model` again (compare against identifiers[i])
- `preview_get()->count` twice more around the `go(16, …)` decision

The previous `.inc` hoisted one `state` pointer per function, so only 3 copies existed. Rewritten to match;
the refresh gate is also only `g_page != 16 || (g_frame & 15)` — the original does *not* re-test
`g_open`/`g_ui_active` there (the caller is already inside `if (g_open)`, and the `g_ui_active` gate is the
`0x10506` check).

Loop shape derived from 0x11360-0x11c7a: `old_count = preview_get()->count; changed = pv_scan();` then the
row loop (64-bit induction, `g_pvShown` bit test), then
`if (!changed && old_count == preview_get()->count) return;` / `if (old_count != preview_get()->count) go(16, g_sel < 0 ? g_sel : -1);` / `++g_rev;`
(the two `inc g_rev` sites at 0x11ca4 and the fall-through are both reproduced by this form).

## 2. `pad_hook` must contain `pad_enter` out of line? No — inlined (0x11da8-0x12383)

The original has no `pad_enter` symbol: the single call site (ok-edge, type 1) is inlined. Ours was outlined
(LTO cost model) — marked `static inline __attribute__((always_inline))`. Similarly `pad_find_outfits`
(0x121d6-0x1225c) was outlined but the original inlines it; also `always_inline` now.

Conversely `go` (0x1e520) is a real out-of-line symbol in the original, called seven times from `pad_hook`.
LTO had inlined all copies; `__attribute__((noinline))` restores the original shape (290-byte symbol, 7 calls).

`pad_preview_sprite`: the original has no such symbol — every sprite call site carries its own args build
(six `mov eax, 0x6f7f5f0` sites). Ours was outlined by the cost model; `always_inline` now.

## 3. Preview draw structure (from 0x10664-0x1115b)

- gate is a bit test, not three compares: `(unsigned)page > 16 || !((1u << page) & 0x10280)` (0x106a2-0x106b5);
  the selection gate is `0x680` over `page <= 10` (0x10f43).
- the row `y` is a raw double `604.0 + (double)(uint32_t)i * 64.0 + 32.0` (0x2fdb0 = 64.0, 0x2fe10 = 604.0,
  0x2fe68 = 32.0) divided by 2160.0 at each use; the u32→double conversion (0x2fb20/0x2fab0 2^52 idiom)
  proves the index is a `uint32_t`.
- page 9 row: `(float)(y/2160)` and `(float)(w/3840)` are divided as one packed pair
  (`vunpcklpd`/`vdivpd` against 0x2fc90 = (2160,3840)), `h/2160` separately; page fractions divide by the
  2160/3840 screen constants, heights by 2160.
- page 16 row: the lookup uses `preview_get()->rows[item.arg]` (base +0x10, stride 0x28) with
  `.identifier` (row+4) for the binary search over `gta6_blip_sprites[0..1608]`, and `.flags[0..2]` (row+8..10)
  as the sprite tint; the overlay draw uses 255s.
- page 7 and page 16 share the blip emission (`unsigned r = 255, g = 255, b = 255` overridden in the page-16
  lookup), which is what lets clang merge the page-16 texture call with the page-9 row call (one shared
  `0x6f7f5f0` block in the original).
- selection: page 7 blip overlay + texture, otherwise `kImgTex[kImgDicts[g_imgDict].first + selected]` with the
  506.0 base size.

## 4. `pad_event` uses the compound-literal form

The original stages the 12-byte event on the stack and copies it field by field with widening
(`mov byte [rsp-0xc]` … `movzx` … `mov [rdi+4*rsi+4]`), the expansion clang produces for
`g_evt[i] = (DebugEvent){…}`. `pad.c` now uses that form (as `dbg_log`/`dbg_sample` already did).
Note clang 22 sometimes scalarises it again depending on register pressure, which is why `change`/`go` still
differ (see below).

## 5. Residual: `change` −154 B, `go` −56 B, `pad_hook` −854 B — all codegen-level

Verified block-by-block against the disassembly; the behaviour, constants, branch structure and call sites
match. The remaining deltas are clang decisions, evidenced by the constant multisets:

- **`change`** (`compare_consts`: orig 12, rebuilt 6). The original contains *two* unmerged copies of the
  inlined `sound_hash` (0x1e9da deny path, 0x1eabc success path). It materialises the hash inside each copy's
  queue-slot fallbacks (`mov dword [rcx], 0xc9206cac` / `0x5e1d47a4`) so the two chains are not identical and
  tail merging is impossible; our build keeps the hash in `eax` across the chain, the chains become identical
  and clang tail-merges them (−42 B and −55 B). The original also rematerialises `*value + direction` once
  (0x1e9c2-0x1e9c6) and stages the debug event (+47 B). Total explains the −154 B.
- **`go`**: the same pad_event staging (~40 B); the rest is one fewer load (`g_page`/`g_first` CSE).
- **`pad_hook`**: our draw builds the 15-qword sprite argument arrays with vector constant loads
  (`vmovapd ymm, [rodata]`) and merged tails where the original writes ~70 more
  `mov qword [rbp-…], imm`/`lea` (histogram: `mov` 460/390, `lea` 145/117, `cmp` 113/103). `compare_consts`
  residuals are exactly those: `0x3f800000`×4, `0x6d1cc0f2d54799bb`×3, `0x3f6dddde`×2, `0x3ead097b`,
  `0x3f23cccd`, one fewer `0x6f7f5f0` site. ~85 B is `pad_enter`'s tail still calling `sound_hash` (see below).
- **`page_items`/`run_action`**: `-13` / `-52` — the same LTO-internalisation effect (see 6): e.g.
  `page_items`' `case 40/43` loop and `run_action`'s `case 17` come out slightly tighter when LTO proves the
  helper globals are read-only.

## 6. Foundation/build requests (reported to Main)

- **`sound_hash` must be inline.** The original has no `sound_hash` symbol; `sound` (0x127f0) contains the
  queue logic inlined, and every site elsewhere has its own copy (e.g. the pad_enter tail: 0x45021b6f appears
  5× in the original — tail-call path plus one store per queue slot — while we emit `call sound_hash`).
  Needed: body in `runtime.h` as `static inline __attribute__((always_inline))`, definition removed from
  `runtime.c`. Worth ~85 B here and similar in teleport/script_hook.
- **LTO internalisation lets clang CSE pure module functions**, which the original single TU cannot. Example:
  the original's preview draw calls `page_items` twice (0x10683/0x1069a); ours once. Adding every original
  `t/T` symbol to `-u` does *not* prevent this (tested: dynsym stays at 2, `pad_hook` moved 16 B). Exact
  reproduction needs a single-TU build without LTO.
