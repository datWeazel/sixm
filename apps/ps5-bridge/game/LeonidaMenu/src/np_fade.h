#ifndef LEONIDA_NP_FADE_H
#define LEONIDA_NP_FADE_H
/* M15b71: screen.fade, a black cover over the game's picture (SXB1 CMD 70 FADE: u8 how dark, 0 clear to 255 black). As
 * on PC it is drawn, not the game's own fade, so nothing can stay black: no refresh for NPFADE_LIFE frames and it clears
 * by itself. No game calls here, so tests/fade_test.c runs it on a PC. */
#include <stdint.h>
#define NPFADE_LIFE 60 /* ~2 s; the bridge sends it each half second */
#define NPFADE_LIFT 16 /* a step a frame: clear in about half a second */
typedef struct { uint8_t live, want; int shown, at; } NpFade;

static inline int npfade_take(NpFade* f, const uint8_t* b, int n, int frame)
{
	if (n != 7) return 0;
	f->want = b[6]; f->live = 1; f->at = frame;
	return 1;
}
/* once a frame: how dark to draw it */
static inline int npfade_tick(NpFade* f, int frame)
{
	if (f->live && (frame - f->at > NPFADE_LIFE || frame < f->at)) { f->live = 0; f->want = 0; }
	if (f->live) f->shown = f->want;
	else f->shown = f->shown > NPFADE_LIFT ? f->shown - NPFADE_LIFT : 0;
	return f->shown;
}
#endif
