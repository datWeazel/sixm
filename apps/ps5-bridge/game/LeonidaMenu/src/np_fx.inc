/* XEL port, step 2: carries out np_fx.h. Off unless switches.txt has "xel_fx"; names on map marks also need "mark_names".
 * Addresses: tools/ps5-natives-merged.tsv; argument places and the marker object checked in the PS5's own code (saved pages,
 * 2026-12-18). Report 0x62 EFFECTS twice a second while in use, 0x63 CARRIED every 3 s while weapons are asked after. */
#include "np_fx.h"
#define NPX_CREATE_MARKER 0x6f8fc90u   /* 3EE3A8EDB00C611A (marker object) int: 0 refused */
#define NPX_REMOVE_MARKER 0x6f902c0u   /* AD5DE3C4D6CD6A2C (int) */
#define NPX_SET_BLIP_SPRITE 0x7114a60u /* F812ADA38B08B2CD (int, Hash, BOOL) */
#define NPX_MAX_PASSENGERS 0x71ab1d0u  /* EA19D1F9563AA0E3 (car) int */
#define NPX_PED_IN_SEAT 0x719caf0u     /* 8F49AC9944BF22DD (car, int) ped */
#define NPX_LEAVE 0x7125e90u           /* 5B6F41FD2C24319E TASK_LEAVE_VEHICLE (ped, car, int, Entity, Any, int) */
#define NPX_WEAPON_GUID 0x718ca90u     /* A71ADD9A96D61DDE (ped, u32[4]*, int place 0-17, int) BOOL */
#define NPX_WEAPON_REMOVE 0x7188ca0u   /* 6E7EEB7AAE3C48EA (ped, u32[4]*, Hash) */
#define NPX_GROUND_PROBE 0x71739e0u    /* as teleport_state.inc: (Vector3, 1, float*) BOOL */
#define NPX_PLACES 18
static NpxMarks s_xm;
static NpxGrounds s_xg;
static NpxSeat s_xs;
static NpxWeapon s_xw;
static struct { uint32_t hash; int32_t h; float p[3]; int retry; float ground; uint8_t beam, grounded; } s_xmLive[NPX_MARKS];
static struct { NpxGround g; int32_t h; int retry; } s_xgLive[NPX_GROUND];
static int s_xLogs, s_xTick, s_xMade, s_xGMade;

static void fx_log(const char* what, int v) { if (s_xLogs++ < 120) { char* q = ps(s_buf, "np: "); q = ps(q, what); pd(q, v); duo_log(s_buf); } }

/* the game's marker object: first word -> its type's table, whose +10h is the type's id (read in the PS5's CREATE_MARKER) */
static int32_t fx_marker(uint64_t type, const void* fields, int len)
{
	uint64_t table[3] = {0, 0, type};
	uint8_t buf[0x80] __attribute__((aligned(16))) = {0};
	uint8_t* o = buf + 8;
	uint64_t t = (uint64_t)(uintptr_t)table;
	__builtin_memcpy(o, &t, 8);
	__builtin_memcpy(o + 8, fields, (unsigned)len);
	return (int32_t)nat_call(NPX_CREATE_MARKER, (uint64_t[]){(uint64_t)(uintptr_t)o}, 1);
}
static int32_t fx_ground_make(const NpxGround* g)
{
	uint8_t f[0x58] = {0}; /* from +8 on */
	float p[4] = {g->p[0], g->p[1], g->p[2], 0}, r[4] = {g->r[0], g->r[1], g->r[2], 0}, s[4] = {g->scale, g->scale, g->scale, 1.f};
	__builtin_memcpy(f, &g->model, 4);
	__builtin_memcpy(f + 0x10, p, 16);
	__builtin_memcpy(f + 0x20, &g->colour, 4);
	__builtin_memcpy(f + 0x30, r, 16);
	__builtin_memcpy(f + 0x40, s, 16);
	__builtin_memcpy(f + 0x50, &g->alpha, 4);
	return fx_marker(0x5BEAAD65474B79D6ull, f, 0x54);
}
static int32_t fx_beam_make(float x, float y, float z, int finish)
{
	uint8_t f[0x58] = {0};
	float p[4] = {x, y, z, 0};
	__builtin_memcpy(f, p, 16);
	f[0x10] = (uint8_t)finish; f[0x11] = 1; f[0x12] = 1; /* no trigger of its own; the beam */
	return fx_marker(0xE13A804E0E7E7522ull, f, 0x58);
}

/* A blip's name. The title asks a text object (+18h: its provider) for the C string. M13a crashed here: it had the PC's
 * provider, whose 4th method is asked; the PS5's code (0x3c78af0) calls the one at +40h of the table, the 9th. */
typedef struct { const uintptr_t* methods; const char* text; } FxText;
static const char* fx_text(const FxText* t, uint64_t unused) { (void)unused; return t->text; }
static void fx_label(int32_t h, const char* text)
{
	uintptr_t methods[16];
	for (int i = 0; i < 16; ++i) methods[i] = (uintptr_t)fx_text;
	FxText t = {methods, text};
	uint64_t object[4] = {0, 0, 0, (uint64_t)(uintptr_t)&t};
	nat_call(NP_BLIP_SET_LABEL, (uint64_t[]){(uint64_t)(uint32_t)h, (uint64_t)(uintptr_t)object}, 2);
}
static int fx_blip_is(int32_t h) { return (nat_call(NP_DOES_BLIP_EXIST, (uint64_t[]){(uint64_t)(uint32_t)h}, 1) & 0xff) != 0; }
static void fx_mark_drop(int i)
{
	int32_t h = s_xmLive[i].h;
	if (h) {
		if (s_xmLive[i].beam) nat_call(NPX_REMOVE_MARKER, (uint64_t[]){(uint64_t)(uint32_t)h}, 1);
		else blip_kill(h);
	}
	s_xmLive[i].h = 0; s_xmLive[i].hash = 0; s_xmLive[i].retry = 0;
}
static int fx_marks_live(void) { int n = 0; for (int i = 0; i < NPX_MARKS; ++i) n += s_xmLive[i].h != 0; return n; }
static void fx_marks_tick(int frame, const NativeVector3* me)
{
	if (s_xm.any && npx_old(frame, s_xm.at)) {
		int left = 0;
		for (int i = 0; i < NPX_MARKS && left < 8; ++i) if (s_xmLive[i].h) { fx_mark_drop(i); left++; }
		if (!left) { s_xm.any = s_xm.ready = 0; s_xm.total = s_xm.got = 0; fx_log("map marks gone (the bridge went quiet) ", 0); }
		return;
	}
	if (!s_xm.any || !s_xm.ready) return; /* half a list: the old ones stand */
	int work = 0;
	for (int i = 0; i < NPX_MARKS && work < 4; ++i) {
		const NpxMark* m = i < s_xm.total ? &s_xm.m[i] : 0;
		__typeof__(&s_xmLive[0]) L = &s_xmLive[i];
		if (!m) { if (L->h) { fx_mark_drop(i); work++; } continue; }
		uint32_t hash = npx_hash(m);
		float z = m->p[2];
		int moved = L->p[0] != m->p[0] || L->p[1] != m->p[1] || (L->p[2] != m->p[2]);
		if (L->h && (L->hash != hash || (moved && m->beam))) { fx_mark_drop(i); work++; }
		if (m->beam) { /* on the ground under it, once that is loaded (PC looks 1 m above to 5 m below) */
			if (moved) L->grounded = 0;
			float dx = m->p[0] - me->x, dy = m->p[1] - me->y;
			if (!L->grounded && dx * dx + dy * dy < 250.f * 250.f && (frame + i) % 15 == 0) {
				float g = 0;
				int ok = (nat_call(NPX_GROUND_PROBE, (uint64_t[]){vxy(m->p[0], m->p[1]), fs(m->p[2] + 1.f), 1, (uint64_t)(uintptr_t)&g}, 4) & 0xff) != 0;
				if (ok && g <= m->p[2] + 1.f && g >= m->p[2] - 5.f) { L->grounded = 1; L->ground = g; if (L->h) fx_mark_drop(i); work++; }
			}
			if (L->grounded) z = L->ground;
		}
		if (L->h) {
			if (moved) { nat_call(NP_SET_BLIP_COORDS, (uint64_t[]){(uint64_t)(uint32_t)L->h, vxy(m->p[0], m->p[1]), fs(m->p[2])}, 3); __builtin_memcpy(L->p, m->p, 12); work++; }
			else if (!m->beam && frame % NPX_MARKS == i && !fx_blip_is(L->h)) { L->h = 0; L->retry = frame + 60; } /* the game took it away */
			continue;
		}
		if (L->retry && frame < L->retry && L->retry - frame <= 60) continue;
		work++;
		int32_t h;
		if (m->beam) h = fx_beam_make(m->p[0], m->p[1], z, m->beam == 2);
		else {
			h = (int32_t)nat_call(NP_BLIP_ADD_FOR_COORDS, (uint64_t[]){m->style, vxy(m->p[0], m->p[1]), fs(m->p[2])}, 3);
			if (h && !fx_blip_is(h)) h = 0;
			if (h) {
				if (m->sprite) nat_call(NPX_SET_BLIP_SPRITE, (uint64_t[]){(uint64_t)(uint32_t)h, m->sprite, 1}, 3);
				if (m->tint) nat_call(NP_BLIP_ADD_MODIFIER, (uint64_t[]){(uint64_t)(uint32_t)h, m->tint}, 2);
				if (m->len && (npt_sw() & NPS_MARK_NAMES)) fx_label(h, m->label);
			}
		}
		L->h = h; L->beam = m->beam != 0; L->hash = hash; L->retry = h ? 0 : frame + 60;
		__builtin_memcpy(L->p, m->p, 12);
		if (s_xMade++ < 6 || !h) fx_log(m->beam ? "checkpoint made, handle " : "map mark made, handle ", h);
	}
}
static int fx_same(const NpxGround* a, const NpxGround* b) { const uint32_t *x = (const uint32_t*)(const void*)a, *y = (const uint32_t*)(const void*)b; for (int i = 0; i < 10; ++i) if (x[i] != y[i]) return 0; return 1; }
static void fx_ground_drop(int i) { if (s_xgLive[i].h) nat_call(NPX_REMOVE_MARKER, (uint64_t[]){(uint64_t)(uint32_t)s_xgLive[i].h}, 1); s_xgLive[i].h = 0; s_xgLive[i].retry = 0; }
static int fx_ground_live(void) { int n = 0; for (int i = 0; i < NPX_GROUND; ++i) n += s_xgLive[i].h != 0; return n; }
static void fx_ground_tick(int frame)
{
	if (s_xg.n && npx_old(frame, s_xg.at)) s_xg.n = 0;
	int n = g_ui_active ? 0 : s_xg.n, made = 0; /* not over the map and menus, as on PC */
	uint32_t have = 0;
	for (int i = 0; i < NPX_GROUND; ++i) {
		if (!s_xgLive[i].h && !s_xgLive[i].retry) continue;
		int k = 0;
		while (k < n && (have & 1u << k || !fx_same(&s_xg.g[k], &s_xgLive[i].g))) ++k;
		if (k == n) { fx_ground_drop(i); continue; } /* no longer wanted, or changed */
		if (!s_xgLive[i].h && (frame >= s_xgLive[i].retry || s_xgLive[i].retry - frame > 60)) { s_xgLive[i].retry = 0; continue; } /* refused before: again */
		have |= 1u << k;
	}
	for (int k = 0; k < n && made < 4; ++k) {
		if (have & 1u << k) continue;
		int i = 0;
		while (i < NPX_GROUND && (s_xgLive[i].h || s_xgLive[i].retry)) ++i;
		if (i == NPX_GROUND) break;
		s_xgLive[i].g = s_xg.g[k];
		s_xgLive[i].h = fx_ground_make(&s_xg.g[k]);
		s_xgLive[i].retry = s_xgLive[i].h ? 0 : frame + 60;
		made++;
		if (s_xGMade++ < 6 || !s_xgLive[i].h) fx_log("ground marker made, handle ", s_xgLive[i].h);
	}
}
/* the entity of a shared car: one the server had us make, or the one another player's puppet sits in (both our own making) */
static int fx_car(uint32_t id, uint64_t* e)
{
	for (int i = 0; i < PN_SRV_MAX; ++i) if (s_pnCar[i].st == 3 && s_pnCar[i].id == id) { e[0] = s_pnCar[i].e[0]; e[1] = s_pnCar[i].e[1]; return ent_exists(e); }
	for (int i = 0; i < NP_MAXP; ++i) if (s_p[i].seen && (s_p[i].vState == 2 || s_p[i].vState == 4) && s_p[i].seatParent == id) { e[0] = s_p[i].veh[0]; e[1] = s_p[i].veh[1]; return ent_exists(e); }
	return 0;
}
static void fx_seat_tick(int frame, const uint64_t* me)
{
	NpxSeat* s = &s_xs;
	if (s->live && npx_old(frame, s->at)) { s->live = 0; s->action = 0; }
	if (!s->live || !s->action || s->done || frame < s->tryAt) return;
	s->tryAt = frame + 15;
	if (s->action == 1) {
		s->done = 1;
		NativeResult in = nat_result(NATIVE_GET_VEHICLE_PED_IS_IN, (uint64_t[]){me[0], me[1], 0}, 3);
		if (!(in.slot[0] | in.slot[1])) return;
		nat_call(NPX_LEAVE, (uint64_t[]){me[0], me[1], in.slot[0], in.slot[1], 0, 0, 0, 0, 0}, 9);
		fx_log("a script has our player leave the car, serial ", s->serial);
		return;
	}
	uint64_t car[2];
	if (!fx_car(s->car, car)) { s->result = 3; return; }
	int pass = (int)(int32_t)nat_call(NPX_MAX_PASSENGERS, (uint64_t[]){car[0], car[1]}, 2);
	if (pass < 0) pass = 0;
	if (pass > NPX_SEATS - 1) pass = NPX_SEATS - 1;
	uint8_t who[NPX_SEATS] = {0};
	for (int k = -1; k < pass; ++k) {
		NativeResult p = nat_result(NPX_PED_IN_SEAT, (uint64_t[]){car[0], car[1], (uint64_t)(int64_t)k}, 3);
		who[k + 1] = !(p.slot[0] | p.slot[1]) ? 0 : p.slot[0] == me[0] && p.slot[1] == me[1] ? 2 : 1;
	}
	int at = npx_seat_pick(s->seat, who, pass, s->taken);
	if (at == -10) { s->result = 1; s->done = 1; fx_log("a script's seat taken, serial ", s->serial); }
	else if (at == -11) { s->result = 2; s->done = 1; fx_log("no such seat in that car, serial ", s->serial); }
	else if (at == -12) s->result = 4;
	else nat_call(NP_SET_PED_INTO_VEHICLE, (uint64_t[]){me[0], me[1], car[0], car[1], (uint64_t)(int64_t)at}, 5);
}
static uint32_t fx_weapon_at(const uint64_t* me, int at)
{
	uint64_t out[2] __attribute__((aligned(16))) = {0, 0};
	if (!(nat_call(NP_GET_CURRENT_PED_WEAPON, (uint64_t[]){me[0], me[1], (uint64_t)(uintptr_t)out, (uint64_t)at, 0}, 5) & 0xff)) return 0;
	return (uint32_t)out[0];
}
static void fx_weapon_tick(int frame, const uint64_t* me)
{
	NpxWeapon* w = &s_xw;
	if (w->live && npx_old(frame, w->at)) { w->live = 0; w->ask = 0; }
	if (!w->live) return;
	if (w->ask) {
		uint32_t hash = w->ask;
		w->ask = 0; w->result = 2;
		NativeResult in = nat_result(NATIVE_GET_VEHICLE_PED_IS_IN, (uint64_t[]){me[0], me[1], 0}, 3);
		if ((in.slot[0] | in.slot[1]) || (nat_call(NP_IS_ENTITY_DEAD, (uint64_t[]){me[0], me[1]}, 2) & 0xff) || hash == NP_UNARMED) w->result = 3;
		else for (int at = 0; at < NPX_PLACES; ++at) {
			if (fx_weapon_at(me, at) != hash) continue;
			uint32_t guid[8] __attribute__((aligned(16))) = {0};
			w->result = 3;
			if (nat_call(NPX_WEAPON_GUID, (uint64_t[]){me[0], me[1], (uint64_t)(uintptr_t)guid, (uint64_t)at, 0}, 5) & 0xff) {
				nat_call(NPX_WEAPON_REMOVE, (uint64_t[]){me[0], me[1], (uint64_t)(uintptr_t)guid, 0}, 4);
				w->result = 1;
			}
			break;
		}
		fx_log("a script takes a weapon: 1 taken, 2 not carried, 3 refused: ", w->result);
		w->lookAt = frame + 10;
	}
	if (frame < w->lookAt && w->lookAt - frame <= 90) return;
	w->lookAt = frame + 90;
	uint8_t m[9 + 4 * NPX_PLACES] = {'S', 'X', 'B', '1', 0x63};
	uint32_t list[NPX_PLACES];
	int n = 0;
	for (int at = 0; at < NPX_PLACES; ++at) {
		uint32_t h = fx_weapon_at(me, at);
		if (!h || h == NP_UNARMED) continue;
		int k = 0;
		while (k < n && list[k] != h) ++k;
		if (k == n) list[n++] = h;
	}
	m[5] = (uint8_t)n;
	__builtin_memcpy(m + 9, list, (unsigned)(4 * n));
	send_to_loader(m, 9 + 4 * n);
}
static int fx_cmd(const uint8_t* b, int n, int frame) /* 1: one of ours */
{
	if (b[5] < 57 || b[5] > 60) return 0;
	if (!(npt_sw() & (NPS_XEL_FX | (b[5] == 60 ? NPS_XEL_WEAPON : 0)))) { static int said; if (!said++) duo_log("np: a script's marks, markers, seats or weapons: off (no XEL server; switches.txt xel_fx turns them on)"); return 1; }
	int ok = b[5] == 57 ? npx_marks_take(&s_xm, b, n, frame) : b[5] == 58 ? npx_ground_take(&s_xg, b, n, frame) : b[5] == 59 ? npx_seat_take(&s_xs, b, n, frame) : npx_weapon_take(&s_xw, b, n, frame);
	if (!ok) s_bad++;
	return 1;
}
static void fx2_tick(int frame) /* also after the bridge went: takes everything away */
{
	if (!(s_xm.any | s_xg.n | s_xs.live | s_xw.live) && !fx_ground_live()) return;
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	if (!(me.slot[0] | me.slot[1])) return;
	NativeVector3 at = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){me.slot[0], me.slot[1], 1}, 3);
	fx_marks_tick(frame, &at);
	fx_ground_tick(frame);
	if (!s_stallFrom) { fx_seat_tick(frame, me.slot); fx_weapon_tick(frame, me.slot); }
	if (!s_linked || !s_myId || (frame - s_xTick < 15 && frame >= s_xTick)) return;
	s_xTick = frame;
	uint8_t m[13] = {'S', 'X', 'B', '1', 0x62, (uint8_t)(s_xm.ready ? s_xm.serial : s_xm.serial - 1), (uint8_t)fx_marks_live(), (uint8_t)fx_ground_live(), s_xs.serial, s_xs.result, s_xw.serial, s_xw.result, 0};
	send_to_loader(m, 13);
}
