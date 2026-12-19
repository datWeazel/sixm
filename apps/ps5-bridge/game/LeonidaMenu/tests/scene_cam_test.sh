#!/bin/sh
# the camera part of np_scene.inc on a stand-in game that books cameras on the script that runs, as the PS5 does
cd "$(dirname "$0")"; T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
sed -n '/^#define NPSC_/p;/^static NpScene s_sc/p;/^static uint8_t s_scGen/p;/^static int s_scCam/p;/^static void sc_log/p;/^static uint64_t sc_i/p' ../src/np_scene.inc > "$T/top.inc"
sed -n '/---- camera ----/,/---- our player ----/p' ../src/np_scene.inc | sed '$d' > "$T/cam.inc"
gcc -O1 -g -Wall -Wno-unused -fsanitize=address,undefined -I"$T" -I../src scene_cam_test.c -lm -o "$T/t" && "$T/t"
