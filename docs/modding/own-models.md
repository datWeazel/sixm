# Own models (experimental)

Put a shape of your own in place of one of the game's stock shapes. Every copy of that stock model
then shows your shape. A server can send it to every player ([From a server](#from-a-server)), or
you can try it in your own game with files on your PC.

Tested in the game: six kiosks along the shore showed a diamond instead, from the first load on.

## What it can and can't do

- **Can:** change the position and the normal of every corner, and which corners make each
  triangle. A shape can have **any number of corners and triangles**, more or fewer than the
  stock part (up to about 65,000 each per part, and the 16 MiB limit per resource), and **as large as you
  like** (within 1000 m of the part's origin).
  - When the game's table for the part can be found, the shape goes in **grown**. FasterMP
    makes whole blocks of its own, with clusters of its own, and the game copies them into memory
    it allocates and frees itself. `models` then shows `grown <n> corners <n> triangles` for the
    part.
    A grown part that leaves the stock part's box gets a box of its own, and the model's
    culling boxes and spheres are grown to hold it (before each map object is made, and every
    half second for copies the game places itself), so it isn't hidden while it's in view.
  - Otherwise it is fitted into the stock part in place, as before: at most as many corners and
    triangles as the stock part, inside its box, and each triangle inside one stock cluster.
  - `models grow off` turns growing off for later loads (`models grow on` brings it back).
- **Keeps:** the stock colours and materials. A grown corner takes the surface (colour and
  material) of the stock corner nearest to it.
- **Collision follows your shape.** A placed model has no collision of its own in the game (in the
  stock world, props are solid through the area's map collision, which a placed object doesn't
  have), so FasterMP makes one from your model's finest detail level before its first object is
  placed: your triangles in a grid of small cells, merged into at most 384 boxes. Holes and gaps
  in your shape stay open (cells of about a 24th of the shape's longest side, at least 8 cm).
  Objects placed before that keep none. `models collision off` stops it for models not done yet;
  `models` shows how many models have it. A model that already has collision of its own keeps it.
- **Can't yet:** pictures. A grown part with texture planes takes each corner's from the stock
  corner nearest it (your shape shows, with the stock texture stretched over it); parts with
  other extra planes are only fitted in place. A part whose layout in the game hasn't been
  measured yet stays stock (`models` counts these as `searched` and `unpinned`).
- **Runners:** works on any runner that runs this build of the game, not only larp. FasterMP finds
  the game by its own code, whatever the runner calls it. Nothing is changed if:
  - `models` says "the game isn't found": the runner loads it where FasterMP can't see it.
    FasterMP looks again on `models on` or when a resource changes, at most every 30 seconds. If it
    says "not found yet", FasterMP is still looking: the server's models go on by themselves once
    it's found, and for your own run `models on` again.
  - `models` says "the game is found, but its code here is not the build own models are for": it's
    another version of the game.

## Steps

All commands go in the F9 console, in free roam.

1. **Find the stock part.** Run `models watch 60`, then go where the model loads for the first
   time. After a minute the game writes `watch-<time>.txt` in
   the `models` folder of FasterMP's data folder (on larp:
   `%LOCALAPPDATA%\larp\mods-data\sixm\models`). Each line is one block the game loaded: time,
   length, corner count, layout, SHA-256, and for corner blocks `box low high`. A model's
   triangle block is the line after its corner block. The box is in the model's own space: a
   street kiosk is `-0.418,-0.418,0.000 0.418,0.418,2.234`.
   Once map files are in, `mod sixm parts` lists the models near you by key.
2. **List it.** Write `targets.json` in the same folder: one entry per detail level.
   ```json
   [{"part": 0, "lod": 0, "low": [-0.418, -0.418, 0.0], "high": [0.418, 0.418, 2.234],
     "points": [2400, "<corner block SHA-256>"], "triangles": [672, "<triangle block SHA-256>"]}]
   ```
3. **Make the shape.** Files are `*.s6mo` in the same folder. There is no maker tool yet. For
   now `OWN_MODELS_DIR=<folder> cargo test -p sixm --lib own_models::maker -- --ignored`
   writes `diamond.s6mo`, a diamond that fills each listed box.
4. **Switch on.** Run `models on`. Every load of the listed stock blocks from then on shows your
   shape, the first one included: no second watch needed. `models` shows the counts: both halves
   `offered` once per load, `replaced` up, `refused` 0. Turn it off with `models off`. That only
   stops later loads: what's already loaded stays until it unloads.

A model that is still loaded when you switch on keeps its stock shape. Your shape shows the next
time the game loads it.

## From a server

Put a model file in your resource and list it in `resource.toml`:

```toml
models = ["models/kiosk.model.json"]
```

A model file is the list entry from step 2 plus your shape, as JSON:

```json
{"version": 1, "parts": [{"part": 0, "lod": 0,
  "low": [-0.418, -0.418, 0.0], "high": [0.418, 0.418, 2.234],
  "points": [2400, "<corner block SHA-256>"], "triangles": [672, "<triangle block SHA-256>"],
  "corners": [[x, y, z, nx, ny, nz], ...],
  "faces": [[0, 1, 2], ...]}]}
```

- `corners` holds each corner's position and unit normal. `low`/`high` is the stock part's box (from `models watch`); corners may go outside it (the part then goes in grown). `faces` lists
  three corner numbers per triangle, clockwise seen from outside (the game's front-face order).
  Counter-clockwise faces disappear when viewed from outside, so the model looks inside out.
  The server warns once per closed part with the wrong winding, but never changes or refuses
  it for winding alone. Open surfaces such as a wall are not checked.
- Limits: up to 4096 model files, 4096 emitted parts and 20 MiB of model JSON per resource (clients without the larger-pack feature refuse a resource above 16 model files, 64 emitted parts or 16 MiB and get a notice to update), and 64 parts per file. A part can have more
  corners and triangles than the stock part when it goes in grown (see above).
- The server checks every file before the resource starts, and every player's game checks it
  again.
- Players get it when they join, from the first load on. It stops when the resource stops or the
  player leaves. A player can turn it off with `models server off` (back on with
  `models server on`). While the server's models are on, the player's own `models on` waits.
- If two resources change the same stock part, the one first by name keeps it (in every game the
  same, whatever order they started in).
- At most 64 running resources may have models: the server starts no more (its console says
  why). A game reads them off its main thread and takes the same ones as every other game.

Tested in the game: a resource on a local server turned six kiosks into diamonds for a player
with no files of their own.

## Adding a prop of your own

### By a name of its own

Give the model file a `name` and your shape, with no stock part:

```json
{
  "version": 1,
  "name": "my_knot",
  "parts": [
    { "lod": 0, "corners": [[0, 0, 0, 0, 0, 1], ...], "faces": [[0, 1, 2], ...] }
  ]
}
```

- `name`: 1 to 48 of `a-z`, `0-9` and `_`, not starting with `0x`.
- `parts`: one per detail level (`lod` 0 to 3, each once; 0 is the closest). A corner is its
  position and its normal (`x, y, z, nx, ny, nz`), as in other model files.

Then use the name as the model in a [map file](maps.md) of the same resource:
`{"model":"my_knot","pos":[10,20,30]}`.

The server gives each named model a **donor**: a stock prop that free roam never places, with the
box nearest your shape's (finest detail level), one part at that level, and no two models share one. It sends players an
ordinary model file and map for it, so this works for every game, older builds too. The server
console says which donor each model is on when the resource starts:
`[myres] model "my_knot" is on donor 0x...`. The object is solid in your shape (above), and the
donor's key is what scripts see for it. A restart of the resource keeps its
donors. A donor a model gives up (its resource stops, or a restart drops or renames it) stays
kept for that model until the server restarts, since players who were there may still show its
shape: the same model of the same resource gets it back, and no other model gets it before then. The server has a table of about a hundred donors, from a few centimetres to about 95 m across
(most around 2 m). A game build from before named models shows a donor with texture planes as
the stock prop, not your shape.

### From an OBJ file

`tools/convert_obj_model.py` turns a Wavefront OBJ (from Blender or most 3D tools) into a named
model, and can place it too:

```
python tools/convert_obj_model.py chair.obj resources/myres --place 10,20,30 --heading 90
```

It writes `models/chair.model.json`, and with `--place` a map file standing it there, solid, into
the resource folder (and `resource.toml` if the folder has none; otherwise it prints the lines to
add). Start the resource: the server puts the model on a donor and every player sees it.

- Only the shape comes over: positions, normals and faces. Textures, materials and UVs are
  dropped, so the prop shows its donor's colours.
- OBJ files are usually y up, the game is z up: `--up z` for a file that is already z up.
  Positions are metres; `--scale 0.01` for a file in centimetres.
- The model's origin becomes the bottom centre of its shape, so `--place` stands it on the
  ground when Z is the ground's height there (`mod pos` where you stand, less about 1 m).
  `--keep-origin` keeps the file's own.
- Polygons become triangles, concave ones too; one that crosses itself is left out and the tool
  says which lines. Normals the file lacks are worked out from the faces; edges sharper
  than 60 degrees stay sharp. The converter reverses ordinary counter-clockwise OBJ faces
  into the game's clockwise order. Use `--flip` only for an already-clockwise OBJ, to keep
  its file order.
- A shape over what one part holds (65,535 corners or triangles) is simplified until it fits,
  and the tool says so. Keep the source lighter for a better result.
- `--name` sets the model's name (default: the file's name, in `a-z`, `0-9` and `_`).
  `--not-solid` places it for people to walk through, `--distance` sets how far it shows from
  (default 150 m), and `--replace` writes over this model's own files from an earlier run (it
  never does without). A run that fails part way puts back what it replaced; one it can't
  put back is named with the backup file that holds its earlier copy.

### Many props: bake the map

Each named model takes one donor prop, and a server has 39. A map with more of its own props
than that can be baked: `tools/bake-map.py` merges the placements of its named models by area,
so each cell of a grid becomes one model holding every copy in it, where and how it stood, and
the map places that model once.

```
python tools/bake-map.py resources/mymap baked/ --cell 200 --drop-unused
```

`baked/` must be a new folder: it appears whole or not at all, with the baked resource in
`baked/mymap` (and `baked/mymap_2`, ... when one resource can't hold it all), and the tool says
how many donors it needs. A resource with links (symlinks, junctions) in it is refused.
Put those folders in the server's resources in place of the original.

- Only frozen copies are baked, turned any way (the game's own rotation order, measured live).
  Movable copies and stock models stay as they were.
- Solid and walk-through copies bake apart. A group over what one part holds (65,535 corners or
  triangles, every corner within 1000 m of its middle) is split along its longest side until
  each piece fits, so heavy models or tall stacks may still take a few models.
- The named models themselves are kept, since a script may create them by name, and each keeps
  its donor. `--drop-unused` leaves out the ones no unbaked placement uses and no other file of
  the resource mentions: that is what frees their donors.
- Only the finest detail level is baked, and the whole cell shows from the farthest any copy in
  it did (up to 1000 m).
- A bigger `--cell` means fewer donors; a smaller one, smaller models that show and load by
  area. Rerun with a bigger cell if it warns that it needs more than 39 donors.

### On a donor you pick

A stock model can also carry your shape on a **donor** you choose. With
[map files](maps.md) and a model file in the same resource:

1. **Pick a donor** that is rarely seen in the world (its corner and triangle counts and its box
   don't matter when the part goes in grown). `models watch` shows each part's corner count and box.
   Every copy of the donor in the game gets your shape, so a rare one is best.
2. **Give it your shape:** a `models/*.model.json` file for the donor's part (above).
3. **Place it:** `objects` entries with the donor's key in a map file. Each one shows your shape.
4. **Hide the donor's own copies** where they would stand out: `hide` entries with the donor's key.
   Hides never touch your map's own objects, so your placed ones stay.

The donor's colours stay; collision is made from your shape (above). Set `solid` to false for
something people can walk through.

All of this was tested together in the game: placed kiosks with the server's shape on them, next to
hides of stock parts.

## Pictures on named models

For a named model, put your own PNG beside the model and give it a
part field such as `"picture": "tile.png"` (or use a model-level
default). Use one image per keyed drawable across its detail levels.
Each pictured corner is `[x,y,z,nx,ny,nz,u,v]`. UVs wrap freely within the
supported authoring range of -64 to +64. Both client UV planes use
signed 16-bit coordinates with 8192 per unit; U is the low word and V
is the high word, without a vertical flip. The converter shifts each
triangle by whole repeats and only splits it where an axis spans more
than four units. Shared corners with different shifts and any split
seams count against the existing corner, face and cluster limits. PNG sides must be powers of two from 16 to
2048; animated PNGs are refused. A changed picture or UV layout makes
a new model key.

Older clients receive or keep the ordinary untextured geometry.
A checked runner/build mismatch leaves the diffuse slot unchanged.
`mod sixm models status` reports created pictures, uploaded bytes,
view bindings and refusals, plus the process-store generation and whether it was
created or adopted. A DLL reload keeps verified views and their allocation charges.
If the process store cannot be opened or its layout differs, no new pictures are
made; restart the game to change pictures. An unknown existing view is not overwritten.

One mip with sRGB RGBA8 is the default for colour art. The developer
environment variable `SIXM_OWN_TEXTURE_MODE` supports `rgba8`,
`srgb-mips` and `rgba8-mips` for comparison. The mip-chain variants
are experimental and off by default.
