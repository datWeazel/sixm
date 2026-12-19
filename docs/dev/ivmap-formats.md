# Older-city map conversion tools

Run from the checkout with Python 3.11 or newer and no extra packages.
It never starts the game or changes the install, and nothing it writes holds
the archive key.

    python -m tools.ivmap inspect --install GAME_FOLDER SECTOR
    python -m tools.ivmap convert --install GAME_FOLDER SECTOR --out NEW_EXTERNAL_FOLDER
    python -m tools.ivmap list --install GAME_FOLDER SECTOR
    python -m tools.ivmap inspect SECTOR_DIRECTORY SECTOR
    python -m tools.ivmap inspect SECTOR_DIRECTORY SECTOR --loose LOCAL_EXPORTS
    python -m tools.ivmap convert SECTOR_DIRECTORY SECTOR --out NEW_EXTERNAL_FOLDER
    python -m tools.ivmap convert SECTOR_DIRECTORY SECTOR --loose LOCAL_EXPORTS --out NEW_EXTERNAL_FOLDER
    python -m tools.ivmap list PLAIN_ARCHIVE.img
    python -m tools.ivmap extract PLAIN_ARCHIVE.img ENTRY --out NEW_EXTERNAL_FOLDER
    python -m tools.ivmap dds LOCAL_TEXTURE.dds --out NEW_EXTERNAL_FOLDER

The sector directory supplies SECTOR.ide and SECTOR.wpl, plus SECTOR.img
unless --loose is supplied. The loose folder is flat and must contain files
you already exported. Keep all archives, exports and generated files outside
a source checkout. Use a new destination each time. Do not publish converted
content. Tests don't use anything from the installation.

## Reading the player's install (--install)

The sector is the shallowest folder under the install holding SECTOR.ide,
.wpl and .img, so the base game wins over add-ons in deeper folders.
Definitions come from every IDE file in the maps folder above it, because
props and shared models are defined outside the sector's own folder. Models
and texture dictionaries come from the sector's archive first, then from the
rest of the maps folder, then from the shared texture archives beside it.
`txdp` rows give a dictionary's parent; a model's pictures are looked up in
its own dictionary first, then up the chain.

The archive directory is encrypted. The key is found in the player's own
executable, and this code holds no key, hash or constant derived from one. It
tries 32-byte windows at 4-byte steps that hold at least 27 distinct byte
values. A window is the key when AES-256-ECB decryption, applied 16 times
over, turns the archive's first 16 bytes into the IMG3 magic. On Windows the
AES is bcrypt.dll through ctypes, and the search takes about 9 s. Elsewhere
the pure-Python AES only handles a cached offset or a small search, and
otherwise refuses. Only the key's file offset is cached, with the
executable's size and time, in the user's local cache folder, and it is
checked again before use. `--no-key-cache` searches again and saves nothing.
The key never reaches output, reports, exceptions or test fixtures.

Encrypted layout: the header's first 16 bytes and the directory's whole
16-byte blocks from byte 20 are encrypted. The header's last 4 bytes, a
directory's final partial block, and every entry's data are stored plain.
Texture names may carry a pack prefix and folder (`<pack>:/<name>.dds`):
only the base name counts.

## Placements and archives

- Plain IMG3: 20-byte little-endian header, 16-byte descriptors, NUL names
  and 2048-byte sectors. Offsets, names, sizes and overlaps are checked.
  An entry can contain an RSC5 header, or plain zlib with compatible resource
  metadata carried by the directory entry. A protected or unknown table is
  refused; use an already-exported loose folder instead.
- IDE: static, timed and animated definitions; only their static placements
  are exported. The sector definition wins. Ambiguous shared definitions and
  unsupported sections are counted; interiors and time/animation behavior
  aren't imported.
- WPL: version 3, 68-byte header, 48-byte instance records. Text inst records
  are also supported. Position and scale use the source's metres and Z-up
  coordinates, with no axis swap. The instance quaternion is converted to the
  placement rotation convention. Referenced lower-detail parent placements
  in the same table are not stacked on top of detail placements.

## Native resource layout

Resource version/type is retained from the 12-byte RSC5 header. Two size
fields are encoded in flags: eleven bits of page count at bit 0 and bit 15,
and four bits of shift at bit 11 and bit 26, respectively; add eight to each
shift. One zlib stream must expand to the exact total. Virtual and physical
pointers use tags 5 and 6 in the upper nibble. All reads stay within a single
block, with bounded expansion, arrays and composite traversal. Offsets below
are for the older engine's little-endian, 32-bit PC layout, not newer or
console variants.

- WTD and embedded dictionaries: hash and pointer collections at 0x10 and
  0x18 of the dictionary; embedded dictionary at shader-group +0x04. In
  each record the name pointer is at 0x14, width and height at 0x1c, format
  at 0x20, pitch at 0x24, mip count at 0x27, and physical pixels at 0x48.
  First mip only: DXT1, DXT3, DXT5, BGRA-ordered A8R8G8B8 and L8. Non-power-of-
  two images are reported and refused. PNG rows and UV values are not flipped.
  Used images are written beside the model; textures.json maps each emitted
  PNG to size, source format and mip count.
- WDR uses the root drawable; WDD uses its hash dictionary; WFT uses the
  primary drawable pointer at 0xb4. Child fragments, skinning and animation
  are not imported. The four LOD collection pointers start at drawable +0x40.
  Only the first nonempty LOD is exported, one part per geometry. Shader
  mapping is the u16 array at model +0x10. The PC TextureSampler hash
  (0x2b5170fd) in the effect's name array identifies a diffuse texture;
  only a texture-typed parameter is accepted. An embedded image wins over
  the model's named external WTD. Multi-layer materials are not baked.
- Geometry stream-0 VB/IB pointers are at 0x0c/0x1c. The VB's declaration at
  +0x10 has a semantic bitmask and packed four-bit element codes; enabled
  fields in ascending order consume their documented widths. Position,
  normal and UV0 are slots 0, 3 and 6. Float, half and signed packed 10-bit
  normals are supported; unknown widths, invalid floats, missing attributes,
  non-triangle lists and extra streams are refused. The u16 indices must
  match both buffer and geometry counts and be in range. Output corners
  contain x y z nx ny nz u v; normals are normalized, no axis swap.
- WBD dictionary entries use the original model hash; WBN wraps one bound
  at root +0x08. Composite kind 12 has child pointers at +0x70, transforms
  at +0x74 and count at +0x80. For kinds 4 and 10 (geometry/BVH), use
  polygon pointer +0x7c, scale/offset +0x80/+0x90, vertex pointer +0xa0 and
  counts +0xb8/+0xbc. The newer PC build's base bound is 0x10 longer, so
  every one of these offsets moves by 0x10. The tool tells the layouts apart
  by whether a CPU pointer sits at +0x70 (composite) or +0x7c (geometry). Signed 16-bit vertices are reconstructed as
  quantized*scale+offset, then transformed through composite parents.
  Polygon material byte is +0x0c, four u16 indices start at +0x10 and zero
  in the fourth field means triangle. A quad becomes (a,b,c), (a,c,d).
  Other bound kinds are counted, not approximated.

References for binary layouts: [resource containers](https://github.com/citizenfx/fivem/blob/master/code/components/rage-formats-x/src/pgBase.cpp),
[drawable structures](https://github.com/citizenfx/fivem/blob/master/code/components/rage-formats-x/include/rmcDrawable.h),
[fragment structures](https://github.com/citizenfx/fivem/blob/master/code/components/rage-formats-x/include/fragType.h),
and [bound structures and transforms](https://github.com/citizenfx/fivem/blob/master/code/components/rage-formats-x/include/convert/phBound_ny_five.h).
The implementation is independent and does not include their code or assets.

## Output with --install (or --loose)

The output fills the resources SECTOR_1, SECTOR_2, ... in order. Each holds
models/*.model.json, pictures under models/p/ (named by content),
maps/objects_N.map.json, collision/ sidecars and resource.toml. The
per-resource caps follow today's server and can be changed with
`--models-per-resource`, `--parts-per-resource`, `--model-mib-per-resource`
and `--picture-mib-per-resource`. The report counts any resources past
`--running-resources` (64).

A named model has 1-4 parts and one picture, so a source model's first
nonempty detail level is merged by picture. Each picture becomes its own
named model `iv_<hash>_<n>`, and untextured geometry becomes one more, all
placed where the source model stands. A part over 65,535 corners or faces
is split. Pictures with a side under 16 are repeated up, and sides over 2048
are halved. UVs beyond ±64 move by whole repeats, first for the part, then
face by face on their own corners.

Faces go clockwise seen from outside (PR 782's rule). The source's triangles
turn counter-clockwise about their stored normals, so each part is reversed
when most of its face area votes that way. A closed part is then checked by
signed volume, the server's own test, which wins. A corner stored without a
normal takes the normal of a face it is on. Placement rotations use the map
order Rz·Rx·Ry.

Each named model gets its own key from the server (no donors), and a
resource holds up to 4096 of them. Until grown shapes are released, the game
runs out of registrations at about 1,100 grown models in one session. A sector
converts to about 1,700 models, so that limit applies.

## Output and limits (--mesh-dir)

Named model JSON includes picture on a part only when its PNG was resolved.
The model consumer must support the eight-float format; the older base does
not. A model with more than one distinct picture is preserved in the export,
not flattened, and requires a consumer that supports that layout. The
earlier local mesh option --mesh-dir still accepts high-LOD JSON and preserves
its UVs but does not synthesize textures. Standalone DDS uses the same DXT
decoder.

A matched WBD bound produces models/shape.collision.json beside the model.
Unmatched world-space WBN bounds go under collision/ and are not bound to
a model. The sidecar contains version, vertices (triples in metres),
triangles (zero-based index triples), and materials (one original ID per
triangle). Sidecars are interchange data; this patch does not make the
runtime load them. The map's solid flag requests normal host behavior.

Inspect inventories placements or available resources; it doesn't claim
conversion succeeded. Convert writes missing.md with output and refusal
counts, including a report when no usable placement was found. Resource
records outside the selected placement subset are not converted. Geometry,
image and district budgets deliberately refuse large or unsupported inputs
rather than guessing. Validate a real loose sector before relying on
coverage beyond the synthetic fixtures.
