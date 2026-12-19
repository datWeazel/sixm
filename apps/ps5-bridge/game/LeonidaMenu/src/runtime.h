#ifndef LEONIDA_RUNTIME_H
#define LEONIDA_RUNTIME_H
#include <stddef.h>
#include <stdint.h>
#include <stdbool.h>

#include "types.h"
#include "globals.h"

void* memset(void* dest, int value, size_t count);
void* memcpy(void* dest, const void* src, size_t count);
void run_probe(ControlBlock* control);
void acq_hook(intptr_t object);
void dbg_sample(void);
uint64_t menu_entry(intptr_t control);
void dbg_log(uint8_t kind, uint16_t detail);
void sound(uint64_t id);

/* Queue a menu sound for the script thread (4 slots, played 2 frames later), or play it now when the queue is full.
 * No symbol in the original: the body is inlined at every use (sound 0x127f0 is just kMenuSound lookup + this). */
static inline __attribute__((always_inline)) void sound_hash(uint32_t hash)
{
	for (int i = 0; i < 4; ++i)
		if (!g_sndQueue[i]) {
			g_sndQueue[i] = hash;
			g_sndDue[i] = (uint32_t)g_frame + 2;
			return;
		}
	((void (*)(uintptr_t, uint32_t, uint32_t, int, int, float))GAME_PLAY_SOUND)(GAME_SOUND_MANAGER, hash,
	                                                                            GAME_SOUND_BANK, 0, 0, -100.0f);
}

void tp_start_floor(float x, float y, float z);
void warp_seat(float x, float y, uint64_t* ped, intptr_t vehicle, int seat);
uint64_t hero_vehicle(uint64_t* position, uint64_t* vehicle);
bool pv_alive(intptr_t vehicle);
intptr_t vehicle_at(float* position);
uint64_t free_seat(intptr_t vehicle, int ped, int seat);
void tp_start_street(float x, float y);
uint64_t objective_pos(uint32_t* position);
void tp_start_place(uint64_t* place);
uint64_t become(uint8_t (*model)[16], int index);
void ped_delete(uint8_t (*ped)[16]);
void tp_finish(float x, float y, float z, uint64_t* entity, int vehicle);
#endif
