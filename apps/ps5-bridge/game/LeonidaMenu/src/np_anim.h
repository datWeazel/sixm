#ifndef LEONIDA_NP_ANIM_H
#define LEONIDA_NP_ANIM_H
/* XEL port, step 3: a script's clip on our own player (SXB1 CMD 62, report 0x65; the bridge's PROTOCOL.md). The steps are
 * FasterMP's (mods/sixm/src/anim.rs step()). No game calls here, so tests/anim_test.c runs it on a PC. */
#include <stdint.h>
#define NPA_QUIET 90   /* frames without a word from the bridge: the clip ends (it speaks each half second) */
#define NPA_LOAD 150   /* frames a dictionary may take */
#define NPA_SETTLE 15  /* frames before a started clip counts as ended or may be walked out of */
enum { NPA_STOP = 1, NPA_LOADS = 2, NPA_PLAY = 4 };
enum { NPA_STARTED = 1, NPA_LATE, NPA_ENDED, NPA_STOPPED, NPA_WALKED, NPA_BODY, NPA_NODICT };
typedef struct { uint32_t dict, clip, flags, ms; uint8_t serial, move; } NpaClip;
typedef struct {
	uint8_t live, seen, stop, wantStop, pending, runs, playing, note;
	int at, askedAt, since;
	float blend;
	NpaClip ask, cur;
	uint64_t ped[2];
} NpAnim;
typedef struct { uint64_t me[2]; uint8_t here, exists, loaded, plays, moving; } NpaSees; /* here: alive, not loading */

static inline uint32_t npa_u(const uint8_t* p) { uint32_t v; __builtin_memcpy(&v, p, 4); return v; }
static inline int npa_take(NpAnim* s, const uint8_t* b, int n, int frame)
{
	if (n != 29) return 0;
	float blend; __builtin_memcpy(&blend, b + 8, 4);
	NpaClip c = {npa_u(b + 12), npa_u(b + 16), npa_u(b + 20), npa_u(b + 24), b[6], b[28]};
	if (!(blend >= 0.f && blend <= 10.f) || c.move > 1 || (c.serial && ((c.flags | 1) != 0x4001 || !c.dict || !c.clip || !c.ms || (c.ms > 600000 && c.ms != UINT32_MAX)))) return 0;
	if (s->live && b[7] != s->stop) { s->wantStop = 1; s->blend = blend; }
	s->stop = b[7];
	if (!c.serial) { s->pending = 0; if (s->runs && !s->wantStop) { s->wantStop = 1; s->blend = blend; } }
	else if (c.serial != s->seen) {
		s->pending = !(s->runs && s->cur.serial == c.serial && !s->wantStop);
		s->ask = c; s->askedAt = frame;
	}
	s->seen = c.serial;
	s->live = 1; s->at = frame;
	return 1;
}
/* What to do now, in this order: NPA_STOP cur on ped (blend), NPA_LOADS ask's dictionary, NPA_PLAY cur on ped. */
static inline int npa_step(NpAnim* s, const NpaSees* v, int frame, NpaClip* stopped, uint64_t stoppedPed[2])
{
	int act = 0, end = 0;
	if (s->live && (frame - s->at > NPA_QUIET || frame < s->at)) { s->live = s->pending = s->seen = 0; if (s->runs) { s->wantStop = 1; s->blend = 1.f; } }
	if (s->pending && frame - s->askedAt > NPA_LOAD) { s->pending = 0; s->note = NPA_LATE; }
	if (s->wantStop) end = NPA_STOPPED;
	s->wantStop = 0;
	if (s->runs && !end && v->here && (v->me[0] != s->ped[0] || v->me[1] != s->ped[1])) { end = NPA_BODY; s->blend = 1.f; }
	if (s->runs && !end && v->here && s->cur.move && v->moving && frame - s->since > NPA_SETTLE) { end = NPA_WALKED; s->blend = 4.f; }
	if (s->runs && end) {
		*stopped = s->cur; stoppedPed[0] = s->ped[0]; stoppedPed[1] = s->ped[1];
		s->runs = s->playing = 0; s->note = (uint8_t)end;
		if (v->exists) act |= NPA_STOP;
	}
	if (s->runs && v->here) {
		s->playing = v->plays;
		if (!v->plays && frame - s->since > NPA_SETTLE) { s->runs = 0; s->note = NPA_ENDED; }
	}
	if (!s->pending || !v->here) return act;
	act |= NPA_LOADS;
	if (!v->loaded) return act;
	s->pending = 0; s->cur = s->ask; s->runs = 1; s->playing = 0; s->since = frame; s->note = NPA_STARTED;
	s->ped[0] = v->me[0]; s->ped[1] = v->me[1];
	return act | NPA_PLAY;
}
/* the play block (anim.rs play_block): dictionary +8, clip +C, speed +14, two 1.0 at +18 and +1C, ms +28, flags +38 */
static inline void npa_block(uint8_t b[0x200], const NpaClip* c)
{
	float one = 1.f;
	for (int i = 0; i < 0x200; ++i) b[i] = 0;
	__builtin_memcpy(b + 8, &c->dict, 4); __builtin_memcpy(b + 0xC, &c->clip, 4);
	for (int at = 0x14; at <= 0x1C; at += 4) __builtin_memcpy(b + at, &one, 4);
	__builtin_memcpy(b + 0x28, &c->ms, 4); __builtin_memcpy(b + 0x38, &c->flags, 4);
}
#endif
