#include "offsets.h"

/* inlined into teleport_tick @ 0x7801-0x79d9, 0x7c96-0x7ffb,
 * 0x800e-0x8b3e (interspersed with other tick blocks). */
static void bs_scan(void)
{
	static uint64_t key[39][32];
	static int32_t n[39];

	if (!g_bsScan) {
		if (g_page == 0x1b) {
			for (int i = 0; i < 39 && g_page == 0x1b && !g_wdReq; ++i) {
				int value = g_bsVal[i];
				int index = value - (i == 0);
				if (index >= 0 && value != g_bsCur[i] && index < g_bsN[i]) {
					g_bsCur[i] = value;
					g_wdVar = 0x44e21c90;
					g_wdReq = g_bsItems[i * 32 + index];
					break;
				}
			}
		}
		return;
	}

	g_bsScan = 0;
	for (int i = 0; i < 39; ++i) n[i] = g_bsN[i] = 0;

	uintptr_t context = *(uintptr_t*)GAME_LOCAL_PED_POINTER;
	uintptr_t player = context ? *(uintptr_t*)(context + 0x20) : 0;
	uintptr_t records = *(uintptr_t*)GAME_WARDROBE_RECORDS;
	uint32_t bucket_count = *(uint32_t*)GAME_WARDROBE_BUCKET_COUNT;
	uintptr_t buckets = *(uintptr_t*)GAME_WARDROBE_BUCKETS;
	if (!player || !records || !buckets || bucket_count > 0x10000) goto done;

	NativeResult ped = wear_target();
	if (!(ped.slot[0] | ped.slot[1])) goto done;
	(void)nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){ped.slot[0], ped.slot[1], 1}, 3);
	uint32_t build_sex = (*(uint8_t*)(player + 0x294) & 4) ? 0x1c2b2213 : 0x6d155a1b;

	for (uint32_t b = 0; b < bucket_count; ++b) {
		uintptr_t bucket = buckets + (uintptr_t)b * 0xd0;
		for (int slot = 0; slot < 16; ++slot) {
			if ((int8_t)*(uint8_t*)(bucket + slot) < 0) continue;
			uintptr_t entry = bucket + 0x10 + slot * 12;
			uint64_t item_key = *(uint64_t*)entry;
			uintptr_t record = records + (uintptr_t)*(uint32_t*)(entry + 4) * 0x58;
			uint32_t category = *(uint32_t*)(record + 0x18);
			int c;
			for (c = 0; c < 39 && kBsCat[c] != category; ++c) {}
			if (c == 39 || (c != 0 && n[c] >= 32)) continue;
			if (c == 0) {
				int matched = 0;
				for (int depth = 0; depth < 8; ++depth) {
					uintptr_t attrs = *(uintptr_t*)(record + 0x30);
					uint16_t count = *(uint16_t*)(record + 0x38);
					int found = 0;
					for (unsigned a = 0; attrs && a < count; ++a) {
						uintptr_t attr = attrs + a * 0x18;
						if (*(uint32_t*)attr == 0xfa177698 && *(uint32_t*)(attr + 0x0c)) {
							uintptr_t value = n[c] < 32 ? *(uintptr_t*)(attr + 0x10) : 0;
							matched = value && *(uint32_t*)value == build_sex;
							found = 1;
							break;
						}
					}
					if (found) break;
					uint32_t parent = *(uint32_t*)(record + 4);
					if (!parent) break;
					record =
					    ((uintptr_t (*)(uintptr_t, uint32_t))GAME_WARDROBE_ITEM_LOOKUP)(GAME_WARDROBE_REGISTRY, parent);
					if (!record) break;
				}
				if (!matched || n[c] >= 32) continue;
			}
			key[c][n[c]++] = item_key;
		}
	}

	for (int c = 0; c < 39; ++c) {
		for (int i = 1; i < n[c]; ++i) {
			uint64_t item = key[c][i];
			int j = i;
			while (j && key[c][j - 1] > item) {
				key[c][j] = key[c][j - 1];
				--j;
			}
			key[c][j] = item;
		}
		for (int i = 0; i < n[c]; ++i) g_bsItems[c * 32 + i] = (uint32_t)key[c][i];
		g_bsCur[c] = -1;
		g_bsName[c] = NULL;
		for (int i = 0; i < 515; ++i)
			if (kWdCats[i].text_offset == kBsCat[c]) g_bsName[c] = kWdText + kWdCats[i].u_08;
	}

	uint32_t handle = (uint32_t)nat0(NATIVE_0xF3C87E2F9F2FF6B1);
	if ((uint16_t)handle != 0xffff) {
		uint64_t result = nat3(NATIVE_0xB50C7619AE6B8700, ped.slot[0], ped.slot[1], handle);
		uintptr_t offset = (uintptr_t)(uint16_t)handle << 7;
		uint32_t count = *(uint32_t*)(GAME_APPEARANCE_COUNT + offset);
		if (count < 256 && (result & 1)) {
			uintptr_t entries = *(uintptr_t*)(GAME_APPEARANCE_ITEMS + offset);
			for (uint32_t e = 0; entries && e < count; ++e) {
				uint32_t hash = *(uint32_t*)(entries + e * 8);
				for (int c = 0; c < 39; ++c)
					for (int i = 0; i < n[c]; ++i)
						if (g_bsItems[c * 32 + i] == hash) g_bsCur[c] = i + (c == 0);
			}
		}
		(void)nat1(NATIVE_0x8D7FC24751107432, handle);
	}
	for (int c = 0; c < 39; ++c) {
		if (g_bsCur[c] < 0) g_bsCur[c] = c == 0 ? 1 : c == 1 ? 0 : n[c] / 2;
		g_bsVal[c] = g_bsCur[c];
		g_bsN[c] = n[c];
	}
done:
	++g_rev;
}
