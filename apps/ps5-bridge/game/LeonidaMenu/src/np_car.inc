/* M15b70: CMD 56 CAR, and the report CAR (type 0x61, PS5 -> bridge, twice a second and only to a bridge that sends CMD 56:
 * u8 flags, u16 broken parts, f32 body 0-1, f32 x y z of the waypoint). Calls as FasterMP's damage.rs, vehicle_lights.rs
 * and world.rs make them; addresses from tools/ps5-natives-merged.tsv. */
#define NPC_FIXED 0x7195430u      /* 562E51A9867EED7D SET_VEHICLE_FIXED (car) */
#define NPC_BODY 0x719f5f0u       /* 81CC3E91BDEEC47A GET_VEHICLE_BODY_HEALTH (car) float 0-1 */
#define NPC_SPEED 0x6f5c270u      /* 5ACC207E04945AEF GET_ENTITY_SPEED (car) float */
#define NPC_SEAT 0x719caf0u       /* 8F49AC9944BF22DD GET_PED_IN_VEHICLE_SEAT (car, int) ped */
#define NPC_WINDOW 0x71a3280u     /* C1FA4ED3F186EF59 IS_VEHICLE_WINDOW_INTACT (car, int) */
#define NPC_DOOR 0x719d7c0u       /* FD52CBFD168644A9 IS_VEHICLE_DOOR_BROKEN (car, int) */
#define NPC_LIGHTS 0x7196ba0u     /* 6AD351829D60F5F1 SET_VEHICLE_LIGHTS (car, int) 0 the game's, 1 off, 2 on */
#define NPC_HEADLIGHTS 0x71a0a90u /* 4F5D183C846CFE99 SET_HEADLIGHT_STATE_OF_VEHICLE (car, int, int, int) */
#define NPC_RUNNING 0x71aec20u    /* D33613CFE552CF8A GET_IS_VEHICLE_ENGINE_RUNNING (car) */
#define NPC_WAY_ON 0x7115650u     /* 3954A11BDFD4E440 IS_WAYPOINT_ACTIVE () */
#define NPC_WAY_AT 0x7116cb0u     /* 3C0878C4D64CF2F8 GET_WAYPOINT_COORDS () Vector3 */
static NpCar s_c;
static uint64_t s_cCar[2];
static uint32_t s_cParts;
static int s_cTick, s_cLook, s_cLogs;

static void car_take(const uint8_t* b, int n, int frame) { if (!npcar_take(&s_c, b, n, frame)) s_bad++; }
static float car_f(uint32_t h, const uint64_t* e) { union { uint64_t u; float f; } v = {nat_call(h, (uint64_t[]){e[0], e[1]}, 2)}; return v.f; }
static void car_lights(const uint64_t* e, int mode)
{
	nat_call(NPC_HEADLIGHTS, (uint64_t[]){e[0], e[1], (uint64_t)mode, 0, 0}, 5);
	nat_call(NPC_LIGHTS, (uint64_t[]){e[0], e[1], (uint64_t)mode}, 3);
}
static void car_free(const uint64_t* e) /* the last argument: a seated driver may start it again */
{
	nat_call(NP_ENGINE_ON, (uint64_t[]){e[0], e[1], nat_call(NPC_RUNNING, (uint64_t[]){e[0], e[1]}, 2) & 0xff, 1, 0}, 5);
}
static void car_log(const char* w) { if (s_cLogs++ < 60) duo_log(w); }

static void car_tick(int frame)
{
	if (!s_c.live && !(s_cCar[0] | s_cCar[1])) return;
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	if (!(me.slot[0] | me.slot[1])) return;
	NativeResult in = nat_result(NATIVE_GET_VEHICLE_PED_IS_IN, (uint64_t[]){me.slot[0], me.slot[1], 0}, 3);
	uint64_t* v = in.slot;
	int inCar = (v[0] | v[1]) != 0, driving = 0;
	if (inCar) {
		NativeResult at = nat_result(NPC_SEAT, (uint64_t[]){v[0], v[1], (uint64_t)(int64_t)-1}, 3);
		driving = at.slot[0] == me.slot[0] && at.slot[1] == me.slot[1];
		for (int i = 0; i < NP_MAXP; ++i) /* never another player's car */
			if (s_p[i].seen && s_p[i].vState && s_p[i].veh[0] == v[0] && s_p[i].veh[1] == v[1]) driving = 0;
	}
	int changed = v[0] != s_cCar[0] || v[1] != s_cCar[1];
	if ((s_cCar[0] | s_cCar[1]) && (changed || !driving || !s_c.live)) { /* left it: what was held there goes back */
		if ((s_c.didLights || s_c.didEngine == 1) && ent_exists(s_cCar)) {
			if (s_c.didLights) car_lights(s_cCar, 0);
			if (s_c.didEngine == 1) car_free(s_cCar);
			car_log("np: car: lights and engine are the game's again");
		}
		s_c.didLights = s_c.didEngine = 0;
		s_cCar[0] = s_cCar[1] = 0;
	}
	if (driving && s_c.live) { s_cCar[0] = v[0]; s_cCar[1] = v[1]; }
	if (!s_c.live) return;
	float body = 1.f, speed = 0.f;
	int still = 0, side = 0;
	if (inCar && (s_c.action || frame >= s_cLook || frame < s_cLook - 15)) { /* windows and doors: 14 calls, twice a second at most unless asked */
		s_cLook = frame + 15; s_cParts = 0;
		for (int w = 0; w < 8; ++w) if (!(nat_call(NPC_WINDOW, (uint64_t[]){v[0], v[1], (uint64_t)w}, 3) & 0xff)) s_cParts |= 1u << w;
		for (int d = 0; d < 6; ++d) if (nat_call(NPC_DOOR, (uint64_t[]){v[0], v[1], (uint64_t)d}, 3) & 0xff) s_cParts |= 256u << d;
	}
	int report = s_linked && s_myId && (frame - s_cTick >= 15 || frame < s_cTick);
	if (inCar && (report || s_c.action)) {
		body = car_f(NPC_BODY, v); speed = car_f(NPC_SPEED, v);
		still = speed >= 0.f && speed <= 0.5f;
		float up = car_f(NP_GET_UPRIGHT, v);
		side = up < 0.5f; /* PC: rolled more than 60 degrees */
	}
	if (!inCar) s_cParts = 0;
	NpCarDo d = npcar_tick(&s_c, frame, driving, changed, still, side, body < 0.999f || s_cParts);
	if (d.bits & NPCAR_FIX) { nat_call(NPC_FIXED, (uint64_t[]){v[0], v[1]}, 2); s_cLook = 0; car_log("np: car repaired"); }
	if (d.bits & NPCAR_FLIP) { nat_call(NP_ON_GROUND_PROPERLY, (uint64_t[]){v[0], v[1], 0, 0, 0}, 5); car_log("np: car turned upright"); }
	if (d.bits & NPCAR_LIGHTS) car_lights(v, d.lights);
	if (d.bits & NPCAR_ENGINE) {
		int runs = (nat_call(NPC_RUNNING, (uint64_t[]){v[0], v[1]}, 2) & 0xff) != 0, on = d.engine == 2;
		if (runs != on) { nat_call(NP_ENGINE_ON, (uint64_t[]){v[0], v[1], (uint64_t)on, 1, (uint64_t)!on}, 5); car_log(on ? "np: car: engine on" : "np: car: engine off"); }
	}
	if (d.bits & NPCAR_ENGINE_FREE) car_free(v);
	if (!report) return;
	s_cTick = frame;
	int way = (nat0(NPC_WAY_ON) & 0xff) != 0;
	NativeVector3 w = {0};
	if (way) w = nat_vec3(NPC_WAY_AT, NULL, 0);
	uint8_t m[24] = {'S', 'X', 'B', '1', 0x61};
	m[5] = (uint8_t)(inCar | driving << 1 | still << 2 | side << 3 | way << 4);
	m[6] = (uint8_t)s_cParts; m[7] = (uint8_t)(s_cParts >> 8);
	float f[4] = {body, w.x, w.y, w.z};
	__builtin_memcpy(m + 8, f, 16);
	send_to_loader(m, 24);
}
