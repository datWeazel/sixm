/* gcc -O1 -fsanitize=address,undefined -pthread; with an argument: prints a sample list for a picture */
#include <assert.h>
#include <stdio.h>
#include <string.h>
#include <stdlib.h>
#include <pthread.h>
#include "../src/np_panel.h"
#include "../src/np_text.h"
static NpPanel A, B;
static PtlList L;
static char H[PTL_HTML];
static void row(NpPanel* P, int band) { P->on = 1; P->row[P->nrows].band = (uint8_t)band; P->row[P->nrows++].n = 0; }
static void span(NpPanel* P, int col, const char* t)
{
	NpRow* R = &P->row[P->nrows - 1];
	NpSpan* S = &R->s[R->n++];
	S->col = (uint8_t)col; S->len = (uint8_t)strlen(t); S->r = 255; S->g = 16; S->b = 1;
	memcpy(S->t, t, S->len);
}
static void clear(void) { memset(&A, 0, sizeof A); memset(&B, 0, sizeof B); }
static const char* html(int i) { ptl_html(&L, &L.text[i], 7, H, sizeof H); return H; }

static PtlSwap W = {.mid = 1, .w = 0, .r = 2};
static void* writer(void* u)
{
	(void)u;
	for (uint32_t n = 1; n <= 300000; ++n) { PtlList* l = ptl_back(&W); l->serial = n; for (int i = 0; i < PTL_ARENA; i += 64) l->arena[i] = (uint8_t)n; l->used = (uint16_t)n; ptl_give(&W); }
	return 0;
}
int main(int argc, char** argv)
{
	(void)argv;
	clear();
	A.cols = 46;
	row(&A, 1); span(&A, 0, "Shop"); span(&A, 43, "1/9");
	row(&A, 3);
	row(&A, 0); span(&A, 1, "Water"); span(&A, 43, "$5");
	row(&A, 2); span(&A, 1, "Bread & <b>"); span(&A, 42, "$12");
	row(&A, 0); span(&A, 0, "Ann: "); span(&A, 5, "says \"hi\""); span(&A, 15, "now");
	B.cols = 20;
	row(&B, 0); span(&B, 0, "Pr\xc3\xa9nom"); span(&B, 10, "x\xc3"); row(&B, 0); span(&B, 15, "longer than it");
	assert(ptl_make(&L, &A, &B, PTL_SHOWN, 9) && L.mode == PTL_SHOWN && L.serial == 9);
	if (argc > 1) {
		for (int i = 0; i < L.bars; ++i) printf("B %d %d %d %d %d %d %d %d\n", L.bar[i].x, L.bar[i].y, L.bar[i].w, L.bar[i].h, L.bar[i].r, L.bar[i].g, L.bar[i].b, L.bar[i].a);
		for (int i = 0; i < L.texts; ++i) printf("T %d %d %d %d %s\n", L.text[i].x, L.text[i].y, L.text[i].w, L.text[i].right, html(i));
		return 0;
	}
	assert(L.bars == 2 + 2 + 2 && L.texts == 10);
	assert(!strcmp(html(0), "<p align=\"left\"><font face=\"$font7\" size=\"045\"><font color=\"#FF1001\">Shop</font></font></p>"));
	assert(L.text[1].right && L.text[3].right && L.text[5].right && !L.text[0].right);
	assert(L.text[0].x + L.text[0].w <= L.text[1].x + 1); /* the left words stop where the right ones start */
	assert(strstr(html(4), "Bread &amp; &lt;b&gt;"));
	assert(L.text[6].runs == 3 && strstr(html(6), "Ann: </font><font color=\"#FF1001\">says &quot;hi&quot;</font>") == 0 + strstr(H, "Ann: "));
	assert(strstr(H, "> now<")); /* a gap of one column: the space is kept */
	assert(strstr(html(7), "Pr\xc3\xa9nom") && strstr(html(8), ">x?<") && strstr(html(9), ">longer than it<") && !L.text[9].right);
	/* a name longer than its column stays whole and ends where the next word starts */
	clear(); A.cols = 46; row(&A, 2); span(&A, 0, "A server with quite a long name, all of it here"); span(&A, 32, "12/64"); span(&A, 42, "here");
	assert(ptl_make(&L, &A, &B, PTL_SHOWN, 9) && L.texts == 3 && strstr(html(0), "all of it here<") && L.text[0].x + L.text[0].w <= L.text[1].x + 1 && !L.text[0].right && !L.text[1].right && L.text[2].right);
	clear(); A.cols = 46; row(&A, 1); span(&A, 0, "Shop"); span(&A, 43, "1/9"); row(&A, 0); span(&A, 1, "Water"); span(&A, 43, "$5"); row(&A, 0); span(&A, 1, "Bread");
	assert(ptl_make(&L, &A, &B, PTL_SHOWN, 9));
	/* every part inside its panel and the canvas; text boxes inside the panel */
	for (int i = 0; i < L.texts; ++i) assert(L.text[i].x >= 115 && L.text[i].w > 0 && L.text[i].x + L.text[i].w <= (i < 7 ? L.bar[0].x + L.bar[0].w : 3726));
	/* the same list has the same hashes, one letter more has not */
	uint32_t h = ptl_text_hash(&L, &L.text[2]), h3 = ptl_text_hash(&L, &L.text[4]);
	A.row[1].s[0].t[0] = 'w'; ptl_make(&L, &A, &B, PTL_SHOWN, 10);
	assert(ptl_text_hash(&L, &L.text[2]) != h && ptl_text_hash(&L, &L.text[4]) == h3 && h && h3);
	/* hidden, and nothing to show */
	assert(ptl_make(&L, &A, &B, PTL_HIDDEN, 11) && !L.bars && !L.texts);
	/* a full panel scrolls to the chosen row, as panel_draw */
	clear();
	for (int i = 0; i < 20; ++i) { char t[16]; row(&A, i == 15 ? 2 : 0); sprintf(t, "r%d", i); span(&A, 0, t); }
	assert(ptl_make(&L, &A, &B, PTL_SHOWN, 12) && L.texts == 12 && strstr(html(0), ">r8<") && strstr(html(11), ">r19<"));
	/* too many things: said so, nothing half shown */
	clear();
	for (int i = 0; i < 12; ++i) { row(&A, 0); row(&B, 0); for (int k = 0; k < 6; ++k) { span(&A, k * 5, "ab"); span(&B, k * 5, "ab"); } }
	assert(!ptl_make(&L, &A, &B, PTL_SHOWN, 13) && L.mode == PTL_HIDDEN);
	/* the longest text fits its html */
	clear(); A.cols = 255; row(&A, 0);
	for (int k = 0; k < 6; ++k) { char q[49]; memset(q, '"', 48); q[48] = 0; span(&A, k * 8, q); }
	assert(ptl_make(&L, &A, &B, PTL_SHOWN, 14));
	for (int i = 0; i < L.texts; ++i) assert(!strcmp(html(i) + strlen(H) - 4, "</p>"));
	/* rubbish */
	srand(1);
	for (int n = 0; n < 60000; ++n) {
		for (NpPanel* P = &A; P; P = P == &A ? &B : 0) {
			P->on = 1; P->cols = (uint8_t)rand(); P->nrows = (uint8_t)(rand() % (NP_PROWS + 1));
			for (int i = 0; i < P->nrows; ++i) { NpRow* R = &P->row[i]; R->band = (uint8_t)(rand() % 5); R->n = (uint8_t)(rand() % (n % 7 + 1)); for (int k = 0; k < R->n; ++k) { R->s[k].col = (uint8_t)(rand() % 60); R->s[k].len = (uint8_t)(rand() % 49); for (int j = 0; j < 48; ++j) R->s[k].t[j] = (char)rand(); } }
		}
		if (ptl_make(&L, &A, &B, PTL_SHOWN, (uint32_t)n)) for (int i = 0; i < L.texts; ++i) { html(i); assert(strlen(H) < sizeof H - 1 && !strcmp(H + strlen(H) - 4, "</p>")); assert(L.text[i].w > 0); ptl_text_hash(&L, &L.text[i]); }
	}
	/* two threads: never a torn list, never an older one, the last one arrives */
	pthread_t t; pthread_create(&t, 0, writer, 0);
	for (uint32_t last = 0; last != 300000;) { const PtlList* l = ptl_take(&W); assert(l->serial >= last); for (int i = 0; i < PTL_ARENA; i += 64) assert(l->arena[i] == (uint8_t)l->serial); last = l->serial; }
	pthread_join(t, 0);
	puts("text_test ok");
	return 0;
}
