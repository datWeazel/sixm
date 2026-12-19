# Visual patches (VI-Patch post effects as live toggles)

Four patches from `VI-Patch/src/PPSA38500.xml` (GTA VI PPSA38500 01.002.001), applied by the
menu itself instead of at install time: **No vignette**, **No dark edges**, **No depth of
field**, **No lens flare**.  The exact bytes are VI-Patch's; `patches.h` there
(`g3`/`g4`/`gD`/`gL`) carries the same RVAs.

Rows live on **Misc → Post Effects Camera Menu** (`kPostFx`, page 34), appended by
`tools/gen_tables.py` `EXTENSIONS['kPostFx']`: a type-6 separator `Lens & screen` and four
type-2 rows bound to `g_visVignette` / `g_visDarkEdges` / `g_visDof` / `g_visLensFlare`.

Running the patch is `visual_tick()` (src/visual.c), called from `script_hook` after
`noclothing_tick()`.  It compares each row's int with the state it last wrote (`static int32_t
applied[]`, so the state survives closing the menu), and swaps the site bytes when they differ.
The first tick reads the game's bytes and mirrors them into the rows, so a patch that VI-Patch
already applied shows as ON.  Before any write the sites are compared with both byte sets: a site
that matches neither (another game build, or a third party patched it) makes the toggle refuse and
play the denied sound, so unknown code is never overwritten.  Hosting pages are read-only in the eboot; the loader unlocks the
three 16 KiB pages that hold the sites (`dbg_protect`, prot 7) and only then writes
`ControlBlock.visual_magic = LEONIDA_VISUAL_MAGIC` (+0x10c).  A loader without the unlock (an
older one, or a failed mprotect) leaves the flag zero and the menu then only plays the denied
sound and puts the row back, so no store ever faults.

`src/visual_sites.h` is the single list of sites (`offset` = eboot vaddr, i.e. runtime − 0x400000,
the value VI-Patch calls the RVA: the XML addresses are the runtime ones); `src/visual.c` holds the
original/patched bytes.  Addresses below are the runtime ones from the XML, i.e.
`0x400000 +` the site offset.

## Sites

### No vignette — always take the branch, twice

| site | original | patched |
|---|---|---|
| 0x00e722af | `0f 85 a3 00 00 00` `jne 0xe72358` | `e9 a4 00 00 00 90` `jmp 0xe72358` + nop |
| 0x00e724cd | `0f 85 30 01 00 00` `jne 0xe72603` | `e9 31 01 00 00 90` `jmp 0xe72603` + nop |

Both are inside the post-FX effect handler that walks the runtime hash map at `0x0db97100`
(count at `0x0db97168`, objects indexed through `0x0db97188`/`0x0db97190`) and drives one effect
value with `0x3d7f9d0(object, -1, float)`:

- before `0xe722af` the code resolves `0x1791bd90` = **`SPOTMETER aiming`** (`kPostFxText` 0x1321)
  and applies the float from `0x0db9a0xx`; the `jne` guards it.  The patched jump skips it.
- before `0xe724cd` the same shape resolves `0x929af883` = **`SPOTMETER fast vignettefix`**
  (0x1362), or `0xf2b6fe6c` = **`SPOTMETER fast`** (0x1353) when the prior `call 0xa9d450`
  (hash `0x7ad775a7`) returns false.  The patched jump skips both.

So the patch removes the spots that darken the corners while aiming and while driving fast; the
targets are unchanged (`jmp` simply drops the condition), which is why only the opcode and the
rel32 low bytes differ (`+1` byte of displacement compensates the one byte shorter encoding).

### No dark edges — read a constant instead of the live gradient

| site | original | patched |
|---|---|---|
| 0x068b7466 | `c5 f8 10 05 fe 2b 2e 07` `vmovups xmm0,[0x0db9a06c]` | `vmovups xmm0,[0x0a07eb50]` |
| 0x068b7481 | `c5 fa 10 05 ff 2b 2e 07` `vmovss xmm0,[0x0db9a088]` | `vmovss xmm0,[0x0a096be0]` |
| 0x068b748f | `c5 f8 c6 05 f4 2b 2e 07 4c` `vshufps xmm0,xmm0,[0x0db9a08c],0x4c` | `vshufps …, [0x0a096be0]` |
| 0x068b754b | `c5 fa 10 05 8d 2b 2e 07` `vmovss xmm0,[0x0db9a0e0]` | `vmovss xmm0,[0x0a096be0]` |
| 0x068b7559 | `c5 f8 c6 05 82 2b 2e 07 4c` `vshufps xmm0,xmm0,[0x0db9a0e4],0x4c` | `vshufps …, [0x0a096be0]` |

The original sources are BSS slots of the post-FX state object (populated at run time from the
timecycle/gradient configuration); the patched sources are `.rodata` constants:
`0x0a07eb50` = four `1.0f`, `0x0a096be0` = sixteen zero bytes.  The five instructions build the vectors
stored at `[r13+0x340]`, `[r13+0x350]` and `[r13+0x3a0]` (the gradient strengths and offsets of
three screen regions); forcing `1.0` strengths and zero offsets is exactly the game's own
`POSTFX_DynamicGradient_OFF` look (this is OverkillLabs3's finding, VI-Patch issue #42).  Note
the patch is a *source* retarget, not a code-shape change: instruction lengths are identical and
the patched bytes decode to the same mnemonics.

### No depth of field — zero one settings dword

| site | original | patched |
|---|---|---|
| 0x044252bb | `02` | `00` |

`0x044252b9: movabs rax, 0x200000002` then `mov [rdi+0xa4], rax`.  The byte at 0x044252bb is the
low byte of that immediate, so the patch makes it `0x200000000`: the dword at `[rdi+0xa4]` is
stored as 0 instead of 2 (the next dword, `[rdi+0xa8]`, keeps 2).  The same function then sets
`[rdi+0xb0] = 2`, `[rdi+0xb8] = [rsi+0xe8]`, `[rdi+0x1a8] = 0x(2 as high dword)|2` and
`[rdi+0x1b0] = 1`, i.e. `rdi` is a post-FX settings block and `+0xa4` is the depth-of-field mode
(2 = on).  Setting it to 0 turns the blur off.

### No lens flare — always apply `PhotoMode_LensFlaresMin` with a ~0 value

| site | original | patched |
|---|---|---|
| 0x00e727e9 | `c4 c1 7a 10 86 f4 01 00 00` `vmovss xmm0,[r14+0x1f4]` | `c5 fa 10 05 77 a3 45 09` `vmovss xmm0,[0x0a2ccb69]` |
| | `c5 f0 57 c9` `vxorps xmm1,xmm1,xmm1` | `e9 f6 07 00 00` `jmp 0xe72fec` |
| | `c5 f8 2e c1` `vucomiss xmm0,xmm1` | 9 × `90` |
| | `0f 87 ec 07 00 00` `ja 0xe72fec` | |
| 0x00e72ff4 | `2c 5e 92 4b` imm of `mov eax, 0x4b925e2c` | `94 ad e9 17` = `0x17e9ad94` |
| 0x00e7300e | `2c 5e 92 4b` imm of `cmp [rsi+rdx*8+0x48], 0x4b925e2c` | `94 ad e9 17` |

`0x4b925e2c` is the effect hash the game's lens-flare path looks up; `0x17e9ad94` is
`joaat("PhotoMode_LensFlaresMin")` (`kPostFxText` 0x890).  The block becomes: load a float and
unconditionally jump to the lookup that the original `ja` targeted (`0xe72fec`,
`jmp 0xe72fec` == the `ja` target).  The float comes from `0x0a2ccb69`, the byte *after* a `1.0f`
in a `.rodata` float table, i.e. a denormal ≈ 0 — that is VI-Patch's value, kept byte for byte.
The always-taken path therefore applies the minimum flare strength instead of the requested
flare effect.

## Write ordering (live code patching)

The game keeps executing these pages while the menu is open, so every site has a store plan that
keeps intermediate states decodable.  Plans are in `visual.c`:

- **JCC_LO** (0x00e722af): 1-byte park `site[2] = 0` makes the site `jne +0` (fall through, the
  original not-taken path), then a 2-byte store writes `e9 a4` (jmp, final), then the nop byte.
  Turning off: nop byte first, then `0f 85` (→ `jne +0`), then `site[2] = a3`.
- **JCC_HI** (0x00e724cd): park `site[3] = 0` makes it `jne +0x30` (coherent), then one aligned
  8-byte store installs `e9 31 01` (`jmp` with the same displacement as the original `jne`),
  then the nop byte.  Off: nop byte, aligned word (`0f 85 30` → `jne +0x30`), then `site[3] = 1`.
- **DESC** (the five dark-edge sites): only the disp32 changes (4 bytes, or 3 for 0x68b754b); the
  bytes are written from the highest address down.  Every intermediate displacement was checked
  against the eboot's program headers: the loaded address is always inside a mapped segment
  (`.rodata` of LOAD1 or the BSS of LOAD3/7), so a thread that executes the instruction mid-way
  only reads an unrelated float.
- **BYTE** (0x044252bb): a single-byte store, atomic.
- **IMM32** (0x00e72ff4): the immediate is 4-byte aligned, one store.
- **IMM32_LO** (0x00e7300e): the immediate sits at offset 2 of its word, written as two aligned
  2-byte halves (high first).  A torn value is only a hash that does not exist in the table, and
  the handler does nothing for an unknown effect.
- **FLARE** (the 23-byte block): a 2-byte store parks `jmp short +0x15` at the entry, which is
  exactly the original fall-through (`0xe72800`); the 21 body bytes are then dead and are
  rewritten in any order; the final 2-byte store drops in the new first instruction (`c5 fa` /
  `c4 c1`) — the body after it is already final, so the block goes straight from "skip" to a
  complete vmovss+jmp.

Residual risk: two of the stores are 2 bytes at an odd address (`0xe722af`, and the `eb 15` park
at `0xe727e9`).  x86 only guarantees atomicity for naturally aligned stores; both are inside a
single cache line and two bytes wide, so a torn fetch is a nanosecond-window event, but it is not
architecturally excluded.  The multi-store plans likewise have a window between the stores; the
parking steps above were chosen so that every state in between decodes to a valid instruction or
reads mapped memory.  A hard guarantee would need the game thread suspended (the loader's
ps5debug link can do that, the menu has no such channel).

## Type-2 rows and ON/OFF

`pad.c change()` handles the value: `if (item->type == 2) result = *value ^ 1;` and Cross/OK and
Left/Right both call `change()`.  `draw_row` has a switch-graphic branch for type 2 (dark 35×35
track at x=3556, white 21×21 knob, `on = *item.value != 0`) but it is reached only when the row
owns a slider widget slot, and `rows_layout` allocates those slots to `type == 3` rows only
(`0x16f12: cmp byte [item], 3`).  A type-2 row therefore draws its label and no switch — the same
as the original menu's own toggles (`Spawn inside`, `God mode`, …).  If the ON/OFF mark ever has
to be visible, the switch drawing needs widget slots for type 2 in `rows_layout`, which changes
every existing toggle row's appearance too; left as is (faithful reconstruction).

## Tooling / build changes this needed

- `tools/gen_tables.py`: `EXTENSIONS` now covers two tables.  `check_relocations` treated a
  relocation against an undefined symbol (index 0) as section-relative, which an extension row
  pointing at a new global (`g_vis*`) hits; it is now recorded as unresolved and, like every
  other extension slot, skipped by `--verify` (original rows still compare byte for byte).
- `LeonidaLoader/Makefile`: `-I"$(LEONIDA_SRC)"` for `visual_sites.h`
  (`LEONIDA_SRC` defaults to `../LeonidaMenu/src`, with the checkout's absolute path as fallback
  for out-of-tree builds such as `/tmp/ldr-rebuilt`) and the `MENU_SYM_*` header is now generated
  by an inline rule instead of `gen_menu_syms.sh`, so copying just `Makefile` + `source/` +
  `menu.elf` builds.
- `src/types.h` / loader `struct control_init`: `uint32_t visual_magic` at +0x10c (the old
  `reserved_10c` shrinks to start at +0x110).
