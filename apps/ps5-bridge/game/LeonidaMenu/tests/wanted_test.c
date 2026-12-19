/* cc -Wall -Wextra -Werror -fsanitize=address,undefined -I../src wanted_test.c -o /tmp/wanted_test && /tmp/wanted_test */
#undef NDEBUG
#include <assert.h>
#include <stdio.h>
#include "np_wanted.h"
static int level, worst, gmax = 6, f, clears, raises, hold;
static NpWanted w;
static void run(int n) { while (n--) { NpwDo d = npw_tick(&w, ++f, level, gmax);
	assert(!((d.bits & NPW_CLEAR) && (d.bits & NPW_RAISE)));
	if (d.bits & NPW_SETMAX) gmax = d.max;
	if (d.bits & NPW_HOLD_ON) hold = 1;
	if (d.bits & NPW_HOLD_OFF) hold = 0;
	if (d.bits & NPW_CLEAR) { level = 0; gmax = gmax < 5 ? 5 : gmax; clears++; } /* a clear lifts the limit, as on the console */
	if (d.bits & NPW_RAISE) { assert(!hold && d.level > level && d.level <= gmax); if (d.level > worst) worst = d.level; level = worst < gmax ? worst : gmax; raises++; } } }
static int cmd(int max, int set, int serial) { uint8_t b[9] = {'S','X','B','1',9,55,(uint8_t)max,(uint8_t)set,(uint8_t)serial}; return npw_take(&w, b, 9, f); }
int main(void)
{
	npw_init(&w);
	run(100); assert(gmax == 6 && !clears && !raises);              /* nothing asked, nothing done */
	assert(cmd(255, 3, 1)); run(2); assert(level == 3 && raises == 1);
	for (int i = 0; i < 5; ++i) { cmd(255, 3, 1); run(30); } assert(raises == 1); /* the same request again */
	cmd(255, 1, 2); run(5); assert(level == 0); run(40); assert(level == 1 && raises == 2 && gmax == 1); run(90); assert(gmax == 6 && level == 1); /* down: clear, then up */
	cmd(255, 0, 3); run(1); assert(level == 0 && hold); for (int i = 0; i < 4; ++i) { cmd(255, 255, 0); run(30); } assert(!hold);
	cmd(255, 0, 4); run(1); cmd(255, 2, 5); run(2); assert(level == 2 && !hold); /* raised while they look away */
	cmd(1, 255, 0); run(2); assert(gmax == 1); run(60); assert(level == 1); /* a lower limit takes stars down to it */
	cmd(1, 5, 6); run(60); assert(level == 1);
	cmd(0, 255, 0); run(2); assert(gmax == 0 && level == 0);
	cmd(0, 4, 7); run(60); assert(level == 0 && gmax == 0);
	run(NPW_LIFE + 5); assert(gmax == 6 && !hold && !w.live);        /* the bridge went: the game's own limit is back */
	gmax = 0; cmd(2, 255, 0); run(1); run(NPW_LIFE + 5); assert(gmax == 6); /* 0 left by a run that was cut off */
	gmax = 5; cmd(2, 255, 0); run(3); cmd(255, 255, 0); run(1); assert(gmax == 5); /* the server's limit lifted */
	f = 5; run(3); assert(!w.live); cmd(255, 2, 9); run(2); assert(level == 2); /* frames starting over */
	uint8_t bad[9] = {0,0,0,0,9,55,7,255,0}; assert(!npw_take(&w, bad, 9, f)); bad[6] = 255; bad[7] = 9; assert(!npw_take(&w, bad, 9, f) && !npw_take(&w, bad, 8, f));
	puts("wanted_test ok"); return 0;
}
