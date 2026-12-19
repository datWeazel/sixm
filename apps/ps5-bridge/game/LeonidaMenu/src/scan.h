#ifndef LEONIDA_SCAN_H
#define LEONIDA_SCAN_H

#include <stdint.h>

uint32_t pv_scan(void);
void wd_scan(void);
void vc_rows(uint64_t vehicle, intptr_t data);
void vc_fill(uint64_t vehicle, intptr_t data);
intptr_t* vc_item_def(uint32_t hash);
uint32_t vc_paint_rgb(int index, uint32_t* rgb);
int vc_collect(intptr_t list, intptr_t data, uint64_t category, int mode);
int vc_add_from(intptr_t hashes, uint32_t count, int category, uint32_t start);

#endif
