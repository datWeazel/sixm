#ifndef LEONIDA_GFX_H
#define LEONIDA_GFX_H

#include <stdint.h>
#include <stdbool.h>

#include "layout.h"

void gfx_tick(void* hud);
void rect(void* movie, void* field, int color, double x, double y, double width, double height, double alpha);
bool txd_ready(uintptr_t dictionary);
void anim_make(void* movie, void* state, uint32_t index);
void sep_draw(void* movie, int graphics_index, uint32_t text_index, const char* label);

#endif
