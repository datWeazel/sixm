#ifndef LEONIDA_PLATE_TEXT_H
#define LEONIDA_PLATE_TEXT_H
/* M15b76: name plates and scripts' labels in the game's font: text fields of the HUD movie, as the panels (np_text.h).
 * After PNUT's M20 plates (GPL-3.0-or-later): a field for each part, and only what changed is set. The net tick gives a whole
 * list each frame; the HUD hook, another thread, shows the newest. No game calls here: tests/plate_test.c runs it. */
#include <stdint.h>
#define PLT_MOST 9   /* 3 names, 6 labels */
#define PLT_PARTS 4  /* box, edge, health, text: in this order they stand on each other */
#define PLT_QUIET 20 /* HUD frames without a new list: hidden */
#define PLT_HTML 520
typedef struct { float x, y, w, h, bar, share; uint8_t label, op, size, rgb[3], hrgb[3]; char name[52], hp[8]; } PltPlate; /* stage pixels, 3840 x 2160 */
typedef struct { int32_t n; PltPlate p[PLT_MOST]; } PltList;
typedef struct { PltList l[3]; uint8_t mid, w, r; } PltSwap; /* start with mid 1, w 0, r 2 */
static inline PltList* plt_back(PltSwap* s) { return &s->l[s->w]; }
static inline void plt_give(PltSwap* s) { s->w = __atomic_exchange_n(&s->mid, (uint8_t)(s->w | 4), __ATOMIC_ACQ_REL) & 3; }
/* 1: a new one */
static inline int plt_take(PltSwap* s)
{
	if (!(__atomic_load_n(&s->mid, __ATOMIC_ACQUIRE) & 4)) return 0;
	s->r = __atomic_exchange_n(&s->mid, s->r, __ATOMIC_ACQ_REL) & 3;
	return 1;
}
static inline char* plt_s(char* o, char* end, const char* t) { while (*t && o < end) *o++ = *t++; return o; }
static inline char* plt_run(char* o, char* end, const uint8_t* c, const char* t)
{
	static const char hx[] = "0123456789ABCDEF";
	char k[7] = {hx[c[0] >> 4], hx[c[0] & 15], hx[c[1] >> 4], hx[c[1] & 15], hx[c[2] >> 4], hx[c[2] & 15], 0};
	o = plt_s(o, end, "<font color=\"#"); o = plt_s(o, end, k); o = plt_s(o, end, "\">");
	for (; *t; ++t) { char l[2] = {(uint8_t)*t < 32 ? ' ' : *t, 0}; o = plt_s(o, end, *t == '&' ? "&amp;" : *t == '<' ? "&lt;" : *t == '>' ? "&gt;" : *t == '"' ? "&quot;" : l); }
	return plt_s(o, end, "</font>");
}
static inline void plt_html(const PltPlate* p, int font, char* out)
{
	char *end = out + PLT_HTML - 1, *o = plt_s(out, end, "<p align=\"center\"><font face=\"$font");
	char f[4] = {(char)('0' + font / 100 % 10), (char)('0' + font / 10 % 10), (char)('0' + font % 10), 0}, z[4] = {(char)('0' + p->size / 100), (char)('0' + p->size / 10 % 10), (char)('0' + p->size % 10), 0};
	o = plt_s(o, end, f + (font < 10 ? 2 : font < 100 ? 1 : 0)); o = plt_s(o, end, "\" size=\""); o = plt_s(o, end, z); o = plt_s(o, end, "\">");
	o = plt_run(o, end, p->rgb, p->name);
	if (p->hp[0]) { o = plt_s(o, end, "  "); o = plt_run(o, end, p->hrgb, p->hp); }
	o = plt_s(o, end, "</font></p>");
	*o = 0;
}
/* part `i`'s rectangle; 0: there is none */
static inline int plt_box(const PltPlate* p, int i, float u, float out[4], int* rgb)
{
	int c = p->hrgb[0] << 16 | p->hrgb[1] << 8 | p->hrgb[2];
	out[0] = p->x; out[1] = p->y; out[2] = p->w; out[3] = p->h + p->bar; *rgb = 0x171520;
	if (i == 1 && p->label) { out[1] = p->y + p->h - u; out[3] = u; *rgb = p->rgb[0] << 16 | p->rgb[1] << 8 | p->rgb[2]; }
	else if (i == 1) { out[2] = u; out[3] = p->h; *rgb = 0xEB909A; }
	if (i == 2) { out[1] = p->y + p->h; out[2] = p->w * p->share; out[3] = p->bar; *rgb = c; return p->bar > 0.f && p->share > 0.f; }
	return 1;
}
extern PltSwap g_plt;
extern int32_t g_pltTicks, g_pltState; /* HUD hook: frames it ran; 1 all fields made, -1 could not */
void plate_gfx(void* movie);
#endif
