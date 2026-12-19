#include <assert.h>
#include <stdio.h>
#include <string.h>
#include "../src/np_fade.h"
static int take(NpFade* f, int v, int frame) { uint8_t b[7] = {'S','X','B','1',9,70,(uint8_t)v}; return npfade_take(f, b, 7, frame); }
int main(void)
{
	NpFade f; memset(&f, 0, sizeof f); uint8_t b[8] = {0};
	assert(!npfade_take(&f, b, 6, 1) && !npfade_take(&f, b, 8, 1) && !npfade_tick(&f, 1));
	assert(take(&f, 100, 10) && npfade_tick(&f, 10) == 100);
	take(&f, 255, 11); assert(npfade_tick(&f, 11) == 255 && npfade_tick(&f, 71) == 255);
	int n = 0, last = 255; /* the bridge is gone: it lifts, darker never */
	for (int fr = 72; npfade_tick(&f, fr); ++fr) { assert(f.shown < last); last = f.shown; assert(++n < 20); }
	assert(!f.live && !npfade_tick(&f, 200));
	take(&f, 255, 300); npfade_tick(&f, 300); take(&f, 0, 301); assert(!npfade_tick(&f, 301));
	take(&f, 255, 400); npfade_tick(&f, 400); assert(npfade_tick(&f, 5) < 255); /* the frame count started over */
	puts("fade: ok"); return 0;
}
