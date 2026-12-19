#ifndef LEONIDA_NP_MASK_H
#define LEONIDA_NP_MASK_H
/* M15b60-keys: pad buttons a server script keeps from the game (SXB1 CMD 53 INPUT_MASK: u32 blocked, u32 hidden).
 * Only the copy of the pad state the game gets is changed: the menu (L3 + Square) and the bridge (PAD) read the real
 * buttons. No game calls here, so tests/mask_test.c runs it on a PC. */
#include <stdint.h>

#define NPM_OK 0xfff6u          /* d-pad, face, L1-L3, R1-R3; never Options 8, Create 1, PS 0x10000, touchpad 0x100000 */
#define NPM_LIFE_US 2000000u    /* lets go this long after the last CMD 53 */

typedef struct { uint32_t mask; uint64_t at; } NpMask; /* at: when the last CMD 53 came, microseconds */

/* a CMD 53 datagram of n bytes; 1 = taken */
static inline int npm_take(NpMask* m, const uint8_t* b, int n, uint64_t now)
{
	uint32_t w[2];
	if (n != 14) return 0;
	__builtin_memcpy(w, b + 6, 8);
	__atomic_store_n(&m->at, now, __ATOMIC_RELEASE);
	__atomic_store_n(&m->mask, now ? (w[0] | w[1]) & NPM_OK : 0, __ATOMIC_RELEASE); /* no clock: nothing is held back */
	return 1;
}

/* what is held back now; a clock set back also lets go */
static inline uint32_t npm_live(const NpMask* m, uint64_t now)
{
	uint32_t k = __atomic_load_n(&m->mask, __ATOMIC_ACQUIRE);
	return k && now - __atomic_load_n(&m->at, __ATOMIC_ACQUIRE) < NPM_LIFE_US ? k & NPM_OK : 0;
}

/* pad: ScePadData's first words (buttons, sticks, analog L2 and R2) */
static inline void npm_apply(uint32_t* pad, uint32_t k)
{
	pad[0] &= ~(k & NPM_OK);
	if (k & 0x100) pad[2] &= ~0xffu;
	if (k & 0x200) pad[2] &= ~0xff00u;
}

/* XEL port: the keys scripts listen to on L1 / R1 chords (CMD 65 CHORDS: u32 x3, the buttons that make one with L1 alone,
 * R1 alone, both; with L1 / R1 itself in the word when it goes too). Decided here, where the game's pad is read: a mask
 * sent back by the bridge came a moment late, and the game saw a plain d-pad press. What was held back stays so until let go,
 * whatever the bridge says meanwhile. */
#define NPM_MODS 0xc00u /* L1 0x400, R1 0x800 */
typedef struct { uint32_t with[3], held, before; int who; uint64_t at; } NpChords; /* who: the pad it is about */
static inline int npm_chords_take(NpChords* c, const uint8_t* b, int n, uint64_t now)
{
	if (n != 18) return 0;
	for (int i = 0; i < 3; ++i) { uint32_t w; __builtin_memcpy(&w, b + 6 + 4 * i, 4); __atomic_store_n(&c->with[i], w & NPM_OK, __ATOMIC_RELAXED); }
	__atomic_store_n(&c->at, now, __ATOMIC_RELEASE);
	return 1;
}
/* what the game may not see of the buttons down now. A button that was down before L1 / R1 has reached the game: it stays. */
static inline uint32_t npm_chords(NpChords* c, int who, uint32_t down, uint64_t now)
{
	if (who != c->who) { if (c->held) return 0; c->who = who; c->before = down; }
	uint32_t mods = (down & NPM_MODS) >> 10, w = 0;
	uint64_t at = __atomic_load_n(&c->at, __ATOMIC_ACQUIRE);
	if (mods && at && now - at < NPM_LIFE_US) w = __atomic_load_n(&c->with[mods - 1], __ATOMIC_RELAXED);
	c->held &= down;
	if (down & ~c->before & w & ~NPM_MODS) c->held |= down & w & (~c->before | NPM_MODS);
	c->before = down;
	return c->held;
}

/* M15b74: buttons that are our menus' while one is open (and the phone's D-pad Up in a server's body: the phone is the
 * story character's, and its script crashed the game there). Down stays hidden until let go, so the press that closes a
 * menu does not reach the game either. */
#define NPM_MENU 0xf0f0u /* d-pad and face buttons */
#define NPM_PHONE 0x10u
typedef struct { uint32_t held; int who; } NpHold;
static inline uint32_t npm_hold(NpHold* h, int who, uint32_t down, uint32_t want)
{
	if (who != h->who) { if (h->held) return 0; h->who = who; }
	return h->held = (h->held | want) & down & NPM_OK;
}

extern uint32_t g_npHold;
extern NpMask g_npMask;
extern NpChords g_npChords;
uint64_t npm_now(void);
#endif
