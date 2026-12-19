/* M15b5: voice chat (included by netplay.c).
 *
 * The console gives the mic and the speakers only to the app in front, so they are opened here, inside the game,
 * with the game's own libSceAudioIn / libSceAudioOut (the loader finds their entry points; see its "duo: voice"
 * log line). Everything else (push-to-talk, noise suppression, Opus, range, mixing, the server) is FasterMP's voice
 * code in the bridge. Between the two, through the loader's relay:
 *   game -> bridge  MIC   "SXB1" 13, u8 0, u16 320, 320 x i16: 20 ms of the mic at 16 kHz mono, only while the
 *                         bridge says push-to-talk is held (else nothing is sent);
 *   bridge -> game  SPEAK "SXB1" 14, u8 flags (1: talking), u16 n, n x i16 at 16 kHz mono: voices to play (n 0: just
 *                         the flags, twice a second while the server runs voice).
 * Two threads of the menu's own (the audio calls block): the mic thread reads the mic and sends; the speaker thread
 * plays a small ring the game thread fills from SPEAK. They never call natives or log: the game thread does both.
 * Nothing starts until a SPEAK arrives, and nothing touches the pad (vibration included). */
#include "np_wide.h"
#define NV_BLOCK 0x9200000740ul
#define NV_MAGIC 0x314543494f56ull /* "VOICE1" */
#define NV_FRAME 320               /* 20 ms at 16 kHz */
#define NV_RING 4096               /* playback ring, 16 kHz samples (~0.25 s; at most 120 ms is kept), a power of two */
#define NV_GRAIN 256               /* audio grain, frames */

typedef struct {
	uint64_t magic;
	uintptr_t in_open, in_input, in_close, out_init, out_open, out_output, out_close, thread_create, usleep;
	uintptr_t attr_init, attr_stackaddr, attr_stacksize, attr_destroy, stacks; /* M15b7 */
	uintptr_t in_init, in_silent, in_hqopen; /* M15b14 */
} NvFns;

static NvFns s_vf;
static int16_t s_vRing[NV_RING];
static NpWide s_vWide; /* M15b76 */
static uint32_t s_vHead, s_vTail; /* head: the game thread; tail: the speaker thread (atomics) */
static int32_t s_vTalk;           /* the bridge says talk: the mic thread sends */
static int32_t s_vState;          /* 0 not started, 1 running, 2 not possible */
static int32_t s_vInRc = 1, s_vInMode = -1, s_vOutRc = 1, s_vInErr, s_vOutErr, s_vRate;
static uint32_t s_vSent, s_vGot, s_vUnder, s_vOver, s_vGrainsIn, s_vGrainsOut;
static int32_t s_vSock = -1, s_vUser, s_vTalkTick, s_vLogTick, s_vLogs;

static inline uint32_t ald(const uint32_t* p) { return __atomic_load_n(p, __ATOMIC_ACQUIRE); }
static inline void ast(uint32_t* p, uint32_t v) { __atomic_store_n(p, v, __ATOMIC_RELEASE); }
static inline int32_t ald32(const int32_t* p) { return __atomic_load_n(p, __ATOMIC_ACQUIRE); }
static inline void ast32(int32_t* p, int32_t v) { __atomic_store_n(p, v, __ATOMIC_RELEASE); }
static inline void nv_sleep(uint32_t us) { ((int (*)(uint32_t))s_vf.usleep)(us); }

/* the mic: opened as PSCord found works on the PS5 (voice chat input at 16 kHz first, then general and raw input at
 * 48 kHz), for the game's user first, then the system user; read a grain at a time and sent in 20 ms frames */
typedef struct { uint8_t type, fmt, sys, hq; uint32_t rate; } NvInMode;
static const NvInMode k_in[] = {{1, 0, 0, 0, 16000}, {0, 0, 0, 0, 16000}, {1, 0, 0, 0, 48000}, {0, 0, 0, 0, 48000},
                                {0, 2, 0, 0, 48000}, {1, 2, 0, 0, 48000}, /* M15b14: stereo is format 2; 1 is mono */ {2, 0, 0, 0, 48000}, {0, 0, 1, 0, 16000},
                                {5, 0, 0, 0, 16000}, {0, 0, 0, 1, 48000}}; /* M15b14: XPS5's voice recognition and HQ voice chat */
#define NV_INMODES 10
static int32_t s_vInInit = 1, s_vSilState[NV_INMODES]; /* M15b14: sceAudioInInit's answer; each mode's silent state */
static int32_t s_vInTry[NV_INMODES], s_vOutTry[6], s_vStereo, s_vOutMode = -1;
static int nv_mic_run(int h);
static int32_t s_vPeak, s_vSilent, s_vCycles, s_vCur; /* M15b13: loudest sample since the last log; modes found silent (bits) */
static void* nv_mic(void* arg)
{
	(void)arg;
	/* M15b8: every mode is tried and each answer kept for the log (M15b7 kept only the last, 0x80260104).
	 * The DualSense's own mic first (general input, 16 kHz mono, as Codex-PS5), voice chat input, then 48 kHz and
	 * Dcord's format 1 (taken as two channels; the first is used). */
	/* M15b9: M15b8 started at frame 61, before Duo knew the player (user 0): every open was for the system user, which
	 * has no mic (0x809b0001). Wait (up to a minute) until the game thread has the player's user. */
	for (int w = 0; w < 600 && ald32(&s_vUser) <= 0; ++w) nv_sleep(100000);
	/* M15b13: M15b12's first mode opened and ran in real time but gave only exact zeros (a muted or unused input).
	 * A mode that gives nothing but zeros for 4 s is closed and the next one tried, round and round (an unmuted mic
	 * is found later); a mode that has given sound is kept. */
	if (s_vf.in_init) ast32(&s_vInInit, ((int (*)(void))s_vf.in_init)()); /* 0x8026000e/0c: already done (RetroArch) */
	for (;;) {
		int opened = 0;
		for (int m = 0; m < NV_INMODES; ++m) {
			const NvInMode* k = &k_in[m];
			int32_t user = k->sys ? 255 : (s_vUser > 0 ? s_vUser : 255);
			uintptr_t fn = k->hq ? s_vf.in_hqopen : s_vf.in_open;
			if (!fn) { if (s_vCycles == 0) s_vInTry[m] = -1; continue; }
			int h = ((int (*)(int32_t, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t))fn)(user, k->type, 0, NV_GRAIN, k->rate, k->fmt);
			if (s_vCycles == 0) s_vInTry[m] = h;
			if (h < 0) continue;
			opened = 1;
			s_vRate = (int32_t)k->rate;
			s_vStereo = k->fmt == 2;
			ast32(&s_vInMode, m);
			ast32(&s_vInRc, 0);
			s_vCur = m;
			if (nv_mic_run(h)) continue; /* never returns while it has sound */
			__atomic_or_fetch(&s_vSilent, 1 << m, __ATOMIC_RELEASE);
			if (s_vf.in_close) ((int (*)(int))s_vf.in_close)(h);
			ast32(&s_vInMode, -1);
		}
		ast32(&s_vCycles, s_vCycles + 1);
		if (!opened) { ast32(&s_vInRc, -1); nv_sleep(10000000); }
		else nv_sleep(1000000);
	}
	return 0;
}

static int nv_mic_run(int h)
{
	static int16_t g[NV_GRAIN * 2];
	static uint8_t pkt[8 + 2 * NV_FRAME] __attribute__((aligned(8)));
	pkt[0] = 'S'; pkt[1] = 'X'; pkt[2] = 'B'; pkt[3] = '1'; pkt[4] = 13; pkt[5] = 0;
	pkt[6] = NV_FRAME & 255; pkt[7] = NV_FRAME >> 8;
	int16_t* frame = (int16_t*)(pkt + 8);
	int fill = 0, acc = 0, accn = 0, down = s_vRate == 48000;
	int heard = 0, zeros = 0, limit = s_vRate / NV_GRAIN * 4; /* 4 s of grains */
	for (;;) {
		int got = ((int (*)(int, void*))s_vf.in_input)(h, g);
		if (got < 0) { s_vInErr++; nv_sleep(10000); if (++zeros > limit && !heard) return 0; continue; }
		s_vGrainsIn++;
		if (s_vf.in_silent && (s_vGrainsIn & 31) == 1) ast32(&s_vSilState[s_vCur], ((int (*)(int))s_vf.in_silent)(h));
		int peak = 0;
		for (int i = 0; i < NV_GRAIN * (s_vStereo ? 2 : 1); ++i) { int a = g[i] < 0 ? -g[i] : g[i]; if (a > peak) peak = a; }
		if (peak > ald32(&s_vPeak)) ast32(&s_vPeak, peak);
		if (peak) heard = 1;
		else if (!heard && ++zeros > limit) return 0;
		for (int i = 0; i < NV_GRAIN; ++i) {
			int v = s_vStereo ? g[2 * i] : g[i];
			if (down) { acc += v; if (++accn < 3) continue; v = acc / 3; acc = accn = 0; }
			frame[fill++] = (int16_t)v;
			if (fill < NV_FRAME) continue;
			fill = 0;
			if (ald32(&s_vTalk) && s_vSock >= 0) {
				uint8_t to[16] __attribute__((aligned(8))) = {16, 2, NP_PORT_HI, NP_PORT_LO, 127, 0, 0, 1};
				if (((int (*)(int, const void*, size_t, int, const void*, uint32_t))s_fnSend)(s_vSock, pkt, sizeof pkt, 0, to, 16) > 0) s_vSent++;
			}
		}
	}
}

/* the speakers: one stereo 48 kHz port on the main output (where the game's own sound goes), fed from the ring at
 * 16 kHz with a linear 3x upsample; silence while the ring is empty (a fed port stays clean); 40 ms primed first */
static void* nv_spk(void* arg)
{
	(void)arg;
	if (s_vf.out_init) ((int (*)(void))s_vf.out_init)();
	/* M15b8: the main port for the system user said busy (0x80260002: the game has it); the voice and personal ports
	 * for the player, then background music, then main for the player. Never the pad speaker. */
	/* M15b15: never the voice (2) or personal (3) ports either: once the controller mic was live (M15b14), the voice
	 * port opened for the player and the PS5 played it from the DualSense speaker. Background music first (the TV,
	 * verified in M15b8), then main. */
	static const struct { uint8_t type, sys; } k_out[6] = {{1, 1}, {1, 0}, {0, 0}, {0, 1}, {1, 1}, {1, 1}};
	int h = -1;
	for (int m = 0; m < 6 && h < 0; ++m) {
		int32_t user = k_out[m].sys ? 255 : (s_vUser > 0 ? s_vUser : 255);
		h = ((int (*)(int32_t, int32_t, int32_t, uint32_t, uint32_t, uint32_t))s_vf.out_open)(user, k_out[m].type, 0, NV_GRAIN, 48000, 1 /* S16 stereo */);
		s_vOutTry[m] = h;
		if (h >= 0) ast32(&s_vOutMode, m);
	}
	ast32(&s_vOutRc, h < 0 ? h : 0);
	if (h < 0) return 0;
	static int16_t g[NV_GRAIN * 2] __attribute__((aligned(32)));
	int primed = 0, phase = 0, prev = 0, cur = 0;
	for (;;) {
		uint32_t head = ald(&s_vHead), tail = s_vTail;
		if (head - tail > 6 * NV_FRAME) { tail = head - 2 * NV_FRAME; s_vOver++; } /* fallen behind: keep the last 40 ms */
		if (!primed && head - tail >= 2 * NV_FRAME) primed = 1;
		for (int i = 0; i < NV_GRAIN; ++i) {
			if (phase == 0) {
				prev = cur;
				if (primed && tail != head) cur = s_vRing[tail++ & (NV_RING - 1)];
				else { if (primed) { primed = 0; s_vUnder++; } cur = 0; }
			}
			int v = prev + (cur - prev) * (phase + 1) / 3;
			phase = phase == 2 ? 0 : phase + 1;
			g[2 * i] = g[2 * i + 1] = (int16_t)v;
		}
		ast(&s_vTail, tail);
		npwide_mix(&s_vWide, g, NV_GRAIN); /* M15b76 */
		if (((int (*)(int, const void*))s_vf.out_output)(h, g) < 0) { s_vOutErr++; nv_sleep(5000); }
		s_vGrainsOut++;
	}
	return 0;
}

/* M15b7: a thread on a stack of its own (the loader's; M15b6's default stacks got EAGAIN), else on a default one */
static int32_t s_vMicOk; /* M15b75: voice chat asked for the mic */
static int32_t s_vWantIn, s_vWantOut, s_vInUp, s_vOutUp, s_vTries, s_vTryTick, s_vThreadLogs;
static void nv_threads(int frame);
static int nv_thread(void* (*fn)(void*), const char* name, int k)
{
	typedef int (*Create)(uint64_t*, const void*, void* (*)(void*), void*, const char*);
	uint64_t tid = 0, attr = 0;
	int r = -1;
	if (s_vf.stacks && s_vf.attr_init && s_vf.attr_stackaddr && s_vf.attr_stacksize
	    && ((int (*)(uint64_t*))s_vf.attr_init)(&attr) == 0) {
		int a = ((int (*)(uint64_t*, void*))s_vf.attr_stackaddr)(&attr, (void*)(uintptr_t)(s_vf.stacks + (uint64_t)k * 0x10000));
		int b = ((int (*)(uint64_t*, size_t))s_vf.attr_stacksize)(&attr, 0x10000);
		r = ((Create)s_vf.thread_create)(&tid, &attr, fn, 0, name);
		if (s_vf.attr_destroy) ((int (*)(uint64_t*))s_vf.attr_destroy)(&attr);
		if (s_vThreadLogs++ < 4) {
		char* q = ps(s_buf, "np: voice thread on its own stack: attr ");
		q = px32(q, (uint32_t)a); q = ps(q, " "); q = px32(q, (uint32_t)b); q = ps(q, ", create "); px32(q, (uint32_t)r);
		duo_log(s_buf);
		}
	}
	if (r != 0) r = ((Create)s_vf.thread_create)(&tid, 0, fn, 0, name);
	return r;
}

static void nv_start(void)
{
	const NvFns* f = (const NvFns*)NV_BLOCK;
	if (f->magic != NV_MAGIC || !f->thread_create || !f->usleep) {
		s_vState = 2;
		duo_log("np: voice: this game has no audio entry points for us (see the loader's duo: voice line)");
		return;
	}
	s_vf = *f;
	s_vUser = duo_user1();
	s_vSock = ((int (*)(const char*, int, int, int))s_fnSock)("sxb1_voice", 2, 2, 0);
	s_vWantOut = s_vf.out_open && s_vf.out_output;
	s_vWantIn = s_vf.in_open && s_vf.in_input && s_vSock >= 0;
	s_vState = s_vWantOut || s_vWantIn ? 1 : 2;
}

/* M15b10: the game runs close to its memory limit, and a thread may be refused (EAGAIN, 0x80020023: M15b6, and
 * M15b9 even on its own stack); it is asked for again every 10 s until it starts (the game frees memory as it goes) */
static void nv_threads(int frame)
{
	int wantIn = s_vWantIn && s_vMicOk;
	if ((!s_vWantOut || s_vOutUp) && (!wantIn || s_vInUp)) return;
	if (s_vTries && frame - s_vTryTick < 300 && frame >= s_vTryTick) return;
	s_vTryTick = frame;
	s_vTries++;
	int rIn = 0, rOut = 0;
	if (s_vWantOut && !s_vOutUp) { rOut = nv_thread(nv_spk, "duo_voice_out", 0); s_vOutUp = rOut == 0; }
	if (wantIn && !s_vInUp) { rIn = nv_thread(nv_mic, "duo_voice_in", 1); s_vInUp = rIn == 0; }
	if (s_vTries > 5 && s_vTries % 30 && !(s_vOutUp && s_vInUp)) return; /* the first 5 tries, then every 5 minutes */
	char* q = ps(s_buf, "np: voice threads (try ");
	q = pd(q, s_vTries); q = ps(q, "): user "); q = pd(q, s_vUser);
	q = ps(q, ", mic "); q = px32(q, (uint32_t)rIn); q = ps(q, ", speaker "); px32(q, (uint32_t)rOut);
	duo_log(s_buf);
}

/* SPEAK, on the game thread */
static void nv_take(const uint8_t* b, int n, int frame)
{
	if (n >= 8 && (b[5] & 4)) { /* M15b76: server sounds in stereo; never the mic */
		if (!s_vState) nv_start();
		if (s_vState != 1 || ald32(&s_vOutRc) != 0) return;
		if (!npwide_take(&s_vWide, b, n)) s_bad++;
		return;
	}
	uint32_t cnt = (uint32_t)b[6] | (uint32_t)b[7] << 8;
	if (n < 8 || cnt > NV_FRAME || n != 8 + 2 * (int)cnt) { s_bad++; return; }
	ast32(&s_vTalk, b[5] & 1);
	s_vTalkTick = frame;
	int deaf = b[5] & 2; /* M15b75: sounds alone (no voice chat): the mic is not opened for them */
	if (deaf && !cnt) return;
	if (!s_vState) nv_start();
	if (!deaf && !s_vMicOk) { s_vMicOk = 1; s_vTries = 0; s_vTryTick = 0; }
	if (!cnt || s_vState != 1 || ald32(&s_vOutRc) != 0) return;
	uint32_t head = s_vHead, tail = ald(&s_vTail);
	if (NV_RING - (head - tail) < cnt) { s_vOver++; return; }
	for (uint32_t i = 0; i < cnt; ++i) s_vRing[head++ & (NV_RING - 1)] = (int16_t)((uint16_t)b[8 + 2 * i] | (uint16_t)b[9 + 2 * i] << 8);
	ast(&s_vHead, head);
	s_vGot++;
}

/* per frame, on the game thread: talk times out with the bridge; a status line now and then */
static void nv_tick(int frame)
{
	if (s_vState != 1) return;
	if (ald32(&s_vUser) <= 0) ast32(&s_vUser, duo_user1()); /* M15b9: the mic thread waits for it */
	nv_threads(frame); /* M15b10 */
	if (ald32(&s_vTalk) && (frame - s_vTalkTick > 60 || frame < s_vTalkTick)) ast32(&s_vTalk, 0);
	int every = s_vLogs < 6 ? 150 : 1800; /* every 5 s at first, then every minute */
	if (frame - s_vLogTick < every && frame >= s_vLogTick) return;
	s_vLogTick = frame;
	s_vLogs++;
	if (s_vLogs == 2) { /* each open's answer, once */
		static char tb[128];
		char* q = ps(tb, "np: voice mic opens:");
		for (int m = 0; m < 8; ++m) { *q++ = ' '; q = px32(q, (uint32_t)s_vInTry[m]); }
		duo_log(tb);
		q = ps(tb, "np: voice mic opens 9-10:");
		for (int m = 8; m < NV_INMODES; ++m) { *q++ = ' '; q = px32(q, (uint32_t)s_vInTry[m]); }
		q = ps(q, " init "); px32(q, (uint32_t)ald32(&s_vInInit));
		duo_log(tb);
		q = ps(tb, "np: voice speaker opens:");
		for (int m = 0; m < 6; ++m) { *q++ = ' '; q = px32(q, (uint32_t)s_vOutTry[m]); }
		q = ps(q, " used "); pd(q, ald32(&s_vOutMode));
		duo_log(tb);
	}
	static char lb[128]; /* log lines are cut at 128: two short ones */
	char* q = ps(lb, "np: voice mic ");
	q = px32(q, (uint32_t)ald32(&s_vInRc)); q = ps(q, " mode "); q = pd(q, ald32(&s_vInMode));
	q = ps(q, " grains "); q = pd(q, (int)s_vGrainsIn); q = ps(q, " sent "); q = pd(q, (int)s_vSent);
	q = ps(q, " err "); q = pd(q, s_vInErr); q = ps(q, " peak "); q = pd(q, ald32(&s_vPeak)); ast32(&s_vPeak, 0);
	q = ps(q, " silent "); q = px32(q, (uint32_t)ald32(&s_vSilent)); q = ps(q, " cyc "); q = pd(q, ald32(&s_vCycles));
	ps(q, ald32(&s_vTalk) ? " talk" : "");
	duo_log(lb);
	for (int half = 0; half < 2; ++half) { /* M15b14: each mode's silent state (RetroArch: 1 no device, 4 user mute) */
		q = ps(lb, half ? "np: voice mic silent states 5-9:" : "np: voice mic silent states 0-4:");
		for (int m = half * 5; m < half * 5 + 5; ++m) { *q++ = ' '; q = px32(q, (uint32_t)ald32(&s_vSilState[m])); }
		duo_log(lb);
	}
	q = ps(lb, "np: voice speaker "); q = px32(q, (uint32_t)ald32(&s_vOutRc));
	q = ps(q, " grains "); q = pd(q, (int)s_vGrainsOut); q = ps(q, " got "); q = pd(q, (int)s_vGot);
	q = ps(q, " under "); q = pd(q, (int)s_vUnder); q = ps(q, " over "); q = pd(q, (int)s_vOver);
	q = ps(q, " err "); q = pd(q, s_vOutErr);
	q = ps(q, " sounds "); q = pd(q, (int)s_vWide.got); q = ps(q, "/"); q = pd(q, (int)s_vWide.under); q = ps(q, "/"); pd(q, (int)s_vWide.over);
	duo_log(lb);
}
