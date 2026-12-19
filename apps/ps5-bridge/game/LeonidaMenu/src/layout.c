#include "layout.h"
#include "globals.h"
#include "items.h"
#include "pad.h"
#include "tables.h"

/* Inlined into the UI layout functions at each member access. */
static UiValue* ui_value(UiValue* v, uint32_t type, uint64_t value)
{
	*v = (UiValue){UINT64_MAX, UINT64_MAX, 0, type, 0, value, 0};
	return v;
}

/* Inlined into center_text, icon_put, pm_put and pm_layout. */
static void set_value(UiValue* value, void* ui, UiValue* field, const char* name, uint32_t type, uint64_t bits)
{
	((UiMemberFn)(uintptr_t)GAME_UI_SET_MEMBER)(ui, field->value, name, ui_value(value, type, bits), 0, 0);
}

/* Inlined into center_text, icon_put and pm_put. */
static void set_number(UiValue* value, void* ui, UiValue* field, const char* name, double number)
{
	union {
		double d;
		uint64_t u;
	} bits = {.d = number};
	set_value(value, ui, field, name, 5, bits.u);
}

// 0x15a80
void new_field(void* ui, UiValue* field)
{
	*field = (UiValue){UINT64_MAX, UINT64_MAX, 0, 0, 0, 0, 0};
	if (((UiCreateFn)(uintptr_t)GAME_UI_CREATE_OBJECT)(ui, field, "flash.text.TextField", 0, 0, 0)) {
		set_value(UI_SCRATCH, ui, field, "embedFonts", 2, 1);
		set_value(UI_SCRATCH, ui, field, "visible", 2, 0);
		((UiInvokeFn)(uintptr_t)GAME_UI_INVOKE_METHOD)(ui, UI_ROOT, 0, "addChild", field, 1);
	}
}

// 0x17630
void position_text(void* ui, uint32_t page, int selected)
{
	int count = page_items((int)page), total = 0, current = 0;
	MenuItem item;
	char label[191], text[24], html[169];
	g_lblQuiet = true;
	for (int i = 0; i < count; ++i) {
		if (get_item((int)page, i, &item, label) && (uint8_t)(item.type - 5) > 1) {
			++total;
			if (i <= selected) current = total;
		}
		count = page_items((int)page);
	}
	g_lblQuiet = false;
	char* out = text;
	out = layout_iapp(out, current);
	*out++ = '/';
	out = layout_iapp(out, total);
	html_c(html, "right", g_font[2], 39, text);
	center_text(ui, (UiValue*)(uintptr_t)UI_POSITION_TEXT_ADDRESS, html, 2822.0, 769.0, 540.0, 64.0);
}

// 0x18df0
void icons_layout(void* ui, int visible)
{
	uint8_t* ext = UI_EXT;
	if (!ext || *(uint64_t*)ext != UI_ICON_MAGIC) return;
	int page = g_page, first = g_first, count = page_items(page);
	int limit = count < 18 ? count : 18;
	uint8_t used[69] = {0};
	if (visible) {
		icon_put(ui, 67, 1, 2804.0, 367.0, 346.0, 173.0);
		icon_put(ui, 68, 1, 3263.0, 367.0, 346.0, 173.0);
		used[67] = used[68] = 1;
		int separators = 0;
		for (int i = 0; i < limit; ++i) {
			MenuItem item;
			char label[200];
			if (!get_item(page, first + i, &item, label)) continue;
			double y = i * 64.0 + 604.0 + 32.0;
			int index;
			if (item.type == 1) {
				index = i + 36;
				icon_put(ui, index, 1, 3568.0, y - 23.0, 23.0, 46.0);
			} else if (item.type == 2) {
				index = i + (*item.value ? 18 : 0);
				icon_put(ui, index, 1, 3545.0, y - 23.0, 46.0, 46.0);
			} else if (page == 2 && first + i == g_font[g_fontTarget]) {
				index = 54;
				icon_put(ui, index, 1, 3554.2, y - 18.400000000000002, 36.800000000000004, 36.800000000000004);
			} else {
				if (separators < 6 && item.type == 6) {
					for (int j = 0; j < 48; ++j) {
						if (!g_sepLbl[j]) break;
						if (g_sepLbl[j] == item.label) {
							if (g_sepW[j] >= 0.0f) {
								double half = (double)(g_sepW[j] * 0.5f);
								double right = half + 3206.5 + 21.0;
								index = separators * 2 + 55;
								icon_put(ui, index, 1, 2822.0, y - 1.0, 3206.5 - half - 21.0 - 2822.0, 2.0);
								icon_put(ui, index + 1, 1, 3591.0, y - 1.0, -(3591.0 - right), 2.0);
								used[index] = used[index + 1] = 1;
							}
							break;
						}
					}
					++separators;
				}
				continue;
			}
			if (index >= 0) used[index] = 1;
		}
	}
	for (int i = 0; i < 69; ++i) {
		UiValue* field = (UiValue*)(ext + 0x430 + i * 0x30);
		uint8_t* shown = ext + 0x1165 + i;
		if (!used[i] && field->type && *shown) {
			set_value((UiValue*)(UI_EXT + 0x8a8), ui, field, "visible", 2, 0);
			*shown = 0;
		}
	}
}
// 0x19280
void pm_layout(void* ui, int visible)
{
	uint8_t* ext = UI_EXT;

	if (!ext) return;
	uint8_t* pm = ext + 0x8000;
	if (*(uint64_t*)pm != UI_MARKER_MAGIC) return;
	int first = g_first, page = g_page, count = page_items(page);
	uint8_t used[36] = {0};
	if (count > 0 && visible) {
		int limit = count < 18 ? count : 18;
		for (int i = 0; i < limit; ++i) {
			MenuItem item;
			char label[200];
			if (get_item(page, first + i, &item, label) && item.type == 4) {
				double y = i * 64.0 + 604.0 + 32.0 - 22.128;
				UiValue* fields = (UiValue*)(pm + 0x190 + i * 0x60);
				uint8_t* shown = pm + 0xa5e + i * 2;
				pm_put(ui, fields + 1, shown + 1, 1, 3546.372, y, 0.6915, 0.6915);
				pm_put(ui, fields, shown, 1, 3511.875, y, -0.6915, 0.6915);
				used[i * 2] = used[i * 2 + 1] = 1;
			}
		}
	}
	for (int i = 0; i < 36; ++i) {
		UiValue* field = (UiValue*)(pm + 0x190 + i * 0x30);
		uint8_t* shown = pm + 0xa5e + i;
		if (!used[i] && field->type && *shown) {
			set_value(UI_SCRATCH, ui, field, "visible", 2, 0);
			*shown = 0;
		}
	}
	for (int i = 0; i < 10; ++i) {
		UiValue* field = (UiValue*)(pm + 0x850 + i * 0x30);
		uint8_t* shown = pm + 0xa82 + i;
		if (field->type && *shown) {
			set_value(UI_SCRATCH, ui, field, "visible", 2, 0);
			*shown = 0;
		}
	}
}

// 0x19e00
void center_text(void* ui, UiValue* field, const char* html, double x, double width, double y, double height)
{
	set_number(UI_SCRATCH, ui, field, "x", x);
	set_number(UI_SCRATCH, ui, field, "width", width);
	set_value(UI_SCRATCH, ui, field, "htmlText", 6, (uintptr_t)html);
	UiValue* scratch = ui_value(UI_SCRATCH, 0, 0);
	double text_height = height - 4.0;
	if (((UiMemberFn)(uintptr_t)GAME_UI_GET_MEMBER)(ui, field->value, "textHeight", scratch, 0, 0) &&
	    scratch->type == 5) {
		union {
			uint64_t u;
			double d;
		} v = {.u = scratch->value};
		if (v.d > 0.0 && v.d < height) text_height = v.d;
	}
	set_number(UI_SCRATCH, ui, field, "y", (height - text_height) * 0.5 + y - 2.0);
	set_number(UI_SCRATCH, ui, field, "height", text_height + 4.0);
}

// 0x1c930
void icon_put(void* ui, int index, unsigned visible, double x, double y, double width, double height)
{
	uint8_t* ext = UI_EXT;
	UiValue* field = (UiValue*)(ext + 0x430 + (long)index * 0x30);
	if (!field->type) return;
	if (visible) {
		double source_width, source_height = 64.0;
		if (index < 36)
			source_width = 64.0;
		else if ((unsigned)index < 54)
			source_width = 32.0;
		else if (index == 54)
			source_width = source_height = 32.0;
		else {
			unsigned slot = (unsigned)index < 0x43 ? 4 : (uint8_t)(index + 0xc2);
			source_width = kIconW[slot];
			if ((unsigned)index < 0x43 || (uint8_t)index == 0x42)
				source_height = 4.0;
			else if ((uint8_t)(index - 0x43) >= 0xfb)
				source_height = (uint8_t)index == 0x41 ? 64.0 : source_width;
			else
				source_height = 1024.0;
		}
		set_number(UI_SCRATCH, ui, field, "x", x);
		set_number(UI_SCRATCH, ui, field, "y", y);
		set_number(UI_SCRATCH, ui, field, "scaleX", width / source_width);
		set_number(UI_SCRATCH, ui, field, "scaleY", height / source_height);
	}
	uint8_t* was_visible = ext + 0x1165 + (long)index;
	if (visible != *was_visible) {
		set_value(UI_SCRATCH, ui, field, "visible", 2, visible);
		*was_visible = (uint8_t)visible;
	}
}

// 0x1cbd0
void pm_put(void* ui, UiValue* field, uint8_t* was_visible, unsigned visible, double x, double y, double scale_x,
            double scale_y)
{
	if (!field->type) return;
	if (visible) {
		set_number(UI_SCRATCH, ui, field, "x", x);
		set_number(UI_SCRATCH, ui, field, "y", y);
		set_number(UI_SCRATCH, ui, field, "scaleX", scale_x);
		set_number(UI_SCRATCH, ui, field, "scaleY", scale_y);
	}
	if (visible != *was_visible) {
		set_value(UI_SCRATCH, ui, field, "visible", 2, visible);
		*was_visible = (uint8_t)visible;
	}
}
