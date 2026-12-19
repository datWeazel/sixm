/* M15b43m: server mods (CMD SKIN=1, TELEPORT=2). Named, checked, rate-limited; latest request wins.
 * Applied at most once per 90 frames, never while stalled or in the 3 s grace. switches.txt "no_server_fx" turns it off. */
int duo_fx_skin(uint64_t hash, uint64_t now, int again, uint32_t look);
int duo_fx_tp(float x, float y, float z, int ground);
static uint64_t s_fxSkin; static float s_fxTp[3]; static uint8_t s_fxTpGround;
static uint8_t s_fxAgain; /* XEL port: byte 14 of CMD 1: made again although it is the model we have (its clothes come off) */
static uint32_t s_fxLook; /* XEL port: bytes 15-18 of CMD 1: the key of the look (skin.set's preset), 0 none asked */
static uint8_t s_fxWant; /* bit 1 skin, bit 2 teleport */
static int32_t s_fxTick = -1000, s_fxTries, s_fxDone, s_fxBad;
/* M15b47m: the menu's become() keeps the old body (moved 1.5 m aside) and its DELETE_PED fails on the PS5 (M13d).
 * After a server skin: the first (story) body is parked like a puppet (50 m down, frozen, no collision) and kept for the
 * reset; any other old body is deleted the puppet way (mission, DELETE_PED, DELETE_ENTITY, else handed back underground). */
static uint64_t s_fxOld[2], s_fxHomePed[2];
static int32_t s_fxWait;
static void fx_cleanup(int frame, const uint64_t* me)
{
	if (!duo_mdl_idle() || !(me[0] | me[1])) { if (frame - s_fxWait > 600) s_fxWait = 0; return; }
	uint64_t o[2] = {s_fxOld[0], s_fxOld[1]};
	if (me[0] == o[0] && me[1] == o[1]) { if (frame - s_fxWait > 600) { s_fxWait = 0; duo_log("np: server skin: no swap happened"); } return; }
	s_fxWait = 0;
	/* M15b73: whatever body it is now, it must be able to move (a body we parked earlier is frozen) */
	nat_call(NP_FREEZE, (uint64_t[]){me[0], me[1], 0}, 3);
	nat_call(NP_SET_COLLISION, (uint64_t[]){me[0], me[1], 1, 0, 0}, 5);
	if (me[0] == s_fxHomePed[0] && me[1] == s_fxHomePed[1]) { /* back in the story body */
		duo_log("np: server skin: story body back");
	}
	if (!ent_exists(o)) return;
	if (o[0] == s_fxHomePed[0] && o[1] == s_fxHomePed[1]) {
		NativeVector3 c = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){o[0], o[1], 1}, 3);
		nat_call(NP_CLEAR_TASKS_NOW, (uint64_t[]){o[0], o[1], 0, 0}, 4);
		nat_call(NP_SET_COLLISION, (uint64_t[]){o[0], o[1], 0, 0, 0}, 5);
		nat_call(NP_FREEZE, (uint64_t[]){o[0], o[1], 1}, 3);
		nat_call(NP_SET_ENTITY_POS, (uint64_t[]){o[0], o[1], vxy(c.x, c.y), fs(c.z - 50.f), 0, 0, 0, 0}, 8);
		duo_log("np: server skin: story body parked");
		return;
	}
	if (ped_delete(o)) { duo_log("np: server skin: old body deleted"); return; }
	NativeVector3 c = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){o[0], o[1], 1}, 3);
	nat_call(NP_SET_COLLISION, (uint64_t[]){o[0], o[1], 0, 0, 0}, 5);
	nat_call(NP_FREEZE, (uint64_t[]){o[0], o[1], 1}, 3);
	nat_call(NP_SET_ENTITY_POS, (uint64_t[]){o[0], o[1], vxy(c.x, c.y), fs(c.z - 50.f), 0, 0, 0, 0}, 8);
	release(o, "np: server skin: old body not deletable, handed back underground", 0);
}
static void fx_take(const uint8_t* b, int n)
{
	if (npt_sw() & NPS_NO_SERVER_FX) { if (++s_fxBad <= 3) duo_log("np: server fx off (switches no_server_fx)"); return; }
	if (b[5] == 1 && n >= 14) { uint64_t was = s_fxSkin; __builtin_memcpy(&s_fxSkin, b + 6, 8); s_fxAgain = s_fxSkin && ((n >= 15 && b[14] == 1) || (s_fxAgain && (s_fxWant & 1) && was == s_fxSkin)); s_fxLook = n >= 19 ? u32at(b + 15) : 0; s_fxWant |= 1; s_fxTries = 0; return; }
	if (b[5] == 2 && n >= 18) {
		float v[3]; __builtin_memcpy(v, b + 6, 12);
		for (int i = 0; i < 3; ++i) if (!(v[i] > -100000.f && v[i] < 100000.f)) { s_fxBad++; duo_log("np: server teleport refused (not a place)"); return; }
		__builtin_memcpy(s_fxTp, v, 12); s_fxTpGround = n >= 19 && b[18] == 1; /* M15b73 */ s_fxWant |= 2; s_fxTries = 0; return;
	}
	s_fxBad++;
}
static void fx_tick(int frame, const uint64_t* me)
{
	if (s_fxWait) { fx_cleanup(frame, me); return; }
	if (!s_fxWant || (s_stallFrom && s_linked) || frame < s_graceUntil || frame - s_fxTick < 90) return;
	s_fxTick = frame;
	int bit = (s_fxWant & 2) ? 2 : 1, r; /* teleport first, then skin */
	if (bit == 2) {
		r = duo_fx_tp(s_fxTp[0], s_fxTp[1], s_fxTp[2], s_fxTpGround);
		npt_step(NPT_FX_TP, 0, (uint32_t)(int32_t)s_fxTp[0], (uint32_t)(int32_t)s_fxTp[1]);
	} else {
		if (!(me[0] | me[1])) return;
		uint64_t now = nat_call(NP_GET_ENTITY_MODEL, (uint64_t[]){me[0], me[1]}, 2);
		r = duo_fx_skin(s_fxSkin, now, s_fxAgain, s_fxSkin ? s_fxLook : 0);
		if (r == 1) {
			if (!(s_fxHomePed[0] | s_fxHomePed[1])) { s_fxHomePed[0] = me[0]; s_fxHomePed[1] = me[1]; }
			s_fxOld[0] = me[0]; s_fxOld[1] = me[1]; s_fxWait = frame ? frame : 1;
		}
		npt_step(NPT_FX_SKIN, 0, (uint32_t)(s_fxSkin >> 32), (uint32_t)s_fxSkin);
	}
	if (r == -1 && ++s_fxTries < 20) return; /* busy: again in 3 s, up to a minute */
	if (bit == 1) s_fxAgain = 0;
	s_fxWant &= (uint8_t)~bit; s_fxTries = 0; s_fxDone++;
	char* q = ps(s_buf, bit == 2 ? "np: server teleport " : "np: server skin ");
	ps(q, r == 1 ? "started" : r == 0 ? "already that model" : r == -2 ? "refused (model not in the menu's list)" : "gave up (busy for a minute)");
	duo_log(s_buf);
}
/* M15b72: the bridge is gone: no server's body is kept (a later join sends its own again) */
static void fx_home(void)
{
	s_fxWant = 0;
	if (!s_fxSkin) return;
	s_fxSkin = 0; s_fxAgain = 0; s_fxWant = 1; s_fxTries = 0;
	duo_log("np: server skin: the server is gone, back to the story body");
}
