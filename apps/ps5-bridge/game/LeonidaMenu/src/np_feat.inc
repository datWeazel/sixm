/* XEL port, step 10: carries out np_feat.h. CMD 66: what the server we are on needs; answered with 0x69. CMD 67: a weapon
 * taken out by the server's `weapons` resource, on our own player only; the hand-over is the one the puppets use. */
static NpTake s_tk;
static int s_tkTick, s_tkLogs;
static uint32_t s_tkSaid = ~0u;
static int feat_cmd(const uint8_t* b, int n, int frame)
{
	if (b[5] == 66) {
		if (!npf_take(&s_xf, b, n, frame)) { s_bad++; return 1; }
		NpTrace* t = npt();
		int never = !t || (t->h.sw & NPS_NO_XEL);
		uint8_t m[9] = {'S', 'X', 'B', '1', 0x69, (uint8_t)!never, never ? 0 : (uint8_t)s_xf.mask, (uint8_t)(never ? 0 : NPF_ALL), 0};
		send_to_loader(m, 9);
		return 1;
	}
	if (b[5] != 67) return 0;
	if (npt_sw() & (NPS_XEL_FX | NPS_XEL_WEAPON)) { if (!npk_take(&s_tk, b, n, frame)) s_bad++; }
	return 1;
}
static void take_tick(int frame)
{
	if (!s_tk.run || s_stallFrom) return;
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	NpkSees v = {{me.slot[0], me.slot[1]}, 0, 0, 0};
	const uint64_t* e = v.me;
	if (ent_exists(e) && !duo_tp_active() && !(nat_call(NP_IS_ENTITY_DEAD, (uint64_t[]){e[0], e[1]}, 2) & 0xff)
	    && (int32_t)(uint32_t)nat_call(NP_GET_ENTITY_HEALTH, (uint64_t[]){e[0], e[1]}, 2) > 0) {
		NativeResult in = nat_result(NATIVE_GET_VEHICLE_PED_IS_IN, (uint64_t[]){e[0], e[1], 0}, 3);
		v.can = !(in.slot[0] | in.slot[1]);
	}
	uint32_t w = s_tk.hash;
	if (v.can) {
		v.held = fx_weapon_at(e, 0) == w;
		if (!v.held) v.has = (nat_call(NP_HAS_WEAPON, (uint64_t[]){e[0], e[1], w, 0, 0}, 5) & 0xff) != 0;
	}
	int act = npk_step(&s_tk, &v, frame);
	if (act == NPK_GIVE) {
		if (!(nat_call(NP_IS_WEAPON_VALID, (uint64_t[]){w}, 1) & 0xff)) npk_end(&s_tk, NPK_NOT_COME);
		else {
			npt_step(NPT_WEAPON_GIVE, 0, w, 0);
			if (s_tkLogs++ < 60) { char* q = ps(s_buf, "np: a script gives us weapon "); px32(q, w); duo_log(s_buf); } /* before the call: a crash shows where */
			nat_call(NP_GIVE_WEAPON_DESC, (uint64_t[]){e[0], e[1], 0, 0, w, 0, 0, 0, 0, NP_RESULT_BOX}, 10); /* no ammo asked for, as on PC */
		}
	} else if (act == NPK_SELECT) {
		npt_step(NPT_WEAPON_SET, 0, w, 0);
		nat_call(NP_SET_CURRENT_WEAPON, (uint64_t[]){e[0], e[1], w, 1, 0, 0, 0, 0}, 8);
	}
	if (!s_tk.run) {
		s_xw.lookAt = frame; /* what is carried, at once: it can be dropped again right away */
		if (s_tkLogs++ < 60) { char* q = ps(s_buf, "np: a script's weapon: 1 in hand, 2 not come, 3 not in hand, 4 not on foot, 5 another body: "); pd(q, s_tk.state); duo_log(s_buf); }
	}
}
/* what the mask no longer has is undone by each part itself, as when the bridge went; here only told at once */
static void feat_tick(int frame)
{
	static uint32_t was;
	static int on;
	npf_quiet(&s_xf, frame);
	uint32_t is = npt_sw(), gone = was & ~is;
	was = is;
	if ((s_xf.mask != 0) != on) { on = !on; duo_log(is & NPS_NO_XEL ? "np: xel features asked for, but switches.txt says no_xel" : on ? "np: xel features on" : "np: xel features off"); }
	if (gone & (NPS_XEL_FX)) s_xm.at = s_xg.at = s_xs.at = frame - NPX_LIFE - 1;
	if ((gone & (NPS_XEL_FX | NPS_XEL_WEAPON)) && !(is & (NPS_XEL_FX | NPS_XEL_WEAPON))) { s_xw.at = frame - NPX_LIFE - 1; s_tk.run = 0; }
	if (gone & NPS_XEL_ANIM) s_an.at = frame - NPA_QUIET - 1;
	if (gone & NPS_XEL_SCENE) { s_sc.at = frame - NPSC_LIFE - 1; s_pe.at = frame - NPSC_LIFE - 1; }
	if (gone & NPS_XEL_HEALTH) s_hl.heard = hl_now() - NPH_QUIET - 1;
	if (gone & NPS_PNUT_CARS) pn_car_clear();
	take_tick(frame);
	uint32_t say = s_tk.serial | (uint32_t)s_tk.state << 8 | (uint32_t)s_tk.run << 16;
	if (!s_tk.any || !s_linked || !(is & (NPS_XEL_FX | NPS_XEL_WEAPON)) || (say == s_tkSaid && frame - s_tkTick < 30 && frame >= s_tkTick)) return;
	s_tkSaid = say; s_tkTick = frame;
	uint8_t m[8] = {'S', 'X', 'B', '1', 0x6a, s_tk.serial, s_tk.run ? NPK_WAIT : s_tk.state, 0};
	send_to_loader(m, 8);
}
