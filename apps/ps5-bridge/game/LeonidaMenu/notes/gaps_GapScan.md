# GapScan — pv_scan, vc_rows, pv_name

Sizes from `llvm-nm -S` of the original (`raw/LeonidaMenu.elf`) and of a clean
private build with the original toolchain.

| function | original | before | after | delta vs original |
|---|---|---|---|---|
| `pv_scan` 0x1cd80 | 6036 | 1198 | 6086 | +50 (+0.8%) |
| `pv_name` 0x1ba50 | 1913 | 395 | 1946 | +33 (+1.7%) |
| `vc_rows` 0x14000 | 2266 | 1166 | 2264 | -2 (-0.1%) |

`compare_consts` has no residuals for any of the three. `check.sh src/scan.c` and
`src/items.c` are clean.

## 1. `preview_get` is not a function in the original — it is inlined everywhere

`nm` on the original has no `preview_get`/`preview_state` symbol, and the magic
`0x3156504858464700` is materialised 9 times across the binary (script/pad/gfx
call sites plus `get_item`, `pv_name`, `pv_scan`). Each site carries a complete
private copy: derive `ext+0x5000` (or `&g_pvLocal`), compare the magic, zero
0x550 bytes, store the magic.

That zeroing is **42 ymm stores + one xmm store**, i.e. a vectorised byte loop,
not a `memset` call and not a struct assignment: with `-fno-builtin` both
`memset()` and `*state = (PreviewState){0}` lower to a `memset` call, while
`for (i < sizeof *state) bytes[i] = 0` is expanded inline by clang.

Fix (shared header, minimal edit):
- `src/globals.h`: `preview_state()` / `preview_get()` are now
  `static inline __attribute__((always_inline))` with the byte-loop clear. Plain
  `static inline` is *not* enough: clang keeps them out of line at -O2 (the
  original has no such call anywhere).
- `src/globals.c`: the two out-of-line definitions are gone.

Counting copies: the magic immediate is materialised once per function and
reused, so count private copies by the `0x540]` store instead. Original per
function: `pv_scan` 12, `teleport_tick` 10, `pad_hook` 8, `pv_name` 4,
`script_hook` 2, `pm_init` 1, `get_item` 1. After this change: `pv_scan` 12,
`pv_name` 4, `get_item` 1, `teleport_tick` 9, `pad_hook` 3, `script_hook` 0,
`pm_init` 0 — so those other modules now inlined wherever their current source
calls the helper, and the remaining missing copies point at source that still
omits an access.

`teleport_tick` went 22422 -> 25304 (original 24882, +1.7%), `pad_hook`
6108 -> 6921 (original 9707), `get_item` 4178 -> 4570 (original 4498, +1.6%).
Anyone who measured those functions before this change must re-measure.

## 2. `PreviewRow` layout (was wrong in globals.h)

The old struct put `blip_hash` at +4 and `identifier` at +0x18; the code actually
uses

```
+0x00 int32  index       parked-pool index, -1 when free
+0x04 uint32 identifier  record+0x100
+0x08 uint8  flags[3]    record+0xf0..0xf2
+0x0c float  x, y, z     entity position (+0x70, +0x74, +0x78 with the +0x7c/+0x7e offsets applied)
+0x18 uint32 model       entity+0x20 -> +0x68 (also the blip-sprite key read by pv_name)
+0x20 void*  entity
```
(size unchanged at 0x28). globals.h now declares exactly this.

## 3. `pv_scan`: 12 private accessor copies, and a first-match free-slot search

The original re-derives the preview pointer at *every* use
(`for (i = 0; i < preview_get()->count; ++i) { PreviewRow* row = &preview_get()->rows[i]; ... }`),
which is 12 copies: 2 in the reconcile loop, 2 in the find-row loop, 3 in the
free-slot scan, 1 guard + 1 capacity test + 1 row address + 1 `count++`, and 1
for the final write. Caching the state in a local (old code) produced a single
copy and lost ~4.3 kB.

Structure restored from the disassembly:

- reconcile loop: pool pointer and occupancy bitmap are reloaded from the globals
  per iteration (so the source must not cache them in locals either);
- record lookup for the second loop reloads `[0xeb69488]` per iteration;
- entity search hoists base/stride/count from the one `VEHICLE_POOL` load,
  compares `(~occupied[i] & 0x1ffff) == 0`, `entity->state == 2`, then the
  squared distance against 1.0f, in that order (dy²+dx²+dz², as the original);
- the free-slot search is a `while (selected == count && i < count)` whose guard
  both skips the scan when an exact row exists and stops at the **first**
  nearby row. The old code had an `if (...) selected = i;` loop that kept the
  *last* match — that was a behavioural bug, now fixed;
- a new row is filled with `*row = (PreviewRow){.index = -1};` (the original
  emits `mov -1` + one ymm store + one dword, not a byte loop);
- the `stride != 0` guard the old code added is gone: the original divides
  unconditionally (`div` with the stride as divisor), so a zero stride faults
  there too. Kept faithful; documented here.

Typed structs added in scan.c (`EntityPool`, `ModelHandle`, `VehicleEntity`,
`ParkedRecord`), replacing the raw `U32(x, 0x88)` accesses for this function.

## 4. `pv_name`: 4 copies, model field read twice

```
PreviewRow* row = &preview_get()->rows[index];
if (row->model) {
    if (preview_get()->identifiers[index] == (int32_t)row->model && preview_get()->names[index][0]) {
        g_pvShown |= 1u << index;              /* shlx, no & 31 needed */
        append(out, preview_get()->names[index]);
        return;
    }
}
g_pvShown &= ~(1u << index);                   /* clang emits the rol trick, as the original */
uint32_t hash = row->identifier;               /* uses the first copy's pointer, as the original */
```
`row->model` appears on both sides of the `identifiers` test because the inlined
accessor contains stores, so clang reloads it — the original does the same
(`mov ebx,[r9+0x18]` after the second copy). The sprite-table key is
`row->identifier`, the default name is the `"vehicle"` literal (original
`0x48179` = `kWdText+0x34f9`), prefix strip is `name[0]=='b' && name[4]=='_'`.

## 5. `vc_rows`: the vectorised body comes from typed table access

Clang only picks the original recipe — a 32-category body (4 groups of 8, one
`vmovups`+`vshufps 0x88` gather per group), 3 iterations for 96 categories, then
a constant-folded 15-category tail (`cmp r9d,0xf225a922 / 0x3e34681f / 0x41842dc9`
are `kVehCat[110]..[108].hash`) — when the hashes are read as
`kVehCat[j].hash` / `kVehCat[j].u_07`, not through a byte-offset macro
(`U32(kVehCat, j*8)`, `U8(kVehCat, j*8+7)`). The byte-offset form makes the
cost model pick a `vpinsrd` gather and no interleaving, which is why the old
loop was 3x too short.

Second phase restored to the original shape: `counts[j] >= 2` includes
immediately; otherwise scan `data+0x308` (`data+0x304` entries, `< 1024`), and
include on a match only when `kVehCat[j].u_07 & 1`, or when nothing matched and
`counts[j] == 1`. `vc_item_def` is inlined by LTO exactly as in the original.

`compare_consts` residuals for `vc_rows`: `3e34681f`/`f225a922` "missing x2" is
only because the original's constant-folded tail is a fall-through chain that
re-tests those two category hashes (three/two `cmp r9d,imm` each) where ours
compares each once; `0xfffffc01` "extra" is clang's `n - 0x400 <u 0xfffffc01`
form of the same `n < 1024` guard the original wrote as `cmp 0x400` + `setae`.
All three `kVehCat[108..110].hash` immediates are present, so the table content
and the branch order agree.

Other residuals: none (`0x30d3e`/`0x30d3f` in `vc_fill` are pre-existing and not
from this work).
