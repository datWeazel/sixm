#ifndef LEONIDA_GLOBALS_H
#define LEONIDA_GLOBALS_H
#include "types.h"
#include "offsets.h"

typedef struct DebugEvent {
	uint32_t frame;
	uint8_t kind, acquire_index;
	uint16_t detail;
	uint32_t elapsed;
} DebugEvent;
_Static_assert(sizeof(DebugEvent) == 12, "debug event size");
typedef struct LabelEntry {
	uint32_t hash;
	int32_t ready;
	char text[48];
} LabelEntry;
typedef struct WarpState {
	int32_t active;
	uint32_t reserved_04;
	uint64_t vehicle_id[2];
	float x, y, z;
	uint32_t reserved_24;
	uintptr_t vehicle;
	int32_t seat, attempts;
} WarpState;
_Static_assert(sizeof(WarpState) == 56, "warp state size");
_Static_assert(sizeof(LabelEntry) == 56, "label cache entry size");
typedef struct WardrobeVariantRow {
	uint32_t item_hash;
	uint32_t variants[8];
	uint32_t count;
} WardrobeVariantRow;
_Static_assert(sizeof(WardrobeVariantRow) == 40, "wardrobe variant row size");
typedef struct ModelState {
	int32_t state, retries, spawn, ticks;
	uint8_t request[16];        /* 0x10 appearance request token */
	uint8_t outfit_request[16]; /* 0x20 outfit appearance request */
	int32_t outfit_active, outfit_timeout;
	uint64_t model;
	uint8_t _pad_40[8];
	uint64_t saved_ped_id[2];
	uint64_t previous_ped_id[2]; /* the ped replaced by become(), restore target */
	uint64_t player_ped_id[2];
	float position[3];
	uint8_t _pad_84[4];
} ModelState;
_Static_assert(sizeof(ModelState) == 0x88, "model state size");
_Static_assert(offsetof(ModelState, outfit_active) == 0x30, "outfit counters");
_Static_assert(offsetof(ModelState, model) == 0x38, "model hash");
_Static_assert(offsetof(ModelState, position) == 0x78, "model position");
typedef struct ModelResult {
	void* entity;
	uint64_t entity_id[2];
} ModelResult;
_Static_assert(sizeof(ModelResult) == 0x18, "model result size");
typedef struct PreviewRow {
	int32_t index;        /* pool index of the tracked record, -1 when free */
	uint32_t identifier;  /* record identifier (record+0x100) */
	uint8_t flags[3];     /* record+0xf0..0xf2 */
	uint8_t _pad_0b;
	float x, y, z;        /* entity position (offset applied) */
	uint32_t model;       /* entity model hash (entity+0x20->0x68) */
	uint32_t _pad_1c;
	uintptr_t entity;     /* live vehicle entity, 0 when gone */
} PreviewRow;
_Static_assert(sizeof(PreviewRow) == 0x28, "preview row size");
typedef struct PreviewState {
	uint64_t magic;
	int32_t count;
	uint32_t _pad_0c;
	PreviewRow rows[16];
	char names[16][0x28];
	int32_t identifiers[16];
} PreviewState;
_Static_assert(sizeof(PreviewState) == 0x550, "preview state size");
_Static_assert(offsetof(PreviewState, names) == 0x290, "preview name cache");
_Static_assert(offsetof(PreviewState, identifiers) == 0x510, "preview identifiers");
/* Original compiler split g_tp.0, .1, .3 through .14. */
typedef struct TeleportState {
	uint8_t active, reserved_01[3], phase, reserved_05[3];
	int32_t collision_ready_frames, phase_frames, scene_handle;
	float target_x, target_y, heading, probe_z, stream_z;
	float fallback_x, fallback_y, fallback_z, ground_z;
} TeleportState;
_Static_assert(offsetof(TeleportState, collision_ready_frames) == 8, "split teleport counters");
_Static_assert(offsetof(TeleportState, fallback_x) == 0x28, "split teleport position");
extern TeleportState g_tp;
/* Original compiler split g_tpSaved.0/.1/.2 and g_espOrgXY.0/.1. */
extern float g_tpSaved[3];
extern float g_espOrgXY[2];
extern int32_t g_wxHold;
extern char g_tmConsole[48];
extern int32_t g_vsIdx;
extern int32_t g_vsDist;
extern int32_t g_vsReplace;
extern int32_t g_vsInside;
extern int32_t g_rgbR;
extern int32_t g_vcStyle;
extern int32_t g_espDist;
extern int32_t g_espLead;
extern int32_t g_espAnchor;
extern int32_t g_espOrg;
extern int32_t g_espVisible;
extern int32_t g_espLines;
extern int32_t g_espBox;
extern int32_t g_espColBox;
extern int32_t g_espBones;
extern int32_t g_espHead;
extern int32_t g_espPx;
extern int32_t g_iconsOn;
extern int32_t g_animOn;
extern int32_t g_font[3];
extern int32_t g_soundCount;
extern int32_t g_pv[7];
extern int32_t g_blipCount;
extern int32_t g_imgDictCount;
extern int32_t g_animCount;
extern int32_t g_dbgX;
extern int32_t g_dbgW;
extern int32_t g_dbgY;
extern int32_t g_dbgThrW;
extern int32_t g_dbgThrR;
extern ControlBlock* g_args;
extern int32_t g_scriptFrame;
extern int32_t g_frame;
extern int32_t g_reqUi;
extern uint64_t g_reqTxd;
extern uintptr_t g_acq_orig;
extern int32_t g_acqFrame;
extern int32_t g_acqIdx;
extern uintptr_t g_orig;
extern uintptr_t g_fnGettimeofday;
extern uintptr_t g_fnUtcToLocal;
extern uintptr_t g_vsReq;
extern uint8_t g_hookLog[64];
extern int32_t g_hookPos;
extern int32_t g_dbgOn;
extern int32_t g_evtPos;
extern DebugEvent g_evt[256];
extern uint64_t g_padTsc;
extern int32_t g_ui_active;
extern int32_t g_open;
extern uint32_t g_sndQueue[4];
extern uint32_t g_sndDue[4];
extern WarpState g_warp;
extern int32_t g_noShuffle;
extern int32_t g_tpReq;
extern bool g_tpHasSaved;
extern int32_t g_tpSeat;
extern int32_t g_tpPlace;
extern volatile int32_t g_mdlReq;
extern ModelState g_mdl;
extern int32_t g_mdlIdx;
extern ModelResult g_mdlRes;
extern int32_t g_ofReq;
extern int32_t g_wdReq;
extern int32_t g_wdVar;
extern int32_t g_wvScan;
extern int32_t g_rev;
extern int32_t g_page;
extern int32_t g_wvN;
extern int32_t g_wvVal[24];
extern int32_t g_wvCur[24];
extern WardrobeVariantRow g_wv[24];
extern char g_wvText[3840];
extern const char* g_wvOpts[192];
extern char g_wvName[2304];
extern int32_t g_bsScan;
extern int32_t g_bsVal[39];
extern int32_t g_bsCur[39];
extern int32_t g_bsN[39];
extern uint32_t g_bsItems[1248];
extern const char* g_bsName[39];
extern LabelEntry g_lbl[64];
extern int32_t g_lblNew;
#define PREVIEW_STATE_MAGIC UINT64_C(0x3156504858464700)
extern PreviewState g_pvLocal;
/* Preview storage is the scratch allocation at +0x5000, or the local fallback.
   The original emitted a private copy at every call site, so this lives in the
   header and is never an out-of-line symbol. */
static inline __attribute__((always_inline)) PreviewState* preview_state(void)
{
	uintptr_t ext = *(volatile const uintptr_t*)(uintptr_t)UI_EXT_POINTER_ADDRESS;
	return ext ? (PreviewState*)(ext + 0x5000) : &g_pvLocal;
}

static inline __attribute__((always_inline)) PreviewState* preview_get(void)
{
	PreviewState* state = preview_state();
	if (state->magic != PREVIEW_STATE_MAGIC) {
		uint8_t* bytes = (uint8_t*)state;
		for (unsigned i = 0; i < sizeof *state; ++i) bytes[i] = 0;
		state->magic = PREVIEW_STATE_MAGIC;
	}
	return state;
}
extern int32_t g_ncReq;
extern int32_t g_visVignette;
extern int32_t g_visDarkEdges;
extern int32_t g_visDof;
extern int32_t g_visLensFlare;
extern int32_t g_nfReq;
extern int32_t g_wFlood;
extern int32_t g_wLook;
extern int32_t g_wWave;
extern int32_t g_wxReq;
extern int32_t g_wxWind;
extern int32_t g_wxClouds;
extern int32_t g_fxReq;
extern int32_t g_tmReq;
extern int32_t g_tmSync;
extern int32_t g_tmH;
extern int32_t g_tmM;
extern int32_t g_tmFreeze;
extern int32_t g_vsDelete;
extern uint64_t g_vsOld[2];
extern uint64_t g_vsLast[2];
extern int32_t g_rgbReq;
extern int32_t g_rgbZone;
extern int32_t g_rgbG;
extern int32_t g_rgbB;
extern int32_t g_vcReq;
extern int32_t g_vcCat;
extern int32_t g_vcScan;
extern int32_t g_vcRowN;
extern int32_t g_vcN;
extern uint64_t g_wdItems[2560];
extern uint8_t g_vcRows[111];
extern int32_t g_vWash;
extern int32_t g_vDirt;
extern int32_t g_vGod;
extern int32_t g_vTyres;
extern int32_t g_espOn;
extern int32_t g_espAnimals;
extern int32_t g_espDead;
extern int32_t g_espLeft;
extern int32_t g_espColLine;
extern int32_t g_espColBone;
extern float g_espDepth;
extern int32_t g_valRev;
extern int32_t g_scrollRev;
extern int32_t g_sel;
extern int32_t g_first;
extern int32_t g_imgDict;
extern int32_t g_placeCat;
extern int32_t g_secretCat;
extern int32_t g_modelCat;
extern int32_t g_ofCount;
extern int32_t g_wdN[3];
extern int32_t g_wdSex;
extern int32_t g_wdGroupN;
extern int32_t g_fxList;
extern int32_t g_vehClass;
extern int32_t g_vcGroup;
extern int32_t g_wdGroup;
extern int32_t g_wdCat;
extern int32_t g_fontTarget;
extern bool g_lblQuiet;
extern int32_t g_lblNext;
extern void* g_ofItems;
extern int32_t g_wdGroupFirst;
extern int32_t g_wdFirst[3];
extern int32_t g_pvShown;
extern int32_t g_blipSorted;
extern uint16_t g_blipOrder[1609];
extern const char* g_sepLbl[48];
extern float g_sepW[48];
extern uint32_t g_dbgSig[2];
extern int32_t g_handle0;
extern int32_t g_fakeFrames;
extern int32_t g_fakePad;
extern int32_t g_prevBack;
extern int32_t g_prevOk;
extern int32_t g_prevCombo;
extern int32_t g_depth;
extern int32_t g_stackPage[8];
extern int32_t g_stackSel[8];
extern int32_t g_navHeld;
extern int32_t g_navFrames;
extern int32_t g_lrHeld;
extern int32_t g_lrFrames;

#endif
