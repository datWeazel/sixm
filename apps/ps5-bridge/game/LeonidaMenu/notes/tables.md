# Constant table inventory

Function-local ELF symbols are exported with dots replaced by underscores (except get_item.kShade, exported as kItemShades). Relative offset tables (kIconUrl.rel, icons_style.mul.rel, pm_init.url.rel) are exported as pointer tables resolved at link time, because their original values are offsets from the table address in the original image layout.

## esp_skel_of.kSkip

- Address: `0x1f1d0`; size: `0x58`; export: `esp_skel_of_kSkip`; type: `const char *`; count: 11.
- Fields: Skeleton-name exclusion substring pointers; exported as esp_skel_of_kSkip.
- Named references: esp_skel_of; No direct named reference in Ghidra output.

## kAnims

- Address: `0x1f230`; size: `0x7e0`; export: `kAnims`; type: `GfxAnimRow`; count: 36.
- Fields: String pointers, dimensions, duration and drawing coordinates.
- Named references: get_item, gfx_tick, pv_layout.

## kImgDicts

- Address: `0x1fa10`; size: `0x510`; export: `kImgDicts`; type: `ImageDictRow`; count: 54.
- Fields: Two hashes, name pointer, first/count and reserved value.
- Named references: get_item, gfx_tick, pad_hook, page_items, pv_layout.

## kFxLists

- Address: `0x1ff20`; size: `0x48`; export: `kFxLists`; type: `EffectList`; count: 3.
- Fields: Effect rows pointer, row count and name pointer.
- Named references: get_item, gfx_tick, page_items, run_action.

## kPages

- Address: `0x1ff70`; size: `0x2d0`; export: `kPages`; type: `MenuPage`; count: 45.
- Fields: MenuItem pointer and row count.
- Named references: get_item, page_items.

## kMain

- Address: `0x20240`; size: `0x150`; export: `kMain`; type: `MenuItem`; count: 6.
- Fields: Type, page, action, flags, argument, label and value pointers, bounds, step, choices and text pointer.
- Named references: No direct named reference in Ghidra output.

## kDebug

- Address: `0x20390`; size: `0x230`; export: `kDebug`; type: `MenuItem`; count: 10.
- Fields: Type, page, action, flags, argument, label and value pointers, bounds, step, choices and text pointer.
- Named references: No direct named reference in Ghidra output.

## kQuality

- Address: `0x205c0`; size: `0x20`; export: `kQuality`; type: `const char *`; count: 4.
- Fields: Choice-label pointer.
- Named references: No direct named reference in Ghidra output.

## kPreview

- Address: `0x205e0`; size: `0x310`; export: `kPreview`; type: `MenuItem`; count: 14.
- Fields: Type, page, action, flags, argument, label and value pointers, bounds, step, choices and text pointer.
- Named references: No direct named reference in Ghidra output.

## kNested

- Address: `0x208f0`; size: `0x70`; export: `kNested`; type: `MenuItem`; count: 2.
- Fields: Type, page, action, flags, argument, label and value pointers, bounds, step, choices and text pointer.
- Named references: No direct named reference in Ghidra output.

## kTextures

- Address: `0x20960`; size: `0xa8`; export: `kTextures`; type: `MenuItem`; count: 3.
- Fields: Type, page, action, flags, argument, label and value pointers, bounds, step, choices and text pointer.
- Named references: No direct named reference in Ghidra output.

## kSeats

- Address: `0x20a10`; size: `0x10`; export: `kSeats`; type: `const char *`; count: 2.
- Fields: Choice-label pointer.
- Named references: No direct named reference in Ghidra output.

## kTeleport

- Address: `0x20a20`; size: `0x268`; export: `kTeleport`; type: `MenuItem`; count: 11.
- Fields: Type, page, action, flags, argument, label and value pointers, bounds, step, choices and text pointer.
- Named references: No direct named reference in Ghidra output.

## kPlayer

- Address: `0x20c90`; size: `0x70`; export: `kPlayer`; type: `MenuItem`; count: 2.
- Fields: Type, page, action, flags, argument, label and value pointers, bounds, step, choices and text pointer.
- Named references: No direct named reference in Ghidra output.

## kNotify

- Address: `0x20d00`; size: `0x348`; export: `kNotify`; type: `MenuItem`; count: 15.
- Fields: Type, page, action, flags, argument, label and value pointers, bounds, step, choices and text pointer.
- Named references: No direct named reference in Ghidra output.

## kEspCol

- Address: `0x21050`; size: `0x48`; export: `kEspCol`; type: `const char *`; count: 9.
- Fields: Choice-label pointer.
- Named references: No direct named reference in Ghidra output.

## kEsp

- Address: `0x210a0`; size: `0x428`; export: `kEsp`; type: `MenuItem`; count: 19.
- Fields: Type, page, action, flags, argument, label and value pointers, bounds, step, choices and text pointer.
- Named references: No direct named reference in Ghidra output.

## kWorld

- Address: `0x214d0`; size: `0xa8`; export: `kWorld`; type: `MenuItem`; count: 3.
- Fields: Type, page, action, flags, argument, label and value pointers, bounds, step, choices and text pointer.
- Named references: No direct named reference in Ghidra output.

## kWxWind

- Address: `0x21580`; size: `0x38`; export: `kWxWind`; type: `const char *`; count: 7.
- Fields: Choice-label pointer.
- Named references: No direct named reference in Ghidra output.

## kWxClouds

- Address: `0x215c0`; size: `0x50`; export: `kWxClouds`; type: `const char *`; count: 10.
- Fields: Choice-label pointer.
- Named references: No direct named reference in Ghidra output.

## kWeatherPage

- Address: `0x21610`; size: `0x428`; export: `kWeatherPage`; type: `MenuItem`; count: 19.
- Fields: Type, page, action, flags, argument, label and value pointers, bounds, step, choices and text pointer.
- Named references: No direct named reference in Ghidra output.

## kTime

- Address: `0x21a40`; size: `0x348`; export: `kTime`; type: `MenuItem`; count: 15.
- Fields: Type, page, action, flags, argument, label and value pointers, bounds, step, choices and text pointer.
- Named references: No direct named reference in Ghidra output.

## kMisc

- Address: `0x21d90`; size: `0x38`; export: `kMisc`; type: `MenuItem`; count: 1.
- Fields: Type, page, action, flags, argument, label and value pointers, bounds, step, choices and text pointer.
- Named references: No direct named reference in Ghidra output.

## kPostFx

- Address: `0x21dd0`; size: `0xe0`; export: `kPostFx`; type: `MenuItem`; count: 4.
- Fields: Type, page, action, flags, argument, label and value pointers, bounds, step, choices and text pointer.
- Named references: No direct named reference in Ghidra output.

## kWaterLook

- Address: `0x21eb0`; size: `0x58`; export: `kWaterLook`; type: `const char *`; count: 11.
- Fields: Choice-label pointer.
- Named references: No direct named reference in Ghidra output.

## kWater

- Address: `0x21f10`; size: `0xa8`; export: `kWater`; type: `MenuItem`; count: 3.
- Fields: Type, page, action, flags, argument, label and value pointers, bounds, step, choices and text pointer.
- Named references: No direct named reference in Ghidra output.

## kVehicle

- Address: `0x21fc0`; size: `0x268`; export: `kVehicle`; type: `MenuItem`; count: 11.
- Fields: Type, page, action, flags, argument, label and value pointers, bounds, step, choices and text pointer.
- Named references: No direct named reference in Ghidra output.

## kRgbZone

- Address: `0x22230`; size: `0x30`; export: `kRgbZone`; type: `const char *`; count: 6.
- Fields: Choice-label pointer.
- Named references: No direct named reference in Ghidra output.

## kVehPaint

- Address: `0x22260`; size: `0x2a0`; export: `kVehPaint`; type: `MenuItem`; count: 12.
- Fields: Type, page, action, flags, argument, label and value pointers, bounds, step, choices and text pointer.
- Named references: No direct named reference in Ghidra output.

## kWdSex

- Address: `0x22500`; size: `0x18`; export: `kWdSex`; type: `const char *`; count: 3.
- Fields: Choice-label pointer.
- Named references: get_item, gfx_tick.

## kVehGroup

- Address: `0x22520`; size: `0x70`; export: `kVehGroup`; type: `ItemNamedHash`; count: 7.
- Fields: Hash, unidentified 32-bit value and name pointer.
- Named references: get_item, gfx_tick.

## kImgTex

- Address: `0x22590`; size: `0x3770`; export: `kImgTex`; type: `ImageTextureRow`; count: 887.
- Fields: Hash, width, height and name pointer.
- Named references: get_item, pad_hook, pv_layout.

## get_item.kShade

- Address: `0x25d00`; size: `0x20`; export: `kItemShades`; type: `const char *`; count: 4.
- Fields: Shade-name pointer; exported as kItemShades.
- Named references: get_item; No direct named reference in Ghidra output.

## kPaintFam

- Address: `0x25d20`; size: `0x80`; export: `kPaintFam`; type: `const char *`; count: 16.
- Fields: Choice-label pointer.
- Named references: get_item.

## kWheelType

- Address: `0x25da0`; size: `0x50`; export: `kWheelType`; type: `ItemNamedHash`; count: 5.
- Fields: Hash, unidentified 32-bit value and name pointer.
- Named references: get_item.

## gta6_blip_sprites

- Address: `0x25df0`; size: `0x96d8`; export: `gta6_blip_sprites`; type: `BlipSpriteRow`; count: 1609.
- Fields: Identifier, texture, overlay, reserved value and name pointer.
- Named references: get_item, pad_hook, pv_layout, pv_name.

## kWeather

- Address: `0x2f4d0`; size: `0xe0`; export: `kWeather`; type: `WeatherRow`; count: 14.
- Fields: Name pointer, weather hash and reserved value.
- Named references: run_action.

## kShopCatGeneric

- Address: `0x2fad0`; size: `0x10`; export: `kShopCatGeneric`; type: `uint32_t`; count: 4.
- Fields: 32-bit hash, offset, or identifier; interpretation depends on table.
- Named references: gfx_tick, vc_cat_name.

## kShopCatHasLabel

- Address: `0x2faf0`; size: `0x10`; export: `kShopCatHasLabel`; type: `uint32_t`; count: 4.
- Fields: 32-bit hash, offset, or identifier; interpretation depends on table.
- Named references: gfx_tick, vc_cat_name.

## dbg_sample.bufs

- Address: `0x2fb70`; size: `0x10`; export: `dbg_sample_bufs`; type: `uint64_t`; count: 2.
- Fields: 64-bit value; interpretation depends on table.
- Named references: dbg_sample; No direct named reference in Ghidra output.

## create_ped.k15c

- Address: `0x2fbf0`; size: `0x10`; export: `create_ped_k15c`; type: `uint32_t`; count: 4.
- Fields: 32-bit hash, offset, or identifier; interpretation depends on table.
- Named references: create_ped; No direct named reference in Ghidra output.

## GTA6_CTL_DPAD_UP

- Address: `0x302a0`; size: `0x54`; export: `GTA6_CTL_DPAD_UP`; type: `uint32_t`; count: 21.
- Fields: 32-bit hash, offset, or identifier; interpretation depends on table.
- Named references: script_hook.

## GTA6_CTL_DPAD_DOWN

- Address: `0x30300`; size: `0x40`; export: `GTA6_CTL_DPAD_DOWN`; type: `uint32_t`; count: 16.
- Fields: 32-bit hash, offset, or identifier; interpretation depends on table.
- Named references: script_hook.

## GTA6_CTL_DPAD_LEFT

- Address: `0x30340`; size: `0x88`; export: `GTA6_CTL_DPAD_LEFT`; type: `uint32_t`; count: 34.
- Fields: 32-bit hash, offset, or identifier; interpretation depends on table.
- Named references: script_hook.

## GTA6_CTL_DPAD_RIGHT

- Address: `0x303d0`; size: `0x98`; export: `GTA6_CTL_DPAD_RIGHT`; type: `uint32_t`; count: 38.
- Fields: 32-bit hash, offset, or identifier; interpretation depends on table.
- Named references: script_hook.

## GTA6_CTL_SQUARE

- Address: `0x30470`; size: `0xe8`; export: `GTA6_CTL_SQUARE`; type: `uint32_t`; count: 58.
- Fields: 32-bit hash, offset, or identifier; interpretation depends on table.
- Named references: script_hook.

## GTA6_CTL_CIRCLE

- Address: `0x30560`; size: `0xbc`; export: `GTA6_CTL_CIRCLE`; type: `uint32_t`; count: 47.
- Fields: 32-bit hash, offset, or identifier; interpretation depends on table.
- Named references: script_hook.

## GTA6_CTL_CROSS

- Address: `0x30620`; size: `0xd8`; export: `GTA6_CTL_CROSS`; type: `uint32_t`; count: 54.
- Fields: 32-bit hash, offset, or identifier; interpretation depends on table.
- Named references: script_hook.

## kPlaces

- Address: `0x30700`; size: `0xc1c0`; export: `kPlaces`; type: `PlaceRow`; count: 1550.
- Fields: x, y, z, heading: floats; text_offset: text-blob byte offset; label_hash and secondary_label_hash: hashes; unknown: unidentified.
- Named references: get_item, teleport_tick.

## kSecrets

- Address: `0x3c8c0`; size: `0x46c0`; export: `kSecrets`; type: `PlaceRow`; count: 566.
- Fields: x, y, z, heading: floats; text_offset: text-blob byte offset; label_hash and secondary_label_hash: hashes; unknown: unidentified.
- Named references: get_item, place_text, teleport_tick.

## kWdCats

- Address: `0x40f80`; size: `0x283c`; export: `kWdCats`; type: `WardrobeCategoryRow`; count: 515.
- Fields: text_offset: text-blob byte offset; remaining fields unidentified.
- Named references: teleport_tick, wd_scan.

## kWdWords

- Address: `0x437c0`; size: `0x14b8`; export: `kWdWords`; type: `WordRow`; count: 442.
- Fields: hash: identifier hash; unknown: unidentified 32-bit value; text_offset: text-blob byte offset.
- Named references: teleport_tick, wd_label.

## kWdText

- Address: `0x44c80`; size: `0x3084`; export: `kWdText`; type: `char`; count: 12420.
- Fields: NUL-separated byte strings; offsets refer to bytes within this blob.
- Named references: get_item, gfx_tick, teleport_tick, wd_label.

## kWdNames

- Address: `0x56450`; size: `0x15330`; export: `kWdNames`; type: `WordRow`; count: 7236.
- Fields: hash: identifier hash; unknown: unidentified 32-bit value; text_offset: text-blob byte offset.
- Named references: wd_label.

## kWdNameText

- Address: `0x6b780`; size: `0x21948`; export: `kWdNameText`; type: `char`; count: 137544.
- Fields: NUL-separated byte strings; offsets refer to bytes within this blob.
- Named references: No direct named reference in Ghidra output.

## wd_label.kTags

- Address: `0x8d0c8`; size: `0xc`; export: `wd_label_kTags`; type: `uint32_t`; count: 3.
- Fields: 32-bit hash, offset, or identifier; interpretation depends on table.
- Named references: wd_label; No direct named reference in Ghidra output.

## kBsCat

- Address: `0x8d0e0`; size: `0x9c`; export: `kBsCat`; type: `uint32_t`; count: 39.
- Fields: 32-bit hash, offset, or identifier; interpretation depends on table.
- Named references: teleport_tick.

## kModels

- Address: `0x8d180`; size: `0x9c00`; export: `kModels`; type: `ModelRow`; count: 1664.
- Fields: text_offset: model-name byte offset; label_hash: label hash; u_08 through u_14: unidentified.
- Named references: get_item, teleport_tick.

## kMenuSound

- Address: `0x96d80`; size: `0x1c`; export: `kMenuSound`; type: `uint32_t`; count: 7.
- Fields: 32-bit hash, offset, or identifier; interpretation depends on table.
- Named references: pad_hook, sound, teleport_tick.

## kWaterLookV

- Address: `0x96da0`; size: `0x108`; export: `kWaterLookV`; type: `WaterLookRow`; count: 11.
- Fields: Six single-precision water appearance parameters.
- Named references: script_hook.

## kWxWindHash

- Address: `0x96eb0`; size: `0x1c`; export: `kWxWindHash`; type: `uint32_t`; count: 7.
- Fields: 32-bit hash, offset, or identifier; interpretation depends on table.
- Named references: script_hook.

## kVeh

- Address: `0x96ed0`; size: `0x1470`; export: `kVeh`; type: `VehicleRow`; count: 327.
- Fields: hash: model hash; text_offset: text-blob byte offset; other fields unidentified.
- Named references: get_item, script_hook.

## kPaintLayers

- Address: `0x98340`; size: `0x14`; export: `kPaintLayers`; type: `uint32_t`; count: 5.
- Fields: 32-bit hash, offset, or identifier; interpretation depends on table.
- Named references: script_hook.

## kPaintCat

- Address: `0x98360`; size: `0x14`; export: `kPaintCat`; type: `uint32_t`; count: 5.
- Fields: 32-bit hash, offset, or identifier; interpretation depends on table.
- Named references: script_hook, vc_fill.

## kVehCat

- Address: `0x98380`; size: `0x378`; export: `kVehCat`; type: `VehicleCategoryRow`; count: 111.
- Fields: hash: category hash; name_offset: text-blob byte offset; group: group index; u_07 unidentified.
- Named references: gfx_tick, script_hook, vc_cat_name, vc_fill, vc_rows.

## esp_tick.kCos

- Address: `0x98700`; size: `0x44`; export: `esp_tick_kCos`; type: `float`; count: 17.
- Fields: Single-precision table value.
- Named references: esp_tick; No direct named reference in Ghidra output.

## kEspRgb

- Address: `0x98750`; size: `0x1b`; export: `kEspRgb`; type: `EspRgbRow`; count: 9.
- Fields: Red, green and blue byte components.
- Named references: esp_line.

## kIconUrl.rel

- Address: `0x9876c`; size: `0x1c`; export: `kIconUrl_rel`; type: `const char *`; count: 3.
- Fields: Icon URL string pointer; the original table-relative offset is emitted as an absolute pointer.
- Named references: kIconUrl; No direct named reference in Ghidra output.

## icons_style.tint

- Address: `0x98790`; size: `0xd8`; export: `icons_style_tint`; type: `IconTintRow`; count: 3.
- Fields: Icon index in the low byte followed by eight double-precision values.
- Named references: icons_style; No direct named reference in Ghidra output.

## icons_style.mul.rel

- Address: `0x98868`; size: `0x20`; export: `icons_style_mul_rel`; type: `const char *`; count: 4.
- Fields: ColorTransform member-name pointer; emitted as an absolute pointer.
- Named references: icons_style; No direct named reference in Ghidra output.

## pm_init.url.rel

- Address: `0x98888`; size: `0x8`; export: `pm_init_url_rel`; type: `const char *`; count: 1.
- Fields: Marker URL string pointer; emitted as an absolute pointer.
- Named references: pm_init; No direct named reference in Ghidra output.

## pm_init.tint

- Address: `0x98890`; size: `0x30`; export: `pm_init_tint`; type: `TintTriple`; count: 2.
- Fields: Red, green and blue double-precision tint components.
- Named references: pm_init; No direct named reference in Ghidra output.

## kIconTxd

- Address: `0x988c0`; size: `0x38`; export: `kIconTxd`; type: `uint64_t`; count: 7.
- Fields: 64-bit value; interpretation depends on table.
- Named references: gfx_tick.

## kPlaceCats

- Address: `0x98900`; size: `0x240`; export: `kPlaceCats`; type: `CategoryRow`; count: 48.
- Fields: text_offset: byte offset; first and count: row range; label_hash: label hash.
- Named references: get_item, gfx_tick, page_items.

## kSecretCats

- Address: `0x98b40`; size: `0x138`; export: `kSecretCats`; type: `CategoryRow`; count: 26.
- Fields: text_offset: byte offset; first and count: row range; label_hash: label hash.
- Named references: get_item, gfx_tick, page_items.

## kModelCats

- Address: `0x98c80`; size: `0xcc`; export: `kModelCats`; type: `CategoryRow`; count: 17.
- Fields: text_offset: byte offset; first and count: row range; label_hash: label hash.
- Named references: get_item, gfx_tick, page_items.

## kVehClass

- Address: `0x98d50`; size: `0xc0`; export: `kVehClass`; type: `VehicleClassRow`; count: 24.
- Fields: first and count: vehicle range; text_offset: text-blob byte offset.
- Named references: get_item, gfx_tick, page_items.

## kPostFxA

- Address: `0x98e10`; size: `0x620`; export: `kPostFxA`; type: `EffectRow`; count: 196.
- Fields: text_offset: effect-name byte offset; hash: effect hash.
- Named references: No direct named reference in Ghidra output.

## kPostFxB

- Address: `0x99430`; size: `0x568`; export: `kPostFxB`; type: `EffectRow`; count: 173.
- Fields: text_offset: effect-name byte offset; hash: effect hash.
- Named references: No direct named reference in Ghidra output.

## kPostFxC

- Address: `0x999a0`; size: `0x40`; export: `kPostFxC`; type: `EffectRow`; count: 8.
- Fields: text_offset: effect-name byte offset; hash: effect hash.
- Named references: No direct named reference in Ghidra output.

## kPlaceText

- Address: `0x999e0`; size: `0x8cf6`; export: `kPlaceText`; type: `char`; count: 36086.
- Fields: NUL-separated byte strings; offsets refer to bytes within this blob.
- Named references: get_item, gfx_tick, place_text.

## kSecretText

- Address: `0xa26e0`; size: `0x4fc3`; export: `kSecretText`; type: `char`; count: 20419.
- Fields: NUL-separated byte strings; offsets refer to bytes within this blob.
- Named references: get_item, gfx_tick, place_text.

## kVehText

- Address: `0xa76b0`; size: `0x312`; export: `kVehText`; type: `char`; count: 786.
- Fields: NUL-separated byte strings; offsets refer to bytes within this blob.
- Named references: get_item, gfx_tick.

## kWdGroupOff

- Address: `0xa79d0`; size: `0x2c`; export: `kWdGroupOff`; type: `uint32_t`; count: 11.
- Fields: 32-bit hash, offset, or identifier; interpretation depends on table.
- Named references: get_item, gfx_tick.

## kModelText

- Address: `0xa7a00`; size: `0x82a2`; export: `kModelText`; type: `char`; count: 33442.
- Fields: NUL-separated byte strings; offsets refer to bytes within this blob.
- Named references: get_item, gfx_tick.

## kVehCatNames

- Address: `0xafcb0`; size: `0x556`; export: `kVehCatNames`; type: `char`; count: 1366.
- Fields: NUL-separated byte strings; offsets refer to bytes within this blob.
- Named references: gfx_tick, vc_cat_name.

## kPostFxText

- Address: `0xb0210`; size: `0x20a6`; export: `kPostFxText`; type: `char`; count: 8358.
- Fields: NUL-separated byte strings; offsets refer to bytes within this blob.
- Named references: No direct named reference in Ghidra output.

## GTA6_HUD_SOUNDS

- Address: `0xb22c0`; size: `0x110`; export: `GTA6_HUD_SOUNDS`; type: `uint32_t`; count: 68.
- Fields: 32-bit hash, offset, or identifier; interpretation depends on table.
- Named references: get_item, run_action.

## kOutfitNameText

- Address: `0xb23d0`; size: `0x4a5b`; export: `kOutfitNameText`; type: `char`; count: 19035.
- Fields: NUL-separated byte strings; offsets refer to bytes within this blob.
- Named references: No direct named reference in Ghidra output.

## kOutfitNames

- Address: `0xb6e30`; size: `0x41d0`; export: `kOutfitNames`; type: `OutfitNameRow`; count: 1404.
- Fields: hash: identifier hash; u_04: unidentified; text_offset: text-blob byte offset; u_0a: unidentified.
- Named references: outfit_label.

## kIconW

- Address: `0xbb000`; size: `0xe`; export: `kIconW`; type: `uint16_t`; count: 7.
- Fields: Icon width in pixels.
- Named references: icon_put.

## Translations

The original menu ships Polish text. `tools/translations_en.tsv` maps whole NUL-terminated blob strings to English; every table that indexes a blob has its offset fields remapped to the rebuilt blob, keeping the original blob ordering. `--verify` compares unchanged strings byte for byte and checks that every remapped offset resolves to the translation of the string it originally addressed.

- `kWdText`: 0 string(s) translated; size 0x3084 -> 0x3084.
- `kWdNameText`: 0 string(s) translated; size 0x21948 -> 0x21948.
- `kPlaceText`: 9 string(s) translated; size 0x8cf6 -> 0x8cfa.
- `kSecretText`: 217 string(s) translated; size 0x4fc3 -> 0x4ec4.
- `kVehText`: 0 string(s) translated; size 0x312 -> 0x312.
- `kModelText`: 562 string(s) translated; size 0x82a2 -> 0x81dc.
- `kVehCatNames`: 0 string(s) translated; size 0x556 -> 0x556.
- `kPostFxText`: 0 string(s) translated; size 0x20a6 -> 0x20a6.
- `kOutfitNameText`: 0 string(s) translated; size 0x4a5b -> 0x4a5b.

Offset tables regenerated: `kPlaces`, `kSecrets`, `kWdWords`, `kWdNames`, `kOutfitNames`, `kModels`, `kPlaceCats`, `kSecretCats`, `kModelCats`, `kVehClass`, `kVeh`, `kVehCat`, `kWdCats`, `kPostFxA`, `kPostFxB`, `kPostFxC`, `kWdGroupOff`.

## Menu extensions

Rows appended by tools/gen_tables.py; they are not present in the original ELF and --verify skips exactly these slots.

- `kPlayer`: 1 appended row(s); the owning kPages entry count grows to match.
- `kPostFx`: 5 appended row(s); the owning kPages entry count grows to match.
