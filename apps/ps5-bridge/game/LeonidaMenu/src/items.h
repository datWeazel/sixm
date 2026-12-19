#ifndef LEONIDA_ITEMS_H
#define LEONIDA_ITEMS_H

#include "types.h"

int get_item(int page, int index, MenuItem* item, char* label);
int32_t page_items(int32_t page);
void html_c(char* out, const char* align, int font, unsigned size, const char* text);
char* iapp(char* out, int value);
const char* cat_name(const char* fallback, uint32_t hash);
const char* game_name(uint32_t hash, const char* fallback);
const char* vc_cat_name(unsigned category);
const char* lbl_text(uint32_t hash);
void fontapp(char* out, unsigned font);
char* hexapp(char* out, uint32_t value);
void wd_label(char* out, uint32_t hash);
void place_text(char* out, const PlaceRow* place);
void pv_name(char* out, unsigned index);
void outfit_label(char* out, uint32_t hash, int index);
uint32_t veh_item_label(const void* item);
const char* gta6_hud_sound_name(int hash);

#endif
