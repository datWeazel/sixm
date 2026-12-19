#include "globals.h"
#include "natives.h"
#include "runtime.h"
#include "tables.h"
#include "teleport.h"
#include "offsets.h"

/* M9j (Leonida Duo): while "Player 2: dress" is on, the Outfit Changer and the Wardrobe work on player 2 */
extern int duo_wear_ped(uint64_t* out);
static NativeResult wear_target(void)
{
	NativeResult r = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	uint64_t p[2] = {0, 0};
	if (duo_wear_ped(p)) { r.slot[0] = p[0]; r.slot[1] = p[1]; }
	return r;
}

typedef struct OutfitHandle {
	uint64_t id;
	uint32_t generation;
} OutfitHandle;

static uint64_t outfit_tick_z[2];

/* inlined into teleport_tick @ 0x6260-0x6639, 0x6c3f-0x6d3f */
static void outfit_tick(void)
{
	OutfitHandle* handle = (OutfitHandle*)(void*)g_mdl.outfit_request;
	int32_t* active = &g_mdl.outfit_active;
	int32_t* ticks = &g_mdl.outfit_timeout;
	if (!*active) {
		uint32_t request = (uint32_t)g_ofReq;
		if (!request) return;
		g_ofReq = 0;
		NativeResult ped = wear_target();
		if (!(ped.slot[0] | ped.slot[1])) {
			sound(6);
			return;
		}
		(void)nat3(NATIVE_GET_ENTITY_COORDS, ped.slot[0], ped.slot[1], 1);
		uintptr_t object = ((uintptr_t (*)(const uint64_t*))(uintptr_t)GAME_ENTITY_FROM_HANDLE)(ped.slot);
		if (!object || !*(uintptr_t*)(*(uintptr_t*)(object + 0x20) + 0x60)) {
			sound(6);
			return;
		}
		object = ((uintptr_t (*)(const uint64_t*))(uintptr_t)GAME_ENTITY_FROM_HANDLE)(ped.slot);
		uintptr_t appearance = object ? *(uintptr_t*)(*(uintptr_t*)(object + 0x20) + 0x60) : 0;
		*handle = ((OutfitHandle (*)(uintptr_t, uint32_t))(uintptr_t)GAME_APPEARANCE_CREATE)(appearance, request);
		if (!(uint32_t)handle->id) {
			sound(6);
			return;
		}
		((void (*)(OutfitHandle*, int, uint64_t*, uint64_t, uint64_t, uint64_t, uint64_t, uint64_t, uint64_t, uint64_t,
		           uint64_t, uint64_t, uint64_t, uint64_t))(uintptr_t)GAME_APPEARANCE_START)(
		    handle, 0, outfit_tick_z, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0);
		*active = 1;
		*ticks = 0;
		return;
	}

	uint64_t request_args[] = {handle->id, handle->generation};
	unsigned result = 6;
	if (!(nat_call(NATIVE_0xFCB8DFE9665755DB, request_args, 2) & 1)) {
		if (++*ticks < 301) return;
	} else {
		NativeResult ped = wear_target();
		if (ped.slot[0] | ped.slot[1]) {
			(void)nat3(NATIVE_GET_ENTITY_COORDS, ped.slot[0], ped.slot[1], 1);
			uint64_t args[] = {ped.slot[0], ped.slot[1], handle->id, handle->generation, 0};
			result = (nat_call(NATIVE_0x33E80177B03DA5B6, args, 5) & 1) ? 3 : 6;
		}
	}
	((void (*)(OutfitHandle*))(uintptr_t)GAME_APPEARANCE_RELEASE)(handle);
	*active = 0;
	sound(result);
}

/* inlined into teleport_tick @ 0xa194-0xa339 */
static void label_refresh(void)
{
	for (int i = 0; i < 64; ++i) {
		LabelEntry* entry = &g_lbl[i];
		uint32_t hash = entry->hash;
		if (!hash || entry->ready) continue;

		uint64_t context = UINT64_C(0xffffffff00000000);
		const unsigned char* src =
		    ((const unsigned char* (*)(uint64_t*, uint32_t))(uintptr_t)GAME_LABEL_LOOKUP)(&context, hash);
		int n = 0;
		if (src) {
			while (*src) {
				const char* escape = 0;
				int length = 0;
				if (*src == '&') {
					escape = "&amp;";
					length = 5;
				} else if (*src == '<') {
					escape = "&lt;";
					length = 4;
				} else if (*src == '>') {
					escape = "&gt;";
					length = 4;
				}
				if (escape) {
					if (n + length > 47) break;
					for (int j = 0; j < length; ++j) entry->text[n++] = escape[j];
				} else {
					if (n > 46) break;
					entry->text[n++] = (char)*src;
				}
				++src;
			}
			if (*src && n) {
				int last = n - 1;
				while (last >= 0 && (int8_t)entry->text[last] <= -65) --last;
				if (last >= 0 && (int8_t)entry->text[last] < 0) n = last;
			}
		}
		entry->text[n] = 0;
		if (entry->hash == hash) {
			entry->ready = 1;
			g_lblNew = 1;
		}
	}
}

typedef struct TeleportPool {
	uintptr_t entries;
	uint32_t stride, count;
	uintptr_t reserved[2], flags;
} TeleportPool;

/* inlined into teleport_tick @ 0xade8-0xb44d */
static void warp_tick(void)
{
	if (!g_warp.active) {
		if (g_noShuffle) {
			NativeResult ped = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
			uint64_t args[] = {ped.slot[0], ped.slot[1], 0};
			NativeResult vehicle = nat_result(NATIVE_GET_VEHICLE_PED_IS_IN, args, 3);
			int occupied = (vehicle.slot[0] | vehicle.slot[1]) != 0;
			(void)nat4(NATIVE_SET_PED_CONFIG_FLAG, ped.slot[0], ped.slot[1], 0x33, occupied);
			g_noShuffle = occupied;
		}
		return;
	}
	NativeResult ped = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	uintptr_t vehicle = g_warp.vehicle;
	int seat = g_warp.seat;
	uint32_t vehicle_id = *(uint32_t*)(vehicle + 0x9c);
	uintptr_t (*occupants)(uint32_t) = (void*)(uintptr_t)GAME_VEHICLE_SEATS;
	if (g_warp.attempts) {
		uintptr_t seats = occupants(vehicle_id);
		if (seat > 14 || !seats || ((*(uint32_t*)(seats + 0x88 + (intptr_t)seat * 4) & 0x1ffff) == 0x1ffff)) {
			uint64_t args[] = {ped.slot[0], ped.slot[1], g_warp.vehicle_id[0], g_warp.vehicle_id[1],
			                   (uint64_t)(int64_t)seat};
			(void)nat_call(NATIVE_0x61E3F9C208A4F29D, args, 5);
			g_warp.attempts = 0;
		}
	}
	uintptr_t local_ped = *(uintptr_t*)(uintptr_t)GAME_LOCAL_PED_POINTER;
	uintptr_t seats = occupants(vehicle_id);
	uint32_t occupant = seat < 15 && seats ? *(uint32_t*)(seats + 0x88 + (intptr_t)seat * 4) & 0x1ffff : 0x1ffff;
	if (!g_warp.attempts && g_warp.active == 15 && local_ped && occupant != 0x1ffff &&
	    occupant != (*(uint32_t*)(local_ped + 0x9c) & 0x1ffff)) {
		TeleportPool* pool = *(TeleportPool**)(uintptr_t)GAME_PED_POOL;
		if (pool && occupant < pool->count && pool->flags && pool->entries &&
		    (*(uint32_t*)(pool->flags + (uintptr_t)occupant * 4) & 0x1ffff) == 0x1ffff) {
			uint64_t entity[4] = {0};
			((void (*)(uintptr_t, uint64_t*, int))(uintptr_t)GAME_HANDLE_FROM_ENTITY)(
			    pool->entries + (uintptr_t)pool->stride * occupant, entity, 2);
			const float* forward = (const float*)(vehicle + 0x50);
			const float* position = (const float*)(vehicle + 0x70);
			const int16_t* cell = (const int16_t*)(vehicle + 0x7c);
			float xy_values[2] = {position[0] + cell[0] * 32.0f - forward[1] * 3.0f,
			                      position[1] + cell[1] * 32.0f + forward[0] * 3.0f};
			uint64_t xy;
			__builtin_memcpy(&xy, xy_values, sizeof(xy));
			uint64_t args[] = {entity[0], entity[1], xy, nat_float(position[2] + 1.0f), nat_float(1e9f), 0, 0, 0};
			(void)nat_call(NATIVE_0xA3DF0FC3F6E71CA9, args, 8);
		}
		g_warp.attempts = 1;
	} else if (!g_warp.attempts && local_ped) {
		seats = occupants(vehicle_id);
		occupant = seat < 15 && seats ? *(uint32_t*)(seats + 0x88 + (intptr_t)seat * 4) & 0x1ffff : 0x1ffff;
		if (occupant == (*(uint32_t*)(local_ped + 0x9c) & 0x1ffff)) {
			g_warp.active = 0;
			return;
		}
	}
	if (++g_warp.active > 30) {
		g_warp.active = 0;
		g_warp.attempts = 0;
		tp_start_floor(g_warp.x, g_warp.y, g_warp.z + 1.0f);
	}
}

/* inlined into teleport_tick @ 0xb44e-0xc392 */
static void teleport_request(void)
{
	int request = g_tpReq;
	if (!request) return;
	g_tpReq = 0;
	NativeResult ped = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	if (!(ped.slot[0] | ped.slot[1])) {
		sound(6);
		return;
	}
	uint64_t coord_args[] = {ped.slot[0], ped.slot[1], 1};
	NativeVector3 pos = nat_vec3(NATIVE_GET_ENTITY_COORDS, coord_args, 3);
	switch (request) {
	case 6:
		g_tpSaved[0] = pos.x;
		g_tpSaved[1] = pos.y;
		g_tpSaved[2] = pos.z;
		g_tpHasSaved = true;
		sound(3);
		return;
	case 7:
		if (g_tpHasSaved) {
			tp_start_floor(g_tpSaved[0], g_tpSaved[1], g_tpSaved[2]);
			return;
		}
		break;
	case 8: {
		uintptr_t player = *(uintptr_t*)(uintptr_t)GAME_LOCAL_PED_POINTER;
		if (!player) break;
		const float* forward = (const float*)(player + 0x50);
		float length;
		float square = forward[0] * forward[0] + forward[1] * forward[1];
		__asm__("sqrtss %1, %0" : "=x"(length) : "x"(square));
		if (length < 0.01f) break;
		float dx = forward[0] / length, dy = forward[1] / length;
		float start_xy[2] = {pos.x, pos.y};
		float end_xy[2] = {pos.x + dx * 25.0f, pos.y + dy * 25.0f};
		uint64_t start, end;
		__builtin_memcpy(&start, start_xy, sizeof(start));
		__builtin_memcpy(&end, end_xy, sizeof(end));
		uint64_t cast_args[] = {start, nat_float(pos.z + 0.5f), end, nat_float(pos.z + 0.5f), 19, 0, 0, 0};
		uint64_t ray = nat_call(NATIVE_0x5CE1AA79C886F927, cast_args, 8);
		int hit = 0;
		float hit_pos[8] = {0}, normal[8] = {0}, entity[8] = {0};
		uint64_t result_args[] = {ray, (uintptr_t)&hit, (uintptr_t)hit_pos, (uintptr_t)normal, (uintptr_t)entity, 0};
		if ((uint32_t)nat_call(NATIVE_0xAEF704E212175383, result_args, 6) == 2 && hit) {
			float ax = hit_pos[0] - pos.x, ay = hit_pos[1] - pos.y;
			float dist, squared = ax * ax + ay * ay;
			__asm__("sqrtss %1, %0" : "=x"(dist) : "x"(squared));
			dist -= 1.0f;
			if (dist < 1.0f) break;
			end_xy[0] = pos.x + dist * dx;
			end_xy[1] = pos.y + dist * dy;
		}
		tp_start_floor(end_xy[0], end_xy[1], pos.z);
		return;
	}
	case 9: {
		uint64_t args[] = {ped.slot[0], ped.slot[1], 0};
		NativeResult current = nat_result(NATIVE_GET_VEHICLE_PED_IS_IN, args, 3);
		uintptr_t current_object =
		    (current.slot[0] | current.slot[1])
		        ? ((uintptr_t (*)(const uint64_t*))(uintptr_t)GAME_ENTITY_FROM_HANDLE)(current.slot)
		        : 0;
		TeleportPool* pool = *(TeleportPool**)(uintptr_t)GAME_VEHICLE_POOL;
		uintptr_t (*occupants)(uint32_t) = (void*)(uintptr_t)GAME_VEHICLE_SEATS;
		uintptr_t best_vehicle = 0;
		int best_seat = -1;
		float best_x = 0, best_y = 0, best_distance = 1e18f;
		if (pool && pool->count && pool->entries && pool->flags) {
			for (uint32_t i = 0; i < pool->count; ++i) {
				if ((*(uint32_t*)(pool->flags + (uintptr_t)i * 4) & 0x1ffff) != 0x1ffff) continue;
				uintptr_t object = pool->entries + (uintptr_t)pool->stride * i;
				if (object == current_object || *(uint8_t*)(object + 0x30) != 2) continue;
				const float* p = (const float*)(object + 0x70);
				const int16_t* cell = (const int16_t*)(object + 0x7c);
				float x = p[0] + cell[0] * 32.0f, y = p[1] + cell[1] * 32.0f;
				float dx = x - pos.x, dy = y - pos.y;
				float distance = dx * dx + dy * dy;
				if (distance >= best_distance) continue;
				uint32_t vehicle_id = *(uint32_t*)(object + 0x9c);
				uintptr_t layout = ((uintptr_t (*)(uint32_t))(uintptr_t)GAME_VEHICLE_LAYOUT)(vehicle_id);
				uint32_t seat_count = 0;
				if (layout) {
					uintptr_t seats_data = *(uintptr_t*)(layout + 0x670);
					if (!seats_data) seats_data = *(uintptr_t*)(layout + 0x668);
					if (seats_data) seat_count = *(uint8_t*)(seats_data + 0x83d);
				}
				if (!seat_count) continue;
				if (g_tpSeat != 1) {
					best_distance = distance;
					best_vehicle = object;
					best_seat = -1;
					best_x = x;
					best_y = y;
					continue;
				}
				uintptr_t seats = occupants(vehicle_id);
				if (!seats || (*(uint32_t*)(seats + 0x84) & 0x1ffff) == 0x1ffff || seat_count < 2) continue;
				uint32_t limit = seat_count - 2;
				if (limit >= 14) limit = 14;
				for (uint32_t s = 0; s <= limit; ++s) {
					seats = occupants(vehicle_id);
					if (!seats || (*(uint32_t*)(seats + 0x88 + (intptr_t)s * 4) & 0x1ffff) == 0x1ffff) {
						best_distance = distance;
						best_vehicle = object;
						best_seat = (int)s;
						best_x = x;
						best_y = y;
						break;
					}
				}
			}
		}
		if (best_vehicle) {
			warp_seat(best_x, best_y, ped.slot, best_vehicle, best_seat);
			return;
		}
		break;
	}
	case 10:
	case 15: {
		float location[3] = {0};
		uintptr_t vehicle = 0;
		if (request == 10) {
			if (!hero_vehicle((uint64_t*)(void*)location, (uint64_t*)&vehicle)) break;
		} else {
			if (g_tpPlace < 0) break;
			/* The original fetches the preview state twice (0xbb64, 0xbd17), so each
			   site carries its own copy of the magic check and 0x550 clear. */
			if ((uint32_t)g_tpPlace >= (uint32_t)preview_get()->count) break;
			uint8_t* record = (uint8_t*)preview_get() + 0x10 + (intptr_t)g_tpPlace * 0x28;
			__builtin_memcpy(location, record + 0x0c, sizeof(location));
			if (pv_alive((intptr_t)record))
				__builtin_memcpy(&vehicle, record + 0x20, sizeof(vehicle));
			else
				vehicle = (uintptr_t)vehicle_at(location);
		}
		if (!vehicle || *(uint8_t*)(vehicle + 0x30) != 2) {
			tp_start_floor(location[0], location[1], location[2] + 1.0f);
			return;
		}
		int seat = (int)free_seat(vehicle, g_tpSeat == 1, 0);
		if (seat != -99) {
			warp_seat(location[0], location[1], ped.slot, vehicle, seat);
			return;
		}
		break;
	}
	case 11: {
		uintptr_t waypoint = *(uintptr_t*)(uintptr_t)GAME_WAYPOINT_BLIP;
		if (waypoint && !*(uint8_t*)(waypoint + 0x14a)) {
			const float* p = (const float*)(waypoint + 0xd0);
			tp_start_street(p[0], p[1]);
			return;
		}
		break;
	}
	case 12: {
		float p[4];
		if (objective_pos((uint32_t*)(void*)p)) {
			tp_start_street(p[0], p[1]);
			return;
		}
		break;
	}
	case 13:
		if (g_tpPlace >= 0 && g_tpPlace < 1550) {
			tp_start_place((uint64_t*)(void*)&kPlaces[g_tpPlace]);
			return;
		}
		break;
	case 14:
		if (g_tpPlace >= 0 && g_tpPlace < 566) {
			tp_start_place((uint64_t*)(void*)&kSecrets[g_tpPlace]);
			return;
		}
		break;
	default: return;
	}
	sound(6);
}

#include "teleport_wd.inc"
#include "teleport_wv.inc"
#include "teleport_bs.inc"
#include "teleport_model.inc"
#include "teleport_state.inc"

// 0x6260
void teleport_tick(void)
{
#if DUO_MENU
	outfit_tick();
	wd_tick();
	wv_scan();
	bs_scan();
#endif
	model_tick(); /* FasterMP: other players' bodies, server skins */
#if DUO_MENU
	preview_refresh();
	label_refresh();
#endif
	tp_update(); /* FasterMP: server teleports */
#if DUO_MENU
	warp_tick();
	teleport_request();
#endif
}
