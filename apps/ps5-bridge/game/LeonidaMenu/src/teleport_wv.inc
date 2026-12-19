#include "items.h"
#include "offsets.h"

/* inlined into teleport_tick @ 0x6f7c-0x7801 */
static void wv_scan(void)
{
	if (!g_wvScan) {
		for (int i = 0; g_page == 0x1a && !g_wdReq && i < g_wvN; ++i) {
			int value = g_wvVal[i];
			if (value != g_wvCur[i] && value >= 0 && value < (int)g_wv[i].count) {
				g_wvCur[i] = value;
				g_wdVar = g_wv[i].variants[value];
				g_wdReq = g_wv[i].item_hash;
				break;
			}
		}
		return;
	}

	g_wvScan = 0;
	g_wvN = 0;
	NativeResult ped = wear_target();
	if (ped.slot[0] || ped.slot[1]) {
		uint64_t coord_args[] = {ped.slot[0], ped.slot[1], 1};
		(void)nat_result(NATIVE_GET_ENTITY_COORDS, coord_args, 3);
		NativeResult created = nat_result(NATIVE_0xF3C87E2F9F2FF6B1, NULL, 0);
		uint32_t request = (uint32_t)created.slot[0];
		if ((uint16_t)request != UINT16_MAX) {
			uint64_t merge_args[] = {ped.slot[0], ped.slot[1], request};
			NativeResult merged = nat_result(NATIVE_0xB50C7619AE6B8700, merge_args, 3);
			if (merged.slot[0] & 1) {
				uintptr_t slot = GAME_APPEARANCE_SLOTS + (uintptr_t)(uint16_t)request * 0x80;
				uint32_t count = *(const uint32_t*)(slot + 0x4c);
				const uint32_t* items = *(const uint32_t* const*)(slot + 0x50);
				typedef const uint8_t* (*Lookup)(uintptr_t, uint32_t);
				Lookup lookup = (Lookup)GAME_WARDROBE_ITEM_LOOKUP;
				if (items && count < 256) {
					for (uint32_t item = 0; item < count && g_wvN < 24; ++item) {
						uint32_t hash = items[item * 2];
						uint32_t selected = items[item * 2 + 1];
						WardrobeVariantRow* row = &g_wv[g_wvN];
						int n = 0;
						const uint8_t* entry = lookup(GAME_WARDROBE_REGISTRY, hash);
						for (int depth = 0; entry && depth < 8; ++depth) {
							uint32_t variants = *(const uint32_t*)(entry + 0x0c);
							const uint8_t* records = *(const uint8_t* const*)(entry + 0x10);
							if (records && variants >= 1 && variants <= 63) {
								for (uint32_t j = 0; j < variants && n < 8; ++j) {
									uint32_t candidate = *(const uint32_t*)(records + j * 0xb8);
									int duplicate = 0;
									for (int k = 0; k < n; ++k) duplicate |= row->variants[k] == candidate;
									if (!duplicate) row->variants[n++] = candidate;
								}
							}
							uint32_t parent = *(const uint32_t*)(entry + 4);
							if (!parent) break;
							entry = lookup(GAME_WARDROBE_REGISTRY, parent);
						}
						entry = lookup(GAME_WARDROBE_REGISTRY, hash);
						uint32_t category_hash = entry ? *(const uint32_t*)(entry + 0x18) : 0;
						const WardrobeCategoryRow* category = NULL;
						for (int j = 0; j < 0x203; ++j)
							if (j < 0x140 && kWdCats[j].text_offset == category_hash) category = &kWdCats[j];
						if (n < 2 || !category) continue;

						int current = 0;
						for (int j = 0; j < n; ++j) {
							uint32_t variant = row->variants[j];
							char* text = g_wvText + g_wvN * 160 + j * 20;
							int low = 0, high = 441, found = -1;
							while (low <= high) {
								int mid = (low + high) / 2;
								if (kWdWords[mid].hash == variant) {
									found = mid;
									break;
								}
								if (kWdWords[mid].hash < variant)
									low = mid + 1;
								else
									high = mid - 1;
							}
							if (found >= 0) {
								const char* name = kWdText + kWdWords[found].text_offset;
								int pos = 0;
								while (pos < 19 && name[pos]) {
									text[pos] = name[pos];
									++pos;
								}
								text[pos] = 0;
							} else {
								static const char hex[] = "0123456789ABCDEF";
								const char prefix[] = "Variant ";
								for (int k = 0; k < 8; ++k) text[k] = prefix[k];
								for (int k = 0; k < 4; ++k) text[8 + k] = hex[(variant >> (12 - 4 * k)) & 15];
								text[12] = 0;
							}
							g_wvOpts[g_wvN * 8 + j] = text;
							if (variant == selected) current = j;
						}
						row->item_hash = hash;
						row->count = n;
						char* name = g_wvName + g_wvN * 96;
						const char* category_name = kWdText + category->u_08;
						int pos = 0;
						while (pos < 20 && category_name[pos]) {
							name[pos] = category_name[pos];
							++pos;
						}
						name[pos++] = ':';
						name[pos++] = ' ';
						name[pos] = 0;
						wd_label(name + pos, hash);
						g_wvCur[g_wvN] = current;
						g_wvVal[g_wvN] = current;
						++g_wvN;
					}
				}
			}
			(void)nat1(NATIVE_0x8D7FC24751107432, request);
		}
	}
	++g_rev;
}
