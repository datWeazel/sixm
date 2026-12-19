#include "runtime.h"
#include "scan.h"
#include "offsets.h"

// inlined into script_hook @ 0x2365-0x4830
static Entity veh_player(void)
{
	NativeResult r = nat_result(NATIVE_PLAYER_PED_ID, 0, 0);
	return (Entity){{r.slot[0], r.slot[1]}};
}

static int veh_valid(Entity e)
{
	return (e.slot[0] | e.slot[1]) != 0;
}
static intptr_t veh_resolve(Entity* e)
{
	return veh_valid(*e) ? ((intptr_t (*)(Entity*))(uintptr_t)GAME_ENTITY_FROM_HANDLE)(e) : 0;
}
static Entity veh_current(Entity ped)
{
	uint64_t args[] = {ped.slot[0], ped.slot[1], 0};
	NativeResult r = nat_result(NATIVE_GET_VEHICLE_PED_IS_IN, args, 3);
	return (Entity){{r.slot[0], r.slot[1]}};
}
static void veh_coords(Entity ped, NativeVector3* pos)
{
	uint64_t args[] = {ped.slot[0], ped.slot[1], 1};
	*pos = nat_vec3(NATIVE_GET_ENTITY_COORDS, args, 3);
}
static Entity veh_player_car(void)
{
	Entity ped = veh_player();
	if (!veh_valid(ped)) return (Entity){{0, 0}};
	NativeVector3 pos;
	veh_coords(ped, &pos);
	return veh_current(ped);
}
static void veh_native_token(uintptr_t handler, Entity e, uint32_t token)
{
	nat3(handler, e.slot[0], e.slot[1], token);
}

// inlined into script_hook @ 0x421b-0x4846
static void veh_look_tick(void)
{
	static int dirt, god, tyres;
	int requested_dirt = g_vDirt, wash = g_vWash;
	if ((god || g_vGod || tyres || g_vTyres) && (uint32_t)g_frame % 15 == 0) {
		Entity car = veh_player_car();
		if (veh_resolve(&car)) {
			if (god || g_vGod) {
				veh_native_token(NATIVE_SET_ENTITY_INVINCIBLE, car, g_vGod != 0);
				god = g_vGod;
			}
			if (tyres || g_vTyres) {
				veh_native_token(NATIVE_0xCAEF901A142F5B16, car, g_vTyres == 0);
				tyres = g_vTyres;
			}
		}
	}
	if (wash || requested_dirt != dirt) {
		g_vWash = 0;
		dirt = requested_dirt;
		Entity ped = veh_player();
		if (!veh_valid(ped)) return;
		NativeVector3 pos;
		veh_coords(ped, &pos);
		Entity car = veh_current(ped);
		if (!veh_resolve(&car)) {
			hook_sound(0xc9206cac);
			return;
		}
		if (wash) {
			nat2(NATIVE_0x64F3F1110638A77E, car.slot[0], car.slot[1]);
			dirt = g_vDirt = 0;
			++g_rev;
		} else if (requested_dirt >= 0) {
			nat3(NATIVE_0x116EA2F58A73CB9F, car.slot[0], car.slot[1], nat_float((float)requested_dirt * 0.01f));
		}
		hook_sound(0x45021b6f);
	}
}

static uint8_t* veh_item_registry(uint32_t* count, uint32_t** offsets)
{
	uint8_t* registry = *(uint8_t**)(uintptr_t)GAME_VEHICLE_ITEM_REGISTRY;
	uint8_t* base = *(uint8_t**)(uintptr_t)GAME_RESOURCE_BASE;
	if (!registry || !base) return 0;
	*count = *(uint32_t*)(registry + 0x14);
	*offsets = *(uint32_t**)(registry + 0x18);
	return *offsets && *count && *count < 200000 ? base : 0;
}
static int veh_paint_index(uint8_t* item)
{
	uint8_t** refs = *(uint8_t***)(item + 0x30);
	if (!refs) return 0;
	uint8_t* ref = refs[item[0x70]];
	if (!ref) return 0;
	uint8_t* value = *(uint8_t**)(ref + 0x10);
	if (!value) return 0;
	uintptr_t vt = *(uintptr_t*)value;
	return vt == GAME_VEHICLE_PAINT_REF_A || vt == GAME_VEHICLE_PAINT_REF_B ? *(int*)(value + 0x10) : 0;
}
static int veh_item_category(uint8_t* item, uint32_t category)
{
	if (*(uintptr_t*)item != GAME_VEHICLE_ITEM_VTABLE || item[0x19] != 1) return 0;
	uint8_t* cat = *(uint8_t**)(item + 0x10);
	return (cat ? *(uint32_t*)(cat + 0xc) : 0) == category;
}
static uint32_t veh_paint_token(uint32_t category, int paint)
{
	uint32_t n, *offsets;
	uint8_t* base = veh_item_registry(&n, &offsets);
	if (!base) return 0;
	for (uint32_t i = 0; i < n; ++i) {
		if (!offsets[i]) continue;
		uint8_t* item = base + offsets[i];
		if (veh_item_category(item, category) && veh_paint_index(item) == paint) return *(uint32_t*)(item + 0x1c);
	}
	return 0;
}

// inlined into script_hook @ 0x345f-0x421b, cold blocks 0x36af, 0x3fcd, 0x40c1
static void veh_item_tick(void)
{
	static uint32_t txt;
	if (!(txt++ & 127)) {
		if (!(nat2(NATIVE_0xDBAB40D05DCF1C47, 0x990cafbc, 0) & 1)) nat2(NATIVE_0x0AEFBBF666EBA88C, 0x990cafbc, 0);
	}
	if (g_rgbReq) {
		g_rgbReq = 0;
		uint32_t n, *offsets, best = UINT32_MAX, selected = 0;
		uint8_t* base = veh_item_registry(&n, &offsets);
		int zone = g_rgbZone;
		if (base)
			for (uint32_t i = 0; i < n; ++i) {
				if (!offsets[i]) continue;
				uint8_t* item = base + offsets[i];
				if (!veh_item_category(item, kPaintCat[zone ? zone - 1 : 0])) continue;
				int paint = veh_paint_index(item);
				if (!paint) continue;
				uint32_t classification;
				uint32_t rgb = vc_paint_rgb(paint, &classification);
				int b = (int)(rgb & 255) - g_rgbB;
				int g = (int)((rgb >> 8) & 255) - g_rgbG;
				int r = (int)(rgb >> 16) - g_rgbR;
				uint32_t score = 3 * b * b + 4 * g * g + 2 * r * r;
				if (score < best) {
					best = score;
					selected = *(uint32_t*)(item + 0x1c);
				}
			}
		g_vcReq = selected;
		if (!selected)
			hook_sound(0xc9206cac);
		else
			g_vcCat = -2 - zone;
	}
	uint32_t request = g_vcReq;
	int scan = g_vcScan;
	if (!request && !scan) return;
	g_vcReq = 0;
	Entity ped = veh_player();
	if (!veh_valid(ped)) return;
	NativeVector3 pos;
	veh_coords(ped, &pos);
	Entity car = veh_current(ped);
	intptr_t entity = veh_resolve(&car);
	intptr_t data =
	    entity ? ((intptr_t (*)(uint32_t))(uintptr_t)GAME_VEHICLE_DATA_LOOKUP)(*(uint32_t*)(entity + 0x9c)) : 0;
	if (scan) {
		g_vcScan = 0;
		if (scan == 2)
			g_vcRowN = 0;
		else
			g_vcN = 0;
		if (data) {
			if (scan == 2)
				vc_rows(entity, data);
			else
				vc_fill(entity, data);
		}
		++g_rev;
		return;
	}
	if (!data) {
		hook_sound(0xc9206cac);
		return;
	}
	if (g_vcCat < -1) {
		intptr_t* definition = vc_item_def(request);
		int paint = definition ? veh_paint_index((uint8_t*)definition) : 0;
		int first = g_vcCat == -2 ? 0 : -3 - g_vcCat;
		int last = g_vcCat == -2 ? 2 : first;
		veh_native_token(NATIVE_0xF8D9720AB9633C40, car, request);
		for (int i = first; i <= last && paint; ++i) {
			if (i != first) {
				uint32_t token = veh_paint_token(kPaintCat[i], paint);
				if (token) veh_native_token(NATIVE_0xF8D9720AB9633C40, car, token);
			}
			uint32_t token = veh_paint_token(kPaintLayers[i], paint);
			if (token) veh_native_token(NATIVE_0xF8D9720AB9633C40, car, token);
		}
	} else if (g_vcCat == -1) {
		veh_native_token(NATIVE_0x6641A3E95C5A9BCF, car, request);
	} else {
		uint32_t old = 0, n = *(uint32_t*)(data + 0x304);
		uint8_t** items = *(uint8_t***)(data + 0x308);
		if (items && n && n < 1024)
			for (uint32_t i = 0; i < n; ++i) {
				uint8_t* item = items[i];
				if (!item) continue;
				uint8_t* cat = *(uint8_t**)(item + 0x10);
				if ((cat ? *(uint32_t*)(cat + 0xc) : 0) == kVehCat[g_vcCat].hash) old = *(uint32_t*)(item + 0x1c);
			}
		if (old == request) {
			sound(3);
			return;
		}
		if (old) veh_native_token(NATIVE_0xBAF45734DD937C4E, car, old);
		if (request) veh_native_token(NATIVE_0xF8D9720AB9633C40, car, request);
	}
	hook_sound(0x45021b6f);
}

// inlined into script_hook @ 0x247f and 0x2b2f (no symbol in the original)
static inline __attribute__((always_inline)) void veh_retire_last(Entity ped)
{
	Entity last = {{g_vsLast[0], g_vsLast[1]}};
	intptr_t old = veh_resolve(&last);
	Entity current = veh_current(ped);
	if (old && *(uint8_t*)(old + 0x30) == 2) {
		if (veh_resolve(&current) == old) {
			g_vsOld[0] = last.slot[0];
			g_vsOld[1] = last.slot[1];
		} else if (*(uint8_t*)(old + 0x30) == 2) {
			((void (*)(intptr_t))(uintptr_t)GAME_ENTITY_DELETE)(old);
		}
	}
	g_vsLast[0] = g_vsLast[1] = 0;
}

/* M13e: net play vehicle puppets (duo.c owns these): spawn g_npVehModel at g_npVehPos facing g_npVehHeading
 * (degrees), quietly, never seating the player or retiring their car; the handle goes to g_npVehRes,
 * g_npVehDone = 1 found, -1 failed. */
extern volatile uint64_t g_npVehModel;
extern float g_npVehPos[3], g_npVehHeading;
extern uint64_t g_npVehRes[2];
extern volatile int32_t g_npVehDone;
/* M15b69: is this a whole car? GTA's vehicle pool also holds light background cars (about 200 of 344 in the city) with
 * only a few components. A driver in one of those crashes the game: game+0x801dab1 reads component 6 without a null
 * check (crash6, 12-18). GAME_VEHICLE_PART6 = the game's own lookup of that component, 0 when the car has none. */
#define GAME_VEHICLE_PART6 UINT64_C(0x004114b0)
static int veh_whole(const uint8_t* v) { return ((intptr_t (*)(uint32_t))(uintptr_t)GAME_VEHICLE_PART6)(*(const uint32_t*)(v + 0x9c)) != 0; }
static float veh_dist2(const uint8_t* v, float x, float y) /* position = +0x70/+0x74 plus the int16 sector * 32 at +0x7c/+0x7e */
{
	float dx = *(const float*)(v + 0x70) + (float)*(const int16_t*)(v + 0x7c) * 32.f - x;
	float dy = *(const float*)(v + 0x74) + (float)*(const int16_t*)(v + 0x7e) * 32.f - y;
	return dx * dx + dy * dy;
}
extern void duo_log(const char* text);
// inlined into script_hook @ 0x2365-0x345f, 0x3ca2-0x3eb9
static void veh_spawn_tick(void)
{
	static struct {
		int phase, no_seat, np, skipped;
		uint64_t model;
		int timer;
		float x, y, distance;
		uint8_t occupied[512];
	} state;
	if (g_vsDelete) {
		g_vsDelete = 0;
		Entity ped = veh_player();
		if (veh_valid(ped)) {
			NativeVector3 pos;
			veh_coords(ped, &pos);
			veh_retire_last(ped);
			hook_sound(0x45021b6f);
		}
	}
	if ((g_vsOld[0] || g_vsOld[1]) && (uint32_t)g_frame % 30 == 0) {
		Entity ped = veh_player();
		if (veh_valid(ped)) {
			NativeVector3 pos;
			veh_coords(ped, &pos);
			Entity old_handle = {{g_vsOld[0], g_vsOld[1]}};
			intptr_t old = veh_resolve(&old_handle);
			Entity current = veh_current(ped);
			if (!old || *(uint8_t*)(old + 0x30) != 2) {
				g_vsOld[0] = g_vsOld[1] = 0;
			} else if (veh_resolve(&current) != old) {
				if (*(uint8_t*)(old + 0x30) == 2) ((void (*)(intptr_t))(uintptr_t)GAME_ENTITY_DELETE)(old);
				g_vsOld[0] = g_vsOld[1] = 0;
			}
		}
	}
	if (!state.phase) {
		/* g_vsReq is written by the loader, never by the menu, so read it
		   through a volatile pointer or LTO folds it to its zero initialiser. */
		volatile uint64_t* request = &g_vsReq;
		uint64_t model = *request;
		state.no_seat = 0;
		state.distance = (float)g_vsDist;
		if ((uint32_t)g_vsIdx < 327) {
			const VehicleRow* row = &kVeh[g_vsIdx];
			model = (uint64_t)row->u_00 | ((uint64_t)row->u_04 << 32);
			uint8_t flags = (uint8_t)(row->u_0c >> 8);
			state.no_seat = flags & 1;
			if (flags & 0x16) state.distance = 14.0f;
		}
		g_vsIdx = -1;
		int np = 0;
		if (!model && g_npVehModel) { model = g_npVehModel; g_npVehModel = 0; np = 1; }
		state.np = np;
		if (model) {
			if (!np) *request = 0;
			state.model = model;
			state.timer = 0;
			state.skipped = 0;
			state.phase = 1;
			nat2(NATIVE_REQUEST_MODEL, model, 0);
		}
		return;
	}
	uint8_t* pool = *(uint8_t**)(uintptr_t)GAME_VEHICLE_POOL;
	uint8_t* player = *(uint8_t**)(uintptr_t)GAME_LOCAL_PED_POINTER;
	Entity ped = {{0, 0}};
	if (pool && player) {
		ped = veh_player();
		if (veh_valid(ped)) {
			NativeVector3 pos;
			veh_coords(ped, &pos);
			uint32_t count = *(uint32_t*)(pool + 0xc);
			uint32_t* flags = *(uint32_t**)(pool + 0x20);
			if (count <= 4096 && flags) {
				if (state.phase == 1) {
					uint8_t request[160] = {0}, result[96] = {0};
					float dx = *(float*)(player + 0x50), dy = *(float*)(player + 0x54);
					state.x = pos.x + dx * state.distance;
					state.y = pos.y + dy * state.distance;
					float sz = pos.z - 0.9f;
					if (state.np) state.x = g_npVehPos[0], state.y = g_npVehPos[1], sz = g_npVehPos[2];
					*(uint64_t*)(request + 0) = state.model;
					*(uint32_t*)(request + 0x1c) = UINT32_MAX;
					*(float*)(request + 0x20) = state.x;
					*(float*)(request + 0x24) = state.y;
					*(float*)(request + 0x28) = sz;
					float ax = __builtin_fabsf(dx), ay = __builtin_fabsf(dy);
					float hi = ax > ay ? ax : ay, lo = ax < ay ? ax : ay, angle = 0;
					if (hi != 0) {
						float t = lo / hi, t2 = t * t;
						angle = t * (((((t2 * -0.0117212f + 0.05265332f) * t2 - 0.11643287f) * t2 + 0.19354346f) * t2 -
						              0.33262348f) *
						                 t2 +
						             0.99997723f);
						if (ay < ax) angle = 1.5707964f - angle;
						if (dy < 0) angle = 3.1415927f - angle;
						if (dx > 0) angle = -angle;
					}
					if (state.np) { /* GTA heading: degrees, 0 = north, counter-clockwise = the same angle in radians */
						float h = g_npVehHeading;
						while (h > 180.f) h -= 360.f;
						while (h <= -180.f) h += 360.f;
						angle = h * 0.017453292f;
					}
					*(float*)(request + 0x30) = angle;
					request[0x3a] = 1;
					request[0x45] = 1;
					*(float*)(request + 0x54) = 3.0f;
					memset(state.occupied, 0, sizeof state.occupied);
					if (g_vsReplace && !state.np) veh_retire_last(ped);
					for (uint32_t i = 0; i < count; ++i)
						if ((flags[i] & 0x1ffff) == 0x1ffff) state.occupied[i >> 3] |= (uint8_t)(1u << (i & 7));
					/* M13f: the reconstructed direct call (GAME_VEHICLE_CREATE_REQUEST with a 0xA0-byte request and three
					 * empty callbacks) queued (status 5) but never made a car on the PS5: the game reads the request up to
					 * +0xA8 and its callbacks are real (SixM direct_car.rs). Instead the CREATE_VEHICLE native
					 * (VI_CREATE_VEHICLE_ASYNC E964952958DEF7B3) with SixM's request layout (world.rs request_vehicle):
					 * 0x60-byte struct in 12 slots (+0 model, +18h -1:0, +20h position, +30h heading radians,
					 * +38h flags 0x0001_0000 / -1), slot 12 zero, slot 13 the id box type (built-in type 4). The model is
					 * loaded first; the pool search below finds the car. */
					(void)result;
					if (!(nat2(NATIVE_0x622A2E49ED7C4747, state.model, 0) & 1)) {
						if (++state.timer % 30 == 0) nat2(NATIVE_REQUEST_MODEL, state.model, 0);
						if (state.timer < 300) return;
					} else {
						uint64_t a[14] = {0};
						uint8_t* b = (uint8_t*)a;
						*(uint64_t*)(b + 0x00) = state.model;
						*(uint64_t*)(b + 0x18) = UINT64_C(0xffffffff00000000);
						*(float*)(b + 0x20) = *(float*)(request + 0x20);
						*(float*)(b + 0x24) = *(float*)(request + 0x24);
						*(float*)(b + 0x28) = *(float*)(request + 0x28);
						*(float*)(b + 0x30) = angle;
						*(uint64_t*)(b + 0x38) = UINT64_C(0xffffffff00010000);
						a[13] = UINT64_C(0x80000004);
						nat_call(0x7198bf0u, a, 14);
						state.phase = 2;
						state.timer = 0;
						return;
					}
				} else {
					uint8_t* vehicle = *(uint8_t**)pool;
					uint32_t stride = *(uint32_t*)(pool + 8);
					for (uint32_t i = 0; i < count; ++i, vehicle += stride) {
						if ((flags[i] & 0x1ffff) != 0x1ffff) { /* M15b69: free now: a car in this slot later is a new one (ours was missed for minutes) */
							state.occupied[i >> 3] &= (uint8_t)~(1u << (i & 7));
							continue;
						}
						if (state.occupied[i >> 3] & (1u << (i & 7))) continue;
						uint8_t* info = *(uint8_t**)(vehicle + 0x20);
						if (!info || *(uint64_t*)(info + 0x60) != state.model) continue;
						/* M15b69: only a whole car near the place we asked for, never one of the game's own */
						if (!veh_whole(vehicle) || (state.np && veh_dist2(vehicle, state.x, state.y) > 15.f * 15.f)) {
							static int said;
							if (!state.skipped && said < 100) {
								said++;
								duo_log(veh_whole(vehicle) ? "np: new car of that model is too far away, not ours" : "np: new car of that model is a background one, not ours");
							}
							state.skipped = 1;
							continue;
						}
						if (state.np) {
							((void (*)(void*, uint64_t*, int))(uintptr_t)GAME_HANDLE_FROM_ENTITY)(vehicle, g_npVehRes, 2);
							g_npVehDone = 1;
							nat2(NATIVE_0xD742B065B5269106, state.model, 0);
							state.phase = 0;
							return;
						}
						((void (*)(void*, uint64_t*, int))(uintptr_t)GAME_HANDLE_FROM_ENTITY)(vehicle, g_vsLast, 2);
						if (!g_vsInside || state.no_seat)
							sound(3);
						else
							warp_seat(state.x, state.y, ped.slot, (intptr_t)vehicle, -1);
						nat2(NATIVE_0xD742B065B5269106, state.model, 0);
						state.phase = 0;
						return;
					}
					/* M13j: a net play car can take over 20 s to come (the old 600-tick limit left those as strays) */
					if (++state.timer < (state.np ? 1800 : 600)) return;
				}
			}
		}
	}
	if (state.model) nat2(NATIVE_0xD742B065B5269106, state.model, 0);
	state.phase = 0;
	if (state.np) { g_npVehDone = -1; return; }
	hook_sound(0xc9206cac);
}
