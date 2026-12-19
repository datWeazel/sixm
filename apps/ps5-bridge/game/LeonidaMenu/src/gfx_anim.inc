/* Animation and paired footer sprites, inlined into gfx_tick. */
#define ANIM_SET ((UiMemberFn)(uintptr_t)GAME_UI_SET_MEMBER)
#define ANIM_GET ((UiMemberFn)(uintptr_t)GAME_UI_GET_MEMBER)
#define ANIM_CREATE ((UiCreateFn)(uintptr_t)GAME_UI_CREATE_OBJECT)
#define ANIM_INVOKE ((UiInvokeFn)(uintptr_t)GAME_UI_INVOKE_METHOD)

// inlined into gfx_tick @ 0xd9da-0xf0b8
static void anim_value(UiValue* value, uint32_t type, uint64_t bits)
{
	value->extra = 0;
	value->value = bits;
	*(UiValueHead*)value = (UiValueHead){UINT64_MAX, UINT64_MAX, 0, type, 0};
}

// inlined into gfx_tick @ 0xd9da-0xf0b8
static void anim_number(UiValue* scratch, void* movie, uintptr_t object, const char* name, double number)
{
	union {
		double number;
		uint64_t bits;
	} value = {.number = number};
	anim_value(scratch, 5, value.bits);
	ANIM_SET(movie, object, name, scratch, 0, 0);
}

// inlined into gfx_tick @ 0xd9da-0xf0b8
static void anim_visible(UiValue* scratch, void* movie, uintptr_t object, bool visible)
{
	anim_value(scratch, 2, visible);
	ANIM_SET(movie, object, "visible", scratch, 0, 0);
}

// inlined into gfx_tick @ 0xe75c-0xf0b8 (the 0x19be0 num_of body, unrolled)
static inline double anim_get_number(UiValue* scratch, void* movie, uintptr_t object, const char* name)
{
	anim_value(scratch, 0, 0);
	if (!ANIM_GET(movie, object, name, scratch, 0, 0)) return 0.0;
	switch (scratch->type) {
	case 3: return (double)(int32_t)scratch->value;
	case 4: return (double)(uint32_t)scratch->value;
	case 5: {
		union {
			uint64_t bits;
			double number;
		} v = {.bits = scratch->value};
		return v.number;
	}
	default: return 0.0;
	}
}

// inlined into gfx_tick @ 0xdb42-0xe736 and 0xf0b8 cold paths
static void anim_play(void* movie, uintptr_t object)
{
	UiValue frame;
	anim_value(&frame, 5, UINT64_C(0x3ff0000000000000));
	ANIM_INVOKE(movie, object, 0, "gotoAndPlay", &frame, 1);
}

// inlined into gfx_tick @ 0xd9da-0xe75c, with cold paths through 0xe736
static void anim_tick(UiValue* scratch, void* movie, uintptr_t parent, void* hud, bool hidden)
{
	static bool s_fresh;
	uint8_t* ext = UI_EXT;
	if (!g_animOn || !g_iconsOn || !ext) return;
	uint8_t* state = ext + 0xc000;
	bool show = !hidden && g_page == 10;
	if (*(uint64_t*)state != UI_ANIM_MAGIC || *(uintptr_t*)(state + 8) != (uintptr_t)hud) {
		if (!show) return;
		for (unsigned i = 0; i < 0x1e08; ++i) state[i] = 0;
		UiValue* container = (UiValue*)(state + 0x10);
		anim_value(container, 0, 0);
		if (!ANIM_CREATE(movie, container, "flash.display.Sprite", 0, 0, 0)) return;
		ANIM_INVOKE(movie, parent, 0, "addChild", container, 1);
		*(int32_t*)(state + 0x1dc8) = -1;
		*(uintptr_t*)(state + 8) = (uintptr_t)hud;
		*(uint64_t*)state = UI_ANIM_MAGIC;
	}
	uintptr_t container_object = *(uintptr_t*)(state + 0x30);
	UiValue* clip = (UiValue*)(state + 0x1dd8);
	if (!clip->type) {
		UiValue args[4];
		anim_value(&args[0], 5, 0);
		anim_value(&args[1], 5, 0);
		anim_value(&args[2], 5, UINT64_C(0x4082b00000000000));
		anim_value(&args[3], 5, UINT64_C(0x4082b00000000000));
		anim_value(clip, 0, 0);
		if (ANIM_CREATE(movie, clip, "flash.geom.Rectangle", args, 4, 0))
			ANIM_SET(movie, container_object, "scrollRect", clip, 0, 0);
		*(int32_t*)(state + 0x1dc8) = -1;
	}
	if (!s_fresh) {
		*(int32_t*)(state + 0x1dc8) = -1;
		s_fresh = true;
	}
	if (*(int32_t*)(state + 0x1dcc) != (int)show) {
		anim_visible(scratch, movie, container_object, show);
		*(int32_t*)(state + 0x1dcc) = show;
	}
	uint32_t selected = (uint32_t)g_sel;
	if (selected >= 36 || !show || *(uint32_t*)(state + 0x1dd0) == (uint32_t)g_frame) return;
	*(uint32_t*)(state + 0x1dd0) = g_frame;
	if (!state[0x1d80 + selected]) anim_make(movie, state, selected);
	if (state[0x1d80 + selected] != 1) return;
	UiValue* sprite = &((UiValue*)(state + 0x40))[selected];
	const GfxAnimRow* def = &kAnims[selected];
	int32_t previous = *(int32_t*)(state + 0x1dc8);
	if ((uint32_t)previous != selected) {
		if (previous >= 0 && state[0x1d80 + (uint32_t)previous] == 1) {
			UiValue* old = &((UiValue*)(state + 0x40))[(uint32_t)previous];
			anim_visible(scratch, movie, old->value, false);
		}
		*(uint32_t*)(state + 0x1dc8) = selected;
		double width = def->draw_width, height = def->draw_height;
		double scale = 404.8 / (width > height ? width : height);
		anim_number(scratch, movie, container_object, "x", 2158.0);
		anim_number(scratch, movie, container_object, "y", 431.0);
		anim_number(scratch, movie, sprite->value, "scaleX", scale);
		anim_number(scratch, movie, sprite->value, "scaleY", scale);
		if (selected < 34) {
			anim_number(scratch, movie, sprite->value, "x", 299.0 - (width * 0.5 + def->x) * scale);
			anim_number(scratch, movie, sprite->value, "y", 299.0 - (height * 0.5 + def->y) * scale);
			anim_play(movie, sprite->value);
		} else {
			anim_number(scratch, movie, sprite->value, "x", 299.0);
			anim_number(scratch, movie, sprite->value, "y", 299.0);
		}
		anim_visible(scratch, movie, sprite->value, true);
		*(uint32_t*)(state + 0x1dd4) = (uint32_t)g_frame + 15;
	}
	uint32_t* due = (uint32_t*)(state + 0x1dd4);
	if (selected < 34) {
		if ((int32_t)((uint32_t)g_frame - *due) >= 0) {
			*due = (uint32_t)g_frame + 15;
			double current = num_of((uintptr_t)movie, sprite, (uintptr_t)"currentFrame");
			double total = num_of((uintptr_t)movie, sprite, (uintptr_t)"totalFrames");
			if (total > 1.0 && current >= total) anim_play(movie, sprite->value);
		}
	} else {
		UiValue* loader = &((UiValue*)(state + 0xdc0))[selected];
		UiValue* request = &((UiValue*)(state + 0x1480))[selected];
		if (!state[0x1da4 + selected] && (int32_t)((uint32_t)g_frame - *due) >= 0) {
			*due = (uint32_t)g_frame + 15;
			if (num_of((uintptr_t)movie, loader, (uintptr_t)"width") <= 0.0) {
				uint64_t dictionary = selected == 35 ? UINT64_C(0x75c5206aef67001b) : UINT64_C(0x5901d069d0c283ac);
				if (txd_ready(dictionary)) ANIM_INVOKE(movie, loader->value, 0, "load", request, 1);
			} else {
				state[0x1da4 + selected] = 1;
			}
		}
		uint32_t period = (uint32_t)((double)(def->duration * 30.0f) + 0.5);
		uint32_t phase = (uint32_t)g_frame % period;
		if (selected == 34) {
			UiValue* rotating = &((UiValue*)(state + 0x40))[34];
			anim_number(scratch, movie, rotating->value, "rotation", (double)phase * 358.0 / period);
		} else {
			double t = (double)phase / 30.0;
			double alpha = t < 0.3    ? 1.0 - t * 0.5 / 0.3
			               : t < 0.55 ? 0.5
			               : t < 0.85 ? 0.5 + (t - 0.55) * 0.5 / 0.3
			                          : 1.0;
			anim_number(scratch, movie, sprite->value, "alpha", alpha);
		}
	}
}

// inlined into gfx_tick @ 0xe75c-0xf0b8, including creation and replay branches
static void footer_anim_tick(UiValue* scratch, void* movie, uintptr_t parent, void* hud, bool visible)
{
	uint8_t* ext = UI_EXT;
	int index = -1;
	/* The footer animation is looked up by name; the original compares the
	   whole constant name inline (0xe7a1-0xe869), byte by byte. */
	static const char kFooterAnim[] = "RelationshipFeedAnimation0";
	for (int i = 0; i < 36; ++i) {
		const char* a = kAnims[i].name;
		unsigned c = 0;
		while (c < sizeof(kFooterAnim) && a[c] == kFooterAnim[c]) ++c;
		if (c == sizeof(kFooterAnim)) {
			index = i;
			break;
		}
	}
	if (!g_animOn || !g_iconsOn || !ext || index < 0) return;
	uint8_t* state = ext + 0x4000;
	const GfxAnimRow* def = &kAnims[index];
	UiValue* left = (UiValue*)(state + 0x10);
	UiValue* right = (UiValue*)(state + 0x40);
	if (*(uint64_t*)state != UI_FOOTER_MAGIC || *(uintptr_t*)(state + 8) != (uintptr_t)hud) {
		if (!visible) return;
		for (unsigned i = 0; i < 0x80; ++i) state[i] = 0;
		anim_value(left, 0, 0);
		if (!ANIM_CREATE(movie, left, def->class_name, 0, 0, 0)) return;
		ANIM_INVOKE(movie, parent, 0, "addChild", left, 1);
		anim_value(right, 0, 0);
		if (!ANIM_CREATE(movie, right, def->class_name, 0, 0, 0)) return;
		ANIM_INVOKE(movie, parent, 0, "addChild", right, 1);
		*(int32_t*)(state + 0x74) = -1;
		*(uint32_t*)(state + 0x78) = 1;
		*(uintptr_t*)(state + 8) = (uintptr_t)hud;
		*(uint64_t*)state = UI_FOOTER_MAGIC;
	}
	if (*(uint32_t*)(state + 0x70) != (uint32_t)visible) {
		anim_visible(scratch, movie, left->value, visible);
		anim_visible(scratch, movie, right->value, visible);
		*(uint32_t*)(state + 0x70) = visible;
		if (visible) {
			anim_play(movie, left->value);
			anim_play(movie, right->value);
			*(uint32_t*)(state + 0x7c) = (uint32_t)g_frame + 15;
		}
	}
	if (!visible) return;
	if (*(int32_t*)(state + 0x74) != g_rev) {
		*(int32_t*)(state + 0x74) = g_rev;
		double text_width = anim_get_number(scratch, movie, *(uintptr_t*)(uintptr_t)UI_ANIM_TEXT_ADDRESS, "textWidth");
		int count = page_items(g_page);
		if (count > 18) count = 18;
		double y = (double)count * 64.0 + 604.0 + 37.5;
		double width = def->draw_width, height = def->draw_height;
		double scale = 63.75 / (width > height ? width : height);
		double spacing = text_width <= 0.0 || text_width > 805.0 ? 249.125 : text_width * 0.5 + 16.0 + 31.875;
		double left_x = 3206.5 - spacing - 10.2;
		double right_x = 3206.5 + spacing - 10.2;
		double x_offset = (double)(def->draw_width * 0.5f + def->x) * scale;
		double y_offset = (double)(def->draw_height * 0.5f + def->y) * scale;
		anim_number(scratch, movie, left->value, "scaleX", scale);
		anim_number(scratch, movie, left->value, "scaleY", scale);
		anim_number(scratch, movie, left->value, "x", left_x - x_offset);
		anim_number(scratch, movie, left->value, "y", y - y_offset);
		anim_number(scratch, movie, right->value, "scaleX", scale);
		anim_number(scratch, movie, right->value, "scaleY", scale);
		anim_number(scratch, movie, right->value, "x", right_x - x_offset);
		anim_number(scratch, movie, right->value, "y", y - y_offset);
	}
	uint32_t* due = (uint32_t*)(state + 0x7c);
	uint32_t now = (uint32_t)g_frame;
	if ((int32_t)(*due - now) > 15) *due = now;
	if ((int32_t)(now - *due) >= 0) {
		*due = now + 15;
		double current = anim_get_number(scratch, movie, left->value, "currentFrame");
		double total = anim_get_number(scratch, movie, left->value, "totalFrames");
		if (total > 1.0 && current >= total) {
			anim_play(movie, left->value);
			anim_play(movie, right->value);
		}
	}
}
