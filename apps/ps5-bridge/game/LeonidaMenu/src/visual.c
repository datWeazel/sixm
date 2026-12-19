#include "visual.h"

#include "globals.h"
#include "runtime.h"
#include "visual_sites.h"

/*
 * The four VI-Patch (PPSA38500.xml, GTA VI 01.002.001) post-effect patches, as live toggles.
 * notes/visual.md has the disassembly of every site; this file only owns the bytes and the
 * write ordering.
 *
 * The sites are code (or code immediates) in the eboot's read-only text; the loader unlocks the
 * three 16 KiB pages holding them (dbg_protect, prot 7) and then sets ControlBlock.visual_magic.
 * A toggle in a loader that did not unlock them only plays the denied sound - nothing is written.
 */

#define VIS_SOUND_DENIED UINT32_C(0xc9206cac)

/* ---- original bytes (eboot 01.002.001, read at the site) -------------------------------- */

/* `jne 0xe72358` / `jne 0xe72603`: the SPOTMETER aiming and fast-vignette blocks. */
static const uint8_t vis_orig_vignette_a[6] = {0x0f, 0x85, 0xa3, 0x00, 0x00, 0x00};
static const uint8_t vis_orig_vignette_b[6] = {0x0f, 0x85, 0x30, 0x01, 0x00, 0x00};

/* vmovups/vmovss/vshufps reading the dynamic gradient strengths out of the post-FX state. */
static const uint8_t vis_orig_dark_a[8] = {0xc5, 0xf8, 0x10, 0x05, 0xfe, 0x2b, 0x2e, 0x07};
static const uint8_t vis_orig_dark_b[8] = {0xc5, 0xfa, 0x10, 0x05, 0xff, 0x2b, 0x2e, 0x07};
static const uint8_t vis_orig_dark_c[9] = {0xc5, 0xf8, 0xc6, 0x05, 0xf4, 0x2b, 0x2e, 0x07, 0x4c};
static const uint8_t vis_orig_dark_d[8] = {0xc5, 0xfa, 0x10, 0x05, 0x8d, 0x2b, 0x2e, 0x07};
static const uint8_t vis_orig_dark_e[9] = {0xc5, 0xf8, 0xc6, 0x05, 0x82, 0x2b, 0x2e, 0x07, 0x4c};

/* `movabs rax, 0x200000002`: the 0x200000000 form zeroes the dword at [rdi+0xa4]. */
static const uint8_t vis_orig_dof[1] = {0x02};

/* vmovss xmm0,[r14+0x1f4]; vxorps; vucomiss; ja 0xe72fec. */
static const uint8_t vis_orig_flare_a[23] = {0xc4, 0xc1, 0x7a, 0x10, 0x86, 0xf4, 0x01, 0x00, 0x00, 0xc5, 0xf0, 0x57,
                                             0xc9, 0xc5, 0xf8, 0x2e, 0xc1, 0x0f, 0x87, 0xec, 0x07, 0x00, 0x00};
/* `mov eax, 0x4b925e2c` / `cmp dword [...], 0x4b925e2c`: the effect hash inside that block. */
static const uint8_t vis_orig_flare_b[4] = {0x2c, 0x5e, 0x92, 0x4b};
static const uint8_t vis_orig_flare_c[4] = {0x2c, 0x5e, 0x92, 0x4b};

/* ---- patched bytes (VI-Patch) ------------------------------------------------------------ */

static const uint8_t vis_patch_vignette_a[6] = {0xe9, 0xa4, 0x00, 0x00, 0x00, 0x90};
static const uint8_t vis_patch_vignette_b[6] = {0xe9, 0x31, 0x01, 0x00, 0x00, 0x90};

/* Dotted quad 1.0 (0x0a07eb50) and a zero vector (0x0a096be0) in .rodata replace the live values. */
static const uint8_t vis_patch_dark_a[8] = {0xc5, 0xf8, 0x10, 0x05, 0xe2, 0x76, 0x7c, 0x03};
static const uint8_t vis_patch_dark_b[8] = {0xc5, 0xfa, 0x10, 0x05, 0x57, 0xf7, 0x7d, 0x03};
static const uint8_t vis_patch_dark_c[9] = {0xc5, 0xf8, 0xc6, 0x05, 0x48, 0xf7, 0x7d, 0x03, 0x4c};
static const uint8_t vis_patch_dark_d[8] = {0xc5, 0xfa, 0x10, 0x05, 0x8d, 0xf6, 0x7d, 0x03};
static const uint8_t vis_patch_dark_e[9] = {0xc5, 0xf8, 0xc6, 0x05, 0x7e, 0xf6, 0x7d, 0x03, 0x4c};

static const uint8_t vis_patch_dof[1] = {0x00};

/* `vmovss xmm0,[0x0a2ccb69]` (the byte after a 1.0f, i.e. ~0); `jmp 0xe72fec`; 9 nops. */
static const uint8_t vis_patch_flare_a[23] = {0xc5, 0xfa, 0x10, 0x05, 0x77, 0xa3, 0x45, 0x09, 0xe9, 0xf6, 0x07, 0x00,
                                              0x00, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90};
/* joaat("PhotoMode_LensFlaresMin") = 0x17e9ad94. */
static const uint8_t vis_patch_flare_b[4] = {0x94, 0xad, 0xe9, 0x17};
static const uint8_t vis_patch_flare_c[4] = {0x94, 0xad, 0xe9, 0x17};

/* Same order as visual_sites[] (visual_sites.h). */
typedef struct VisBytes {
	const uint8_t* original;
	const uint8_t* patched;
} VisBytes;

static const VisBytes vis_bytes[VISUAL_SITE_COUNT] = {
    {vis_orig_vignette_a, vis_patch_vignette_a}, /* 0x00a722af (runtime 0x00e722af) */
    {vis_orig_vignette_b, vis_patch_vignette_b}, /* 0x00a724cd (runtime 0x00e724cd) */
    {vis_orig_dark_a, vis_patch_dark_a},         /* 0x064b7466 (runtime 0x068b7466) */
    {vis_orig_dark_b, vis_patch_dark_b},         /* 0x064b7481 (runtime 0x068b7481) */
    {vis_orig_dark_c, vis_patch_dark_c},         /* 0x064b748f (runtime 0x068b748f) */
    {vis_orig_dark_d, vis_patch_dark_d},         /* 0x064b754b (runtime 0x068b754b) */
    {vis_orig_dark_e, vis_patch_dark_e},         /* 0x064b7559 (runtime 0x068b7559) */
    {vis_orig_dof, vis_patch_dof},               /* 0x040252bb (runtime 0x044252bb) */
    {vis_orig_flare_a, vis_patch_flare_a},       /* 0x00a727e9 (runtime 0x00e727e9) */
    {vis_orig_flare_b, vis_patch_flare_b},       /* 0x00a72ff4 (runtime 0x00e72ff4) */
    {vis_orig_flare_c, vis_patch_flare_c},       /* 0x00a7300e (runtime 0x00e7300e) */
};

/* The menu rows' int values (kPostFx, see tools/gen_tables.py EXTENSIONS). */
static int32_t* const vis_value[VIS_PATCH_COUNT] = {&g_visVignette, &g_visDarkEdges, &g_visDof, &g_visLensFlare};

/* ---- writers ---------------------------------------------------------------------------- */

static inline uint8_t* vis_mem(uint32_t offset)
{
	return (uint8_t*)(uintptr_t)(g_args->game_base + offset);
}

/* Replace the three bytes at site[0..2] with one aligned 8-byte store (the surrounding bytes are
 * read back unchanged).  Only used where the site's first three bytes lie in one word. */
static void vis_word3(uint8_t* site, const uint8_t* to)
{
	unsigned shift = (unsigned)((uintptr_t)site & 7) * 8;
	if (shift > 40) {
		/* The three bytes no longer fit one word (impossible with a page-aligned game_base);
		   write them individually rather than silently dropping the third. */
		for (unsigned i = 3; i-- > 0;) site[i] = to[i];
		return;
	}
	volatile uint64_t* word = (volatile uint64_t*)((uintptr_t)site & ~(uintptr_t)7);
	uint64_t value = (uint64_t)(to[0] | to[1] << 8 | to[2] << 16) << shift;
	*word = (*word & ~(UINT64_C(0xffffff) << shift)) | value;
}

/* Two adjacent site bytes in one store.  The addresses are odd (the opcode pair straddles a word
 * boundary), so this is not architecturally atomic; both bytes are in the same cache line. */
static void vis_pair(uint8_t* site, const uint8_t* to)
{
	*(volatile uint16_t*)site = (uint16_t)(to[0] | to[1] << 8);
}

/*
 * `jne rel32` (6 bytes) -> `jmp rel32` (5 bytes) + nop.  In the jne encoding the displacement is
 * site[2..5]; the jmp reuses site[1] as its low byte and keeps site[3..5].  `park` is the byte
 * that turns the site into a coherent forward `jne` (rel 0 / rel 0x30) while the opcode group is
 * swapped; `wide` selects the aligned word store for the three-byte group.
 */
static void vis_jcc(uint8_t* site, const uint8_t* to, int on, unsigned park, int wide)
{
	if (on) {
		site[park] = to[park];
		if (wide)
			vis_word3(site, to);
		else
			vis_pair(site, to);
		site[5] = to[5];
	} else {
		site[5] = to[5];
		if (wide)
			vis_word3(site, to);
		else
			vis_pair(site, to);
		site[park] = to[park];
	}
}

/* Rewrite a rip-relative displacement from its highest byte down: every intermediate state is a
 * valid instruction whose target is still mapped (see notes/visual.md). */
static void vis_disp(uint8_t* site, const uint8_t* to, unsigned size)
{
	for (unsigned i = size; i-- > 0;)
		if (site[i] != to[i]) site[i] = to[i];
}

/*
 * 23-byte block.  `jmp short +0x15` over it is the original fall-through path, installed with one
 * 2-byte store; the body is then dead and can be rewritten in any order; the final 2-byte store
 * drops in the new first instruction (vmovss from the constant / the original vmovss).
 */
static void vis_flare(uint8_t* site, const uint8_t* to)
{
	*(volatile uint16_t*)site = UINT16_C(0x15eb);
	for (unsigned i = 2; i < 23; ++i) site[i] = to[i];
	*(volatile uint16_t*)site = (uint16_t)(to[0] | to[1] << 8);
}

static void vis_apply(const VisualSite* site, const VisBytes* bytes, int on)
{
	uint8_t* mem = vis_mem(site->offset);
	const uint8_t* to = on ? bytes->patched : bytes->original;
	switch (site->plan) {
	case VIS_PLAN_JCC_LO: vis_jcc(mem, to, on, 2, 0); break;
	case VIS_PLAN_JCC_HI: vis_jcc(mem, to, on, 3, 1); break;
	case VIS_PLAN_DESC: vis_disp(mem, to, site->size); break;
	case VIS_PLAN_BYTE: *mem = *to; break;
	case VIS_PLAN_FLARE: vis_flare(mem, to); break;
	case VIS_PLAN_IMM32:
		*(volatile uint32_t*)mem = (uint32_t)(to[0] | to[1] << 8 | to[2] << 16 | (uint32_t)to[3] << 24);
		break;
	case VIS_PLAN_IMM32_LO:
		*(volatile uint16_t*)(mem + 2) = (uint16_t)(to[2] | to[3] << 8);
		*(volatile uint16_t*)mem = (uint16_t)(to[0] | to[1] << 8);
		break;
	}
}

/* 1 when every site of the patch holds its patched bytes, 0 when they all hold the original ones,
 * -1 when they hold anything else (a different game build, or something else patched them): the
 * menu then leaves the code alone instead of writing our bytes into unknown code. */
static int vis_state(int patch)
{
	int seen_patched = 0, seen_original = 0;
	for (int i = 0; i < VISUAL_SITE_COUNT; ++i) {
		const VisualSite* site = &visual_sites[i];
		if (site->patch != patch) continue;
		const uint8_t* mem = vis_mem(site->offset);
		int patched = 1, original = 1;
		for (unsigned b = 0; b < site->size; ++b) {
			if (mem[b] != vis_bytes[i].patched[b]) patched = 0;
			if (mem[b] != vis_bytes[i].original[b]) original = 0;
		}
		if (!patched && !original) return -1;
		if (patched)
			seen_patched = 1;
		else
			seen_original = 1;
	}
	if (seen_patched && seen_original) return -1;
	return seen_patched;
}

/* inlined into script_hook */
void visual_tick(void)
{
	static int32_t applied[VIS_PATCH_COUNT];
	static int ready;
	if (!g_args) return;
	if (!ready) {
		ready = 1;
		for (int patch = 0; patch < VIS_PATCH_COUNT; ++patch) {
			int state = vis_state(patch);
			applied[patch] = state > 0;
			*vis_value[patch] = applied[patch];
		}
	}
	for (int patch = 0; patch < VIS_PATCH_COUNT; ++patch) {
		int32_t want = *vis_value[patch] != 0;
		if (want == applied[patch]) continue;
		if (g_args->visual_magic != LEONIDA_VISUAL_MAGIC || vis_state(patch) != applied[patch]) {
			*vis_value[patch] = applied[patch];
			sound_hash(VIS_SOUND_DENIED);
			continue;
		}
		for (int i = 0; i < VISUAL_SITE_COUNT; ++i)
			if (visual_sites[i].patch == patch) vis_apply(&visual_sites[i], &vis_bytes[i], want);
		applied[patch] = want;
	}
}
