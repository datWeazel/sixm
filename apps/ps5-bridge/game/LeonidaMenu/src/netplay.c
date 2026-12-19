/* M13a: net play. The PS5 joins a SixM or ViceLink server through the laptop bridge (SXB1, see
 * ~/modding/sixm-ps5/bridge/PROTOCOL.md). The loader relays SXB1 between the bridge (UDP 30181) and
 * this code; the game can send but not listen, so this code says hello to 127.0.0.1:30181 from its
 * own socket and drains the replies here, on the game thread (natives are allowed here).
 *
 *  - out: the local player's state (place, heading, speed, velocity, model, weapon, vehicle,
 *    shooting, dead) about 20 times a second while the bridge is linked;
 *  - in: every other player gets a map marker that follows them (SixM's playerblips method, no label:
 *    the label crashed the PS5 game in M13a), and (M13c) a puppet: a calm, invincible character of
 *    their model (else ours), spawned by the menu's own model spawner, that walks / runs / sprints to
 *    where they are with the game's navmesh task, and is placed directly when far off or in a vehicle.
 * Nothing here runs until a bridge answers. */
#include <stddef.h>
#include <stdint.h>

#include "natives.h"
#include "offsets.h"
#include "np_trace.h"

/* M15b26: crash trace and switches (np_trace.h). Every game call below goes through npt_result, which writes it into
 * the native ring first; events go into the step ring. The loader reads both when the game stops advancing. */
static uint32_t s_trFrame;
static uint16_t s_trPeer;
static NpTrace* npt(void)
{
	/* M15b26b: its own page, given in Duo's control block (0x9200003800 + 0x48, the old vibration slot) */
	uintptr_t page = *(volatile uintptr_t*)(uintptr_t)(0x9200003800ul + 0x48);
	if (!page) return 0;
	NpTrace* t = (NpTrace*)page;
	return t->h.magic == NPT_MAGIC ? t : 0;
}
#include "np_feat.h"
static uint32_t pn_car_of(const uint64_t* e); /* np_pnut.inc */
static int cv_cmd(const uint8_t* b, int n, int frame); /* np_canvas.inc */
static int feat_cmd(const uint8_t* b, int n, int frame); /* np_feat.inc */
static void feat_tick(int frame);
static NpFeat s_xf; /* XEL port: what the server we are on needs (CMD 66) */
static uint32_t npt_sw(void) { NpTrace* t = npt(); return t ? npf_now(t->h.sw, &s_xf) : 0; }
static int npt_maxp(void) { NpTrace* t = npt(); return t ? (int)t->h.maxPuppets : 8; }
static void npt_step(int step, uint32_t peer, uint32_t a, uint32_t b)
{
	NpTrace* t = npt();
	if (!t) return;
	uint32_t i = t->h.steps;
	if (step == NPT_PLACE && i) { /* M15b28: a placement every frame filled the 64 steps; repeats fold into one (b = how many more) */
		NpTraceStep* p = &t->step[(i - 1) % NPT_STEPS];
		if (p->step == NPT_PLACE && p->peer == peer) { p->frame = s_trFrame; p->b++; return; }
	}
	NpTraceStep* e = &t->step[i % NPT_STEPS];
	e->frame = s_trFrame; e->step = (uint16_t)step; e->peer = (uint16_t)peer; e->a = a; e->b = b;
	__asm__ volatile("" ::: "memory");
	t->h.steps = i + 1;
}
static NativeResult npt_result(uintptr_t h, const uint64_t* a, int n)
{
	NpTrace* t = npt();
	if (!t || (t->h.sw & NPS_NO_TRACE)) return nat_result(h, a, n);
	uint32_t i = t->h.nats;
	NpTraceNat* e = &t->nat[i % NPT_NATS];
	e->frame = s_trFrame; e->fn = (uint32_t)h; e->peer = s_trPeer; e->n = (uint16_t)n;
	e->a2 = a && n > 2 ? (uint32_t)a[2] : 0; e->a4 = a && n > 4 ? (uint32_t)a[4] : 0; e->done = 0;
	t->h.nats = i + 1;
	__asm__ volatile("" ::: "memory");
	t->h.busy = i + 1;
	__asm__ volatile("" ::: "memory");
	NativeResult r = nat_result(h, a, n);
	__asm__ volatile("" ::: "memory");
	e->done = 1;
	t->h.busy = 0;
	return r;
}
static NativeVector3 npt_vec3(uintptr_t h, const uint64_t* a, int n)
{
	union { NativeResult raw; NativeVector3 vector; } r;
	r.raw = npt_result(h, a, n);
	return r.vector;
}
#define nat_result(h, ...) npt_result((h), __VA_ARGS__)
#define nat_call(h, ...) (npt_result((h), __VA_ARGS__).slot[0])
#define nat_vec3(h, ...) npt_vec3((h), __VA_ARGS__)

void duo_log(const char* text);
void duo_say(const char* text);
int duo_net_fns(uintptr_t* sock, uintptr_t* sendto, uintptr_t* recvfrom);
int duo_mdl_idle(void);
void duo_mdl_request_puppet(void);
int duo_mdl_result(uint64_t* e);
void duo_veh_request(uint64_t model, float x, float y, float z, float heading);
int duo_veh_result(uint64_t* e);
int duo_veh_delete(const uint64_t* e);
/* read by the spawner (teleport_model.inc) and Duo */
uint64_t g_npHash;
float g_npPos[3];
volatile int32_t g_npSpawnBusy;

#define NP_PORT_HI 0x75 /* 30181 = 0x75e5, network order */
#define NP_PORT_LO 0xe5
#define NP_MAXP 16
#define NP_STATE_LEN 96

/* PS5 handlers (verified in ~/leonida-build/re/natives_named.tsv) */
#define NP_GET_ENTITY_HEADING 0x6f5eaf0u
#define NP_GET_ENTITY_SPEED_VECTOR 0x6f64340u
#define NP_GET_ENTITY_MODEL 0x6f5c1a0u
#define NP_GET_ENTITY_FORWARD_VECTOR 0x6f67370u
#define NP_GET_ENTITY_HEALTH 0x6f5d3f0u
#define NP_GET_CURRENT_PED_WEAPON 0x717d7e0u
#define NP_IS_PED_SHOOTING 0x70392e0u
#define NP_IS_ENTITY_DEAD 0x6f5b5b0u
#define NP_BLIP_ADD_FOR_COORDS 0x7112f00u /* 09692FFDAAB262AC (Hash style, Vector3) -> int */
#define NP_BLIP_ADD_MODIFIER 0x7112b60u   /* 40E921D099D2C9B5 (int, Hash) */
#define NP_SET_BLIP_COORDS 0x7114910u     /* 1DC2B631B0098B0A (int, Vector3) */
#define NP_DOES_BLIP_EXIST 0x7114620u     /* BF7F4C4E327D05E8 (int) */
#define NP_REMOVE_BLIP 0x7113d60u         /* B8555AB50D3C3625 (int* handle) */
#define NP_BLIP_SET_LABEL 0x71179b0u      /* 6D506409F43F5177 (int, text object) */
#define NP_STYLE_COMPANION 0x19365607u    /* SixM playerblips: listed in the pause map's Personal list */
#define NP_STYLE_FRIENDLY 0xfaab68a9u     /* blue dot */
/* puppets: the same handlers Duo uses for player 2 */
#define NP_SET_ENTITY_POS 0x6f753e0u      /* A3DF0FC3F6E71CA9 (Entity, xy, z, 0, 0, 0, 0) */
#define NP_SET_ENTITY_HEADING 0x6f5fa60u
#define NP_TASK_GO_ANY_MEANS 0x7130ff0u   /* 8705C177 (ped, Vector3, float speed, 0, 0, 0, 0, 0.0) */
#define NP_CLEAR_TASKS_NOW 0x7135e20u
#define NP_BLOCK_EVENTS 0x7064320u
#define NP_KEEP_TASK 0x703b950u
#define NP_FLEE_ATTR 0x7049640u
#define NP_GET_REL_GROUP 0x705c570u
#define NP_SET_REL_GROUP 0x705db90u
#define NP_SET_INVINCIBLE 0x6f63a70u
#define NP_SET_MISSION 0x6f6b500u
#define NP_SET_DESIRED_MBR 0x713e900u  /* SET_PED_DESIRED_MOVE_BLEND_RATIO 8E96ED3AE167D537 (ped, float), every frame (psxnet) */
#define NP_PED_NOT_NEEDED 0x6f6c5e0u     /* M15b6: SET_PED_AS_NO_LONGER_NEEDED C9AB631CDA6A22BD (Ped*) */
#define NP_DOES_ENTITY_EXIST 0x6f5d230u
/* M13e: duo.c's collision / freeze addresses are STOP_ENTITY_FIRE / a pickup-light native (natives_named.tsv
 * and SixM's catalog agree); these are the real ones */
#define NP_SET_COLLISION 0x6f62a10u      /* F6BAC47309907DF6 (Entity, BOOL, BOOL, BOOL) */
#define NP_FREEZE 0x6f641e0u             /* 294E68AB82610485 (Entity, BOOL) */
#define NP_GO_AIMING 0x7146230u          /* TASK_GO_TO_COORD_WHILE_AIMING_AT_COORD C7A4753FEECEA54C, 13 slots (SixM world.rs go_aiming) */
#define NP_RESULT_BOX 0x80000004ull /* built-in type 4 (16-byte id box) for calls that return a result object, as the car create call */
#define NP_GIVE_WEAPON_DESC 0x71860f0u   /* _GIVE_WEAPON_TO_PED_BY_DESCRIPTOR F6B90B9A3B4F8493 (SixM give_weapon: no ammo) */
#define NP_HAS_WEAPON 0x71791b0u         /* HAS_PED_GOT_WEAPON 770BD74372134FD0 (Entity, Hash, int, BOOL) */
#define NP_SET_CURRENT_WEAPON 0x717ebc0u /* SET_CURRENT_PED_WEAPON AB6883F352096D4D, 7 slots */
#define NP_SHOOT_BULLET 0x6fc89d0u       /* SHOOT_SINGLE_BULLET_BETWEEN_COORDS 389F90D37989AB34, damage 0 */
#define NP_IS_FREE_AIMING 0x707db30u     /* IS_PLAYER_FREE_AIMING B41E31626C906982 (Player) */
#define NP_CAM_COORD 0x6f1b410u          /* GET_FINAL_RENDERED_CAM_COORD 13D4BE90ACAD1FDA */
#define NP_CAM_ROT 0x6f1a600u            /* GET_FINAL_RENDERED_CAM_ROT 7A22D9359FD97A42 (int order) radians */
#define NP_IS_JUMPING 0x70373f0u        /* IS_PED_JUMPING */
#define NP_IS_CLIMBING 0x7039090u       /* IS_PED_CLIMBING */
#define NP_IS_VAULTING 0x7039480u       /* IS_PED_VAULTING */
#define NP_IS_IN_AIR 0x6f5bd00u         /* IS_ENTITY_IN_AIR */
#define NP_IS_FALLING 0x7037030u        /* IS_PED_FALLING */
#define NP_IS_RAGDOLL 0x70374d0u        /* IS_PED_RAGDOLL */
#define NP_TASK_JUMP 0x711a130u         /* TASK_JUMP (ped alone, SixM world.rs) */
#define NP_TASK_CLIMB 0x711a570u        /* TASK_CLIMB (ped, true) */
#define NP_TASK_DUCK 0x7119d80u         /* TASK_DUCK (ped, ms) */
#define NP_SET_HEALTH 0x6f5e690u        /* SET_ENTITY_HEALTH (ped, hp, source entity, bool, int): 7 slots */
/* M15a: damage both ways (SixM combat.rs / world.rs; handlers in natives_named.tsv) */
#define NP_APPLY_DAMAGE 0x70378c0u      /* APPLY_DAMAGE_TO_PED 29C0E72B968EA831 (ped, amount, bone, source entity, BOOL, weapon): 8 slots */
#define NP_DAMAGED_BY 0x6f6fcf0u        /* HAS_ENTITY_BEEN_DAMAGED_BY_ENTITY EEBC537984918413 (victim, by, BOOL, BOOL): 6 slots */
#define NP_CLEAR_LAST_DAMAGE 0x6f6dc80u /* CLEAR_ENTITY_LAST_DAMAGE_ENTITY B23102F044E65382 (Entity) */
#define NP_PUPPET_HP 200                /* a puppet's health, put back after every hit */
/* M15a2: the game crashed ~5 s after joining the official server with M15a (2026-12-15). Bisect: puppets are
 * invincible again (as M14d, which ran there fine) and the hit check is off until it is shown not to be the cause */
#define NP_HITS_OUT 0
#define NP_NOTE_GAP 45                  /* frames between ticker messages (~1.5 s) */
#define NP_NOTE_Q 4
#define F_JUMPING 32u
#define F_CROUCHING 64u
#define F_RAGDOLL 256u
#define F_CLIMBING 8192u
#define F_VAULTING 16384u
#define F_IN_AIR 32768u
#define NP_IS_DUCKING 0x7039200u        /* IS_PED_DUCKING (Entity) */
#define NP_ENTITY_FROM_HANDLE 0x00accc70u /* GAME_ENTITY_FROM_HANDLE (offsets.h): handle -> entity */
#define NP_CONFIG_FLAG 0x703d8f0u       /* GET_PED_CONFIG_FLAG (Entity, int flag) */
#define NP_UNARMED 0x5595784fu
#define NP_PISTOL 0x362c337eu
#define NP_GET_ROT_VELOCITY 0x6f6bd50u   /* GET_ENTITY_ROTATION_VELOCITY 9749C5EA51F1FB46 (Entity) -> Vector3 */
#define NP_GET_UPRIGHT 0x6f65080u        /* GET_ENTITY_UPRIGHT_VALUE AE9F3C41A9C67419 (Entity) -> float, 1 upright */
#define NP_ON_GROUND_PROPERLY 0x71b2690u /* SET_VEHICLE_ON_GROUND_PROPERLY FE1F80AD8D9CCCDA (Entity, BOOL, int, BOOL) */
#define NP_SET_ANGULAR_VELOCITY 0x6f64820u /* SET_ENTITY_ANGULAR_VELOCITY 6C024422F1CAC1EA (Entity, Vector3) */
#define NP_SET_VELOCITY 0x6f61490u       /* (Entity, Vector3) */
#define NP_SET_PED_INTO_VEHICLE 0x6eed140u /* F75B0D62 (ped, veh, seat): Duo's player 2 seat */
#define NP_MAX_PASSENGERS 0x71ab1d0u /* M15b3: as duo.c N_MAX_PASSENGERS (guard car) */
#define NP_IS_SEAT_FREE 0x7197c60u   /* M15b3: as duo.c N_IS_SEAT_FREE */
#define NP_ENGINE_ON 0x719abf0u          /* 3465D18749B305EB (veh, BOOL, BOOL instantly, BOOL) */
#define NP_DOORS_LOCKED 0x71a3c20u       /* F8A2AA2669087595 (veh, int): 2 = locked */
#define NP_DEFAULT_CAR UINT64_C(0x9132b1fa6b156c7c) /* a car the PS5 player drove (M13b live): when no model comes */
#define NP_PARK_MAX 8
/* M15b18 TEST: no characters for other players at all, map markers only (EU crashed with M15b15-b17 every 2-4 min
 * with and without cars and dead-puppet releases; markers only tells whether characters are involved at all) */
#define NP_MAX_PUPPETS npt_maxp() /* M15b26: switches.txt "max_puppets N" (default 8; 0 = map markers only) */
#define NP_SPAWN_RANGE 250.f
#define NP_DROP_RANGE 350.f
#define NP_DROP_RANGE_CAR 500.f /* M15b29: drivers cross 350 m fast and their car came and went; kept to 500 m */

/* SXB1 flag bits (= SixM larp_net::flags) */
#define F_WALKING 1u
#define F_RUNNING 2u
#define F_SPRINTING 4u
#define F_IN_VEHICLE 8u
#define F_DRIVER 16u
#define F_DEAD 128u
#define F_AIMING 512u
#define F_SHOOTING 1024u

typedef struct {
	uint32_t id;
	int32_t seen;     /* frame of the newest state, 0 = free slot */
	int32_t blip;     /* 0 = none */
	int32_t blipTick; /* frame the marker was last moved */
	int32_t tries;
	float x, y, z, heading, vx, vy, vz, speed;
	uint64_t model;
	uint64_t ped[2]; /* puppet handle */
	uint64_t pModel; /* the model it was made with */
	uint64_t vehModel; /* from their state (0: none sent) */
	uint64_t veh[2];   /* their vehicle puppet */
	uint64_t vModel;
	int32_t vState;    /* 0 none, 1 spawning, 2 driving, 4 left standing (deleted at vDrop), 5 gave up */
	int32_t vTick, vTries, vDrop, vSeat, pFar, vFlip, vStuck;
	uint32_t weapon, wHeld; /* M14a: theirs (SXB1 +44), the puppet's */
	uint32_t wTry; int32_t wGives; /* M15b27: the weapon handed over, and the frame it was (once per weapon) */
	float aim[3];          /* SXB1 +84 */
	int32_t shots, shotTick, wTick, pAiming;
	int32_t gait; /* M15b29: 1 walk, 2 run, 3 sprint, with hysteresis */
	/* M15b35: the walker's go-to in force: 0 none, 1-3 a moving one's gait, -1 one to where they stand */
	int32_t wkGait, wkFrame, wkTries, wkRate, wkArc, wkArcOn;
	float wkOx, wkOy, wkTx, wkTy, wkUx, wkUy, wkAs; /* its origin (their lead point), target, direction; the puppet's own speed */
	/* M15b36: their turn rate (rad/s) and acceleration (m/s2), smoothed; last travel direction and speed; stop progress */
	float wkAcc, wkSp, wkBest, wkW, wkVx, wkVy; /* M15b38: + their turn rate (rad/s, + = left) and last travel direction */
	int32_t wkBestF, wkStall, wkAny;
	uint16_t prevFlags;            /* M14b: for take-off edges */
	int32_t jumpDue, climbDue, pDead, pAir, duckTick;
	int32_t pState;  /* 0 none, 1 spawning, 2 live, 3 gave up */
	int32_t pTick, pTries, pTask, pMoving, pNext;
	int32_t hpSet;   /* M15a: the health the puppet was given (0: not yet) */
	uint16_t flags;
	uint8_t labeled;
	char name[33];
	int8_t seat;          /* M15b3: SXB1 +80: -1 driver, 0 and up a passenger, -128 none */
	uint32_t seatParent;  /* M15b3: SXB1 +68: the registered vehicle they're in (0: not sent) */
	uint64_t ride[2];     /* M15b3: the vehicle the puppet sits in as a passenger */
	int32_t rState, rTick;
	int32_t rSeated, rAgain; /* M15b4: frame it was last put in, times it was put in again */
	int32_t oState, oFails, oTick; /* M15b41: outfit probe: 0 to do, 1 done, 2 blacklisted, 3 skipped (model) */
	uint32_t lkN, lkHash, lkPreset; uint64_t lkModel; uint32_t lk[40][2]; /* M15b46: their look (item, variant; 0 = base) */
} NpPeer;

static NpPeer s_p[NP_MAXP];
static int32_t s_sock = -2, s_linkSeen, s_linked, s_helloTick, s_myId, s_players, s_lastReport;
static uint32_t s_seq, s_sent, s_got, s_bad;
static uint32_t s_hitsOut, s_hitsIn, s_notes, s_notesDropped; /* M15a */
static char s_noteQ[NP_NOTE_Q][164];
static int32_t s_noteN, s_noteTick;
static uintptr_t s_fnSock, s_fnSend, s_fnRecv;
static char s_buf[160];
/* M15b50-pnut (np_pnut.inc): per-peer extras and the server car in flight; the hooks are defined there */
typedef struct { int16_t hp, hpMax; uint32_t swgTo; int32_t swgArr, swgEnd, swgChk, swgLast; uint64_t swgVic[2]; } PnPeer;
static PnPeer s_pn[NP_MAXP];
static int32_t s_pnSrvFor = -1; /* PnCar being made (-2: one nobody wants); peers' cars wait for it */
static int pn_cmd(const uint8_t* b, int n, int frame);
static void pn_peer_state(NpPeer* p, const uint8_t* st);
static void pn_forget(NpPeer* p);
static void pn_reset(void);
static int pn_swing_tick(NpPeer* p, int frame);

static inline uint64_t fs(float f) { union { float f; uint32_t u; } x = {f}; return x.u; }
static inline uint64_t vxy(float x, float y) { union { float f[2]; uint64_t u; } v = {{x, y}}; return v.u; }
static inline float f32at(const uint8_t* p) { float v; __builtin_memcpy(&v, p, 4); return v; }
static inline uint32_t u32at(const uint8_t* p) { uint32_t v; __builtin_memcpy(&v, p, 4); return v; }
static int sane(float v) { return v == v && v > -100000.f && v < 100000.f; }

static char* ps(char* p, const char* s) { while (*s) *p++ = *s++; *p = 0; return p; }
static char* pd(char* p, int v)
{
	char t[12];
	int k = 0;
	unsigned u = v < 0 ? (unsigned)-v : (unsigned)v;
	if (v < 0) *p++ = '-';
	do t[k++] = (char)('0' + u % 10); while ((u /= 10) && k < 11);
	while (k) *p++ = t[--k];
	*p = 0;
	return p;
}
static char* pf(char* p, float f) { return pd(p, (int)(f < 0 ? f - 0.5f : f + 0.5f)); }
static char* px32(char* p, uint32_t v) { *p++ = '0'; *p++ = 'x'; for (int i = 7; i >= 0; --i) *p++ = "0123456789abcdef"[(v >> (i * 4)) & 15]; *p = 0; return p; }

static void send_to_loader(const void* b, int len)
{
	uint8_t to[16] __attribute__((aligned(8))) = {16, 2, NP_PORT_HI, NP_PORT_LO, 127, 0, 0, 1};
	((int (*)(int, const void*, size_t, int, const void*, uint32_t))s_fnSend)(s_sock, b, (size_t)len, 0, to, 16);
}

#include "np_ui.inc" /* M15b */
uint32_t g_npHold; /* M15b74 */
extern uint32_t g_shHold; /* M15b75: scripthost.c */
int scripthost_bridge_call(const uint8_t* b, int n, uint8_t* to, int max);
static int s_ptWant; /* np_panel_text.inc */
int np_panels_up(void) { return s_ptWant; }
int np_linked(void) { return s_linked; }
#include "np_voice.inc" /* M15b5 */
static void fx_take(const uint8_t* b, int n); /* M15b43m: np_mods.inc */
static void wanted_take(const uint8_t* b, int n, int frame); /* M15b66: np_wanted.inc */
static void car_take(const uint8_t* b, int n, int frame); /* M15b70: np_car.inc */
static void wear_take(const uint8_t* b, int n, int frame); /* M15b72: np_wear.inc */
static void fade_take(const uint8_t* b, int n, int frame); /* M15b71: np_fade.inc */
static int fx_cmd(const uint8_t* b, int n, int frame); /* XEL port: np_fx.inc */
static int anim_cmd(const uint8_t* b, int n, int frame); /* XEL port: np_anim.inc */
static int scene_cmd(const uint8_t* b, int n, int frame); /* XEL port: np_scene.inc */
static int health_cmd(const uint8_t* b, int n); /* XEL port: np_health.inc */
#include "np_noclip.h" /* M15b75 */
#include "np_label.h" /* M15b76 */
static void label_take(const uint8_t* b, int n, int frame);
static void noclip_take(const uint8_t* b, int n, int frame);
int duo_p1_sticks(uint8_t st[4]);

/* M15b75: what CMD 72 holds on our player or the screen, taken back when the bridge goes quiet (it can't any more). */
#define NP_U_FREEZE 0x6f641e0u
#define NP_U_INVINCIBLE 0x6f63a70u
#define NP_U_PLAY 0x6f88760u
#define NP_U_STOP 0x6f88a90u
#define NP_U_FILTER 0x6f88eb0u
#define NP_U_CLEAR 0x6f84040u
static struct { uint32_t h; uint64_t a[2]; } s_undo[24];
static int s_undoN, s_undoFilter;
static void bridge_undo_note(const uint8_t* b, int n)
{
	uint32_t h; uint64_t a[3] = {0};
	if (n < 24) return;
	__builtin_memcpy(&h, b + 12, 4);
	if (h == NP_U_FILTER || h == NP_U_CLEAR) { s_undoFilter = h == NP_U_FILTER; return; }
	if (n < 24 + 8) return;
	int ped = h == NP_U_FREEZE || h == NP_U_INVINCIBLE, stop = h == NP_U_STOP;
	if (!ped && !stop && h != NP_U_PLAY) return;
	if (b[16] != (ped ? 3 : 1) || n < 24 + b[16] * 8) return;
	__builtin_memcpy(a, b + 24, (size_t)b[16] * 8);
	int on = ped ? (a[2] & 0xff) != 0 : !stop, k = 0;
	if (stop) h = NP_U_PLAY;
	while (k < s_undoN && (s_undo[k].h != h || s_undo[k].a[0] != a[0] || (ped && s_undo[k].a[1] != a[1]))) ++k;
	if (on && k == s_undoN && k < 24) { s_undo[k].h = h; s_undo[k].a[0] = a[0]; s_undo[k].a[1] = ped ? a[1] : 0; ++s_undoN; }
	if (!on && k < s_undoN) s_undo[k] = s_undo[--s_undoN];
}
static void bridge_undo_tick(int quiet)
{
	if (quiet < 90 || (!s_undoN && !s_undoFilter)) return;
	if (s_undoFilter) { nat_call(NP_U_CLEAR, NULL, 0); s_undoFilter = 0; }
	while (s_undoN) {
		--s_undoN;
		if (s_undo[s_undoN].h == NP_U_PLAY) nat_call(NP_U_STOP, (uint64_t[]){s_undo[s_undoN].a[0]}, 1);
		else nat_call(s_undo[s_undoN].h, (uint64_t[]){s_undo[s_undoN].a[0], s_undo[s_undoN].a[1], 0}, 3);
	}
	duo_log("np: the bridge is quiet: freeze, invincible, effects and filter taken back");
}

/* ---- peers ---- */
static NpPeer* peer(uint32_t id, int make)
{
	for (int i = 0; i < NP_MAXP; ++i) if (s_p[i].seen && s_p[i].id == id) return &s_p[i];
	if (!make) return 0;
	for (int i = 0; i < NP_MAXP; ++i) if (!s_p[i].seen) { __builtin_memset(&s_p[i], 0, sizeof s_p[i]); s_p[i].id = id; return &s_p[i]; }
	return 0;
}

static int32_t s_spawnFor = -1; /* -3: a person a script placed (np_scene.inc); peer index whose puppet is being spawned; -2: one whose player left (delete it) */

static int ent_exists(const uint64_t* e) { return (e[0] | e[1]) && (nat_call(NP_DOES_ENTITY_EXIST, (uint64_t[]){e[0], e[1]}, 2) & 0xff); }

/* M15b3: a passenger puppet out of the vehicle it sits in, put down beside where they are */
static void unseat(NpPeer* p, const char* why)
{
	if (!p->rState) return;
	if (p->rState == 1 && ent_exists(p->ped)) { /* 2: no seat was found, it never sat */
		nat_call(NP_CLEAR_TASKS_NOW, (uint64_t[]){p->ped[0], p->ped[1], 0, 0}, 4);
		nat_call(NP_SET_ENTITY_POS, (uint64_t[]){p->ped[0], p->ped[1], vxy(p->x + 1.5f, p->y), fs(p->z), 0, 0, 0, 0}, 8);
	}
	p->ride[0] = p->ride[1] = 0;
	p->rState = 0;
	p->rTick = 0;
	if (why) duo_log(why);
}

/* M13d: DELETE_PED does not remove these peds on the PS5 (M13c live: "delete FAILED", the copy stayed; Duo's
 * player 2 hide has the same fallback). A puppet that stays is parked like Duo hides player 2 (50 m down,
 * frozen, no collision) and reused for the next player with the same model. */
typedef struct { uint64_t ped[2]; uint64_t model; } NpParked;
static NpParked s_park[NP_PARK_MAX];

/* M15b6: a puppet that can't be deleted and isn't kept for reuse (dead, or the pool is full) was left underground
 * and forgotten: 129 of 145 in one 67-minute crowd test, which then crashed. Now it is handed back to the game (no
 * longer needed: its own clean-up removes it), and remembered here only to count how many the game has removed. */
#define NP_GONE_MAX 64
static uint64_t s_gone[NP_GONE_MAX][2];
static uint32_t s_released, s_goneTick;
/* M15b17: unfreeze only a puppet that is still where it was (dead ones, below). M15b6-M15b16 unfroze puppets that park()
 * had already put 50 m underground with collision off: they fell through the world, and the game crashed 11-32 s
 * after each such release on EU (CE-108255-1, twice). A puppet released underground (pool full) now stays frozen. */
static void release(const uint64_t* e, const char* why, int unfreeze)
{
	npt_step(NPT_RELEASE, s_trPeer, (uint32_t)unfreeze, 0);
	if (unfreeze) nat_call(NP_FREEZE, (uint64_t[]){e[0], e[1], 0}, 3); /* frozen, the clean-up may never take it */
	uint64_t ref[2] __attribute__((aligned(16))) = {e[0], e[1]};
	nat_call(NP_PED_NOT_NEEDED, (uint64_t[]){(uint64_t)(uintptr_t)ref}, 1);
	s_released++;
	for (int i = 0; i < NP_GONE_MAX; ++i)
		if (!(s_gone[i][0] | s_gone[i][1])) { s_gone[i][0] = e[0]; s_gone[i][1] = e[1]; break; }
	duo_log(why);
}
/* every ~10 s: how many released puppets the game still holds */
static void gone_tick(int frame)
{
	if (!s_released || (frame - (int)s_goneTick < 300 && frame >= (int)s_goneTick)) return;
	s_goneTick = (uint32_t)frame;
	int left = 0;
	for (int i = 0; i < NP_GONE_MAX; ++i) {
		if (!(s_gone[i][0] | s_gone[i][1])) continue;
		if (ent_exists(s_gone[i])) left++;
		else s_gone[i][0] = s_gone[i][1] = 0;
	}
	static int lastLeft = -1;
	if (left == lastLeft) return;
	lastLeft = left;
	char* q = ps(s_buf, "np: removed puppets ");
	q = pd(q, (int)s_released); q = ps(q, ", still in the game "); pd(q, left);
	duo_log(s_buf);
}

/* M15b66: DELETE_PED and DELETE_ENTITY only delete what the calling script owns. Our characters belong to none, so no
 * puppet was ever deleted: they were parked, or left in the game for good (49 in 12 minutes with 13 bots). This is the
 * call DELETE_PED makes after that check. The game removes the character within a frame or two. 0: refused. */
static int ped_delete(const uint64_t* e)
{
	uint64_t h[2] __attribute__((aligned(16))) = {e[0], e[1]};
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	if (!(h[0] | h[1]) || (h[0] == me.slot[0] && h[1] == me.slot[1])) return 0; /* never the player */
	uintptr_t v = ((uintptr_t (*)(void*))GAME_ENTITY_FROM_HANDLE)(h);
	if (!v || *(uint8_t*)(v + 0x30) != 3) return 0;
	if (!(((int (*)(uintptr_t))(uintptr_t)GAME_PED_DELETE)(v) & 0xff)) return 0;
	s_released++;
	for (int i = 0; i < NP_GONE_MAX; ++i)
		if (!(s_gone[i][0] | s_gone[i][1])) { s_gone[i][0] = e[0]; s_gone[i][1] = e[1]; break; }
	return 1;
}

static void park(const uint64_t* e, uint64_t model)
{
	npt_step(NPT_PARK, s_trPeer, (uint32_t)(model >> 32), (uint32_t)model);
	/* M15b17: a dead one is handed back where it lies, collision on, as any body the game cleans up */
	if (nat_call(NP_IS_ENTITY_DEAD, (uint64_t[]){e[0], e[1]}, 2) & 0xff) { release(e, "np: dead puppet released to the game (where it lies)", 0); return; }
	NativeVector3 c = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){e[0], e[1], 1}, 3);
	nat_call(NP_CLEAR_TASKS_NOW, (uint64_t[]){e[0], e[1], 0, 0}, 4);
	nat_call(NP_SET_COLLISION, (uint64_t[]){e[0], e[1], 0, 0, 0}, 5);
	nat_call(NP_FREEZE, (uint64_t[]){e[0], e[1], 1}, 3);
	nat_call(NP_SET_ENTITY_POS, (uint64_t[]){e[0], e[1], vxy(c.x, c.y), fs(c.z - 50.f), 0, 0, 0, 0}, 8);
	for (int i = 0; i < NP_PARK_MAX; ++i)
		if (!(s_park[i].ped[0] | s_park[i].ped[1]) || !ent_exists(s_park[i].ped)) {
			s_park[i].ped[0] = e[0]; s_park[i].ped[1] = e[1]; s_park[i].model = model;
			duo_log("np: puppet parked for reuse");
			return;
		}
	release(e, "np: puppet released to the game (pool full, stays frozen underground)", 0);
}

/* a parked puppet of this model, back in service */
static int unpark(uint64_t model, uint64_t* out)
{
	for (int i = 0; i < NP_PARK_MAX; ++i) {
		NpParked* k = &s_park[i];
		if (!(k->ped[0] | k->ped[1]) || k->model != model) continue;
		uint64_t e[2] = {k->ped[0], k->ped[1]};
		k->ped[0] = k->ped[1] = 0;
		if (!ent_exists(e)) continue;
		nat_call(NP_FREEZE, (uint64_t[]){e[0], e[1], 0}, 3);
		nat_call(NP_SET_COLLISION, (uint64_t[]){e[0], e[1], 1, 0, 0}, 5);
		out[0] = e[0]; out[1] = e[1];
		return 1;
	}
	return 0;
}

static int32_t s_vehFor = -1; /* peer index whose vehicle is being spawned; -2: one no longer wanted */
static void vehicle_drop(NpPeer* p)
{
	if (p->vState == 1 && s_vehFor == (int32_t)(p - s_p)) s_vehFor = -2;
	if (p->veh[0] | p->veh[1]) /* M15b3: passengers out before their car goes */
		for (int i = 0; i < NP_MAXP; ++i)
			if (s_p[i].rState && s_p[i].ride[0] == p->veh[0] && s_p[i].ride[1] == p->veh[1]) unseat(&s_p[i], "np: passenger out (their car removed)");
	if (ent_exists(p->veh)) {
		if (ent_exists(p->ped)) { /* out of it first */
			NativeVector3 c = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){p->veh[0], p->veh[1], 1}, 3);
			nat_call(NP_CLEAR_TASKS_NOW, (uint64_t[]){p->ped[0], p->ped[1], 0, 0}, 4);
			nat_call(NP_SET_ENTITY_POS, (uint64_t[]){p->ped[0], p->ped[1], vxy(c.x + 2.f, c.y), fs(c.z), 0, 0, 0, 0}, 8);
		}
		npt_step(NPT_VEH_DELETE, p->id, 0, 0);
		duo_log(duo_veh_delete(p->veh) ? "np: vehicle puppet deleted" : "np: vehicle puppet delete FAILED");
	}
	p->veh[0] = p->veh[1] = 0;
	p->vState = 0;
	p->vSeat = 0;
}

static void puppet_remove(NpPeer* p)
{
	npt_step(NPT_REMOVE, p->id, 0, 0);
	pn_forget(p); /* M15b50-pnut */
	unseat(p, p->rState == 1 ? "np: passenger out (puppet removed)" : 0); /* M15b3: never delete or park a ped sitting in a car */
	vehicle_drop(p);
	p->vTries = 0;
	if (p->pState == 1 && s_spawnFor == (int32_t)(p - s_p)) s_spawnFor = -2; /* still in flight: delete it when it comes */
	if (ent_exists(p->ped)) {
		if (ped_delete(p->ped)) duo_log("np: puppet deleted");
		else park(p->ped, p->pModel);
	}
	p->ped[0] = p->ped[1] = 0;
	p->pState = 0;
	p->pMoving = 0;
	p->pDead = 0; /* M14b */
	p->hpSet = 0; /* M15a */
	p->pAiming = 0;
	p->wHeld = 0; /* M14b: a new puppet has no weapon yet */
	p->wTry = 0; p->wGives = 0; p->gait = 0;
}

/* XEL step 11: REMOVE_BLIP only takes away what the script that runs right now owns, and our tick runs under whichever script
 * called first this frame: icons made under another one stayed on the map for good. So, if it is still there, ask every
 * script's resource list, the way the game's REMOVE_MARKER (0x6f902c0) does it. 1: gone. */
static int blip_is(int32_t h) { return (nat_call(NP_DOES_BLIP_EXIST, (uint64_t[]){(uint64_t)(uint32_t)h}, 1) & 0xff) != 0; }
static int blip_kill(int32_t h)
{
	if (!h || !blip_is(h)) return 1;
	int32_t k = h;
	nat_call(NP_REMOVE_BLIP, (uint64_t[]){(uint64_t)(uintptr_t)&k}, 1);
	if (!k || !blip_is(h)) return 1;
	((void (*)(uint64_t))(uintptr_t)0x401050)(0xeab6f10); /* the scripts' lock, as the natives take it */
	uint64_t list = *(volatile uint64_t*)(uintptr_t)0xdc3c898;
	int n = *(volatile int32_t*)(uintptr_t)0xdc3c8a0, done = 0;
	for (int i = 0; list && i < n && !done; ++i) {
		uint64_t e = *(volatile uint64_t*)(list + (uint64_t)i * 8);
		for (int g = 0; e && g < 256 && !done; ++g, e = *(volatile uint64_t*)(e + 0x10)) {
			uint64_t m = *(volatile uint64_t*)(e + 8);
			if (m) done = (((int (*)(uint64_t, uint32_t, uint32_t, uint64_t, uint64_t))(uintptr_t)0x2951640)(m, 0x10, (uint32_t)h, 0, 0) & 0xff) != 0;
		}
	}
	((void (*)(uint64_t))(uintptr_t)0x401000)(0xeab6f10);
	static int said;
	if (!done && said++ < 10) { char* q = ps(s_buf, "np: a map mark could not be removed, handle "); pd(q, h); duo_log(s_buf); }
	return done;
}

static void blip_remove(NpPeer* p)
{
	if (!p->blip) return;
	npt_step(NPT_MARKER_REMOVE, p->id, (uint32_t)p->blip, 0);
	blip_kill(p->blip);
	p->blip = 0;
}

static void peer_gone(NpPeer* p, const char* why)
{
	npt_step(why[2] == 'n' ? NPT_TIMEOUT : NPT_LEAVE, p->id, 0, 0);
	char* q = ps(s_buf, "Net play: ");
	q = ps(q, p->name[0] ? p->name : "a player");
	ps(q, why);
	duo_say(s_buf);
	blip_remove(p);
	puppet_remove(p);
	p->seen = 0;
}

/* The label: the title reads a text object whose provider (at +0x18) gives the C string from its
 * fourth method (SixM playerblips.rs). The title copies the text during the call. */

static void blip_tick(NpPeer* p, int frame)
{
	if (npt_sw() & NPS_NO_MARKERS) return; /* M15b26: switches.txt "no_markers" */
	if (!p->blip) {
		if (p->tries > 5 || frame - p->blipTick < 30) return; /* a few tries, one a second at most */
		p->tries++;
		p->blipTick = frame;
		npt_step(NPT_MARKER_ADD, p->id, 0, 0);
		int32_t h = (int32_t)nat_call(NP_BLIP_ADD_FOR_COORDS, (uint64_t[]){NP_STYLE_COMPANION, vxy(p->x, p->y), fs(p->z)}, 3);
		char* q = ps(s_buf, "np: marker for #");
		q = pd(q, (int)p->id);
		q = ps(q, " -> handle ");
		pd(q, h);
		duo_log(s_buf);
		if (!h || !(nat_call(NP_DOES_BLIP_EXIST, (uint64_t[]){(uint64_t)(uint32_t)h}, 1) & 0xff)) return;
		nat_call(NP_BLIP_ADD_MODIFIER, (uint64_t[]){(uint64_t)(uint32_t)h, NP_STYLE_FRIENDLY}, 2);
		duo_log("np: marker look set");
		p->blip = h;
		return;
	}
	/* M13b: no label. SixM's SET_LABEL text object (0x6D506409F43F5177) is laid out for the PC title;
	 * on the PS5 the game crashed right after it (M13a, 2026-12-14). Names show in the feed instead. */
	if (frame - p->blipTick >= 8) { /* ~4 times a second */
		p->blipTick = frame;
		nat_call(NP_SET_BLIP_COORDS, (uint64_t[]){(uint64_t)(uint32_t)p->blip, vxy(p->x, p->y), fs(p->z)}, 3);
		if (!p->labeled) { p->labeled = 1; duo_log("np: first marker move ok"); }
	}
}

static void of_log(NpPeer* p, const char* what, uint32_t v, const char* tail); /* M15b46 */
/* ---- incoming SXB1 (relayed by the loader) ---- */
static void take(const uint8_t* b, int n, int frame)
{
	switch (b[4]) {
	case 3: { /* STATUS: u8 joined, u32 id, u32 rtt_us, u16 players, name */
		if (n < 17 || b[5] > 1) { s_bad++; return; }
		uint16_t np;
		__builtin_memcpy(&np, b + 14, 2);
		int joined = b[5], id = (int)u32at(b + 6);
		if (joined && (!s_linked || id != s_myId)) {
			char* q = ps(s_buf, "Net play: joined the server as #");
			q = pd(q, id); q = ps(q, ", players here: "); pd(q, np);
			duo_say(s_buf);
		} else if (!joined && (!s_linked || s_myId)) {
			/* the bridge's own words, e.g. "bridge stopped" or "joining 1.2.3.4" (printable, no markup) */
			char* q = ps(s_buf, s_myId ? "Net play: off the server: " : "Net play: bridge found: ");
			int tl = n > 17 ? b[16] : 0;
			if (tl > n - 17) tl = n - 17;
			if (tl > 80) tl = 80;
			for (int i = 0; i < tl; ++i) { uint8_t c = b[17 + i]; *q++ = (c >= 0x20 && c < 0x7f && c != '~' && c != '<' && c != '>') ? (char)c : '?'; }
			*q = 0;
			duo_say(s_buf);
		}
		if (!joined && s_myId) pn_reset(); /* M15b50-pnut */
		s_linked = 1;
		s_linkSeen = frame;
		s_myId = joined ? id : 0;
		s_players = np;
		return;
	}
	case 4: { /* PEER: u32 id, u32 age, u8 nl, name, STATE */
		if (n < 14) { s_bad++; return; }
		uint32_t id = u32at(b + 5);
		int nl = b[13];
		if (nl > 32 || 14 + nl + NP_STATE_LEN > n || !id) { s_bad++; return; }
		const uint8_t* st = b + 14 + nl;
		float x = f32at(st + 8), y = f32at(st + 12), z = f32at(st + 16), h = f32at(st + 20);
		if (!sane(x) || !sane(y) || !sane(z) || !(h > -720.f && h < 720.f)) { s_bad++; return; }
		NpPeer* p = peer(id, 1);
		if (!p) return;
		int fresh = !p->seen;
		/* M13h: kept in radians, as the game's heading natives take and give it (SXB1 has degrees) */
		p->x = x; p->y = y; p->z = z; p->heading = h * (3.14159265f / 180.f);
		float vx = f32at(st + 28), vy = f32at(st + 32), vz = f32at(st + 36), sp = f32at(st + 24);
		p->vx = sane(vx) && vx > -100.f && vx < 100.f ? vx : 0;
		p->vy = sane(vy) && vy > -100.f && vy < 100.f ? vy : 0;
		p->vz = sane(vz) && vz > -100.f && vz < 100.f ? vz : 0;
		p->speed = sp >= 0.f && sp < 200.f ? sp : 0;
		__builtin_memcpy(&p->model, st + 60, 8);
		__builtin_memcpy(&p->vehModel, st + 52, 8);
		__builtin_memcpy(&p->flags, st + 42, 2);
		__builtin_memcpy(&p->weapon, st + 44, 4);
		pn_peer_state(p, st); /* M15b50-pnut: health for the plates */
		{ /* M15b18: each weapon seen on the server, once (up to 48) */
			static uint32_t seenW[48];
			static int nW;
			int known = p->weapon == 0;
			for (int k = 0; k < nW && !known; ++k) known = seenW[k] == p->weapon;
			if (!known && nW < 48) {
				seenW[nW++] = p->weapon;
				char* q = ps(s_buf, "np: weapon seen ");
				q = px32(q, p->weapon); q = ps(q, " from #"); pd(q, (int)p->id);
				duo_log(s_buf);
			}
		}
		p->seatParent = u32at(st + 68); /* M15b3 */
		p->seat = (int8_t)st[80];
		{
			float ax = f32at(st + 84), ay = f32at(st + 88), az = f32at(st + 92);
			if (sane(ax) && sane(ay) && sane(az)) { p->aim[0] = ax; p->aim[1] = ay; p->aim[2] = az; }
			else p->flags &= (uint16_t)~(F_AIMING | F_SHOOTING);
		}
		if ((p->flags & F_SHOOTING) && p->shots < 3) p->shots++; /* one bullet per state with a shot */
		{ /* M14b: take-offs (SixM takeoff.rs detect_takeoff): climb or vault starting; a jump not out of a climb */
			uint16_t was = p->prevFlags, now = p->flags;
			if (!(now & (F_IN_VEHICLE | F_DEAD | F_RAGDOLL))) {
				if ((now & (F_CLIMBING | F_VAULTING)) && !(was & (F_CLIMBING | F_VAULTING))) p->climbDue = 1;
				else if ((now & F_JUMPING) && !(was & (F_JUMPING | F_CLIMBING | F_VAULTING))) p->jumpDue = 1;
			}
			p->prevFlags = now;
		}
		p->seen = frame ? frame : 1;
		s_got++;
		if (fresh) {
			for (int i = 0; i < nl; ++i) p->name[i] = (b[14 + i] >= 0x20 && b[14 + i] < 0x7f && b[14 + i] != '~' && b[14 + i] != '<' && b[14 + i] != '>') ? (char)b[14 + i] : '?';
			p->name[nl] = 0;
			p->blipTick = frame - 30;
			char* q = ps(s_buf, "Net play: ");
			q = ps(q, p->name[0] ? p->name : "a player");
			npt_step(NPT_JOIN, p->id, 0, 0);
			q = ps(q, " is here (map marker), at ");
			q = pf(q, x); q = ps(q, ", "); q = pf(q, y); q = ps(q, ", "); pf(q, z);
			duo_say(s_buf);
		}
		return;
	}
	case 5: { /* LEFT */
		if (n < 9) { s_bad++; return; }
		NpPeer* p = peer(u32at(b + 5), 0);
		if (p) peer_gone(p, " left");
		return;
	}
	case 7: /* PANEL (M15b: drawn on the TV) */
		panel_take(b, n);
		return;
	case 8: { /* M15a NOTIFY: u16 ms, u8 len, text: a server script's message, or a chat line, on the ticker */
		if (n < 8) { s_bad++; return; }
		int tl = b[7];
		if (tl > n - 8) tl = n - 8;
		if (tl > 160) tl = 160;
		if (!tl) return;
		if (s_noteN >= NP_NOTE_Q) { s_notesDropped++; return; }
		/* M15a2: plain characters only (letters, digits, space and . , : ! ? ' ( ) / + # * - _) */
		char* q = s_noteQ[s_noteN++];
		for (int i = 0; i < tl; ++i) {
			uint8_t c = b[8 + i];
			int ok = (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9');
			for (const char* k = " .,:!?'()/+#*-_"; *k && !ok; ++k) ok = c == (uint8_t)*k;
			*q++ = ok ? (char)c : ' ';
		}
		*q = 0;
		return;
	}
	case 9: { /* M15a CMD */
		if (n < 6) { s_bad++; return; }
		if (pn_cmd(b, n, frame)) return; /* M15b50-pnut: CMD 3 (pnut_hits), 5/6, 7, 8 */
		if (b[5] == 3 && n >= 30) { /* DAMAGE: u32 from, i32 damage, u64 weapon, i32 bone, u8 kind */
			uint32_t from = u32at(b + 6);
			int32_t dmg = (int32_t)u32at(b + 10), bone = (int32_t)u32at(b + 22);
			uint64_t weapon;
			__builtin_memcpy(&weapon, b + 14, 8);
			if (dmg <= 0 || dmg > 1000 || !s_myId) return;
			NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
			if (!(me.slot[0] | me.slot[1])) return;
			NpPeer* p = peer(from, 0);
			uint64_t src[2] = {0, 0};
			if (p && p->pState == 2 && ent_exists(p->ped)) { src[0] = p->ped[0]; src[1] = p->ped[1]; } /* their puppet: the kill is theirs */
			nat_call(NP_APPLY_DAMAGE, (uint64_t[]){me.slot[0], me.slot[1], (uint64_t)(int64_t)dmg, (uint64_t)(int64_t)bone, src[0], src[1], 0, (uint32_t)weapon}, 8);
			if (++s_hitsIn <= 20) {
				char* q = ps(s_buf, "np: hit by #");
				q = pd(q, (int)from); q = ps(q, " for "); q = pd(q, dmg);
				q = ps(q, src[0] | src[1] ? " (their puppet credited)" : " (no puppet here)");
				duo_log(s_buf);
			}
			return;
		}
		if (b[5] == 53) { mask_take(b, n); return; } /* M15b60-keys INPUT_MASK */
		if (b[5] == 65) { chords_take(b, n); return; } /* XEL port CHORDS */
		if (b[5] == 55) { wanted_take(b, n, frame); return; } /* M15b66 WANTED */
		if (b[5] == 56) { car_take(b, n, frame); return; } /* M15b70 CAR */
		if (cv_cmd(b, n, frame)) return; /* XEL port, PC look: CMD 68, 69 */
		if (feat_cmd(b, n, frame)) return; /* XEL port: CMD 66, 67 */
		if (fx_cmd(b, n, frame)) return; /* XEL port: CMD 57-60 */
		if (anim_cmd(b, n, frame)) return; /* XEL port: CMD 62 */
		if (scene_cmd(b, n, frame)) return; /* XEL port: CMD 63, 64 */
		if (health_cmd(b, n)) return; /* XEL port: CMD 61 */
		if (b[5] == 71) { wear_take(b, n, frame); return; } /* M15b72 WEAR */
		if (b[5] == 70) { fade_take(b, n, frame); return; } /* M15b71 FADE */
		if (b[5] == 74) { label_take(b, n, frame); return; } /* M15b76 LABELS */
		if (b[5] == 73) { noclip_take(b, n, frame); return; } /* M15b75 NOCLIP */
		if (b[5] == 72) { /* M15b75 CALL: one game function for the bridge (a server's script never names it, see natives.rs) */
			static uint8_t r[1300] __attribute__((aligned(8)));
			int len = scripthost_bridge_call(b + 6, n - 6, r + 5, (int)sizeof r - 5);
			if (!len) { s_bad++; return; }
			bridge_undo_note(b + 6, n - 6);
			r[0] = 'S'; r[1] = 'X'; r[2] = 'B'; r[3] = '1'; r[4] = 0x6f;
			send_to_loader(r, len + 5);
			return;
		}
		if (s_hitsIn + s_notes < 40 && b[5] != 4 && b[5] != 3) { char* q = ps(s_buf, "np: cmd "); pd(q, b[5]); duo_log(s_buf); }
		if (b[5] == 4) { capture_take(b, n, frame); return; } /* M15b CAPTURE: u8 on, u8 typing */
		if (b[5] == 1 || b[5] == 2) { fx_take(b, n); return; } /* M15b43m */
		return;
	}
	case 14: nv_take(b, n, frame); return; /* M15b5 SPEAK */
	case 15: { /* M15b46 LOOK: u32 id, u64 model, u32 preset, u8 n, n x (u32 item, u32 variant) */
		if (n < 22 || b[21] > 40 || n < 22 + 8 * b[21]) { s_bad++; return; }
		NpPeer* p = peer(u32at(b + 5), 0);
		if (!p) return; /* the bridge sends it again in 5 s */
		uint32_t h = 2166136261u;
		for (int i = 9; i < 22 + 8 * b[21]; ++i) h = (h ^ b[i]) * 16777619u;
		if (h == p->lkHash) return;
		p->lkHash = h; p->lkN = b[21];
		__builtin_memcpy(&p->lkModel, b + 9, 8); p->lkPreset = u32at(b + 17);
		for (uint32_t i = 0; i < p->lkN; ++i) { p->lk[i][0] = u32at(b + 22 + 8 * i); p->lk[i][1] = u32at(b + 26 + 8 * i); }
		p->oFails = 0; p->oTick = frame - 60; /* a new look: (re)apply, blacklist cleared */
		if (p->oState != 0 && npt_sw() & NPS_LOOKS) of_log(p, "new look, items", p->lkN, " (re-apply queued)");
		p->oState = 0;
		return;
	}
	default: s_bad++;
	}
}

/* ---- outgoing: the local player's state ---- */
/* M14a: small sine and cosine (no libm here): range-reduced to [-pi, pi], then a 9th-order series */
static float np_sin(float x)
{
	const float pi = 3.14159265f, tau = 6.2831853f;
	if (!(x > -1000.f && x < 1000.f)) return 0;
	while (x > pi) x -= tau;
	while (x < -pi) x += tau;
	if (x > pi / 2) x = pi - x;
	else if (x < -pi / 2) x = -pi - x;
	float x2 = x * x;
	return x * (1.f - x2 / 6.f * (1.f - x2 / 20.f * (1.f - x2 / 42.f * (1.f - x2 / 72.f))));
}
static float np_cos(float x) { return np_sin(x + 1.57079633f); }
static int s_shot; /* M14a: a shot left on a frame between two sends */
static int s_move; /* M14b: 1 a jump, 2 a climb, begun on a frame between two sends */
static int s_duck = 0;
static int s_jumpLogs, s_duckLogs;
/* M14c: crouch finder: the player's config flags 0..511, 32 a frame (a full pass each 16 frames); a flag that changes
 * is logged (at most 40 lines a minute), to see which follows crouching */
static uint32_t s_cfg[16], s_cfgSeen;
static int s_cfgPass, s_cfgLogs, s_cfgMinute;
static __attribute__((unused)) void config_scan(int frame)
{
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	if (!(me.slot[0] | me.slot[1])) return;
	int w = (frame & 15);
	uint32_t bits = 0;
	for (int k = 0; k < 32; ++k)
		if (nat_call(NP_CONFIG_FLAG, (uint64_t[]){me.slot[0], me.slot[1], (uint64_t)(w * 32 + k), 1}, 4) & 0xff) bits |= 1u << k;
	if (frame - s_cfgMinute >= 1800) { s_cfgMinute = frame; s_cfgLogs = 0; }
	if (s_cfgSeen & (1u << w)) {
		uint32_t ch = bits ^ s_cfg[w];
		for (int k = 0; k < 32 && ch; ++k)
			if (ch & (1u << k)) {
				ch &= ~(1u << k);
				if (s_cfgLogs >= 40) break;
				s_cfgLogs++;
				char* q = ps(s_buf, "np: config flag ");
				q = pd(q, w * 32 + k);
				ps(q, (bits >> k) & 1 ? " on" : " off");
				duo_log(s_buf);
			}
	}
	s_cfg[w] = bits;
	s_cfgSeen |= 1u << w;
	(void)s_cfgPass;
}

static void send_state(int frame)
{
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	uint64_t e[2] = {me.slot[0], me.slot[1]};
	if (!(e[0] | e[1])) return;
	NativeResult vr = nat_result(NATIVE_GET_VEHICLE_PED_IS_IN, (uint64_t[]){e[0], e[1], 0}, 3);
	int inVeh = (vr.slot[0] | vr.slot[1]) != 0;
	uint64_t body[2] = {inVeh ? vr.slot[0] : e[0], inVeh ? vr.slot[1] : e[1]}; /* SXB1: the vehicle's place when in one */
	NativeVector3 pos = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){body[0], body[1], 1}, 3);
	NativeVector3 vel = nat_vec3(NP_GET_ENTITY_SPEED_VECTOR, (uint64_t[]){body[0], body[1], 0}, 3);
	union { uint64_t u; float f; } hd = {nat_call(NP_GET_ENTITY_HEADING, (uint64_t[]){body[0], body[1]}, 2)};
	uint64_t model = nat_call(NP_GET_ENTITY_MODEL, (uint64_t[]){e[0], e[1]}, 2);
	uint64_t vmodel = inVeh ? nat_call(NP_GET_ENTITY_MODEL, (uint64_t[]){vr.slot[0], vr.slot[1]}, 2) : 0;
	uint64_t wout[2] __attribute__((aligned(16))) = {0, 0};
	nat_call(NP_GET_CURRENT_PED_WEAPON, (uint64_t[]){e[0], e[1], (uint64_t)(uintptr_t)wout, 0, 0}, 5);
	int dead = (nat_call(NP_IS_ENTITY_DEAD, (uint64_t[]){e[0], e[1]}, 2) & 0xff) != 0;
	int shooting = !inVeh && (s_shot || (nat_call(NP_IS_PED_SHOOTING, (uint64_t[]){e[0], e[1]}, 2) & 0xff) != 0);
	s_shot = 0;
	int aiming = !inVeh && (nat_call(NP_IS_FREE_AIMING, (uint64_t[]){0}, 1) & 0xff) != 0;
	int health = (int)nat_call(NP_GET_ENTITY_HEALTH, (uint64_t[]){e[0], e[1]}, 2);
	if (!sane(pos.x) || !sane(pos.y) || !sane(pos.z)) return;
	float sp2 = vel.x * vel.x + vel.y * vel.y + vel.z * vel.z, speed;
	__asm__("sqrtss %1, %0" : "=x"(speed) : "x"(sp2));
	if (!(speed < 999.f)) speed = 0, vel.x = vel.y = vel.z = 0;
	uint16_t flags = 0;
	if (inVeh) flags |= F_IN_VEHICLE | F_DRIVER; /* M13a: driver assumed (seat not read yet) */
	else if (speed > 5.5f) flags |= F_SPRINTING;
	else if (speed > 2.5f) flags |= F_RUNNING;
	else if (speed > 0.3f) flags |= F_WALKING;
	if (dead) flags |= F_DEAD;
	/* M14b: jumping, climbing, vaulting, in the air, ragdoll (SixM net.rs); a jump or climb begun on the frame
	 * between sends is kept (s_move) */
	if (!inVeh && !dead) {
		if (s_move & 1 || (nat_call(NP_IS_JUMPING, (uint64_t[]){e[0], e[1]}, 2) & 0xff)) flags |= F_JUMPING | F_IN_AIR;
		if (s_move & 2 || (nat_call(NP_IS_CLIMBING, (uint64_t[]){e[0], e[1]}, 2) & 0xff)) flags |= F_CLIMBING;
		if (nat_call(NP_IS_VAULTING, (uint64_t[]){e[0], e[1]}, 2) & 0xff) flags |= F_VAULTING;
		if ((nat_call(NP_IS_IN_AIR, (uint64_t[]){e[0], e[1]}, 2) & 0xff) || (nat_call(NP_IS_FALLING, (uint64_t[]){e[0], e[1]}, 2) & 0xff)) flags |= F_IN_AIR;
		if (nat_call(NP_IS_RAGDOLL, (uint64_t[]){e[0], e[1]}, 2) & 0xff) flags |= F_RAGDOLL;
		/* M14c: crouch, if IS_PED_DUCKING says so in this build (logged when it changes, to check) */
		int duck = (nat_call(NP_IS_DUCKING, (uint64_t[]){e[0], e[1]}, 2) & 0xff) != 0;
		/* M14d: IS_PED_DUCKING and the config flags never change on crouch in this build; found by diffing the
		 * player's memory standing vs crouched (2 rounds, 2026-12-14): in the block at entity+0xD8, +0x18C0 is set
		 * and +0x128 is empty only while crouched */
		{
			uint64_t h[2] __attribute__((aligned(16))) = {e[0], e[1]};
			uintptr_t ent = ((uintptr_t (*)(void*))(uintptr_t)NP_ENTITY_FROM_HANDLE)(h);
			uintptr_t blk = ent ? *(volatile uintptr_t*)(ent + 0xd8) : 0;
			if (blk >= 0x1000000000ull && blk < 0x2000000000ull && !(blk & 7)
			    && *(volatile uint64_t*)(blk + 0x18c0) != 0 && *(volatile uint64_t*)(blk + 0x128) == 0) duck = 1;
		}
		if (duck) flags |= F_CROUCHING;
		if (duck != s_duck) { s_duck = duck; if (s_duckLogs < 6) { s_duckLogs++; duo_log(duck ? "np: crouch on" : "np: crouch off"); } }
	}
	s_move = 0;
	float aim[3] = {0, 0, 0};
	if (shooting || aiming) {
		/* M14a: the point aimed at, 60 m along the rendered camera's view (SixM world.rs aim_state) */
		if (shooting) flags |= F_SHOOTING;
		if (aiming) flags |= F_AIMING;
		NativeVector3 cc = nat_vec3(NP_CAM_COORD, NULL, 0);
		NativeVector3 cr = nat_vec3(NP_CAM_ROT, (uint64_t[]){2}, 1);
		if (sane(cc.x) && sane(cc.y) && sane(cc.z) && sane(cr.x) && sane(cr.z)) {
			float reach = 60.f * np_cos(cr.x);
			aim[0] = cc.x - np_sin(cr.z) * reach; aim[1] = cc.y + np_cos(cr.z) * reach; aim[2] = cc.z + 60.f * np_sin(cr.x);
		} else {
			NativeVector3 fw = nat_vec3(NP_GET_ENTITY_FORWARD_VECTOR, (uint64_t[]){e[0], e[1], 0}, 3);
			aim[0] = pos.x + fw.x * 20.f; aim[1] = pos.y + fw.y * 20.f; aim[2] = pos.z + fw.z * 20.f;
		}
	}
	/* M13h: the game's heading is in radians; SXB1 carries degrees (the bridges and SixM's world.rs heading()) */
	float h = hd.f * (180.f / 3.14159265f);
	if (!(h > -720.f && h < 720.f)) h = 0;

	uint8_t b[5 + NP_STATE_LEN] __attribute__((aligned(8)));
	__builtin_memset(b, 0, sizeof b);
	__builtin_memcpy(b, "SXB1\x02", 5);
	uint8_t* s = b + 5;
	uint32_t seq = ++s_seq, t = (uint32_t)frame * 33u;
	int16_t hp = (int16_t)(health > 0 && health < 30000 ? health : (dead ? 0 : 200));
	int8_t seat = inVeh ? -1 : -128;
	__builtin_memcpy(s + 0, &seq, 4);
	__builtin_memcpy(s + 4, &t, 4);
	__builtin_memcpy(s + 8, &pos.x, 4);
	__builtin_memcpy(s + 12, &pos.y, 4);
	__builtin_memcpy(s + 16, &pos.z, 4);
	__builtin_memcpy(s + 20, &h, 4);
	__builtin_memcpy(s + 24, &speed, 4);
	__builtin_memcpy(s + 28, &vel.x, 4);
	__builtin_memcpy(s + 32, &vel.y, 4);
	__builtin_memcpy(s + 36, &vel.z, 4);
	__builtin_memcpy(s + 40, &hp, 2);
	__builtin_memcpy(s + 42, &flags, 2);
	__builtin_memcpy(s + 44, &wout[0], 8);
	__builtin_memcpy(s + 52, &vmodel, 8);
	__builtin_memcpy(s + 60, &model, 8);
	/* +68 seat_parent: the server's car we drive, on a server that needs it (XEL port; 0 before, as everywhere else) */
	uint32_t parent = inVeh && (s_xf.mask & NPF_CARS) ? pn_car_of(vr.slot) : 0;
	__builtin_memcpy(s + 68, &parent, 4);
	/* +72 pitch 0, +76 roll 0 */
	s[80] = (uint8_t)seat;
	__builtin_memcpy(s + 84, aim, 12);
	send_to_loader(b, (int)sizeof b);
	s_sent++;
}

/* ---- puppets ---- */
static void ped_place(const uint64_t* e, float x, float y, float z, float h)
{
	npt_step(NPT_PLACE, s_trPeer, 0, 0);
	nat_call(NP_SET_ENTITY_POS, (uint64_t[]){e[0], e[1], vxy(x, y), fs(z), 0, 0, 0, 0}, 8);
	nat_call(NP_SET_ENTITY_HEADING, (uint64_t[]){e[0], e[1], fs(h)}, 3);
}

/* M15b31: the move logs restart with every new or reused puppet (M15b30's 12 lines were all spent on a public server
 * before the laptop walker test, so that test logged none) */
static int32_t s_mvLogs, s_mvTick, s_mbrLogs, s_mbrTick, s_snapLogs;
/* M15b34: the gap split along their direction of travel (+ = puppet behind) and sideways (+ = left), and the puppet's
 * own measured speed between path log lines, set by puppet_move before mv_why */
static float s_mvAlong, s_mvLat, s_mvPx, s_mvPy; static int32_t s_mvPf;
static int32_t s_wkLogs; static float s_wkM, s_wkR; /* M15b35: walker go-to logs; mbr and rate for mv_why */
#define NP_MOVE_RATE 0x7060ef0u /* M15b35: SET_PED_MOVE_RATE_OVERRIDE 5AF5C62EF7A407F0 (ped, float 1..1.15) */
static void puppet_setup(NpPeer* p, int frame)
{
	s_mvLogs = s_mbrLogs = s_snapLogs = 0; s_mvPx = s_mvPy = 0.f; s_mvPf = 0;
	s_wkLogs = 0; p->wkGait = p->wkRate = 0; /* M15b35 */
	p->wTick = frame; /* M15b27: no weapon hand-over for 15 frames after it appears (M15b25 crashed arming one in its first frame) */
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	uint64_t* e = p->ped;
	nat_call(NP_SET_MISSION, (uint64_t[]){e[0], e[1], 1, 1}, 4);
	/* M15a: hittable: what our player takes off goes to their player as a hit (puppet_hits), then is put back.
	 * M15a2: off (NP_HITS_OUT 0): invincible as before */
	nat_call(NP_SET_INVINCIBLE, (uint64_t[]){e[0], e[1], NP_HITS_OUT ? 0 : 1}, 3);
	if (NP_HITS_OUT) {
		nat_call(NP_SET_HEALTH, (uint64_t[]){e[0], e[1], NP_PUPPET_HP, 0, 0, 0, 0}, 7);
		nat_call(NP_CLEAR_LAST_DAMAGE, (uint64_t[]){e[0], e[1]}, 2);
	}
	{ /* what the game kept (it caps a ped's health by its model): that is the mark hits are counted from */
		int hp = (int)nat_call(NP_GET_ENTITY_HEALTH, (uint64_t[]){e[0], e[1]}, 2);
		p->hpSet = hp > 0 && hp <= 10000 ? hp : NP_PUPPET_HP;
	}
	uint32_t grp = (uint32_t)nat_call(NP_GET_REL_GROUP, (uint64_t[]){me.slot[0], me.slot[1]}, 2);
	if (grp) nat_call(NP_SET_REL_GROUP, (uint64_t[]){e[0], e[1], grp}, 3);
	nat_call(NP_BLOCK_EVENTS, (uint64_t[]){e[0], e[1], 1}, 3);
	nat_call(NP_KEEP_TASK, (uint64_t[]){e[0], e[1], 0}, 3);
	nat_call(NP_FLEE_ATTR, (uint64_t[]){e[0], e[1], 0, 0}, 4);
	nat_call(NP_MOVE_RATE, (uint64_t[]){e[0], e[1], fs(1.f)}, 3); /* M15b35: a parked puppet may still have a sprint boost */
	ped_place(e, p->x, p->y, p->z, p->heading);
	char* q = ps(s_buf, "np: puppet for #");
	q = pd(q, (int)p->id); q = ps(q, " live after "); q = pd(q, frame - p->pTick); q = ps(q, " frames, try "); pd(q, p->pTries + 1);
	duo_log(s_buf);
	q = ps(s_buf, "Net play: ");
	q = ps(q, p->name[0] ? p->name : "a player");
	ps(q, p->pTries >= 2 ? " is shown in the world (stand-in model)" : " is shown in the world");
	duo_say(s_buf);
	p->pState = 2;
	p->oState = p->oFails >= 2 ? 2 : 0; p->oTick = frame; /* M15b41 */
	p->pMoving = 0;
	p->pTask = frame;
	p->pNext = frame + 30;
}

/* M13e: drive their vehicle puppet: their velocity plus a pull toward where they are (wheels roll, no jumps),
 * placed directly only when 15 m off. */
static void vehicle_drive(NpPeer* p, int frame)
{
	uint64_t* v = p->veh;
	int age = frame - p->seen;
	float t = (float)(age < 10 ? age : 10) / 30.f;
	float tx = p->x + p->vx * t, ty = p->y + p->vy * t, tz = p->z + p->vz * t;
	NativeVector3 c = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){v[0], v[1], 1}, 3);
	float ex = tx - c.x, ey = ty - c.y, ez = tz - c.z, d = ex * ex + ey * ey + ez * ez;
	__asm__("sqrtss %1, %0" : "=x"(d) : "x"(d));
	if (d > 15.f) {
		nat_call(NP_SET_ENTITY_POS, (uint64_t[]){v[0], v[1], vxy(tx, ty), fs(tz), 0, 0, 0, 0}, 8);
		nat_call(NP_SET_ENTITY_HEADING, (uint64_t[]){v[0], v[1], fs(p->heading)}, 3);
		nat_call(NP_SET_VELOCITY, (uint64_t[]){v[0], v[1], vxy(p->vx, p->vy), fs(p->vz)}, 4);
		nat_call(NP_SET_ANGULAR_VELOCITY, (uint64_t[]){v[0], v[1], vxy(0.f, 0.f), fs(0.f)}, 4);
		return;
	}
	/* M13i: across the ground only; up and down are the car's own (gravity, suspension), pulled only when 2 m off */
	float k = 1.2f, cx = ex * k, cy = ey * k;
	float cl = cx * cx + cy * cy;
	if (cl > 36.f) { __asm__("sqrtss %1, %0" : "=x"(cl) : "x"(cl)); cx *= 6.f / cl; cy *= 6.f / cl; }
	NativeVector3 cv = nat_vec3(NP_GET_ENTITY_SPEED_VECTOR, (uint64_t[]){v[0], v[1], 0}, 3);
	/* M13j: blocked (well behind and much slower than them for ~1 s, e.g. against a car or a post): placed where
	 * they are instead of being pushed on into it */
	float own = cv.x * cv.x + cv.y * cv.y, want = p->vx * p->vx + p->vy * p->vy;
	if (d > 5.f && want > 4.f && own < want * 0.25f) {
		if (++p->vStuck >= 30) {
			p->vStuck = 0;
			nat_call(NP_SET_ENTITY_POS, (uint64_t[]){v[0], v[1], vxy(tx, ty), fs(tz), 0, 0, 0, 0}, 8);
			nat_call(NP_SET_ENTITY_HEADING, (uint64_t[]){v[0], v[1], fs(p->heading)}, 3);
			nat_call(NP_SET_VELOCITY, (uint64_t[]){v[0], v[1], vxy(p->vx, p->vy), fs(p->vz)}, 4);
			duo_log("np: vehicle puppet was blocked, placed");
			return;
		}
	} else p->vStuck = 0;
	float vz = cv.z;
	if (ez > 2.f || ez < -2.f) vz = p->vz + (ez > 0 ? ez - 2.f : ez + 2.f);
	nat_call(NP_SET_VELOCITY, (uint64_t[]){v[0], v[1], vxy(p->vx + cx, p->vy + cy), fs(vz)}, 4);
	/* M13i: on its side or roof for ~half a second: back on its wheels */
	if ((frame & 7) == 0) {
		union { uint64_t u; float f; } up = {nat_call(NP_GET_UPRIGHT, (uint64_t[]){v[0], v[1]}, 2)};
		if (up.f < 0.4f) {
			if (++p->vFlip >= 2) {
				nat_call(NP_ON_GROUND_PROPERLY, (uint64_t[]){v[0], v[1], 0, 0, 0}, 5);
				nat_call(NP_SET_ENTITY_HEADING, (uint64_t[]){v[0], v[1], fs(p->heading)}, 3);
				p->vFlip = 0;
				duo_log("np: vehicle puppet put back on its wheels");
			}
		} else p->vFlip = 0;
	}
	/* M13g: turning set every frame as an angular velocity (yaw toward their heading, no roll or pitch spin), so a
	 * bump can't leave the car spinning; the M13e heading nudges every second frame fought the physics. */
	union { uint64_t u; float f; } hd = {nat_call(NP_GET_ENTITY_HEADING, (uint64_t[]){v[0], v[1]}, 2)};
	float dh = p->heading - hd.f; /* radians */
	while (dh > 3.14159265f) dh -= 6.2831853f;
	while (dh < -3.14159265f) dh += 6.2831853f;
	float wz = dh * 4.f;
	if (wz > 4.f) wz = 4.f;
	if (wz < -4.f) wz = -4.f;
	/* M13i: only the yaw is set; its own roll and pitch motion is kept (bumps, suspension) */
	NativeVector3 rv = nat_vec3(NP_GET_ROT_VELOCITY, (uint64_t[]){v[0], v[1]}, 2);
	nat_call(NP_SET_ANGULAR_VELOCITY, (uint64_t[]){v[0], v[1], vxy(rv.x, rv.y), fs(wz)}, 4);
}

/* M15b16 TEST: no vehicle puppets at all. The EU crash (CE-108255-1) came while a car request had been pending for
 * 41 s; while one is pending, hook_vehicle.inc scans the game's raw vehicle pool every frame. Players in cars are shown
 * as characters and markers only; each car they would have had is logged with its model. */
/* M15b24: vehicle puppets back on (M15b16 crashed with them off: they were not the cause); each spawn logs its model */
#define NP_NO_VEHICLE_PUPPETS (npt_sw() & NPS_NO_CARS) /* M15b26: switches.txt "no_cars" */
static uint64_t s_vehSaid[16];

/* their vehicle: returns 1 while the puppet is driving it (nothing else to do this frame) */
static int vehicle_tick(NpPeer* p, int frame)
{
	int want = (p->flags & F_IN_VEHICLE) && (p->flags & F_DRIVER) && !(p->flags & F_DEAD);
	uint64_t vm = p->vehModel ? p->vehModel : NP_DEFAULT_CAR;
	if (NP_NO_VEHICLE_PUPPETS) {
		int i = (int)(p - s_p);
		if (!want) { s_vehSaid[i] = 0; return 0; }
		if (s_vehSaid[i] != vm) {
			s_vehSaid[i] = vm;
			char* q = ps(s_buf, "np: car not shown (test build): #");
			q = pd(q, (int)p->id); q = ps(q, " model ");
			q = px32(q, (uint32_t)(vm >> 32)); q = ps(q, ":"); px32(q, (uint32_t)vm);
			duo_log(s_buf);
		}
		(void)frame;
		return 0;
	}
	if (!want) {
		if (p->vState == 2) { /* they got out: so does the puppet; the car stays a while */
			nat_call(NP_CLEAR_TASKS_NOW, (uint64_t[]){p->ped[0], p->ped[1], 0, 0}, 4);
			nat_call(NP_SET_ENTITY_POS, (uint64_t[]){p->ped[0], p->ped[1], vxy(p->x, p->y), fs(p->z), 0, 0, 0, 0}, 8);
			nat_call(NP_SET_VELOCITY, (uint64_t[]){p->veh[0], p->veh[1], 0, 0}, 4);
			p->vState = 4;
			p->vDrop = frame + 600;
			p->vSeat = 0;
			duo_log("np: out of the vehicle puppet");
		}
		if (p->vState == 4 && frame >= p->vDrop) vehicle_drop(p);
		return 0;
	}
	if ((p->vState == 2 || p->vState == 4) && (p->vModel != vm || !ent_exists(p->veh))) {
		if (p->vModel == vm) { /* M15b29: the game took it away (not a car change): count it */
			static int goneLogs;
			npt_step(NPT_VEH_GONE, p->id, 0, 0);
			if (goneLogs++ < 30) duo_log("np: vehicle puppet gone (the game removed it), spawning again");
		}
		vehicle_drop(p);
	}
	if (p->vState == 4) { p->vState = 2; p->vSeat = 0; } /* back in the same car */
	if (p->vState == 0 && s_vehFor == -1 && s_pnSrvFor == -1 && frame >= p->vTick) { /* M15b50-pnut: not while a server car is made */
		s_vehFor = (int32_t)(p - s_p);
		p->vState = 1;
		p->vTick = frame;
		p->vModel = vm;
		npt_step(NPT_VEH_REQ, p->id, (uint32_t)(vm >> 32), (uint32_t)vm);
		duo_veh_request(vm, p->x, p->y, p->z, p->heading * (180.f / 3.14159265f)); /* takes degrees */
		{
			char* q = ps(s_buf, p->vehModel ? "np: spawning their vehicle " : "np: spawning a stand-in vehicle (none sent) ");
			q = px32(q, (uint32_t)(vm >> 32)); q = ps(q, ":"); px32(q, (uint32_t)vm);
			duo_log(s_buf);
		}
	}
	if (p->vState == 1 && s_vehFor == (int32_t)(p - s_p)) {
		uint64_t e[2];
		int r = duo_veh_result(e);
		if (r > 0) {
			s_vehFor = -1;
			p->veh[0] = e[0]; p->veh[1] = e[1];
			p->vState = 2;
			p->vSeat = 0;
			nat_call(NP_SET_MISSION, (uint64_t[]){e[0], e[1], 1, 1}, 4); /* M15b29: ours, so the game's clean-up leaves it (characters always were) */
			nat_call(NP_SET_INVINCIBLE, (uint64_t[]){e[0], e[1], 1}, 3);
			nat_call(NP_DOORS_LOCKED, (uint64_t[]){e[0], e[1], 2}, 3);
			nat_call(NP_ENGINE_ON, (uint64_t[]){e[0], e[1], 1, 1, 0}, 5);
			npt_step(NPT_VEH_OK, p->id, 0, 0);
			char* q = ps(s_buf, "np: vehicle puppet live after ");
			pd(q, frame - p->vTick);
			duo_log(s_buf);
		} else if (r < 0 || frame - p->vTick > 2100) {
			s_vehFor = r < 0 ? -1 : -2;
			p->vState = ++p->vTries >= 3 ? 5 : 0;
			p->vTick = frame + 300;
			duo_log(p->vState == 5 ? "np: vehicle puppet given up" : "np: vehicle puppet spawn failed, trying again");
		}
	}
	if (p->vState != 2) return 0;
	if (!p->vSeat || frame - p->vSeat >= 30) { /* in the driver's seat? */
		NativeResult in = nat_result(NATIVE_GET_VEHICLE_PED_IS_IN, (uint64_t[]){p->ped[0], p->ped[1], 0}, 3);
		if (in.slot[0] != p->veh[0] || in.slot[1] != p->veh[1]) {
			nat_call(NP_SET_PED_INTO_VEHICLE, (uint64_t[]){p->ped[0], p->ped[1], p->veh[0], p->veh[1], (uint64_t)(int64_t)-1}, 5);
			if (!p->vSeat) duo_log("np: puppet seated as driver");
		}
		p->vSeat = frame;
	}
	vehicle_drive(p, frame);
	return 1;
}

/* M15b3: a passenger (in a vehicle, not driving, a seat 0 and up) sits in that vehicle: the car of the player
 * whose seat_parent is theirs, else the nearest within 8 m of where they are, another player's car or ours. Checked
 * twice a second. Nothing found: the puppet moves as before. */
static int passenger_tick(NpPeer* p, int frame)
{
	int want = (p->flags & F_IN_VEHICLE) && !(p->flags & F_DRIVER) && !(p->flags & F_DEAD) && p->seat >= 0 && p->seat <= 6;
	if (!want) { unseat(p, p->rState == 1 ? "np: passenger puppet out of the vehicle" : 0); return 0; }
	if (frame < p->rTick) return p->rState == 1;
	p->rTick = frame + 15;
	uint64_t v[2] = {0, 0};
	float best = 64.f;
	for (int i = 0; i < NP_MAXP; ++i) {
		NpPeer* q = &s_p[i];
		if (q == p || !q->seen || q->vState != 2 || !ent_exists(q->veh)) continue;
		float dx = q->x - p->x, dy = q->y - p->y, dz = q->z - p->z, d = dx * dx + dy * dy + dz * dz;
		if (p->seatParent && q->seatParent == p->seatParent) d = 0;
		if (d < best) { best = d; v[0] = q->veh[0]; v[1] = q->veh[1]; }
	}
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	if (me.slot[0] | me.slot[1]) {
		NativeResult mv = nat_result(NATIVE_GET_VEHICLE_PED_IS_IN, (uint64_t[]){me.slot[0], me.slot[1], 0}, 3);
		if (mv.slot[0] | mv.slot[1]) {
			NativeVector3 c = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){mv.slot[0], mv.slot[1], 1}, 3);
			float dx = c.x - p->x, dy = c.y - p->y, dz = c.z - p->z, d = dx * dx + dy * dy + dz * dz;
			if (d < best) { best = d; v[0] = mv.slot[0]; v[1] = mv.slot[1]; }
		}
	}
	if (!(v[0] | v[1])) { unseat(p, p->rState == 1 ? "np: passenger's vehicle not here, moving on foot" : 0); return 0; }
	if (p->rState == 1 && p->ride[0] == v[0] && p->ride[1] == v[1]) {
		NativeResult in = nat_result(NATIVE_GET_VEHICLE_PED_IS_IN, (uint64_t[]){p->ped[0], p->ped[1], 0}, 3);
		if (in.slot[0] == v[0] && in.slot[1] == v[1]) return 1;
		/* M15b4: M15b3 put a seated passenger in again at every check (the car stalled each time and was
		   "blocked, placed" every ~1.5 s): only when it is in no vehicle at all, at most every 3 s, logged */
		if ((in.slot[0] | in.slot[1]) || frame - p->rSeated < 90) return 1;
		p->rAgain++;
		if (p->rAgain <= 5 || p->rAgain % 50 == 0) {
			char* q = ps(s_buf, "np: passenger in no vehicle, seated again (");
			q = pd(q, p->rAgain); q = ps(q, ") game said "); q = px32(q, (uint32_t)in.slot[0]); q = ps(q, " ours ");
			px32(q, (uint32_t)v[0]);
			duo_log(s_buf);
		}
	}
	/* their seat if this vehicle has it and it's free, else the first free one: never a seat someone (our player
	   included) is in */
	int maxp = (int)(uint32_t)nat_call(NP_MAX_PASSENGERS, (uint64_t[]){v[0], v[1]}, 2);
	if (maxp < 1 || maxp > 15) maxp = 1;
	int seat = -1;
	if (p->seat < maxp && (nat_call(NP_IS_SEAT_FREE, (uint64_t[]){v[0], v[1], (uint64_t)(int64_t)p->seat, 0}, 4) & 0xff)) seat = p->seat;
	for (int k = 0; seat < 0 && k < maxp; ++k)
		if (nat_call(NP_IS_SEAT_FREE, (uint64_t[]){v[0], v[1], (uint64_t)(int64_t)k, 0}, 4) & 0xff) seat = k;
	if (seat < 0) {
		if (p->rState != 2) duo_log("np: passenger's vehicle has no free seat, moving on foot");
		if (p->rState == 1) unseat(p, "np: passenger out (no seat)");
		p->rState = 2;
		return 0;
	}
	nat_call(NP_SET_PED_INTO_VEHICLE, (uint64_t[]){p->ped[0], p->ped[1], v[0], v[1], (uint64_t)(int64_t)seat}, 5);
	if (p->rState != 1) { char* q = ps(s_buf, "np: puppet seated as passenger, seat "); pd(q, seat); duo_log(s_buf); }
	p->ride[0] = v[0]; p->ride[1] = v[1];
	p->rState = 1;
	p->rSeated = frame;
	return 1;
}

/* M14a: the weapon in the puppet's hand follows theirs (given without ammo; it arrives some frames later), and each
 * shot they fire is one bullet from the puppet to their aim point with no damage: seen and heard, harms nothing */
/* M15b23: shots are replayed only for real guns, by the game's weapon group (pistol, revolver, SMG, rifle, MG,
 * shotgun, sniper). Melee, thrown, heavy, vehicle and unknown weapons fired as "bullets" crashed the game on EU
 * (CE-108255-1); FasterMP's PC side does the same filter. Each weapon skipped is logged once with its group.
 * M15b22 TEST notes: shots back as in M15b15 (M15b21, weapons held but no shots, ran 20 min on EU without a crash;
 * with shots it crashed in 2-4 min). Each shot whose weapon differs from the last shot's is logged, with how many shots
 * came before it, so the last line before a crash names the weapon. */
/* M15b24: shots are NOT replayed at all for now. M15b23 (real guns only) still crashed on EU after 13 min and ~740
 * shots in one firefight; with no shots M15b21 ran 20 min clean. The filter (shot_ok) stays for when shots return. */
#define NP_NO_SHOTS (!(npt_sw() & NPS_SHOTS)) /* M15b26: off unless switches.txt says "shots" */
#define NP_GET_WEAPONTYPE_GROUP 0x717c560u /* GET_WEAPONTYPE_GROUP(Hash) -> Hash */
#define NP_IS_WEAPON_VALID 0x7177aa0u
static int shot_ok(uint32_t w)
{
	static uint32_t lastW, lastOk;
	if (w == lastW) return (int)lastOk;
	static const uint32_t guns[] = {0x18d5fa97u /* pistol */, 0xbe5b8969u /* revolver */, 0xc6e9a5c5u /* SMG */,
	                                0x39d5c192u /* rifle */, 0x451b04bcu /* MG */, 0x33431399u /* shotgun */, 0xb7bbd827u /* sniper */};
	uint32_t g = 0;
	int ok = 0;
	if (nat_call(NP_IS_WEAPON_VALID, (uint64_t[]){w}, 1) & 0xff) {
		g = (uint32_t)nat_call(NP_GET_WEAPONTYPE_GROUP, (uint64_t[]){w}, 1);
		for (unsigned i = 0; i < sizeof guns / sizeof guns[0]; ++i) ok |= g == guns[i];
	}
	if (!ok) {
		static uint32_t said[64];
		static int nSaid;
		int known = 0;
		for (int i = 0; i < nSaid; ++i) known |= said[i] == w;
		if (!known && nSaid < 64) {
			said[nSaid++] = w;
			char* q = ps(s_buf, "np: shots not replayed for ");
			q = px32(q, w); q = ps(q, " (group "); q = px32(q, g); ps(q, ")");
			duo_log(s_buf);
		}
	}
	lastW = w; lastOk = (uint32_t)ok;
	return ok;
}
/* M15b27: weapons that never land (or aren't weapons here) are skipped for the whole session */
static uint32_t s_wBad[64];
static int s_wBadN;
static int wbad(uint32_t w)
{
	for (int i = 0; i < s_wBadN; ++i) if (s_wBad[i] == w) return 1;
	return 0;
}
static void wbad_add(uint32_t w, uint32_t id, const char* why)
{
	if (wbad(w) || s_wBadN >= 64) return;
	s_wBad[s_wBadN++] = w;
	npt_step(NPT_WEAPON_REFUSED, id, w, 0);
	char* q = ps(s_buf, "np: weapon ");
	q = px32(q, w); q = ps(q, " skipped for this session ("); q = ps(q, why); q = ps(q, ", #"); q = pd(q, (int)id); ps(q, ")");
	duo_log(s_buf);
}
static void puppet_arms(NpPeer* p, int frame)
{
	if (NP_NO_SHOTS) p->shots = 0;
	if (npt_sw() & NPS_NO_WEAPONS) { p->shots = 0; (void)frame; return; } /* M15b26: switches.txt "no_weapons" */
	uint64_t* e = p->ped;
	uint32_t want = p->weapon ? p->weapon : NP_UNARMED;
	if (want != p->wHeld && frame - p->wTick >= 15) {
		p->wTick = frame;
		int has = want == NP_UNARMED || (nat_call(NP_HAS_WEAPON, (uint64_t[]){e[0], e[1], want, 0, 0}, 5) & 0xff) != 0;
		if (has) {
			npt_step(NPT_WEAPON_SET, p->id, want, 0);
			nat_call(NP_SET_CURRENT_WEAPON, (uint64_t[]){e[0], e[1], want, 1, 0, 0, 0, 0}, 8);
			p->wHeld = want;
		} else {
			/* M15b27 (as psxnet beta.21): a weapon is handed over ONCE, and the call's result logged. 30 frames later, if
			 * the character still hasn't got it, that weapon is skipped for the rest of the session, for everyone (it never
			 * lands on this console). One the game says isn't a weapon is skipped straight away. M15b24 crashed while
			 * handing one weapon over every 15 frames; M15b25 still retried 3 times on every switch. */
			if (wbad(want)) { p->wHeld = want; return; }
			if (p->wTry == want) { /* given already: landed? */
				if (frame - p->wGives >= 30) {
					wbad_add(want, p->id, "never landed");
					p->wHeld = want;
				}
				return;
			}
			if (!(nat_call(NP_IS_WEAPON_VALID, (uint64_t[]){want}, 1) & 0xff)) {
				wbad_add(want, p->id, "not a weapon here");
				p->wHeld = want;
				return;
			}
			p->wTry = want;
			p->wGives = frame;
			npt_step(NPT_WEAPON_GIVE, p->id, want, 0);
			/* M15b68: the last value is the TYPE of the result object the game makes for this call. The game's garbage
			 * collector walks the script heap object by object and steps over each by the size in its type: payload + 8
			 * bytes, while the object takes payload + 0x18. It then skips zero words. With an empty type (0, until M15b66)
			 * it lands on the object's owner word, with a 4-byte integer (M15b67) on its flag bytes: both not zero, so it
			 * read them as an object and GTA crashed (CE-108255-1, game+0x2c07026 / 0x2c070e4). A payload of 16 bytes or
			 * more lands on the (zero) payload. We never read the result. */
			uint64_t rc = nat_call(NP_GIVE_WEAPON_DESC, (uint64_t[]){e[0], e[1], 0, 0, want, 0, 0, 0, 0, NP_RESULT_BOX}, 10);
			static int givenLogs;
			if (givenLogs < 400) {
				givenLogs++;
				char* q = ps(s_buf, "np: weapon given ");
				q = px32(q, want); q = ps(q, " to #"); q = pd(q, (int)p->id); q = ps(q, " (result "); q = px32(q, (uint32_t)rc);
				/* what the collector reads after it steps over the result object: all of these must be 0 (or rc itself 0) */
				const uint64_t* o = (const uint64_t*)(uintptr_t)rc;
				int ours = rc >= 0xf000000000ull && rc < 0xf100000000ull && !(rc & 7);
				ps(q, !ours ? " not on the heap)" : o[3] | o[4] ? " step NOT SAFE)" : " step safe)");
				duo_log(s_buf);
			}
		}
	}
	if (p->shots > 0 && frame - p->shotTick >= 3 && !(p->flags & F_IN_VEHICLE) && !(p->flags & F_DEAD)) {
		p->shots--;
		p->shotTick = frame;
		NativeVector3 c = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){e[0], e[1], 1}, 3);
		float dx = p->aim[0] - c.x, dy = p->aim[1] - c.y, f = dx * dx + dy * dy;
		__asm__("sqrtss %1, %0" : "=x"(f) : "x"(f));
		if (f < 0.5f) return;
		float fx = c.x + dx / f * 0.7f, fy = c.y + dy / f * 0.7f, fz = c.z + 0.45f;
		if (want == NP_UNARMED) return; /* M15b23: unarmed "shots" are punches: no pistol bullet stands in any more */
		uint32_t w = want;
		if (!shot_ok(w)) return;
		npt_step(NPT_SHOT, p->id, w, 0);
		{
			static uint32_t lastW, shotsN, lines;
			shotsN++;
			if (w != lastW && lines < 400) {
				lines++;
				char* q = ps(s_buf, "np: shot with ");
				q = px32(q, w); q = ps(q, " by #"); q = pd(q, (int)p->id);
				q = ps(q, " (shot "); q = pd(q, (int)shotsN); ps(q, ")");
				duo_log(s_buf);
				lastW = w;
			}
		}
		nat_call(NP_SHOOT_BULLET, (uint64_t[]){vxy(fx, fy), fs(fz), vxy(p->aim[0], p->aim[1]), fs(p->aim[2]),
		                                       0 /* damage */, 1, w, e[0], e[1], 1, fs(-1.f), 0}, 12);
	}
}

/* M15a: health our player (or our car) took off their puppet goes to them as a hit (SXB1 HIT), and is put back:
 * each game owns its own player's health (SixM combat.rs). Damage from anything else is just put back. A puppet
 * killed outright (a headshot) is a killing hit, and a new puppet stands in. */
static void send_hit(NpPeer* p, int dmg, uint32_t weapon, int kind, const NativeVector3* at)
{
	npt_step(NPT_HIT_OUT, p->id, weapon, (uint32_t)dmg);
	uint8_t h[38] = {'S', 'X', 'B', '1', 11};
	int32_t bone = -1;
	uint64_t w = weapon;
	__builtin_memcpy(h + 5, &p->id, 4);
	__builtin_memcpy(h + 9, &dmg, 4);
	__builtin_memcpy(h + 13, &w, 8);
	__builtin_memcpy(h + 21, &bone, 4);
	h[25] = (uint8_t)kind;
	__builtin_memcpy(h + 26, &at->x, 4);
	__builtin_memcpy(h + 30, &at->y, 4);
	__builtin_memcpy(h + 34, &at->z, 4);
	send_to_loader(h, 38);
	if (++s_hitsOut <= 20) {
		char* q = ps(s_buf, "np: our hit on #");
		q = pd(q, (int)p->id); q = ps(q, " for "); pd(q, dmg);
		duo_log(s_buf);
	}
}

static int puppet_hits(NpPeer* p, int frame)
{
	(void)frame;
	uint64_t* e = p->ped;
	if (!NP_HITS_OUT || !p->hpSet || (p->flags & F_DEAD) || p->pDead) return 0;
	int hp = (int)nat_call(NP_GET_ENTITY_HEALTH, (uint64_t[]){e[0], e[1]}, 2);
	int dead = (nat_call(NP_IS_ENTITY_DEAD, (uint64_t[]){e[0], e[1]}, 2) & 0xff) != 0;
	if (hp >= p->hpSet && !dead) return 0;
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	int ours = 0, kind = 1;
	if (me.slot[0] | me.slot[1]) {
		ours = (nat_call(NP_DAMAGED_BY, (uint64_t[]){e[0], e[1], me.slot[0], me.slot[1], 1, 1}, 6) & 0xff) != 0;
		if (!ours) { /* run over with our car */
			NativeResult vr = nat_result(NATIVE_GET_VEHICLE_PED_IS_IN, (uint64_t[]){me.slot[0], me.slot[1], 0}, 3);
			if ((vr.slot[0] | vr.slot[1]) && (nat_call(NP_DAMAGED_BY, (uint64_t[]){e[0], e[1], vr.slot[0], vr.slot[1], 1, 1}, 6) & 0xff)) ours = 1, kind = 2;
			if (ours && p->rState == 1) ours = 0; /* M15b3: a passenger hurt in a crash is not run over by us */
		}
	}
	if (ours) {
		uint64_t wout[2] __attribute__((aligned(16))) = {0, 0};
		if (kind == 1) nat_call(NP_GET_CURRENT_PED_WEAPON, (uint64_t[]){me.slot[0], me.slot[1], (uint64_t)(uintptr_t)wout, 0, 0}, 5);
		uint32_t w = (uint32_t)wout[0];
		if (kind == 1 && (!w || w == NP_UNARMED)) kind = 0; /* melee */
		int dmg = dead ? 1000 : p->hpSet - hp; /* killed outright: a killing hit (the bridge's limit is 1000) */
		if (dmg > 0) {
			NativeVector3 at = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){e[0], e[1], 1}, 3);
			send_hit(p, dmg, w, kind, &at);
		}
	}
	nat_call(NP_CLEAR_LAST_DAMAGE, (uint64_t[]){e[0], e[1]}, 2);
	if (dead) { /* a dead ped can't be healed: a new puppet stands in (their state says when they are dead) */
		duo_log(ours ? "np: puppet killed by our player; a new one stands in" : "np: puppet killed (not by us); a new one stands in");
		puppet_remove(p);
		p->pTries = 0;
		p->pTick = frame + 30;
		return 1;
	}
	nat_call(NP_SET_HEALTH, (uint64_t[]){e[0], e[1], (uint64_t)p->hpSet, 0, 0, 0, 0}, 7);
	return 0;
}

/* M15b31: which way puppet_move went, once a second, the first 40 after each new puppet */
/* M15b35: one " key value" log field, out of line (ps/pd inlined at every field cost the image ~1.5 KB) */
__attribute__((noinline)) static char* pkv(char* q, const char* k, int v) { return pd(ps(q, k), v); }

__attribute__((noinline)) static void mv_why(NpPeer* p, int frame, const char* why, float d)
{
	if (s_mvLogs >= 90 || frame - s_mvTick < 30) return;
	int el = frame - s_mvPf;
	float px = s_mvPx, py = s_mvPy;
	s_mvTick = frame; s_mvLogs++;
	char* q = ps(s_buf, "np: move path "); q = ps(q, why);
	q = pkv(q, " speed x100 ", (int)(p->speed * 100.f)); q = pkv(q, " d cm ", (int)(d * 100.f));
	/* M15b34: along/side cm and the puppet's own speed x100 since the last line (0 when not measured) */
	q = pkv(q, " al ", (int)(s_mvAlong * 100.f)); q = pkv(q, " lat ", (int)(s_mvLat * 100.f));
	if (el > 0 && el < 120 && (px != 0.f || py != 0.f)) {
		NativeVector3 c = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){p->ped[0], p->ped[1], 1}, 3);
		float mx = c.x - px, my = c.y - py, ms = mx * mx + my * my;
		__asm__("sqrtss %1, %0" : "=x"(ms) : "x"(ms));
		q = pkv(q, " ps x100 ", (int)(ms * 3000.f / (float)el));
		s_mvPx = c.x; s_mvPy = c.y;
	} else if (p->ped[0] || p->ped[1]) {
		NativeVector3 c = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){p->ped[0], p->ped[1], 1}, 3);
		s_mvPx = c.x; s_mvPy = c.y;
	}
	s_mvPf = frame;
	q = pkv(q, " flags ", (int)p->flags);
	if (s_wkM > 0.f) { q = pkv(q, " mbr x100 ", (int)(s_wkM * 100.f)); q = pkv(q, " rate x100 ", (int)(s_wkR * 100.f)); } /* M15b35 */
	pkv(q, " #", (int)p->id);
	duo_log(s_buf);
}

/* M15b35: the PC walker (SixM walk.rs steer() / Walker::plan) for a puppet on foot. M15b34 on real hardware: a 3.5 m/s
 * runner's puppet went 0.3-3.3 m/s and fell 5.7 m behind; a 6 m/s sprinter's never sprinted. Its go-to was given every
 * 8 frames, aimed 0.6 s ahead (inside the task's slow-down-to-arrive zone), at blend 1.8 for a run and 2.6 for a sprint.
 * Now, as PC:
 * - TASK_GO_STRAIGHT_TO_COORD (cmd 0x4e) aimed FAR ahead (6 s of travel, at least 40 m), at the gait (their game's
 *   walk/run/sprint flag wins, else speed with hysteresis); given again only on a gait change, a turn (25 deg at once,
 *   10 deg after 1 s), 1.5 m of sideways drift, half the way gone, the task ended (2 reads of status >= 3), or after 3 s
 * - every frame: the move blend for their pace + 0.6 x the lag (PC's curve: walk 1.5, run 4, sprint 7 m/s), never under
 *   their game's gait; the heading turned toward theirs (24 deg a frame at most) while they face where they go (PC: a copy
 *   left to turn itself drops out of its sprint); SET_PED_MOVE_RATE_OVERRIDE up to 1.15 when 0.8+ m behind at sprint pace
 * - stopped: one go-to to their spot ending on their heading (walk; run from 3 m), CLEAR_PED_TASKS when there
 * - switches.txt "walk_trim" (off by default): a pull of 28% of the gap a frame (at most 8 m/s; 3 m/s standing) with
 *   SET_ENTITY_COORDS_NO_OFFSET while 0.05-1.5 m off, moving and grounded (PC uses a raw SetPosition, not a native) */
#define NP_GO_STRAIGHT 0x71308a0u   /* TASK_GO_STRAIGHT_TO_COORD B0E190742894A84B: ped + 10 slots (+0 xyz, +10h speed, +14h ms -1, +1Ch slide, +20h heading) */
#define NP_TASK_STATUS 0x712c240u   /* GET_SCRIPT_TASK_STATUS 79CD772A880E4147 (ped, cmd id, 0) -> int; >= 3 ended (SixM) */
#define NP_CLEAR_TASKS 0x711db30u   /* CLEAR_PED_TASKS E9500D321E10C3ED (ped, 0, 0): winds down */
#define NP_SET_COORDS_NO_OFFSET 0x6f69ae0u /* SET_ENTITY_COORDS_NO_OFFSET 53E25C7ADC65CCAE (ped, Vector3, 1, 0, 0, 0.0) as SixM */
#define WK_ARRIVE 0.45f
#define WK_NO_HEADING 40000.f

static float wk_atan2(float y, float x) /* radians (duo.c atan2_deg) */
{
	float ax = x < 0 ? -x : x, ay = y < 0 ? -y : y;
	if (ax < 1e-6f && ay < 1e-6f) return 0.0f;
	float a = ax < ay ? ax / ay : ay / ax, s2 = a * a;
	float r = ((-0.0464964749f * s2 + 0.15931422f) * s2 - 0.327622764f) * s2 * a + a;
	if (ay > ax) r = 1.57079637f - r;
	if (x < 0) r = 3.14159274f - r;
	return y < 0 ? -r : r;
}
static float wk_wrap(float a) { while (a > 3.14159265f) a -= 6.2831853f; while (a < -3.14159265f) a += 6.2831853f; return a; }
static float wk_abs(float a) { return a < 0.f ? -a : a; }
static float wk_blend(float v) /* PC blend_for_speed: walk 1.5, run 4, sprint 7 m/s */
{
	return v <= 0.f ? 0.f : v < 1.5f ? v / 1.5f : v < 4.f ? 1.f + (v - 1.5f) / 2.5f : v < 7.f ? 2.f + (v - 4.f) / 3.f : 3.f;
}
__attribute__((noinline)) static void wk_rate(NpPeer* p, float r)
{
	if (r > 1.f) { nat_call(NP_MOVE_RATE, (uint64_t[]){p->ped[0], p->ped[1], fs(r)}, 3); p->wkRate = 1; }
	else if (p->wkRate) { nat_call(NP_MOVE_RATE, (uint64_t[]){p->ped[0], p->ped[1], fs(1.f)}, 3); p->wkRate = 0; }
	s_wkR = r > 1.f ? r : 1.f;
}
__attribute__((noinline)) static void wk_go(NpPeer* p, float x, float y, float z, float spd, float hd, int any)
{
	uint64_t* e = p->ped;
	p->wkAny = any = any || (npt_sw() & NPS_ANY_MEANS);
	if (any)
		nat_call(NP_TASK_GO_ANY_MEANS, (uint64_t[]){e[0], e[1], vxy(x, y), fs(z), fs(spd), 0, 0, 0, 0, fs(0.0f)}, 10);
	else
		nat_call(NP_GO_STRAIGHT, (uint64_t[]){e[0], e[1], vxy(x, y), fs(z), fs(spd) | UINT64_C(0xffffffff00000000),
		                                      vxy(0.f, 0.25f), fs(hd), 0, 0, 0, 0, 0}, 12);
}
__attribute__((noinline)) static void wk_log(NpPeer* p, const char* why, float spd, float dist, float along)
{
	if (s_wkLogs >= 40) return;
	s_wkLogs++;
	char* q = ps(s_buf, "np: walk go "); q = ps(q, why);
	q = pkv(q, " gait ", p->wkGait); q = pkv(q, " spd x100 ", (int)(spd * 100.f));
	q = pkv(q, " ahead m ", (int)dist); q = pkv(q, " al cm ", (int)(along * 100.f));
	q = pkv(q, " own x100 ", (int)(p->wkAs * 100.f)); pkv(q, " #", (int)p->id);
	duo_log(s_buf);
}
__attribute__((noinline)) static void walk_pc(NpPeer* p, int frame, NativeVector3 c, float tx, float ty, float tz, float d, int moving)
{
	uint64_t* e = p->ped;
	float dx = tx - c.x, dy = ty - c.y, sp = p->speed;
	if (p->wkFrame != frame - 1) { p->wkGait = 0; p->wkAs = 0.f; p->wkStall = 0; p->wkW = 0.f; } /* another branch ran in between (air, aiming, a snap): a fresh go-to, as PC's handback */
	p->wkFrame = frame;
	{ /* the puppet's own speed (smoothed) */
		NativeVector3 v = nat_vec3(NP_GET_ENTITY_SPEED_VECTOR, (uint64_t[]){e[0], e[1], 0}, 3);
		float s = v.x * v.x + v.y * v.y;
		__asm__("sqrtss %1, %0" : "=x"(s) : "x"(s));
		if (s == s && s < 20.f) p->wkAs += (s - p->wkAs) * 0.3f;
	}
	/* M15b36: their acceleration (states come at 20/s, frames at 30/s: the smoothing evens that out) */
	p->wkAcc += ((sp - p->wkSp) * 30.f - p->wkAcc) * 0.15f;
	p->wkSp = sp;
	int age = frame - p->pTask; /* M15b38: no task status read: go-straight always said 1, any-means 7 after 5 frames */
	int said = (p->flags & F_SPRINTING) ? 3 : (p->flags & F_RUNNING) ? 2 : (p->flags & F_WALKING) ? 1 : 0;
	if (moving) {
		int g = said ? said : p->gait;
		/* M15b37: starting up: a run for the speed they will have in 0.6 s, a sprint as soon as they pass 3.5 m/s */
		if (p->wkAcc > 1.f) {
			if (sp > 3.5f) g = 3;
			else if (g < 2 && sp + p->wkAcc * 0.6f >= 2.6f) g = 2;
		}
		float vv = p->vx * p->vx + p->vy * p->vy, ux = 0.f, uy = 0.f;
		__asm__("sqrtss %1, %0" : "=x"(vv) : "x"(vv));
		if (vv > 0.2f) { ux = p->vx / vv; uy = p->vy / vv; }
		else if (d > 0.3f) { ux = dx / d; uy = dy / d; } /* their state has no velocity: toward their place */
		else if (p->wkGait > 0) { ux = p->wkUx; uy = p->wkUy; }
		/* M15b38: their turn rate from successive travel directions (states at 20/s, frames at 30/s: smoothed) */
		if (vv > 0.2f) {
			if (p->wkVx != 0.f || p->wkVy != 0.f) p->wkW += ((p->wkVx * uy - p->wkVy * ux) * 30.f - p->wkW) * 0.15f;
			p->wkVx = ux; p->wkVy = uy;
		}
		if (g == 1) {
			/* M15b37: a walk is M15b33's walk exactly (0 snaps on the 6 m circle): go-any-means 1 s ahead every 8 frames */
			float m = sp <= 1.5f ? sp / 1.5f : 1.f + (sp - 1.5f) / 3.f;
			if (d > 0.5f) m += (d - 0.5f) * 0.5f > 1.f ? 1.f : (d - 0.5f) * 0.5f;
			m = m < 0.3f ? 0.3f : m > 3.f ? 3.f : m;
			if (p->wkGait != 1 || age >= 8) {
				float lead = sp < 0.8f ? 0.f : 1.f;
				wk_go(p, tx + p->vx * lead, ty + p->vy * lead, tz, m < 1.f ? 1.f : m, WK_NO_HEADING, 1);
				if (p->wkGait != 1) { p->wkGait = 1; wk_log(p, "walk", m, lead, s_mvAlong); }
				p->pTask = frame; p->pMoving = 1; p->wkStall = 0;
			}
			nat_call(NP_SET_DESIRED_MBR, (uint64_t[]){e[0], e[1], fs(m)}, 3);
			s_wkM = m;
			wk_rate(p, 0.f);
			mv_why(p, frame, "walk", d);
			return;
		}
		float along = dx * ux + dy * uy; /* + = puppet behind */
		float ts = sp + 0.6f * along, lo = 0.5f * sp, hi = 1.4f * sp + 1.f;
		if (hi > 9.5f) hi = 9.5f;
		if (hi < lo) hi = lo;
		ts = ts < lo ? lo : ts > hi ? hi : ts;
		float m = wk_blend(ts);
		if (along > -1.f && m < (float)g) m = (float)g; /* the run/sprint gait is the floor, unless the puppet is 1 m+ ahead */
		if (m > 3.f) m = 3.f;
		/* stalled: under 0.3 m/s for 24 frames, or under 40% of their speed for 45, while they move steadily */
		if (p->wkGait > 0 && sp > 0.8f && p->wkAcc < 1.f && p->wkAs < 0.4f * sp) p->wkStall++; else p->wkStall = 0;
		int stall = p->wkStall >= 45 || (p->wkStall >= 24 && p->wkAs < 0.3f);
		/* M15b38: in a turn (0.12 rad/s on, 0.06 off) the target is on their predicted curve 1 s (at least 4 m) ahead, renewed
		 * every 15 frames; the far 40 m target only when nearly straight. M15b37's mixed-gait 8 m circle: the tangent target put
		 * the run/sprint puppet 3-4.5 m outside and snapped it twice */
		/* M15b39: by default the curve target goes to TASK_GO_TO_COORD_ANY_MEANS every 8 frames (what keeps the walk on its
		 * circle); M15b38's go-straight every 15 frames ran 2.5 m/s for a 3.5 m/s runner and 0.1 m/s at a sprint start */
		uint32_t tsw = npt_sw();
		int arc = !(tsw & NPS_TURN_FAR) && wk_abs(p->wkW) >= (p->wkArcOn ? 0.06f : 0.12f), anyArc = arc && !(tsw & NPS_TURN_STRAIGHT);
		if (arc != p->wkArcOn) { /* one line when turn mode goes on or off */
			p->wkArcOn = arc;
			if (s_wkLogs < 40) {
				s_wkLogs++;
				char* q = pkv(s_buf, arc ? "np: walk arc on, turn mrad/s " : "np: walk arc off, turn mrad/s ", (int)(p->wkW * 1000.f));
				q = pkv(q, " speed x100 ", (int)(sp * 100.f)); q = pkv(q, " any ", anyArc); pkv(q, " #", (int)p->id);
				duo_log(s_buf);
			}
		}
		if (ux != 0.f || uy != 0.f) {
			float lt = 0.12f + 0.025f * sp, lx = tx + p->vx * lt, ly = ty + p->vy * lt;
			float hz = 6.f * sp < 40.f ? 40.f : 6.f * sp;
			const char* why = 0;
			if (stall) why = "stall"; /* again, by any means, 1.5 s ahead: it may go round what holds it */
			else if (p->wkGait <= 0) why = "new";
			else if (age >= 3 && g > p->wkGait) why = "gait"; /* up a gait at once */
			else if (age >= 8) {
				float cs = ux * p->wkUx + uy * p->wkUy;
				float lat = wk_abs((lx - p->wkOx) * -p->wkUy + (ly - p->wkOy) * p->wkUx);
				float rem = (p->wkTx - c.x) * p->wkUx + (p->wkTy - c.y) * p->wkUy;
				why = p->wkGait != g ? "gait" : arc != p->wkArc ? "mode" : arc ? (age >= (anyArc ? 8 : 15) ? "arc" : 0)
				    : p->wkAny ? (age >= 30 ? "back" : 0) : cs < 0.906f ? "turn" : lat > 1.5f ? "side" : rem < 0.5f * hz ? "half"
				    : (age >= 30 && cs < 0.985f) ? "turn10" : age >= 90 ? "renew" : 0;
			}
			if (why) {
				float gx, gy, dist;
				if (arc && !stall) { /* chord of the arc: D sinc(a), turned by half the arc's angle a (series, |a| <= 0.75) */
					float D = sp < 4.f ? 4.f : sp, a = p->wkW * D / sp * 0.5f;
					a = a > 0.75f ? 0.75f : a < -0.75f ? -0.75f : a;
					float a2 = a * a, sc = 1.f - a2 / 6.f + a2 * a2 / 120.f, co = 1.f - a2 / 2.f + a2 * a2 / 24.f, sn = a * sc;
					dist = D * sc;
					gx = lx + (ux * co - uy * sn) * dist; gy = ly + (ux * sn + uy * co) * dist;
				} else {
					float ahead = (lx - c.x) * ux + (ly - c.y) * uy;
					dist = stall ? 1.5f * sp + 2.f : hz + (ahead < 0.f ? -ahead : 0.f);
					gx = lx + ux * dist; gy = ly + uy * dist;
				}
				float spd = m < (float)g ? (float)g : m;
				wk_go(p, gx, gy, tz, spd, WK_NO_HEADING, stall || anyArc);
				p->wkGait = g; p->wkArc = arc; p->wkOx = lx; p->wkOy = ly; p->wkTx = gx; p->wkTy = gy; p->wkUx = ux; p->wkUy = uy;
				p->pTask = frame; p->pMoving = 1; p->wkTries = 0; p->wkStall = 0;
				if (why[1] != 'r') wk_log(p, why, spd, dist, along); /* arc renewals: not logged (see "walk arc on/off") */
			}
		}
		nat_call(NP_SET_DESIRED_MBR, (uint64_t[]){e[0], e[1], fs(m)}, 3);
		s_wkM = m;
		/* PC face_step (720 deg/s at most) while they face within 60 deg of where they go. M15b38: toward the go-to's target,
		 * not their facing: on a curve their facing kept turning away from the fixed target and the two fought (own speed
		 * 0.15-0.5 m/s at run and sprint in M15b37's mixed circle) */
		if (p->wkGait > 0 && !p->wkAny && (ux != 0.f || uy != 0.f) && wk_abs(wk_wrap(p->heading - wk_atan2(-ux, uy))) <= 1.0472f) { /* M15b39: not on any-means orders */
			union { uint64_t u; float f; } hh = {nat_call(NP_GET_ENTITY_HEADING, (uint64_t[]){e[0], e[1]}, 2)};
			float off = wk_wrap(wk_atan2(-(p->wkTx - c.x), p->wkTy - c.y) - hh.f);
			if (hh.f == hh.f && wk_abs(off) > 0.035f) {
				float h = hh.f + (off > 0.419f ? 0.419f : off < -0.419f ? -0.419f : off);
				if (h < 0.f) h += 6.2831853f;
				if (h >= 6.2831853f) h -= 6.2831853f;
				nat_call(NP_SET_ENTITY_HEADING, (uint64_t[]){e[0], e[1], fs(h)}, 3);
			}
		}
		/* PC sprint_move_rate (1 -> 1.15 over 0.8 -> 2.3 m behind at sprint pace); M15b37: 1.15 at once in a sprint */
		float rs = (along > 0.8f && sp >= 4.f && p->wkAs < 0.92f * sp && ts < 7.f) ? 7.f : ts, r = 0.f;
		if (along > 0.8f && (g == 3 || rs >= 5.6f)) { float k = g == 3 ? 1.f : (along - 0.8f) / 1.5f; r = 1.f + 0.15f * (k > 1.f ? 1.f : k); }
		wk_rate(p, r);
		mv_why(p, frame, p->wkArc ? "walk-arc" : "walk", d);
		return;
	}
	p->wkW = 0.f; p->wkVx = p->wkVy = 0.f; p->wkArcOn = 0;
	p->wkStall = 0;
	wk_rate(p, 0.f);
	if (d <= WK_ARRIVE) { /* there: the task wound down, their heading */
		if (p->wkGait) {
			nat_call(NP_CLEAR_TASKS, (uint64_t[]){e[0], e[1], 0, 0}, 4);
			p->wkGait = 0; p->pMoving = 0; p->pTask = frame - 15;
		}
		mv_why(p, frame, "standing", d);
		if (frame - p->pTask >= 15) {
			p->pTask = frame;
			nat_call(NP_SET_ENTITY_HEADING, (uint64_t[]){e[0], e[1], fs(p->heading)}, 3);
		}
		return;
	}
	/* M15b36: stopped short of their spot: TASK_GO_TO_COORD_ANY_MEANS there (M15b34's way, which arrived). M15b35's go-straight
	 * with their heading froze the puppet 2.2 m short in both run and sprint, status 1 (running) for good, so nothing retried.
	 * No 5 cm of progress for 20 frames: again, twice; then it is put there (logged) */
	float m = d > 3.f ? 2.f : 1.f;
	const char* why = p->wkGait > 0 ? "stop" : (!p->wkGait && age >= 8) ? "stand" : 0;
	if (!why && p->wkGait < 0) {
		float ox = tx - p->wkOx, oy = ty - p->wkOy;
		if (d < p->wkBest - 0.05f) { p->wkBest = d; p->wkBestF = frame; }
		if (age >= 8 && ox * ox + oy * oy > WK_ARRIVE * WK_ARRIVE) why = "moved";
		else if (frame - p->wkBestF >= 20) { /* progress only: any-means status values are not known on PS5 */
			if (p->wkTries < 2) { why = "retry"; p->wkTries++; }
			else {
				char* q = pkv(s_buf, "np: walk stop placed d cm ", (int)(d * 100.f));
				pkv(q, " #", (int)p->id);
				duo_log(s_buf);
				nat_call(NP_CLEAR_TASKS_NOW, (uint64_t[]){e[0], e[1], 0, 0}, 4);
				ped_place(e, tx, ty, tz, p->heading);
				p->wkGait = 0; p->pMoving = 0; p->wkFrame = 0;
				return;
			}
		}
	}
	if (why) {
		if (why[0] != 'r') p->wkTries = 0;
		wk_go(p, tx, ty, tz, m, WK_NO_HEADING, 1);
		p->wkGait = -1; p->wkOx = tx; p->wkOy = ty; p->pTask = frame; p->pMoving = 1;
		p->wkBest = d; p->wkBestF = frame;
		wk_log(p, why, m, d, s_mvAlong);
	}
	nat_call(NP_SET_DESIRED_MBR, (uint64_t[]){e[0], e[1], fs(m)}, 3);
	s_wkM = m;
	mv_why(p, frame, "stop", d);
}

static void puppet_move(NpPeer* p, int frame)
{
	uint64_t* e = p->ped;
	s_wkM = s_wkR = 0.f;
	if (frame >= p->pNext) { /* every second: still there? (the game removes far or dead peds) */
		p->pNext = frame + 30;
		if (!ent_exists(e)) {
			duo_log("np: puppet gone, spawning again");
			p->rState = 0; p->ride[0] = p->ride[1] = 0; /* M15b3 */
			vehicle_drop(p);
			p->ped[0] = p->ped[1] = 0;
			p->pDead = 0; /* M14b: a dead puppet the game took away: the next one is alive */
			p->pState = 0;
			p->pTick = frame + 60;
			return;
		}
	}
	if (puppet_hits(p, frame)) { mv_why(p, frame, "hits", 0.f); return; }
	if (vehicle_tick(p, frame)) { mv_why(p, frame, "vehicle", 0.f); return; }
	if (passenger_tick(p, frame)) { mv_why(p, frame, "passenger", 0.f); return; } /* M15b3 */
	/* M14b: dead: the puppet dies too (no longer invincible, health 0, as SixM fight()); when they are back, a new
	 * puppet stands in (a dead ped is never parked for reuse) */
	if (p->flags & F_DEAD) {
		if (!p->pDead) {
			p->pDead = 1;
			nat_call(NP_CLEAR_TASKS_NOW, (uint64_t[]){e[0], e[1], 0, 0}, 4);
			nat_call(NP_SET_INVINCIBLE, (uint64_t[]){e[0], e[1], 0}, 3);
			nat_call(NP_SET_HEALTH, (uint64_t[]){e[0], e[1], 0, 0, 0, 0, 0}, 7);
			p->hpSet = 0;
			p->pMoving = p->pAiming = 0;
			npt_step(NPT_DIE, p->id, 0, 0);
			duo_log("np: their player died; so does the puppet");
		}
		return;
	}
	if (p->pDead) {
		npt_step(NPT_BACK, p->id, 0, 0);
		duo_log("np: their player is back; a new puppet");
		p->pDead = 0;
		puppet_remove(p);
		p->pTries = 0;
		p->pTick = frame + 15;
		return;
	}
	if (pn_swing_tick(p, frame)) { mv_why(p, frame, "swing", 0.f); return; } /* M15b50-pnut: before the arms (no weapon mid-swing) */
	puppet_arms(p, frame);
	/* M14b: take-offs are played; while they are in the air, climbing or ragdolled the puppet is not steered */
	if (p->climbDue || p->jumpDue) {
		/* M14c: no clearing first: an immediate clear in the same frame also took the new jump away (M14b showed none) */
		p->pMoving = p->pAiming = 0;
		nat_call(NP_SET_ENTITY_HEADING, (uint64_t[]){e[0], e[1], fs(p->heading)}, 3);
		npt_step(NPT_JUMP, p->id, p->climbDue, 0);
		if (p->climbDue) nat_call(NP_TASK_CLIMB, (uint64_t[]){e[0], e[1], 1}, 3);
		else nat_call(NP_TASK_JUMP, (uint64_t[]){e[0], e[1]}, 2);
		if (s_jumpLogs < 6) { s_jumpLogs++; duo_log(p->climbDue ? "np: puppet climbs" : "np: puppet jumps"); }
		p->climbDue = p->jumpDue = 0;
		p->pAir = frame;
		return;
	}
	if ((p->flags & (F_JUMPING | F_CLIMBING | F_VAULTING | F_IN_AIR | F_RAGDOLL)) || frame - p->pAir < 20) {
		mv_why(p, frame, "air", 0.f);
		p->pFar = 0;
		wk_rate(p, 0.f); /* M15b35 */
		return;
	}
	int age = frame - p->seen;
	float t = (float)(age < 10 ? age : 10) / 30.f;
	if (!(npt_sw() & NPS_OLD_MOVE) && p->speed < 0.4f) t = 0.f; /* M15b29: stopped: their exact spot */
	float tx = p->x + p->vx * t, ty = p->y + p->vy * t, tz = p->z + p->vz * t;
	NativeVector3 c = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){e[0], e[1], 1}, 3);
	float dx = tx - c.x, dy = ty - c.y, dz = tz - c.z, d = dx * dx + dy * dy;
	__asm__("sqrtss %1, %0" : "=x"(d) : "x"(d));
	{ /* M15b34: along/side split of the gap */
		float vv = p->vx * p->vx + p->vy * p->vy;
		if (vv > 0.04f) {
			__asm__("sqrtss %1, %0" : "=x"(vv) : "x"(vv));
			float ux = p->vx / vv, uy = p->vy / vv;
			s_mvAlong = dx * ux + dy * uy; s_mvLat = dy * ux - dx * uy;
		} else { s_mvAlong = d; s_mvLat = 0.f; }
	}
	/* M13e: snap only when really lost: 12 m off, 8 m of height, or 4 m behind for 2 s (stuck); in a vehicle
	 * with no vehicle puppet (yet), they are placed where they are */
	if (d > 4.f) { if (!p->pFar) p->pFar = frame; } else p->pFar = 0;
	if ((p->flags & F_IN_VEHICLE) || d > 12.f || dz > 8.f || dz < -8.f || (p->pFar && frame - p->pFar > 60)) {
		mv_why(p, frame, (p->flags & F_IN_VEHICLE) ? "placed-car" : d > 12.f ? "placed-far" : (dz > 8.f || dz < -8.f) ? "placed-height" : "placed-stuck", d);
		if (!(p->flags & F_IN_VEHICLE) && s_snapLogs < 30) { /* M15b32: every snap (rubber band), not once a second */
			s_snapLogs++;
			char* q = ps(s_buf, "np: puppet snapped "); q = ps(q, d > 12.f ? "far" : (dz > 8.f || dz < -8.f) ? "height" : "stuck");
			q = ps(q, " d cm "); q = pd(q, (int)(d * 100.f)); q = ps(q, " speed x100 "); q = pd(q, (int)(p->speed * 100.f));
			q = ps(q, " al "); q = pd(q, (int)(s_mvAlong * 100.f)); q = ps(q, " lat "); q = pd(q, (int)(s_mvLat * 100.f));
			q = ps(q, " #"); pd(q, (int)p->id);
			duo_log(s_buf);
		}
		if (p->pMoving) { nat_call(NP_CLEAR_TASKS_NOW, (uint64_t[]){e[0], e[1], 0, 0}, 4); p->pMoving = 0; }
		wk_rate(p, 0.f); /* M15b35 */
		/* in a vehicle (no vehicle puppet): their position is the vehicle's, lower than a person's middle */
		ped_place(e, tx, ty, tz + ((p->flags & F_IN_VEHICLE) ? 0.9f : 0.f), p->heading);
		p->pFar = 0;
		return;
	}
	int moving = p->speed > 0.4f && !(p->flags & F_DEAD);
	/* M14a: aiming: goes where they are with the weapon raised at their aim point (standing still: a point it can't
	 * reach, straight above, as SixM does) */
	int armed = p->wHeld && p->wHeld != NP_UNARMED;
	if (armed && (p->flags & (F_AIMING | F_SHOOTING)) && !(p->flags & F_DEAD)) {
		if (!p->pAiming || frame - p->pTask >= 8) {
			int go = moving || d > 0.6f;
			float gx = go ? tx + p->vx * 0.6f : c.x, gy = go ? ty + p->vy * 0.6f : c.y, gz = go ? tz : c.z + 5.f;
			float spd = (p->flags & F_SPRINTING) || p->speed > 5.f ? 3.f : (p->flags & F_RUNNING) || p->speed > 2.4f ? 2.f : 1.f;
			if (d > 2.f && spd < 3.f) spd += 1.f; /* M14b: aiming walk is slower: behind, a step faster */
			nat_call(NP_GO_AIMING, (uint64_t[]){e[0], e[1], vxy(gx, gy), fs(gz), vxy(p->aim[0], p->aim[1]), fs(p->aim[2]),
			                                    fs(spd), fs(go ? 0.5f : 0.f), 1, 16, 0, 0, 0}, 13);
			p->pTask = frame;
			p->pAiming = 1;
			p->pMoving = 1;
		}
		wk_rate(p, 0.f); /* M15b35 */
		mv_why(p, frame, "aiming", d);
		return;
	}
	if (p->pAiming) { nat_call(NP_CLEAR_TASKS_NOW, (uint64_t[]){e[0], e[1], 0, 0}, 4); p->pAiming = 0; p->pMoving = 0; }
	/* M14b: crouched and still (SixM puppets.rs): ducks, renewed each second (this build can't tell crouch itself, so
	 * only other clients send it) */
	if ((p->flags & F_CROUCHING) && !moving && d <= 0.6f) {
		mv_why(p, frame, "duck", d);
		if (frame - p->duckTick >= 30) { p->duckTick = frame; nat_call(NP_TASK_DUCK, (uint64_t[]){e[0], e[1], 1500}, 3); }
		return;
	}
	int oldMove = (npt_sw() & NPS_OLD_MOVE) != 0;
	if (!oldMove) { /* M15b29 (psxnet's rules): gait with hysteresis, so it doesn't flicker at a threshold */
		int g = p->gait ? p->gait : 1;
		float s = p->speed;
		if ((p->flags & F_SPRINTING) || s > 5.4f) g = 3;
		else if (g == 3 && s < 4.8f) g = 2;
		if (g < 3 && ((p->flags & F_RUNNING) || s > 2.6f)) g = 2;
		else if (g == 2 && s < 2.0f && !(p->flags & F_RUNNING)) g = 1;
		if (!moving) g = 1;
		p->gait = g;
		if (!(npt_sw() & NPS_B34_MOVE)) { walk_pc(p, frame, c, tx, ty, tz, d, moving); return; } /* M15b35 */
	}
	if (moving || d > 0.6f) {
		mv_why(p, frame, moving ? (oldMove ? "walk-old" : "walk") : "catch-up", d);
		/* M15b33: the pace (their speed + a catch-up when behind), worked out first: it now goes into the task too. M15b32's
		 * walker test: the per-frame move blend went 0.8 -> 1.8 and the puppet still fell 4-9 m behind (snapped every
		 * ~30 s), so the task's own blend (the whole-number gait) set the speed, not the per-frame native */
		float m = 1.f;
		if (!oldMove && moving) {
			float s = p->speed;
			m = s <= 1.5f ? s / 1.5f : s <= 4.5f ? 1.f + (s - 1.5f) / 3.f : 2.f + (s - 4.5f) / 2.5f;
			if (d > 0.5f) m += (d - 0.5f) * 0.5f > 1.f ? 1.f : (d - 0.5f) * 0.5f;
			if (m < 0.3f) m = 0.3f;
			if (m > 3.f) m = 3.f;
		}
		if (!p->pMoving || frame - p->pTask >= 8) {
			float blend = !moving ? 1.f : (p->flags & F_SPRINTING) || p->speed > 5.f ? 3.f : (p->flags & F_RUNNING) || p->speed > 2.4f ? 2.f : 1.f;
			if (!oldMove) blend = moving ? (m < 1.f ? 1.f : m) : (float)p->gait + (d > 3.f ? 1.f : 0.f); /* M15b33: never under a walk: below 1 it stops and starts */
			else if (d > 3.f && blend < 3.f) blend += 1.f; /* behind: catch up a step faster */
			float lead = moving ? 0.6f : 0.f;
			/* M15b32: a walking puppet aimed at their own spot (M15b29's no lead under 1.5 m/s) was always inside the
			 * task's slow-down-to-arrive zone and fell 6 m behind at 1.2 m/s until the stuck snap. Now it aims 1 s ahead
			 * while they walk; no lead only when they are nearly stopped (the per-frame move blend sets the pace) */
			if (!oldMove) lead = p->speed < 0.8f ? 0.f : p->gait == 1 ? 1.f : 0.6f;
			nat_call(NP_TASK_GO_ANY_MEANS, (uint64_t[]){e[0], e[1], vxy(tx + p->vx * lead, ty + p->vy * lead), fs(tz),
			                                            fs(blend), 0, 0, 0, 0, fs(0.0f)}, 10);
			p->pTask = frame;
			p->pMoving = 1;
		}
		if (!oldMove && moving) { /* M15b29: every frame, the move blend from their real speed (+ a catch-up when behind).
		                           * M15b32: set after the task (a new task's own blend no longer wins that frame);
		                           * catch-up from 0.5 m behind, up to +1.0 (was from 1 m, up to +0.6) */
			nat_call(NP_SET_DESIRED_MBR, (uint64_t[]){e[0], e[1], fs(m)}, 3);
			/* M15b30: proof it runs, and the numbers, for the first few (M15b31: per new puppet, time-gated) */
			if (s_mbrLogs < 12 && frame - s_mbrTick >= 30) {
				s_mbrLogs++; s_mbrTick = frame;
				char* q = ps(s_buf, "np: move blend x100 ");
				q = pd(q, (int)(m * 100.f)); q = ps(q, " speed x100 "); q = pd(q, (int)(p->speed * 100.f));
				q = ps(q, " gait "); q = pd(q, p->gait); q = ps(q, " behind cm "); q = pd(q, (int)(d * 100.f));
				q = ps(q, " #"); pd(q, (int)p->id);
				duo_log(s_buf);
			}
		}
		return;
	}
	if (p->pMoving) { /* arrived where they stopped */
		nat_call(NP_CLEAR_TASKS_NOW, (uint64_t[]){e[0], e[1], 0, 0}, 4);
		p->pMoving = 0;
	}
	mv_why(p, frame, "standing", d);
	if (frame - p->pTask >= 15) {
		p->pTask = frame;
		nat_call(NP_SET_ENTITY_HEADING, (uint64_t[]){e[0], e[1], fs(p->heading)}, 3);
	}
}

/* M15b27: data stalls. No packet at all from the bridge for 1.5 s (game paused, a loading screen, or the bridge busy
 * joining a server) is a stall: nobody is timed out while it lasts, nor for a 3 s grace after data comes back. Characters
 * come back at most one per frame (one per 6 frames during the grace). M15b25 crashed when, after the map menu was open
 * while connecting, all 8 players timed out and 3 parked characters came back and were armed in the same frame. */
static int32_t s_rxFrame, s_stallFrom, s_graceUntil, s_reviveFrame = -1000;
#include "np_plate.inc" /* M15b76 */
#include "np_pnut.inc" /* M15b50-pnut */
#include "np_label.inc" /* M15b76 */
static void puppets_tick(int frame)
{
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	if (!(me.slot[0] | me.slot[1])) return;
	NativeVector3 mine = nat_vec3(NATIVE_GET_ENTITY_COORDS, (uint64_t[]){me.slot[0], me.slot[1], 1}, 3);
	if (s_vehFor == -2) { /* a vehicle no one wants any more: delete it when it comes */
		uint64_t e[2];
		int r = duo_veh_result(e);
		if (r > 0) { duo_veh_delete(e); s_vehFor = -1; }
		else if (r < 0) s_vehFor = -1;
	}
	/* the spawn in flight. The spawner (teleport_model.inc) is idle again without a result = it failed */
	if (s_spawnFor == -2) {
		uint64_t e[2];
		if (duo_mdl_result(e)) {
			/* M15b68: not puppet_remove() on a temporary NpPeer: since M15b50-pnut it finds the peer's other data by its
			 * place in s_p, so a temporary one read (and could write) a wild address. Crashed GTA in Duo+0x25ca9 when a
			 * player left while their character was still being made. */
			if (ent_exists(e)) {
				if (ped_delete(e)) duo_log("np: unwanted puppet deleted");
				else park(e, g_npHash);
			}
			s_spawnFor = -1; g_npSpawnBusy = 0;
		} else if (duo_mdl_idle()) { s_spawnFor = -1; g_npSpawnBusy = 0; }
	}
	if (s_spawnFor >= 0) {
		NpPeer* p = &s_p[s_spawnFor];
		uint64_t e[2];
		if (duo_mdl_result(e)) {
			s_spawnFor = -1;
			g_npSpawnBusy = 0;
			p->ped[0] = e[0]; p->ped[1] = e[1];
			p->pModel = g_npHash;
			npt_step(NPT_SPAWN_OK, p->id, (uint32_t)(g_npHash >> 32), (uint32_t)g_npHash);
			puppet_setup(p, frame);
		} else if ((frame - p->pTick > 3 && duo_mdl_idle()) || frame - p->pTick > 1200) { /* the spawner gave up (model not loadable?) */
			s_spawnFor = -1;
			g_npSpawnBusy = 0;
			p->pState = 0;
			p->pTries++;
			p->pTick = frame + 60;
			char* q = ps(s_buf, "np: puppet spawn timed out for #");
			q = pd(q, (int)p->id); q = ps(q, " try "); pd(q, p->pTries);
			duo_log(s_buf);
			if (p->pTries >= 4) { p->pState = 3; duo_log("np: puppet given up for this player"); }
		}
	}
	int live = 0;
	for (int i = 0; i < NP_MAXP; ++i) live += s_p[i].seen && s_p[i].pState >= 1 && s_p[i].pState <= 2;
	for (int i = 0; i < NP_MAXP; ++i) {
		NpPeer* p = &s_p[i];
		if (!p->seen) continue;
		s_trPeer = (uint16_t)p->id;
		float dx = p->x - mine.x, dy = p->y - mine.y, d = dx * dx + dy * dy;
		if (p->pState == 2) {
			float dr = (p->vState == 2 || p->vState == 4) ? NP_DROP_RANGE_CAR : NP_DROP_RANGE;
			if (d > dr * dr) { duo_log("np: player far away, puppet removed"); puppet_remove(p); p->pTries = 0; continue; }
			puppet_move(p, frame);
			continue;
		}
		if (p->pState != 0 || s_spawnFor != -1 || live >= NP_MAX_PUPPETS || frame < p->pTick) continue;
		if (frame - s_reviveFrame < (frame < s_graceUntil ? 6 : 1) || s_stallFrom) continue; /* M15b27 */
		if (p->flags & F_DEAD) continue; /* M14b: a new one when they are back */
		if (d > NP_SPAWN_RANGE * NP_SPAWN_RANGE || !duo_mdl_idle()) continue;
		/* their model first; after two failures our own (it always loads) */
		uint64_t model = p->model;
		if (p->pTries >= 2 || !model) model = nat_call(NP_GET_ENTITY_MODEL, (uint64_t[]){me.slot[0], me.slot[1]}, 2);
		uint64_t back[2];
		if (unpark(model, back)) {
			p->ped[0] = back[0]; p->ped[1] = back[1];
			p->pModel = model;
			p->pTick = frame;
			npt_step(NPT_UNPARK, p->id, (uint32_t)(model >> 32), (uint32_t)model);
			duo_log("np: parked puppet reused");
			s_reviveFrame = frame;
			puppet_setup(p, frame);
			live++;
			continue;
		}
		g_npHash = model;
		g_npPos[0] = p->x; g_npPos[1] = p->y; g_npPos[2] = p->z;
		g_npSpawnBusy = 1;
		s_spawnFor = i;
		p->pState = 1;
		p->pTick = frame;
		npt_step(NPT_SPAWN_REQ, p->id, (uint32_t)(model >> 32), (uint32_t)model);
		duo_mdl_request_puppet();
		s_reviveFrame = frame;
		char* q = ps(s_buf, "np: spawning puppet for #");
		q = pd(q, (int)p->id); q = ps(q, " model 0x"); 
		for (int k = 60; k >= 0; k -= 4) *q++ = "0123456789abcdef"[(model >> k) & 15];
		*q = 0;
		duo_log(s_buf);
		live++;
	}
}

/* M15b46: player looks (switches.txt "looks"; outfit_probe = M15b41's own-outfit test aid). Proven path only (M15b45 on
 * hardware: FORCE_APPLY returned ok but changed nothing; the wardrobe's streaming path worked): build a collection,
 * GAME_APPEARANCE_START, wait for HAS_OUTFIT_REQUEST_LOADED, APPLY_INVENTORY_ITEM_TO_PED, release. One puppet at a time,
 * one step a frame, 1 s between puppets, on foot and slow, no stall/grace, spawner idle. Fails twice = blacklisted
 * until their look changes. A look = FasterMP Look items + LookVariants pairs (PC outfit_variants.rs: named variant per
 * item, else the item's base 0x44e21c90, the same pair layout as INSERT). Default: the puppet's own outfit, with every
 * category the look has swapped for the look's item (as Duo's wardrobe swaps one); look_fresh: only the look's items. */
#define NP_OF_REQUEST 0x6faefa0u
#define NP_OF_COPY 0x6fb2990u
#define NP_OF_INSERT 0x6faf1d0u
#define NP_OF_REMOVE 0x6fb1940u /* 015459341C6A1F83 (c, item): the wardrobe's same-category removal */
#define NP_OF_RELEASE 0x6faeea0u
#define NP_OF_LOADED 0x6fadd30u
#define NP_OF_APPLY_INV 0x6facbf0u
#define NP_OF_BASE 0x44e21c90u
typedef struct { uint8_t bytes[64]; } NpOfArgs;
static int32_t s_ofPeer = -1, s_ofStage, s_ofTick, s_ofNext, s_ofStarted;
static uint32_t s_ofColl, s_ofTokType, s_ofOk, s_ofFail;
static uint64_t s_ofPed[2], s_ofTok;
static uint8_t s_ofZ[16];
static NpPeer s_ofMe; static uint8_t s_ofMeGot; /* M15b72: our own player (np_wear.inc); s_ofPeer -2 */
static int wear_ready(const uint64_t* me);
static uint8_t* of_slot(void) { return (uint8_t*)(uintptr_t)(GAME_APPEARANCE_SLOTS + ((uintptr_t)(s_ofColl & 0xffffu) << 7)); }
static uint32_t of_cat(uint32_t item)
{
	uintptr_t d = ((uintptr_t (*)(uintptr_t, uint32_t))(uintptr_t)GAME_WARDROBE_ITEM_LOOKUP)(GAME_WARDROBE_REGISTRY, item);
	return d ? *(uint32_t*)(d + 0x18) : 0;
}
static void __attribute__((noinline)) of_log(NpPeer* p, const char* what, uint32_t v, const char* tail)
{
	char* q = ps(s_buf, "np: look #");
	q = pd(q, p ? (int)p->id : -1); q = ps(q, " "); q = ps(q, what); q = ps(q, " "); q = px32(q, v); ps(q, tail);
	duo_log(s_buf);
}
/* ok: 1 done, 0 failed (counts toward the blacklist), -1 aborted (doesn't count) */
static void __attribute__((noinline)) of_end(NpPeer* p, int ok, const char* why, int frame)
{
	npt_step(NPT_OUTFIT, p ? p->id : 0, 9, (uint32_t)(ok + 1));
	if (s_ofStarted) ((void (*)(void*))(uintptr_t)GAME_APPEARANCE_RELEASE)(of_slot());
	nat_call(NP_OF_RELEASE, (uint64_t[]){s_ofColl}, 1);
	of_log(p, "release", s_ofColl, why);
	s_ofStage = 0; s_ofStarted = 0; s_ofPeer = -1; s_ofNext = frame + 30;
	if (!p) return;
	if (ok > 0) { p->oState = 1; s_ofOk++; }
	else if (ok == 0) {
		s_ofFail++;
		p->oState = ++p->oFails >= 2 ? 2 : 0; p->oTick = frame;
		if (p->oState == 2) of_log(p, "failed twice: blacklisted until the look changes, fails", (uint32_t)p->oFails, "");
	}
	char* q = ps(s_buf, "np: looks applied "); q = pd(q, (int)s_ofOk); q = ps(q, " failed "); pd(q, (int)s_ofFail);
	duo_log(s_buf);
}
#define OF_BARE (-9)
static int s_ofBare;
/* the look's items into collection c (frame A). Returns how many went in, OF_BARE: the body isn't dressed yet, ask again. */
static int of_fill(NpPeer* p, uint32_t sw)
{
	int ok = 0, bad = 0;
	if (!(sw & NPS_LOOK_FRESH)) { /* the puppet's own outfit, minus every category the look brings */
		int r = (int)(nat_call(NP_OF_COPY, (uint64_t[]){s_ofPed[0], s_ofPed[1], s_ofColl}, 3) & 1);
		uint8_t* slot = of_slot();
		uint32_t n = *(uint32_t*)(void*)(slot + 0x4c);
		uint32_t* items = *(uint32_t**)(void*)(slot + 0x50);
		of_log(p, "copy of the puppet's outfit, items", n, r ? " ok" : " FAILED (look alone)");
		if (r && !n && s_ofBare < 20) { s_ofBare++; return OF_BARE; } /* M15b73: a body made this very frame has no clothes yet: dressed now it would be the look alone, no body */
		s_ofBare = 0;
		if (r && items && n <= 255) {
			uint32_t drop[48]; int nd = 0;
			for (uint32_t i = 0; i < n && nd < 48; ++i) {
				uint32_t c = of_cat(items[i * 2]);
				if (!c) continue;
				for (uint32_t k = 0; k < p->lkN; ++k) if (of_cat(p->lk[k][0]) == c) { drop[nd++] = items[i * 2]; break; }
			}
			for (int i = 0; i < nd; ++i) nat_call(NP_OF_REMOVE, (uint64_t[]){s_ofColl, drop[i]}, 2);
			of_log(p, "categories swapped, items removed", (uint32_t)nd, "");
		}
	}
	for (uint32_t k = 0; k < p->lkN; ++k) {
		uint32_t var = p->lk[k][1] ? p->lk[k][1] : NP_OF_BASE;
		if (nat_call(NP_OF_INSERT, (uint64_t[]){s_ofColl, (uint64_t)p->lk[k][0] | (uint64_t)var << 32}, 2) & 1) ok++;
		else if (bad++ < 4) { of_log(p, "insert refused, item", p->lk[k][0], ""); of_log(p, "  variant", var, ""); }
	}
	char* q = ps(s_buf, "np: look #"); q = pd(q, (int)p->id); q = ps(q, " inserted "); q = pd(q, ok); q = ps(q, " of "); q = pd(q, (int)p->lkN);
	q = ps(q, " model "); q = px32(q, (uint32_t)(p->lkModel >> 32)); q = px32(q, (uint32_t)p->lkModel); q = ps(q, " preset "); px32(q, p->lkPreset);
	duo_log(s_buf);
	return ok;
}
static void outfit_tick(int frame)
{
	uint32_t sw = npt_sw();
	if (!(sw & (NPS_OUTFIT | NPS_LOOKS)) && !s_ofStage && !s_ofMe.lkN) return;
	if (s_ofStage) {
		NpPeer* p = s_ofPeer == -2 ? &s_ofMe : &s_p[s_ofPeer];
		if (s_ofPeer == -2) { /* M15b72 */
			NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
			if (me.slot[0] != s_ofPed[0] || me.slot[1] != s_ofPed[1] || !wear_ready(me.slot)) { of_end(p, -1, ": our body changed or is busy, aborted", frame); p->oTick = frame; return; }
			p->seen = 1; p->pState = 2; p->flags = 0; p->ped[0] = s_ofPed[0]; p->ped[1] = s_ofPed[1]; /* the checks below are for puppets */
		}
		s_trPeer = (uint16_t)p->id;
		if (!p->seen || p->pState != 2 || p->ped[0] != s_ofPed[0] || p->ped[1] != s_ofPed[1] || !ent_exists(s_ofPed)) {
			of_end(p->seen ? p : 0, -1, ": puppet gone or changed, aborted", frame); return;
		}
		if (s_stallFrom || (p->flags & (F_IN_VEHICLE | F_DEAD))) { of_end(p, -1, ": stall/car/dead, aborted", frame); return; }
		uint64_t* e = s_ofPed;
		if (s_ofStage == 1) {
			uint8_t* slot = of_slot();
			if (!((int (*)(void*))(uintptr_t)GAME_REQUEST_VALID)(slot)) { of_log(p, "request slot not valid c", s_ofColl, " FAILED"); of_end(p, 0, "", frame); return; }
			npt_step(NPT_OUTFIT, p->id, 5, s_ofColl);
			((void (*)(void*, int, void*, NpOfArgs))(uintptr_t)GAME_APPEARANCE_START)(slot, 6, s_ofZ, (NpOfArgs){{0}});
			s_ofStarted = 1;
			s_ofTok = *(uint64_t*)(void*)slot; s_ofTokType = *(uint32_t*)(void*)(slot + 8);
			s_ofStage = 2; s_ofTick = frame;
			return;
		}
		if (!(nat_call(NP_OF_LOADED, (uint64_t[]){s_ofTok, s_ofTokType}, 2) & 1)) {
			if (frame - s_ofTick > 300) { of_log(p, "stream not loaded after 300 frames, c", s_ofColl, " FAILED"); of_end(p, 0, "", frame); }
			return;
		}
		npt_step(NPT_OUTFIT, p->id, 6, (uint32_t)(frame - s_ofTick));
		int r = (int)(nat_call(NP_OF_APPLY_INV, (uint64_t[]){e[0], e[1], s_ofTok, s_ofTokType, 0}, 5) & 1);
		of_log(p, "applied, frames waited", (uint32_t)(frame - s_ofTick), r ? " ok" : " FAILED");
		of_end(p, r, "", frame);
		return;
	}
	if (frame < s_ofNext || s_stallFrom || frame < s_graceUntil || g_npSpawnBusy || !duo_mdl_idle()) return;
	if (s_ofMe.lkN && frame - s_ofMe.oTick >= 90) { /* M15b72: our own player first */
		NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
		if (wear_ready(me.slot)) {
			s_ofColl = (uint32_t)nat_call(NP_OF_REQUEST, NULL, 0);
			s_ofPeer = -2; s_ofPed[0] = me.slot[0]; s_ofPed[1] = me.slot[1]; s_ofStarted = 0; s_ofMe.oTick = frame;
			if ((s_ofColl & 0xffffu) == 0xffffu) { s_ofNext = frame + 30; s_ofPeer = -1; return; }
			int got = of_fill(&s_ofMe, sw & ~NPS_LOOK_FRESH);
			if (got == OF_BARE) { of_end(&s_ofMe, -1, ": our body has no clothes yet, again soon", frame); s_ofNext = frame + 6; s_ofMe.oTick = frame - 84; return; }
			s_ofMeGot = (uint8_t)got;
			s_ofStage = 1; s_ofTick = frame;
			if (got <= 0) of_end(&s_ofMe, 0, ": nothing to apply", frame);
			return;
		}
	}
	if (!(sw & (NPS_OUTFIT | NPS_LOOKS))) return;
	for (int i = 0; i < NP_MAXP; ++i) {
		NpPeer* p = &s_p[i];
		if (!p->seen || p->pState != 2 || p->oState || frame - p->oTick < 90) continue;
		int look = (sw & NPS_LOOKS) && p->lkN;
		if (!look && !(sw & NPS_OUTFIT)) continue;
		if ((p->flags & (F_IN_VEHICLE | F_DEAD | F_JUMPING | F_RAGDOLL | F_CLIMBING | F_VAULTING | F_IN_AIR)) || p->vState == 1 || p->vState == 2 || p->rState || p->pDead || p->speed > 2.5f) continue;
		if (!ent_exists(p->ped)) continue;
		NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
		if (!(me.slot[0] | me.slot[1])) return;
		s_trPeer = (uint16_t)p->id;
		uint64_t want = look ? p->lkModel : nat_call(NP_GET_ENTITY_MODEL, (uint64_t[]){me.slot[0], me.slot[1]}, 2);
		if (!(sw & NPS_OUTFIT_ANY) && want && want != p->pModel) { /* a stand-in body: their clothes don't fit it */
			p->oState = 3; of_log(p, "skipped: puppet model differs, puppet", (uint32_t)p->pModel, " (outfit_any tries it)"); return;
		}
		npt_step(NPT_OUTFIT, p->id, look ? 1 : 2, 0);
		s_ofColl = (uint32_t)nat_call(NP_OF_REQUEST, NULL, 0);
		s_ofPeer = i; s_ofPed[0] = p->ped[0]; s_ofPed[1] = p->ped[1]; s_ofStarted = 0;
		if ((s_ofColl & 0xffffu) == 0xffffu) {
			of_log(p, "request FAILED c", s_ofColl, "");
			s_ofNext = frame + 30; s_ofPeer = -1; s_ofFail++; p->oState = ++p->oFails >= 2 ? 2 : 0; p->oTick = frame; return;
		}
		int got;
		if (look) got = of_fill(p, sw);
		else {
			got = (int)(nat_call(NP_OF_COPY, (uint64_t[]){me.slot[0], me.slot[1], s_ofColl}, 3) & 1);
			of_log(p, "probe: copy of our outfit c", s_ofColl, got ? " ok" : " FAILED");
		}
		if (got == OF_BARE) { of_end(p, -1, ": the puppet has no clothes yet, again soon", frame); p->oTick = frame - 60; return; }
		if (got <= 0) { s_ofStage = 1; of_end(p, 0, ": nothing to apply", frame); return; }
		s_ofStage = 1; s_ofTick = frame; /* streaming starts next frame */
		return;
	}
}

/* ---- per frame, on the game thread (hooks.c, after duo_tick) ---- */
#include "np_mods.inc" /* M15b43m */
#include "np_wear.inc" /* M15b72 */
#include "np_wanted.h"
#include "np_wanted.inc" /* M15b66 */
#include "np_car.h"
#include "np_car.inc" /* M15b70 */
#include "np_fade.h"
#include "np_panel_text.inc" /* XEL port */
#include "np_canvas.inc" /* XEL port, PC look */
#include "np_fade.inc" /* M15b71 */
#include "np_crash.inc"
#include "np_fx.inc" /* XEL port */
#include "np_anim.inc" /* XEL port */
#include "np_scene.inc" /* XEL port */
#include "np_health.inc" /* XEL port */
#include "np_noclip.inc" /* M15b75 */
#include "np_feat.inc" /* XEL port */
void netplay_tick(int frame)
{
	s_trFrame = (uint32_t)frame; s_trPeer = 0;
	{ NpTrace* t = npt(); if (t) t->h.frame = (uint32_t)frame; } /* the loader's sign of life */
	crash_init(); /* M15b66 */
	{ /* M15b26b: say once whether the trace is there, and again if it goes away */
		static int said = -1;
		int ok = npt() != 0;
		if (ok != said) { said = ok; duo_log(ok ? "np: crash trace page found" : "np: crash trace page NOT found (or cleared)"); }
	}
	if (s_sock == -2) {
		s_sock = -1;
		if (!duo_net_fns(&s_fnSock, &s_fnSend, &s_fnRecv)) return;
		s_sock = ((int (*)(const char*, int, int, int))s_fnSock)("sxb1_np", 2, 2, 0);
		char* q = ps(s_buf, "np: net play socket ");
		pd(q, s_sock);
		duo_log(s_buf);
	}
	if (s_sock < 0) return;
	if (frame - s_helloTick >= 30 || frame < s_helloTick) { /* hello once a second: the loader learns our port */
		s_helloTick = frame;
		uint8_t h[9] = {'S', 'X', 'B', '1', 1, 0, 0, 0, 0};
		uint32_t ms = (uint32_t)frame * 33u;
		__builtin_memcpy(h + 5, &ms, 4);
		send_to_loader(h, 9);
	}
	static uint8_t b[1536] __attribute__((aligned(8))); /* M15a: NOTIFY and PANEL are bigger than PEER */
	uint8_t from[16] __attribute__((aligned(8)));
	int drained = 0; /* M15b50-pnut */
	for (int k = 0; k < 96; ++k) {
		uint32_t fl = 16;
		int n = ((int (*)(int, void*, size_t, int, void*, uint32_t*))s_fnRecv)(s_sock, b, sizeof b, 0x80 /* DONTWAIT */, from, &fl);
		if (n < 0) break;
		/* only the loader on this console talks to this socket */
		if (from[4] != 127 || n < 5 || (b[0] != 'S' || b[1] != 'X' || b[2] != 'B' || b[3] != '1')) { s_bad++; continue; }
		take(b, n, frame);
		s_rxFrame = frame;
		drained++;
	}
	if (s_linked) { /* M15b27: stall watch */
		int quiet = frame - s_rxFrame;
		if (!s_stallFrom && quiet > 45) {
			s_stallFrom = frame;
			npt_step(NPT_PAUSE, 0, (uint32_t)quiet, 0);
			for (int i = 0; i < NP_MAXP; ++i) s_p[i].vx = s_p[i].vy = s_p[i].vz = s_p[i].speed = 0.f; /* M15b66: they stop where they are; a walker was kept on the move for 20 s and parked mid-task */
			duo_log("np: no data for 1.5 s (paused, loading or the bridge busy): nobody is timed out until it's back");
		} else if (s_stallFrom && quiet <= 2) {
			npt_step(NPT_RESUME, 0, (uint32_t)(frame - s_stallFrom), 0);
			char* q = ps(s_buf, "np: data again after ");
			q = pd(q, frame - s_stallFrom); ps(q, " frames; 3 s grace, characters back one at a time");
			duo_log(s_buf);
			s_stallFrom = 0;
			s_graceUntil = frame + 90;
		}
	}
	if (s_fxWant || s_fxWait) { NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0); fx_tick(frame, me.slot); } /* M15b43m */
	nv_tick(frame); /* M15b5 */
	gone_tick(frame); /* M15b6 */
	/* M15a2: one ticker message at a time, NP_NOTE_GAP frames apart; each logged first (a crash leaves a trail) */
	if (s_noteN > 0 && (frame - s_noteTick >= NP_NOTE_GAP || frame < s_noteTick)) {
		s_noteTick = frame;
		if (s_notes < 30) { char* q = ps(s_buf, "np: note "); q = pd(q, (int)s_notes); q = ps(q, ": "); ps(q, s_noteQ[0]); duo_log(s_buf); }
		duo_say(s_noteQ[0]);
		s_notes++;
		for (int i = 1; i < s_noteN; ++i) __builtin_memcpy(s_noteQ[i - 1], s_noteQ[i], sizeof s_noteQ[0]);
		s_noteN--;
	}
	if (g_npMask.mask && !npm_live(&g_npMask, npm_now())) { g_npMask.mask = 0; duo_log("np: input mask let go (no refresh for 2 s)"); } /* M15b60-keys */
	feat_tick(frame); /* XEL port: before all that asks for a switch */
	wanted_tick(frame); /* M15b66: also lets go after the bridge went */
	car_tick(frame); /* M15b70: the same */
	ptp_net(frame); /* XEL port: also takes its text away after the bridge went */
	cv_net(frame);
	fade_tick(frame); /* M15b71: the same, and before ui_tick: panels are drawn over it */
	wear_tick(frame); /* M15b72 */
	outfit_tick(frame); /* M15b41: off unless switches.txt says outfit_probe / outfit_async */
	fx2_tick(frame); /* XEL port: the same */
	anim_tick(frame); /* XEL port: the same */
	scene_tick(frame); /* XEL port: the same */
	health_tick(frame); /* XEL port: the same */
	bridge_undo_tick(frame - s_rxFrame); /* M15b75 */
	noclip_tick(frame);
	/* M15b74: a menu's buttons are the menu's only. In a server's body no story phone: its script read what that body lacks (crash) */
	__atomic_store_n(&g_npHold, g_shHold | (noclip_held() ? NPNC_KEEP : 0) | (s_fxSkin ? NPM_PHONE : 0) | (s_linked && s_capture && frame - s_captureTick <= 90 && !g_ui_active && !g_open ? NPM_MENU : 0), __ATOMIC_RELAXED);
	if (!s_linked) return;
	if (frame - s_linkSeen <= 300) ui_tick(frame); /* M15b */
	if (frame - s_linkSeen > 600) { /* no status for ~20 s: the bridge is gone (M15b27: was 10 s; joining a server can take longer) */
		npt_step(NPT_BRIDGE_LOST, 0, 0, 0);
		duo_say("Net play: the bridge stopped answering; players removed");
		for (int i = 0; i < NP_MAXP; ++i) if (s_p[i].seen) { blip_remove(&s_p[i]); puppet_remove(&s_p[i]); s_p[i].seen = 0; }
		pn_reset(); /* M15b50-pnut */
		s_linked = 0;
		s_myId = 0;
		fx_home(); /* M15b72 */
		s_pan[0].on = s_pan[1].on = 0; s_panGen++; /* M15b */
		s_capture = s_typing = 0;
		return;
	}
	if (s_myId && (frame & 1) == 1) { /* the frame between sends: a shot then would be missed */
		NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
		if ((me.slot[0] | me.slot[1]) && (nat_call(NP_IS_PED_SHOOTING, (uint64_t[]){me.slot[0], me.slot[1]}, 2) & 0xff)) s_shot = 1;
		if ((me.slot[0] | me.slot[1]) && (nat_call(NP_IS_JUMPING, (uint64_t[]){me.slot[0], me.slot[1]}, 2) & 0xff)) s_move |= 1;
		if ((me.slot[0] | me.slot[1]) && (nat_call(NP_IS_CLIMBING, (uint64_t[]){me.slot[0], me.slot[1]}, 2) & 0xff)) s_move |= 2;
	}
	if (s_myId && (frame & 1) == 0) send_state(frame); /* ~15-30 a second, with the frame rate */
	for (int i = 0; i < NP_MAXP; ++i) {
		NpPeer* p = &s_p[i];
		if (!p->seen) continue;
		if (frame - p->seen > 150 && !s_stallFrom && frame >= s_graceUntil) { peer_gone(p, ": no news for 5 s, marker removed"); continue; }
		blip_tick(p, frame);
	}
	puppets_tick(frame);
	pn_tick(frame, drained >= 24); /* M15b50-pnut: all off unless switches.txt has pnut_* words */
	label_tick(frame); /* M15b76: after the names, which come first */
	plates_give();
	if (frame - s_lastReport >= 900) { /* every ~30 s */
		s_lastReport = frame;
		int n = 0;
		for (int i = 0; i < NP_MAXP; ++i) n += s_p[i].seen != 0;
		char* q = ps(s_buf, "np: #");
		q = pd(q, s_myId); q = ps(q, " sent "); q = pd(q, (int)s_sent);
		q = ps(q, " got "); q = pd(q, (int)s_got); q = ps(q, " bad "); q = pd(q, (int)s_bad);
		q = ps(q, " players "); q = pd(q, n);
		q = ps(q, " hits out "); q = pd(q, (int)s_hitsOut); q = ps(q, " in "); q = pd(q, (int)s_hitsIn);
		q = ps(q, " notes "); q = pd(q, (int)s_notes); q = ps(q, " dropped "); pd(q, (int)s_notesDropped);
		duo_log(s_buf);
	}
}
