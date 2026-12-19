#ifndef LEONIDA_OFFSETS_H
#define LEONIDA_OFFSETS_H

/*
 * Game addresses used by the menu, merged from the former per-module
 * src/offsets/<Module>.h headers.  Each game address appears exactly once,
 * under the most descriptive evidence-backed name.  Direct native handlers
 * keep their GTA VI native-database identity from natives.h and are aliased
 * here under the name the calling subsystem uses.
 *
 * Game addresses are GTA VI PPSA38500 01.002.001 runtime addresses (eboot
 * vaddr + 0x400000, no ASLR).  The UI_* values are this menu's own fixed
 * state page inside the game process.
 */

#include <stdint.h>

#include "natives.h"

/* ---- entity, ped and vehicle access ------------------------------- */

#define GAME_WARDROBE_ITEM_LOOKUP UINT64_C(0x0082deb0) /* definition in GAME_WARDROBE_REGISTRY */
#define GAME_VEHICLE_DATA_LOOKUP UINT64_C(0x00a9cb50)  /* vehicle handle -> data object */
#define GAME_ENTITY_FROM_HANDLE UINT64_C(0x00accc70)   /* Entity handle -> entity object */
#define GAME_HANDLE_FROM_ENTITY UINT64_C(0x00c962f0)   /* entity object -> Entity handle */
#define GAME_ENTITY_DELETE UINT64_C(0x02cca6b0)
#define GAME_PED_DELETE UINT64_C(0x02cd2150) /* M15b66: what DELETE_PED calls once the script owns the ped: drops the script's claim, queues the delete */
#define GAME_VEHICLE_SEATS UINT64_C(0x04029d0)  /* seat occupancy array for a vehicle handle */
#define GAME_VEHICLE_LAYOUT UINT64_C(0x0422430) /* vehicle info/layout for a vehicle handle */
#define GAME_PED_CREATE UINT64_C(0x057a8970)    /* run the 0x400-byte ped creation block */
#define GAME_REQUEST_VALID UINT64_C(0x060383b0) /* validate an appearance request slot */
#define GAME_VEHICLE_CREATE_REQUEST UINT64_C(0x071dd370)

/* ---- vehicle item registries -------------------------------------- */

#define GAME_PAD_CALLBACK_SLOT UINT64_C(0x0a3ea780) /* game input callback slot */
#define GAME_VEHICLE_PAINT_REF_B UINT64_C(0x0a5141b8)
#define GAME_VEHICLE_PAINT_REF_A UINT64_C(0x0a514238)
#define GAME_VEHICLE_ITEM_VTABLE UINT64_C(0x0a515b30)
#define GAME_VEHICLE_PAINT_VTABLE UINT64_C(0x0a515be0)
#define GAME_VEHICLE_COMPONENT_VTABLE UINT64_C(0x0a516330)
#define GAME_VEHICLE_PRESET_VTABLE UINT64_C(0x0a5167a0)

/* ---- HUD, blips and notification objects -------------------------- */

#define GAME_HUD_READY UINT64_C(0x0b3a9500)
#define GAME_WAYPOINT_BLIP UINT64_C(0x0b392958) /* current waypoint blip entry */
#define GAME_OBJECTIVE_HANDLE UINT64_C(0x0b393110)
#define GAME_HUD_OBJECT UINT64_C(0x0b3b1b18)
#define GAME_ENTITY_STATES UINT64_C(0x0b4f6398)    /* per-ped state bytes */
#define GAME_APPEARANCE_SLOTS UINT64_C(0x0b506570) /* 0x80-byte appearance request slots */
#define GAME_APPEARANCE_COUNT UINT64_C(0x0b5065bc)
#define GAME_APPEARANCE_ITEMS UINT64_C(0x0b5065c0)
#define GAME_OUTFIT_TABLE UINT64_C(0x0b50c730) /* hash table of ready outfits */

#define GAME_SOUND_BANK UINT64_C(0x0c39b8368)
#define GAME_WATER_GRID UINT64_C(0x0c54ef98)
#define GAME_OBJECTIVE_MANAGER UINT64_C(0x0c71fce0)
#define GAME_DRAW_BUFFER_0 UINT64_C(0x0c742ee0)
#define GAME_DRAW_COUNT_0 UINT64_C(0x0c74abe0)
#define GAME_DRAW_BUFFER_1 UINT64_C(0x0c74abe8)
#define GAME_DRAW_COUNT_1 UINT64_C(0x0c7528e8)
#define GAME_ESP_ANCHOR_BUFFER UINT64_C(0x0c7528f0)
#define GAME_ESP_ANCHOR_COUNT UINT64_C(0x0c752cf0)

/* ---- vehicle, paint and wardrobe registries ----------------------- */

#define GAME_VEHICLE_COMPONENT_REGISTRY UINT64_C(0x0d065208)
#define GAME_VEHICLE_PAINT_REGISTRY UINT64_C(0x0d065210)
#define GAME_VEHICLE_ITEM_REGISTRY UINT64_C(0x0d065280)
#define GAME_SOUND_MANAGER UINT64_C(0x0d12ad40)

/* ---- weather, water and clock ------------------------------------- */

#define GAME_WEATHER_COUNT UINT64_C(0x0db96a00)
#define GAME_WEATHER_CLOUD_TABLE UINT64_C(0x0db96a18)
#define GAME_WEATHER_ROWS UINT64_C(0x0db96a38)
#define GAME_WEATHER_SLOT_CURRENT UINT64_C(0x0db96d10)
#define GAME_WEATHER_SLOT_NEXT UINT64_C(0x0db96d14)
#define GAME_WEATHER_SLOT_EXTRA UINT64_C(0x0db96d4c)
#define GAME_WEATHER_PARAM_INDEX UINT64_C(0x0db97188)
#define GAME_WEATHER_PARAM_COUNT UINT64_C(0x0db97190)

#define GAME_VEHICLE_POOL UINT64_C(0x0dc27180) /* shared vehicle entity pool */
#define GAME_FLOOD_HEIGHT UINT64_C(0x0e08b864)
#define GAME_CAMERA_FRAME_BASE UINT64_C(0x0e0c83d0) /* two 0x730-byte camera frames */
#define GAME_LOCAL_PED_POINTER UINT64_C(0x0e0dbcb0)
#define GAME_CLOCK_HOUR UINT64_C(0x0e0ec6e0)
#define GAME_CLOCK_MINUTE UINT64_C(0x0e0ec6e4)
#define GAME_CLOCK_SECOND UINT64_C(0x0e0ec6e8)
#define GAME_VEHICLE_PRESET_REGISTRY UINT64_C(0x0e0ecdd8)
#define GAME_VEHICLE_LABEL_REGISTRY UINT64_C(0x0e0edb10)
#define GAME_PED_POOL UINT64_C(0x0e0ece80)
#define GAME_WARDROBE_REGISTRY UINT64_C(0x0e95fb08)
#define GAME_WARDROBE_RECORDS UINT64_C(0x0e95fb18)
#define GAME_WARDROBE_BUCKET_COUNT UINT64_C(0x0e95fb20)
#define GAME_WARDROBE_BUCKETS UINT64_C(0x0e95fb28)
#define GAME_WARDROBE_CATEGORY_RECORDS UINT64_C(0x0e95fc38)
#define GAME_WARDROBE_CATEGORY_COUNT UINT64_C(0x0e95fc40)
#define GAME_MODEL_REGISTRY_COUNT UINT64_C(0x0e961804)
#define GAME_MODEL_REGISTRY_BUCKETS UINT64_C(0x0e961808)
#define GAME_RESOURCE_BASE UINT64_C(0x0ea7dac0)
#define GAME_FRAME_BUFFER_INDEX UINT64_C(0x0eab6fe8) /* 0/1 double-buffer selector */
#define GAME_BLIP_POOL UINT64_C(0x0eb69488)
#define GAME_TXD_POOL_DATA UINT64_C(0x0eb923e8)
#define GAME_TXD_POOL_STRIDE UINT64_C(0x0eb923f0)
#define GAME_TXD_POOL_COUNT UINT64_C(0x0eb923f4)
#define GAME_TXD_POOL_OCCUPIED UINT64_C(0x0eb92408)
#define GAME_TXD_POOL_ENTRIES UINT64_C(0x0eb92428)
#define GAME_HUMAN_MODEL_TYPE UINT64_C(0xf6a70676)

/* ---- game functions (non-native) ---------------------------------- */

/* Scaleform movie interface: resolve-and-set member, resolve-and-get
 * member, create an ActionScript object, invoke a method, find a child. */
#define GAME_UI_GET_MEMBER UINT64_C(0x2149810)
#define GAME_UI_SET_MEMBER UINT64_C(0x214c170)
#define GAME_UI_CREATE_OBJECT UINT64_C(0x214f9b0)
#define GAME_UI_INVOKE_METHOD UINT64_C(0x21516d0)
#define GAME_UI_FIND_OBJECT UINT64_C(0x91df110)

#define GAME_PED_REQUEST_RELEASE UINT64_C(0x01c32910)
#define GAME_APPEARANCE_START UINT64_C(0x01d07e80)
#define GAME_PLAY_SOUND UINT64_C(0x02312970) /* (manager, hash, bank, 0, 0, volume) */
#define GAME_PED_INIT UINT64_C(0x023cd9a0)
#define GAME_APPEARANCE_CREATE UINT64_C(0x02ec0430)
#define GAME_APPEARANCE_RELEASE UINT64_C(0x02eee7d0)
#define GAME_OBJECTIVE_TEXT UINT64_C(0x0367a5c0)
#define GAME_LABEL_LOOKUP UINT64_C(0x03d1dc90) /* (0xffffffff00000000, hash) -> UTF-8 */
#define GAME_CENTRAL_MESSAGE UINT64_C(0x05711c60)
#define GAME_NOTIFICATION_BANNER UINT64_C(0x05711eb0)
#define GAME_HELP_TEXT UINT64_C(0x05712040)
#define GAME_TIMED_HELP UINT64_C(0x05712480)
#define GAME_TICKER_TEXT UINT64_C(0x05712b80)
#define GAME_TOAST UINT64_C(0x05712bc0)
#define GAME_VEHICLE_NODE UINT64_C(0x070dc760)
#define GAME_GROUND_PROBE UINT64_C(0x071739e0)

/* Native handlers aliased to their use in the menu. */
#define GAME_SCENE_READY NATIVE_0x2BA240376BEA9F2D
#define GAME_SCENE_START NATIVE_0xA3B96F8F322C9361
#define GAME_SCENE_LOAD NATIVE_0x4097FE9742C2CC15
#define GAME_SCENE_STOP NATIVE_0x1B6C104179335083
#define GAME_ENTITY_SET_POSITION NATIVE_0xA3DF0FC3F6E71CA9
#define GAME_VEHICLE_RESET_MOTION NATIVE_0xFE1F80AD8D9CCCDA
#define GAME_COLLISION_READY NATIVE_0xEC63BA54940423B9
#define GAME_REQUEST_STREAMING NATIVE_0xAF2E76B07C5728E9
#define GAME_BLIP_SPRITE_DRAW NATIVE_0x9F47B86CD5A28148

/* ---- menu UI control page (this menu's own state) ----------------- */

#define UI_EXT_POINTER_ADDRESS UINT64_C(0x9200000800)     /* -> 64 KiB scratch allocation */
#define UI_EXTERNAL_STATUS_ADDRESS UINT64_C(0x9200000810) /* pad hook status words */
#define UI_CONTROL_BASE UINT64_C(0x9200001000)
#define UI_GENERATION_ADDRESS UINT64_C(0x9200001008)
#define UI_ROOT_ADDRESS UINT64_C(0x9200001038)
#define UI_SCRATCH_ADDRESS UINT64_C(0x92000010a8)
#define UI_ANIM_TEXT_ADDRESS UINT64_C(0x9200001128) /* footer text object */
#define UI_TEXT_FIELDS_ADDRESS UINT64_C(0x9200001168)
#define UI_SLIDER_HIGHLIGHT_ADDRESS UINT64_C(0x92000014c8)
#define UI_SELECTED_ADDRESS UINT64_C(0x92000014f8)
#define UI_POSITION_TEXT_ADDRESS UINT64_C(0x9200001590)
#define UI_VALUE_FIELDS_ADDRESS UINT64_C(0x9200001620)
#define UI_SLIDER_BACKGROUND_ADDRESS UINT64_C(0x9200001980)
#define UI_SLIDER_BAR_ADDRESS UINT64_C(0x9200001b60)
#define UI_WIDGET_SLOTS_ADDRESS UINT64_C(0x9200001d40)
#define UI_SEPARATOR_ADDRESS UINT64_C(0x9200001e78)
#define UI_PREVIEW_HEADER_ADDRESS UINT64_C(0x9200002180)
#define UI_PREVIEW_TITLE_ADDRESS UINT64_C(0x92000021b0)
#define UI_PREVIEW_BODY_ADDRESS UINT64_C(0x92000021e0)
#define UI_PREVIEW_FOOTER_ADDRESS UINT64_C(0x9200002210)
#define UI_PREVIEW_DETAIL_ADDRESS UINT64_C(0x9200002240)
#define UI_SLIDER_FILL_ADDRESS UINT64_C(0x92000022a0)
#define UI_SLIDER_KNOB_ADDRESS UINT64_C(0x9200002480)
#define UI_SLIDER_KNOB_INNER_ADDRESS UINT64_C(0x9200002660)
#define UI_SCROLL_BAR_ADDRESS UINT64_C(0x9200002870)

/* ---- No clothing (VI-Patch "No clothing" v1.1) --------------------- */

/* The lock object every PLAYER_PED_ID-style handler loads into rdi, and the
 * generic acquire/release pair that operates on it. */
#define GAME_SCRIPT_LOCK UINT64_C(0x0eab6f10)
#define GAME_LOCK UINT64_C(0x00401050)   /* (void *lock_object) acquire */
#define GAME_UNLOCK UINT64_C(0x00401000) /* (void *lock_object) release */

/* Pad state array: four 0x5c0-byte pads, +0x30 held bits, +0x34 latched
 * (already consumed) bits.  D-pad Down = 0x4000, R3 = 0x0400. */
#define GAME_PAD_STATE UINT64_C(0x0e463630)
#define GAME_PAD_STRIDE 0x5c0u

/* Streaming asset registry: 64-bit asset name -> 22-bit streaming slot, and
 * the request builder that appends a typed dependency to it. */
#define GAME_ASSET_LOOKUP UINT64_C(0x031509d0)
#define GAME_ASSET_REQUEST UINT64_C(0x01d08520)

/* Appearance requests: the 0x80-byte slot table (GAME_APPEARANCE_SLOTS) with
 * its entry count four bytes before the table, its lock, and the engine bodies
 * behind the appearance natives.  (GAME_APPEARANCE_COUNT/ITEMS are per-slot
 * fields at +0x4c/+0x50, not this count.) */
#define GAME_APPEARANCE_LOCK UINT64_C(0x0b4f8b50)
#define GAME_APPEARANCE_SLOT_COUNT UINT64_C(0x0b50656c)
#define GAME_APPEARANCE_ALLOC UINT64_C(0x02da9870)    /* (&handle, &shared, kind) */
#define GAME_APPEARANCE_FILL UINT64_C(0x02dac4b0)     /* (ped, handle, mode) 0 = body only, 2 = full outfit */
#define GAME_APPEARANCE_SET_ITEM UINT64_C(0x060349e0) /* (&{item, variant}, handle, 0, 0) */
#define GAME_APPEARANCE_FREE UINT64_C(0x02dabd90)
#define GAME_APPEARANCE_APPLY UINT64_C(0x06048470) /* (handle, 1, two callback contexts, four callbacks, noops) */
#define GAME_REQUEST_BUSY UINT64_C(0x03b764f0)     /* (token, type) -> resource still loading */
#define GAME_APPEARANCE_CB_PED UINT64_C(0x080b09d0)    /* load callback reading the ped handle */
#define GAME_APPEARANCE_CB_COPY8 UINT64_C(0x049ec6e0)  /* copy an eight-byte handle */
#define GAME_APPEARANCE_CB_NOOP UINT64_C(0x004012d0)   /* empty callback */
#define GAME_APPEARANCE_CB_COMMIT UINT64_C(0x080af3b0) /* submit the applied request */
#define GAME_APPEARANCE_CB_COPY4 UINT64_C(0x00896e40)  /* copy a four-byte handle */
#define GAME_HASH_LOOKUP UINT64_C(0x03c0a220)          /* (table, hash) -> entry */
#define GAME_MANDY_OUTFIT UINT64_C(0x0e95fb70)         /* table pointer for outfit 0x8241e9c0 */

/* ---- data constants (hashes, not addresses) ----------------------- */

#define GAME_WARDROBE_BASE_VARIANT UINT64_C(0x44e21c90) /* "base" variant hash */
#define GAME_CPED_TYPE_HASH UINT64_C(0x94821659)        /* joaat("CPed") for the ped vtable test */
#define GAME_MANDY_MODEL_HASH UINT64_C(0xd7c0cdff)      /* cs_mandy model hash */
#define GAME_MANDY_CHARACTER_ID UINT64_C(0x95460bfdb3907738) /* cs_mandy 64-bit asset name */
#define GAME_MANDY_STREAM_HASH UINT64_C(0xefe7506b)     /* appearance entry added to the stream request */
#define GAME_MANDY_OUTFIT_HASH UINT64_C(0x8241e9c0)     /* Mandy's default outfit item */
#define GAME_NC_BODY_ITEM UINT64_C(0xde172cc1)          /* body drawable used by the strip path */

/* ---- preview sprite dictionary ------------------------------------ */

#define UI_PREVIEW_BLIP_DICTIONARY UINT64_C(0x6d1cc0f2d54799bb)

#endif
