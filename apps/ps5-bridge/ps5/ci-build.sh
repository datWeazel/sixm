#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# CI (Ubuntu): installs what the PS5 payload build needs, then builds the bridge for the PS5.
#   apps/ps5-bridge/ps5/ci-build.sh <out folder>
# Writes <out>/sixm-bridge-ps5.elf and its sha256. Nothing is baked in: the bridge reads
# /data/sixm-bridge/args.txt on the console.
# One ELF: the game side (apps/ps5-bridge/game, Leonida Duo) is built first and goes inside the bridge,
# which sends it to the console's ELF loader at start. <out>/LeonidaLoader.elf is kept too, for players who
# load it by hand with --no-inject.
set -euo pipefail
OUT="$(mkdir -p "$1" && cd "$1" && pwd)"
D="$(cd "$(dirname "$0")/.." && pwd)"
# ps5-payload-sdk v0.50 (GPL-3.0), pinned by its published sha256.
SDK_URL=https://github.com/ps5-payload-dev/sdk/releases/download/v0.50/ps5-payload-sdk.zip
SDK_SHA=2993a69e52fea04a32bf1753318fc60b3f918ab635bdf946870e7d1849557bb2
# The nightly the bridge is built with (-Z build-std); raise it on purpose, not by accident.
NIGHTLY=nightly-2026-12-15
sudo apt-get update -q
sudo apt-get install -y -q llvm-18 clang-18 lld-18 unzip
W="$(mktemp -d)"
curl -fsSL -o "$W/sdk.zip" "$SDK_URL"
echo "$SDK_SHA  $W/sdk.zip" | sha256sum -c -
unzip -q "$W/sdk.zip" -d "$W"
SDK="$(dirname "$(find "$W" -path '*/bin/prospero-clang' -print -quit)")/.."
SDK="$(cd "$SDK" && pwd)"
rustup toolchain install "$NIGHTLY" --profile minimal --component rust-src
# The game side: the menu image (freestanding, LLVM 18 here), then the loader that carries it.
G="$D/game"
make -C "$G/LeonidaMenu" CLANG=/usr/lib/llvm-18/bin/clang LD=/usr/lib/llvm-18/bin/ld.lld
PATH="/usr/lib/llvm-18/bin:$PATH" make -C "$G/LeonidaLoader" PS5_PAYLOAD_SDK="$SDK" LLVM_CONFIG=/usr/lib/llvm-18/bin/llvm-config
export SIXM_GAME_SIDE_ELF="$G/LeonidaLoader/LeonidaLoader.elf"
cp "$SIXM_GAME_SIDE_ELF" "$OUT/LeonidaLoader.elf"
PS5_FEATURES=ps5-voice,game-side PS5_NIGHTLY="$NIGHTLY" PS5_PAYLOAD_SDK="$SDK" LLVM_DIR=/usr/lib/llvm-18 bash "$D/ps5/build-bridge-ps5.sh"
E="${CARGO_TARGET_DIR:-$D/../../target}/x86_64-sie-ps5-std/release/sixm-ps5-bridge"
cp "$E" "$OUT/sixm-bridge-ps5.elf"
(cd "$OUT" && sha256sum sixm-bridge-ps5.elf > sixm-bridge-ps5.elf.sha256 && cat sixm-bridge-ps5.elf.sha256)
(cd "$OUT" && sha256sum LeonidaLoader.elf)
