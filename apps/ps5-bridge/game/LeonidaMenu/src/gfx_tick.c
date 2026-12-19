#include "gfx.h"
#include "layout.h"
#include "globals.h"
#include "items.h"
#include "pad.h"
#include "runtime.h"
#include "tables.h"
#include "offsets.h"
#include "panel_text.h"
#include "plate_text.h"
void canvas_gfx(void* movie);

#define TICK_SET ((UiMemberFn)(uintptr_t)GAME_UI_SET_MEMBER)
#define TICK_GET ((UiMemberFn)(uintptr_t)GAME_UI_GET_MEMBER)
#define TICK_CREATE ((UiCreateFn)(uintptr_t)GAME_UI_CREATE_OBJECT)
#define TICK_INVOKE ((UiInvokeFn)(uintptr_t)GAME_UI_INVOKE_METHOD)

// Inlined into gfx_tick at 0xc610-0xfe9e.
static UiValue* tick_value(UiValue* v, uint32_t type, uint64_t bits)
{
	v->extra = 0;
	v->value = bits;
	*(UiValueHead*)v = (UiValueHead){UINT64_MAX, UINT64_MAX, 0, type, 0};
	return v;
}

// Inlined into gfx_tick at 0xc610-0xfe9e.
static void tick_set(UiValue* v, void* movie, uintptr_t object, const char* name, uint32_t type, uint64_t value)
{
	TICK_SET(movie, object, name, tick_value(v, type, value), 0, 0);
}

// Inlined into gfx_tick at 0xc610-0xfe9e.
static void tick_number(UiValue* v, void* movie, uintptr_t object, const char* name, double number)
{
	union {
		double d;
		uint64_t u;
	} bits = {.d = number};
	tick_set(v, movie, object, name, 5, bits.u);
}

// Inlined into gfx_tick at 0xc610-0xd59c.
static void tick_add_child(void* movie, UiValue* field)
{
	TICK_INVOKE(movie, UI_ROOT, 0, "addChild", field, 1);
}

// Inlined into gfx_tick at 0xc610-0xd59c.
static void tick_ensure_field(void* movie, unsigned offset)
{
	UiValue* field = UI_FIELD(offset);
	if (!field->type) new_field(movie, field);
}

// Inlined into gfx_tick at 0xc610-0xd59c.
static void tick_shape(void* movie, unsigned offset, unsigned graphics_offset)
{
	UiValue *shape = UI_FIELD(offset), *graphics = UI_FIELD(graphics_offset);
	if (shape->type) return;
	*shape = (UiValue){UINT64_MAX, UINT64_MAX, 0, 0, 0, 0, 0};
	if (TICK_CREATE(movie, shape, "flash.display.Shape", 0, 0, 0)) {
		tick_add_child(movie, shape);
		*graphics = (UiValue){UINT64_MAX, UINT64_MAX, 0, 0, 0, 0, 0};
		TICK_GET(movie, shape->value, "graphics", graphics, 0, 0);
	}
}

// Inlined into gfx_tick at 0xc610-0xd59c.
static bool tick_init(void* movie, void* hud)
{
	if (UI_U64(0) != UI_CONTROL_MAGIC || UI_U64(8) != (uintptr_t)hud) {
		UiValue* root = UI_FIELD(0x18);
		*root = (UiValue){UINT64_MAX, UINT64_MAX, 0, 0, 0, 0, 0};
		if (!((UiCreateFn)(uintptr_t)GAME_UI_FIND_OBJECT)(movie, root, "root", 0, 0, 0)) return false;
		new_field(movie, UI_FIELD(0x48));
		new_field(movie, UI_FIELD(0x78));
		UI_U64(0x10) = 0;
		UI_U64(0) = UI_CONTROL_MAGIC;
		UI_U64(8) = (uintptr_t)hud;
	} else if (UI_U32(0x14) == 0x23)
		return true;

#if !DUO_MENU
	UI_U32(0x14) = 0x23; /* only the movie's root is needed: panels, canvas and marks make their own fields */
	return true;
#endif
	/* The original unrolls the field groups of this table completely (each
	   row becomes an inline "if (!field->type) new_field(...)" chain) but
	   keeps the 18-row groups as loops; the pragmas reproduce that. */
#define TICK_UNROLL _Pragma("clang loop unroll(full)")
	const unsigned first[] = {0x138, 0xd8, 0x108};
	TICK_UNROLL for (unsigned i = 0; i < sizeof(first) / sizeof(first[0]); ++i) tick_ensure_field(movie, first[i]);
	for (unsigned i = 0; i < 18; ++i) tick_ensure_field(movie, 0x168 + i * 0x30);
	const unsigned fields[] = {0x4c8, 0x500, 0x530, 0x560, 0x590, 0x5c0, 0x1180, 0x11e0, 0x1210, 0x11b0, 0x1240};
	TICK_UNROLL for (unsigned i = 0; i < sizeof(fields) / sizeof(fields[0]); ++i)
		tick_ensure_field(movie, fields[i]);
	TICK_UNROLL for (unsigned i = 0; i < 20; ++i) tick_ensure_field(movie, 0x980 + i * 0x30);
	for (unsigned i = 0; i < 18; ++i) {
		tick_ensure_field(movie, 0x620 + i * 0x30);
		((uint8_t*)UI_PTR(0xd40))[i] = 0xff;
	}
	for (unsigned i = 0; i < 6; ++i) tick_shape(movie, 0xd58 + i * 0x30, 0xe78 + i * 0x30);
	icons_init(movie);
	icons_style(movie);
	(void)pm_init(movie);
	const unsigned overlays[] = {0x5c0, 0x500, 0x530, 0x560, 0x590, 0xd8, 0x108};
	TICK_UNROLL for (unsigned i = 0; i < sizeof(overlays) / sizeof(overlays[0]); ++i)
		tick_add_child(movie, UI_FIELD(overlays[i]));
	rect(movie, UI_FIELD(0x4c8), 0x2ec4, 2804.0, 604.0, 805.0, 64.0, 1.0);
	for (unsigned i = 0; i < 18; ++i) tick_add_child(movie, UI_FIELD(0x168 + i * 0x30));
	TICK_UNROLL for (unsigned i = 0; i < 31; ++i) tick_ensure_field(movie, 0x1270 + i * 0x30);
	tick_shape(movie, 0x1840, 0x1870);
	UI_U32(0x4fc) = UINT32_MAX;
	UI_U32(0x14) = 0x23;
	return true;
}

/* The 15-frame gate: the original reloads the stored frame before both the
   resync store and the "due" comparison, so the comparison sees the value
   read at entry (see 0xd726/0xd8e0).  Returns the reloaded value. */
static uint32_t tick_resync_frame(uint32_t* stored)
{
	uint32_t due = *stored;
	if ((int32_t)(due - (uint32_t)g_frame) >= 16) *stored = (uint32_t)g_frame;
	return due;
}

// Inlined into gfx_tick at 0xd59d-0xd9d9, 0xe0b7-0xe2eb.
static void tick_icon_loaders(UiValue* v, void* movie)
{
	uint8_t* ext = UI_EXT;
	if (!ext) return;
	if (g_iconsOn && (*(uint64_t*)ext != UI_ICON_MAGIC || *(uint32_t*)(ext + 0x11b0) != 2)) {
		icons_init(movie);
		icons_style(movie);
		const unsigned overlays[] = {0x5c0, 0x500, 0x530, 0x560, 0x590, 0xd8, 0x108};
		for (unsigned i = 0; i < sizeof(overlays) / sizeof(overlays[0]); ++i)
			tick_add_child(movie, UI_FIELD(overlays[i]));
		UI_U32(0x4fc) = UINT32_MAX;
	}
	if (g_iconsOn && (uintptr_t)ext != (uintptr_t)-0x8000 && *(uint64_t*)(ext + 0x8000) != UI_MARKER_MAGIC) {
		(void)pm_init(movie);
		UI_U32(0x4fc) = UINT32_MAX;
	}
	uint32_t* next = (uint32_t*)(ext + 0x11ac);
	uint32_t due = tick_resync_frame(next);
	if (g_iconsOn && *(uint64_t*)ext == UI_ICON_MAGIC && (int32_t)((uint32_t)g_frame - due) >= 0) {
		*next = (uint32_t)g_frame + 15;
		bool ready[7];
#pragma clang loop unroll(disable)
		for (unsigned i = 0; i < 7; ++i) ready[i] = txd_ready(kIconTxd[i]);
		for (unsigned i = 0; i < 69; ++i) {
			UiValue* loader = &((UiValue*)(ext + 0x430))[i];
			if (ext[0x1120 + i] || !loader->type) continue;
			if (TICK_GET(movie, loader->value, "width", tick_value(v, 0, 0), 0, 0) && v->type == 5 && v->value) {
				ext[0x1120 + i] = 1;
				continue;
			}
			unsigned dict = i < 18 ? 0 : i < 36 ? 1 : i < 54 ? 3 : i == 54 ? 2 : i < 67 ? 4 : (uint8_t)(i + 0xc2);
			if (ready[dict]) TICK_INVOKE(movie, loader->value, 0, "load", &((UiValue*)(ext + 0x10))[dict], 1);
		}
	}
	uint8_t* pm = ext + 0x8000;
	next = (uint32_t*)(pm + 0xa8c);
	due = tick_resync_frame(next);
	if (g_iconsOn && *(uint64_t*)pm == UI_MARKER_MAGIC && (int32_t)((uint32_t)g_frame - due) >= 0) {
		*next = (uint32_t)g_frame + 15;
		bool ready = txd_ready(UINT64_C(0x75c5206aef67001b));
		for (unsigned i = 0; i < 46; ++i) {
			UiValue* loader = &((UiValue*)(pm + 0x190))[i];
			if (pm[0xa30 + i] || !loader->type) continue;
			if (TICK_GET(movie, loader->value, "width", tick_value(v, 0, 0), 0, 0) && v->type == 5 && v->value)
				pm[0xa30 + i] = 1;
			else if (ready)
				TICK_INVOKE(movie, loader->value, 0, "load", &((UiValue*)(pm + 0x10))[i >= 36], 1);
		}
	}
}

// Inlined into gfx_tick at 0xf78d-0xfb48 (the original has no out-of-line copy).
static inline __attribute__((always_inline)) const char* tick_label(const char* fallback, uint32_t hash)
{
	for (unsigned i = 0; i < 64; ++i)
		if (g_lbl[i].hash == hash) return g_lbl[i].ready && g_lbl[i].text[0] ? g_lbl[i].text : fallback;
	if (!g_lblQuiet) {
		unsigned slot = (unsigned)g_lblNext++ & 63;
		g_lbl[slot].ready = 0;
		g_lbl[slot].hash = hash;
	}
	return fallback;
}

// Inlined into gfx_tick at 0xf56c-0xfb48.
static const char* tick_title(int page)
{
	const uint8_t* wb;
	switch (page) {
	case 1: return "Debug Menu";
	case 2: return g_fontTarget == 0 ? "Header font" : g_fontTarget == 1 ? "Footer font" : "Options font";
	case 3: return "Sounds";
	case 4: return "Preview";
	case 5: return "Sub Menu";
	case 6: return "Textures";
	case 7: return "Blips";
	case 8: return "Images";
	case 9: return kImgDicts[g_imgDict].name;
	case 10: return "Animated";
	case 11: return "Teleport";
	case 12: return "Places";
	case 13: {
		const CategoryRow* c = &kPlaceCats[g_placeCat];
		const char* s = kPlaceText + c->text_offset;
		return ((UINT64_C(0x844800005441) >> (g_placeCat & 63)) & 1) ? s : tick_label(s, c->label_hash);
	}
	case 14: return "Secrets";
	case 15: {
		const CategoryRow* c = &kSecretCats[g_secretCat];
		const char* s = kSecretText + c->text_offset;
		return ((UINT64_C(0x3240000) >> (g_secretCat & 63)) & 1) ? s : tick_label(s, c->label_hash);
	}
	case 16: return "Personal vehicles";
	case 17: return "Model Changer";
	case 18: {
		const CategoryRow* c = &kModelCats[g_modelCat];
		const char* s = kModelText + c->text_offset;
		return g_modelCat == 11 ? tick_label(s, c->label_hash) : s;
	}
	case 19: return "Player Model Menu";
	case 20: return "Ready outfits";
	case 21: return "Notification Menu";
	case 22: return "Outfit Changer";
	case 23:
		wb = (const uint8_t*)&kWdCats[g_wdCat];
		return (wb[19] & 4) ? cat_name(kWdText + *(const uint32_t*)(wb + 8), *(const uint32_t*)(wb + 4))
		                    : kWdSex[g_wdSex];
	case 24:
		wb = (const uint8_t*)&kWdCats[g_wdCat];
		return *(const uint32_t*)(wb + 4) ? tick_label(kWdText + *(const uint32_t*)(wb + 8), *(const uint32_t*)(wb + 4))
		                                  : kWdText + *(const uint32_t*)(wb + 8);
	case 25: return kWdText + kWdGroupOff[g_wdGroup];
	case 26: return "Variants";
	case 27: return "Body shape";
	case 28: return "ESP";
	case 29: return "World Menu";
	case 30: return "Weather Menu";
	case 31: return "Main Menu";
	case 32: return "Time Menu";
	case 33: return "Misc Menu";
	case 34: return "Post effects";
	case 35: return kFxLists[g_fxList].name;
	case 36: return "Water Menu";
	case 37: return "Vehicle Menu";
	case 38: return "Spawn";
	case 39: return kVehText + kVehClass[g_vehClass].text_offset;
	case 40: return "Customize";
	case 41: return g_vcCat < -1 ? "Paint" : g_vcCat < 0 ? "Styles" : vc_cat_name(g_vcCat);
	case 42: return "Paint";
	case 43: {
		const ItemNamedHash* c = &kVehGroup[g_vcGroup];
		return (g_vcGroup & ~4) == 2 ? c->name : tick_label(c->name, c->hash);
	}
	case 44: {
		const VehicleCategoryRow* c = &kVehCat[g_vcCat];
		const char* s = kVehCatNames + c->name_offset;
		uint32_t mask = 1u << (g_vcCat & 31);
		return !(kShopCatHasLabel[g_vcCat >> 5] & mask) || (kShopCatGeneric[g_vcCat >> 5] & mask)
		           ? s
		           : tick_label(s, c->hash);
	}
	default: return "Main Menu";
	}
}

#include "gfx_anim.inc"

// 0xc610
/* ---- M9b: Leonida Duo markers. Six text fields of our own (control page 0x9200003000.., free space below the
 * duo block at 0x3800) used as coloured rectangles on the HUD movie: per player a dot on the locked target and two
 * crossed bars for the hitmarker. Canvas 3840 x 2160 (the menu panel sits at x 2804..3609). ---- */
typedef struct DuoMark { int32_t on, hit; float x, y; } DuoMark;
extern volatile DuoMark g_duoMark[2];
#define DUO_UI_OFF 0x2000u
static void* s_duoMovie;
/* M9j: the lock-on mark is a clean ring: 18 short white segments on a circle (TextFields are rectangles only),
 * plus the two hitmarker bars. 20 fields per player, 40 in all (0x3000..0x3780, below duo.c's 0x3800 block). */
#define DUO_RING_N 18
#define DUO_PER 20
#define DUO_FIELDS (2 * DUO_PER)
static int32_t s_duoVis[DUO_FIELDS];
static double s_duoAt[2][2];
static const double kRing[DUO_RING_N][3] = {{1.000000, 0.000000, 90.000}, {0.939693, 0.342020, 110.000}, {0.766044, 0.642788, 130.000}, {0.500000, 0.866025, 150.000}, {0.173648, 0.984808, 170.000}, {-0.173648, 0.984808, 190.000}, {-0.500000, 0.866025, 210.000}, {-0.766044, 0.642788, 230.000}, {-0.939693, 0.342020, 250.000}, {-1.000000, 0.000000, 270.000}, {-0.939693, -0.342020, 290.000}, {-0.766044, -0.642788, 310.000}, {-0.500000, -0.866025, 330.000}, {-0.173648, -0.984808, 350.000}, {0.173648, -0.984808, 10.000}, {0.500000, -0.866025, 30.000}, {0.766044, -0.642788, 50.000}, {0.939693, -0.342020, 70.000}};
/* a bar of len x th centred on (cx, cy), turned rot degrees (Flash turns a field about its top-left corner) */
static void duo_seg(UiValue* v, void* movie, unsigned idx, int color, double cx, double cy, double len, double th,
                    double c, double s, double rot)
{
	UiValue* f = UI_FIELD(DUO_UI_OFF + idx * 0x30);
	if (!f->type) return;
	tick_number(v, movie, f->value, "rotation", 0.0);
	double x = cx - (len * 0.5 * c - th * 0.5 * s), y = cy - (len * 0.5 * s + th * 0.5 * c);
	rect(movie, f, color, x, y, len, th, 1.0);
	tick_number(v, movie, f->value, "rotation", rot);
}
static void duo_show(UiValue* v, void* movie, unsigned idx, int on)
{
	UiValue* f = UI_FIELD(DUO_UI_OFF + idx * 0x30);
	if (!f->type || s_duoVis[idx] == on) return;
	s_duoVis[idx] = on;
	tick_set(v, movie, f->value, "visible", 2, (uint64_t)on);
}
static void duo_gfx(UiValue* v, void* movie)
{
	if (movie != s_duoMovie) { /* new movie: fresh fields */
		for (unsigned i = 0; i < DUO_FIELDS; ++i) { new_field(movie, UI_FIELD(DUO_UI_OFF + i * 0x30)); s_duoVis[i] = 0; }
		s_duoAt[0][0] = s_duoAt[1][0] = -1e9;
		s_duoMovie = movie;
	}
	for (unsigned p = 0; p < 2; ++p) {
		DuoMark m = g_duoMark[p];
		unsigned base = p * DUO_PER;
		double cx = (double)m.x * 3840.0, cy = (double)m.y * 2160.0;
		if (m.on) {
			double ddx = cx - s_duoAt[p][0], ddy = cy - s_duoAt[p][1];
			if (ddx * ddx + ddy * ddy > 0.25) { /* only redrawn when it moves */
				s_duoAt[p][0] = cx; s_duoAt[p][1] = cy;
				for (unsigned i = 0; i < DUO_RING_N; ++i) {
					double r = 26.0, rc = kRing[i][0], rs = kRing[i][1], rot = kRing[i][2];
					double sc = -rs, ss = rc; /* the segment runs along the tangent: cos/sin of rot */
					duo_seg(v, movie, base + i, 0xffffff, cx + r * rc, cy + r * rs, 10.0, 4.0, sc, ss, rot);
				}
			}
		} else s_duoAt[p][0] = -1e9;
		for (unsigned i = 0; i < DUO_RING_N; ++i) duo_show(v, movie, base + i, m.on);
		int hm = m.on && m.hit != 0;
		if (hm) {
			int col = m.hit < 0 ? 0xff2020 : 0xffffff;
			duo_seg(v, movie, base + DUO_RING_N, col, cx, cy, 64.0, 7.0, 0.70710678, 0.70710678, 45.0);
			duo_seg(v, movie, base + DUO_RING_N + 1, col, cx, cy, 64.0, 7.0, 0.70710678, -0.70710678, -45.0);
		}
		duo_show(v, movie, base + DUO_RING_N, hm);
		duo_show(v, movie, base + DUO_RING_N + 1, hm);
	}
}

void gfx_tick(void* hud)
{
	uintptr_t holder = *(uintptr_t*)((uint8_t*)hud + 0xc0);
	if (!holder) return;
	void* movie = *(void**)(holder + 0x18);
	if (!movie || !tick_init(movie, hud)) return;
	UiValue* v = UI_SCRATCH;
#if DUO_MENU
	tick_icon_loaders(v, movie);
	bool visible = g_open && !g_ui_active;
	anim_tick(v, movie, UI_ROOT, hud, !visible);
	footer_anim_tick(v, movie, UI_ROOT, hud, visible);
#endif
	duo_gfx(v, movie); /* M9b: lock-on dots and hitmarkers */
	plate_gfx(movie); /* M15b76: under the panels */
	pt_gfx(movie); /* XEL port: the scripts' panels */
	canvas_gfx(movie);
#if DUO_MENU
	int revision = g_rev;
	if (revision == (int32_t)UI_U32(0x4fc) && (uint32_t)visible == UI_U32(0x10)) {
		if (!visible) return;
		if (g_scrollRev != (int32_t)UI_U32(0x1088)) {
			UI_U32(0x1088) = g_scrollRev;
			UI_U32(0xd54) = g_valRev;
			rows_layout(movie, 1);
			dbg_log(2, (uint16_t)g_sel | 0x100);
			return;
		}
		if (g_sel != (int32_t)UI_U32(0x4f8)) {
			int old = (int32_t)UI_U32(0x4f8) - g_first;
			UI_U32(0x4f8) = g_sel;
			tick_number(v, movie, UI_FIELD(0x4c8)->value, "y", (double)(g_sel - g_first) * 64.0 + 604.0);
			position_text(movie, g_page, g_sel);
			pv_layout(movie, 1);
			draw_row(movie, old, 1);
			draw_row(movie, g_sel - g_first, 1);
			dbg_log(2, g_sel);
		}
		if (g_valRev != (int32_t)UI_U32(0xd54)) {
			UI_U32(0xd54) = g_valRev;
			draw_row(movie, g_sel - g_first, 1);
			icons_layout(movie, 1);
			pm_layout(movie, 1);
		}
		return;
	}
	int count = page_items(g_page);
	if (count > 18) count = 18;
	UI_U32(0xd54) = g_valRev;
	UI_U32(0x1088) = g_scrollRev;
	rect(movie, UI_FIELD(0x48), 0x2ec4, 2804, 367, 805, 173, 1);
	rect(movie, UI_FIELD(0x138), 0xa0a0a, 2804, 604, 805, (double)count * 64, 0.95);
	double footer = (double)count * 64 + 604;
	rect(movie, UI_FIELD(0x78), 0x2ec4, 2804, footer, 805, 75, 1);
	rect(movie, UI_FIELD(0x500), 0x2ec4, 2804, 540, 805, 64, 1);
	char html[512];
	html_c(html, "left", g_font[2], 39, "v0.1 beta");
	center_text(movie, UI_FIELD(0x530), html, 2822, 769, 540, 64);
	html_c(html, "center", g_font[2], 39, tick_title(g_page));
	center_text(movie, UI_FIELD(0x560), html, 2804, 805, 540, 64);
	tick_set(v, movie, UI_FIELD(0x5c0)->value, "visible", 2, 0);
	html_c(html, "center", g_font[0], 97, "Leonida");
	center_text(movie, UI_FIELD(0xd8), html, 2804, 805, 367, 173);
	html_c(html, "center", 26, 41, "https://goodfeelings.cc");
	center_text(movie, UI_FIELD(0x1270), html, 2804, 805, 477.72, 44.98);
	if (TICK_GET(movie, UI_FIELD(0x1270)->value, "height", tick_value(v, 0, 0), 0, 0) && v->type == 5) {
		union {
			uint64_t u;
			double d;
		} n = {.u = v->value};
		tick_number(v, movie, UI_FIELD(0x1270)->value, "height", n.d + 28);
	}
	html_c(html, "center", g_font[1], 39, "Made By AlexZero");
	center_text(movie, UI_FIELD(0x108), html, 2804, 805, footer, 75);
	const unsigned fields[] = {0x48, 0x78, 0x138, 0xd8, 0x108, 0x4c8, 0x500, 0x530, 0x560, 0x590, 0x1270};
	for (unsigned i = 0; i < sizeof(fields) / sizeof(fields[0]); ++i)
		tick_set(v, movie, UI_FIELD(fields[i])->value, "visible", 2, visible);
	rows_layout(movie, visible);
	UI_U32(0x10) = visible;
	UI_U32(0x4fc) = revision;
#endif
}
