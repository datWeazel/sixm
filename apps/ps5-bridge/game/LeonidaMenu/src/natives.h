#ifndef LEONIDA_NATIVES_H
#define LEONIDA_NATIVES_H

#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>

/* GTA VI PPSA38500 01.002.001 direct-handler ABI. Arguments are 64-bit
 * slots, not source-level parameters: Entity values occupy two slots. */
typedef struct NativeCtx {
	const uint64_t* args;     /* 0x00 */
	void* result;             /* 0x08 */
	int32_t arg_count;        /* 0x10: slot count */
	uint32_t data_count;      /* 0x14: cleared by the menu */
	unsigned char data[0x30]; /* 0x18: zeroed context scratch */
} NativeCtx;

_Static_assert(offsetof(NativeCtx, args) == 0x00, "native args offset");
_Static_assert(offsetof(NativeCtx, result) == 0x08, "native result offset");
_Static_assert(offsetof(NativeCtx, arg_count) == 0x10, "native count offset");
_Static_assert(offsetof(NativeCtx, data_count) == 0x14, "native data count offset");
_Static_assert(offsetof(NativeCtx, data) == 0x18, "native scratch offset");
_Static_assert(sizeof(NativeCtx) == 0x48, "native context size");

typedef struct NativeResult {
	uint64_t slot[4];
} NativeResult;
typedef struct NativeVector3 {
	float x, y, z, w;
} NativeVector3;

/* Result storage is 32 zeroed bytes, sufficient for the observed results.
 * In particular, do not use nat_call for a two-slot Entity result. */
static inline NativeResult nat_result(uintptr_t handler, const uint64_t* args, int n)
{
	uint64_t empty_args[4] = {0};
	NativeResult result = {{0}};
	NativeCtx ctx = {.args = args ? args : empty_args, .result = &result, .arg_count = n};
	((void (*)(NativeCtx*))handler)(&ctx);
	return result;
}
static inline uint64_t nat_call(uintptr_t handler, const uint64_t* args, int n)
{
	return nat_result(handler, args, n).slot[0];
}
static inline uint64_t nat0(uintptr_t h)
{
	return nat_call(h, NULL, 0);
}
static inline uint64_t nat1(uintptr_t h, uint64_t a)
{
	return nat_call(h, (uint64_t[]){a}, 1);
}
static inline uint64_t nat2(uintptr_t h, uint64_t a, uint64_t b)
{
	return nat_call(h, (uint64_t[]){a, b}, 2);
}
static inline uint64_t nat3(uintptr_t h, uint64_t a, uint64_t b, uint64_t c)
{
	return nat_call(h, (uint64_t[]){a, b, c}, 3);
}
static inline uint64_t nat4(uintptr_t h, uint64_t a, uint64_t b, uint64_t c, uint64_t d)
{
	return nat_call(h, (uint64_t[]){a, b, c, d}, 4);
}
static inline uint64_t nat5(uintptr_t h, uint64_t a, uint64_t b, uint64_t c, uint64_t d, uint64_t e)
{
	return nat_call(h, (uint64_t[]){a, b, c, d, e}, 5);
}
static inline uint64_t nat6(uintptr_t h, uint64_t a, uint64_t b, uint64_t c, uint64_t d, uint64_t e, uint64_t f)
{
	return nat_call(h, (uint64_t[]){a, b, c, d, e, f}, 6);
}

/* The menu puts the IEEE binary32 bits in the low half of a zeroed slot. */
static inline uint64_t nat_float(float value)
{
	union {
		float f;
		uint32_t u;
	} bits = {.f = value};
	return bits.u;
}
static inline float nat_as_float(uint64_t value)
{
	union {
		uint32_t u;
		float f;
	} bits = {.u = (uint32_t)value};
	return bits.f;
}
/* This build's handler writes four contiguous floats directly to result;
 * there is no post-call vector fixup at the observed menu call sites. */
static inline NativeVector3 nat_vec3(uintptr_t handler, const uint64_t* args, int n)
{
	union {
		NativeResult raw;
		NativeVector3 vector;
	} result;
	result.raw = nat_result(handler, args, n);
	return result.vector;
}

#define NATIVE_0x61E3F9C208A4F29D 0x6eed140u    /* 0x61E3F9C208A4F29D: () -> Any */
#define NATIVE_GET_VEHICLE_PED_IS_IN 0x6eeeb50u /* 0xE5D157829F6B52FE: (Entity ped, BOOL includeLast) -> Entity */
#define NATIVE_SET_CLOCK_TIME                                                                                          \
	0x6f144d0u /* 0x04D21127C5AD3A60: (int hour, int minute, int second, BOOL fireEvent) -> void */
#define NATIVE_GET_ENTITY_COORDS 0x6f5d2e0u     /* 0x6C660BB25792A0F9: (Entity p0, BOOL alive) -> Vector3 */
#define NATIVE_SET_ENTITY_INVINCIBLE 0x6f63a70u /* 0x3BD903475A3C78C9: (Entity p0, BOOL toggle) -> void */
#define NATIVE_0xEC63BA54940423B9 0x6f73ed0u    /* 0xEC63BA54940423B9: () -> Any */
#define NATIVE_0xA3DF0FC3F6E71CA9 0x6f753e0u    /* 0xA3DF0FC3F6E71CA9: () -> Any */
#define NATIVE_0x9F47B86CD5A28148 0x6f7f5f0u    /* 0x9F47B86CD5A28148: () -> Any */
#define NATIVE_0xC55C0C33D58CEC75 0x6f7f960u    /* 0xC55C0C33D58CEC75: () -> Any */
#define NATIVE_0x29CB6E04F1C0B50D 0x6f84040u    /* 0x29CB6E04F1C0B50D: () -> Any */
#define NATIVE_0xDF6B189FEBC2F881 0x6f87970u    /* 0xDF6B189FEBC2F881: () -> Any */
#define NATIVE_0x3AB3C0C80248B363 0x6f88150u    /* 0x3AB3C0C80248B363: () -> Any */
#define NATIVE_0x33E80177B03DA5B6 0x6facbf0u    /* 0x33E80177B03DA5B6: () -> Any */
#define NATIVE_0xFCB8DFE9665755DB 0x6fadd30u    /* 0xFCB8DFE9665755DB: () -> Any */
#define NATIVE_0x8D7FC24751107432 0x6faeea0u    /* 0x8D7FC24751107432: () -> Any */
#define NATIVE_0xF3C87E2F9F2FF6B1 0x6faefa0u    /* 0xF3C87E2F9F2FF6B1: (Any out) -> void */
#define NATIVE_0x702229C7017811F7 0x6faf1d0u    /* 0x702229C7017811F7: () -> Any */
#define NATIVE_0x015459341C6A1F83 0x6fb1940u    /* 0x015459341C6A1F83: () -> Any */
#define NATIVE_0xB50C7619AE6B8700 0x6fb2990u    /* 0xB50C7619AE6B8700: (Entity ped, Hash requestHandle) -> void */
#define NATIVE_0x720E1FEEB8C2F549 0x6fc45c0u    /* 0x720E1FEEB8C2F549: () -> Any */
#define NATIVE_0x01F6A4A5A6E8B0E5 0x6fc52e0u    /* 0x01F6A4A5A6E8B0E5: (Hash weather, Any p1) -> void */
#define NATIVE_0xECE1B51627A201A3 0x6fcc050u    /* 0xECE1B51627A201A3: () -> Any */
#define NATIVE_0x2BA240376BEA9F2D 0x6fd76d0u    /* 0x2BA240376BEA9F2D: () -> Any */
#define NATIVE_0xA3B96F8F322C9361 0x6fd8050u    /* 0xA3B96F8F322C9361: () -> Any */
#define NATIVE_0x4097FE9742C2CC15 0x6fd81e0u    /* 0x4097FE9742C2CC15: () -> Any */
#define NATIVE_0x11D6124E121B891A 0x7031c70u    /* 0x11D6124E121B891A: () -> Any */
#define NATIVE_0x066C9A3A33F10EBF 0x7033b20u    /* 0x066C9A3A33F10EBF: () -> Any */
#define NATIVE_SET_PED_CONFIG_FLAG 0x703ee80u   /* 0x40BE3B9CE6EC01B3: (Entity ped, int flagId, BOOL p2) -> void */
#define NATIVE_PLAYER_PED_ID 0x707c1d0u         /* 0x6471F11FF69D8A77: () -> Entity */
#define NATIVE_0xDA47D31E9BE29968 0x707c390u    /* 0xDA47D31E9BE29968: () -> Any */
#define NATIVE_CHANGE_PLAYER_PED                                                                                       \
	0x707c7a0u /* 0x0AB768C90340657C: (Any player, Entity ped, BOOL p2, BOOL p3, BOOL p4) -> BOOL */
#define NATIVE_0xAEF704E212175383 0x70cf0a0u /* 0xAEF704E212175383: () -> Any */
#define NATIVE_0x5CE1AA79C886F927 0x70d06f0u /* 0x5CE1AA79C886F927: () -> Any */
#define NATIVE_0x1B6C104179335083 0x70d0b30u /* 0x1B6C104179335083: () -> Any */
#define NATIVE_0x622A2E49ED7C4747 0x70d0cd0u /* 0x622A2E49ED7C4747: () -> Any */
#define NATIVE_0xAF2E76B07C5728E9 0x70d1280u /* 0xAF2E76B07C5728E9: () -> Any */
#define NATIVE_0x99BABF1DDA091077 0x70d1af0u /* 0x99BABF1DDA091077: () -> Any */
#define NATIVE_0xF848F103C6D37271 0x70d1c90u /* 0xF848F103C6D37271: (Hash model) -> Any */
#define NATIVE_REQUEST_MODEL 0x70d1e10u      /* 0x9DB903CF05D701C5: (Hash model) -> void */
#define NATIVE_IS_MODEL_A_PED 0x70d2250u     /* 0x292E82253C0F6216: (Hash model) -> Any */
#define NATIVE_0xD742B065B5269106 0x70d6590u /* 0xD742B065B5269106: () -> Any */
#define NATIVE_0x34DBCCABDC3002B3 0x70dc760u /* 0x34DBCCABDC3002B3: () -> Any */
#define NATIVE_0x0AEFBBF666EBA88C 0x71104a0u /* 0x0AEFBBF666EBA88C: () -> Any */
#define NATIVE_0xDBAB40D05DCF1C47 0x7110690u /* 0xDBAB40D05DCF1C47: () -> Any */
#define NATIVE_0x4B9BA7B224E42F80 0x71193b0u /* 0x4B9BA7B224E42F80: () -> Any */
#define NATIVE_0xD462AAF772414BFB 0x7152620u /* 0xD462AAF772414BFB: () -> Any */
#define NATIVE_0xD884BE07200F2BE8 0x7162180u /* 0xD884BE07200F2BE8: () -> Any */
#define NATIVE_0x2138E9FF1666FAAD 0x7162260u /* 0x2138E9FF1666FAAD: () -> Any */
#define NATIVE_0xE1CEBD1DD4CBAE05 0x71739e0u /* 0xE1CEBD1DD4CBAE05: () -> Any */
#define NATIVE_0x64F3F1110638A77E 0x7191510u /* 0x64F3F1110638A77E: () -> Any */
#define NATIVE_0xF8D9720AB9633C40 0x7193a60u /* 0xF8D9720AB9633C40: (Entity veh, int token) -> void */
#define NATIVE_0x116EA2F58A73CB9F 0x719e2b0u /* 0x116EA2F58A73CB9F: () -> Any */
#define NATIVE_0x4696A1E656B0C1F5 0x719f040u /* 0x4696A1E656B0C1F5: () -> Any */
#define NATIVE_0xBAF45734DD937C4E 0x71a0790u /* 0xBAF45734DD937C4E: (Entity veh, int token) -> void */
#define NATIVE_0xCAEF901A142F5B16 0x71aa5b0u /* 0xCAEF901A142F5B16: () -> Any */
#define NATIVE_0xFE1F80AD8D9CCCDA 0x71b2690u /* 0xFE1F80AD8D9CCCDA: () -> Any */
#define NATIVE_0x6641A3E95C5A9BCF 0x71b2df0u /* 0x6641A3E95C5A9BCF: (Entity veh, int preset) -> void */

#endif
