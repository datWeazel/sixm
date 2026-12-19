#include "pad.h"
extern volatile int32_t g_duoReq;
volatile int32_t g_duoMdl, g_duoPick, g_duoWear;
volatile int32_t g_duoStory = 1;
volatile int32_t g_duoSwapReq, g_padSwap, g_swapHandle;
volatile int32_t g_duoAutoSwap = 1; /* M12c */
volatile int32_t g_ldpOn = 1;
volatile int32_t g_ldpAsP2;
volatile int32_t g_supReq; /* M12j */
volatile int32_t g_ctlSwap = 0; /* M12k: the network player 1 (Parsec) plays Lucia when connected. M15b28: off by default: in net
                                  * play a test tool's packet on UDP 9300 handed Lucia to an idle network pad; the menu still turns it on */
int duo_ldp_p1(uint32_t* w);
#define LDP_DS 0x7ffe0102 /* M12g: menu: the network controller is player 2 */
int duo_ldp_p2(uint32_t* w);
#define LDP_VH 0x7ffe0100 /* M12: player 1's controller over the network when packets arrive */
void duo_ldp(int src, uint32_t* pad); /* M11: swap who is the real player; while swapped the game reads player 2's pad as its own */ /* M10: player 2 = the real story Jason / Lucia (falls back to a copy) */ /* M9k: player 2's controller vibration */ /* M9j: g_duoWear = Outfit Changer / Wardrobe dress player 2 */ /* M7b: player 2's model (kModels index + 1), and "the next model pick is for player 2" */ /* Leonida Duo (duo.c) */
#include "globals.h"
#include "layout.h"
#include "items.h"
#include "runtime.h"
#include "scan.h"
#include "tables.h"
#include "offsets.h"

// 0x19be0
double num_of(uintptr_t object, const void* movie, uintptr_t name)
{
	union {
		uint64_t bits;
		double number;
		int32_t signed_value;
		uint32_t unsigned_value;
	} value;
	UiValue* v = UI_SCRATCH;
	*v = (UiValue){UINT64_MAX, UINT64_MAX, 0, 0, 0, 0, 0};
	uintptr_t root = *(const uintptr_t*)((const uint8_t*)movie + 0x20);
	if (!((UiMemberFn)(uintptr_t)GAME_UI_GET_MEMBER)((void*)object, root, (const char*)name, v, 0, 0)) return 0;
	value.bits = v->value;
	switch (v->type) {
	case 3: return (double)value.signed_value;
	case 4: return (double)value.unsigned_value;
	case 5: return value.number;
	default: return 0;
	}
}

// 0x19c60
int32_t page_items(int32_t page)
{
	int32_t n;
	switch (page) {
	case 9: return kImgDicts[g_imgDict].count;
	case 13: return kPlaceCats[g_placeCat].count;
	case 15: return kSecretCats[g_secretCat].count;
	case 18: return kModelCats[g_modelCat].count;
	case 20: n = g_ofCount; return n + (n == 0);
	case 23: n = g_wdN[g_wdSex]; return n + (n == 0);
	case 25: return g_wdGroupN;
	case 35: return (int32_t)kFxLists[g_fxList].count;
	case 39: return kVehClass[g_vehClass].count;
	case 41: return g_vcN ? g_vcN : 1;
	case 44: return 5;
	case 40:
	case 43: {
		uint32_t seen = 0;
		n = 0;
		for (int i = 0; i < g_vcRowN; ++i) {
			unsigned group = kVehCat[g_vcRows[i]].group;
			uint32_t bit = UINT32_C(1) << (group & 31);
			if (page == 43 ? g_vcGroup == (int)group : !(seen & bit)) {
				++n;
				seen |= bit;
			}
		}
		return page == 40 ? n + 1 : n + (n == 0);
	}
	default: return (int32_t)kPages[page].count;
	}
}

/* inlined into go, change @ 0x1e520-0x1eb3c */
static void pad_event(uint16_t detail)
{
	uint32_t index = (uint32_t)__atomic_fetch_add(&g_evtPos, 1, __ATOMIC_SEQ_CST) & 255;
	uint32_t frame = (uint32_t)g_frame;
	uint8_t acquire = g_acqFrame == g_frame ? (uint8_t)g_acqIdx : 0;
	uint32_t lo, hi;
	__asm__ volatile("rdtsc" : "=a"(lo), "=d"(hi));
	(void)hi;
	g_evt[index] = (DebugEvent){frame, 1, acquire, detail, lo - (uint32_t)g_padTsc};
}

// 0x1e520 (single out-of-line copy in the original; it is called from every pad path)
__attribute__((noinline)) void go(int32_t page, int32_t selection)
{
	int32_t old_page = g_page, old_first = g_first;
	int32_t visible = page_items(page);
	if (visible > 18) visible = 18;
	int32_t first = page == old_page ? old_first : 0;
	if (selection < first) first = selection;
	if (selection >= first + visible) first = selection - visible + 1;
	g_page = page;
	g_first = first;
	if (selection != g_sel) pad_event((uint16_t)selection);
	g_sel = selection;
	if (page != old_page)
		++g_rev;
	else if (first != old_first)
		++g_scrollRev;
}

// 0x1e650
void run_action(const MenuItem* item)
{
	switch (item->action) {
	case 1:
		g_font[g_fontTarget] = item->arg;
		++g_rev;
		sound_hash(0x5e1d47a4);
		return;
	case 2: {
		typedef void (*PlaySound)(uintptr_t, uint32_t, uint32_t, int, int, float);
		((PlaySound)(uintptr_t)GAME_PLAY_SOUND)(GAME_SOUND_MANAGER, GTA6_HUD_SOUNDS[item->arg], 0xc39b8368, 0, 0,
		                                        -100.0f);
		return;
	}
	case 4:
		g_pv[0] = 0;
		g_pv[1] = 1;
		g_pv[2] = 50;
		g_pv[3] = 25;
		g_pv[4] = 0;
		g_pv[5] = 1;
		g_pv[6] = 0;
		++g_rev;
		/* fall through */
	case 3: sound_hash(0x45021b6f); return;
	case 5: return;
	case 6:
	case 7:
	case 8:
	case 9:
	case 10:
	case 11:
	case 12: g_tpReq = item->action; return;
	case 13:
	case 14:
	case 15:
		g_tpPlace = item->arg;
		g_tpReq = item->action;
		return;
	case 16:
		if (g_duoPick) { /* M7b: this pick is player 2's model */
			g_duoPick = 0;
			g_duoMdl = item->arg + 1;
			g_duoReq = 2;
			return;
		}
		g_mdlIdx = item->arg;
		g_mdlReq = 2;
		return;
	case 17:
		if (g_ofItems && item->arg >= 0 && item->arg < g_ofCount)
			g_ofReq = *(const int32_t*)((const uint8_t*)g_ofItems + (uint32_t)(item->arg << 5));
		return;
	case 18: g_nfReq = item->arg; return;
	case 19: g_wdReq = (int32_t)g_wdItems[g_wdFirst[g_wdSex] + item->arg]; return;
	case 20: g_wxReq = (int32_t)kWeather[item->arg].hash; return;
	case 21: g_wxReq = 1; return;
	case 22: g_tmReq = item->arg; return;
	case 23: g_fxReq = (int32_t)kFxLists[g_fxList].rows[item->arg].hash; return;
	case 24: g_fxReq = 1; return;
	case 25: g_vsIdx = item->arg; return;
	case 26: g_vsDelete = 1; return;
	case 27: g_vWash = 1; return;
	case 28: g_vcReq = (int32_t)g_wdItems[item->arg]; return;
	case 29: g_rgbReq = 1; return;
	case 30: g_ncReq = 1; return;
	case 31: g_duoReq = 1; return;
	case 32: g_duoPick = 1; return; /* M7b: next Model Changer pick goes to player 2 */
	case 34: g_duoWear = !g_duoWear; return;
	case 35: return; /* M15b15: the vibration toggle (M9k) is gone: Duo never touches the pad's vibration or haptics */
	case 36: g_duoStory = !g_duoStory; return; /* M10 */
	case 37: g_duoSwapReq = 1; return; /* M11 */
	case 38: g_ldpOn = !g_ldpOn; return; /* M12 */
	case 39: g_duoAutoSwap = !g_duoAutoSwap; return; /* M12c */
	case 40: g_ldpAsP2 = !g_ldpAsP2; return; /* M12g */
	case 41: g_supReq = 1; return; /* M12j */
	case 42: g_ctlSwap = !g_ctlSwap; return; /* M12k */ /* M9j: clothes go to player 2 / back to player 1 */
	case 33: g_duoMdl = 0; g_duoReq = 2; return; /* M7b: player 2 back to Jason */ /* Leonida Duo: spawn / bring back / hide player 2 */
	default: sound_hash(0x45021b6f); return;
	}
}

// 0x1e970
void change(const MenuItem* item, int32_t direction)
{
	int32_t* value = item->value;
	int32_t result;
	if (item->type == 4) {
		result = (int32_t)((uint32_t)*value + (uint32_t)direction);
		if (result < 0)
			result = item->max;
		else if (result > item->max)
			result = 0;
	} else if (item->type == 3) {
		if ((direction < 0 && *value <= item->min) || (direction > 0 && *value >= item->max)) {
			sound_hash(0xc9206cac);
			return;
		}
		result = (int32_t)((uint32_t)*value + (uint32_t)item->step * (uint32_t)direction);
		if (result < item->min)
			result = item->min;
		else if (result >= item->max)
			result = item->max;
	} else if (item->type == 2)
		result = *value ^ 1;
	else
		return;
	*value = result;
	++g_valRev;
	pad_event(0x8000);
	sound_hash(0x5e1d47a4);
}

/* inlined into pad_hook @ 0x121d6-0x12261 (single call site, inlined in the original) */
static inline __attribute__((always_inline)) void pad_find_outfits(void)
{
	g_ofItems = 0;
	g_ofCount = 0;
	const uint8_t* table = *(const uint8_t* const*)(uintptr_t)GAME_OUTFIT_TABLE;
	const uint8_t* player = *(const uint8_t* const*)(uintptr_t)GAME_LOCAL_PED_POINTER;
	if (!table || !player) return;
	uint32_t count = *(const uint32_t*)table;
	const uint8_t* entries = *(const uint8_t* const*)(table + 8);
	if (!count || !entries) return;
	uint32_t hash = *(const uint32_t*)(*(const uint8_t* const*)(player + 0x20) + 0x68);
	uint32_t slot = hash;
	for (uint32_t left = count; left; --left, ++slot) {
		const uint8_t* entry = entries + (size_t)(slot & (count - 1)) * 24;
		uint32_t key = *(const uint32_t*)entry;
		if (!key) break;
		if (key == hash) {
			g_ofItems = *(void* const*)(entry + 16);
			if (g_ofItems) g_ofCount = *(const int32_t*)(entry + 12);
			break;
		}
	}
}

/* inlined into pad_hook @ 0x11da8-0x12383 (one call site, the original always inlined it) */
static inline __attribute__((always_inline)) void pad_enter(const MenuItem* item)
{
	int page = item->page, arg = item->arg;
	if (g_depth < 8) {
		g_stackPage[g_depth] = g_page;
		g_stackSel[g_depth] = g_sel;
		++g_depth;
	}
	switch (page) {
	case 2:
		g_fontTarget = arg;
		go(page, g_font[arg]);
		break;
	case 9:
		g_imgDict = arg;
		if ((UINT64_C(0x3fffffffe3cf01) >> (arg & 63)) & 1)
			g_reqTxd = (uint64_t)kImgDicts[arg].hash | (uint64_t)kImgDicts[arg].label_hash << 32;
		goto special;
	case 13: g_placeCat = arg; goto special;
	case 15: g_secretCat = arg; goto special;
	case 16: {
		pv_scan();
		goto special;
	}
	case 18: g_modelCat = arg; goto special;
	case 20: pad_find_outfits(); goto special;
	case 23:
		if (arg >= 16) {
			g_wdCat = arg - 16;
			wd_scan();
			arg = 2;
		}
		g_wdSex = arg;
		goto special;
	case 24: {
		g_wdCat = arg;
		wd_scan();
		goto special;
	}
	case 25:
		g_wdGroup = arg;
		g_wdGroupN = 0;
		g_wdGroupFirst = 0;
		for (int i = 0; i < 515; ++i) {
			if (((const uint8_t*)&kWdCats[i])[18] == arg) {
				if (!g_wdGroupN) g_wdGroupFirst = i;
				++g_wdGroupN;
			}
		}
		goto special;
	case 26:
		g_wvN = 0;
		g_wvScan = 1;
		goto special;
	case 27: g_bsScan = 1; goto special;
	case 35: g_fxList = arg; goto special;
	case 39: g_vehClass = arg; goto special;
	case 40:
		g_vcRowN = 0;
		g_vcScan = 2;
		goto special;
	case 41:
		if (arg < 1000) {
			g_vcCat = arg;
			g_vcStyle = -1;
		} else
			g_vcStyle = arg - 1000;
		g_vcN = 0;
		g_vcScan = 1;
		goto special;
	case 43: g_vcGroup = arg; goto special;
	case 44:
		g_vcCat = arg;
		goto special;
	special:
		go(page, 0);
		++g_rev;
		break;
	default: {
		int selection = -1, count = page_items(page);
		MenuItem candidate;
		char label[256];
		g_lblQuiet = true;
		for (int i = 0; i < count; ++i) {
			if (get_item(page, i, &candidate, label) && candidate.type != 5 && candidate.type != 6) {
				selection = i;
				break;
			}
		}
		g_lblQuiet = false;
		go(page, selection);
		break;
	}
	}
	++g_rev;
	sound_hash(0x45021b6f);
}

/* inlined into pad_hook @ 0x123e0-0x126ca */
static bool pad_repeat(int held, int32_t* previous, int32_t* frames, bool* repeated)
{
	if (held != *previous) {
		*previous = held;
		*frames = 0;
		*repeated = false;
		return held != 0;
	}
	uint32_t old = (uint32_t)*frames;
	uint32_t next = old + 1;
	*frames = (int32_t)next;
	*repeated = held && next != 0;
	return held && (!next || next >= 14 || ((old & 1) && old - 5 < 8));
}

#include "np_mask.h"
#include "pad_preview.inc"
void duo_note(int handle, const uint32_t* pad);

/* M10b (Leonida Duo): the menu's input, for whichever pad drives it. Player 1's pad (the game's first) as before;
 * player 2's DualSense can open it with the same L3 + Square and then drives it until it is closed. Each pad keeps
 * its own button history (combo / back / ok / repeat state), swapped in and out around the shared code. */
volatile int32_t g_menuOwner; /* the pad handle that opened the menu (0 = player 1's) */
typedef struct MenuPadState { int32_t combo, back, ok, navHeld, navFrames, lrHeld, lrFrames; } MenuPadState;
static MenuPadState s_mps[2];
static void menu_input(uint32_t buttons, int handle, int slot)
{
#if !DUO_MENU
	(void)buttons; (void)handle; (void)slot;
	return;
#endif
	MenuPadState* st = &s_mps[slot];
	g_prevCombo = st->combo; g_prevBack = st->back; g_prevOk = st->ok;
	g_navHeld = st->navHeld; g_navFrames = st->navFrames; g_lrHeld = st->lrHeld; g_lrFrames = st->lrFrames;
	int was_open = g_open;
	{
		int back = (buttons >> 13) & 1, ok = (buttons >> 14) & 1;
		bool back_edge = back && !g_prevBack, ok_edge = ok && !g_prevOk;
		int combo = (buttons & 0x8002) == 0x8002;
		if (combo && !g_prevCombo) {
			g_open ^= 1;
			g_reqUi = g_open;
			sound_hash(kMenuSound[g_open == 0]);
			g_depth = 0;
			g_lblQuiet = false;
			go(0, 0);
			++g_rev;
		}
		g_prevCombo = combo;
		g_prevBack = back;
		g_prevOk = ok;
		if (g_open) {
			pad_preview_refresh();
			if (g_lblNew) {
				g_lblNew = 0;
				++g_rev;
			}
			MenuItem item;
			char label[256];
			int valid = get_item(g_page, g_sel, &item, label);
			if (back_edge) {
				if (!g_depth) {
					g_open = 0;
					sound_hash(0x2505a370);
				} else {
					--g_depth;
					go(g_stackPage[g_depth], g_stackSel[g_depth]);
					sound_hash(0x37418674);
				}
				++g_rev;
			} else if (ok_edge && valid) {
				if (item.type == 1)
					pad_enter(&item);
				else if ((item.type == 4 && item.action) || item.type == 0)
					run_action(&item);
				else if (item.type == 4 || item.type == 2)
					change(&item, 1);
			}
			int nav = (int)((buttons >> 4) & 1) | (int)((buttons >> 5) & 2);
			bool repeated;
			if (pad_repeat(nav, &g_navHeld, &g_navFrames, &repeated) && nav != 3) {
				int count = page_items(g_page), selection = g_sel, direction = (nav & 2) - 1;
				g_lblQuiet = true;
				for (int i = 0, candidate = selection + direction; i < count; ++i, candidate += direction) {
					int index = ((candidate % count) + count) % count;
					MenuItem row;
					char row_label[256];
					if (get_item(g_page, index, &row, row_label) && row.type != 5 && row.type != 6) {
						selection = index;
						break;
					}
				}
				g_lblQuiet = false;
				go(g_page, selection);
				sound_hash(0xa36048b4);
			}
			int lr = (int)((buttons >> 7) & 1) | (int)((buttons >> 4) & 2);
			if (pad_repeat(lr, &g_lrHeld, &g_lrFrames, &repeated) && lr != 3 && !back_edge && !ok_edge && valid &&
			    (!repeated || item.type != 2))
				change(&item, (lr & 2) - 1);
		}
	}
	if (g_open && !was_open) g_menuOwner = handle;
	st->combo = g_prevCombo; st->back = g_prevBack; st->ok = g_prevOk;
	st->navHeld = g_navHeld; st->navFrames = g_navFrames; st->lrHeld = g_lrHeld; st->lrFrames = g_lrFrames;
}

/* M15b60-keys: see np_mask.h */
NpMask g_npMask;
NpChords g_npChords;
uint64_t npm_now(void)
{
	int64_t tv[2] = {0, 0};
	if (!g_fnGettimeofday || ((int (*)(int64_t*, void*))g_fnGettimeofday)(tv, 0)) return 0;
	return (uint64_t)tv[0] * 1000000u + (uint64_t)tv[1];
}

// 0x10170
int pad_hook(int handle, uint32_t* pad)
{
	typedef int (*PadCallback)(int, uint32_t*);
	int src = handle; /* M11: swapped: the game's first pad reads player 2's controller, and the other way round */
	if (g_padSwap && g_swapHandle && g_handle0) {
		if (handle == g_handle0) src = g_swapHandle;
		else if (handle == g_swapHandle) src = g_handle0;
	}
	int result;
	if (src == LDP_VH) { /* M12g: swapped with the network player 2: the game's first pad reads the network state */
		result = ((PadCallback)g_orig)(handle, pad);
		if (!result && pad && !duo_ldp_p2(pad)) { pad[0] = 0; pad[1] = 0x80808080u; pad[2] &= 0xffff0000u; }
	} else
		result = ((PadCallback)g_orig)(src, pad);
	if (!result && pad) duo_ldp(src, pad); /* M12: player 1's network controller replaces her pad's input */
	if (g_ctlSwap && !g_padSwap && g_handle0 && handle == g_handle0 && !result && pad) {
		/* M12k: Lucia = the network player 1; the PS5's own controller (read here first) plays player 2 and can open
		 * the menu under its own owner id */
		uint32_t raw = pad[0];
		int r1 = duo_ldp_p1(pad);
		if (r1 == 0) { pad[0] = 0; pad[1] = 0x80808080u; pad[2] &= 0xffff0000u; }
		if (r1 >= 0 && !g_ui_active && (!g_open || g_menuOwner == LDP_DS)) menu_input(raw, LDP_DS, 1);
	}
	if (!result && pad) duo_note(handle, pad);
	if (!g_handle0) g_handle0 = handle;
	if (handle == g_handle0 && !result && pad && !g_ui_active) { /* M12g: the network player 2 opens / drives the menu too */
		uint32_t nw[3] = {0, 0x80808080u, 0};
		if (duo_ldp_p2(nw) && (!g_open || g_menuOwner == LDP_VH)) menu_input(nw[0], LDP_VH, 1);
	}
	if (handle != g_handle0 && !result && pad && !g_ui_active) { /* M10b: player 2's pad: open / drive the menu */
		if (!g_open || g_menuOwner == handle) menu_input(*pad, handle, 1);
		return result;
	}
	if (handle != g_handle0 || result || !pad) return result;

	++g_frame;
	unsigned log_index = (unsigned)__atomic_fetch_add(&g_hookPos, 1, __ATOMIC_SEQ_CST);
	g_hookLog[log_index & 63] = 0x50;
	uint32_t buttons = *pad;
	if (g_dbgOn) {
		uint32_t lo, hi;
		__asm__ volatile("rdtsc" : "=a"(lo), "=d"(hi));
		g_padTsc = (uint64_t)hi << 32 | lo;
	}
	if (g_dbgOn == 2) {
		uint32_t index = (uint32_t)__atomic_fetch_add(&g_evtPos, 1, __ATOMIC_SEQ_CST) & 255;
		uint32_t frame = (uint32_t)g_frame;
		uint8_t acquire = g_acqFrame == g_frame ? (uint8_t)g_acqIdx : 0;
		uint32_t lo, hi;
		__asm__ volatile("rdtsc" : "=a"(lo), "=d"(hi));
		(void)hi;
		g_evt[index] = (DebugEvent){frame, 7, acquire, 0, lo - (uint32_t)g_padTsc};
	}
	if (g_fakeFrames) {
		buttons |= (uint32_t)g_fakePad;
		--g_fakeFrames;
	}
	dbg_sample();
#if DUO_MENU
	if (!(g_frame & 31)) pv_scan();
	pad_preview_sort();
#endif

	/* ctrl+0x800 header: ext pointer at +0, status/ack/value words at +0x10/+0x14/+0x18 */
	volatile uint32_t* external = (volatile uint32_t*)(uintptr_t)UI_EXT_POINTER_ADDRESS;
	if (external[4] == 1) {
		external[6] = (uint32_t)g_open;
		g_open = 0;
		++g_rev;
		external[4] = 2;
		external[5] = 1;
	}
	if (!g_ui_active && (!g_open || !g_menuOwner || g_menuOwner == handle)) menu_input(buttons, handle, 0);
#if DUO_MENU
	pad_preview_draw();
#endif
	g_args->pad_status = *pad;
	if (!g_args->probe_trigger) run_probe(g_args);
	{ uint32_t k = npm_chords(&g_npChords, handle, pad[0], npm_now()); if (k) npm_apply(pad, k); } /* XEL port: before the mask, from the real buttons */
	{ static NpHold hold; npm_apply(pad, npm_hold(&hold, handle, pad[0], __atomic_load_n(&g_npHold, __ATOMIC_RELAXED))); } /* M15b74 */
	if (g_npMask.mask) npm_apply(pad, npm_live(&g_npMask, npm_now())); /* M15b60-keys: last: all above saw the real buttons */
	return result;
}
