#ifndef LEONIDA_PANEL_TEXT_H
#define LEONIDA_PANEL_TEXT_H
/* XEL port: the scripts' panels as text of the game's HUD movie (as Duo's own menu and lock-on ring), because the
 * game's rectangle list holds only ~105 of our bitmap letters a frame. Fields are made, written and removed only on
 * the HUD hook (gfx_tick -> pt_gfx), which runs on another thread than the net tick: the net tick gives whole lists
 * (np_text.h) and reads the numbers below. Everything stands under the game's own menus and over the black cover. */
#include <stdint.h>
typedef struct {
	int32_t ticks;   /* HUD hook: frames it ran */
	int32_t state;   /* HUD hook: 0 no fields, 1 all made, -1 could not make them, 2 taken off again */
	uint32_t serial; /* HUD hook: the last list that stands whole on the screen */
	int32_t cover;   /* HUD hook: how dark its cover is now */
	int32_t dark;    /* net tick: how dark it should be (the fade), 0: no cover */
} PtShare;
extern PtShare g_pt;
#define PT_READ(f) __atomic_load_n(&g_pt.f, __ATOMIC_ACQUIRE)
#define PT_WRITE(f, v) __atomic_store_n(&g_pt.f, v, __ATOMIC_RELEASE)
void pt_gfx(void* movie);
#endif
