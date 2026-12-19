# gfx_tick

- `gfx_tick` 0xc610–0xfe9e reads the movie at `hud->c0->18`, initializes the fixed control-page UI, polls icon loaders, updates animation sprites, and redraws the menu when its visibility, revision, selection, scroll, or value revisions change.
- `tick_init`, `tick_ensure_field`, `tick_shape`, and `tick_add_child`: inlined setup 0xc610–0xd59c, including text fields, six separator shapes, the icon and preview managers, and the extra shape. The initialization version is 0x23. The `0x91df110` call finds the movie's `root`; its exact engine name and prototype are inferred.
- `tick_icon_loaders`: 0xd59d–0xd9d9, with cold blocks 0xe0b7–0xe2eb. Checks texture dictionary availability and retries `load` for 69 icons and 46 preview-menu sprites every 15 frames.
- `anim_tick`: 0xd9da–0xe75c and associated cold paths through 0xe736. Its original local `anim_tick.s_fresh` is a C static. `footer_anim_tick`: 0xe75c–0xf0b8, including cold paths; both are in `gfx_anim.inc`.
- `tick_title` and `tick_label`: 0xf56c–0xfb48 and label-cache cold paths; category strings and bit masks match the original page branches. `tick_value`, `tick_set`, and `tick_number` represent repeated inlined Scaleform value setup.
- Incremental selection, scroll and value handling is at 0xf0b8 onward; full header/footer/background construction and page titles follow. Rows, icon placement and preview-menu placement are delegated to the separately reconstructed layout functions.

Game functions are shared with `Gfx.h`: 0x214c170 set member, 0x2149810 get member, 0x214f9b0 create object, 0x21516d0 invoke method, and 0x91df110 find object. Their names describe observed use rather than confirmed engine symbols. Texture availability uses `txd_ready` and the engine pool addresses in `Gfx.h`.

The pointer-backed tables `kImgDicts`, `kFxLists`, `kWdSex`, `kVehGroup`, `kIconTxd`, `kShopCatHasLabel`, and `kShopCatGeneric` are declared locally pending the generated table header. Layout relies on the existing 48-byte `UiValue` definition and fixed addresses in the loader-provided control and extension regions.
