#include "noclothing.h"
#include "globals.h"
#include "offsets.h"
#include "runtime.h"

/*
 * "No clothing" — VI-Patch v1.1 by ZiZc3, rebuilt from its three eboot code
 * caves:
 *
 *   0x9369380  stream cs_mandy's appearance so she can wear the strip result
 *   0x9369580  strip helper (0x936958a), Mandy outfit helper (0x9369630) and
 *              the "Mandy outfit loaded" probe (0x93696b5)
 *   0x9369800  the PLAYER_PED_ID lock hook: pad combo, ped lookup,
 *              appearance-slot scan and the clothes on/off toggle
 *
 * The caves keep no state of their own: the only marker is the appearance slot
 * type byte at +0x60, tagged 0x80|pedIndex while a backup outfit is parked in
 * that slot.  That is reproduced here, so there is no scratch memory to move
 * into the menu image; g_ncReq only carries the menu row request across from
 * the pad hook to the script thread.
 *
 * Parts of the cave that are dead in the shipped patch (its mode word r15d is
 * always 0, so both `cmp r15d,1` / `cmp r15d,2` early exits never run) are
 * omitted; see notes/noclothing.md.
 */

#define NC_SLOT_STRIDE 0x80
#define NC_SLOT_TAG 0x60        /* request type byte: 0x80|index while a backup is parked */
#define NC_SLOT_GENERATION 0x78 /* 16-bit request generation, compared against handle>>16 */
#define NC_SLOT_USED 0x7a       /* 1 while the slot is in use */
#define NC_SLOT_CLAIMED 0x7b    /* set by the claim step before the request is applied */
#define NC_SLOT_LOCKED 0x7c     /* must be 0 for the claim to succeed */
#define NC_SLOT_APPLIED 0x7d    /* set once the request has been applied */

#define NC_TAG_BIT 0x80
#define NC_PAD_BITS 0x4400 /* D-pad Down (0x4000) + R3 (0x0400) */
#define NC_PAD_HELD 0x30
#define NC_PAD_LATCH 0x34

#define NC_SOUND_OK 0x5e1d47a4
#define NC_SOUND_DENIED 0xc9206cac

typedef bool (*NcPedVtableTest)(void* ped, uint32_t type_hash);
typedef void (*NcLock)(void* object);

/* 0x31509d0: (64-bit asset name, uint32_t *streaming id, any-owner flag) -> stream handle, 0 when unknown. */
typedef uint64_t (*NcAssetLookup)(uint64_t asset, uint32_t* streaming_id, uint32_t any_owner);
/* 0x1d08520: append a typed streamed dependency to the request slot pair. */
typedef void (*NcAssetRequest)(const void* slot_a, const uint32_t* streaming_id, const void* slot_b, uint32_t hash,
                               uint32_t type, uint32_t flag6, uint32_t flag7, void* result);

/* 0x2da9870 / 0x2dac4b0 / 0x60349e0 / 0x2dabd90: appearance request lifecycle. */
typedef void (*NcAppearanceAlloc)(uint32_t* handle, uint8_t* shared, int32_t kind);
typedef bool (*NcAppearanceFill)(void* ped, uint32_t handle, int32_t mode);
typedef bool (*NcAppearanceSetItem)(const uint32_t* item_variant, uint32_t handle, int32_t arg2, int32_t arg3);
typedef void (*NcAppearanceFree)(uint32_t handle);

/* 0x6048470: finalize/apply with the patch's load-callback template. */
/* Callback object passed BY VALUE to the apply routine (32 bytes, so the SysV ABI puts it on the stack).
   The cave (0x9369b03-0x9369b66) builds two of them at [rsp]..[rsp+0x38]; rdx..r9 are not arguments. */
typedef struct NcClosure {
	const void* context;
	uintptr_t invoke, copy, destroy;
} NcClosure;
_Static_assert(sizeof(NcClosure) == 32, "callback object size");

typedef bool (*NcAppearanceApply)(uint32_t handle, int32_t mode, NcClosure on_load, NcClosure on_done);

typedef bool (*NcRequestBusy)(uint64_t token, uint32_t type);
typedef uint8_t* (*NcHashLookup)(void* table, uint32_t hash);

/* 0x9369380 scratch layout: the cave zeroes 0x40 bytes and passes three
 * zero-initialised handles plus this output block to the request builder. */
typedef struct NcAssetSlots {
	uint64_t slot_a;  /* +0x00 */
	uint64_t slot_b;  /* +0x08 */
	uint64_t reserved;
	uint32_t streaming_id; /* +0x18 written by the asset lookup */
	uint32_t pad_1c;
	uint64_t result;  /* +0x20 out block */
	uint64_t tail[3];
} NcAssetSlots;
_Static_assert(sizeof(NcAssetSlots) == 0x40, "asset staging area size");

/* The nine clothing slots the patch forces back to the "base" variant. */
static const uint32_t noclothing_slots[9] = {
    0x4f8b73eb, 0xec487e52, 0x7733f39e, 0x8ee41e40, 0x0a2d00a2, 0x72c83830, 0xf2399373, 0x4ede6da6, 0x5821a41a,
};

static inline void nc_lock(void)
{
	((NcLock)(uintptr_t)GAME_LOCK)((void*)(uintptr_t)GAME_APPEARANCE_LOCK);
}

static inline void nc_unlock(void)
{
	((NcLock)(uintptr_t)GAME_UNLOCK)((void*)(uintptr_t)GAME_APPEARANCE_LOCK);
}

// 0x936960e: set one clothing item on a request; variant is the high dword.
static bool nc_set_item(uint32_t item, uint32_t variant, uint32_t request)
{
	uint32_t pair[2] = {item, variant};
	return ((NcAppearanceSetItem)(uintptr_t)GAME_APPEARANCE_SET_ITEM)(pair, request, 0, 0);
}

// 0x9369380
static void nc_mandy_stream(void)
{
	NcAssetSlots slots = {0};
	if (!((NcAssetLookup)(uintptr_t)GAME_ASSET_LOOKUP)(GAME_MANDY_CHARACTER_ID, &slots.streaming_id, 0)) return;
	((NcLock)(uintptr_t)GAME_LOCK)((void*)(uintptr_t)GAME_SCRIPT_LOCK);
	((NcAssetRequest)(uintptr_t)GAME_ASSET_REQUEST)(&slots.slot_a, &slots.streaming_id, &slots.slot_b,
	                                                (uint32_t)GAME_MANDY_STREAM_HASH, 6, 1, 1, &slots.result);
	((NcLock)(uintptr_t)GAME_UNLOCK)((void*)(uintptr_t)GAME_SCRIPT_LOCK);
}

// 0x93696b5: 1 when cs_mandy's 0x8241e9c0 outfit is streamed and available.
static bool nc_mandy_ready(void)
{
	nc_mandy_stream();
	nc_lock();
	void* table = *(void* const*)(uintptr_t)GAME_MANDY_OUTFIT;
	uint8_t* entry = table ? ((NcHashLookup)(uintptr_t)GAME_HASH_LOOKUP)(table, (uint32_t)GAME_MANDY_OUTFIT_HASH) : 0;
	bool ready = entry && *(uint32_t*)(entry + 0x3c) != 0;
	nc_unlock();
	return ready;
}

// 0x9369a7f: claim a slot and mark it ready; fails on a stale or busy request.
static bool nc_slot_claim(uint32_t handle)
{
	uint8_t* base = (uint8_t*)(uintptr_t)GAME_APPEARANCE_SLOTS;
	uint32_t index = (uint16_t)handle;
	bool claimed = false;
	nc_lock();
	if (index < *(uint32_t*)(uintptr_t)GAME_APPEARANCE_SLOT_COUNT) {
		uint8_t* slot = base + (size_t)index * NC_SLOT_STRIDE;
		if (*(uint16_t*)(slot + NC_SLOT_GENERATION) == (uint16_t)(handle >> 16) && !slot[NC_SLOT_LOCKED]) {
			bool busy = *(uint32_t*)slot &&
			            ((NcRequestBusy)(uintptr_t)GAME_REQUEST_BUSY)(*(uint64_t*)slot, *(uint32_t*)(slot + 8));
			if (!busy) {
				slot[NC_SLOT_CLAIMED] = 1;
				claimed = true;
			}
		}
	}
	nc_unlock();
	return claimed;
}

// 0x9369afc: finalize the request with the patch's eight-argument callback template.
static void nc_apply(uint32_t handle, uint32_t ped_handle)
{
	/* cave [rsp+0x48]: {ped handle, request, request}; the second callback's context is the third word */
	uint32_t block[3] = {ped_handle, handle, handle};
	NcClosure on_load = {block, GAME_APPEARANCE_CB_PED, GAME_APPEARANCE_CB_COPY8, GAME_APPEARANCE_CB_NOOP};
	NcClosure on_done = {&block[2], GAME_APPEARANCE_CB_COMMIT, GAME_APPEARANCE_CB_COPY4, GAME_APPEARANCE_CB_NOOP};
	((NcAppearanceApply)(uintptr_t)GAME_APPEARANCE_APPLY)(handle, 1, on_load, on_done);
}

// 0x936958a: body item plus the nine clothing slots forced to the "base" variant.
static void nc_strip(uint32_t request)
{
	nc_set_item((uint32_t)GAME_NC_BODY_ITEM, 0, request);
	for (unsigned i = 0; i < 9; ++i) nc_set_item(noclothing_slots[i], (uint32_t)GAME_WARDROBE_BASE_VARIANT, request);
}

static uint32_t nc_alloc(uint8_t* shared)
{
	uint32_t handle = UINT16_MAX;
	((NcAppearanceAlloc)(uintptr_t)GAME_APPEARANCE_ALLOC)(&handle, shared, 2);
	return handle;
}

static inline void nc_free(uint32_t handle)
{
	((NcAppearanceFree)(uintptr_t)GAME_APPEARANCE_FREE)(handle);
}

// 0x9369630: build a body-only request carrying 0x8241e9c0 and apply it (Mandy's own outfit).
// The patch ignores the result; the boolean is only used to pick the menu sound.
static bool nc_mandy_outfit(void* ped, uint32_t ped_handle)
{
	uint8_t shared = 0;
	uint32_t request = nc_alloc(&shared);
	if ((uint16_t)request == UINT16_MAX) return false;
	if (!nc_slot_claim(request) || !((NcAppearanceFill)(uintptr_t)GAME_APPEARANCE_FILL)(ped, request, 0) ||
	    !nc_set_item((uint32_t)GAME_MANDY_OUTFIT_HASH, 0, request)) {
		if (!shared) nc_free(request);
		return false;
	}
	nc_apply(request, ped_handle);
	return true;
}

// 0x936980e: the patch's own hotkey — hold D-pad Down, press R3 (any of the four pads).
/* Leonida Duo M9l: with a second player signed in, the D-pad Down + R3 shortcut is off (either pad could hit it by
 * accident, and it stripped Lucia); the menu row still works. Every toggle is written to the duo log. */
extern int duo_two_players(void);
extern void duo_log_text(const char* text);
static bool nc_pad_combo(void)
{
	uint8_t* pad = (uint8_t*)(uintptr_t)GAME_PAD_STATE;
	for (int index = 0; index < 4; ++index, pad += GAME_PAD_STRIDE) {
		volatile uint32_t* held = (volatile uint32_t*)(pad + NC_PAD_HELD);
		volatile uint32_t* latch = (volatile uint32_t*)(pad + NC_PAD_LATCH);
		if ((*held & NC_PAD_BITS) == NC_PAD_BITS && (*latch & NC_PAD_BITS) != NC_PAD_BITS) {
			*latch |= NC_PAD_BITS;
			if (duo_two_players()) {
				duo_log_text(index == 0 ? "No clothing shortcut (D-pad down + R3) on pad 0 ignored: two players"
				                    : "No clothing shortcut (D-pad down + R3) on another pad ignored: two players");
				return false;
			}
			duo_log_text("No clothing toggled by the D-pad down + R3 shortcut");
			return true;
		}
	}
	return false;
}

// 0x9369892: (ped - pool storage) / itemSize, 17-bit index, handle from the pool's reference word.
static bool nc_ped_handle(void* ped, uint32_t* handle, uint32_t* tag)
{
	const uint8_t* pool = *(const uint8_t* const*)(uintptr_t)GAME_PED_POOL;
	if (!pool) return false;
	uint32_t item_size = *(const uint32_t*)(pool + 8);
	if (!item_size) return false;
	uintptr_t index = ((uintptr_t)ped - *(const uintptr_t*)pool) / item_size;
	index &= 0x1ffff;
	const uint32_t* refs = *(const uint32_t* const*)(pool + 0x20);
	if (!refs) return false;
	*handle = (refs[index] & 0xfffe0000u) | (uint32_t)index;
	*tag = ((uint32_t)index & 0x7f) | NC_TAG_BIT;
	return true;
}

// 0x9369907: first in-use, unapplied slot tagged with bit 0x80; its handle is (generation << 16) | index.
static uint32_t nc_slot_find(uint8_t** found)
{
	uint8_t* base = (uint8_t*)(uintptr_t)GAME_APPEARANCE_SLOTS;
	uint32_t handle = UINT32_MAX;
	nc_lock();
	uint32_t count = *(const uint32_t*)(uintptr_t)GAME_APPEARANCE_SLOT_COUNT;
	for (uint32_t index = 0; index < count; ++index) {
		uint8_t* slot = base + (size_t)index * NC_SLOT_STRIDE;
		if (slot[NC_SLOT_USED] == 1 && !slot[NC_SLOT_APPLIED] && (slot[NC_SLOT_TAG] & NC_TAG_BIT)) {
			handle = ((uint32_t)*(const uint16_t*)(slot + NC_SLOT_GENERATION) << 16) | index;
			*found = slot;
			break;
		}
	}
	nc_unlock();
	return handle;
}

// 0x9369853: the toggle body.  The cave runs it under the native-handler lock object (0xEAB6F10),
// which is recursive (0x6048470 takes it again while the cave still holds it).
static bool nc_toggle_body(void)
{
	void* ped = *(void* const*)(uintptr_t)GAME_LOCAL_PED_POINTER;
	if (!ped) return false;
	void** vtable = *(void***)ped;
	if (!((NcPedVtableTest)(uintptr_t)vtable[2])(ped, (uint32_t)GAME_CPED_TYPE_HASH)) return false;

	uint32_t handle, tag;
	if (!nc_ped_handle(ped, &handle, &tag)) return false;

	const uint8_t* archetype = *(const uint8_t* const*)((const uint8_t*)ped + 0x20);
	bool mandy = archetype && *(const uint32_t*)(archetype + 0x21c) == (uint32_t)GAME_MANDY_MODEL_HASH;
	if (mandy && !nc_mandy_ready()) return false;

	uint8_t* slot = 0;
	uint32_t found = nc_slot_find(&slot);
	if (found != UINT32_MAX) {
		if (slot[NC_SLOT_TAG] != tag) {
			/* A stale tag from another ped: drop the parked request, change nothing. */
			slot[NC_SLOT_TAG] = 2;
			nc_free(found);
			return false;
		}
		slot[NC_SLOT_TAG] = 2;
		if (mandy) {
			bool changed = nc_mandy_outfit(ped, handle);
			nc_free(found);
			return changed;
		}
		nc_slot_claim(found);
		nc_apply(found, handle);
		return true;
	}

	/* No parked request: save the current outfit in a tagged slot, then strip a fresh request. */
	uint8_t backup_shared = 0;
	uint32_t backup = nc_alloc(&backup_shared);
	if ((uint16_t)backup == UINT16_MAX) return false;
	if (!nc_slot_claim(backup) || !((NcAppearanceFill)(uintptr_t)GAME_APPEARANCE_FILL)(ped, backup, 2)) {
		if (!backup_shared) nc_free(backup);
		return false;
	}
	((uint8_t*)(uintptr_t)GAME_APPEARANCE_SLOTS)[(size_t)(uint16_t)backup * NC_SLOT_STRIDE + NC_SLOT_TAG] = (uint8_t)tag;

	uint8_t strip_shared = 0;
	uint32_t stripped = nc_alloc(&strip_shared);
	if ((uint16_t)stripped == UINT16_MAX) return false;
	if (!nc_slot_claim(stripped) || !((NcAppearanceFill)(uintptr_t)GAME_APPEARANCE_FILL)(ped, stripped, 0)) {
		if (!strip_shared) nc_free(stripped);
		return false;
	}
	if (mandy) nc_strip(stripped);
	nc_apply(stripped, handle);
	return true;
}

// 0x9369853 entry: the cave locks the handler's lock object before touching anything.
bool noclothing_toggle(void)
{
	((NcLock)(uintptr_t)GAME_LOCK)((void*)(uintptr_t)GAME_SCRIPT_LOCK);
	bool changed = nc_toggle_body();
	((NcLock)(uintptr_t)GAME_UNLOCK)((void*)(uintptr_t)GAME_SCRIPT_LOCK);
	return changed;
}

// 0x9369800 (the hook's work, moved to the menu's script-thread tick)
void noclothing_tick(void)
{
	if (g_ncReq) {
		g_ncReq = 0;
		duo_log_text("No clothing toggled from the menu row");
		sound_hash(noclothing_toggle() ? NC_SOUND_OK : NC_SOUND_DENIED);
		return;
	}
	if (g_open) return;
	((NcLock)(uintptr_t)GAME_LOCK)((void*)(uintptr_t)GAME_SCRIPT_LOCK);
	if (nc_pad_combo()) (void)noclothing_toggle();
	((NcLock)(uintptr_t)GAME_UNLOCK)((void*)(uintptr_t)GAME_SCRIPT_LOCK);
}
