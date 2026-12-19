#include <assert.h>
#include <stdio.h>
#include <string.h>
#include "np_scene.h"
typedef struct { float x, y, z; } NativeVector3;
typedef struct { int h, owner, active, seq; float p[3]; } Cam;
static char s_buf[256]; static int loud, stuckLogs;
static char* ps(char* p, const char* s) { while (*s) *p++ = *s++; *p = 0; return p; }
static char* pd(char* p, int v) { return p + sprintf(p, "%d", v); }
static void duo_log(const char* s) { if (strstr(s, "STUCK")) stuckLogs++; if (loud) puts(s); }
static uint64_t vxy(float x, float y) { union { float f[2]; uint64_t u; } v = {{x, y}}; return v.u; }
static uint64_t fs(float f) { union { float f; uint32_t u; } x = {f}; return x.u; }
static Cam C[16]; static int wish[8], thread, seq, next = 514, missOff;
static Cam* find(int h) { for (int i = 0; i < 16; ++i) if (h && C[i].h == h) return &C[i]; return 0; }
static uint64_t nat_call(uint64_t f, const uint64_t* a, int n);
static NativeVector3 nat_vec3(uint64_t f, const uint64_t* a, int n);
#include "top.inc"
static uint64_t nat_call(uint64_t f, const uint64_t* a, int n)
{
	Cam* c = find((int)a[0]);
	if (f == NPSC_CREATE) { for (int i = 0; i < 16; ++i) if (!C[i].h) { C[i] = (Cam){next++, thread, 0, 0, {0}}; return (uint64_t)C[i].h; } assert(!"cameras left behind"); }
	if (f == NPSC_EXISTS) return c != 0;
	if (f == NPSC_ACTIVE && c) { c->active = (int)a[1]; c->seq = ++seq; }
	if (f == NPSC_COORD && c) { memcpy(c->p, a + 1, 8); memcpy(c->p + 2, a + 2, 4); }
	if (f == NPSC_DESTROY && c && (a[1] || c->owner == thread)) c->h = 0;
	if (f == NPSC_RENDER) { assert(n == 6); if (a[0]) wish[thread] = 1; else if (missOff) missOff--; else if (a[4]) memset(wish, 0, sizeof wish); else wish[thread] = 0; }
	return 0;
}
static NativeVector3 drawn(void)
{
	int on = 0; Cam* best = 0;
	for (int i = 0; i < 8; ++i) on |= wish[i];
	for (int i = 0; i < 16; ++i) if (C[i].h && C[i].active && (!best || C[i].seq > best->seq)) best = &C[i];
	return on && best ? (NativeVector3){best->p[0], best->p[1], best->p[2]} : (NativeVector3){900, 900, 900};
}
static NativeVector3 nat_vec3(uint64_t f, const uint64_t* a, int n) { (void)a; (void)n; return f == NPSC_SEE_AT ? drawn() : (NativeVector3){0}; }
#include "cam.inc"
static int F = 100;
static void run(int n) { while (n--) { ++F; thread = F * 7 % 8; sc_camera(F); } }
static void set(int on, float x, int out) { s_sc.on = (uint8_t)on; s_sc.outMs = out; s_sc.eased = 0; if (on) s_sc.to = (NpscShot){x, 1, 2, 0, 0, 50}; }
static int left(void) { int n = 0; for (int i = 0; i < 16; ++i) n += C[i].h != 0; return n; }
int main(void)
{
	for (int k = 0; k < 60; ++k) { /* list, play, list, play ... whichever scripts run */
		set(1, 10.f + (float)k, 0); run(20 + k % 9); assert(drawn().x == 10.f + (float)k && left() == 1);
		if (k % 4 == 1) { s_sc.gen++; run(1); s_sc.to.x += 100; run(9); assert(drawn().x == 110.f + (float)k && left() == 1); } /* made again */
		set(0, 0, k % 3 == 2 ? 500 : 0); run(1); if (k % 3 != 2) assert(drawn().x == 900);
		run(k % 5 ? 60 : 1); if (k % 5) assert(drawn().x == 900 && !left());
	}
	run(60); assert(!left() && !stuckLogs && !s_scEnd && !s_scOutCam);
	/* should "off" ever miss, with the camera left active by somebody: seen and put right */
	set(1, 5, 0); run(5); missOff = 3; s_scLogs = 0; set(0, 0, 0); run(1); C[9] = (Cam){99, 1, 1, 9999, {5, 1, 2}}; run(80);
	assert(stuckLogs >= 2 && drawn().x == 900);
	puts("scene_cam_test: ok");
}
