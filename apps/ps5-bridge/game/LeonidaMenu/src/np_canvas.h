/* XEL port, PC look: a drawing list the bridge makes (CMD 68) and the HUD movie shows as vector shapes. A slot is one
 * Shape; its drawing is a short stream of the ops below, at most NPC_MAX bytes. CMD 69 says which slots are seen. The
 * net tick puts streams in a ring, the HUD hook (another thread) draws them and leaves their hash: no locks, no list
 * kept twice. No game calls here, so tests/canvas_test.c runs it on a PC.
 * Ops: 1 r g b a: fill; 2 i16 x, y, u16 s: origin and scale (1/256 px a unit) for the paths; 3 i16 x, y, w, h: box;
 * 4 i16 x, y, w, h, u16 d: box with round corners; 5 u8 w (1/4 px), r, g, b: a line round what follows, 0: none; 0x40 i8 x, y: move; 0x80|n, n x (i8 x, y): lines;
 * 0xC0|n, n x (i8 cx, cy, x, y): curves. The screen is 3840 x 2160. */
#ifndef NP_CANVAS_H
#define NP_CANVAS_H
#include <stdint.h>
#define NPC_SLOTS 88
#define NPC_MAX 1200
#define NPC_RING 4
#define NPC_LIFE 100 /* frames without CMD 69: all off */
enum { NPC_CLEAR, NPC_FILL, NPC_END, NPC_BOX, NPC_ROUND, NPC_MOVE, NPC_LINE, NPC_CURVE, NPC_EDGE, NPC_NOEDGE };
typedef void (*NpcDraw)(void* to, int what, const float* v); /* FILL: colour, alpha */
typedef struct { uint16_t len; uint8_t slot; uint16_t hash; uint8_t b[NPC_MAX]; } NpcMsg;
typedef struct {
	NpcMsg q[NPC_RING];
	uint32_t w, r;             /* net tick writes w, HUD hook writes r */
	uint16_t done[NPC_SLOTS];  /* HUD hook: hash of what stands in each slot, 0: nothing */
	uint32_t see[3];           /* net tick: the slots to show */
	int32_t mode;              /* net tick: 0 gone, 1 hidden, 2 shown */
	int32_t state;             /* HUD hook: 0 nothing made, 1 shapes there, -1 could not make one */
} NpcShare;
static inline int npc_i16(const uint8_t* p) { return (int16_t)(p[0] | p[1] << 8); }
static inline uint16_t npc_hash(const uint8_t* p, int n) { uint32_t h = 2166136261u; while (n--) h = (h ^ *p++) * 16777619u; h ^= h >> 16; return (uint16_t)(h & 0xffff ? h : 1); }
/* 1: whole and drawn; 0: broken (what came before it was drawn). draw 0: only looks */
static inline int npc_run(const uint8_t* p, int n, NpcDraw draw, void* to)
{
	const uint8_t* e = p + n;
	float ox = 0, oy = 0, s = 1, v[5];
	int filled = 0, pen = 0;
#define NPC_PUT(k) do { if (draw) draw(to, k, v); } while (0)
	while (p < e) {
		int op = *p++, c = op & 63, left = (int)(e - p);
		if (op == 1) {
			if (left < 4) return 0;
			if (filled) NPC_PUT(NPC_END);
			v[0] = (float)(p[0] << 16 | p[1] << 8 | p[2]); v[1] = (float)p[3] / 255.f;
			NPC_PUT(NPC_FILL); filled = 1; pen = 0; p += 4;
		} else if (op == 2) {
			if (left < 6) return 0;
			ox = (float)npc_i16(p); oy = (float)npc_i16(p + 2); s = (float)(p[4] | p[5] << 8) / 256.f; pen = 0; p += 6;
		} else if (op == 3 || op == 4) {
			int k = op == 3 ? 8 : 10;
			if (left < k || !filled) return 0;
			for (int i = 0; i < k / 2; ++i) v[i] = (float)npc_i16(p + 2 * i);
			if (v[2] <= 0 || v[3] <= 0 || (op == 4 && v[4] < 0)) return 0;
			NPC_PUT(op == 3 ? NPC_BOX : NPC_ROUND); pen = 0; p += k;
		} else if (op == 5) {
			if (left < 4) return 0;
			v[0] = (float)p[0] / 4.f; v[1] = (float)(p[1] << 16 | p[2] << 8 | p[3]); v[2] = 1.f;
			NPC_PUT(p[0] ? NPC_EDGE : NPC_NOEDGE); p += 4;
		} else if (op == 0x40) {
			if (left < 2 || !filled) return 0;
			v[0] = ox + (float)(int8_t)p[0] * s; v[1] = oy + (float)(int8_t)p[1] * s;
			NPC_PUT(NPC_MOVE); pen = 1; p += 2;
		} else if (op >= 0x80) {
			int k = op >= 0xc0 ? 4 : 2;
			if (!c || left < c * k || !pen) return 0;
			for (; c--; p += k) {
				for (int i = 0; i < k; ++i) v[i] = (i & 1 ? oy : ox) + (float)(int8_t)p[i] * s;
				NPC_PUT(k == 2 ? NPC_LINE : NPC_CURVE);
			}
		} else return 0;
	}
	if (filled) NPC_PUT(NPC_END);
	return 1;
#undef NPC_PUT
}
/* net tick: CMD 68: u8 slot, stream. 1 taken (or no room: the bridge says it again), 0 broken */
static inline int npc_take(NpcShare* s, const uint8_t* b, int n)
{
	if (n < 7 || n - 7 > NPC_MAX || b[6] >= NPC_SLOTS || !npc_run(b + 7, n - 7, 0, 0)) return 0;
	uint32_t w = s->w;
	if (w - __atomic_load_n(&s->r, __ATOMIC_ACQUIRE) >= NPC_RING) return 1;
	NpcMsg* m = &s->q[w % NPC_RING];
	m->slot = b[6]; m->len = (uint16_t)(n - 7); m->hash = npc_hash(b + 7, n - 7);
	__builtin_memcpy(m->b, b + 7, (unsigned)(n - 7));
	__atomic_store_n(&s->w, w + 1, __ATOMIC_RELEASE);
	return 1;
}
/* CMD 69: u8 mode, u32 see[3] */
static inline int npc_see(NpcShare* s, const uint8_t* b, int n)
{
	if (n < 19 || b[6] > 2) return 0;
	for (int i = 0; i < 3; ++i) { uint32_t v; __builtin_memcpy(&v, b + 7 + 4 * i, 4); __atomic_store_n(&s->see[i], v, __ATOMIC_RELAXED); }
	__atomic_store_n(&s->mode, (int32_t)b[6], __ATOMIC_RELEASE);
	return 1;
}
#endif
