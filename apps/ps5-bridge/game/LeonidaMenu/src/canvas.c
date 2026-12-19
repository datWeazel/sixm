/* XEL port, PC look: shows np_canvas.h's slots as Shapes of the HUD movie. Runs on the HUD hook only (from pt_gfx's place). */
#include "gfx.h"
#include "layout.h"
#include "globals.h"
#include "offsets.h"
#include "np_canvas.h"
#define CV_SET ((UiMemberFn)(uintptr_t)GAME_UI_SET_MEMBER)
#define CV_GET ((UiMemberFn)(uintptr_t)GAME_UI_GET_MEMBER)
#define CV_INVOKE ((UiInvokeFn)(uintptr_t)GAME_UI_INVOKE_METHOD)
#define CV_CREATE ((UiCreateFn)(uintptr_t)GAME_UI_CREATE_OBJECT)
#define CV_PER_FRAME 4
NpcShare g_cv;
void canvas_gfx(void* movie);
static UiValue s_shape[NPC_SLOTS], s_pen[NPC_SLOTS];
static uint32_t s_seen[3];
static void* s_movie;
static int s_made;

static UiValue cv_empty(void) { return (UiValue){UINT64_MAX, UINT64_MAX, 0, 0, 0, 0, 0}; }
static UiValue cv_number(double d) { union { double d; uint64_t u; } b = {.d = d}; return (UiValue){UINT64_MAX, UINT64_MAX, 0, 5, 0, b.u, 0}; }
typedef struct { void* movie; uintptr_t pen; } CvTo;
static void cv_draw(void* to, int what, const float* v)
{
	static const char* const name[] = {"clear", "beginFill", "endFill", "drawRect", "drawRoundRect", "moveTo", "lineTo", "curveTo", "lineStyle", "lineStyle"};
	static const uint8_t args[] = {0, 2, 0, 4, 6, 2, 2, 4, 3, 0};
	UiValue a[6];
	const CvTo* t = to;
	for (int i = 0; i < args[what]; ++i) a[i] = cv_number(v[i < 5 ? i : 4]); /* the round corner: as wide as high */
	CV_INVOKE(t->movie, t->pen, 0, name[what], args[what] ? a : 0, args[what]);
}
static void cv_visible(void* movie, int i, int on)
{
	UiValue* v = UI_SCRATCH;
	*v = (UiValue){UINT64_MAX, UINT64_MAX, 0, 2, 0, (uint64_t)on, 0};
	CV_SET(movie, s_shape[i].value, "visible", v, 0, 0);
}
static void cv_forget(int state)
{
	for (int i = 0; i < NPC_SLOTS; ++i) { s_shape[i] = s_pen[i] = (UiValue){0}; __atomic_store_n(&g_cv.done[i], 0, __ATOMIC_RELAXED); }
	s_seen[0] = s_seen[1] = s_seen[2] = 0;
	s_made = 0; s_movie = 0;
	__atomic_store_n(&g_cv.state, state, __ATOMIC_RELEASE);
}
void canvas_gfx(void* movie)
{
	static int at = -1;
	if (at == g_frame) return;
	at = g_frame;
	if (s_movie && s_movie != movie) cv_forget(0);
	int mode = __atomic_load_n(&g_cv.mode, __ATOMIC_ACQUIRE);
	if (!mode) {
		__atomic_store_n(&g_cv.r, __atomic_load_n(&g_cv.w, __ATOMIC_ACQUIRE), __ATOMIC_RELEASE);
		if (!s_movie) { if (g_cv.state) cv_forget(0); return; }
		for (int left = 8; s_made && left; --left) {
			--s_made;
			if (s_pen[s_made].type) CV_INVOKE(movie, s_pen[s_made].value, 0, "clear", 0, 0);
			CV_INVOKE(movie, UI_ROOT, 0, "removeChild", &s_shape[s_made], 1);
		}
		if (!s_made) cv_forget(0);
		return;
	}
	if (g_cv.state < 0) return;
	if (s_made < NPC_SLOTS) { /* in order, so that a higher slot stands over a lower one */
		s_movie = movie;
		for (int left = 12; left && s_made < NPC_SLOTS; --left) {
			UiValue *s = &s_shape[s_made], *p = &s_pen[s_made];
			*s = *p = cv_empty();
			if (!CV_CREATE(movie, s, "flash.display.Shape", 0, 0, 0)) { __atomic_store_n(&g_cv.state, -1, __ATOMIC_RELEASE); return; }
			cv_visible(movie, s_made, 0);
			CV_INVOKE(movie, UI_ROOT, 0, "addChild", s, 1);
			++s_made;
			if (!CV_GET(movie, s->value, "graphics", p, 0, 0)) { __atomic_store_n(&g_cv.state, -1, __ATOMIC_RELEASE); return; }
		}
		if (s_made < NPC_SLOTS) return;
		__atomic_store_n(&g_cv.state, 1, __ATOMIC_RELEASE);
	}
	for (int left = CV_PER_FRAME; left; --left) {
		uint32_t r = g_cv.r;
		if (r == __atomic_load_n(&g_cv.w, __ATOMIC_ACQUIRE)) break;
		const NpcMsg* m = &g_cv.q[r % NPC_RING];
		CvTo to = {movie, s_pen[m->slot].value};
		cv_draw(&to, NPC_CLEAR, 0);
		npc_run(m->b, m->len, cv_draw, &to);
		__atomic_store_n(&g_cv.done[m->slot], m->hash, __ATOMIC_RELEASE);
		__atomic_store_n(&g_cv.r, r + 1, __ATOMIC_RELEASE);
	}
	for (int w = 0; w < 3; ++w) {
		uint32_t want = mode == 2 ? __atomic_load_n(&g_cv.see[w], __ATOMIC_RELAXED) : 0;
		for (uint32_t d = want ^ s_seen[w]; d; d &= d - 1) {
			int i = w * 32 + __builtin_ctz(d);
			if (i < NPC_SLOTS) cv_visible(movie, i, want >> (i & 31) & 1);
		}
		s_seen[w] = want;
	}
}
