# VerifyPad — pad_hook (0x10170), go (0x1e520), run_action (0x1e650), change (0x1e970), num_of (0x19be0), page_items (0x19c60)

Files: `src/pad.c`, `src/pad_preview.inc`. Method: walked `raw/LeonidaMenu.disasm.txt`
(Ghidra `raw/LeonidaMenu.ghidra.c` as cross-check) block by block against the C, rebuilt in a
private tree (`/tmp/verify-Pad`) and compared with `tools/compare_consts.py`.

| function | orig/rebuilt immediates (before → after) | missing/extra (before → after) | walked |
|---|---|---|---|
| `pad_hook` | 71/58 → 71/57 | 21/8 → 21/7 | yes |
| `go` | 0/0 → 0/0 | 0/0 | yes |
| `run_action` | 14/12 | 5/3 | yes |
| `change` | 12/6 | 6/0 | yes |
| `num_of` | 2/2 | 1/1 | yes |
| `page_items` | 0/0 | 0/0 | yes |

## Fixes made

1. `pad_hook`: external status words were addressed as `UI_EXTERNAL_STATUS_ADDRESS` (`0x9200000810`)
   with indices `[0]/[1]/[2]`. The original materialises the **`0x9200000800`** base and uses
   `+0x10/+0x14/+0x18` (disasm 0x104cd–0x104ff, byte-verified: `48 b9 …; 8b 41 10`). Behaviour is the
   same address set, but the source shape is the ctrl+0x800 header (offset 0 = ext pointer, +0x10 =
   status, +0x14 = ack, +0x18 = value). Rewrote as `(uint32_t*)UI_EXT_POINTER_ADDRESS` + `[4]/[5]/[6]`.
   Clang19 still folds `0x800+0x10` back to `0x9200000810` (see residual 6).
2. `pad_preview.inc` (inlined in `pad_hook`): the selected-row preview guard now also accepts page 10.
   Original: `cmp page,0xa; ja tail; bt 0x680,page; jae tail` at 0x10f43 (`0x680` = bits 7, 9, 10);
   the C had only 7/9. Note the test is **dead** because the list guard above
   (`cmp page,0x10; ja; bt 0x10280`, bits 7/9/16 at 0x106a2) already returns for page 10 — the source
   had the extra bit anyway, and it is what the binary does.
3. `pad_hook` LR gate: re-checked the branch polarity at 0x126b8 (`cmp cl,1; jne 0x1050f`; jump =
   *skip*). Gate is `… && (!repeated || item.type != 2)` — the existing C is correct (I briefly
   "fixed" it to the inverse and reverted after byte-level re-check). No change.

## Per-function walk notes

### go (0x1e520) — 0 diffs
`visible = min(18,page_items)` signed; `first = (page==g_page)? old_first : 0`; `first = min(first,sel)`;
`first = (sel >= first+visible) ? sel-visible+1 : first`; `g_page/g_first` stores; `pad_event(sel)` only
when `sel != g_sel`; `++g_rev` on page change else `++g_scrollRev` on scroll change. All match.
`pad_event` (inlined at 0x1e591): `g_evtPos` xadd masked `&255`, event = {frame, kind=1, acquire
(g_acqFrame==g_frame ? g_acqIdx : 0), detail=u16, rdtsc_lo - (u32)g_padTsc}, 12-byte stride
(`lea r8,[rax+2*rax]; [g_evt+4*r8]`). Matches `DebugEvent`.

### page_items (0x19c60) — 0 diffs
Jump table 0x300f0 (33 entries, page-9..41) decoded and mapped: 9 kImgDicts, 13 kPlaceCats,
15 kSecretCats, 18 kModelCats, 20 g_ofCount, 23 g_wdN[g_wdSex], 25 g_wdGroupN, 35 kFxLists,
39 kVehClass, 41 g_vcN, rest shared block for 40/43/44 + kPages[page].count. Field offsets verified
against `types.h`: `ImageDictRow.count` u16 @0x12 (stride 0x18), `CategoryRow.count` u16 @+6
(stride 0x0c), `VehicleClassRow.count` u16 @+2 (stride 8), `EffectList.count` (dword read) @+8
(stride 0x18), `VehicleCategoryRow.group` u8 @+6. `n + (n==0)` is `cmp eax,1; adc eax,0`
(unsigned, so negative counts are not bumped). 40/43 loop: `bit = 1<<(group&31)` via `shlx`,
`seen` ORed in both variants, tail `n+1` for page 40 vs `n+(n==0)` for 43.

### num_of (0x19be0) — residual is codegen only
Init: 32 bytes from 0x2f8e0 = {~0,~0,0,0} at `0x92000010a8`, 16 zero bytes at `0x92000010c8`;
type read at `+0x18`, value at `+0x20`, call `GAME_UI_GET_MEMBER(object, movie+0x20, name, v, 0, 0)`;
type 3 → signed i32, 4 → **u32 → double** (`mov eax; vcvtsi2sd xmm0,rax`, zero-extended 32-bit),
5 → double, else 0.0.

### change (0x1e970) — semantically complete
type 4: `r = v+dir; r<0 → max; r>max → 0`. type 3: limit check by direction (dir<0: `v<=min` ⇒ sound
0xc9206cac+return; dir>0: `v>=max` ⇒ same), `r = v + step*dir` (32-bit imul wrap), clamp
`max(min(r,min?…))` to [min,max] with signed cmovl. type 2: `v^1`. After store: `++g_valRev`,
`pad_event(0x8000)`, `sound(0x5e1d47a4)`.

### run_action (0x1e650) — case map verified from jump table 0x30220 (29 entries)
1 font+rev+sound 0x5e1d47a4; 2 PLAY_SOUND(0xd12ad40, GTA6_HUD_SOUNDS[arg], 0xc39b8368, 0, 0, -100.0f);
3 = default sound 0x45021b6f; 4 g_pv={0,1,50,25,0,1,0}+rev then sound; 5 ret; 6-12 g_tpReq=action;
13-15 g_tpPlace=arg, g_tpReq=action; 16 g_mdlIdx/g_mdlReq=2; 17 g_ofItems bounds + g_ofReq=*(i32*)(ofItems+arg*32);
18 g_nfReq; 19 g_wdReq=g_wdItems[g_wdFirst[g_wdSex]+arg]; 20 kWeather[arg].hash; 21 g_wxReq=1;
22 g_tmReq; 23 kFxLists[g_fxList].rows[arg].hash; 24 g_fxReq=1; 25 g_vsIdx; 26 g_vsDelete=1;
27 g_vWash=1; 28 g_vcReq=g_wdItems[arg] (**no** g_wdFirst); 29 g_rgbReq=1. All match.

### pad_hook (0x10170) — walked in full
Entry: `g_orig(handle,pad)`, `g_handle0` latch, early return `handle!=g_handle0 || res || !pad`;
`++g_frame`; `g_hookLog[xadd(g_hookPos)&63]=0x50`; `buttons=*pad`; `g_dbgOn` → rdtsc→g_padTsc;
`g_dbgOn==2` → event kind 7; `g_fakeFrames` OR/decrement; `dbg_sample()`; `!(g_frame&31)`→`pv_scan()`;
`pad_preview_sort()`; external status handshake; `!g_ui_active` input block; tail
`pad_preview_draw()`, `g_args->pad_status=*pad` (+0x108), `!g_args->probe_f8 && run_probe(g_args)`.

Sort (inlined 0x102d8): 1609 entries 0..1608 (tail 1600..1607 vector + word 1608), shell gaps
804,402,…,1 (signed /2), insertion by case-insensitive `name` (lower only 'A'-'Z') with `id` tie-break
and NULL-name ordering; swaps `order[j]/order[j-gap]`; sets `g_blipSorted=1`.

Open combo: `(buttons&0x8002)==0x8002 && !g_prevCombo` → `g_open^=1`, `g_reqUi`, `sound(kMenuSound[open==0])`,
`g_depth=0`, `g_lblQuiet=0`, `go(0,0)`, `++g_rev`; `g_prevCombo/Back/Ok = combo/back/ok` after it.

Open block (only when `g_open`): refresh (page 16, `!(g_frame&15)`): `old_count = preview->count`,
`changed = pv_scan()`, per i: `row[i].value (state+0x28+0x28i) == 0` → skip, `== state+0x510+4i` and
`!(g_pvShown & 1<<i)` → changed; `old_count != count` → `go(16, g_sel<0?g_sel:-1)` + changed;
`changed` → `++g_rev`. Then `g_lblNew` → clear + `++g_rev`; `get_item(g_page,g_sel,&item,label)`;
back edge (depth 0: close + sound 0x2505a370; else pop stack + `go` + sound 0x37418674; `++g_rev`);
OK edge (type 1 → pad_enter; type 4&&action or type 0 → run_action; type 4 or 2 → change(+1));
nav repeat (`(buttons>>4)&1 | ((buttons>>5)&2)`, skip nav==3, wrap `((c%n)+n)%n`, skip type 5/6,
`go`, sound 0xa36048b4); LR repeat (`(buttons>>7)&1 | ((buttons>>4)&2)`, `!repeated || type != 2`,
`change((lr&2)-1)`).
pad_enter (inlined 0x111da8): push page/sel when depth<8; switch page 2 (fontTarget + `go(2,g_font[arg])`),
9 (imgDict + `g_reqTxd` qword when bit set in 0x3fffffffe3cf01), 13, 15, 16 (pv_scan), 18, 20
(pad_find_outfits: table at 0xb50c730 {count, entries@+8}, ped at 0xe0dbcb0 → `[ped+0x20]` → hash
`+0x68`, open-address probe `hash & (count-1)`, entry key@+0, items@+0x10, count@+0xc), 23 (arg>=16 →
wdCat=arg-16, wd_scan, arg=2; wdSex=arg), 24, 25 (515 kWdCats rows, byte @+18, stride 20,
groupN/groupFirst), 26, 27, 35, 39, 40 (vcRowN=0,vcScan=2), 41 (arg<1000 → vcCat, style=-1 else
style=arg-1000; vcN=0,vcScan=1), 43, 44; `special: go(page,0); ++g_rev;` then common `++g_rev` +
sound 0x45021b6f (so "special" paths bump g_rev twice, as in the binary); default: scan rows from 0 for
first type ∉{5,6}, `go(page, selection)` (-1 when none/empty), then `++g_rev` + sound.
All 43 jump-table targets (0x30030) mapped and verified.

Draw (inlined 0x10664): `count=page_items`, `visible=min(18,count)`, `total=page_items`; return unless
page∈{7,9,16}; loop `i<visible && i<max(total,first)-first`, y=`(636+i*64)/2160` as float, x=0x3f6dddde;
page 7: blip via `g_blipOrder` when sorted, texture@+4, overlay@+8, 51/3840×51/2160 at list size;
page 9: `kImgTex[dict.first+index]`, 51-scaled by width/height ratio, hash|label<<32;
page 16: only type 0, row = preview_state+0x10+arg*0x28, id=row+4, binary search over
gta6_blip_sprites (lo=0, hi=1608), r/g/b=row[8..10], overlay then texture with 255/255/255;
selected: page∈{7,9,10} (0x680), 0<=sel<total; page 7 overlay+texture at x=0x3f23cccd,y=0x3ead097b,
w=0x3e06eeef,h=0x3e6fe1a9; page 9/10 image at 506.0 scaled /(3840,2160).
Arg vector is 15 u64 `{dict,tex,x,y,w,h,0,r,g,b,255,0,0,1.0f,1.0f}` through `NativeCtx{args,result,15}`
(0x6f7f5f0 = NATIVE_0x9F47B86CD5A28148). All match.

## Residual differences and justification

1. **sound constants** (`0x2312970`, `0xd12ad40`, `0x45021b6f`, `0x5e1d47a4`, `0xc9206cac`, `0x2505a370`,
   `0xa36048b4`) in `change`, `run_action` and `pad_hook`. The original has only one `sound(id)` function
   (0x127f0, kMenuSound index + 4-slot queue + direct-play fallback); a *hash-taking* helper was fully
   inlined at every call site (its own direct-play block is shared, e.g. 0x1e823 for both `run_action`
   sites, 0x123d4 for the pad_hook sounds). Our `sound_hash()` is a real function in `runtime.c` and is
   called; the tool therefore counts `sound_hash`'s own constants once per call site (extra `0xc39b8368`
   ×2 in `run_action`) while the per-site hash immediates disappear (missing). Same behaviour: 4-slot
   queue with `g_sndDue = g_frame+2`, else `GAME_PLAY_SOUND(0xd12ad40, hash, 0xc39b8368, 0, 0, -100.0f)`.
   Making `sound_hash` a `static inline` in `runtime.h` (the original shape) would close most of these
   residuals here *and* in `script_hook`/`teleport_tick`/`tp_start_*` — a global decision, not mine.
2. **`0x6f7f5f0` (×1)**: original has 6 materialisations/call sites for the sprite draw; clang19 merges
   the page-7 list overlay/base pair into one shared call site (5). Both paths still call the handler.
3. **`0x3f6dddde` ×2, `0x3f800000` ×4, `0x6d1cc0f2…` ×3**: 8 logical 15-slot argument vectors in the
   source; the original materialises 5/9/6 copies of x / 1.0 / blip-dict after CSE across the 6 call
   sites, clang19 materialises 3/5/3 across its 5 sites. Same vectors (rodata 0x2fa40/0x2f940/0x2f980
   blocks decode to w,h,0,255 | 255,255,255,0 | 255,0,0,0,1.0).
4. **`0x9200000800` ×2 missing**: the original inlines the preview-state accessor 8× in `pad_hook`
   (0x10a5d, 0x111f0, 0x113a1, 0x11516, 0x11689, 0x117f8, 0x11991, 0x11b0a) and materialises the
   address 5× (rest reuse r15/rcx); we call `preview_get()` from 3 places (3 expansions).
5. **`0xffffffff` ×1 missing**: original reloads `selection = -1` after the pad_enter default scan
   (0x12711); the rebuild keeps -1 in a register.
6. **`0x9200000810` extra**: clang folds our `0x9200000800 + 4*4` back into the literal 0x9200000810
   (`movabs rax,0x9200000810`), while the original kept `movabs rcx,0x9200000800` + `[rcx+0x10]`.
   Same three words.
7. **`0x7ffffff` / `0x7ffffff0` extra**: clang19 auto-vectorised the refresh `1 << (i&31)` test
   (`vpsrlvd` with a 0x1f count mask and 8-lane trip-count masks); these are lane masks, not semantic
   constants. The original kept the row loop scalar (`bt edx,ebx`).
8. **`0x101010101010101` ×3 extra** and **`0x3156504858464700` ×1 extra**: tool artifact. `preview_get`
   is a reconstruction-only helper (3 calls from `pad_hook`), so `compare_consts` expands it *and* the
   menu's `memset` into `pad_hook`. `memset` counts as a helper only because the original `memset` has no
   ≥0x10000 immediate; the rebuilt memset contains the generic byte-broadcast 0x0101010101010101. The
   magic appears 3× because the helper is expanded once per call site vs 2 materialisations in the
   original (which loaded it once into r15 for 8 inlined copies).
9. **`num_of`: `0x92000010c8` missing / `0x92000010a8` extra** — value field vs struct base pivot.
   `UiValue` is 0x30 bytes with type@0x18, value@0x20; the original anchors the address at the value
   member (`rbx=0x92000010c8`, init at `rbx-0x20`, type at `rbx-8`), clang19 anchors at the base and
   uses +0x18/+0x20 displacements. Same bytes.
10. **`run_action` extra `0x100000000`**: clang19 merges `g_pv[4]=0; g_pv[5]=1` into one 8-byte store
    `movabs rcx,0x100000000`; the original wrote two dword immediates 0 and 1.

## Remaining uncertainties (game semantics)

- `ctrl+0x810/+0x814/+0x818` are a 3-word handshake with the ext-area user (`+0x810 == 1` → the menu
  copies `g_open` to `+0x818`, clears `g_open`, then publishes `+0x810 = 2`, `+0x814 = 1`). Their
  producer is not in this payload; the names in `pad.c` are descriptive only.
- `page 10`'s presence in the selected-preview mask is unreachable (the list guard excludes it first).
  I reproduced the mask because it is in the binary; whether the author intended page 10 to preview a
  texture cannot be determined from this ELF.
- `pad_preview_refresh`: the original filters rows whose `state+0x28+0x28i` value is 0 (0x1167e) before
  comparing it with `state+0x510+4i`; reproduced. Whether `g_pvShown` is cleared by `pv_scan` (so the
  "changed" flag settles) is outside this group.
- `g_pvShown` bit test uses `bt` with i (not `i&31`); for i≥32 the x86 `bt` wraps mod 32, so rows 32+
  alias the low bits. Reproduced by using `(1u << (i & 31))` in the C.
