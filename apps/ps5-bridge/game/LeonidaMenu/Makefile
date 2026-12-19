# Homebrew clang/LLD 22.1.8 = the toolchain recorded in the original's .comment (brew install llvm@22 lld@22).
CLANG := /opt/homebrew/opt/llvm@22/bin/clang
LD := /opt/homebrew/opt/lld@22/bin/ld.lld
# The original is one translation unit (every function local, cross-module inlining, definition-order layout).
# ThinLTO-free full LTO plus the version script (local: *) reproduces that: everything is internalised and inlined
# across modules. Entry points reached only by the loader (by symbol offset) are kept alive with -u; the loader-
# written globals are listed too so LTO cannot constant-fold their zero initialisers. teleport_tick/gfx_tick are
# out of line in the original (single callers: script_hook 0x467, acq_hook 0xc5f5); -u keeps them that way.
CFLAGS := -Isrc -target x86_64-pc-freebsd12-elf -ffreestanding -fno-builtin -nostdlib -fPIC -O2 -std=gnu17 -mavx2 -mfma -mbmi -mbmi2 -momit-leaf-frame-pointer -flto -Wall -Wextra
KEEP := script_hook pad_hook acq_hook teleport_tick gfx_tick g_orig g_args g_fnGettimeofday g_fnUtcToLocal g_acq_orig
# Globals the code only writes (debug event ring, hook log, …): the original is a non-LTO TU where external-linkage
# globals cannot be dropped, so their stores stay. Under LTO they would be internalised and the stores deleted.
KEEP += g_evt g_hookLog g_dbgOn g_padTsc g_dbgSig g_dbgX g_dbgW g_dbgY g_dbgThrW g_dbgThrR g_animOn g_iconsOn \
	g_vsDist g_fakeFrames g_fakePad
LDFLAGS := -shared -Bsymbolic --no-undefined -z max-page-size=0x4000 --build-id=none -e menu_entry -T menu.ld $(addprefix -u ,$(KEEP))
# M15b52: local co-op (Duo player 2) is compiled out by default for the FasterMP build; make DUO_LOCAL_COOP=1 brings it back.
DUO_LOCAL_COOP ?= 0
CFLAGS += -DDUO_LOCAL_COOP=$(DUO_LOCAL_COOP)
# M15b75: the Leonida menu (its pages, names, pictures, cheats) is left out; make DUO_MENU=1 brings it back.
DUO_MENU ?= 0
CFLAGS += -DDUO_MENU=$(DUO_MENU)
SOURCES := $(wildcard src/*.c src/tables/*.c)
OBJECTS := $(patsubst src/%.c,build/%.o,$(SOURCES))

# M15b40: duo.c (the local player-2 code: once-a-frame logic, no tight loops) is built for size: -Os frees ~66 KB of the
# 0x118000 image (LTO had inlined it to 159 KB). -fno-strict-aliasing keeps its pointer casts (uint32 arrays read as
# uint64/float) meaning what they did whatever gets inlined where. netplay.c and the rest stay at -O2 (-Os on the other
# files made the image bigger under LTO).
build/duo.o: CFLAGS += -Os -fno-strict-aliasing
# M15b52: back to -Os (b51 used -Oz). Without local co-op: -Os end 0xfd964 (image 0x100000), -Oz end 0xfa4a4 (0xfc000).

.PHONY: all clean
all: LeonidaMenu.elf
LeonidaMenu.elf: $(OBJECTS) menu.ld Makefile
	$(LD) $(LDFLAGS) -o $@ $(OBJECTS)
build/%.o: src/%.c Makefile
	@mkdir -p $(dir $@)
	$(CLANG) $(CFLAGS) -MMD -MP -c $< -o $@
clean:
	rm -rf build LeonidaMenu.elf
-include $(OBJECTS:.o=.d)
