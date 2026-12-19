/* SPDX-License-Identifier: GPL-3.0-or-later
 * PS5 script host, game side (protocol SXH1, see ps5port/host/PROTOCOL.md). M15b75: beside FasterMP (netplay.c calls it at the end of its tick).
 * Once a frame, on the script thread: tells the host payload "new tick", then runs the game functions it asks for until it
 * says it is done or the time is up (its next calls are then run in the next frame). Only 127.0.0.1 is listened to. */
#include "globals.h"
#include "natives.h"
#include "offsets.h"
#include "panel_text.h"
#include "np_panel.h"
#include "np_text.h"

#define SH_PORT 30190
#define SH_LO 0x6000000u /* where the game's native handlers are; anything else is refused */
#define SH_HI 0xc000000u
#define SH_BUDGET_US (np_linked() ? 5000 : 12000) /* online the other players need the frame too */
enum { T_TICK = 1, T_CALL = 2, T_RESULT = 3, T_DONE = 4, T_SAY = 5, T_SHOW = 6, T_READ = 7 };
extern PtlSwap g_ptSwap;
extern int32_t g_ui_active, g_open;
int duo_net_fns(uintptr_t* sock, uintptr_t* sendto, uintptr_t* recvfrom);
int duo_p1_pad(uint32_t* buttons);
void duo_log(const char* text);
void duo_say(const char* text);

uint32_t g_shHold; /* buttons a script's menu keeps from the game; netplay.c adds them to its own */
int np_panels_up(void); /* netplay.c: FasterMP has something on the HUD (it goes first), or holds buttons */
int np_linked(void);

static uintptr_t s_fSock, s_fSend, s_fRecv;
static int s_sock = -2, s_linked, s_heard, s_waiting;
static uint32_t s_seq;
static uint8_t s_in[8192] __attribute__((aligned(16))), s_out[4096 + 64] __attribute__((aligned(16)));
static uint8_t s_mem[4096] __attribute__((aligned(16)));

static int64_t now_us(void)
{
	int64_t tv[2] = {0, 0};
	if (g_fnGettimeofday) ((int (*)(void*, void*))g_fnGettimeofday)(tv, 0);
	return tv[0] * 1000000 + tv[1];
}
static void out(int len)
{
	uint8_t to[16] = {16, 2, SH_PORT >> 8, SH_PORT & 255, 127, 0, 0, 1};
	((int (*)(int, const void*, size_t, int, const void*, uint32_t))s_fSend)(s_sock, s_out, (size_t)len, 0x80, to, 16);
}
static void head(int type, uint32_t id)
{
	__builtin_memcpy(s_out, "SXH1", 4);
	s_out[4] = (uint8_t)type; s_out[5] = s_out[6] = s_out[7] = 0;
	__builtin_memcpy(s_out + 8, &id, 4);
}
/* CALL: head(12), u32 handler, u8 slots, u8 pointers, u8 want text, u8 0, u16 memory bytes, u16 0; slots x u64;
 * pointers x (u16 slot, u16 offset into the memory); the memory. RESULT: head, u32 ok, 4 x u64, u16 memory, u16 text, both. */
static int call_build(const uint8_t* b, int n)
{
	uint32_t id, h; uint16_t mem;
	uint64_t a[32] __attribute__((aligned(16))) = {0};
	__builtin_memcpy(&id, b + 8, 4);
	head(T_RESULT, id);
	uint32_t ok = 0; uint64_t r[4] = {0}; uint16_t txt = 0;
	if (n < 24) return 0;
	__builtin_memcpy(&h, b + 12, 4); __builtin_memcpy(&mem, b + 20, 2);
	int ns = b[16], np = b[17], at = 24 + ns * 8 + np * 4;
	if (ns <= 32 && np <= 8 && mem <= 3072 && at + mem == n && h >= SH_LO && h < SH_HI) {
		ok = 1;
		__builtin_memcpy(a, b + 24, (size_t)ns * 8);
		__builtin_memcpy(s_mem, b + at, mem);
		for (int i = 0; i < np; ++i) {
			uint16_t p[2]; __builtin_memcpy(p, b + 24 + ns * 8 + i * 4, 4);
			if (p[0] >= ns || p[1] >= mem) ok = 0; else a[p[0]] = (uintptr_t)s_mem + p[1];
		}
		if (ok) { NativeResult x = nat_result(h, a, ns); __builtin_memcpy(r, x.slot, 32); }
		if (ok && b[18] && r[0] >= 0x400000 && r[0] < 0x800000000000ull) { /* text the game owns */
			const char* s = (const char*)(uintptr_t)r[0];
			while (txt < 512 && s[txt]) { s_out[52 + mem + txt] = (uint8_t)s[txt]; ++txt; }
		}
	} else mem = 0;
	if (!ok) mem = 0;
	__builtin_memcpy(s_out + 12, &ok, 4); __builtin_memcpy(s_out + 16, r, 32);
	__builtin_memcpy(s_out + 48, &mem, 2); __builtin_memcpy(s_out + 50, &txt, 2);
	__builtin_memcpy(s_out + 52, s_mem, mem);
	return 52 + mem + txt;
}
static void call(const uint8_t* b, int n) { int len = call_build(b, n); if (len) out(len); }
/* M15b75: the same for FasterMP's bridge (SXB1 CMD 72, netplay.c): its body is a CALL, the answer a RESULT. */
int scripthost_bridge_call(const uint8_t* b, int n, uint8_t* to, int max)
{
	int len = call_build(b, n);
	if (!len || len > max) return 0;
	__builtin_memcpy(to, s_out, (size_t)len);
	return len;
}
/* READ: head, u64 address, u32 size (1 to 4096). RESULT with slot 0 = 1 and the bytes, or 0. The system checks the memory first: a send
 * from memory that isn't there fails and nothing crashes. The bytes go to the discard port of this console, where nobody listens. */
static void mem_read(const uint8_t* b, int n)
{
	uint32_t id, size, ok = 1; uint64_t at, r[4] = {0}; uint16_t len[2] = {0, 0};
	if (n != 24) return;
	__builtin_memcpy(&id, b + 8, 4); __builtin_memcpy(&at, b + 12, 8); __builtin_memcpy(&size, b + 20, 4);
	uint8_t to[16] = {16, 2, 0, 9, 127, 0, 0, 1};
	if (size >= 1 && size <= 4096 && at >= 0x10000 && at < 0x800000000000ull &&
	    ((int (*)(int, const void*, size_t, int, const void*, uint32_t))s_fSend)(s_sock, (const void*)(uintptr_t)at, size, 0x80, to, 16) == (int)size) {
		r[0] = 1; len[0] = (uint16_t)size;
		__builtin_memcpy(s_out + 52, (const void*)(uintptr_t)at, size);
	}
	head(T_RESULT, id);
	__builtin_memcpy(s_out + 12, &ok, 4); __builtin_memcpy(s_out + 16, r, 32); __builtin_memcpy(s_out + 48, len, 4);
	out(52 + len[0]);
}
/* SHOW: head (id = the drawing's number), u8 boxes, u8 texts, u16 letter bytes, u8 1 = a menu has the pad, 3 x 0; boxes x PtlBar;
 * texts x (i16 x, y, w; u16 at; u8 runs, align, size, 0); the letters. Kept, so it can be taken away and come back. */
static uint8_t s_show[8192] __attribute__((aligned(8)));
static int s_showN, s_showAt = -100000, s_showMode, s_showNew;
static void show_take(const uint8_t* b, int n, int frame)
{
	if (n < 20 || b[12] > PTL_BARS || b[13] > PTL_TEXTS) return;
	uint16_t used; __builtin_memcpy(&used, b + 14, 2);
	int tx = 20 + b[12] * 12, ar = tx + b[13] * 12;
	if (used > PTL_ARENA || ar + used != n) return;
	for (int i = 0; i < b[13]; ++i) {
		uint16_t at; __builtin_memcpy(&at, b + tx + i * 12 + 6, 2);
		for (int k = b[tx + i * 12 + 8], q = at; k; --k) { if (q + 4 > used || q + 4 + b[ar + q + 3] > used) return; q += 4 + b[ar + q + 3]; }
	}
	__builtin_memcpy(s_show, b, (size_t)n);
	s_showN = n; s_showAt = frame; s_showNew = 1;
}
static void show_tick(int frame)
{
	static uint32_t serial;
	int live = s_linked && s_showN && frame - s_showAt <= 120 && frame >= s_showAt;
	static int mine; /* the list on the HUD is ours: FasterMP's panels own it while they are up, and before we ever drew */
	if (!live) g_shHold = 0;
	if (!live && !mine) return;
	if (np_panels_up()) { g_shHold = 0; if (mine) { mine = 0; s_showMode = PTL_GONE; } return; }
	mine = live;
	int want = !live ? PTL_GONE : g_ui_active || g_open || !(s_show[12] | s_show[13]) ? PTL_HIDDEN : PTL_SHOWN;
	g_shHold = want == PTL_SHOWN && s_show[16] ? 0xf0f0u : 0; /* d-pad and face buttons: the menu's */
	if (want == s_showMode && !(want == PTL_SHOWN && s_showNew)) return;
	s_showMode = want; s_showNew = 0;
	PtlList* L = ptl_back(&g_ptSwap);
	L->mode = (uint8_t)want; L->serial = ++serial; L->bars = L->texts = 0; L->used = 0;
	if (want == PTL_SHOWN) {
		int tx = 20 + s_show[12] * 12, ar = tx + s_show[13] * 12;
		L->bars = s_show[12]; L->texts = s_show[13];
		_Static_assert(sizeof(PtlBar) == 12, "box");
		__builtin_memcpy(L->bar, s_show + 20, (size_t)L->bars * 12);
		for (int i = 0; i < L->texts; ++i) {
			const uint8_t* t = s_show + tx + i * 12;
			PtlText* T = &L->text[i];
			__builtin_memcpy(T, t, 8); T->runs = t[8]; T->right = t[9]; T->size = t[10];
		}
		__builtin_memcpy(&L->used, s_show + 14, 2);
		__builtin_memcpy(L->arena, s_show + ar, L->used);
	}
	ptl_give(&g_ptSwap);
}
static void scripts_tick(int frame);
void scripthost_tick(int frame) { scripts_tick(frame); show_tick(frame); }
static void scripts_tick(int frame)
{
	if (s_sock == -2) {
		s_sock = -1;
		if (!duo_net_fns(&s_fSock, &s_fSend, &s_fRecv)) return;
		s_sock = ((int (*)(const char*, int, int, int))s_fSock)("sxh1", 2, 2, 0);
		duo_log(s_sock >= 0 ? "scripts: ready for the script host" : "scripts: no socket");
	}
	if (s_sock < 0) return;
	if (s_linked && frame - s_heard > 900) { s_linked = 0; duo_log("scripts: the script host went away"); }
	static uint32_t tapped; /* buttons pressed since the last tick: a quick tap between two ticks isn't lost */
	uint32_t pad[2] = {0, 0}, there = (uint32_t)duo_p1_pad(pad);
	tapped |= pad[0];
	if (!s_waiting || (frame - s_heard > 60 && frame % 30 == 0)) { /* TICK: head, u32 frame, u32 pad there, u32 buttons, u8 sticks[4] */
		uint32_t t[4] = {(uint32_t)frame, there, tapped, 0};
		tapped = 0;
		head(T_TICK, ++s_seq);
		__builtin_memcpy(s_out + 12, t, 16);
		out(28);
		s_waiting = 1;
	}
	int64_t end = now_us() + (s_linked ? SH_BUDGET_US : 0);
	for (int k = 0; k < 200000; ++k) {
		uint8_t from[16] __attribute__((aligned(8))); uint32_t fl = 16;
		int n = ((int (*)(int, void*, size_t, int, void*, uint32_t*))s_fRecv)(s_sock, s_in, sizeof s_in - 1, 0x80, from, &fl);
		if (n < 12) { if (now_us() >= end) break; __builtin_ia32_pause(); continue; }
		if (from[4] != 127 || from[2] != SH_PORT >> 8 || from[3] != (SH_PORT & 255) || (s_in[0] != 'S' || s_in[1] != 'X' || s_in[2] != 'H' || s_in[3] != '1')) continue;
		if (!s_linked) { s_linked = 1; duo_log("scripts: script host linked"); end = now_us() + SH_BUDGET_US; }
		s_heard = frame;
		if (s_in[4] == T_CALL) call(s_in, n);
		else if (s_in[4] == T_READ) mem_read(s_in, n);
		else if (s_in[4] == T_SHOW) show_take(s_in, n, frame);
		else if (s_in[4] == T_SAY) { s_in[n] = 0; duo_say((const char*)s_in + 12); }
		else if (s_in[4] == T_DONE) {
			uint32_t id; __builtin_memcpy(&id, s_in + 8, 4);
			if (id == s_seq) { s_waiting = 0; break; }
		}
		if (now_us() >= end) break;
	}
}
