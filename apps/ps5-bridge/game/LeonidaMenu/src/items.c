#include "items.h"
#include "globals.h"
#include "scan.h"
#include "tables.h"
#include "offsets.h"

// 0x1a1a0
char* iapp(char* out, int value)
{
	char digits[12];
	unsigned n = 0;
	do {
		int q = value / 10;
		digits[n++] = (char)('0' + value - q * 10);
		if ((uint32_t)value - 10u > UINT32_MAX - 19u) break;
		value = q;
	} while (n < 11);
#pragma clang loop unroll(disable) vectorize(disable)
	while (n) *out++ = digits[--n];
	*out = 0;
	return out;
}

// inlined into html_c @ 0x1a0d0-0x1a14a and fontapp @ 0x1b780-0x1b7f1
static char* uapp(char* out, uint32_t value)
{
	char digits[11];
	unsigned n = 0;
	do {
		digits[n++] = (char)('0' + value % 10);
		value /= 10;
	} while (value && n < 11);
#pragma clang loop unroll(disable) vectorize(disable)
	while (n) *out++ = digits[--n];
	*out = 0;
	return out;
}

// 0x13e00
char* hexapp(char* out, uint32_t value)
{
	static const char hex[] = "0123456789ABCDEF";
	*out++ = '0';
	*out++ = 'x';
	for (int shift = 28; shift >= 0; shift -= 4) *out++ = hex[(value >> shift) & 15];
	*out = 0;
	return out;
}

// inlined into html_c, get_item and label helpers
static char* append(char* out, const char* text)
{
	while (*text) *out++ = *text++;
	*out = 0;
	return out;
}

// 0x1a010
void html_c(char* out, const char* align, int font, unsigned size, const char* text)
{
	out = append(out, "<p align=\"");
	out = append(out, align);
	out = append(out, "\"><font face=\"$font");
	out = iapp(out, font);
	out = append(out, "\" size=\"");
	out = uapp(out, size);
	out = append(out, "\" color=\"#FFFFFF\">");
	out = append(out, text);
	append(out, "</font></p>");
}

// 0x1a420
const char* lbl_text(uint32_t hash)
{
	if (!hash) return 0;
#pragma clang loop unroll(disable)
	for (int i = 0; i < 64; ++i)
		if (g_lbl[i].hash == hash) return g_lbl[i].ready && g_lbl[i].text[0] ? g_lbl[i].text : 0;
	if (!g_lblQuiet) {
		unsigned i = (unsigned)g_lblNext++ & 63;
		g_lbl[i].ready = 0;
		g_lbl[i].hash = hash;
	}
	return 0;
}

// 0x1a220
const char* cat_name(const char* fallback, uint32_t hash)
{
	const char* name = lbl_text(hash);
	return name ? name : fallback;
}

// 0x1a2b0
const char* game_name(uint32_t hash, const char* fallback)
{
	const char* name = lbl_text(hash);
	return name ? name : fallback;
}

// 0x1a340
const char* vc_cat_name(unsigned category)
{
	if (!(kShopCatHasLabel[category >> 5] & (1u << (category & 31))) ||
	    (kShopCatGeneric[category >> 5] & (1u << (category & 31))))
		return kVehCatNames + kVehCat[category].name_offset;
	return game_name(kVehCat[category].hash, kVehCatNames + kVehCat[category].name_offset);
}

// 0x1b780
void fontapp(char* out, unsigned font)
{
	static const char* const names[24] = {"gta_art_deco_gamer_condensed_bold",
	                                      0,
	                                      0,
	                                      0,
	                                      0,
	                                      "gta_art_deco_regular",
	                                      "gta_art_deco_bold",
	                                      "robin_pro_bold",
	                                      "robin_pro_regular",
	                                      "gta_art_deco_condensed_heavy",
	                                      "gta_art_deco_regular_monospaced",
	                                      "gta_art_deco_condensed_bold_monospaced",
	                                      "pricedown",
	                                      0,
	                                      "futura_book",
	                                      "machine_pro",
	                                      "gta_subtract",
	                                      "gta_art_deco_currency_condensed_bold",
	                                      "pricedown_italic",
	                                      "rage_italic",
	                                      "gta_art_deco_regular",
	                                      "gta_art_deco_regular",
	                                      "gta_art_deco_bold",
	                                      "gta_art_deco_condensed_bold"};
	out = append(out, "$font");
	out = uapp(out, font);
	if (font - 7 < 24 && (UINT32_C(0xffdfe1) >> (font - 7)) & 1) {
		out = append(out, "  ");
		out = append(out, names[font - 7]);
	}
	return;
}

// 0x1b850
void place_text(char* out, const PlaceRow* place)
{
	const char* first = lbl_text(place->label_hash);
	const char* second = lbl_text(place->secondary_label_hash);
	const char* blob = (uintptr_t)place >= (uintptr_t)kSecrets && (uintptr_t)place < (uintptr_t)(kSecrets + 566)
	                       ? kSecretText
	                       : kPlaceText;
	if (!place->label_hash || !first || (place->secondary_label_hash && !second)) {
		append(out, blob + place->text_offset);
		return;
	}
	out = append(out, first);
	if (second) {
		out = append(out, " - ");
		out = append(out, second);
	}
	if (place->unknown) {
		out = append(out, " ");
		append(out, blob + place->unknown);
	}
}

// 0x1c1d0
void outfit_label(char* out, uint32_t hash, int index)
{
	int lo = 0, hi = 1403;
	while (lo <= hi) {
		int mid = (lo + hi) / 2;
		const OutfitNameRow* row = &kOutfitNames[mid];
		if (row->hash == hash) {
			append(out, game_name(row->u_04, kOutfitNameText + row->text_offset));
			return;
		}
		if (row->hash < hash)
			lo = mid + 1;
		else
			hi = mid - 1;
	}
	uapp(append(out, "Outfit #"), (uint32_t)index + 1u);
}

// 0x1c380
uint32_t veh_item_label(const void* item)
{
	const uint8_t* p = item;
	const uint8_t* definition = *(const uint8_t* const*)(p + 0x10);
	uint32_t hash = definition ? *(const uint32_t*)(definition + 0x10) : 0;
	const uint8_t* registry = *(const uint8_t* const*)GAME_VEHICLE_LABEL_REGISTRY;
	const uint8_t* rows = registry ? *(const uint8_t* const*)(registry + 0x110) : 0;
	int lo = 0, hi = -1;
	if (hash && rows) hi = *(const uint16_t*)(registry + 0x118) - 1;
	while (lo <= hi) {
		int mid = (lo + hi) >> 1;
		const uint8_t* row = rows + (size_t)mid * 0x30;
		uint32_t key = *(const uint32_t*)row;
		if (key != hash) {
			if (key < hash)
				lo = mid + 1;
			else
				hi = mid - 1;
			continue;
		}
		const uint8_t* entries = *(const uint8_t* const*)(row + 0x10);
		if (!entries) return 0;
		unsigned count = *(const uint16_t*)(row + 0x18);
		if (count > 16) count = 16;
		for (unsigned i = 0; i < count; ++i) {
			const uint8_t* entry = entries + i * 0x18;
			if (*(const uint32_t*)entry == 0x73186832 && *(const uint16_t*)(entry + 0x10))
				return **(const uint32_t* const*)(entry + 8);
		}
		return 0;
	}
	return 0;
}

// 0x13b10
void wd_label(char* out, uint32_t hash)
{
	static const uint32_t* const tags = wd_label_kTags;
	int lo = 0, hi = 7235;
	while (lo <= hi) {
		int mid = (lo + hi) / 2;
		if (kWdNames[mid].hash == hash) {
			append(out, kWdNameText + kWdNames[mid].text_offset);
			return;
		}
		if (kWdNames[mid].hash < hash)
			lo = mid + 1;
		else
			hi = mid - 1;
	}
	typedef const uint8_t* (*Lookup)(uintptr_t);
	const uint8_t* root = ((Lookup)GAME_WARDROBE_ITEM_LOOKUP)(GAME_WARDROBE_REGISTRY);
	char* start = out;
	for (int t = 0; root && t < 3; ++t) {
		const uint8_t* node = root;
		for (unsigned pass = 0; node && pass < 8; ++pass) {
			const uint8_t* entries = *(const uint8_t* const*)(node + 0x30);
			unsigned count = *(const uint16_t*)(node + 0x38);
			const uint32_t* value = 0;
			bool matched = false;
			if (entries)
				for (unsigned i = 0; i < count; ++i) {
					const uint8_t* entry = entries + i * 0x18;
					if (*(const uint32_t*)entry == tags[t] && *(const uint32_t*)(entry + 0xc)) {
						matched = true;
						value = *(const uint32_t* const*)(entry + 0x10);
						break;
					}
				}
			if (value) {
				lo = 0;
				hi = 441;
				while (lo <= hi) {
					int mid = (lo + hi) / 2;
					if (kWdWords[mid].hash == *value) {
						out = append(out, kWdText + kWdWords[mid].text_offset);
						*out++ = ' ';
						*out = 0;
						break;
					}
					if (kWdWords[mid].hash < *value)
						lo = mid + 1;
					else
						hi = mid - 1;
				}
				break;
			}
			if (matched) break;
			if (!*(const uint32_t*)(node + 4)) break;
			node = ((Lookup)GAME_WARDROBE_ITEM_LOOKUP)(GAME_WARDROBE_REGISTRY);
		}
	}
	if (out != start) {
		static const char hex[] = "0123456789ABCDEF";
		for (int shift = 12; shift >= 0; shift -= 4) *out++ = hex[(hash >> shift) & 15];
		*out = 0;
	} else {
		static const char hex[] = "0123456789ABCDEF";
		out = append(out, "Item 0x");
#pragma clang loop unroll(disable)
		for (int shift = 28; shift >= 0; shift -= 4) *out++ = hex[(hash >> shift) & 15];
		*out = 0;
	}
}

// inlined into get_item @ 0x1a84a-0x1a9e5
static uint8_t* pv_state(void)
{
	return (uint8_t*)preview_get();
}

// 0x1ba50
void pv_name(char* out, unsigned index)
{
	PreviewRow* row = &preview_get()->rows[index];
	if (row->model) {
		if (preview_get()->identifiers[index] == (int32_t)row->model && preview_get()->names[index][0]) {
			g_pvShown |= 1u << index;
			append(out, preview_get()->names[index]);
			return;
		}
	}
	g_pvShown &= ~(1u << index);
	uint32_t hash = row->identifier;
	int lo = 0, hi = 1608;
	const char* name = "vehicle";
	while (lo <= hi) {
		int mid = (lo + hi) / 2;
		if (gta6_blip_sprites[mid].id == hash) {
			if (gta6_blip_sprites[mid].name) {
				name = gta6_blip_sprites[mid].name;
				if (name[0] == 'b' && name[4] == '_') name += 5;
			}
			break;
		}
		if (gta6_blip_sprites[mid].id < hash)
			lo = mid + 1;
		else
			hi = mid - 1;
	}
	append(out, name);
}

// 0x1c480
const char* gta6_hud_sound_name(int hash)
{
	switch (hash) {
	case -0x7e2e3b60: return "cheat_heal";
	case -0x72abc6c1: return "armor_remove";
	case -0x6d12b0f7: return "achievement";
	case -0x67855af8: return "activity_lose";
	case -0x62732238: return "pause";
	case -0x5c9fb74c: return "up_down";
	case -0x5b5f4b2d: return "notification_negative";
	case -0x4fa0d418: return "area_stinger";
	case -0x4e7f7d29: return "enter";
	case -0x47534fb9: return "health_full_notification";
	case -0x3c71342c: return "cheat_cash";
	case -0x36df9354: return "error";
	case -0x36cf3a1c: return "restock_notification";
	case -0x3633c7a9: return "bag_remove";
	case -0x354ed0e9: return "notification_boat_dock";
	case -0x27a6641f: return "cheat_law";
	case -0x10eee12d: return "scroll_zoom";
	case -0x10132b75: return "cheat_inventory";
	case -0xb596746: return "cheat_world";
	case -0x85245fe: return "threat_indicator";
	case -0x5ce345b: return "cheat_generic";
	case -0x42fe8d4: return "trick_shot";
	case 0x6c0ba6f: return "objective_completed";
	case 0xc8d8754: return "activity_completed";
	case 0xd109c91: return "toggle_character";
	case 0x117472fd: return "activity_win";
	case 0x218a23c4: return "cheat_deactivate";
	case 0x229093e8: return "toll_booth_pass";
	case 0x2505a370: return "resume";
	case 0x271c2bcf: return "cheat_vehicle";
	case 0x2c84219d: return "notification_positive";
	case 0x34409e67: return "sell_vehicle";
	case 0x37418674: return "back";
	case 0x43b53327: return "cheat_powerup";
	case 0x43fcfeeb: return "cheat_clock";
	case 0x45021b6f: return "select";
	case 0x476d6530: return "help_text";
	case 0x485f0a8f: return "cash_counter";
	case 0x59b2c700: return "weapon_discovery_toast";
	case 0x5e1d47a4: return "left_right";
	case 0x5ef4b8a6: return "bag_stow";
	case 0x643f918e: return "health_increment";
	case 0x64ef6849: return "animal_discovery_toast";
	case 0x687f2b4d: return "vehicle_discovery_toast";
	case 0x68c0cfae: return "mission_choice";
	case 0x70c0eb35: return "cash_till_open";
	case 0x747d8197: return "change_value";
	case 0x74cde4c6: return "notification_boat_undock";
	case 0x7b418f1b: return "notification_neutral";
	case 0x7daed077: return "achievement_special";
	default: return 0;
	}
}

// 0x1a490
int get_item(int page, int index, MenuItem* item, char* label)
{
	if (index < 0 || index >= page_items(page)) return 0;
	if (!(UINT64_C(0x1bc88fd7f78c) & (UINT64_C(1) << (page & 63)))) {
		*item = kPages[page].items[index];
		return 1;
	}
	*item = (MenuItem){.arg = index, .label = label};
	switch (page) {
	case 2:
		item->action = 1;
		fontapp(label, (unsigned)index);
		break;
	case 7: {
		unsigned n = g_blipSorted ? g_blipOrder[index] : (unsigned)index;
		const BlipSpriteRow* row = &gta6_blip_sprites[n];
		item->action = 5;
		if (row->name) {
			append(label, row->name);
			break;
		}
		int lo = 0, hi = 1608;
		const char* parent = 0;
		while (row->texture && lo <= hi) {
			int mid = (lo + hi) / 2;
			if (gta6_blip_sprites[mid].id == row->texture) {
				parent = gta6_blip_sprites[mid].name;
				break;
			}
			if (gta6_blip_sprites[mid].id < row->texture)
				lo = mid + 1;
			else
				hi = mid - 1;
		}
		char* end = hexapp(label, row->id);
		if (parent) {
			end = append(end, " (");
			end = append(end, parent);
			append(end, " variant)");
		}
		break;
	}
	case 8: {
		const ImageDictRow* row = &kImgDicts[index];
		if (UINT64_C(0x1020901) & (UINT64_C(1) << (index & 63))) {
			*item = (MenuItem){.type = 6, .label = row->name};
			break;
		}
		/* keep .arg = index: pad_enter's page-9 case copies it into g_imgDict */
		item->type = 1;
		item->page = 9;
		char* end = append(label, row->name);
		end = append(end, " (");
		end = iapp(end, row->count);
		end = append(end, ")");
		if (UINT64_C(0x3ffffffee1c600) & (UINT64_C(1) << (index & 63))) append(end, " - streamed");
		break;
	}
	case 9: {
		const ImageTextureRow* row = &kImgTex[kImgDicts[g_imgDict].first + index];
		item->action = 5;
		char* end = append(label, row->name);
		end = append(end, "  ");
		end = iapp(end, row->width);
		*end++ = 'x';
		iapp(end, row->height);
		break;
	}
	case 10:
		item->action = 5;
		append(label, kAnims[index].name);
		break;
	case 12:
	case 14:
	case 17: {
		const CategoryRow* row = page == 12   ? &kPlaceCats[index]
		                         : page == 14 ? &kSecretCats[index]
		                                      : &kModelCats[index];
		const char* blob = page == 12 ? kPlaceText : page == 14 ? kSecretText : kModelText;
		/* Only type/page are rewritten here: the original keeps the row index in
		 * item->arg (get_item's prelude stored it) because pad_enter() copies it into
		 * g_placeCat / g_secretCat / g_modelCat. Re-initialising the whole item would
		 * reset .arg to 0 and every category submenu would open the first category. */
		item->type = 1;
		item->page = (uint8_t)(page + 1);
		char* end = append(label, cat_name(blob + row->text_offset, row->label_hash));
		end = append(end, " (");
		end = iapp(end, row->count);
		append(end, ")");
		break;
	}
	case 13:
	case 15: {
		const CategoryRow* cat = page == 13 ? &kPlaceCats[g_placeCat] : &kSecretCats[g_secretCat];
		const PlaceRow* rows = page == 13 ? kPlaces : kSecrets;
		item->action = page == 13 ? 13 : 14;
		item->arg = cat->first + index;
		place_text(label, &rows[item->arg]);
		break;
	}
	case 16:
		if (*(int*)(pv_state() + 8)) {
			item->action = 15;
			pv_name(label, (unsigned)index);
		} else
			*item = (MenuItem){.type = 5, .label = "No personal vehicles", .text = ""};
		break;
	case 18: {
		int n = kModelCats[g_modelCat].first + index;
		item->action = 16;
		item->arg = n;
		append(label, game_name(kModels[n].label_hash, kModelText + kModels[n].text_offset));
		break;
	}
	case 20:
		if (g_ofCount) {
			item->action = 17;
			outfit_label(label, *(uint32_t*)((uint8_t*)g_ofItems + index * 32), index);
		} else
			*item = (MenuItem){.type = 5, .label = "No outfits", .text = ""};
		break;
	case 22:
		if (index < 3) {
			static const uint8_t pages[] = {20, 26, 27};
			static const char* const names[] = {"Ready outfits", "Variants of worn items", "Body shape"};
			*item = (MenuItem){.type = 1, .page = pages[index], .label = names[index]};
		} else
			*item = (MenuItem){.type = 1, .page = 25, .arg = index - 3, .label = kWdText + kWdGroupOff[index - 3]};
		break;
	case 23:
		if (g_wdN[g_wdSex]) {
			item->action = 19;
			wd_label(label, (uint32_t)g_wdItems[index + g_wdFirst[g_wdSex]]);
		} else
			*item = (MenuItem){.type = 5, .label = "No items", .text = ""};
		break;
	case 24: {
		/* keep .arg = index: pad_enter's page-23 case copies it into g_wdSex */
		item->type = 1;
		item->page = 23;
		char* end = append(label, kWdSex[index]);
		end = append(end, " (");
		end = iapp(end, g_wdN[index]);
		append(end, ")");
		break;
	}
	case 25: {
		int n = g_wdGroupFirst + index;
		const uint8_t* row = (const uint8_t*)&kWdCats[n];
		bool special = (row[19] & 4) != 0;
		*item = (MenuItem){.type = 1, .page = special ? 23 : 24, .arg = n + (special ? 16 : 0), .label = label};
		append(label, cat_name(kWdText + *(const uint32_t*)(row + 8), *(const uint32_t*)(row + 4)));
		break;
	}
	case 26:
		if (g_wvN) {
			*item = (MenuItem){.type = 4,
			                   .label = g_wvName + index * 96,
			                   .value = &g_wvVal[index],
			                   .max = (int)g_wv[index].count - 1,
			                   .names = &g_wvOpts[index * 8]};
		} else
			*item = (MenuItem){.type = 5, .label = "Nothing worn has variants", .text = ""};
		break;
	case 27: {
		const char* name = index == 0        ? "Build"
		                   : index == 1      ? "Muscle"
		                   : g_bsName[index] ? g_bsName[index]
		                                     : "Body part";
		if (g_bsN[index] < 2)
			*item = (MenuItem){.type = 5, .label = name, .text = "not available"};
		else
			*item = (MenuItem){.type = 3,
			                   .label = name,
			                   .value = &g_bsVal[index],
			                   .min = index == 0,
			                   .max = g_bsN[index] - (index != 0),
			                   .step = 1};
		break;
	}
	case 35:
		item->action = 23;
		item->label = kPostFxText + kFxLists[g_fxList].rows[index].text_offset;
		break;
	case 38: {
		const VehicleClassRow* row = &kVehClass[index];
		/* keep .arg = index: pad_enter's page-39 case copies it into g_vehClass */
		item->type = 1;
		item->page = 39;
		char* end = append(label, kVehText + row->text_offset);
		end = append(end, " (");
		end = iapp(end, row->count);
		append(end, ")");
		break;
	}
	case 39: {
		int n = kVehClass[g_vehClass].first + index;
		const VehicleRow* row = &kVeh[n];
		item->action = 25;
		item->arg = n;
		const char* name = row->text_offset ? kVehText + row->text_offset : lbl_text(row->hash);
		if (name)
			append(label, name);
		else
			hexapp(append(label, "Vehicle "), row->hash);
		break;
	}
	case 40: {
		unsigned seen = 0;
		int group = -1, count = 0;
		if (index)
			for (int i = 0; i < g_vcRowN; ++i) {
				unsigned g = kVehCat[g_vcRows[i]].group, bit = 1u << (g & 31);
				if (!(seen & bit) && ++count == index) {
					group = (int)g;
					break;
				}
				seen |= bit;
			}
		if (group < 0)
			*item = (MenuItem){.type = 1, .page = 41, .arg = -1, .label = "Styles (whole car)"};
		else
			*item = (MenuItem){
			    .type = 1, .page = 43, .arg = group, .label = game_name(kVehGroup[group].hash, kVehGroup[group].name)};
		break;
	}
	case 41: {
		if (!g_vcN) {
			*item = (MenuItem){.type = 5, .label = "Nothing for this vehicle", .text = ""};
			break;
		}
		item->action = 28;
		if (g_vcCat < -1) {
			static const char hex[] = "0123456789ABCDEF";
			const char* const* shades = kItemShades;
			uint64_t color = g_wdItems[index];
			char rgb[7];
			for (int i = 0; i < 6; ++i) rgb[i] = hex[(color >> (52 - 4 * i)) & 15];
			rgb[6] = 0;
			char* end = append(label, "<font color=\"#");
			end = append(end, rgb);
			end = append(end, "\">███</font> ");
			end = append(end, shades[(color >> 58) & 3]);
			end = append(end, kPaintFam[color >> 60]);
			end = append(end, " #");
			append(end, rgb);
		} else {
			const char* name = 0;
			if (g_vcCat >= 0) {
				void* def = vc_item_def((uint32_t)g_wdItems[index]);
				if (def) name = lbl_text(veh_item_label(def));
			}
			if (name)
				append(label, name);
			else {
				name = g_vcCat == -1   ? "Style"
				       : g_vcStyle < 0 ? vc_cat_name(g_vcCat)
				                       : game_name(kWheelType[g_vcStyle].hash, kWheelType[g_vcStyle].name);
				char* end = append(label, name);
				end = append(end, " ");
				iapp(end, index + 1);
			}
		}
		break;
	}
	case 43: {
		int found = -1, n = 0;
		for (int i = 0; i < g_vcRowN; ++i) {
			unsigned cat = g_vcRows[i];
			if (kVehCat[cat].group == g_vcGroup && n++ == index) {
				found = (int)cat;
				break;
			}
		}
		if (found < 0)
			*item = (MenuItem){.type = 5, .label = "Nothing for this vehicle", .text = ""};
		else
			*item = (MenuItem){.type = 1,
			                   .page = found == 8 ? 44 : ((found & 0xfd) == 0 ? 44 : 41),
			                   .arg = found,
			                   .label = vc_cat_name(found)};
		break;
	}
	case 44:
		*item = (MenuItem){.type = 1,
		                   .page = 41,
		                   .arg = index + 1000,
		                   .label = game_name(kWheelType[index].hash, kWheelType[index].name)};
		break;
	default: {
		item->action = 2;
		char* end = iapp(label, index + 1);
		end = append(end, ". ");
		uint32_t hash = GTA6_HUD_SOUNDS[index];
		const char* name = gta6_hud_sound_name((int)hash);
		if (name)
			append(end, name);
		else
			hexapp(end, hash);
		break;
	}
	}
	return 1;
}
