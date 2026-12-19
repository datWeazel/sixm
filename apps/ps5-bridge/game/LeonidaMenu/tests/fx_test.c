#include <assert.h>
#include <stdio.h>
#include <string.h>
#include <stdlib.h>
#include "../src/np_fx.h"
static uint8_t B[1500];
static int part(int serial, int total, int first, int count)
{
	uint8_t h[10] = {'S','X','B','1',9,57,(uint8_t)serial,(uint8_t)total,(uint8_t)first,(uint8_t)count};
	memcpy(B, h, 10);
	int at = 10;
	for (int i = 0; i < count; ++i) {
		float p[3] = {(float)(first + i), 2, 3};
		memset(B + at, 0, 26); B[at + 1] = 7; memcpy(B + at + 13, p, 12); B[at + 25] = 4; memcpy(B + at + 26, "Ban~", 4);
		at += 30;
	}
	return at;
}
int main(void)
{
	static NpxMarks M;
	/* three parts, the list counts only when whole */
	assert(npx_marks_take(&M, B, part(5, 70, 0, 30), 10) && !M.ready);
	assert(npx_marks_take(&M, B, part(5, 70, 30, 30), 10) && !M.ready);
	assert(npx_marks_take(&M, B, part(5, 70, 60, 10), 10) && M.ready && M.got == 70 && M.m[69].p[0] == 69.f && !strcmp(M.m[0].label, "Ban?"));
	assert(npx_marks_take(&M, B, part(5, 70, 0, 30), 20) && M.ready && M.at == 20); /* told twice */
	/* a part lost: not ready, then all again */
	assert(npx_marks_take(&M, B, part(6, 70, 0, 30), 21) && !M.ready);
	npx_marks_take(&M, B, part(6, 70, 60, 10), 21); assert(!M.ready && M.got == 30);
	npx_marks_take(&M, B, part(6, 70, 0, 30), 60); npx_marks_take(&M, B, part(6, 70, 30, 30), 60); npx_marks_take(&M, B, part(6, 70, 60, 10), 60); assert(M.ready && M.got == 70);
	/* they stand; another serial's word is no refresh */
	B[6] = 6; B[7] = 70; B[8] = B[9] = 0; npx_marks_take(&M, B, 10, 90); assert(M.at == 90);
	B[6] = 9; npx_marks_take(&M, B, 10, 95); assert(M.at == 90);
	B[6] = 7; B[7] = 0; assert(npx_marks_take(&M, B, 10, 99) && M.ready && M.total == 0);
	int n = part(8, 1, 0, 1); B[10] = 3; assert(!npx_marks_take(&M, B, n, 100));
	n = part(8, 1, 0, 1); assert(!npx_marks_take(&M, B, n - 1, 100));
	n = part(8, 101, 0, 1); assert(!npx_marks_take(&M, B, n, 100));
	NpxMark a = {0}, b = {0}; b.tint = 1; assert(npx_hash(&a) != npx_hash(&b)); b = a; b.p[0] = 9; assert(npx_hash(&a) == npx_hash(&b));
	assert(npx_old(200, 10) && !npx_old(100, 10) && npx_old(5, 10));

	NpxGrounds G = {0}; NpxGround g = {1, 2, {1, 2, 3}, {0}, 1, 1};
	memset(B, 0, 7); B[6] = 1; memcpy(B + 7, &g, 40);
	assert(npx_ground_take(&G, B, 47, 1) && G.n == 1 && !memcmp(&G.g[0], &g, 40) && !npx_ground_take(&G, B, 46, 2));
	B[6] = 17; assert(!npx_ground_take(&G, B, 7 + 680, 2));
	g.scale = 0.f / 1.f; B[6] = 1; memcpy(B + 7, &g, 40); assert(!npx_ground_take(&G, B, 47, 1));
	B[6] = 0; assert(npx_ground_take(&G, B, 7, 3) && !G.n);

	uint8_t who[NPX_SEATS] = {0};
	assert(npx_seat_pick(-1, who, 3, 0) == -1 && npx_seat_pick(-2, who, 3, 0) == 0 && npx_seat_pick(-2, who, 3, 2) == 1 && npx_seat_pick(3, who, 3, 0) == -11);
	assert(npx_seat_pick(-1, who, 3, 1) == -12);
	who[0] = 2; assert(npx_seat_pick(-2, who, 3, 0) == -10 && npx_seat_pick(-1, who, 3, 0) == -10 && npx_seat_pick(1, who, 3, 0) == 1);
	who[0] = who[1] = who[2] = who[3] = 1; assert(npx_seat_pick(-2, who, 3, 0) == -12 && npx_seat_pick(-2, who, 0, 0) == -12);
	NpxSeat s = {0}; uint8_t q[17] = {'S','X','B','1',9,59,1,2,255,7};
	assert(npx_seat_take(&s, q, 17, 5) && s.seat == -1 && s.car == 7 && s.tryAt == 5); s.done = 1;
	npx_seat_take(&s, q, 17, 6); assert(s.done); q[6] = 2; npx_seat_take(&s, q, 17, 7); assert(!s.done);
	q[8] = 15; assert(!npx_seat_take(&s, q, 17, 7)); q[8] = 253; assert(!npx_seat_take(&s, q, 17, 7));
	NpxWeapon w = {0}; uint8_t v[11] = {'S','X','B','1',9,60,0,0,0,0,0};
	npx_weapon_take(&w, v, 11, 1); assert(w.live && !w.ask); v[6] = 1; v[7] = 9; npx_weapon_take(&w, v, 11, 2); assert(w.ask == 9);
	w.ask = 0; npx_weapon_take(&w, v, 11, 3); assert(!w.ask); /* once per serial */
	/* rubbish */
	srand(1);
	for (int i = 0; i < 400000; ++i) {
		n = 6 + rand() % 1490; for (int k = 6; k < n && k < 40 + rand() % 60; ++k) B[k] = (uint8_t)rand();
		if (rand() & 1) { B[6] = 3; B[7] = (uint8_t)(rand() % 110); B[8] = M.got; B[9] = (uint8_t)(rand() % 40); }
		npx_marks_take(&M, B, n, i); npx_ground_take(&G, B, n, i); npx_seat_take(&s, B, n, i); npx_weapon_take(&w, B, n, i);
		assert(M.got <= NPX_MARKS && M.total <= NPX_MARKS && G.n <= NPX_GROUND);
	}
	puts("fx ok");
}
