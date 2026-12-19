/* gcc -O1 -fsanitize=address,undefined */
#include <assert.h>
#include <stdio.h>
#include <string.h>
#include "../src/plate_text.h"
int main(void)
{
	static PltSwap s = {.mid = 1, .w = 0, .r = 2};
	assert(!plt_take(&s));
	PltList* L = plt_back(&s); L->n = 1;
	L->p[0] = (PltPlate){.x = 10, .y = 20, .w = 300, .h = 57, .bar = 16, .share = .5f, .op = 255, .size = 42, .rgb = {255, 246, 236}, .hrgb = {96, 222, 120}, .name = "A<b>&", .hp = "100"};
	plt_give(&s); plt_back(&s)->n = 7; assert(plt_back(&s) != L && plt_take(&s) && &s.l[s.r] == L && L->n == 1 && !plt_take(&s));
	char h[PLT_HTML]; plt_html(&L->p[0], 30, h);
	assert(!strcmp(h, "<p align=\"center\"><font face=\"$font30\" size=\"042\"><font color=\"#FFF6EC\">A&lt;b&gt;&amp;</font>  <font color=\"#60DE78\">100</font></font></p>"));
	float b[4]; int c;
	assert(plt_box(&L->p[0], 0, 6, b, &c) && b[3] == 73 && plt_box(&L->p[0], 2, 6, b, &c) && b[2] == 150 && b[1] == 77 && c == 0x60DE78);
	L->p[0].label = 1; L->p[0].bar = 0; assert(!plt_box(&L->p[0], 2, 6, b, &c) && plt_box(&L->p[0], 1, 6, b, &c) && b[1] == 71 && b[2] == 300);
	memset(L->p[0].name, '"', 51); memcpy(L->p[0].hp, "1234567", 8); plt_html(&L->p[0], 999, h); assert(strlen(h) < PLT_HTML && strstr(h, "</p>"));
	puts("plate ok");
}
