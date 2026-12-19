/* M15b76: draws np_label.h's words with the name plates' painter (np_pnut.inc), nearest first, never over a panel. */
#define NPL_RECTS 170
static NpLabels s_lab;
static int s_labShown;
static void label_take(const uint8_t* b, int n, int frame) { if (!npl_take(&s_lab, b, n, frame)) s_bad++; }
__attribute__((noinline)) static void label_tick(int frame)
{
	int tags = s_pnTagBoxes;
	s_pnTagBoxes = 0;
	npl_quiet(&s_lab, frame);
	if (!s_lab.n || s_ime || g_open || pn_faded()) return;
	NativeVector3 cc = nat_vec3(NP_CAM_COORD, NULL, 0), cr = nat_vec3(NP_CAM_ROT, (uint64_t[]){2}, 1);
	union { uint64_t u; float f; } fv = {nat_call(PN_CAM_FOV, NULL, 0)};
	if (!(sane(cc.x) && sane(cc.y) && sane(cc.z) && sane(cr.x) && sane(cr.z))) return;
	pn_aspect();
	float hf = (fv.f > 5.f && fv.f < 150.f ? fv.f : 50.f) * 0.5f * (3.14159265f / 180.f), chf = np_cos(hf);
	float tn = chf > 0.01f ? np_sin(hf) / chf : 1.f;
	float sz = np_sin(cr.z), cz = np_cos(cr.z), sp = np_sin(cr.x), cp = np_cos(cr.x);
	float F[3] = {-sz * cp, cz * cp, sp}, R[2] = {cz, sz}, U[3] = {sz * sp, -cz * sp, cp};
	float placed[NPL_MOST + 2 + PN_TAG_MAX][4];
	int np_ = 0, left = NPL_RECTS;
	for (int sf = 0; sf < 2; ++sf) if (pn_panel_box(sf, placed[np_])) np_++;
	for (int i = 0; i < tags; ++i) __builtin_memcpy(placed[np_++], s_pnTagBox[i], sizeof placed[0]);
	for (int k = 0; k < s_lab.n; ++k) {
		const NpLabel* L = &s_lab.l[k];
		float d0 = L->at[0] - cc.x, d1 = L->at[1] - cc.y, d2 = L->at[2] - cc.z, zf = d0 * F[0] + d1 * F[1] + d2 * F[2];
		if (zf < 0.3f) continue;
		float sx = 0.5f + 0.5f * (d0 * R[0] + d1 * R[1]) / (zf * tn * s_aspect), sy = 0.5f - 0.5f * (d0 * U[0] + d1 * U[1] + d2 * U[2]) / (zf * tn);
		if (sx < 0.04f || sx > 0.96f || sy < 0.08f || sy > 0.96f) continue;
		/* SixM's labels.rs look(): smaller with the distance, gone over the last quarter. The camera stands behind us: 5 m more */
		float far = pn_sqrt(d0 * d0 + d1 * d1 + d2 * d2) / (L->range + 5.f), t = (1.f - far) * 4.f;
		t = t < 0.f ? 0.f : t > 1.f ? 1.f : t;
		float op = t * t * (3.f - 2.f * t), scale = (1.f - 0.28f * (far > 1.f ? 1.f : far)) * L->size / 100.f;
		if (op <= 0.03f) continue;
		int need = 2;
		for (int i = 0; i < L->n; ++i) if (L->text[i] != ' ') need += pn_glyph((uint8_t)L->text[i], 0, 0, 0, 0, 0, 0, 0, 0, 0);
		if (!s_pltUp && (need > left || need > pn_rect_room())) continue;
		float dy = 0.00295f * scale, dx = dy / s_aspect, w = (L->n * 4 + 6) * dx, h = 9 * dy, x0 = sx - w / 2, y0 = sy - h / 2;
		int clash = 0;
		for (int i = 0; i < np_ && !clash; ++i) clash = x0 < placed[i][2] && x0 + w > placed[i][0] && y0 < placed[i][3] && y0 + h > placed[i][1];
		if (clash) continue;
		PltPlate* P = (npt_sw() & NPS_PANEL_TEXT) ? plates_new(x0, y0, w, h, op) : 0;
		if (P) { __builtin_memcpy(P->name, L->text, L->n); P->label = 1; __builtin_memcpy(P->rgb, L->rgb, 3); }
		if (P && s_pltUp) goto shown;
		if (!np_rect(x0, y0, w, h, 23, 21, 32, (int)(200.f * op))) return;
		np_rect(x0, y0 + h - dy, w, dy, L->rgb[0], L->rgb[1], L->rgb[2], (int)(247.f * op));
		for (int i = 0; i < L->n; ++i)
			if (L->text[i] != ' ' && pn_glyph((uint8_t)L->text[i], x0 + (4 + i * 4) * dx, y0 + 2 * dy, dx, dy, L->rgb[0], L->rgb[1], L->rgb[2], (int)(op * 255.f), 1) < 0) return;
		left -= need;
	shown:;
		float* p = placed[np_++]; p[0] = x0; p[1] = y0; p[2] = x0 + w; p[3] = y0 + h;
		if (!s_labShown++) duo_log("np: a script's label is on the screen");
	}
}
