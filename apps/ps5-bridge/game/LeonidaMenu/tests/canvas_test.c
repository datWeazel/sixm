#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "../src/np_canvas.h"
static NpcShare S; static int calls[10]; static float last[10][5];
static void draw(void* to, int w, const float* v) { (void)to; calls[w]++; memcpy(last[w], v, 20); }
int main(void)
{
	uint8_t s[] = {1, 10, 20, 30, 255, 3, 100, 0, 200, 0, 50, 0, 60, 0, 1, 0, 0, 0, 128, 4, 0, 0, 0, 0, 9, 0, 9, 0, 4, 0, 2, 0, 1, 0, 2, 0, 2, 0x40, 10, 0xf6, 0x82, 1, 1, 2, 2, 0xc1, 1, 2, 3, 4};
	assert(npc_run(s, sizeof s, draw, 0));
	assert(calls[NPC_FILL] == 2 && calls[NPC_END] == 2 && calls[NPC_BOX] == 1 && calls[NPC_ROUND] == 1 && calls[NPC_MOVE] == 1 && calls[NPC_LINE] == 2 && calls[NPC_CURVE] == 1);
	assert(last[NPC_BOX][0] == 100 && last[NPC_BOX][3] == 60 && last[NPC_MOVE][0] == 256 + 20 && last[NPC_MOVE][1] == 512 - 20 && last[NPC_CURVE][3] == 512 + 8);
	for (int cut = 1; cut < (int)sizeof s; ++cut) { uint8_t* c = malloc((size_t)cut); memcpy(c, s, (size_t)cut); npc_run(c, cut, draw, 0); free(c); }
	assert(!npc_run((uint8_t[]){3, 0, 0, 0, 0, 9, 0, 9, 0}, 9, 0, 0)); /* no fill yet */
	assert(!npc_run((uint8_t[]){1, 0, 0, 0, 9, 0x81, 1, 1}, 8, 0, 0)); /* a line from nowhere */
	uint8_t m[7 + sizeof s] = {'S', 'X', 'B', '1', 9, 68, 5}; memcpy(m + 7, s, sizeof s);
	for (int i = 0; i < 10; ++i) assert(npc_take(&S, m, sizeof m));
	assert(S.w == NPC_RING && S.q[0].slot == 5 && S.q[0].hash == npc_hash(s, sizeof s));
	m[6] = NPC_SLOTS; assert(!npc_take(&S, m, sizeof m));
	uint8_t v[19] = {'S', 'X', 'B', '1', 9, 69, 2, 1, 2, 3, 4}; assert(npc_see(&S, v, 19) && S.mode == 2 && S.see[0] == 0x04030201); assert(!npc_see(&S, v, 18));
	srand(1);
	for (int i = 0; i < 300000; ++i) { int n = rand() % 60; uint8_t* r = malloc((size_t)n + 1); for (int k = 0; k < n; ++k) r[k] = (uint8_t)(rand() % 3 ? rand() : rand() % 5); npc_run(r, n, draw, 0); free(r); }
	puts("canvas ok"); return 0;
}
