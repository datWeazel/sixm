/* M15b66: CMD 55 WANTED, and the report WANTED (type 0x60, PS5 -> bridge: u8 level, u8 max, u8 being arrested).
 * Natives from natives_named.tsv; ped = the player's own. */
#define NPW_GET_LEVEL 0x6fb9b40u   /* F6740262543ACD06 GET_PLAYER_WANTED_LEVEL (Entity) int */
#define NPW_RAISE_LEVEL 0x6fb9f60u /* 88C97E5E37D82C5F (Entity, int): only ever up */
#define NPW_CLEAR_LEVEL 0x6fbad60u /* 6D738559B1B46693 CLEAR_PLAYER_WANTED_LEVEL (Entity) */
#define NPW_GET_MAX 0x6fbbb20u     /* 1D4867B52FB3052E GET_MAX_WANTED_LEVEL () int */
#define NPW_SET_MAX 0x6fbbea0u     /* 11DC91E6D75B42D3 SET_MAX_WANTED_LEVEL (int) */
#define NPW_DISABLE 0x6fbf3e0u     /* C6E004E4798B2EC7 _SET_DISABLE_PLAYER_WANTED_LEVEL (Entity, BOOL) */
#define NPW_IGNORE 0x6fba9d0u      /* 3CDC5451252F7504 SET_POLICE_IGNORE_PLAYER (Entity, BOOL) */
#define NPW_ARRESTED 0x6fba640u    /* 9C3A7C8B37E7C516 IS_PLAYER_BEING_ARRESTED (Entity, BOOL) */
#define NPW_SCORE 0x6fb9c60u      /* B7E09B7422A029FE GET_WANTED_SCORE (Entity) int */
static NpWanted s_w = {-1, -1, -1, -1, 0, 0, 0, 0, 0, 0, 0, 0, 0};
static int s_wSaid = -1, s_wTick, s_wLogs;

static void wanted_take(const uint8_t* b, int n, int frame)
{
	if (!npw_take(&s_w, b, n, frame)) s_bad++;
}

static void wanted_tick(int frame)
{
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	uint64_t p0 = me.slot[0], p1 = me.slot[1];
	if (!(p0 | p1)) return;
	int report = s_linked && s_myId && s_w.live && (frame - s_wTick >= 30 || frame < s_wTick);
	if (!report && !s_w.live && s_w.home < 0 && !s_w.hold && (frame & 7)) return;
	int level = (int)(int32_t)nat_call(NPW_GET_LEVEL, (uint64_t[]){p0, p1}, 2), max = (int)(int32_t)nat0(NPW_GET_MAX);
	if (level < 0 || level > 6) level = 0;
	NpwDo d = npw_tick(&s_w, frame, level, max);
	if (d.bits) {
		int score = (int)(int32_t)nat2(NPW_SCORE, p0, p1);
		if (d.bits & NPW_SETMAX) nat1(NPW_SET_MAX, (uint64_t)d.max);
		if (d.bits & NPW_HOLD_OFF) { nat3(NPW_DISABLE, p0, p1, 0); nat3(NPW_IGNORE, p0, p1, 0); }
		if (d.bits & NPW_HOLD_ON) { nat3(NPW_IGNORE, p0, p1, 1); nat3(NPW_DISABLE, p0, p1, 1); }
		if (d.bits & NPW_CLEAR) { nat2(NPW_CLEAR_LEVEL, p0, p1); }
		if (d.bits & NPW_RAISE) nat3(NPW_RAISE_LEVEL, p0, p1, (uint64_t)d.level);
		if (s_wLogs++ < 60) {
			char* q = ps(s_buf, "np: wanted "); q = pd(q, level); q = ps(q, " max "); q = pd(q, max); q = ps(q, " score "); q = pd(q, score); q = ps(q, ":");
			if (d.bits & NPW_SETMAX) { q = ps(q, " max to "); q = pd(q, d.max); }
			if (d.bits & NPW_CLEAR) q = ps(q, " clear");
			if (d.bits & NPW_RAISE) { q = ps(q, " raise to "); q = pd(q, d.level); }
			if (d.bits & NPW_HOLD_ON) q = ps(q, " police look away");
			if (d.bits & NPW_HOLD_OFF) ps(q, " police look again");
			duo_log(s_buf);
		}
	}
	if (s_linked && s_myId && s_w.live && (report || level != s_wSaid)) { /* only to a bridge that speaks it */
		uint8_t m[8] = {'S', 'X', 'B', '1', 0x60, (uint8_t)level, (uint8_t)(max < 0 || max > 6 ? 255 : max), 0};
		if (level) m[7] = (nat_call(NPW_ARRESTED, (uint64_t[]){p0, p1, 1}, 3) & 0xff) != 0;
		send_to_loader(m, 8);
		s_wSaid = level; s_wTick = frame;
	}
}
