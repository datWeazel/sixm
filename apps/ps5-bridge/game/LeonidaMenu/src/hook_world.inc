#include "runtime.h"
#include "offsets.h"

#define WORLD_AT(type, address) (*(volatile type*)(uintptr_t)(address))

typedef struct __attribute__((packed)) WorldWeatherRow {
	uint8_t prefix[0x14];
	uint32_t wind;
	uint8_t gap[8];
	uint32_t water;
	uint8_t gap2[4];
	uintptr_t clouds;
	uint8_t tail[8];
} WorldWeatherRow;
typedef struct __attribute__((packed)) WorldWaterParam {
	uint32_t id;
	float value;
	uint32_t extra;
} WorldWaterParam;
typedef struct __attribute__((packed)) FloodCell {
	float min_height, max_height;
	int16_t count, first;
} FloodCell;
typedef struct __attribute__((packed)) FloodQuad {
	uint64_t bounds;
	uint8_t gap[16];
	float height;
	uint8_t flags;
	uint8_t tail[11];
} FloodQuad;
typedef struct __attribute__((packed)) FloodAdded {
	uint16_t cell, quad;
	uint64_t bounds;
	FloodCell old_cell;
} FloodAdded;
typedef struct __attribute__((packed)) FloodSave {
	int32_t count, added_count;
	uint16_t indices[352];
	uint64_t bounds[352];
	FloodAdded added[61];
} FloodSave;

// inlined into script_hook @ 0x46c-0x4b6
static void hello_tick(void)
{
	static bool done;
	if (!done && (uint32_t)g_frame >= 60) {
		uintptr_t manager = WORLD_AT(uintptr_t, GAME_HUD_OBJECT);
		if (manager && WORLD_AT(uint8_t, GAME_HUD_READY)) {
			done = true;
			if (WORLD_AT(uint8_t, GAME_HUD_READY))
				((void (*)(uintptr_t, const char*))(uintptr_t)GAME_HELP_TEXT)(
				    manager,
				    "Leonida v0.1 beta Loaded!~n~Press ~INPUT_SCRIPT_LS~ + ~INPUT_SCRIPT_RLEFT~~n~Made By AlexZero");
		}
	}
}

static uint64_t flood_bounds(int x1, int y1, int x2, int y2)
{
	return (uint16_t)x1 | (uint64_t)(uint16_t)y1 << 16 | (uint64_t)(uint16_t)x2 << 32 | (uint64_t)(uint16_t)y2 << 48;
}

/* The original re-reads the scratch pointer at 0x9200000800 before every
   field of the flood save block (it never caches the pointer), so mirror that
   access pattern here instead of hoisting it into a local. */
#define FLOOD_SAVE() ((FloodSave*)(WORLD_AT(uintptr_t, UI_EXT_POINTER_ADDRESS) + 0x6000))

/* The original saves flood bounds into the packed save block byte by byte
   (the block is unaligned inside the scratch page), so mirror that here. */
static inline void flood_save_bounds(volatile uint8_t* dest, const uint8_t* src)
{
	for (int i = 0; i < 8; ++i) dest[i] = src[i];
}

// inlined into script_hook @ 0xeae-0x1677
static void flood_tick(void)
{
	static int32_t shown = 0x7fffffff;
	if (shown == 0x7fffffff) {
		float h = WORLD_AT(float, GAME_FLOOD_HEIGHT);
		g_wFlood = h >= 301.0f || h <= -51.0f ? 0 : (int)h;
	} else if (shown == g_wFlood)
		return;
	shown = g_wFlood;
	if ((uintptr_t)FLOOD_SAVE() == 0x6000) return;
	uint8_t* grid = (uint8_t*)WORLD_AT(uintptr_t, GAME_WATER_GRID);
	if (g_wFlood <= 0) {
		if (!grid) {
			FLOOD_SAVE()->added_count = 0;
			FLOOD_SAVE()->count = 0;
		} else {
			FloodQuad* quads = *(FloodQuad**)grid;
			FloodCell* cells = (FloodCell*)(grid + 0x138);
			while (FLOOD_SAVE()->added_count) {
				int32_t i = --FLOOD_SAVE()->added_count;
				cells[FLOOD_SAVE()->added[i].cell] = FLOOD_SAVE()->added[i].old_cell;
				quads[FLOOD_SAVE()->added[i].quad].bounds = FLOOD_SAVE()->added[i].bounds;
			}
			while (FLOOD_SAVE()->count) {
				int32_t i = --FLOOD_SAVE()->count;
				quads[FLOOD_SAVE()->indices[i]].bounds = FLOOD_SAVE()->bounds[i];
			}
		}
	} else if (grid && !FLOOD_SAVE()->count && *(int16_t*)(grid + 8) == 0x1c30) {
		FloodQuad* quads = *(FloodQuad**)grid;
		FloodCell* cells = (FloodCell*)(grid + 0x138);
		uint16_t spare[61];
		int nspare = 0;
		for (int c = 0; c < 0xff0 && FLOOD_SAVE()->count < 352; ++c) {
			FloodCell* cell = &cells[c];
			if (cell->count <= 0) continue;
			int first = cell->first, end = first + cell->count;
			int x = (c / 68) * 512 - 0x4c00;
			int y = (c % 68) * 512 - 0x4400;
			uint64_t bounds = flood_bounds(x, y, x + 512, y + 512);
			float height = 1000000000.0f;
			bool has_sea = false, exists = false;
			for (int i = first; i < end; ++i) {
				float h = quads[i].height;
				if (h > .29f && h < .31f)
					has_sea = true;
				else if (h < height && h > .31f)
					height = h;
				if (quads[i].bounds == bounds) exists = true;
			}
			if (has_sea) height = .3f;
			if (exists || height > 3.1f) continue;
			int chosen = -1;
			for (int i = first; i < end; ++i)
				if (!quads[i].flags && quads[i].height < height + .01f && quads[i].height > height - .01f) chosen = i;
			if (chosen < 0) continue;
			if (has_sea)
				for (int i = first; i < end && nspare < 61; ++i)
					if (i != chosen && !quads[i].flags && quads[i].height > .295f && quads[i].height < .305f)
						spare[nspare++] = (uint16_t)i;
			FLOOD_SAVE()->indices[FLOOD_SAVE()->count] = (uint16_t)chosen;
			int slot = FLOOD_SAVE()->count++;
			flood_save_bounds((volatile uint8_t*)&FLOOD_SAVE()->bounds[slot], (const uint8_t*)&quads[chosen].bounds);
			quads[chosen].bounds = bounds;
		}
		for (int c = 0; c < 0xff0 && FLOOD_SAVE()->added_count < nspare; ++c) {
			FloodCell* cell = &cells[c];
			if (cell->count) continue;
			int i = FLOOD_SAVE()->added_count++;
			unsigned q = spare[i];
			FLOOD_SAVE()->added[i].cell = (uint16_t)c;
			FLOOD_SAVE()->added[i].quad = (uint16_t)q;
			FLOOD_SAVE()->added[i].old_cell = *cell;
			flood_save_bounds((volatile uint8_t*)&FLOOD_SAVE()->added[i].bounds, (const uint8_t*)&quads[q].bounds);
			int x = (c / 68) * 512 - 0x4c00;
			int y = (c % 68) * 512 - 0x4400;
			quads[q].bounds = flood_bounds(x, y, x + 512, y + 512);
			cell->min_height = cell->max_height = quads[q].height;
			cell->count = 1;
			cell->first = (int16_t)q;
		}
	}
	WORLD_AT(float, GAME_FLOOD_HEIGHT) = (float)g_wFlood;
}

// inlined into script_hook @ 0x1677-0x174d, 0x21d5 and 0x2df1-0x321c
static void water_tick(void)
{
	static bool on;
	static int look = -1, wave = -1;
	static WorldWaterParam saved[8];
	static uint32_t original[256];
	WorldWeatherRow* rows = (WorldWeatherRow*)WORLD_AT(uintptr_t, GAME_WEATHER_ROWS);
	uint32_t count = WORLD_AT(uint32_t, GAME_WEATHER_COUNT);
	uintptr_t index = WORLD_AT(uintptr_t, GAME_WEATHER_PARAM_INDEX);
	uint16_t n = WORLD_AT(uint16_t, GAME_WEATHER_PARAM_COUNT);
	bool active = g_wLook > 0 || g_wWave > 0;
	if (!rows || count - 1 >= 256 || !index || (uint16_t)(n - 1) >= 8192 || (!active && !on)) return;
	unsigned lo = 0, hi = n;
	uintptr_t def = 0;
	while (lo < hi) {
		unsigned mid = (lo + hi) / 2;
		uint32_t hash = *(uint32_t*)(index + mid * 16);
		if (hash == 0x45c49d82) {
			def = *(uintptr_t*)(index + mid * 16 + 8);
			break;
		}
		if (hash < 0x45c49d82)
			lo = mid + 1;
		else
			hi = mid;
	}
	if (!def || *(uint32_t*)(def + 4) != 8 || *(uintptr_t*)(def + 0x28)) return;
	WorldWaterParam* params = *(WorldWaterParam**)(def + 8);
	if (!params) return;
	if (!active) {
		for (uint32_t i = 0; i < count; ++i)
			if (original[i]) {
				rows[i].water = original[i];
				original[i] = 0;
			}
		__builtin_memcpy(params, saved, sizeof(saved));
		on = false;
		look = wave = -1;
		return;
	}
	if (!on) {
		__builtin_memcpy(saved, params, sizeof(saved));
		on = true;
	}
	if (look != g_wLook || wave != g_wWave) {
		look = g_wLook;
		wave = g_wWave;
		int preset = (unsigned)(look - 1) < 10 ? look : 0;
		params[0] = (WorldWaterParam){0x504, preset ? 1.0f : 0.0f, 0};
		for (int i = 0; i < 6; ++i)
			params[i + 1] = (WorldWaterParam){(uint32_t)(0x505 + i), ((const float*)&kWaterLookV[preset])[i], 0};
		params[7] = wave > 0 ? (WorldWaterParam){0x4da, wave * .1f, 0} : params[0];
	}
	const int32_t slots[] = {WORLD_AT(int32_t, GAME_WEATHER_SLOT_CURRENT), WORLD_AT(int32_t, GAME_WEATHER_SLOT_NEXT),
	                         WORLD_AT(int32_t, GAME_WEATHER_SLOT_EXTRA)};
	for (int i = 0; i < 3; ++i) {
		uint32_t s = (uint32_t)slots[i];
		if (s >= count) continue;
		if (!original[s] && rows[s].water != 0x45c49d82) original[s] = rows[s].water;
		rows[s].water = 0x45c49d82;
	}
}

// inlined into script_hook @ 0x174d-0x1b03
static void wind_tick(void)
{
	static uint32_t original[256];
	static uintptr_t original_clouds[256];
	WorldWeatherRow* rows = (WorldWeatherRow*)WORLD_AT(uintptr_t, GAME_WEATHER_ROWS);
	uint32_t count = WORLD_AT(uint32_t, GAME_WEATHER_COUNT);
	uintptr_t cloud_table = WORLD_AT(uintptr_t, GAME_WEATHER_CLOUD_TABLE);
	uint32_t hash = (uint32_t)kWxWindHash[g_wxWind];
	bool clouds = (unsigned)(g_wxClouds - 1) < 9 && cloud_table;
	uintptr_t cloud = cloud_table + 0x1590 + (uintptr_t)g_wxClouds * 0x170;
	if (rows && count && count <= 256) {
		for (uint32_t i = 0; i < count; ++i) {
			if (!g_wxWind && original[i]) {
				rows[i].wind = original[i];
				original[i] = 0;
			}
			if (!clouds && original_clouds[i]) {
				rows[i].clouds = original_clouds[i];
				original_clouds[i] = 0;
			}
		}
		const int32_t slots[] = {WORLD_AT(int32_t, GAME_WEATHER_SLOT_CURRENT),
		                         WORLD_AT(int32_t, GAME_WEATHER_SLOT_NEXT), WORLD_AT(int32_t, GAME_WEATHER_SLOT_EXTRA)};
		for (int i = 0; i < 3; ++i) {
			uint32_t s = (uint32_t)slots[i];
			if (s >= count) continue;
			if (g_wxWind) {
				if (!original[s] && rows[s].wind != hash) original[s] = rows[s].wind;
				rows[s].wind = hash;
			}
			if (clouds && rows[s].clouds) {
				if (!original_clouds[s] && rows[s].clouds != cloud) original_clouds[s] = rows[s].clouds;
				rows[s].clouds = cloud;
			}
		}
	}
	int req = g_wxReq;
	if (req) {
		g_wxReq = 0;
		if (req == 1)
			nat0(NATIVE_0xECE1B51627A201A3);
		else {
			uint64_t args[7] = {(uint32_t)req, 1, g_wxHold != 0, 0, 0, 0, 1};
			nat_call(NATIVE_0x01F6A4A5A6E8B0E5, args, 7);
		}
		hook_sound(0x45021b6f);
	}
}

// inlined into script_hook @ 0x1b03-0x1ca1
static void postfx_tick(void)
{
	int req = g_fxReq;
	if (!req) return;
	g_fxReq = 0;
	if (req == 1)
		nat0(NATIVE_0x29CB6E04F1C0B50D);
	else {
		nat1(NATIVE_0xDF6B189FEBC2F881, (uint32_t)req);
		nat1(NATIVE_0x3AB3C0C80248B363, nat_float(1.0f));
	}
	hook_sound(0x45021b6f);
}

// inlined into script_hook @ 0x1ca1-0x2365 and 0x2e7a
static void time_tick(void)
{
	static int shown_h = -1, shown_m = -1, console_s = -1;
	static bool frozen;
	static int freeze_h, freeze_m, freeze_s;
	int h = WORLD_AT(uint32_t, GAME_CLOCK_HOUR);
	int m = WORLD_AT(uint32_t, GAME_CLOCK_MINUTE);
	int s = WORLD_AT(uint32_t, GAME_CLOCK_SECOND);
	int req = g_tmReq;
	if ((unsigned)h >= 24 || (unsigned)m >= 60) return;
	bool local_ok = false;
	int lh = 0, lm = 0, ls = 0;
	if ((uint32_t)g_frame % 10 == 0 && g_fnGettimeofday && g_fnUtcToLocal) {
		int64_t tv[2] = {0}, local = 0, tz[2] = {0}, extra = 0;
		int (*gettime)(int64_t*) = (void*)g_fnGettimeofday;
		int (*convert)(int64_t, int64_t*, int64_t*, int64_t*) = (void*)g_fnUtcToLocal;
		if (!gettime(tv) && tv[0] > 0 && !convert(tv[0], &local, tz, &extra) && local > 0) {
			int sec = (int)((uint64_t)local % 86400);
			lh = sec / 3600;
			lm = sec / 60 % 60;
			ls = sec % 60;
			local_ok = true;
			if (ls != console_s) {
				console_s = ls;
				g_tmConsole[0] = '0' + lh / 10;
				g_tmConsole[1] = '0' + lh % 10;
				g_tmConsole[2] = ':';
				g_tmConsole[3] = '0' + lm / 10;
				g_tmConsole[4] = '0' + lm % 10;
				g_tmConsole[5] = ':';
				g_tmConsole[6] = '0' + ls / 10;
				g_tmConsole[7] = '0' + ls % 10;
				g_tmConsole[8] = 0;
				if (g_page == 0x20) ++g_rev;
			}
		}
	}
	if (local_ok && !req && g_tmSync) {
		if (g_tmH == shown_h && g_tmM == shown_m) {
			if (h != lh || m != lm || s != ls) {
				nat4(NATIVE_SET_CLOCK_TIME, lh, lm, ls, 0);
				h = lh;
				m = lm;
				s = ls;
			}
			frozen = false;
		}
	}
	if (req) {
		g_tmReq = 0;
		g_tmSync = 0;
		h = (req == 101 ? h + 23 : req == 100 ? h + 1 : req - 1) % 24;
		if (req < 100) m = s = 0;
		nat4(NATIVE_SET_CLOCK_TIME, (int64_t)h, (int64_t)m, (int64_t)s, 0);
		frozen = false;
		hook_sound(0x45021b6f);
	} else if (shown_h >= 0 && (g_tmH != shown_h || g_tmM != shown_m)) {
		g_tmSync = 0;
		h = g_tmH;
		m = g_tmM;
		s = 0;
		nat4(NATIVE_SET_CLOCK_TIME, (int64_t)h, (int64_t)m, 0, 0);
		frozen = false;
	}
	if (!g_tmFreeze || g_tmSync)
		frozen = false;
	else {
		if (!frozen) {
			frozen = true;
			freeze_h = h;
			freeze_m = m;
			freeze_s = s;
		}
		h = freeze_h;
		m = freeze_m;
		nat4(NATIVE_SET_CLOCK_TIME, (int64_t)h, (int64_t)m, (int64_t)freeze_s, 0);
	}
	if (h != shown_h || m != shown_m) {
		shown_h = g_tmH = h;
		shown_m = g_tmM = m;
		if (g_page == 0x20) ++g_rev;
	}
}
#undef FLOOD_SAVE
#undef WORLD_AT
