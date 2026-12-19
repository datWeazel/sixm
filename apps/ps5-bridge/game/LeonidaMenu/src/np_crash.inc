/* M15b66: what crashed the game. CE-108255-1 leaves no dump on the console, and most crashes are not in a call of ours.
 * This catches SIGILL/FPE/BUS/SEGV, keeps the registers and the top of the stack in the trace page for the loader
 * (crash-trace.txt, crash-regs.bin), waits for it and then lets the game crash as it would have. */
static NpCrash* s_crash;
static void crash_catch(int sig, void* info, void* ctx)
{
	NpCrash* c = s_crash;
	if (!__sync_bool_compare_and_swap(&c->claimed, 0, 1)) { for (int i = 0; i < 30; ++i) ((int (*)(uint32_t))c->usleep)(100000); return; }
	c->sig = (uint32_t)sig;
	if ((uint64_t)(uintptr_t)info > 0x10000) for (int i = 0; i < 10; ++i) c->info[i] = ((uint64_t*)info)[i];
	for (int i = 0; i < 128; ++i) c->uc[i] = ((uint64_t*)ctx)[i];
	__sync_synchronize();
	c->magic = NPC_MAGIC;
	/* mc_rsp: the context starts 0x40 into Sony's ucontext (0x10 in FreeBSD's); the one near this frame is right */
	uint64_t here = (uint64_t)(uintptr_t)__builtin_frame_address(0), sp = c->uc[((c->uc[0xe8 / 8] & 0xffff) == 0x43 ? 0xf8 : 0xc8) / 8];
	if (sp >= here && sp - here <= 0x10000 && !(sp & 7)) {
		for (uint32_t i = 0; i < 1024; ++i) { if (((sp + i * 8) & 0xfff) == 0 && i > 768) break; c->stack[i] = ((uint64_t*)sp)[i]; c->stackLen = i + 1; }
	}
	for (int i = 0; i < 15; ++i) ((int (*)(uint32_t))c->usleep)(100000);
	((int (*)(int))c->remove)(sig); /* back to the instruction: this time it ends the game */
}

static void crash_init(void)
{
	static int done;
	NpTrace* t = npt();
	if (done || !t) return;
	done = 1;
	NpCrash* c = (NpCrash*)((uintptr_t)t + NPC_OFF);
	if (!c->install || !c->remove || !c->usleep) { duo_log("np: crash catcher: no function for it"); return; }
	s_crash = c;
	static const int kSig[4] = {4, 8, 10, 11};
	char* q = ps(s_buf, "np: crash catcher:");
	for (int i = 0; i < 4; ++i) { q = ps(q, " "); q = px32(q, (uint32_t)((int (*)(int, uintptr_t))c->install)(kSig[i], (uintptr_t)&crash_catch)); }
	duo_log(s_buf);
}
