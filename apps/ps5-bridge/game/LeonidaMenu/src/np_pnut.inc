/* ---- M15b50-pnut: features ported from PNUT's The Block bundle (2026-12-17), duo-fork m18 netplay.c ----
 * Rewritten by hand into this tree (see CREDITS-PNUT.md). Every feature is OFF unless its switches.txt word is set:
 *   pnut_hits    relayed hits on our player (CMD 3) accepted at 27 bytes, capped (fists 60, any 400, 200 a frame)
 *   pnut_world   the server's clock and weather (CMD 7); + pnut_density: its traffic/people amounts (unverified natives)
 *   pnut_tags    name plates with health over the nearest 3 puppets (read-only: camera + coordinates)
 *   pnut_cars    cars a server script makes for us (CMD 5/6), only models in the menu's own vehicle table
 *   pnut_swings  their punches played on their puppets (CMD 8); our Square-press punches told to the bridge (type 16)
 *   pnut_guns    our bullets as hits on puppets: camera ray vs a cylinder per puppet, map line test, rate caps
 * Left out on purpose: their movement changes (we keep our walker), shot replay changes (ours), /tp (we have server fx). */

/* build-time: 0 compiles a feature out (size measurement); the switches decide at run time */
#ifndef PN_HITS
#define PN_HITS 1
#endif
#ifndef PN_WORLD
#define PN_WORLD 1
#endif
#ifndef PN_TAGS
#define PN_TAGS 1
#endif
#ifndef PN_CARS
#define PN_CARS 1
#endif
#ifndef PN_SWINGS
#define PN_SWINGS 1
#endif
#ifndef PN_GUNS
#define PN_GUNS 1
#endif
#define PN_IN_MELEE 0x70426a0u      /* IS_PED_IN_MELEE_COMBAT (duo.c N_IS_PED_IN_MELEE_COMBAT) */
#define PN_TASK_COMBAT 0x711bf30u   /* TASK_COMBAT_PED F8453B7B (duo.c N_TASK_COMBAT) */
#define PN_CLEAR_TASKS 0x711db30u   /* CLEAR_PED_TASKS (gentle) */
#define PN_DEAD_OR_DYING 0x703df50u /* IS_PED_DEAD_OR_DYING (ped, 1) */
#define PN_FADED_OUT 0x6f19d60u     /* IS_SCREEN_FADED_OUT (duo.c) */
#define PN_CAM_FOV 0x6f1a5a0u       /* GET_FINAL_RENDERED_CAM_FOV (duo.c) */
#define PN_SET_WEATHER 0x6fc52e0u   /* 01F6A4A5: (hash, 1, hold, 0, 0, 0, 1) as the Weather page */
/* M15b55-pnut: PN_CLEAR_WEATHER (0x6fcc050, CLEAR_WEATHER_TYPE_PERSIST) removed: the prime suspect of the b54 crash */
#define PN_VEH_CAP 0x71c1d60u       /* 5500241F: vehicle density cap (PNUT's reading; not checked here) */
#define PN_PED_CAP 0x709b7f0u       /* 370CEFE9: ped density cap (PNUT's reading; not checked here) */
#define PN_SHAPE_LOS 0x70d06f0u     /* duo.c N_SHAPE_TEST_LOS_SYNC */
#define PN_SHAPE_RES 0x70cf0a0u     /* duo.c N_GET_SHAPE_TEST_RESULT */
#define PN_PAD_SQUARE 0x8000u
extern volatile uint32_t g_npPadEdge;
int duo_veh_find(uint64_t model, float x, float y, float r, uint64_t* e, uint64_t* other); /* M15b54-pnut: hooks.c */
int duo_veh_known(uint64_t model);

static float pn_sqrt(float v) { float r = v > 0.f ? v : 0.f; __asm__("sqrtss %1, %0" : "=x"(r) : "x"(r)); return r; }
static int pn_faded(void) { return (nat_call(PN_FADED_OUT, NULL, 0) & 0xff) != 0; }

/* ---- per peer: health (PEER +40) for the plates, and the swing waiting/playing ---- */
static void pn_peer_state(NpPeer* p, const uint8_t* st)
{
	PnPeer* q = &s_pn[p - s_p];
	int16_t hv;
	__builtin_memcpy(&hv, st + 40, 2);
	q->hp = hv < 0 ? 0 : hv > 10000 ? 10000 : hv;
	if (q->hp > q->hpMax) q->hpMax = q->hp;
}

/* ---- pnut_hits: CMD 3, 27 bytes: u32 from @6, i32 dmg @10, u64 weapon @14, i32 bone @22, u8 kind @26 ---- */
#define PN_DMG_MELEE_MAX 60
#define PN_DMG_MAX 400
#define PN_DMG_FRAME_MAX 200
#define PN_DMG_FRAME_CALLS 4
static uint32_t s_pnHitDrop;
__attribute__((noinline)) static void pn_hit_in(const uint8_t* b, int frame)
{
	static int hf, hsum, hcalls;
	int why = 0;
	uint32_t from = u32at(b + 6);
	int32_t dmg = (int32_t)u32at(b + 10), bone = (int32_t)u32at(b + 22);
	int kind = b[26];
	uint64_t weapon;
	__builtin_memcpy(&weapon, b + 14, 8);
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	if (!s_myId) why = 1;
	else if (dmg <= 0 || dmg > 1000 || kind > 5) why = 2;
	else if (kind == 3) why = 3; /* a push takes no health */
	else if (pn_faded()) why = 4;
	else if (!(me.slot[0] | me.slot[1]) || (nat_call(NP_IS_ENTITY_DEAD, (uint64_t[]){me.slot[0], me.slot[1]}, 2) & 0xff)) why = 5;
	int d = dmg;
	if (!why) {
		if (kind == 0 && d > PN_DMG_MELEE_MAX) d = PN_DMG_MELEE_MAX;
		if (d > PN_DMG_MAX) d = PN_DMG_MAX;
		if (frame != hf) { hf = frame; hsum = 0; hcalls = 0; }
		if (hsum + d > PN_DMG_FRAME_MAX) d = PN_DMG_FRAME_MAX - hsum;
		if (hcalls >= PN_DMG_FRAME_CALLS || d <= 0) why = 6;
	}
	if (why) {
		if (s_pnHitDrop++ < 20) { char* q = ps(s_buf, "np: pnut hit not applied, reason "); pd(q, why); duo_log(s_buf); }
		return;
	}
	hsum += d; hcalls++;
	NpPeer* p = peer(from, 0);
	uint64_t src[2] = {0, 0};
	if (kind == 0 && p && p->pState == 2 && !p->pDead && ent_exists(p->ped)) { src[0] = p->ped[0]; src[1] = p->ped[1]; } /* a punch: their puppet, so the reaction faces them */
	uint32_t w = (uint32_t)weapon;
	if (!w || !(nat_call(NP_IS_WEAPON_VALID, (uint64_t[]){w}, 1) & 0xff)) w = 0xffffffffu;
	if (bone < -1 || bone > 0xffff) bone = -1;
	npt_step(NPT_HIT_IN, from, w, (uint32_t)d);
	int hp0 = (int)nat_call(NP_GET_ENTITY_HEALTH, (uint64_t[]){me.slot[0], me.slot[1]}, 2);
	nat_call(NP_APPLY_DAMAGE, (uint64_t[]){me.slot[0], me.slot[1], (uint64_t)(uint32_t)d, (uint64_t)(uint32_t)bone, src[0], src[1], 0, (uint64_t)w}, 8);
	if (++s_hitsIn <= 40) {
		int hp1 = (int)nat_call(NP_GET_ENTITY_HEALTH, (uint64_t[]){me.slot[0], me.slot[1]}, 2);
		char* q = ps(s_buf, "np: pnut hit by #"); q = pd(q, (int)from); q = ps(q, " kind "); q = pd(q, kind);
		q = ps(q, " raw "); q = pd(q, dmg); q = ps(q, " applied "); q = pd(q, d); q = ps(q, " hp "); q = pd(q, hp0); q = ps(q, " -> "); pd(q, hp1);
		duo_log(s_buf);
	}
}

/* ---- pnut_cars: CMD 5 (u32 id, u64 model, f32 x y z heading-degrees, u8 1 = beside us), CMD 6 (u32 id) ---- */
#define PN_SRV_MAX 4
typedef struct { uint32_t id; uint64_t model, e[2]; float x, y, z, h; uint8_t beside, st, tries; int tick; } PnCar; /* st 1 wait, 2 making, 3 live, 4 dropped while making */
static PnCar s_pnCar[PN_SRV_MAX];
static void pn_car_log(const PnCar* v, const char* what)
{
	char t[150];
	char* q = ps(t, "np: server car #"); q = pd(q, (int)v->id); q = ps(q, " ");
	for (int i = 0; what[i] && i < 100; ++i) *q++ = what[i];
	*q = 0;
	duo_log(t);
}
/* M15b54-pnut: the car the spawner made, looked up in the pool ourselves (logs what it saw once) */
static int pn_car_search(PnCar* v, const char* why)
{
	uint64_t e[2] = {0, 0}, other = 0;
	int ok = duo_veh_find(v->model, v->x, v->y, 12.f, e, &other);
	if (ok) { v->e[0] = e[0]; v->e[1] = e[1]; }
	char w[120];
	char* q = ps(w, why); q = ps(q, ok ? ": found by pool search" : ": pool search found none, nearest model ");
	if (!ok) { q = px32(q, (uint32_t)(other >> 32)); q = ps(q, ":"); px32(q, (uint32_t)other); }
	pn_car_log(v, w);
	return ok;
}
static void pn_car_drop(PnCar* v)
{
	if (v->st == 2 && s_pnSrvFor == (int32_t)(v - s_pnCar)) {
		if (!pn_car_search(v, "remove while being made")) { v->st = 4; return; } /* deleted when it comes or is found */
		s_pnSrvFor = -3; /* the spawner may still answer: ignore it */
		v->st = 3;
	}
	if (v->st == 3) {
		int gone = !ent_exists(v->e) || duo_veh_delete(v->e);
		pn_car_log(v, gone ? "removed" : "remove FAILED");
	}
	__builtin_memset(v, 0, sizeof *v);
}
static void pn_car_cmd(const uint8_t* b, int n, int frame)
{
	if (b[5] == 6) {
		if (n < 10) { s_bad++; return; }
		for (int i = 0; i < PN_SRV_MAX; ++i) if (s_pnCar[i].st && s_pnCar[i].st != 4 && s_pnCar[i].id == u32at(b + 6)) pn_car_drop(&s_pnCar[i]);
		return;
	}
	if (n < 35) { s_bad++; return; }
	PnCar c = {.id = u32at(b + 6), .x = f32at(b + 18), .y = f32at(b + 22), .z = f32at(b + 26), .h = f32at(b + 30), .beside = b[34] & 1, .st = 1, .tick = frame};
	__builtin_memcpy(&c.model, b + 10, 8);
	if (!c.id || !c.model || !sane(c.x) || !sane(c.y) || !sane(c.z) || c.z < -300.f || c.z > 3000.f || !(c.h > -720.f && c.h < 720.f)) { s_bad++; return; }
	PnCar* f = 0;
	for (int i = 0; i < PN_SRV_MAX; ++i) {
		if (s_pnCar[i].st && s_pnCar[i].id == c.id) return; /* told twice */
		if (!s_pnCar[i].st && !f) f = &s_pnCar[i];
	}
	if (!f) { duo_log("np: server car refused (4 already)"); return; }
	if (!duo_veh_known(c.model)) { pn_car_log(&c, "refused (model not in table)"); return; } /* M15b54-pnut: at once, logged */
	*f = c;
	pn_car_log(f, c.beside ? "asked, beside us" : "asked, at a given place");
}
__attribute__((noinline)) /* M15b54-pnut: ground under (x, y): a map probe from 2 m above zRef to 4 m below; the hit's height in *gz */
static int pn_probe(float ax, float ay, float az, float bx, float by, float bz, const uint64_t* me, float* end3)
{
	int32_t h = (int32_t)nat_call(PN_SHAPE_LOS, (uint64_t[]){vxy(ax, ay), fs(az), vxy(bx, by), fs(bz), 1, me[0], me[1], 7}, 8);
	uint64_t hit[2] __attribute__((aligned(16))) = {0, 0}, end[2] __attribute__((aligned(16))) = {0, 0};
	uint64_t nrm[2] __attribute__((aligned(16))) = {0, 0}, ent[2] __attribute__((aligned(16))) = {0, 0};
	uint32_t st = (uint32_t)nat_call(PN_SHAPE_RES, (uint64_t[]){(uint64_t)(uint32_t)h, (uint64_t)(uintptr_t)hit, (uint64_t)(uintptr_t)end, (uint64_t)(uintptr_t)nrm, (uint64_t)(uintptr_t)ent, 0}, 6);
	if (st != 2) return -1; /* not finished: unknown */
	if (end3) __builtin_memcpy(end3, end, 12);
	return (hit[0] & 0xff) != 0;
}
static int pn_ground(float x, float y, float zRef, const uint64_t* me, float* gz)
{
	float e[3];
	if (pn_probe(x, y, zRef + 2.f, x, y, zRef - 4.f, me, e) != 1 || !sane(e[2])) return 0;
	*gz = e[2];
	return 1;
}
static int pn_clear(float ax, float ay, float az, float bx, float by, float bz, const uint64_t* me) { return pn_probe(ax, ay, az, bx, by, bz, me, 0) == 0; }
static void pn_car_tick(int frame, const uint64_t* me, NativeVector3 mine)
{
	if (s_pnSrvFor == -3) { /* M15b54-pnut: ours was found by search; wait for the spawner's late answer, keep the car */
		uint64_t e[2];
		if (duo_veh_result(e) != 0) s_pnSrvFor = -1;
		return;
	}
	if (s_pnSrvFor == -2) { /* one nobody wants any more */
		uint64_t e[2];
		int r = duo_veh_result(e);
		if (r > 0) { duo_veh_delete(e); s_pnSrvFor = -1; } else if (r < 0) s_pnSrvFor = -1;
		return;
	}
	if (s_pnSrvFor >= 0) {
		PnCar* v = &s_pnCar[s_pnSrvFor];
		uint64_t e[2];
		int r = duo_veh_result(e);
		if (r > 0) {
			s_pnSrvFor = -1;
			if (v->st == 4) { pn_car_log(v, duo_veh_delete(e) ? "removed (came after the remove)" : "remove FAILED"); __builtin_memset(v, 0, sizeof *v); return; }
			v->e[0] = e[0]; v->e[1] = e[1]; v->st = 3;
			pn_car_log(v, "live");
			duo_say("Net play: your car is ready");
		} else if (frame - v->tick >= 300 && (frame - v->tick) % 30 == 0 && pn_car_search(v, v->st == 4 ? "removed while made, looking" : "no answer from the spawner, looking")) {
			/* M15b54-pnut: the spawner's own search missed it (HW b50): take the one the pool search found */
			s_pnSrvFor = -3;
			if (v->st == 4) { v->st = 3; pn_car_drop(v); return; }
			v->st = 3;
			pn_car_log(v, "live (found)");
			duo_say("Net play: your car is ready");
		} else if (r < 0 || frame - v->tick > 2100) {
			if (v->st != 4 && pn_car_search(v, "spawner gave up")) { s_pnSrvFor = r < 0 ? -1 : -3; v->st = 3; pn_car_log(v, "live (found)"); return; }
			s_pnSrvFor = r < 0 ? -1 : -2;
			if (v->st == 4 || ++v->tries >= 3) { pn_car_log(v, "given up"); __builtin_memset(v, 0, sizeof *v); }
			else { v->st = 1; v->tick = frame + 300; pn_car_log(v, "spawn failed, again in 10 s"); }
		}
		return;
	}
	static int last;
	if (s_vehFor != -1 || s_ime || s_typing || s_capture || s_stallFrom || frame < s_graceUntil) return;
	if (last && frame >= last && frame - last < 90) return;
	for (int i = 0; i < PN_SRV_MAX; ++i) {
		PnCar* v = &s_pnCar[i];
		if (v->st != 1 || frame < v->tick) continue;
		if (!duo_veh_known(v->model)) { pn_car_log(v, "refused: model not in the menu's vehicle table"); __builtin_memset(v, 0, sizeof *v); continue; }
		float x = v->x, y = v->y, z = v->z, h = v->h;
		if (v->beside) { /* M15b54-pnut: ahead, right, left or behind, the first with ground at our feet' height and no wall between */
			union { uint64_t u; float f; } hd = {nat_call(NP_GET_ENTITY_HEADING, (uint64_t[]){me[0], me[1]}, 2)};
			float r = hd.f; /* radians here (M13h); duo_veh_request takes degrees */
			if (!(r > -7.f && r < 7.f)) r = 0.f;
			if ((nat_call(NP_IS_FALLING, (uint64_t[]){me[0], me[1]}, 2) & 0xff) || (nat_call(NP_IS_JUMPING, (uint64_t[]){me[0], me[1]}, 2) & 0xff)) continue; /* next frame */
			static const float k_try[4][2] = {{0.f, 5.f}, {4.f, 0.f}, {-4.f, 0.f}, {0.f, -5.f}}; /* (right, ahead) metres */
			float s = np_sin(r), co = np_cos(r), feet = mine.z - 1.0f;
			int ok = 0;
			for (int k = 0; k < 4 && !ok; ++k) {
				float tx = mine.x + co * k_try[k][0] - s * k_try[k][1], ty = mine.y + s * k_try[k][0] + co * k_try[k][1], gz;
				if (!pn_ground(tx, ty, mine.z, me, &gz) || gz < feet - 1.2f || gz > feet + 1.2f) continue; /* an edge, a drop or a step up */
				if (!pn_clear(mine.x, mine.y, mine.z, tx, ty, gz + 0.8f, me)) continue; /* a wall or a rail between */
				x = tx; y = ty; z = gz + 0.3f; ok = 1;
				if (k) { char w[40]; char* q = ps(w, "placed on side "); pd(q, k); pn_car_log(v, w); }
			}
			if (!ok) {
				v->tick = frame + 90;
				if (++v->tries >= 10) { pn_car_log(v, "refused: no safe ground beside the player"); __builtin_memset(v, 0, sizeof *v); }
				else pn_car_log(v, "no safe ground beside the player yet, again in 3 s");
				continue;
			}
			h = r * (180.f / 3.14159265f);
		}
		if (!sane(x) || !sane(y) || !sane(z) || !(h > -720.f && h < 720.f)) { pn_car_log(v, "refused: bad place"); __builtin_memset(v, 0, sizeof *v); continue; }
		v->st = 2; v->tick = frame; s_pnSrvFor = i; last = frame ? frame : 1;
		v->x = x; v->y = y; v->z = z; /* M15b54-pnut: where it was asked, for the pool search */
		duo_veh_request(v->model, x, y, z, h);
		pn_car_log(v, "spawning");
		return;
	}
}
/* XEL port: the server's number of a car we made for it, 0: not one of them */
static uint32_t pn_car_of(const uint64_t* e)
{
	for (int i = 0; i < PN_SRV_MAX; ++i) if (s_pnCar[i].st == 3 && s_pnCar[i].e[0] == e[0] && s_pnCar[i].e[1] == e[1]) return s_pnCar[i].id;
	return 0;
}
static void pn_car_clear(void) { for (int i = 0; i < PN_SRV_MAX; ++i) if (s_pnCar[i].st) pn_car_drop(&s_pnCar[i]); }

/* ---- pnut_world: CMD 7: u8 flags (1 ambient on), u8 h m s, u32 ms/min, u32 weather (0 leave), u8 traffic %, u8 people % (255 none) ---- */
static const uint32_t k_pnNoAmbient[6] = {0x71c3b10u, 0x71c7f40u, 0x71c7ec0u, 0x7065da0u, 0x706a230u, 0x706abe0u}; /* PNUT: *_THIS_FRAME (0) */
static struct { uint8_t have, flags, h, m, s, tr, pe, dirty, ownWx, ownDen, trSet, peSet; uint32_t weather, wxSet; int rx, wxF, denF; } s_pnW;
static void pn_world_release(void)
{
	/* M15b55-pnut: no CLEAR_WEATHER_TYPE_PERSIST here any more. b54 (and b50b) died ~3 s after this one call, made from the
	 * bridge-lost/quiet path with the server's weather held; the server's last weather now simply stays until the game or the
	 * menu's Weather page changes it */
	if (s_pnW.ownWx) duo_log("np: world: server weather left in place (no clear call)");
	if (s_pnW.ownDen) { nat_call(PN_VEH_CAP, (uint64_t[]){fs(1.f)}, 1); nat_call(PN_PED_CAP, (uint64_t[]){fs(1.f)}, 1); }
	if (s_pnW.have) duo_log("np: world given back to the game");
	__builtin_memset(&s_pnW, 0, sizeof s_pnW);
}
static void pn_world_take(const uint8_t* b, int n, int frame)
{
	if (n < 20 || b[7] > 23 || b[8] > 59 || b[9] > 59 || (b[18] > 100 && b[18] != 255) || (b[19] > 100 && b[19] != 255)) { s_bad++; return; }
	if (!s_pnW.have) { char* q = ps(s_buf, "np: world from the server, weather "); px32(q, u32at(b + 14)); duo_log(s_buf); }
	s_pnW.flags = b[6]; s_pnW.h = b[7]; s_pnW.m = b[8]; s_pnW.s = b[9];
	s_pnW.weather = u32at(b + 14); s_pnW.tr = b[18]; s_pnW.pe = b[19];
	s_pnW.have = 1; s_pnW.dirty = 1; s_pnW.rx = frame ? frame : 1;
}
__attribute__((noinline)) static void pn_world_tick(int frame)
{
	if (!s_pnW.have) return;
	if (frame - s_pnW.rx > 300) { pn_world_release(); return; } /* ~10 s quiet: the bridge or server went */
	if (pn_faded()) return;
	int density = (npt_sw() & NPS_PNUT_DENSITY) != 0, off = !(s_pnW.flags & 1);
	if (density && off) for (int i = 0; i < 6; ++i) nat_call(k_pnNoAmbient[i], (uint64_t[]){fs(0.f)}, 1);
	if (!s_pnW.dirty) return;
	s_pnW.dirty = 0;
	nat_call(NATIVE_SET_CLOCK_TIME, (uint64_t[]){s_pnW.h, s_pnW.m, s_pnW.s, 0}, 4);
	if (s_pnW.weather && (s_pnW.weather != s_pnW.wxSet || frame - s_pnW.wxF > 600)) {
		nat_call(PN_SET_WEATHER, (uint64_t[]){s_pnW.weather, 1, 1, 0, 0, 0, 1}, 7);
		if (s_pnW.weather != s_pnW.wxSet) { char* q = ps(s_buf, "np: world weather "); px32(q, s_pnW.weather); duo_log(s_buf); }
		s_pnW.wxSet = s_pnW.weather; s_pnW.wxF = frame; s_pnW.ownWx = 1;
	} else if (!s_pnW.weather && s_pnW.ownWx) { s_pnW.ownWx = 0; s_pnW.wxSet = 0; duo_log("np: world: server lets go of the weather; left as it is (no clear call)"); } /* M15b55-pnut */
	if (density) {
		int tr = off ? 0 : s_pnW.tr, pe = off ? 0 : s_pnW.pe;
		if ((tr != 255 && (tr != s_pnW.trSet || frame - s_pnW.denF > 600)) || (pe != 255 && (pe != s_pnW.peSet || frame - s_pnW.denF > 600))) {
			if (tr != 255) nat_call(PN_VEH_CAP, (uint64_t[]){fs((float)tr * 0.01f)}, 1);
			if (pe != 255) nat_call(PN_PED_CAP, (uint64_t[]){fs((float)pe * 0.01f)}, 1);
			s_pnW.trSet = (uint8_t)tr; s_pnW.peSet = (uint8_t)pe; s_pnW.denF = frame; s_pnW.ownDen = 1;
		}
	}
}

/* ---- pnut_swings ---- */
#define PN_SWING_TIME 4000 /* TASK_COMBAT's int: about one blow (duo.c M6d) */
#define PN_SWING_HOLD 30
#define PN_SWING_STALE 18
#define PN_SWING_MAX 3
static uint32_t s_pnSwRx, s_pnSwPlayed, s_pnSwSkip, s_pnSwOut;
static int32_t s_pnSwFrame, s_pnSwBurst, s_pnSwFails, s_pnSwLogs, s_pnSwOff;
static void pn_swing_stop(NpPeer* p)
{
	PnPeer* q = &s_pn[p - s_p];
	/* gently, and only while it is still in the fight (an immediate clear mid-punch crashed the PC game for PNUT) */
	if (q->swgEnd && ent_exists(p->ped) && (nat_call(PN_IN_MELEE, (uint64_t[]){p->ped[0], p->ped[1]}, 2) & 0xff))
		nat_call(PN_CLEAR_TASKS, (uint64_t[]){p->ped[0], p->ped[1], 0, 0}, 4);
	q->swgEnd = q->swgChk = q->swgArr = 0;
}
static void pn_forget(NpPeer* p) /* puppet_remove: a swing by or at this puppet ends */
{
	if (p < s_p || p >= s_p + NP_MAXP) return; /* M15b68: only real slots */
	if (s_pn[p - s_p].swgEnd) pn_swing_stop(p);
	if (p->ped[0] | p->ped[1])
		for (int i = 0; i < NP_MAXP; ++i)
			if (s_pn[i].swgEnd && s_pn[i].swgVic[0] == p->ped[0] && s_pn[i].swgVic[1] == p->ped[1]) pn_swing_stop(&s_p[i]);
}
static void pn_swing_take(const uint8_t* b, int n, int frame) /* CMD 8: u32 who swung, u32 at whom (0 nobody) */
{
	if (n < 14) { s_bad++; return; }
	uint32_t to = u32at(b + 10);
	NpPeer* p = peer(u32at(b + 6), 0);
	if (!p) return;
	PnPeer* q = &s_pn[p - s_p];
	s_pnSwRx++;
	if (!to || to == (uint32_t)s_myId || q->swgArr || q->swgEnd || frame - q->swgLast < 12) { s_pnSwSkip++; return; } /* at us: not shown (damage could count twice) */
	q->swgTo = to;
	q->swgArr = frame ? frame : 1;
}
/* 1 while a swing owns this puppet this frame. Fists only, one try per swing, no retry, no immediate clear */
__attribute__((noinline)) static int pn_swing_tick(NpPeer* p, int frame)
{
	if (!PN_SWINGS || !(npt_sw() & NPS_PNUT_SWINGS)) return 0;
	PnPeer* q = &s_pn[p - s_p];
	uint64_t* e = p->ped;
	if (q->swgEnd) {
		if (q->swgChk && frame >= q->swgChk) {
			q->swgChk = 0;
			if (nat_call(PN_IN_MELEE, (uint64_t[]){e[0], e[1]}, 2) & 0xff) { s_pnSwFails = 0; s_pnSwPlayed++; }
			else if (++s_pnSwFails >= 3) { s_pnSwOff = 1; duo_log("np: swings never started 3 times: replay off"); }
		}
		if (frame >= q->swgEnd) { pn_swing_stop(p); p->pMoving = p->pAiming = 0; p->wkGait = 0; q->swgLast = frame; return 0; }
		return 1;
	}
	if (!q->swgArr) return 0;
	if (frame - q->swgArr > PN_SWING_STALE) { q->swgArr = 0; s_pnSwSkip++; return 0; }
	if (s_pnSwOff || frame < s_pnSwBurst || frame - s_reviveFrame < 3 || frame == s_pnSwFrame || s_stallFrom || frame < s_graceUntil) return 0;
	int running = 0;
	for (int i = 0; i < NP_MAXP; ++i) running += s_pn[i].swgEnd != 0;
	if (running >= PN_SWING_MAX) return 0;
	const uint16_t bad = F_IN_VEHICLE | F_DEAD | F_RAGDOLL | F_JUMPING | F_CLIMBING | F_VAULTING | F_IN_AIR | F_AIMING | F_SHOOTING;
	NpPeer* v = peer(q->swgTo, 0);
	if (!v || v == p || frame - p->seen > 13 || p->pState != 2 || v->pState != 2 || (p->flags & bad) || (v->flags & (F_DEAD | F_IN_VEHICLE))
	    || p->pDead || v->pDead || p->rState == 1 || v->rState == 1 || p->vState == 2 || v->vState == 2 || p->climbDue || p->jumpDue
	    || frame - p->pAir < 20 || (p->weapon && p->weapon != NP_UNARMED) || (p->wHeld && p->wHeld != NP_UNARMED)) return 0;
	if (!ent_exists(e) || !ent_exists(v->ped)) return 0;
	if ((nat_call(NP_IS_ENTITY_DEAD, (uint64_t[]){e[0], e[1]}, 2) & 0xff) || (nat_call(PN_DEAD_OR_DYING, (uint64_t[]){e[0], e[1], 1}, 3) & 0xff)
	    || (nat_call(NP_IS_RAGDOLL, (uint64_t[]){e[0], e[1]}, 2) & 0xff) || (nat_call(NP_IS_FALLING, (uint64_t[]){e[0], e[1]}, 2) & 0xff)) return 0;
	NativeVector3 a = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){e[0], e[1], 1}, 3);
	NativeVector3 t = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){v->ped[0], v->ped[1], 1}, 3);
	float dx = t.x - a.x, dy = t.y - a.y, dz = t.z - a.z;
	if (dx * dx + dy * dy + dz * dz > 4.5f * 4.5f) { q->swgArr = 0; s_pnSwSkip++; return 0; } /* too far: it would run across the map */
	if (s_pnSwLogs < 40) { s_pnSwLogs++; char* m = ps(s_buf, "np: swing #"); m = pd(m, (int)p->id); m = ps(m, " at #"); pd(m, (int)v->id); duo_log(s_buf); }
	s_pnSwFrame = frame;
	q->swgEnd = frame + PN_SWING_HOLD; q->swgChk = frame + 6; q->swgArr = 0;
	q->swgVic[0] = v->ped[0]; q->swgVic[1] = v->ped[1];
	p->pMoving = p->pAiming = 0;
	nat_call(PN_TASK_COMBAT, (uint64_t[]){e[0], e[1], v->ped[0], v->ped[1], PN_SWING_TIME, 0, 0, 0}, 8);
	return 1;
}
/* our punches: a Square press arms 15 frames; the first frame in melee in it sends one SWING (type 16: u32 nearest puppet within 4 m, or 0) */
__attribute__((noinline)) static void pn_swing_out(int frame)
{
	static int last, armed;
	uint32_t ed = g_npPadEdge;
	g_npPadEdge = 0;
	if (!(npt_sw() & NPS_PNUT_SWINGS)) return;
	if (ed & PN_PAD_SQUARE) armed = frame ? frame : 1;
	if (!armed) return;
	if (frame < armed || frame - armed > 15) { armed = 0; return; }
	if (last && frame >= last && frame - last < 8) return;
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	if (!(me.slot[0] | me.slot[1]) || !(nat_call(PN_IN_MELEE, (uint64_t[]){me.slot[0], me.slot[1]}, 2) & 0xff)) return;
	NativeVector3 m = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){me.slot[0], me.slot[1], 1}, 3);
	uint32_t to = 0;
	float best = 16.f;
	for (int i = 0; i < NP_MAXP; ++i) {
		const NpPeer* p = &s_p[i];
		if (!p->seen || p->pState != 2 || (p->flags & (F_DEAD | F_IN_VEHICLE))) continue;
		float dx = p->x - m.x, dy = p->y - m.y, dz = p->z - m.z, d2 = dx * dx + dy * dy + dz * dz;
		if (d2 < best) { best = d2; to = p->id; }
	}
	last = frame ? frame : 1;
	armed = 0;
	uint8_t pk[9] = {'S', 'X', 'B', '1', 16};
	__builtin_memcpy(pk + 5, &to, 4);
	send_to_loader(pk, 9);
	if (s_pnSwOut++ < 24) { char* q = ps(s_buf, "np: my swing, at #"); pd(q, (int)to); duo_log(s_buf); }
}

/* ---- pnut_tags: name plates (name + health) over the 3 nearest puppets in view ---- */
#define PN_TAG_RANGE 120.f
#define PN_TAG_MAX 3
#define PN_TAG_RECTS 150
#define PN_TAG_CHARS 16
static uint32_t s_pnTagDrawn, s_pnTagBudget;
static float s_pnTagBox[PN_TAG_MAX][4]; /* M15b76: where this frame's plates are; np_label.inc keeps off them */
static int s_pnTagBoxes;
static void pn_aspect(void)
{
	if (s_aspect != 0.f) return;
	union { uint64_t u; float f; } a = {nat_call(NP_GET_ASPECT, (uint64_t[]){0}, 0)};
	s_aspect = (a.f >= 1.f && a.f <= 5.f) ? a.f : 16.f / 9.f;
}
static int pn_rect_room(void)
{
	int buf = (*(volatile uint8_t*)(uintptr_t)GAME_FRAME_BUFFER_INDEX & 1) != 0;
	volatile uint32_t* c = (volatile uint32_t*)(uintptr_t)(buf ? GAME_DRAW_COUNT_1 : GAME_DRAW_COUNT_0);
	int left = NP_RECT_ROOM - (int)*c;
	return left > 0 ? left : 0;
}
/* glyph_draw with an alpha; count only (draw 0) gives the rectangles it would take */
static int pn_glyph(uint8_t c, float x, float y, float dx, float dy, int r, int g, int b, int a, int draw)
{
	uint8_t rows[5];
	glyph(c, rows);
	int n = 0;
	for (int yy = 0; yy < 5; ++yy)
		for (int xx = 0; xx < 3; ++xx) {
			int bit = 4 >> xx;
			if (!(rows[yy] & bit)) continue;
			int w = 0, h = 0;
			while (xx + w < 3 && (rows[yy] & (4 >> (xx + w)))) ++w;
			while (yy + h < 5 && (rows[yy + h] & bit)) ++h;
			if (w >= h) h = 1; else w = 1;
			for (int j = yy; j < yy + h; ++j)
				for (int i = xx; i < xx + w; ++i) rows[j] &= (uint8_t)~(4 >> i);
			++n;
			if (draw && !np_rect(x + xx * dx, y + yy * dy, w * dx, h * dy, r, g, b, a)) return -1;
		}
	return n;
}
/* where panel_draw puts panel sf (same sums), so a plate never covers it */
static int pn_panel_box(int sf, float* box)
{
	const NpPanel* P = &s_pan[sf];
	if (!P->on || !P->nrows) return 0;
	int cols = P->cols ? P->cols : 32, n = P->nrows > NP_VROWS ? NP_VROWS : P->nrows;
	if (cols > 48) cols = 48;
	float dx = 0.0019f, dy = dx * s_aspect, w = (cols * 4 + 4) * dx, h = (n * 8 + 3) * dy;
	box[0] = sf == 0 ? 0.03f : 1.f - 0.03f - w; box[1] = sf == 0 ? 0.2f : 0.05f; box[2] = box[0] + w; box[3] = box[1] + h;
	return 1;
}
__attribute__((noinline)) static void pn_tags_tick(int frame, NativeVector3 mine)
{
	s_pnTagBoxes = 0;
	if (s_ime) return;
	struct { int i; float d2; } cand[5];
	int nc = 0;
	for (int i = 0; i < NP_MAXP; ++i) {
		const NpPeer* p = &s_p[i];
		if (!p->seen || p->pState != 2 || (p->flags & F_DEAD) || p->pDead || frame - p->seen > 60) continue;
		float dx = p->x - mine.x, dy = p->y - mine.y, dz = p->z - mine.z, d2 = dx * dx + dy * dy + dz * dz;
		if (d2 > PN_TAG_RANGE * PN_TAG_RANGE) continue;
		int k;
		if (nc < 5) k = nc++;
		else if (d2 < cand[4].d2) k = 4; /* full: the farthest goes */
		else continue;
		cand[k].i = i; cand[k].d2 = d2;
		while (k > 0 && cand[k].d2 < cand[k - 1].d2) { __typeof__(cand[0]) t = cand[k]; cand[k] = cand[k - 1]; cand[k - 1] = t; --k; }
	}
	if (!nc || pn_faded()) return;
	NativeVector3 cc = nat_vec3(NP_CAM_COORD, NULL, 0);
	NativeVector3 cr = nat_vec3(NP_CAM_ROT, (uint64_t[]){2}, 1);
	union { uint64_t u; float f; } fv = {nat_call(PN_CAM_FOV, NULL, 0)};
	if (!(sane(cc.x) && sane(cc.y) && sane(cc.z) && sane(cr.x) && sane(cr.z))) return;
	pn_aspect();
	float fov = fv.f > 5.f && fv.f < 150.f ? fv.f : 50.f, hf = fov * 0.5f * (3.14159265f / 180.f), chf = np_cos(hf);
	float tn = chf > 0.01f ? np_sin(hf) / chf : 1.f;
	float sy_ = np_sin(cr.z), cy_ = np_cos(cr.z), sp = np_sin(cr.x), cp = np_cos(cr.x);
	float F[3] = {-sy_ * cp, cy_ * cp, sp}, Rt[3] = {cy_, sy_, 0.f};
	float U[3] = {Rt[1] * F[2] - Rt[2] * F[1], Rt[2] * F[0] - Rt[0] * F[2], Rt[0] * F[1] - Rt[1] * F[0]};
	float placed[PN_TAG_MAX + 2][4];
	int np_ = 0, drawn = 0, left = PN_TAG_RECTS;
	for (int sf = 0; sf < 2; ++sf) if (pn_panel_box(sf, placed[np_])) np_++;
	int panels = np_;
	for (int k = 0; k < nc && drawn < PN_TAG_MAX; ++k) {
		NpPeer* p = &s_p[cand[k].i];
		const PnPeer* q = &s_pn[cand[k].i];
		float d = pn_sqrt(cand[k].d2);
		float a = (d - 4.f) / (PN_TAG_RANGE - 4.f); a = a < 0.f ? 0.f : a > 1.f ? 1.f : a;
		float scale = 1.f - 0.28f * a, t = (PN_TAG_RANGE - d) / 7.f; t = t < 0.f ? 0.f : t > 1.f ? 1.f : t;
		float op = t * t * (3.f - 2.f * t);
		if (op <= 0.03f || !ent_exists(p->ped)) continue;
		NativeVector3 c = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){p->ped[0], p->ped[1], 1}, 3);
		if (!sane(c.x) || !sane(c.y) || !sane(c.z)) continue;
		if ((c.x - p->x) * (c.x - p->x) + (c.y - p->y) * (c.y - p->y) > 2500.f) continue; /* stale handle or still being placed */
		float d0 = c.x - cc.x, d1 = c.y - cc.y, d2 = c.z + 1.0f - cc.z, zf = d0 * F[0] + d1 * F[1] + d2 * F[2];
		if (zf < 0.3f) continue;
		float sx = 0.5f + 0.5f * (d0 * Rt[0] + d1 * Rt[1] + d2 * Rt[2]) / (zf * tn * s_aspect);
		float sy = 0.5f - 0.5f * (d0 * U[0] + d1 * U[1] + d2 * U[2]) / (zf * tn);
		if (sx < 0.04f || sx > 0.96f || sy < 0.08f || sy > 0.96f) continue;
		char txt[PN_TAG_CHARS + 1], hb[8];
		int n = 0, need = 2, hn = 0, withHp = 0;
		while (n < PN_TAG_CHARS && p->name[n]) { txt[n] = p->name[n]; ++n; }
		while (n > 0 && (txt[n - 1] == ' ' || txt[n - 1] == '?')) --n;
		if (!n) { const char* s = "Player"; while (s[n]) { txt[n] = s[n]; ++n; } }
		txt[n] = 0;
		for (int i = 0; i < n; ++i) if (txt[i] != ' ') need += pn_glyph((uint8_t)txt[i], 0, 0, 0, 0, 0, 0, 0, 0, 0);
		if (!s_pltUp && (need > left || need > pn_rect_room())) { s_pnTagBudget++; continue; }
		if (q->hpMax > 0) {
			hn = (int)(pd(hb, q->hp) - hb);
			int hneed = 2;
			for (int i = 0; i < hn; ++i) hneed += pn_glyph((uint8_t)hb[i], 0, 0, 0, 0, 0, 0, 0, 0, 0);
			withHp = s_pltUp || (need + hneed <= left && need + hneed <= pn_rect_room());
			if (withHp) need += hneed;
		}
		float dy = 0.00295f * scale, dx = dy / s_aspect;
		float w = (n * 4 + 6 + (withHp ? (hn + 1) * 4 : 0)) * dx, h = 9 * dy, barH = withHp ? 2.5f * dy : 0.f;
		float x0 = sx - w / 2, y0 = sy - 11 * dy;
		if (x0 < 0.012f) x0 = 0.012f;
		if (x0 > 0.988f - w) x0 = 0.988f - w;
		float bx[4] = {x0, y0, x0 + w, y0 + h + barH};
		int clash = 0;
		for (int i = 0; i < np_ && !clash; ++i) {
			float m = i < panels ? 0.f : 0.004f;
			clash = bx[0] < placed[i][2] + m && bx[2] > placed[i][0] - m && bx[1] < placed[i][3] + m && bx[3] > placed[i][1] - m;
		}
		if (clash) continue;
		int al = (int)(op * 255.f);
		PltPlate* P = (npt_sw() & NPS_PANEL_TEXT) ? plates_new(x0, y0, w, h, op) : 0;
		if (P) {
			__builtin_memcpy(P->name, txt, (unsigned)n + 1); P->rgb[0] = 255; P->rgb[1] = 246; P->rgb[2] = 236;
			if (withHp) {
				float fr = (float)q->hp / (float)(q->hpMax > 100 ? q->hpMax : 100);
				P->share = fr < 0.f ? 0.f : fr > 1.f ? 1.f : fr; P->bar = barH * 2160.f;
				P->hrgb[0] = fr > 0.6f ? 96 : fr > 0.3f ? 240 : 235; P->hrgb[1] = fr > 0.6f ? 222 : fr > 0.3f ? 200 : 72; P->hrgb[2] = fr > 0.6f ? 120 : 72;
				for (int i = 0; i < hn && i < 7; ++i) P->hp[i] = hb[i];
			}
		}
		if (P && s_pltUp) goto shown;
		if (!np_rect(x0, y0, w, h, 23, 21, 32, (int)(232.f * op))) break;
		np_rect(x0, y0, dx, h, 235, 144, 154, (int)(247.f * op));
		for (int i = 0; i < n; ++i)
			if (txt[i] != ' ' && pn_glyph((uint8_t)txt[i], x0 + (4 + i * 4) * dx, y0 + 2 * dy, dx, dy, 255, 246, 236, al, 1) < 0) break;
		if (withHp) {
			float fr = (float)q->hp / (float)(q->hpMax > 100 ? q->hpMax : 100);
			fr = fr < 0.f ? 0.f : fr > 1.f ? 1.f : fr;
			int r = fr > 0.6f ? 96 : fr > 0.3f ? 240 : 235, g = fr > 0.6f ? 222 : fr > 0.3f ? 200 : 72, bb = fr > 0.6f ? 120 : 72;
			for (int i = 0; i < hn; ++i)
				if (pn_glyph((uint8_t)hb[i], x0 + (4 + (n + 1 + i) * 4) * dx, y0 + 2 * dy, dx, dy, r, g, bb, al, 1) < 0) break;
			np_rect(x0, y0 + h, w, barH, 23, 21, 32, (int)(232.f * op));
			if (fr > 0.f) np_rect(x0, y0 + h, w * fr, barH, r, g, bb, (int)(247.f * op));
		}
		left -= need;
	shown:
		__builtin_memcpy(placed[np_++], bx, sizeof bx);
		__builtin_memcpy(s_pnTagBox[s_pnTagBoxes++], bx, sizeof bx);
		drawn++;
		s_pnTagDrawn++;
	}
}

/* ---- pnut_guns: our bullets as hits (SXB1 HIT kind 1). Puppets are invincible here, so the hit is worked out like a hitscan:
 * when IS_PED_SHOOTING says a shot left, a ray from the rendered camera along its look direction is tried against an upright
 * cylinder around each live puppet; the nearest is hit unless the map is in the way. Damage numbers are PNUT's guesses. ---- */
typedef struct { uint32_t grp; int16_t dmg, range, gap; } PnGun;
static const PnGun k_pnGun[] = {
	{0x18d5fa97u, 26, 60, 4}, {0xbe5b8969u, 60, 60, 8}, {0xc6e9a5c5u, 22, 70, 2}, {0x39d5c192u, 32, 120, 3},
	{0x451b04bcu, 34, 120, 2}, {0x33431399u, 90, 35, 14}, {0xb7bbd827u, 100, 300, 20}, /* pistol revolver SMG rifle MG shotgun sniper */
};
#define PN_GUN_R 0.5f
#define PN_GUN_MAX 3000
static uint32_t s_pnGunShots, s_pnGunHits, s_pnGunCover, s_pnGunCapped;
static int pn_gun_live(const NpPeer* p, int frame)
{
	return p->seen && frame - p->seen <= 20 && p->pState == 2 && !p->pDead && p->rState != 1 && !(p->flags & (F_DEAD | F_IN_VEHICLE));
}
/* ray o + t d (unit d) vs an upright cylinder at (cx, cy), z0..z1, radius r: the first t >= tMin inside it */
static int pn_cyl(const float* o, const float* d, float cx, float cy, float z0, float z1, float r, float tMin, float* tOut)
{
	float ox = o[0] - cx, oy = o[1] - cy, a = d[0] * d[0] + d[1] * d[1], c = ox * ox + oy * oy - r * r, lo = -1e30f, hi = 1e30f;
	if (a < 1e-6f) { if (c > 0.f) return 0; }
	else {
		float b = d[0] * ox + d[1] * oy, disc = b * b - a * c;
		if (disc < 0.f) return 0;
		float sq = pn_sqrt(disc);
		lo = (-b - sq) / a; hi = (-b + sq) / a;
	}
	if (d[2] > 1e-6f || d[2] < -1e-6f) {
		float t0 = (z0 - o[2]) / d[2], t1 = (z1 - o[2]) / d[2];
		if (t0 > t1) { float x = t0; t0 = t1; t1 = x; }
		if (t0 > lo) lo = t0;
		if (t1 < hi) hi = t1;
	} else if (o[2] < z0 || o[2] > z1) return 0;
	if (lo < tMin) lo = tMin;
	if (lo > hi) return 0;
	*tOut = lo;
	return 1;
}
static const PnGun* pn_gun_for(uint32_t w)
{
	static uint32_t lastW;
	static int lastI = -2;
	if (w == lastW && lastI != -2) return lastI >= 0 ? &k_pnGun[lastI] : 0;
	int idx = -1;
	if (nat_call(NP_IS_WEAPON_VALID, (uint64_t[]){w}, 1) & 0xff) {
		uint32_t grp = (uint32_t)nat_call(NP_GET_WEAPONTYPE_GROUP, (uint64_t[]){w}, 1);
		for (int i = 0; i < (int)(sizeof k_pnGun / sizeof k_pnGun[0]); ++i) if (k_pnGun[i].grp == grp) idx = i;
	}
	lastW = w; lastI = idx;
	char* q = ps(s_buf, "np: gun hits: weapon "); q = px32(q, w); ps(q, idx >= 0 ? " counts" : " has no row");
	duo_log(s_buf);
	return idx >= 0 ? &k_pnGun[idx] : 0;
}
__attribute__((noinline)) static void pn_gun_out(int frame)
{
	static int lastShot = -1000, winAt, winN, tgtAt[NP_MAXP];
	if (!(npt_sw() & NPS_PNUT_GUNS) || s_pnGunHits >= PN_GUN_MAX || s_stallFrom) return;
	int any = 0;
	for (int i = 0; i < NP_MAXP && !any; ++i) any = pn_gun_live(&s_p[i], frame); /* nobody to hit: not one native call */
	if (!any) return;
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	uint64_t e[2] = {me.slot[0], me.slot[1]};
	if (!(e[0] | e[1]) || !(nat_call(NP_IS_PED_SHOOTING, (uint64_t[]){e[0], e[1]}, 2) & 0xff)) return;
	uint64_t wout[2] __attribute__((aligned(16))) = {0, 0};
	nat_call(NP_GET_CURRENT_PED_WEAPON, (uint64_t[]){e[0], e[1], (uint64_t)(uintptr_t)wout, 0, 0}, 5);
	uint32_t w = (uint32_t)wout[0];
	if (!w || w == NP_UNARMED) return; /* a punch also counts as shooting */
	const PnGun* g = pn_gun_for(w);
	if (!g || (frame >= lastShot && frame - lastShot < g->gap)) return;
	lastShot = frame;
	if (nat_call(NP_IS_ENTITY_DEAD, (uint64_t[]){e[0], e[1]}, 2) & 0xff) return;
	NativeResult vr = nat_result(NATIVE_GET_VEHICLE_PED_IS_IN, (uint64_t[]){e[0], e[1], 0}, 3);
	if (vr.slot[0] | vr.slot[1]) return; /* no shots from a car */
	s_pnGunShots++;
	NativeVector3 cc = nat_vec3(NP_CAM_COORD, NULL, 0), cr = nat_vec3(NP_CAM_ROT, (uint64_t[]){2}, 1);
	NativeVector3 m = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){e[0], e[1], 1}, 3);
	if (!(sane(cc.x) && sane(cc.y) && sane(cc.z) && sane(cr.x) && sane(cr.z) && sane(m.x) && sane(m.y) && sane(m.z))) return;
	float cp = np_cos(cr.x), o[3] = {cc.x, cc.y, cc.z}, d[3] = {-np_sin(cr.z) * cp, np_cos(cr.z) * cp, np_sin(cr.x)};
	float chest[3] = {m.x, m.y, m.z + 0.35f};
	float tS = (chest[0] - o[0]) * d[0] + (chest[1] - o[1]) * d[1] + (chest[2] - o[2]) * d[2], tMin = tS - 0.3f;
	if (tMin < 0.f) tMin = 0.f;
	if (tS > 12.f) return; /* the camera is not with our player */
	float tMax = tS + (float)g->range, bt = tMax + 1.f;
	int k = -1, head = 0;
	for (int i = 0; i < NP_MAXP; ++i) {
		const NpPeer* p = &s_p[i];
		if (!pn_gun_live(p, frame)) continue;
		float vx = p->x - o[0], vy = p->y - o[1], vz = p->z - o[2], t0 = vx * d[0] + vy * d[1] + vz * d[2];
		if (t0 < tMin - 8.f || t0 > tMax + 8.f || vx * vx + vy * vy + vz * vz - t0 * t0 > 64.f) continue;
		float c[3] = {p->x, p->y, p->z}, t;
		if (ent_exists(p->ped)) { NativeVector3 pc = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){p->ped[0], p->ped[1], 1}, 3); if (sane(pc.x) && sane(pc.y) && sane(pc.z)) { c[0] = pc.x; c[1] = pc.y; c[2] = pc.z; } }
		if (!pn_cyl(o, d, c[0], c[1], c[2] - 1.0f, c[2] + 0.85f, PN_GUN_R, tMin, &t) || t > tMax || t >= bt) continue;
		bt = t; k = i; head = o[2] + t * d[2] > c[2] + 0.55f;
	}
	if (k < 0) return;
	NpPeer* p = &s_p[k];
	if (tgtAt[k] && frame >= tgtAt[k] && frame - tgtAt[k] < 3) { s_pnGunCapped++; return; }
	if (frame - winAt >= 30 || frame < winAt) { winAt = frame; winN = 0; }
	if (winN >= 14) { s_pnGunCapped++; return; }
	float back = bt - 0.4f > tMin ? bt - 0.4f : tMin, to[3] = {o[0] + d[0] * back, o[1] + d[1] * back, o[2] + d[2] * back};
	float gx = to[0] - chest[0], gy = to[1] - chest[1], gz = to[2] - chest[2];
	if (gx * gx + gy * gy + gz * gz > 0.5f) { /* the map between our chest and the body (flags 1: map only, as duo.c los_clear) */
		int32_t h = (int32_t)nat_call(PN_SHAPE_LOS, (uint64_t[]){vxy(chest[0], chest[1]), fs(chest[2]), vxy(to[0], to[1]), fs(to[2]), 1, e[0], e[1], 7}, 8);
		uint64_t hit[2] __attribute__((aligned(16))) = {0, 0}, end[2] __attribute__((aligned(16))) = {0, 0};
		uint64_t nrm[2] __attribute__((aligned(16))) = {0, 0}, ent[2] __attribute__((aligned(16))) = {0, 0};
		uint32_t st = (uint32_t)nat_call(PN_SHAPE_RES, (uint64_t[]){(uint64_t)(uint32_t)h, (uint64_t)(uintptr_t)hit, (uint64_t)(uintptr_t)end, (uint64_t)(uintptr_t)nrm, (uint64_t)(uintptr_t)ent, 0}, 6);
		if (st == 2 && (hit[0] & 0xff)) { s_pnGunCover++; return; }
	}
	float dist = bt - tS > 0.f ? bt - tS : 0.f, half = (float)g->range * 0.5f, f = 1.f;
	if (dist > half) f = 1.f - 0.5f * (dist - half) / half;
	if (f < 0.5f) f = 0.5f;
	int dmg = (int)((float)g->dmg * f * (head ? 2.f : 1.f) + 0.5f);
	dmg = dmg < 1 ? 1 : dmg > 250 ? 250 : dmg;
	winN++; tgtAt[k] = frame ? frame : 1; s_pnGunHits++;
	NativeVector3 at = {o[0] + d[0] * bt, o[1] + d[1] * bt, o[2] + d[2] * bt, 0.f};
	send_hit(p, dmg, w, 1, &at);
}

/* ---- the hooks netplay.c calls ---- */
static int pn_cmd(const uint8_t* b, int n, int frame) /* take() CMD: 1 = handled here */
{
	uint32_t sw = npt_sw();
	if (PN_HITS && b[5] == 3 && (sw & NPS_PNUT_HITS)) { if (n < 27) s_bad++; else pn_hit_in(b, frame); return 1; }
	if (PN_CARS && (b[5] == 5 || b[5] == 6) && (sw & NPS_PNUT_CARS)) { pn_car_cmd(b, n, frame); return 1; }
	if (b[5] == 7) { if (PN_WORLD && (sw & NPS_PNUT_WORLD)) pn_world_take(b, n, frame); return 1; } /* quietly dropped when off: 4 a second */
	if (b[5] == 8) { if (PN_SWINGS && (sw & NPS_PNUT_SWINGS)) pn_swing_take(b, n, frame); return 1; }
	return 0;
}
static void pn_reset(void) /* the bridge is gone or we left the server */
{
	if (PN_CARS) pn_car_clear();
	if (PN_WORLD) pn_world_release();
}
/* pnut (M25c, here as report type 0x70): where the cars the server made for our player really are, so the bridge can show a car nobody has
 * sat in to the others (shared car, bridge --pnut sharecar), and one that was pushed. u8 version 1, u8 n (<= 3), n x { u32 object id,
 * f32 x y z, f32 heading pitch roll (degrees) } = 2 + 28 n bytes after the type. Every 30 frames when a pose moved a quarter metre
 * or a degree, all of them every 300 frames; nothing at all while there is no live server car. */
#define PN_ROT 0x6f60530u /* GET_ENTITY_ROTATION (entity, order) -> Vector3 */
static void pn_car_report(int frame)
{
	static float s_last[PN_SRV_MAX][7];
	static int s_lastAt, s_lastN;
	if (s_lastAt && frame >= s_lastAt && frame - s_lastAt < 30) return;
	float cur[PN_SRV_MAX][7];
	int n = 0;
	for (int i = 0; i < PN_SRV_MAX; ++i) {
		const PnCar* v = &s_pnCar[i];
		if (v->st != 3 || !ent_exists(v->e)) continue;
		NativeVector3 c = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){v->e[0], v->e[1], 1}, 3);
		NativeVector3 r = nat_vec3(PN_ROT, (uint64_t[]){v->e[0], v->e[1], 2}, 3);
		union { uint64_t u; float f; } hd = {nat_call(NP_GET_ENTITY_HEADING, (uint64_t[]){v->e[0], v->e[1]}, 2)};
		if (!sane(c.x) || !sane(c.y) || !sane(c.z) || !sane(r.x) || !sane(r.y) || !(hd.f > -7.f && hd.f < 7.f)) continue;
		cur[n][0] = (float)v->id; cur[n][1] = c.x; cur[n][2] = c.y; cur[n][3] = c.z;
		cur[n][4] = hd.f * 57.29578f; cur[n][5] = r.x * 57.29578f; cur[n][6] = r.y * 57.29578f;
		++n;
	}
	if (!n) { s_lastN = 0; return; }
	int moved = n != s_lastN;
	for (int i = 0; i < n && !moved; ++i) {
		if (cur[i][0] != s_last[i][0]) { moved = 1; break; }
		for (int k = 1; k < 7; ++k) { float d = cur[i][k] - s_last[i][k]; if (d > (k < 4 ? .25f : 1.f) || d < -(k < 4 ? .25f : 1.f)) moved = 1; }
	}
	if (!moved && s_lastAt && frame >= s_lastAt && frame - s_lastAt < 300) return;
	s_lastAt = frame ? frame : 1;
	s_lastN = n;
	for (int i = 0; i < n; ++i) for (int k = 0; k < 7; ++k) s_last[i][k] = cur[i][k];
	for (int i = 0; i < n; i += 3) {
		int m = n - i > 3 ? 3 : n - i;
		uint8_t b[5 + 2 + 28 * 3] = {'S', 'X', 'B', '1', 0x70, 1, (uint8_t)m};
		for (int j = 0; j < m; ++j) {
			uint32_t id = (uint32_t)cur[i + j][0];
			__builtin_memcpy(b + 7 + 28 * j, &id, 4);
			for (int k = 1; k < 7; ++k) __builtin_memcpy(b + 7 + 28 * j + 4 * k, &cur[i + j][k], 4);
		}
		send_to_loader(b, 7 + 28 * m);
	}
}
__attribute__((noinline)) static void pn_tick(int frame, int burst)
{
	uint32_t sw = npt_sw();
	if (burst || frame - s_rxFrame > 15) { s_pnSwBurst = frame + 45; for (int i = 0; i < NP_MAXP; ++i) s_pn[i].swgArr = 0; } /* a burst or a gap: no swings for 1.5 s */
	if (PN_WORLD && (sw & NPS_PNUT_WORLD)) pn_world_tick(frame); else if (PN_WORLD && s_pnW.have) pn_world_release();
	if (s_myId) { if (PN_SWINGS) pn_swing_out(frame); if (PN_GUNS) pn_gun_out(frame); } else g_npPadEdge = 0;
	if (frame - s_lastReport == 1 && (s_pnTagDrawn | s_pnSwRx | s_pnSwOut | s_pnGunShots)) {
		char* q = ps(s_buf, "np: pnut tags "); q = pd(q, (int)s_pnTagDrawn); q = ps(q, " nobudget "); q = pd(q, (int)s_pnTagBudget);
		q = ps(q, " swings rx/played/skip/out "); q = pd(q, (int)s_pnSwRx); q = ps(q, "/"); q = pd(q, (int)s_pnSwPlayed); q = ps(q, "/"); q = pd(q, (int)s_pnSwSkip); q = ps(q, "/"); pd(q, (int)s_pnSwOut);
		duo_log(s_buf);
		q = ps(s_buf, "np: pnut guns shots "); q = pd(q, (int)s_pnGunShots); q = ps(q, " hits "); q = pd(q, (int)s_pnGunHits);
		q = ps(q, " cover "); q = pd(q, (int)s_pnGunCover); q = ps(q, " capped "); pd(q, (int)s_pnGunCapped);
		duo_log(s_buf);
	}
	if (!(sw & (NPS_PNUT_CARS | NPS_PNUT_TAGS))) return;
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	if (!(me.slot[0] | me.slot[1])) return;
	NativeVector3 mine = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){me.slot[0], me.slot[1], 1}, 3);
	if (PN_CARS && (sw & NPS_PNUT_CARS)) { pn_car_tick(frame, me.slot, mine); pn_car_report(frame); }
	if (PN_TAGS && (sw & NPS_PNUT_TAGS) && frame - s_linkSeen <= 300) pn_tags_tick(frame, mine);
}
