#ifndef LEONIDA_LAYOUT_H
#define LEONIDA_LAYOUT_H

#include <stdint.h>
#include <stdbool.h>

#include "offsets.h"

/* The 0x30-byte Scaleform value exchanged with the game's movie interface. */
typedef struct UiValue {
	uint64_t reserved0, reserved1, reserved2;
	uint32_t type, padding;
	uint64_t value;
	uint64_t extra;
} UiValue;
_Static_assert(sizeof(UiValue) == 0x30, "UI value size");

/* The constant head of a UiValue: every property store starts by writing
   these 32 bytes as one block (0x19582), then clears extra and sets value. */
typedef struct UiValueHead {
	uint64_t reserved0, reserved1, reserved2;
	uint32_t type, padding;
} UiValueHead;
_Static_assert(sizeof(UiValueHead) == 0x20, "UI value head size");

/* Movie member access, object creation and method invocation. */
typedef bool (*UiMemberFn)(void* movie, uintptr_t object, const char* name, UiValue* value, int zero, int zero2);
typedef bool (*UiCreateFn)(void* movie, UiValue* out, const char* class_name, UiValue* args, int count, int zero);
typedef bool (*UiInvokeFn)(void* movie, uintptr_t object, void* reserved, const char* method, UiValue* args, int count);

/* The control page is this menu's fixed UI state area in the game process. */
#define UI_PTR(off) ((void*)(uintptr_t)(UI_CONTROL_BASE + (off)))
#define UI_FIELD(off) ((UiValue*)UI_PTR(off))
#define UI_U32(off) (*(uint32_t*)(uintptr_t)(UI_CONTROL_BASE + (off)))
#define UI_U64(off) (*(uint64_t*)(uintptr_t)(UI_CONTROL_BASE + (off)))
#define UI_ROOT (*(uint64_t*)(uintptr_t)UI_ROOT_ADDRESS)
#define UI_SCRATCH ((UiValue*)(uintptr_t)UI_SCRATCH_ADDRESS)
#define UI_EXT (*(uint8_t**)(uintptr_t)UI_EXT_POINTER_ADDRESS)

/* Magic values identifying this menu's own UI state blocks. */
#define UI_CONTROL_MAGIC UINT64_C(0x5446584647584647)
#define UI_ANIM_MAGIC UINT64_C(0x314d494e41584647)
#define UI_FOOTER_MAGIC UINT64_C(0x31544f4f46584647)
#define UI_ICON_MAGIC UINT64_C(0x314e4f4349584647)
#define UI_MARKER_MAGIC UINT64_C(0x314c5254434d5047)

/* Integer conversions the original inlines at each layout use (items.c keeps
   the out-of-line iapp/uapp copies for the other modules). */
static inline __attribute__((always_inline)) char* layout_iapp(char* out, int value)
{
	char digits[12];
	unsigned n = 0;
	do {
		int q = value / 10;
		digits[n++] = (char)('0' + value - q * 10);
		if ((uint32_t)value - 10u > UINT32_MAX - 19u) break;
		value = q;
	} while (n < 11);
#pragma clang loop unroll(disable)
	while (n) *out++ = digits[--n];
	*out = 0;
	return out;
}

static inline __attribute__((always_inline)) char* layout_uapp(char* out, uint32_t value)
{
	char digits[12];
	unsigned n = 0;
	do {
		digits[n++] = (char)('0' + value % 10);
		value /= 10;
	} while (value && n < 11);
#pragma clang loop unroll(disable)
	while (n) *out++ = digits[--n];
	*out = 0;
	return out;
}

void new_field(void* ui, UiValue* field);
void icons_init(void* ui);
void icons_style(void* ui);
uint64_t pm_init(void* ui);
void rows_layout(void* ui, uint32_t page);
void position_text(void* ui, uint32_t page, int selected);
void pv_layout(void* ui, int visible);
void draw_row(void* ui, uint32_t row, int selected);
void icons_layout(void* ui, int visible);
void pm_layout(void* ui, int visible);
void center_text(void* ui, UiValue* field, const char* html, double x, double width, double y, double height);
void icon_put(void* ui, int index, unsigned visible, double x, double y, double width, double height);
void pm_put(void* ui, UiValue* field, uint8_t* was_visible, unsigned visible, double x, double y, double scale_x,
            double scale_y);

#endif
