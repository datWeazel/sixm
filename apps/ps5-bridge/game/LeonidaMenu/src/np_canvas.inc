/* XEL port, PC look: CMD 68 (a slot's drawing) and 69 (what is seen) to the HUD hook (canvas.c), and the answer 0x6C:
 * u8 state (0 not yet, 1 ready, 255 can't), u8 slots, u8 0, then u16 hash of each slot. A menu of the game's or ours: hidden. */
#include "np_canvas.h"
extern NpcShare g_cv;
static int s_cvAt = -100000, s_cvTick;
static uint8_t s_cvMode;
static int cv_cmd(const uint8_t* b, int n, int frame)
{
	if (b[5] == 68) { if ((npt_sw() & NPS_PANEL_TEXT) && !npc_take(&g_cv, b, n)) s_bad++; return 1; }
	if (b[5] != 69) return 0;
	if (!(npt_sw() & NPS_PANEL_TEXT)) return 1;
	uint8_t m[19];
	if (n < 19 || b[6] > 2) { s_bad++; return 1; }
	__builtin_memcpy(m, b, 19);
	s_cvMode = b[6]; s_cvAt = frame;
	if (m[6] == 2 && (g_ui_active || g_open || s_ime)) m[6] = 1;
	npc_see(&g_cv, m, 19);
	return 1;
}
static void cv_net(int frame)
{
	static uint32_t said;
	static int was, saw;
	int live = s_linked && (npt_sw() & NPS_PANEL_TEXT) && frame - s_cvAt <= NPC_LIFE && frame >= s_cvAt;
	if (!live) { if (s_cvMode || g_cv.mode) { s_cvMode = 0; __atomic_store_n(&g_cv.mode, 0, __ATOMIC_RELEASE); duo_log("np: canvas: gone"); was = 0; } return; }
	int mode = s_cvMode == 2 && (g_ui_active || g_open || s_ime) ? 1 : s_cvMode;
	if (mode != g_cv.mode) __atomic_store_n(&g_cv.mode, mode, __ATOMIC_RELEASE);
	int state = __atomic_load_n(&g_cv.state, __ATOMIC_ACQUIRE);
	if (state != was) { was = state; duo_log(state < 0 ? "np: canvas: shapes NOT made" : state ? "np: canvas: shapes ready" : "np: canvas: no shapes yet"); }
	uint8_t m[8 + 2 * NPC_SLOTS] = {'S', 'X', 'B', '1', 0x6c, (uint8_t)state, NPC_SLOTS, 0};
	uint32_t h = (uint32_t)state + 7;
	for (int i = 0; i < NPC_SLOTS; ++i) { uint16_t d = __atomic_load_n(&g_cv.done[i], __ATOMIC_ACQUIRE); __builtin_memcpy(m + 8 + 2 * i, &d, 2); h = (h ^ d) * 16777619u; }
	if (h == said && frame - s_cvTick < 30 && frame >= s_cvTick) return;
	if (h != said && frame == saw) return;
	saw = frame; said = h; s_cvTick = frame;
	send_to_loader(m, (int)sizeof m);
}
