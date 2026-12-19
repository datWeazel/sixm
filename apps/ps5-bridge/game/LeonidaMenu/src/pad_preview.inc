#include "scan.h"
#include "items.h"
#include "pad.h"
#include "natives.h"
#include "offsets.h"

/* inlined into pad_hook @ 0x102d8-0x104ca */
static int pad_preview_name_compare(const BlipSpriteRow* a, const BlipSpriteRow* b)
{
	if (!a->name) return b->name ? 1 : (a->id > b->id) - (a->id < b->id);
	if (!b->name) return -1;
	const unsigned char* x = (const unsigned char*)a->name;
	const unsigned char* y = (const unsigned char*)b->name;
	while (*x && *y) {
		int ca = *x++, cb = *y++;
		if (ca >= 'A' && ca <= 'Z') ca += 'a' - 'A';
		if (cb >= 'A' && cb <= 'Z') cb += 'a' - 'A';
		if (ca != cb) return ca - cb;
	}
	return (int)*x - (int)*y;
}

/* inlined into pad_hook @ 0x102d8-0x104ca */
static void pad_preview_sort(void)
{
	if (g_blipSorted) return;
	for (int i = 0; i < 1609; ++i) g_blipOrder[i] = (uint16_t)i;
	for (int gap = 1609 / 2; gap; gap /= 2) {
		for (int i = gap; i < 1609; ++i) {
			for (int j = i; j >= gap; j -= gap) {
				uint16_t a = g_blipOrder[j], b = g_blipOrder[j - gap];
				if (pad_preview_name_compare(&gta6_blip_sprites[a], &gta6_blip_sprites[b]) >= 0) break;
				g_blipOrder[j] = b;
				g_blipOrder[j - gap] = a;
			}
		}
	}
	g_blipSorted = 1;
}

/* The original re-enters preview_get() at every single state access (the magic check makes it a side effect, so the
 * compiler cannot merge them); each call site carries its own inline clear of the 0x550-byte state. */
/* inlined into pad_hook @ 0x111d0-0x11caa */
static void pad_preview_refresh(void)
{
	if (g_page != 16 || (g_frame & 15)) return;
	int32_t old_count = preview_get()->count;
	int changed = pv_scan();
	for (int64_t i = 0; i < preview_get()->count; ++i) {
		if (preview_get()->rows[i].model && preview_get()->identifiers[i] == (int32_t)preview_get()->rows[i].model &&
		    !(g_pvShown & (UINT32_C(1) << (i & 31))))
			changed = 1;
	}
	if (!changed && old_count == preview_get()->count) return;
	if (old_count != preview_get()->count) {
		int32_t selection = g_sel < 0 ? g_sel : -1;
		go(16, selection);
	}
	++g_rev;
}

/* inlined into pad_hook @ 0x10664-0x110ed (every call site in the original has its own copy) */
static inline __attribute__((always_inline)) void pad_preview_sprite(uint64_t dict, uint32_t texture, uint64_t x,
                                                                     uint64_t y, uint64_t width, uint64_t height,
                                                                     unsigned r, unsigned g, unsigned b)
{
	const uint64_t args[15] = {
	    dict, texture, x, y, width, height, 0, r, g, b, 255, 0, 0, UINT64_C(0x3f800000), UINT64_C(0x3f800000)};
	(void)nat_call(GAME_BLIP_SPRITE_DRAW, args, 15);
}

/* inlined into pad_hook @ 0x10664-0x110ed */
static void pad_preview_draw(void)
{
	if (!g_open || g_ui_active) return;
	int page = g_page, first = g_first, selected = g_sel;
	int count = page_items(page), visible = count < 18 ? count : 18;
	int total = page_items(page);
	if ((unsigned)page > 16 || !(UINT32_C(1) << page & UINT32_C(0x10280))) return;
	for (int i = 0; i < total - first && i < visible; ++i) {
		int index = first + i;
		/* row origin 604 px, 64 px pitch, 32 px inset; page fractions divide by the 2160/3840 screen size. */
		double position = 604.0 + (double)(uint32_t)i * 64.0 + 32.0;
		MenuItem item;
		char label[256];
		if (!get_item(page, index, &item, label)) continue;
		uint64_t x = UINT64_C(0x3f6dddde);
		if (page == 9) {
			const ImageDictRow* dict = &kImgDicts[g_imgDict];
			const ImageTextureRow* tex = &kImgTex[dict->first + index];
			double w = 51.0, h = 51.0;
			if (tex->width < tex->height)
				w *= (double)tex->width / tex->height;
			else
				h *= (double)tex->height / tex->width;
			pad_preview_sprite((uint64_t)dict->hash | (uint64_t)dict->label_hash << 32, tex->hash, x,
			                   nat_float((float)(position / 2160.0)), nat_float((float)(w / 3840.0)),
			                   nat_float((float)(h / 2160.0)), 255, 255, 255);
		} else {
			const BlipSpriteRow* blip;
			unsigned r = 255, g = 255, b = 255;
			if (page == 7) {
				int n = g_blipSorted ? g_blipOrder[index] : index;
				blip = &gta6_blip_sprites[n];
			} else {
				if (item.type != 0) continue;
				const PreviewRow* row = &preview_get()->rows[item.arg];
				uint32_t id = row->identifier;
				int lo = 0, hi = 1608;
				while (lo <= hi) {
					int mid = (lo + hi) / 2;
					if (gta6_blip_sprites[mid].id == id) break;
					if (gta6_blip_sprites[mid].id < id)
						lo = mid + 1;
					else
						hi = mid - 1;
				}
				if (lo > hi) continue;
				blip = &gta6_blip_sprites[(lo + hi) / 2];
				r = row->flags[0];
				g = row->flags[1];
				b = row->flags[2];
			}
			if (!blip->texture) continue;
			uint64_t y = nat_float((float)(position / 2160.0));
			if (blip->overlay) {
				pad_preview_sprite(UI_PREVIEW_BLIP_DICTIONARY, blip->overlay, x, y, UINT64_C(0x3c59999a),
				                   UINT64_C(0x3cc16c17), r, g, b);
				r = g = b = 255;
			}
			pad_preview_sprite(UI_PREVIEW_BLIP_DICTIONARY, blip->texture, x, y, UINT64_C(0x3c59999a),
			                   UINT64_C(0x3cc16c17), r, g, b);
		}
	}
	if ((unsigned)page > 10 || !(UINT32_C(1) << page & UINT32_C(0x680)) || selected < 0 || selected >= total) return;
	uint64_t x = UINT64_C(0x3f23cccd), y = UINT64_C(0x3ead097b);
	if (page == 7) {
		int n = g_blipSorted ? g_blipOrder[selected] : selected;
		const BlipSpriteRow* blip = &gta6_blip_sprites[n];
		if (!blip->texture) return;
		if (blip->overlay)
			pad_preview_sprite(UI_PREVIEW_BLIP_DICTIONARY, blip->overlay, x, y, UINT64_C(0x3e06eeef),
			                   UINT64_C(0x3e6fe1a9), 255, 255, 255);
		pad_preview_sprite(UI_PREVIEW_BLIP_DICTIONARY, blip->texture, x, y, UINT64_C(0x3e06eeef), UINT64_C(0x3e6fe1a9),
		                   255, 255, 255);
	} else {
		const ImageDictRow* dict = &kImgDicts[g_imgDict];
		const ImageTextureRow* tex = &kImgTex[dict->first + selected];
		double w = 506.0, h = 506.0;
		if (tex->width < tex->height)
			w *= (double)tex->width / tex->height;
		else
			h *= (double)tex->height / tex->width;
		pad_preview_sprite((uint64_t)dict->hash | (uint64_t)dict->label_hash << 32, tex->hash, x, y,
		                   nat_float((float)(w / 3840.0)), nat_float((float)(h / 2160.0)), 255, 255, 255);
	}
}
