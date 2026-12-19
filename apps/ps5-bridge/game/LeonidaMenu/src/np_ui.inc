/* ---- M15b: no companion page needed ----
 * - the server scripts' panels (the chat box, the ped menu, the race HUD) drawn on the TV with the game's own
 *   rectangles, in SixM's bitmap font;
 * - player 1's buttons sent to the bridge (PAD), so the scripts' controller shortcuts work;
 * - when a script wants typing (CAPTURE with typing), the PS5's own keyboard (sceImeDialog) opens and what was
 *   typed goes back to the bridge (TEXT, type 12).
 *
 * The font (glyph) and the stroke merging (strokes) are from SixM, mods/sixm/src/nameplates.rs
 * (https://github.com/traidy2222/sixm, GPL-3.0-or-later), ported to C; the glyphs marked "M15b" were added here. */

#define NP_RECT_ROOM 380 /* the game's draw list holds 400 a frame: leave the rest to it */
#define NP_GET_ASPECT 0x6f82ae0u /* F9F0FE6C20641BA6 GET_ASPECT_RATIO */
#define NP_IME_BLOCK 0x9200000700ul /* the loader puts libSceImeDialog's entry points here */
#define NP_IME_MAGIC 0x31474c44454d49ull /* "IMEDLG1" */

int duo_p1_pad(uint32_t* buttons);
int32_t duo_user1(void);
void np_suppress_menu(void);
#include "np_mask.h"
#include "np_panel.h"

typedef struct { uint64_t magic; uintptr_t init, status, result, term, abort_; } NpIme;

static NpPanel s_pan[2];
extern int32_t g_ui_active, g_open;
static int s_panGen; /* XEL port: counts changes */
static int s_ptUp, s_ptHide; /* np_panel_text.inc */
static float s_aspect;
static int s_capture, s_typing, s_captureTick, s_ime, s_imeLogs, s_imeMissing;
static uint32_t s_padLast;
static int s_padTick;
static uint16_t s_imeBuf[128] __attribute__((aligned(16)));
static uint8_t s_imeParam[0x100] __attribute__((aligned(16)));
static uint16_t s_imeTitle[40] = {'S', 'a', 'y', 0}; /* XEL port: CAPTURE says what is typed */
/* SixM's named tones: plain, heading, dim, value, good, warn, accent, red */
static const uint8_t k_tone[8][3] = {{255, 246, 236}, {235, 144, 154}, {150, 145, 160}, {255, 205, 188},
                                     {120, 220, 140}, {255, 200, 90},  {235, 144, 154}, {240, 90, 90}};

static void panel_take(const uint8_t* b, int n)
{
	if (n < 13 || b[5] > 1) { s_bad++; return; }
	NpPanel* P = &s_pan[b[5]];
	s_panGen++;
	uint16_t serial = (uint16_t)(b[6] | b[7] << 8);
	int parts = b[9], first = b[11], rows = b[12];
	if (!parts) { P->on = 0; P->serial = serial; return; }
	if (serial != P->serial || !P->on) P->nrows = 0;
	P->serial = serial;
	P->on = 1;
	P->cols = b[10];
	int at = 13;
	for (int r = 0; r < rows; ++r) {
		if (at + 2 > n) { s_bad++; return; }
		int idx = first + r;
		NpRow* R = idx < NP_PROWS ? &P->row[idx] : 0;
		int ns = b[at + 1];
		if (R) { R->band = b[at]; R->n = 0; }
		at += 2;
		for (int k = 0; k < ns; ++k) {
			if (at + 2 > n) { s_bad++; return; }
			int col = b[at], tone = b[at + 1], rr, gg, bb;
			at += 2;
			if (tone == 255) {
				if (at + 3 > n) { s_bad++; return; }
				rr = b[at]; gg = b[at + 1]; bb = b[at + 2];
				at += 3;
			} else { rr = k_tone[tone & 7][0]; gg = k_tone[tone & 7][1]; bb = k_tone[tone & 7][2]; }
			if (at + 1 > n) { s_bad++; return; }
			int len = b[at++];
			if (at + len > n) { s_bad++; return; }
			if (R && R->n < NP_PSPANS) {
				NpSpan* S = &R->s[R->n++];
				int l = len < NP_SPANT ? len : NP_SPANT;
				S->col = (uint8_t)col; S->r = (uint8_t)rr; S->g = (uint8_t)gg; S->b = (uint8_t)bb; S->len = (uint8_t)l;
				for (int i = 0; i < l; ++i) S->t[i] = (char)b[at + i];
			}
			at += len;
		}
		if (R && idx + 1 > P->nrows) P->nrows = (uint8_t)(idx + 1);
	}
}

/* SixM's bitmap font: each number is one 3-bit row */
static void glyph(uint8_t c, uint8_t g[5])
{
	static const struct { char c; uint8_t r[5]; } k[] = {
	    {'P', {6, 5, 6, 4, 4}}, {'l', {4, 4, 4, 4, 3}}, {'a', {0, 6, 1, 7, 7}}, {'y', {0, 5, 7, 1, 6}},
	    {'e', {0, 2, 7, 4, 3}}, {'r', {0, 0, 6, 5, 4}}, {'[', {6, 4, 4, 4, 6}}, {']', {3, 1, 1, 1, 3}},
	    {'0', {7, 5, 5, 5, 7}}, {'1', {2, 6, 2, 2, 7}}, {'2', {7, 1, 7, 4, 7}}, {'3', {7, 1, 3, 1, 7}},
	    {'4', {5, 5, 7, 1, 1}}, {'5', {7, 4, 7, 1, 7}}, {'6', {7, 4, 7, 5, 7}}, {'7', {7, 1, 1, 1, 1}},
	    {'8', {7, 5, 7, 5, 7}}, {'9', {7, 5, 7, 1, 7}}, {'A', {2, 5, 7, 5, 5}}, {'B', {6, 5, 6, 5, 6}},
	    {'C', {3, 4, 4, 4, 3}}, {'D', {6, 5, 5, 5, 6}}, {'E', {7, 4, 6, 4, 7}}, {'F', {7, 4, 6, 4, 4}},
	    {'G', {3, 4, 5, 5, 3}}, {'H', {5, 5, 7, 5, 5}}, {'I', {7, 2, 2, 2, 7}}, {'J', {1, 1, 1, 5, 2}},
	    {'K', {5, 5, 6, 5, 5}}, {'L', {4, 4, 4, 4, 7}}, {'M', {5, 7, 7, 5, 5}}, {'N', {5, 7, 7, 7, 5}},
	    {'O', {2, 5, 5, 5, 2}}, {'Q', {2, 5, 5, 3, 1}}, {'R', {6, 5, 6, 5, 5}}, {'S', {3, 4, 2, 1, 6}},
	    {'T', {7, 2, 2, 2, 2}}, {'U', {5, 5, 5, 5, 7}}, {'V', {5, 5, 5, 5, 2}}, {'W', {5, 5, 7, 7, 5}},
	    {'X', {5, 5, 2, 5, 5}}, {'Y', {5, 5, 2, 2, 2}}, {'Z', {7, 1, 2, 4, 7}}, {'b', {4, 4, 6, 5, 6}},
	    {'c', {0, 0, 3, 4, 3}}, {'d', {1, 1, 3, 5, 3}}, {'f', {3, 2, 7, 2, 2}}, {'g', {0, 3, 5, 3, 6}},
	    {'h', {4, 4, 6, 5, 5}}, {'i', {2, 0, 2, 2, 2}}, {'j', {1, 0, 1, 5, 2}}, {'k', {4, 4, 5, 6, 5}},
	    {'m', {0, 0, 7, 7, 5}}, {'n', {0, 0, 6, 5, 5}}, {'o', {0, 0, 2, 5, 2}}, {'p', {0, 0, 6, 5, 6}},
	    {'q', {0, 0, 3, 5, 3}}, {'s', {0, 0, 3, 2, 6}}, {'t', {2, 7, 2, 2, 1}}, {'u', {0, 0, 5, 5, 3}},
	    {'v', {0, 0, 5, 5, 2}}, {'w', {0, 0, 5, 7, 7}}, {'x', {0, 0, 5, 2, 5}}, {'z', {0, 0, 7, 2, 7}},
	    {'-', {0, 0, 7, 0, 0}}, {'_', {0, 0, 0, 0, 7}}, {'.', {0, 0, 0, 0, 2}}, {'?', {6, 1, 2, 0, 2}},
	    {' ', {0, 0, 0, 0, 0}},
	    /* M15b: added for the scripts' panels */
	    {':', {0, 2, 0, 2, 0}}, {',', {0, 0, 0, 2, 4}}, {'!', {2, 2, 2, 0, 2}}, {'/', {1, 1, 2, 4, 4}},
	    {'#', {5, 7, 5, 7, 5}}, {'(', {1, 2, 2, 2, 1}}, {')', {4, 2, 2, 2, 4}}, {'>', {4, 2, 1, 2, 4}},
	    {'<', {1, 2, 4, 2, 1}}, {'+', {0, 2, 7, 2, 0}}, {'\'', {2, 2, 0, 0, 0}}, {'"', {5, 5, 0, 0, 0}},
	    {'=', {0, 7, 0, 7, 0}}, {'%', {5, 1, 2, 4, 5}}, {'*', {5, 2, 5, 0, 0}}, {'|', {2, 2, 2, 2, 2}},
	};
	for (unsigned i = 0; i < sizeof k / sizeof k[0]; ++i)
		if ((uint8_t)k[i].c == c) { for (int j = 0; j < 5; ++j) g[j] = k[i].r[j]; return; }
	g[0] = 6; g[1] = 1; g[2] = 2; g[3] = 0; g[4] = 2; /* '?' */
}

static int draw_room(void)
{
	int buf = (*(volatile uint8_t*)(uintptr_t)GAME_FRAME_BUFFER_INDEX & 1) != 0;
	volatile uint32_t* c = (volatile uint32_t*)(uintptr_t)(buf ? GAME_DRAW_COUNT_1 : GAME_DRAW_COUNT_0);
	return *c < NP_RECT_ROOM;
}

/* top-left x, y, width, height in screen fractions */
static int np_rect(float x, float y, float w, float h, int r, int g, int b, int a)
{
	if (!draw_room()) return 0;
	uint64_t args[10] = {UINT64_MAX, fs(x + w / 2), fs(y + h / 2), fs(w), fs(h), fs(0.f),
	                     (uint64_t)r, (uint64_t)g, (uint64_t)b, (uint64_t)a};
	(void)nat_call(NATIVE_0xC55C0C33D58CEC75, args, 10);
	return 1;
}

/* SixM's strokes(): adjacent pixels merged into one horizontal or vertical rectangle */
static int glyph_draw(uint8_t c, float x, float y, float dx, float dy, int r, int g, int b)
{
	uint8_t rows[5];
	glyph(c, rows);
	for (int yy = 0; yy < 5; ++yy)
		for (int xx = 0; xx < 3; ++xx) {
			int bit = 4 >> xx;
			if (!(rows[yy] & bit)) continue;
			int w = 0, h = 0;
			while (xx + w < 3 && (rows[yy] & (4 >> (xx + w)))) ++w;
			while (yy + h < 5 && (rows[yy + h] & bit)) ++h;
			if (w >= h) h = 1; else w = 1;
			for (int j = yy; j < yy + h; ++j)
				for (int i = xx; i < xx + w; ++i) rows[j] &= (uint8_t)~(4 >> i);
			if (!np_rect(x + xx * dx, y + yy * dy, w * dx, h * dy, r, g, b, 255)) return 0;
		}
	return 1;
}

static void panel_draw(int sf)
{
	NpPanel* P = &s_pan[sf];
	if (!P->on || !P->nrows) return;
	if (s_aspect == 0.f) {
		union { uint64_t u; float f; } a = {nat_call(NP_GET_ASPECT, (uint64_t[]){0}, 0)};
		s_aspect = (a.f >= 1.f && a.f <= 5.f) ? a.f : 16.f / 9.f;
	}
	if (s_ptUp || s_ptHide) return; /* XEL port: text of the HUD movie instead, or a menu is open */
	int cols = P->cols ? P->cols : 32;
	if (cols > 48) cols = 48;
	const float dx = 0.0019f, dy = dx * s_aspect;
	int n = P->nrows, start = 0;
	if (n > NP_VROWS) { /* keep the selected row in sight */
		int sel = 0;
		for (int i = 0; i < n; ++i) if (P->row[i].band == 2) { sel = i; break; }
		start = sel - NP_VROWS / 2;
		if (start > n - NP_VROWS) start = n - NP_VROWS;
		if (start < 0) start = 0;
		n = NP_VROWS;
	}
	float w = (cols * 4 + 4) * dx, h = (n * 8 + 3) * dy;
	float x0 = sf == 0 ? 0.03f : 1.f - 0.03f - w, y0 = sf == 0 ? 0.2f : 0.05f;
	if (!np_rect(x0, y0, w, h, 23, 21, 32, 215)) return;
	np_rect(x0, y0, dx, h, 235, 144, 154, 247);
	/* M15b28: the game draws at most ~400 rectangles a frame and this pixel font takes 2-4 per letter, so a full
	 * server list (~1000) runs out after about 3 rows. Bars first, then the selected row's text, then the rest from
	 * the top while room lasts: the selection is always shown (it vanished past row 4-5 before). */
	int selk = -1;
	for (int k = 0; k < n; ++k) {
		const NpRow* R = &P->row[start + k];
		float ry = y0 + (2 + k * 8) * dy;
		if (R->band == 2) { np_rect(x0 + dx, ry - dy, w - dx, 7 * dy, 60, 48, 70, 240); if (selk < 0) selk = k; }
		int key = R->band - NP_BAND_KEY;
		if (key >= 0 && key < R->n && R->s[key].col < cols) np_rect(x0 + R->s[key].col * 4 * dx, ry - dy, (R->s[key].len * 4 + 3) * dx, 7 * dy, 150, 70, 105, 250);
		if (R->band == 3) np_rect(x0 + 2 * dx, ry + 2 * dy, w - 4 * dx, dy * 0.5f, 120, 110, 130, 200);
	}
	for (int o = -1; o < n; ++o) {
		int k = o < 0 ? selk : o;
		if (k < 0 || (o >= 0 && k == selk)) continue;
		const NpRow* R = &P->row[start + k];
		float ry = y0 + (2 + k * 8) * dy;
		if (R->band == 3) continue;
		for (int s = 0; s < R->n; ++s) {
			const NpSpan* S = &R->s[s];
			int c0 = S->col, end = s + 1 < R->n && S[1].col > c0 && S[1].col < cols ? S[1].col : cols; /* XEL port: names may be longer than their column (the HUD text has the room) */
			for (int i = 0, ci = 0; i < S->len && c0 + ci < end; ++i) {
				uint8_t ch = (uint8_t)S->t[i];
				if (ch >= 0x80 && ch < 0xc0) continue; /* UTF-8: one '?' per character */
				if (ch >= 0x80) ch = '?';
				if (ch != ' ' && !glyph_draw(ch, x0 + (2 + (c0 + ci) * 4) * dx, ry, dx, dy, S->r, S->g, S->b)) return;
				++ci;
			}
		}
	}
}

static void send_text(int flags, const char* t, int len)
{
	static uint8_t m[8 + 200];
	if (len > 200) len = 200;
	m[0] = 'S'; m[1] = 'X'; m[2] = 'B'; m[3] = '1'; m[4] = 12;
	m[5] = (uint8_t)flags; m[6] = (uint8_t)len;
	for (int i = 0; i < len; ++i) m[7 + i] = (uint8_t)t[i];
	send_to_loader(m, 7 + len);
}

static void ime_open(void)
{
	const NpIme* f = (const NpIme*)NP_IME_BLOCK;
	if (f->magic != NP_IME_MAGIC || !f->init || !f->status || !f->result || !f->term) {
		if (!s_imeMissing++) duo_say("Net play: the PS5 keyboard is not available here");
		send_text(2, "", 0);
		return;
	}
	for (unsigned i = 0; i < sizeof s_imeParam; ++i) s_imeParam[i] = 0;
	for (unsigned i = 0; i < sizeof s_imeBuf / 2; ++i) s_imeBuf[i] = 0;
	uint8_t* p = s_imeParam; /* SceImeDialogParam */
	int32_t uid = duo_user1();
	uint32_t maxLen = 120, one = 1;
	float px = 960.f, py = 540.f;
	uintptr_t buf = (uintptr_t)s_imeBuf, title = (uintptr_t)s_imeTitle;
	__builtin_memcpy(p + 0x00, &uid, 4);     /* userId */
	__builtin_memcpy(p + 0x10, &one, 4);     /* enterLabel: Send */
	__builtin_memcpy(p + 0x24, &maxLen, 4);  /* maxTextLength */
	__builtin_memcpy(p + 0x28, &buf, 8);     /* inputTextBuffer */
	__builtin_memcpy(p + 0x30, &px, 4);
	__builtin_memcpy(p + 0x34, &py, 4);
	__builtin_memcpy(p + 0x38, &one, 4);     /* centred */
	__builtin_memcpy(p + 0x3c, &one, 4);
	__builtin_memcpy(p + 0x48, &title, 8);   /* title */
	int r = ((int (*)(void*, void*))f->init)(p, 0);
	if (s_imeLogs++ < 20) { char* q = ps(s_buf, "np: keyboard open, user "); q = px32(q, (uint32_t)uid); q = ps(q, " -> "); px32(q, (uint32_t)r); duo_log(s_buf); }
	if (r) { send_text(2, "", 0); return; }
	s_ime = 1;
}

static void ime_tick(void)
{
	if (!s_ime) return;
	const NpIme* f = (const NpIme*)NP_IME_BLOCK;
	int st = ((int (*)(void))f->status)();
	if (st == 1) return; /* running */
	int32_t res[8] = {0};
	int rr = st == 2 ? ((int (*)(void*))f->result)(res) : -1;
	((int (*)(void))f->term)();
	s_ime = 0;
	char t[200];
	int n = 0;
	for (int i = 0; i < 120 && s_imeBuf[i] && n < 196; ++i) { /* UTF-16 to UTF-8 */
		uint16_t c = s_imeBuf[i];
		if (c < 0x80) t[n++] = (char)c;
		else if (c < 0x800) { t[n++] = (char)(0xc0 | c >> 6); t[n++] = (char)(0x80 | (c & 63)); }
		else if (c >= 0xd800 && c < 0xe000) t[n++] = '?';
		else { t[n++] = (char)(0xe0 | c >> 12); t[n++] = (char)(0x80 | ((c >> 6) & 63)); t[n++] = (char)(0x80 | (c & 63)); }
	}
	int ok = st == 2 && rr == 0 && res[0] == 0;
	if (s_imeLogs++ < 20) { char* q = ps(s_buf, "np: keyboard closed, status "); q = pd(q, st); q = ps(q, " end "); q = pd(q, res[0]); q = ps(q, " chars "); pd(q, n); duo_log(s_buf); }
	send_text(ok ? 1 : 2, t, ok ? n : 0);
}

/* M15b60-keys: CMD 53 */
static void mask_take(const uint8_t* b, int n)
{
	static int logs;
	uint32_t old = g_npMask.mask;
	if (!npm_take(&g_npMask, b, n, npm_now())) { s_bad++; return; }
	if (g_npMask.mask != old && logs++ < 40) { char* q = ps(s_buf, "np: input mask "); pd(q, (int)g_npMask.mask); duo_log(s_buf); }
}

static void chords_take(const uint8_t* b, int n) { if (!npm_chords_take(&g_npChords, b, n, npm_now())) s_bad++; } /* XEL port: CMD 65 */

static void ui_tick(int frame)
{
	ime_tick();
	if (s_capture && frame - s_captureTick > 90) s_capture = s_typing = 0; /* the bridge refreshes it each second */
	if (s_capture && !s_ime) np_suppress_menu();
	uint32_t bt = 0;
	if (!s_ime && duo_p1_pad(&bt)) {
		/* XEL port: while the game's menu or Duo's is open its buttons are not the panels', nor the press that closes it:
		 * only once all are let go. The touchpad (talking) goes on. */
		static int menu;
		if (g_ui_active || g_open) menu = 1;
		else if (!(bt & 0xfff6)) menu = 0;
		if (menu) bt &= 0x100000;
		if (bt != s_padLast || frame - s_padTick >= 15 || frame < s_padTick) {
			uint8_t m[9] = {'S', 'X', 'B', '1', 10, 0, 0, 0, 0};
			__builtin_memcpy(m + 5, &bt, 4);
			send_to_loader(m, 9);
			s_padLast = bt;
			s_padTick = frame;
		}
	}
	if (!s_ime) { panel_draw(0); panel_draw(1); }
}

static void capture_take(const uint8_t* b, int n, int frame)
{
	int on = n > 6 && b[6], typing = n > 7 && b[7];
	if (on != s_capture || typing != s_typing) {
		char* q = ps(s_buf, "np: capture "); q = pd(q, on); q = ps(q, " typing "); pd(q, typing);
		duo_log(s_buf);
	}
	if (typing && !s_ime) { /* XEL port: u8 len, the field's name in ASCII; none: "Say" */
		int l = n > 8 && b[8] <= 39 && n >= 9 + b[8] ? b[8] : 0;
		for (int i = 0; i < l; ++i) s_imeTitle[i] = b[9 + i] >= 32 && b[9 + i] < 127 ? b[9 + i] : '?';
		if (!l) { s_imeTitle[0] = 'S'; s_imeTitle[1] = 'a'; s_imeTitle[2] = 'y'; l = 3; }
		s_imeTitle[l] = 0;
	}
	if (typing && !s_typing && !s_ime) ime_open();
	s_capture = on;
	s_typing = typing;
	s_captureTick = frame;
}
