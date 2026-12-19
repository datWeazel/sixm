/* M15b76: label.set: words a server's script puts at a place in the world (CMD 74). The bridge picks the nearest in range and
 * says the whole list when it changes and each half second; quiet for NPL_LIFE frames, and they go. No game calls here
 * (tests/label_test.c); np_label.inc draws.
 * SXB1, 9, 74, u8 n (0 to 6), then each: f32 x, y, z, range, u8 r, g, b, u8 size in hundredths, u8 length (1 to 24), ASCII */
#ifndef NP_LABEL_H
#define NP_LABEL_H
#include <stdint.h>
#define NPL_MOST 6
#define NPL_CHARS 24
#define NPL_LIFE 90
typedef struct { float at[3], range; uint8_t rgb[3], size, n; char text[NPL_CHARS]; } NpLabel;
typedef struct { NpLabel l[NPL_MOST]; int n, seen; } NpLabels;

/* the whole packet; 1: taken. A bad one changes nothing */
static inline int npl_take(NpLabels* L, const uint8_t* b, int n, int frame)
{
	if (n < 7 || b[6] > NPL_MOST) return 0;
	NpLabel got[NPL_MOST];
	int at = 7;
	for (int i = 0; i < b[6]; ++i) {
		if (n - at < 21) return 0;
		NpLabel* g = &got[i];
		__builtin_memcpy(g->at, b + at, 12);
		__builtin_memcpy(&g->range, b + at + 12, 4);
		__builtin_memcpy(g->rgb, b + at + 16, 3);
		g->size = b[at + 19];
		g->n = b[at + 20];
		at += 21;
		if (!g->n || g->n > NPL_CHARS || n - at < g->n || g->size < 50 || g->size > 200) return 0;
		for (int k = 0; k < 3; ++k) if (!(g->at[k] > -100100.f && g->at[k] < 100100.f)) return 0;
		if (!(g->range > 0.f && g->range <= 50.f)) return 0;
		for (int k = 0; k < g->n; ++k) g->text[k] = b[at + k] >= 32 && b[at + k] < 127 ? (char)b[at + k] : '?';
		at += g->n;
	}
	if (at != n) return 0;
	for (int i = 0; i < b[6]; ++i) L->l[i] = got[i];
	L->n = b[6];
	L->seen = frame;
	return 1;
}
static inline void npl_quiet(NpLabels* L, int frame) { if (L->n && (frame - L->seen > NPL_LIFE || frame < L->seen)) L->n = 0; }
#endif
