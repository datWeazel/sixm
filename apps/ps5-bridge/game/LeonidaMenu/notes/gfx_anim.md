# Animation and footer portions of gfx_tick

## anim_tick — inlined 0xd9da–0xe73b
Uses the external allocation at `*(0x9200000800) + 0xc000` and the `GFXANIM1` magic plus current HUD identity to initialize and reuse a sprite container. The original one-byte `anim_tick.s_fresh` is a function-local static. It creates a 598×598 scroll rectangle, switches the selected animation, fits its bounds, starts and periodically restarts timelines, requests the two texture-dictionary-backed loaders once ready, and updates rotation or alpha each frame. It uses `anim_make` (0x19830), `txd_ready` (0x19770), and the UI calls below. Visibility is derived from menu visibility and page 10. The state transitions and all observed branches, including the two external image paths and 15-frame checks, are reconstructed from the disassembly; externally observable floating-point rounding follows the instruction widths. The game-side dictionary key semantics remain inferred.

## footer_anim_tick — inlined 0xe73b–0xf0b8
Finds `RelationshipFeedAnimation0` in `kAnims`, then manages the paired footer sprites in external state at +0x4000, keyed by `GFXFOOT1` and the current HUD. Creates both, toggles visibility, starts them together, measures footer text width, positions them based on visible row count and the label width, and restarts both when the left timeline reaches its final frame. Calls `page_items` (0x19c60) and the UI primitives below. Reconstructs the original bounded name search, default spacing, revision gating and frame-wrap correction.

## UI helpers
`anim_value`, `anim_number`, `anim_visible`, `anim_get_number` and `anim_play` factor repeated sequences in those ranges; they initialize the same 48-byte UI values and use 0x214c170 (set member), 0x2149810 (get member), 0x214f9b0 (create object) and 0x21516d0 (invoke method). Setter/getter and constructor interpretations are supported by the property and class strings at the original call sites. The `type` codes 3, 4 and 5 represent signed int, unsigned int and double as observed in 0x19be0.

## Integration and foundation requests
Include `gfx_anim.inc` after `layout.h`, `pad.h`, `tables.h`, `globals.h`, `gfx.h`, and `offsets.h`. Call `anim_tick(movie, parent, hud, !visible)` and then `footer_anim_tick(movie, parent, hud, visible)` before the remaining menu rendering. No new foundation symbols are required. The shared `kAnims` data are relocation-generated and their compiled relocations remain to be verified by the table owner.
