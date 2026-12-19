#include "layout.h"
#include "globals.h"
#include "runtime.h"
#include "tables.h"

/* Inlined value initialization shared by the original routines. */
static UiValue empty_value(void)
{
	return (UiValue){UINT64_MAX, UINT64_MAX, 0, 0, 0, 0, 0};
}
static UiValue number_value(double n)
{
	union {
		double d;
		uint64_t u;
	} bits = {.d = n};
	return (UiValue){UINT64_MAX, UINT64_MAX, 0, 5, 0, bits.u, 0};
}
static void set_scratch(void* ui, UiValue* object, const char* name, uint32_t type, uint64_t value)
{
	*UI_SCRATCH = (UiValue){UINT64_MAX, UINT64_MAX, 0, type, 0, value, 0};
	((UiMemberFn)(uintptr_t)GAME_UI_SET_MEMBER)(ui, object->value, name, UI_SCRATCH, 0, 0);
}
static uint8_t create(void* ui, UiValue* out, const char* name, UiValue* args, int count)
{
	return ((UiCreateFn)(uintptr_t)GAME_UI_CREATE_OBJECT)(ui, out, name, args, count, 0);
}
static void add_child(void* ui, uint64_t parent, UiValue* child)
{
	((UiInvokeFn)(uintptr_t)GAME_UI_INVOKE_METHOD)(ui, parent, 0, "addChild", child, 1);
}
static void make_request(void* ui, UiValue* out, const char* url)
{
	UiValue arg = {UINT64_MAX, UINT64_MAX, 0, 6, 0, (uintptr_t)url, 0};
	*out = empty_value();
	create(ui, out, "flash.net.URLRequest", &arg, 1);
}
static void color_args(UiValue args[8], const double values[8])
{
	for (unsigned i = 0; i < 8; ++i) args[i] = number_value(values[i]);
}

// 0x15b90
void icons_init(void* ui)
{
	uint8_t* ext = UI_EXT;
	if (!ext || !g_iconsOn) return;
	UiValue* groups = (UiValue*)(ext + 0x160);
	if (*(uint64_t*)ext == UI_ICON_MAGIC && *(uint64_t*)(ext + 8) == *(uint64_t*)UI_GENERATION_ADDRESS) {
		if (*(uint32_t*)(ext + 0x11b0) == 2) return;
		for (unsigned i = 0; i < 5; ++i)
			if (groups[i].type) set_scratch(ui, &groups[i], "visible", 2, 0);
	}
	/* The original clears the state block with a 4x32-byte vector loop plus a
	   32/16/8-byte tail rather than fully unrolled stores. */
#pragma clang loop vectorize_width(32) interleave_count(4) unroll(disable) vectorize_predicate(disable)
	for (unsigned i = 0; i < 0x11b8; ++i) ext[i] = 0;
	for (unsigned i = 0; i < 5; ++i) {
		groups[i] = empty_value();
		if (!create(ui, &groups[i], "flash.display.Sprite", 0, 0)) return;
		add_child(ui, UI_ROOT, &groups[i]);
	}
	set_scratch(ui, &groups[3], "alpha", 5, UINT64_C(0x3fe999999999999a));
	UiValue* requests = (UiValue*)(ext + 0x10);
	for (unsigned i = 0; i < 7; ++i) make_request(ui, &requests[i], kIconUrl[i]);
	UiValue* loaders = (UiValue*)(ext + 0x430);
	for (unsigned i = 0; i < 69; ++i) {
		loaders[i] = empty_value();
		if (create(ui, &loaders[i], "flash.display.Loader", 0, 0)) {
			set_scratch(ui, &loaders[i], "visible", 2, 0);
			unsigned group = i < 18 ? 0 : i < 36 ? 1 : i < 55 ? 2 : i < 67 ? 3 : 4;
			add_child(ui, groups[group].value, &loaders[i]);
		}
	}
	*(uint64_t*)(ext + 8) = *(uint64_t*)UI_GENERATION_ADDRESS;
	*(uint32_t*)(ext + 0x11b0) = 2;
	*(uint64_t*)ext = UI_ICON_MAGIC;
}

// 0x16240
void icons_style(void* ui)
{
	uint8_t* ext = UI_EXT;
	if (!ext || *(uint64_t*)ext != UI_ICON_MAGIC) return;
	for (unsigned i = 0; i < 3; ++i) {
		unsigned index = (unsigned)icons_style_tint[i].icon_index;
		UiValue* group = (UiValue*)(ext + 0x160) + index;
		UiValue* transform = (UiValue*)(ext + 0x250) + index;
		UiValue* color = (UiValue*)(ext + 0x340) + index;
		if (!group->type) continue;
		if (!color->type) {
			UiValue args[8];
			color_args(args, icons_style_tint[i].values);
			/* original 0x1657c-0x1658b: both slots get the empty value {-1, -1, 0, 0 | 0, 0} (vpcmpeqd xmm,
			   upper half zero). A non-empty head makes the game release a bogus object and crash. */
			*color = empty_value();
			*transform = empty_value();
			if (!create(ui, color, "flash.geom.ColorTransform", args, 8)) continue;
			*transform = empty_value();
			if (!((UiMemberFn)(uintptr_t)GAME_UI_GET_MEMBER)(ui, group->value, "transform", transform, 0, 0)) continue;
		} else {
			for (unsigned j = 0; j < 8; ++j) {
				UiValue number = number_value(icons_style_tint[i].values[j]);
				*UI_SCRATCH = number;
				((UiMemberFn)(uintptr_t)GAME_UI_SET_MEMBER)(ui, color->value, icons_style_mul[j], UI_SCRATCH, 0, 0);
			}
		}
		((UiMemberFn)(uintptr_t)GAME_UI_SET_MEMBER)(ui, transform->value, "colorTransform", color, 0, 0);
	}
}

// 0x16620
uint64_t pm_init(void* ui)
{
	uint8_t* ext = UI_EXT;
	if (!ext) return (uint32_t)g_iconsOn;
	if (!g_iconsOn) return g_iconsOn != 0;
	uint8_t* pm = ext + 0x8000;
	if (*(uint64_t*)pm == UI_MARKER_MAGIC && *(uint64_t*)(pm + 8) == *(uint64_t*)UI_GENERATION_ADDRESS)
		return *(uint64_t*)(pm + 8);
	for (unsigned i = 0; i < 0xa90; ++i) pm[i] = 0;
	UiValue* requests = (UiValue*)(pm + 0x10);
	UiValue* groups = (UiValue*)(pm + 0x70);
	UiValue* transforms = (UiValue*)(pm + 0xd0);
	UiValue* colors = (UiValue*)(pm + 0x130);
	for (unsigned i = 0; i < 2; ++i) {
		groups[i] = empty_value();
		uint8_t result = create(ui, &groups[i], "flash.display.Sprite", 0, 0);
		if (!result) return result;
		add_child(ui, UI_ROOT, &groups[i]);
		double tint[8] = {pm_init_tint[i].r, pm_init_tint[i].g, pm_init_tint[i].b, 1, 0, 0, 0, 0};
		UiValue args[8];
		color_args(args, tint);
		colors[i] = empty_value();
		transforms[i] = colors[i];
		if (create(ui, &colors[i], "flash.geom.ColorTransform", args, 8)) {
			transforms[i] = empty_value();
			if (((UiMemberFn)(uintptr_t)GAME_UI_GET_MEMBER)(ui, groups[i].value, "transform", &transforms[i], 0, 0))
				((UiMemberFn)(uintptr_t)GAME_UI_SET_MEMBER)(ui, transforms[i].value, "colorTransform", &colors[i], 0,
				                                            0);
		}
		make_request(ui, &requests[i], pm_init_url[i]);
	}
	UiValue* loaders = (UiValue*)(pm + 0x190);
	for (unsigned i = 0; i < 46; ++i) {
		loaders[i] = empty_value();
		if (create(ui, &loaders[i], "flash.display.Loader", 0, 0)) {
			set_scratch(ui, &loaders[i], "visible", 2, 0);
			add_child(ui, groups[i >= 36].value, &loaders[i]);
		}
	}
	uint64_t generation = *(uint64_t*)UI_GENERATION_ADDRESS;
	*(uint64_t*)(pm + 8) = generation;
	*(uint64_t*)pm = UI_MARKER_MAGIC;
	return generation;
}
