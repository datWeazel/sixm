/* M15b71: draws np_fade.h's cover; before the panels, so they stay readable, as on PC */
static NpFade s_f;
static int s_fLogs, s_fWas;
static void fade_take(const uint8_t* b, int n, int frame) { if (!npfade_take(&s_f, b, n, frame)) s_bad++; }
static void fade_tick(int frame)
{
	int a = npfade_tick(&s_f, frame);
	if (!pt_cover(a) && a) np_rect(0.f, 0.f, 1.f, 1.f, 0, 0, 0, a);
	int is = a == 255 ? 2 : a ? 1 : 0;
	if (is != s_fWas && is != 1 && s_fLogs++ < 60) duo_log(is ? "np: screen black" : s_f.live ? "np: screen clear" : "np: screen clear (the bridge went quiet)");
	if (is != 1) s_fWas = is;
}
