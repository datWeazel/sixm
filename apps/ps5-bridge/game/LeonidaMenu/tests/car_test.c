#include <assert.h>
#include <stdio.h>
#include <string.h>
#include "../src/np_car.h"
static int take(NpCar* c, int ser, int act, int li, int en, int f) { uint8_t b[10] = {'S','X','B','1',2,56,(uint8_t)ser,(uint8_t)act,(uint8_t)li,(uint8_t)en}; return npcar_take(c, b, 10, f); }
int main(void)
{
	NpCar c; memset(&c, 0, sizeof c); NpCarDo d;
	assert(!take(&c, 1, 3, 0, 0, 1) && !take(&c, 1, 0, 3, 0, 1) && !c.live);
	assert(take(&c, 1, 1, 0, 0, 100));
	d = npcar_tick(&c, 100, 1, 0, 1, 0, 1); assert(d.bits == NPCAR_FIX);
	take(&c, 1, 1, 0, 0, 101); d = npcar_tick(&c, 101, 1, 0, 1, 0, 1); assert(!d.bits); /* once per serial */
	take(&c, 2, 1, 0, 0, 102); d = npcar_tick(&c, 102, 1, 0, 1, 0, 0); assert(!d.bits); /* undamaged */
	take(&c, 3, 1, 0, 0, 103); d = npcar_tick(&c, 103, 1, 0, 0, 0, 1); assert(!d.bits); /* moving: waits */
	d = npcar_tick(&c, 110, 1, 0, 1, 0, 1); assert(d.bits == NPCAR_FIX);
	take(&c, 4, 1, 0, 0, 111); d = npcar_tick(&c, 111, 0, 0, 1, 0, 1); assert(!d.bits);
	d = npcar_tick(&c, 145, 1, 1, 1, 0, 1); assert(!d.bits); /* too late: dropped */
	take(&c, 5, 2, 0, 0, 146); d = npcar_tick(&c, 146, 1, 0, 1, 0, 1); assert(!d.bits);
	take(&c, 6, 2, 0, 0, 147); d = npcar_tick(&c, 147, 1, 0, 1, 1, 1); assert(d.bits == NPCAR_FLIP);
	take(&c, 6, 0, 2, 1, 160); d = npcar_tick(&c, 160, 1, 0, 1, 0, 0); assert(d.bits == (NPCAR_LIGHTS | NPCAR_ENGINE) && d.lights == 2 && d.engine == 1);
	d = npcar_tick(&c, 161, 1, 0, 1, 0, 0); assert(!d.bits);
	int n = 0; for (int f = 162; f < 222; ++f) n += npcar_tick(&c, f, 1, 0, 0, 0, 0).bits != 0; assert(n == 4);
	d = npcar_tick(&c, 223, 1, 1, 0, 0, 0); assert(d.bits == (NPCAR_LIGHTS | NPCAR_ENGINE)); /* another car */
	take(&c, 6, 0, 0, 0, 230); d = npcar_tick(&c, 230, 1, 0, 0, 0, 0); assert(d.bits == (NPCAR_LIGHTS | NPCAR_ENGINE_FREE) && d.lights == 0);
	take(&c, 6, 0, 1, 2, 240); npcar_tick(&c, 240, 1, 0, 0, 0, 0);
	d = npcar_tick(&c, 361, 1, 0, 0, 0, 0); assert(!c.live && d.bits == NPCAR_LIGHTS && d.lights == 0); /* bridge gone */
	take(&c, 9, 0, 0, 0, 400); d = npcar_tick(&c, 400, 1, 0, 1, 1, 1); assert(!d.bits); /* a new bridge's first serial does nothing */
	puts("car: ok"); return 0;
}
