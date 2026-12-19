/* M15b26: crash trace and switches, shared by the game side (netplay.c) and the loader (main.c).
 *
 * M15b26b: the block has its own 16 KiB page, allocated by the loader before the image; its address is in Duo's control
 * block (0x9200003800 + 0x48). (M15b26 put it at the top of the menu's scratch, which was cleared under it.) The loader
 * fills the header and switches at install; Duo then writes:
 *  - a step ring: what net play was doing (spawn, revive, weapon, shot, vehicle...), one entry per event;
 *  - a native ring: every game call net play makes, written before the call; `busy` is the entry in progress.
 * The loader checks `frame` every 50 ms. If it stops moving (a crashed game freezes before it's killed), it reads both
 * rings and writes /data/leonida_duo/crash-trace.txt. Same when the game is gone. */
#ifndef NP_TRACE_H
#define NP_TRACE_H
#include <stdint.h>

#define NPT_OFF 0xF000u
#define NPT_MAGIC 0x32435254u /* "TRC2" */
#define NPT_STEPS 64
#define NPT_NATS 64

/* switches: /data/leonida_duo/switches.txt, one word per line; defaults = M15b25 */
#define NPS_SHOTS 0x01u      /* "shots": replay other players' shots (real guns only) */
#define NPS_NO_CARS 0x02u    /* "no_cars": don't spawn other players' cars */
#define NPS_NO_WEAPONS 0x04u /* "no_weapons": characters get no weapons */
#define NPS_NO_MARKERS 0x08u /* "no_markers": no map markers */
#define NPS_NO_TRACE 0x10u   /* "no_trace": don't trace game calls (steps are still traced) */
#define NPS_OLD_MOVE 0x20u   /* "old_move": M15b28 movement (stepped speed, no per-frame move blend) */
#define NPS_TURN_FAR 0x40u   /* M15b39 "turn_far": run/sprint turns as M15b37 (far straight-ahead go-straight, renewed on 10/25 deg) */
#define NPS_TURN_STRAIGHT 0x200u /* M15b39 "turn_straight": run/sprint turns as M15b38 (go-straight along the curve every 15 frames) */
#define NPS_B34_MOVE 0x80u   /* M15b35 "b34_move": M15b34 movement (go-any-means every 8 frames) */
#define NPS_NO_SERVER_FX 0x400u /* M15b43m "no_server_fx": ignore server skin/teleport */
#define NPS_OUTFIT 0x4000u      /* M15b41 "outfit_probe": (test aid) our own outfit on each same-model puppet without a LOOK */
#define NPS_LOOKS 0x800u        /* M15b46 "looks": other players' outfits (bridge LOOK, type 15) */
#define NPS_OUTFIT_ANY 0x1000u  /* M15b41 "outfit_any": also puppets whose model differs (ours / the look's) */
#define NPS_LOOK_FRESH 0x2000u  /* M15b46 "look_fresh": a look from an empty outfit */
/* M15b50-pnut: ports from PNUT's The Block bundle (2026-12-17), each OFF unless its switches.txt word is there */
#define NPS_PNUT_HITS 0x8000u    /* "pnut_hits": relayed hits on us: 27-byte DAMAGE accepted, capped per hit and per frame */
#define NPS_PNUT_WORLD 0x10000u  /* "pnut_world": server time/weather/traffic (CMD 7) set on this game */
#define NPS_PNUT_TAGS 0x20000u   /* "pnut_tags": name plates with health over other players */
#define NPS_PNUT_CARS 0x40000u   /* "pnut_cars": cars a server script makes for us (CMD 5/6) */
#define NPS_PNUT_SWINGS 0x80000u /* "pnut_swings": their punches played on puppets (CMD 8); ours told to the bridge (type 16) */
#define NPS_PNUT_GUNS 0x100000u  /* "pnut_guns": our bullets as hits on puppets (ray test, SXB1 HIT kind 1) */
#define NPS_PNUT_DENSITY 0x200000u /* "pnut_density": with pnut_world, the server's traffic/people amounts too (natives unverified) */
#define NPS_PANEL_TEXT 0x400000u  /* XEL port "panel_text": the panels as text of the HUD movie */
#define NPS_XEL_FX 0x1000000u      /* XEL port "xel_fx": scripts' map marks, ground markers, seats, weapon removal (CMD 57-60) */
#define NPS_XEL_ANIM 0x4000000u    /* XEL port "xel_anim": scripts' clips on our own player (CMD 62) */
#define NPS_XEL_HEALTH 0x10000000u /* XEL port "xel_health": a script sets our player's health, revives, keeps them down (CMD 61) */
#define NPS_XEL_SCENE 0x8000000u   /* XEL port "xel_scene": a script's camera, placed people, our player hidden or turned (CMD 63, 64) */
#define NPS_MARK_NAMES 0x2000000u  /* XEL port "mark_names": with xel_fx, names on those map marks */
#define NPS_NO_XEL 0x20000000u     /* XEL port "no_xel": never anything of XEL's, also not when the bridge asks (CMD 66) */
#define NPS_XEL_WEAPON 0x40000000u /* XEL port, no word: a script's weapons alone (CMD 60, 67), with xel_fx or by CMD 66 */
#define NPS_ANY_MEANS 0x100u /* M15b35 "any_means": the M15b35 walker, but with TASK_GO_TO_COORD_ANY_MEANS instead of go-straight */

typedef struct NpTraceStep {
	uint32_t frame;
	uint16_t step, peer;
	uint32_t a, b;
} NpTraceStep; /* 16 bytes */

typedef struct NpTraceNat {
	uint32_t frame, fn; /* fn: the native handler's offset in the game */
	uint16_t peer, n;
	uint32_t a2, a4; /* low halves of args[2] and args[4] (often the weapon, model or position) */
	uint32_t done;
} NpTraceNat; /* 24 bytes */

typedef struct NpTraceHdr {
	uint32_t magic, frame, sw, maxPuppets;
	uint32_t steps, nats, busy, peer; /* write counts; busy = nats count + 1 while a call runs, else 0 */
	uint32_t paused, reserved[7];
} NpTraceHdr; /* 64 bytes */

typedef struct NpTrace {
	NpTraceHdr h;
	NpTraceStep step[NPT_STEPS];
	NpTraceNat nat[NPT_NATS];
} NpTrace; /* 64 + 1024 + 1536 = 2624 bytes */
_Static_assert(sizeof(NpTraceStep) == 16 && sizeof(NpTraceNat) == 24 && sizeof(NpTraceHdr) == 64, "trace layout");
_Static_assert(sizeof(NpTrace) == 2624 && sizeof(NpTrace) <= 0x4000, "trace fits in its page");

/* M15b66: the crash catcher (np_crash.inc), in the same page above the rings. The loader fills the three functions; the
 * game's faulting thread fills the rest, then waits 1.5 s so the loader can save it, and lets the crash happen. */
#define NPC_OFF 0x1000u
#define NPC_MAGIC 0x48535243u /* "CRSH" */
typedef struct NpCrash {
	uint64_t install, remove, usleep; /* libkernel: sceKernelInstallExceptionHandler, ...Remove..., sceKernelUsleep */
	uint32_t magic, claimed, sig, stackLen;
	uint64_t info[10];   /* siginfo_t */
	uint64_t uc[128];    /* ucontext_t */
	uint64_t stack[1024];
} NpCrash;
_Static_assert(NPC_OFF + sizeof(NpCrash) <= 0x4000, "crash block fits in the trace page");

enum {
	NPT_NONE,
	NPT_JOIN, NPT_LEAVE, NPT_TIMEOUT, NPT_BRIDGE_LOST,
	NPT_SPAWN_REQ, NPT_SPAWN_OK, NPT_UNPARK, NPT_PARK, NPT_RELEASE, NPT_REMOVE,
	NPT_WEAPON_GIVE, NPT_WEAPON_SET, NPT_WEAPON_REFUSED, NPT_SHOT,
	NPT_VEH_REQ, NPT_VEH_OK, NPT_VEH_DELETE, NPT_SEAT, NPT_UNSEAT,
	NPT_DIE, NPT_BACK, NPT_JUMP, NPT_PLACE, NPT_HIT_IN, NPT_HIT_OUT,
	NPT_MARKER_ADD, NPT_MARKER_REMOVE, NPT_PAUSE, NPT_RESUME,
	NPT_VEH_GONE, NPT_FX_SKIN, NPT_FX_TP, NPT_OUTFIT,
	NPT_COUNT
};

#ifdef NPT_NAMES
static const char* const kNptStep[NPT_COUNT] = {
	"-",
	"join", "leave", "no news 5 s", "bridge lost",
	"spawn requested", "spawned", "revived (parked one)", "parked", "released to game", "removed",
	"weapon given", "weapon set", "weapon refused", "shot",
	"car requested", "car spawned", "car deleted", "seated", "unseated",
	"died", "back alive", "jump/climb", "placed (snap)", "hit in", "hit out",
	"marker added", "marker removed", "paused", "resumed",
	"car gone (the game removed it)", "server skin", "server teleport", "outfit/look",
};
#endif
#endif
