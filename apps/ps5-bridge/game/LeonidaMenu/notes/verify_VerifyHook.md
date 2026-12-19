# Verification — script_hook (0x1d0) and esp_line (0x15790)

Group: `script_hook` 0x1d0–0x625a (all inlined ticks) and `esp_line` 0x15790–0x15a77.
Files: `src/hooks.c`, `src/hook_world.inc`, `src/hook_vehicle.inc`, `src/hook_esp.inc`.

Metric (`tools/compare_consts.py`), per function, missing/extra large immediates:

| function | before | after |
|---|---|---|
| script_hook | orig 289 / rebuilt 235 (73 missing, 21 extra) | orig 289 / rebuilt 278 (30 missing, 21 extra) |
| esp_line | orig 5 / rebuilt 5 (0/0) | orig 5 / rebuilt 5 (0/0) |

`esp_line` was already faithful (walked instruction by instruction). Every residual
left in `script_hook` is a codegen or helper-placement difference (justified below);
the two substantive bugs found are fixed.

## Fixes

1. **`postfx_tick` native argument (0x1bc4–0x1c07).** The original passes the IEEE
   binary32 `1.0f` bit pattern (`0x3f800000`) as the slot argument to
   `NATIVE_0x3AB3C0C80248B363` (`0x6f88150`); the C passed the integer `1`.
   Fixed to `nat_float(1.0f)`. (The preceding `NATIVE_0xDF6B189FEBC2F881` really
   does take the raw `(uint32_t)req`; unchanged and confirmed.)

2. **Sound-queue helper placement (12 sites).** The original inlines the
   queue-or-play helper (compare the four `g_sndQueue` slots, else
   `GAME_PLAY_SOUND(-100.0f, 0xd12ad40, hash, 0xc39b8368, 0, 0)`) at ten tick sites
   and keeps `sound()` out of line at exactly two sites:
   - `veh_spawn_tick` completion path 0x3e40→0x3e45 (`call 0x127f0 <sound>`),
   - `veh_item_tick` `old == request` path 0x3c8d→0x3c98 (`call 0x127f0 <sound>`).

   The reconstruction called the out-of-line `sound_hash`/`sound` everywhere, so
   all per-site hash immediates (`0x45021b6f`, `0xc9206cac`, `0xd12ad40`,
   `0x2312970`, `0xc39b8368`) were absent from `script_hook` (54 missing values).
   Added a local `static inline hook_sound(uint32_t hash)` in `hooks.c` with the
   exact body and used it for the ten inlined sites; the two original out-of-line
   sites keep `sound(3)`. `notification_sound()` now shares `hook_sound`.
   `notification_sound` is marked `noinline`: with it inline, clang 19
   tail-duplicates the block once per notification case cluster (4 copies instead
   of the original 1). It is a reconstruction-only helper, so the comparison folds
   it back into `script_hook`; the call is the only difference and it is identical
   to the original's single inline copy.

3. **`script_sounds` loop unrolling.** clang 19 unrolled the 4-slot loop, emitting
   four copies of the play sequence where the original has one loop
   (0x3f1–0x466). Added `#pragma clang loop unroll(disable)`; counts for
   `0x2312970` / `0xd12ad40` / `0xc39b8368` are now exact.

4. **ESP anchor index reset (0x5026–0x503b).** The original re-stores
   `g_espOrg = -1` inside the anchor path after loading the per-frame anchor count
   (redundant with the top-of-loop reset, 0x4ed8, but present). Added it and
   preloaded the anchor index so the store/update order matches
   (`count = used + 1`, then `g_espOrg = used`).

## Walked original vs C (block by block)

- `script_hook` prologue 0x1d0–0x35a: frame gate, `g_scriptFrame`, hook-log slot,
  `g_dbgOn == 2` event, `NATIVE_0x720E1FEEB8C2F549` UI probe, `g_open && !g_ui_active`.
  Matches.
- `suppress_controls` 0x35a/0x5d8–0xb65: seven control arrays with counts
  21/16/34/38/58/47/54 and the six excluded hashes
  (`0x877f1027, 0x8cffe0a1, 0x08bd758c, 0x37cdd50f, 0x4989fc43, 0x78114ab3`);
  `nat2(0x7031c70, 0, control)`. Matches.
- `script_sounds` 0x35a–0x466: due test is signed `(int32_t)(frame - due) >= 0`,
  play with the queued slot hash, `dbg_log(5,0)`, clear slot. Matches.
- `hello_tick` 0x46c–0x4b6: `!done && frame >= 60`, HUD object + ready (ready
  tested twice, matching the reconstructed nested `if`), help text call
  `0x5712040`, `done = true`. Matches.
- `notification_request` 0x4b6–0xeae: jump table at 0x2fca0 (index = request-1,
  10 entries), payload offsets and per-case constants verified store by store
  (`case 2`: q[10]/d[11]/q[8]=0x4120…04; `cases 4/5/6`: q[0]=0xa4fb3d0,
  q[2]=0xa4e36d0, b[0x7d]=1, q[16]=0x0fffffff, q[18], q[20], d[11] from
  request, q[8]=0x4100…0c; `case 7`: banner 0x5711eb0 with d[22]/q[8]=…03;
  `case 8`: central message 0x5711c60 with q[11]/q[12]/q[8]=…01; `case 9`:
  objective manager text + `nat1(0x7162260, 0)`; `case 10`:
  `nat1(0x7152620, 4)` + `nat0(0x7162180)`). Matches.
- `flood_tick` 0xeae–0x1677: height clamp 301/-51, `save = *(0x9200000800) + 0x6000`,
  grid gate `*(u16*)(grid+8) == 0x1c30`, cell 0..0xff0 / 352 saved / 61 spare,
  cell coordinate `(c/68)*512-0x4c00`, `(c%68)*512-0x4400`, quad stride 0x28
  (bounds +0x0, height +0x18, flags +0x1c), sea test 0.29<h<0.31, min height over
  h>0.31, fallback 0.3, reject exists or >3.1, chosen window ±0.01, spare window
  0.295..0.305, save layout {count, added_count, u16 indices[352], u64 bounds[352],
  0x18-byte added records}. Restore loops and flood-height write verified. Matches.
- `water_tick` 0x1677–0x174d, cold 0x21d5/0x2df1–0x321c: gate `rows &&
  count-1<256 && index && n-1<8192 && (active||on)`, binary search for
  0x45c49d82 (index stride 16, def+8 params), `def[4]==8 && def[0x28]==0`,
  96-byte save/restore, preset `(look-1)<10`, params 0x504/0x505..0x50a/0x4da at
  12-byte stride with extra=0 (the original's qword stores do clear `extra`),
  wave*0.1, three weather slots at 0xdb96d10/14/4c, rows.water at +0x20,
  restore sets `on=false, look=wave=-1`. Matches.
- `wind_tick` 0x174d–0x1b03: gate `rows && 1<=count<=256`, cloud validity
  `(unsigned)(clouds-10) < 0xfffffff7` (i.e. 1..9) and table, cloud =
  table + 0x1590 + clouds*0x170, row stride 0x38 (wind +0x14, clouds +0x28),
  save/restore loops, slot apply `wind = kWxWindHash[g_wxWind]` preserving the
  original value, cloud pointer preserve, `g_wxReq` 1 → `nat0(0x6fcc050)` else
  7-slot `nat_call(0x01F6A4A5A6E8B0E5, {req,1,g_wxHold!=0,0,0,0,1})`, sound.
  Matches.
- `time_tick` 0x1ca1–0x2365, cold 0x2e7a: hour/minute gate, `%10` sampling,
  gettimeofday/convert pointer checks, `S = local % 86400`, h/m/s split, console
  string "00:00:00" pattern with `g_page == 0x20` revision, sync path
  (`request == 0 && g_tmSync`, `g_tmH/M == shown`), request path 101→+23,
  100→+1, else req-1, mod 24, `req < 100` clears m/s, clock native `0x6f144d0`
  with 4 slots, freeze block (`!g_tmFreeze || g_tmSync` clears frozen), shown
  update + revision. Matches.
- `veh_spawn_tick` 0x2365–0x345f + 0x3ca2–0x3eb9: `g_vsDelete` retire+coords,
  `g_vsOld` 30-frame recheck, phase machine (`phase`, `no_seat`, model, timer,
  x/y/distance), `kVeh` stride 0x10 with flag byte +0x0d (`&1`, `&0x16` → 14.0f),
  `REQUEST_MODEL`, pool `count<=4096`, request buffer fields +0x00 model,
  +0x1c UINT32_MAX, +0x20/+0x24 x/y, +0x28 z-0.9, +0x30 angle polynomial
  (0.0117212/0.05265332/0.11643287/0.19354346/0.33262348/0.99997723, π/2 and π
  corrections, sign flip for dx>0), +0x3a/+0x45 flags, +0x54 3.0f, occupancy
  bitmap, create request `0x71dd370`, status 1 → 300-tick timeout, status 5 &&
  ret!=-1 → phase 2, phase-2 scan 600 ticks, handle-from-entity `0xc962f0`,
  `!g_vsInside || no_seat` → out-of-line sound, else `warp_seat`, model release
  `0x70d6590`. Matches (timers 300/600 and status logic confirmed).
- `veh_item_tick` 0x345f–0x421b: 128-tick text request (`0xDBAB40D05DCF1C47`
  bit0, `0x0AEFBBF666EBA88C`), RGB selection (registry gate
  1<=count<=0x30d3f, `kVehCat` 8-byte stride, item vtable 0xa515b30, byte +0x19==1,
  cat+0xc, paint value vtables 0xa514238/0xa5141b8, value+0x10, score
  3B²+4G²+2R², `g_vcCat = -2-zone`), scan dispatch (`vc_rows`/`vc_fill`,
  `g_vcRowN`/`g_vcN`), paint apply with `vc_item_def` binary search, first/last
  range, kPaintCat/kPaintLayers loops, `old == request` → out-of-line sound(3),
  else release old + set request, final inlined sound(3). Matches.
- `veh_look_tick` 0x421b–0x4846: `(god|g_vGod|tyres|g_vTyres) && frame%15==0`,
  ped→coords→vehicle→resolve, `SET_ENTITY_INVINCIBLE` with `g_vGod != 0`,
  `0xCAEF901A142F5B16` with `g_vTyres == 0`, state latches, wash/dirt block with
  `0x64F3F1110638A77E` (wash) or `0x116EA2F58A73CB9F` with dirt*0.01f, sound sites.
  Matches.
- `esp_tick` 0x4847–0x60e2 (+ cold 0x6246/0x60d1): camera frame stride 0x730
  (position +0x70, forward +0x60, right +0x40, up +0x50, scale +0x00/+0x14),
  lead `g_espLead*0.1` disabled on >25 distance or dot<0.9, normalization
  threshold 1e-4, pool capacity 1..4095, `g_espLeft = 0x172`, ped filter
  (vtable slot 0xb0, `(flags & 0x1ffff) == 0x1ffff`, model type 0xf6a70676,
  state bytes `(state - 5) < 2` when !g_espDead), nearest-40 insertion with
  squared distance, anchor buffer/count 0xc7528f0/0xc752cf0, stride 0x410,
  32 slots of 0x20 bytes, `g_espOrgXY` = projection, `esp_skel_of`
  (definition +0x18, pose, pose_count +0x1d8, total +0x6c, bones +0x28, bone
  stride 0x50, name +0x30 "SKEL_" + 11-entry skip list, parent +0x46, cache
  16×0x90, head = name "Head"), skeleton projection
  (map = pose + pose_count*0x60 + 0x30, matrices = pose + pose_count*0x30,
  translation +0x40), bbox min/max, skip tests {1.5,1.5,-0.5,-0.5} and
  g_espVisible {1,1,0,0}, lines/box draws, fallback box
  (`(feet.y-head.y)*0.22*0.5625`, center*0.5, z=-1.0/0.9), head circle
  (radius = scale_y*0.055/head_depth, 0.0015 gate, 0.7272727 offsets,
  step 1/2 at 0.012, kCos +12 wrap), bone lines with `neck` substitution.
  Matches; the g_espOrg re-reset added (see Fixes 4).
- Tail 0x60e2–0x625a: `probe_trigger == 1` → `run_probe`, `g_reqUi` two
  `0x71193b0` calls with `0xf12c8d5e71c5119b`/`0x97af5e91d0cf2a75`, `g_reqTxd`
  call. Matches.
- `esp_line` 0x15790–0x15a77: `length < 0.0005 || any coord out of -2..3`,
  `g_espLeft <= 0`, `width = sqrt((dx/len)² + (dy/len*0.5625)²)`,
  `* g_espPx/2160`, center*0.5 and optional `g_espOrgXY` subtraction,
  angle polynomial (same coefficients, <π/2 and π corrections), 10-slot native
  `0x6f7f960` args {-1,x,y,length,width,angle,r,g,b,alpha}, double-buffered
  base/count (`g_frame_index & 1`), optional `g_espOrg` write at
  `base + n*0x50 + 0x30` when the count advanced and n < 400, `--g_espLeft`.
  Matches exactly (0 residuals).

## Residual differences (all justified)

| residual | justification |
|---|---|
| `0x30d3e x2`, `0x30d40`, `0xfffcf2c1` missing / `0x30d3f x2` extra | same range check `1 <= count <= 0x30d3f`; clang 19 uses `count-1 <= 0x30d3e` where the original used `count-0x30d40 >= -0x30d3f`. |
| `0xe0c83e4`, `0xe0c8410/14/18/20/24/28/34/38 x2` missing | camera frame base+field folded into one immediate in the original; clang 19 keeps `GAME_CAMERA_FRAME_BASE` in a register and adds the small field offsets. Same addresses. |
| `0xc752900` missing / `0xc7528f8/8fc/90c` extra | anchor slot store: original uses one 16-byte store at +0x00 and one zeroed 16-byte store at +0x10; clang 19 emits 8+4 bytes then a 16-byte zero and a 4-byte zero covering the same 0x20 bytes. |
| `0xffffb400/b600/be00` missing / `0xbc000000` extra | flood bounds `x, x+512, y, y+512`; the original materialises `-0x4c00/-0x4a00/-0x4400/-0x4200`, clang 19 uses `-0x4c00/-0x4a00` plus `0xbc000000` for `y<<16`. Same values. |
| `0x19999999` missing / `0x1999999a` extra | `g_frame % 10 == 0` magic compare after a rotate; one-unit difference in the bound from the different magic sequence. |
| `0x80000000` missing | sentinel that clang 19 used in the vectorised `found < 0` search of `esp_skel_of`; the original's optimisation used a different marker scheme. The rebuilt scalar loop finds the same last matching joint (`cmove`). |
| `0x40c0000000000003` missing / `0x40c0000000000001` extra | case 7 `{6.0f,3}` is materialised as `0x40c0000000000001 | 2`, reusing case 8's constant. Same stored value. |
| `0xeeeeeeef x2`, `0xffffffff x2`, `0xfffff001 x2`, `0xcccccccd`, `0x101010101010101` extra | tool artefacts / codegen: the original's rip-relative forms are skipped by `compare_consts`, while clang 19 loads some globals through a register base; `0x101010101010101` comes from the out-of-line `memset` call (the original inlined the 512-byte zero of the spawn occupancy bitmap). |
| `0x50600000000 … 0x50a00000000` extra | water preset struct stores: `{(0x505+i) | 0<<32}` written as one qword plus the float, vs separate id/extra stores. Same 12-byte records. |
| `0xa515b30` missing | `vc_item_def` is kept out of line in the rebuild; the original inlined its binary search (and its vtable test) here. The function body is identical (`scan.c`), so behaviour matches. |
| `0xc9206cac x3` missing | per-slot store multiplicity: the original materialises the hash immediate again in each of the four "slot free" branches at 2 of its 5-occurrence sites; clang 19 stores the register copy. Same queue contents. |

Also worth noting for reviewers: `veh_retire_last` is kept out of line (the original
inlined it twice); `compare_consts` folds it into `script_hook` and its constants
match, so no residual is reported. `sound()` is still called out of line at the two
sites the original does (0x3c98, 0x3e45) and those calls have no residual.

## Remaining uncertainties about game semantics

- The ESP kCos circle: the original's `kCos` table has 17 entries (index 16 is a
  copy of entry 0); the reconstruction indexes with `& 15`. Values are identical,
  but I did not independently confirm that every draw angle the original produces
  is reproduced for non-1 step sizes (the sequence of drawn segments matches the
  observed `(i, i+step)` pairs and the `+12` y-index wrap).
- `esp_skel_of` parent resolution: the original's vectorised search takes the
  *last* matching joint index for a parent, which the reconstruction reproduces
  (`found` is overwritten); bone ordering with duplicate parents is not documented
  by the game.
- Meaning of the `WorldWaterParam.extra` fields and of the vehicle creation
  result/status buffer are inferred from stores only (that is what the original
  does too).
