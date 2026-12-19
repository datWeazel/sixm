# Items reconstruction

All addresses are menu ELF virtual addresses. Game addresses below are runtime addresses.

- `html_c` 0x1a010: formats the paragraph/font HTML wrapper; no game calls. Fidelity: reconstructed from instructions.
- `iapp` 0x1a1a0: appends integer digits and returns the terminator; no game calls. Fidelity: instruction-level control and integer division.
- `cat_name` 0x1a220 and `game_name` 0x1a2b0: return a cached localized label or caller fallback, enqueueing misses. No game calls; fidelity: reconstructed.
- `vc_cat_name` 0x1a340: chooses the local vehicle-category name or localized cache according to the two category bitsets. No game calls; fidelity: reconstructed.
- `lbl_text` 0x1a420: looks up the 64-entry shared localization cache and reserves round-robin slots on misses unless quiet. No game calls; fidelity: reconstructed.
- `get_item` 0x1a490: copies static rows or builds dynamic font, sound, blip, image, teleport, personal vehicle, model, clothing, body, effect, vehicle and customization rows. No direct game calls; `veh_item_label`, `wd_label`, `vc_item_def` perform game-side lookup. Fidelity: all switch cases reconstructed from Ghidra and instruction-level cross-checks; table relocation/link integration remains unverified.
- `fontapp` 0x1b780: writes the font ID and optional embedded font description; no game calls. Fidelity: names recovered from relocation addends.
- `hexapp` 0x13e00: writes a fixed-width uppercase 32-bit hex string; no game calls. Fidelity: reconstructed.
- `wd_label` 0x13b10: binary searches generated wardrobe names, then game metadata tags and generated wardrobe words, falling back to an item hash. Game function 0x82deb0 looks up registry data at 0xe95fb08. Fidelity: reconstructed including null metadata pointers.
- `place_text` 0x1b850: combines localized place/subplace strings or falls back to the relevant embedded text blob. No game calls. Fidelity: reconstructed; table membership replaces address ordering in the original.
- `pv_name` 0x1ba50: checks the preview cache, otherwise looks up the blip name and strips the `blip_` prefix. No game calls. Fidelity: exact; the four `preview_get()` uses and the `row->model` re-read around the identifier-cache test match the original (see gaps_GapScan.md).
- `outfit_label` 0x1c1d0: binary searches the outfit hash table, localizes the result or generates its ordinal. No game calls; fidelity: reconstructed.
- `veh_item_label` 0x1c380: searches the sorted game registry at 0xe0edb10 for the label field tag 0x73186832. No game function calls; fidelity: reconstructed, pointer safety matches the original.
- `gta6_hud_sound_name` 0x1c480: maps recognized sound hashes to literal names. No game calls; fidelity: all branches reconstructed.

## Foundation requests

Shared table declarations are now provided by `tables.h`: `kPages`, `kImgDicts`, `kImgTex`, `gta6_blip_sprites`, `kAnims`, `kVehGroup`, `kWheelType`, `kFxLists`, `kWdSex`, `kPaintFam`, `kShopCatHasLabel`, `kShopCatGeneric` and `kItemShades`. The table owner notes that pointer relocation identities have not been independently verified.

`page_items(int)` and `vc_item_def(uint32_t)` are externally defined by the Pad and Scan modules. The cache layout requires `LabelEntry { uint32_t hash; int32_t ready; char text[48]; }`, which Foundation has applied. Preview storage is a 0x550-byte `PreviewState` or ext+0x5000, with magic at +0, count +8, row sprite +0x14 and identifier +0x28 at stride 0x28, cached names +0x290 and cache IDs +0x510.
