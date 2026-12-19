# World ticks

All addresses are menu ELF virtual addresses; game addresses in `HookWorld.h` target PPSA38500 01.002.001.

- `hello_tick`, 0x46c–0x4b6: one-time loaded notification after frame 60 and HUD readiness.
- `flood_tick`, 0xeae–0x1677: initializes from the game flood height, saves and expands existing water quad bounds, assigns spare sea quads to empty grid cells, and restores both sets when flood is disabled. The ext-area record starts at +0x6000; its saved quad and cell layouts are represented locally.
- `water_tick`, 0x1677–0x174d, 0x21d5 and 0x2df1–0x321c: finds water parameter hash 0x45c49d82 in the sorted parameter index, saves its eight 12-byte entries and weather-row water hashes, applies the 11 original look presets and wave override, then restores them when disabled.
- `wind_tick`, 0x174d–0x1b03: patches wind hashes and cloud pointers in the current, next and extra weather rows, preserving original values; also dispatches `g_wxReq` and queues its sound.
- `postfx_tick`, 0x1b03–0x1ca1: consumes `g_fxReq`, calls the effect handlers and queues sound.
- `time_tick`, 0x1ca1–0x2365 and 0x2e7a: tracks game and console local time, sync, direct requests and frozen time. `sceKernelGettimeofday` and the UTC-to-local converter are loader-supplied pointers; conversion is sampled every ten frames.

All six functions have signature `static void name(void)` and are included into `hooks.c`. Preset values and wind hashes were read from the menu ELF at 0x96da0 and 0x96eb0 respectively. Weather parameter and grid structures are named by observed use, not verified engine type names.
