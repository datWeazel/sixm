/* XEL port: switches.txt "panel_text": gives the panels to the HUD hook (panel_text.c) and says who draws them. The
 * rectangles (panel_draw) do it whenever the HUD hook can't: no HUD, fields not made, a list that doesn't fit. */
#include "panel_text.h"
#include "np_text.h"
extern PtlSwap g_ptSwap;
extern int32_t g_ui_active, g_open;
/* s_ptUp: the HUD movie draws the panels; s_ptHide: nobody does, a menu is open */
static void ptp_net(int frame)
{
	static int since, seen, still, logs, was, mode, gen = -1;
	static int stuck;
	static uint32_t serial, done;
	static uint8_t fits = 1;
	int on = (npt_sw() & NPS_PANEL_TEXT) != 0;
	if (!on && !mode) { s_ptWant = 0; return; }
	int live = on && s_linked && frame - s_linkSeen <= 300, menu = g_ui_active || g_open;
	s_ptHide = live && menu;
	int want = !live ? PTL_GONE : menu || s_ime || !((s_pan[0].on && s_pan[0].nrows) || (s_pan[1].on && s_pan[1].nrows)) ? PTL_HIDDEN : PTL_SHOWN;
	s_ptWant = want == PTL_SHOWN;
	if (want != mode || (want == PTL_SHOWN && gen != s_panGen)) {
		if (want != mode) since = frame;
		mode = want; gen = s_panGen;
		fits = (uint8_t)ptl_make(ptl_back(&g_ptSwap), &s_pan[0], &s_pan[1], want, ++serial);
		ptl_give(&g_ptSwap);
		if (!fits && logs < 40) { ++logs; duo_log("np: panel text: too much for it, drawn with rectangles"); }
	}
	int t = PT_READ(ticks), state = PT_READ(state);
	static int told;
	if (live && (frame - told >= 60 || frame < told)) { /* 0x66 UI: 1: the panels are HUD text, so longer words fit */
		told = frame;
		uint8_t m[8] = {'S', 'X', 'B', '1', 0x66, state >= 0, 0, 0};
		send_to_loader(m, 8);
	}
	still = t == seen ? still + 1 : 0;
	seen = t;
	int ok = want == PTL_SHOWN && fits && state >= 0 && still <= 3;
	/* 15 frames to make the fields; once up, later lists replace the old one in place, unless none gets done for as long */
	uint32_t now = PT_READ(serial);
	stuck = now == serial || now != done ? 0 : stuck + 1;
	done = now;
	s_ptUp = ok && (frame - since < 15 || (s_ptUp ? stuck <= 15 : now == serial));
	int is = want != PTL_SHOWN ? state == 2 && want == PTL_GONE ? 3 : 0 : !s_ptUp ? 2 : now == serial ? 1 : was;
	if (is != was) {
		was = is;
		if (is && logs < 40) { ++logs; duo_log(is == 1 ? "np: panel text: shown by the HUD movie" : is == 3 ? "np: panel text: fields removed" : state < 0 ? "np: panel text: fields NOT made, rectangles instead" : "np: panel text: the HUD movie can't, rectangles instead"); }
	}
}
/* the fade (np_fade.inc) while the HUD movie shows the panels: its cover stands under them, the rectangle would stand
 * over them. 1: no rectangle needed. Each stays until the other is there, so the picture never flashes through. */
static int pt_cover(int dark)
{
	static int rects;
	int shown = s_ptUp && PT_READ(state) == 1;
	if (dark && shown) { PT_WRITE(dark, dark); rects = 0; return PT_READ(cover) > 0; }
	if (!dark || ++rects > 3) PT_WRITE(dark, 0);
	return 0;
}
