# Scan module

Game addresses below are runtime addresses for PPSA38500 01.002.001. All pool and resource layouts are inferred from the menu's loads, not official engine definitions.

- `pv_scan` (0x1cd80): reconciles tracked personal-vehicle records with live vehicle entities, preserving up to 16 historical entries and returning whether indices/model hashes changed. It uses the extended control area's +0x5000 state when present, otherwise `g_pvLocal`; this is a vehicle scan, not a texture scan. State has magic +0, count +8, 0x28-byte entries at +0x10: pool index +0, record identifier +4, three bytes +8, position +0xc, entity model hash +0x18, entity pointer +0x20. Game record pool pointer 0xeb69488 describes base +0, stride +8, count +0xc; records use type +0x88, position +0xd0, flags +0xf0, identifier +0x100, disabled byte +0x14a. Live pool pointer 0xdc27180 has base +0, stride +8, count +0xc, occupancy array +0x20; entities use model-info +0x20, kind +0x30, coordinates +0x70, sector offsets +0x7c. A live vehicle is associated within one world unit; an invalidated historical slot can be reused within two XY units. No game function calls. Fidelity: reconstructed from branches and data accesses; game meaning of some record fields is inferred.
- `wd_scan` (0x1eba0): collects category-matching wardrobe IDs, classifies sex by tag sets, sorts packed group/ID keys, and fills counts and starting indices. Pool at 0xe95fb08: records +0x10, bucket count +0x18, buckets +0x20; bucket stride 0xd0 with 16 occupancy bytes and 12-byte slots; records stride 0x58, parent ID +4, category +0x18, property array +0x30, property count +0x38. Property stride 0x18, hash +0, count +0xc, values pointer +0x10. Category flag byte +0x13. Game function 0x82deb0 resolves a parent record. Fidelity: scalar equivalent of vectorized scan and Shell sort; tag meanings inferred.
- `vc_rows` (0x14000): collects available customization items, counts matches against 111 category hashes and combines installed-item/category flag evidence into `g_vcRows` and `g_vcRowN`. No direct game calls. The 111-hash comparison loop is reproduced in the original's vectorised form (32 categories per iteration, constant-folded 15-category tail) by indexing `kVehCat[j].hash`; see gaps_GapScan.md.
- `vc_fill` (0x148e0): fills category entries, paint entries sorted by packed color/class, or component entries; extends eligible categories with compatible items and filters by style flags. Item's +0x48 count, +0x50 array and +0x71 first index define attachment types; equality is based on the number of type-16 attachments. Vehicle customization data +0x304/+0x308 holds installed definition pointers, and +0x2e0 identifies a preset. No direct game calls. Fidelity: scalar equivalent of vector attachment counting; semantic names for flag groups remain inferred.
- `vc_item_def` (0x151a0): binary searches sorted item resource offsets for a hash, verifies vtable 0xa515b30. Item registry pointer 0xd065280 has count +0x14, offsets +0x18; offsets are relative to resource base pointer 0xea7dac0. Resource entry hash +0x1c, enabled +0x19, data pointer +0x10. No game calls. Fidelity: equivalent except null offset is handled without the original speculative base dereference.
- `vc_paint_rgb` (0x15260): searches paint registry at 0xd065210 for a hash, verifies vtable 0xa515be0, maps material/finish hashes at paint-data +0x18/+0x1c into a packed classification and returns RGB bytes +0x14..+0x16. No game calls. Fidelity: direct scalar reconstruction.
- `vc_collect` (0x15440): collects preset item hashes and matching enabled component records, optionally returning component hashes instead. Registry 0xe0ecdd8 contains preset records of vtable 0xa5167a0; component registry 0xd065208 contains vtable 0xa516330 entries with linkage at +0x28. Preset data uses count +0x28 and list +0x30; component data uses count +0x20 and list +0x28. No game calls. Fidelity: direct reconstruction; original decompiler incorrectly reported a void return.
- `vc_add_from` (0x15620): deduplicates hashes, resolves item definitions and filters by item category, appending at most 2560 packed entries. No game calls. Fidelity: direct reconstruction; original decompiler incorrectly reported a void return.

## Typed game structures (`src/types.h`)

Every raw `U8/U16/U32/I32/U64/PTR/F32` offset access is gone; the structs below
carry the layouts, with `_Static_assert(offsetof(...))` on every named field.

| struct | what it is |
|---|---|
| `EntityPool` | entity pool header: base +0, stride +8, count +0xc, occupancy +0x20 |
| `ModelHandle` | entity model info, hash at +0x68 |
| `VehicleEntity` | live entity: handle +0x20, state +0x30, position +0x70, ±0x7c offsets |
| `ParkedRecord` | personal-vehicle record: type +0x88, position +0xd0, flags +0xf0, identifier +0x100, disabled +0x14a |
| `ResourceRegistry` | sorted offset table: count +0x14, offsets +0x18 |
| `VehicleResource` | resource entry header: vtable +0, definition +0x10, enabled +0x19, hash +0x1c |
| `VehicleItem` | item entry: component +0x28, paint links +0x30, attachment count/types +0x48/+0x50, paint variant +0x70, first attachment +0x71 |
| `VehicleItemDef` | item definition: category +0xc, style flags +0x40 |
| `VehicleOptionList` | component definition: count +0x20, hashes +0x28 |
| `VehiclePresetData` | preset definition: count +0x28, hashes +0x30 |
| `VehiclePaintData` | paint data: RGB +0x14..+0x16, finish +0x18, kind +0x1c |
| `VehiclePaintLink` | paint link entry: paint instance +0x10 |
| `VehiclePaintRef` | paint instance: vtable +0, colour index +0x10 |
| `VehicleAppearance` | appearance holder (vehicle +0x20): component +0x60 |
| `VehicleCustomization` | customization data: appearance +0x20, preset hash +0x2e0, installed count/list +0x304/+0x308 |
| `WardrobeRegistry` | records +0x10, bucket count +0x18, buckets +0x20 |
| `WardrobeBucket` / `WardrobeSlot` | 0xd0 bucket: 16 occupancy bytes + 16 slots of {hash, record index} |
| `WardrobeRecord` / `WardrobeProperty` | 0x58 record (parent +4, category +0x18, properties +0x30, count +0x38); 0x18 property (hash +0, count +0xc, values +0x10) |

Two accesses keep byte offsets because the table type has no field for them:

- the wardrobe category flag byte is the top byte of `WardrobeCategoryRow.u_10`
  (+0x13), read as `((const uint8_t*)&kWdCats[g_wdCat])[0x13]`;
- bucket slots are addressed as
  `bucket + offsetof(WardrobeBucket, slots) + slot * sizeof(WardrobeSlot)`.
  Indexing `bucket->slots[slot]` lets clang hoist the slot base and costs 16 B
  (`wd_scan` 1634); the offset form matches the original's arithmetic (1602).

`attachment_count` counts through the array address
(`uintptr_t values = (uintptr_t)item->attachment_types; ... *(const uint32_t*)(values + i*4)`):
a `const uint32_t*` local makes clang assume 4-byte alignment and choose a
shorter vector tail (`vc_fill` 2118 -> 2006), moving away from the original.

### Size check (private `rsync` copy, `make`, `llvm-nm -S`)

| function | original | before | after |
|---|---|---|---|
| `vc_item_def` | 178 | 158 | 156 |
| `vc_paint_rgb` | 473 | 470 | 464 |
| `vc_add_from` | 358 | 380 | 380 |
| `vc_collect` | 471 | 470 | 473 |
| `vc_rows` | 2266 | 2264 | 2264 |
| `vc_fill` | 2234 | 2134 | 2102 |
| `wd_scan` | 1582 | 1618 | 1602 |
| `pv_scan` | 6036 | 6066 | 6066 |

`compare_consts` is unchanged from before (same `vc_fill`
`0x30d3e`/`0xfffffff4` and `vc_rows` `0x3e34681f`/`f225a922`/`0xfffffc01`
residuals; totals 91 missing / 68 extra).

`vc_fill` is 32 B smaller than before. Bisecting the private build shows two
independent 16 B effects from clang's inlining/register allocation reacting to
the retyped callees (call sites and constants are identical): reverting only
`vc_item_def` to byte offsets restores `vc_fill` to 2134, and leaving `vc_fill`
itself untyped in the retyped tree also gives 2134. No spelling of the same
logic recovered the bytes (`uintptr_t` locals, inline casts, raw
`entries[index*4]` loads, byte-typed entry bases, each branch converted
separately). `vc_item_def`'s 2 B are `add rcx,r10` where the original emits
`lea rdx,[rcx+r10]` for the address reused by the vtable compare.

## Foundation requests

None. `kVehCat`, `kWdCats`, and `kPaintCat` declarations are supplied by Tables.
