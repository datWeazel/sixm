#include "runtime.h"
#include "globals.h"
#include "natives.h"
#include "offsets.h"
#include "tables.h"
#include "pad.h"
#include "gfx.h"

// 0x0 — a plain byte loop; clang's loop vectoriser produces the original's 128-byte ymm / 8-byte / byte tiers.
// Built with -fno-builtin so the loop is not turned back into a memset call; LTO then inlines it at call sites.
void* memset(void* dest, int value, size_t n)
{
	unsigned char* d = dest;
	for (size_t i = 0; i < n; i++) d[i] = (unsigned char)value;
	return dest;
}

// 0xd0 — likewise (the original's overlap check is the vectoriser's runtime alias check). always_inline: the original has no
// memcpy calls at all; without it LTO leaves 4 fixed-size copies in teleport_tick as calls.
__attribute__((always_inline)) void* memcpy(void* dest, const void* src, size_t n)
{
	unsigned char* d = dest;
	const unsigned char* s = src;
	for (size_t i = 0; i < n; i++) d[i] = s[i];
	return dest;
}

// 0xc3a0
// noinline here and below: out of line in the original binary (with LTO clang would inline it into every caller)
__attribute__((noinline)) void run_probe(ControlBlock* control)
{
	ControlBlock* c = control;
	if (!c->probe_handler || !c->probe_remaining) return;
	// element loops, not memcpy: the original copies the block with 64-bit moves (three scalar qwords,
	// three ymm chunks, one scalar) because the first register arguments are taken from it.
	uint64_t args[16], result[4] = {0};
	for (int i = 0; i < 16; ++i) args[i] = c->probe_args[i];
	if (c->probe_arg_count < 0)
		result[0] = ((uint64_t (*)(uint64_t, uint64_t, uint64_t, uint64_t, uint64_t, uint64_t))c->probe_handler)(
		    args[0], args[1], args[2], args[3], args[4], args[5]);
	else {
		NativeCtx ctx = {.args = args, .result = result, .arg_count = c->probe_arg_count};
		((void (*)(NativeCtx*))c->probe_handler)(&ctx);
	}
	for (int i = 0; i < 4; ++i) c->probe_result[i] = result[i];
	--c->probe_remaining;
	++c->probe_completed;
}

// 0x12760
// Stage-and-copy shape, as in the original: the event is materialised in a stack temporary and copied
// into the ring field by field (the ring is polled by the debugger, so the slot is written as volatile).
// Same body is inlined at the dbg_sample / acq_hook / gfx_tick call sites.
__attribute__((used)) void dbg_log(uint8_t kind, uint16_t detail)
{
	uint32_t index = (uint32_t)__atomic_fetch_add(&g_evtPos, 1, __ATOMIC_SEQ_CST) & 255;
	uint32_t lo, hi;
	__asm__ volatile("rdtsc" : "=a"(lo), "=d"(hi));
	(void)hi;
	*(volatile DebugEvent*)&g_evt[index] = (DebugEvent){
	    (uint32_t)g_frame, kind, (uint8_t)(g_acqFrame == g_frame ? g_acqIdx : 0), detail, (uint32_t)(lo - g_padTsc)};
}

// The sample window / thresholds are written by the loader's debug UI, so the original re-reads them
// from memory on every use inside both loops instead of hoisting the loads (aliasing barrier).
static inline __attribute__((always_inline)) int32_t dbg_param(const int32_t* value)
{
	return *(volatile const int32_t*)value;
}

// 0xfea0
__attribute__((noinline)) void dbg_sample(void)
{
	if (!g_dbgOn) return;
	const uint64_t* buffers = dbg_sample_bufs;
	for (int b = 0; b < 2; ++b) {
		uint32_t hash = 0x811c9dc5u;
		for (int x = dbg_param(&g_dbgX); x <= 0xeff && x < dbg_param(&g_dbgX) + dbg_param(&g_dbgW); ++x) {
			uint32_t ux = (uint32_t)x, y = (uint32_t)dbg_param(&g_dbgY);
			uint32_t values[8] = {ux, 0, 0, ux >> 6, y, 0, y ^ ux, y >> 6};
			static const uint8_t select[8] = {0, 0, 0, 3, 4, 4, 6, 7};
			static const uint8_t shift[8] = {5, 2, 9, 15, 4, 9, 5, 14};
			static const uint16_t mask[8] = {128, 12, 8192, 32768, 112, 4096, 768, 16384};
			uint32_t low = 0;
			for (int i = 0; i < 8; ++i) low |= (values[select[i]] << shift[i]) & mask[i];
			uint32_t offset = (((ux >> 7) + (y >> 7) * 30) << 16) | (((ux >> 5 ^ y >> 6) & 1) << 11) |
			                  (((y >> 5 ^ ux >> 6) & 1) << 10) | low;
			uint32_t pixel = *(volatile const uint32_t*)(buffers[b] + offset);
			uint32_t cls = ((pixel >> 10) & 1023) > (uint32_t)dbg_param(&g_dbgThrW)
			                   ? 2
			                   : (pixel & 1023) > (uint32_t)dbg_param(&g_dbgThrR);
			hash = (hash ^ cls) * 0x1000193u;
		}
		if (g_dbgSig[b] != hash) {
			g_dbgSig[b] = hash;
			dbg_log((uint8_t)(b + 3), (uint16_t)hash);
		}
	}
}

// 0xc4b0
void acq_hook(intptr_t object)
{
	((void (*)(intptr_t))g_acq_orig)(object);
	ControlBlock* c = g_args;
	if (!c) return;
	if (c->probe_trigger && c->probe_trigger == (uintptr_t)object) run_probe(c);
	if (!c->hud || c->hud != (uintptr_t)object) return;
	unsigned pos = (unsigned)__atomic_fetch_add(&g_hookPos, 1, __ATOMIC_SEQ_CST);
	g_hookLog[pos & 63] = 0x41;
	if (g_acqFrame != g_frame) {
		g_acqFrame = g_frame;
		g_acqIdx = 0;
	}
	++g_acqIdx;
	if (g_dbgOn == 2) dbg_log(6, (uintptr_t)__builtin_return_address(0) & 0x7fff);
	gfx_tick((void*)object);
	dbg_sample();
}

// 0x100f0
uint64_t menu_entry(intptr_t address)
{
	volatile ControlBlock* c = (volatile ControlBlock*)address;
	uintptr_t* slot = (uintptr_t*)(c->game_base + GAME_PAD_CALLBACK_SLOT);
	uintptr_t original = *slot;
	if (original) {
		g_args = (ControlBlock*)c;
		g_orig = original;
		*slot = (uintptr_t)pad_hook;
		c->loaded = 1;
		while (!c->stop) c->usleep(16000);
		*slot = original;
		c->loaded = 0;
	}
	return 0;
}

// 0x127f0
void sound(uint64_t id)
{
	sound_hash(kMenuSound[(uint32_t)id]);
}

// inlined into tp_start_floor/tp_start_street/tp_start_place
static void tp_request_collision(float x, float y, float z)
{
	uint32_t packed[8] = {0};
	union {
		float f;
		uint32_t u;
	} v;
	v.f = x;
	packed[0] = v.u;
	v.f = y;
	packed[1] = v.u;
	v.f = z;
	packed[2] = v.u;
	nat_call(NATIVE_0x99BABF1DDA091077, (const uint64_t*)packed, 4);
}

/* M15b73: a server's teleport lands near the height it asked for: 1 = wait for that floor, then stand at the height itself */
int32_t g_tpNear;

// 0x128a0
void tp_start_floor(float x, float y, float z)
{
	g_tpNear = 0;
	g_tp.active = 1;
	g_tp.phase = 0;
	g_tp.collision_ready_frames = g_tp.phase_frames = g_tp.scene_handle = 0;
	g_tp.target_x = x;
	g_tp.target_y = y;
	g_tp.heading = 1.0e9f;
	g_tp.probe_z = z + 1.0f;
	g_tp.stream_z = z;
	g_tp.fallback_x = x;
	g_tp.fallback_y = y;
	g_tp.fallback_z = z;
	tp_request_collision(x, y, z);
	sound(3);
}

// 0x12c90
__attribute__((noinline)) uint64_t hero_vehicle(uint64_t* position, uint64_t* vehicle)
{
	NativeResult entity = nat_result(NATIVE_0x4696A1E656B0C1F5, 0, 0);
	if (!(entity.slot[0] | entity.slot[1])) return 0;
	*vehicle = ((uint64_t (*)(const void*))GAME_ENTITY_FROM_HANDLE)(entity.slot);
	uint64_t args[3] = {entity.slot[0], entity.slot[1], 1};
	NativeVector3 p = nat_vec3(NATIVE_GET_ENTITY_COORDS, args, 3);
	if (p.x == 0.0f && p.y == 0.0f) return 0;
	float* out = (float*)position;
	out[0] = p.x;
	out[1] = p.y;
	out[2] = p.z;
	return 1;
}

// 0x12a20
void warp_seat(float x, float y, uint64_t* ped, intptr_t vehicle, int seat)
{
	((void (*)(intptr_t, uint64_t*, int))GAME_HANDLE_FROM_ENTITY)(vehicle, g_warp.vehicle_id, 2);
	uint64_t set_flag[4] = {ped[0], ped[1], 0x33, seat >= 0};
	nat_call(NATIVE_SET_PED_CONFIG_FLAG, set_flag, 4);
	g_noShuffle = seat >= 0;
	g_warp.vehicle = (uintptr_t)vehicle;
	g_warp.seat = seat;
	uintptr_t seats = ((uintptr_t (*)(uint32_t))GAME_VEHICLE_SEATS)(*(uint32_t*)(vehicle + 0x9c));
	uint32_t occupant = 0x1ffff;
	if (seat < 15 && seats) occupant = *(uint32_t*)(seats + 0x84 + (intptr_t)(seat * 4 + 4)) & 0x1ffff;
	uintptr_t current = *(uintptr_t*)GAME_LOCAL_PED_POINTER;
	if (!current || occupant != (*(uint32_t*)(current + 0x9c) & 0x1ffff)) {
		uint64_t args[5] = {ped[0], ped[1], g_warp.vehicle_id[0], g_warp.vehicle_id[1], (uint64_t)(int64_t)seat};
		nat_call(NATIVE_0x61E3F9C208A4F29D, args, 5);
		g_warp.attempts = 0;
		g_warp.active = 1;
		g_warp.x = x;
		g_warp.y = y;
		g_warp.z = *(float*)(vehicle + 0x78);
	}
	sound(3);
}
// 0x12dc0
bool pv_alive(intptr_t record)
{
	uintptr_t pool = *(uintptr_t*)GAME_VEHICLE_POOL;
	uintptr_t entity = *(uintptr_t*)(record + 0x20);
	if (!pool || !entity) return false;
	uintptr_t base = *(uintptr_t*)pool, flags = *(uintptr_t*)(pool + 0x20);
	if (entity < base || !flags) return false;
	uintptr_t delta = entity - base;
	uint32_t stride = *(uint32_t*)(pool + 8);
	uintptr_t index = delta / stride;
	if (delta % stride || index >= *(uint32_t*)(pool + 12) || (~*(uint32_t*)(flags + index * 4) & 0x1ffff) ||
	    *(uint8_t*)(entity + 0x30) != 2)
		return false;
	int32_t token = *(int32_t*)(record + 0x18);
	return !token || *(int32_t*)(*(uintptr_t*)(entity + 0x20) + 0x68) == token;
}

// 0x12e60
intptr_t vehicle_at(float* p)
{
	uintptr_t pool = *(uintptr_t*)GAME_VEHICLE_POOL;
	if (!pool || !*(uintptr_t*)(pool + 0x20)) return 0;
	uintptr_t entity = *(uintptr_t*)pool, flags = *(uintptr_t*)(pool + 0x20);
	uint32_t count = *(uint32_t*)(pool + 12), stride = *(uint32_t*)(pool + 8);
	for (uint32_t i = 0; i < count; ++i, entity += stride) {
		if ((~*(uint32_t*)(flags + 4 * i) & 0x1ffff) || *(uint8_t*)(entity + 0x30) != 2) continue;
		float x = *(float*)(entity + 0x70) + (float)*(int16_t*)(entity + 0x7c) * 32.0f - p[0];
		float y = *(float*)(entity + 0x74) + (float)*(int16_t*)(entity + 0x7e) * 32.0f - p[1];
		float z = *(float*)(entity + 0x78) - p[2];
		if (x * x + y * y + z * z < 1.0f) return (intptr_t)entity;
	}
	return 0;
}

// 0x12f20
uint64_t free_seat(intptr_t vehicle, int passenger, int check_driver)
{
	uint32_t handle = *(uint32_t*)(vehicle + 0x9c);
	uintptr_t info = ((uintptr_t (*)(uint32_t))GAME_VEHICLE_LAYOUT)(handle), layout = 0;
	unsigned count = 0;
	if (info && ((layout = *(uintptr_t*)(info + 0x670)) || (layout = *(uintptr_t*)(info + 0x668))))
		count = *(uint8_t*)(layout + 0x83d);
	if (!passenger) return count ? UINT32_MAX : 0xffffff9du;
	if (check_driver) {
		uintptr_t seats = ((uintptr_t (*)(uint32_t))GAME_VEHICLE_SEATS)(handle);
		if (!seats || !(~*(uint32_t*)(seats + 0x84) & 0x1ffff)) return 0xffffff9du;
	}
	if (count <= 1) return 0xffffff9du;
	for (unsigned i = 0; i <= 14 && i + 1 < count; ++i) {
		uintptr_t seats = ((uintptr_t (*)(uint32_t))GAME_VEHICLE_SEATS)(handle);
		if (!seats || !(~*(uint32_t*)(seats + 0x88 + 4 * i) & 0x1ffff)) return i;
	}
	return 0xffffff9du;
}

// 0x13020
void tp_start_street(float x, float y)
{
	g_tpNear = 0;
	NativeResult ped = nat_result(NATIVE_PLAYER_PED_ID, 0, 0);
	if (!(ped.slot[0] | ped.slot[1])) {
		sound(6);
		return;
	}
	uint64_t args[3] = {ped.slot[0], ped.slot[1], 1};
	NativeVector3 p = nat_vec3(NATIVE_GET_ENTITY_COORDS, args, 3);
	g_tp.active = 1;
	g_tp.phase = 0;
	g_tp.collision_ready_frames = g_tp.phase_frames = g_tp.scene_handle = 0;
	g_tp.target_x = x;
	g_tp.target_y = y;
	g_tp.heading = 1.0e9f;
	g_tp.probe_z = 1000.0f;
	g_tp.stream_z = 40.0f;
	g_tp.fallback_x = p.x;
	g_tp.fallback_y = p.y;
	g_tp.fallback_z = p.z;
	tp_request_collision(x, y, 40.0f);
	sound(3);
}

// Blip pool header: element storage, stride, capacity (see scan.c's EntityPool).
typedef struct BlipPool {
	uint8_t* base;   /* +0x00 */
	uint32_t stride; /* +0x08 */
	uint32_t count;  /* +0x0c */
} BlipPool;

// Parked-blip entry: the fields the waypoint scan looks at.
typedef struct ObjectiveBlip {
	uint8_t _pad_00[0x88];
	uint32_t type; /* +0x88 */
	uint8_t _pad_8c[0x44];
	float x, y; /* +0xd0, +0xd4 */
	uint8_t _pad_d8[0x28];
	uint32_t identifier; /* +0x100 */
	uint8_t _pad_104[0x10];
	uint8_t flags; /* +0x114 */
	uint8_t _pad_115[0x2b];
	uint32_t handle; /* +0x140 */
	uint8_t _pad_144[0x06];
	uint8_t disabled; /* +0x14a */
} ObjectiveBlip;
_Static_assert(offsetof(ObjectiveBlip, x) == 0xd0, "blip coordinates");
_Static_assert(offsetof(ObjectiveBlip, identifier) == 0x100, "blip identifier");
_Static_assert(offsetof(ObjectiveBlip, handle) == 0x140, "blip handle");
_Static_assert(offsetof(ObjectiveBlip, disabled) == 0x14a, "blip disabled flag");

// 0x13330
// The pool header is written by the game thread, so the original re-reads base/stride/count on every
// loop iteration instead of hoisting them out of the scan.
__attribute__((noinline)) uint64_t objective_pos(uint32_t* out)
{
	// volatile: the pool header is written by the game thread while the scan runs, so every access
	// in the original re-reads it from memory instead of hoisting it out of the loop.
	const volatile BlipPool* pool = *(BlipPool**)GAME_BLIP_POOL;
	if (!pool) return 0;
	uint32_t h = *(uint32_t*)GAME_OBJECTIVE_HANDLE;
	uintptr_t excluded = *(uintptr_t*)GAME_WAYPOINT_BLIP;
	uint32_t count = pool->count;
	uintptr_t entry = 0;
	if ((h >> 8) < count) {
		const ObjectiveBlip* p = (const ObjectiveBlip*)(pool->base + (uintptr_t)pool->stride * (h >> 8));
		if (!p->disabled && p->identifier) {
			uintptr_t hit = (uintptr_t)p;
			hit = p->handle == h ? hit : 0;
			hit = hit == excluded ? 0 : hit;
			entry = hit;
		}
	}
	if (!entry) {
		if (!count) return 0;
		for (uint32_t i = 0; i < count && i < pool->count; ++i) {
			const ObjectiveBlip* p = (const ObjectiveBlip*)(pool->base + (uintptr_t)pool->stride * i);
			if (p->disabled) continue;
			uintptr_t candidate = p->identifier ? (uintptr_t)p : 0;
			if (candidate == excluded) continue;
			if (!candidate) continue;
			if (p->type == 0x1857a152u || (p->flags & 8)) {
				entry = (uintptr_t)p;
				break;
			}
		}
	}
	if (!entry) return 0;
	float* f = (float*)(void*)out;
	f[0] = ((const ObjectiveBlip*)entry)->x;
	f[1] = ((const ObjectiveBlip*)entry)->y;
	return 1;
}

// 0x13460
void tp_start_place(uint64_t* place)
{
	float *p = (float*)place, x = p[0], y = p[1], z = p[2], oldx = x, oldy = y, oldz = z;
	if (z <= -99999.0f) {
		NativeResult ped = nat_result(NATIVE_PLAYER_PED_ID, 0, 0);
		if (ped.slot[0] | ped.slot[1]) {
			uint64_t args[3] = {ped.slot[0], ped.slot[1], 1};
			NativeVector3 v = nat_vec3(NATIVE_GET_ENTITY_COORDS, args, 3);
			oldx = v.x;
			oldy = v.y;
			oldz = v.z;
		}
		g_tp.probe_z = 1000.0f;
		g_tp.stream_z = 40.0f;
	} else {
		g_tp.probe_z = z + 2.0f;
		g_tp.stream_z = z + 1.0f;
	}
	g_tp.active = 1;
	g_tp.phase = 0;
	g_tp.collision_ready_frames = g_tp.phase_frames = g_tp.scene_handle = 0;
	g_tp.target_x = x;
	g_tp.target_y = y;
	g_tp.heading = p[3];
	g_tp.fallback_x = oldx;
	g_tp.fallback_y = oldy;
	g_tp.fallback_z = oldz;
	tp_request_collision(x, y, g_tp.stream_z);
	sound(3);
}

// inlined into become @ 0x137d3 and 0x1391b; the original rebuilds the whole argument block for the
// second create, including the {0.0f, 1.0e9f} rotation/scale pair loaded as one .rodata qword.
static inline __attribute__((always_inline)) uint64_t create_ped_at(const uint64_t* id, float x, float y, float z)
{
	uint32_t args[16] = {0};
	*(uint64_t*)&args[0] = id[0];
	*(uint64_t*)&args[2] = id[1];
	((float*)args)[4] = x;
	((float*)args)[5] = y;
	((float*)args)[6] = z;
	((float*)args)[7] = 0.0f;
	((float*)args)[8] = 1.0e9f;
	return nat_call(NATIVE_0xA3DF0FC3F6E71CA9, (uint64_t*)args, 8);
}

// 0x13700
uint64_t become(uint8_t (*ped)[16], int remember)
{
	uint64_t* id = (uint64_t*)*ped;
	uint64_t change[6] = {0, id[0], id[1], 0, 0, 0};
	if (!nat_call(NATIVE_CHANGE_PLAYER_PED, change, 6)) return 0;
	uint64_t* saved = g_mdl.saved_ped_id;
	uint64_t* previous = g_mdl.previous_ped_id;
	uint64_t* original = g_mdl.player_ped_id;
	if (!(saved[0] | saved[1]) && (previous[0] != original[0] || previous[1] != original[1])) {
		saved[0] = original[0];
		saved[1] = original[1];
	}
	float* position = g_mdl.position;
	create_ped_at(id, position[0], position[1], position[2]);
	if ((previous[0] | previous[1]) && (previous[0] != id[0] || previous[1] != id[1]))
		ped_delete((uint8_t (*)[16])previous);
	if ((original[0] | original[1]) && ((uintptr_t (*)(void*))GAME_ENTITY_FROM_HANDLE)(original))
		create_ped_at(original, position[0] + 1.5f, position[1], position[2]);
	if (remember) {
		previous[0] = id[0];
		previous[1] = id[1];
	}
	sound(3);
	return 1;
}

// 0x13a70
void ped_delete(uint8_t (*ped)[16])
{
	uint64_t* id = (uint64_t*)*ped;
	uint64_t copy[2] = {id[0], id[1]};
	if ((copy[0] | copy[1]) && ((uintptr_t (*)(void*))GAME_ENTITY_FROM_HANDLE)(copy)) {
		uint64_t args[1] = {(uintptr_t)copy};
		nat_call(NATIVE_0x066C9A3A33F10EBF, args, 1);
	}
	id[0] = id[1] = 0;
}

// 0x13eb0
void tp_finish(float x, float y, float z, uint64_t* entity, int vehicle)
{
	uint32_t args[16] = {0};
	*(uint64_t*)&args[0] = entity[0];
	*(uint64_t*)&args[2] = entity[1];
	*(float*)&args[4] = x;
	*(float*)&args[5] = y;
	*(float*)&args[6] = z;
	*(float*)&args[7] = g_tp.heading;
	nat_call(NATIVE_0xA3DF0FC3F6E71CA9, (uint64_t*)args, 8);
	if (vehicle) {
		uint64_t a[5] = {entity[0], entity[1], 0, 0, 0};
		nat_call(NATIVE_0xFE1F80AD8D9CCCDA, a, 5);
	}
	nat0(NATIVE_0x1B6C104179335083);
	g_tp.active = 0;
	g_tpNear = 0;
}
