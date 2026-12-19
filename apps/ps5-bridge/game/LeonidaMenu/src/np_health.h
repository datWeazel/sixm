/* XEL port: a script's say over our own player's health (CMD 61, report 0x64): set, revive, and the hold that keeps the
 * coming-back by itself away. Only the rules, no game calls (np_health.inc has those; tests/health_test.c).
 * The rules are FasterMP's combat.rs (GPL-3.0-or-later): up again by itself 5 s after a death unless held, a hold counts for
 * 10 minutes of a death, the dead are revived and not healed, back by the game's own way means full health. */
#ifndef NP_HEALTH_H
#define NP_HEALTH_H
#include <stdint.h>
enum { NPH_RAISE = 1, NPH_SET = 2 };          /* what to do now: bring back to life at `to`, then give `give` health */
#define NPH_QUIET 3000u                       /* ms without a packet: the bridge is gone, nothing is held */
#define NPH_AGAIN 400u                        /* ms the game gets to show a revive worked */
typedef struct {
	uint8_t live, hold, any, serial, op, pending, hasPos, done, ok, tries;
	uint8_t wasDead, ours;
	int32_t n;
	float at[3];
	uint32_t heard, asked, died, raised;
} NpHealth;
typedef struct { uint8_t here, dead; int32_t hp, most; } NphSees;
typedef struct { uint8_t own; float at[3]; int32_t give; } NphDo; /* own: where our player lies */

/* the whole packet: SXB1, 9, 61, serial, op, hold, has place, i32, 3 x f32 = 26 bytes */
static inline int nph_take(NpHealth* h, const uint8_t* b, int n, uint32_t now)
{
	float at[3]; int32_t v;
	if (n != 26 || b[7] > 2 || b[8] > 1 || b[9] > 1) return 0;
	__builtin_memcpy(&v, b + 10, 4); __builtin_memcpy(at, b + 14, 12);
	if (b[9]) for (int i = 0; i < 3; ++i) if (!(at[i] > -20000.f && at[i] < 20000.f)) return 0;
	h->live = 1; h->heard = now; h->hold = b[8];
	if (!b[7] || (h->any && b[6] == h->serial)) return 1; /* nothing asked, or heard before */
	h->any = 1; h->serial = b[6]; h->op = b[7]; h->pending = 1; h->tries = 0; h->asked = now;
	h->n = v < 0 ? 0 : v; h->hasPos = b[9]; __builtin_memcpy(h->at, at, 12);
	return 1;
}
static inline void nph_end(NpHealth* h, int ok) { h->pending = 0; h->done = h->serial; h->ok = (uint8_t)ok; }
static inline int nph_step(NpHealth* h, const NphSees* s, NphDo* d, uint32_t now)
{
	if (h->live && now - h->heard > NPH_QUIET) { uint8_t w = h->wasDead; *h = (NpHealth){0}; h->wasDead = w; h->died = now; }
	if (!s->here) { if (h->pending && now - h->asked > 3000u) nph_end(h, 0); return 0; }
	if (s->dead && !h->wasDead) { h->died = now; h->raised = 0; h->ours = 0; }
	int back = !s->dead && h->wasDead;
	h->wasDead = s->dead;
	if (!h->live) return 0;
	d->own = 1; d->give = s->most;
	if (h->pending && h->op == 1) {
		int can = !s->dead && s->most > 0;
		d->give = h->n < s->most ? h->n : s->most;
		nph_end(h, can || (s->dead && !h->n)); /* dead and asked to die: so it is */
		return can ? NPH_SET : 0;
	}
	if (h->pending) {
		if (!s->dead) { nph_end(h, h->tries > 0); h->ours = 0; return s->most > 0 && s->hp < s->most ? NPH_SET : 0; }
		if (h->tries && now - h->raised < NPH_AGAIN) return 0;
		if (h->tries == 3) { nph_end(h, 0); return 0; }
		h->tries++; h->raised = now; h->ours = 1;
		if (h->hasPos) { d->own = 0; __builtin_memcpy(d->at, h->at, 12); }
		return NPH_RAISE | (s->most > 0 ? NPH_SET : 0);
	}
	if (back) { h->ours = 0; return s->most > 0 && s->hp < s->most ? NPH_SET : 0; } /* the game's own way leaves them hurt */
	if (!s->dead) return 0;
	uint32_t since = now - h->died;
	if (since < 5000u || (h->hold && since < 600000u) || (h->raised && now - h->raised < 5000u)) return 0;
	h->raised = now; h->ours = 1;
	return NPH_RAISE | (s->most > 0 ? NPH_SET : 0);
}
#endif
