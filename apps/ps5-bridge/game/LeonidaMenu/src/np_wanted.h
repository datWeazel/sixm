#ifndef LEONIDA_NP_WANTED_H
#define LEONIDA_NP_WANTED_H
/* M15b66: the wanted level a server sets (SXB1 CMD 55 WANTED: u8 max, u8 set, u8 serial; 255 = not given). The bridge
 * sends it again each second; NPW_LIFE frames after the last one everything is the game's own again. No game calls
 * here, so tests/wanted_test.c runs it on a PC: npw_tick() says what to call. */
#include <stdint.h>

#define NPW_LIFE 120   /* ~4 s */
#define NPW_HOLD 90    /* after a clear the police look away this long, or a chase under way raises it again */
#define NPW_CAP 60    /* the game raises to the worst level it remembers: its limit is the level asked for, this long */
#define NPW_GAP 30     /* a lower level: clear, then raise on a later frame (never both at once) */

enum { NPW_SETMAX = 1, NPW_CLEAR = 2, NPW_RAISE = 4, NPW_HOLD_ON = 8, NPW_HOLD_OFF = 16 };
typedef struct {
	int max, home;              /* -1: not given / not taken over */
	int want;                   /* level still to reach, -1: none */
	int cap, capTo;             /* that short limit, -1: none */
	int raiseAt, holdTo, lookAt, at;
	uint8_t live, hold, serial, any;
} NpWanted;
typedef struct { int bits, max, level; } NpwDo;

static inline void npw_init(NpWanted* w) { __builtin_memset(w, 0, sizeof *w); w->max = w->home = w->want = w->cap = -1; }

static inline int npw_take(NpWanted* w, const uint8_t* b, int n, int frame)
{
	if (n != 9 || (b[6] > 6 && b[6] != 255) || (b[7] > 6 && b[7] != 255)) return 0;
	int max = b[6] == 255 ? -1 : b[6];
	if (max != w->max) w->lookAt = frame;
	w->max = max;
	if (b[7] != 255 && (!w->any || b[8] != w->serial)) { w->want = b[7]; w->raiseAt = frame; }
	if (b[7] != 255) { w->serial = b[8]; w->any = 1; }
	w->live = 1; w->at = frame;
	return 1;
}

/* once a frame; level and max: the game's now */
static inline NpwDo npw_tick(NpWanted* w, int frame, int level, int max)
{
	NpwDo d = {0, 0, 0};
	if (w->live && (frame - w->at > NPW_LIFE || frame < w->at)) { w->live = 0; w->max = w->want = w->cap = -1; }
	if (w->hold && (frame >= w->holdTo || frame < w->holdTo - NPW_HOLD || !w->live)) { w->hold = 0; d.bits |= NPW_HOLD_OFF; }
	if (w->cap >= 0 && (frame >= w->capTo || frame < w->capTo - NPW_CAP)) { w->cap = -1; w->lookAt = frame; }
	int lim = w->cap >= 0 && (w->max < 0 || w->cap < w->max) ? w->cap : w->max;
	if (lim < 0) {
		if (w->home >= 0) { d.bits |= NPW_SETMAX; d.max = w->home; w->home = -1; }
	} else {
		if (w->home < 0) { w->home = max >= 1 && max <= 6 ? max : 6; w->lookAt = frame; } /* 0: left over from a run that was cut off */
		if (frame >= w->lookAt || frame < w->lookAt - 30) {
			w->lookAt = frame + 30;
			if (max != lim) { d.bits |= NPW_SETMAX; d.max = lim; }
		}
	}
	if (w->max >= 0) {
		if (w->want > w->max) w->want = w->max;
		if (w->want < 0 && level > w->max) { w->want = w->max; w->raiseAt = frame; }
	}
	if (w->want < 0) return d;
	if (w->want == 0) {
		d.bits |= NPW_CLEAR | NPW_HOLD_ON; d.bits &= ~NPW_HOLD_OFF;
		w->hold = 1; w->holdTo = frame + NPW_HOLD; w->want = -1;
	} else if (level == w->want) w->want = -1;
	else if (level > w->want) {
		if (frame >= w->raiseAt) { d.bits |= NPW_CLEAR; w->raiseAt = frame + NPW_GAP; }
	} else if (frame >= w->raiseAt && w->cap != w->want && w->want < (w->max < 0 ? 6 : w->max)) {
		w->cap = w->want; w->capTo = frame + NPW_CAP; w->lookAt = frame; /* the limit first, the raise on the next frame */
	} else if (frame >= w->raiseAt) {
		if (w->hold) { w->hold = 0; d.bits |= NPW_HOLD_OFF; }
		d.bits |= NPW_RAISE; d.level = w->want; w->want = -1;
	}
	if (d.bits & NPW_CLEAR) w->lookAt = frame + 1; /* the game lifts its limit on a clear */
	return d;
}
#endif
