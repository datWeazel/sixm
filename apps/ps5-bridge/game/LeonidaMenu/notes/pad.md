# Pad and menu dispatch

## Functions

- `pad_hook` 0x10170: calls the original controller callback first, accepts successful calls for the first handle, logs frames, incorporates fake buttons for its own decisions, handles opening and navigation, invokes preview processing, publishes the unmodified pad word at control block +0x108, and triggers `run_probe` for trigger 0. Every 32 frames calls `pv_scan` 0x1cd80 and each accepted frame calls `dbg_sample` 0xfea0. Input is **not** swallowed by a write to the returned pad buffer: disassembly reads that buffer at 0x101de and 0x10525 but has no write through it. UI-side suppression, if any, is elsewhere. The external handshake at 0x9200000810 closes the menu and records its former state at +8.
- `num_of` 0x19be0: initializes the shared GFx value at 0x92000010a8, calls 0x2149810 (GFx member lookup), and converts signed integer, unsigned integer or double types 3/4/5 to double.
- `page_items` 0x19c60: returns dynamic category, preview, wardrobe, vehicle customization, or static page counts; customization group page counts unique group IDs.
- `go` 0x1e520: selects a page and row, tracks the 18-row visible window, emits a selection debug event, and updates page or scroll revision.
- `run_action` 0x1e650: handles every jump-table action listed below. Game function 0x2312970 plays sound using manager 0xd12ad40 and default volume -100; when the deferred four-slot queue is full it is called immediately.
- `change` 0x1e970: wraps choices, clamps stepped integer sliders, toggles booleans, emits a value debug event, and queues success or boundary sounds.
- `pad_find_outfits` is inlined at 0x121d6–0x12261 and performs the original open-addressed model/outfit lookup using game pointers 0xb50c730 and 0xe0dbcb0.
- `pad_enter` is inlined at 0x11da8–0x12383; it pushes the page stack and initializes each dynamic destination, calling `pv_scan` or `wd_scan` 0x1eba0 as applicable.
- `pad_repeat` is inlined at 0x123e0–0x126ca and implements the held-direction repeat schedule. `pad_event` and `pad_sound` are shared reconstructions of repeated inline debug and queued sound sequences.

## Pad bits

The first 32-bit word contains L3 0x0002, D-pad up 0x0010, right 0x0020, down 0x0040, left 0x0080, circle/back 0x2000, cross/confirm 0x4000, square 0x8000. L3+square is edge-triggered. Opposing directional buttons suppress their axis; after the initial press repeat occurs on held frames 6, 8, 10, 12 and every frame from 14, according to the incremented frame counter. A toggle does not repeat on held left/right. Other pad bits are not interpreted here.

## Action IDs

| ID | Effect |
|---:|---|
| 0 | generic confirmation sound (out of switch range) |
| 1 | set selected font and increment revision |
| 2 | play selected HUD sound immediately |
| 3 | confirmation sound |
| 4 | reset preview settings to 0,1,50,25,0,1,0; confirmation sound |
| 5 | no operation (binary case returns) |
| 6–12 | submit corresponding teleport request ID |
| 13–15 | set teleport place argument and submit corresponding request |
| 16 | request model index (request 2) |
| 17 | request outfit hash from selected outfit entry |
| 18 | request selected name/font value |
| 19 | request wardrobe item from sex-specific range |
| 20 | request weather hash |
| 21 | request weather reset (1) |
| 22 | request time preset |
| 23 | request post-effect hash |
| 24 | request post-effect reset (1) |
| 25 | set vehicle spawn selection |
| 26 | request vehicle deletion |
| 27 | request vehicle wash |
| 28 | request vehicle customization item |
| 29 | request RGB update |
| 30–255 | generic confirmation sound (out of switch range) |

## Fidelity and open questions

Navigation, action IDs, numeric conversion, event logging, page-switch cases and sound queue follow the decompilation and disassembly. Preview sorting, periodic refresh and drawing are factored into the separately owned `pad_preview.inc`; consult its notes for coverage and remaining uncertainties. The pad word is read-only in this function even while open; do not add input swallowing without evidence from another hook. `num_of` writes to the game's fixed shared GFx scratch area and assumes the original single-threaded use.

## Foundation requests

- No remaining table declarations requested; relocation identities are still being verified by Tables.
- `get_item(int,int,MenuItem *,char *)`, `pv_scan(void)`, `wd_scan(void)`, `dbg_sample(void)`, and `run_probe(ControlBlock *)` are provided by their respective modules.
