#ifndef LEONIDA_VISUAL_H
#define LEONIDA_VISUAL_H

/* Applies the VI-Patch post-effect toggles (visual_sites.h) to the game's code once per script
 * frame: a row's int value is compared with the state last written and the site bytes are swapped
 * when they differ.  The state lives in this function, so it survives closing the menu. */
void visual_tick(void);

#endif
