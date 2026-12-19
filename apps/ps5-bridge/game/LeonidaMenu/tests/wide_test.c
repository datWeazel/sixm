#include <assert.h>
#include <math.h>
#include <stdio.h>
#include <string.h>
#include "../src/np_wide.h"
static NpWide w;
static int pkt(uint8_t* b, int n, int t0)
{
	memcpy(b, "SXB1\x0e\x06", 6); b[6] = n & 255; b[7] = n >> 8;
	for (int i = 0; i < n; ++i) { int16_t l = (int16_t)(8000 * sin((t0 + i) * 2 * M_PI * 1000 / 24000)), r = -300; memcpy(b + 8 + 4 * i, &l, 2); memcpy(b + 10 + 4 * i, &r, 2); }
	return 8 + 4 * n;
}
int main(void)
{
	static uint8_t b[2000]; static int16_t g[512];
	int n = pkt(b, 240, 0);
	assert(!npwide_take(&w, b, n - 1) && !npwide_take(&w, b, 7)); b[6] = 241; assert(!npwide_take(&w, b, 8 + 4 * 241)); b[6] = 0; assert(!npwide_take(&w, b, 8));
	npwide_mix(&w, g, 256); for (int i = 0; i < 512; ++i) assert(!g[i]); /* nothing came: silence, what is there stays */
	/* a second in real time: 10 ms packets, 256-frame grains */
	int t = 0, out = 0, peak = 0; double worst = 0;
	for (int k = 0; k < 4; ++k, t += 240) assert(npwide_take(&w, b, pkt(b, 240, t)));
	for (; out < 48000; out += 256) {
		while (t * 2 < out + 4 * 480) { assert(npwide_take(&w, b, pkt(b, 240, t))); t += 240; }
		for (int i = 0; i < 512; ++i) g[i] = 100;
		npwide_mix(&w, g, 256);
		for (int i = out ? 0 : 2; i < 256; ++i) {
			int l = g[2 * i] - 100, r = g[2 * i + 1] - 100; if (l > peak) peak = l;
			double want = 8000 * sin((out + i - 1) / 2.0 * 2 * M_PI * 1000 / 24000); if (fabs(l - want) > worst) worst = fabs(l - want);
			assert(r == -300);
		}
	}
	assert(peak > 7800 && worst < 120 && w.under == 0 && w.over == 0);
	for (int k = 0; k < 40; ++k) npwide_mix(&w, g, 256);
	assert(w.under == 1 && w.tail == w.head); memset(g, 0, sizeof g); npwide_mix(&w, g, 256); assert(!g[0] && !g[511]);
	for (int k = 0; k < 20; ++k) npwide_take(&w, b, pkt(b, 240, 0)); assert(w.over == 3); /* full at 17 */
	npwide_mix(&w, g, 256); assert(w.head - w.tail <= NPWIDE_KEEP && w.over == 4);
	for (int i = 0; i < 512; ++i) g[i] = 32700; w.cur[0] = 30000; npwide_mix(&w, g, 256); assert(g[0] == 32767);
	printf("wide ok, worst %.0f\n", worst); return 0;
}
