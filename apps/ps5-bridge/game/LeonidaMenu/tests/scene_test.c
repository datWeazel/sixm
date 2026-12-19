/* gcc -O1 -g -Wall -fsanitize=address,undefined -I../src scene_test.c -o /tmp/scene_test -lm && /tmp/scene_test */
#undef NDEBUG
#include <assert.h>
#include <math.h>
#include <stdio.h>
#include <string.h>
#include "../src/np_scene.h"
static NpScene S; static uint8_t B[41];
static int say(int flags, int serial, int face, float x, float fov, int in, int out, int frame, int shown)
{
	float v[6] = {x, 2, 3, 0.1f, 3.f, fov}, t = 1.5f;
	memcpy(B, "SXB1\x09\x3f", 6); B[6] = (uint8_t)flags; B[7] = (uint8_t)serial; B[8] = (uint8_t)face; memcpy(B + 9, v, 24);
	B[33] = in & 255; B[34] = in >> 8; B[35] = out & 255; B[36] = out >> 8; memcpy(B + 37, &t, 4);
	return npsc_take(&S, B, 41, frame, shown);
}
/* a pretend game */
static int busy, made, settled, held, asideN, goneN; static uint64_t nextId = 100, live[64]; static NpscWant last; static int lastPlain;
static int idle(void) { return !busy; }
static void mk(const NpscWant* w, int plain) { busy = 1; made = 0; last = *w; lastPlain = plain; }
static int md(const NpscWant* w, uint64_t* e, uint32_t* look) { (void)w; if (made > 0) { e[0] = ++nextId; e[1] = 1; live[nextId - 100] = 1; *look = 77; busy = 0; return 1; } if (made < 0) { busy = 0; return -1; } return 0; }
static int ex(const uint64_t* e) { return e[0] > 100 && live[e[0] - 100]; }
static void st(const uint64_t* e, const NpscWant* w) { (void)e; (void)w; settled++; }
static void hd(const uint64_t* e, const NpscWant* w) { (void)e; (void)w; held++; }
static void as(const uint64_t* e) { assert(ex(e)); asideN++; }
static void gn(const uint64_t* e) { assert(ex(e)); live[e[0] - 100] = 0; goneN++; }
static const NpscGame G = {idle, mk, md, ex, st, hd, as, gn};
static NpPeople P;
static int list(int serial, int n, const float* xs, uint32_t look, int frame)
{
	static uint8_t b[8 + 28 * 16]; memcpy(b, "SXB1\x09\x40", 6); b[6] = (uint8_t)serial; b[7] = (uint8_t)n;
	for (int i = 0; i < n; ++i) { NpscWant w = {{xs[i], 0, 0}, 1.f, {7, 1}, look}; memcpy(b + 8 + 28 * i, &w, 28); }
	return npsc_people_take(&P, b, 8 + 28 * n, frame, &G);
}
static const float me[3];
static int F;
static void run(int n) { while (n--) { ++F; P.at = F; npsc_people(&P, me, 1, F, &G); } }
int main(void)
{
	/* camera: at once, then eased from where it is, the short way round */
	assert(say(1, 1, 0, 10, 50, 0, 0, 100, 0) && S.on && npsc_now(&S, 100).x == 10);
	assert(say(1, 2, 0, 20, 40, 1000, 0, 130, 1) && S.eased && npsc_now(&S, 130).x == 10 && fabsf(npsc_now(&S, 145).x - 15) < .01f && npsc_now(&S, 160).x == 20 && npsc_now(&S, 145).fov == 40);
	assert(say(1, 2, 0, 20, 40, 1000, 0, 145, 1) && npsc_now(&S, 145).x < 16); /* said again: goes on */
	assert(say(1 | 4, 3, 0, 5, 40, 1000, 0, 150, 1) && !S.eased && S.gen == 1); /* dropped and set again */
	assert(fabsf(npsc_turn(3.f, -3.f, .5f)) > 3.f);
	assert(!say(1, 4, 0, 10, 4, 0, 0, 150, 1) && !say(1, 4, 0, NAN, 50, 0, 0, 150, 1) && !say(1, 4, 0, 1e6f, 50, 0, 0, 150, 1) && !say(1, 4, 0, 1, 50, 10001, 0, 150, 1) && S.serial == 3);
	assert(say(0, 3, 0, 0, 0, 0, 500, 160, 1) && !S.on && S.outMs == 500);
	/* turning: not for an old request of a new link, once for a new one */
	assert(S.face == S.faceDone && say(0, 3, 1, 0, 0, 0, 0, 161, 0) && S.face != S.faceDone); S.faceDone = S.face;
	assert(say(3, 4, 1, 1, 50, 0, 0, 170, 0) && S.hide);
	npsc_quiet(&S, 320); assert(S.live); npsc_quiet(&S, 321); assert(!S.live && !S.on && !S.hide);
	assert(say(0, 4, 9, 0, 0, 0, 0, 400, 0) && S.face == S.faceDone);
	/* hidden: told again each second, the next body too, shown until taken */
	{ NpscHide h = {{0}, 0, 0, 0}; uint64_t a[2] = {5, 1}, b[2] = {6, 1}, no[2] = {0, 0};
	assert(npsc_hide(&h, 1, no, 1) == 0 && npsc_hide(&h, 1, a, 1) == 1 && npsc_hide(&h, 1, a, 2) == 0 && npsc_hide(&h, 1, a, 31) == 1);
	assert(npsc_hide(&h, 1, b, 32) == 2 && h.ped[0] == 5); h.on = 0; assert(npsc_hide(&h, 1, b, 32) == 1 && h.ped[0] == 6);
	assert(npsc_hide(&h, 1, no, 33) == 2 && npsc_hide(&h, 0, b, 33) == 2 && npsc_hide(&h, 0, b, 34) == 2); h.on = 0; assert(npsc_hide(&h, 0, b, 35) == 0); }
	/* people: one at a time, near ones only, held when settled, kept in a new list */
	F = 1000;
	assert(list(1, 3, (float[]){5, 10, 500}, 0, F)); run(1);
	assert(busy && last.p[0] == 5 && P.one[0].st == NPSC_ASKED && P.one[1].st == NPSC_AWAY);
	made = 1; run(1); assert(P.one[0].st == NPSC_HERE && P.one[0].look == 77 && settled == 1 && busy && last.p[0] == 10);
	made = 1; run(1); assert(P.one[1].st == NPSC_HERE && P.one[2].st == NPSC_AWAY && !busy);
	run(60); assert(held == 2);
	uint64_t a = P.one[1].ped[0];
	assert(list(1, 0, 0, 0, F) && P.n == 3); /* the same serial: nothing new */
	assert(list(2, 2, (float[]){10, 20}, 0, F) && P.one[0].ped[0] == a && P.one[0].st == NPSC_HERE && goneN == 0 && asideN == 1);
	run(1); assert(busy && last.p[0] == 20 && goneN == 0); /* the old one stays until the new one is here */
	made = 1; run(1); assert(goneN == 1);
	/* changed while one is being made: it goes as it comes */
	assert(list(3, 1, (float[]){30}, 5, F)); run(1); assert(busy && last.look == 5 && !lastPlain);
	assert(list(4, 1, (float[]){40}, 5, F)); made = 1; int g0 = goneN; run(1); assert(goneN >= g0 + 1 && busy && last.p[0] == 40);
	/* a look that will not load: 5 s later without it */
	made = -1; run(1); assert(P.one[0].st == NPSC_FAILED); run(148); assert(P.one[0].st == NPSC_FAILED); run(3); assert(busy && lastPlain); made = 1; run(1); assert(P.one[0].st == NPSC_HERE);
	/* the game took it: made again; far: gone, and back when near */
	live[P.one[0].ped[0] - 100] = 0; run(1); assert(P.one[0].st == NPSC_FAILED); run(151); made = 1; run(1); assert(P.one[0].st == NPSC_HERE);
	P.at = ++F; npsc_people(&P, (float[]){300, 0, 0}, 1, F, &G); assert(P.one[0].st == NPSC_AWAY && !ex(P.one[0].ped));
	P.at = ++F; npsc_people(&P, me, 0, F, &G); assert(!busy); run(1); assert(busy); made = 1; run(1);
	/* bad lists */
	assert(!list(9, 1, (float[]){NAN}, 0, F) && !npsc_people_take(&P, (uint8_t[]){'S', 'X', 'B', '1', 9, 64, 1, 17}, 8, F, &G) && P.serial == 4);
	/* the bridge goes quiet: everybody goes, also one on the way */
	assert(list(5, 2, (float[]){40, 41}, 5, F)); run(1); assert(busy);
	F += 200; npsc_people(&P, me, 1, F, &G); assert(!P.any && !P.n && P.inFlight && npsc_busy(&P));
	made = 1; npsc_people(&P, me, 1, ++F, &G); assert(!npsc_busy(&P) && !busy);
	for (int i = 0; i < 64; ++i) assert(!live[i]);
	puts("scene_test: ok");
	return 0;
}
