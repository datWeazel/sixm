# Pad preview

The pad hook builds a 1,609-entry shell-sorted blip index once (0x102d8–0x104ca): named sprites sort case-insensitively, unnamed sprites follow, ordered by numeric ID. The original sprite table remains in ID order for binary lookup.

On page 16, every 16 frames while open and not UI-active, it scans the live map-blip state and increments the menu revision if the scan changed, the count changed, or an existing row matches its saved ID but has not yet been marked shown. A count change also re-runs navigation layout. The state is 0x550 bytes at the external scratch area's +0x5000, or `g_pvLocal` when no scratch pointer is available; a magic mismatch clears it. Rows start at +0x10 with 0x28-byte stride, and the saved IDs are at +0x510.

At 0x10664–0x110ed, visible rows on pages 7 (sprite browser), 9 (texture browser), and 16 (live map blips) receive 51-pixel thumbnails. Page 16 resolves each live row's sprite ID by binary search and tints it with the row RGB. The sprite browser uses the sorted index and draws an optional overlay before the main texture. Pages 7 and 9 additionally draw a 506-pixel selected-row preview; image dimensions preserve aspect ratio. Coordinates are normalized against 3840×2160. The sprite handler is the direct native handler at 0x6f7f5f0; the blip dictionary argument is the 64-bit constant 0x6d1cc0f2d54799bb. These are static observations, not a live runtime test.

## Table dependency

The pointer-bearing tables `kImgDicts`, `kImgTex`, and `gta6_blip_sprites` must be generated and exported. Sprite rows are 0x18 bytes: `uint32_t id, texture, overlay, reserved; const char *name;`.
