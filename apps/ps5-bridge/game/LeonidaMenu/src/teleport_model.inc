#include "runtime.h"
#include "offsets.h"

/* The two-slot appearance request handle used by model_tick. */
typedef struct ModelToken {
	uint64_t lo;
	uint32_t hi;
} ModelToken;

typedef struct ModelRequestArgs {
	uint8_t bytes[64];
} ModelRequestArgs;
static uint8_t model_tick_z[16];
/* M13c: request 5 = net play puppet: spawn model g_npHash at g_npPos, quietly (no sounds, works while the
 * local player is in a vehicle, never "become"). netplay.c owns these. */
extern uint64_t g_npHash;
extern float g_npPos[3];
static int32_t s_mdlQuiet;
uint8_t g_mdlFresh; /* M15b73: a server's body is always a new one, never the other protagonist or an earlier body in its old clothes */
/* XEL port (np_scene.inc): the look to make the next one with. GAME_APPEARANCE_CREATE (read at 0x2ec0430) takes the look's
 * key as its second argument; 0 is always the first of the model's list in GAME_OUTFIT_TABLE, so "any look" picks one from
 * that list here, as the game does on PC. A key that is not in the list is refused by GAME_APPEARANCE_START (no request). */
uint32_t g_mdlWant; uint8_t g_mdlAny; /* for the next request only */
static uint32_t s_mdlWant; static uint8_t s_mdlAny;
uint32_t g_mdlLook;                   /* what the last one was made with */
uint64_t g_mdlOwn[2]; uint32_t g_mdlOwnLook; /* the last body our player got here, and its look */
typedef struct { uint32_t key, pad, unused, n; uint32_t (*looks)[8]; } OutfitRow;
_Static_assert(sizeof(OutfitRow) == 24, "outfit table row");
static uint32_t outfit_any(uint32_t list)
{
	static uint32_t last;
	const uint32_t* t = *(const uint32_t* const*)(uintptr_t)GAME_OUTFIT_TABLE;
	if (!t || !list || !t[0]) return 0;
	const OutfitRow* rows = *(const OutfitRow* const*)(const void*)(t + 2);
	uint32_t mask = t[0] - 1, at = list & mask;
	if (!rows) return 0;
	for (uint32_t k = 0; k <= mask && rows[at].key && rows[at].key != list; ++k) at = (at + 1) & mask;
	if (rows[at].key != list || !rows[at].n || !rows[at].looks) return 0;
	uint32_t lo, hi;
	__asm__ volatile("rdtsc" : "=a"(lo), "=d"(hi));
	uint32_t n = rows[at].n, i = (uint32_t)(((uint64_t)((lo ^ hi) * 2654435761u) * n) >> 32);
	for (uint32_t k = 0; k < n; ++k, i = (i + 1) % n) /* one with an outfit, and not the last again */
		if (rows[at].looks[i][0] && rows[at].looks[i][1] && (n == 1 || rows[at].looks[i][0] != last)) return last = rows[at].looks[i][0];
	return 0;
}
static void msound(uint64_t id) { if (!s_mdlQuiet) sound(id); }
static _Alignas(32) uint8_t create_ped_p[0x400];

// inlined into teleport_tick @ 0x8d03-0x8e09
static uintptr_t model_entity_pointer(Entity* entity)
{
	if (!(entity->slot[0] | entity->slot[1])) return 0;
	return ((uintptr_t (*)(Entity*))GAME_ENTITY_FROM_HANDLE)(entity);
}

// inlined into teleport_tick @ 0x88c0-0x8f31
static uint32_t model_registry_index(uint64_t hash)
{
	uint32_t count = *(uint32_t*)(uintptr_t)GAME_MODEL_REGISTRY_COUNT;
	if (!count) return 0;
	uint8_t* bucket = (uint8_t*)(uintptr_t)GAME_MODEL_REGISTRY_BUCKETS + (hash % count) * 0x58;
	uint32_t n = *(uint32_t*)(bucket + 4);
	uint64_t* keys = *(uint64_t**)(bucket + 8);
	uint32_t* values = *(uint32_t**)(bucket + 0x18);
	if (!n || !keys || !values) return 0;
	for (uint32_t i = 0; i < n; ++i) {
		if (keys[i] != hash) continue;
		uint32_t value = values[i];
		uint32_t excluded_count = *(uint32_t*)(bucket + 0x24);
		uint32_t* excluded = *(uint32_t**)(bucket + 0x28);
		if (excluded && excluded_count) {
			for (uint32_t j = 0; j < excluded_count; ++j)
				if (!((excluded[j] ^ value) & 0x3fffff)) return 0;
		}
		value &= 0x3fffff;
		return value == 0x3fffff ? 0 : value;
	}
	return 0;
}
// inlined into teleport_tick @ 0x8f31-0x91aa
static uintptr_t create_ped(ModelState* model, uint32_t index, uintptr_t camera)
{
	uint8_t* p = create_ped_p;
	memset(p, 0, sizeof(create_ped_p));
	memcpy(p + 0x10, (void*)(camera + 0x40), 0x30);
	float position[3] = {model->position[0] + (model->spawn ? 0.0f : 1.5f), model->position[1], model->position[2]};
	memcpy(p + 0x40, position, sizeof(position));
	*(uint16_t*)(p + 0) = 1;
	*(uint32_t*)(p + 4) = 7;
	*(uint16_t*)(p + 8) = 6;
	*(uint32_t*)(p + 0xc) = index;
	memcpy(p + 0x54, model->request, 12);
	p[0x64] = 1;
	p[0x69] = 1;
	*(uint64_t*)(p + 0x78) = UINT64_C(0x0dffffffff);
	*(uint32_t*)(p + 0xa4) = 0x10;
	*(uint32_t*)(p + 0x10c) = 0x1ffff;
	*(uint64_t*)(p + 0x128) = UINT64_C(0xffffffff0001ffff);
	memcpy(p + 0x15c, create_ped_k15c, sizeof(create_ped_k15c));
	uintptr_t ped = ((uintptr_t (*)(void*))GAME_PED_CREATE)(p);
	if (ped) ((void (*)(uintptr_t, int, int))GAME_PED_INIT)(ped, 0, 0);
	uintptr_t aux = *(uintptr_t*)(p + 0x130);
	if (aux) ((void (*)(uintptr_t, void*))GAME_PED_REQUEST_RELEASE)(aux, p + 0x130);
	uintptr_t ref = *(uintptr_t*)(p + 0x110);
	if (ref > 0x100000 && ref >> 39 == 0) (*(void (***)(uintptr_t))(ref))[2](ref);
	return ped;
}

// inlined into teleport_tick @ 0x79da-0x7c91, 0x88a2-0x94d4
static void model_tick(void)
{
	ModelState* m = &g_mdl;
	if (!m->state && g_mdlReq) {
		int request = g_mdlReq;
		g_mdlReq = 0;
		int fresh = g_mdlFresh && request == 2;
		g_mdlFresh = 0;
		s_mdlWant = g_mdlWant; s_mdlAny = g_mdlAny; /* this request's own, whatever way it ends */
		g_mdlWant = 0; g_mdlAny = 0;
		s_mdlQuiet = request == 5;
		if (request == 5) {
			uint64_t hash = g_npHash;
			m->position[0] = g_npPos[0];
			m->position[1] = g_npPos[1];
			m->position[2] = g_npPos[2];
			m->spawn = 1;
			if (!hash || !(nat2(NATIVE_0xF848F103C6D37271, hash, 0) & 1) || !(nat2(NATIVE_IS_MODEL_A_PED, hash, 0) & 1)) return;
			nat2(NATIVE_REQUEST_MODEL, hash, 0);
			m->model = hash;
			m->state = 1;
			m->retries = 0;
			m->ticks = 0;
			return;
		}
		NativeResult player_result = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
		Entity player = {{player_result.slot[0], player_result.slot[1]}};
		if (!(player.slot[0] | player.slot[1])) {
			msound(6);
			return;
		}
		uint64_t ped_args[] = {player.slot[0], player.slot[1], 1};
		NativeVector3 position = nat_vec3(NATIVE_GET_ENTITY_COORDS, ped_args, 3);
		m->position[0] = position.x;
		m->position[1] = position.y;
		m->position[2] = position.z;
		ped_args[2] = 0;
		NativeResult vehicle = nat_result(NATIVE_GET_VEHICLE_PED_IS_IN, ped_args, 3);
		if (vehicle.slot[0] | vehicle.slot[1]) {
			msound(6);
			return;
		}
		m->player_ped_id[0] = player.slot[0];
		m->player_ped_id[1] = player.slot[1];
		NativeResult alternate_result = nat_result(NATIVE_0xDA47D31E9BE29968, NULL, 0);
		Entity alternate = {{alternate_result.slot[0], alternate_result.slot[1]}};
		if (request == 3 || request == 4) {
			float dx = 0.0f, dy = 1.0f;
			uintptr_t camera = *(uintptr_t*)(uintptr_t)GAME_LOCAL_PED_POINTER;
			if (camera) {
				float* forward = (float*)(camera + 0x50);
				float length = forward[0] * forward[0] + forward[1] * forward[1];
				__asm__("sqrtss %1, %0" : "=x"(length) : "x"(length));
				if (length >= 0.01f) {
					dx = forward[0] / length;
					dy = forward[1] / length;
				}
			}
			m->position[0] += dx * 3.0f;
			m->position[1] += dy * 3.0f;
			m->spawn = 1;
		} else
			m->spawn = 0;
		uint64_t hash;
		if (request == 1 || request == 4) {
			uintptr_t p = model_entity_pointer(&alternate);
			if (!p) {
				msound(6);
				return;
			}
			hash = *(uint64_t*)(*(uintptr_t*)(p + 0x20) + 0x60);
		} else
			memcpy(&hash, &kModels[g_mdlIdx].u_10, sizeof(hash));
		if (!hash) {
			msound(6);
			return;
		}
		uintptr_t p = model_entity_pointer(&player);
		if (request != 4 && !fresh) {
		if (p && *(uint64_t*)(*(uintptr_t*)(p + 0x20) + 0x60) == hash) {
			msound(3);
			return;
		}
		p = model_entity_pointer(&alternate);
		if (p && *(uint64_t*)(*(uintptr_t*)(p + 0x20) + 0x60) == hash) {
			if (!become((uint8_t (*)[16]) & alternate, 0)) msound(6);
			return;
		}
		p = model_entity_pointer((Entity*)m->saved_ped_id);
		if (p && *(uint64_t*)(*(uintptr_t*)(p + 0x20) + 0x60) == hash &&
		    model_entity_pointer((Entity*)m->saved_ped_id)) {
			Entity saved = {{m->saved_ped_id[0], m->saved_ped_id[1]}};
			if (!become((uint8_t (*)[16]) & saved, 0))
				msound(6);
			else
				m->saved_ped_id[0] = m->saved_ped_id[1] = 0;
			return;
		}
		} /* request != 4, not fresh */
		if (!(nat2(NATIVE_0xF848F103C6D37271, hash, 0) & 1) || !(nat2(NATIVE_IS_MODEL_A_PED, hash, 0) & 1)) {
			msound(6);
			return;
		}
		nat2(NATIVE_REQUEST_MODEL, hash, 0);
		m->model = hash;
		m->state = 1;
		m->retries = 0;
		m->ticks = 0;
		return;
	}
	if (m->state == 1) {
		if (!(nat2(NATIVE_0x622A2E49ED7C4747, m->model, 0) & 1)) {
			if (++m->ticks >= 301) goto failed;
			if (m->ticks % 30 == 0) nat2(NATIVE_REQUEST_MODEL, m->model, 0);
			return;
		}
		ModelToken token = ((ModelToken (*)(uint64_t, uint32_t))GAME_APPEARANCE_CREATE)(m->model, s_mdlWant);
		if (s_mdlAny && !s_mdlWant && (uint32_t)token.lo) {
			uint32_t any = outfit_any((uint32_t)(token.lo >> 32));
			if (any) token = ((ModelToken (*)(uint64_t, uint32_t))GAME_APPEARANCE_CREATE)(m->model, any);
		}
		g_mdlLook = (token.hi & 0xf) == 4 && !(token.hi & 0x100) ? (uint32_t)token.lo : 0;
		*(uint64_t*)(void*)m->request = token.lo;
		*(uint32_t*)(void*)(m->request + 8) = token.hi;
		if (!(uint32_t)token.lo) goto failed;
		((void (*)(ModelToken*, int, void*, ModelRequestArgs))GAME_APPEARANCE_START)(
		    (ModelToken*)(void*)m->request, 0, model_tick_z, (ModelRequestArgs){{0}});
		m->state = 3;
		m->ticks = 0;
		return;
	}
	if (m->state == 3) {
		ModelToken* token = (ModelToken*)(void*)m->request;
		if (nat2(NATIVE_0xFCB8DFE9665755DB, token->lo, token->hi) & 1) {
			m->state = 2;
			return;
		}
		if (++m->ticks < 301) return;
		((void (*)(ModelToken*))GAME_APPEARANCE_RELEASE)(token);
		goto failed;
	}
	if (m->state != 2) return;
	uintptr_t camera = *(uintptr_t*)(uintptr_t)GAME_LOCAL_PED_POINTER;
	uint32_t index = model_registry_index(m->model);
	uintptr_t ped = camera && index ? create_ped(m, index, camera) : 0;
	memcpy(&g_mdlRes, &ped, sizeof(ped));
	if (!ped) {
		if (m->retries++ < 10) return;
		((void (*)(ModelToken*))GAME_APPEARANCE_RELEASE)((ModelToken*)(void*)m->request);
		goto failed;
	}
	((void (*)(ModelToken*))GAME_APPEARANCE_RELEASE)((ModelToken*)(void*)m->request);
	Entity entity = {{0, 0}};
	((void (*)(uintptr_t, Entity*, int))GAME_HANDLE_FROM_ENTITY)(ped, &entity, 2);
	memcpy((uint8_t*)&g_mdlRes + 8, &entity, sizeof(entity));
	nat2(NATIVE_0xD742B065B5269106, m->model, 0);
	m->state = 0;
	if (m->spawn) {
		msound(3);
		return;
	}
	if (!become((uint8_t (*)[16]) & entity, 1)) {
		ped_delete((uint8_t (*)[16]) & entity);
		msound(6);
	} else { g_mdlOwn[0] = entity.slot[0]; g_mdlOwn[1] = entity.slot[1]; g_mdlOwnLook = g_mdlLook; } /* XEL port */
	return;
failed:
	if (m->model) nat2(NATIVE_0xD742B065B5269106, m->model, 0);
	m->state = 0;
	msound(6);
}

// inlined into teleport_tick @ 0x94d5-0xa18f
static PreviewState* preview_refresh_state(void)
{
	return preview_get();
}

// inlined into teleport_tick @ 0x94d5-0xa18f
static void preview_refresh(void)
{
	for (int64_t i = 0; i < preview_refresh_state()->count; ++i) {
		int32_t id = preview_refresh_state()->rows[i].identifier;
		if (!id || id == preview_refresh_state()->identifiers[i]) continue;

		uint64_t lookup_context = UINT64_C(0xffffffff00000000);
		const char* text = ((const char* (*)(uint64_t*, uint32_t))GAME_LABEL_LOOKUP)(&lookup_context, (uint32_t)id);
		int n = 0;
		if (text && *text) {
			do {
				preview_refresh_state()->names[i][n] = text[n];
				++n;
			} while (n < 39 && text[n]);
			while (text[n] && n && (int8_t)preview_refresh_state()->names[i][n - 1] <= -65) --n;
			if (text[n] && n && (uint8_t)preview_refresh_state()->names[i][n - 1] >= 0xc0) --n;
		}
		preview_refresh_state()->names[i][n] = 0;
		preview_refresh_state()->identifiers[i] = id;
	}
}
