ifndef PS5_PAYLOAD_SDK
$(error PS5_PAYLOAD_SDK is undefined)
endif
include $(PS5_PAYLOAD_SDK)/toolchain/prospero.mk
# The SDK wrappers need an llvm-config whose --bindir holds clang AND ld.lld
# (on macOS: llvm@22 + lld@22 symlinked into one dir; pass LLVM_CONFIG=<that dir>/llvm-config).

# Menu image to embed: the rebuilt menu (build LeonidaMenu first) by default, or
# MENU_ELF=../raw/LeonidaMenu.elf for the original image.
MENU_ELF ?= ../LeonidaMenu/LeonidaMenu.elf

# The visual-patch site table is shared with the menu (LeonidaMenu/src/visual_sites.h); the loader
# unlocks the pages it names.  Out-of-tree builds pass LEONIDA_SRC=<checkout>/LeonidaMenu/src.
LEONIDA_SRC ?= ../LeonidaMenu/src

CFLAGS := -std=gnu17 -O2 -Wall -Ibuild -I"$(LEONIDA_SRC)"

all: LeonidaLoader.elf

# MENU_SYM_<name> offsets of the menu symbols the loader patches/hooks.  The original loader has
# them as constants (0xcc130, 0x10170, ...); they are the menu ELF's symbol values.  Generated here
# rather than by a helper script so an out-of-tree build (Makefile + source/ + menu.elf only) works.
MENU_SYMS := g_orig g_args g_fnGettimeofday g_fnUtcToLocal g_acq_orig pad_hook acq_hook script_hook

build/menu_syms.h: $(MENU_ELF)
	@mkdir -p build
	@{ echo "/* generated from $(MENU_ELF) */"; echo "#pragma once"; \
	   for s in $(MENU_SYMS); do \
	       v=`$(NM) $(MENU_ELF) | awk -v s=$$s '$$3 == s { print $$1 }'`; \
	       [ -n "$$v" ] || { echo "missing symbol $$s in $(MENU_ELF)" >&2; exit 1; }; \
	       echo "#define MENU_SYM_$$s 0x$${v}ul"; \
	   done; } > $@

LeonidaLoader.elf: source/main.c source/menu_blob.S build/menu_syms.h $(MENU_ELF)
	$(CC) $(CFLAGS) -DMENU_ELF='"$(abspath $(MENU_ELF))"' -o $@ source/main.c source/menu_blob.S -lkernel_sys

clean:
	rm -rf build LeonidaLoader.elf

.PHONY: all clean
