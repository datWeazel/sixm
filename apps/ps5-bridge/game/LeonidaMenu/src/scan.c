#include "scan.h"
#include "globals.h"
#include "offsets.h"
#include "tables.h"

#define PARKED_POOL (*(const EntityPool* const*)(uintptr_t)GAME_BLIP_POOL)
#define VEHICLE_POOL (*(const EntityPool* const*)(uintptr_t)GAME_VEHICLE_POOL)
/* Record types the preview keeps on screen. */
#define PARKED_TYPE_PRIMARY UINT32_C(0xd5287ecc)
#define PARKED_TYPE_SECONDARY UINT32_C(0x7af2a916)

// 0x151a0
intptr_t* vc_item_def(uint32_t hash)
{
	const ResourceRegistry* registry = *(const ResourceRegistry* const*)(uintptr_t)GAME_VEHICLE_ITEM_REGISTRY;
	const uint8_t* base = *(const uint8_t* const*)(uintptr_t)GAME_RESOURCE_BASE;
	if (!registry || !registry->offsets || !base) return 0;
	int lo = 0, hi = registry->count - 1;
	while (lo <= hi) {
		unsigned mid = (unsigned)(lo + hi) >> 1;
		uint32_t off = registry->offsets[mid];
		const VehicleResource* entry = (const VehicleResource*)(base + off);
		uint32_t key = off ? entry->hash : 0;
		if (key == hash) return off && entry->vtable == GAME_VEHICLE_ITEM_VTABLE ? (intptr_t*)entry : 0;
		if (key < hash)
			lo = (int)mid + 1;
		else
			hi = (int)mid - 1;
	}
	return 0;
}

// 0x15260
uint32_t vc_paint_rgb(int index, uint32_t* classification)
{
	static const uint32_t finishes[] = {0x2a13d29a, 0x8372a35f, 0x890b94b9, 0x875a01c9, 0x9872324c,
	                                    0x8dd3e414, 0x456ebf8c, 0x3cc8e1de, 0x982c418f, 0x4d12dee9,
	                                    0x55cea188, 0x8a5573ea, 0x9ed95524, 0xb54a6d61};
	*classification = 0xe4;
	const ResourceRegistry* reg = *(const ResourceRegistry* const*)(uintptr_t)GAME_VEHICLE_PAINT_REGISTRY;
	const uint8_t* base = *(const uint8_t* const*)(uintptr_t)GAME_RESOURCE_BASE;
	if (!reg || !reg->offsets || !base) return 0;
	uint32_t count = (uint32_t)reg->count;
	for (uint32_t i = 0; i < count && count < 10000; ++i) {
		uint32_t off = reg->offsets[i];
		const VehicleResource* entry = (const VehicleResource*)(base + off);
		if (!off || entry->hash != (uint32_t)index || entry->vtable != GAME_VEHICLE_PAINT_VTABLE) continue;
		const VehiclePaintData* paint = (const VehiclePaintData*)entry->definition;
		if (!paint) continue;
		unsigned finish = 14;
		for (unsigned j = 0; j < 14; ++j)
			if (paint->finish == finishes[j]) finish = j;
		uint32_t kind = paint->kind, sub = kind == 0x5d2e645e   ? 0
		                                        : kind == 0x99f27950 ? 8
		                                        : kind == 0x42a53815 ? 12
		                                                             : 4;
		*classification = finish * 16 | sub;
		return (uint32_t)paint->red << 16 | (uint32_t)paint->green << 8 | paint->blue;
	}
	return 0;
}

// 0x15620
int vc_add_from(intptr_t hashes, uint32_t count, int category, uint32_t start)
{
	int n = (int)start;
	if (!hashes || n >= 2560 || count - 1 >= 4095) return n;
	for (uint32_t i = 0; i < count && n < 2560; ++i) {
		uint32_t hash = ((const uint32_t*)hashes)[i];
		int j = 0;
		while (j < n && (uint32_t)g_wdItems[j] != hash) ++j;
		if (j != n) continue;
		const VehicleItem* item = (const VehicleItem*)vc_item_def(hash);
		if (!item || item->resource.enabled != 1) continue;
		const VehicleItemDef* def = (const VehicleItemDef*)item->resource.definition;
		if (!category || (def && (int)def->category == category)) g_wdItems[n++] = hash;
	}
	return n;
}

// 0x15440
int vc_collect(intptr_t list, intptr_t data, uint64_t category, int mode)
{
	const uint8_t* base = *(const uint8_t* const*)(uintptr_t)GAME_RESOURCE_BASE;
	const ResourceRegistry* reg = *(const ResourceRegistry* const*)(uintptr_t)GAME_VEHICLE_COMPONENT_REGISTRY;
	const uint32_t* offsets = reg ? reg->offsets : 0;
	uint32_t count = reg ? (uint32_t)reg->count : 0;
	if (count > 100000 || !offsets || !base || !((const VehicleCustomization*)list)->appearance) return 0;
	uintptr_t component = ((const VehicleCustomization*)list)->appearance->component;
	int n = 0;
	if (!mode) {
		const ResourceRegistry* presets = *(const ResourceRegistry* const*)(uintptr_t)GAME_VEHICLE_PRESET_REGISTRY;
		const uint32_t* entries = presets ? presets->offsets : 0;
		uint32_t nentries = entries ? (uint32_t)presets->count : 0;
		uint32_t hash = ((const VehicleCustomization*)data)->preset_hash;
		if (hash && nentries < 10000)
			for (uint32_t i = 0; i < nentries; ++i) {
				uint32_t off = entries[i];
				const VehicleResource* entry = (const VehicleResource*)(base + off);
				if (!off || entry->vtable != GAME_VEHICLE_PRESET_VTABLE || entry->hash != hash) continue;
				const VehiclePresetData* preset = (const VehiclePresetData*)entry->definition;
				if (preset) {
					n = vc_add_from((intptr_t)preset->hashes, preset->count, (int)category, 0);
					break;
				}
			}
	}
	for (uint32_t i = 0; i < count && n < 2560; ++i) {
		uint32_t off = offsets[i];
		const VehicleItem* item = (const VehicleItem*)(base + off);
		if (!off || item->resource.vtable != GAME_VEHICLE_COMPONENT_VTABLE || item->resource.enabled != 1 ||
		    item->component != component)
			continue;
		if (mode)
			g_wdItems[n++] = item->resource.hash;
		else {
			const VehicleOptionList* d = (const VehicleOptionList*)item->resource.definition;
			if (d) n = vc_add_from((intptr_t)d->hashes, d->count, (int)category, n);
		}
	}
	return n;
}

// 0x14000
void vc_rows(uint64_t vehicle, intptr_t data)
{
	uint8_t counts[111] = {0};
	int count = vc_collect(vehicle, data, 0, 0);
	for (int i = 0; i < count; ++i) {
		const VehicleItem* item = (const VehicleItem*)vc_item_def((uint32_t)g_wdItems[i]);
		const VehicleItemDef* def = item ? (const VehicleItemDef*)item->resource.definition : 0;
		uint32_t category = def ? def->category : 0;
		for (int j = 0; j < 111; ++j)
			if (kVehCat[j].hash == category && counts[j] != 255) ++counts[j];
	}
	int rows = 0;
	for (int j = 0; j < 111; ++j) {
		uint8_t matched_count = counts[j];
		if (matched_count >= 2) {
			g_vcRows[rows++] = (uint8_t)j;
			continue;
		}
		bool matched = false;
		const VehicleCustomization* customs = (const VehicleCustomization*)data;
		uint32_t n = customs->installed_count;
		const uintptr_t* list = customs->installed;
		if (list && n < 1024)
			for (uint32_t i = 0; i < n && !matched; ++i) {
				const VehicleItem* entry = (const VehicleItem*)list[i];
				const VehicleItemDef* def = entry ? (const VehicleItemDef*)entry->resource.definition : 0;
				matched = (def ? def->category : 0) == kVehCat[j].hash;
			}
		if (matched ? (kVehCat[j].u_07 & 1) != 0 : matched_count == 1) g_vcRows[rows++] = (uint8_t)j;
	}
	g_vcRowN = rows;
}

// inlined into vc_fill @ 0x14c5e-0x14f9a
static unsigned attachment_count(const VehicleItem* item)
{
	uintptr_t values = (uintptr_t)item->attachment_types;
	unsigned count = item->attachment_count, first = item->first_attachment, matches = 0;
	if (!values || count < first || count >= 256) return 0;
	for (unsigned i = first; i < count; ++i) matches += *(const uint32_t*)(values + i * 4) == 16;
	return matches;
}

// 0x148e0
void vc_fill(uint64_t vehicle, intptr_t data)
{
	int n = 0;
	if (g_vcCat < -1) {
		int paint_index = g_vcCat == -2 ? 0 : -3 - g_vcCat;
		uint32_t category = kPaintCat[paint_index];
		const uint8_t* base = *(const uint8_t* const*)(uintptr_t)GAME_RESOURCE_BASE;
		const ResourceRegistry* reg = *(const ResourceRegistry* const*)(uintptr_t)GAME_VEHICLE_ITEM_REGISTRY;
		const uint32_t* entries = reg ? reg->offsets : 0;
		uint32_t count = entries ? (uint32_t)reg->count : 0;
		if (base && entries)
			for (uint32_t i = 0; i < count && count < 200000; ++i) {
				uint32_t off = entries[i];
				const VehicleItem* item = (const VehicleItem*)(base + off);
				if (!off || item->resource.vtable != GAME_VEHICLE_ITEM_VTABLE || item->resource.enabled != 1) continue;
				const VehicleItemDef* def = (const VehicleItemDef*)item->resource.definition;
				if ((def ? def->category : 0) != category) continue;
				if (n >= 2560) break;
				const VehiclePaintLink* const* refs = (const VehiclePaintLink* const*)item->paint_refs;
				if (!refs) continue;
				const VehiclePaintLink* ref = refs[item->paint_ref_index];
				if (!ref) continue;
				const VehiclePaintRef* paint = (const VehiclePaintRef*)ref->paint;
				if (!paint) continue;
				if ((paint->vtable != GAME_VEHICLE_PAINT_REF_A && paint->vtable != GAME_VEHICLE_PAINT_REF_B) ||
				    !paint->index)
					continue;
				uint32_t kind, rgb = vc_paint_rgb(paint->index, &kind);
				uint32_t brightness = ((rgb & 255) + (rgb >> 16) * 2 + ((rgb >> 8) & 255) * 5) >> 9;
				g_wdItems[n++] = item->resource.hash | (uint64_t)rgb << 32 | (uint64_t)(kind | brightness) << 56;
			}
		for (int i = 1; i < n; ++i) {
			uint64_t v = g_wdItems[i];
			int j = i;
			while (j && g_wdItems[j - 1] > v) {
				g_wdItems[j] = g_wdItems[j - 1];
				--j;
			}
			g_wdItems[j] = v;
		}
	} else {
		uint32_t category = 0;
		if (g_vcCat >= 0) category = kVehCat[g_vcCat].hash;
		n = vc_collect(vehicle, data, category, g_vcCat >> 31);
		if (g_vcCat >= 0 && (kVehCat[g_vcCat].u_07 & 1)) {
			const VehicleCustomization* customs = (const VehicleCustomization*)data;
			uint32_t size = customs->installed_count;
			const uintptr_t* list = customs->installed;
			const VehicleItem* selected = 0;
			if (size < 1024 && list)
				for (uint32_t i = 0; i < size; ++i) {
					const VehicleItem* item = (const VehicleItem*)list[i];
					const VehicleItemDef* def = item ? (const VehicleItemDef*)item->resource.definition : 0;
					if (item && (def ? def->category : 0) == category) {
						selected = item;
						break;
					}
				}
			if (selected) {
				const uint8_t* base = *(const uint8_t* const*)(uintptr_t)GAME_RESOURCE_BASE;
				const ResourceRegistry* reg = *(const ResourceRegistry* const*)(uintptr_t)GAME_VEHICLE_ITEM_REGISTRY;
				const uint32_t* entries = reg ? reg->offsets : 0;
				uint32_t count = entries ? (uint32_t)reg->count : 0;
				if (base && entries)
					for (uint32_t i = 0; i < count && count < 200000; ++i) {
						uint32_t off = entries[i];
						const VehicleItem* item = (const VehicleItem*)(base + off);
						if (!off || item->resource.vtable != GAME_VEHICLE_ITEM_VTABLE || item->resource.enabled != 1)
							continue;
						const VehicleItemDef* def = (const VehicleItemDef*)item->resource.definition;
						if ((def ? def->category : 0) != category) continue;
						if (n >= 2560) break;
						if (attachment_count(item) != attachment_count(selected)) continue;
						uint32_t hash = item->resource.hash;
						int j = 0;
						while (j < n && (uint32_t)g_wdItems[j] != hash) ++j;
						if (j == n) g_wdItems[n++] = hash;
					}
			}
		}
		if (g_vcStyle >= 0) {
			int out = 0;
			for (int i = 0; i < n; ++i) {
				const VehicleItem* item = (const VehicleItem*)vc_item_def((uint32_t)g_wdItems[i]);
				const VehicleItemDef* def = item ? (const VehicleItemDef*)item->resource.definition : 0;
				uint64_t flags = def ? def->flags : 0;
				int style = flags & UINT64_C(0x20000000040) ? 2
				            : flags & 0x484                 ? 0
				            : flags & 0x28                  ? 1
				            : flags & 0x200                 ? 3
				                                            : 4;
				if (style == g_vcStyle) g_wdItems[out++] = g_wdItems[i];
			}
			n = out;
		}
	}
	g_vcN = n;
}

// 0x1eba0
void wd_scan(void)
{
	const WardrobeRegistry* pool = (const WardrobeRegistry*)(uintptr_t)GAME_WARDROBE_REGISTRY;
	const WardrobeRecord* records = pool->records;
	const WardrobeBucket* buckets = pool->buckets;
	uint32_t bucket_count = pool->bucket_count;
	g_wdN[0] = g_wdN[1] = g_wdN[2] = 0;
	if (bucket_count > 65536 || !records || !buckets) return;
	uint32_t category = kWdCats[g_wdCat].text_offset; /* +0x00 category hash */
	uint8_t flags = ((const uint8_t*)&kWdCats[g_wdCat])[0x13];
	int n = 0;
	for (uint32_t b = 0; b < bucket_count; ++b) {
		const WardrobeBucket* bucket = buckets + b;
		for (unsigned slot = 0; slot < 16; ++slot) {
			if (bucket->occupied[slot] < 0) continue;
			const WardrobeSlot* entry = (const WardrobeSlot*)((uintptr_t)bucket + offsetof(WardrobeBucket, slots) +
			                                                 (uintptr_t)slot * sizeof(WardrobeSlot));
			const WardrobeRecord* record = records + entry->record;
			if (n >= 2560 || record->category != category) continue;
			unsigned group = 2;
			if (!(flags & 4)) {
				const WardrobeRecord* current = record;
				bool male = false, female = false;
				for (unsigned depth = 0;; ++depth) {
					const WardrobeProperty* properties = current->properties;
					unsigned count = current->property_count;
					const uint32_t* tags = 0;
					uint32_t tag_count = 0;
					if (properties)
						for (unsigned i = 0; i < count; ++i) {
							const WardrobeProperty* property = properties + i;
							if (property->hash == 0x3a57a0fc && property->count) {
								tags = property->values;
								tag_count = property->count;
								break;
							}
						}
					if (tag_count) {
						if (tag_count > 32) tag_count = 32;
						if (tags)
							for (uint32_t i = 0; i < tag_count; ++i) {
								uint32_t tag = tags[i];
								male |= tag == 0x1c2b2213 || tag == 0x69bf94f9 || tag == 0xec8426cf;
								female |= tag == 0x6d155a1b || tag == 0x5c0bdd1f || tag == 0x581034ce;
							}
						break;
					}
					uint32_t parent = current->parent;
					if (!parent) break;
					current = (const WardrobeRecord*)((uintptr_t(*)(uintptr_t, uint32_t))GAME_WARDROBE_ITEM_LOOKUP)(
					    (uintptr_t)pool, parent);
					if (!current || depth > 6) break;
				}
				group = male ? (female ? 2 : 0) : (female ? 1 : 2);
			}
			++g_wdN[group];
			g_wdItems[n++] = entry->hash | (uint64_t)group << 32;
		}
	}
	for (int gap = n / 2; gap > 0; gap /= 2) {
		for (int i = gap; i < n; ++i) {
			uint64_t item = g_wdItems[i];
			int j = i;
			while (j >= gap && g_wdItems[j - gap] > item) {
				g_wdItems[j] = g_wdItems[j - gap];
				j -= gap;
			}
			g_wdItems[j] = item;
		}
	}
	g_wdFirst[0] = 0;
	g_wdFirst[1] = g_wdN[0];
	g_wdFirst[2] = g_wdN[0] + g_wdN[1];
}

// 0x1cd80
uint32_t pv_scan(void)
{
	uint32_t total = PARKED_POOL ? PARKED_POOL->count : 0;
	uint32_t changed = 0;
	for (int i = 0; i < preview_get()->count; ++i) {
		PreviewRow* row = &preview_get()->rows[i];
		if (row->index >= 0) {
			bool valid = false;
			const EntityPool* parked = PARKED_POOL;
			if (parked && (uint32_t)row->index < parked->count) {
				const ParkedRecord* record =
				    (const ParkedRecord*)(parked->base + (uintptr_t)parked->stride * (uint32_t)row->index);
				uint32_t type = record->type;
				valid = !record->disabled && record->identifier &&
				        (type == PARKED_TYPE_PRIMARY || type == PARKED_TYPE_SECONDARY);
			}
			if (!valid) {
				row->index = -1;
				changed = 1;
			}
		}
		VehicleEntity* entity = (VehicleEntity*)row->entity;
		const EntityPool* vehicles = VEHICLE_POOL;
		bool valid = false;
		if (entity && vehicles && vehicles->occupied && (uintptr_t)entity >= (uintptr_t)vehicles->base) {
			uintptr_t delta = (uintptr_t)entity - (uintptr_t)vehicles->base;
			uintptr_t slot = delta / vehicles->stride;
			if (delta % vehicles->stride == 0 && slot < vehicles->count && (~vehicles->occupied[slot] & 0x1ffff) == 0 &&
			    entity->state == 2 && (!row->model || entity->handle->model == row->model))
				valid = true;
		}
		if (!valid)
			row->entity = 0;
		else {
			row->x = entity->x + entity->x_offset * 32.0f;
			row->y = entity->y + entity->y_offset * 32.0f;
			row->z = entity->z;
		}
	}
	for (uint32_t index = 0; index < total; ++index) {
		const EntityPool* parked = PARKED_POOL;
		if (!parked || index >= parked->count) continue;
		const ParkedRecord* record = (const ParkedRecord*)(parked->base + (uintptr_t)parked->stride * index);
		uint32_t type = record->type;
		if (record->disabled || !record->identifier || (type != PARKED_TYPE_PRIMARY && type != PARKED_TYPE_SECONDARY))
			continue;
		float x = record->x, y = record->y, z = record->z;
		VehicleEntity* entity = 0;
		const EntityPool* vehicles = VEHICLE_POOL;
		if (vehicles && vehicles->occupied)
			for (uint32_t i = 0; i < vehicles->count; ++i) {
				VehicleEntity* candidate = (VehicleEntity*)(vehicles->base + (uintptr_t)vehicles->stride * i);
				if ((~vehicles->occupied[i] & 0x1ffff) != 0 || candidate->state != 2) continue;
				float dx = candidate->x + candidate->x_offset * 32.0f - x;
				float dy = candidate->y + candidate->y_offset * 32.0f - y;
				float dz = candidate->z - z;
				if (dx * dx + dy * dy + dz * dz < 1.0f) {
					entity = candidate;
					break;
				}
			}
		int selected = 0;
		while (selected < preview_get()->count && preview_get()->rows[selected].index != (int)index) ++selected;
		int i = 0;
		while (selected == preview_get()->count && i < preview_get()->count) {
			PreviewRow* row = &preview_get()->rows[i];
			if (row->index < 0 && ((entity && (VehicleEntity*)row->entity == entity) ||
			                       (row->x - x) * (row->x - x) + (row->y - y) * (row->y - y) < 4.0f))
				selected = i;
			++i;
		}
		if (selected == preview_get()->count) {
			if (preview_get()->count == 16) continue;
			PreviewRow* row = &preview_get()->rows[selected];
			*row = (PreviewRow){.index = -1};
			preview_get()->count++;
		}
		PreviewRow* row = &preview_get()->rows[selected];
		if (row->index != (int)index) changed = 1;
		row->index = (int32_t)index;
		row->identifier = record->identifier;
		row->flags[0] = record->flags[0];
		row->flags[1] = record->flags[1];
		row->flags[2] = record->flags[2];
		row->x = x;
		row->y = y;
		row->z = z;
		if (entity) {
			uint32_t model = entity->handle->model;
			if (row->model != model) changed = 1;
			row->entity = (uintptr_t)entity;
			row->model = model;
		}
	}
	return changed;
}
