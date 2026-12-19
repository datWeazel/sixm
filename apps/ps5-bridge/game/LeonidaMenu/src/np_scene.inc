/* XEL port, step 5: carries out np_scene.h (CMD 63, 64; reports 0x67, 0x68). Off unless switches.txt has "xel_scene". Argument
 * places checked in the PS5's own code (saved pages, 2026-12-18). Placed people come from the spawner the characters of other
 * players use (teleport_model.inc, request 5), one at a time with them, and go the same way (ped_delete). */
#include "np_scene.h"
#define NPSC_CREATE 0x6f1bc70u     /* 15B993B9A8320786 CREATE_CAMERA (Hash, BOOL) int */
#define NPSC_DESTROY 0x6f18540u    /* 2802AEBA DESTROY_CAM (int, BOOL) */
#define NPSC_EXISTS 0x6f18ac0u     /* 89B028FB DOES_CAM_EXIST (int) */
#define NPSC_RENDER 0x6f1a040u     /* 1B6BD1B0 RENDER_SCRIPT_CAMS (BOOL on, BOOL ease, int ms, BOOL, BOOL, int) */
#define NPSC_ACTIVE 0x6f18c30u     /* 9EC7FF37 SET_CAM_ACTIVE (int, BOOL) */
#define NPSC_COORD 0x6f18860u      /* 611B6219 SET_CAM_COORD (int, Vector3, BOOL) */
#define NPSC_ROT 0x6f19430u        /* F52878E6 SET_CAM_ROT (int, Vector3 radians, int order, BOOL) */
#define NPSC_FOV 0x6f18400u        /* 77262BD6 SET_CAM_FOV (int, float degrees) */
#define NPSC_SEE_AT 0x6f1b410u     /* 13D4BE90ACAD1FDA GET_FINAL_RENDERED_CAM_COORD () Vector3 */
#define NPSC_SEE_ROT 0x6f1a600u    /* 7A22D9359FD97A42 GET_FINAL_RENDERED_CAM_ROT (int order) Vector3 */
#define NPSC_SEE_FOV 0x6f1a5a0u    /* E1AF7095FB508868 GET_FINAL_RENDERED_CAM_FOV () float */
#define NPSC_VISIBLE 0x6f60110u    /* 37B27ED0E86B4B03 SET_ENTITY_VISIBLE (Entity, BOOL) */
#define NPSC_RAGDOLL 0x703ed40u    /* A95AB1D54ED7C88F SET_PED_CAN_RAGDOLL (Entity, BOOL) */
#define NPSC_SCRIPTED 0x19286a9u   /* joaat("DEFAULT_SCRIPTED_CAMERA"); as duo.c's CAM_DEFAULT_SCRIPTED */
int duo_tp_active(void);
extern uint32_t g_mdlWant, g_mdlLook, g_mdlOwnLook; extern uint8_t g_mdlAny; extern uint64_t g_mdlOwn[2];
static NpScene s_sc; static NpPeople s_pe; static NpscHide s_hi;
static uint8_t s_scGen;
static int s_scCam, s_scShown, s_scTry, s_scLogs, s_scTick, s_scPTick, s_scOutCam, s_scOutAt;
static uint32_t s_scPSaid;
static void sc_log(const char* what, int v) { if (s_scLogs++ < 400) { char* q = ps(s_buf, "np: scene: "); q = ps(q, what); pd(q, v); duo_log(s_buf); } }
static uint64_t sc_i(int v) { return (uint64_t)(uint32_t)v; }

/* ---- camera ---- */
/* The game books a camera, and the wish to see script cameras, on the script whose thread runs at that moment (read at 0x561a70,
 * 0x2cd14d0), and our frames come by under different ones: a plain "render off" or "destroy" from another script does nothing
 * and says nothing, and the first camera came back for good. So: off for all scripts (5th argument), destroyed wherever it is
 * booked (2nd argument), and out of the active list first, which goes by the camera alone. */
static int s_scOutTry, s_scEnd, s_scEndN; static float s_scAt[3];
static int sc_exists(int c) { return (nat_call(NPSC_EXISTS, (uint64_t[]){sc_i(c)}, 1) & 0xff) != 0; }
static void sc_off(int ms) { nat_call(NPSC_RENDER, (uint64_t[]){0, ms > 0, sc_i(ms), 1, 1, 0}, 6); }
static void sc_destroy(int c) { nat_call(NPSC_ACTIVE, (uint64_t[]){sc_i(c), 0}, 2); nat_call(NPSC_DESTROY, (uint64_t[]){sc_i(c), 1}, 2); }
static void sc_out_end(int last) /* asked each frame until it is really gone; last: a newer one needs the place */
{
	if (!s_scOutCam) return;
	int there = sc_exists(s_scOutCam);
	if (there && s_scOutTry++ < 30) { sc_destroy(s_scOutCam); if (!last) return; there = sc_exists(s_scOutCam); }
	sc_log(there ? "a camera is still there, not seen: " : "camera gone ", s_scOutCam);
	s_scOutCam = 0;
}
static void sc_check(int frame) /* a third of a second after the end: is the view still where our camera stood? */
{
	if (!s_scEnd || frame < s_scEnd) return;
	s_scEnd = 0;
	NativeVector3 a = nat_vec3(NPSC_SEE_AT, (uint64_t[]){0}, 0);
	float x = a.x - s_scAt[0], y = a.y - s_scAt[1], z = a.z - s_scAt[2], d = x * x + y * y + z * z;
	if (d < .0025f && s_scEndN++ < 8) { sc_log("STUCK: the view is still our camera's, off again ", s_scEndN); sc_off(0); s_scEnd = frame + 10; return; }
	sc_log("the view after the end, cm from our camera ", d < 1e8f ? (int)(__builtin_sqrtf(d) * 100.f) : -1);
}
static void sc_camera(int frame)
{
	if (s_scOutCam && (frame >= s_scOutAt || frame < s_scOutAt - 400)) sc_out_end(0);
	if (!s_scCam) sc_check(frame);
	if (!s_sc.on || (s_scCam && s_scGen != s_sc.gen)) {
		if (!s_scCam) return;
		if (s_sc.on) s_sc.outMs = 0;
		if (s_scShown) sc_off(s_sc.outMs);
		if (!s_sc.outMs) nat_call(NPSC_ACTIVE, (uint64_t[]){sc_i(s_scCam), 0}, 2);
		sc_log("the game's camera again, ms ", s_sc.outMs);
		sc_out_end(1);
		s_scOutCam = s_scCam; s_scOutTry = 0; s_scOutAt = frame + s_sc.outMs * 30 / 1000 + 3;
		s_scEnd = s_scShown ? s_scOutAt + 10 : 0; s_scEndN = 0;
		s_scCam = 0; s_scShown = 0;
		if (!s_sc.on) return;
		s_scTry = frame;
	}
	if (s_scCam && !sc_exists(s_scCam)) { sc_log("the game took the camera away ", s_scCam); s_scCam = 0; s_scShown = 0; }
	if (!s_scCam) {
		if (frame < s_scTry && frame > s_scTry - 60) return;
		s_scTry = frame + 15;
		int c = (int)(int32_t)nat_call(NPSC_CREATE, (uint64_t[]){NPSC_SCRIPTED, 1}, 2);
		sc_log("camera made, handle ", c);
		if (c == -1 || c == 0) return;
		s_scCam = c; s_scShown = 0; s_scGen = s_sc.gen;
	}
	if (!s_scShown) {
		s_sc.eased = 0;
		if (s_sc.easeMs > 0) { /* from the game's own view */
			NativeVector3 a = nat_vec3(NPSC_SEE_AT, (uint64_t[]){0}, 0), r = nat_vec3(NPSC_SEE_ROT, (uint64_t[]){2}, 1);
			if (npsc_num(a.x, 100000.f) && npsc_num(a.y, 100000.f) && npsc_num(a.z, 100000.f) && npsc_num(r.x, 100.f) && npsc_num(r.z, 100.f)) {
				s_sc.from = (NpscShot){a.x, a.y, a.z, r.x, r.z, s_sc.to.fov}; s_sc.eased = 1;
			}
		}
		s_sc.since = frame;
	}
	NpscShot c = npsc_now(&s_sc, frame);
	s_scAt[0] = c.x; s_scAt[1] = c.y; s_scAt[2] = c.z;
	nat_call(NPSC_COORD, (uint64_t[]){sc_i(s_scCam), vxy(c.x, c.y), fs(c.z), 0}, 4);
	nat_call(NPSC_ROT, (uint64_t[]){sc_i(s_scCam), vxy(c.pitch, 0.f), fs(c.heading), 2, 0}, 5);
	nat_call(NPSC_FOV, (uint64_t[]){sc_i(s_scCam), fs(c.fov)}, 2);
	if (!s_scShown) {
		nat_call(NPSC_ACTIVE, (uint64_t[]){sc_i(s_scCam), 1}, 2);
		nat_call(NPSC_RENDER, (uint64_t[]){1, 0, 0, 1, 0, 0}, 6);
		s_scShown = 1;
	}
}

/* ---- our player ---- */
static void sc_tell(const uint64_t* e, int on, int all)
{
	nat_call(NPSC_VISIBLE, (uint64_t[]){e[0], e[1], (uint64_t)on, 0}, 4);
	if (!all) return;
	nat_call(NP_SET_COLLISION, (uint64_t[]){e[0], e[1], (uint64_t)on, 0, 0}, 5);
	nat_call(NP_FREEZE, (uint64_t[]){e[0], e[1], (uint64_t)!on}, 3);
}
static void sc_me(int frame, const uint64_t* me)
{
	static const uint64_t nobody[2];
	if (!s_sc.hide && !s_hi.on && s_sc.face == s_sc.faceDone) return;
	int free = 0;
	if (ent_exists(me) && !duo_tp_active() && !s_fxWait && !(s_fxWant & 2) && !(nat_call(NP_IS_ENTITY_DEAD, (uint64_t[]){me[0], me[1]}, 2) & 0xff)) {
		NativeResult in = nat_result(NATIVE_GET_VEHICLE_PED_IS_IN, (uint64_t[]){me[0], me[1], 0}, 3);
		free = !(in.slot[0] | in.slot[1]);
	}
	if (s_sc.face != s_sc.faceDone) {
		s_sc.faceDone = s_sc.face;
		if (free) nat_call(NP_SET_ENTITY_HEADING, (uint64_t[]){me[0], me[1], fs(s_sc.faceTo)}, 3);
		sc_log(free ? "our player turned " : "our player not turned (car, dead or moving) ", s_sc.face);
	}
	if (duo_tp_active() && s_sc.hide) return; /* a teleport holds the player itself */
	int was = s_hi.on, act = npsc_hide(&s_hi, s_sc.hide, free ? me : nobody, frame);
	if (act == 1) { sc_tell(s_hi.ped, 0, 1); if (!was) sc_log("our player hidden ", 1); }
	else if (act == 2) {
		/* the story body waits underground while we wear another: seen again, but it must not fall (np_mods.inc) */
		int parked = s_hi.ped[0] == s_fxHomePed[0] && s_hi.ped[1] == s_fxHomePed[1] && (me[0] != s_hi.ped[0] || me[1] != s_hi.ped[1]);
		if (ent_exists(s_hi.ped)) sc_tell(s_hi.ped, 1, !parked);
		s_hi.on = 0;
		sc_log("our player seen again ", 1);
	}
}

/* ---- people ---- */
static uint64_t s_scModel; static int s_scAsked, s_scFrame;
static int sc_idle(void) { return s_spawnFor == -1 && !g_npSpawnBusy && !s_fxWait && !(s_fxWant & 1) && duo_mdl_idle(); }
static void sc_make(const NpscWant* w, int plain)
{
	__builtin_memcpy(&s_scModel, w->model, 8);
	g_npHash = s_scModel;
	g_npPos[0] = w->p[0]; g_npPos[1] = w->p[1]; g_npPos[2] = w->p[2];
	g_mdlWant = plain ? 0 : w->look; g_mdlAny = !g_mdlWant;
	g_npSpawnBusy = 1; s_spawnFor = -3; /* ours: puppets_tick waits */
	s_scAsked = s_scFrame;
	duo_mdl_request_puppet();
}
static int sc_made(const NpscWant* w, uint64_t* e, uint32_t* look)
{
	int r = 0;
	if (duo_mdl_result(e)) {
		NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
		r = -1;
		if (ent_exists(e) && (e[0] != me.slot[0] || e[1] != me.slot[1]) && nat_call(NP_GET_ENTITY_MODEL, (uint64_t[]){e[0], e[1]}, 2) == s_scModel) {
			NativeVector3 c = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){e[0], e[1], 1}, 3);
			float x = c.x - g_npPos[0], y = c.y - g_npPos[1], z = c.z - g_npPos[2];
			if (x * x + y * y + z * z < 9.f) r = 1;
		}
		*look = g_mdlLook;
		sc_log(r > 0 ? "a person is here, look " : "what came is not the person asked for: left alone ", (int)*look);
	} else if ((s_scFrame - s_scAsked > 3 && duo_mdl_idle()) || s_scFrame - s_scAsked > 1200 || s_scFrame < s_scAsked) { r = -1; sc_log("no person came for look ", (int)w->look); }
	if (r) { s_spawnFor = -1; g_npSpawnBusy = 0; }
	return r;
}
static void sc_settle(const uint64_t* e, const NpscWant* w)
{
	nat_call(NP_SET_MISSION, (uint64_t[]){e[0], e[1], 1, 1}, 4);
	nat_call(NP_BLOCK_EVENTS, (uint64_t[]){e[0], e[1], 1}, 3);
	nat_call(NP_KEEP_TASK, (uint64_t[]){e[0], e[1], 1}, 3);
	nat_call(NP_FLEE_ATTR, (uint64_t[]){e[0], e[1], 0, 0}, 4);
	nat_call(NP_SET_INVINCIBLE, (uint64_t[]){e[0], e[1], 1}, 3);
	nat_call(NPSC_RAGDOLL, (uint64_t[]){e[0], e[1], 0}, 3);
	nat_call(NP_SET_ENTITY_HEADING, (uint64_t[]){e[0], e[1], fs(w->heading)}, 3);
}
static void sc_hold(const uint64_t* e, const NpscWant* w)
{
	nat_call(NP_SET_ENTITY_HEADING, (uint64_t[]){e[0], e[1], fs(w->heading)}, 3);
	nat_call(NP_FREEZE, (uint64_t[]){e[0], e[1], 1}, 3);
}
static void sc_aside(const uint64_t* e) /* frozen first: without collision it would fall */
{
	nat_call(NP_FREEZE, (uint64_t[]){e[0], e[1], 1}, 3);
	nat_call(NP_SET_COLLISION, (uint64_t[]){e[0], e[1], 0, 0, 0}, 5);
}
static void sc_gone(const uint64_t* e)
{
	if (ped_delete(e)) return;
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	if (e[0] == me.slot[0] && e[1] == me.slot[1]) return;
	sc_aside(e);
	NativeVector3 c = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){e[0], e[1], 1}, 3);
	nat_call(NP_SET_ENTITY_POS, (uint64_t[]){e[0], e[1], vxy(c.x, c.y), fs(c.z - 50.f), 0, 0, 0, 0}, 8);
	release(e, "np: scene: a person not deletable, handed back underground", 0);
}
static int sc_here(const uint64_t* e) { return ent_exists(e) != 0; }
static const NpscGame s_scGame = {sc_idle, sc_make, sc_made, sc_here, sc_settle, sc_hold, sc_aside, sc_gone};

static int scene_cmd(const uint8_t* b, int n, int frame)
{
	if (b[5] != 63 && b[5] != 64) return 0;
	if (!(npt_sw() & NPS_XEL_SCENE)) { static int said; if (!said++) duo_log("np: a script's camera or people: off (switches.txt xel_scene turns them on)"); return 1; }
	if (!(b[5] == 63 ? npsc_take(&s_sc, b, n, frame, s_scShown) : npsc_people_take(&s_pe, b, n, frame, &s_scGame))) s_bad++;
	return 1;
}
static void scene_tick(int frame) /* also after the bridge went: undoes everything */
{
	int on = (npt_sw() & NPS_XEL_SCENE) != 0; /* off: only what is still to be undone */
	s_scFrame = frame;
	npsc_quiet(&s_sc, frame);
	int busy = npsc_busy(&s_pe), due = on && s_linked && (frame - s_scTick >= 6 || frame < s_scTick);
	if (!busy && !due && !s_sc.live && !s_scCam && !s_scOutCam && !s_scEnd && !s_hi.on) return;
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	sc_camera(frame);
	sc_me(frame, me.slot);
	if (busy) {
		int ok = ent_exists(me.slot) && !s_stallFrom && frame >= s_graceUntil && !duo_tp_active();
		NativeVector3 c = {0};
		if (ok) c = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){me.slot[0], me.slot[1], 1}, 3);
		npsc_people(&s_pe, (float[]){c.x, c.y, c.z}, ok, frame, &s_scGame);
	}
	if (due) { /* u8 1 our camera shows, 2 hidden; u8 camera, u8 turn; f32 x y z pitch heading fov; u64 our model, u32 its look */
		s_scTick = frame;
		uint8_t m[44] = {'S', 'X', 'B', '1', 0x67, (uint8_t)(s_scShown | s_hi.on << 1), s_sc.serial, s_sc.faceDone};
		NativeVector3 a = nat_vec3(NPSC_SEE_AT, (uint64_t[]){0}, 0), r = nat_vec3(NPSC_SEE_ROT, (uint64_t[]){2}, 1);
		union { uint64_t u; float f; } fov = {nat_call(NPSC_SEE_FOV, (uint64_t[]){0}, 0)};
		float v[6] = {a.x, a.y, a.z, r.x, r.z, fov.f};
		__builtin_memcpy(m + 8, v, 24);
		if (ent_exists(me.slot)) {
			uint64_t model = nat_call(NP_GET_ENTITY_MODEL, (uint64_t[]){me.slot[0], me.slot[1]}, 2);
			__builtin_memcpy(m + 32, &model, 8);
			if (g_mdlOwn[0] == me.slot[0] && g_mdlOwn[1] == me.slot[1]) __builtin_memcpy(m + 40, &g_mdlOwnLook, 4);
		}
		send_to_loader(m, 44);
	}
	if (on && s_linked && s_pe.any) { /* u8 the list it has, u8 n, u8 0, n x (u8 state 0-3, u32 look) */
		uint8_t m[8 + 5 * NPSC_PEOPLE] = {'S', 'X', 'B', '1', 0x68, s_pe.serial, s_pe.n};
		uint32_t h = 2166136261u;
		for (int i = 0; i < s_pe.n; ++i) { m[8 + 5 * i] = s_pe.one[i].st; __builtin_memcpy(m + 9 + 5 * i, &s_pe.one[i].look, 4); }
		for (int i = 5; i < 8 + 5 * s_pe.n; ++i) h = (h ^ m[i]) * 16777619u;
		if (h != s_scPSaid || frame - s_scPTick >= 15 || frame < s_scPTick) { s_scPSaid = h; s_scPTick = frame; send_to_loader(m, 8 + 5 * s_pe.n); }
	}
}
