# OpenLeonidaLoader

Open-source reconstruction of **LeonidaLoader**, the GTA VI PS5 mod menu payload ("Made By AlexZero"), for **PPSA38500 01.002.001**.

The original was released as a closed binary. This repository contains readable C for both the loader and the menu it injects. It rebuilds into a working payload with the same toolchain as the original, and it adds a few features on top.

## Why open source

**Payloads should always be open source.** A payload runs with kernel-level access to your console: it can read and write any process, patch the game, touch your saves and accounts, and phone home. With a closed binary, you have no way to know what it does beyond what its author tells you. With source, anyone can read it, audit it, build it themselves, and check the published binary matches. If you write payloads, please publish the source. If you run them, prefer ones you can read.

This reconstruction was made so the community can see exactly what LeonidaLoader does with your console. The answer, from the full decompilation: the loader connects only to ps5debug on `127.0.0.1:744` to write the menu into the game, hooks the game's pad callback, a UI callback and one native call site, and writes a log to `/data/leonida_loader.log`. The menu runs inside the game process, draws with the game's own UI, and makes no network connections.

## What's in it

The menu (open/close with **L3 + Square**) has these pages: Debug, Teleport, Player Model, Vehicle, World, Misc.
- Teleport to places, secrets, waypoint and objective.
- Player model changer, outfits, wardrobe, body shape.
- Vehicle spawn, paint and customisation.
- World: time, weather, wind/clouds, water, flood, post effects.
- NPC ESP.

### Added in this version
- **Patches from [VI-Patch](https://github.com/ZiZc3/VI-Patch)**, ported in as live menu toggles:
  - **No clothing**: Player menu row, or **D-pad Down + R3** with the menu closed.
  - **Lens & screen** (Misc → Post Effects): No vignette, No dark edges, No depth of field, No lens flare.
- **English text**: the original menu shipped with about 790 Polish strings (model/place/secret categories, suffixes and secret descriptions). They are translated in `tools/translations_en.tsv`; the generator rebuilds the text tables from it.
- **Fixes over the first reconstruction**: Model Changer categories and model swap, and a crash in the UI value slots. Details in `LeonidaMenu/notes/fix_model_change.md`.

## Requirements

- PS5 with a homebrew ELF loader, and **ps5debug(-NG) running on port 744**: the loader uses it to write into the game. It does not use ptrace.
- GTA VI **PPSA38500 01.002.001**. Every game address is for this version only; other versions will crash.
- Send `LeonidaLoader/LeonidaLoader.elf` after the game has loaded into the world. The loader refuses a second install ("menu already loaded"), so restart the game before reloading it.

## Layout

```
LeonidaMenu/src/        menu source. Shared headers: types.h, globals.h, natives.h (direct native-handler calls),
                        offsets.h (every game address, one name each), tables.h + tables/*.c (generated)
LeonidaMenu/notes/      per-module notes (what each function does, game functions identified, uncertainties);
                        verify_*.md, gaps_*.md, gaps2_*.md = fidelity passes; noclothing.md, visual.md = VI-Patch ports
LeonidaLoader/source/   loader
tools/                  gen_tables.py (all const tables from the original ELF, --verify; translations, menu extensions),
                        compare_consts.py / match_funcs.py (original vs rebuild), gamedis.py (+ game/: eboot
                        native-handler index), Ghidra scripts
raw/                    the original LeonidaLoader.elf and its embedded menu image, Ghidra pseudo-C and disassembly
```

## How it works

1. **Loader** (`LeonidaLoader/source/main.c`).
   - Finds the `eboot.bin` pid via sysctl. If the control page already holds `BBSMENL2`, it stops.
   - Resolves sceKernelUsleep, sceKernelGettimeofday and sceKernelConvertUtcToLocaltime in the game.
   - Allocates the menu image, a 16 KiB trampoline page, a 64 KiB scratch area, and a 16 KiB **control page at 0x9200000000**.
   - Copies the menu's PT_LOADs and applies its RELATIVE relocations.
   - Writes the control block (`ControlBlock` in types.h) and patches 5 menu globals. For the visual toggles it also makes the three eboot code pages they patch writable.
   - Hooks:
     - Game fn-ptr slot `0xa7ea780` (pad callback) → `pad_hook`.
     - Slot `0xa6caff0` (OnAcquire) → `acq_hook`, which runs `gfx_tick`.
     - The `call 0x401050` (native lock) in the **PLAYER_PED_ID handler** → trampoline → `script_hook`, once per PLAYER_PED_ID on the script thread.
   - Log: `/data/leonida_loader.log`; last line "menu installed: L3 + Square".
2. **Menu.**
   - `pad_hook`: open/close, navigation, page stack. It queues requests (`g_*Req`).
   - `script_hook`: executes requests on the game thread (teleports, model changes, vehicles, world, ESP, No clothing, visual toggles).
   - `gfx_tick`: drives the game's own Scaleform-style UI objects for header, rows, icons, previews and footer.
   - Game functionality is reached by calling native handlers directly with a hand-built `NativeCtx` (natives.h) or internal eboot functions.

## Building

```sh
brew install llvm@22 lld@22            # the original's toolchain (.comment: Homebrew clang/LLD 22.1.8)

make -C LeonidaMenu                    # or LeonidaMenu/check.sh: full build + undefined-symbol/reloc report
python3 tools/gen_tables.py --verify   # const tables vs the original: byte + relocation identical, translations checked

# loader: needs ps5-payload-sdk, and an llvm-config whose --bindir has clang and ld.lld
# (llvm@22 + lld@22 symlinked into one dir)
make -C LeonidaLoader PS5_PAYLOAD_SDK=/opt/ps5-payload-sdk LLVM_CONFIG=/path/to/llvm-config
# embeds ../LeonidaMenu/LeonidaMenu.elf; MENU_ELF=../raw/LeonidaMenu.elf embeds the original menu instead
```

Paths containing spaces break the loader Makefile; build from a checkout without spaces.

The menu build reproduces the original's single-translation-unit codegen: full LTO, `-O2 -mavx2 -mfma -mbmi -mbmi2`, `-momit-leaf-frame-pointer`, a version script exporting only memset/memcpy, and `-u` for loader-only entry points and write-only globals. The loader's `MENU_SYM_*` offsets are generated from the embedded menu's symbol table, so a rebuilt menu works without editing the loader.

## Fidelity and testing

| Check | Result |
|---|---|
| Rebuilt menu | ET_DYN, entry `menu_entry`, exports memset/memcpy only, all relocations `R_X86_64_RELATIVE`, 0 undefined, 0 warnings |
| Function set | Same 70 functions as the original, plus the added features |
| Code size | Within about 1–2 % of the original overall; per-function differences documented in the gap notes |
| Const tables | Byte-identical to the original (91 tables), apart from the declared translations and menu extensions |
| Review | Every function walked block by block against the original disassembly (`notes/verify_*.md`, `gaps*_*.md`) |
| Console | Tested on a PS5 with 01.002.001: menu, Model Changer across categories, teleport categories, No clothing and the lens toggles |

It is a reconstruction, not the original source: it is not byte-identical code, and features not listed above have had less console testing. Game structure layouts and native semantics are inferred statically.

`tools/gamedis.py` expects the 01.002.001 eboot converted to ELF (`--eboot`), and capstone.

## Credits

- **AlexZero**: original LeonidaLoader.
- **[VI-Patch](https://github.com/ZiZc3/VI-Patch)**: the No clothing and lens/screen patches.
- [ps5-payload-sdk](https://github.com/ps5-payload-dev/sdk), ps5debug-NG.
