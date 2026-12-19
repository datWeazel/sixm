#ifndef LEONIDA_TYPES_H
#define LEONIDA_TYPES_H

#include <stddef.h>
#include <stdint.h>
#include <stdbool.h>

#define LEONIDA_CONTROL_ADDRESS UINT64_C(0x9200000000)

/* An Entity is a two-slot (128-bit) handle in the native ABI. */
typedef struct Entity {
	uint64_t slot[2];
} Entity;
_Static_assert(sizeof(Entity) == 16, "entity handle size");

typedef struct ControlBlock {
	char magic[8];
	uint32_t stop;
	uint32_t loaded;
	uint64_t game_base;
	void (*usleep)(uint32_t);
	uint64_t image_base;
	uint64_t image_size;
	uintptr_t original_pad;
	uintptr_t original_acquire;
	uintptr_t probe_handler;
	int32_t probe_remaining;
	int32_t probe_arg_count;
	uint64_t probe_args[16];
	uint64_t probe_result[4];
	uint64_t probe_completed;
	uintptr_t probe_trigger;
	uintptr_t hud;
	uint32_t pad_status;
	uint32_t visual_magic; /* LEONIDA_VISUAL_MAGIC once the patch pages were unlocked (visual.c) */
	uint8_t reserved_110[0x220 - 0x110];
} ControlBlock;
_Static_assert(sizeof(ControlBlock) == 0x220, "control block size");
_Static_assert(offsetof(ControlBlock, probe_args) == 0x50, "probe arguments");
_Static_assert(offsetof(ControlBlock, probe_result) == 0xd0, "probe result");
_Static_assert(offsetof(ControlBlock, probe_trigger) == 0xf8, "probe trigger");
_Static_assert(offsetof(ControlBlock, hud) == 0x100, "HUD pointer");
_Static_assert(offsetof(ControlBlock, pad_status) == 0x108, "pad status");
_Static_assert(offsetof(ControlBlock, visual_magic) == 0x10c, "visual patch flag");

typedef struct MenuItem {
	uint8_t type, page, action, flags;
	int32_t arg;
	const char* label;
	int32_t* value;
	int32_t min, max, step;
	uint32_t reserved_24;
	const char* const* names;
	const char* text;
} MenuItem;
_Static_assert(sizeof(MenuItem) == 0x38, "menu row size");
_Static_assert(offsetof(MenuItem, label) == 0x08, "row label");
_Static_assert(offsetof(MenuItem, value) == 0x10, "row value");
_Static_assert(offsetof(MenuItem, min) == 0x18, "row minimum");
_Static_assert(offsetof(MenuItem, names) == 0x28, "row choices");
_Static_assert(offsetof(MenuItem, text) == 0x30, "row text");

typedef struct MenuPage {
	const MenuItem* items;
	uint64_t count;
} MenuPage;
_Static_assert(sizeof(MenuPage) == 0x10, "page descriptor size");

typedef struct PlaceRow {
	float x, y, z, heading;
	uint32_t text_offset, label_hash, secondary_label_hash, unknown;
} PlaceRow;
_Static_assert(sizeof(PlaceRow) == 0x20, "place row size");

typedef struct CategoryRow {
	uint32_t text_offset;
	uint16_t first, count;
	uint32_t label_hash;
} CategoryRow;
_Static_assert(sizeof(CategoryRow) == 0x0c, "category row size");

typedef struct WordRow {
	uint32_t hash, unknown, text_offset;
} WordRow;
_Static_assert(sizeof(WordRow) == 0x0c, "word row size");
/* kWdNames: a WordRow without its middle word, which is 0 in all 7,236 rows and read by nobody: 28 KB of the image */
typedef struct NameRow { uint32_t hash, text_offset; } NameRow;
_Static_assert(sizeof(NameRow) == 8, "name row size");

typedef struct ImageDictRow {
	uint32_t hash, label_hash;
	const char* name;
	uint16_t first, count;
	uint32_t reserved;
} ImageDictRow;
_Static_assert(sizeof(ImageDictRow) == 0x18, "image dictionary row size");

typedef struct ImageTextureRow {
	uint32_t hash;
	uint16_t width, height;
	const char* name;
} ImageTextureRow;
_Static_assert(sizeof(ImageTextureRow) == 0x10, "image texture row size");

typedef struct EffectRow {
	uint32_t text_offset, hash;
} EffectRow;
_Static_assert(sizeof(EffectRow) == 8, "effect row size");

typedef struct EffectList {
	const EffectRow* rows;
	uint64_t count;
	const char* name;
} EffectList;
_Static_assert(sizeof(EffectList) == 0x18, "effect list size");

/* ---------------------------------------------------------------------------
   Game structures walked by the scan module. Layouts are inferred from the
   menu's own loads (see notes/scan.md); unknown gaps are byte padding.
   --------------------------------------------------------------------------- */

/* Engine entity pool header: element storage, stride, capacity, in-use bitmap. */
typedef struct EntityPool {
	uint8_t* base;            /* +0x00 */
	uint32_t stride;          /* +0x08 */
	uint32_t count;           /* +0x0c */
	uint8_t _pad_10[0x10];
	const uint32_t* occupied; /* +0x20 in-use bitmap, low bits per entity */
} EntityPool;
_Static_assert(sizeof(EntityPool) == 0x28, "entity pool header");
_Static_assert(offsetof(EntityPool, base) == 0x00, "pool storage");
_Static_assert(offsetof(EntityPool, stride) == 0x08, "pool stride");
_Static_assert(offsetof(EntityPool, count) == 0x0c, "pool capacity");
_Static_assert(offsetof(EntityPool, occupied) == 0x20, "pool occupancy");

/* Model handle referenced by a live entity. */
typedef struct ModelHandle {
	uint8_t _pad_00[0x68];
	uint32_t model; /* +0x68 model hash */
} ModelHandle;
_Static_assert(offsetof(ModelHandle, model) == 0x68, "model hash");

/* A live vehicle entity, as far as the preview scan reads it. */
typedef struct VehicleEntity {
	uint8_t _pad_00[0x20];
	const ModelHandle* handle; /* +0x20 */
	uint8_t _pad_28[0x08];
	uint8_t state; /* +0x30, 2 when live */
	uint8_t _pad_31[0x3f];
	float x, y, z;              /* +0x70 position */
	int16_t x_offset, y_offset; /* +0x7c sub-unit offsets (1/32 m) */
} VehicleEntity;
_Static_assert(sizeof(VehicleEntity) == 0x80, "vehicle entity");
_Static_assert(offsetof(VehicleEntity, handle) == 0x20, "vehicle model handle");
_Static_assert(offsetof(VehicleEntity, state) == 0x30, "vehicle liveness state");
_Static_assert(offsetof(VehicleEntity, x) == 0x70, "vehicle position");
_Static_assert(offsetof(VehicleEntity, x_offset) == 0x7c, "vehicle position offset");

/* A personal-vehicle record of the parked pool tracked by the preview. */
typedef struct ParkedRecord {
	uint8_t _pad_00[0x88];
	uint32_t type; /* +0x88 record type hash */
	uint8_t _pad_8c[0x44];
	float x, y, z; /* +0xd0 position */
	uint8_t _pad_dc[0x14];
	uint8_t flags[3]; /* +0xf0 colour/class flags */
	uint8_t _pad_f3[0x0d];
	uint32_t identifier; /* +0x100 sprite/name key */
	uint8_t _pad_104[0x46];
	uint8_t disabled; /* +0x14a non-zero when the record is dead */
} ParkedRecord;
_Static_assert(offsetof(ParkedRecord, type) == 0x88, "record type");
_Static_assert(offsetof(ParkedRecord, x) == 0xd0, "record position");
_Static_assert(offsetof(ParkedRecord, flags) == 0xf0, "record flags");
_Static_assert(offsetof(ParkedRecord, identifier) == 0x100, "record identifier");
_Static_assert(offsetof(ParkedRecord, disabled) == 0x14a, "record disabled flag");

/* Sorted resource-offset registry shared by the vehicle item/paint/component
   and preset tables: entries live at resource base + offsets[i]. */
typedef struct ResourceRegistry {
	uint8_t _pad_00[0x14];
	int32_t count;           /* +0x14 */
	const uint32_t* offsets; /* +0x18 sorted offsets from the resource base */
} ResourceRegistry;
_Static_assert(offsetof(ResourceRegistry, count) == 0x14, "registry count");
_Static_assert(offsetof(ResourceRegistry, offsets) == 0x18, "registry offsets");

/* Common header of a vehicle customization resource entry. `hash` is the
   entry id: the item hash, and the colour index for paint entries. */
typedef struct VehicleResource {
	uint64_t vtable;       /* +0x00 identifies the resource kind */
	uint8_t _pad_08[0x08];
	uintptr_t definition;  /* +0x10 kind-specific data object */
	uint8_t _pad_18[0x01];
	uint8_t enabled;       /* +0x19 1 when usable */
	uint8_t _pad_1a[0x02];
	uint32_t hash;         /* +0x1c */
} VehicleResource;
_Static_assert(sizeof(VehicleResource) == 0x20, "vehicle resource header");
_Static_assert(offsetof(VehicleResource, vtable) == 0x00, "resource vtable");
_Static_assert(offsetof(VehicleResource, definition) == 0x10, "resource definition");
_Static_assert(offsetof(VehicleResource, enabled) == 0x19, "resource enabled flag");
_Static_assert(offsetof(VehicleResource, hash) == 0x1c, "resource hash");

/* A vehicle customization item: resource header plus variant linkage. */
typedef struct VehicleItem {
	VehicleResource resource;       /* +0x00 */
	uint8_t _pad_20[0x08];
	uintptr_t component;            /* +0x28 component the item belongs to */
	const uintptr_t* paint_refs;    /* +0x30 per-variant paint link array */
	uint8_t _pad_38[0x10];
	uint32_t attachment_count;      /* +0x48 attachment type count */
	uint8_t _pad_4c[0x04];
	const uint32_t* attachment_types; /* +0x50 attachment type ids */
	uint8_t _pad_58[0x18];
	uint8_t paint_ref_index;        /* +0x70 selected paint variant */
	uint8_t first_attachment;       /* +0x71 first attachment type checked */
} VehicleItem;
_Static_assert(offsetof(VehicleItem, resource) == 0x00, "item resource header");
_Static_assert(offsetof(VehicleItem, component) == 0x28, "item component");
_Static_assert(offsetof(VehicleItem, paint_refs) == 0x30, "item paint links");
_Static_assert(offsetof(VehicleItem, attachment_count) == 0x48, "item attachment count");
_Static_assert(offsetof(VehicleItem, attachment_types) == 0x50, "item attachment types");
_Static_assert(offsetof(VehicleItem, paint_ref_index) == 0x70, "item paint variant");
_Static_assert(offsetof(VehicleItem, first_attachment) == 0x71, "item first attachment");

/* Item definition: menu category and style flag word. */
typedef struct VehicleItemDef {
	uint8_t _pad_00[0x0c];
	uint32_t category; /* +0x0c menu category hash */
	uint8_t _pad_10[0x30];
	uint64_t flags; /* +0x40 style flag word */
} VehicleItemDef;
_Static_assert(offsetof(VehicleItemDef, category) == 0x0c, "item category");
_Static_assert(offsetof(VehicleItemDef, flags) == 0x40, "item style flags");

/* Component definition: hashes of the options it accepts. */
typedef struct VehicleOptionList {
	uint8_t _pad_00[0x20];
	uint32_t count;         /* +0x20 */
	uint8_t _pad_24[0x04];
	const uint32_t* hashes; /* +0x28 */
} VehicleOptionList;
_Static_assert(offsetof(VehicleOptionList, count) == 0x20, "option count");
_Static_assert(offsetof(VehicleOptionList, hashes) == 0x28, "option hashes");

/* Preset definition: hashes of the items the preset installs. */
typedef struct VehiclePresetData {
	uint8_t _pad_00[0x28];
	uint32_t count;         /* +0x28 */
	uint8_t _pad_2c[0x04];
	const uint32_t* hashes; /* +0x30 */
} VehiclePresetData;
_Static_assert(offsetof(VehiclePresetData, count) == 0x28, "preset count");
_Static_assert(offsetof(VehiclePresetData, hashes) == 0x30, "preset hashes");

/* Paint material data: channel bytes and the finish/kind hashes that make up
   the packed classification returned by vc_paint_rgb. */
typedef struct VehiclePaintData {
	uint8_t _pad_00[0x14];
	uint8_t red, green, blue; /* +0x14 colour channels */
	uint8_t _pad_17[0x01];
	uint32_t finish; /* +0x18 finish material hash */
	uint32_t kind;   /* +0x1c paint kind hash */
} VehiclePaintData;
_Static_assert(offsetof(VehiclePaintData, red) == 0x14, "paint red");
_Static_assert(offsetof(VehiclePaintData, green) == 0x15, "paint green");
_Static_assert(offsetof(VehiclePaintData, blue) == 0x16, "paint blue");
_Static_assert(offsetof(VehiclePaintData, finish) == 0x18, "paint finish");
_Static_assert(offsetof(VehiclePaintData, kind) == 0x1c, "paint kind");

/* Per-variant paint link: one entry of a vehicle item's paint_refs array. */
typedef struct VehiclePaintLink {
	uint8_t _pad_00[0x10];
	uintptr_t paint; /* +0x10 paint instance */
} VehiclePaintLink;
_Static_assert(offsetof(VehiclePaintLink, paint) == 0x10, "paint link target");

/* Paint instance: the vtable identifies the paint layer, +0x10 the palette
   index handed to vc_paint_rgb. */
typedef struct VehiclePaintRef {
	uint64_t vtable; /* +0x00 paint layer */
	uint8_t _pad_08[0x08];
	int32_t index; /* +0x10 palette index */
} VehiclePaintRef;
_Static_assert(offsetof(VehiclePaintRef, vtable) == 0x00, "paint ref vtable");
_Static_assert(offsetof(VehiclePaintRef, index) == 0x10, "paint ref index");

/* Appearance holder reached through the vehicle's +0x20 pointer. */
typedef struct VehicleAppearance {
	uint8_t _pad_00[0x60];
	uintptr_t component; /* +0x60 component the vehicle currently uses */
} VehicleAppearance;
_Static_assert(offsetof(VehicleAppearance, component) == 0x60, "appearance component");

/* Vehicle customization data: preset hash and the installed-part list. */
typedef struct VehicleCustomization {
	uint8_t _pad_00[0x20];
	const VehicleAppearance* appearance; /* +0x20 */
	uint8_t _pad_28[0x2b8];
	uint32_t preset_hash;     /* +0x2e0 */
	uint8_t _pad_2e4[0x20];
	uint32_t installed_count; /* +0x304 */
	const uintptr_t* installed; /* +0x308 installed item entries */
} VehicleCustomization;
_Static_assert(offsetof(VehicleCustomization, appearance) == 0x20, "customization appearance");
_Static_assert(offsetof(VehicleCustomization, preset_hash) == 0x2e0, "customization preset");
_Static_assert(offsetof(VehicleCustomization, installed_count) == 0x304, "installed count");
_Static_assert(offsetof(VehicleCustomization, installed) == 0x308, "installed list");

/* Wardrobe item registry: record array, bucket count and bucket table. */
typedef struct WardrobeRegistry {
	uint8_t _pad_00[0x10];
	const struct WardrobeRecord* records; /* +0x10 0x58-byte records */
	uint32_t bucket_count;                /* +0x18 */
	uint8_t _pad_1c[0x04];
	const struct WardrobeBucket* buckets; /* +0x20 0xd0-byte buckets */
} WardrobeRegistry;
_Static_assert(offsetof(WardrobeRegistry, records) == 0x10, "wardrobe records");
_Static_assert(offsetof(WardrobeRegistry, bucket_count) == 0x18, "wardrobe bucket count");
_Static_assert(offsetof(WardrobeRegistry, buckets) == 0x20, "wardrobe buckets");

/* One of the 16 slots of a wardrobe hash bucket. */
typedef struct WardrobeSlot {
	uint32_t hash;   /* +0x00 item hash */
	uint32_t record; /* +0x04 record index */
	uint8_t _pad_08[0x04];
} WardrobeSlot;
_Static_assert(sizeof(WardrobeSlot) == 0x0c, "wardrobe slot size");
_Static_assert(offsetof(WardrobeSlot, hash) == 0x00, "wardrobe slot hash");
_Static_assert(offsetof(WardrobeSlot, record) == 0x04, "wardrobe slot record");

/* A wardrobe hash bucket: occupancy bytes followed by 16 slots. */
typedef struct WardrobeBucket {
	int8_t occupied[16];    /* +0x00 negative = empty slot */
	WardrobeSlot slots[16]; /* +0x10 */
} WardrobeBucket;
_Static_assert(sizeof(WardrobeBucket) == 0xd0, "wardrobe bucket size");
_Static_assert(offsetof(WardrobeBucket, occupied) == 0x00, "bucket occupancy");
_Static_assert(offsetof(WardrobeBucket, slots) == 0x10, "bucket slots");

/* A wardrobe item record. */
typedef struct WardrobeRecord {
	uint8_t _pad_00[0x04];
	uint32_t parent; /* +0x04 parent record id, 0 at the root */
	uint8_t _pad_08[0x10];
	uint32_t category; /* +0x18 menu category hash */
	uint8_t _pad_1c[0x14];
	const struct WardrobeProperty* properties; /* +0x30 */
	uint16_t property_count;                   /* +0x38 */
	uint8_t _pad_3a[0x1e];
} WardrobeRecord;
_Static_assert(sizeof(WardrobeRecord) == 0x58, "wardrobe record size");
_Static_assert(offsetof(WardrobeRecord, parent) == 0x04, "record parent");
_Static_assert(offsetof(WardrobeRecord, category) == 0x18, "record category");
_Static_assert(offsetof(WardrobeRecord, properties) == 0x30, "record properties");
_Static_assert(offsetof(WardrobeRecord, property_count) == 0x38, "record property count");

/* A wardrobe record property; the sex tags live in a tagged value array. */
typedef struct WardrobeProperty {
	uint32_t hash;         /* +0x00 property hash */
	uint8_t _pad_04[0x08];
	uint32_t count;        /* +0x0c value count */
	const uint32_t* values; /* +0x10 value hashes */
} WardrobeProperty;
_Static_assert(sizeof(WardrobeProperty) == 0x18, "wardrobe property size");
_Static_assert(offsetof(WardrobeProperty, hash) == 0x00, "property hash");
_Static_assert(offsetof(WardrobeProperty, count) == 0x0c, "property value count");
_Static_assert(offsetof(WardrobeProperty, values) == 0x10, "property values");

#endif
