#ifndef LEONIDA_NP_FX_H
#define LEONIDA_NP_FX_H
/* XEL port, step 2: map marks (SXB1 CMD 57), ground markers (58), seats (59), weapon removal (60), as the bridge's effects.rs
 * decides them. No game calls here, so tests/fx_test.c runs it on a PC. Without a word from the bridge for NPX_LIFE frames
 * everything made is taken away again. */
#include <stdint.h>
#define NPX_LIFE 150 /* ~5 s; the bridge sends each thing again every second */
#define NPX_MARKS 100
#define NPX_GROUND 16
#define NPX_SEATS 16 /* the driver's and 15 more */

typedef struct { uint8_t beam, len; uint32_t style, sprite, tint; float p[3]; char label[33]; } NpxMark;
typedef struct { NpxMark m[NPX_MARKS]; uint8_t serial, total, got, any, ready; int at; } NpxMarks;
typedef struct { uint32_t model, colour; float p[3], r[3], scale, alpha; } NpxGround; /* 40 bytes, as on the wire */
_Static_assert(sizeof(NpxGround) == 40, "ground marker on the wire");
typedef struct { NpxGround g[NPX_GROUND]; uint8_t n; int at; } NpxGrounds;
typedef struct { uint8_t live, serial, action, done, result; int8_t seat; uint32_t car, taken; int at, tryAt; } NpxSeat;
typedef struct { uint8_t live, any, serial, result; uint32_t ask; int at, lookAt; } NpxWeapon;

static inline float npx_f(const uint8_t* b) { float f; __builtin_memcpy(&f, b, 4); return f; }
static inline uint32_t npx_u(const uint8_t* b) { uint32_t u; __builtin_memcpy(&u, b, 4); return u; }
static inline int npx_ok(const float* p) { for (int i = 0; i < 3; ++i) if (!(p[i] > -100001.f && p[i] < 100001.f)) return 0; return 1; }
static inline int npx_old(int frame, int at) { return frame - at > NPX_LIFE || frame < at; }
static inline uint32_t npx_hash(const NpxMark* m) /* another look is another blip */
{
	uint32_t h = 2166136261u;
	const uint32_t v[4] = {m->beam, m->style, m->sprite, m->tint};
	for (int i = 0; i < 16; ++i) h = (h ^ ((const uint8_t*)v)[i]) * 16777619u;
	for (int i = 0; i < m->len; ++i) h = (h ^ (uint8_t)m->label[i]) * 16777619u;
	return h ? h : 1;
}

/* 1 taken, 0 bad. Parts come in order; a lost one leaves `ready` 0 and the bridge, not told the serial, sends all again */
static inline int npx_marks_take(NpxMarks* M, const uint8_t* b, int n, int frame)
{
	if (n < 10 || b[7] > NPX_MARKS) return 0;
	int serial = b[6], total = b[7], first = b[8], count = b[9], at = 10;
	if (!count && total) { if (M->any && serial == M->serial) M->at = frame; return 1; } /* they stand */
	if (!M->any || serial != M->serial || first == 0) { if (!(M->any && serial == M->serial && M->ready)) { M->ready = 0; M->got = 0; } M->serial = (uint8_t)serial; M->total = (uint8_t)total; M->any = 1; }
	M->at = frame;
	if (!total) { M->ready = 1; M->got = 0; return n == 10; }
	if (M->ready || first != M->got || total != M->total) return 1;
	for (int i = 0; i < count; ++i) {
		if (at + 26 > n || first + i >= total) return 0;
		NpxMark m = {.beam = b[at], .style = npx_u(b + at + 1), .sprite = npx_u(b + at + 5), .tint = npx_u(b + at + 9), .len = b[at + 25]};
		for (int k = 0; k < 3; ++k) m.p[k] = npx_f(b + at + 13 + 4 * k);
		at += 26;
		if (m.beam > 2 || m.len > 32 || at + m.len > n || !npx_ok(m.p)) return 0;
		for (int k = 0; k < m.len; ++k) m.label[k] = b[at + k] >= 0x20 && b[at + k] < 0x7f && b[at + k] != '~' && b[at + k] != '<' ? (char)b[at + k] : '?';
		at += m.len;
		M->m[M->got++] = m;
	}
	if (M->got == M->total) M->ready = 1;
	return at == n;
}
static inline int npx_ground_take(NpxGrounds* G, const uint8_t* b, int n, int frame)
{
	if (n < 7 || b[6] > NPX_GROUND || n != 7 + 40 * b[6]) return 0;
	for (int i = 0; i < b[6]; ++i) {
		NpxGround g;
		__builtin_memcpy(&g, b + 7 + 40 * i, 40);
		if (!npx_ok(g.p) || !npx_ok(g.r) || !(g.scale >= 0.05f && g.scale <= 20.f) || !(g.alpha >= 0.f && g.alpha <= 1.f)) return 0;
	}
	__builtin_memcpy(G->g, b + 7, (unsigned)(40 * b[6]));
	G->n = b[6]; G->at = frame;
	return 1;
}
static inline int npx_seat_take(NpxSeat* s, const uint8_t* b, int n, int frame)
{
	if (n != 17 || b[7] > 2 || (int8_t)b[8] < -2 || (int8_t)b[8] >= NPX_SEATS - 1) return 0;
	if (!s->live || b[6] != s->serial) { s->done = 0; s->result = 0; s->tryAt = frame; }
	s->serial = b[6]; s->action = b[7]; s->seat = (int8_t)b[8]; s->car = npx_u(b + 9); s->taken = npx_u(b + 13);
	s->live = 1; s->at = frame;
	return 1;
}
static inline int npx_weapon_take(NpxWeapon* w, const uint8_t* b, int n, int frame)
{
	if (n != 11) return 0;
	uint32_t hash = npx_u(b + 7);
	if (!w->any || b[6] != w->serial) { w->ask = hash; w->result = 0; }
	if (!w->live) w->lookAt = frame;
	w->serial = b[6]; w->any = 1; w->live = 1; w->at = frame;
	return 1;
}
/* who: for each seat from the driver's on, 0 nobody, 1 someone else, 2 our player. The seat to take, or -10 in place,
 * -11 no such seat, -12 nothing free now. want -2: the first free passenger seat. taken: bit 0 the driver's. */
static inline int npx_seat_pick(int want, const uint8_t* who, int passengers, uint32_t taken)
{
	if (passengers > NPX_SEATS - 1) passengers = NPX_SEATS - 1;
	if (want >= passengers) return -11;
	for (int s = -1; s < passengers; ++s) if (who[s + 1] == 2 && (want == -2 || want == s)) return -10;
	for (int s = want == -2 ? 0 : want; s < (want == -2 ? passengers : want + 1); ++s) if (!who[s + 1] && !(taken & 1u << (s + 1))) return s;
	return -12;
}
#endif
