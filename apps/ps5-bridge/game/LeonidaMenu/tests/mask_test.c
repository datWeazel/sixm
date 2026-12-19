/* cc -Wall -Wextra -Werror -I../src mask_test.c -o /tmp/mask_test && /tmp/mask_test */
#undef NDEBUG
#include <assert.h>
#include <stdio.h>
#include "np_mask.h"
NpMask g_npMask;

static void cmd(uint8_t* b, uint32_t block, uint32_t hide)
{
	__builtin_memcpy(b, "SXB1\x09\x35", 6);
	__builtin_memcpy(b + 6, &block, 4);
	__builtin_memcpy(b + 10, &hide, 4);
}

int main(void)
{
	uint8_t b[14];
	const uint64_t t = 1700000000000000ull;
	NpMask m = {0, 0};
	/* decode: both words; the bridge's test has the same bytes */
	cmd(b, 0x0200, 0x0010);
	assert(b[5] == 53 && b[7] == 2 && b[10] == 0x10);
	assert(npm_take(&m, b, 14, t) && npm_live(&m, t) == 0x210);
	assert(!npm_take(&m, b, 13, t) && !npm_take(&m, b, 15, t) && npm_live(&m, t) == 0x210);
	/* 2 s */
	assert(npm_live(&m, t + 1999999) == 0x210 && npm_live(&m, t + 2000000) == 0);
	assert(npm_take(&m, b, 14, t + 1900000) && npm_live(&m, t + 3800000) == 0x210); /* a refresh keeps it */
	assert(npm_live(&m, t) == 0);          /* clock set back */
	assert(npm_live(&m, 0) == 0);          /* clock gone */
	cmd(b, 0, 0);
	assert(npm_take(&m, b, 14, t) && npm_live(&m, t) == 0); /* the bridge lets go */
	cmd(b, ~0u, ~0u);
	assert(npm_take(&m, b, 14, 0) && npm_live(&m, 0) == 0 && npm_live(&m, 5) == 0); /* no clock: never held */
	/* Options, Create, PS and touchpad stay, whatever comes; so do the sticks */
	assert(npm_take(&m, b, 14, t) && npm_live(&m, t) == 0xfff6);
	uint32_t pad[3] = {0xffffffffu, 0x12345678u, 0xaabbccddu};
	npm_apply(pad, 0xffffffffu);
	assert(pad[0] == 0xffff0009u && (pad[0] & 0x110008u) == 0x110008u);
	assert(pad[1] == 0x12345678u && pad[2] == 0xaabb0000u);
	/* triggers: the analog value goes with its own button only */
	uint32_t p2[3] = {0x4300, 0x80808080u, 0xff80};
	npm_apply(p2, 0x200);
	assert(p2[0] == 0x4100 && p2[2] == 0x80);
	uint32_t p3[3] = {0x8002, 0, 0xffff};
	npm_apply(p3, 0);
	assert(p3[0] == 0x8002 && p3[2] == 0xffff);
	/* chords: L1 + Up (the bridge's test has the same words), kept from the first read on and until let go */
	NpChords c = {{0}, 0, 0, 0, 0};
	uint8_t q[18]; __builtin_memcpy(q, "SXB1\x09\x41", 6);
	const uint32_t w[3] = {0x410, 0x840, 0};
	__builtin_memcpy(q + 6, w, 12);
	assert(!npm_chords_take(&c, q, 17, t) && npm_chords_take(&c, q, 18, t));
	assert(npm_chords(&c, 1, 0x400, t) == 0 && npm_chords(&c, 1, 0x410, t) == 0x410);
	assert(npm_chords(&c, 2, 0x10, t) == 0 && npm_chords(&c, 1, 0x410, t) == 0x410); /* the other pad */
	const uint32_t off[3] = {0, 0, 0}; __builtin_memcpy(q + 6, off, 12);
	assert(npm_chords_take(&c, q, 18, t)); /* a box opened: nothing listens */
	assert(npm_chords(&c, 1, 0x410, t) == 0x410 && npm_chords(&c, 1, 0x10, t) == 0x10 && npm_chords(&c, 1, 0x10, t + 9000000) == 0x10 && npm_chords(&c, 1, 0, t) == 0 && npm_chords(&c, 1, 0x10, t) == 0);
	__builtin_memcpy(q + 6, w, 12); npm_chords_take(&c, q, 18, t);
	assert(npm_chords(&c, 1, 0x410, t) == 0 && npm_chords(&c, 1, 0, t) == 0); /* Up was there first: the game has it */
	assert(npm_chords(&c, 1, 0xc10, t) == 0 && npm_chords(&c, 1, 0, t) == 0); /* L1 and R1 are another chord */
	assert(npm_chords(&c, 1, 0x410, t) == 0x410 && npm_chords(&c, 1, 0, t) == 0); /* both in one read */
	assert(npm_chords(&c, 1, 0x410, t + 3000000) == 0); /* the bridge is gone */
	/* M15b74: a menu's buttons, and what was down stays hidden until let go */
	NpHold h = {0, 0};
	assert(npm_hold(&h, 1, 0x4000, 0) == 0);
	assert(npm_hold(&h, 1, 0x4400, NPM_MENU) == 0x4000);
	assert(npm_hold(&h, 2, 0x4000, NPM_MENU) == 0);      /* another pad: nothing while this one holds */
	assert(npm_hold(&h, 1, 0x6000, 0) == 0x4000);        /* closed: the old press stays hidden, a new one goes through */
	assert(npm_hold(&h, 1, 0, 0) == 0 && npm_hold(&h, 1, 0x4000, 0) == 0);
	assert(npm_hold(&h, 1, 0x30, NPM_PHONE) == 0x10);
	assert(!(NPM_MENU & 0x10000f) && (NPM_MENU & NPM_OK) == NPM_MENU);
	puts("mask_test: ok");
	return 0;
}
