#!/bin/sh
set -eu
cd "$(dirname "$0")"
clang=/opt/homebrew/opt/llvm@22/bin/clang
readelf=/opt/homebrew/opt/llvm@22/bin/llvm-readelf
nm=/opt/homebrew/opt/llvm@22/bin/llvm-nm
if [ "$#" -gt 0 ]; then
    tmp=$(mktemp -d "${TMPDIR:-/tmp}/leonida-check.XXXXXXXX")
    trap 'rm -rf "$tmp"' EXIT HUP INT TERM
    n=0
    for source do
        n=$((n + 1))
        "$clang" -Isrc -target x86_64-pc-freebsd12-elf -ffreestanding -fno-builtin -nostdlib -fPIC -O2 -std=gnu17 -mavx2 -mfma -mbmi -mbmi2 -momit-leaf-frame-pointer -Wall -Wextra -c "$source" -o "$tmp/$n.o"
    done
else
    make
    printf '\nUndefined symbols:\n'
    "$nm" --undefined-only LeonidaMenu.elf
    printf '\nELF headers, segments, and relocations:\n'
    "$readelf" -h -l -r LeonidaMenu.elf
fi
