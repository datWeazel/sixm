# Wardrobe apply tick

`wd_tick` reconstructs 0x663a–0x6f7b (including the interleaved 0x6a20–0x6c3e and 0x6d3e–0x6f7b paths). It consumes `g_wdReq` and `g_wdVar` only while both model and outfit operations are idle. It looks up the selected item's category, merges the player's current look into an appearance request, removes up to 16 existing items from that category, and adds the requested item with its explicit variant or `base` (0x44e21c90). Selecting the same item with no explicit variant removes it instead; category metadata byte +0x20 prevents that removal. The result is validated and streamed; up to 301 ticks later it applies the streamed token to the then-current player, releases the stream and request, and emits success or failure sound. Requests that cannot be created or validated fail immediately. The category table and the `g_wdItems`, `kWdCats`, `kWdWords` and `kWdText` menu data feed selection elsewhere; this tick uses the resulting item hash, not those tables directly.

All addresses below are game runtime/XML addresses (eboot vaddr plus 0x400000), PPSA38500 01.002.001:

- PLAYER_PED_ID 0x707c1d0 and GET_ENTITY_COORDS 0x6f5d2e0; coordinate results are discarded.
- Item-definition lookup 0x82deb0, registry 0xe95fb08; category is definition +0x18. Category policy records are pointed to by 0xe95fc38, count at 0xe95fc40, stride 0x28.
- Native 0x6faefa0 allocates through 0x2da9870; native 0x6fb2990 merges the current look through 0x2dac4b0 (mode 2). Request slots start 0xb506570, stride 0x80. A slot's item count is at +0x4c and its hash/variant pairs pointer at +0x50.
- Native 0x6fb1940 removes an item through 0x60348d0; native 0x6faf1d0 sets `{hash,variant}` through 0x60349e0. Native 0x6faeea0 releases through 0x2dabd90. These are script-native handlers with a NativeCtx, not direct calls to the internals.
- 0x60383b0 validates the slot; 0x1d07e80 starts streaming with type 6 and a zero static descriptor. Native 0x6fadd30 tests the streaming token, and 0x2eee7d0 releases it.
- Native 0x6facbf0 applies the streamed token to the entity through 0x1f5c5e0. This is distinct from the appearance-request FINALIZE internal 0x6048470 and the clothing-patch closure helper: neither is called directly by this block.

The exact semantics of category policy byte +0x20 and the type-6 stream descriptor are not established. Sound uses the existing `sound` helper, which implements the same four-slot queue and immediate-play fallback.
