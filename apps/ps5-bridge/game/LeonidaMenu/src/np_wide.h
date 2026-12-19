/* M15b76: server sounds in stereo. SPEAK with flag 4: u16 n (frames, at most 240), n x (i16 left, i16 right) at 24 kHz: 10 ms
 * each. The game thread fills a ring; the speaker thread adds it to the voices at 48 kHz. Nothing else is in here, so that it
 * can be tested on a PC (tests/wide_test.c). */
#ifndef NP_WIDE_H
#define NP_WIDE_H
#include <stdint.h>
#define NPWIDE_FRAMES 240
#define NPWIDE_RING 4096u             /* frames, a power of two: 170 ms */
#define NPWIDE_PRIME (2 * NPWIDE_FRAMES) /* start with 20 ms */
#define NPWIDE_MOST (12 * NPWIDE_FRAMES) /* never more than 120 ms behind */
#define NPWIDE_KEEP (4 * NPWIDE_FRAMES)
typedef struct {
	int16_t r[NPWIDE_RING * 2];
	uint32_t head, tail; /* head: game thread; tail: speaker thread */
	int primed, half, prev[2], cur[2];
	uint32_t got, under, over;
} NpWide;

/* the whole packet, its header too; 1: taken */
static inline int npwide_take(NpWide* w, const uint8_t* b, int n)
{
	uint32_t cnt = n >= 8 ? (uint32_t)b[6] | (uint32_t)b[7] << 8 : 0;
	if (!cnt || cnt > NPWIDE_FRAMES || n != 8 + 4 * (int)cnt) return 0;
	uint32_t head = w->head, tail = __atomic_load_n(&w->tail, __ATOMIC_ACQUIRE);
	if (NPWIDE_RING - (head - tail) < cnt) { w->over++; return 1; }
	for (uint32_t i = 0; i < cnt; ++i, ++head)
		for (int c = 0; c < 2; ++c) {
			const uint8_t* s = b + 8 + 4 * i + 2 * c;
			w->r[(head & (NPWIDE_RING - 1)) * 2 + c] = (int16_t)((uint16_t)s[0] | (uint16_t)s[1] << 8);
		}
	__atomic_store_n(&w->head, head, __ATOMIC_RELEASE);
	w->got++;
	return 1;
}

/* adds the sounds to n frames of 48 kHz stereo */
static inline void npwide_mix(NpWide* w, int16_t* g, int n)
{
	uint32_t head = __atomic_load_n(&w->head, __ATOMIC_ACQUIRE), tail = w->tail;
	if (head - tail > NPWIDE_MOST) { tail = head - NPWIDE_KEEP; w->over++; }
	if (!w->primed && head - tail >= NPWIDE_PRIME) w->primed = 1;
	for (int i = 0; i < n; ++i) {
		if (!w->half) {
			int have = w->primed && tail != head;
			if (w->primed && !have) { w->primed = 0; w->under++; }
			for (int c = 0; c < 2; ++c) {
				w->prev[c] = w->cur[c];
				w->cur[c] = have ? w->r[(tail & (NPWIDE_RING - 1)) * 2 + c] : 0;
			}
			if (have) tail++;
		}
		for (int c = 0; c < 2; ++c) {
			int v = g[2 * i + c] + (w->half ? w->cur[c] : (w->prev[c] + w->cur[c]) / 2);
			g[2 * i + c] = (int16_t)(v > 32767 ? 32767 : v < -32768 ? -32768 : v);
		}
		w->half ^= 1;
	}
	__atomic_store_n(&w->tail, tail, __ATOMIC_RELEASE);
}
#endif
