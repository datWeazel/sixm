#ifndef LEONIDA_NP_CAR_H
#define LEONIDA_NP_CAR_H
/* M15b70: what a script may do with the car OUR player drives (SXB1 CMD 56 CAR: u8 serial, u8 action, u8 lights,
 * u8 engine). action: 1 repair, 2 flip, done once per serial. lights: 0 the game's, 1 off, 2 on. engine: 0 the game's,
 * 1 off, 2 on. The bridge sends it again each second; NPCAR_LIFE frames after the last one everything is the game's own
 * again. No game calls here, so tests/car_test.c runs it on a PC. */
#include <stdint.h>
#define NPCAR_LIFE 120 /* ~4 s */
#define NPCAR_WAIT 30  /* an action not possible by then is dropped, not done later out of the blue */
#define NPCAR_AGAIN 15 /* lights and engine are looked at again this often */
enum { NPCAR_FIX = 1, NPCAR_FLIP = 2, NPCAR_LIGHTS = 4, NPCAR_ENGINE = 8, NPCAR_ENGINE_FREE = 16 };
typedef struct {
	uint8_t live, any, serial, action, lights, engine;
	uint8_t didLights, didEngine;
	int at, askAt, lookAt;
} NpCar;
typedef struct { int bits; uint8_t lights, engine; } NpCarDo;

static inline int npcar_take(NpCar* c, const uint8_t* b, int n, int frame)
{
	if (n != 10 || b[7] > 2 || b[8] > 2 || b[9] > 2) return 0;
	if (!c->any) { c->any = 1; c->serial = b[6]; if (b[7]) { c->action = b[7]; c->askAt = frame; } }
	else if (b[6] != c->serial) { c->serial = b[6]; c->action = b[7]; c->askAt = frame; }
	c->lights = b[8]; c->engine = b[9];
	c->live = 1; c->at = frame;
	return 1;
}
/* once a frame. driving: our player is in the driver's seat of a car that isn't a puppet's. still: it stands.
 * changed: not the car of the last call (what was held there is put back by the caller). */
static inline NpCarDo npcar_tick(NpCar* c, int frame, int driving, int changed, int still, int onSide, int damaged)
{
	NpCarDo d = {0, 0, 0};
	if (c->live && (frame - c->at > NPCAR_LIFE || frame < c->at)) { c->live = 0; c->any = 0; c->action = c->lights = c->engine = 0; }
	if (!driving || changed) c->didLights = c->didEngine = 0;
	if (c->action && (frame - c->askAt > NPCAR_WAIT || frame < c->askAt)) c->action = 0;
	if (!driving) return d;
	if (c->action && still) {
		if (c->action == 1 && damaged) d.bits |= NPCAR_FIX;
		if (c->action == 2 && onSide) d.bits |= NPCAR_FLIP;
		c->action = 0;
	}
	int again = frame >= c->lookAt || frame < c->lookAt - NPCAR_AGAIN;
	if (again) c->lookAt = frame + NPCAR_AGAIN;
	if (c->lights != c->didLights || (c->lights && again)) { d.bits |= NPCAR_LIGHTS; d.lights = c->lights; c->didLights = c->lights; }
	if (c->engine != c->didEngine || (c->engine == 1 && again)) {
		if (c->engine) { d.bits |= NPCAR_ENGINE; d.engine = c->engine; } else if (c->didEngine == 1) d.bits |= NPCAR_ENGINE_FREE;
		c->didEngine = c->engine;
	}
	return d;
}
#endif
