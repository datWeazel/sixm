/* XEL port, step 10: what the server we are on needs (CMD 66), and a weapon taken out (CMD 67). Only rules, no game calls
 * (tests/feat_test.c). The bridge says a mask each second while the server runs XEL or a script wants it; it counts as
 * switches.txt words for that session only. Quiet for NPF_LIFE frames, or a new mask: what is not in it is off. */
#ifndef NP_FEAT_H
#define NP_FEAT_H
#include <stdint.h>
enum { NPF_FX = 1, NPF_ANIM = 2, NPF_SCENE = 4, NPF_HEALTH = 8, NPF_TEXT = 16, NPF_CARS = 32, NPF_LOOKS = 64, NPF_WEAPON = 128, NPF_ALL = 255 };
#define NPF_LIFE 150 /* ~5 s, as np_fx.h */
typedef struct { uint16_t mask; int at; } NpFeat;
static inline uint32_t npf_switches(uint16_t m)
{
	return (m & NPF_FX ? NPS_XEL_FX : 0) | (m & NPF_ANIM ? NPS_XEL_ANIM : 0) | (m & NPF_SCENE ? NPS_XEL_SCENE : 0) | (m & NPF_HEALTH ? NPS_XEL_HEALTH : 0)
	     | (m & NPF_TEXT ? NPS_PANEL_TEXT : 0) | (m & NPF_CARS ? NPS_PNUT_CARS : 0) | (m & NPF_LOOKS ? NPS_LOOKS : 0) | (m & NPF_WEAPON ? NPS_XEL_WEAPON : 0);
}
/* the switches as they count now: no_xel wins over everything that is XEL's own */
static inline uint32_t npf_now(uint32_t sw, const NpFeat* f)
{
	if (sw & NPS_NO_XEL) return sw & ~(uint32_t)(NPS_XEL_FX | NPS_XEL_ANIM | NPS_XEL_SCENE | NPS_XEL_HEALTH | NPS_XEL_WEAPON | NPS_PANEL_TEXT);
	return sw | npf_switches(f->mask);
}
/* the whole packet: SXB1, 9, 66, u16 mask. Returns 1 when taken */
static inline int npf_take(NpFeat* f, const uint8_t* b, int n, int frame)
{
	if (n != 8) return 0;
	f->mask = (uint16_t)((b[6] | b[7] << 8) & NPF_ALL);
	f->at = frame;
	return 1;
}
static inline void npf_quiet(NpFeat* f, int frame) { if (f->mask && (frame - f->at > NPF_LIFE || frame < f->at)) f->mask = 0; }

/* ---- a weapon taken out: FasterMP's weapon_step (mods/sixm/src/resources.rs, GPL-3.0-or-later): given once, put in the hand
 * when it has come, looked at for 3 s ---- */
enum { NPK_WAIT, NPK_HELD, NPK_NOT_COME, NPK_NOT_HELD, NPK_NOT_NOW, NPK_BODY };
enum { NPK_GIVE = 1, NPK_SELECT = 2 };
#define NPK_FOR 90 /* 3 s */
typedef struct { uint8_t any, serial, run, state, chosen; uint32_t hash; uint64_t ped[2]; int since, at; } NpTake;
typedef struct { uint64_t me[2]; uint8_t can, held, has; } NpkSees; /* can: on foot, alive, in free roam */
/* the whole packet: SXB1, 9, 67, serial, u32 weapon (0: nothing asked) */
static inline int npk_take(NpTake* t, const uint8_t* b, int n, int frame)
{
	uint32_t h;
	if (n != 11) return 0;
	__builtin_memcpy(&h, b + 7, 4);
	t->at = frame;
	if (!h || (t->any && b[6] == t->serial)) return 1;
	t->any = 1; t->serial = b[6]; t->hash = h; t->run = 1; t->state = NPK_WAIT; t->chosen = 0; t->since = frame; t->ped[0] = t->ped[1] = 0;
	return 1;
}
static inline int npk_end(NpTake* t, int how) { t->run = 0; t->state = (uint8_t)how; return 0; }
static inline int npk_step(NpTake* t, const NpkSees* v, int frame)
{
	if (!t->run) return 0;
	if (frame < t->since || frame - t->at > NPF_LIFE) return npk_end(t, NPK_NOT_COME);
	if (!v->can) return npk_end(t, NPK_NOT_NOW);
	int first = !(t->ped[0] | t->ped[1]), late = frame - t->since >= NPK_FOR;
	if (first) { t->ped[0] = v->me[0]; t->ped[1] = v->me[1]; }
	else if (t->ped[0] != v->me[0] || t->ped[1] != v->me[1]) return npk_end(t, NPK_BODY);
	if (v->held) return npk_end(t, NPK_HELD);
	if (late) return npk_end(t, t->chosen ? NPK_NOT_HELD : NPK_NOT_COME);
	if (v->has) { if (t->chosen) return 0; t->chosen = 1; return NPK_SELECT; }
	return first ? NPK_GIVE : 0;
}
#endif
