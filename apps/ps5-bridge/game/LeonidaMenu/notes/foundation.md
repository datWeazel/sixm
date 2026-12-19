# Foundation evidence

Addresses are image-relative; Ghidra addresses are image-relative + 0x100000. Inventory sizes and addresses are from the ELF symbol table, not inferred C sizes. Function references below are named-symbol occurrences in the Ghidra output; `—` means no named occurrence was recovered, not that the symbol is unused. Compiler-generated DAT references may conceal additional users.

## Shared layouts

| Type | Evidence / interpretation |
|---|---|
| ControlBlock | Loader writes 0x220 bytes; `run_probe` uses +0x40 handler, +0x48 remaining, +0x4c count, +0x50..+0xcf arguments, +0xd0 result, +0xf0 completions. `script_hook`, `acq_hook`, `pad_hook` select by +0xf8: 1, matching acquire object, or 0 respectively. +0x100 is HUD, +0x108 pad status. |
| MenuItem | `get_item` copies 0x38 bytes; `draw_row` consumes +0x08 label and +0x10 value; `change` reads +0x18 minimum, +0x1c maximum and +0x20 step; +0x28 names and +0x30 text. First four bytes type, page, action, flags; +4 argument. |
| MenuPage | `get_item`/`page_items`, 0x10-byte record: items pointer and count. |
| PlaceRow | `tp_start_place` reads float x/y/z/heading at +0/+4/+8/+0xc; `place_text` uses text offset +0x10 and label hashes +0x14/+0x18; trailing word unknown. |
| CategoryRow | `get_item` and `page_items` use 0x0c stride, text offset +0, first/count +4/+6; `cat_name` uses +8 hash. |
| WordRow | `wd_label` binary search, 0x0c stride, hash +0 and text offset +8; +4 not identified. |
| ImageDictRow / ImageTextureRow | `get_item`/`pad_hook`: strides 0x18/0x10, dictionary hash pair +0/+4, name pointer +8, first/count +0x10/+0x12, texture dimensions +4/+6 and label pointer +8. |
| EffectRow / EffectList | `get_item`, `run_action`, `page_items`: list pointer/count/name, stride 0x18; effect records stride 8, hash +4. |
| DebugEvent | `dbg_log` and hooks use 256 entries, stride 12: frame, event type, acquisition index, detail and timestamp delta. Last word is also used for float event payloads. |
| LabelEntry | `lbl_text`, `cat_name`, `place_text`: 64 entries, stride 0x38, hash +0, readiness +4, text +8. |
| WarpState | `warp_seat` and `teleport_tick`: 0x38 bytes, ID +8, float destination x/y/z +0x18/+0x1c/+0x20, vehicle pointer +0x28, seat +0x30, retry/flags +0x34. |
| TeleportState | Original compiler emitted `g_tp.0`, `.1`, `.3` through `.14`; `teleport_tick` and `tp_start_place` establish byte state flags, integer counters, and float positions. Split allocation does not establish original aggregate offsets. |
| WardrobeVariantRow | `teleport_tick` indexes `g_wv` in 10-word records: hash +0, 8 variants +4, count +0x24. |
| ModelState / ModelResult | `model_tick`: state +0, retries +4, spawn +8, ticks +0xc, 12-byte request +0x10, model +0x38, saved ped ID +0x48, player ped ID +0x68, position +0x78. Outfit uses +0x20 request and +0x30/+0x34 state/counter. Result is pointer +0 and 16-byte entity ID +8. Unidentified regions are padding. |
| PreviewState / PreviewRow | `pv_name`, `get_item`: 0x550-byte state, magic +0, count +8, sixteen 0x28-byte records from +0x10, cached names at +0x290, cached identifiers at +0x510. Record (see `PreviewRow` in globals.h, corrected by GapScan from the disassembly): identifier +4, flags[3] +8, position +0xc, model hash +0x18, entity +0x20. `preview_state()` selects external scratch +0x5000 or local fallback. |

The 0x4000 control page is distinct from the 64 KiB external scratch allocation: the pointer at absolute 0x9200000800 addresses that allocation. The menu uses scratch +0x5000 for preview state and +0x6000 onward for wind/cloud restoration records. The control block itself is only 0x220 bytes.

## Build

*Superseded: the final build is in the Makefile (Homebrew clang/LLD 22.1.8, full LTO, `-momit-leaf-frame-pointer`; see ../README section in decompiled/README.md).* Initial flags: target `x86_64-pc-freebsd12-elf`, `-ffreestanding -fno-builtin -nostdlib -fPIC -O2 -std=gnu17 -mavx2 -mfma -mbmi -mbmi2 -Wall -Wextra`. The original disassembly contains AVX/AVX2 and FMA instructions; BMI flags permit, but do not require, the corresponding instructions. `ld.lld -shared -Bsymbolic --no-undefined -z max-page-size=0x4000 --build-id=none -e menu_entry -T menu.ld` links with `menu_entry` as entry and exports memcpy/memset. The original dynamic symbol table likewise exports just those two functions. The linker script requests an RWX text PT_LOAD, RW constants PT_LOAD and RW data PT_LOAD with 16 KiB alignment. Generated pointer data must be local-bindable for RELATIVE relocations. Full-link characteristics require checking after modules are supplied.

## ELF table inventory

| Symbol | VA | Bytes | Named Ghidra users |
|---|---:|---:|---|
| `kAnims` | `0x1f230` | `0x7e0` | get_item, gfx_tick, pv_layout |
| `kImgDicts` | `0x1fa10` | `0x510` | get_item, gfx_tick, pad_hook, page_items, pv_layout |
| `kFxLists` | `0x1ff20` | `0x48` | get_item, gfx_tick, page_items, run_action |
| `kPages` | `0x1ff70` | `0x2d0` | get_item, page_items |
| `kMain` | `0x20240` | `0x150` | — |
| `kDebug` | `0x20390` | `0x230` | — |
| `kQuality` | `0x205c0` | `0x20` | — |
| `kPreview` | `0x205e0` | `0x310` | — |
| `kNested` | `0x208f0` | `0x70` | — |
| `kTextures` | `0x20960` | `0xa8` | — |
| `kSeats` | `0x20a10` | `0x10` | — |
| `kTeleport` | `0x20a20` | `0x268` | — |
| `kPlayer` | `0x20c90` | `0x70` | — |
| `kNotify` | `0x20d00` | `0x348` | — |
| `kEspCol` | `0x21050` | `0x48` | — |
| `kEsp` | `0x210a0` | `0x428` | — |
| `kWorld` | `0x214d0` | `0xa8` | — |
| `kWxWind` | `0x21580` | `0x38` | — |
| `kWxClouds` | `0x215c0` | `0x50` | — |
| `kWeatherPage` | `0x21610` | `0x428` | — |
| `kTime` | `0x21a40` | `0x348` | — |
| `kMisc` | `0x21d90` | `0x38` | — |
| `kPostFx` | `0x21dd0` | `0xe0` | — |
| `kWaterLook` | `0x21eb0` | `0x58` | — |
| `kWater` | `0x21f10` | `0xa8` | — |
| `kVehicle` | `0x21fc0` | `0x268` | — |
| `kRgbZone` | `0x22230` | `0x30` | — |
| `kVehPaint` | `0x22260` | `0x2a0` | — |
| `kWdSex` | `0x22500` | `0x18` | get_item, gfx_tick |
| `kVehGroup` | `0x22520` | `0x70` | get_item, gfx_tick |
| `kImgTex` | `0x22590` | `0x3770` | get_item, pad_hook, pv_layout |
| `kPaintFam` | `0x25d20` | `0x80` | get_item |
| `kWheelType` | `0x25da0` | `0x50` | get_item |
| `gta6_blip_sprites` | `0x25df0` | `0x96d8` | get_item, pad_hook, pv_layout, pv_name |
| `kWeather` | `0x2f4d0` | `0xe0` | run_action |
| `kShopCatGeneric` | `0x2fad0` | `0x10` | gfx_tick, vc_cat_name |
| `kShopCatHasLabel` | `0x2faf0` | `0x10` | gfx_tick, vc_cat_name |
| `GTA6_CTL_DPAD_UP` | `0x302a0` | `0x54` | script_hook |
| `GTA6_CTL_DPAD_DOWN` | `0x30300` | `0x40` | script_hook |
| `GTA6_CTL_DPAD_LEFT` | `0x30340` | `0x88` | script_hook |
| `GTA6_CTL_DPAD_RIGHT` | `0x303d0` | `0x98` | script_hook |
| `GTA6_CTL_SQUARE` | `0x30470` | `0xe8` | script_hook |
| `GTA6_CTL_CIRCLE` | `0x30560` | `0xbc` | script_hook |
| `GTA6_CTL_CROSS` | `0x30620` | `0xd8` | script_hook |
| `kPlaces` | `0x30700` | `0xc1c0` | get_item, teleport_tick |
| `kSecrets` | `0x3c8c0` | `0x46c0` | get_item, place_text, teleport_tick |
| `kWdCats` | `0x40f80` | `0x283c` | teleport_tick, wd_scan |
| `kWdWords` | `0x437c0` | `0x14b8` | teleport_tick, wd_label |
| `kWdText` | `0x44c80` | `0x3084` | get_item, gfx_tick, teleport_tick, wd_label |
| `kWdNames` | `0x56450` | `0x15330` | wd_label |
| `kWdNameText` | `0x6b780` | `0x21948` | — |
| `kBsCat` | `0x8d0e0` | `0x9c` | teleport_tick |
| `kModels` | `0x8d180` | `0x9c00` | get_item, teleport_tick |
| `kMenuSound` | `0x96d80` | `0x1c` | pad_hook, sound, teleport_tick |
| `kWaterLookV` | `0x96da0` | `0x108` | script_hook |
| `kWxWindHash` | `0x96eb0` | `0x1c` | script_hook |
| `kVeh` | `0x96ed0` | `0x1470` | get_item, script_hook |
| `kPaintLayers` | `0x98340` | `0x14` | script_hook |
| `kPaintCat` | `0x98360` | `0x14` | script_hook, vc_fill |
| `kVehCat` | `0x98380` | `0x378` | gfx_tick, script_hook, vc_cat_name, vc_fill, vc_rows |
| `kEspRgb` | `0x98750` | `0x1b` | esp_line |
| `kIconUrl.rel` | `0x9876c` | `0x1c` | — |
| `kIconTxd` | `0x988c0` | `0x38` | gfx_tick |
| `kPlaceCats` | `0x98900` | `0x240` | get_item, gfx_tick, page_items |
| `kSecretCats` | `0x98b40` | `0x138` | get_item, gfx_tick, page_items |
| `kModelCats` | `0x98c80` | `0xcc` | get_item, gfx_tick, page_items |
| `kVehClass` | `0x98d50` | `0xc0` | get_item, gfx_tick, page_items |
| `kPostFxA` | `0x98e10` | `0x620` | — |
| `kPostFxB` | `0x99430` | `0x568` | — |
| `kPostFxC` | `0x999a0` | `0x40` | — |
| `kPlaceText` | `0x999e0` | `0x8cf6` | get_item, gfx_tick, place_text |
| `kSecretText` | `0xa26e0` | `0x4fc3` | get_item, gfx_tick, place_text |
| `kVehText` | `0xa76b0` | `0x312` | get_item, gfx_tick |
| `kWdGroupOff` | `0xa79d0` | `0x2c` | get_item, gfx_tick |
| `kModelText` | `0xa7a00` | `0x82a2` | get_item, gfx_tick |
| `kVehCatNames` | `0xafcb0` | `0x556` | gfx_tick, vc_cat_name |
| `kPostFxText` | `0xb0210` | `0x20a6` | — |
| `GTA6_HUD_SOUNDS` | `0xb22c0` | `0x110` | get_item, run_action |
| `kOutfitNameText` | `0xb23d0` | `0x4a5b` | — |
| `kOutfitNames` | `0xb6e30` | `0x41d0` | outfit_label |
| `kIconW` | `0xbb000` | `0xe` | icon_put |

## ELF global inventory

`.data` values are copied exactly from the original; `.bss` values are zero. Split compiler names are listed individually below but declared as aggregate globals.

| Symbol | VA | Bytes | Named Ghidra users |
|---|---:|---:|---|
| `g_wxHold` | `0xcc00c` | `0x4` | script_hook |
| `g_tmConsole` | `0xcc020` | `0x30` | script_hook |
| `g_vsIdx` | `0xcc050` | `0x4` | run_action, script_hook |
| `g_vsDist` | `0xcc054` | `0x4` | script_hook |
| `g_vsReplace` | `0xcc058` | `0x4` | script_hook |
| `g_vsInside` | `0xcc05c` | `0x4` | script_hook |
| `g_rgbR` | `0xcc060` | `0x4` | script_hook |
| `g_vcStyle` | `0xcc064` | `0x4` | get_item, pad_hook, vc_fill |
| `g_espDist` | `0xcc068` | `0x4` | script_hook |
| `g_espLead` | `0xcc06c` | `0x4` | script_hook |
| `g_espAnchor` | `0xcc070` | `0x4` | script_hook |
| `g_espOrg` | `0xcc074` | `0x4` | esp_line, script_hook |
| `g_espVisible` | `0xcc078` | `0x4` | script_hook |
| `g_espLines` | `0xcc07c` | `0x4` | script_hook |
| `g_espBox` | `0xcc080` | `0x4` | script_hook |
| `g_espColBox` | `0xcc084` | `0x4` | script_hook |
| `g_espBones` | `0xcc088` | `0x4` | script_hook |
| `g_espHead` | `0xcc08c` | `0x4` | script_hook |
| `g_espPx` | `0xcc090` | `0x4` | esp_line |
| `g_iconsOn` | `0xcc094` | `0x4` | gfx_tick, icons_init, pm_init |
| `g_animOn` | `0xcc098` | `0x4` | gfx_tick |
| `g_font` | `0xcc09c` | `0xc` | gfx_tick, icons_layout, run_action |
| `g_soundCount` | `0xcc0a8` | `0x4` | — |
| `g_pv` | `0xcc0b0` | `0x1c` | run_action |
| `g_blipCount` | `0xcc0cc` | `0x4` | — |
| `g_imgDictCount` | `0xcc0d0` | `0x4` | — |
| `g_animCount` | `0xcc0d4` | `0x4` | — |
| `g_dbgX` | `0xcc0d8` | `0x4` | dbg_sample |
| `g_dbgW` | `0xcc0dc` | `0x4` | dbg_sample |
| `g_dbgY` | `0xcc0e0` | `0x4` | dbg_sample |
| `g_dbgThrW` | `0xcc0e4` | `0x4` | dbg_sample |
| `g_dbgThrR` | `0xcc0e8` | `0x4` | dbg_sample |
| `g_args` | `0xcc100` | `0x8` | acq_hook, menu_entry, pad_hook, script_hook |
| `g_scriptFrame` | `0xcc108` | `0x4` | script_hook |
| `g_frame` | `0xcc10c` | `0x4` | acq_hook, become, change, dbg_log, dbg_sample, gfx_tick, go, pad_hook, run_action, script_hook, sound, teleport_tick, tp_start_floor, tp_start_place, tp_start_street, warp_seat |
| `g_reqUi` | `0xcc110` | `0x4` | pad_hook, script_hook |
| `g_reqTxd` | `0xcc118` | `0x8` | pad_hook, script_hook |
| `g_acq_orig` | `0xcc120` | `0x8` | acq_hook |
| `g_acqFrame` | `0xcc128` | `0x4` | acq_hook, change, dbg_log, dbg_sample, gfx_tick, go, pad_hook, script_hook |
| `g_acqIdx` | `0xcc12c` | `0x4` | acq_hook, change, dbg_log, dbg_sample, gfx_tick, go, pad_hook, script_hook |
| `g_orig` | `0xcc130` | `0x8` | menu_entry, pad_hook |
| `g_fnGettimeofday` | `0xcc138` | `0x8` | script_hook |
| `g_fnUtcToLocal` | `0xcc140` | `0x8` | script_hook |
| `g_vsReq` | `0xcc148` | `0x8` | script_hook |
| `g_hookLog` | `0xcc150` | `0x40` | acq_hook, pad_hook, script_hook |
| `g_hookPos` | `0xcc190` | `0x4` | acq_hook, pad_hook, script_hook |
| `g_dbgOn` | `0xcc194` | `0x4` | acq_hook, dbg_sample, pad_hook, script_hook |
| `g_evtPos` | `0xcc198` | `0x4` | acq_hook, change, dbg_log, dbg_sample, gfx_tick, go, pad_hook, script_hook |
| `g_evt` | `0xcc1a0` | `0xc00` | acq_hook, change, dbg_log, dbg_sample, gfx_tick, go, pad_hook, script_hook |
| `g_padTsc` | `0xccda0` | `0x8` | acq_hook, change, dbg_log, dbg_sample, gfx_tick, go, pad_hook, script_hook |
| `g_ui_active` | `0xccda8` | `0x4` | gfx_tick, pad_hook, script_hook |
| `g_open` | `0xccdac` | `0x4` | gfx_tick, pad_hook, script_hook |
| `g_sndQueue` | `0xccdb0` | `0x10` | become, change, pad_hook, run_action, script_hook, sound, teleport_tick, tp_start_floor, tp_start_place, tp_start_street, warp_seat |
| `g_sndDue` | `0xccdc0` | `0x10` | become, change, pad_hook, run_action, script_hook, sound, teleport_tick, tp_start_floor, tp_start_place, tp_start_street, warp_seat |
| `g_tp.0` | `0xccdd0` | `0x1` | teleport_tick, tp_finish, tp_start_floor, tp_start_place, tp_start_street |
| `g_tp.1` | `0xccdd4` | `0x1` | teleport_tick, tp_start_floor, tp_start_place, tp_start_street |
| `g_tp.3` | `0xccdd8` | `0x4` | teleport_tick, tp_start_floor, tp_start_place, tp_start_street |
| `g_tp.4` | `0xccddc` | `0x4` | teleport_tick, tp_start_floor, tp_start_place, tp_start_street |
| `g_tp.5` | `0xccde0` | `0x4` | teleport_tick, tp_start_floor, tp_start_place, tp_start_street |
| `g_tp.6` | `0xccde4` | `0x4` | teleport_tick, tp_start_floor, tp_start_place, tp_start_street |
| `g_tp.7` | `0xccde8` | `0x4` | teleport_tick, tp_start_floor, tp_start_place, tp_start_street |
| `g_tp.8` | `0xccdec` | `0x4` | teleport_tick, tp_finish, tp_start_floor, tp_start_place, tp_start_street |
| `g_tp.9` | `0xccdf0` | `0x4` | teleport_tick, tp_start_floor, tp_start_place, tp_start_street |
| `g_tp.10` | `0xccdf4` | `0x4` | teleport_tick, tp_start_floor, tp_start_place, tp_start_street |
| `g_tp.11` | `0xccdf8` | `0x4` | teleport_tick, tp_start_floor, tp_start_place, tp_start_street |
| `g_tp.12` | `0xccdfc` | `0x4` | teleport_tick, tp_start_floor, tp_start_place, tp_start_street |
| `g_tp.13` | `0xcce00` | `0x4` | teleport_tick, tp_start_floor, tp_start_place, tp_start_street |
| `g_tp.14` | `0xcce04` | `0x4` | teleport_tick |
| `g_warp` | `0xcce08` | `0x38` | teleport_tick, warp_seat |
| `g_noShuffle` | `0xcce40` | `0x4` | teleport_tick, warp_seat |
| `g_tpReq` | `0xcce44` | `0x4` | run_action, teleport_tick |
| `g_tpSaved.0` | `0xcce48` | `0x4` | teleport_tick |
| `g_tpSaved.1` | `0xcce4c` | `0x4` | teleport_tick |
| `g_tpSaved.2` | `0xcce50` | `0x4` | teleport_tick |
| `g_tpHasSaved` | `0xcce54` | `0x1` | teleport_tick |
| `g_tpSeat` | `0xcce58` | `0x4` | teleport_tick |
| `g_tpPlace` | `0xcce5c` | `0x4` | run_action, teleport_tick |
| `g_mdlReq` | `0xcce60` | `0x4` | run_action, teleport_tick |
| `g_mdl` | `0xcce68` | `0x88` | teleport_tick |
| `g_mdlIdx` | `0xccef0` | `0x4` | run_action, teleport_tick |
| `g_mdlRes` | `0xccf10` | `0x18` | teleport_tick |
| `g_ofReq` | `0xccf28` | `0x4` | run_action, teleport_tick |
| `g_wdReq` | `0xccf68` | `0x4` | run_action, teleport_tick |
| `g_wdVar` | `0xccf6c` | `0x4` | teleport_tick |
| `g_wvScan` | `0xccf80` | `0x4` | pad_hook, teleport_tick |
| `g_rev` | `0xccf84` | `0x4` | gfx_tick, go, pad_hook, run_action, script_hook, teleport_tick |
| `g_page` | `0xccf88` | `0x4` | draw_row, gfx_tick, go, icons_layout, pad_hook, pm_layout, pv_layout, rows_layout, script_hook, teleport_tick |
| `g_wvN` | `0xccf8c` | `0x4` | get_item, pad_hook, teleport_tick |
| `g_wvVal` | `0xccf90` | `0x60` | get_item, teleport_tick |
| `g_wvCur` | `0xccff0` | `0x60` | teleport_tick |
| `g_wv` | `0xcd050` | `0x3c0` | teleport_tick |
| `g_wvText` | `0xcd410` | `0xf00` | teleport_tick |
| `g_wvOpts` | `0xce310` | `0x600` | get_item, teleport_tick |
| `g_wvName` | `0xce910` | `0x900` | get_item, teleport_tick |
| `g_bsScan` | `0xcf210` | `0x4` | pad_hook, teleport_tick |
| `g_bsVal` | `0xcf220` | `0x9c` | get_item, teleport_tick |
| `g_bsCur` | `0xcf2c0` | `0x9c` | teleport_tick |
| `g_bsN` | `0xcf360` | `0x9c` | get_item, teleport_tick |
| `g_bsItems` | `0xcf400` | `0x1380` | teleport_tick |
| `g_bsName` | `0xd2f20` | `0x138` | get_item, teleport_tick |
| `g_lbl` | `0xd3460` | `0xe00` | cat_name, game_name, gfx_tick, lbl_text, outfit_label, place_text, teleport_tick, vc_cat_name |
| `g_lblNew` | `0xd4260` | `0x4` | pad_hook, teleport_tick |
| `g_pvLocal` | `0xd4268` | `0x550` | get_item, pad_hook, pv_name, pv_scan, teleport_tick |
| `g_nfReq` | `0xd47bc` | `0x4` | run_action, script_hook |
| `g_wFlood` | `0xd47c0` | `0x4` | script_hook |
| `g_wLook` | `0xd4c44` | `0x4` | script_hook |
| `g_wWave` | `0xd4c48` | `0x4` | script_hook |
| `g_wxReq` | `0xd4c4c` | `0x4` | run_action, script_hook |
| `g_wxWind` | `0xd5850` | `0x4` | script_hook |
| `g_wxClouds` | `0xd5854` | `0x4` | script_hook |
| `g_fxReq` | `0xd5858` | `0x4` | run_action, script_hook |
| `g_tmReq` | `0xd586c` | `0x4` | run_action, script_hook |
| `g_tmSync` | `0xd5870` | `0x4` | script_hook |
| `g_tmH` | `0xd5874` | `0x4` | script_hook |
| `g_tmM` | `0xd5878` | `0x4` | script_hook |
| `g_tmFreeze` | `0xd587c` | `0x4` | script_hook |
| `g_vsDelete` | `0xd5aa0` | `0x4` | run_action, script_hook |
| `g_vsOld` | `0xd5ab0` | `0x10` | script_hook |
| `g_vsLast` | `0xd5ac0` | `0x10` | script_hook |
| `g_rgbReq` | `0xd5ad4` | `0x4` | run_action, script_hook |
| `g_rgbZone` | `0xd5ad8` | `0x4` | script_hook |
| `g_rgbG` | `0xd5adc` | `0x4` | script_hook |
| `g_rgbB` | `0xd5ae0` | `0x4` | script_hook |
| `g_vcReq` | `0xd5ae4` | `0x4` | run_action, script_hook |
| `g_vcCat` | `0xd5ae8` | `0x4` | get_item, gfx_tick, pad_hook, script_hook, vc_fill |
| `g_vcScan` | `0xd5aec` | `0x4` | pad_hook, script_hook |
| `g_vcRowN` | `0xd5af0` | `0x4` | get_item, pad_hook, page_items, script_hook, vc_rows |
| `g_vcN` | `0xd5af4` | `0x4` | get_item, pad_hook, page_items, script_hook, vc_fill |
| `g_wdItems` | `0xd5b00` | `0x5000` | get_item, run_action, vc_add_from, vc_collect, vc_fill, vc_rows, wd_scan |
| `g_vcRows` | `0xdab00` | `0x6f` | get_item, page_items, vc_rows |
| `g_vWash` | `0xdab7c` | `0x4` | run_action, script_hook |
| `g_vDirt` | `0xdab80` | `0x4` | script_hook |
| `g_vGod` | `0xdab84` | `0x4` | script_hook |
| `g_vTyres` | `0xdab88` | `0x4` | script_hook |
| `g_espOn` | `0xdab8c` | `0x4` | script_hook |
| `g_espAnimals` | `0xdab90` | `0x4` | script_hook |
| `g_espDead` | `0xdab94` | `0x4` | script_hook |
| `g_espLeft` | `0xdab98` | `0x4` | esp_line, script_hook |
| `g_espColLine` | `0xdab9c` | `0x4` | script_hook |
| `g_espColBone` | `0xdaba0` | `0x4` | script_hook |
| `g_espDepth` | `0xdaba4` | `0x4` | script_hook |
| `g_espOrgXY.0` | `0xdaba8` | `0x4` | esp_line, script_hook |
| `g_espOrgXY.1` | `0xdabac` | `0x4` | esp_line, script_hook |
| `g_valRev` | `0xdb4b4` | `0x4` | change, gfx_tick |
| `g_scrollRev` | `0xdb4b8` | `0x4` | gfx_tick, go |
| `g_sel` | `0xdb4bc` | `0x4` | draw_row, gfx_tick, go, pad_hook, pv_layout, rows_layout |
| `g_first` | `0xdb4c0` | `0x4` | draw_row, gfx_tick, go, icons_layout, pad_hook, pm_layout, rows_layout |
| `g_imgDict` | `0xdb4c8` | `0x4` | get_item, gfx_tick, pad_hook, page_items, pv_layout |
| `g_placeCat` | `0xdb4cc` | `0x4` | get_item, gfx_tick, pad_hook, page_items |
| `g_secretCat` | `0xdb4d0` | `0x4` | get_item, gfx_tick, pad_hook, page_items |
| `g_modelCat` | `0xdb4d4` | `0x4` | get_item, gfx_tick, pad_hook, page_items |
| `g_ofCount` | `0xdb4d8` | `0x4` | get_item, pad_hook, page_items, run_action |
| `g_wdN` | `0xdb4dc` | `0xc` | get_item, pad_hook, page_items, wd_scan |
| `g_wdSex` | `0xdb4e8` | `0x4` | get_item, gfx_tick, pad_hook, page_items, run_action |
| `g_wdGroupN` | `0xdb4ec` | `0x4` | pad_hook, page_items |
| `g_fxList` | `0xdb4f0` | `0x4` | get_item, gfx_tick, pad_hook, page_items, run_action |
| `g_vehClass` | `0xdb4f4` | `0x4` | get_item, gfx_tick, pad_hook, page_items |
| `g_vcGroup` | `0xdb4f8` | `0x4` | get_item, gfx_tick, pad_hook, page_items |
| `g_wdGroup` | `0xdb4fc` | `0x4` | gfx_tick, pad_hook |
| `g_wdCat` | `0xdb500` | `0x4` | gfx_tick, pad_hook, wd_scan |
| `g_fontTarget` | `0xdb504` | `0x4` | gfx_tick, icons_layout, pad_hook, run_action |
| `g_lblQuiet` | `0xdb508` | `0x1` | cat_name, game_name, gfx_tick, lbl_text, outfit_label, pad_hook, place_text, position_text, vc_cat_name |
| `g_lblNext` | `0xdb50c` | `0x4` | cat_name, game_name, gfx_tick, lbl_text, outfit_label, pad_hook, place_text, vc_cat_name |
| `g_ofItems` | `0xdb510` | `0x8` | get_item, pad_hook, run_action |
| `g_wdGroupFirst` | `0xdb518` | `0x4` | get_item, pad_hook |
| `g_wdFirst` | `0xdb51c` | `0xc` | get_item, pad_hook, run_action, wd_scan |
| `g_pvShown` | `0xdb528` | `0x4` | pad_hook, pv_name |
| `g_blipSorted` | `0xdb52c` | `0x4` | get_item, pad_hook, pv_layout |
| `g_blipOrder` | `0xdb530` | `0xc92` | get_item, pad_hook, pv_layout |
| `g_sepLbl` | `0xdc1d0` | `0x180` | icons_layout, sep_draw |
| `g_sepW` | `0xdc350` | `0xc0` | icons_layout, sep_draw |
| `g_dbgSig` | `0xdc410` | `0x8` | dbg_sample |
| `g_handle0` | `0xdc418` | `0x4` | pad_hook |
| `g_fakeFrames` | `0xdc41c` | `0x4` | pad_hook |
| `g_fakePad` | `0xdc420` | `0x4` | pad_hook |
| `g_prevBack` | `0xdc424` | `0x4` | pad_hook |
| `g_prevOk` | `0xdc428` | `0x4` | pad_hook |
| `g_prevCombo` | `0xdc42c` | `0x4` | pad_hook |
| `g_depth` | `0xdc430` | `0x4` | pad_hook |
| `g_stackPage` | `0xdc440` | `0x20` | pad_hook |
| `g_stackSel` | `0xdc460` | `0x20` | pad_hook |
| `g_navHeld` | `0xdc480` | `0x4` | pad_hook |
| `g_navFrames` | `0xdc484` | `0x4` | pad_hook |
| `g_lrHeld` | `0xdc488` | `0x4` | pad_hook |
| `g_lrFrames` | `0xdc48c` | `0x4` | pad_hook |

## Remaining uncertainties

Some state members and data-table fields are identified only by access width and stride. Model and preview state gaps are explicitly reserved, not asserted to be unused. Static local symbols (including their tables) are owned by the corresponding module rather than `globals.c`. Table-row declarations and table-generation verification are owned by the table reconstruction.
