#include "runtime.h"
#include "offsets.h"

typedef struct WdStreamArgs {
	uint8_t bytes[64];
} WdStreamArgs;
typedef struct WdState {
	uint32_t active, handle, ticks, padding;
	uint8_t* slot;
	uint64_t token;
	uint32_t token_type;
} WdState;
static WdState wd_tick_w;
static uint8_t wd_tick_z[16];

/* "base" variant id already shifted into the high half of the item/variant pair. */
static const uint64_t kBaseVariantPair = UINT64_C(0x44e21c9000000000);

// inlined into teleport_tick @ 0x663a-0x6f7c
static void wd_tick(void)
{
	WdState* w = &wd_tick_w;
	if (w->active) {
		unsigned result = 6;
		if (!(nat2(NATIVE_0xFCB8DFE9665755DB, w->token, w->token_type) & 1)) {
			if (++w->ticks < 301) return;
		} else {
			NativeResult ped = wear_target();
			if (ped.slot[0] | ped.slot[1]) {
				uint64_t coords_args[] = {ped.slot[0], ped.slot[1], 1};
				(void)nat_vec3(NATIVE_GET_ENTITY_COORDS, coords_args, 3);
				result =
				    (nat5(NATIVE_0x33E80177B03DA5B6, ped.slot[0], ped.slot[1], w->token, w->token_type, 0) & 1) ? 3 : 6;
			}
		}
		((void (*)(void*))GAME_APPEARANCE_RELEASE)(w->slot);
		nat1(NATIVE_0x8D7FC24751107432, w->handle);
		w->active = 0;
		sound(result);
		return;
	}

	uint32_t item = (uint32_t)g_wdReq;
	if (!item || g_mdl.outfit_active || g_mdl.state) return;
	uint32_t variant = (uint32_t)g_wdVar;
	g_wdReq = 0;
	g_wdVar = 0;
	NativeResult ped = wear_target();
	if (!(ped.slot[0] | ped.slot[1])) {
		sound(6);
		return;
	}
	uint64_t coords_args[] = {ped.slot[0], ped.slot[1], 1};
	(void)nat_vec3(NATIVE_GET_ENTITY_COORDS, coords_args, 3);
	uintptr_t (*lookup)(uintptr_t, uint32_t) = (void*)GAME_WARDROBE_ITEM_LOOKUP;
	uintptr_t definition = lookup(GAME_WARDROBE_REGISTRY, item);
	if (!definition) {
		sound(6);
		return;
	}
	uint32_t category = *(uint32_t*)(definition + 0x18);
	if (!category) {
		sound(6);
		return;
	}
	w->handle = (uint32_t)nat0(NATIVE_0xF3C87E2F9F2FF6B1);
	if ((uint16_t)w->handle == UINT16_MAX) {
		sound(6);
		return;
	}
	w->slot = (uint8_t*)(uintptr_t)(GAME_APPEARANCE_SLOTS + ((w->handle & 0xffffu) << 7));
	uint64_t result = nat3(NATIVE_0xB50C7619AE6B8700, ped.slot[0], ped.slot[1], w->handle);
	if (result & 1) {
		uint32_t count = *(uint32_t*)(void*)(w->slot + 0x4c);
		uint32_t* items = *(uint32_t**)(void*)(w->slot + 0x50);
		bool duplicate = false;
		if (items && count >= 1 && count <= 255) {
			uint32_t remove[16];
			int n = 0;
			for (uint32_t i = 0; i < count && n < 16; ++i) {
				uint32_t current = items[i * 2];
				uintptr_t def = lookup(GAME_WARDROBE_REGISTRY, current);
				if (def && *(uint32_t*)(def + 0x18) == category) remove[n++] = current;
				if (current == item && !variant) duplicate = true;
			}
			if (duplicate) {
				uint8_t* records = *(uint8_t**)(uintptr_t)GAME_WARDROBE_CATEGORY_RECORDS;
				uint16_t count_categories = *(uint16_t*)(uintptr_t)GAME_WARDROBE_CATEGORY_COUNT;
				if (records && count_categories) {
					for (uint32_t i = 0; i < count_categories; ++i) {
						uint8_t* record = records + i * 0x28;
						if (*(uint32_t*)(void*)record == category) {
							if (record[0x20]) result = 0;
							break;
						}
					}
				}
			}
			if (result & 1) {
				for (int i = 0; i < n; ++i) result = nat2(NATIVE_0x015459341C6A1F83, w->handle, remove[i]);
			}
		}
		if (!duplicate) {
			uint64_t pair_hi = variant ? ((uint64_t)variant << 32) : kBaseVariantPair;
			result = nat2(NATIVE_0x702229C7017811F7, w->handle, (uint64_t)item | pair_hi);
		}
	}
	if ((result & 1) && ((int (*)(void*))GAME_REQUEST_VALID)(w->slot)) {
		((void (*)(void*, int, void*, WdStreamArgs))GAME_APPEARANCE_START)(w->slot, 6, wd_tick_z, (WdStreamArgs){{0}});
		w->token = *(uint64_t*)(void*)w->slot;
		w->token_type = *(uint32_t*)(void*)(w->slot + 8);
		w->active = 1;
		w->ticks = 0;
		return;
	}
	nat1(NATIVE_0x8D7FC24751107432, w->handle);
	sound(6);
}
