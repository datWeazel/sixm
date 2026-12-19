# Direct game native calls

These addresses are runtime addresses for PPSA38500 01.002.001, not offsets from the image base. The header contains 57 distinct handler addresses intersected with `tools/game/native_handlers.tsv`; 9 have names in that database and 48 use their hash. Empty parameter lists in the database, especially for unnamed handlers, do **not** establish a zero-argument signature. Database types and signatures are annotations, not necessarily complete descriptions of the menu's slot layout.

## Context and results

At the menu's `script_hook` call sites the context starts at `[rbp-0x1c0]`. The stores give this layout:

| Offset | Meaning | Evidence |
|---|---|---|
| 0x00 | pointer to argument slots | `0x23aa`, `0x2445` |
| 0x08 | result buffer pointer | `0x23d0`, `0x2451` |
| 0x10 | signed 32-bit argument **slot** count | `0x23dc`, `0x2458` |
| 0x14 | zeroed 32-bit data count / scratch header | zero stores at `0x23e6`, `0x23ee` |
| 0x18–0x47 | zeroed 48-byte opaque scratch | same overlapping 32-byte stores; total context 0x48 |

Only the first three fields have directly established behavior; the data-count interpretation is conventional and the scratch internals are not inferred. In the game `GET_ENTITY_COORDS` handler, `0x6f5d300` checks the signed word at +0x10, `0x6f5d316` loads the argument pointer at +0, and `0x6f5d39b` loads the result pointer at +8 before `0x6f5d39f` writes 16 contiguous bytes. This handler does not consult a data count or vector-fixup buffers. Neither does the observed caller apply a vector fixup: it reads the result buffer directly. Therefore `nat_vec3` returns the four contiguous float lanes rather than inventing a conventional GTA V padded-vector fixup. Other handlers' scratch usage is not established by this observation.

The menu commonly clears a 32-byte result buffer, including for no-return calls; some sites clear only 16 bytes. `nat_result` supplies 32 zeroed bytes and preserves all four 64-bit lanes; `nat_call` and `nat0`–`nat6` return only lane 0. In particular `PLAYER_PED_ID` returns a two-slot Entity here, so never truncate it with `nat0`. A zero-argument call still has a valid zeroed argument pointer. A caller providing more than one argument passes an array of actual 64-bit slots; `n` counts slots, not database parameters. Float slots are zero-extended IEEE binary32 bits, not double conversions; use `nat_float` and `nat_as_float`. Use `nat_result` whenever a result may occupy multiple slots.

### Worked mappings

1. At `0x2399–0x23f9`, the menu zeroes argument and result storage, sets count 0 and calls `PLAYER_PED_ID`; `0x23fb–0x2413` reads both result slots. Equivalent:

   ```c
   NativeResult ped = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
   ```

2. At `0x2423–0x247d`, it places the two Entity slots at offsets 0 and 8, the `alive` flag at offset 16, sets count 3, and calls `GET_ENTITY_COORDS`. Equivalent:

   ```c
   uint64_t args[] = { ped.slot[0], ped.slot[1], 1 };
   NativeVector3 pos = nat_vec3(NATIVE_GET_ENTITY_COORDS, args, 3);
   ```

3. At `0x22b1–0x2324`, it sign-extends hour, minute and second into three slots, stores zero in slot 3, sets count 4 and calls `SET_CLOCK_TIME`. Equivalent:

   ```c
   nat4(NATIVE_SET_CLOCK_TIME, (uint64_t)(int64_t)hour,
        (uint64_t)(int64_t)minute, (uint64_t)(int64_t)second, 0);
   ```

For float-slot evidence, `esp_line` at `0x158e3–0x158e8` zero-extends four packed float bit patterns into 64-bit slots before the 10-slot handler call at `0x15a37`. For a one-slot invocation use `nat1(handler, nat_float(value))` when that handler actually takes one float slot; this is not a claim about that 10-slot handler's signature.
At `0xb97–0xbf1`, the menu passes one slot containing 4 to `0x7152620`, with count 1: `nat1(NATIVE_0xD462AAF772414BFB, 4)`.


## Non-native absolute game targets

29 distinct targets were found in the absolute-call pseudocode and cross-checked against the disassembly and handler TSV. Counts below are static pseudocode call expressions, not dynamic invocations; caller lists name menu functions, including inlined ticks inside their containing function. These are **not** in the native handler TSV and must not be called with `NativeCtx` solely because they are game addresses.

| Target | Static references | Menu callers |
|---|---:|---|
| 0x4029d0 | 8 | free_seat, teleport_tick, warp_seat |
| 0x422430 | 2 | free_seat, teleport_tick |
| 0x82deb0 | 9 | teleport_tick, wd_label, wd_scan |
| 0xa9cb50 | 1 | script_hook |
| 0xaccc70 | 22 | become, hero_vehicle, ped_delete, script_hook, teleport_tick |
| 0xc962f0 | 4 | script_hook, teleport_tick, warp_seat |
| 0x1c32910 | 1 | teleport_tick |
| 0x1d07e80 | 3 | teleport_tick |
| 0x2149810 | 13 | center_text, gfx_tick, icons_style, num_of, pm_init, sep_draw |
| 0x214c170 | 86 | anim_make, center_text, draw_row, gfx_tick, icon_put, icons_init, icons_layout, icons_style, new_field, pm_init, pm_layout, pm_put, pv_layout, rect, rows_layout |
| 0x214f9b0 | 23 | anim_make, gfx_tick, icons_init, icons_style, new_field, pm_init |
| 0x21516d0 | 49 | anim_make, gfx_tick, icons_init, new_field, pm_init, rows_layout, sep_draw |
| 0x2312970 | 28 | become, change, pad_hook, run_action, script_hook, sound, teleport_tick, tp_start_floor, tp_start_place, tp_start_street, warp_seat |
| 0x23cd9a0 | 1 | teleport_tick |
| 0x2cca6b0 | 3 | script_hook |
| 0x2ec0430 | 2 | teleport_tick |
| 0x2eee7d0 | 5 | teleport_tick |
| 0x367a5c0 | 1 | script_hook |
| 0x3d1dc90 | 2 | teleport_tick |
| 0x5711c60 | 1 | script_hook |
| 0x5711eb0 | 1 | script_hook |
| 0x5712040 | 2 | script_hook |
| 0x5712480 | 1 | script_hook |
| 0x5712b80 | 1 | script_hook |
| 0x5712bc0 | 1 | script_hook |
| 0x57a8970 | 1 | teleport_tick |
| 0x60383b0 | 1 | teleport_tick |
| 0x71dd370 | 1 | script_hook |
| 0x91df110 | 1 | gfx_tick |
