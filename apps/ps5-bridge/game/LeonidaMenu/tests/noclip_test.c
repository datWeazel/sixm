#include <assert.h>
#include <math.h>
#include <stdio.h>
#include "../src/np_noclip.h"
int main(void)
{
	NpNoclip c = {0}; uint8_t b[7] = {'S', 'X', 'B', '1', 9, 73, 1};
	assert(npnc_take(&c, b, 7, 100) && npnc_on(&c, 160) && !npnc_on(&c, 161) && !npnc_on(&c, 120));
	b[6] = 2; assert(!npnc_take(&c, b, 7, 1)); b[6] = 1; assert(!npnc_take(&c, b, 8, 1));
	assert(npnc_axis(128) == 0 && npnc_axis(140) == 0 && npnc_axis(0) == -1.f && npnc_axis(255) == 1.f);
	float a[3] = {0, 0, 0}; /* looking north, level: the stick up goes +y */
	npnc_step(a, 0, 1, 0, 1, 128, 0, 0, 0.1f); assert(fabsf(a[1] - 1.2f) < 1e-4 && a[0] == 0 && a[2] == 0);
	npnc_step(a, 0, 1, 0, 1, 255, 128, NPNC_R1, 0.1f); assert(fabsf(a[0] - 7.2f) < 1e-4);
	npnc_step(a, 0, 1, 0, 1, 128, 128, NPNC_R2, 5.f); assert(fabsf(a[2] - 1.2f) < 1e-4); /* a long frame is cut */
	npnc_step(a, 0, 1, 0, 1, 128, 128, NPNC_R2 | NPNC_L2, 0.1f); assert(fabsf(a[2] - 1.2f) < 1e-4);
	float d[3] = {0, 0, 0}; npnc_step(d, -1, 0, 0, 1, 128, 0, 0, 0.1f); assert(fabsf(d[2] + 1.2f) < 1e-4); /* looking down */
	puts("noclip ok"); return 0;
}
