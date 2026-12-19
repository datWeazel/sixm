#include "globals.h"
#include "natives.h"
#include "noclothing.h"
#include "runtime.h"
#include "tables.h"
#include "teleport.h"
#include "visual.h"
#include "offsets.h"

// Inlined into script_hook at every tick site that queues a raw sound hash
// (0xe1d, 0x174d, 0x1b03, 0x1ca1, 0x2365, 0x345f, 0x421b). runtime.c keeps the
// same body out of line as sound_hash/sound, so mirror it here to keep the
// per-site hash immediates in script_hook.
static inline void hook_sound(uint32_t hash)
{
	for (int i = 0; i < 4; ++i)
		if (!g_sndQueue[i]) {
			g_sndQueue[i] = hash;
			g_sndDue[i] = (uint32_t)g_frame + 2;
			return;
		}
	((void (*)(uintptr_t, uint32_t, uint32_t, int, int, float))(uintptr_t)GAME_PLAY_SOUND)(
	    GAME_SOUND_MANAGER, hash, GAME_SOUND_BANK, 0, 0, -100.0f);
}

// inlined into script_hook @ 0x5d8–0xb69
static void suppress_controls(const uint32_t* controls, size_t count)
{
	for (size_t i = 0; i < count; ++i) {
		uint32_t control = controls[i];
		if (control == 0x877f1027 || control == 0x8cffe0a1 || control == 0x08bd758c || control == 0x37cdd50f ||
		    control == 0x4989fc43 || control == 0x78114ab3)
			continue;
		nat2(NATIVE_0x11D6124E121B891A, 0, control);
	}
}

/* M15b: while a server script holds the controller, the d-pad and face buttons are kept from the game */
void np_suppress_menu(void)
{
	suppress_controls(GTA6_CTL_DPAD_UP, 21);
	suppress_controls(GTA6_CTL_DPAD_DOWN, 16);
	suppress_controls(GTA6_CTL_DPAD_LEFT, 34);
	suppress_controls(GTA6_CTL_DPAD_RIGHT, 38);
	suppress_controls(GTA6_CTL_SQUARE, 58);
	suppress_controls(GTA6_CTL_CIRCLE, 47);
	suppress_controls(GTA6_CTL_CROSS, 54);
}

// inlined into script_hook @ 0x35a–0x466
static void script_sounds(void)
{
#pragma clang loop unroll(disable)
	for (unsigned i = 0; i < 4; ++i) {
		if (g_sndQueue[i] && (int32_t)((uint32_t)g_frame - g_sndDue[i]) >= 0) {
			((void (*)(float, uintptr_t, uint32_t, uint32_t, int, int))(uintptr_t)GAME_PLAY_SOUND)(
			    -100.0f, 0x0d12ad40u, g_sndQueue[i], 0xc39b8368u, 0, 0);
			dbg_log(5, 0);
			g_sndQueue[i] = 0;
		}
	}
}

// inlined into script_hook @ 0x51c, 0x57e, 0xb6a, 0xc47, 0xc82, 0xcee, 0xd56
static inline uintptr_t hud_if_ready(void)
{
	uintptr_t hud = *(volatile uintptr_t*)(uintptr_t)GAME_HUD_OBJECT;
	return hud && *(volatile uint8_t*)(uintptr_t)GAME_HUD_READY ? hud : 0;
}

// inlined into script_hook @ 0x4b6–0xeae (sound queue tail @ 0xe1d)
static void notification_request(void)
{
	int request = g_nfReq;
	if (!request) return;
	g_nfReq = 0;
	union {
		uint64_t q[24];
		uint32_t d[48];
		uint8_t b[192];
	} data = {0};
	switch (request) {
	case 1: {
		uintptr_t hud = hud_if_ready();
		if (hud)
			((void (*)(uintptr_t, const char*))(uintptr_t)GAME_HELP_TEXT)(
			    hud,
			    "Leonida help text ~BLIP_EMOJI_THUMBS_UP~~n~Press ~INPUT_FRONTEND_ACCEPT~ ~o~orange~s~ ~b~bold~b~");
		break;
	}
	case 2: {
		uintptr_t hud = hud_if_ready();
		if (hud) {
			data.q[10] = (uintptr_t)"Leonida timed help: 10 s ~BLIP_EMOJI_FIRE~";
			data.d[11] = 0xede11bcf;
			data.q[8] = UINT64_C(0x4120000000000004);
			((void (*)(uintptr_t, void*))(uintptr_t)GAME_TIMED_HELP)(hud, &data);
		}
		break;
	}
	case 3: {
		uintptr_t hud = hud_if_ready();
		if (hud)
			((void (*)(uintptr_t, const char*))(uintptr_t)GAME_TICKER_TEXT)(
			    hud, "Leonida ticker: our own text in the game feed");
		break;
	}
	case 4:
	case 5:
	case 6: {
		uintptr_t hud = hud_if_ready();
		if (hud) {
			data.q[0] = 0xa4fb3d0;
			data.q[2] = 0xa4e36d0;
			data.b[0x7d] = 1;
			data.q[16] = 0x0fffffff;
			data.q[18] = (uintptr_t)"Leonida toast";
			data.q[20] = (uintptr_t)"Second line ~INPUT_FRONTEND_ACCEPT~ ~BLIP_EMOJI_FIRE~";
			data.d[11] = request == 4 ? 0x33104e7c : request == 5 ? 0xfdeccf42 : 0x9840eeb7;
			data.q[8] = UINT64_C(0x410000000000000c);
			((void (*)(uintptr_t, void*))(uintptr_t)GAME_TOAST)(hud, &data);
		}
		break;
	}
	case 7: {
		uintptr_t hud = hud_if_ready();
		if (hud) {
			data.q[10] = (uintptr_t)"Leonida game update banner";
			data.d[22] = 0x6ed20db5;
			data.q[8] = UINT64_C(0x40c0000000000003);
			data.d[11] = 0;
			((void (*)(uintptr_t, void*))(uintptr_t)GAME_NOTIFICATION_BANNER)(hud, &data);
		}
		break;
	}
	case 8: {
		uintptr_t hud = hud_if_ready();
		if (hud) {
			data.q[11] = (uintptr_t)"LEONIDA";
			data.q[12] = (uintptr_t)"Central message with our own text";
			data.q[8] = UINT64_C(0x40c0000000000001);
			data.d[11] = 0;
			((void (*)(uintptr_t, void*))(uintptr_t)GAME_CENTRAL_MESSAGE)(hud, &data);
		}
		break;
	}
	case 9: {
		uintptr_t manager = *(volatile uintptr_t*)(uintptr_t)GAME_OBJECTIVE_MANAGER;
		if (manager) {
			((void (*)(uintptr_t, const char*))(uintptr_t)GAME_OBJECTIVE_TEXT)(
			    manager, "Leonida objective: ~o~our own text~s~ at the bottom");
			nat1(NATIVE_0x2138E9FF1666FAAD, 0);
		}
		break;
	}
	case 10:
		nat1(NATIVE_0xD462AAF772414BFB, 4);
		nat0(NATIVE_0xD884BE07200F2BE8);
		break;
	}
	hook_sound(0x45021b6f);
}

// 0x15790
void esp_line(float x0, float y0, float x1, float y1, int color, unsigned alpha)
{
	float dx = x1 - x0, dy = y1 - y0;
	float length;
	float square = __builtin_fmaf(dx, dx, dy * dy);
	__asm__("sqrtss %1, %0" : "=x"(length) : "x"(square));
	if (length < 0.0005f || x0 < -2.0f || x0 > 3.0f || x1 < -2.0f || x1 > 3.0f || y0 < -2.0f || y0 > 3.0f ||
	    y1 < -2.0f || y1 > 3.0f || g_espLeft <= 0)
		return;

	float nx = dx / length, ny = dy / length * 0.5625f;
	float width_square = __builtin_fmaf(nx, nx, ny * ny);
	float width;
	__asm__("sqrtss %1, %0" : "=x"(width) : "x"(width_square));
	width *= (float)g_espPx / 2160.0f;
	float x = (x0 + x1) * 0.5f, y = (y0 + y1) * 0.5f;
	if (g_espOrg >= 0) {
		x -= g_espOrgXY[0];
		y -= g_espOrgXY[1];
	}

	float ax = __builtin_fabsf(dx), ay = __builtin_fabsf(dy);
	float hi = ax > ay ? ax : ay, lo = ax < ay ? ax : ay;
	float angle = 0.0f;
	if (hi != 0.0f) {
		float t = lo / hi, t2 = t * t;
		angle = (((((t2 * -0.0117212f + 0.05265332f) * t2 - 0.11643287f) * t2 + 0.19354346f) * t2 - 0.33262348f) * t2 +
		         0.99997723f) *
		        t;
		if (ax < ay) angle = 1.5707964f - angle;
		if (dx < 0.0f) angle = 3.1415927f - angle;
		if (dy > 0.0f) angle = -angle;
	}

	const EspRgbRow* rgb = &kEspRgb[color];
	uint64_t args[10] = {
	    UINT64_MAX, nat_float(x), nat_float(y), nat_float(length), nat_float(width), nat_float(angle), rgb->r,
	    rgb->g,     rgb->b,       alpha};
	int buffer = (*(volatile uint8_t*)(uintptr_t)GAME_FRAME_BUFFER_INDEX & 1) != 0;
	uintptr_t base = buffer ? GAME_DRAW_BUFFER_1 : GAME_DRAW_BUFFER_0;
	volatile uint32_t* count = (volatile uint32_t*)(uintptr_t)(buffer ? GAME_DRAW_COUNT_1 : GAME_DRAW_COUNT_0);
	uint32_t before = *count;
	(void)nat_call(NATIVE_0xC55C0C33D58CEC75, args, 10);
	if (g_espOrg >= 0 && before < 400 && *count == before + 1)
		*(volatile int32_t*)(base + (uintptr_t)before * 0x50 + 0x30) = g_espOrg;
	--g_espLeft;
}

#include "hook_world.inc"
#include "hook_vehicle.inc"
/* M15b54-pnut: a server car the spawner's own search missed (HW: the car came, but phase 2 never matched it): the nearest
 * vehicle of `model` within r m of (x, y), not the player's own car. Returns 1 with its handle in e. *other: the model of the
 * nearest vehicle of any model there (for the log: tells whether the model field itself differs). */
int duo_veh_find(uint64_t model, float x, float y, float r, uint64_t* e, uint64_t* other)
{
	*other = 0;
	uint8_t* pool = *(uint8_t**)(uintptr_t)GAME_VEHICLE_POOL;
	if (!pool) return 0;
	uint32_t count = *(uint32_t*)(pool + 0xc), stride = *(uint32_t*)(pool + 8);
	uint32_t* flags = *(uint32_t**)(pool + 0x20);
	if (count > 4096 || !flags || !*(uint8_t**)pool) return 0;
	Entity mine = veh_player_car();
	float best = r * r, bestAny = r * r;
	int found = 0;
	uint8_t* vehicle = *(uint8_t**)pool;
	for (uint32_t i = 0; i < count; ++i, vehicle += stride) {
		if ((flags[i] & 0x1ffff) != 0x1ffff) continue;
		uint8_t* info = *(uint8_t**)(vehicle + 0x20);
		if (!info) continue;
		uint64_t h[2] = {0, 0};
		((void (*)(void*, uint64_t*, int))(uintptr_t)GAME_HANDLE_FROM_ENTITY)(vehicle, h, 2);
		if (!(h[0] | h[1]) || (h[0] == mine.slot[0] && h[1] == mine.slot[1])) continue;
		NativeVector3 c;
		veh_coords((Entity){{h[0], h[1]}}, &c);
		float dx = c.x - x, dy = c.y - y, d2 = dx * dx + dy * dy;
		uint64_t m = *(uint64_t*)(info + 0x60);
		if (d2 < bestAny) { bestAny = d2; *other = m; }
		if (m == model && d2 < best && veh_whole(vehicle)) { best = d2; e[0] = h[0]; e[1] = h[1]; found = 1; }
	}
	return found;
}
#include "hook_esp.inc"

// 0x1d0
void duo_tick(int frame);
void netplay_tick(int frame); /* M13a */
void scripthost_tick(int frame); /* M15b75 */
void script_hook(void)
{
	if (!g_args || g_scriptFrame == g_frame) return;
	g_scriptFrame = g_frame;
	unsigned log_pos = (unsigned)__atomic_fetch_add(&g_hookPos, 1, __ATOMIC_SEQ_CST);
	g_hookLog[log_pos & 63] = 'S';
	if (g_dbgOn == 2) dbg_log(8, 0);

	g_ui_active = (uint32_t)nat0(NATIVE_0x720E1FEEB8C2F549) != 0;
#if DUO_MENU
	if (g_open && !g_ui_active) {
		suppress_controls(GTA6_CTL_DPAD_UP, 21);
		suppress_controls(GTA6_CTL_DPAD_DOWN, 16);
		suppress_controls(GTA6_CTL_DPAD_LEFT, 34);
		suppress_controls(GTA6_CTL_DPAD_RIGHT, 38);
		suppress_controls(GTA6_CTL_SQUARE, 58);
		suppress_controls(GTA6_CTL_CIRCLE, 47);
		suppress_controls(GTA6_CTL_CROSS, 54);
	}
	script_sounds();
#endif
	teleport_tick();
#if DUO_MENU
	hello_tick();
	notification_request();
	flood_tick();
	water_tick();
	wind_tick();
	postfx_tick();
	time_tick();
#endif
	veh_spawn_tick(); /* FasterMP's cars too */
#if DUO_MENU
	veh_item_tick();
	veh_look_tick();
	esp_tick();
	noclothing_tick();
	visual_tick();
#endif
	duo_tick(g_frame);
	netplay_tick(g_frame);
	scripthost_tick(g_frame); /* M15b75: script mods beside FasterMP */

	if (g_args->probe_trigger == 1) run_probe(g_args);
	if (g_reqUi) {
		g_reqUi = 0;
		nat1(NATIVE_0x4B9BA7B224E42F80, UINT64_C(0xf12c8d5e71c5119b));
		nat1(NATIVE_0x4B9BA7B224E42F80, UINT64_C(0x97af5e91d0cf2a75));
	}
	uint64_t dict = g_reqTxd;
	if (dict) {
		g_reqTxd = 0;
		nat1(NATIVE_0x4B9BA7B224E42F80, dict);
	}
}
