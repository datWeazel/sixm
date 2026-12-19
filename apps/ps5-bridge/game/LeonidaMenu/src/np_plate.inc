/* M15b76: who draws the name plates and labels: the HUD movie (plate_text.c), or the rectangles while it can't. */
#include "plate_text.h"
static int s_pltUp;
static PltPlate* plates_new(float x0, float y0, float w, float h, float op)
{
	PltList* L = plt_back(&g_plt);
	if (L->n >= PLT_MOST) return 0;
	PltPlate* p = &L->p[L->n++];
	*p = (PltPlate){.x = x0 * 3840.f, .y = y0 * 2160.f, .w = w * 3840.f, .h = h * 2160.f, .op = (uint8_t)(op * 255.f)};
	p->size = (uint8_t)(((int)(p->h * 0.72f) + 1) & ~1); /* even sizes only: the text is written again at each step */
	return p;
}
static void plates_give(void)
{
	static int seen, still, was;
	plt_give(&g_plt);
	plt_back(&g_plt)->n = 0;
	int t = __atomic_load_n(&g_pltTicks, __ATOMIC_ACQUIRE), st = __atomic_load_n(&g_pltState, __ATOMIC_ACQUIRE);
	still = t == seen ? still + 1 : 0;
	seen = t;
	s_pltUp = (npt_sw() & NPS_PANEL_TEXT) && st == 1 && still <= 3;
	if (st != was) { was = st; duo_log(st == 1 ? "np: name plates: in the game's font" : st < 0 ? "np: name plates: fields NOT made, rectangles instead" : "np: name plates: a new HUD movie"); }
}
