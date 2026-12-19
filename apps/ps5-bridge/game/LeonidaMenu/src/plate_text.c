/* M15b76: shows plate_text.h's plates. Runs on the HUD hook only. */
#include "gfx.h"
#include "layout.h"
#include "globals.h"
#include "offsets.h"
#include "plate_text.h"

#define PLG_SET ((UiMemberFn)(uintptr_t)GAME_UI_SET_MEMBER)
PltSwap g_plt = {.mid = 1, .w = 0, .r = 2};
int32_t g_pltTicks, g_pltState;
static UiValue s_f[PLT_MOST][PLT_PARTS];
static struct { float at[4]; uint32_t look; int on; } s_c[PLT_MOST][PLT_PARTS];
static void* s_movie;
static int s_made, s_quiet;

static void plg_set(void* movie, UiValue* f, const char* name, uint32_t type, uint64_t bits)
{
	UiValue* v = UI_SCRATCH;
	*v = (UiValue){UINT64_MAX, UINT64_MAX, 0, type, 0, bits, 0};
	PLG_SET(movie, f->value, name, v, 0, 0);
}
static void plg_num(void* movie, UiValue* f, const char* name, double d) { union { double d; uint64_t u; } b = {.d = d}; plg_set(movie, f, name, 5, b.u); }
static void plg_on(void* movie, int k, int i, int on)
{
	if (s_c[k][i].on == on) return;
	s_c[k][i].on = on;
	plg_set(movie, &s_f[k][i], "visible", 2, (uint64_t)on);
}
void plate_gfx(void* movie)
{
	static int at = -1;
	static char html[PLT_HTML];
	if (at == g_frame) return; /* the hook runs ~13 times a frame */
	at = g_frame;
	__atomic_store_n(&g_pltTicks, g_pltTicks + 1, __ATOMIC_RELEASE);
	if (s_movie != movie) { /* another movie: the old one took our fields with it */
		for (int k = 0; k < PLT_MOST; ++k) for (int i = 0; i < PLT_PARTS; ++i) { s_f[k][i] = (UiValue){0}; s_c[k][i].on = 0; s_c[k][i].look = 0; }
		s_movie = movie; s_made = 0;
		__atomic_store_n(&g_pltState, 0, __ATOMIC_RELEASE);
	}
	s_quiet = plt_take(&g_plt) ? 0 : s_quiet < 1000 ? s_quiet + 1 : s_quiet;
	const PltList* L = &g_plt.l[g_plt.r];
	int n = s_quiet > PLT_QUIET ? 0 : L->n;
	if (g_pltState < 0) return;
	if (s_made < PLT_MOST * PLT_PARTS) { /* made the first time there is one, a few a frame */
		if (!n && !s_made) return;
		for (int left = 8; left && s_made < PLT_MOST * PLT_PARTS; --left, ++s_made) {
			UiValue* f = &s_f[s_made / PLT_PARTS][s_made % PLT_PARTS];
			new_field(movie, f);
			if (!f->type) { __atomic_store_n(&g_pltState, -1, __ATOMIC_RELEASE); return; }
		}
		if (s_made < PLT_MOST * PLT_PARTS) return;
		__atomic_store_n(&g_pltState, 1, __ATOMIC_RELEASE);
	}
	for (int k = 0; k < PLT_MOST; ++k) {
		const PltPlate* p = &L->p[k];
		for (int i = 0; i < PLT_PARTS; ++i) {
			float b[4];
			int rgb, text = i == 3;
			if (k >= n || !plt_box(p, i, p->h / 9.f, b, &rgb)) { plg_on(movie, k, i, 0); continue; }
			UiValue* f = &s_f[k][i];
			float* c = s_c[k][i].at;
			uint32_t look;
			if (text) {
				plt_html(p, g_font[2], html);
				look = 2166136261u;
				for (const char* q = html; *q; ++q) look = (look ^ (uint8_t)*q) * 16777619u;
				look ^= p->op;
				b[3] = (float)p->size * 1.5f; b[1] = p->y + (p->h - b[3]) * 0.5f;
			} else look = (uint32_t)rgb | (uint32_t)p->op << 24;
			look |= 1u << 31;
			if (look != s_c[k][i].look) {
				if (text) { plg_set(movie, f, "htmlText", 6, (uintptr_t)html); plg_num(movie, f, "alpha", p->op / 255.0); }
				else rect(movie, f, rgb, b[0], b[1], b[2], b[3], p->op / 255.0 * (i ? 0.97 : 0.91));
				s_c[k][i].look = look;
				if (text) c[0] = -1e9f, c[1] = -1e9f, c[2] = c[3] = -1.f; else for (int j = 0; j < 4; ++j) c[j] = b[j];
			}
			static const char* const name[4] = {"x", "y", "width", "height"};
			for (int j = 0; j < 4; ++j) if (c[j] != b[j]) { plg_num(movie, f, name[j], b[j]); c[j] = b[j]; }
			plg_on(movie, k, i, 1);
		}
	}
}
