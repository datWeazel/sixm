/* XEL port: text of the game's HUD movie for the scripts' panels (see panel_text.h). Runs on the HUD hook only. */
#include "gfx.h"
#include "layout.h"
#include "globals.h"
#include "offsets.h"
#include "panel_text.h"
#include "np_panel.h"
#include "np_text.h"

#define PT_SET ((UiMemberFn)(uintptr_t)GAME_UI_SET_MEMBER)
#define PT_INVOKE ((UiInvokeFn)(uintptr_t)GAME_UI_INVOKE_METHOD)
#define PT_STEP 24 /* fields made, written or removed in one frame */
#define PT_FIELDS (1 + PTL_BARS + PTL_TEXTS)

PtShare g_pt;
PtlSwap g_ptSwap = {.mid = 1, .w = 0, .r = 2};
/* in the order they stand on each other: the cover, the bars, the texts */
static UiValue s_f[PT_FIELDS];
static uint32_t s_is[PT_FIELDS]; /* what each shows, 0: hidden */
static int s_made;
static void* s_movie;

static UiValue* pt_value(uint32_t type, uint64_t bits)
{
	UiValue* v = UI_SCRATCH;
	*v = (UiValue){UINT64_MAX, UINT64_MAX, 0, type, 0, bits, 0};
	return v;
}
static void pt_visible(void* movie, int i, int on) { PT_SET(movie, s_f[i].value, "visible", pt_value(2, (uint64_t)on), 0, 0); }
static void pt_forget(int state)
{
	for (int i = 0; i < PT_FIELDS; ++i) { s_f[i] = (UiValue){0}; s_is[i] = 0; }
	s_made = 0; s_movie = 0;
	PT_WRITE(cover, 0); PT_WRITE(state, state);
}

void pt_gfx(void* movie)
{
	static int at = -1;
	static char html[PTL_HTML];
	if (at == g_frame) return; /* the hook runs ~13 times a frame */
	at = g_frame;
	PT_WRITE(ticks, g_pt.ticks + 1);
	if (s_movie && s_movie != movie) pt_forget(0); /* another movie: the old one took our fields with it */
	const PtlList* L = ptl_take(&g_ptSwap);
	int left = PT_STEP;
	if (L->mode == PTL_GONE) { /* the bridge is quiet: all off the movie, the top ones first */
		if (!s_movie) return;
		for (; s_made && left; --left) {
			UiValue* f = &s_f[--s_made];
			pt_visible(movie, s_made, 0);
			PT_INVOKE(movie, UI_ROOT, 0, "removeChild", f, 1);
			*f = (UiValue){0}; s_is[s_made] = 0;
		}
		if (!s_made) pt_forget(2);
		return;
	}
	if (g_pt.state < 0) return; /* it failed on this movie: the rectangles draw them */
	if (s_made < PT_FIELDS) {
		if (L->mode != PTL_SHOWN && !s_movie) return;
		s_movie = movie;
		for (; s_made < PT_FIELDS && left; --left) {
			new_field(movie, &s_f[s_made]);
			if (!s_f[s_made].type) { /* the ones made stay hidden until the bridge goes */
				PT_WRITE(state, -1);
				return;
			}
			s_made++;
		}
		if (s_made < PT_FIELDS) return;
		PT_WRITE(state, 1);
	}
	int dark = PT_READ(dark);
	if (dark != (int)s_is[0]) {
		rect(movie, &s_f[0], 0, 0.0, 0.0, 3840.0, 2160.0, (double)dark / 255.0);
		pt_visible(movie, 0, dark != 0);
		s_is[0] = (uint32_t)dark;
		PT_WRITE(cover, dark);
	}
	int show = L->mode == PTL_SHOWN, i = 1;
	for (; i < PT_FIELDS && left; ++i) {
		int b = i - 1, t = b - PTL_BARS;
		uint32_t want = !show ? 0 : t < 0 ? (b < L->bars ? ptl_bar_hash(&L->bar[b]) : 0) : t < L->texts ? ptl_text_hash(L, &L->text[t]) : 0;
		if (want == s_is[i]) continue;
		if (want && t < 0) {
			const PtlBar* B = &L->bar[b];
			rect(movie, &s_f[i], B->r << 16 | B->g << 8 | B->b, B->x, B->y, B->w, B->h, (double)B->a / 255.0);
		} else if (want) {
			const PtlText* T = &L->text[t];
			ptl_html(L, T, g_font[1], html, sizeof html);
			center_text(movie, &s_f[i], html, T->x - 2.0, T->w + 4.0, T->y, T->size ? (double)T->size * 1.5 : 60.0);
		}
		if (!want != !s_is[i]) pt_visible(movie, i, want != 0);
		s_is[i] = want;
		if (want) --left; /* hiding is cheap: all at once */
	}
	if (i == PT_FIELDS) PT_WRITE(serial, L->serial);
}
