# Verification — runtime.c, items.c, scan.c

Group: every function in `src/runtime.c`, `src/items.c`, `src/scan.c`.
Every function was walked instruction by instruction against
`raw/LeonidaMenu.disasm.txt` (Ghidra pseudo-C only as a cross-check) and against the
rebuilt disassembly.

Metric (`tools/compare_consts.py`), per function, missing/extra large immediates
(my group only; functions not listed are 0/0):

| function | before | after | residual class |
|---|---|---|---|
| become | 11/10 (2 miss, 1 extra) | 11/10 | const-fold + float materialisation |
| fontapp | 3/2 (1 miss) | 3/2 | bitmap test vs pointer table |
| free_seat | 8/7 (1 miss) | 8/7 | -99 vs UINT32_MAX via `lea` |
| get_item | 14/15 (1 miss, 2 extra) | 14/15 | group init, div magic, memset leak |
| pv_name | 3/4 (1 extra) | 3/4 | memset leak (preview_get helper) |
| pv_scan | 10/11 (1 extra) | 10/11 | memset leak (preview_get helper) |
| tp_start_floor | 6/5 | 6/5 | const-fold + float materialisation |
| tp_start_place | 8/6 | 8/6 | const-fold |
| tp_start_street | 15/8 | 15/8 | const-fold + shared inlined sound body |
| vc_fill | 9/9 (2 miss, 2 extra) | 9/9 | range-check / negative index arithmetic |
| vc_paint_rgb | 19/23 (1 miss, 5 extra) | 19/23 | range-check + binary-search pivots |
| vc_rows | 7/1 (6 miss) | 7/1 | kVehCat[108..110] const-fold |
| veh_item_label | 2/1 (1 miss) | 2/1 | `hi = -1` encoding |
| warp_seat | 12/9 (3 miss) | 12/9 | `& 0x1ffff` reuse + const-fold |
| wd_scan | 10/22 (12 extra) | 10/22 | vector-broadcast vs immediate tags |

All other group functions (memset, memcpy, run_probe, acq_hook, dbg_sample, menu_entry,
dbg_log, sound, hero_vehicle, pv_alive, vehicle_at, objective_pos, tp_finish,
ped_delete, get_item's helpers html_c/iapp/cat_name/game_name/vc_cat_name/lbl_text/
hexapp/wd_label/place_text/outfit_label/veh_item_label/gta6_hud_sound_name, scan.c's
vc_item_def/vc_collect/vc_add_from) are 0/0.

## Fixes (behavioural)

1. **`tp_finish` heading argument slot (0x13eb0).** The original builds the create-ped
   argument block as `{entity(2 slots), x, y, z, heading, 0, …}`: at 0x13f28
   `vinsertps xmm0, xmm1, xmm2, 0x1c` puts `{y,z}` next to the heading
   (`xmm3 = g_tp.8`) and `vmovups [rbp-0x9c], xmm0` writes dwords 5,6,7,8, i.e.
   heading = **dword 7** (byte offset base+0x1c), dword 8 = 0. The C wrote
   `*(float*)&args[8]`, shifting heading one slot late. Checked against the handler
   itself (`gamedis.py 0x6f753e0`): it loads `[args+0x10]` as the 4-float
   `{x,y,z,heading}` vector and `[args+0x20]` (dword 8) as the separate rotation
   argument, so slot 7 is the heading. Fixed.
2. **`run_probe` negative-arg-count call (0xc3a0).** Original 0xc469..0xc47d loads
   `rdi..r9` from `probe_args[0..5]` before `call rax`
   (`rdi=[ctl+0x50]`, `rsi=[+0x58]`, `rdx=[+0x60]`, `rcx=[+0x68]`,
   `r8=0x1c(%rbx+0x68)` high lane = args[4], `r9=args[5]`), i.e. a raw six-argument
   call. The C called it with no arguments. Now
   `((uint64_t(*)(u64,u64,u64,u64,u64,u64))handler)(args[0..5])`; the rebuilt code
   loads the same six registers (0x12bd3).
3. **`ped_delete` entity argument (0x13a70).** Original keeps a 16-byte copy
   (`[rbp-0x20]/[rbp-0x18]`) and passes `ctx.args = &slot` with `slot = &copy`
   (0x13a8a, 0x13a92, 0x13acd), so the native receives a pointer to the entity
   handle. The C passed `&ref` where `ref` was the caller's `uint64_t*` (a pointer to
   a pointer): the handler 0x7033b20 does `r12 = args[0]; entity = *(u64*)r12`, so
   the game would have read a pointer value as the handle. Now the copy is passed
   (`args[0] = (uintptr_t)copy`, rebuilt 0x143b8/0x143cc identical to the original).
4. **`wd_label` tree walk bound (0x13b10).** Original allows passes while
   `r14 < 7` after each parent lookup (0x13c2c `cmp r14d,7; jb`), i.e. at most 8
   nodes; the C used `pass < 9`. Now `pass < 8`.

## Per-function review (semantics confirmed)

### runtime.c
- **memset 0x0 / memcpy 0xd0.** Original: `n==0` → return; `n<8` → byte loop;
  `n<0x80` → 8-byte loop + tail; else 128-byte `ymm` loop, then 8-byte loop, then
  bytes. memcpy additionally requires `dest-src >= 0x80` unsigned (forward-only).
  C matches (`Vec32` = 32-byte vectors, `Unaligned64` tail, same unsigned distance
  test). No immediates differ.
- **run_probe 0xc3a0.** `probe_handler` (+0x40) and `probe_remaining` (+0x48) gates;
  16×u64 args copied from +0x50; 32-byte zeroed result at -0x30; non-negative count
  → `NativeCtx{args,result,count,zeroed data}` at -0x78; store 32-byte result to
  +0xd0, `--remaining`, `++completed`. All offsets match `ControlBlock`.
- **acq_hook 0xc4b0.** Calls `g_acq_orig(obj)` first; trigger (+0xf8) `== obj` →
  run_probe; hud (+0x100) mismatch → return; `g_hookLog[fetch_add(g_hookPos)&63]=0x41`;
  frame reset (`g_acqFrame != g_frame` → set, `g_acqIdx=0`), `++g_acqIdx`;
  `g_dbgOn==2` → inlined dbg_log(kind 6, `retaddr&0x7fff`); `gfx_tick(obj)`;
  tail `dbg_sample`. Match.
- **dbg_sample 0xfea0.** Two buffers from `dbg_sample.bufs` (verified table values
  0x1055c20000 / 0x1057c00000), FNV base 0x811c9dc5, multiplier 0x1000193, select
  {0,0,0,3,4,4,6,7}, shift {5,2,9,15,4,9,5,14}, mask {128,12,8192,32768,112,4096,768,16384}
  (all four vectors byte-compared with the ELF rodata at 0x2f9e0/0x2f840/0x2fa60),
  offset `((x>>7)+30*(y>>7))<<16 | ((x>>5^y>>6)&1)<<11 | ((y>>5^x>>6)&1)<<10 | low`,
  class `2 / 1 / 0` by `bextr(pixel,0xa0a) > g_dbgThrW` then `(pixel&0x3ff) > g_dbgThrR`,
  signature compare per buffer, `dbg_log(b+3, hash)`. Match (loop bounds x ≤ 0xeff
  and x < g_dbgX+g_dbgW).
- **menu_entry 0x100f0.** Slot 0xa3ea780 of `c->game_base` (+0x10); saves g_orig/g_args;
  `loaded` (+0xc)=1; waits on `stop` (+8) with `usleep(16000)` via +0x18; restores slot
  and `loaded=0`; returns 0. Match.
- **dbg_log 0x12760.** `fetch_add(&g_evtPos,1) & 0xff`, event = {frame, kind,
  acqFrame==frame?acqIdx:0, detail, (u32)rdtsc-lo - (u32)g_padTsc}. Match (mask is
  `movzx eax,al` at 0x12794).
- **sound 0x127f0 / sound_hash.** Four `g_sndQueue` slots; on a free slot store
  `kMenuSound[id]` and `g_sndDue[i]=g_frame+2`; else `GAME_PLAY_SOUND(manager, hash,
  bank, 0, 0, -100.0f)` (0x2f700 = -100.0f). Match.
- **tp_start_floor 0x128a0.** g_tp field-for-field: active=1, phase=0, +8/+0xc/+0x10=0,
  target x/y, heading=1e9f, probe_z=z+1 (0x2f68c=1.0f), stream_z=z, fallback=(x,y,z),
  then `tp_request_collision(x,y,z)` with a 4-dword packed block and `sound(3)`.
  Match.
- **warp_seat 0x12a20.** `GAME_HANDLE_FROM_ENTITY(vehicle, g_warp.vehicle_id, 2)`;
  `SET_PED_CONFIG_FLAG(ped, 0x33, seat>=0)`; `g_noShuffle=seat>=0`; `g_warp.vehicle`,
  `.seat`; occupant = `seats ? (seat<15 ? [seats+0x88+4*seat]&0x1ffff : 0x1ffff) :
  0x1ffff`; local-ped compare against `[ped+0x9c]&0x1ffff`; on mismatch
  `0x6eed140(ped, vehicle_id, seat)` then attempts=0, active=1, x/y, z=[vehicle+0x78];
  `sound(3)`. Match (offsets x+0x18, y+0x1c, z+0x20, vehicle+0x28, seat+0x30,
  attempts+0x34 verified against `WarpState`).
- **hero_vehicle 0x12c90.** `0x719f040()` two-slot result; zero handle → 0;
  `*vehicle = ENTITY_FROM_HANDLE(&result)`; `GET_ENTITY_COORDS(handle,1)`; return 0 if
  `x==0 && y==0`; else write x,y,z. Match.
- **pv_alive 0x12dc0.** Vehicle-pool validation (entity ≥ base, `%stride==0`,
  index<count, flags `~&0x1ffff == 0`, `[ent+0x30]==2`), then token
  `record+0x18` vs `[ent+0x20]->0x68`. Match.
- **vehicle_at 0x12e60.** Pool + flags + count gates, `32.0f` scaled int16 offsets
  (`0x70/0x74/0x7c/0x7e`, z `0x78`), `dist² < 1.0f`. Match.
- **free_seat 0x12f20.** `GAME_VEHICLE_LAYOUT(handle)` → layout
  `[+0x670] ?: [+0x668]` → count `[+0x83d]`; `!passenger` → `count ? UINT32_MAX : -99`;
  driver check `~[seats+0x84]&0x1ffff`; `count<=1` → -99; loop `i<=14 && i+1<count`
  returning `i` when `~[seats+0x88+4i]&0x1ffff` (fails → -99). Match.
- **tp_start_street 0x13020.** Ped handle zero → `sound(6)`; coords fallback;
  heading=1e9f, probe_z=1000 (0x447a0000), stream_z=40 (0x42200000); target x/y;
  collision(x,y,40); `sound(3)`. Match.
- **objective_pos 0x13330.** Objective-blip pool, `h>>8` direct slot with
  `[p+0x14a]==0 && [p+0x100] && [p+0x140]==h && p != waypoint`, fallback scan for
  `[p+0x88]==0x1857a152 || [p+0x114]&8`; out = `[entry+0xd0],[entry+0xd4]`. Match.
- **tp_start_place 0x13460.** `z > -99999` (0xc7c34f80) → probe=z+2 (0x2f6c4),
  stream=z+1 (0x2f68c) and fallback = place x,y; else ped coords + probe=1000,
  stream=40 (note the assignment order: g_tp.9 gets xmm2, g_tp.10 gets xmm0 —
  rodata constants checked: 0x2f688=1000.0f, 0x2f6ec=40.0f). heading = place[3],
  collision(x,y,stream_z), `sound(3)`. Match.
- **become 0x13700.** `CHANGE_PLAYER_PED({0, id0, id1, 0,0,0}, 6)` result **slot 0**
  gate (nat_call returns slot[0]); saved/previous/original triad exactly as C
  (`ModelState` +0x48/+0x58/+0x68); create call `{id, x, y, z, 0, 1e9f}` (rodata
  qword 0x2fc00 = {0, 0x4e6e6b28}); delete previous when changed and non-zero; re-create
  original at `x+1.5` (rodata 0x2fba0 = {1.5f, -0.0f}); `if (remember) previous = id`;
  `sound(3)`; return 1. Match.
- **ped_delete 0x13a70** — see fix 3.
- **tp_finish 0x13eb0** — see fix 1; vehicle branch `0x71b2690(entity,0,0)` (5 slots),
  then `nat0(0x70d0b30)`, `g_tp.active=0`.

### items.c
- **iapp 0x1a1a0 / uapp (inlined) / hexapp 0x13e00.** Signed `/10` (`imul 0x66666667;
  sar 0x22` + sign fixup), break condition `(u32)(value-10) > UINT32_MAX-19`, 11-digit
  cap, digits reversed, NUL. uapp unsigned (`0xcccccccd`). hexapp writes `0x` + 8
  nibbles (BEXTR/`shr` chain in the original), returns the NUL pointer. Match.
- **html_c 0x1a010.** Literal sequence `<p align="` + align + `"><font face="$font` +
  iapp(font) + `" size="` + uapp(size) + `" color="#FFFFFF">` + text + `</font></p>`
  — all literals byte-checked (0x2fbc0/0x2fbe0 rodata). Match.
- **lbl_text 0x1a420 / cat_name 0x1a220 / game_name 0x1a2b0.** 64-entry cache
  (hash+0, ready+4, text+8, stride 0x38), `hash==0` → 0, hit requires ready && text[0],
  miss inserts `g_lblNext++ & 63` with ready=0 unless `g_lblQuiet`. Match.
- **vc_cat_name 0x1a340.** `kShopCatHasLabel` / `kShopCatGeneric` bitmaps (bit index
  `category&31`, word `category>>5`) gate the label lookup; fallback
  `kVehCatNames + row->name_offset`. Match.
- **fontapp 0x1b780.** `$font` + uapp(font); names table gate is the 24-bit mask
  0xffdfe1 shifted by `font-7` (bits 0,5,6,7,8,9,10,11,13..23 set → the C's 24-entry
  pointer array with NULLs at 1,2,3,4,12 is equivalent); then `"  "` + name. Match.
- **place_text 0x1b850.** `lbl_text(+0x14)` / `lbl_text(+0x18)`; blob selection is
  `kSecrets <= place < kSecrets+566` → kSecretText else kPlaceText (the original
  compares against kWdCats == kSecrets+566*0x20); fallback `blob+text_offset`;
  `first`, optional `" - "` + second, optional `" "` + `blob+[place+0x1c]`. Match.
- **wd_label 0x13b10** — see fix 4. `kWdNames` (12-byte rows) binary search over
  [0,7235]; tag walk over `wd_label_kTags` {0xa9473ab4, 0xe60617ae, 0x7b0e292d}
  (rodata 0x8d0c8 verified), entries stride 0x18 with hash at +0, count at +0xc,
  value pointer at +0x10; word lookup in `kWdWords` [0,441] appending
  `kWdText+text_offset` + `' '`; final 4 hex digits of the low 16 bits, or
  `"Item "` + hexapp. Match.
- **pv_name 0x1ba50.** preview_get (0x550 zero + magic); `id = [state+0x28+40*idx]`;
  hit requires `[state+0x510+4*idx]==id && state[0x290+40*idx]` → set `g_pvShown` bit
  and append the stored string; miss clears the bit (rotated -2 mask) and resolves the
  sprite name (`gta6_blip_sprites` id at +0, name at +0x10, binary search [0,1608],
  default "vehicle", strip leading `b*_` prefix), x from `[state+0x14+40*idx]`. Match.
- **outfit_label 0x1c1d0.** `kOutfitNames` (12-byte rows) binary search [0,1403] on
  hash; on hit `game_name(row->u_04, kOutfitNameText+row->text_offset)`; miss
  `"Outfit #"` + uapp(index+1). Match.
- **veh_item_label 0x1c380.** registry +0x110 rows / +0x118 count; definition hash at
  `[item+0x10]+0x10`; row stride 0x30, entries +0x10, count u16 +0x18 capped at 16,
  entry hash 0x73186832, `u16[entry+0x10]!=0` → `**(u32**)(entry+8)`. Match.
- **get_item 0x1a490.** Entry: `index<0 || index>=page_items(page)` → 0; static
  bitmask 0x1bc88fd7f78c (bit `page&63`) selects `kPages[page].items[index]`
  (stride 0x38) else the dynamic switch `page-2 ∈ [0,0x2a]` (jump table 0x30174).
  Jump table decoded and every case checked against its block:
  - 2 `action=1, fontapp`; 7 `action=5`, `g_blipSorted ? u16 g_blipOrder[index]`,
    name at +0x10, else hexapp(id) + optional `" (" + parent + " variant)"` with the
    texture (+4) lookup; 8 `kImgDicts` (24-byte) mask `0x1020901` → type 6,
    else type1/page9 + name + `" (" + count(u16+0x12) + ")"` + mask
    `0x3ffffffee1c600` → `" - streamed"`; 9 `action=5`, `kImgTex[first+index]`
    name/width(+4)/height(+6); 10 `action=5, kAnims[index].name`;
    12/14/17 type1/page+1 + `cat_name(blob+text_offset, label_hash)` + `" (" + count + ")"`;
    13/15 `action=13/14`, `arg=cat->first+index`, `place_text(&rows[arg])`;
    16 `[state+8] ? (action=15, pv_name)` else type5 `"No personal vehicles"`;
    18 `action=16`, `arg=first+index`, `game_name(kModels[n].label_hash,
    kModelText+kModels[n].text_offset)`; 20 `g_ofCount ? action=17,
    outfit_label([g_ofItems+32*index], index)`; 22 first three → pages {20,26,27} with
    `"Ready outfits"/"Variants of worn items"/"Body shape"`, else type1/page25,
    arg=index-3, label `kWdText+kWdGroupOff[index-3]`; 23 `g_wdN[sex] ? action=19,
    wd_label([g_wdItems+g_wdFirst[sex]])`; 24 type1/page23, `kWdSex[index]`,
    `g_wdN[index]`; 25 `kWdCats[n]` flags byte +0x13 bit 2 → page 23/arg n+16 else
    page 24/arg n, `cat_name(kWdText+[+8], [+4])`; 26 type4, label `g_wvName+96*index`,
    value `g_wvVal+index`, max `g_wv[index].count-1` (min/step 0 — the original's
    pshufb mask at 0x2fac0 zeroes them), names `g_wvOpts+8*index`; 27 Build/Muscle/
    `g_bsName`/`"Body part"`, `g_bsN[index]<2` → type5 `"not available"`, else type3
    min `index==0`, max `g_bsN[index]-(index!=0)`, step 1; 35 `action=23`,
    label `kPostFxText+kFxLists[g_fxList].rows[index].text_offset`; 38 type1/page39 +
    `kVehText+text_offset` + count(u16+2); 39 `action=25`, arg=n,
    `text_offset ? kVehText+off : lbl_text(hash)` else `"Vehicle "`+hexapp; 40 `seen`
    32-bit group bitmap, index-th distinct group → page43/arg=group/
    `game_name(kVehGroup[group])`, none → page41/arg -1/`"Styles (whole car)"`;
    41 `!g_vcN` → type5 `"Nothing for this vehicle"`; action=28; `g_vcCat<=-2` →
    paint swatch `<font color="#RRGGBB">███</font> ` + `kItemShades[(color>>58)&3]` +
    `kPaintFam[color>>60]` + `" #RRGGBB"` (nibbles 52..32); else `g_vcCat>=0` →
    `lbl_text(veh_item_label(vc_item_def(hash)))`, fallback `"Style"` /
    `vc_cat_name(g_vcCat)` / `game_name(kWheelType[g_vcStyle])` + `" "` +
    iapp(index+1); 43 scan `g_vcRows` counting distinct groups, page 44 when
    `found==8 || (found&0xfd)==0` else 41, arg=found, `vc_cat_name(found)`;
    44 type1/page41, arg=index+1000, `game_name(kWheelType[index])`; default
    `action=2`, iapp(index+1)+". "+`gta6_hud_sound_name(GTA6_HUD_SOUNDS[index])`
    or hexapp. All literals byte-verified ("Build" 0x48e13, "Muscle" 0x52d88,
    "Body part" 0x4e5f4, "Ready outfits" 0x54311, "Variants of worn items" 0x507a3,
    "Body shape" 0x4a608, "Style" 0x4fa53, "Styles (whole car)" 0x4b364, "No outfits"
    0x51754, "No items" 0x4c170, "No personal vehicles" 0x5496f, "Nothing worn has
    variants" 0x52777, "Nothing for this vehicle" 0x4defe, "not available" 0x4ec5c,
    "" 0x4b2db, "Vehicle " 0x1b1a6 imm, " variant)" 0x1b5bf imm).
- **gta6_hud_sound_name 0x1c480.** All 48 hash→string pairs read out of the
  original (Ghidra pseudo-C matches the disasm tree) and compared with the C switch
  one by one; identical.

### scan.c
- **vc_item_def 0x151a0.** Registry (+0x14 count, +0x18 offsets), `off ? [base+off+0x1c]
  : 0` key, unsigned midpoint, hit requires `off && [base+off]==0xa515b30`. Match.
- **vc_paint_rgb 0x15260.** Count gate `count∈[1,9999]` (`(count-10000) < 0xffffd8f1`);
  item scan vtable 0xa515be0 / `[+0x1c]==index`; paint at +0x10; finish list of 14
  hashes (exactly the C array, indexes 0..13, default 14) `<<4`; kind
  0x99f27950→8, 0x5d2e645e→0, 0x42a53815→12, else 4; RGB from bytes +0x14/+0x15/+0x16;
  `*classification = finish*16|kind`. Match.
- **vc_add_from 0x15620.** `!hashes || start>=2560 || count-1>=4095` → start;
  per-hash dedupe against the low dword of `g_wdItems[0..start-1]`; def lookup
  (vtable 0xa515b30, `[+0x19]==1`, optional `[def+0xc]==category` when category≠0);
  append. Argument order verified from the calls: (hashes, count, category=edx,
  start=ecx). Match.
- **vc_collect 0x15440.** Gates (`[list+0x20]`, base, offsets, count<100001);
  `component = [[list+0x20]+0x60]`; mode 0 → preset registry (+0x14/+0x18) scan with
  vtable 0xa5167a0, `[+0x1c]==[data+0x2e0]`, `preset = [p+0x10]`,
  `vc_add_from([preset+0x30],[preset+0x28],category,0)`; main scan vtable 0xa516330,
  `[+0x19]==1`, `[+0x28]==component`, mode → append `[+0x1c]`, else
  `vc_add_from([[item+0x10]+0x28], [[item+0x10]+0x20], category, n)`. Match.
- **vc_rows 0x14000.** `vc_collect(vehicle,data,0,0)`; 111-entry saturating byte
  counters per category hash (the original folds kVehCat[108..110] — values verified);
  row include rules `count>=2`, else selected-list match with `kVehCat[..].u_07&1`,
  else `count==1`; `g_vcRowN`. Match.
- **vc_fill 0x148e0.** Paint mode `g_vcCat<=-2` (index `g_vcCat==-2?0:-3-g_vcCat`,
  category from `kPaintCat`, vtable 0xa515b30/`[+0x19]==1`, refs `[+0x30]`,
  ref index `[+0x70]`, paint `[ref+0x10]`, vtables 0xa514238/0xa5141b8,
  `[paint+0x10]!=0`); pack `hash | rgb<<32 | (kind|brightness)<<56` with
  `brightness = (r + 2b + 5g) >> 9`; insertion sort ascending; else mode
  `g_vcCat>>31`, category `g_vcCat<0?0:kVehCat[g_vcCat].hash`, selected-item
  attachment-count comparison (`[+0x50]`, `[+0x48]` count, `[+0x71]` first,
  cap 256/16) with hash dedupe; style filter `flags&0x20000000040→2`,
  `&0x484→0`, `&0x28→1`, `&0x200→3`, else 4`. Match.
- **wd_scan 0x1eba0.** Registry +0x10/+0x18/+0x20, 0xd0-stride buckets, 16 slots,
  skip `(int8)bucket[slot]<0`, record = records + id*0x58, `[rec+0x18]==kWdCats[cat].u_00`,
  `n<2560`; group walk unless `kWdCats[cat][0x13]&4`: property list `[rec+0x30]`,
  count `[+0x38]`, property hash 0x3a57a0fc, tag count `[+0xc]` capped 32, tags at
  `[+0x10]`, male {0x1c2b2213,0x69bf94f9,0xec8426cf}, female
  {0x6d155a1b,0x5c0bdd1f,0x581034ce}, parent `[rec+4]` via GAME_WARDROBE_ITEM_LOOKUP
  for at most 8 nodes, group mapping as C; entry = `u32 bucket[0x10+12*slot]`,
  `g_wdItems[n++] = entry | group<<32`; shell sort gaps n/2→1 (insertion per gap);
  `g_wdN[3]`, `g_wdFirst`. Match.
- **pv_scan 0x1cd80.** Phase 1 over `state->count` rows (0x28 stride at state+0x10):
  index validation against the blip pool (`[+0x14a]==0`, `[+0x100]`, type
  0xd5287ecc/0x7af2a916) else index=-1 + changed; entity validation against the
  vehicle pool (base/stride/count/flags/`[+0x30]==2`/model at `[+0x18]` vs
  `[[ent+0x20]+0x68]`) else clear +0x20, else store x,y (`[+0x70]+32*int16[+0x7c]`,
  `[+0x74]+32*int16[+0x7e]`) and z `[+0x78]`. Phase 2 over `total`: record gates,
  find an entity within 1.0, slot = existing row with index==i, else the **last**
  empty row matching `entity == row->entity(+0x20)` or planar distance² < 4.0f
  (0x2f6dc = 4.0f); if none and count==16 skip, else zero the row, index=-1,
  ++count; then write index(+0x10), `[rec+0x100]`(+0x14), bytes `[rec+0xf0..0xf2]`
  (+0x18..+0x1a), x/y/z (+0x1c/+0x24), model (+0x28) and entity (+0x30), setting
  `changed` on index/model change. Match.

## Residual differences (all codegen; evidence)

The original was compiled by Homebrew clang **22.1.8** (per the raw/ notes) while the
rebuild is compiled by the project Makefile's **clang 19.1.7** with the same flags
(`-O2 -mavx2 -mfma -mbmi -mbmi2`, same source shape). Several residuals below
(division magic choice, binary-search vs `cmov` lowering, loop vectorisation) are
exactly the kinds of decisions that differ between those two versions; each one is
listed with the original instruction it corresponds to.

1. **`kMenuSound` const-fold** — become/tp_start_floor/tp_start_place/tp_start_street/
   warp_seat miss `0x45021b6f` (and tp_start_street `0xc9206cac`): the original folds
   `kMenuSound[3]`/`[6]` (`mov esi,0x45021b6f` at 0x129b4/0x12c14/0x139ee/0x13a3b/
   0x13270, `mov dword [rcx],…` at the queue stores) because the table is a
   const array with a visible initialiser in the same TU; the rebuild links the table
   from `tables/decoded.c` and loads it (`mov esi,[kMenuSound+0xc]`). Values identical
   (`kMenuSound[3]=0x45021b6f`, `[6]=0xc9206cac`).
2. **tp_start_street shared inlined body** — the original has one inlined `sound()`
   copy per call site (two `GAME_PLAY_SOUND` constants 0x2312970/0xd12ad40 twice);
   clang merged the two rebuild call sites into one shared queue/play block (one copy).
3. **float materialisation** — become/tp_start_floor/tp_start_street extra
   `0x4e6e6b28`/`0x42200000`: the original loads 1e9/40.0f through .rodata
   (`vmovsd [0x2fc00]`, `vmovss [0x2f6ec]`), the rebuild emits the immediate (or vice
   versa).
4. **fontapp 0xffdfe1** — original: `shrx` of the 24-bit presence mask 0xffdfe1; rebuild:
   pointer array with NULL holes (same set of named fonts).
5. **free_seat 0xffffff9d** — original materialises -99 once more (`or eax,-0x63`
   for the `count ? UINT32_MAX : -99` select, 0x12faa); rebuild computes
   `lea r13,[rax+0x62]` from the -99 already in eax.
6. **veh_item_label 0xffffffff** — original `mov edx,0xffffffff` for `hi`; rebuild
   builds -1 with `movzx`+`decl`-style code (no 32-bit immediate).
7. **get_item 0xffffffff** — original initialises `group=-1` (0x1a91d
   `mov eax,0xffffffff; cmovne ebx,eax`) in case 40; the rebuild jumps straight to the
   `group<0` block and only materialises -1 for case 43 (`mov ebx,0xffffffff`).
8. **get_item 0xcccccccd** — unsigned /10 magic used for `iapp(u16 count)` (clang
   proves the value non-negative after `movzx`); the original used the signed magic
   0x66666667. Same quotient for the value range.
9. **0x101010101010101 (get_item / pv_name / pv_scan)** — the rebuilt `memset`
   materialises the broadcast pattern (`movabs rdi,0x0101…01`) while the original
   uses `vpbroadcastb`. Because the original `memset` has no ≥64K immediate it counts
   as "not in the original" for the tool, which then adds its constants to every
   caller of the helper `preview_get` (which inlines memset). Not a source difference.
10. **vc_fill 0x30d3f/0x30d3e, vc_paint_rgb 0xffffd8f1** — range checks lowered
    differently: original `cmp count,0x30d3f/ja` (`count > 199999`) and
    `lea ecx,[count-10000]; cmp 0xffffd8f1`; rebuild `lea ecx,[count-1];
    cmp 0x30d3e/jbe` and `cmp 0x270e/jbe`. Identical predicates.
11. **vc_fill 0xfffffff4** — `kPaintCat` address arithmetic for a negative index
    (`0xfffffff4 - 4*g_vcCat`, i.e. `-12 - 4*g_vcCat = 4*(-3-g_vcCat)`); pure
    addressing.
12. **vc_paint_rgb extra pivots** — clang lowered the 14-hash finish comparison to a
    binary search whose pivots are `hash-1` values (0x3cc8e1dd, 0x4d12dee8,
    0x8a5573e9, 0x982c418e, 0x9ed95523); the original used a `cmove/cmovne` chain
    over the same 14 hashes (0x15260 block). Same classification.
13. **vc_rows kVehCat[108..110]** — the original's 111-iteration unrolled/vectorised
    loop folds the last three table hashes (0x41842dc9 = kVehCat[108],
    0xf225a922 = [109], 0x3e34681f = [110], verified in `tables/decoded.c`); the
    rebuild reads `kVehCat[j].hash` with a runtime index.
14. **wd_scan tags** — original broadcasts the six tag hashes from .rodata
    (0x2f69c/0x2f784/0x2f708 = male, 0x2f70c/0x2f6d0/0x2f750 = female — read and
    compared); rebuild compares with immediates in the scalar paths. Values identical.

## Remaining uncertainties about game semantics

- `run_probe`'s negative-count mode is a raw 6-register call; which game function the
  loader/debug UI installs there is not visible from the menu, so the exact meaning of
  the six arguments is unknown (the register mapping is certain).
- `tp_finish`'s slot 8 (rotation/`0`) and `become`'s 1e9 in the same slot: the handler
  0x6f753e0 treats `[args+0x20]` as a float/vector with an "absolute value > threshold
  → keep" blend, consistent with a rotation sentinel, but the exact game-side meaning
  is inferred from the handler, not documented.
- `pv_scan`'s planar 4.0 radius (2 m) and 1.0 (1 m) entity match radius are taken
  literally from the rodata (0x2f6dc, 0x2f774).
