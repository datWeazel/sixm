# Model Changer: two divergences found and fixed

Reported: (a) in the Model Changer every category submenu lists the first category's rows, and
(b) a model request that created the ped (`g_mdlRes` filled, no failure sound) did not change the
player model, while `become()` on an existing protagonist works.

Both reported paths were walked instruction by instruction against `raw/LeonidaMenu.elf`.
`become`, `model_tick` state 2 and `create_ped` are faithful (section 3), and the two real
divergences are below.

## 1. `get_item` category rows lost their index (items.c)

`get_item`'s common prelude builds the row and puts the row index in `item->arg`:

```
1a4ed: mov dword ptr [r14 + 0x4], r15d     ; item->arg = index
1a4f1: mov qword ptr [r14 + 0x8], rbx      ; item->label = label buffer
1a4fd: vmovdqu ymmword ptr [r14 + 0x10], ymm0
1a4f5: mov qword ptr [r14 + 0x30], 0x0
```

The category-list cases (12/13 places, 14/15 secrets, 17/18 models) then overwrite **only the
4-byte header** and the label, leaving `arg` alone:

```
1a7d2: mov dword ptr [r14], 0x1201   ; type=1, page=0x12 (18), action=0, flags=0   (models)
1a996: mov dword ptr [r14], 0x0d01   ; page 0x0d (13)                            (places)
1ac38: mov dword ptr [r14], 0x0f01   ; page 0x0f (15)                            (secrets)
1a7d9: mov qword ptr [r14 + 0x8], rbx
1a7dd: vmovdqu ymmword ptr [r12], ymm0      ; r12 = item+0x10
```

Our C re-initialised the whole struct (`*item = (MenuItem){.type = 1, .page = page + 1, .label = label}`),
which zeroed `+0x4`. `pad_enter` (0x11da8, `switch (page) case 18: g_modelCat = arg`) therefore
always stored 0, so `page_items(18)`/`get_item(18, …)` used `kModelCats[0]` (`first = 0,
count = 2` = Jason/Lucia) for every category.

The same clobber existed in three other submenu lists whose row index is the selector — the
original leaves `+0x4` alone in all of them, and the fix is the same (write only `type`/`page`):

| case | list → submenu page | selector read by pad_enter | original store |
|---|---|---|---|
| 12 | places (12) → 13 | `g_placeCat` | 0x1a996 `mov dword [r14], 0x0d01` |
| 14 | secrets (14) → 15 | `g_secretCat` | 0x1ac38 `mov dword [r14], 0x0f01` |
| 17 | models (17) → 18 | `g_modelCat` | 0x1a7d2 `mov dword [r14], 0x1201` |
| 8 | image dicts (8) → 9 | `g_imgDict` | 0x1b1c9 `mov dword [r14], 0x901` |
| 24 | wardrobe sexes (24) → 23 | `g_wdSex` | 0x1acf2 `mov dword [r14], 0x1701` |
| 38 | vehicle classes (38) → 39 | `g_vehClass` | 0x1b0b0 `mov dword [r14], 0x2701` |

(The other submenu cases already carry an explicit `.arg`: page 25/41/43/44 set the category or
style value themselves, and 20/26/27/23/40/43 take no selector from the row.)

Fix (src/items.c): set `item->type` and `item->page` in those six cases and keep the prelude's
`arg`/`label`. Compiled proof: case 12/14/17 now writes only bytes 0/1
(`c739: mov byte [r14],1`, `c73e: [r14+1] = page+1`), case 8 `d3ba: mov word [r14], 0x901`,
case 24 `ce5f: mov word [r14], 0x1701`, case 38 `d089: mov word [r14], 0x2701`; none stores to
`[r14+4]`.

## 2. LTO turned `g_mdlReq` into a one-byte boolean and folded the request value (globals.c/.h)

The original keeps the model request as a **4-byte** slot at 0xcce60 (right before `g_mdl` =
0xcce68; `mov r15d, dword ptr [g_mdlReq]`) and `model_tick` dispatches on the full value:

```
79da: mov r15d, dword ptr [g_mdlReq]          ; request (whole value)
7a1f/8b63: cmp r15d, 1  -> 8b6d..8b95         ; 1: become the other protagonist (hash from its ped)
8a39:      cmp r15d, 3  -> 8a43..8ce2         ; 3: spawn the selected model ahead of the camera
8cec:      else                              ; 2: hash = kModels[g_mdlIdx].u_10 (0x8cfa/0x8cfe)
```

In the LTO build the version script (`local: *`) internalises the global, the only store in the
program is the pad's constant (`src/pad.c:139 g_mdlReq = 2`), so the request load is
constant-propagated to 2 and the 1/3 branches are deleted as dead; the global is then shrunk to
`i1`. Evidence from the pre-fix ELF:

```
llvm-nm -S: 00000000000db1d8 1 b g_mdlReq          (4 bytes after the fix)
12292: mov byte ptr [g_mdlReq], 0x1                ; the pad's "= 2" became "= true"
1c3bd: test byte ptr [g_mdlReq], 0x1               ; guard tests bit 0 only
1c3ca: mov byte ptr [g_mdlReq], 0x0
1c57c: movsxd rax, [g_mdlIdx] / 1c58e: hash = kModels[idx*3+0x10]   ; unconditional: "else" only
```

Consequences for the live request: a request written into the slot from outside (loader or debug
probe, which stores the int 2) leaves bit 0 clear, so `if (!m->state && g_mdlReq)` is false and
the tick never starts; and requests 1 and 3 no longer exist, so the menu cannot become the other
protagonist through `model_tick` and cannot spawn the selected model ahead of the camera.

Fix: `volatile int32_t g_mdlReq` (src/globals.c + src/globals.h). The original is a non-LTO
translation unit where the slot is opaque to every other function; `volatile` reproduces that
without changing the layout or the ABI. After the fix:

```
nm:                00000000000db1d8 4 b g_mdlReq
12262: mov dword ptr [g_mdlReq], 0x2                 ; pad stores the real request value
1c39f: cmp dword ptr [g_mdlReq], 0x0                 ; full-value guard
1c3ac: mov r14d, dword ptr [g_mdlReq]                ; the request itself
1c56a: cmp r14d, 0x3 / 1c574: camera = [0xe0dbcb0]   ; request == 3 (0x8a39)
1e57d: mov dword ptr [g_mdl+0x8], 0x0                ; spawn = 0 (0x8b59)
1e864: mov dword ptr [g_mdl+0x8], 0x1                ; spawn = 1 (0x8ce2)
1e587: cmp r14d, 0x1 / 1e5a1: ENTITY_FROM_HANDLE     ; request == 1 (0x8b63)
```

## 3. Verified faithful (unchanged): become, model_tick state 2, create_ped

`become` rebuilt 0x15fc0 vs original 0x13700 — same calls, same block layout:

| step | original | rebuilt |
|---|---|---|
| `CHANGE_PLAYER_PED` 0x707c7a0, args `{0, id.lo, id.hi, 0, 0, 0}` (6 slots), result slot 0 gates | 0x13712–0x13785 | 0x15fd8–0x16048, gate 0x1604a |
| save `original` (g_mdl+0x68) into `saved` (+0x48) when `saved == 0 && previous != original` | 0x13795–0x137cc | 0x16058–0x1608f |
| SET_ENTITY_COORDS-ish 0x6f753e0, 8 slots `{id, x, y, z, {0.0f, 1e9f}}` (rodata pair 0x2fc00 = rebuilt 0x20b80) | 0x137d3–0x13856 | 0x16096–0x16118 |
| delete `previous` (g_mdl+0x58) when nonzero and != id: `ENTITY_FROM_HANDLE` 0xaccc70 + 0x7033b20 with a pointer to the 16-byte copy, then clear it | 0x13858–0x138e5 | 0x1611b–0x161a0 |
| if `original` resolves, second 0x6f753e0 at `x+1.5f` (rodata 0x2fba0 = {1.5f, -0.0f} = rebuilt 0x20ad0) | 0x138ed–0x1399c | 0x161a2–0x1624f |
| `if (remember) previous = id`; `sound(3)` queues 0x45021b6f into g_sndQueue/g_sndDue (g_frame + 2); return 1 | 0x1399e–0x13a68 | 0x16251–0x1630c |

`model_tick` state 2 (rebuilt teleport_tick 0x19a00): release the appearance token
0x2eee7d0(&g_mdl+0x10) (0x91b3 / 0x1c880), `0xc962f0(ped, &entity, 2)` (0x91c1 / 0x1c89d), store
the handle into `g_mdlRes+8`, `0x70d6590(model, 0)` (0x9244 / 0x1c924), `state = 0`, `spawn` 0 →
`become(&entity, 1)` (0x93ef / 0x1e905); failure → `ped_delete` (0x9408 / 0x1cab8) + `sound(6)`
(0x1cabd area). Same order, same arguments, same 16 bytes of the handle.

`create_ped` (0x8f31–0x91aa; rebuilt zeroing at 0x1cb40, field block 0x1e720–0x1e7c9, calls at
0x1e7d8/0x1e7ea/0x1e80b): 0x400-byte block zeroed, `+0x10..0x3f = camera
+0x40` (0x30 bytes), `+0x40 x/y/z`, `+0x54` = the 12-byte appearance token, `+0`=1, `+4`=7, `+8`=6,
`+0xc` = registry index (bucket fields +0xc n / +0x10 keys / +0x20 values / +0x2c excluded count /
+0x30 excluded, count 0xe961804), `+0x64`=`+0x69`=1, `+0x78`=0xdffffffff, `+0xa4`=0x10,
`+0x10c`=0x1ffff, `+0x128`=0xffffffff0001ffff, `+0x15c` = the 16-byte constant (0x2fbf0 = rebuilt
0x20b50), then 0x57a8970 / 0x23cd9a0(ped,0,0) / 0x1c32910(p+0x130) / vtable `[+0x10]` on `p+0x110`.
Identical, so the created ped's model index and parameter block are the original's.

Note for the record: the live test's menu image must have been linked from stale objects — right
afterwards `make -n` wanted to recompile 13 TUs (the headers were edited at 17:34 and the ELF was
relinked without them), so the tested `become`/`create_ped`/`get_item` were not necessarily the
current sources'. With the request fix in place, re-testing a freshly built image should reproduce
the original's state progression for a request value of 2 written from outside; if the swap still
fails on hardware, the next instrument is `CHANGE_PLAYER_PED`'s result slot 0 and the model hash of
`PLAYER_PED_ID` immediately after `become` returns 1.
