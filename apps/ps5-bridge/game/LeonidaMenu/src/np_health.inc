/* XEL port: carries out np_health.h on our own player only. Off unless switches.txt has "xel_health". SET_ENTITY_HEALTH and the
 * most health were read in the PS5's own code; NETWORK_RESURRECT_LOCAL_PLAYER's page was not saved: its place comes from the
 * list of natives, its arguments from PC (world.rs): Vector3, float heading, int, BOOL (not read), Entity, BOOL. */
#include "np_health.h"
#define NPH_MOST 0x6f62670u        /* 92E8F3C3EA28A89F GET_ENTITY_MAX_HEALTH (Entity, BOOL) int */
#define NPH_RESURRECT 0x7024f50u   /* 557C530415DC3B61 NETWORK_RESURRECT_LOCAL_PLAYER */
static NpHealth s_hl;
static int s_hlTick, s_hlLogs;
static uint8_t s_hlSaid[16];
static uint32_t hl_now(void) { return (uint32_t)(npm_now() / 1000u); }

static int health_cmd(const uint8_t* b, int n)
{
	if (b[5] != 61) return 0;
	if (!(npt_sw() & NPS_XEL_HEALTH)) { static int said; if (!said++) duo_log("np: a script's health calls: off (switches.txt xel_health turns them on)"); return 1; }
	if (!nph_take(&s_hl, b, n, hl_now())) s_bad++;
	return 1;
}
static void health_tick(int frame) /* also after the bridge went: lets go */
{
	int on = (npt_sw() & NPS_XEL_HEALTH) != 0;
	if ((!on && !s_hl.live) || s_stallFrom) return;
	NativeResult r = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	uint64_t me[2] = {r.slot[0], r.slot[1]};
	NphSees v = {0}; NphDo d = {0};
	if (ent_exists(me)) {
		v.here = 1;
		v.hp = (int32_t)(uint32_t)nat_call(NP_GET_ENTITY_HEALTH, (uint64_t[]){me[0], me[1]}, 2);
		v.most = (int32_t)(uint32_t)nat_call(NPH_MOST, (uint64_t[]){me[0], me[1], 0}, 3);
		v.dead = (nat_call(NP_IS_ENTITY_DEAD, (uint64_t[]){me[0], me[1]}, 2) & 0xff) != 0 || v.hp <= 0;
	}
	int act = nph_step(&s_hl, &v, &d, hl_now());
	if (act & NPH_RAISE) {
		if (d.own) { NativeVector3 c = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){me[0], me[1], 1}, 3); d.at[0] = c.x; d.at[1] = c.y; d.at[2] = c.z; }
		uint64_t heading = nat_call(NP_GET_ENTITY_HEADING, (uint64_t[]){me[0], me[1]}, 2) & 0xffffffffu;
		if (s_hlLogs++ < 60) duo_log(d.own ? "np: health: back to life where we lie" : "np: health: back to life at the script's place"); /* before the call: a crash shows where */
		nat_call(NPH_RESURRECT, (uint64_t[]){vxy(d.at[0], d.at[1]), fs(d.at[2]), heading, 0, 0, 0, 0, 0}, 8);
	}
	if (act & NPH_SET) {
		nat_call(NP_SET_HEALTH, (uint64_t[]){me[0], me[1], (uint64_t)(uint32_t)d.give, 0, 0, 0, 0}, 7);
		if (s_hlLogs++ < 60) { char* q = ps(s_buf, "np: health: set to "); q = pd(q, d.give); q = ps(q, " of "); q = pd(q, v.most); q = ps(q, ", was "); pd(q, v.hp); duo_log(s_buf); }
	}
	if (!on || !s_linked || !v.here) return;
	uint8_t m[16] = {'S', 'X', 'B', '1', 0x64, s_hl.done, s_hl.ok, v.dead};
	__builtin_memcpy(m + 8, &v.hp, 4); __builtin_memcpy(m + 12, &v.most, 4);
	int same = 1; for (int i = 5; i < 16; ++i) same &= m[i] == s_hlSaid[i];
	int wait = frame - s_hlTick; if (wait < 0) wait = 1000;
	if (same ? wait < 15 : wait < 3 && m[5] == s_hlSaid[5] && m[7] == s_hlSaid[7]) return; /* a change of the number alone: 10 times a second at most */
	__builtin_memcpy(s_hlSaid, m, 16); s_hlTick = frame;
	send_to_loader(m, 16);
}
