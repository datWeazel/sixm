/* XEL port, step 3: carries out np_anim.h. Off unless switches.txt has "xel_anim". Argument places checked in the PS5's own
 * code (saved pages, 2026-12-18): the play block is copied during the call; it is kept all the same, as on PC. */
#include "np_anim.h"
#define NPA_DICT_EXISTS 0x70d1830u  /* F280EAF2AC80BB34 (Hash) BOOL */
#define NPA_DICT_REQUEST 0x70d12e0u /* CDE06B4B579D5D52 (Hash) */
#define NPA_DICT_LOADED 0x70d1940u  /* FF64BF35D8009017 (Hash) BOOL */
#define NPA_PLAY_ANIM 0x713e140u    /* B818030E885E113A (ped, block*) */
#define NPA_STOP_ANIM 0x711d1c0u    /* 2BF15FF56800C95E (ped, Hash dict, Hash clip, float blend) */
#define NPA_IS_PLAYING 0x6f63630u   /* 593B6EB7211B62A3 (ped, Hash dict, Hash clip, 1) BOOL */
int duo_p1_stick(void);
static NpAnim s_an;
static uint8_t s_anBlock[4][0x200] __attribute__((aligned(16)));
static int s_anLogs, s_anTick, s_anAsked;
static uint32_t s_anSaid;

static int anim_cmd(const uint8_t* b, int n, int frame)
{
	if (b[5] != 62) return 0;
	if (!(npt_sw() & NPS_XEL_ANIM)) { static int said; if (!said++) duo_log("np: a script's clips: off (switches.txt xel_anim turns them on)"); return 1; }
	if (!npa_take(&s_an, b, n, frame)) s_bad++;
	return 1;
}
static void anim_tick(int frame) /* also after the bridge went: ends the clip */
{
	if (!(s_an.live | s_an.runs) || s_stallFrom) return;
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	NpaSees v = {{me.slot[0], me.slot[1]}, 0, 0, 0, 0, 0};
	v.here = ent_exists(v.me) && !(nat_call(NP_IS_ENTITY_DEAD, (uint64_t[]){v.me[0], v.me[1]}, 2) & 0xff);
	if (s_an.runs) {
		v.exists = ent_exists(s_an.ped) != 0;
		if (v.exists) v.plays = (nat_call(NPA_IS_PLAYING, (uint64_t[]){s_an.ped[0], s_an.ped[1], s_an.cur.dict, s_an.cur.clip, 1}, 5) & 0xff) != 0;
		v.moving = s_an.cur.move && duo_p1_stick() > 44; /* 0.35 of the way */
	}
	if (s_an.pending && v.here) {
		if (s_anAsked != s_an.askedAt) {
			s_anAsked = s_an.askedAt;
			if (!(nat_call(NPA_DICT_EXISTS, (uint64_t[]){s_an.ask.dict}, 1) & 0xff)) { s_an.pending = 0; s_an.note = NPA_NODICT; }
		}
		if (s_an.pending) v.loaded = (nat_call(NPA_DICT_LOADED, (uint64_t[]){s_an.ask.dict}, 1) & 0xff) != 0;
	}
	NpaClip old; uint64_t oldPed[2];
	int act = npa_step(&s_an, &v, frame, &old, oldPed);
	if (act & NPA_STOP) nat_call(NPA_STOP_ANIM, (uint64_t[]){oldPed[0], oldPed[1], old.dict, old.clip, fs(s_an.blend)}, 5);
	if (act & NPA_LOADS) nat_call(NPA_DICT_REQUEST, (uint64_t[]){s_an.pending ? s_an.ask.dict : s_an.cur.dict}, 1);
	if (act & NPA_PLAY) {
		static int k;
		uint8_t* block = s_anBlock[k++ & 3];
		npa_block(block, &s_an.cur);
		nat_call(NPA_PLAY_ANIM, (uint64_t[]){s_an.ped[0], s_an.ped[1], (uint64_t)(uintptr_t)block}, 3);
	}
	uint32_t is = (uint32_t)s_an.note | (uint32_t)s_an.seen << 8 | (uint32_t)(s_an.runs ? s_an.cur.serial : 0) << 16 | (uint32_t)s_an.pending << 24 | (uint32_t)s_an.playing << 25;
	if (is != s_anSaid && (is & 0xff) != (s_anSaid & 0xff) && s_anLogs++ < 80) {
		static const char* const what[8] = {"-", "started", "not loaded in 5 s", "ended", "stopped", "walked out of", "left with the old body", "no such dictionary"};
		char* q = ps(s_buf, "np: a script's clip "); q = px32(q, s_an.cur.dict); q = ps(q, "/"); q = px32(q, s_an.cur.clip); q = ps(q, ": "); ps(q, what[s_an.note & 7]);
		duo_log(s_buf);
	}
	if (!s_linked || (is == s_anSaid && frame - s_anTick < 15 && frame >= s_anTick)) return;
	s_anSaid = is; s_anTick = frame;
	uint8_t m[10] = {'S', 'X', 'B', '1', 0x65, s_an.seen, s_an.pending, s_an.runs ? s_an.cur.serial : 0, s_an.playing, s_an.note};
	send_to_loader(m, 10);
}
