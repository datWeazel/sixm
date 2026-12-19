#include <assert.h>
#include <stdio.h>
#include <string.h>
#include "np_label.h"
static int one(uint8_t* b, int at, float x, float range, const char* t)
{
	float f[4] = {x, 2, 3, range}; memcpy(b + at, f, 16); at += 16;
	b[at++] = 200; b[at++] = 245; b[at++] = 96; b[at++] = 90; b[at++] = (uint8_t)strlen(t);
	memcpy(b + at, t, strlen(t)); return at + (int)strlen(t);
}
int main(void)
{
	NpLabels L = {0}; uint8_t b[400] = {'S', 'X', 'B', '1', 9, 74, 2};
	int n = one(b, one(b, 7, 1, 25, "Shop"), 9, 10, "A\x01" "B");
	for (int k = 0; k < n; ++k) assert(!npl_take(&L, b, k, 5) && !L.n);
	assert(!npl_take(&L, b, n + 1, 5));
	assert(npl_take(&L, b, n, 5) && L.n == 2 && L.l[0].n == 4 && !memcmp(L.l[0].text, "Shop", 4) && L.l[0].rgb[1] == 245 && L.l[0].size == 90);
	assert(L.l[1].at[0] == 9 && L.l[1].range == 10 && L.l[1].text[1] == '?');
	npl_quiet(&L, 95); assert(L.n == 2); npl_quiet(&L, 96); assert(!L.n);
	assert(npl_take(&L, b, n, 100)); npl_quiet(&L, 50); assert(!L.n); /* another session's frames */
	b[6] = 7; assert(!npl_take(&L, b, n, 5)); b[6] = 0; assert(npl_take(&L, b, 7, 5) && !L.n);
	float z = 0, nan = z / z; b[6] = 1; assert(!npl_take(&L, b, one(b, 7, nan, 25, "x"), 5)); assert(!npl_take(&L, b, one(b, 7, 1, 51, "x"), 5));
	assert(!npl_take(&L, b, one(b, 7, 1, 5, "1234567890123456789012345"), 5));
	puts("label ok"); return 0;
}
