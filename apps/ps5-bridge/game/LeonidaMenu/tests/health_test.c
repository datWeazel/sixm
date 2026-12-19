#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "../src/np_health.h"
static NpHealth H; static NphDo D;
static int say(int serial, int op, int hold, int n, const float* at, uint32_t t)
{
	uint8_t b[26] = {'S', 'X', 'B', '1', 9, 61, (uint8_t)serial, (uint8_t)op, (uint8_t)hold, at != 0};
	memcpy(b + 10, &n, 4); if (at) memcpy(b + 14, at, 12);
	return nph_take(&H, b, 26, t);
}
static int see(int dead, int hp, uint32_t t) { NphSees s = {1, (uint8_t)dead, hp, 200}; return nph_step(&H, &s, &D, t); }
int main(void)
{
	/* nothing heard: never touches anything, also not the dead */
	for (uint32_t t = 1; t < 900000; t += 33) assert(!see(t > 500, t > 500 ? 0 : 90, t));
	memset(&H, 0, sizeof H);
	/* heal: at most the character's own; once */
	assert(say(1, 1, 0, 100000, 0, 1000) && see(0, 50, 1000) == NPH_SET && D.give == 200 && H.done == 1 && H.ok);
	assert(say(1, 1, 0, 100000, 0, 1500) && !see(0, 60, 1500));
	/* /kill, down, held: up only by the script's word, at its place, with full health */
	assert(say(2, 1, 1, 0, 0, 2000) && see(0, 200, 2000) == NPH_SET && D.give == 0 && H.ok);
	for (uint32_t t = 2033; t < 30000; t += 33) { assert(say(2, 0, 1, 0, 0, t)); assert(!see(1, 0, t)); }
	assert(say(3, 1, 1, 100, 0, 30000) && !see(1, 0, 30000) && H.done == 3 && !H.ok); /* the dead aren't healed */
	float at[3] = {1, 2, 3};
	assert(say(4, 2, 1, 0, at, 30100) && see(1, 0, 30100) == (NPH_RAISE | NPH_SET) && !D.own && D.at[2] == 3 && D.give == 200 && H.done == 3);
	assert(!see(1, 0, 30200)); /* the game gets a moment */
	assert(!see(0, 200, 30233) && H.done == 4 && H.ok);
	/* it doesn't take: three times, then said so */
	assert(say(5, 1, 1, 0, 0, 31000) && see(0, 200, 31000) == NPH_SET && !see(1, 0, 31033));
	assert(say(6, 2, 1, 0, 0, 31100)); int r = 0; for (uint32_t t = 31100; t < 33000; t += 33) r += (see(1, 0, t) & NPH_RAISE) != 0;
	assert(r == 3 && H.done == 6 && !H.ok && D.own);
	/* let go: up after 5 s of the death, where they lie; full */
	assert(say(6, 0, 0, 0, 0, 33000)); assert(see(1, 0, 35900) == 0); say(6, 0, 0, 0, 0, 35950); assert(see(1, 0, 37000) & NPH_RAISE); assert(D.own);
	assert(!see(0, 200, 37033));
	/* back by the game's own way, hurt: filled. Alive and revived: no */
	say(6, 0, 1, 0, 0, 37200); assert(!see(1, 0, 37200)); assert(see(0, 100, 38000) == NPH_SET && D.give == 200); assert(!see(0, 100, 38033));
	say(7, 2, 1, 0, 0, 38100); assert(see(0, 200, 38100) == 0 && H.done == 7 && !H.ok);
	/* a hold ends after 10 minutes of a death */
	for (uint32_t t = 40000; t < 639900; t += 400) { say(7, 0, 1, 0, 0, t); assert(!see(1, 0, t)); }
	say(7, 0, 1, 0, 0, 640100); assert(see(1, 0, 640100) & NPH_RAISE); see(0, 200, 640133);
	/* the bridge goes while they are down: nothing is held or done any more, an old ask neither; a new one starts clean */
	say(8, 0, 1, 0, 0, 650000); see(1, 0, 650000); say(9, 2, 1, 0, 0, 650100); H.tries = 3; H.raised = 650100;
	for (uint32_t t = 653200; t < 700000; t += 33) assert(!see(1, 0, t));
	assert(!H.live && !H.hold && !H.pending && !H.done && !H.ok);
	assert(say(9, 2, 0, 0, 0, 700000) && (see(1, 0, 700000) & NPH_RAISE));
	/* no body: an ask ends */
	memset(&H, 0, sizeof H); say(1, 1, 0, 5, 0, 10); NphSees no = {0}; assert(!nph_step(&H, &no, &D, 20) && H.pending); say(1, 1, 0, 5, 0, 3000); nph_step(&H, &no, &D, 3100); assert(!H.pending && !H.ok);
	/* rubbish; a step never raises the living, never sets without a maximum */
	srand(5); uint32_t t = 0xfff00000u; memset(&H, 0, sizeof H);
	for (int i = 0; i < 500000; ++i) {
		uint8_t b[32]; for (int k = 0; k < 32; ++k) b[k] = (uint8_t)rand(); b[7] &= 3; b[8] &= 1; b[9] &= 1;
		t += (uint32_t)rand() % 700; if (rand() & 1) nph_take(&H, b, rand() % 4 ? 26 : rand() % 33, t);
		NphSees s = {rand() % 20 != 0, (uint8_t)(rand() & 1), rand() % 201, rand() % 5 ? 200 : 0};
		int a = nph_step(&H, &s, &D, t);
		if (a & NPH_RAISE) { assert(s.here && s.dead); if (!D.own) for (int k = 0; k < 3; ++k) assert(D.at[k] > -20000.f && D.at[k] < 20000.f); }
		if (a & NPH_SET) assert(s.here && s.most > 0 && D.give >= 0 && D.give <= s.most);
	}
	puts("health_test: ok");
}
