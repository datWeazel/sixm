# No clothing (VI-Patch v1.1, ZiZc3)

Reconstruction of the VI-Patch "No clothing" cave pair for this menu. Source of
truth: `VI-Patch/src/PPSA38500.xml` (Metadata Name="No clothing"), three code
caves at runtime 0x9369380 / 0x9369580 / 0x9369800 plus the five-byte hook
`jmp 0x9369800` over `call 0x401050` at 0x707c1fb (PLAYER_PED_ID handler
0x707c1d0). `vipatch.c`/`patches.h` only carry the same XML payload; there is no
separate C variant to compare against.

All runtime addresses are eboot vaddr + 0x400000; every one of them lives in
`src/offsets.h` under "No clothing".

## Cave address → C function

| cave | body | C |
|---|---|---|
| 0x9369380 | 0x9369380–0x93693fd | `nc_mandy_stream()` |
| 0x9369580 | entry thunk → 0x936958a | `nc_strip()` |
| 0x9369585 | entry thunk → 0x9369630 | `nc_mandy_outfit()` |
| 0x936960e | item helper called by 0x936958a | `nc_set_item()` |
| 0x9369630 | 0x9369630–0x93696b4 | `nc_mandy_outfit()` |
| 0x93696b5 | 0x93696b5–0x93696f9 | `nc_mandy_ready()` |
| 0x9369800 | 0x9369800–0x9369852 lock + pad scan | `noclothing_tick()` / `nc_pad_combo()` |
| 0x9369853 | 0x9369853–0x9369a7a toggle | `nc_toggle_body()` (inside `noclothing_toggle()`) |
| 0x9369a7f | 0x9369a7f–0x9369afb claim/validate copy | `nc_slot_claim()` |
| 0x9369afc | 0x9369afc–0x9369b7c finalize call | `nc_apply()` |
| 0x9369892 | ped index/handle math inside the toggle | `nc_ped_handle()` |
| 0x9369907 | slot scan inside the toggle | `nc_slot_find()` |

## Behaviour

Toggle (0x9369853):

1. Player ped = `[0xE0DBCB0]` (`GAME_LOCAL_PED_POINTER`); vcall `[vt+0x10]` with
   0x94821659 (`joaat("CPed")`) decides whether it is a ped.
2. Ped handle = `((pool->refs[idx] & 0xFFFE0000) | idx)`, `idx = (ped -
   pool->storage) / itemSize & 0x1FFFF` (pool 0xE0ECE80, refs at +0x20). Tag
   byte = `(idx & 0x7F) | 0x80`.
3. Mandy (`cs_mandy` model 0xD7C0CDFF at `[[ped+0x20]+0x21C]`) additionally
   needs `nc_mandy_ready()`, else the toggle does nothing.
4. Scan the 192-slot 0x80-byte appearance table (0xB506570, count 0xB50656C)
   under its lock 0xB4F8B50 for the first slot with `+0x7A == 1`, `+0x7D == 0`
   and bit 0x80 in the type byte `+0x60`.
   - Found slot tagged with our ped tag: set `+0x60 = 2`. Mandy → re-apply her
     outfit item 0x8241E9C0 and free the parked request; anyone else → claim
     (`+0x7B = 1`) and finalize the parked request. This restores the clothes.
   - Found slot tagged for another ped: set `+0x60 = 2` and free it, nothing
     changes (stale cleanup).
   - No slot: allocate a request, claim it, fill it with the ped's full current
     outfit (mode 2), park it in the table under the tag byte, then allocate a
     second request, claim it, fill it body-only (mode 0), strip into it and
     finalize it. This takes the clothes off.
5. Strip (0x936958a) sets body item 0xDE172CC1 and forces nine clothing slots
   0x4F8B73EB 0xEC487E52 0x7733F39E 0x8EE41E40 0x0A2D00A2 0x72C83830
   0xF2399373 0x4EDE6DA6 0x5821A41A to variant 0x44E21C90 ("base").

Mandy stream helper (0x9369380): `0x31509D0(0x95460BFDB3907738, &id, 0)` looks
up the 64-bit asset name; on success, under 0xEAB6F10 it calls
`0x1D08520(&a, &id, &b, 0xEFE7506B, 6, 1, 1, &out)` with three zeroed handles
and a zeroed 0x20-byte result block. Readiness (0x93696b5) is
`0x3C0A220([0xE95FB70], 0x8241E9C0)` non-null with `[entry+0x3C] != 0`.

## Game functions used

| address | use |
|---|---|
| 0x401050 / 0x401000 | lock object acquire/release (recursive: unlock decrements `[obj+0x18]`) |
| 0xEAB6F10 | handler lock object the cave took at entry and around the stream request; also what PLAYER_PED_ID locks at 0x707c1fb |
| 0xB4F8B50 | appearance slot table lock (same object 0x2DA9870/0x2DAC4B0/0x2DABD90/0x60349E0/0x6048470 use) |
| 0x31509D0 | 64-bit streaming asset name → 22-bit streaming id (hash-map probe) |
| 0x1D08520 | append a typed streamed dependency (type 6, hash 0xEFE7506B) to the cs_mandy request |
| 0x3C0A220 | hash → entry lookup in the outfit table |
| 0x3B764F0 | `(token, type)` → resource still loading, used by the claim step |
| 0x2DA9870 | new appearance request `(handle*, shared*, kind=2)` (native 0xF3C87E2F9F2FF6B1 body) |
| 0x2DAC4B0 | fill request from the ped: mode 2 full outfit, mode 0 body only (native 0xB50C7619AE6B8700 body) |
| 0x60349E0 | set one item+variant on a request (native 0x702229C7017811F7 body) |
| 0x2DABD90 | free a request by handle (native 0x8D7FC24751107432 body) |
| 0x6048470 | finalize/apply with the eight-argument callback template (native 0x7CB2C44217AD78A0 body) |
| 0x80B09D0 | callback: ped handle (validates the ped pool entry) |
| 0x49EC6E0 / 0x896E40 | callbacks: copy an 8-byte / 4-byte handle |
| 0x80AF3B0 | callback: commit the applied request (thunk to 0x6047E20) |
| 0x4012D0 | callback: empty (`ret`) |

## State

None in game scratch memory. The only state is the appearance slot type byte
`+0x60`, tagged `0x80 | pedIndex` while a backup request is parked there, exactly
as the patch does it. `g_ncReq` (menu image) only carries the menu row request
from the pad hook to the script thread.

## Triggers

1. Menu: row "No clothing" appended to the Player page (kPages index 19) by
   `tools/gen_tables.py` `EXTENSIONS`; type 0 action 30 → `run_action()` sets
   `g_ncReq`; `script_hook` calls `noclothing_tick()` which runs the toggle and
   plays `0x5e1d47a4` (success) / `0xc9206cac` (nothing changed).
2. Combo while the menu is closed: the same pad-struct scan as the patch —
   four 0x5C0 pads at 0xE463630, `+0x30` held and `+0x34` latched bits,
   D-pad Down 0x4000 + R3 0x0400; firing ORs 0x4400 into `+0x34` so one press
   toggles once while D-pad Down is held. Runs on the script thread in
   `noclothing_tick()`, not in `pad_hook`.

## Differences from the patch

- The patch's mode word (`r15d`, loaded from its `mov eax,0`) is always 0, so
  its `cmp r15d,1` / `cmp r15d,2` early exits are unreachable. They are omitted
  (identical behaviour, less dead code).
- The patch's `jmp 0x707c200` tail is replaced by returning to the menu tick; the
  original `call 0x401050` at 0x707c1fb is left untouched, so the handler still
  locks as before. `noclothing_toggle()` takes and releases the same lock object
  (0xEAB6F10) around the body, and the combo scan also runs under it, matching
  the patch's environment. That lock is recursive: the patch nests it itself
  (its toggle holds 0xEAB6F10 and 0x93696b5 → 0x9369380 locks it again), and the
  unlock path only releases at depth zero (`[obj+0x18]` counter).
- The combo is ignored while the menu is open (`g_open`), per this menu's
  requirement; the patch predates the menu.
- Optional NULL guards the patch did not have (ped pool, item size, outfit table)
  turn would-be crashes into a no-op. Reachable only in invalid engine state.
- The cave passed uninitialised stack bytes inside the two 32-byte callback
  contexts; they are zero-filled here (the engine consumes only the handles).

## Inferred

- 0x31509D0 / 0x1D08520 parameter meanings beyond the observed call shape; names
  describe the effect (asset lookup, streamed appearance dependency), not a
  recovered signature.
- 0x80AF3B0's commit thunk (0x6047E20) was identified by its use as the apply
  callback, not by symbol.
- The patch leaves applied/second requests to the engine (it never frees them);
  this reconstruction keeps the same ownership behaviour. If slots run out after
  many toggles on the console, that is the patch's behaviour too.
- `+0x7C` is described in the claim step as "must be 0"; it is the field the
  engine's release path (0x6047E20 / 0x2EE... release) clears.
