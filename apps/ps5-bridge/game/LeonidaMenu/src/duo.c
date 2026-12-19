/* Leonida Duo, milestones 1-3a, running inside GTA VI.
 * M3a: P2's left stick drives the ped (velocity + heading), R2 runs; hidden ped is re-pinned.
 * M1: finds every signed-in user's controller and reads it (read-only).
 * M2: on player 2's controller, Cross spawns the other protagonist next to player 1,
 *     Circle (or Triangle) removes it. Player 2's position and distance are logged every ~10 s.
 * M2b: log lines go to a ring in the control page (the game cannot write /data); the loader copies
 *     them to /data/leonida_duo/duo.log. Heartbeat every ~5 s, every button press logged,
 *     L1+R1+Cross on any controller makes it player 2. Key lines also go to the game feed.
 * Function pointers come from the loader at DUO_BLOCK. */
#include <stdint.h>
#include "offsets.h"
#include "natives.h"
#include "globals.h"
#include "runtime.h"
#include "tables.h"
/* M15b52: DUO_LOCAL_COOP=0 (Makefile default) leaves out local co-op (player 2 on a second controller: spawn, walk,
 * drive, cars, camera, bags, L1+R1 combos, the P2 user pick). Net play keeps: log ring, notices, P1 pad edge,
 * user scan for the keyboard, natives/helpers, vehicle/model requests. The unused statics drop out at link time. */
#ifndef DUO_LOCAL_COOP
#define DUO_LOCAL_COOP 1
#endif
#if !DUO_LOCAL_COOP
#pragma clang diagnostic ignored "-Wunused-function"
#pragma clang diagnostic ignored "-Wunused-variable"
#endif

extern volatile int32_t g_menuOwner; /* M10b: pad.c */
extern volatile int32_t g_npSpawnBusy; /* M13c: netplay.c */
volatile uint32_t g_npPadEdge; /* M15b50-pnut: the game pad's new presses, for netplay.c's punch trigger (pnut_swings) */
#define DUO_BLOCK 0x9200003800ul
#define DUO_MAGIC UINT64_C(0x45424f52504f5544) /* "DUOPROBE" */

typedef struct DuoBlock {
	uint64_t magic;
	uintptr_t pad_open, pad_get_handle, pad_read_state, pad_close, user_list;
	uintptr_t k_open, k_write, k_close;
	uintptr_t trace_page, reserved_vib_mode; /* M15b26b: crash trace page (np_trace.h); was M9k's vibration slot */
	uintptr_t net_socket, net_bind, net_recvfrom, net_sendto; /* M12f: hello + receive from the loader */
} DuoBlock;

#define BTN_CROSS 0x4000u
#define BTN_CIRCLE 0x2000u
#define BTN_TRIANGLE 0x1000u
/* M2c natives (handlers from tools/game/native_handlers.tsv) */
#define N_SET_ENTITY_VISIBLE 0x6f70e60u        /* (Entity, BOOL toggle, BOOL unk) */
#define N_SET_ENTITY_COLLISION 0x6f54310u      /* (Entity, BOOL toggle, BOOL keepPhysics) */
#define N_FREEZE_ENTITY_POSITION 0x6f721a0u    /* (Entity, BOOL freeze) */
#define N_IS_ENTITY_A_MISSION_ENTITY 0x6f675e0u /* (Entity) */
#define N_GET_ENTITY_POPULATION_TYPE 0x6f68f00u /* (Entity) */
#define N_GET_ENTITY_HEADING 0x6f5eaf0u        /* (Entity) */
/* M3a */
#define N_SET_ENTITY_VELOCITY 0x6f61490u       /* (Entity, Vector3) */
#define N_SET_ENTITY_HEADING 0x6f5fa60u        /* (Entity, float degrees) */
#define N_GET_ENTITY_SPEED_VECTOR 0x6f64340u   /* (Entity, BOOL relative) -> Vector3 */
#define N_SET_ENTITY_ROTATION 0x6f61090u       /* (Entity, Vector3 rot, int order, BOOL p3) */
#define N_CLEAR_PED_TASKS_IMMEDIATELY 0x712e960u /* (Entity ped) */
#define BTN_DPAD_RIGHT 0x20u
/* M4 */
#define N_GIVE_ITEM 0x717a0b0u   /* 338DA2FB7665FB50 (ped, item hash, count): inventory add */
#define N_EQUIP_WEAPON 0x7180790u /* 0C193C41D7E53FD3 (ped, a, b): handler tests a != 0 and uses b as the weapon hash */
#define WEAPON_PISTOL 0x65ac7218u /* from Lucia's weapon data: present only while her pistol is drawn (2 readings) */
/* M7: named via Friendzone's ViceHook natives.h (same hashes on Xbox and PS5), handler = PS5 runtime address */
#define N_TASK_ENTER_VEHICLE2 0x6eecbe0u      /* B92F6357 TASK_ENTER_VEHICLE(ped, veh, int timeout, int seat, float speed, int flags) */
#define N_SET_VEHICLE_DOORS_LOCKED 0x71a3c20u /* F8A2AA26 (veh, int 1 = unlocked) */
#define N_TASK_LEAVE_ANY_VEHICLE 0x712d810u   /* C090DDB8 (ped, int, int) */
#define N_SET_VEHICLE_STEER_BIAS 0x719e720u   /* 1611B03C (veh, float -1..1) */
#define N_TASK_VEHICLE_TEMP_ACTION 0x7131580u /* 4CC61ED6 (ped, veh, int action, int ms): 23 strong gas, 9 light gas, 6 brake, 1 let go */
#define N_SET_VEHICLE_FORWARD_SPEED 0x71a6830u /* 60ED0918 (veh, float, BOOL) */
#define N_SHOOT_BULLET 0x6fc89d0u             /* 389F90D3 SHOOT_SINGLE_BULLET_BETWEEN_COORDS(from, to, int dmg, BOOL, Hash weapon, Entity owner, BOOL, float speed, BOOL) */
#define N_TASK_AIM_WALK 0x7146230u            /* C7A4753F TASK_GO_TO_COORD_WHILE_AIMING_AT_COORD(ped, go, aim, float speed, float radius, int, int, Hash, Entity) */
#define N_GET_CURRENT_PED_WEAPON 0x717d7e0u   /* 465FE2AB (ped, Hash* out, int, BOOL) */
#define N_GET_WEAPON_ENTITY 0x718d560u        /* 650F4A03 GET_CURRENT_PED_WEAPON_ENTITY_INDEX(ped, int) -> Entity */
#define N_SET_AS_MISSION_ENTITY 0x6f6b500u    /* F7D1A791 (entity, BOOL, BOOL) */
#define N_DELETE_PED 0x7033b20u               /* 066C9A3A (Entity* ref) */
#define N_DELETE_ENTITY 0x6f5b2c0u            /* 42E65B68 (Entity* ref) */
#define N_DOES_ENTITY_EXIST 0x6f5d230u        /* D1F0E988 (entity) */
#define N_IS_ENTITY_DEAD 0x6f5b5b0u           /* 18AFB445 (entity) */
#define N_TASK_STAND_STILL 0x7122410u         /* 126CE6A6 (ped, int ms) */
#define LOADOUT_BASIC 0xfcafbfaau             /* joaat("LOADOUT_CHEAT_BASIC_WEAPONS"), as Friendzone arms its bodyguards */
#define LOADOUT_TAG 0x066532ddu               /* joaat("loadout") */
#define WEAPON_UNARMED 0xa2719263u
#define WEAPON_UNARMED_VI 0x5595784fu         /* M7c: what GET_CURRENT_PED_WEAPON reports for empty hands in VI (M7b log) */
#define N_SET_CURRENT_PED_WEAPON 0x717ebc0u   /* AB6883F3 (ped, hash, BOOL, int, BOOL, BOOL, int) */
#define N_HAS_PED_GOT_WEAPON 0x71791b0u       /* 770BD743 (ped, hash, int, BOOL) */
#define N_GET_REL_GROUP 0x705c570u            /* 9D26A0FB GET_PED_RELATIONSHIP_GROUP_HASH(ped) */
#define N_SET_REL_GROUP 0x705db90u            /* 7D62226D SET_PED_RELATIONSHIP_GROUP_HASH(ped, hash) */
#define N_BLOCK_EVENTS 0x7064320u             /* 9268240B SET_BLOCKING_OF_NON_TEMPORARY_EVENTS(ped, BOOL) */
#define N_KEEP_TASK 0x703b950u                /* F043FD10 SET_PED_KEEP_TASK(ped, BOOL) */
#define N_CLEAR_TASKS_NOW 0x7135e20u          /* 834CDF67 CLEAR_PED_TASKS_IMMEDIATELY(ped, BOOL, BOOL) */
#define WEAPON_PISTOL_K17 0x5875b5dcu         /* Klose K17 (GROUP_PISTOL), Friendzone's weapons.txt: bullets when the held weapon is unknown */
/* M8: shared camera (one script camera, no split screen) and seats */
#define N_CREATE_CAMERA 0x6f1bc70u          /* 15B993B9 (Hash, BOOL) -> int */
#define N_SET_CAM_ACTIVE 0x6f18c30u         /* 9EC7FF37 (cam, BOOL) */
#define N_RENDER_SCRIPT_CAMS 0x6f1a040u     /* 1B6BD1B0 (BOOL, BOOL, int, BOOL, BOOL, int) */
#define N_SET_CAM_COORD 0x6f18860u          /* 611B6219 (cam, Vector3, BOOL) */
#define N_SET_CAM_ROT 0x6f19430u            /* F52878E6 (cam, Vector3, int order, BOOL) */
#define N_SET_CAM_FOV 0x6f18400u            /* 77262BD6 (cam, float) */
#define N_DESTROY_CAM 0x6f18540u            /* 2802AEBA (cam, BOOL) */
#define N_DOES_CAM_EXIST 0x6f18ac0u         /* 89B028FB (cam) */
#define N_IS_CAM_RENDERING 0x6f19270u       /* 3AC92C60 (cam) */
#define N_GET_GAMEPLAY_CAM_ROT 0x6f1a4d0u   /* A7D6A859 (int order) -> Vector3 */
#define N_GET_GAMEPLAY_CAM_COORD 0x6f1b3a0u /* F467A691 () -> Vector3 */
#define N_IS_SCREEN_FADED_OUT 0x6f19d60u
#define N_IS_SWITCH_IN_PROGRESS 0x70d5770u
#define N_IS_AIM_CAM_ACTIVE 0x6f1aee0u
#define N_IS_FP_AIM_CAM_ACTIVE 0x6f1e5d0u
#define N_GET_INTERIOR_FROM_ENTITY 0x6fd88d0u
#define N_GET_VEHICLE_PED_IS_ENTERING 0x6ef1ea0u /* 27C85A03 (ped, BOOL) -> Entity */
#define N_SET_PED_INTO_VEHICLE2 0x6eed140u  /* F75B0D62 real SET_PED_INTO_VEHICLE (ped, veh, seat) */
#define CAM_DEFAULT_SCRIPTED 0x019286a9u    /* joaat("DEFAULT_SCRIPTED_CAMERA") */
#define BTN_DPAD_UP 0x10u
#define N_GET_PED_BONE_INDEX 0x703c5b0u
#define N_SET_ENTITY_COORDS GAME_ENTITY_SET_POSITION
#define N_DEAD_OR_DYING 0x703df50u          /* IS_PED_DEAD_OR_DYING(ped, BOOL) */
#define N_FATALLY_INJURED 0x7044ee0u        /* IS_PED_FATALLY_INJURED(ped) */
#define N_ENTITY_HEALTH 0x6f5d3f0u          /* GET_ENTITY_HEALTH(entity) */
#define N_IS_PED_HUMAN 0x70343c0u
#define N_SET_HANDBRAKE 0x719e510u          /* SET_VEHICLE_HANDBRAKE(veh, BOOL) */
#define N_DOES_PICKUP_OBJECT_EXIST 0x701f1d0u
#define N_ITEM_INTERACT_ITEM_ID 0x7136160u  /* GET_ITEM_INTERACTION_ITEM_ID(entity, BOOL) */
#define N_CARRIABLE_STATE 0x6f68e40u        /* GET_CARRIABLE_ENTITY_STATE(entity) */
#define N_SECONDARY_PLAYER_PED 0x707c390u /* VI_GET_SECONDARY_PLAYER_PED(): the other protagonist (story Jason / Lucia) */
#define N_PC_CREATE 0x7070480u            /* _CREATE_PERSISTENT_CHARACTER(Hash) -> handle */
#define N_PC_VALID 0x70710d0u             /* _IS_PERSISTENT_CHARACTER_VALID(pc) */
#define N_PC_PED 0x7070520u               /* _GET_PERSCHAR_PED_INDEX(pc) */
#define N_PC_SPAWN 0x7071fb0u             /* _FORCE_SPAWN_PERSCHAR(pc) */
#define N_PC_PAUSE 0x706f9b0u             /* schedule pause (larp-gta6-coop) */
#define N_PC_RESUME 0x7070040u            /* schedule resume */
#define N_PC_LOCK_AI 0x7072c30u           /* AI lock */
#define N_PC_UNLOCK_AI 0x7072b40u         /* AI unlock */
#define N_PC_DISABLE_AI 0x7072550u        /* AI off */
#define N_PC_ENABLE_AI 0x7071e70u         /* AI on */
#define N_FLEE_ATTR 0x7049640u            /* SET_PED_FLEE_ATTRIBUTES(ped, int, BOOL) */
#define N_IS_ENTITY_VISIBLE 0x6f5e3a0u
#define N_GET_ENTITY_ALPHA 0x6f5c0c0u
#define N_RESET_ENTITY_ALPHA 0x6f5f860u
#define CHAR_JASON 0x072b3ff4u
#define CHAR_LUCIA 0xd058819fu
#define N_SET_ANGULAR_VEL 0x6f64820u         /* SET_ENTITY_ANGULAR_VELOCITY(entity, Vector3) rad/s, world */
#define N_VEH_EST_MAX_SPEED 0x71b4ec0u       /* GET_VEHICLE_ESTIMATED_MAX_SPEED(veh) -> float */
#define N_ENGINE_ON 0x719abf0u               /* SET_VEHICLE_ENGINE_ON(veh, on, instantly, disableAutoStart) */
#define N_ATTACH_ENTITY 0x6f63bb0u           /* ATTACH_ENTITY_TO_ENTITY(e, to, bone, Vector3 off, Vector3 rot, 4 BOOL, int order) */
#define N_DETACH_ENTITY 0x6f5b310u           /* DETACH_ENTITY(e, BOOL, BOOL) */
#define N_LOOT_TARGET 0x703a890u             /* GET_LOOTING_PICKUP_TARGET_ENTITY(ped) */
#define N_ITEM_INTERACT_ENT 0x7140590u       /* _GET_ITEM_INTERACTION_ENTITY_FROM_PED(ped, Hash) */
#define N_ITEM_INTERACT_STATE 0x7134af0u     /* GET_ITEM_INTERACTION_STATE(ped) */
#define N_FIND_LOOTING_PED 0x6f6e100u        /* _FIND_ENTITY_LOOTING_PED(entity) */
#define N_TASK_VEH_SHOOT_AT_PED 0x7129210u   /* 778DEB27 TASK_VEHICLE_SHOOT_AT_PED(ped, target, float tolerance): drive-by */
#define N_TASK_VEH_AIM_AT_PED 0x7125470u     /* D4F74F68 TASK_VEHICLE_AIM_AT_PED(ped, target) */
#define N_IS_PED_BEING_JACKED 0x703de80u
#define N_SIMULATE_AIMING 0x7081d90u         /* 7E33202D SET_PLAYER_SIMULATE_AIMING(int player, BOOL): her arms come up (Friendzone) */
#define N_OPTIMAL_CARRY_CONFIG 0x6f7c340u    /* 1B73B694 (Entity, int) -> Hash */
#define N_REQUEST_CARRY_CONFIG 0x7140770u    /* B91E61D3 (Hash, Entity) */
#define N_CARRY_CONFIG_LOADED 0x7144c90u     /* 7B5833A6 (Hash, Entity) */
#define FIRING_FULL_AUTO 0xc6ee6b4cu
#define GROUP_SMG 0xc6e9a5c5u
#define GROUP_RIFLE 0x39d5c192u
#define GROUP_MG 0x451b04bcu
#define GROUP_SHOTGUN 0x33431399u
#define GROUP_SNIPER 0xb7bbd827u
#define GROUP_HEAVY 0xa27a4f9fu
#define N_TASK_CARRIABLE 0x711e050u          /* 0CA3380A TASK_CARRIABLE(ped, Hash config (0 = its own), Entity carriable, Hash, int) */
#define N_DETACH_CARRIABLE 0x704adf0u        /* (Entity carriable, BOOL, BOOL) */
#define N_FIRST_CARRIED 0x7063b80u           /* B0D3D669 _GET_FIRST_ENTITY_PED_IS_CARRYING(ped) -> Entity */
#define N_GET_ENTITY_MODEL 0x6f5c1a0u
#define N_CLOSEST_OBJECT 0x7019a60u          /* B6C9BC96 GET_CLOSEST_OBJECT_OF_TYPE(Vector3, float r, Hash model, BOOL, BOOL, BOOL) -> Entity */
#define N_CAM_FINAL_COORD 0x6f1b410u         /* 13D4BE90 GET_FINAL_RENDERED_CAM_COORD() */
#define N_CAM_FINAL_ROT 0x6f1a600u           /* 7A22D935 GET_FINAL_RENDERED_CAM_ROT(int) */
#define N_CAM_FINAL_FOV 0x6f1a5a0u           /* E1AF7095 GET_FINAL_RENDERED_CAM_FOV() */
#define N_GET_ENTITY_HEALTH 0x6f5d3f0u
#define N_IS_PED_SHOOTING 0x70392e0u
#define N_SET_AMMO_IN_CLIP 0x7177b00u        /* 29A34B68 SET_AMMO_IN_CLIP(ped, Hash weapon, int) (M12m) */
#define N_SET_PED_SHOOT_RATE 0x6f2d120u      /* 66F8AD23 SET_PED_SHOOT_RATE(ped, int) (M12m) */
#define N_WEAPON_READY 0x7184620u            /* 0D0D98B6 IS_PED_WEAPON_READY_TO_SHOOT(ped) (M12m) */
#define N_IS_PED_IN_COMBAT 0x6f2ca30u        /* 9959D871 IS_PED_IN_COMBAT(ped, target) (M12m) */
#define N_DISABLE_CONTROL 0x7032120u         /* F8630943 DISABLE_CONTROL_ACTION(int pad, Hash control, BOOL) */
#define INPUT_ATTACK 0x07ce1e61u             /* joaat("INPUT_ATTACK"), the RDR2 / VI control hash scheme */
#define N_GIVE_ITEM_ASYNC 0x71860f0u         /* F6B90B9A VI_GIVE_ITEM_TO_PED_ASYNC(ped, 0, 0, item, count|~0<<32, reason<<32, landing, 0, token) -> task */
#define GIVE_TASK_TYPE UINT64_C(0xB160382E3F59FF92) /* the task type Friendzone takes the give's token for (spawn.cpp kVehicleTask) */
#define N_GET_AMMO_TYPE 0x7186020u           /* CD94608B (ped, weapon) -> ammo hash */
#define N_GET_MAX_AMMO 0x7177200u            /* 85DF36CC (ped, int*, weapon) */
#define N_SET_AMMO_BY_TYPE 0x717a720u        /* EE189281 (ped, ammo, int, Hash) */
#define N_GET_PED_GROUP_INDEX 0x703dc40u     /* 4B18598A (ped) -> group */
#define N_SET_PED_AS_GROUP_MEMBER 0x7045990u /* 9A24CE4A (ped, group) */
#define N_REMOVE_PED_FROM_GROUP 0x7042f10u   /* 04EB943D (ped) */
#define N_GET_REL_BETWEEN_PEDS 0x7059fb0u    /* F1508EDE (ped, ped) */
#define N_TASK_GO_ANY_MEANS 0x7130ff0u      /* 8705C177 TASK_GO_TO_COORD_ANY_MEANS(ped, Vector3, float speed, Entity veh, BOOL, Hash, float): navmesh, climbs over */
#define N_IS_PED_JUMPING 0x70373f0u
#define N_IS_ENTITY_IN_AIR 0x6f5bd00u
#define N_IS_PED_FALLING 0x7037030u
#define N_IS_PED_IN_MELEE_COMBAT 0x70426a0u
#define N_IS_WEAPON_VALID 0x7177aa0u
#define N_GET_WEAPONTYPE_GROUP 0x717c560u
#define GROUP_PISTOL 0x18d5fa97u
#define GROUP_REVOLVER 0xbe5b8969u
#define GROUP_MELEE 0xd49321d4u
#define GROUP_THROWN 0x5c4c5883u
#define GROUP_UNARMED 0xa00fc1e4u
#include "duo_weapons.inc"
#include "duo_suppressors.inc" /* M12j */
#define N_TASK_CLIMB 0x711a570u              /* BCAEED0E TASK_CLIMB(ped, BOOL) */
#define N_IS_PED_CLIMBING 0x7039090u
#define N_IS_PED_VAULTING 0x7039480u
#define N_IS_PED_IN_COMBAT 0x6f2ca30u        /* 9959D871 (ped, target) */
#define N_SET_COMBAT_ABILITY 0x6f2e990u      /* C94D0257 (ped, int 0..2) */
#define N_SET_COMBAT_MOVEMENT 0x6f2f1e0u     /* 65042FA8 (ped, int: 2 = offensive) */
#define N_LOCK_FOR_ALL_PLAYERS 0x71c1dc0u   /* 56B70723 SET_VEHICLE_DOORS_LOCKED_FOR_ALL_PLAYERS(veh, BOOL) */
#define N_DONT_ALLOW_PLAYER_ENTER 0x71c8820u /* 36FC48F6 SET_DONT_ALLOW_PLAYER_TO_ENTER_VEHICLE_IF_LOCKED_FOR_PLAYER(veh, BOOL) */
#define N_IS_GETTING_INTO_VEHICLE 0x6ef2460u /* A8DDB871 IS_PED_GETTING_INTO_A_VEHICLE(ped) */
#define N_MAX_PASSENGERS 0x71ab1d0u          /* EA19D1F9 GET_VEHICLE_MAX_NUMBER_OF_PASSENGERS(veh) */
#define N_PED_IN_SEAT 0x719caf0u             /* 8F49AC99 GET_PED_IN_VEHICLE_SEAT(veh, seat) -> Entity */
#define N_IS_SEAT_FREE 0x7197c60u            /* 355B131B IS_VEHICLE_SEAT_FREE(veh, seat) */
#define N_SHAPE_TEST_LOS_SYNC 0x70d06f0u    /* 5CE1AA79 START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE(from, to, int flags, Entity ignore, int) -> int */
#define N_GET_SHAPE_TEST_RESULT 0x70cf0a0u  /* AEF704E2 (int, BOOL* hit, Vector3* end, Vector3* normal, Entity* hit, BOOL) -> status, 2 = done */
#define N_CLEAR_PED_TASKS 0x711db30u        /* E9500D32 (ped, BOOL, BOOL) */
#define N_SET_PED_CAN_BE_DRAGGED_OUT 0x0u   /* not used */
#define N_TASK_COMBAT 0x711bf30u /* F8453B7B0E991B7B (ped, target ped, int, int, int, int): combat candidate */
#define N_TASK_JUMP 0x711a130u /* FB1F984EF51BF79E (ped), found by the M6b probe */
#define N_GET_ENTITY_FORWARD_VECTOR 0x6f67370u /* (Entity) -> Vector3 */
#define N_SET_PED_INTO_VEHICLE 0x6ef1830u /* (ped, vehicle, int seat): arg order checked in the handler */
#define N_TASK_ENTER_VEHICLE 0x6ee1070u /* real arg order (vehicle, ped): checked against the class hashes,
                                         * 0x94821659 = ped (GET_VEHICLE_PED_IS_IN), 0xf820aaa9 = vehicle */
#define BTN_L1 0x400u
#define BTN_R1 0x800u
#define MAXH 8
static int32_t s_gh[MAXH];
static uint32_t s_gbase[MAXH][2], s_gchanged;
static int32_t s_gn;

static int32_t s_state, s_start, s_users[4], s_uh[4], s_uerr[4], s_p2 = -1;
static uint32_t s_ubase[4][2], s_uok, s_uchanged, s_uopened;
static int32_t s_spawnFrame, s_lastLog, s_spawning;
static uint64_t s_ped[2];
static uint32_t s_prev[4];
static int32_t s_parked;
/* M3a */
static uint32_t s_w1[4], s_w2[4];      /* pad words 1-2: sticks (lx,ly,rx,ry), triggers */
static float s_pin[3];                 /* where the hidden ped is held */
static int32_t s_moving, s_lastDrive, s_rescans, s_lastStep, s_hasHd;
static float s_hd;
static int32_t s_faceMode = 2; /* M3b: movement mode, 2 = walk task (found by the probe), 0 = glide */
static int32_t s_lastHb, s_hbDone;
static uint8_t s_buf[0x400] __attribute__((aligned(16)));
static char s_msg[8][192], s_line[256];
static int s_msgi;

void duo_note(int handle, const uint32_t* pad)
{
	for (int i = 0; i < s_gn; ++i)
		if (s_gh[i] == handle) {
			if (pad[0] != s_gbase[i][0] || pad[1] != s_gbase[i][1]) s_gchanged |= 1u << i;
			return;
		}
	if (s_gn >= MAXH) return;
	s_gh[s_gn] = handle;
	s_gbase[s_gn][0] = pad[0];
	s_gbase[s_gn][1] = pad[1];
	++s_gn;
}

static char* put_s(char* p, const char* s) { while (*s) *p++ = *s++; *p = 0; return p; }
static char* put_d(char* p, int v)
{
	char t[12]; int n = 0; unsigned u = v < 0 ? (unsigned)-v : (unsigned)v;
	if (v < 0) *p++ = '-';
	do t[n++] = (char)('0' + u % 10); while ((u /= 10) && n < 11);
	while (n) *p++ = t[--n];
	*p = 0; return p;
}
static char* put_x(char* p, uint32_t v)
{
	p = put_s(p, "0x");
	for (int i = 7; i >= 0; --i) *p++ = "0123456789abcdef"[(v >> (i * 4)) & 15];
	*p = 0; return p;
}
static char* put_f(char* p, float f) /* one decimal */
{
	int t = (int)(f * 10.0f + (f < 0 ? -0.5f : 0.5f));
	if (t < 0) { *p++ = '-'; t = -t; }
	p = put_d(p, t / 10); *p++ = '.'; *p++ = (char)('0' + t % 10); *p = 0;
	return p;
}

static const DuoBlock* blk(void) { return (const DuoBlock*)DUO_BLOCK; }

/* M2b: the game process cannot open files under /data (sandbox), so log lines go into a ring in
 * the control page; the loader payload (unjailed) copies them to /data/leonida_duo/duo.log. */
#define DUO_RING 0x9200003880ul
#define DUO_RING_MAGIC 0x474e4952u /* "RING" */
#define DUO_RING_LINES 14
#define DUO_RING_LEN 128
typedef struct DuoRing {
	uint32_t magic;
	uint32_t widx;
	uint32_t pad[2];
	char line[DUO_RING_LINES][DUO_RING_LEN];
} DuoRing;
_Static_assert(sizeof(DuoRing) == 0x710, "ring size");
static int32_t s_now;

static void logline(const char* text)
{
	DuoRing* r = (DuoRing*)DUO_RING;
	if (r->magic != DUO_RING_MAGIC) return;
	uint32_t w = r->widx;
	char* d = r->line[w % DUO_RING_LINES];
	char t[12];
	int n = 0, k = 0;
	unsigned u = (unsigned)s_now;
	d[n++] = '[';
	do t[k++] = (char)('0' + u % 10); while ((u /= 10) && k < 11);
	while (k) d[n++] = t[--k];
	d[n++] = ']';
	d[n++] = ' ';
	while (*text && n < DUO_RING_LEN - 1) d[n++] = *text++;
	d[n] = 0;
	__atomic_store_n(&r->widx, w + 1, __ATOMIC_RELEASE);
}

/* feed + file; feed strings live in a small ring because the game may keep the pointer */
static void say(const char* text)
{
	logline(text);
	char* m = s_msg[s_msgi++ & 7];
	put_s(m, text);
	uintptr_t hud = *(volatile uintptr_t*)(uintptr_t)GAME_HUD_OBJECT;
	if (hud && *(volatile uint8_t*)(uintptr_t)GAME_HUD_READY)
		((void (*)(uintptr_t, const char*))(uintptr_t)GAME_TICKER_TEXT)(hud, m);
}

/* ---- M12: player 1's controller over the network (rig sender, UDP 9300) instead of Remote Play. Packets are
 * drained, non-blocking, inside the game's own pad callback (no extra hop), the newest wins, and while they are
 * fresh (< 150 ms) they replace what player 1's pad reports: buttons, sticks, triggers. Packet (20 bytes):
 * "LDP1", u32 seq, u32 buttons (PS layout), u8 lx ly rx ry, u8 l2 r2, u8 flags, u8 0. ---- */
extern volatile int32_t g_ldpOn;
extern int32_t g_handle0;
static int32_t s_ldpLastUs, s_ldpCount, s_ldpGood, s_ldpSeen;
#define LDP_VH 0x7ffe0100 /* M12g: pad handle of the virtual player-2 controller (network), never a real pad */
#define LDP_VH1 0x7ffe0101 /* M12k: the virtual player-1 controller (Parsec rig over the network), controller slot 3 */
#define LDP_DS 0x7ffe0102  /* M12k: menu owner id of the PS5's own controller while it plays player 2 */
extern volatile int32_t g_ctlSwap;
static int32_t s_swapped, s_p2orig = -1; /* (M11, declared early for real_idx) */
extern volatile int32_t g_ldpAsP2;
static uint32_t s_ldpFrom;
/* M12h: two network controllers at once, kept apart: [0] = player 1's (rig/Parsec), [1] = player 2's (Deck).
 * A packet is player 2's when its flags say so (sender slot 2), or every packet is when the menu says so. */
typedef struct LdpState { uint32_t btn, sticks, trig, seq, count; int32_t age; } LdpState;
static LdpState s_ld[2] = {{0, 0x80808080u, 0, 0, 0, 1000000}, {0, 0x80808080u, 0, 0, 0, 1000000}};
#define LDP_BLOCK 0x9200003FA0ul /* M12d: written by the loader for every packet: magic, seq, buttons, sticks, l2 r2, from */
static void ldp_take(const uint32_t* L)
{
	if (L[0] != 0x3150444cu) return;
	LdpState* S = &s_ld[((L[4] >> 16 & 1) || g_ldpAsP2) ? 1 : 0];
	if (S->count && (int32_t)(L[1] - S->seq) <= 0 && S->seq - L[1] < 100000u) return; /* not newer (a restarted sender starts low) */
	S->seq = L[1];
	S->btn = L[2];
	S->sticks = L[3];
	S->trig = L[4] & 0xffff;
	S->count++;
	S->age = 0;
	s_ldpFrom = L[5];
	s_ldpCount++;
}
static int ldp_fresh_k(int k) { return g_ldpOn && s_ld[k].count && s_ld[k].age <= 30; } /* ~0.5-1 s */
/* M12e: merged with the real pad, never replacing it: buttons OR'd, each stick axis from whichever is pushed further,
 * triggers the higher. An idle network controller then changes nothing, and stopping it can't block the real one. */
static void ldp_merge(uint32_t* w)
{
	const LdpState* S = &s_ld[0];
	w[0] |= S->btn;
	uint32_t st = 0;
	for (int k = 0; k < 4; ++k) {
		int n = (int)(S->sticks >> (k * 8) & 0xff), r = (int)(w[1] >> (k * 8) & 0xff);
		int dn = n - 128, dr = r - 128;
		if (dn < 0) dn = -dn;
		if (dr < 0) dr = -dr;
		st |= (uint32_t)(dn > dr ? n : r) << (k * 8);
	}
	w[1] = st;
	uint32_t l = w[2] & 0xff, r2 = w[2] >> 8 & 0xff, nl = S->trig & 0xff, nr = S->trig >> 8 & 0xff;
	w[2] = (w[2] & 0xffff0000u) | (nl > l ? nl : l) | (nr > r2 ? nr : r2) << 8;
}
/* M12f: the game's own socket: hello to the loader (127.0.0.1:9300) every ~second (never bound: the system picks the
 * port, which the game is allowed), then every packet the loader forwards is drained, non-blocking, here. */
static int32_t s_lsock = -1, s_lsTried, s_lsHelloTick, s_lsHelloRc, s_lsSock, s_lsPk;
static void ldp_sock_poll(void)
{
	const DuoBlock* b = blk();
	if (!s_lsTried) {
		s_lsTried = 1;
		if (b->magic != DUO_MAGIC || !b->net_socket || !b->net_sendto || !b->net_recvfrom) return;
		s_lsSock = ((int (*)(const char*, int, int, int))b->net_socket)("ldp_fwd", 2, 2, 0);
		if (s_lsSock >= 0) s_lsock = s_lsSock;
	}
	if (s_lsock < 0) return;
	if (--s_lsHelloTick <= 0) {
		s_lsHelloTick = 120; /* ~1 s of pad reads */
		uint8_t to[16] __attribute__((aligned(8))) = {16, 2, 0x24, 0x54, 127, 0, 0, 1};
		s_lsHelloRc = ((int (*)(int, const void*, size_t, int, const void*, uint32_t))b->net_sendto)(s_lsock, "LDPH", 4, 0, to, 16);
	}
	uint32_t buf[8];
	uint8_t from[16] __attribute__((aligned(8)));
	for (int k = 0; k < 64; ++k) {
		uint32_t fl = 16;
		int n = ((int (*)(int, void*, size_t, int, void*, uint32_t*))b->net_recvfrom)(s_lsock, buf, sizeof buf, 0x80 /* DONTWAIT */, from, &fl);
		if (n < 24) break;
		ldp_take(buf);
		s_lsPk++;
	}
}
/* M12g: the network player 2 exists once player-2 packets have come in */
static int ldp_is_p2(void) { return g_ldpOn && s_ld[1].count; }
/* M12k: pad.c: player 1's network state while it plays Lucia: -1 never seen, 0 stale, 1 filled in */
int duo_ldp_p1(uint32_t* w)
{
	if (!g_ldpOn || !s_ld[0].count) return -1;
	if (!ldp_fresh_k(0)) return 0;
	w[0] = s_ld[0].btn;
	w[1] = s_ld[0].sticks;
	w[2] = (w[2] & 0xffff0000u) | s_ld[0].trig;
	return 1;
}
static int ctl_mode(void) { return g_ctlSwap && g_ldpOn && s_ld[0].count; } /* the network pad plays Lucia */
/* M12k: the controller of the real player (whoever plays the game's player right now) */
static int real_idx(void)
{
	if (s_swapped && s_p2orig >= 0) return s_p2orig;
	for (int k = 0; k < 4; ++k)
		if (k != s_p2 && s_uh[k] >= 0 && s_uh[k] == (ctl_mode() && s_uh[2] == LDP_VH1 ? LDP_VH1 : g_handle0)) return k;
	return s_p2 == 0 ? 1 : 0;
}
int duo_ldp_p2(uint32_t* w) /* pad.c: player 2's network state, if fresh */
{
	if (!ldp_fresh_k(1)) return 0;
	w[0] = s_ld[1].btn;
	w[1] = s_ld[1].sticks;
	w[2] = (w[2] & 0xffff0000u) | s_ld[1].trig;
	return 1;
}
/* called from the game's pad callback for every pad read: take the newest packets, then merge player 1's into her pad */
static uint32_t s_ldpBlkSeq;
void duo_ldp(int src, uint32_t* pad)
{
	if (!g_ldpOn) return;
	ldp_sock_poll();
	volatile const uint32_t* V = (volatile const uint32_t*)LDP_BLOCK; /* the slower ps5debug path */
	if (V[0] == 0x3150444cu && V[1] != s_ldpBlkSeq) {
		uint32_t L[6] = {V[0], V[1], V[2], V[3], V[4], V[5]};
		s_ldpBlkSeq = L[1];
		ldp_take(L);
	}
	if (src == g_handle0 || src == LDP_VH) /* age counts game frames of the first pad's reads (swapped: src is LDP_VH) */
		for (int k = 0; k < 2; ++k) if (s_ld[k].age < 1000000) s_ld[k].age++;
	if (!pad || src != g_handle0 || !ldp_fresh_k(0) || ctl_mode()) return;
	ldp_merge(pad);
	s_ldpGood = 1;
}
static void ldp_report(int frame)
{
	static int32_t lastOn = 1;
	if (g_ldpOn != lastOn) {
		lastOn = g_ldpOn;
		say(g_ldpOn ? (s_ldpCount ? "Player 1 network controller: ON (receiving)" : "Player 1 network controller: ON (no packets yet)")
		            : "Player 1 network controller: OFF (Chiaki input)");
	}
	if (!g_ldpOn || frame - s_ldpLastUs < 150) return;
	s_ldpLastUs = frame;
	if (s_ldpCount && s_ldpSeen != 1) {
		s_ldpSeen = 1;
		char* q = s_line;
		q = put_s(q, "ldp: player 1 controller over the network from ");
		q = put_d(q, (int)(s_ldpFrom & 0xff)); q = put_s(q, "."); q = put_d(q, (int)(s_ldpFrom >> 8 & 0xff)); q = put_s(q, ".");
		q = put_d(q, (int)(s_ldpFrom >> 16 & 0xff)); q = put_s(q, "."); put_d(q, (int)(s_ldpFrom >> 24));
		logline(s_line);
		say(s_ld[1].count && !s_ld[0].count ? "Network controller connected (player 2)" : "Network controller connected");
	}
	static int32_t lastCount;
	if (s_ldpSeen == 1) {
		char* q = s_line;
		q = put_s(q, "ldp: "); q = put_d(q, s_ldpCount - lastCount); q = put_s(q, " packets in 5 s ("); q = put_d(q, s_lsPk);
		q = put_s(q, " direct), in use "); q = put_d(q, s_ldpGood); q = put_s(q, ", game socket "); q = put_d(q, s_lsSock);
		q = put_s(q, " hello rc "); put_x(q, (uint32_t)s_lsHelloRc);
		s_lsPk = 0;
		logline(s_line);
		lastCount = s_ldpCount;
		s_ldpGood = 0;
	}
}

static int read_user(int i, uint32_t* w0)
{
	for (unsigned k = 0; k < sizeof s_buf; ++k) s_buf[k] = 0;
	uint32_t* w = (uint32_t*)s_buf;
	if (s_uh[i] == LDP_VH) { /* M12g: the network player 2: its state, neutral when stale */
		w[1] = 0x80808080u;
		if (!duo_ldp_p2(w)) { w[0] = 0; w[1] = 0x80808080u; w[2] = 0; }
	} else if (s_uh[i] == LDP_VH1) { /* M12k: the network player 1 */
		w[1] = 0x80808080u;
		if (duo_ldp_p1(w) != 1) { w[0] = 0; w[1] = 0x80808080u; w[2] = 0; }
	} else {
		int r = ((int (*)(int, void*))blk()->pad_read_state)(s_uh[i], s_buf);
		if (r) return r;
		if (s_uh[i] == g_handle0 && ldp_fresh_k(0) && !ctl_mode()) ldp_merge(w); /* M12e */
	}
	if (w0) *w0 = w[0];
	s_w1[i] = w[1];
	s_w2[i] = w[2];
	if (!(s_uok & (1u << i))) {
		s_ubase[i][0] = w[0];
		s_ubase[i][1] = w[1];
		s_uok |= 1u << i;
	} else if (w[0] != s_ubase[i][0] || w[1] != s_ubase[i][1])
		s_uchanged |= 1u << i;
	return 0;
}

static NativeVector3 coords(const uint64_t* e)
{
	uint64_t a[3] = {e[0], e[1], 1};
	return nat_vec3(NATIVE_GET_ENTITY_COORDS, a, 3);
}

static int ped_alive_handle(void) { return (s_ped[0] | s_ped[1]) != 0; }

static int ped_exists(void)
{
	uint64_t copy[2] = {s_ped[0], s_ped[1]};
	return (copy[0] | copy[1]) && ((uintptr_t (*)(void*))GAME_ENTITY_FROM_HANDLE)(copy) != 0;
}

static void log_positions(int frame)
{
	if (!ped_exists()) { logline("p2 ped handle no longer resolves (gone?)"); return; }
	NativeResult pr = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	uint64_t pl[2] = {pr.slot[0], pr.slot[1]};
	NativeVector3 a = coords(pl), c = coords(s_ped);
	float dx = a.x - c.x, dy = a.y - c.y, dz = a.z - c.z, d = dx * dx + dy * dy + dz * dz;
	__asm__("sqrtss %1, %0" : "=x"(d) : "x"(d));
	char* p = s_line;
	p = put_s(p, "p2 t=");
	p = put_d(p, (frame - s_spawnFrame));
	p = put_s(p, "f pos ");
	p = put_f(p, c.x); p = put_s(p, ","); p = put_f(p, c.y); p = put_s(p, ","); p = put_f(p, c.z);
	p = put_s(p, " dist to p1 ");
	p = put_f(p, d);
	put_s(p, " m");
	logline(s_line);
}

static void ped_show(int on)
{
	/* M2c: SET_ENTITY_VISIBLE behaved unpredictably (no effect on hide, vanished later around a
	 * bring-back), so it is not used; hiding = sink 50 m + freeze + no collision. */
	nat_call(N_SET_ENTITY_COLLISION, (uint64_t[]){s_ped[0], s_ped[1], (uint64_t)on, 0}, 4);
	nat_call(N_FREEZE_ENTITY_POSITION, (uint64_t[]){s_ped[0], s_ped[1], (uint64_t)!on}, 3);
}

static void ped_place(float x, float y, float z, uint32_t heading_bits)
{
	uint32_t args[16] = {0};
	*(uint64_t*)&args[0] = s_ped[0];
	*(uint64_t*)&args[2] = s_ped[1];
	*(float*)&args[4] = x;
	*(float*)&args[5] = y;
	*(float*)&args[6] = z;
	args[7] = heading_bits;
	nat_call(GAME_ENTITY_SET_POSITION, (uint64_t*)args, 8);
}

/* hide: 50 m straight down from where he stands (the position native works, visibility does not) */
static void ped_sink(void)
{
	NativeVector3 c = coords(s_ped);
	s_pin[0] = c.x; s_pin[1] = c.y; s_pin[2] = c.z - 50.0f;
	ped_place(s_pin[0], s_pin[1], s_pin[2], 0);
}

/* put P2 3 m in front of player 1 (camera direction), facing the same way; same call as tp_finish */
static void ped_bring(void)
{
	NativeResult pr = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	uint64_t pl[2] = {pr.slot[0], pr.slot[1]};
	NativeVector3 a = coords(pl);
	float dx = 0.0f, dy = 1.0f;
	uintptr_t camera = *(uintptr_t*)(uintptr_t)GAME_LOCAL_PED_POINTER;
	if (camera) {
		float* forward = (float*)(camera + 0x50);
		float length = forward[0] * forward[0] + forward[1] * forward[1];
		__asm__("sqrtss %1, %0" : "=x"(length) : "x"(length));
		if (length >= 0.01f) { dx = forward[0] / length; dy = forward[1] / length; }
	}
	NativeResult hr = nat_result(N_GET_ENTITY_HEADING, (uint64_t[]){pl[0], pl[1]}, 2);
	ped_place(a.x + dx * 3.0f, a.y + dy * 3.0f, a.z, (uint32_t)hr.slot[0]);
}

/* atan2 in degrees, ~0.3 deg max error, no libm */
static float atan2_deg(float y, float x)
{
	float ax = x < 0 ? -x : x, ay = y < 0 ? -y : y;
	if (ax < 1e-6f && ay < 1e-6f) return 0.0f;
	float a = ax < ay ? ax / ay : ay / ax, s2 = a * a;
	float r = ((-0.0464964749f * s2 + 0.15931422f) * s2 - 0.327622764f) * s2 * a + a;
	if (ay > ax) r = 1.57079637f - r;
	if (x < 0) r = 3.14159274f - r;
	if (y < 0) r = -r;
	return r * 57.2957795f;
}

__attribute__((unused)) static void ped_velocity(float vx, float vy, float vz)
{
	uint32_t args[16] = {0};
	*(uint64_t*)&args[0] = s_ped[0];
	*(uint64_t*)&args[2] = s_ped[1];
	*(float*)&args[4] = vx;
	*(float*)&args[5] = vy;
	*(float*)&args[6] = vz;
	nat_call(N_SET_ENTITY_VELOCITY, (uint64_t*)args, 4);
}

static void ped_heading(float deg)
{
	uint32_t args[16] = {0};
	*(uint64_t*)&args[0] = s_ped[0];
	*(uint64_t*)&args[2] = s_ped[1];
	*(float*)&args[4] = deg;
	nat_call(N_SET_ENTITY_HEADING, (uint64_t*)args, 3);
}

__attribute__((unused)) static void ped_rotation(float yaw)
{
	uint32_t args[16] = {0};
	*(uint64_t*)&args[0] = s_ped[0];
	*(uint64_t*)&args[2] = s_ped[1];
	*(float*)&args[6] = yaw; /* rot = (0, 0, yaw) packed like the position Vector3 */
	args[7] = 2;             /* order (any order gives the same pure yaw) */
	nat_call(N_SET_ENTITY_ROTATION, (uint64_t*)args, 5);
}

/* M3b probe: candidate movement-task natives (unnamed; found by reading the handlers: each builds a
 * task and hands it to the shared give-task function 0x34584d0). Mode 0 = M3a2 teleport glide.
 * Slot layout after ped (2 slots) + target Vector3 (2 slots): see kMove[].kind. */
enum { MV_NAV = 1, MV_SLIDE, MV_FAM7, MV_FAM6, MV_HDGTIME, MV_FACE };
typedef struct MoveCand { uint32_t handler; uint8_t kind; const char* label; } MoveCand;
static const MoveCand kMove[8] = {
	{0, 0, "Move mode 0: glide (teleport steps)"},
	{0x7132350u, MV_NAV, "Move mode 1: task 5D642A68 (navmesh-like)"},
	{0x712f1f0u, MV_SLIDE, "Move mode 2: walk/run task (E2890029)"},
	{0x713ee10u, MV_FAM7, "Move mode 3: task 9991D4F1"},
	{0x7148000u, MV_FAM6, "Move mode 4: task 818FD74C"},
	{0x7146d60u, MV_FAM7, "Move mode 5: task C094893C"},
	{0x7145220u, MV_HDGTIME, "Move mode 6: task 42067764 (heading+time)"},
	{0x71339d0u, MV_FACE, "Move mode 7: task F53C7A8E (turn-to-face?)"},
};
static int32_t s_lastTask;
static float s_taskHd, s_taskSpd;
static int32_t s_stopAgain;
/* M4 vehicles */
static uint64_t s_veh[2];
static int32_t s_inVeh, s_entering, s_enterFrame, s_lastVehCheck, s_seat, s_warped, s_leaving, s_walkRound;
static float s_walkTo[3];
/* M5a arcade driving */
static float s_vf, s_vhd;
/* M5b classic on-foot: hold Cross = run, tap Cross repeatedly = sprint */
static int32_t s_lastCrossTap, s_sprintUntil;
static int32_t s_driving, s_lastDriveTick, s_lastDriveLog;
/* M4: spawn / bring back / hide comes from the OpenLeonida menu (Player page, action 31) */
volatile int32_t g_duoReq;

static uint32_t fbits(float f) { union { float f; uint32_t u; } u = {f}; return u.u; }

static void move_task(int mode, float tx, float ty, float tz, float speed, float hd)
{
	const MoveCand* c = &kMove[mode];
	uint64_t a[12] = {0};
	a[0] = s_ped[0];
	a[1] = s_ped[1];
	a[2] = (uint64_t)fbits(tx) | (uint64_t)fbits(ty) << 32;
	a[3] = fbits(tz);
	int n = 4;
	switch (c->kind) {
	case MV_NAV: /* speed f, timeout i, range f, bool, flags i, heading f */
		a[4] = fbits(speed); a[5] = (uint32_t)-1; a[6] = fbits(0.5f); a[7] = 0; a[8] = 0; a[9] = fbits(hd); n = 10; break;
	case MV_SLIDE: /* E2890029: move blend ratio f (clamped 0..3; >=1 walk, >=1.5 run, >=2 sprint),
	                * then a float stored in the task (radius?) */
		a[4] = fbits(speed); a[5] = fbits(0.5f); n = 6; break;
	case MV_FAM7: /* f, i -1, i, i, i, i */
		a[4] = fbits(speed); a[5] = (uint32_t)-1; n = 10; break;
	case MV_FAM6:
		a[4] = fbits(speed); a[5] = (uint32_t)-1; n = 9; break;
	case MV_HDGTIME: /* heading f (wrapped 0..360), f, time ms (-1 or >0) */
		a[4] = fbits(hd); a[5] = fbits(speed); a[6] = (uint32_t)-1; n = 7; break;
	case MV_FACE: /* int (duration?) */
		a[4] = 1000; n = 5; break;
	}
	nat_call(c->handler, a, n);
}

/* M3a: P2's left stick drives the ped, relative to player 1's facing. Walk ~2 m/s at full stick,
 * R2 held = run ~6 m/s. No movement task is known yet, so he slides (velocity), no walk animation. */
static int32_t s_cam, s_camUnits; /* defined with the shared camera below */
static void sincos_deg(float deg, float* sn, float* cs);
static void drive(int frame)
{
	int lx = (int)(s_w1[s_p2] & 0xff) - 128, ly = (int)((s_w1[s_p2] >> 8) & 0xff) - 128;
	int r2 = (int)((s_w2[s_p2] >> 8) & 0xff);
	int run = (s_prev[s_p2] & BTN_CROSS) != 0, sprint = frame < s_sprintUntil; /* classic: Cross = run */
	float sx = (float)lx / 127.0f, sy = (float)-ly / 127.0f; /* up = +sy */
	float mag2 = sx * sx + sy * sy;
	int df = frame - s_lastStep;
	s_lastStep = frame;
	if (df < 1 || df > 4) df = 1;
	if (mag2 < 0.0625f) { /* dead zone 0.25 */
		/* M3a3: keep the last facing while standing (the ped's idle AI may turn him) */
		if (s_moving && s_faceMode) {
			/* M3c: CLEAR_PED_TASKS_IMMEDIATELY is ignored (he walked on to the last target), so give him
			 * the walk task to the spot he stands on; repeated once a few frames later */
			NativeVector3 h = coords(s_ped);
			move_task(s_faceMode, h.x, h.y, h.z, 0.0f, s_hd); /* M3d: speed 0 = still (speed 1 made him circle the spot) */
			s_stopAgain = frame + 6;
			s_lastTask = 0;
		} else if (s_stopAgain && frame >= s_stopAgain) {
			s_stopAgain = 0;
			if (s_faceMode) {
				NativeVector3 h = coords(s_ped);
				move_task(s_faceMode, h.x, h.y, h.z, 0.0f, s_hd); /* M3d: speed 0 = still (speed 1 made him circle the spot) */
			}
		}
		if (s_moving) {
			s_moving = 0;
			log_positions(frame);
			logline("p2 drive: stop");
		}
		return;
	}
	if (mag2 > 1.0f) { float m = mag2; __asm__("sqrtss %1, %0" : "=x"(m) : "x"(m)); sx /= m; sy /= m; }
	float fx = 0.0f, fy = 1.0f;
	/* M9g: "forward" was player 1's facing (local ped +0x50), not the camera: with her facing the camera his stick
	 * came out inverted. Now the camera on screen (final rendered, shared or the game's) */
	{
		NativeVector3 cr = nat_vec3(N_CAM_FINAL_ROT, (uint64_t[]){2}, 1);
		float yaw = s_camUnits == 1 ? cr.z : cr.z * 57.2957795f, sn, cs;
		if (!s_camUnits) {
			uintptr_t camera = *(uintptr_t*)(uintptr_t)GAME_LOCAL_PED_POINTER;
			float* forward = camera ? (float*)(camera + 0x50) : 0;
			float length = forward ? forward[0] * forward[0] + forward[1] * forward[1] : 0.0f;
			__asm__("sqrtss %1, %0" : "=x"(length) : "x"(length));
			if (length >= 0.01f) { fx = forward[0] / length; fy = forward[1] / length; }
		} else {
			sincos_deg(yaw, &sn, &cs);
			fx = -sn;
			fy = cs;
		}
	}
	/* right of forward (x,y) is (y,-x) */
	float dx = sx * fy + sy * fx, dy = -sx * fx + sy * fy;
	float speed = sprint ? 8.0f : run ? 6.0f : 2.0f;
	/* M3a2: SET_ENTITY_VELOCITY is ignored for a grounded ped (M3a log), so step him with the
	 * position native, which works. ~30 script frames per second (estimated from the M2d fall). */
	float step = speed * (float)df / 30.0f;
	NativeVector3 c = coords(s_ped);
	float hd = atan2_deg(-dx, dy); /* heading 0 = +y, counter-clockwise */
	if (hd < 0) hd += 360.0f;
	union { float f; uint32_t u; } hb = {hd};
	if (s_faceMode) {
		/* M3b: walk task toward 3 m (walk) / 6 m (run) ahead; re-issued every ~1/3 s, on a turn > 15 deg or a speed change */
		float dh = hd - s_taskHd;
		if (dh < 0) dh = -dh;
		if (dh > 180.0f) dh = 360.0f - dh;
		float ts = sprint ? 3.0f : run ? 2.0f : 1.0f; /* move blend ratio: walk / run / sprint */
		s_stopAgain = 0;
		if (!s_moving || frame - s_lastTask >= 10 || dh > 15.0f || ts != s_taskSpd) {
			float ahead = ts > 1.5f ? 6.0f : 3.0f;
			move_task(s_faceMode, c.x + dx * ahead, c.y + dy * ahead, c.z, ts, hd);
			s_taskSpd = ts;
			s_lastTask = frame;
			s_taskHd = hd;
			if (frame - s_lastDrive < 30 && ts == s_taskSpd && s_moving) goto skiplog;
			s_lastDrive = frame;
			char* q = s_line;
			q = put_s(q, "p2 task mode "); q = put_d(q, s_faceMode);
			q = put_s(q, " -> "); q = put_f(q, c.x + dx * ahead); q = put_s(q, ","); q = put_f(q, c.y + dy * ahead);
			q = put_s(q, " spd "); q = put_f(q, ts); q = put_s(q, " hd "); put_f(q, hd);
			logline(s_line);
		skiplog:;
		}
		s_moving = 1;
		return;
	}
	ped_place(c.x + dx * step, c.y + dy * step, c.z, hb.u);
	/* M3a3: the teleport's heading argument is ignored (M3a2 test: he always faced one way) */
	ped_heading(hd);
	s_hd = hd;
	s_hasHd = 1;
	if (!s_moving || frame - s_lastDrive >= 60) {
		s_lastDrive = frame;
		char* p = s_line;
		p = put_s(p, "p2 drive: stick "); p = put_d(p, lx); p = put_s(p, ","); p = put_d(p, ly);
		p = put_s(p, " r2 "); p = put_d(p, r2);
		p = put_s(p, " v "); p = put_f(p, dx * speed); p = put_s(p, ","); p = put_f(p, dy * speed);
		p = put_s(p, " z "); p = put_f(p, c.z);
		p = put_s(p, " hd "); p = put_f(p, hd);
		p = put_s(p, " fm "); put_d(p, s_faceMode);
		logline(s_line);
	}
	s_moving = 1;
}

static int ent_nonzero(const uint64_t* e) { return (e[0] | e[1]) != 0; }

static NativeResult veh_of(uint64_t e0, uint64_t e1, int include_last)
{
	return nat_result(NATIVE_GET_VEHICLE_PED_IS_IN, (uint64_t[]){e0, e1, (uint64_t)include_last}, 3);
}

static void veh_velocity(float vx, float vy, float vz)
{
	uint32_t args[16] = {0};
	*(uint64_t*)&args[0] = s_veh[0];
	*(uint64_t*)&args[2] = s_veh[1];
	*(float*)&args[4] = vx;
	*(float*)&args[5] = vy;
	*(float*)&args[6] = vz;
	nat_call(N_SET_ENTITY_VELOCITY, (uint64_t*)args, 4);
}

static void veh_heading(float deg)
{
	uint32_t args[16] = {0};
	*(uint64_t*)&args[0] = s_veh[0];
	*(uint64_t*)&args[2] = s_veh[1];
	*(float*)&args[4] = deg;
	nat_call(N_SET_ENTITY_HEADING, (uint64_t*)args, 3);
}

/* M5a: arcade driving from player 2's pad while Jason is the driver: R2 gas, L2 brake/reverse,
 * left stick X steers. Sets the car's velocity along its heading and turns the heading each frame.
 * First test of whether the car accepts velocity (the ped on foot did not). */
__attribute__((unused)) static void veh_drive(int frame)
{
	int df = frame - s_lastDriveTick;
	s_lastDriveTick = frame;
	if (df < 1 || df > 4) df = 1;
	float dt = (float)df / 30.0f;
	int lx = (int)(s_w1[s_p2] & 0xff) - 128;
	float gas = (float)((s_w2[s_p2] >> 8) & 0xff) / 255.0f, brake = (float)(s_w2[s_p2] & 0xff) / 255.0f;
	float steer = (lx > 16 || lx < -16) ? (float)lx / 127.0f : 0.0f;
	int hand = (s_prev[s_p2] & BTN_CROSS) != 0; /* classic vehicles: Cross = handbrake */
	if (!s_driving) {
		if (gas < 0.05f && brake < 0.05f) return; /* leave the car alone until player 2 touches a trigger */
		NativeResult hr = nat_result(N_GET_ENTITY_HEADING, (uint64_t[]){s_veh[0], s_veh[1]}, 2);
		union { uint32_t u; float f; } h = {(uint32_t)hr.slot[0]};
		s_vhd = h.f;
		s_vf = 0.0f;
		s_driving = 1;
		logline("p2 car: driving");
	}
	/* speed: gas up to 35 m/s, brake hard, then reverse up to 8 m/s; coast drag */
	if (gas > 0.05f) s_vf += gas * 9.0f * dt;
	if (brake > 0.05f) s_vf -= brake * (s_vf > 0.5f ? 18.0f : 6.0f) * dt;
	if (gas <= 0.05f && brake <= 0.05f) s_vf *= 1.0f - 0.6f * dt;
	if (hand) s_vf *= 1.0f - 2.5f * dt;
	if (s_vf > 35.0f) s_vf = 35.0f;
	if (s_vf < -8.0f) s_vf = -8.0f;
	/* steer: up to 70 deg/s, scaled by speed (none when stopped), reversed when backing up */
	float sf = s_vf / 8.0f;
	if (sf > 1.0f) sf = 1.0f;
	if (sf < -1.0f) sf = -1.0f;
	s_vhd -= steer * (hand ? 95.0f : 70.0f) * sf * dt;
	if (s_vhd < 0.0f) s_vhd += 360.0f;
	if (s_vhd >= 360.0f) s_vhd -= 360.0f;
	float r = s_vhd * 0.0174532925f, fx, fy;
	/* heading 0 = +y, counter-clockwise: forward = (-sin h, cos h); sin/cos via short series */
	{
		float a = r > 3.14159265f ? r - 6.2831853f : r, a2 = a * a;
		float sn = a * (1.0f - a2 / 6.0f * (1.0f - a2 / 20.0f * (1.0f - a2 / 42.0f * (1.0f - a2 / 72.0f))));
		float cs = 1.0f - a2 / 2.0f * (1.0f - a2 / 12.0f * (1.0f - a2 / 30.0f * (1.0f - a2 / 56.0f * (1.0f - a2 / 90.0f))));
		fx = -sn;
		fy = cs;
	}
	NativeVector3 v = nat_vec3(N_GET_ENTITY_SPEED_VECTOR, (uint64_t[]){s_veh[0], s_veh[1], 0}, 3);
	veh_heading(s_vhd);
	veh_velocity(fx * s_vf, fy * s_vf, v.z);
	if (s_vf > -0.3f && s_vf < 0.3f && gas <= 0.05f && brake <= 0.05f) { s_driving = 0; logline("p2 car: stopped"); }
	if (frame - s_lastDriveLog >= 60) {
		s_lastDriveLog = frame;
		char* p = s_line;
		p = put_s(p, "p2 car: gas "); p = put_f(p, gas); p = put_s(p, " brk "); p = put_f(p, brake);
		p = put_s(p, " st "); p = put_f(p, steer); p = put_s(p, " vf "); p = put_f(p, s_vf);
		p = put_s(p, " real "); p = put_f(p, v.x); p = put_s(p, ","); p = put_f(p, v.y);
		p = put_s(p, " hd "); put_f(p, s_vhd);
		logline(s_line);
	}
}

/* M5e: drive-to-point. The walk task (E2890029) drives the car when the ped is at the wheel (M4d: he
 * drove off alone), so while Jason drives, re-aim it 30 m ahead of the car, turned by the stick.
 * R2 = go (half/full press = two speeds), L2 / Cross / no gas = stop task. No reverse. */
static int32_t s_dmoving, s_dLastTask, s_dStopAgain, s_dLastLog;
static float s_dSteer, s_dSpd;
__attribute__((unused)) static void veh_task_drive(int frame)
{
	int lx = (int)(s_w1[s_p2] & 0xff) - 128;
	float gas = (float)((s_w2[s_p2] >> 8) & 0xff) / 255.0f;
	int l2d = (s_prev[s_p2] & 0x100u) != 0;
	/* M5h: the R2 button bit flickered on a partial press (M5g log), so use the analog value with hysteresis */
	int r2d = s_dmoving ? gas > 0.15f : gas > 0.35f;
	int hand = (s_prev[s_p2] & BTN_CROSS) != 0;
	float steer = (lx > 20 || lx < -20) ? (float)lx / 127.0f : 0.0f;
	NativeVector3 c = coords(s_veh);
	(void)l2d;
	/* M5g: R2 alone drives (M5f: L2 was often held with R2 and blocked it); Cross or releasing R2 stops.
	 * The speed-0 task did not hold the car (the AI drove on 25-150 m), but right after the seat warp
	 * the car sat still, so stopping re-seats him, which should clear the drive task. */
	if (!r2d || hand) {
		if (s_dmoving) {
			move_task(2, c.x, c.y, c.z, 0.0f, 0.0f);
			s_dmoving = 0;
			s_dStopAgain = frame + 4;
			logline("p2 car: stop (re-seat)");
		} else if (s_dStopAgain && frame >= s_dStopAgain) {
			s_dStopAgain = 0;
			nat_call(N_SET_PED_INTO_VEHICLE, (uint64_t[]){s_ped[0], s_ped[1], s_veh[0], s_veh[1], (uint64_t)(int64_t)-1}, 5);
		}
		return;
	}
	float spd = gas > 0.8f ? 3.0f : 2.0f;
	float ds = steer - s_dSteer;
	if (ds < 0) ds = -ds;
	/* M5f: re-issue less often (each re-issue may restart the route; M5e car stood still) */
	if (s_dmoving && frame - s_dLastTask < 45 && ds < 0.3f && spd == s_dSpd) return;
	/* M5f: M5e's GET_ENTITY_HEADING on the car stayed ~1.5 deg while it moved along -x, so take the
	 * car's direction from its forward vector instead */
	NativeVector3 fw = nat_vec3(N_GET_ENTITY_FORWARD_VECTOR, (uint64_t[]){s_veh[0], s_veh[1], 0}, 3);
	float fl = fw.x * fw.x + fw.y * fw.y;
	__asm__("sqrtss %1, %0" : "=x"(fl) : "x"(fl));
	if (fl < 0.05f) { fw.x = 0.0f; fw.y = 1.0f; fl = 1.0f; }
	union { uint32_t u; float f; } h;
	h.f = atan2_deg(-fw.x / fl, fw.y / fl);
	if (h.f < 0.0f) h.f += 360.0f;
	float hd = h.f - steer * 55.0f; /* stick right = clockwise = lower heading */
	if (hd < 0.0f) hd += 360.0f;
	if (hd >= 360.0f) hd -= 360.0f;
	float r = hd * 0.0174532925f, a = r > 3.14159265f ? r - 6.2831853f : r, a2 = a * a;
	float sn = a * (1.0f - a2 / 6.0f * (1.0f - a2 / 20.0f * (1.0f - a2 / 42.0f * (1.0f - a2 / 72.0f))));
	float cs = 1.0f - a2 / 2.0f * (1.0f - a2 / 12.0f * (1.0f - a2 / 30.0f * (1.0f - a2 / 56.0f * (1.0f - a2 / 90.0f))));
	float tx = c.x - sn * 40.0f, ty = c.y + cs * 40.0f; /* forward = (-sin h, cos h) */
	move_task(2, tx, ty, c.z, spd, hd);
	s_dmoving = 1;
	s_dStopAgain = 0;
	s_dLastTask = frame;
	s_dSteer = steer;
	s_dSpd = spd;
	if (frame - s_dLastLog >= 30) {
		s_dLastLog = frame;
		NativeVector3 v = nat_vec3(N_GET_ENTITY_SPEED_VECTOR, (uint64_t[]){s_veh[0], s_veh[1], 0}, 3);
		char* q = s_line;
		q = put_s(q, "p2 car: go w2 "); q = put_x(q, s_w2[s_p2]); q = put_s(q, " fw "); q = put_f(q, fw.x); q = put_s(q, ","); q = put_f(q, fw.y);
		q = put_s(q, " spd "); q = put_f(q, spd); q = put_s(q, " st "); q = put_f(q, steer);
		q = put_s(q, " car hd "); q = put_f(q, h.f); q = put_s(q, " -> "); q = put_f(q, tx); q = put_s(q, ",");
		q = put_f(q, ty); q = put_s(q, " real v "); q = put_f(q, v.x); q = put_s(q, ","); put_f(q, v.y);
		logline(s_line);
	}
}

/* M6a probe: candidate action tasks (give-task natives with simple argument layouts), fired on Jason
 * one at a time from player 2's pad to find jump / melee / attack. Kind: 0 ped, 1 ped+int 1500,
 * 2 ped+float 1.0, 3 ped+nearest NPC. */
typedef struct { uint32_t handler; uint8_t kind; const char* name; } Probe;
static const Probe kProbe[] = {
	/* M6c: M6b #1 FB1F984E = jump (now on Square); #3-6 no visible effect, #7 B1BB46EC crashed.
	 * Kind 3 ped+NPC, 4 ped+NPC+int 10000, 5 ped+NPC+int 10000+float 5.0 */
	{0x71242b0u, 3, "1787362C"}, {0x711d4d0u, 3, "20A33A96"}, {0x7124e20u, 3, "71D00491"},
	{0x7119ba0u, 4, "C94D0C0D"}, {0x711c5f0u, 4, "D0373A9A"}, {0x71355b0u, 4, "8499F169"}, {0x711bf30u, 4, "F8453B7B"},
	{0x7103750u, 4, "71AFD792"}, {0x7125470u, 3, "D4F74F68"}, {0x7139420u, 3, "30660C97"}, {0x712b2e0u, 4, "7BB997E1"},
	{0x7124ae0u, 5, "590A808D"}, {0x71232e0u, 5, "204C9939"},
};
#define PROBE_N ((int)(sizeof(kProbe) / sizeof(kProbe[0])))
static int32_t s_probe, s_jumpUntil, s_lastAttack = -1000;
extern volatile int32_t g_duoMdl, g_duoPick;

/* nearest ped that is neither player 1 nor Jason, within max_d */
/* M9h: a live human: IS_ENTITY_DEAD alone let bodies (and the dying) through, so the lock-on picked them */
static int npc_alive(const uint64_t* e)
{
	if (nat_call(N_IS_ENTITY_DEAD, (uint64_t[]){e[0], e[1]}, 2) & 0xff) return 0;
	if (nat_call(N_DEAD_OR_DYING, (uint64_t[]){e[0], e[1], 1}, 3) & 0xff) return 0;
	if (nat_call(N_FATALLY_INJURED, (uint64_t[]){e[0], e[1]}, 2) & 0xff) return 0;
	if ((int32_t)nat_call(N_ENTITY_HEALTH, (uint64_t[]){e[0], e[1]}, 2) <= 0) return 0;
	return 1;
}
static int nearest_npc(float px, float py, float pz, float max_d, uint64_t* out, float* out_d)
{
	uintptr_t pool = *(uintptr_t*)GAME_PED_POOL;
	if (!pool || !*(uintptr_t*)(pool + 0x20)) return 0;
	uintptr_t entity = *(uintptr_t*)pool, flags = *(uintptr_t*)(pool + 0x20);
	uint32_t count = *(uint32_t*)(pool + 12), stride = *(uint32_t*)(pool + 8);
	uintptr_t me = *(uintptr_t*)(uintptr_t)GAME_LOCAL_PED_POINTER;
	uint64_t cp[2] = {s_ped[0], s_ped[1]};
	uintptr_t jason = (cp[0] | cp[1]) ? ((uintptr_t (*)(void*))GAME_ENTITY_FROM_HANDLE)(cp) : 0;
	uintptr_t best = 0;
	float best_d = max_d * max_d;
	for (uint32_t i = 0; i < count; ++i, entity += stride) {
		if (~*(uint32_t*)(flags + 4 * i) & 0x1ffff) continue;
		if (entity == me || entity == jason) continue;
		float x = *(float*)(entity + 0x70) + (float)*(int16_t*)(entity + 0x7c) * 32.0f - px;
		float y = *(float*)(entity + 0x74) + (float)*(int16_t*)(entity + 0x7e) * 32.0f - py;
		float z = *(float*)(entity + 0x78) - pz;
		float d = x * x + y * y + z * z;
		if (d < best_d) {
			Entity hh = {{0, 0}};
			((void (*)(uintptr_t, Entity*, int))GAME_HANDLE_FROM_ENTITY)(entity, &hh, 2);
			if (!(hh.slot[0] | hh.slot[1]) || !npc_alive(hh.slot)) continue; /* M7: skip the dead (M9h: and dying) */
			best_d = d;
			best = entity;
		}
	}
	if (!best) return 0;
	Entity h = {{0, 0}};
	((void (*)(uintptr_t, Entity*, int))GAME_HANDLE_FROM_ENTITY)(best, &h, 2);
	out[0] = h.slot[0];
	out[1] = h.slot[1];
	__asm__("sqrtss %1, %0" : "=x"(best_d) : "x"(best_d));
	*out_d = best_d;
	return (h.slot[0] | h.slot[1]) != 0;
}
static int nearest_any_ped(float px, float py, float pz, float max_d, uint64_t* out, float* out_d)
{
	uintptr_t pool = *(uintptr_t*)GAME_PED_POOL;
	if (!pool || !*(uintptr_t*)(pool + 0x20)) return 0;
	uintptr_t entity = *(uintptr_t*)pool, flags = *(uintptr_t*)(pool + 0x20);
	uint32_t count = *(uint32_t*)(pool + 12), stride = *(uint32_t*)(pool + 8);
	uintptr_t me = *(uintptr_t*)(uintptr_t)GAME_LOCAL_PED_POINTER;
	uint64_t cp[2] = {s_ped[0], s_ped[1]};
	uintptr_t jason = (cp[0] | cp[1]) ? ((uintptr_t (*)(void*))GAME_ENTITY_FROM_HANDLE)(cp) : 0;
	uintptr_t best = 0;
	float best_d = max_d * max_d;
	for (uint32_t i = 0; i < count; ++i, entity += stride) {
		if (~*(uint32_t*)(flags + 4 * i) & 0x1ffff) continue;
		if (entity == me || entity == jason) continue;
		float x = *(float*)(entity + 0x70) + (float)*(int16_t*)(entity + 0x7c) * 32.0f - px;
		float y = *(float*)(entity + 0x74) + (float)*(int16_t*)(entity + 0x7e) * 32.0f - py;
		float z = *(float*)(entity + 0x78) - pz;
		float d = x * x + y * y + z * z;
		if (d < best_d) {
			Entity hh = {{0, 0}};
			((void (*)(uintptr_t, Entity*, int))GAME_HANDLE_FROM_ENTITY)(entity, &hh, 2);
			if (!(hh.slot[0] | hh.slot[1])) continue; /* M9g: the dead count (bodies to loot) */
			best_d = d;
			best = entity;
		}
	}
	if (!best) return 0;
	Entity h = {{0, 0}};
	((void (*)(uintptr_t, Entity*, int))GAME_HANDLE_FROM_ENTITY)(best, &h, 2);
	out[0] = h.slot[0];
	out[1] = h.slot[1];
	__asm__("sqrtss %1, %0" : "=x"(best_d) : "x"(best_d));
	*out_d = best_d;
	return (h.slot[0] | h.slot[1]) != 0;
}

__attribute__((unused)) static void probe_say(void)
{
	char* q = s_line;
	q = put_s(q, "Probe "); q = put_d(q, s_probe + 1); q = put_s(q, "/"); q = put_d(q, PROBE_N);
	q = put_s(q, " ("); q = put_s(q, kProbe[s_probe].name); q = put_s(q, kProbe[s_probe].kind >= 3 ? ", needs NPC)" : ")");
	q = put_s(q, ": D-pad left = try");
	say(s_line);
}

__attribute__((unused)) static void probe_fire(void)
{
	const Probe* pr = &kProbe[s_probe];
	uint64_t a[16] = {0};
	a[0] = s_ped[0];
	a[1] = s_ped[1];
	float d = 0.0f;
	if (pr->kind == 1) a[2] = 1500;
	if (pr->kind == 2) { union { float f; uint32_t u; } one = {1.0f}; a[2] = one.u; }
	if (pr->kind >= 4) a[4] = 10000;
	if (pr->kind == 5) { union { float f; uint32_t u; } five = {5.0f}; a[5] = five.u; }
	if (pr->kind >= 3) {
		NativeVector3 c = coords(s_ped);
		if (!nearest_npc(c.x, c.y, c.z, 40.0f, &a[2], &d)) { say("Probe: no NPC within 40 m"); return; }
	}
	nat_call(pr->handler, a, 16);
	s_moving = 0;
	char* q = s_line;
	q = put_s(q, "Probe "); q = put_d(q, s_probe + 1); q = put_s(q, " "); q = put_s(q, pr->name); q = put_s(q, " fired");
	if (pr->kind >= 3) { q = put_s(q, " at NPC "); q = put_f(q, d); q = put_s(q, " m"); }
	say(s_line);
}

/* ---- M7 (recipes from Friendzone's coop.cpp) ---- */
static int same2(const uint64_t* a, const uint64_t* b) { return a[0] == b[0] && a[1] == b[1]; }
static inline uint64_t fslot(float f) { union { float f; uint32_t u; } x = {f}; return x.u; }
static uint64_t vxy(float x, float y) { union { float f[2]; uint64_t u; } v = {{x, y}}; return v.u; }

/* M8g: Jason (a story character) ignores the cheat loadout, but may own weapons from story play: look through every
 * known weapon hash, keep the ones he has, and put a gun in his hand (pistol / revolver first, never melee or
 * throwables). Returns the weapon equipped, 0 if he owns no gun. */
static uint32_t s_ownGun;
static uint32_t equip_owned_gun(void)
{
	uint32_t best = 0, any = 0;
	int owned = 0;
	char* q = s_line;
	q = put_s(q, "p2 owns:");
	for (unsigned i = 0; i < sizeof(kDuoWeapons) / sizeof(kDuoWeapons[0]); ++i) {
		uint32_t w = kDuoWeapons[i];
		if (!(nat_call(N_IS_WEAPON_VALID, (uint64_t[]){w}, 1) & 0xff)) continue;
		if (!(nat_call(N_HAS_PED_GOT_WEAPON, (uint64_t[]){s_ped[0], s_ped[1], w, 0, 0}, 5) & 0xff)) continue;
		uint32_t g = (uint32_t)nat_call(N_GET_WEAPONTYPE_GROUP, (uint64_t[]){w}, 1);
		owned++;
		if (owned <= 8) { q = put_s(q, " "); q = put_x(q, w); }
		if (g == GROUP_MELEE || g == GROUP_THROWN || g == GROUP_UNARMED || w == WEAPON_UNARMED_VI) continue;
		if (!any) any = w;
		if (!best && (g == GROUP_PISTOL || g == GROUP_REVOLVER)) best = w;
	}
	if (!best) best = any;
	q = put_s(q, " ("); q = put_d(q, owned); put_s(q, " owned)");
	logline(s_line);
	if (best) nat_call(N_SET_CURRENT_PED_WEAPON, (uint64_t[]){s_ped[0], s_ped[1], best, 1, 0, 0, 0, 0}, 8);
	s_ownGun = best;
	return best;
}

static void inv_give(uint32_t item, int frame); /* M9a */
static int32_t s_giveCheck;
static void give_loadout(void)
{
	/* the collection is ignored for story characters (Friendzone weapons.cpp); ordinary peds from the model pick
	 * get it. Then put the K17 in his hand if he has one. */
	nat_call(N_GIVE_ITEM, (uint64_t[]){s_ped[0], s_ped[1], LOADOUT_BASIC, LOADOUT_TAG}, 4);
	if (!equip_owned_gun() && !s_giveCheck) inv_give(WEAPON_PISTOL_K17, s_now); /* M8g; M9a: none owned = real give */
}

/* M7c: on his side: player 1's relationship group, no ambient reactions (a model-picked ped attacked Lucia and
 * fought the pad), keep our tasks, drop whatever he was doing */
static void p2_calm(void)
{
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	uint32_t grp = (uint32_t)nat_call(N_GET_REL_GROUP, (uint64_t[]){me.slot[0], me.slot[1]}, 2);
	if (grp) nat_call(N_SET_REL_GROUP, (uint64_t[]){s_ped[0], s_ped[1], grp}, 3);
	nat_call(N_BLOCK_EVENTS, (uint64_t[]){s_ped[0], s_ped[1], 1}, 3);
	nat_call(N_KEEP_TASK, (uint64_t[]){s_ped[0], s_ped[1], 0}, 3); /* M10: was 1: it pinned stray AI tasks (stuck anims) */
	nat_call(N_FLEE_ATTR, (uint64_t[]){s_ped[0], s_ped[1], 0, 0}, 4);
	nat_call(N_SET_COMBAT_ABILITY, (uint64_t[]){s_ped[0], s_ped[1], 2}, 3);  /* M8f: professional */
	nat_call(N_SET_COMBAT_MOVEMENT, (uint64_t[]){s_ped[0], s_ped[1], 1}, 3); /* M8g: defensive = stays on his target, no circling */
	NativeResult cb = nat_result(N_FIRST_CARRIED, (uint64_t[]){s_ped[0], s_ped[1]}, 2);
	if (!ent_nonzero(cb.slot) && !ent_nonzero(veh_of(s_ped[0], s_ped[1], 0).slot))
		nat_call(N_CLEAR_TASKS_NOW, (uint64_t[]){s_ped[0], s_ped[1], 0, 0}, 4); /* M11b: carrying = keep it; M11d: seated = keep his seat */
	char* q = s_line;
	q = put_s(q, "p2 calm: group 0x"); q = put_x(q, grp);
	q = put_s(q, " rel p1->p2 "); q = put_d(q, (int)(uint32_t)nat_call(N_GET_REL_BETWEEN_PEDS, (uint64_t[]){me.slot[0], me.slot[1], s_ped[0], s_ped[1]}, 4));
	q = put_s(q, " p2->p1 "); put_d(q, (int)(uint32_t)nat_call(N_GET_REL_BETWEEN_PEDS, (uint64_t[]){s_ped[0], s_ped[1], me.slot[0], me.slot[1]}, 4));
	logline(s_line);
}

static uint32_t current_weapon(void)
{
	uint64_t out[2] __attribute__((aligned(16))) = {0, 0};
	nat_call(N_GET_CURRENT_PED_WEAPON, (uint64_t[]){s_ped[0], s_ped[1], (uint64_t)(uintptr_t)out, 0, 0}, 5);
	return (uint32_t)out[0];
}

static void mark_update(int who, const uint64_t* target, int locked); /* M9b */
/* R2 held on foot: fists = TASK_COMBAT_PED on the nearest NPC; armed = gun up on the target (aim task with a far
 * goal at speed 0) and real bullets from the gun at a pistol's pace. Released: stand still. */
static uint64_t s_lock[2];
static int32_t s_r2Held, s_lastShot, s_lastAimTask, s_lastLockScan, s_shots, s_giveAgain, s_wpnLog;
static uint32_t s_wpn;
__attribute__((unused)) static void p2_attack(int frame, int r2)
{
	if (!r2) {
		mark_update(1, s_lock, 0); /* M9b */
		if (s_r2Held) {
			s_r2Held = 0;
			s_lock[0] = s_lock[1] = 0;
			nat_call(N_TASK_STAND_STILL, (uint64_t[]){s_ped[0], s_ped[1], (uint64_t)(int64_t)-1}, 3);
			char* q = s_line;
			q = put_s(q, "p2 r2 released, shots "); put_d(q, s_shots);
			logline(s_line);
		}
		return;
	}
	int fresh = !s_r2Held;
	s_r2Held = 1;
	s_moving = 0;
	NativeVector3 c = coords(s_ped);
	if (fresh || frame - s_lastLockScan >= 15 || !ent_nonzero(s_lock) ||
	    (nat_call(N_IS_ENTITY_DEAD, (uint64_t[]){s_lock[0], s_lock[1]}, 2) & 0xff)) {
		float d = 0.0f;
		uint64_t t[2] = {0, 0};
		s_lastLockScan = frame;
		if (!nearest_npc(c.x, c.y, c.z, 40.0f, t, &d)) {
			if (fresh) say("Player 2: no target within 40 m");
			s_lock[0] = s_lock[1] = 0;
			return;
		}
		if (t[0] != s_lock[0] || t[1] != s_lock[1]) {
			s_lock[0] = t[0];
			s_lock[1] = t[1];
			s_lastAimTask = -1000;
			char* q = s_line;
			q = put_s(q, "Player 2: locked on, "); q = put_f(q, d); put_s(q, " m");
			say(s_line);
		}
	}
	if (fresh) { s_wpn = current_weapon(); s_shots = 0; char* q = s_line; q = put_s(q, "p2 weapon 0x"); put_x(q, s_wpn); logline(s_line); }
	if ((!s_wpn || s_wpn == WEAPON_UNARMED || s_wpn == WEAPON_UNARMED_VI) && s_ownGun) { /* M8g: draw his own gun */
		nat_call(N_SET_CURRENT_PED_WEAPON, (uint64_t[]){s_ped[0], s_ped[1], s_ownGun, 1, 0, 0, 0, 0}, 8);
		s_wpn = s_ownGun;
	}
	if (!s_wpn || s_wpn == WEAPON_UNARMED || s_wpn == WEAPON_UNARMED_VI) s_wpn = WEAPON_PISTOL_K17; /* M7c: no gun in hand yet: K17 bullets from his hand */
	NativeVector3 t = coords(s_lock);
	float ax = t.x, ay = t.y, az = t.z + 0.35f;
	float dx = ax - c.x, dy = ay - c.y, n = dx * dx + dy * dy;
	__asm__("sqrtss %1, %0" : "=x"(n) : "x"(n));
	if (n < 0.1f) n = 0.1f;
	dx /= n;
	dy /= n;
	if (frame - s_lastAimTask > 120) {
		float hd = atan2_deg(-dx, dy);
		if (hd < 0) hd += 360.0f;
		ped_heading(hd);
		nat_call(N_TASK_AIM_WALK, (uint64_t[]){s_ped[0], s_ped[1], vxy(c.x + dx * 20.0f, c.y + dy * 20.0f), fslot(c.z),
		                                       vxy(ax, ay), fslot(az), fslot(0.0f), fslot(0.5f), 0, 0, 0, 0, 0}, 13);
		s_lastAimTask = frame;
	}
	if (frame - s_lastShot >= 9 && frame - s_lastAimTask >= 10) { /* ~0.3 s, after the gun is up */
		s_lastShot = frame;
		NativeResult g = nat_result(N_GET_WEAPON_ENTITY, (uint64_t[]){s_ped[0], s_ped[1], 0}, 3);
		float fx = c.x + dx * 0.6f, fy = c.y + dy * 0.6f, fz = c.z + 0.5f;
		if (ent_nonzero(g.slot)) {
			NativeVector3 gp = coords(g.slot);
			float ex = ax - gp.x, ey = ay - gp.y, ez = az - gp.z, l = ex * ex + ey * ey + ez * ez;
			__asm__("sqrtss %1, %0" : "=x"(l) : "x"(l));
			if (l > 0.5f) { fx = gp.x + ex / l * 0.45f; fy = gp.y + ey / l * 0.45f; fz = gp.z + ez / l * 0.45f; }
		}
		nat_call(N_SHOOT_BULLET, (uint64_t[]){vxy(fx, fy), fslot(fz), vxy(ax, ay), fslot(az), 25, 1, s_wpn,
		                                      s_ped[0], s_ped[1], 1, fslot(-1.0f), 0}, 12);
		s_shots++;
	}
	mark_update(1, s_lock, 1); /* M9b */
}

/* M12m: a clear line (map only) between two points */
static int los_clear(float ax, float ay, float az, float bx, float by, float bz, const uint64_t* ignore)
{
	int32_t h = (int32_t)nat_call(N_SHAPE_TEST_LOS_SYNC, (uint64_t[]){vxy(ax, ay), fslot(az), vxy(bx, by), fslot(bz), 1,
	                                                                  ignore[0], ignore[1], 7}, 8);
	uint64_t hit[2] __attribute__((aligned(16))) = {0, 0}, end[2] __attribute__((aligned(16))) = {0, 0};
	uint64_t nrm[2] __attribute__((aligned(16))) = {0, 0}, ent[2] __attribute__((aligned(16))) = {0, 0};
	uint32_t st = (uint32_t)nat_call(N_GET_SHAPE_TEST_RESULT, (uint64_t[]){(uint64_t)(uint32_t)h, (uint64_t)(uintptr_t)hit,
	              (uint64_t)(uintptr_t)end, (uint64_t)(uintptr_t)nrm, (uint64_t)(uintptr_t)ent, 0}, 6);
	return !(st == 2 && (hit[0] & 0xff));
}
/* M12m: the lock-on target: the nearest live NPC was often behind the shooter or behind a wall (missed shots, odd
 * locks). Now: candidates within max_d scored by distance, x1 in front of the facing direction up to x2.2 behind,
 * people fighting either player count as 15 m closer, and the best three are line-tested (map) from the chest. */
static int pick_target(const uint64_t* shooter, float px, float py, float pz, float fx, float fy, float max_d, uint64_t* out)
{
	uintptr_t pool = *(uintptr_t*)GAME_PED_POOL;
	if (!pool || !*(uintptr_t*)(pool + 0x20)) return 0;
	uintptr_t entity = *(uintptr_t*)pool, flags = *(uintptr_t*)(pool + 0x20);
	uint32_t count = *(uint32_t*)(pool + 12), stride = *(uint32_t*)(pool + 8);
	uintptr_t me = *(uintptr_t*)(uintptr_t)GAME_LOCAL_PED_POINTER;
	uint64_t cp[2] = {s_ped[0], s_ped[1]};
	uintptr_t jason = (cp[0] | cp[1]) ? ((uintptr_t (*)(void*))GAME_ENTITY_FROM_HANDLE)(cp) : 0;
	NativeResult pl = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	uint64_t cand[3][2] = {{0, 0}, {0, 0}, {0, 0}};
	float cs[3] = {1e9f, 1e9f, 1e9f}, cz[3] = {0, 0, 0};
	for (uint32_t i = 0; i < count; ++i, entity += stride) {
		if (~*(uint32_t*)(flags + 4 * i) & 0x1ffff) continue;
		if (entity == me || entity == jason) continue;
		float x = *(float*)(entity + 0x70) + (float)*(int16_t*)(entity + 0x7c) * 32.0f - px;
		float y = *(float*)(entity + 0x74) + (float)*(int16_t*)(entity + 0x7e) * 32.0f - py;
		float z = *(float*)(entity + 0x78) - pz;
		float d2 = x * x + y * y + z * z;
		if (d2 > max_d * max_d) continue;
		float d = d2;
		__asm__("sqrtss %1, %0" : "=x"(d) : "x"(d));
		float dot = d > 0.1f ? (x * fx + y * fy) / d : 1.0f;
		float sc = d * (1.6f - 0.6f * dot);
		if (sc >= cs[2]) continue;
		Entity hh = {{0, 0}};
		((void (*)(uintptr_t, Entity*, int))GAME_HANDLE_FROM_ENTITY)(entity, &hh, 2);
		if (!(hh.slot[0] | hh.slot[1]) || !npc_alive(hh.slot)) continue;
		(void)pl; /* M12n: IS_PED_IN_COMBAT removed (unverified, M12m crash suspect) */
		int k = 2;
		while (k > 0 && sc < cs[k - 1]) { cs[k] = cs[k - 1]; cand[k][0] = cand[k - 1][0]; cand[k][1] = cand[k - 1][1]; cz[k] = cz[k - 1]; --k; }
		cs[k] = sc; cand[k][0] = hh.slot[0]; cand[k][1] = hh.slot[1]; cz[k] = z;
	}
	for (int k = 0; k < 3; ++k) {
		if (!(cand[k][0] | cand[k][1])) break;
		NativeVector3 t = coords(cand[k]);
		if (los_clear(px, py, pz + 0.5f, t.x, t.y, t.z + 0.3f, shooter)) { out[0] = cand[k][0]; out[1] = cand[k][1]; return 1; }
	}
	(void)cz;
	return 0; /* nobody in clear view: no lock (shots would only hit the wall) */
}
/* ---- M9b: lock-on markers (drawn by gfx_tick on the game's HUD movie) and player 1's lock-on hip fire ---- */
typedef struct DuoMark { int32_t on, hit; float x, y; } DuoMark;
volatile DuoMark g_duoMark[2]; /* [0] player 1, [1] player 2: screen position 0..1, hit = frames of hitmarker left (<0 = kill) */
static int32_t s_markHp[2];

/* where a world point is on screen, through the camera the game is showing (ours or its own) */
static int world_to_screen(float wx, float wy, float wz, float* sx, float* sy)
{
	NativeVector3 c = nat_vec3(N_CAM_FINAL_COORD, NULL, 0);
	NativeVector3 r = nat_vec3(N_CAM_FINAL_ROT, (uint64_t[]){2}, 1);
	union { uint64_t u; float f; } fv = {nat_call(N_CAM_FINAL_FOV, NULL, 0)};
	float fov = fv.f > 5.0f && fv.f < 150.0f ? fv.f : 50.0f;
	float k = s_camUnits == 1 ? 1.0f : 57.2957795f; /* PS5 reports radians (M8 log) */
	float sy_, cy, sp, cp, st, ct;
	sincos_deg(r.z * k, &sy_, &cy);
	sincos_deg(r.x * k, &sp, &cp);
	sincos_deg(fov * 0.5f, &st, &ct);
	float t = ct > 0.01f ? st / ct : 1.0f;
	float fx = -sy_ * cp, fy = cy * cp, fz = sp;     /* forward */
	float rx = cy, ry = sy_, rz = 0.0f;              /* right */
	float ux = ry * fz - rz * fy, uy = rz * fx - rx * fz, uz = rx * fy - ry * fx; /* up = right x forward */
	float dx = wx - c.x, dy = wy - c.y, dz = wz - c.z;
	float zf = dx * fx + dy * fy + dz * fz;
	if (zf < 0.3f) return 0;
	float x = (dx * rx + dy * ry + dz * rz) / (zf * t * (16.0f / 9.0f));
	float y = (dx * ux + dy * uy + dz * uz) / (zf * t);
	if (x < -1.2f || x > 1.2f || y < -1.2f || y > 1.2f) return 0;
	*sx = 0.5f + x * 0.5f;
	*sy = 0.5f - y * 0.5f;
	return 1;
}

/* marker for one player: dot on the target's chest while locked, hitmarker when its health drops (red on a kill) */
static void mark_update(int who, const uint64_t* target, int locked)
{
	volatile DuoMark* m = &g_duoMark[who];
	if (m->hit > 0) m->hit--;
	else if (m->hit < 0) m->hit++;
	if (!locked || !ent_nonzero(target) || s_cam < 0) { m->on = 0; s_markHp[who] = -1; return; }
	NativeVector3 t = coords(target);
	float sx, sy;
	m->on = world_to_screen(t.x, t.y, t.z + 0.35f, &sx, &sy);
	m->x = sx;
	m->y = sy;
	int32_t hp = (int32_t)(uint32_t)nat_call(N_GET_ENTITY_HEALTH, (uint64_t[]){target[0], target[1]}, 2);
	int dead = (nat_call(N_IS_ENTITY_DEAD, (uint64_t[]){target[0], target[1]}, 2) & 0xff) != 0;
	if (s_markHp[who] >= 0 && hp < s_markHp[who]) m->hit = dead ? -20 : 12;
	s_markHp[who] = hp;
}

/* Player 1 in the shared camera: R2 without L2 (hip fire) = the same lock-on as player 2: the game's own shot is held
 * back (it would aim along the hidden game camera), she raises her gun at the nearest NPC within 40 m and fires at
 * the gun's pace; letting go hands her control back. L2 (aiming in) is untouched: the game's camera takes over. */
static uint64_t s_p1Lock[2];
static int32_t s_p1Held, s_p1Shot, s_p1Task, s_p1Scan;
__attribute__((unused)) static void p1_attack(int frame, int r2, int l2)
{
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	int ok = r2 && !l2 && s_cam >= 0 && ent_nonzero(me.slot) && !ent_nonzero(veh_of(me.slot[0], me.slot[1], 0).slot);
	uint32_t w = 0;
	if (ok) {
		uint64_t out[2] __attribute__((aligned(16))) = {0, 0};
		nat_call(N_GET_CURRENT_PED_WEAPON, (uint64_t[]){me.slot[0], me.slot[1], (uint64_t)(uintptr_t)out, 0, 0}, 5);
		w = (uint32_t)out[0];
		ok = w && w != WEAPON_UNARMED && w != WEAPON_UNARMED_VI;
	}
	if (!ok) {
		if (s_p1Held) {
			s_p1Held = 0;
			s_p1Lock[0] = s_p1Lock[1] = 0;
			nat_call(N_CLEAR_PED_TASKS, (uint64_t[]){me.slot[0], me.slot[1], 0, 0}, 4);
			logline("p1 lock-on fire off");
		}
		mark_update(0, s_p1Lock, 0);
		return;
	}
	nat_call(N_DISABLE_CONTROL, (uint64_t[]){0, INPUT_ATTACK, 1}, 3);
	int fresh = !s_p1Held;
	s_p1Held = 1;
	NativeVector3 c = coords(me.slot);
	if (fresh || frame - s_p1Scan >= 15 || !ent_nonzero(s_p1Lock) ||
	    (nat_call(N_IS_ENTITY_DEAD, (uint64_t[]){s_p1Lock[0], s_p1Lock[1]}, 2) & 0xff)) {
		uint64_t t[2] = {0, 0};
		float d = 0.0f;
		s_p1Scan = frame;
		if (!nearest_npc(c.x, c.y, c.z, 40.0f, t, &d)) { s_p1Lock[0] = s_p1Lock[1] = 0; mark_update(0, s_p1Lock, 0); return; }
		if (!same2(t, s_p1Lock)) { s_p1Lock[0] = t[0]; s_p1Lock[1] = t[1]; s_p1Task = -1000; }
		if (fresh) logline("p1 lock-on fire on");
	}
	NativeVector3 t = coords(s_p1Lock);
	float ax = t.x, ay = t.y, az = t.z + 0.35f, dx = ax - c.x, dy = ay - c.y, n = dx * dx + dy * dy;
	__asm__("sqrtss %1, %0" : "=x"(n) : "x"(n));
	if (n < 0.1f) n = 0.1f;
	dx /= n;
	dy /= n;
	if (frame - s_p1Task > 120) {
		nat_call(N_TASK_AIM_WALK, (uint64_t[]){me.slot[0], me.slot[1], vxy(c.x + dx * 20.0f, c.y + dy * 20.0f), fslot(c.z),
		                                       vxy(ax, ay), fslot(az), fslot(0.0f), fslot(0.5f), 0, 0, 0, 0, 0}, 13);
		s_p1Task = frame;
	}
	if (frame - s_p1Shot >= 9 && frame - s_p1Task >= 10) {
		s_p1Shot = frame;
		NativeResult g = nat_result(N_GET_WEAPON_ENTITY, (uint64_t[]){me.slot[0], me.slot[1], 0}, 3);
		float fx = c.x + dx * 0.6f, fy = c.y + dy * 0.6f, fz = c.z + 0.5f;
		if (ent_nonzero(g.slot)) {
			NativeVector3 gp = coords(g.slot);
			float ex = ax - gp.x, ey = ay - gp.y, ez = az - gp.z, l = ex * ex + ey * ey + ez * ez;
			__asm__("sqrtss %1, %0" : "=x"(l) : "x"(l));
			if (l > 0.5f) { fx = gp.x + ex / l * 0.45f; fy = gp.y + ey / l * 0.45f; fz = gp.z + ez / l * 0.45f; }
		}
		nat_call(N_SHOOT_BULLET, (uint64_t[]){vxy(fx, fy), fslot(fz), vxy(ax, ay), fslot(az), 25, 1, w,
		                                      me.slot[0], me.slot[1], 1, fslot(-1.0f), 0}, 12);
	}
	mark_update(0, s_p1Lock, 1);
}

/* ---- M9d: stash bags (the game's carriables). D-pad left, on either pad:
 *   carrying one, the other player within 2.5 m and empty-handed -> hand it over; otherwise put it down
 *   empty-handed, the other player carrying one within 2.5 m -> take it
 *   player 2, empty-handed -> pick up the nearest bag within 2.5 m (of a bag model seen carried this session)
 * Handing over = the game's own carry task on the receiver (TASK_CARRIABLE, config 0 = the bag's own). ---- */
static uint32_t s_bagModels[8];
static int32_t s_bagN, s_bagScan;
static void bag_learn(const uint64_t* bag)
{
	uint32_t mdl = (uint32_t)nat_call(N_GET_ENTITY_MODEL, (uint64_t[]){bag[0], bag[1]}, 2);
	if (!mdl) return;
	for (int i = 0; i < s_bagN; ++i) if (s_bagModels[i] == mdl) return;
	if (s_bagN < 8) s_bagModels[s_bagN++] = mdl;
	char* q = s_line;
	q = put_s(q, "bag model learned 0x"); put_x(q, mdl);
	logline(s_line);
}
static NativeResult carried(const uint64_t* ped) { return nat_result(N_FIRST_CARRIED, (uint64_t[]){ped[0], ped[1]}, 2); }
/* M9e: the M9d hand-over dropped the bag: the receiver's carry set-up was never loaded. Now: the bag's own carry
 * config (asked of the bag, else of the receiver), requested and waited for (up to 3 s), then the carry task with it */
static uint64_t s_bagPend[2], s_bagTo[2], s_lastBag[2];
static uint32_t s_bagCfg;
static int32_t s_bagAt, s_bagCheck;
static int bag_attach_to(const uint64_t* owner, const uint64_t* bag);
static void bag_give(const uint64_t* from, const uint64_t* to, const uint64_t* bag, const char* msg)
{
	if (from) nat_call(N_DETACH_CARRIABLE, (uint64_t[]){bag[0], bag[1], 1, 0}, 4);
	if (same2(to, s_ped)) { /* M11c: the puppet: straight onto his back */
		s_lastBag[0] = bag[0]; s_lastBag[1] = bag[1];
		if (bag_attach_to(to, bag)) say(msg);
		return;
	}
	uint32_t cfg = (uint32_t)nat_call(N_OPTIMAL_CARRY_CONFIG, (uint64_t[]){bag[0], bag[1], 0}, 3);
	if (!cfg) cfg = (uint32_t)nat_call(N_OPTIMAL_CARRY_CONFIG, (uint64_t[]){to[0], to[1], 0}, 3);
	if (cfg) {
		nat_call(N_REQUEST_CARRY_CONFIG, (uint64_t[]){cfg, bag[0], bag[1]}, 3);
		nat_call(N_REQUEST_CARRY_CONFIG, (uint64_t[]){cfg, to[0], to[1]}, 3);
	}
	s_bagPend[0] = bag[0]; s_bagPend[1] = bag[1];
	s_bagTo[0] = to[0]; s_bagTo[1] = to[1];
	s_lastBag[0] = bag[0]; s_lastBag[1] = bag[1];
	s_bagCfg = cfg;
	s_bagAt = s_now;
	char* q = s_line;
	q = put_s(q, "bag carry config 0x"); put_x(q, cfg);
	logline(s_line);
	say(msg);
}
/* M11c: bags held by attachment (the puppet can't use the game's carry): up to 2 per character, like the game's
 * own limit for the player. Each entry remembers whose back it is on, so they stay right through swaps. */
typedef struct BagAtt { uint64_t bag[2], owner[2]; } BagAtt;
static BagAtt s_att[4];
static void att_clean(void)
{
	for (int i = 0; i < 4; ++i)
		if (ent_nonzero(s_att[i].bag) && !(nat_call(N_DOES_ENTITY_EXIST, (uint64_t[]){s_att[i].bag[0], s_att[i].bag[1]}, 2) & 0xff))
			s_att[i].bag[0] = s_att[i].bag[1] = 0;
}
static int att_count(const uint64_t* owner)
{
	int n = 0;
	for (int i = 0; i < 4; ++i) if (ent_nonzero(s_att[i].bag) && same2(s_att[i].owner, owner)) ++n;
	return n;
}
static int att_has(const uint64_t* bag)
{
	for (int i = 0; i < 4; ++i) if (ent_nonzero(s_att[i].bag) && same2(s_att[i].bag, bag)) return 1;
	return 0;
}
static int bag_attach_to(const uint64_t* owner, const uint64_t* bag)
{
	att_clean();
	int n = att_count(owner), free = -1;
	if (n >= 2) { say("Already holding 2 bags"); return 0; }
	for (int i = 0; i < 4 && free < 0; ++i) if (!ent_nonzero(s_att[i].bag)) free = i;
	if (free < 0) return 0;
	nat_call(N_DETACH_CARRIABLE, (uint64_t[]){bag[0], bag[1], 1, 0}, 4);
	int32_t bone = (int32_t)nat_call(N_GET_PED_BONE_INDEX, (uint64_t[]){owner[0], owner[1], 24818}, 3); /* SKEL_Spine3 */
	if (bone < 0) bone = 0;
	/* first bag high on the back, second lower on the right hip */
	float ox = n ? 0.22f : 0.0f, oy = bone ? -0.18f : (n ? -0.2f : -0.28f), oz = bone ? (n ? -0.3f : 0.0f) : (n ? -0.05f : 0.25f);
	nat_call(N_ATTACH_ENTITY, (uint64_t[]){bag[0], bag[1], owner[0], owner[1], (uint64_t)(uint32_t)bone,
	                                       vxy(ox, oy), fslot(oz), vxy(0.0f, 0.0f), fslot(0.0f), 0, 0, 0, 0, 2}, 14);
	s_att[free].bag[0] = bag[0]; s_att[free].bag[1] = bag[1];
	s_att[free].owner[0] = owner[0]; s_att[free].owner[1] = owner[1];
	char* q = s_line;
	q = put_s(q, "bag attached (bone "); q = put_d(q, bone); q = put_s(q, ", bag "); q = put_d(q, n + 1); put_s(q, " of 2)");
	logline(s_line);
	return 1;
}
static void bag_attach(const uint64_t* bag) { bag_attach_to(s_ped, bag); }
/* takes the last-attached bag off that character; returns 0 if none */
static int bag_unattach_one(const uint64_t* owner, uint64_t* out)
{
	att_clean();
	for (int i = 3; i >= 0; --i)
		if (ent_nonzero(s_att[i].bag) && same2(s_att[i].owner, owner)) {
			nat_call(N_DETACH_ENTITY, (uint64_t[]){s_att[i].bag[0], s_att[i].bag[1], 1, 1}, 4);
			out[0] = s_att[i].bag[0]; out[1] = s_att[i].bag[1];
			s_att[i].bag[0] = s_att[i].bag[1] = 0;
			return 1;
		}
	return 0;
}
static void bag_pending(int frame)
{
	if (s_bagCheck && frame >= s_bagCheck) {
		s_bagCheck = 0;
		NativeResult c = carried(s_bagTo);
		char* q = s_line;
		q = put_s(q, "bag hand-over result: receiver carrying "); put_d(q, ent_nonzero(c.slot));
		logline(s_line);
		if (!ent_nonzero(c.slot) && same2(s_bagTo, s_ped) && ent_nonzero(s_lastBag)) bag_attach(s_lastBag);
	}
	if (!ent_nonzero(s_bagPend)) return;
	int loaded = !s_bagCfg || (nat_call(N_CARRY_CONFIG_LOADED, (uint64_t[]){s_bagCfg, s_bagPend[0], s_bagPend[1]}, 3) & 0xff) ||
	             (nat_call(N_CARRY_CONFIG_LOADED, (uint64_t[]){s_bagCfg, s_bagTo[0], s_bagTo[1]}, 3) & 0xff);
	if (!loaded && frame - s_bagAt < 90) return;
	nat_call(N_TASK_CARRIABLE, (uint64_t[]){s_bagTo[0], s_bagTo[1], s_bagCfg, s_bagPend[0], s_bagPend[1], s_bagCfg, 0}, 7);
	char* q = s_line;
	q = put_s(q, "bag carry task (config loaded "); q = put_d(q, loaded); put_s(q, ")");
	logline(s_line);
	s_bagPend[0] = s_bagPend[1] = 0;
	s_bagCheck = frame + 45;
}
static void bag_button(int frame, int who) /* who: 0 = the real player pressed, 1 = the puppet (player 2's role) */
{
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	if (!ent_nonzero(me.slot) || !ped_alive_handle() || s_parked) return;
	att_clean();
	const uint64_t* self = who ? s_ped : me.slot;
	const uint64_t* other = who ? me.slot : s_ped;
	NativeVector3 a = coords(self), b = coords(other);
	float dx = a.x - b.x, dy = a.y - b.y, near = dx * dx + dy * dy < 6.25f;
	NativeResult mine = carried(self), theirs = carried(other);
	int selfAtt = att_count(self), otherAtt = att_count(other);
	int selfN = ent_nonzero(mine.slot) + selfAtt, otherN = ent_nonzero(theirs.slot) + otherAtt;
	char* q = s_line;
	q = put_s(q, who ? "p2 bag button" : "p1 bag button"); q = put_s(q, ": holds "); q = put_d(q, selfN);
	q = put_s(q, " other holds "); q = put_d(q, otherN); q = put_s(q, " near "); put_d(q, (int)near);
	logline(s_line);
	uint64_t bag[2] = {0, 0};
	if (near && selfN) { /* hand one over */
		if (otherN >= 2) { say("They already hold 2 bags"); return; }
		const char* msg = who ? "Player 2 handed a bag to player 1" : "Player 1 handed a bag to player 2";
		if (selfAtt && bag_unattach_one(self, bag)) {
			nat_call(N_SET_ENTITY_COORDS, (uint64_t[]){bag[0], bag[1], vxy(b.x + 0.4f, b.y), fslot(b.z - 0.6f), 0, 0, 0, 0}, 8);
			bag_give(0, other, bag, msg);
		} else { bag_learn(mine.slot); bag_give(self, other, mine.slot, msg); }
		return;
	}
	if (near && otherN && selfN < 2) { /* take one */
		const char* msg = who ? "Player 2 took a bag" : "Player 1 took a bag";
		if (otherAtt && bag_unattach_one(other, bag)) bag_give(0, self, bag, msg);
		else { bag_learn(theirs.slot); bag_give(other, self, theirs.slot, msg); }
		return;
	}
	if (who && selfN < 2) { /* the puppet picks a loose bag up (the real player has the game's own prompt) */
		if (ent_nonzero(s_lastBag) && !att_has(s_lastBag) && !same2(s_lastBag, mine.slot) && !same2(s_lastBag, theirs.slot)) {
			NativeVector3 lb = coords(s_lastBag);
			float lx = lb.x - a.x, ly = lb.y - a.y;
			if (lx * lx + ly * ly < 6.25f) { uint64_t lb2[2] = {s_lastBag[0], s_lastBag[1]}; bag_give(0, s_ped, lb2, "Player 2 picked up a bag"); return; }
		}
		for (int i = 0; i < s_bagN; ++i) {
			NativeResult o = nat_result(N_CLOSEST_OBJECT, (uint64_t[]){vxy(a.x, a.y), fslot(a.z), fslot(2.5f), s_bagModels[i], 0, 0, 0}, 7);
			if (ent_nonzero(o.slot) && !att_has(o.slot) && !same2(o.slot, theirs.slot)) { bag_give(0, s_ped, o.slot, "Player 2 picked up a bag"); return; }
		}
	}
	if (selfN) { /* put one down */
		if (selfAtt && bag_unattach_one(self, bag))
			nat_call(N_SET_ENTITY_COORDS, (uint64_t[]){bag[0], bag[1], vxy(a.x + 0.5f, a.y), fslot(a.z - 0.6f), 0, 0, 0, 0}, 8);
		else nat_call(N_DETACH_CARRIABLE, (uint64_t[]){mine.slot[0], mine.slot[1], 1, 0}, 4);
		say("Bag put down");
		return;
	}
	if (who) say(s_bagN ? "Player 2: no bag within 2.5 m" : "Player 2: no bag known yet (carry one as player 1 first)");
	(void)frame;
}
/* M9g: loot research. Logs what the game's looting/interaction natives see for player 2 (and for player 1 when she
 * is next to something to loot, every second), with each entity's model, so the next build can find loot by model. */
static void loot_one(const char* tag, const uint64_t* e)
{
	char* q = s_line;
	q = put_s(q, tag);
	if (!ent_nonzero(e)) { put_s(q, " none"); logline(s_line); return; }
	NativeVector3 c = coords(e);
	q = put_s(q, " model 0x"); q = put_x(q, (uint32_t)nat_call(N_GET_ENTITY_MODEL, (uint64_t[]){e[0], e[1]}, 2));
	q = put_s(q, " at "); q = put_f(q, c.x); q = put_s(q, ","); q = put_f(q, c.y); q = put_s(q, ","); put_f(q, c.z);
	logline(s_line);
}
static int32_t s_lootLog;
static __attribute__((unused)) void loot_probe(int frame)
{
	NativeResult t = nat_result(N_LOOT_TARGET, (uint64_t[]){s_ped[0], s_ped[1]}, 2);
	loot_one("p2 loot: looting target", t.slot);
	NativeResult it = nat_result(N_ITEM_INTERACT_ENT, (uint64_t[]){s_ped[0], s_ped[1], 0}, 3);
	loot_one("p2 loot: item interaction entity", it.slot);
	char* q = s_line;
	q = put_s(q, "p2 loot: interaction state "); put_d(q, (int)nat_call(N_ITEM_INTERACT_STATE, (uint64_t[]){s_ped[0], s_ped[1]}, 2));
	logline(s_line);
	NativeVector3 c = coords(s_ped);
	uint64_t np[2] = {0, 0};
	float d = 0;
	if (nearest_any_ped(c.x, c.y, c.z, 3.0f, np, &d)) loot_one("p2 loot: nearest ped (3 m)", np);
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	NativeResult t1 = nat_result(N_LOOT_TARGET, (uint64_t[]){me.slot[0], me.slot[1]}, 2);
	loot_one("p1 loot target (for comparison)", t1.slot);
	if (!ent_nonzero(t.slot)) { say("Player 2: nothing to loot here"); return; }
	q = s_line;
	q = put_s(q, "p2 loot: pickup object "); q = put_d(q, (int)(nat_call(N_DOES_PICKUP_OBJECT_EXIST, (uint64_t[]){t.slot[0], t.slot[1]}, 2) & 0xff));
	q = put_s(q, " item id 0x"); q = put_x(q, (uint32_t)nat_call(N_ITEM_INTERACT_ITEM_ID, (uint64_t[]){t.slot[0], t.slot[1], 0}, 3));
	q = put_s(q, " carriable state "); put_d(q, (int)nat_call(N_CARRIABLE_STATE, (uint64_t[]){t.slot[0], t.slot[1]}, 2));
	logline(s_line);
	/* M9h experiment: player 2 grabs it and passes it to player 1: it lands in front of her, where her own loot
	 * prompt takes it (the game only lets the player loot) */
	NativeVector3 a = coords(me.slot);
	NativeVector3 fw = nat_vec3(N_GET_ENTITY_FORWARD_VECTOR, (uint64_t[]){me.slot[0], me.slot[1], 0}, 3);
	nat_call(N_SET_ENTITY_COORDS, (uint64_t[]){t.slot[0], t.slot[1], vxy(a.x + fw.x * 0.7f, a.y + fw.y * 0.7f), fslot(a.z - 0.5f), 0, 0, 0, 0}, 8);
	NativeVector3 after = coords(t.slot);
	q = s_line;
	q = put_s(q, "p2 loot: moved to player 1, now at "); q = put_f(q, after.x); q = put_s(q, ","); q = put_f(q, after.y);
	q = put_s(q, " (p1 "); q = put_f(q, a.x); q = put_s(q, ","); q = put_f(q, a.y); put_s(q, ")");
	logline(s_line);
	say("Player 2 passed the loot to player 1 (pick it up)");
	(void)frame;
}
static void loot_watch(int frame)
{
	if (frame - s_lootLog < 30) return;
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	if (!ent_nonzero(me.slot)) return;
	NativeResult t1 = nat_result(N_LOOT_TARGET, (uint64_t[]){me.slot[0], me.slot[1]}, 2);
	if (!ent_nonzero(t1.slot)) return;
	s_lootLog = frame + 150; /* at most every ~6 s */
	loot_one("p1 can loot", t1.slot);
}

/* every second: learn the model of anything either player carries, so player 2 can find bags of that kind */
static void bag_watch(int frame)
{
	if (frame - s_bagScan < 30 || !ped_alive_handle()) return;
	s_bagScan = frame;
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	NativeResult c1 = carried(me.slot), c2 = carried(s_ped);
	if (ent_nonzero(c1.slot)) bag_learn(c1.slot);
	if (ent_nonzero(c2.slot)) bag_learn(c2.slot);
}

/* ---- M9e: one lock-on shooter for both players.
 * A press (tap) fires at once and keeps firing for ~1/4 s; holding keeps firing at the gun's pace. The gun stays up on
 * the target for 1 s after the last shot, then control goes back. The aim task is also asked to fire the ped's own gun
 * (p5 = 1 with a full-auto pattern): if the ped really shoots (IS_PED_SHOOTING within 20 frames) that is used from
 * then on (animation, muzzle flash, tracers, ammo); if not, bullets are fired from the gun as before. ---- */
typedef struct Shooter {
	uint64_t lock[2];
	int32_t active, down, fireUntil, lingerUntil, scanAt, taskAt, taskFiring, shotAt, mode, probeUntil, sawShoot, shots, taskVeh;
	uint32_t w;
	float go[2];
	int32_t walking;
} Shooter;
static Shooter s_sh[2] = {{.mode = -1}, {.mode = -1}};
/* M12m: how player 2's gun is made to really fire (muzzle flash, animation, ammo), tried in turn once per session:
 * 0 aim task p5 = shoot, full-auto pattern; 1 + p6 = shoot; 2 + default pattern; 3 combat task while standing;
 * 4 none of them: bullets from the gun (as before). A variant that fires is kept. */
static int32_t s_fireVar, s_fireOk;
static int32_t s_p2Unarmed; /* M12m: D-pad right picked empty hands: R2 does not bring a gun up */
static int32_t s_shVeh; /* M9f: this call is from a passenger seat (drive-by) */

static int pace_for(uint32_t w)
{
	uint32_t g = (uint32_t)nat_call(N_GET_WEAPONTYPE_GROUP, (uint64_t[]){w}, 1);
	if (g == GROUP_SMG || g == GROUP_MG) return 3;
	if (g == GROUP_RIFLE) return 4;
	if (g == GROUP_SHOTGUN) return 26;
	if (g == GROUP_SNIPER) return 40;
	if (g == GROUP_HEAVY) return 48;
	return 9; /* pistols, revolvers, the rest */
}

static void shooter_end(Shooter* S, int who, const uint64_t* ped)
{
	if (!S->active) return;
	S->active = 0;
	S->lock[0] = S->lock[1] = 0;
	if (who == 0) {
		nat_call(N_SIMULATE_AIMING, (uint64_t[]){0, 0}, 2);
		nat_call(N_CLEAR_PED_TASKS, (uint64_t[]){ped[0], ped[1], 0, 0}, 4);
	} else
		nat_call(N_TASK_STAND_STILL, (uint64_t[]){ped[0], ped[1], (uint64_t)(int64_t)-1}, 3);
	char* q = s_line;
	q = put_s(q, who ? "p2 lock-on off, shots " : "p1 lock-on off, shots "); put_d(q, S->shots);
	logline(s_line);
}

static void shooter_tick(Shooter* S, int who, const uint64_t* ped, int down, int allowed, int frame)
{
	int press = down && !S->down;
	S->down = down;
	if (!allowed || !ent_nonzero(ped)) { shooter_end(S, who, ped); mark_update(who, S->lock, 0); return; }
	if (press) S->fireUntil = frame + 8;
	if (down && S->fireUntil < frame + 1) S->fireUntil = frame + 1;
	int firing = frame < S->fireUntil;
	if (firing) S->lingerUntil = frame + 15; /* M9i: 1/2 s (was 1 s: felt stuck) */
	/* M9i: the stick of that player's pad, turned by the camera on screen: walk while aiming (was: rooted) */
	int pad = who ? s_p2 : real_idx();
	float stx = (float)((int)(s_w1[pad] & 0xff) - 128) / 127.0f, sty = (float)(128 - (int)((s_w1[pad] >> 8) & 0xff)) / 127.0f;
	int walking = stx * stx + sty * sty > 0.09f;
	if (!firing && walking && S->active) { shooter_end(S, who, ped); mark_update(who, S->lock, 0); return; } /* moving off: let go at once */
	if (!S->active && !firing) { mark_update(who, S->lock, 0); return; }
	if (!firing && frame >= S->lingerUntil) { shooter_end(S, who, ped); mark_update(who, S->lock, 0); return; }
	int fresh = !S->active;
	S->active = 1;
	if (fresh) {
		uint64_t out[2] __attribute__((aligned(16))) = {0, 0};
		nat_call(N_GET_CURRENT_PED_WEAPON, (uint64_t[]){ped[0], ped[1], (uint64_t)(uintptr_t)out, 0, 0}, 5);
		S->w = (uint32_t)out[0];
		if (who == 1 && (!S->w || S->w == WEAPON_UNARMED || S->w == WEAPON_UNARMED_VI) && s_p2Unarmed) { S->active = 0; mark_update(who, S->lock, 0); return; }
		if (who == 1 && (!S->w || S->w == WEAPON_UNARMED || S->w == WEAPON_UNARMED_VI) && s_ownGun) {
			nat_call(N_SET_CURRENT_PED_WEAPON, (uint64_t[]){ped[0], ped[1], s_ownGun, 1, 0, 0, 0, 0}, 8);
			S->w = s_ownGun;
		}
		S->shots = 0;
		S->taskAt = -1000;
		/* M12n: SET_AMMO_IN_CLIP / SET_PED_SHOOT_RATE removed (M12m crashed on the first R2) */
		if (who == 0) nat_call(N_SIMULATE_AIMING, (uint64_t[]){0, 1}, 2);
		char* q = s_line;
		q = put_s(q, who ? "p2 lock-on on, weapon 0x" : "p1 lock-on on, weapon 0x"); put_x(q, S->w);
		logline(s_line);
	}
	int armed = S->w && S->w != WEAPON_UNARMED && S->w != WEAPON_UNARMED_VI;
	uint32_t wfire = armed ? S->w : WEAPON_PISTOL_K17; /* empty hands: pistol bullets from the hand, no real fire */
	if (who == 0) nat_call(N_DISABLE_CONTROL, (uint64_t[]){0, INPUT_ATTACK, 1}, 3);
	NativeVector3 c = coords(ped);
	if (fresh || frame - S->scanAt >= 45 || !ent_nonzero(S->lock) ||
	    !npc_alive(S->lock)) { /* M12m: re-picked every 1.5 s (was 1/2 s: the lock jumped around) */
		uint64_t t[2] = {0, 0};
		S->scanAt = frame;
		NativeVector3 fw = nat_vec3(N_GET_ENTITY_FORWARD_VECTOR, (uint64_t[]){ped[0], ped[1], 0}, 3);
		if (walking) { /* where the stick points counts as "in front" */
			NativeVector3 cr = nat_vec3(N_CAM_FINAL_ROT, (uint64_t[]){2}, 1);
			float yaw = s_camUnits == 1 ? cr.z : cr.z * 57.2957795f, sn, cs;
			sincos_deg(yaw, &sn, &cs);
			fw.x = stx * cs + sty * -sn; fw.y = stx * sn + sty * cs;
		}
		if (!pick_target(ped, c.x, c.y, c.z, fw.x, fw.y, 40.0f, t)) {
			if (press) say(who ? "Player 2: no target in view within 40 m" : "Player 1: no target in view within 40 m");
			S->lock[0] = S->lock[1] = 0;
			mark_update(who, S->lock, 0);
			return;
		}
		if (!same2(t, S->lock)) { S->lock[0] = t[0]; S->lock[1] = t[1]; S->taskAt = -1000; }
	}
	NativeVector3 t = coords(S->lock);
	float ax = t.x, ay = t.y, az = t.z + 0.35f, dx = ax - c.x, dy = ay - c.y, n = dx * dx + dy * dy;
	__asm__("sqrtss %1, %0" : "=x"(n) : "x"(n));
	if (n < 0.1f) n = 0.1f;
	dx /= n;
	dy /= n;
	int tf = firing && armed && S->mode != 0;
	int var = who ? s_fireVar : 0;
	if (s_shVeh) { /* M9f: from a car seat: the game's drive-by tasks */
		tf = firing && armed;
		if (frame - S->taskAt > 120 || tf != S->taskFiring || !S->taskVeh) {
			if (tf) nat_call(N_TASK_VEH_SHOOT_AT_PED, (uint64_t[]){ped[0], ped[1], S->lock[0], S->lock[1], fslot(20.0f)}, 5);
			else nat_call(N_TASK_VEH_AIM_AT_PED, (uint64_t[]){ped[0], ped[1], S->lock[0], S->lock[1]}, 4);
			S->taskAt = frame;
			S->taskFiring = tf;
			S->taskVeh = 1;
			if (tf && !S->probeUntil) { S->probeUntil = frame + 20; S->sawShoot = 0; S->mode = -1; }
		}
	} else {
		float gx = c.x + dx * 20.0f, gy = c.y + dy * 20.0f, spd = 0.0f;
		if (walking) {
			NativeVector3 cr = nat_vec3(N_CAM_FINAL_ROT, (uint64_t[]){2}, 1);
			float yaw = s_camUnits == 1 ? cr.z : cr.z * 57.2957795f, sn, cs;
			sincos_deg(yaw, &sn, &cs);
			float fx = -sn, fy = cs; /* right of (fx,fy) is (fy,-fx) */
			float wx = stx * fy + sty * fx, wy = -stx * fx + sty * fy;
			gx = c.x + wx * 3.0f;
			gy = c.y + wy * 3.0f;
			spd = 1.0f;
		}
		float mv = (gx - S->go[0]) * (gx - S->go[0]) + (gy - S->go[1]) * (gy - S->go[1]);
		if (frame - S->taskAt > 120 || tf != S->taskFiring || S->taskVeh || walking != S->walking ||
		    (walking && (mv > 1.0f || frame - S->taskAt > 20))) {
		S->taskVeh = 0;
		S->walking = walking;
		S->go[0] = gx; S->go[1] = gy;
		if (tf && var == 3 && !walking) /* M12m variant 3: the combat task, standing */
			nat_call(N_TASK_COMBAT, (uint64_t[]){ped[0], ped[1], S->lock[0], S->lock[1], 0, 0, 0, 0}, 8);
		else
		nat_call(N_TASK_AIM_WALK, (uint64_t[]){ped[0], ped[1], vxy(gx, gy), fslot(c.z),
		                                       vxy(ax, ay), fslot(az), fslot(spd), fslot(0.5f), (uint64_t)tf, (uint64_t)(tf && var >= 1),
		                                       tf && var < 2 ? FIRING_FULL_AUTO : 0, 0, 0}, 13);
		S->taskAt = frame;
		S->taskFiring = tf;
		if (tf && S->mode == -1 && !S->probeUntil) { S->probeUntil = frame + 20; S->sawShoot = 0; }
		}
	}
	if (S->probeUntil) {
		if (nat_call(N_IS_PED_SHOOTING, (uint64_t[]){ped[0], ped[1]}, 2) & 0xff) S->sawShoot = 1;
		if (frame >= S->probeUntil) {
			S->mode = S->sawShoot ? 1 : 0;
			S->probeUntil = 0;
			if (who && !s_shVeh) { /* M12m: next variant, or keep the one that fires */
				char* q = s_line;
				q = put_s(q, "p2 fire variant "); q = put_d(q, s_fireVar); q = put_s(q, S->sawShoot ? " FIRES" : " does not fire");
				logline(s_line);
				if (S->sawShoot) s_fireOk = 1;
				else if (!s_fireOk && s_fireVar < 3) { s_fireVar++; S->mode = -1; S->taskAt = -1000; }
				else if (!s_fireOk) s_fireVar = 4;
			}
			logline(S->mode ? (s_shVeh ? "p2 drive-by: real shots" : who ? "p2: the aim task fires his gun (real shots)" : "p1: the aim task fires her gun (real shots)")
			                : (who ? "p2: the aim task does not fire: bullets" : "p1: the aim task does not fire: bullets"));
		}
	}
	if (firing && (S->mode != 1 || !armed) && (press || frame - S->shotAt >= pace_for(wfire)) && (press || frame - S->taskAt >= 6)) {
		S->shotAt = frame;
		NativeResult gn = nat_result(N_GET_WEAPON_ENTITY, (uint64_t[]){ped[0], ped[1], 0}, 3);
		float fx = c.x + dx * 0.7f, fy = c.y + dy * 0.7f, fz = c.z + 0.45f;
		NativeVector3 gp = {0};
		if (ent_nonzero(gn.slot)) gp = coords(gn.slot);
		if (ent_nonzero(gn.slot) && (gp.x - c.x) * dx + (gp.y - c.y) * dy > 0.15f) { /* M12m: the gun is out in front, not still behind him */
			float ex = ax - gp.x, ey = ay - gp.y, ez = az - gp.z, l = ex * ex + ey * ey + ez * ez;
			__asm__("sqrtss %1, %0" : "=x"(l) : "x"(l));
			if (l > 0.5f) { fx = gp.x + ex / l * 0.45f; fy = gp.y + ey / l * 0.45f; fz = gp.z + ez / l * 0.45f; }
		}
		nat_call(N_SHOOT_BULLET, (uint64_t[]){vxy(fx, fy), fslot(fz), vxy(ax, ay), fslot(az), 25, 1, wfire,
		                                      ped[0], ped[1], 1, fslot(-1.0f), 0}, 12);
		S->shots++;
	} else if (firing && S->mode == 1 && armed && (nat_call(N_IS_PED_SHOOTING, (uint64_t[]){ped[0], ped[1]}, 2) & 0xff))
		S->shots++;
	mark_update(who, S->lock, 1);
}

/* Driver's seat: R2 gas, L2 brake then reverse, left stick steers, with the game's own car physics:
 * SET_VEHICLE_STEER_BIAS for the wheel, TASK_VEHICLE_TEMP_ACTION for the pedals (re-sent every ~5 frames). */
static int32_t s_dAction = -99, s_dActionAt, s_dLog;
static int32_t s_engineOn;
static void real_drive(int frame)
{
	/* M9g: full manual. Every AI drive order (temp actions) steered and braked on its own, which was the pull.
	 * Now he only sits (stand-still task); R2 adds forward speed at a rate set by the trigger, L2 takes it off then
	 * reverses, the stick turns the wheels (steer bias) and turns the car (yaw rate, scaled by speed). Off the gas
	 * the car rolls on its own physics. */
	int lx = (int)(s_w1[s_p2] & 0xff) - 128;
	float gas = (float)((s_w2[s_p2] >> 8) & 0xff) / 255.0f, brake = (float)(s_w2[s_p2] & 0xff) / 255.0f;
	float steer = (float)lx / 127.0f;
	if (steer > -0.12f && steer < 0.12f) steer = 0.0f;
	if (!s_engineOn) { nat_call(N_ENGINE_ON, (uint64_t[]){s_veh[0], s_veh[1], 1, 1, 0}, 5); s_engineOn = 1; }
	nat_call(N_SET_VEHICLE_STEER_BIAS, (uint64_t[]){s_veh[0], s_veh[1], fslot(-steer)}, 3);
	/* M9h: M9g's stand-still task held the brake (full R2 stayed at 4-9 m/s, sometimes 0). Gas now goes through the
	 * game's own "accelerate straight" action (23), our yaw rate does the turning; no input = stand still (it rolls
	 * to a stop like a light brake); handbrake forced off */
	/* M9i: brake = strong brake action (27) while rolling forward, then reverse (22); our speed writes only help
	 * the gas off the line. GTA temp actions: 22 reverse, 23 accelerate, 27 strong brake. */
	NativeVector3 fw0 = nat_vec3(N_GET_ENTITY_FORWARD_VECTOR, (uint64_t[]){s_veh[0], s_veh[1], 0}, 3);
	NativeVector3 v0 = nat_vec3(N_GET_ENTITY_SPEED_VECTOR, (uint64_t[]){s_veh[0], s_veh[1], 0}, 3);
	float fwd0 = v0.x * fw0.x + v0.y * fw0.y;
	int want = gas > 0.08f ? 23 : brake > 0.08f ? (fwd0 > 1.0f ? 27 : 22) : 0;
	if (want != s_dAction || frame - s_dActionAt >= (want ? 20 : 30)) {
		if (want) nat_call(N_TASK_VEHICLE_TEMP_ACTION, (uint64_t[]){s_ped[0], s_ped[1], s_veh[0], s_veh[1], (uint64_t)want, 1000}, 6);
		else nat_call(N_TASK_STAND_STILL, (uint64_t[]){s_ped[0], s_ped[1], (uint64_t)(int64_t)-1}, 3);
		s_dAction = want;
		s_dActionAt = frame;
	}
	nat_call(N_SET_HANDBRAKE, (uint64_t[]){s_veh[0], s_veh[1], 0}, 3);
	if (nat_call(N_IS_ENTITY_IN_AIR, (uint64_t[]){s_veh[0], s_veh[1]}, 2) & 0xff) return;
	NativeVector3 fw = nat_vec3(N_GET_ENTITY_FORWARD_VECTOR, (uint64_t[]){s_veh[0], s_veh[1], 0}, 3);
	NativeVector3 v = nat_vec3(N_GET_ENTITY_SPEED_VECTOR, (uint64_t[]){s_veh[0], s_veh[1], 0}, 3);
	float fwd = v.x * fw.x + v.y * fw.y;
	float top = 0.0f;
	uint64_t tr = nat_call(N_VEH_EST_MAX_SPEED, (uint64_t[]){s_veh[0], s_veh[1]}, 2);
	{ union { uint32_t u; float f; } cv = {(uint32_t)tr}; top = cv.f; }
	if (!(top > 8.0f && top < 120.0f)) top = 40.0f;
	float target = fwd;
	int touched = 0;
	if (gas > 0.08f) {
		float acc = gas * (fwd < 15.0f ? 0.42f : fwd < 30.0f ? 0.28f : 0.16f); /* m/s per frame, eases off with speed */
		if (fwd < -0.5f) acc = gas * 0.9f;                                      /* rolling back: stop it quick */
		target = fwd + acc * 0.6f; /* M9h: the game's gas does most of it now */
		if (fwd > 12.0f && fwd > -0.5f) target = fwd; /* M9i: above 12 m/s the engine alone (no speed writes) */
		if (target > top * (0.55f + 0.45f * gas)) target = fwd > top ? fwd - 0.2f : top * (0.55f + 0.45f * gas);
		touched = 1;
	} else if (0 && brake > 0.08f) {
		if (fwd > 0.5f) target = fwd - brake * 0.9f;
		else {
			float back = -(2.0f + brake * 9.0f);
			target = fwd - brake * 0.3f;
			if (target < back) target = back;
		}
		if (fwd > 0.5f && target < 0.0f) target = 0.0f;
		touched = 1;
	}
	if (touched) nat_call(N_SET_VEHICLE_FORWARD_SPEED, (uint64_t[]){s_veh[0], s_veh[1], fslot(target), 0}, 4);
	if (steer != 0.0f) {
		float sp = fwd < 0.0f ? -fwd : fwd, k = sp / 6.0f;
		if (k > 1.0f) k = 1.0f;
		if (sp > 25.0f) k *= 0.75f; /* a bit gentler at speed */
		float yr = -steer * 1.7f * k * (fwd < 0.0f ? -1.0f : 1.0f);
		nat_call(N_SET_ANGULAR_VEL, (uint64_t[]){s_veh[0], s_veh[1], vxy(0.0f, 0.0f), fslot(yr)}, 4);
	}
	if (frame - s_dLog >= 45 && (touched || steer != 0.0f)) {
		s_dLog = frame;
		char* q = s_line;
		q = put_s(q, "p2 drive gas "); q = put_f(q, gas); q = put_s(q, " brk "); q = put_f(q, brake);
		q = put_s(q, " st "); q = put_f(q, steer); q = put_s(q, " fwd "); q = put_f(q, fwd); q = put_s(q, " top "); put_f(q, top);
		logline(s_line);
	}
}

/* Real despawn: make him a mission entity, then DELETE_PED with a pointer to the handle (the M2 delete was
 * passed the handle itself). Returns 1 if he is gone. */
static int32_t s_story;      /* M10: s_ped is the real story character (never deleted, only let go) */
static uint64_t s_storyPc[2]; /* its persistent-character handle, when we had one */
static void story_release(void)
{
	if (ent_nonzero(s_storyPc)) {
		nat_call(N_PC_ENABLE_AI, (uint64_t[]){s_storyPc[0], s_storyPc[1]}, 2);
		nat_call(N_PC_UNLOCK_AI, (uint64_t[]){s_storyPc[0], s_storyPc[1]}, 2);
		nat_call(N_PC_RESUME, (uint64_t[]){s_storyPc[0], s_storyPc[1]}, 2);
	}
	if (ent_nonzero(s_ped)) {
		nat3(NATIVE_SET_ENTITY_INVINCIBLE, s_ped[0], s_ped[1], 0);
		nat_call(N_BLOCK_EVENTS, (uint64_t[]){s_ped[0], s_ped[1], 0}, 3);
		nat_call(N_CLEAR_TASKS_NOW, (uint64_t[]){s_ped[0], s_ped[1], 0, 0}, 4);
	}
	s_storyPc[0] = s_storyPc[1] = 0;
	s_story = 0;
	logline("p2 story character let go (AI, schedule back on)");
}
/* M10c: only his schedule is paused now. M10's AI lock + AI off made the story Jason invisible (they look like they
 * switch the character off); our own blocking of events keeps his AI out of the way instead. */
static void story_lock(void)
{
	if (!ent_nonzero(s_storyPc)) return;
	nat_call(N_PC_PAUSE, (uint64_t[]){s_storyPc[0], s_storyPc[1]}, 2);
}
static void story_vis_log(const char* tag)
{
	char* q = s_line;
	q = put_s(q, tag); q = put_s(q, ": visible "); q = put_d(q, (int)(nat_call(N_IS_ENTITY_VISIBLE, (uint64_t[]){s_ped[0], s_ped[1]}, 2) & 0xff));
	q = put_s(q, " alpha "); put_d(q, (int)(uint32_t)nat_call(N_GET_ENTITY_ALPHA, (uint64_t[]){s_ped[0], s_ped[1]}, 2));
	logline(s_line);
}
static void story_make_visible(void)
{
	nat_call(N_SET_ENTITY_VISIBLE, (uint64_t[]){s_ped[0], s_ped[1], 1, 0}, 4);
	nat_call(N_RESET_ENTITY_ALPHA, (uint64_t[]){s_ped[0], s_ped[1]}, 2);
}
static int ped_delete_real(void)
{
	if (s_story) { story_release(); return 1; } /* M10: the story character is never deleted */
	nat_call(N_SET_AS_MISSION_ENTITY, (uint64_t[]){s_ped[0], s_ped[1], 1, 1}, 4);
	uint64_t ref[2] __attribute__((aligned(16))) = {s_ped[0], s_ped[1]};
	nat_call(N_DELETE_PED, (uint64_t[]){(uint64_t)(uintptr_t)ref}, 1);
	if (nat_call(N_DOES_ENTITY_EXIST, (uint64_t[]){s_ped[0], s_ped[1]}, 2) & 0xff) {
		uint64_t ref2[2] __attribute__((aligned(16))) = {s_ped[0], s_ped[1]};
		nat_call(N_DELETE_ENTITY, (uint64_t[]){(uint64_t)(uintptr_t)ref2}, 1);
	}
	return !(nat_call(N_DOES_ENTITY_EXIST, (uint64_t[]){s_ped[0], s_ped[1]}, 2) & 0xff);
}

/* ---- M8: shared camera (San Andreas style). ONE script camera behind the middle of the two players, looking the
 * way player 1's game camera looks (so player 1's right stick still turns the view), further back and higher the
 * further apart they are (Friendzone coop.cpp camTick). No split screen, nothing rendered twice. Player 1 has
 * priority: while player 1 aims, or drives with player 2 aboard, the game's own camera is used. ---- */
static int32_t s_cam = -1, s_camOn = 1, s_camUnits, s_camVd, s_camVr, s_camRetry, s_camHold, s_camLog;
static float s_camDist = 8.0f, s_camLift, s_camP[3];
static int32_t s_camLastF = -100;
static int32_t s_camPreset = 1; /* M9c: 0 close, 1 normal, 2 far (D-pad down) */
static int32_t s_camWallLog;

static float wrap180(float a) { while (a > 180.0f) a -= 360.0f; while (a < -180.0f) a += 360.0f; return a; }
static void sincos_deg(float deg, float* sn, float* cs)
{
	float x = wrap180(deg) * 0.0174532925f, sign = 1.0f;     /* -pi..pi */
	if (x > 1.57079637f) { x = 3.14159274f - x; sign = -1.0f; } /* sin keeps, cos flips */
	else if (x < -1.57079637f) { x = -3.14159274f - x; sign = -1.0f; }
	float x2 = x * x;
	*sn = x * (1.0f - x2 / 6.0f * (1.0f - x2 / 20.0f * (1.0f - x2 / 42.0f)));
	*cs = sign * (1.0f - x2 / 2.0f * (1.0f - x2 / 12.0f * (1.0f - x2 / 30.0f * (1.0f - x2 / 56.0f))));
}

static void cam_off(void)
{
	if (s_cam >= 0) {
		nat_call(N_SET_CAM_ACTIVE, (uint64_t[]){(uint64_t)(uint32_t)s_cam, 0}, 2);
		nat_call(N_DESTROY_CAM, (uint64_t[]){(uint64_t)(uint32_t)s_cam, 0}, 2);
		nat_call(N_RENDER_SCRIPT_CAMS, (uint64_t[]){0, 0, 0, 1, 0, 0}, 6);
		logline("p2 cam off");
	}
	s_cam = -1;
}

static int cam_on(int frame)
{
	if (s_cam >= 0 && !(nat_call(N_DOES_CAM_EXIST, (uint64_t[]){(uint64_t)(uint32_t)s_cam}, 1) & 0xff)) s_cam = -1;
	if (s_cam >= 0) {
		if (!(nat_call(N_IS_CAM_RENDERING, (uint64_t[]){(uint64_t)(uint32_t)s_cam}, 1) & 0xff)) {
			nat_call(N_SET_CAM_ACTIVE, (uint64_t[]){(uint64_t)(uint32_t)s_cam, 1}, 2);
			nat_call(N_RENDER_SCRIPT_CAMS, (uint64_t[]){1, 0, 0, 1, 0, 0}, 6);
		}
		return 1;
	}
	if (frame < s_camRetry) return 0;
	s_camRetry = frame + 90;
	int32_t c = (int32_t)nat_call(N_CREATE_CAMERA, (uint64_t[]){CAM_DEFAULT_SCRIPTED, 0}, 2);
	char* q = s_line;
	q = put_s(q, "p2 cam create -> "); put_d(q, c);
	logline(s_line);
	if (c < 0) return 0;
	s_cam = c;
	nat_call(N_SET_CAM_ACTIVE, (uint64_t[]){(uint64_t)(uint32_t)s_cam, 1}, 2);
	nat_call(N_RENDER_SCRIPT_CAMS, (uint64_t[]){1, 0, 0, 1, 0, 0}, 6);
	return 1;
}

static void cam_tick(int frame)
{
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	int alive = ped_alive_handle() && !s_parked && ent_nonzero(me.slot);
	if (!s_camOn || !alive) { cam_off(); return; }
	if ((nat_call(N_IS_SCREEN_FADED_OUT, NULL, 0) & 0xff) || (nat_call(N_IS_SWITCH_IN_PROGRESS, NULL, 0) & 0xff) ||
	    (nat_call(N_IS_ENTITY_DEAD, (uint64_t[]){me.slot[0], me.slot[1]}, 2) & 0xff))
		s_camHold = frame + 180;
	NativeVector3 a = coords(me.slot), b = coords(s_ped);
	NativeVector3 gr = nat_vec3(N_GET_GAMEPLAY_CAM_ROT, (uint64_t[]){2}, 1);
	/* rotation units (degrees or radians): learned from where the game's camera sits relative to player 1 */
	if (!s_camUnits) {
		NativeVector3 gc = nat_vec3(N_GET_GAMEPLAY_CAM_COORD, NULL, 0);
		float dx = a.x - gc.x, dy = a.y - gc.y;
		if (s_cam < 0 && dx * dx + dy * dy > 1.0f) {
			float yaw = atan2_deg(-dx, dy);
			float dd = wrap180(gr.z - yaw), dr = wrap180(gr.z * 57.2957795f - yaw);
			if (dd < 0) dd = -dd;
			if (dr < 0) dr = -dr;
			if (dd < 25.0f && dr > 50.0f) s_camVd++;
			if (dr < 25.0f && dd > 50.0f) s_camVr++;
			if (s_camVd >= 12 && s_camVd > s_camVr * 4) s_camUnits = 1;
			if (s_camVr >= 12 && s_camVr > s_camVd * 4) s_camUnits = 2;
			if (s_camUnits) logline(s_camUnits == 1 ? "p2 cam: rotations are degrees" : "p2 cam: rotations are radians");
		}
		return;
	}
	NativeResult v1 = veh_of(me.slot[0], me.slot[1], 0);
	int p1car = ent_nonzero(v1.slot);
	int together = p1car && s_inVeh && v1.slot[0] == s_veh[0] && v1.slot[1] == s_veh[1];
	int p1 = real_idx(); /* M9b: player 1 aiming in = her L2, not the game's aim camera (hip fire raises that too) */
	int aiming = (s_prev[p1] & 0x100u) || (int)(s_w2[p1] & 0xff) > 80 || (nat_call(N_IS_FP_AIM_CAM_ACTIVE, NULL, 0) & 0xff);
	static int32_t s_wheelUntil; /* M12l: the game's L1 wheel (weapons, healing) does not open under the script camera */
	if (s_prev[p1] & BTN_L1) s_wheelUntil = frame + 20;
	if (((s_prev[p1] & 0x200u) || (int)((s_w2[p1] >> 8) & 0xff) > 130) && !p1car) { /* M12m: hip fire = the game's camera, aim and shot */
		uint64_t out[2] __attribute__((aligned(16))) = {0, 0};
		nat_call(N_GET_CURRENT_PED_WEAPON, (uint64_t[]){me.slot[0], me.slot[1], (uint64_t)(uintptr_t)out, 0, 0}, 5);
		uint32_t w = (uint32_t)out[0];
		if (w && w != WEAPON_UNARMED && w != WEAPON_UNARMED_VI) s_wheelUntil = frame + 45;
	}
	if (frame < s_camHold || aiming || together || frame < s_wheelUntil) { cam_off(); return; }
	if (!cam_on(frame)) return;
	float sx = a.x - b.x, sy = a.y - b.y, sep = sx * sx + sy * sy;
	__asm__("sqrtss %1, %0" : "=x"(sep) : "x"(sep));
	/* M12m: far apart, the frame leans toward player 1 (she must never leave the screen) */
	float w1 = sep <= 12.0f ? 0.5f : sep >= 32.0f ? 0.68f : 0.5f + 0.18f * (sep - 12.0f) / 20.0f;
	float mx = a.x * w1 + b.x * (1.0f - w1), my = a.y * w1 + b.y * (1.0f - w1), mz = (a.z > b.z ? a.z : b.z) + 0.6f;
	int in1 = (uint32_t)nat_call(N_GET_INTERIOR_FROM_ENTITY, (uint64_t[]){me.slot[0], me.slot[1]}, 2) != 0;
	int in2 = (uint32_t)nat_call(N_GET_INTERIOR_FROM_ENTITY, (uint64_t[]){s_ped[0], s_ped[1]}, 2) != 0;
	int indoors = (in1 && in2) || ((in1 || in2) && sep < 8.0f);
	float yaw = s_camUnits == 1 ? gr.z : gr.z * 57.2957795f, sn, cs;
	sincos_deg(yaw, &sn, &cs);
	float fx = -sn, fy = cs, rx = cs, ry = sn; /* forward, right */
	/* M9c: only as far back as it takes to keep both players in the frame (with a margin): each player's sideways
	 * offset from the middle needs  |side| / (tan(half horizontal FOV) * 0.7) - depth  metres. Never closer than the
	 * base (close-up: 2.5 m on foot, 7 m in a car), scaled by the D-pad down preset. */
	static const float kPreset[3] = {0.8f, 1.0f, 1.35f};
	float pk = kPreset[s_camPreset];
	float car = (p1car || s_inVeh) ? 1.0f : 0.0f;
	float base = (car ? 7.0f : 2.5f) * pk, fit = 0.0f;
	{
		const float tanH = 0.5206f * (16.0f / 9.0f) * 0.7f; /* tan(27.5 deg) = half of the 55 deg view */
		float ex[2] = {a.x - mx, b.x - mx}, ey[2] = {a.y - my, b.y - my}; /* (each player, from the leaning middle) */
		for (int i = 0; i < 2; ++i) {
			float side = ex[i] * rx + ey[i] * ry, depth = ex[i] * fx + ey[i] * fy;
			if (side < 0) side = -side;
			float need = side / tanH - depth + 0.5f;
			if (need > fit) fit = need;
		}
		fit *= pk;
	}
	float target = indoors ? 2.0f + sep * 0.35f : (fit > base ? fit : base);
	if (indoors && target > 5.0f) target = 5.0f;
	if (target > 45.0f) target = 45.0f;
	s_camDist += (target - s_camDist) * (target < s_camDist ? 0.2f : 0.05f); /* M9c: in fast, out slowly */
	float spread = sep > 20.0f ? 1.0f : sep / 20.0f;
	float height = indoors ? 0.45f + s_camDist * 0.15f : 0.6f + s_camDist * (0.30f + 0.15f * spread); /* ~1.4 m up when close */
	float shoulder = sep < 3.0f ? 0.55f : sep > 10.0f ? 0.0f : 0.55f * (10.0f - sep) / 7.0f; /* right shoulder, fades out */
	if (car) shoulder = 0.0f;
	/* M12m: a car, wall or roof between the camera and either player: rise over it (smoothly) instead of jumping in */
	{
		float tx = mx - fx * s_camDist + rx * shoulder, ty = my - fy * s_camDist + ry * shoulder, tz = mz + height + s_camLift;
		int blocked = !los_clear(tx, ty, tz, a.x, a.y, a.z + 0.5f, me.slot) || !los_clear(tx, ty, tz, b.x, b.y, b.z + 0.5f, me.slot);
		float want = blocked ? s_camLift + 0.6f : s_camLift - 0.15f;
		if (want > 9.0f) want = 9.0f;
		if (want < 0.0f) want = 0.0f;
		if (indoors && want > 1.0f) want = 1.0f;
		s_camLift += (want - s_camLift) * 0.25f;
	}
	height += s_camLift;
	float px = mx - fx * s_camDist + rx * shoulder, py = my - fy * s_camDist + ry * shoulder, pz = mz + height;
	{ /* M8d: a wall, roof or object between the players and the camera: come in to just this side of it
	   * (Friendzone rayHit: synchronous line test, map + objects (1|16), ignoring player 1) */
		int32_t h = (int32_t)nat_call(N_SHAPE_TEST_LOS_SYNC, (uint64_t[]){vxy(mx, my), fslot(mz), vxy(px, py), fslot(pz), 1, /* M12m: map only */
		                                                                  me.slot[0], me.slot[1], 7}, 8);
		uint64_t hit[2] __attribute__((aligned(16))) = {0, 0}, end[2] __attribute__((aligned(16))) = {0, 0};
		uint64_t nrm[2] __attribute__((aligned(16))) = {0, 0}, ent[2] __attribute__((aligned(16))) = {0, 0};
		uint32_t st = (uint32_t)nat_call(N_GET_SHAPE_TEST_RESULT, (uint64_t[]){(uint64_t)(uint32_t)h, (uint64_t)(uintptr_t)hit,
		              (uint64_t)(uintptr_t)end, (uint64_t)(uintptr_t)nrm, (uint64_t)(uintptr_t)ent, 0}, 6);
		if (st == 2 && (hit[0] & 0xff)) {
			float* e = (float*)end;
			float dx = px - mx, dy = py - my, dz = pz - mz, len = dx * dx + dy * dy + dz * dz;
			float hx = e[0] - mx, hy = e[1] - my, hz = e[2] - mz, to = hx * hx + hy * hy + hz * hz;
			__asm__("sqrtss %1, %0" : "=x"(len) : "x"(len));
			__asm__("sqrtss %1, %0" : "=x"(to) : "x"(to));
			to -= 0.35f;
			if (to < 0.6f) to = 0.6f;
			if (len > 0.01f && to < len) {
				px = mx + dx / len * to; py = my + dy / len * to; pz = mz + dz / len * to;
				if (frame - s_camWallLog >= 300) {
					s_camWallLog = frame;
					char* q = s_line;
					q = put_s(q, "p2 cam wall at "); q = put_f(q, to); q = put_s(q, " m of "); put_f(q, len);
					logline(s_line);
				}
			}
		}
	}
	/* M12m: the position eases toward its target (no snaps when the walls or the players' spread change) */
	if (frame - s_camLastF > 3) { s_camP[0] = px; s_camP[1] = py; s_camP[2] = pz; }
	s_camLastF = frame;
	s_camP[0] += (px - s_camP[0]) * 0.3f; s_camP[1] += (py - s_camP[1]) * 0.3f; s_camP[2] += (pz - s_camP[2]) * 0.3f;
	px = s_camP[0]; py = s_camP[1]; pz = s_camP[2];
	float hd = (px - mx) * (px - mx) + (py - my) * (py - my);
	__asm__("sqrtss %1, %0" : "=x"(hd) : "x"(hd));
	if (hd < 0.5f) hd = 0.5f;
	float pitch = -atan2_deg(pz - mz, hd);
	if (pitch < -70.0f) pitch = -70.0f;
	float k = s_camUnits == 1 ? 1.0f : 0.0174532925f;
	nat_call(N_SET_CAM_COORD, (uint64_t[]){(uint64_t)(uint32_t)s_cam, vxy(px, py), fslot(pz), 0}, 4);
	nat_call(N_SET_CAM_ROT, (uint64_t[]){(uint64_t)(uint32_t)s_cam, vxy(pitch * k, 0.0f), fslot(yaw * k), 2, 0}, 5);
	nat_call(N_SET_CAM_FOV, (uint64_t[]){(uint64_t)(uint32_t)s_cam, fslot(55.0f)}, 2);
	if (frame - s_camLog >= 300) {
		s_camLog = frame;
		char* q = s_line;
		q = put_s(q, "p2 cam sep "); q = put_f(q, sep); q = put_s(q, " dist "); q = put_f(q, s_camDist);
		q = put_s(q, " yaw "); q = put_f(q, yaw); q = put_s(q, " in "); put_d(q, indoors);
		logline(s_line);
	}
}

/* ---- M9a: real inventory give (Friendzone spawn.cpp giveItemRaw, ported to PS5) ----
 * The give native builds a "report" task from a token: an index into the task types of the script program that is
 * running on this thread. Our tick runs inside the PLAYER_PED_ID handler, i.e. on a game script thread, so that
 * program is there: PS5 TLS fs:[0]-0x180 = script context, +0x48 = frame stack (0x38 apart, walk down to the first
 * with +0x18 set), frame +8 = program; program +0x144 count / +0x148 table of 24-byte ranges {types*, ?, base, end};
 * types* +0x30 = records 136 bytes apart, type hash at +0x10 (as the handler at 0x36db970 reads it). Every pointer is
 * checked for shape before it is read; any doubt = no give. */
static int plausible(uint64_t p) { return p >= 0x100000u && p < UINT64_C(0x0000800000000000) && !(p & 7); }
static uint32_t give_token(char** why)
{
	uint64_t tls;
	__asm__ volatile("mov %%fs:0, %0" : "=r"(tls));
	if (!plausible(tls)) { *why = "no TLS"; return 0; }
	uint64_t ctx = *(uint64_t*)(tls - 0x180);
	if (!plausible(ctx)) { *why = "no script context on this thread"; return 0; }
	uint64_t e = *(uint64_t*)(ctx + 0x48);
	if (!plausible(e)) { *why = "no frame stack"; return 0; }
	int k = 0;
	while (!*(uint64_t*)(e + 0x18) && k < 32) { e -= 0x38; k++; if (!plausible(e)) { *why = "frame walk left memory"; return 0; } }
	if (k >= 32) { *why = "no frame with a program"; return 0; }
	uint64_t prog = *(uint64_t*)(e + 8);
	if (!plausible(prog)) { *why = "no program"; return 0; }
	static uint64_t c_prog;
	static uint32_t c_tok;
	if (prog == c_prog && c_tok) return c_tok; /* same program as last time: same token */
	uint32_t count = *(uint32_t*)(prog + 0x144);
	uint64_t tab = *(uint64_t*)(prog + 0x148);
	if (!count || count > 64 || !plausible(tab)) { *why = "program has no type table"; return 0; }
	for (uint32_t i = 0; i < count; ++i) {
		uint64_t ent = tab + i * 24u;
		uint64_t types = *(uint64_t*)ent;
		uint32_t base = *(uint32_t*)(ent + 0x10), end = *(uint32_t*)(ent + 0x14);
		if (!plausible(types) || end <= base || end - base > 200000) continue;
		uint64_t recs = *(uint64_t*)(types + 0x30);
		if (!plausible(recs)) continue;
		for (uint32_t t = 0; t < end - base; ++t)
			if (*(uint64_t*)(recs + (uint64_t)t * 136 + 0x10) == GIVE_TASK_TYPE) { c_prog = prog; c_tok = base + t; return c_tok; }
	}
	*why = "this program has no give task type";
	return 0;
}

/* s_giveCheck declared above give_loadout */
static int32_t s_wsQuiet, s_wsGiven; /* M12i: weapon sync gives (quiet) */
static uint32_t s_wsFailed[16];
static unsigned s_wsFailN;
static uint32_t s_giveItem;
static uint64_t s_giveC3 = 1u | (UINT64_C(0xFFFFFFFF) << 32), s_giveC4 = UINT64_C(0xE4DF46D5) << 32, s_giveC5; /* M12j: test variants */
static int32_t s_supGiving;
static void inv_give(uint32_t item, int frame)
{
	char* why = "";
	uint32_t tok = give_token(&why);
	char* q = s_line;
	if (!tok) {
		q = put_s(q, "p2 inventory give: "); put_s(q, why);
		logline(s_line);
		return;
	}
	uint64_t task = nat_call(N_GIVE_ITEM_ASYNC, (uint64_t[]){s_ped[0], s_ped[1], 0, 0, item, s_giveC3, s_giveC4, s_giveC5, 0, tok}, 10);
	s_giveC3 = 1u | (UINT64_C(0xFFFFFFFF) << 32); s_giveC4 = UINT64_C(0xE4DF46D5) << 32; s_giveC5 = 0; /* back to the normal give */
	q = put_s(q, "p2 inventory give 0x"); q = put_x(q, item); q = put_s(q, " token "); q = put_d(q, (int)tok);
	q = put_s(q, " task 0x"); put_x(q, (uint32_t)task);
	logline(s_line);
	s_giveItem = item;
	s_giveCheck = frame + 20;
}
static void inv_give_check(int frame)
{
	if (!s_giveCheck || frame < s_giveCheck) return;
	s_giveCheck = 0;
	if (s_supGiving) { s_supGiving = 0; return; } /* M12j: a suppressor test: sup_check reports it */
	int has = (nat_call(N_HAS_PED_GOT_WEAPON, (uint64_t[]){s_ped[0], s_ped[1], s_giveItem, 0, 0}, 5) & 0xff) != 0;
	char* q = s_line;
	q = put_s(q, "p2 inventory give result: has it "); put_d(q, has);
	logline(s_line);
	if (s_wsQuiet) { /* M12i: weapon sync: no equip, no message */
		s_wsQuiet = 0;
		if (!has) { s_wsFailed[s_wsFailN++ % 16] = s_giveItem; return; }
		s_wsGiven++;
		uint32_t ammo2 = (uint32_t)nat_call(N_GET_AMMO_TYPE, (uint64_t[]){s_ped[0], s_ped[1], s_giveItem}, 3);
		if (ammo2) {
			int32_t mx[4] __attribute__((aligned(16))) = {0, 0, 0, 0};
			nat_call(N_GET_MAX_AMMO, (uint64_t[]){s_ped[0], s_ped[1], (uint64_t)(uintptr_t)mx, s_giveItem}, 4);
			if (mx[0] <= 0) mx[0] = 9999;
			nat_call(N_SET_AMMO_BY_TYPE, (uint64_t[]){s_ped[0], s_ped[1], ammo2, (uint64_t)mx[0], 0}, 5);
		}
		return;
	}
	if (!has) { say("Player 2: the game did not give the gun (see log)"); return; }
	uint32_t ammo = (uint32_t)nat_call(N_GET_AMMO_TYPE, (uint64_t[]){s_ped[0], s_ped[1], s_giveItem}, 3);
	if (ammo) {
		int32_t mx[4] __attribute__((aligned(16))) = {0, 0, 0, 0};
		nat_call(N_GET_MAX_AMMO, (uint64_t[]){s_ped[0], s_ped[1], (uint64_t)(uintptr_t)mx, s_giveItem}, 4);
		if (mx[0] <= 0) mx[0] = 9999;
		nat_call(N_SET_AMMO_BY_TYPE, (uint64_t[]){s_ped[0], s_ped[1], ammo, (uint64_t)mx[0], 0}, 5);
	}
	nat_call(N_SET_CURRENT_PED_WEAPON, (uint64_t[]){s_ped[0], s_ped[1], s_giveItem, 1, 0, 0, 0, 0}, 8);
	s_ownGun = s_giveItem;
	say("Player 2 has a pistol");
}

/* M8f: synchronous line test (map + objects), returns 1 and the hit point if something is in the way */
static int ray_hit(float ax, float ay, float az, float bx, float by, float bz, const uint64_t* ignore, float* at)
{
	int32_t h = (int32_t)nat_call(N_SHAPE_TEST_LOS_SYNC, (uint64_t[]){vxy(ax, ay), fslot(az), vxy(bx, by), fslot(bz), 1 | 16 | 64 | 256, /* M8h: + glass, foliage */
	                                                                  ignore[0], ignore[1], 7}, 8);
	uint64_t hit[2] __attribute__((aligned(16))) = {0, 0}, end[2] __attribute__((aligned(16))) = {0, 0};
	uint64_t nrm[2] __attribute__((aligned(16))) = {0, 0}, ent[2] __attribute__((aligned(16))) = {0, 0};
	uint32_t st = (uint32_t)nat_call(N_GET_SHAPE_TEST_RESULT, (uint64_t[]){(uint64_t)(uint32_t)h, (uint64_t)(uintptr_t)hit,
	              (uint64_t)(uintptr_t)end, (uint64_t)(uintptr_t)nrm, (uint64_t)(uintptr_t)ent, 0}, 6);
	if (st != 2 || !(hit[0] & 0xff)) return 0;
	if (at) { float* e = (float*)end; at[0] = e[0]; at[1] = e[1]; at[2] = e[2]; }
	return 1;
}

/* M8f: Square = jump, or climb / vault when something is right in front of him (fence, gate, wall, low roof):
 * two line tests 1.4 m ahead along his facing, at knee and chest height */
static int32_t s_climbCheck;
static float s_climbTo[3];
static int32_t s_climbCheck2, s_climbState, s_climbAt, s_climbBoost;
static float s_climbHit[2], s_climbU[2], s_climbAp[2], s_climbHd;
static int p2_airborne(void)
{
	return (nat_call(N_IS_PED_JUMPING, (uint64_t[]){s_ped[0], s_ped[1]}, 2) & 0xff) ||
	       (nat_call(N_IS_ENTITY_IN_AIR, (uint64_t[]){s_ped[0], s_ped[1]}, 2) & 0xff) ||
	       (nat_call(N_IS_PED_FALLING, (uint64_t[]){s_ped[0], s_ped[1]}, 2) & 0xff) ||
	       (nat_call(N_IS_PED_CLIMBING, (uint64_t[]){s_ped[0], s_ped[1]}, 2) & 0xff) ||
	       (nat_call(N_IS_PED_VAULTING, (uint64_t[]){s_ped[0], s_ped[1]}, 2) & 0xff);
}
static void p2_jump_or_climb(int frame)
{
	/* M8g: no new jump while one is going (spamming Square stacked jumps in the air: the moon jump) */
	if (frame < s_jumpUntil || p2_airborne()) return;
	NativeVector3 c = coords(s_ped);
	NativeVector3 fw = nat_vec3(N_GET_ENTITY_FORWARD_VECTOR, (uint64_t[]){s_ped[0], s_ped[1], 0}, 3);
	float l = fw.x * fw.x + fw.y * fw.y;
	__asm__("sqrtss %1, %0" : "=x"(l) : "x"(l));
	if (l < 0.1f) { fw.x = 0.0f; fw.y = 1.0f; l = 1.0f; }
	/* M8h: 1.8 m ahead, three heights (shin, waist, chest), and fences / hedges / glass count too */
	float ux = fw.x / l, uy = fw.y / l, fx = ux * 1.8f, fy = uy * 1.8f, hp[3];
	int knee = ray_hit(c.x, c.y, c.z - 0.6f, c.x + fx, c.y + fy, c.z - 0.6f, s_ped, hp);
	if (!knee) knee = ray_hit(c.x, c.y, c.z - 0.2f, c.x + fx, c.y + fy, c.z - 0.2f, s_ped, hp);
	int chest = knee ? 0 : ray_hit(c.x, c.y, c.z + 0.4f, c.x + fx, c.y + fy, c.z + 0.4f, s_ped, hp);
	float hd2 = 0.0f;
	if (knee || chest) { /* aim 1.3 m past the obstacle */
		float hx = hp[0] - c.x, hy = hp[1] - c.y;
		hd2 = hx * hx + hy * hy;
		__asm__("sqrtss %1, %0" : "=x"(hd2) : "x"(hd2));
		s_climbTo[0] = c.x + ux * (hd2 + 1.3f);
		s_climbTo[1] = c.y + uy * (hd2 + 1.3f);
		s_climbTo[2] = c.z;
		s_climbHit[0] = hp[0]; s_climbHit[1] = hp[1];
		s_climbU[0] = ux; s_climbU[1] = uy;
		/* M9f: walk up to 0.45 m from it first (the climb task did nothing from 1-1.8 m away) */
		s_climbAp[0] = c.x + ux * (hd2 > 0.45f ? hd2 - 0.45f : 0.0f);
		s_climbAp[1] = c.y + uy * (hd2 > 0.45f ? hd2 - 0.45f : 0.0f);
	}
	float hit[3] = {0, 0, 0};
	if (knee || chest) {
		/* M8g: face the obstacle square on, then the climb task (p1 TRUE); 15 frames later we look whether he
		 * climbs or vaults, and if not, a jump forward so a low fence is still hopped */
		(void)hit;
		float hd = atan2_deg(-fx, fy);
		if (hd < 0) hd += 360.0f;
		ped_heading(hd);
		s_climbHd = hd;
		if (hd2 > 0.6f) { move_task(s_faceMode, s_climbAp[0], s_climbAp[1], c.z, 1.2f, hd); s_climbState = 1; }
		else { nat_call(N_TASK_CLIMB, (uint64_t[]){s_ped[0], s_ped[1], 1}, 3); s_climbState = 2; }
		s_climbAt = frame;
		s_jumpUntil = frame + 150;
		char* q = s_line;
		q = put_s(q, "p2 climb (knee "); q = put_d(q, knee); q = put_s(q, " chest "); q = put_d(q, chest); put_s(q, ")");
		logline(s_line);
	} else {
		nat_call(N_TASK_JUMP, (uint64_t[]){s_ped[0], s_ped[1], 0, 0, 0, 0, 0, 0}, 8);
		s_jumpUntil = frame + 24;
		int sx = (int)(s_w1[s_p2] & 0xff) - 128, sy = 128 - (int)((s_w1[s_p2] >> 8) & 0xff);
		if (sx * sx + sy * sy > 60 * 60) { /* M9g: moving: the same push as a climb, so a fence the rays miss is still cleared */
			s_climbU[0] = ux; s_climbU[1] = uy;
			s_climbHit[0] = c.x + ux * 0.8f; s_climbHit[1] = c.y + uy * 0.8f;
			s_climbHd = atan2_deg(-ux, uy);
			s_climbState = 3; s_climbAt = frame; s_climbBoost = 0;
			logline("p2 jump (moving: push)");
		} else logline("p2 jump");
	}
}

/* M9f: approach (1) -> the game's climb task (2) -> if it does nothing, a jump with a forward-and-up push while he is
 * in the air (3), the push carries him over fences up to ~1.3 m -> watch (4): log whether he got to the far side */
static void climb_state(int frame)
{
	if (!s_climbState) return;
	NativeVector3 c = coords(s_ped);
	if (s_climbState == 1) {
		float ex = c.x - s_climbAp[0], ey = c.y - s_climbAp[1];
		if (ex * ex + ey * ey < 0.12f || frame - s_climbAt > 40) {
			ped_heading(s_climbHd);
			nat_call(N_TASK_CLIMB, (uint64_t[]){s_ped[0], s_ped[1], 1}, 3);
			s_climbState = 2;
			s_climbAt = frame;
		}
		return;
	}
	if (s_climbState == 2) {
		if (frame - s_climbAt < 12) return;
		int cl = (nat_call(N_IS_PED_CLIMBING, (uint64_t[]){s_ped[0], s_ped[1]}, 2) & 0xff) != 0;
		int va = (nat_call(N_IS_PED_VAULTING, (uint64_t[]){s_ped[0], s_ped[1]}, 2) & 0xff) != 0;
		char* q = s_line;
		q = put_s(q, "p2 climb task: climbing "); q = put_d(q, cl); q = put_s(q, " vaulting "); put_d(q, va);
		logline(s_line);
		if (cl || va) { s_climbState = 4; s_climbAt = frame; return; }
		ped_heading(s_climbHd);
		nat_call(N_TASK_JUMP, (uint64_t[]){s_ped[0], s_ped[1], 0, 0, 0, 0, 0, 0}, 8);
		s_climbState = 3;
		s_climbAt = frame;
		s_climbBoost = 0;
		return;
	}
	if (s_climbState == 3) {
		int air = (nat_call(N_IS_ENTITY_IN_AIR, (uint64_t[]){s_ped[0], s_ped[1]}, 2) & 0xff) ||
		          (nat_call(N_IS_PED_JUMPING, (uint64_t[]){s_ped[0], s_ped[1]}, 2) & 0xff);
		if (!s_climbBoost && (air || frame - s_climbAt >= 8)) {
			ped_velocity(s_climbU[0] * 3.2f, s_climbU[1] * 3.2f, 4.2f);
			s_climbBoost = frame;
		} else if (s_climbBoost && frame - s_climbBoost < 6)
			ped_velocity(s_climbU[0] * 3.2f, s_climbU[1] * 3.2f, frame - s_climbBoost < 3 ? 4.2f : 1.5f); /* keep it for a few frames */
		if (frame - s_climbAt > 14) { s_climbState = 4; s_climbAt = frame; }
		return;
	}
	if (frame - s_climbAt < 45) return;
	float past = (c.x - s_climbHit[0]) * s_climbU[0] + (c.y - s_climbHit[1]) * s_climbU[1];
	char* q = s_line;
	q = put_s(q, "p2 climb result: "); q = put_s(q, past > 0.2f ? "over (" : "not over ("); q = put_f(q, past); put_s(q, " m past)");
	logline(s_line);
	s_climbState = 0;
	s_jumpUntil = frame + 6;
}

static void climb_check(int frame)
{
	climb_state(frame); /* M9f */
	if (s_climbCheck2 && frame >= s_climbCheck2) {
		s_climbCheck2 = 0;
		NativeVector3 c = coords(s_ped);
		float dx = s_climbTo[0] - c.x, dy = s_climbTo[1] - c.y;
		char* q = s_line;
		q = put_s(q, "p2 climb result: climbing "); q = put_d(q, (int)(nat_call(N_IS_PED_CLIMBING, (uint64_t[]){s_ped[0], s_ped[1]}, 2) & 0xff));
		q = put_s(q, " vaulting "); q = put_d(q, (int)(nat_call(N_IS_PED_VAULTING, (uint64_t[]){s_ped[0], s_ped[1]}, 2) & 0xff));
		q = put_s(q, " left to go "); put_f(q, dx * dx + dy * dy);
		logline(s_line);
	}
	if (!s_climbCheck || frame < s_climbCheck) return;
	s_climbCheck = 0;
	int cl = (nat_call(N_IS_PED_CLIMBING, (uint64_t[]){s_ped[0], s_ped[1]}, 2) & 0xff) != 0;
	int va = (nat_call(N_IS_PED_VAULTING, (uint64_t[]){s_ped[0], s_ped[1]}, 2) & 0xff) != 0;
	char* q = s_line;
	q = put_s(q, "p2 climb check: climbing "); q = put_d(q, cl); q = put_s(q, " vaulting "); put_d(q, va);
	logline(s_line);
	if (!cl && !va) {
		/* M8h: the climb task did nothing (M8g): walk to a point just past it with the game's navmesh task, which
		 * plans climb-overs and vaults itself; drive() holds off for ~3 s unless that's done */
		nat_call(N_TASK_GO_ANY_MEANS, (uint64_t[]){s_ped[0], s_ped[1], vxy(s_climbTo[0], s_climbTo[1]), fslot(s_climbTo[2]),
		                                           fslot(2.0f), 0, 0, 0, 0, fslot(0.0f)}, 10);
		s_jumpUntil = frame + 90;
		s_climbCheck2 = frame + 45;
		logline("p2 climb: navmesh over");
	}
}

/* M8f: Circle = fight the nearest NPC within 4 m and keep fighting like a player would: the combat task runs on
 * (no time limit now: M6d passed 4000 in its third int, which cut it to about one hit), is given again when it
 * ends while the target is still up, and moves to the next NPC within 4 m when the target is down. 3 s after the
 * last Circle press, or as soon as the stick moves, he stops. */
static uint64_t s_mTarget[2];
static int32_t s_meleeUntil, s_meleeTask, s_meleeLog;
static void melee_tick(int frame, int circle, int stick)
{
	if (circle) s_meleeUntil = frame + 90;
	if (!s_meleeUntil) return;
	if (stick || frame >= s_meleeUntil) { s_meleeUntil = 0; s_mTarget[0] = s_mTarget[1] = 0; return; }
	NativeVector3 c = coords(s_ped);
	int retarget = !ent_nonzero(s_mTarget) || (nat_call(N_IS_ENTITY_DEAD, (uint64_t[]){s_mTarget[0], s_mTarget[1]}, 2) & 0xff);
	if (!retarget) {
		NativeVector3 t = coords(s_mTarget);
		float dx = t.x - c.x, dy = t.y - c.y;
		retarget = dx * dx + dy * dy > 36.0f;
	}
	if (retarget) {
		uint64_t t[2] = {0, 0};
		float d = 0.0f;
		if (!nearest_npc(c.x, c.y, c.z, 4.0f, t, &d)) {
			if (circle) say("Player 2: nobody within 4 m");
			s_mTarget[0] = s_mTarget[1] = 0;
			return;
		}
		s_mTarget[0] = t[0];
		s_mTarget[1] = t[1];
		s_meleeTask = -1000;
		char* q = s_line;
		q = put_s(q, "Player 2: fighting NPC at "); q = put_f(q, d); put_s(q, " m");
		say(s_line);
	}
	/* M8g: each Circle press = a fresh attack at once (turned to face the target), like a player's swing;
	 * between presses the fight carries on and is renewed if it ends */
	if (circle) {
		NativeVector3 t = coords(s_mTarget);
		float hd = atan2_deg(-(t.x - c.x), t.y - c.y);
		if (hd < 0) hd += 360.0f;
		ped_heading(hd);
		nat_call(N_TASK_COMBAT, (uint64_t[]){s_ped[0], s_ped[1], s_mTarget[0], s_mTarget[1], 0, 0, 0, 0}, 8);
		s_meleeTask = frame;
		s_moving = 0;
		if (frame - s_meleeLog >= 30) {
			s_meleeLog = frame;
			char* q = s_line;
			q = put_s(q, "p2 swing, in melee "); put_d(q, (int)(nat_call(N_IS_PED_IN_MELEE_COMBAT, (uint64_t[]){s_ped[0], s_ped[1]}, 2) & 0xff));
			logline(s_line);
		}
		return;
	}
	if (frame - s_meleeTask >= 30 &&
	    (s_meleeTask < 0 || !(nat_call(N_IS_PED_IN_COMBAT, (uint64_t[]){s_ped[0], s_ped[1], s_mTarget[0], s_mTarget[1]}, 4) & 0xff))) {
		nat_call(N_TASK_COMBAT, (uint64_t[]){s_ped[0], s_ped[1], s_mTarget[0], s_mTarget[1], 0, 0, 0, 0}, 8);
		s_meleeTask = frame;
		s_moving = 0;
	}
}

/* M8e: Friendzone's guardWheel. While player 2 drives, the car is locked to the game's own entry for players (so
 * Lucia's Triangle can't pull him out); Lucia getting in beside it is put in a passenger seat instead. If she still
 * ends up at the wheel, both pull-out tasks are cleared and the two are swapped back (at most 3 times in 15 s).
 * Bikes are left alone (one back seat: the game slides the passenger forward). */
static uint64_t s_gCar[2];
static int32_t s_gGroup;
static int32_t s_gLockAt, s_gDriveAt, s_gRepairUntil, s_gRepairs, s_gRepairsFrom, s_gEnterAt, s_gLogAt;
static void guard_lock(int on)
{
	nat_call(N_SET_VEHICLE_DOORS_LOCKED, (uint64_t[]){s_gCar[0], s_gCar[1], (uint64_t)(on ? 2 : 1)}, 3);
	nat_call(N_LOCK_FOR_ALL_PLAYERS, (uint64_t[]){s_gCar[0], s_gCar[1], (uint64_t)on}, 3);
	nat_call(N_DONT_ALLOW_PLAYER_ENTER, (uint64_t[]){s_gCar[0], s_gCar[1], (uint64_t)on}, 3);
}
static int guard_put_passenger(const uint64_t* ped)
{
	int maxp = (int)(uint32_t)nat_call(N_MAX_PASSENGERS, (uint64_t[]){s_gCar[0], s_gCar[1]}, 2);
	if (maxp < 1 || maxp > 15) maxp = 3;
	for (int seat = 0; seat < maxp; ++seat) {
		if (!(nat_call(N_IS_SEAT_FREE, (uint64_t[]){s_gCar[0], s_gCar[1], (uint64_t)(int64_t)seat, 0}, 4) & 0xff)) continue;
		nat_call(N_SET_PED_INTO_VEHICLE2, (uint64_t[]){ped[0], ped[1], s_gCar[0], s_gCar[1], (uint64_t)(int64_t)seat}, 5);
		return seat;
	}
	return -2;
}
static void guard_wheel(int frame, int p1tri)
{
	int p2drives = s_inVeh && s_seat == -1 && !s_leaving;
	if (p2drives && !same2(s_gCar, s_veh)) {
		if (ent_nonzero(s_gCar)) guard_lock(0);
		s_gCar[0] = s_veh[0];
		s_gCar[1] = s_veh[1];
		s_gLockAt = -1000;
		int maxp = (int)(uint32_t)nat_call(N_MAX_PASSENGERS, (uint64_t[]){s_gCar[0], s_gCar[1]}, 2);
		if (maxp <= 1) { s_gCar[0] = s_gCar[1] = 0; return; } /* bike */
	}
	if (!ent_nonzero(s_gCar)) return;
	if (p2drives) s_gDriveAt = frame;
	/* M9a: while he drives, he is a member of player 1's group: the game seats a player as a passenger next to her own
	 * group member at the wheel instead of pulling him out (Jason, a story character, already gets that) */
	int p1close = 0;
	if (p2drives) {
		NativeResult mc = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
		NativeVector3 pa = coords(mc.slot), pb = coords(s_veh);
		float ddx = pa.x - pb.x, ddy = pa.y - pb.y;
		p1close = ddx * ddx + ddy * ddy < 100.0f; /* M11d: within 10 m */
	}
	if (p2drives && s_gGroup && !p1close) { /* M11d: alone at the wheel: out of her group, or he gets out to follow her */
		nat_call(N_REMOVE_PED_FROM_GROUP, (uint64_t[]){s_ped[0], s_ped[1]}, 2);
		s_gGroup = 0;
		logline("p2 left player 1's group (she is away from the car)");
	}
	if (p2drives && !s_gGroup && p1close) {
		NativeResult me0 = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
		NativeResult g = nat_result(N_GET_PED_GROUP_INDEX, (uint64_t[]){me0.slot[0], me0.slot[1]}, 2);
		if (ent_nonzero(g.slot)) {
			nat_call(N_SET_PED_AS_GROUP_MEMBER, (uint64_t[]){s_ped[0], s_ped[1], g.slot[0], g.slot[1]}, 4);
			s_gGroup = 1;
			logline("p2 joined player 1's group (driving)");
		}
	}
	if (s_leaving || (!p2drives && frame - s_gDriveAt > 120 && frame >= s_gRepairUntil)) { /* his choice, or gone a while */
		if (s_gGroup) { nat_call(N_REMOVE_PED_FROM_GROUP, (uint64_t[]){s_ped[0], s_ped[1]}, 2); s_gGroup = 0; logline("p2 left player 1's group"); }
		guard_lock(0);
		s_gCar[0] = s_gCar[1] = 0;
		return;
	}
	if (frame - s_gLockAt >= 30) { guard_lock(1); s_gLockAt = frame; } /* the game may undo it */
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	if (!ent_nonzero(me.slot)) return;
	NativeResult mv = veh_of(me.slot[0], me.slot[1], 0);
	int p1in = ent_nonzero(mv.slot);
	/* Lucia getting in beside it: straight into a passenger seat */
	NativeResult ent = nat_result(N_GET_VEHICLE_PED_IS_ENTERING, (uint64_t[]){me.slot[0], me.slot[1], 0}, 3);
	int entering = p1tri || same2(ent.slot, s_gCar) || (nat_call(N_IS_GETTING_INTO_VEHICLE, (uint64_t[]){me.slot[0], me.slot[1]}, 2) & 0xff); /* M8f: her Triangle */
	if (entering && !p1in && frame - s_gEnterAt > 45) {
		NativeVector3 a = coords(me.slot), c = coords(s_gCar);
		float dx = a.x - c.x, dy = a.y - c.y;
		if (dx * dx + dy * dy < 64.0f) {
			s_gEnterAt = frame;
			nat_call(N_CLEAR_TASKS_NOW, (uint64_t[]){me.slot[0], me.slot[1], 0, 0}, 4);
			int seat = guard_put_passenger(me.slot);
			char* q = s_line;
			q = put_s(q, "p2 drives: p1 put in seat "); put_d(q, seat);
			logline(s_line);
			if (seat >= 0) say("Player 2 is driving: player 1 rides along");
			return;
		}
	}
	/* Lucia at the wheel anyway: swap back for 4 s */
	NativeResult drv = nat_result(N_PED_IN_SEAT, (uint64_t[]){s_gCar[0], s_gCar[1], (uint64_t)(int64_t)-1, 0}, 4);
	if (same2(drv.slot, me.slot)) s_gRepairUntil = frame + 120;
	if (frame < s_gRepairUntil) {
		if (frame - s_gRepairsFrom > 450) { s_gRepairs = 0; s_gRepairsFrom = frame; }
		int p2wheel = same2(drv.slot, s_ped);
		int p1pass = p1in && same2(mv.slot, s_gCar) && !same2(drv.slot, me.slot);
		if ((!p2wheel || !p1pass) && (frame & 7) == 0) {
			if (s_gRepairs > 3) {
				logline("p2 wheel repair kept failing: player 1 keeps the wheel");
				guard_lock(0);
				s_gCar[0] = s_gCar[1] = 0;
				s_gRepairUntil = 0;
				return;
			}
			s_gRepairs++;
			nat_call(N_CLEAR_TASKS_NOW, (uint64_t[]){me.slot[0], me.slot[1], 0, 0}, 4);
			nat_call(N_CLEAR_TASKS_NOW, (uint64_t[]){s_ped[0], s_ped[1], 0, 0}, 4);
			if (same2(drv.slot, me.slot)) guard_put_passenger(me.slot); /* frees the wheel */
			nat_call(N_SET_PED_INTO_VEHICLE2, (uint64_t[]){s_ped[0], s_ped[1], s_gCar[0], s_gCar[1], (uint64_t)(int64_t)-1}, 5);
			if (!(p1in && same2(mv.slot, s_gCar))) guard_put_passenger(me.slot);
			s_veh[0] = s_gCar[0]; s_veh[1] = s_gCar[1];
			s_seat = -1; s_inVeh = 1; s_entering = 0; s_leaving = 0;
			if (frame - s_gLogAt >= 30) {
				s_gLogAt = frame;
				NativeResult d2 = nat_result(N_PED_IN_SEAT, (uint64_t[]){s_gCar[0], s_gCar[1], (uint64_t)(int64_t)-1, 0}, 4);
				char* q = s_line;
				q = put_s(q, "p2 wheel repair: p2 at wheel "); put_d(q, same2(d2.slot, s_ped));
				logline(s_line);
			}
		}
	}
}

/* M8b: player 2 got in first and drives. When player 1 starts getting into that car, player 1 is sent to a free
 * passenger seat (the game's enter task on player 1, so she walks round and opens the door); if she is still not in
 * after 4 s, she is put in that seat. Player 2 can't be dragged out meanwhile. */
static int32_t s_p1Redirect, s_p1Seat;
__attribute__((unused)) static void p1_to_passenger(int frame)
{
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	if (!ent_nonzero(me.slot)) return;
	if (s_p1Redirect) {
		NativeResult in = veh_of(me.slot[0], me.slot[1], 0);
		if (in.slot[0] == s_veh[0] && in.slot[1] == s_veh[1]) { s_p1Redirect = 0; logline("p2 drives, p1 in as passenger"); return; }
		if (frame - s_p1Redirect > 120) {
			nat_call(N_SET_PED_INTO_VEHICLE2, (uint64_t[]){me.slot[0], me.slot[1], s_veh[0], s_veh[1], (uint64_t)(int64_t)s_p1Seat}, 5);
			s_p1Redirect = 0;
			logline("p2 drives, p1 put in the passenger seat");
		}
		return;
	}
	NativeResult ent = nat_result(N_GET_VEHICLE_PED_IS_ENTERING, (uint64_t[]){me.slot[0], me.slot[1], 0}, 3);
	if (ent.slot[0] != s_veh[0] || ent.slot[1] != s_veh[1]) return;
	uint64_t cp[2] = {s_veh[0], s_veh[1]};
	uintptr_t vp = ((uintptr_t (*)(void*))GAME_ENTITY_FROM_HANDLE)(cp);
	int seat = vp ? (int)free_seat((intptr_t)vp, 1, 0) : 0;
	if (seat == -99 || seat < 0) seat = 0;
	s_p1Seat = seat;
	nat_call(N_CLEAR_PED_TASKS, (uint64_t[]){me.slot[0], me.slot[1], 0, 0}, 4);
	nat_call(N_TASK_ENTER_VEHICLE2, (uint64_t[]){me.slot[0], me.slot[1], s_veh[0], s_veh[1], 10000, (uint64_t)(int64_t)seat, fslot(2.0f), 1}, 8);
	s_p1Redirect = frame;
	say("Player 2 is driving: player 1 rides along");
}

/* M4c: nearest vehicle to (x,y,z) within max_d, walking the vehicle pool exactly like the menu's
 * vehicle_at() (runtime.c): position = +0x70/+0x74 plus int16 sector * 32 at +0x7c/+0x7e, z +0x78 */
static int nearest_vehicle(float px, float py, float pz, float max_d, uint64_t* out, float* out_d)
{
	uintptr_t pool = *(uintptr_t*)GAME_VEHICLE_POOL;
	if (!pool || !*(uintptr_t*)(pool + 0x20)) return 0;
	uintptr_t entity = *(uintptr_t*)pool, flags = *(uintptr_t*)(pool + 0x20);
	uint32_t count = *(uint32_t*)(pool + 12), stride = *(uint32_t*)(pool + 8);
	uintptr_t best = 0;
	float best_d = max_d * max_d;
	for (uint32_t i = 0; i < count; ++i, entity += stride) {
		if ((~*(uint32_t*)(flags + 4 * i) & 0x1ffff) || *(uint8_t*)(entity + 0x30) != 2) continue;
		float x = *(float*)(entity + 0x70) + (float)*(int16_t*)(entity + 0x7c) * 32.0f - px;
		float y = *(float*)(entity + 0x74) + (float)*(int16_t*)(entity + 0x7e) * 32.0f - py;
		float z = *(float*)(entity + 0x78) - pz;
		float d = x * x + y * y + z * z;
		if (d < best_d) { best_d = d; best = entity; }
	}
	if (!best) return 0;
	Entity h = {{0, 0}};
	((void (*)(uintptr_t, Entity*, int))GAME_HANDLE_FROM_ENTITY)(best, &h, 2);
	out[0] = h.slot[0];
	out[1] = h.slot[1];
	__asm__("sqrtss %1, %0" : "=x"(best_d) : "x"(best_d));
	*out_d = best_d;
	return (h.slot[0] | h.slot[1]) != 0;
}

/* M4: Triangle = get into player 1's car (or the one he last left, if within 15 m), or get out */
static void vehicle_button(int frame)
{
	char* p = s_line;
	if (s_inVeh && !s_leaving) {
		/* M7: the game's leave-vehicle task; the teleport below stays as the fallback (Triangle again) */
		nat_call(N_TASK_LEAVE_ANY_VEHICLE, (uint64_t[]){s_ped[0], s_ped[1], 0, 0}, 4);
		s_leaving = frame;
		say("Player 2: getting out");
		return;
	}
	if (s_inVeh) {
		/* get out: no leave-vehicle task known yet, so teleport him 2.5 m out on his side of the car */
		NativeVector3 pc = coords(s_ped), vc = coords(s_veh);
		float dx = pc.x - vc.x, dy = pc.y - vc.y, l = dx * dx + dy * dy;
		__asm__("sqrtss %1, %0" : "=x"(l) : "x"(l));
		if (l < 0.2f) { dx = 1.0f; dy = 0.0f; } else { dx /= l; dy /= l; }
		ped_place(vc.x + dx * 2.5f, vc.y + dy * 2.5f, vc.z + 0.5f, 0);
		NativeResult still = veh_of(s_ped[0], s_ped[1], 0);
		s_inVeh = ent_nonzero(still.slot);
		s_entering = 0;
		say(s_inVeh ? "Player 2: could not get out (still in the car)" : "Player 2 got out");
		return;
	}
	if (s_entering) { s_entering = 0; say("Player 2: cancelled getting in"); return; }
	NativeResult pr = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	NativeResult v = veh_of(pr.slot[0], pr.slot[1], 0);
	const char* which = "player 1's car";
	float vd = 0.0f;
	if (!ent_nonzero(v.slot)) {
		/* M4c: any car within 12 m of Jason */
		NativeVector3 a = coords(s_ped);
		which = "the nearest car";
		if (!nearest_vehicle(a.x, a.y, a.z, 12.0f, v.slot, &vd)) v.slot[0] = v.slot[1] = 0;
	}
	if (!ent_nonzero(v.slot)) { say("Player 2: no car within 12 m"); return; }
	if (vd > 0.0f) { /* M8: player 1 next to it (6 m) or getting into it: it's player 1's car, take a passenger seat */
		NativeResult ent = nat_result(N_GET_VEHICLE_PED_IS_ENTERING, (uint64_t[]){pr.slot[0], pr.slot[1], 0}, 3);
		NativeVector3 c1 = coords(pr.slot), cv = coords(v.slot);
		float ex = c1.x - cv.x, ey = c1.y - cv.y;
		(void)ex; (void)ey; /* M8b: first one in drives: passenger only if player 1 is already getting into it */
		if (ent.slot[0] == v.slot[0] && ent.slot[1] == v.slot[1]) { vd = 0.0f; which = "player 1's car"; }
	}
	s_veh[0] = v.slot[0];
	s_veh[1] = v.slot[1];
	/* M4d: seat for the warp fallback: player 1's car = a free passenger seat, other cars = driver (-1) */
	{
		uint64_t copy[2] = {s_veh[0], s_veh[1]};
		uintptr_t vp = ((uintptr_t (*)(void*))GAME_ENTITY_FROM_HANDLE)(copy);
		int passenger = vd == 0.0f; /* vd stays 0 only for player 1's car */
		s_seat = vp ? (int)free_seat((intptr_t)vp, passenger, 0) : (passenger ? 0 : -1);
		if (s_seat == -99) s_seat = passenger ? 0 : -1;
	}
	s_warped = 0;
	/* M7: unlock (parked cars are often locked), then the real TASK_ENTER_VEHICLE (B92F6357): the old 0x6ee1070
	 * is a different native, which is why he walked into the door. Driver's seat: flags 1|8 (resume, jack). */
	nat_call(N_SET_VEHICLE_DOORS_LOCKED, (uint64_t[]){s_veh[0], s_veh[1], 1}, 3);
	s_walkRound = 0;
	if (s_seat != -1) { /* M9e: going in as a passenger from the driver's side pulled player 1 out: walk round first */
		NativeVector3 cv = coords(s_veh), pc = coords(s_ped);
		NativeVector3 fw = nat_vec3(N_GET_ENTITY_FORWARD_VECTOR, (uint64_t[]){s_veh[0], s_veh[1], 0}, 3);
		float rx = fw.y, ry = -fw.x; /* the car's right = passenger side */
		if ((pc.x - cv.x) * rx + (pc.y - cv.y) * ry < 0.3f) {
			s_walkTo[0] = cv.x + rx * 2.2f;
			s_walkTo[1] = cv.y + ry * 2.2f;
			s_walkTo[2] = cv.z;
			nat_call(N_TASK_GO_ANY_MEANS, (uint64_t[]){s_ped[0], s_ped[1], vxy(s_walkTo[0], s_walkTo[1]), fslot(s_walkTo[2]),
			                                           fslot(1.6f), 0, 0, 0, 0, fslot(0.0f)}, 10);
			s_walkRound = frame;
			logline("p2 walking round to the passenger side");
		}
	}
	if (!s_walkRound)
		nat_call(N_TASK_ENTER_VEHICLE2, (uint64_t[]){s_ped[0], s_ped[1], s_veh[0], s_veh[1], 10000, (uint64_t)(int64_t)s_seat,
		                                            fslot(2.0f), 1}, 8); /* M7b: flag 1 only (1|8 got him in instantly, no walk-up) */
	s_entering = 1;
	s_enterFrame = frame;
	s_moving = 0;
	p = put_s(p, "Player 2: getting into "); p = put_s(p, which); p = put_s(p, s_seat == -1 ? " (driver)" : " (passenger)");
	if (vd > 0.0f) { p = put_s(p, " ("); p = put_f(p, vd); put_s(p, " m)"); }
	say(s_line);
}

/* M9j: who the Outfit Changer / Wardrobe dress: player 2 while the menu toggle is on and he is out */
extern volatile int32_t g_duoWear;
int duo_wear_ped(uint64_t* out)
{
	if (!g_duoWear || !ped_alive_handle() || s_parked) return 0;
	out[0] = s_ped[0];
	out[1] = s_ped[1];
	return 1;
}
static int32_t s_wearSaid;

/* ---- M11: swap who is the real player. The game's player becomes player 2's character (CHANGE_PLAYER_PED, the
 * same call the Model Changer uses), and the game reads player 2's DualSense as its own pad (pad.c swaps the two
 * controllers in the game's pad callback). Player 1's character becomes the puppet, driven by player 1's pad
 * through all the usual player 2 code (s_ped / s_p2 swap roles). Shared camera and lock-on hip fire carry on for
 * whoever is which. Only on foot; spawn / hide / model changes swap back first. ---- */
extern volatile int32_t g_duoSwapReq, g_padSwap, g_swapHandle;
static int32_t s_autoSw, s_autoSince; /* M12c: swapped by auto_swap (only those are undone automatically) */
extern volatile int32_t g_duoAutoSwap;
static void story_find_for_puppet(void)
{
	static const uint32_t kChars[2] = {CHAR_JASON, CHAR_LUCIA};
	s_story = 0;
	s_storyPc[0] = s_storyPc[1] = 0;
	for (int i = 0; i < 2; ++i) {
		NativeResult pc = nat_result(N_PC_CREATE, (uint64_t[]){kChars[i]}, 1);
		if (!ent_nonzero(pc.slot) || !(nat_call(N_PC_VALID, (uint64_t[]){pc.slot[0], pc.slot[1]}, 2) & 0xff)) continue;
		NativeResult pp = nat_result(N_PC_PED, (uint64_t[]){pc.slot[0], pc.slot[1]}, 2);
		if (same2(pp.slot, s_ped)) {
			s_story = 1;
			s_storyPc[0] = pc.slot[0]; s_storyPc[1] = pc.slot[1];
			story_lock();
			return;
		}
	}
}
static int do_swap(int frame)
{
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	if (!ped_alive_handle() || s_parked || s_spawning || !ent_nonzero(me.slot)) { say("Swap: player 2 has to be out first"); return 0; }
	if (s_entering || s_leaving) { say("Swap: wait until he is in or out of the car"); return 0; } /* M11d: cars are fine now */
	/* M11d: undo the wheel guard (car locked for players, group) before the roles change */
	if (ent_nonzero(s_gCar)) { guard_lock(0); s_gCar[0] = s_gCar[1] = 0; }
	if (s_gGroup) { nat_call(N_REMOVE_PED_FROM_GROUP, (uint64_t[]){s_ped[0], s_ped[1]}, 2); s_gGroup = 0; }
	if ((nat_call(N_IS_SCREEN_FADED_OUT, NULL, 0) & 0xff) || (nat_call(N_IS_SWITCH_IN_PROGRESS, NULL, 0) & 0xff)) { say("Swap: not right now"); return 0; }
	if (s_story && ent_nonzero(s_storyPc)) nat_call(N_PC_RESUME, (uint64_t[]){s_storyPc[0], s_storyPc[1]}, 2); /* hand his story side back before he is the player */
	/* M11b: carried bags stay carried: no task clear on a ped that carries one; both carry states are logged */
	NativeResult c1 = nat_result(N_FIRST_CARRIED, (uint64_t[]){me.slot[0], me.slot[1]}, 2);
	NativeResult c2 = nat_result(N_FIRST_CARRIED, (uint64_t[]){s_ped[0], s_ped[1]}, 2);
	int seated = ent_nonzero(veh_of(s_ped[0], s_ped[1], 0).slot); /* M11d: a clear would throw him out of his seat */
	if (!seated && !ent_nonzero(c2.slot) && !att_count(s_ped)) nat_call(N_CLEAR_TASKS_NOW, (uint64_t[]){s_ped[0], s_ped[1], 0, 0}, 4);
	nat_call(N_BLOCK_EVENTS, (uint64_t[]){s_ped[0], s_ped[1], 0}, 3);
	uint64_t ch[6] = {0, s_ped[0], s_ped[1], 0, 0, 0};
	int ok = (int)(nat_call(NATIVE_CHANGE_PLAYER_PED, ch, 6) & 0xff);
	NativeResult now = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	char* q = s_line;
	q = put_s(q, "swap: change player ped rc "); q = put_d(q, ok); q = put_s(q, " player is the puppet now "); put_d(q, same2(now.slot, s_ped));
	logline(s_line);
	if (!same2(now.slot, s_ped)) {
		if (s_story) story_lock();
		say("Swap failed (the game refused)");
		return 0;
	}
	/* roles: the old player is the puppet now */
	uint64_t newPlayer[2] = {s_ped[0], s_ped[1]};
	{
		NativeResult a1 = nat_result(N_FIRST_CARRIED, (uint64_t[]){me.slot[0], me.slot[1]}, 2);
		NativeResult a2 = nat_result(N_FIRST_CARRIED, (uint64_t[]){newPlayer[0], newPlayer[1]}, 2);
		char* r = s_line;
		r = put_s(r, "swap: bags before p1 "); r = put_d(r, ent_nonzero(c1.slot)); r = put_s(r, " p2 "); r = put_d(r, ent_nonzero(c2.slot));
		r = put_s(r, " after p1 "); r = put_d(r, ent_nonzero(a1.slot)); r = put_s(r, " p2 "); r = put_d(r, ent_nonzero(a2.slot));
		r = put_s(r, " on backs p1 "); r = put_d(r, att_count(me.slot)); r = put_s(r, " p2 "); put_d(r, att_count(newPlayer));
		logline(s_line);
		/* dropped by the swap: carry it again */
		if (ent_nonzero(c1.slot) && !ent_nonzero(a1.slot)) bag_give(0, me.slot, c1.slot, "Bag kept through the swap");
		if (ent_nonzero(c2.slot) && !ent_nonzero(a2.slot)) bag_give(0, newPlayer, c2.slot, "Bag kept through the swap");
	}
	/* M11c: bags on a back stay on that character (the table keeps whose back), whoever is the player */
	s_ped[0] = me.slot[0]; s_ped[1] = me.slot[1];
	nat3(NATIVE_SET_ENTITY_INVINCIBLE, newPlayer[0], newPlayer[1], 0);
	int p1pre = real_idx(); /* M12k: the real player's controller before the swap */
	s_swapped = !s_swapped;
	if (s_swapped) {
		s_p2orig = s_p2;
		g_swapHandle = s_uh[s_p2orig];
		s_p2 = p1pre; /* M12g/M12k: player 1's controller now plays the puppet */
		g_padSwap = 1;
	} else {
		g_padSwap = 0;
		s_p2 = s_p2orig;
	}
	/* per-role state starts fresh; the new puppet's car and seat are read back (M11d) */
	s_inVeh = s_entering = 0;
	s_leaving = 0;
	{
		NativeResult pv = veh_of(s_ped[0], s_ped[1], 0);
		if (ent_nonzero(pv.slot)) {
			s_veh[0] = pv.slot[0]; s_veh[1] = pv.slot[1];
			s_inVeh = 1;
			s_seat = 0;
			for (int st = -1; st < 8; ++st) {
				NativeResult oc = nat_result(N_PED_IN_SEAT, (uint64_t[]){s_veh[0], s_veh[1], (uint64_t)(int64_t)st, 0}, 4);
				if (same2(oc.slot, s_ped)) { s_seat = st; break; }
			}
			nat_call(N_SET_VEHICLE_DOORS_LOCKED, (uint64_t[]){s_veh[0], s_veh[1], 1}, 3);
			char* r = s_line;
			r = put_s(r, "swap: puppet seated, seat "); put_d(r, s_seat);
			logline(s_line);
		}
	}
	s_moving = 0;
	s_r2Held = 0;
	s_sh[0].active = s_sh[1].active = 0;
	s_sh[0].lock[0] = s_sh[0].lock[1] = s_sh[1].lock[0] = s_sh[1].lock[1] = 0;
	g_duoMark[0].on = g_duoMark[1].on = 0;
	s_dAction = -99;
	story_find_for_puppet();
	p2_calm();
	nat3(NATIVE_SET_ENTITY_INVINCIBLE, s_ped[0], s_ped[1], 1);
	s_spawnFrame = frame;
	say(s_swapped ? "Swapped: player 2 is the real player now (L1+R1+Circle swaps back)"
	              : "Swapped back: player 1 is the real player again");
	return 1;
}

/* M12c: player 2 drives with the game's real controls: when he sits at the wheel and player 1 is a passenger in
 * the same car, the roles swap on their own (he becomes the real player, she the puppet passenger with her
 * drive-by); when either of them is out of that car again, they swap back. Manual swaps are never undone. */
static int auto_swap(int frame)
{
	if (!g_duoAutoSwap || !ent_nonzero(s_ped) || s_parked || s_spawning || s_entering || s_leaving) { s_autoSince = 0; return 0; }
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	if (!ent_nonzero(me.slot)) return 0;
	NativeResult vm = veh_of(me.slot[0], me.slot[1], 0), vp = veh_of(s_ped[0], s_ped[1], 0);
	int shared = ent_nonzero(vm.slot) && same2(vm.slot, vp.slot);
	int want = 0;
	if (!s_swapped && shared && s_inVeh && s_seat == -1) {
		NativeResult drv = nat_result(N_PED_IN_SEAT, (uint64_t[]){vp.slot[0], vp.slot[1], (uint64_t)(int64_t)-1, 0}, 4);
		want = same2(drv.slot, s_ped); /* he really is at the wheel, she is in a passenger seat */
	} else if (s_swapped && s_autoSw && !shared)
		want = 1;
	if (!want) { s_autoSince = 0; return 0; }
	if (!s_autoSince) { s_autoSince = frame; return 0; }
	if (frame - s_autoSince < 20) return 0; /* settled for ~2/3 s: not mid-animation */
	s_autoSince = 0;
	int was = s_swapped;
	if (!do_swap(frame)) return 0;
	s_autoSw = !was;
	logline(was ? "auto swap: out of the shared car, roles back" : "auto swap: player 2 at the wheel with player 1 aboard: he drives for real");
	say(was ? "Player 1 is the real player again" : "Player 2 drives (real controls)");
	return 1;
}

/* ---- M10: the real story character as player 2 (recipe from larp-gta6-coop: persistent-character handle, its
 * schedule paused and AI locked/off while he is ours, all of it given back when he is removed). Found by: each of
 * Jason's / Lucia's persistent characters whose ped is not player 1 (spawned if not out), else the game's
 * "secondary player ped". Fails (copy instead) if neither turns up within 5 s. ---- */
extern volatile int32_t g_duoStory;
static int32_t s_storyFail, s_storyAsked, s_storySaid = 1, s_watchAt, s_storyVisCheck, s_storyVisCheck2;
/* M12l: the game deletes the puppet when a player dies and respawns (seen while swapped: the redirect kept
 * one controller on the real player, the other steered nothing, and L1+R1+Triangle tried to swap back onto
 * the missing character). A puppet that is gone or dead for 15 frames is let go, and a new one is brought in
 * for the same controller once the real player is alive again; the swap (who is the real player) stays. */
static int32_t s_goneSince, s_respawnAt;
static int p2_gone_check(int frame)
{
	if (!ped_alive_handle() || s_spawning || s_parked) { s_goneSince = 0; return 0; }
	int gone = !ped_exists();
	if (!gone) gone = (nat_call(N_IS_ENTITY_DEAD, (uint64_t[]){s_ped[0], s_ped[1]}, 2) & 0xff) != 0;
	if (!gone) { s_goneSince = 0; return 0; }
	if (!s_goneSince) { s_goneSince = frame; return 0; }
	if (frame - s_goneSince < 15) return 0;
	s_goneSince = 0;
	if (ent_nonzero(s_gCar)) { guard_lock(0); s_gCar[0] = s_gCar[1] = 0; }
	s_gGroup = 0;
	if (s_story && ent_nonzero(s_storyPc) && ped_exists()) nat_call(N_PC_RESUME, (uint64_t[]){s_storyPc[0], s_storyPc[1]}, 2);
	s_story = 0;
	s_storyPc[0] = s_storyPc[1] = 0;
	s_ped[0] = s_ped[1] = 0;
	s_inVeh = s_entering = 0;
	s_leaving = 0;
	s_moving = 0;
	s_r2Held = 0;
	s_autoSw = 0;
	s_sh[1].active = 0;
	s_sh[1].lock[0] = s_sh[1].lock[1] = 0;
	g_duoMark[1].on = 0;
	s_dAction = -99;
	s_respawnAt = frame + 60;
	char* q = s_line;
	q = put_s(q, "p2 character gone (death / respawn), swapped "); put_d(q, s_swapped);
	logline(s_line);
	say("Player 2's character is gone (death or respawn): bringing them back...");
	return 1;
}

static int story_poll(int frame)
{
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	static const uint32_t kChars[2] = {CHAR_JASON, CHAR_LUCIA};
	if (frame == s_spawnFrame) s_storyAsked = 0;
	for (int i = 0; i < 2; ++i) {
		NativeResult pc = nat_result(N_PC_CREATE, (uint64_t[]){kChars[i]}, 1);
		if (!ent_nonzero(pc.slot) || !(nat_call(N_PC_VALID, (uint64_t[]){pc.slot[0], pc.slot[1]}, 2) & 0xff)) continue;
		NativeResult pp = nat_result(N_PC_PED, (uint64_t[]){pc.slot[0], pc.slot[1]}, 2);
		int exists = ent_nonzero(pp.slot) && (nat_call(N_DOES_ENTITY_EXIST, (uint64_t[]){pp.slot[0], pp.slot[1]}, 2) & 0xff);
		if (exists && same2(pp.slot, me.slot)) continue; /* that one is player 1 */
		if (!exists) {
			if (!(s_storyAsked & (1 << i))) {
				s_storyAsked |= 1 << i;
				nat_call(N_PC_SPAWN, (uint64_t[]){pc.slot[0], pc.slot[1]}, 2);
				char* q = s_line;
				q = put_s(q, "p2 story: spawning "); put_s(q, i ? "Lucia" : "Jason");
				logline(s_line);
			}
			continue;
		}
		s_ped[0] = pp.slot[0]; s_ped[1] = pp.slot[1];
		s_storyPc[0] = pc.slot[0]; s_storyPc[1] = pc.slot[1];
		char* q = s_line;
		q = put_s(q, "p2 story: using "); q = put_s(q, i ? "Lucia" : "Jason"); q = put_s(q, " (persistent character) after ");
		q = put_d(q, frame - s_spawnFrame); put_s(q, " frames");
		logline(s_line);
		return 1;
	}
	if (frame - s_spawnFrame >= 60) { /* the game's secondary player ped */
		NativeResult alt = nat_result(N_SECONDARY_PLAYER_PED, NULL, 0);
		if (ent_nonzero(alt.slot) && !same2(alt.slot, me.slot) &&
		    (nat_call(N_DOES_ENTITY_EXIST, (uint64_t[]){alt.slot[0], alt.slot[1]}, 2) & 0xff) &&
		    !(nat_call(N_IS_ENTITY_DEAD, (uint64_t[]){alt.slot[0], alt.slot[1]}, 2) & 0xff)) {
			s_ped[0] = alt.slot[0]; s_ped[1] = alt.slot[1];
			logline("p2 story: using the secondary player ped (no persistent-character handle)");
			return 1;
		}
	}
	return frame - s_spawnFrame > 150 ? -1 : 0;
}
/* every second: the story can quietly undo our settings; and if player 1 switched INTO player 2's character, let
 * him go at once (she now is that ped) */
/* ---- M12i: no friendly fire between the two characters ----
 * Each character can't be damaged by the other's relationship group (they share player 1's group), and as a backstop
 * any health one loses to the other is put straight back (HAS_ENTITY_BEEN_DAMAGED_BY_ENTITY, then the flag cleared). */
#define N_SET_ENTITY_HEALTH_VI 0x6f5e690u  /* 742054EA SET_ENTITY_HEALTH(entity, int, Entity killer, BOOL, BOOL) */
#define N_DAMAGED_BY_ENTITY 0x6f6fcf0u     /* EEBC5379 HAS_ENTITY_BEEN_DAMAGED_BY_ENTITY(e, by, BOOL, BOOL) */
#define N_CLEAR_LAST_DAMAGE 0x6f6dc80u     /* B23102F0 CLEAR_ENTITY_LAST_DAMAGE_ENTITY(e) */
#define N_DAMAGE_BY_RELGROUP 0x6f73860u    /* 79B61FEA SET_ENTITY_CAN_BE_DAMAGED_BY_RELATIONSHIP_GROUP(e, BOOL, Hash) */
static int32_t s_ffHp[2] = {-1, -1}, s_ffSaid;
static void ff_guard(int frame)
{
	if (!ped_alive_handle() || s_parked || s_spawning) { s_ffHp[0] = s_ffHp[1] = -1; return; }
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	if (!ent_nonzero(me.slot) || same2(me.slot, s_ped)) return;
	const uint64_t* who[2] = {me.slot, s_ped};
	if (!(frame & 31)) {
		uint32_t grp = (uint32_t)nat_call(N_GET_REL_GROUP, (uint64_t[]){me.slot[0], me.slot[1]}, 2);
		if (grp)
			for (int k = 0; k < 2; ++k) nat_call(N_DAMAGE_BY_RELGROUP, (uint64_t[]){who[k][0], who[k][1], 0, grp}, 4);
	}
	for (int k = 0; k < 2; ++k) {
		const uint64_t* v = who[k];
		const uint64_t* o = who[1 - k];
		int32_t hp = (int32_t)(uint32_t)nat_call(N_GET_ENTITY_HEALTH, (uint64_t[]){v[0], v[1]}, 2);
		if (nat_call(N_DAMAGED_BY_ENTITY, (uint64_t[]){v[0], v[1], o[0], o[1], 1, 1}, 6) & 0xff) {
			if (s_ffHp[k] > 0 && hp < s_ffHp[k]) {
				nat_call(N_SET_ENTITY_HEALTH_VI, (uint64_t[]){v[0], v[1], (uint64_t)(uint32_t)s_ffHp[k], 0, 0, 0, 0}, 7);
				if (frame - s_ffSaid > 60) {
					s_ffSaid = frame;
					char* q = s_line;
					q = put_s(q, "friendly fire blocked: "); q = put_s(q, k ? "the puppet" : "the real player");
					q = put_s(q, " lost "); q = put_d(q, s_ffHp[k] - hp); put_s(q, " health, put back");
					logline(s_line);
				}
				hp = s_ffHp[k];
			}
			nat_call(N_CLEAR_LAST_DAMAGE, (uint64_t[]){v[0], v[1]}, 2);
		}
		s_ffHp[k] = hp;
	}
}

/* ---- M12i: the puppet gets every weapon the real player owns (one real inventory give at a time, quietly), and
 * D-right on player 2's pad switches between his weapons. Attachments and finishes are not copied: no native for
 * them is known in this build. ---- */
static unsigned s_wsIdx;
static int32_t s_wsNext;
static int ws_failed(uint32_t w)
{
	for (unsigned i = 0; i < 16; ++i) if (s_wsFailed[i] == w) return 1;
	return 0;
}
static void weapon_sync(int frame)
{
	if (!ped_alive_handle() || s_parked || s_spawning || s_giveCheck || frame < s_wsNext) return;
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	if (!ent_nonzero(me.slot) || same2(me.slot, s_ped)) return;
	const unsigned n = sizeof(kDuoWeapons) / sizeof(kDuoWeapons[0]);
	for (int k = 0; k < 12; ++k) {
		uint32_t w = kDuoWeapons[s_wsIdx++ % n];
		if (w == WEAPON_UNARMED_VI || w == WEAPON_UNARMED || ws_failed(w)) continue;
		if (!(nat_call(N_HAS_PED_GOT_WEAPON, (uint64_t[]){me.slot[0], me.slot[1], w, 0, 0}, 5) & 0xff)) continue;
		if (nat_call(N_HAS_PED_GOT_WEAPON, (uint64_t[]){s_ped[0], s_ped[1], w, 0, 0}, 5) & 0xff) continue;
		if (!(nat_call(N_IS_WEAPON_VALID, (uint64_t[]){w}, 1) & 0xff)) continue;
		s_wsQuiet = 1;
		inv_give(w, frame);
		s_wsNext = frame + 30;
		return;
	}
}
static void weapon_next(void)
{
	const unsigned n = sizeof(kDuoWeapons) / sizeof(kDuoWeapons[0]);
	uint32_t cur = current_weapon();
	unsigned start = 0;
	for (unsigned i = 0; i < n; ++i) if (kDuoWeapons[i] == cur) { start = i + 1; break; }
	int owned = 0, pos = 0;
	uint32_t pick = 0;
	for (unsigned i = 0; i < n; ++i) {
		uint32_t w = kDuoWeapons[i];
		if (w == WEAPON_UNARMED_VI || w == WEAPON_UNARMED) continue;
		if (!(nat_call(N_HAS_PED_GOT_WEAPON, (uint64_t[]){s_ped[0], s_ped[1], w, 0, 0}, 5) & 0xff)) continue;
		owned++;
	}
	int wrapped = 0, armedNow = cur && cur != WEAPON_UNARMED && cur != WEAPON_UNARMED_VI;
	if (!armedNow) start = 0;
	for (unsigned k = 0; k < n && !pick; ++k) {
		unsigned i = (start + k) % n;
		uint32_t w = kDuoWeapons[i];
		if (w == WEAPON_UNARMED_VI || w == WEAPON_UNARMED) continue;
		if (nat_call(N_HAS_PED_GOT_WEAPON, (uint64_t[]){s_ped[0], s_ped[1], w, 0, 0}, 5) & 0xff) { pick = w; wrapped = start + k >= n; }
	}
	if (!pick) { say("Player 2: no weapons yet"); return; }
	if (armedNow && (wrapped || pick == cur)) { /* M12m: after the last weapon: empty hands */
		nat_call(N_SET_CURRENT_PED_WEAPON, (uint64_t[]){s_ped[0], s_ped[1], WEAPON_UNARMED_VI, 1, 0, 0, 0, 0}, 8);
		s_p2Unarmed = 1;
		say("Player 2: unarmed (D-pad right = weapons)");
		logline("p2 weapon switch: unarmed");
		return;
	}
	s_p2Unarmed = 0;
	for (unsigned i = 0; i < n; ++i) {
		uint32_t w = kDuoWeapons[i];
		if (w == WEAPON_UNARMED_VI || w == WEAPON_UNARMED) continue;
		if (nat_call(N_HAS_PED_GOT_WEAPON, (uint64_t[]){s_ped[0], s_ped[1], w, 0, 0}, 5) & 0xff) { pos++; if (w == pick) break; }
	}
	nat_call(N_SET_CURRENT_PED_WEAPON, (uint64_t[]){s_ped[0], s_ped[1], pick, 1, 0, 0, 0, 0}, 8);
	uint32_t g = (uint32_t)nat_call(N_GET_WEAPONTYPE_GROUP, (uint64_t[]){pick}, 1);
	if (g != GROUP_MELEE && g != GROUP_THROWN && g != GROUP_UNARMED) s_ownGun = pick; /* R2 brings this gun back up */
	char* q = s_line;
	q = put_s(q, "Player 2 weapon "); q = put_d(q, pos); q = put_s(q, " of "); put_d(q, owned);
	say(s_line);
	q = s_line;
	q = put_s(q, "p2 weapon switch 0x"); put_x(q, pick);
	logline(s_line);
}

/* ---- M12j: suppressor fitting test. The give command adds an item to the ped's inventory; whether it can fit a
 * weapon part onto the held gun is unknown, so each try uses the next variant of the give's extra arguments and logs
 * the item count before and after. The player then looks at the gun. ---- */
#define N_INV_ID_FROM_PED 0x6fe1040u /* _INVENTORY_GET_INVENTORY_ID_FROM_PED(ped) -> int */
#define N_INV_ITEM_COUNT 0x6fe8950u  /* _INVENTORY_GET_INVENTORY_ITEM_COUNT_WITH_ITEMID(int inv, Hash, BOOL) -> int */
extern volatile int32_t g_supReq;
static int32_t s_supVar, s_supCheck, s_supBefore, s_supInv;
static uint32_t s_supItem;
static int sup_count(uint32_t item)
{
	s_supInv = (int32_t)(uint32_t)nat_call(N_INV_ID_FROM_PED, (uint64_t[]){s_ped[0], s_ped[1]}, 2);
	return (int32_t)(uint32_t)nat_call(N_INV_ITEM_COUNT, (uint64_t[]){(uint64_t)(uint32_t)s_supInv, item, 0}, 3);
}
static void sup_try(int frame)
{
	if (!ped_alive_handle() || s_parked || s_giveCheck) { say("Suppressor test: player 2 out, on foot, and not mid-give"); return; }
	uint32_t w = current_weapon();
	const uint32_t* row = 0;
	for (unsigned i = 0; i < sizeof(kDuoSuppressors) / sizeof(kDuoSuppressors[0]); ++i) if (kDuoSuppressors[i][0] == w) row = kDuoSuppressors[i];
	char* q = s_line;
	if (!row) {
		q = put_s(q, "suppressor test: no known suppressor for weapon 0x"); put_x(q, w);
		logline(s_line);
		say("Player 2's gun has no known suppressor: switch guns (D-right) and try again");
		return;
	}
	int v = s_supVar++ % 4;
	if (v == 1) s_giveC4 = (UINT64_C(0xE4DF46D5) << 32) | row[2];
	if (v == 2) s_giveC4 = (uint64_t)row[2] << 32;
	if (v == 3) s_giveC5 = 1;
	s_supItem = row[1];
	s_supBefore = sup_count(row[1]);
	s_supGiving = 1;
	inv_give(row[1], frame);
	s_supCheck = frame + 30;
	q = s_line;
	q = put_s(q, "suppressor test variant "); q = put_d(q, v); q = put_s(q, ": weapon 0x"); q = put_x(q, w);
	q = put_s(q, " item 0x"); q = put_x(q, row[1]); q = put_s(q, " slot 0x"); q = put_x(q, row[2]);
	q = put_s(q, " inventory "); q = put_d(q, s_supInv); q = put_s(q, " count before "); put_d(q, s_supBefore);
	logline(s_line);
}
static void sup_check(int frame)
{
	if (!s_supCheck || frame < s_supCheck) return;
	s_supCheck = 0;
	int after = sup_count(s_supItem);
	char* q = s_line;
	q = put_s(q, "suppressor test variant "); q = put_d(q, (s_supVar - 1) % 4); q = put_s(q, ": count after "); put_d(q, after);
	logline(s_line);
	q = s_line;
	q = put_s(q, "Suppressor try "); q = put_d(q, (s_supVar - 1) % 4 + 1); q = put_s(q, "/4: item count ");
	q = put_d(q, s_supBefore); q = put_s(q, " -> "); q = put_d(q, after); put_s(q, ". Look at player 2's gun");
	say(s_line);
}

static void p2_watchdog(int frame)
{
	if (g_duoStory != s_storySaid) {
		s_storySaid = g_duoStory;
		say(g_duoStory ? "Player 2: real story character (respawning him)" : "Player 2: a copy (respawning him)");
		if (ped_alive_handle() && !s_parked && !s_spawning) g_duoReq = 2;
	}
	if (s_story && s_storyVisCheck && frame >= s_storyVisCheck && ped_alive_handle()) { /* M10c */
		s_storyVisCheck = 0;
		story_vis_log("p2 story after 1 s");
		if (!(nat_call(N_IS_ENTITY_VISIBLE, (uint64_t[]){s_ped[0], s_ped[1]}, 2) & 0xff)) {
			story_make_visible();
			s_storyVisCheck2 = frame + 30;
		}
	}
	if (s_story && s_storyVisCheck2 && frame >= s_storyVisCheck2 && ped_alive_handle()) {
		s_storyVisCheck2 = 0;
		if (!(nat_call(N_IS_ENTITY_VISIBLE, (uint64_t[]){s_ped[0], s_ped[1]}, 2) & 0xff)) { /* still a ghost: a copy instead */
			logline("p2 story character stays invisible: switching to a copy");
			say("Player 2: the story character stayed invisible, using a copy instead");
			story_release();
			s_ped[0] = s_ped[1] = 0;
			s_storyFail = 1;
			g_duoReq = 1;
			return;
		}
		story_vis_log("p2 story visible again");
	}
	if (!ped_alive_handle() || s_parked || frame - s_watchAt < 30) return;
	s_watchAt = frame;
	NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
	if (same2(me.slot, s_ped)) {
		if (s_story) story_release();
		s_ped[0] = s_ped[1] = 0;
		s_inVeh = s_entering = 0;
		s_sh[1].active = 0;
		s_r2Held = 0;
		say("Player 1 switched to player 2's character: player 2 removed (spawn again for the other one)");
		return;
	}
	nat_call(N_BLOCK_EVENTS, (uint64_t[]){s_ped[0], s_ped[1], 1}, 3);
	nat_call(N_FLEE_ATTR, (uint64_t[]){s_ped[0], s_ped[1], 0, 0}, 4);
	if (s_story) story_lock();
}
/* M9l: for noclothing.c: is a second player signed in; and a line into the duo log */
int duo_two_players(void) { return s_p2 >= 0; }
void duo_log_text(const char* text) { logline(text); }

/* M15b15: M9k's rumble (scePadSetVibration / scePadSetVibrationMode) is deleted, not just switched off: in M12 it put
 * the DualSense in its compatible vibration mode (no haptics and no controller speaker until the PS5 restarted).
 * Duo only reads pads, through the game's own handles; the loader never resolves a pad output function. */

void duo_tick(int frame)
{
	if (DUO_LOCAL_COOP && g_duoWear != s_wearSaid) { /* M9j */
		s_wearSaid = g_duoWear;
		say(g_duoWear ? (ped_alive_handle() && !s_parked ? "Outfit Changer / Wardrobe now dress player 2"
		                                                : "Outfit Changer / Wardrobe will dress player 2 (spawn him first)")
		              : "Outfit Changer / Wardrobe dress player 1 again");
	}
	const DuoBlock* b = blk();
	s_now = frame;
	if (s_state < 0) return;
	if (s_state == 0) { s_state = 1; s_start = frame; return; }
	int age = frame - s_start;
	char* p = s_line;

	if (s_state == 1) {
		if (age < 150) return;
		if (b->magic != DUO_MAGIC || !b->pad_read_state || !b->user_list) {
			say("Leonida Duo: pad functions not found, off");
			s_state = -1;
			return;
		}
		if (!s_rescans) logline("---- Leonida Duo session (M15b76) ----");
		for (int i = 0; i < 4; ++i) { s_users[i] = -1; s_uh[i] = -1; s_uerr[i] = 0; }
		int rc = ((int (*)(int32_t*))b->user_list)(s_users);
		int n = 0;
		for (int i = 0; i < 4; ++i) {
			if (s_users[i] == -1) continue;
			++n;
			int h = b->pad_get_handle ? ((int (*)(int32_t, int32_t, int32_t))b->pad_get_handle)(s_users[i], 0, 0) : -1;
			if (h < 0 && b->pad_open) {
				s_uerr[i] = h;
				h = ((int (*)(int32_t, int32_t, int32_t, void*))b->pad_open)(s_users[i], 0, 0, 0);
				if (h >= 0) s_uopened |= 1u << i;
			}
			if (h < 0) s_uerr[i] = h; else s_uh[i] = h;
			p = s_line;
			p = put_s(p, "user "); p = put_d(p, i + 1); p = put_s(p, " id "); p = put_x(p, (uint32_t)s_users[i]);
			p = put_s(p, " pad "); p = put_x(p, (uint32_t)h); put_s(p, (s_uopened & (1u << i)) ? " (opened)" : " (game's)");
			logline(s_line);
		}
#if !DUO_LOCAL_COOP
		(void)rc; (void)n;
		s_state = 2;
		s_start = frame;
		return;
#endif
		/* player 2 = the user whose pad the game itself does not read */
		for (int i = 0; i < 4 && s_p2 < 0; ++i) {
			if (s_uh[i] < 0) continue;
			int game = 0;
			for (int k = 0; k < s_gn; ++k) if (s_gh[k] == s_uh[i]) game = 1;
			if (!game) s_p2 = i;
		}
		/* fallback: the game reads every pad; player 2 = a user whose pad is not the first one the game reads */
		for (int i = 0; i < 4 && s_p2 < 0; ++i)
			if (s_uh[i] >= 0 && s_gn > 0 && s_uh[i] != s_gh[0]) s_p2 = i;
		p = s_line;
		p = put_s(p, "game pad handles:");
		for (int k = 0; k < s_gn; ++k) { p = put_s(p, " "); p = put_x(p, (uint32_t)s_gh[k]); }
		logline(s_line);
		p = s_line;
		p = put_s(p, "Leonida Duo: "); p = put_d(p, n); p = put_s(p, " users (rc "); p = put_x(p, (uint32_t)rc);
		p = put_s(p, "), game reads "); p = put_d(p, s_gn); p = put_s(p, " pad(s). Player 2 = user ");
		if (s_p2 >= 0) p = put_d(p, s_p2 + 1); else p = put_s(p, "none");
		if (s_p2 >= 0 || !s_rescans) say(s_line); else if (s_rescans % 6 == 1) logline(s_line);
		if (s_p2 >= 0) say("Player 2: L1+R1+Triangle = spawn/hide, stick walks, X run (tap = sprint), Square jump/climb, O fight, R2 shoot/attack, D-right weapons, D-up camera, D-down cam distance, D-left bag, Triangle = car, driving: hold R2 go, stick steer, release/X stop");
		s_state = 2;
		s_start = frame;
		return;
	}

	if (s_state != 2) return;
#if !DUO_LOCAL_COOP
	{ /* M15b52: net play only: player 1's pad edge (pnut_swings punch) + a short heartbeat */
		uint32_t c = 0;
		int r = s_uh[0] >= 0 ? read_user(0, &c) : -1;
		if (!r) {
			uint32_t e = c & ~s_prev[0];
			s_prev[0] = c;
			g_npPadEdge |= e;
			if (e) { p = s_line; p = put_s(p, "user 1 press "); p = put_x(p, e); p = put_s(p, " held "); put_x(p, c); logline(s_line); }
		}
		if (!s_hbDone || frame - s_lastHb >= 150) {
			s_hbDone = 1;
			s_lastHb = frame;
			p = s_line;
			p = put_s(p, "hb np u1 ");
			if (r) { p = put_s(p, "rc"); put_x(p, (uint32_t)r); } else put_x(p, c);
			logline(s_line);
		}
		return;
	}
#endif
	ldp_report(frame); /* M12e: before the "no player 2" returns, so it also reports with one player */
	/* M12k: the network player 1 (Parsec) plays Lucia: it gets controller slot 3, and the PS5's own controller
	 * becomes player 2 (unless player 2 already has a controller of its own) */
	if (ctl_mode() && ldp_fresh_k(0) && s_uh[2] < 0 && !s_swapped) {
		s_uh[2] = LDP_VH1;
		s_uok &= ~4u;
		s_prev[2] = 0;
		int ds = -1;
		for (int k = 0; k < 2; ++k) if (s_uh[k] == g_handle0) ds = k;
		if (ds >= 0 && (s_p2 < 0 || s_p2 == ds)) {
			s_p2 = ds;
			say("Lucia = the network controller (Parsec); the PS5 controller is player 2");
		} else say("Lucia = the network controller (Parsec)");
		logline("ldp: network player 1 added as controller slot 3 (plays Lucia)");
	}
	if (!ctl_mode() && s_uh[2] == LDP_VH1 && !s_swapped) {
		s_uh[2] = -1;
		if (s_p2 >= 0 && s_uh[s_p2] == g_handle0) s_p2 = s_uh[3] == LDP_VH ? 3 : -1;
		say("Lucia = the PS5 controller again");
		logline("ldp: network player 1 slot removed");
	}
	if (ldp_is_p2() && ldp_fresh_k(1) && s_uh[3] < 0) { /* M12g: the network controller becomes controller slot 4 */
		s_uh[3] = LDP_VH;
		s_uok &= ~8u;
		s_prev[3] = 0;
		if (s_p2 < 0) {
			s_p2 = 3;
			say("Player 2 = the network controller (L1+R1+Triangle = spawn, L3+Square = menu)");
		}
		logline("ldp: network controller added as controller slot 4 (player 2 role)");
	}
	if (s_p2 < 0 && age >= 300) { /* nobody for player 2 yet: look again every ~10 s */
		++s_rescans;
		s_state = 1;
		s_start = frame - 150;
		return;
	}
	/* M2b: read every user's pad each tick; log every new press, a heartbeat every ~5 s,
	 * and let L1+R1+Cross on any controller claim player 2. */
	uint32_t cur[4] = {0, 0, 0, 0}, edge[4] = {0, 0, 0, 0};
	int rr[4] = {0, 0, 0, 0};
	for (int i = 0; i < 4; ++i) {
		if (s_uh[i] < 0) continue;
		rr[i] = read_user(i, &cur[i]);
		if (rr[i]) { s_uerr[i] = rr[i]; continue; }
		edge[i] = cur[i] & ~s_prev[i];
		s_prev[i] = cur[i];
		if (i == 0) g_npPadEdge |= edge[0]; /* M15b50-pnut */
		if (edge[i]) {
			p = s_line;
			p = put_s(p, "user "); p = put_d(p, i + 1); p = put_s(p, i == s_p2 ? " (P2)" : "");
			p = put_s(p, " press "); p = put_x(p, edge[i]); p = put_s(p, " held "); put_x(p, cur[i]);
			logline(s_line);
		}
	}
	if (s_p2 >= 0 && g_open && (g_menuOwner == s_uh[s_p2] || (ctl_mode() && s_uh[s_p2] == g_handle0 && g_menuOwner == LDP_DS))) { /* M10b: player 2 is using the menu: his character stands */
		edge[s_p2] = 0;
		s_w1[s_p2] = 0x80808080u;
		s_w2[s_p2] = 0;
	}
	if (!s_hbDone || frame - s_lastHb >= 150) {
		s_hbDone = 1;
		s_lastHb = frame;
		p = s_line;
		p = put_s(p, "hb p2=");
		if (s_p2 >= 0) p = put_d(p, s_p2 + 1); else p = put_s(p, "none");
		p = put_s(p, " ped="); p = put_x(p, (uint32_t)s_ped[0]); p = put_s(p, ":"); p = put_x(p, (uint32_t)s_ped[1]);
		p = put_s(p, " ex="); p = put_d(p, ped_exists());
		p = put_s(p, " sp="); p = put_d(p, s_spawning);
		p = put_s(p, " pk="); p = put_d(p, s_parked);
		if (s_p2 >= 0) { p = put_s(p, " st="); p = put_x(p, s_w1[s_p2]); }
		p = put_s(p, " gn="); p = put_d(p, s_gn);
		for (int i = 0; i < 4; ++i) {
			if (s_uh[i] < 0) continue;
			p = put_s(p, " u"); p = put_d(p, i + 1); p = put_s(p, " ");
			if (rr[i]) { p = put_s(p, "rc"); p = put_x(p, (uint32_t)rr[i]); }
			else p = put_x(p, cur[i]);
		}
		logline(s_line);
	}
	for (int i = 0; i < 4; ++i)
		if ((edge[i] & BTN_CROSS) && (cur[i] & (BTN_L1 | BTN_R1)) == (BTN_L1 | BTN_R1)) {
			edge[i] &= ~BTN_CROSS;
			if (i != s_p2 && s_uh[i] != LDP_VH1) {
				s_p2 = i;
				p = s_line;
				p = put_s(p, "Leonida Duo: player 2 is now user "); put_d(p, i + 1);
				say(s_line);
			}
		}
	/* M4b: L1+R1+Triangle on player 2's pad = the menu row (spawn / bring back / hide), so player 2
	 * does not need player 1's menu (Chiaki on mouse+keyboard has no obvious L3+Square) */
	if (s_p2 >= 0 && (edge[s_p2] & BTN_TRIANGLE) && (cur[s_p2] & (BTN_L1 | BTN_R1)) == (BTN_L1 | BTN_R1)) {
		edge[s_p2] &= ~BTN_TRIANGLE;
		g_duoReq = 1;
	}
	/* M11: L1+R1+Circle on either pad (or the menu row) = swap who is the real player */
	for (int i = 0; i < 4; ++i)
		if (s_uh[i] >= 0 && (edge[i] & BTN_CIRCLE) && (cur[i] & (BTN_L1 | BTN_R1)) == (BTN_L1 | BTN_R1)) {
			edge[i] &= ~BTN_CIRCLE;
			g_duoSwapReq = 1;
		}
	if (p2_gone_check(frame)) return; /* M12l */
	if (g_duoSwapReq) { g_duoSwapReq = 0; s_autoSw = 0; if (ped_alive_handle()) do_swap(frame); else say("Swap: player 2 is not spawned"); return; }
	if (auto_swap(frame)) return; /* M12c */
	int req = g_duoReq;
	g_duoReq = 0;
	if (req && s_swapped && ped_alive_handle() && !do_swap(frame)) req = 0; /* M11: spawn/hide/model changes act on the puppet: swap back first (M12l: not when there is no puppet) */
	if (s_respawnAt && frame >= s_respawnAt) { /* M12l: bring player 2 back once the real player is alive again */
		NativeResult pm = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
		if (ped_alive_handle()) s_respawnAt = 0;
		else if (ent_nonzero(pm.slot) && !(nat_call(N_IS_ENTITY_DEAD, (uint64_t[]){pm.slot[0], pm.slot[1]}, 2) & 0xff) &&
		         !(nat_call(N_IS_SCREEN_FADED_OUT, NULL, 0) & 0xff) && !(nat_call(N_IS_SWITCH_IN_PROGRESS, NULL, 0) & 0xff)) {
			s_respawnAt = 0;
			req = 1;
			logline("p2 respawn after the character was gone");
		} else s_respawnAt = frame + 30;
	}
	if (req && s_p2 < 0) { say("Player 2: no second controller signed in"); req = 0; }
	if (s_p2 < 0 || rr[s_p2]) return;
	uint32_t pressed = edge[s_p2];
	if (pressed & BTN_CROSS) { /* M5b: two Cross taps within 12 frames = sprint for the next 24 */
		if (frame - s_lastCrossTap <= 12) s_sprintUntil = frame + 24;
		s_lastCrossTap = frame;
	}
	if (req == 2) { /* M7b: model picked for player 2 in the menu: respawn him as it */
		if (ped_alive_handle() && !s_spawning) {
			if (s_inVeh) { s_inVeh = s_entering = 0; }
			if (!ped_delete_real()) { ped_sink(); ped_show(0); }
			s_ped[0] = s_ped[1] = 0;
			s_parked = 0;
			s_r2Held = 0;
		}
		req = 1;
	}
	int want_show = req && (!ped_alive_handle() || s_parked);
	int want_hide = req && ped_alive_handle() && !s_parked && !s_spawning;
	if (ped_alive_handle() && !s_parked && !s_inVeh && !s_entering) {
		/* M6d: probe menu removed (blind candidates crashed 3x). Circle = melee the nearest NPC within 4 m,
		 * R2 = attack the nearest NPC within 40 m, both via F8453B7B (ped, target ped, 4 ints: only native
		 * with two ped lookups and a combat-like layout; ints -> task +0x348 flags, +0x340, time*k, +0x304). */
		/* M9e: shared lock-on shooter; s_r2Held = "gun up" (keeps the walk code off him) */
		shooter_tick(&s_sh[1], 1, s_ped, (int)(s_w2[s_p2] >> 8 & 0xff) > (s_sh[1].down ? 80 : 130), 1, frame);
		s_r2Held = s_sh[1].active;
		if ((pressed & 0x40u)) { /* M9c: D-pad down = camera distance preset */
			s_camPreset = (s_camPreset + 1) % 3;
			say(s_camPreset == 0 ? "Shared camera: close" : s_camPreset == 1 ? "Shared camera: normal" : "Shared camera: far");
		}
		if ((pressed & BTN_DPAD_UP)) { s_camOn = !s_camOn; say(s_camOn ? "Shared camera on (D-pad up = off)" : "Shared camera off (D-pad up = on)"); }
		if ((pressed & BTN_DPAD_RIGHT)) weapon_next(); /* M12i: switch weapons (the M9g loot probe is retired) */
		{ /* M8f: Circle = fight (keeps going), Square = jump or climb */
			int lx = (int)(s_w1[s_p2] & 0xff) - 128, ly = (int)((s_w1[s_p2] >> 8) & 0xff) - 128;
			melee_tick(frame, (pressed & BTN_CIRCLE) != 0, lx * lx + ly * ly > 32 * 32);
		}
		if (pressed & 0x8000u) p2_jump_or_climb(frame);
		climb_check(frame); /* M8g */
		inv_give_check(frame); /* M9a */
	}
	/* M6d: give-pistol removed: 0x65ac7218 is not in the item table (569 items) and 0C193C41 only sets a timer */

	if (want_show && s_parked && ped_exists() && g_duoMdl) { /* M7b: a picked model: replace the hidden one */
		if (!ped_delete_real()) { ped_place(s_pin[0], s_pin[1], s_pin[2] - 50.0f, 0); }
		s_ped[0] = s_ped[1] = 0;
		s_parked = 0;
	}
	if (want_show && s_parked && ped_exists()) {
		ped_show(1);
		ped_bring();
		s_parked = 0;
		s_spawnFrame = frame;
		s_lastLog = frame;
		say("Player 2 is back");
		log_positions(frame);
		pressed &= ~BTN_CROSS;
	}
	if (want_show && !ped_alive_handle() && !s_spawning && g_duoStory && !g_duoMdl && !s_storyFail) { /* M10: the real story character */
		s_spawning = 2;
		s_spawnFrame = frame;
		s_storyPc[0] = s_storyPc[1] = 0;
		say("Player 2: calling the story character...");
	}
	if (s_spawning == 2) {
		int r = story_poll(frame);
		if (r > 0) {
			s_spawning = 0;
			s_story = 1;
			story_vis_log("p2 story found");
			story_lock();
			ped_show(1);
			ped_bring();
			story_make_visible(); /* M10c */
			s_storyVisCheck = frame + 30;
			nat3(NATIVE_SET_ENTITY_INVINCIBLE, s_ped[0], s_ped[1], 1);
			p2_calm();
			s_giveAgain = frame + 60;
			say(ent_nonzero(s_storyPc) ? "Player 2 is the real story character (menu: Player 2: real story character / copy)"
			                           : "Player 2 is the real story character (no story handle: AI not locked)");
			s_spawnFrame = frame;
			s_lastLog = frame;
			log_positions(frame);
		} else if (r < 0) { /* not available: a copy, as before */
			logline("p2 story character not available: spawning a copy");
			s_spawning = 0;
			want_show = 1;
			s_storyFail = 1;
		}
	}
	if (want_show && !ped_alive_handle() && !s_spawning && !g_npSpawnBusy && (!g_duoStory || g_duoMdl || s_storyFail)) { /* M13c: not while a net play puppet spawns */
		s_storyFail = 0;
		g_mdlRes.entity_id[0] = g_mdlRes.entity_id[1] = 0;
		if (g_duoMdl > 0) { g_mdlIdx = g_duoMdl - 1; g_mdlReq = 3; } /* M7b: the model picked in the menu */
		else g_mdlReq = 4;                                             /* default: the other protagonist (Jason) */
		s_spawning = 1;
		s_spawnFrame = frame;
		say("Player 2: spawning...");
	}
	if (s_spawning == 1) {
		if (g_mdlRes.entity_id[0] | g_mdlRes.entity_id[1]) {
			s_ped[0] = g_mdlRes.entity_id[0];
			s_ped[1] = g_mdlRes.entity_id[1];
			s_spawning = 0;
			nat3(NATIVE_SET_ENTITY_INVINCIBLE, s_ped[0], s_ped[1], 1);
			p2_calm();      /* M7c */
			give_loadout(); /* M7: the game's basic cheat loadout */
			s_giveAgain = frame + 60; /* M7b: the M7 give right after spawn did nothing (inventory not ready yet?) */
			p = s_line;
			p = put_s(p, "Player 2 spawned after "); p = put_d(p, frame - s_spawnFrame);
			put_s(p, " frames (invincible for the test)");
			say(s_line);
			s_spawnFrame = frame;
			s_lastLog = frame;
			log_positions(frame);
		} else if (frame - s_spawnFrame > 900) {
			s_spawning = 0;
			say("Player 2: spawn FAILED (timed out). Swap back to your normal character and try again");
		}
	}
	cam_tick(frame); /* M8 */
	/* M12o: rumble_tick removed: it overrode the game's DualSense haptics and could switch the pad to the old
	 * compatible vibration mode (no haptics, no controller speaker until the PS5 restarts). The mod never touches vibration now. */
	p2_watchdog(frame); /* M10 */
	ff_guard(frame);     /* M12i */
	if (g_supReq) { g_supReq = 0; sup_try(frame); } /* M12j */
	sup_check(frame);
	weapon_sync(frame);  /* M12i */
	if (ped_alive_handle() && !s_parked && !s_inVeh) { /* M9d: bags */
		int p1 = real_idx();
		bag_watch(frame);
		bag_pending(frame); /* M9e */
		loot_watch(frame);  /* M9g */
		if (s_p2 >= 0 && (edge[s_p2] & 0x80u)) bag_button(frame, 1);
		if (edge[p1] & 0x80u) bag_button(frame, 0);
	}
	{ /* M9b: player 1's hip fire in the shared camera */
		int p1 = real_idx();
		int l2 = (s_prev[p1] & 0x100u) || (int)(s_w2[p1] & 0xff) > 80;
		int r2 = (s_prev[p1] & 0x200u) || (int)((s_w2[p1] >> 8) & 0xff) > 130;
		NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
		int allowed = 0; /* M12m: her own hip fire under the game's camera (cam_tick hands over while R2 is held) */
		(void)l2;
		if (allowed && !s_sh[0].active) { /* armed? */
			uint64_t out[2] __attribute__((aligned(16))) = {0, 0};
			nat_call(N_GET_CURRENT_PED_WEAPON, (uint64_t[]){me.slot[0], me.slot[1], (uint64_t)(uintptr_t)out, 0, 0}, 5);
			uint32_t w = (uint32_t)out[0];
			allowed = w && w != WEAPON_UNARMED && w != WEAPON_UNARMED_VI;
		}
		shooter_tick(&s_sh[0], 0, me.slot, r2, allowed, frame); /* M9e */
	}
	if (ped_alive_handle()) {
		if (s_giveAgain && frame >= s_giveAgain) {
			give_loadout();
			s_giveAgain = frame < s_spawnFrame + 200 ? frame + 240 : 0; /* again at ~2 s and ~10 s */
			s_wpnLog = frame + 15;
		}
		if (s_wpnLog && frame >= s_wpnLog) {
			s_wpnLog = 0;
			char* q = s_line;
			q = put_s(q, "p2 weapon after give 0x"); put_x(q, current_weapon());
			logline(s_line);
		}
		if (frame - s_lastLog >= 300) { s_lastLog = frame; log_positions(frame); }
		if (s_parked) {
			if (!(frame & 7)) ped_place(s_pin[0], s_pin[1], s_pin[2], 0); /* freeze does not hold him */
		} else {
			if ((pressed & BTN_TRIANGLE)) vehicle_button(frame);
			if (s_entering && s_walkRound) { /* M9e: round the car, then the enter task */
				NativeVector3 pc = coords(s_ped);
				float ex = pc.x - s_walkTo[0], ey = pc.y - s_walkTo[1];
				if (ex * ex + ey * ey < 1.2f || frame - s_walkRound > 150) {
					s_walkRound = 0;
					s_enterFrame = frame;
					nat_call(N_TASK_ENTER_VEHICLE2, (uint64_t[]){s_ped[0], s_ped[1], s_veh[0], s_veh[1], 10000, (uint64_t)(int64_t)s_seat,
					                                            fslot(2.0f), 1}, 8);
				}
			}
			if (s_entering && !s_walkRound) { /* M9e: never pull player 1 out: if she is being jacked, put him in his seat */
				NativeResult me = nat_result(NATIVE_PLAYER_PED_ID, NULL, 0);
				if (nat_call(N_IS_PED_BEING_JACKED, (uint64_t[]){me.slot[0], me.slot[1]}, 2) & 0xff) {
					nat_call(N_CLEAR_TASKS_NOW, (uint64_t[]){s_ped[0], s_ped[1], 0, 0}, 4);
					int seat = s_seat >= 0 ? s_seat : 0;
					nat_call(N_SET_PED_INTO_VEHICLE2, (uint64_t[]){s_ped[0], s_ped[1], s_veh[0], s_veh[1], (uint64_t)(int64_t)seat}, 5);
					s_seat = seat;
					logline("p2 was pulling player 1 out: put in the passenger seat");
				}
			}
			if ((s_entering || s_inVeh) && frame - s_lastVehCheck >= 15) {
				s_lastVehCheck = frame;
				NativeResult cv = veh_of(s_ped[0], s_ped[1], 0);
				int in = ent_nonzero(cv.slot);
				if (in && !s_inVeh) {
					say("Player 2 is in the car (Triangle = get out)");
					/* M5h: car object address for memory sampling from the laptop (read-only RE) */
					uint64_t cp[2] = {s_veh[0], s_veh[1]};
					uintptr_t vp = ((uintptr_t (*)(void*))GAME_ENTITY_FROM_HANDLE)(cp);
					char* q = s_line;
					q = put_s(q, "p2 car ptr 0x"); q = put_x(q, (uint32_t)(vp >> 32)); q = put_s(q, ":"); put_x(q, (uint32_t)vp);
					logline(s_line);
				}
				if (!in && s_inVeh && !s_leaving && ent_nonzero(s_veh) &&
				    (nat_call(N_DOES_ENTITY_EXIST, (uint64_t[]){s_veh[0], s_veh[1]}, 2) & 0xff) &&
				    !(nat_call(N_IS_ENTITY_DEAD, (uint64_t[]){s_veh[0], s_veh[1]}, 2) & 0xff)) {
					/* M11d: he got out without Triangle (the game's AI): straight back into his seat */
					NativeResult occ = nat_result(N_PED_IN_SEAT, (uint64_t[]){s_veh[0], s_veh[1], (uint64_t)(int64_t)s_seat, 0}, 4);
					if (!ent_nonzero(occ.slot)) {
						nat_call(N_SET_PED_INTO_VEHICLE2, (uint64_t[]){s_ped[0], s_ped[1], s_veh[0], s_veh[1], (uint64_t)(int64_t)s_seat}, 5);
						logline("p2 got out on his own: put back in his seat");
						in = 1;
					}
				}
				if (!in && s_inVeh) { logline("p2 left the car"); s_leaving = 0; }
				if (in && s_leaving && frame - s_leaving > 150) s_leaving = 0; /* leave task failed: next Triangle teleports */
				s_inVeh = in;
				if (in) s_entering = 0;
				else if (s_entering && !s_warped && frame - s_enterFrame > 180) { /* M7: 6 s, the real walk-up takes longer */
					/* M4d: the enter task stalls at locked doors (NPCs don't break in): warp him into the seat */
					nat_call(N_SET_PED_INTO_VEHICLE, (uint64_t[]){s_ped[0], s_ped[1], s_veh[0], s_veh[1], (uint64_t)(int64_t)s_seat}, 5);
					s_warped = 1;
					char* q = s_line;
					q = put_s(q, "p2 enter stalled, warp to seat "); put_d(q, s_seat);
					logline(s_line);
				} else if (s_entering && frame - s_enterFrame > 300) { s_entering = 0; say("Player 2: could not get in (timed out)"); }
			}
			if (!s_entering && !s_inVeh && frame >= s_jumpUntil && !s_r2Held) drive(frame); /* M6c: let a jump play out; M7: not while R2 */
			/* M5d: arcade driving disabled: velocity/heading on the car fought the physics (real speed ~0,
			 * the car twisted into objects and broke). Driving needs the real vehicle inputs or a drive task. */
			s_driving = 0;
			guard_wheel(frame, (edge[real_idx()] & BTN_TRIANGLE) != 0); /* M8e; M8f: player 1's Triangle */
			if (s_inVeh && s_seat == -1 && !s_leaving) real_drive(frame); /* M7 */
			else { s_dAction = -99; s_engineOn = 0; }
			if (s_inVeh && s_seat != -1 && !s_leaving) { /* M9f: passenger: R2 = drive-by at the nearest NPC */
				s_shVeh = 1;
				shooter_tick(&s_sh[1], 1, s_ped, (int)(s_w2[s_p2] >> 8 & 0xff) > (s_sh[1].down ? 80 : 130), 1, frame);
				s_shVeh = 0;
			} else if (s_inVeh && s_sh[1].active) shooter_end(&s_sh[1], 1, s_ped);
		}
		if (want_hide) {
			s_inVeh = s_entering = 0;
			p = s_line;
			p = put_s(p, "p2 remove: mission=");
			p = put_x(p, (uint32_t)nat_call(N_IS_ENTITY_A_MISSION_ENTITY, (uint64_t[]){s_ped[0], s_ped[1]}, 2));
			p = put_s(p, " poptype=");
			put_x(p, (uint32_t)nat_call(N_GET_ENTITY_POPULATION_TYPE, (uint64_t[]){s_ped[0], s_ped[1]}, 2));
			logline(s_line);
			log_positions(frame);
			/* M7: real delete first (mission entity + DELETE_PED(&ref)); the M2b sink stays as the fallback */
			if (ped_delete_real()) {
				s_ped[0] = s_ped[1] = 0;
				s_parked = 0;
				s_moving = 0;
				s_r2Held = 0;
				s_sh[1].active = 0;
				say("Player 2 removed (L1+R1+Triangle or the menu spawns him again)");
				return;
			}
			logline("p2 delete refused, hiding instead");
			ped_sink();
			ped_show(0);
			s_parked = 1;
			s_moving = 0;
			log_positions(frame);
			say("Player 2 hidden (L1+R1+Triangle or the menu brings him back)");
		}

	}
}

/* M13a: for netplay.c */
int duo_spawn_busy(void) { return s_spawning != 0; }
void duo_log(const char* text) { logline(text); }
void duo_say(const char* text) { say(text); }
/* M15b: net play sends player 1's buttons (the game's own pad, read, never consumed) to the scripts, and opens
 * the PS5 keyboard for user 1 */
int duo_p1_pad(uint32_t* buttons)
{
	static uint8_t pb[0x400] __attribute__((aligned(16)));
	const DuoBlock* b = blk();
	if (b->magic != DUO_MAGIC || !b->pad_read_state || g_handle0 <= 0) return 0;
	if (((int (*)(int, void*))b->pad_read_state)(g_handle0, pb)) return 0;
	__builtin_memcpy(buttons, pb, 4);
	return 1;
}
/* XEL port: how far player 1's left stick is pushed, 0 to 127 and a bit */
int duo_p1_stick(void)
{
	static uint8_t pb[0x400] __attribute__((aligned(16)));
	const DuoBlock* b = blk();
	if (b->magic != DUO_MAGIC || !b->pad_read_state || g_handle0 <= 0) return 0;
	if (((int (*)(int, void*))b->pad_read_state)(g_handle0, pb)) return 0;
	int x = pb[4] - 128, y = pb[5] - 128, d = x * x + y * y, r = 0;
	while ((r + 1) * (r + 1) <= d) ++r;
	return r;
}
/* M15b75: both sticks as the pad gives them: left x, y, right x, y */
int duo_p1_sticks(uint8_t st[4])
{
	static uint8_t pb[0x400] __attribute__((aligned(16)));
	const DuoBlock* b = blk();
	if (b->magic != DUO_MAGIC || !b->pad_read_state || g_handle0 <= 0) return 0;
	if (((int (*)(int, void*))b->pad_read_state)(g_handle0, pb)) return 0;
	__builtin_memcpy(st, pb + 4, 4);
	return 1;
}
int32_t duo_user1(void) { return s_users[0]; }
int duo_net_fns(uintptr_t* sock, uintptr_t* sendto, uintptr_t* recvfrom)
{
	const DuoBlock* b = blk();
	if (b->magic != DUO_MAGIC || !b->net_socket || !b->net_sendto || !b->net_recvfrom) return 0;
	*sock = b->net_socket;
	*sendto = b->net_sendto;
	*recvfrom = b->net_recvfrom;
	return 1;
}
/* M13c: net play puppets go through the menu's proven model spawner (teleport_model.inc, request 5) */
int duo_mdl_idle(void) { return g_mdl.state == 0 && g_mdlReq == 0 && !s_spawning; }
void duo_mdl_request_puppet(void) { g_mdlRes.entity_id[0] = g_mdlRes.entity_id[1] = 0; g_mdlReq = 5; }
/* M15b43m: server mods. Skin = a model from the menu's own list only (kModels: the whitelist);
 * 0 = back to the model we had before the first server skin. Teleport = the menu's floor teleport. */
static uint64_t s_fxHome;
extern int32_t g_tpNear;
extern uint32_t g_mdlWant;
extern uint8_t g_mdlFresh;
int duo_fx_skin(uint64_t hash, uint64_t now, int again, uint32_t look) /* look: XEL port, the key of the look wanted, 0 the first */
{
	int fresh = hash != 0; /* M15b73 */
	if (!duo_mdl_idle() || g_tp.active) return -1; /* busy: try later */
	if (!s_fxHome) s_fxHome = now;
	if (!hash) hash = s_fxHome;
	if (hash == now && !again) return 0;
	for (int i = 0; i < 1664; ++i) {
		uint64_t h;
		__builtin_memcpy(&h, &kModels[i].u_10, sizeof h);
		if (h == hash) { g_mdlIdx = i; g_mdlWant = look; g_mdlFresh = (uint8_t)fresh; g_mdlReq = 2; return 1; }
	}
	return -2; /* not in the list */
}
int duo_tp_active(void) { return g_tp.active != 0; } /* XEL port */
int duo_fx_tp(float x, float y, float z, int ground)
{
	if (g_tp.active || !duo_mdl_idle()) return -1;
	if (ground) { tp_start_street(x, y); return 1; } /* M15b73: the height is not known: from above */
	tp_start_floor(x, y, z);
	g_tpNear = 1;
	return 1;
}
int duo_mdl_result(uint64_t* e) { e[0] = g_mdlRes.entity_id[0]; e[1] = g_mdlRes.entity_id[1]; return (e[0] | e[1]) != 0; }
/* M13e: net play vehicle puppets go through the menu's vehicle spawner (hook_vehicle.inc) */
volatile uint64_t g_npVehModel;
float g_npVehPos[3], g_npVehHeading;
uint64_t g_npVehRes[2];
volatile int32_t g_npVehDone;
void duo_veh_request(uint64_t model, float x, float y, float z, float heading)
{
	g_npVehRes[0] = g_npVehRes[1] = 0;
	g_npVehDone = 0;
	g_npVehPos[0] = x; g_npVehPos[1] = y; g_npVehPos[2] = z;
	g_npVehHeading = heading;
	g_npVehModel = model;
}
/* 1 = spawned (handle in e), -1 = failed, 0 = not yet */
/* M15b50-pnut: is a model in the menu's own vehicle table (server cars are made only from it) */
int duo_veh_known(uint64_t model)
{
	for (int i = 0; i < 327; ++i)
		if (((uint64_t)kVeh[i].u_00 | ((uint64_t)kVeh[i].u_04 << 32)) == model) return 1;
	return 0;
}
int duo_veh_result(uint64_t* e) { e[0] = g_npVehRes[0]; e[1] = g_npVehRes[1]; return g_npVehDone; }
/* the engine delete the vehicle menu uses (works on the PS5; DELETE_PED does not for our peds) */
int duo_veh_delete(const uint64_t* e)
{
	uint64_t copy[2] = {e[0], e[1]};
	if (!(copy[0] | copy[1])) return 0;
	uintptr_t v = ((uintptr_t (*)(void*))GAME_ENTITY_FROM_HANDLE)(copy);
	if (!v || *(uint8_t*)(v + 0x30) != 2) return 0;
	((void (*)(uintptr_t))(uintptr_t)GAME_ENTITY_DELETE)(v);
	return 1;
}
