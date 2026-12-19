#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "../src/np_anim.h"
static NpAnim A;
static uint8_t B[29];
static NpaClip old; static uint64_t oped[2];
static int say(int serial, int stop, uint32_t clip, int move, int frame)
{
	uint32_t v[4] = {7, clip, 0x4001, UINT32_MAX}; float bl = 2.f;
	memcpy(B, "SXB1\x09\x3e", 6); B[6] = (uint8_t)serial; B[7] = (uint8_t)stop; memcpy(B + 8, &bl, 4); memcpy(B + 12, v, 16); B[28] = (uint8_t)move;
	return npa_take(&A, B, 29, frame);
}
static int step(int f, uint64_t me, int loaded, int plays, int moving) { NpaSees v = {{me, 0}, me != 0, 1, (uint8_t)loaded, (uint8_t)plays, (uint8_t)moving}; return npa_step(&A, &v, f, &old, oped); }
int main(void)
{
	/* loads, plays, goes on while told again, ends by itself */
	assert(say(1, 0, 9, 1, 10) && step(10, 5, 0, 0, 0) == NPA_LOADS && step(11, 5, 1, 0, 0) == (NPA_LOADS | NPA_PLAY) && A.runs && A.cur.serial == 1 && !A.pending);
	assert(say(1, 0, 9, 1, 20) && !A.pending && step(20, 5, 0, 1, 1) == 0 && A.playing);
	assert(step(27, 5, 0, 1, 1) == NPA_STOP && A.note == NPA_WALKED && old.clip == 9 && oped[0] == 5 && A.blend == 4.f);
	assert(say(1, 0, 9, 1, 30) && !A.pending); /* the bridge hasn't heard yet: not played again */
	/* a stop and a new one in one packet: the old ends now, the new when loaded */
	assert(say(2, 0, 8, 0, 40) && (step(40, 5, 1, 0, 0) & NPA_PLAY));
	assert(say(3, 1, 7, 0, 60) && step(60, 5, 0, 1, 0) == (NPA_STOP | NPA_LOADS) && A.blend == 2.f && !A.runs && A.pending);
	assert((step(61, 5, 1, 0, 0) & NPA_PLAY) && A.cur.clip == 7);
	/* a replacement that is taken back: the one that runs goes on */
	assert(say(4, 1, 6, 0, 80) && A.pending && step(80, 5, 0, 1, 0) == NPA_LOADS && say(3, 1, 7, 0, 81) && !A.pending && A.runs);
	/* too late; the old still runs */
	assert(say(5, 1, 6, 0, 90)); for (int f = 90; f <= 241; ++f) { A.at = f; step(f, 5, 0, 1, 0); }
	assert(!A.pending && A.note == NPA_LATE && A.runs);
	/* another body, then nobody */
	assert(step(242, 6, 0, 0, 0) == NPA_STOP && A.note == NPA_BODY && oped[0] == 5);
	assert(say(6, 1, 6, 0, 250) && step(250, 0, 1, 0, 0) == 0 && A.pending && (step(251, 6, 1, 0, 0) & NPA_PLAY));
	/* not playing after a moment: it ended */
	assert(step(260, 6, 0, 0, 0) == 0 && A.runs && step(270, 6, 0, 0, 0) == 0 && !A.runs && A.note == NPA_ENDED);
	/* the bridge goes quiet: the clip ends; a new bridge counts from 1 again */
	assert(say(7, 1, 6, 0, 300) && (step(300, 6, 1, 0, 0) & NPA_PLAY) && step(391, 6, 0, 1, 0) == NPA_STOP && !A.live);
	assert(say(1, 0, 6, 0, 400) && (step(400, 6, 1, 0, 0) & NPA_PLAY));
	assert(say(0, 0, 0, 0, 410) && step(410, 6, 0, 1, 0) == NPA_STOP);
	uint8_t b[0x200]; NpaClip c = {0x11223344, 0x55667788, 0x4000, 4500, 1, 0}; npa_block(b, &c);
	static const uint8_t want[0x3c] = {[8] = 0x44, 0x33, 0x22, 0x11, 0x88, 0x77, 0x66, 0x55, [0x16] = 0x80, 0x3f, 0, 0, 0x80, 0x3f, 0, 0, 0x80, 0x3f, [0x28] = 0x94, 0x11, [0x39] = 0x40};
	assert(!memcmp(b, want, sizeof want));
	srand(2); memset(&A, 0, sizeof A);
	for (int i = 0, f = 0; i < 500000; ++i) {
		if (rand() % 3) { for (int k = 6; k < 29; ++k) if (rand() % 2) B[k] = (uint8_t)rand(); npa_take(&A, B, rand() % 40 ? 29 : rand() % 29, f); } else say(rand() % 4, rand() % 3, 1 + rand() % 3, rand() % 2, f);
		f += rand() % 20;
		int a = step(f, (uint64_t)(rand() % 3), rand() % 2, rand() % 2, rand() % 2);
		assert(!(a & NPA_PLAY) || (A.runs && (A.cur.flags | 1) == 0x4001 && A.cur.dict && A.cur.clip && A.cur.ms));
		assert(A.blend >= 0.f && A.blend <= 10.f);
	}
	puts("anim_test ok");
	return 0;
}
