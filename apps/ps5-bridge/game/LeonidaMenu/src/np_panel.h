#ifndef LEONIDA_NP_PANEL_H
#define LEONIDA_NP_PANEL_H
/* what a panel is (np_ui.inc, np_text.h) */
#include <stdint.h>
#define NP_PROWS 20      /* rows kept per panel */
#define NP_PSPANS 11     /* spans kept per row (a row of the bridge's keyboard) */
#define NP_BAND_KEY 8    /* band 8 + k: span k stands out (the key chosen) */
#define NP_SPANT 48      /* bytes kept per span */
#define NP_VROWS 12      /* rows shown at once */
typedef struct { uint8_t col, len, r, g, b; char t[NP_SPANT]; } NpSpan;
typedef struct { uint8_t band, n; NpSpan s[NP_PSPANS]; } NpRow;
typedef struct { uint16_t serial; uint8_t on, cols, nrows; NpRow row[NP_PROWS]; } NpPanel;
#endif
