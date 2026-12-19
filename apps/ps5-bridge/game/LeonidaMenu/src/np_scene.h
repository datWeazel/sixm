#ifndef LEONIDA_NP_SCENE_H
#define LEONIDA_NP_SCENE_H
/* XEL port, step 5: a script's camera, our player hidden or turned (SXB1 CMD 63), and the people scripts place (CMD 64); the
 * bridge's scene.rs decides, PROTOCOL.md has the layouts. The rules are FasterMP's (script_cam.rs, ped_hide.rs,
 * race_organizers.rs). No game calls here, so tests/scene_test.c runs it on a PC. Without a word from the bridge for
 * NPS_LIFE frames everything is undone: the game's camera, our player seen and free, the people gone. */
#include <stdint.h>
#define NPSC_LIFE 150    /* ~5 s; the bridge speaks each half second */
#define NPSC_PEOPLE 16
#define NPSC_OLD 24      /* people on their way out */
#define NPSC_NEAR 120.f  /* made within, gone past NPSC_FAR */
#define NPSC_FAR 160.f
#define NPSC_SETTLE 45   /* frames free to find the ground, then held */
#define NPSC_RETRY 150
#define NPSC_OVERLAP 240 /* the longest an old one stays while the new one is made */
typedef struct { float x, y, z, pitch, heading, fov; } NpscShot; /* radians, fov degrees */
typedef struct {
	uint8_t live, on, hide, gen, serial, face, faceDone, faceSays; int at;
	NpscShot to, from; int since, easeMs, outMs, eased; float faceTo;
} NpScene;
typedef struct { float p[3], heading; uint32_t model[2], look; } NpscWant; /* 28 bytes, as on the wire */
_Static_assert(sizeof(NpscWant) == 28, "a placed person on the wire");
enum { NPSC_AWAY, NPSC_ASKED, NPSC_HERE, NPSC_FAILED };
typedef struct { NpscWant w; uint8_t st, held, plain; int since; uint32_t look; uint64_t ped[2]; } NpscOne; /* plain: its look would not load, the next try is without */
typedef struct { uint64_t ped[2]; int since; } NpscOld;
typedef struct {
	NpscOne one[NPSC_PEOPLE]; NpscOld old[NPSC_OLD];
	uint8_t serial, n, any, inFlight; int forOne, askedAt, at; /* forOne: whose the spawn in flight is, -1 nobody's any more */
} NpPeople;

static inline float npsc_f(const uint8_t* b) { float f; __builtin_memcpy(&f, b, 4); return f; }
static inline int npsc_num(float v, float most) { return v > -most && v < most; }
static inline float npsc_turn(float a, float b, float t)
{
	float d = b - a;
	for (int i = 0; i < 8 && d > 3.14159265f; ++i) d -= 6.28318531f;
	for (int i = 0; i < 8 && d < -3.14159265f; ++i) d += 6.28318531f;
	return a + d * t;
}
static inline NpscShot npsc_now(const NpScene* s, int frame)
{
	if (!s->eased || s->easeMs <= 0) return s->to;
	float t = (float)(frame - s->since) * (1000.f / 30.f) / (float)s->easeMs;
	if (t >= 1.f || t < 0.f) return s->to;
	float k = t * t * (3.f - 2.f * t);
	const NpscShot *a = &s->from, *b = &s->to;
	return (NpscShot){a->x + (b->x - a->x) * k, a->y + (b->y - a->y) * k, a->z + (b->z - a->z) * k, a->pitch + (b->pitch - a->pitch) * k, npsc_turn(a->heading, b->heading, k), b->fov};
}
/* shown: our camera is the one shown now (the next one eases from it) */
static inline int npsc_take(NpScene* s, const uint8_t* b, int n, int frame, int shown)
{
	if (n != 41) return 0;
	float v[6];
	for (int i = 0; i < 6; ++i) { v[i] = npsc_f(b + 9 + 4 * i); if (!npsc_num(v[i], i < 3 ? 100000.f : 1000.f)) return 0; }
	float turn = npsc_f(b + 37);
	int in = b[33] | b[34] << 8, out = b[35] | b[36] << 8, on = b[6] & 1;
	if (!npsc_num(turn, 100.f) || in > 10000 || out > 10000 || (on && !(v[5] >= 5.f && v[5] <= 130.f))) return 0;
	if (b[6] >> 2 != s->gen) shown = 0; /* dropped and set again in between: another camera */
	if (on && (!s->live || !s->on || b[7] != s->serial)) {
		s->eased = 0;
		if (shown && s->on && in) { s->from = npsc_now(s, frame); s->eased = 1; }
		s->to = (NpscShot){v[0], v[1], v[2], v[3], v[4], v[5]};
		s->since = frame; s->easeMs = in;
	}
	if (!s->live) s->faceDone = b[8]; /* an old turn is not made again for a new link */
	s->on = (uint8_t)on; s->hide = b[6] >> 1 & 1; s->gen = b[6] >> 2; s->serial = b[7]; s->outMs = out;
	s->face = b[8]; s->faceTo = turn;
	s->live = 1; s->at = frame;
	return 1;
}
static inline void npsc_quiet(NpScene* s, int frame) { if (s->live && (frame - s->at > NPSC_LIFE || frame < s->at)) { s->live = s->on = s->hide = 0; s->outMs = 0; s->face = s->faceDone; } }

/* ---- ped.hide ---- */
typedef struct { uint64_t ped[2]; int told; uint8_t on, again; } NpscHide;
/* me: our player where they may be hidden (on foot, alive, not being moved), else 0,0. 0 nothing, 1 hide ped, 2 show ped.
 * The one shown is forgotten by the caller (on = 0) once the game took it. */
static inline int npsc_hide(NpscHide* h, int asked, const uint64_t* me, int frame)
{
	int want = asked && (me[0] | me[1]);
	if (h->on && (!want || me[0] != h->ped[0] || me[1] != h->ped[1])) { h->again = 1; return 2; }
	if (!want || (h->on && !h->again && frame - h->told < 30 && frame >= h->told)) return 0;
	h->ped[0] = me[0]; h->ped[1] = me[1]; h->on = 1; h->again = 0; h->told = frame;
	return 1;
}

/* ---- people ---- */
typedef struct {
	int (*idle)(void);                                        /* the maker is free */
	void (*make)(const NpscWant* w, int plain);               /* asks for one */
	int (*made)(const NpscWant* w, uint64_t* ped, uint32_t* look); /* 1 here and surely ours, 0 not yet, -1 none will come */
	int (*exists)(const uint64_t* ped);
	void (*settle)(const uint64_t* ped, const NpscWant* w);   /* unhurt, deaf to the world, facing its way */
	void (*hold)(const uint64_t* ped, const NpscWant* w);     /* held where it stands */
	void (*aside)(const uint64_t* ped);                       /* no longer in the way of the next one */
	void (*gone)(const uint64_t* ped);                        /* taken away */
} NpscGame;
static inline int npsc_same(const NpscWant* a, const NpscWant* b)
{
	const uint32_t *x = (const uint32_t*)(const void*)a, *y = (const uint32_t*)(const void*)b;
	for (int i = 0; i < 7; ++i) if (x[i] != y[i]) return 0;
	return 1;
}
static inline void npsc_leave(NpPeople* P, const uint64_t* ped, int frame, const NpscGame* g)
{
	for (int i = 0; i < NPSC_OLD; ++i) if (!(P->old[i].ped[0] | P->old[i].ped[1])) { P->old[i] = (NpscOld){{ped[0], ped[1]}, frame}; if (g->exists(ped)) g->aside(ped); return; }
	if (g->exists(ped)) g->gone(ped);
}
/* a new list: those also in the old one stay as they are */
static inline void npsc_list(NpPeople* P, const uint8_t* at, int n, int frame, const NpscGame* g)
{
	static NpscOne was[NPSC_PEOPLE];
	int wasN = P->n, forOne = -1;
	__builtin_memcpy(was, P->one, sizeof was);
	for (int i = 0; i < n; ++i) {
		NpscOne* o = &P->one[i];
		__builtin_memset(o, 0, sizeof *o);
		__builtin_memcpy(&o->w, at + 28 * i, 28);
		o->since = frame - NPSC_RETRY;
		for (int k = 0; k < wasN; ++k) if (was[k].w.model[0] | was[k].w.model[1]) if (npsc_same(&was[k].w, &o->w)) {
			*o = was[k]; was[k].w.model[0] = was[k].w.model[1] = 0; was[k].st = NPSC_AWAY;
			if (P->inFlight && P->forOne == k) forOne = i;
			break;
		}
	}
	for (int k = 0; k < wasN; ++k) if (was[k].st == NPSC_HERE) npsc_leave(P, was[k].ped, frame, g);
	if (P->inFlight) P->forOne = forOne;
	P->n = (uint8_t)n;
}
static inline int npsc_people_take(NpPeople* P, const uint8_t* b, int n, int frame, const NpscGame* g)
{
	if (n < 8 || b[7] > NPSC_PEOPLE || n != 8 + 28 * b[7]) return 0;
	for (int i = 0; i < b[7]; ++i) {
		NpscWant w; __builtin_memcpy(&w, b + 8 + 28 * i, 28);
		for (int k = 0; k < 3; ++k) if (!npsc_num(w.p[k], 100000.f)) return 0;
		if (!npsc_num(w.heading, 100.f) || !(w.model[0] | w.model[1])) return 0;
	}
	P->at = frame;
	if (P->any && P->serial == b[6]) return 1;
	P->serial = b[6]; P->any = 1;
	npsc_list(P, b + 8, b[7], frame, g);
	return 1;
}
/* one frame; me: where our player is, ok 0: not known, or loading: nobody is made */
static inline void npsc_people(NpPeople* P, const float* me, int ok, int frame, const NpscGame* g)
{
	if (P->any && (frame - P->at > NPSC_LIFE || frame < P->at)) { /* the bridge is gone */
		npsc_list(P, 0, 0, frame, g); P->any = 0;
		for (int i = 0; i < NPSC_OLD; ++i) P->old[i].since = frame - NPSC_OVERLAP - 1;
	}
	if (P->inFlight) {
		NpscOne* o = P->forOne >= 0 ? &P->one[P->forOne] : 0;
		static const NpscWant none;
		uint64_t ped[2] = {0, 0}; uint32_t look = 0;
		int r = g->made(o ? &o->w : &none, ped, &look);
		if (r > 0 && o) { o->st = NPSC_HERE; o->held = 0; o->since = frame; o->look = look; o->ped[0] = ped[0]; o->ped[1] = ped[1]; g->settle(ped, &o->w); }
		else if (r > 0) g->gone(ped);
		else if (r < 0 && o) { o->st = NPSC_FAILED; o->since = frame; if (o->w.look) o->plain = 1; }
		if (r) P->inFlight = 0;
	}
	int coming = 0;
	for (int i = 0; i < P->n; ++i) {
		NpscOne* o = &P->one[i];
		float x = o->w.p[0] - me[0], y = o->w.p[1] - me[1], z = o->w.p[2] - me[2], d = x * x + y * y + z * z;
		if (o->st == NPSC_HERE) {
			if (!g->exists(o->ped)) { o->st = NPSC_FAILED; o->since = frame; continue; }
			if (ok && d > NPSC_FAR * NPSC_FAR) { g->gone(o->ped); o->st = NPSC_AWAY; continue; }
			if (!o->held && frame - o->since >= NPSC_SETTLE) { g->hold(o->ped, &o->w); o->held = 1; }
			continue;
		}
		if (o->st == NPSC_FAILED && frame - o->since >= NPSC_RETRY) o->st = NPSC_AWAY;
		if (o->st == NPSC_FAILED) continue;
		coming = 1;
		if (o->st == NPSC_AWAY && ok && d <= NPSC_NEAR * NPSC_NEAR && !P->inFlight && g->idle()) {
			g->make(&o->w, o->plain);
			o->st = NPSC_ASKED; o->since = frame; P->inFlight = 1; P->forOne = i; P->askedAt = frame;
		}
	}
	for (int i = 0; i < NPSC_OLD; ++i) {
		NpscOld* o = &P->old[i];
		if (!(o->ped[0] | o->ped[1]) || (coming && frame - o->since < NPSC_OVERLAP && frame >= o->since)) continue;
		if (g->exists(o->ped)) g->gone(o->ped);
		o->ped[0] = o->ped[1] = 0;
	}
}
static inline int npsc_busy(const NpPeople* P) { if (P->any || P->n || P->inFlight) return 1; for (int i = 0; i < NPSC_OLD; ++i) if (P->old[i].ped[0] | P->old[i].ped[1]) return 1; return 0; }
#endif
