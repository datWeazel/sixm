#ifndef LEONIDA_VISUAL_SITES_H
#define LEONIDA_VISUAL_SITES_H

#include <stdint.h>

/*
 * The VI-Patch (PPSA38500.xml, GTA VI 01.002.001) post-effect patches this menu
 * offers as live toggles.  The eboot bytes themselves live in visual.c; this
 * header is the single source of truth for *where* they are, shared by the menu
 * (src/visual.c) and the loader (LeonidaLoader/source/main.c), which makes the
 * containing pages writable before the menu starts.
 *
 * `offset` is the eboot image offset (vaddr = runtime - 0x400000, the value VI-Patch calls the
 * RVA); the game runtime address is g_args->game_base + offset (game_base == 0x400000, no ASLR).
 */

enum {
	VIS_NO_VIGNETTE,
	VIS_NO_DARK_EDGES,
	VIS_NO_DEPTH_OF_FIELD,
	VIS_NO_LENS_FLARE,
	VIS_PATCH_COUNT
};

/* How the site's bytes may be replaced while the game keeps running.  See visual.c for the
   ordering each plan uses; the rule everywhere is that a half-written site still decodes to a
   coherent instruction (the branch opcode/word is written last, or parked first). */
enum {
	VIS_PLAN_JCC_LO,     /* 6-byte `jne rel32` -> `jmp rel32` + nop, opcode pair straddles a word */
	VIS_PLAN_JCC_HI,     /* same, but opcode pair + rel low byte fit one aligned 8-byte word */
	VIS_PLAN_DESC,       /* rip-relative disp32: rewrite its bytes from the highest address down */
	VIS_PLAN_BYTE,       /* one byte */
	VIS_PLAN_FLARE,      /* 23-byte block: park a rel8 jump at the entry, rewrite the dead body */
	VIS_PLAN_IMM32,      /* 4-byte immediate whose address is 4-byte aligned: one store */
	VIS_PLAN_IMM32_LO,   /* 4-byte immediate at offset 2 of its word: two 2-byte halves */
};

typedef struct VisualSite {
	uint32_t offset; /* eboot vaddr of the first patched byte */
	uint8_t size;    /* bytes covered by the patch */
	uint8_t patch;   /* VIS_* */
	uint8_t plan;    /* VIS_PLAN_* */
} VisualSite;

#define VISUAL_SITE_COUNT 11
#define VISUAL_PAGE_SIZE 0x4000u /* every site lives in one of the eboot's 16 KiB text pages */

/* ControlBlock.visual_magic: written by the loader once the pages holding visual_sites[] are
   writable.  The menu does not touch game text (and does not crash) while it is absent. */
#define LEONIDA_VISUAL_MAGIC UINT32_C(0x56495331) /* "VIS1" */

static const VisualSite visual_sites[VISUAL_SITE_COUNT] = {
	{0x00a722af, 6, VIS_NO_VIGNETTE, VIS_PLAN_JCC_LO},
	{0x00a724cd, 6, VIS_NO_VIGNETTE, VIS_PLAN_JCC_HI},
	{0x064b7466, 8, VIS_NO_DARK_EDGES, VIS_PLAN_DESC},
	{0x064b7481, 8, VIS_NO_DARK_EDGES, VIS_PLAN_DESC},
	{0x064b748f, 9, VIS_NO_DARK_EDGES, VIS_PLAN_DESC},
	{0x064b754b, 8, VIS_NO_DARK_EDGES, VIS_PLAN_DESC},
	{0x064b7559, 9, VIS_NO_DARK_EDGES, VIS_PLAN_DESC},
	{0x040252bb, 1, VIS_NO_DEPTH_OF_FIELD, VIS_PLAN_BYTE},
	{0x00a727e9, 23, VIS_NO_LENS_FLARE, VIS_PLAN_FLARE},
	{0x00a72ff4, 4, VIS_NO_LENS_FLARE, VIS_PLAN_IMM32},
	{0x00a7300e, 4, VIS_NO_LENS_FLARE, VIS_PLAN_IMM32_LO},
};
_Static_assert(sizeof visual_sites / sizeof visual_sites[0] == VISUAL_SITE_COUNT, "site count");

#endif
