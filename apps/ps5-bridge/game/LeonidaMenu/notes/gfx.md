# Gfx reconstruction

## `rect` — 0x19550
Sets an existing text field's x, y, width, height, background, backgroundColor, alpha and htmlText using the game's 0x214c170 property setter. Coordinates and alpha are double arguments; color is the third integer-register argument. Faithful to the disassembly's sequence and 48-byte scratch values.

## `txd_ready` — 0x19770
Looks up a dictionary key in the engine pool at 0x0eb923e8–0x0eb92428, verifies its 22-bit index and occupancy bit, and checks that the backing slot is non-null. No game function is called. Faithful to the observed bounds, first-match behavior and pool layout. The pool's game-side semantic type is inferred.

## `anim_make` — 0x19830
Creates a hidden child sprite for an animation. Entries 0–33 instantiate their class and copy predefined bounds; later entries instantiate Sprite, URLRequest and Loader and center the loader according to stored dimensions. Calls 0x214f9b0 (create ActionScript object), 0x214c170 (set property), and 0x21516d0 (invoke method). Failure leaves the slot in state 2; successful setup sets state 1. Faithful to the observed branch and state writes. Table integration remains outstanding.

## `sep_draw` — 0x1b630
Clears the separator Shape's graphics and, when a nonnegative text index is provided, measures textWidth into the first empty pointer-keyed label-cache slot. Calls 0x21516d0 (invoke method), 0x2149810 (get property). Faithful to cache lookup, including the negative-width behavior.

## `gfx_tick` — 0xc610
Reassigned to agent GfxTick, in `src/gfx_tick.c`. Its inlined `anim_tick` has static `anim_tick.s_fresh` at 0xdb4c4. The HUD movie is read from `*(hud + 0xc0) + 0x18`; the tick initializes objects in the fixed 0x9200001000 UI region and drives menu layout and animation.

## Game function identification
The names are based on the menu's actual argument and property usage, supported by disassembly with `tools/gamedis.py`: 0x214c170 resolves a supplied member name and sets values (e.g. x, alpha); 0x2149810 reads named values (e.g. textWidth); 0x214f9b0 constructs an object from class names such as flash.display.Sprite; 0x21516d0 invokes named methods such as addChild and clear. 0x91df110 is used by gfx_tick for object lookup; the exact game-side type and name are unconfirmed.

## Foundation requests
- None. `kAnims` is provided by `tables.h`; its relocation-backed data has not yet been verified against the compiled relocations.
