/* M15b75: carries out np_noclip.h on our player, or the car they drive. Everything is given back when it ends. */
static NpNoclip s_nc;
static struct { uint64_t g[2]; int held, frozen, hit; } s_ncHold;
static void noclip_take(const uint8_t* b, int n, int frame) { if (!npnc_take(&s_nc, b, n, frame)) s_bad++; }
static int noclip_held(void) { return s_ncHold.held; }
static void noclip_let_go(void)
{
	if (!s_ncHold.held) return;
	uint64_t* g = s_ncHold.g;
	s_ncHold.held = 0;
	if (!ent_exists(g)) return;
	nat_call(NP_U_FREEZE, (uint64_t[]){g[0], g[1], s_ncHold.frozen}, 3);
	nat_call(NP_SET_COLLISION, (uint64_t[]){g[0], g[1], s_ncHold.hit, 0, 0}, 5);
	duo_log("np: noclip off");
}
static void noclip_tick(int frame)
{
	static uint32_t last;
	uint32_t now = (uint32_t)npm_now();
	float dt = (float)(now - last) / 1000000.f; /* npm_now: microseconds */
	last = now;
	if (!npnc_on(&s_nc, frame)) { noclip_let_go(); return; }
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	uint64_t g[2] = {me.slot[0], me.slot[1]};
	if (!g[0]) return;
	if (nat_call(0x6eecea0u /* IS_PED_IN_ANY_VEHICLE */, (uint64_t[]){g[0], g[1], 0, 0, 0}, 5) & 0xff) {
		NativeResult v = nat_result(0x6eeeb50u /* GET_VEHICLE_PED_IS_USING */, (uint64_t[]){g[0], g[1], 0}, 3);
		NativeResult d = nat_result(0x719caf0u /* GET_PED_IN_VEHICLE_SEAT */, (uint64_t[]){v.slot[0], v.slot[1], (uint32_t)-1}, 3);
		if (!v.slot[0] || d.slot[0] != g[0] || d.slot[1] != g[1]) { noclip_let_go(); return; } /* a passenger */
		g[0] = v.slot[0]; g[1] = v.slot[1];
	}
	if (s_ncHold.held && (s_ncHold.g[0] != g[0] || s_ncHold.g[1] != g[1])) noclip_let_go();
	if (!s_ncHold.held) {
		s_ncHold.g[0] = g[0]; s_ncHold.g[1] = g[1];
		s_ncHold.frozen = nat_call(0x6f5c660u /* _IS_ENTITY_FROZEN */, (uint64_t[]){g[0], g[1]}, 2) & 0xff ? 1 : 0;
		s_ncHold.hit = nat_call(0x6f6cb40u /* GET_ENTITY_COLLISION_DISABLED */, (uint64_t[]){g[0], g[1]}, 2) & 0xff ? 0 : 1;
		s_ncHold.held = 1;
		nat_call(NP_U_FREEZE, (uint64_t[]){g[0], g[1], 1}, 3);
		nat_call(NP_SET_COLLISION, (uint64_t[]){g[0], g[1], 0, 0, 0}, 5);
		duo_log("np: noclip on");
		return;
	}
	uint32_t pad = 0; uint8_t st[4] = {128, 128, 128, 128};
	if ((__atomic_load_n(&g_npHold, __ATOMIC_RELAXED) & NPM_MENU) == NPM_MENU || !duo_p1_pad(&pad) || !duo_p1_sticks(st)) return; /* a menu has the pad */
	float at[3], to[3], rot[3];
	NativeResult p = nat_result(0x6f5d2e0u /* GET_ENTITY_COORDS */, (uint64_t[]){g[0], g[1], 1}, 3), r = nat_result(NP_CAM_ROT, (uint64_t[]){2}, 1);
	__builtin_memcpy(at, p.slot, 12); __builtin_memcpy(rot, r.slot, 12);
	for (int i = 0; i < 3; ++i) { if (!(at[i] > -20000.f && at[i] < 20000.f) || !(rot[i] > -10.f && rot[i] < 10.f)) return; to[i] = at[i]; }
	npnc_step(to, np_sin(rot[0]), np_cos(rot[0]), np_sin(rot[2]), np_cos(rot[2]), st[0], st[1], pad, dt);
	if (to[0] != at[0] || to[1] != at[1] || to[2] != at[2]) {
		uint64_t xy; __builtin_memcpy(&xy, to, 8);
		nat_call(NP_SET_COORDS_NO_OFFSET, (uint64_t[]){g[0], g[1], xy, fs(to[2]), 1, 0, 0, 0}, 8);
	}
	nat_call(NP_SET_ENTITY_HEADING, (uint64_t[]){g[0], g[1], fs(rot[2])}, 3);
}
