# Icon and marker initialization

- `icons_init` (0x15b90) creates five sprite groups, seven URL requests and 69 loader objects, caching the UI generation and ready state in the extended area. Reinitialization hides the previous groups first when the generation matches.
- `icons_style` (0x16240) creates or updates three group color transforms using the original eight multipliers and offsets.
- `pm_init` (0x16620) creates two tinted marker groups, two requests and 46 loaders in the extended area's +0x8000 region.
- `kIconUrl.rel`, `icons_style.tint`, `icons_style.mul.rel`, `pm_init.url.rel` and `pm_init.tint` are represented as native C constants rather than relative-offset tables. `kIconTxd` is shared through tables.h for gfx_tick.
- The `pm_init` return value is incidental: the original returns whatever remains in RAX on some early-failure paths, so the sprite-creation failure here preserves its meaningful low byte. Its callers do not consume the return value.
