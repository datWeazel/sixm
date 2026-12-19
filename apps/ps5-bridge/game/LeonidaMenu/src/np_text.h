#ifndef LEONIDA_NP_TEXT_H
#define LEONIDA_NP_TEXT_H
/* XEL port: the scripts' panels as a list of bars and texts for the game's HUD movie (3840 x 2160), and the way that
 * list gets from the net tick to the HUD hook, which is another thread: three lists, one swapped in the middle, no locks.
 * No game calls here, so tests/text_test.c runs it on a PC. Same sums as panel_draw (np_ui.inc): a letter is 4 units
 * wide, a row 8 high. */
#include <stdint.h>

#define PTL_U 7.296f     /* one unit: 0.0019 of the width */
#define PTL_BARS 64
#define PTL_TEXTS 96
#define PTL_ARENA 4096
#define PTL_SIZE 45
#define PTL_HTML 4200    /* the longest text: 11 runs of 48 letters, all of them &quot; */

typedef struct { int16_t x, y, w, h; uint8_t r, g, b, a; } PtlBar;
typedef struct { int16_t x, y, w; uint16_t at; uint8_t runs, right, size; } PtlText; /* right: 1 right, 2 middle; size 0: PTL_SIZE */ /* at: runs of r, g, b, len, letters */
enum { PTL_GONE, PTL_HIDDEN, PTL_SHOWN };
typedef struct { uint8_t mode, bars, texts; uint16_t used; uint32_t serial; PtlBar bar[PTL_BARS]; PtlText text[PTL_TEXTS]; uint8_t arena[PTL_ARENA]; } PtlList;

/* ---- handing it over ---- */
typedef struct { PtlList l[3]; uint8_t mid, w, r; } PtlSwap; /* start with mid 1, w 0, r 2 */
static inline PtlList* ptl_back(PtlSwap* s) { return &s->l[s->w]; }
static inline void ptl_give(PtlSwap* s) { s->w = __atomic_exchange_n(&s->mid, (uint8_t)(s->w | 4), __ATOMIC_ACQ_REL) & 3; }
static inline const PtlList* ptl_take(PtlSwap* s)
{
	if (__atomic_load_n(&s->mid, __ATOMIC_ACQUIRE) & 4) s->r = __atomic_exchange_n(&s->mid, s->r, __ATOMIC_ACQ_REL) & 3;
	return &s->l[s->r];
}

/* ---- making it ---- */
static inline int ptl_bar(PtlList* L, float x, float y, float w, float h, int r, int g, int b, int a)
{
	if (L->bars >= PTL_BARS) return 0;
	L->bar[L->bars++] = (PtlBar){(int16_t)(x + .5f), (int16_t)(y + .5f), (int16_t)(w + .5f), (int16_t)(h + .5f), (uint8_t)r, (uint8_t)g, (uint8_t)b, (uint8_t)a};
	return 1;
}
/* bytes of one whole UTF-8 letter, 0: broken */
static inline int ptl_utf8(const uint8_t* t, int left)
{
	int n = t[0] < 0x80 ? 1 : t[0] >= 0xc2 && t[0] < 0xe0 ? 2 : t[0] >= 0xe0 && t[0] < 0xf0 ? 3 : t[0] >= 0xf0 && t[0] < 0xf5 ? 4 : 0;
	if (!n || n > left) return 0;
	for (int i = 1; i < n; ++i) if ((t[i] & 0xc0) != 0x80) return 0;
	if ((t[0] == 0xe0 && t[1] < 0xa0) || (t[0] == 0xed && t[1] >= 0xa0) || (t[0] == 0xf0 && t[1] < 0x90) || (t[0] == 0xf4 && t[1] >= 0x90)) return 0;
	return n;
}
static inline int ptl_letters(const NpSpan* S)
{
	int n = 0;
	for (int i = 0; i < S->len; ++i) n += (S->t[i] & 0xc0) != 0x80;
	return n;
}
static inline int ptl_row(PtlList* L, const NpRow* R, int cols, float x0, float ry)
{
	PtlText* T = 0;
	int end = 0, start = 0; /* columns of the text so far */
	for (int s = 0; s < R->n; ++s) {
		const NpSpan* S = &R->s[s];
		int col = S->col, letters = ptl_letters(S);
		if (!letters || col >= cols) continue;
		/* a word may be longer than its columns: these letters are narrower. */
		/* words that follow each other are one text (these letters are narrower than a column); others stand alone */
		int gap = col - end, own = !T || gap < 0 || gap > 1 || (gap == 1 && col + letters >= cols - 1);
		float left = x0 + (float)(2 + col * 4) * PTL_U;
		if (own) {
			if (L->texts >= PTL_TEXTS) return 0;
			if (T) { T->right = 0; if (col > start) T->w = (int16_t)(left - (float)T->x); } /* what is too long ends where the next starts */
			T = &L->text[L->texts++];
			*T = (PtlText){(int16_t)(left + .5f), (int16_t)(ry + 2.5f * PTL_U - 30.f), 0, L->used, 0, 0};
			start = col;
		}
		if (L->used + 5 + S->len > PTL_ARENA) return 0;
		uint8_t* q = L->arena + L->used;
		q[0] = S->r; q[1] = S->g; q[2] = S->b;
		int n = 0, k = 0, i = 0;
		if (!own && gap == 1) q[4 + n++] = ' ';
		while (i < S->len && k < letters) {
			int l = ptl_utf8((const uint8_t*)S->t + i, S->len - i);
			if (!l) { q[4 + n++] = '?'; ++i; while (i < S->len && (S->t[i] & 0xc0) == 0x80) ++i; }
			else if ((uint8_t)S->t[i] < 32 || S->t[i] == 127) { q[4 + n++] = ' '; ++i; }
			else while (l--) q[4 + n++] = (uint8_t)S->t[i++];
			++k;
		}
		q[3] = (uint8_t)n;
		L->used = (uint16_t)(L->used + 4 + n);
		T->runs++;
		end = col + letters < cols ? col + letters : cols;
		T->right = start > 1 && col + letters >= cols - 1 && col + letters <= cols; /* values stand at the right edge, as on PC */
		T->w = (int16_t)(x0 + (float)(2 + cols * 4) * PTL_U - (float)T->x);
		if (T->right) T->w = (int16_t)((float)T->w - (float)(cols - end) * 4.f * PTL_U);
	}
	return 1;
}
/* 0: it doesn't fit (then the rectangles draw it) */
static inline int ptl_panel(PtlList* L, const NpPanel* P, int sf)
{
	if (!P->on || !P->nrows) return 1;
	int cols = P->cols ? P->cols : 32, n = P->nrows > NP_PROWS ? NP_PROWS : P->nrows, start = 0;
	if (cols > 48) cols = 48;
	if (n > NP_VROWS) { /* keep the selected row in sight */
		int sel = 0;
		for (int i = 0; i < n; ++i) if (P->row[i].band == 2) { sel = i; break; }
		start = sel - NP_VROWS / 2;
		if (start > n - NP_VROWS) start = n - NP_VROWS;
		if (start < 0) start = 0;
		n = NP_VROWS;
	}
	const float u = PTL_U;
	float w = (float)(cols * 4 + 4) * u, h = (float)(n * 8 + 3) * u, x0 = sf ? 3840.f - 115.2f - w : 115.2f, y0 = sf ? 108.f : 432.f;
	int ok = ptl_bar(L, x0, y0, w, h, 23, 21, 32, 215) & ptl_bar(L, x0, y0, u, h, 235, 144, 154, 247);
	for (int k = 0; k < n && ok; ++k) {
		const NpRow* R = &P->row[start + k];
		float ry = y0 + (float)(2 + k * 8) * u;
		if (R->band == 2) ok = ptl_bar(L, x0 + u, ry - u, w - u, 7 * u, 60, 48, 70, 240);
		int key = R->band - NP_BAND_KEY;
		if (key >= 0 && key < R->n && R->s[key].col < cols) ok = ptl_bar(L, x0 + (float)(R->s[key].col * 4) * u, ry - u, (float)(ptl_letters(&R->s[key]) * 4 + 3) * u, 7 * u, 150, 70, 105, 250);
		if (R->band == 3) ok = ptl_bar(L, x0 + 2 * u, ry + 2 * u, w - 4 * u, 4.f, 120, 110, 130, 200);
		else if (ok) ok = ptl_row(L, R, cols, x0, ry);
	}
	return ok;
}
static inline int ptl_make(PtlList* L, const NpPanel* left, const NpPanel* right, int mode, uint32_t serial)
{
	L->mode = (uint8_t)mode; L->serial = serial; L->bars = L->texts = 0; L->used = 0;
	if (mode != PTL_SHOWN || (ptl_panel(L, left, 0) && ptl_panel(L, right, 1))) return 1;
	L->mode = PTL_HIDDEN;
	return 0;
}

/* ---- showing it ---- */
static inline uint32_t ptl_hash(uint32_t h, const void* p, int n) { for (const uint8_t* b = p; n--; ++b) h = (h ^ *b) * 16777619u; return h; }
static inline uint32_t ptl_bar_hash(const PtlBar* b) { return ptl_hash(2166136261u, b, sizeof *b) | 1; } /* 0: not shown */
static inline uint32_t ptl_text_hash(const PtlList* L, const PtlText* t)
{
	uint32_t h = ptl_hash(ptl_hash(2166136261u, t, 6), &t->runs, 3);
	const uint8_t* q = L->arena + t->at;
	for (int i = 0; i < t->runs; ++i) { h = ptl_hash(h, q, 4 + q[3]); q += 4 + q[3]; }
	return h | 1;
}
typedef struct { char *at, *end; } PtlOut;
static inline void ptl_s(PtlOut* o, const char* s) { while (*s && o->at < o->end) *o->at++ = *s++; }
static inline void ptl_html(const PtlList* L, const PtlText* t, int font, char* out, int max)
{
	static const char hex[] = "0123456789ABCDEF";
	PtlOut o = {out, out + max - 1};
	char f[12];
	int n = 0;
	for (uint32_t v = (uint32_t)font, d = 1000000000u, on = 0; d; d /= 10) { uint32_t k = v / d % 10; if (k || on || d == 1) { f[n++] = (char)('0' + k); on = 1; } }
	f[n] = 0;
	ptl_s(&o, t->right == 2 ? "<p align=\"center\"><font face=\"$font" : t->right ? "<p align=\"right\"><font face=\"$font" : "<p align=\"left\"><font face=\"$font"); ptl_s(&o, f);
	int z = t->size ? t->size : PTL_SIZE;
	char zt[4] = {(char)('0' + z / 100), (char)('0' + z / 10 % 10), (char)('0' + z % 10), 0};
	ptl_s(&o, "\" size=\""); ptl_s(&o, zt); ptl_s(&o, "\">");
	const uint8_t* q = L->arena + t->at;
	for (int i = 0; i < t->runs; ++i) {
		char c[8] = {'#', hex[q[0] >> 4], hex[q[0] & 15], hex[q[1] >> 4], hex[q[1] & 15], hex[q[2] >> 4], hex[q[2] & 15], 0};
		ptl_s(&o, "<font color=\""); ptl_s(&o, c); ptl_s(&o, "\">");
		for (int k = 0; k < q[3]; ++k) {
			char l[2] = {(char)q[4 + k], 0};
			ptl_s(&o, l[0] == '&' ? "&amp;" : l[0] == '<' ? "&lt;" : l[0] == '>' ? "&gt;" : l[0] == '"' ? "&quot;" : l);
		}
		ptl_s(&o, "</font>");
		q += 4 + q[3];
	}
	ptl_s(&o, "</font></p>");
	*o.at = 0;
}
#endif
