#include "offsets.h"
extern int32_t g_tpNear;
#define TP_NEAR 4.0f /* m the floor may be under the height asked for (a standing player: 1) */

/* The handlers use a packed 16-byte vector in two consecutive argument slots. */
typedef union TpVectorSlots {
	struct {
		float x, y, z, pad;
	} vector;
	uint64_t slots[2];
} TpVectorSlots;

// inlined into teleport_tick @ 0xa33a-0xade8
static void tp_update(void)
{
	if (g_tp.active != 1) return;

	NativeResult ped = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	if (!(ped.slot[0] | ped.slot[1])) {
		g_tp.active = 0;
		return;
	}
	uint64_t ped_args[3] = {ped.slot[0], ped.slot[1], 1};
	(void)nat_vec3(NATIVE_GET_ENTITY_COORDS, ped_args, 3);
	ped_args[2] = 0;
	NativeResult vehicle = nat_result(NATIVE_GET_VEHICLE_PED_IS_IN, ped_args, 3);
	uint64_t entity[2] = {ped.slot[0], ped.slot[1]};
	if (vehicle.slot[0] | vehicle.slot[1]) {
		entity[0] = vehicle.slot[0];
		entity[1] = vehicle.slot[1];
	}
	int in_vehicle = (entity[0] != ped.slot[0] || entity[1] != ped.slot[1]);

	if (g_tp.phase == 1) {
		if (!nat1(GAME_SCENE_READY, (uint32_t)g_tp.scene_handle) && (uint32_t)++g_tp.phase_frames < 151) {
			TpVectorSlots pos = {.vector = {g_tp.target_x, g_tp.target_y, g_tp.stream_z, 0}};
			uint64_t args[8] = {entity[0], entity[1], pos.slots[0], pos.slots[1], nat_float(g_tp.heading), 0, 0, 0};
			nat_call(GAME_ENTITY_SET_POSITION, args, 8);
			return;
		}
		tp_finish(g_tp.target_x, g_tp.target_y, g_tp.ground_z + 1.0f, entity, in_vehicle);
		return;
	}

	float ground = 0.0f;
	TpVectorSlots probe = {.vector = {g_tp.target_x, g_tp.target_y, g_tp.probe_z, 0}};
	uint64_t probe_args[4] = {probe.slots[0], probe.slots[1], 1, (uintptr_t)&ground};
	uint32_t found = (uint32_t)nat_call(GAME_GROUND_PROBE, probe_args, 4);
	if (g_tpNear && !in_vehicle && (!found || ground < g_tp.fallback_z - TP_NEAR)) { /* M15b73 */
		/* a floor far below is the sea bed or the street while the floor asked for still loads; once the place has
		 * been loaded for a while there is none, and the height itself counts, as on PC */
		found = g_tp.collision_ready_frames >= 45 || g_tp.phase_frames >= 300;
		ground = g_tp.fallback_z - 1.0f;
	}
	if (found) {
		if (found == 1 && in_vehicle) {
			uintptr_t object = ((uintptr_t (*)(uint64_t*))(uintptr_t)GAME_ENTITY_FROM_HANDLE)(entity);
			if (!object || *(uint8_t*)(object + 0x30) != 2 || (uint8_t)(*(uint8_t*)(object + 0xfa) - 9) >= 2) {
				TpVectorSlots at = {.vector = {g_tp.target_x, g_tp.target_y, ground, 0}};
				TpVectorSlots node = {0};
				float heading = 0.0f;
				uint64_t args[7] = {
				    at.slots[0], at.slots[1], (uintptr_t)&node, (uintptr_t)&heading, 1, nat_float(3.0f), 0};
				if (nat_call(GAME_VEHICLE_NODE, args, 7)) {
					g_tp.target_x = node.vector.x;
					g_tp.target_y = node.vector.y;
					g_tp.probe_z = node.vector.z + 3.0f;
					g_tp.heading = heading * 0.01745329f;
					return;
				}
			}
		}
		g_tp.ground_z = ground;
		TpVectorSlots landing = {.vector = {g_tp.target_x, g_tp.target_y, ground + 1.0f, 0}};
		g_tp.scene_handle = (int32_t)nat_call(GAME_SCENE_START, landing.slots, 2);
		if (g_tp.scene_handle) {
			nat1(GAME_SCENE_LOAD, (uint32_t)g_tp.scene_handle);
			g_tp.phase = 1;
			g_tp.phase_frames = 0;
		} else {
			tp_finish(g_tp.target_x, g_tp.target_y, ground + 1.0f, entity, in_vehicle);
		}
		return;
	}

	if ((uint32_t)++g_tp.phase_frames >= 901) {
		tp_finish(g_tp.fallback_x, g_tp.fallback_y, g_tp.fallback_z, entity, in_vehicle);
		sound(6);
		return;
	}
	TpVectorSlots stream = {.vector = {g_tp.target_x, g_tp.target_y, g_tp.stream_z, 0}};
	if (nat_call(GAME_COLLISION_READY, stream.slots, 2))
		++g_tp.collision_ready_frames;
	else
		g_tp.collision_ready_frames = 0;
	if (g_tp.collision_ready_frames >= 16 && (!g_tpNear || in_vehicle)) {
		if (g_tp.probe_z >= 999.0f) {
			tp_finish(g_tp.fallback_x, g_tp.fallback_y, g_tp.fallback_z, entity, in_vehicle);
			sound(6);
			return;
		}
		g_tp.probe_z = 1000.0f;
		g_tp.collision_ready_frames = 0;
	}
	nat_call(GAME_REQUEST_STREAMING, stream.slots, 2);
	uint64_t args[8] = {entity[0], entity[1], stream.slots[0], stream.slots[1], nat_float(g_tp.heading), 0, 0, 0};
	nat_call(GAME_ENTITY_SET_POSITION, args, 8);
}
