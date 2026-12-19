#include "gfx.h"
#include "globals.h"
#include "tables.h"
#include "offsets.h"

#define UI_SET ((UiMemberFn)(uintptr_t)GAME_UI_SET_MEMBER)
#define UI_GET ((UiMemberFn)(uintptr_t)GAME_UI_GET_MEMBER)
#define UI_CREATE ((UiCreateFn)(uintptr_t)GAME_UI_CREATE_OBJECT)
#define UI_INVOKE ((UiInvokeFn)(uintptr_t)GAME_UI_INVOKE_METHOD)

/* 0x19582-0x1976e, shared value preparation in rect and callers: value and
   extra are written first, then the constant 32-byte head (the original
   keeps the head as one vector store, 0x195a6/0x1968d/0x19743). */
static void ui_value(UiValue* v, uint32_t type, uint64_t bits)
{
	v->extra = 0;
	v->value = bits;
	*(UiValueHead*)v = (UiValueHead){UINT64_MAX, UINT64_MAX, 0, type, 0};
}

/* 0x19582-0x1976e, repeated property-setting sequence. */
static void ui_number(UiValue* v, void* movie, uintptr_t object, const char* name, double number)
{
	union {
		double number;
		uint64_t bits;
	} bits = {.number = number};
	ui_value(v, 5, bits.bits);
	UI_SET(movie, object, name, v, 0, 0);
}

// 0x19550
void rect(void* movie, void* field, int color, double x, double y, double width, double height, double alpha)
{
	uintptr_t object = ((UiValue*)field)->value;
	UiValue* v = UI_SCRATCH;
	ui_number(v, movie, object, "x", x);
	ui_number(v, movie, object, "y", y);
	ui_number(v, movie, object, "width", width);
	ui_number(v, movie, object, "height", height);
	ui_value(v, 2, 1);
	UI_SET(movie, object, "background", v, 0, 0);
	ui_number(v, movie, object, "backgroundColor", (double)color);
	ui_number(v, movie, object, "alpha", alpha);
	ui_value(v, 6, (uintptr_t)"");
	UI_SET(movie, object, "htmlText", v, 0, 0);
}

// 0x19770
bool txd_ready(uintptr_t dictionary)
{
	const uint8_t* data = *(const uint8_t**)(uintptr_t)GAME_TXD_POOL_DATA;
	const uint8_t* occupied = *(const uint8_t**)(uintptr_t)GAME_TXD_POOL_OCCUPIED;
	const uint8_t* entries = *(const uint8_t**)(uintptr_t)GAME_TXD_POOL_ENTRIES;
	uint32_t stride = *(const uint32_t*)(uintptr_t)GAME_TXD_POOL_STRIDE;
	uint32_t count = *(const uint32_t*)(uintptr_t)GAME_TXD_POOL_COUNT;
	if (!data || !occupied || !entries || !stride || count - 1 >= 0x100000) return false;
	for (uint32_t i = 0; i < count; ++i, entries += 16) {
		if (*(const uintptr_t*)entries != dictionary) continue;
		uint32_t index = *(const uint32_t*)(entries + 8) & 0x3fffff;
		return index < count && (occupied[index >> 3] & (1u << (index & 7))) &&
		       *(const uintptr_t*)(data + (uintptr_t)index * stride) != 0;
	}
	return false;
}

// 0x19830
void anim_make(void* movie, void* state, uint32_t index)
{
	uint8_t* s = state;
	UiValue* v = UI_SCRATCH;
	const GfxAnimRow* definition = &kAnims[index];
	uintptr_t off = (uintptr_t)index * 0x30;
	UiValue* sprite = (UiValue*)(s + 0x40 + off);
	s[0x1d80 + index] = 2;
	ui_value(sprite, 0, 0);
	if (index < 34) {
		if (!UI_CREATE(movie, sprite, definition->class_name, 0, 0, 0)) return;
		ui_value(v, 2, 0);
		UI_SET(movie, sprite->value, "visible", v, 0, 0);
		UI_INVOKE(movie, *(uintptr_t*)(s + 0x30), 0, "addChild", sprite, 1);
		((float*)(s + 0x1b40))[index] = definition->x;
		((float*)(s + 0x1bd0))[index] = definition->y;
		((float*)(s + 0x1c60))[index] = definition->draw_width;
		((float*)(s + 0x1cf0))[index] = definition->draw_height;
	} else {
		if (!UI_CREATE(movie, sprite, "flash.display.Sprite", 0, 0, 0)) return;
		ui_value(v, 2, 0);
		UI_SET(movie, sprite->value, "visible", v, 0, 0);
		UI_INVOKE(movie, *(uintptr_t*)(s + 0x30), 0, "addChild", sprite, 1);
		UiValue* request = (UiValue*)(s + 0x1480 + off);
		UiValue* loader = (UiValue*)(s + 0xdc0 + off);
		UiValue url;
		ui_value(&url, 6, (uintptr_t)definition->url);
		/* The request and loader slots start as the empty value. */
		const UiValue empty = {UINT64_MAX, UINT64_MAX, 0, 0, 0, 0, 0}; /* 0x19a12: vpcmpeqd xmm, upper half zero */
		*request = empty;
		*loader = empty;
		if (!UI_CREATE(movie, request, "flash.net.URLRequest", &url, 1, 0)) return;
		if (!UI_CREATE(movie, loader, "flash.display.Loader", 0, 0, 0)) return;
		int width = definition->width, height = definition->height;
		ui_number(v, movie, loader->value, "x", -(double)width * 0.5);
		ui_number(v, movie, loader->value, "y", -(double)height * 0.5);
		UI_INVOKE(movie, sprite->value, 0, "addChild", loader, 1);
		((float*)(s + 0x1b40))[index] = -width * 0.5f;
		((float*)(s + 0x1bd0))[index] = -height * 0.5f;
		((float*)(s + 0x1c60))[index] = (float)width;
		((float*)(s + 0x1cf0))[index] = (float)height;
	}
	s[0x1d80 + index] = 1;
}

// 0x1b630
__attribute__((noinline)) void sep_draw(void* movie, int graphics_index, uint32_t text_index, const char* label)
{
	UiValue* graphics = (UiValue*)(uintptr_t)UI_SEPARATOR_ADDRESS + graphics_index;
	if (graphics->type) UI_INVOKE(movie, graphics->value, 0, "clear", 0, 0);
	if ((int32_t)text_index < 0) return;
	/* Both scans of the 48 separator slots stay scalar in the original
	   (0x1b6a0, 0x1b740): clang would otherwise widen the label scan and
	   rewrite the empty-slot search as a find-first-zero vector loop. */
#pragma clang loop unroll(disable)
	for (int i = 0; i < 48; ++i) {
		if (!g_sepLbl[i]) break;
		if (g_sepLbl[i] != label) continue;
		if (g_sepW[i] >= 0.0f) return;
		break;
	}
	UiValue* text = (UiValue*)(uintptr_t)UI_TEXT_FIELDS_ADDRESS + text_index;
	ui_value(UI_SCRATCH, 0, 0);
	if (UI_GET(movie, text->value, "textWidth", UI_SCRATCH, 0, 0) && UI_SCRATCH->type == 5) {
		union {
			uint64_t bits;
			double number;
		} width = {.bits = UI_SCRATCH->value};
#pragma clang loop vectorize(disable) interleave(disable) unroll(disable)
		for (int i = 0; i < 48; ++i) {
			if (g_sepLbl[i]) continue;
			g_sepW[i] = (float)width.number;
			g_sepLbl[i] = label;
			break;
		}
	}
}
