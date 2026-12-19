# Integration notes

> Historical: written for the first integration (clang 19, per-file compilation). The tree now builds with
> Homebrew clang/LLD 22.1.8 + full LTO; current sizes/fidelity are in `decompiled/README.md`. The later
> `verify_*.md`, `gaps_*.md` and `gaps2_*.md` notes likewise mention clang 19 where they predate the switch.

This file records the tree-wide integration pass: what was unified, every change of meaning, the
`.rel` table decision, and the remaining warnings.

## Result

- `./check.sh` (no arguments: full build and link) succeeds with **zero undefined symbols** and
  **zero compiler warnings** (`-Wall -Wextra`).
- `LeonidaMenu.elf` is `ET_DYN` (`DYN (Shared object file)`), entry point `menu_entry`, dynamic
  exports only `memset` and `memcpy`, and the only relocation type is `R_X86_64_RELATIVE`
  (2621 entries; the original image had 2584).
- The loader symbol list regenerates from the rebuilt image
  (`LeonidaLoader/build/menu_syms.h`) and contains `g_orig g_args g_fnGettimeofday g_fnUtcToLocal
  g_acq_orig pad_hook acq_hook script_hook`. `make -C ../LeonidaLoader PS5_PAYLOAD_SDK=...
  MENU_ELF=../LeonidaMenu/LeonidaMenu.elf -B` succeeds with the loader source untouched.
- Size: rebuilt `.text` = `0x19270` bytes against the original `0x1f1ce` (`-0x5f5e`, 19.2 % smaller;
  clang 19 this run versus clang 22 for the original, plus the structural merges below).
  Other sections: `.data.rel.ro` `0x160`, `.rodata` `0xf3a0`, `.data` `0xf4`, `.bss` `0x103c0`;
  the highest `PT_LOAD` end (the loader's image size) is `0xd8940`.

## 1. One offsets header

`src/offsets/*.h` (21 files) was merged into `src/offsets.h`; the directory is gone. The header has
one section per subsystem, sorted by address, and exactly one name per address. Where modules had
used different names for the same address the more descriptive evidence-backed name won:

| Address | Old names | Kept |
|---|---|---|
| `0x0082deb0` | `ITEMS_WARDROBE_LOOKUP`, `SCAN_WD_PARENT_LOOKUP`, `WD_LOOKUP_ITEM`, `WV_WARDROBE_ITEM_LOOKUP`, `BS_WARDROBE_PARENT_LOOKUP` | `GAME_WARDROBE_ITEM_LOOKUP` |
| `0x00accc70` | `RT_ENTITY_FROM_ID`, `GAME_PED_FROM_ENTITY`, `VEH_ENTITY_RESOLVE`, `MODEL_RESOLVE_ENTITY`, `TP_RESOLVE_ENTITY` | `GAME_ENTITY_FROM_HANDLE` |
| `0x00c962f0` | `RT_ID_FROM_ENTITY`, `VEH_ENTITY_TO_HANDLE`, `TP_GAME_ENTITY_FROM_OBJECT`, `MODEL_ENTITY_FROM_POINTER` | `GAME_HANDLE_FROM_ENTITY` |
| `0x04029d0` | `RT_VEHICLE_SEATS`, `TP_GAME_VEHICLE_OCCUPANTS` | `GAME_VEHICLE_SEATS` |
| `0x0422430` | `RT_VEHICLE_INFO`, `TP_GAME_VEHICLE_INFO` | `GAME_VEHICLE_LAYOUT` |
| `0x05712040` | `HOOK_HELP_TEXT`, `WORLD_SHOW_NOTICE` | `GAME_HELP_TEXT` |
| `0x05712480` | `HOOK_NOTIFICATION_ICON` | `GAME_TIMED_HELP` |
| `0x0a3ea780` | `RT_PAD_SLOT_OFFSET` | `GAME_PAD_CALLBACK_SLOT` |
| `0x0b392958` | `RT_EXCLUDED_BLIP`, `TP_GAME_WAYPOINT_PTR` | `GAME_WAYPOINT_BLIP` (both uses read the current waypoint blip entry) |
| `0x0b3a9500` | `HOOK_HUD_READY`, `WORLD_NOTICE_READY` | `GAME_HUD_READY` |
| `0x0b3b1b18` | `HOOK_HUD_OBJECT`, `WORLD_NOTICE_MANAGER` | `GAME_HUD_OBJECT` |
| `0x0b506570` | `WD_REQUEST_SLOTS`, `WV_APPEARANCE_REQUEST_SLOTS` | `GAME_APPEARANCE_SLOTS` |
| `0x0d065280` | `VEH_ITEM_REGISTRY_PTR`, `SCAN_ITEM_REGISTRY_PTR` | `GAME_VEHICLE_ITEM_REGISTRY` |
| `0x0d12ad40` | `RT_SOUND_CONTEXT`, `PAD_SOUND_MANAGER` | `GAME_SOUND_MANAGER` |
| `0x0dc27180` | `RT_VEHICLE_POOL`, `VEH_POOL_PTR`, `TP_GAME_VEHICLE_POOL_PTR`, `SCAN_PV_ENTITY_POOL_PTR` | `GAME_VEHICLE_POOL` |
| `0x0e0dbcb0` | `RT_CURRENT_PED`, `VEH_PLAYER_PTR`, `TP_GAME_LOCAL_PED_PTR`, `MODEL_CAMERA_POINTER`, `BS_PLAYER_CONTEXT_PTR`, `ESP_LOCAL_PED_PTR` | `GAME_LOCAL_PED_POINTER` |
| `0x0e0ece80` | `ESP_PED_POOL_PTR`, `TP_GAME_PED_POOL_PTR` | `GAME_PED_POOL` |
| `0x0e95fb08` | `ITEMS_WARDROBE_REGISTRY`, `SCAN_WD_POOL`, `WD_ITEM_REGISTRY`, `WV_WARDROBE_ITEM_REGISTRY`, `BS_WARDROBE_POOL` | `GAME_WARDROBE_REGISTRY` |
| `0x0eab6fe8` | `ESP_CAMERA_INDEX`, `HOOK_DRAW_BUFFER_SELECT` | `GAME_FRAME_BUFFER_INDEX` (the 0/1 double-buffer selector, viewed as camera frame or draw buffer) |
| `0x0eb69488` | `RT_BLIP_POOL`, `SCAN_PV_RECORD_POOL_PTR` | `GAME_BLIP_POOL` |
| `0x02312970` | `RT_SOUND_PLAY`, `HOOK_PLAY_SOUND`, `PAD_PLAY_SOUND` | `GAME_PLAY_SOUND` |
| `0x02ec0430` | `GAME_OUTFIT_CREATE`, `MODEL_CREATE_REQUEST` | `GAME_APPEARANCE_CREATE` |
| `0x01d07e80` | `GAME_APPEARANCE_START`, `MODEL_START_REQUEST`, `WD_START_STREAM` | `GAME_APPEARANCE_START` |
| `0x02eee7d0` | `GAME_APPEARANCE_RELEASE`, `MODEL_RELEASE_REQUEST`, `WD_RELEASE_STREAM` | `GAME_APPEARANCE_RELEASE` |
| `0x03d1dc90` | `GAME_LABEL_LOOKUP`, `MODEL_PREVIEW_LABEL_LOOKUP` | `GAME_LABEL_LOOKUP` |
| `0x214c170` | `GFX_UI_SET_MEMBER`, `ICON_UI_SET_MEMBER`, `ROW_UI_SET_MEMBER`, `UI_SET_MEMBER` | `GAME_UI_SET_MEMBER` |
| `0x2149810` | `GFX_UI_GET_MEMBER`, `ICON_UI_GET_MEMBER`, `PAD_GFX_GET_MEMBER`, `UI_GET_MEMBER` | `GAME_UI_GET_MEMBER` |
| `0x214f9b0` | `GFX_UI_CREATE_OBJECT`, `ICON_UI_CREATE_OBJECT`, `UI_CREATE_OBJECT` | `GAME_UI_CREATE_OBJECT` |
| `0x21516d0` | `GFX_UI_INVOKE_METHOD`, `ICON_UI_INVOKE_METHOD`, `ROW_UI_INVOKE_METHOD`, `UI_INVOKE_METHOD` | `GAME_UI_INVOKE_METHOD` |
| `0x9200000800` | `GFX_TICK_EXT_POINTER`, `ICON_EXT_POINTER`, `WORLD_EXT_POINTER`, `LEONIDA_EXT_POINTER_ADDRESS` | `UI_EXT_POINTER_ADDRESS` |
| `0x92000010a8` | `GFX_UI_SCRATCH_VALUE`, `ICON_UI_SCRATCH`, `PAD_GFX_VALUE_ADDRESS` (plus local `SCRATCH` macros) | `UI_SCRATCH_ADDRESS` |

Where an offset names a direct native handler it is defined as an alias of the `NATIVE_*` macro
from `natives.h` (`GAME_SCENE_START = NATIVE_0xA3B96F8F322C9361`, `GAME_ENTITY_SET_POSITION`,
`GAME_VEHICLE_RESET_MOTION`, `GAME_COLLISION_READY`, `GAME_REQUEST_STREAMING`,
`GAME_BLIP_SPRITE_DRAW`, …), so `natives.h` stays the single source for handler addresses and
`offsets.h` stays the single source for everything else. Two non-address data constants live in
`offsets.h` under an explicit heading: `GAME_WARDROBE_BASE_VARIANT` (the `0x44e21c90` "base"
variant hash, previously `WD_BASE_VARIANT`) and `UI_PREVIEW_BLIP_DICTIONARY`.

## 2. One declaration per symbol

Every local `extern`, duplicate `typedef`, duplicate `#define` and duplicate table was removed:

- **`UiValue`** existed twice (`layout.h` flat, `gfx.c` with a union). One definition now lives in
  `layout.h`. To keep the many `(UiValue){…}` aggregate initialisers (and their bit patterns)
  valid, the value field is a plain `uint64_t` and gfx.c performs the double pun locally with a
  union; `gfx.c`'s `ui_value_reset`/`ui_number` were adjusted accordingly. **No behaviour change.**
- **UI access types** (`UiMemberFn`, `UiCreateFn`, `UiInvokeFn`) and the control-page macros
  (`UI_PTR`, `UI_FIELD`, `UI_U32`, `UI_U64`, `UI_ROOT`, `UI_SCRATCH`, `UI_EXT`) now exist only in
  `layout.h`. The five per-file copies in `gfx.c`, `gfx_tick.c`, `layout.c`, `layout_icons.c`,
  `layout_rows.c`, `gfx_anim.inc` were deleted. `layout.c`'s variant had a mismatched
  `UiCreateFn` (`int` instead of `UiValue *` for `args`) and `gfx_tick.c`'s had `void *` instead of
  `uintptr_t` for the object slot; all call sites pass compatible values, so one signature is used.
- **UI state magics** (`0x544658…`, `0x314d49…`, `0x31544f…`, `0x314e4f…`, `0x314c52…`) were
  spelled out in two to four files each; they are now `UI_CONTROL_MAGIC`, `UI_ANIM_MAGIC`,
  `UI_FOOTER_MAGIC`, `UI_ICON_MAGIC`, `UI_MARKER_MAGIC` in `layout.h`.
- **Preview state**: four near-identical copies (`preview_state()` inline in `globals.h`, the
  `pv_state()` in `items.c`, `pad_preview_state()` in `pad_preview.inc`, `preview_refresh_state()`
  in `teleport_model.inc`, and the block inside `teleport.c`/`scan.c`) are now
  `preview_state()` (raw pointer) and `preview_get()` (magic establishment, clearing an
  uninitialised area) in `globals.c`, with `PREVIEW_STATE_MAGIC` in `globals.h`. The reset length
  differs per caller in the original (1360 vs `sizeof(PreviewState)` = 0x550 = 1360); both are the
  same value, so `sizeof *state` is used.
- **Tables**: hand-copied tables were deleted in favour of the generated ones and checked
  byte-identical by `gen_tables.py --verify`: `kEspLineRgb` → `kEspRgb` (hooks.c), `world_water_look`
  → `kWaterLookV` (hook_world.inc), `world_wind_hash` → `kWxWindHash`, local `kSkip` →
  `esp_skel_of_kSkip` (hook_esp.inc), local `kBsCat` (teleport_bs.inc) → generated `kBsCat`, local
  `create_ped_k15c` (teleport_model.inc) → generated `create_ped_k15c`, local `wd_label` tag array
  → `wd_label_kTags`, local `kCos` → `esp_tick_kCos`. The icon/marker URL, tint and member-name
  tables in `layout_icons.c` (`icon_url`, `icon_tint`, `tint_members`, `pm_url`, `pm_tint`) were
  deleted in favour of `kIconUrl`, `icons_style_tint`, `icons_style_mul`, `pm_init_url`,
  `pm_init_tint`. The "relocation identities still being verified" remarks in the module notes are
  superseded: `gen_tables.py --verify` compares every emitted table's bytes and every pointer
  relocation target against the original image and reports 0 mismatches over 91 tables.
- **`Entity`**: `hook_vehicle.inc`'s `VehicleEntity` and `teleport_model.inc`'s `ModelEntity` were
  the same two-slot handle; both now use `Entity` from `types.h` (`.slot[0]`, `.slot[1]`).
- **Function prototypes**: `run_probe` is declared once in `runtime.h` (now taking
  `ControlBlock *`, which is what every caller passes), `page_items` in `items.h`, `vc_item_def`
  and the scanners in `scan.h`, `pad_hook` in `pad.h`, `gfx_tick` in `gfx.h`, `sound*` in
  `runtime.h`. `teleport_tick` had no header at all (hooks.c declared it locally); it now has
  `src/teleport.h`.
- **`sound_hash`**: `pad.c`'s inlined `pad_sound` was a second copy of the queue-and-play path.
  It is now the exported `sound_hash(uint32_t)` in `runtime.c`, and `sound(uint64_t)` is
  `sound_hash(kMenuSound[id])`. The immediate-play call in `script_sounds` was rewritten to the
  same argument order as `sound_hash`; the register assignment is identical
  (`xmm0 = -100.0f`, `rdi = manager`, `rsi = hash`, `rdx = bank`), matching the original
  disassembly of `sound` at 0x127f0.
- Build: `-Isrc` was added to `Makefile` and `check.sh` so `src/tables/*.c` can include
  `tables.h`. No other build change.

## 3. `IconTintRow` field naming

`gen_tables.py` now emits `{ uint64_t icon_index; double values[8]; }` instead of eight anonymous
`double u_08…u_40` fields; the layout and bytes are unchanged (`sizeof == 72`,
`offsetof(values) == 8`), and `layout_icons.c` reads the same eight numbers.

## 4. The `.rel` tables

`kIconUrl.rel`, `icons_style.mul.rel` and `pm_init.url.rel` hold **signed offsets from the table's
own address**, not pointers: the original code computes `table + table[i]` to reach the string
(checked: `0x9876c + (-301991) = 0x4ebc5` = `"img://-1068323574818467429/-1915169383"`, etc.).
A rebuilt image places the table somewhere else, so keeping the original 32-bit values would point
at unrelated bytes.

Decision: **emit them as ordinary pointer tables**. `gen_tables.py` now resolves each offset
against the original ELF and writes
`const char *const kIconUrl[7] / icons_style_mul[8] / pm_init_url[2]`; the linker emits a
`R_X86_64_RELATIVE` fixup per entry, which the loader already applies. The use sites changed with
it: `layout_icons.c` now passes those entries straight to `make_request` and the color-transform
setter, instead of keeping private string copies. `--verify` checks each emitted pointer's string
against the original target string (byte comparison is impossible by construction), and still
reports 0 mismatches across the 91 covered tables.

Rejected alternative: `int32_t` entries of the form `sym - .`. That needs inline asm/target
symbols per entry, still changes the use sites, and leaves a table that looks like the original
while being a different encoding. Pointer tables are the natural representation for a C rebuild.

Related layout note: because the pointer tables are relocated, lld places their `.table.*` sections
in the writable `PT_LOAD` (with `.data`), not in the read-only one. The loader copies the image and
applies relocations before writing it into the game, so either segment is correct; all relocation
addends lie inside the image (`0x19aa9 … 0xd3174`, image end `0xd8940`).

## 5. Changes of meaning

These are the only edits that alter what the source says, beyond renaming and moving:

1. **`ModelState` is now the typed model state** and `teleport_model.inc` uses it instead of a
   second `ModelTickState` struct. `request[12] + pad` / `outfit_request[12] + pad` became
   `request[16]` / `outfit_request[16]` — the same bytes, but wide enough for the 16-byte
   appearance token that the original stores at +0x10. `ModelState` gained
   `previous_ped_id[2]` at +0x58, which `become` (0x13700) uses and which had previously been
   listed as padding; static assertions pin `model` +0x38, `outfit_active` +0x30 and `position`
   +0x78. `runtime.c`'s `become` uses `saved_ped_id` / `previous_ped_id` / `player_ped_id` /
   `position` directly instead of `g_mdl + offset` on the old byte array.
2. **`run_probe(ControlBlock *)`** instead of `run_probe(intptr_t)`; all callers already passed a
   `ControlBlock *`, and the old `intptr_t` form required casts at every site.
3. **`pad_sound` → `sound_hash`** (see above): one implementation instead of two.
4. **`TeleportState` field names** now follow `notes/teleport_state.md`'s rename request
   (`collision_ready_frames`, `phase_frames`, `scene_handle`, `target_x`, `target_y`, `heading`,
   `probe_z`, `stream_z`, `fallback_x`, `fallback_y`, `fallback_z`, `ground_z`). Types, order and
   offsets are unchanged.
5. **`scan.c`'s `vc_item_def`** keeps returning `intptr_t *` (its real type in the original), and
   `items.c` uses that type; the old header said `void *`.
6. **`layout.c`'s hard-coded control-page addresses** (`0x9200001590`, `0x92000010a8`, …) now use
   the named `UI_*_ADDRESS` constants; `layout_rows.c` likewise.
7. **`layout_icons.c`'s `pm_init` tint array** is built from `pm_init_tint[i].r/g/b` and the icon
   style values from `icons_style_tint[i].values` instead of private doubles. Values are the same
   (the generator re-encodes them exactly).

## 6. Remaining warnings

None. `check.sh` compiles every hand-written source and the generated tables with `-Wall -Wextra`
and produces no diagnostics, and the link has no undefined symbols. The only non-fatal observation
is the section placement described in §4. All hand-written sources were formatted with
`/opt/homebrew/opt/llvm@19/bin/clang-format -i` using the tree's `.clang-format`; generated
`src/tables/*.c` and `src/tables.h` were left as the generator writes them.
