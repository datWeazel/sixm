#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "../src/np_trace.h"
#include "../src/np_feat.h"
static NpFeat F; static NpTake T;
static int mask(int m, int frame) { uint8_t b[8] = {'S', 'X', 'B', '1', 9, 66, (uint8_t)m, (uint8_t)(m >> 8)}; return npf_take(&F, b, 8, frame); }
static int ask(int serial, uint32_t w, int frame) { uint8_t b[11] = {'S', 'X', 'B', '1', 9, 67, (uint8_t)serial}; memcpy(b + 7, &w, 4); return npk_take(&T, b, 11, frame); }
static int step(int me, int can, int held, int has, int frame) { NpkSees v = {{(uint64_t)me, 0}, (uint8_t)can, (uint8_t)held, (uint8_t)has}; return npk_step(&T, &v, frame); }
#define XELS (NPS_XEL_FX | NPS_XEL_ANIM | NPS_XEL_SCENE | NPS_XEL_HEALTH | NPS_PANEL_TEXT | NPS_XEL_WEAPON)
int main(void)
{
	/* nothing said: the words alone count, and a plain player has none */
	assert(npf_now(0, &F) == 0 && npf_now(NPS_SHOTS | NPS_XEL_FX, &F) == (NPS_SHOTS | NPS_XEL_FX));
	assert(mask(0, 10) && npf_now(0, &F) == 0);
	assert(mask(NPF_ALL, 20) && npf_now(NPS_SHOTS, &F) == (NPS_SHOTS | XELS | NPS_PNUT_CARS | NPS_LOOKS));
	assert(!(npf_now(0, &F) & (NPS_MARK_NAMES | NPS_PNUT_GUNS | NPS_SHOTS)));
	/* never: the bridge and the words for XEL lose; other words stay */
	assert(npf_now(NPS_NO_XEL | NPS_XEL_FX | NPS_PNUT_CARS, &F) == (NPS_NO_XEL | NPS_PNUT_CARS));
	for (int f = 20; f <= 20 + NPF_LIFE; ++f) { npf_quiet(&F, f); assert(F.mask); }
	npf_quiet(&F, 21 + NPF_LIFE); assert(!F.mask);
	mask(NPF_WEAPON, 500); assert(npf_now(0, &F) == NPS_XEL_WEAPON); npf_quiet(&F, 3); assert(!F.mask); /* the frame count began anew */
	uint8_t z[8] = {0}; assert(!npf_take(&F, z, 7, 0));
	/* a weapon: given once, chosen when there, done when in the hand */
	assert(ask(1, 0x362c337e, 100) && step(7, 1, 0, 0, 100) == NPK_GIVE);
	for (int f = 101; f < 110; ++f) { ask(1, 0x362c337e, f); assert(!step(7, 1, 0, 0, f)); }
	assert(step(7, 1, 0, 1, 110) == NPK_SELECT && !step(7, 1, 0, 1, 111) && T.run);
	assert(!step(7, 1, 1, 0, 112) && !T.run && T.state == NPK_HELD);
	ask(1, 0x362c337e, 113); assert(!T.run); /* heard before */
	/* carried already: never a second one */
	ask(2, 5, 200); assert(step(7, 1, 0, 1, 200) == NPK_SELECT && !step(7, 1, 1, 0, 201) && T.state == NPK_HELD);
	ask(3, 5, 300); step(7, 1, 0, 0, 300); ask(3, 5, 389); assert(!step(7, 1, 0, 0, 390) && T.state == NPK_NOT_COME);
	ask(4, 5, 400); step(7, 1, 0, 1, 400); ask(4, 5, 489); assert(!step(7, 1, 0, 1, 490) && T.state == NPK_NOT_HELD);
	ask(5, 5, 500); assert(!step(7, 0, 0, 0, 500) && T.state == NPK_NOT_NOW);
	ask(6, 5, 600); step(7, 1, 0, 0, 600); assert(!step(8, 1, 0, 0, 601) && T.state == NPK_BODY);
	ask(7, 0, 700); assert(!T.run && T.serial == 6);
	srand(1);
	for (int i = 0; i < 400000; ++i) {
		uint8_t b[16]; for (int k = 0; k < 16; ++k) b[k] = (uint8_t)rand();
		if (i & 1) { npf_take(&F, b, 6 + rand() % 5, i); npf_quiet(&F, i); } else npk_take(&T, b, 9 + rand() % 5, i);
		int a = step(rand() % 2 + 1, rand() % 50 != 0, rand() % 20 == 0, rand() % 3 == 0, i);
		assert(a >= 0 && a <= 2 && !(F.mask & ~NPF_ALL) && T.state <= NPK_BODY);
	}
	puts("feat ok");
	return 0;
}
