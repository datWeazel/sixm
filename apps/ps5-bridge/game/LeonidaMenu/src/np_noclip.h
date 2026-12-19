/* M15b75: noclip.set (SXB1 CMD 73: u8 on), FasterMP's noclip.rs with the pad. The bridge says it each half second; quiet for
 * NPNC_LIFE frames and it ends. Left stick flies where the camera looks, R2 up, L2 down, R1 six times as fast. Only the
 * rules here, no game calls: tests/noclip_test.c. */
#ifndef LEONIDA_NP_NOCLIP_H
#define LEONIDA_NP_NOCLIP_H
#include <stdint.h>
#define NPNC_LIFE 60
#define NPNC_SPEED 12.f
#define NPNC_FAST 6.f
#define NPNC_L2 0x100u
#define NPNC_R2 0x200u
#define NPNC_R1 0x800u
#define NPNC_KEEP (NPNC_L2 | NPNC_R2 | NPNC_R1) /* kept from the game while it is on */
typedef struct { uint8_t on; int at; } NpNoclip;
static inline int npnc_take(NpNoclip* c, const uint8_t* b, int n, int frame)
{
	if (n != 7 || b[6] > 1) return 0;
	c->on = b[6]; c->at = frame;
	return 1;
}
static inline int npnc_on(NpNoclip* c, int frame) { if (c->on && (frame - c->at > NPNC_LIFE || frame < c->at)) c->on = 0; return c->on; }
/* a stick's byte as -1 to 1, with a dead middle */
static inline float npnc_axis(uint8_t v) { int d = (int)v - 128; if (d > -20 && d < 20) return 0.f; float f = (float)d / 127.f; return f < -1.f ? -1.f : f; }
/* at += the step; sp, cp, sh, ch: the camera's pitch and heading */
static inline void npnc_step(float at[3], float sp, float cp, float sh, float ch, uint8_t lx, uint8_t ly, uint32_t pad, float dt)
{
	if (!(dt > 0.f)) return;
	if (dt > 0.1f) dt = 0.1f;
	float step = NPNC_SPEED * dt * (pad & NPNC_R1 ? NPNC_FAST : 1.f), fwd = -npnc_axis(ly), side = npnc_axis(lx);
	float up = (pad & NPNC_R2 ? 1.f : 0.f) - (pad & NPNC_L2 ? 1.f : 0.f);
	at[0] += (-sh * cp * fwd + ch * side) * step;
	at[1] += (ch * cp * fwd + sh * side) * step;
	at[2] += (sp * fwd + up) * step;
}
#endif
