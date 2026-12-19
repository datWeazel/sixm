/* M15b72: CMD 71 WEAR, clothes a script puts on our own player (u8 serial, u64 model, u8 n, n x (u32 item, u32 variant);
 * sent each second, n 0 = nothing), through the looks code above. Only ever on a body the server gave (np_mods.inc): the
 * story body's clothes are part of the player's save, so it is never dressed. The clothes go with that body.
 * The report (type 0x6B, twice a second): u8 serial, u8 state (0 waiting, 1 on, 2 failed, 3 story body), u8 items taken. */
static uint32_t s_wrHash; static uint8_t s_wrSerial; static int32_t s_wrAt, s_wrTick; static uint64_t s_wrPed[2];
static void wear_take(const uint8_t* b, int n, int frame)
{
	if (n < 16 || b[15] > 32 || n != 16 + 8 * b[15]) { s_bad++; return; }
	if (npt_sw() & NPS_NO_SERVER_FX) return;
	s_wrSerial = b[6]; s_wrAt = frame;
	uint32_t h = 2166136261u;
	for (int i = 7; i < n; ++i) h = (h ^ b[i]) * 16777619u;
	if (h == s_wrHash) return;
	s_wrHash = h;
	NpPeer* p = &s_ofMe;
	__builtin_memcpy(&p->lkModel, b + 7, 8);
	for (uint32_t i = 0; i < b[15]; ++i) { p->lk[i][0] = u32at(b + 16 + 8 * i); p->lk[i][1] = u32at(b + 20 + 8 * i); }
	p->lkN = b[15]; p->oState = 0; p->oFails = 0; p->oTick = frame - 90; s_ofMeGot = 0;
	char* q = ps(s_buf, "np: wear: new clothes asked, items "); pd(q, b[15]); duo_log(s_buf);
}
/* may our player be dressed now? the story body: never */
static int wear_ready(const uint64_t* me)
{
	NpPeer* p = &s_ofMe;
	if (!p->lkN || !(me[0] | me[1]) || s_fxWait || (s_fxWant & 1)) return 0;
	if (!(s_fxHomePed[0] | s_fxHomePed[1]) || (me[0] == s_fxHomePed[0] && me[1] == s_fxHomePed[1])) return 0;
	if (me[0] != s_wrPed[0] || me[1] != s_wrPed[1]) { s_wrPed[0] = me[0]; s_wrPed[1] = me[1]; p->oState = 0; p->oFails = 0; s_ofMeGot = 0; } /* a new body comes bare of them */
	if (p->oState) return 0;
	if (nat_call(NP_GET_ENTITY_MODEL, (uint64_t[]){me[0], me[1]}, 2) != p->lkModel) return 0;
	if (nat_call(NP_IS_ENTITY_DEAD, (uint64_t[]){me[0], me[1]}, 2) & 0xff) return 0;
	NativeResult in = nat_result(NATIVE_GET_VEHICLE_PED_IS_IN, (uint64_t[]){me[0], me[1], 0}, 3);
	return !(in.slot[0] | in.slot[1]);
}
static void wear_tick(int frame)
{
	NpPeer* p = &s_ofMe;
	if (!s_wrHash) return;
	if (frame - s_wrAt > 150 || frame < s_wrAt) { p->lkN = 0; s_wrHash = 0; return; } /* the bridge is gone: nothing more is put on */
	if (!s_linked || !s_myId || (frame - s_wrTick < 15 && frame >= s_wrTick)) return;
	s_wrTick = frame;
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	int story = !(s_fxHomePed[0] | s_fxHomePed[1]) || (me.slot[0] == s_fxHomePed[0] && me.slot[1] == s_fxHomePed[1]);
	uint8_t m[8] = {'S', 'X', 'B', '1', 0x6B, s_wrSerial, (uint8_t)(story ? 3 : p->oState), s_ofMeGot};
	send_to_loader(m, 8);
}
