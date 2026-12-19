/*
 * LeonidaLoader — reconstructed from LeonidaLoader.elf (ps5-payload-sdk payload, Homebrew clang/LLD 22.1.8).
 *
 * Injects the embedded freestanding menu image (menu_elf_start..menu_elf_end, see menu_blob.S) into the running
 * GTA VI process (PPSA38500 01.002.001, eboot mapped at 0x400000, no ASLR) through the ps5debug-NG server on
 * 127.0.0.1:744, then installs three hooks:
 *   - game fn-ptr slot 0xa7ea780 (pad/input callback)  -> menu pad_hook
 *   - game fn-ptr slot 0xa6caff0 (OnAcquire, 0x1b53b30) -> menu acq_hook
 *   - the `call 0x401050` (native lock) inside the PLAYER_PED_ID handler (0x707c1d0) -> trampoline -> script_hook
 * Every address below is a game runtime address.
 *
 * Function addresses in comments are offsets in the original LeonidaLoader.elf.
 */
#include <pthread.h>
#include <time.h>
#include <errno.h>
#include <sys/socket.h>
#include <netinet/in.h>
#include <arpa/inet.h>
#include <ps5/mdbg.h>
#include <ps5/kernel.h>

#include <elf.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/sysctl.h>
#include <sys/types.h>
#include <sys/stat.h>
#include <sys/user.h>
#include <netinet/in.h>
#include <unistd.h>

#include "menu_syms.h" /* MENU_SYM_* offsets of the embedded menu image (generated from its symtab) */
#include "visual_sites.h" /* LeonidaMenu/src: eboot pages the menu writes for its post-effect toggles */

#define LOG_PATH "/data/leonida_loader.log"

/* ps5debug-NG wire protocol (ps5debug-NG/common/include/protocol.h) */
#define PS5DEBUG_PORT 744
#define PACKET_MAGIC 0xFFAABBCCu
#define CMD_PROC_READ 0xBDAA0002u
#define CMD_PROC_WRITE 0xBDAA0003u
#define CMD_PROC_PROTECT 0xBDAA0008u
#define CMD_PROC_ALLOC 0xBDAA000Bu
#define CMD_PROC_ALLOC_HINTED 0xBDAA000Eu
#define CMD_SUCCESS 0x80000000u

struct cmd_packet {
	uint32_t magic;
	uint32_t cmd;
	uint32_t datalen;
} __attribute__((packed));

struct cmd_proc_rw_packet {
	uint32_t pid;
	uint64_t address;
	uint32_t length;
} __attribute__((packed));

struct cmd_proc_protect_packet {
	uint32_t pid;
	uint64_t address;
	uint32_t length;
	uint32_t prot;
} __attribute__((packed));

struct cmd_proc_alloc_packet {
	uint32_t pid;
	uint32_t length;
} __attribute__((packed));

struct cmd_proc_alloc_hinted_packet {
	uint32_t pid;
	uint64_t hint;
	uint32_t length;
} __attribute__((packed));

/* Game (PPSA38500 01.002.001) runtime addresses */
#define GAME_IMAGE_BASE 0x400000ul
#define GAME_PAD_CALLBACK_SLOT 0xa7ea780ul  /* fn ptr called with the pad state; replaced by pad_hook */
#define GAME_ONACQUIRE_SLOT 0xa6caff0ul     /* fn ptr; replaced by acq_hook */
#define GAME_ONACQUIRE_ORIG 0x1b53b30ul     /* expected original value of GAME_ONACQUIRE_SLOT */
#define GAME_PLAYER_PED_ID 0x707c1d0ul      /* native handler PLAYER_PED_ID (0x6471F11FF69D8A77) */
#define GAME_NATIVE_LOCK 0x401050ul         /* called at the start of every native handler */
#define GAME_HUD_LIST 0xeb6f4d0ul           /* pointer to {.., +0x1c u32 count, +0x20 entries[]} */

/* Control page: the menu finds everything it needs here (see LeonidaMenu/src/types.h ControlBlock). */
#define CTRL_ADDR 0x9200000000ul
#define CTRL_PAGE_SIZE 0x4000
#define CTRL_MAGIC 0x324c4e454d534242ul /* "BBSMENL2" */
#define EXT_SIZE 0x10000

extern const uint8_t menu_elf_start[];
extern const uint8_t menu_elf_end[];

static int PID = -1;
static int g_sock = -1;

// 0x9370
static void LOG(const char *msg)
{
	FILE *f = fopen(LOG_PATH, "a");
	if (!f) return;
	fputs(msg, f);
	fputc('\n', f);
	fclose(f);
}

static bool send_all(const void *buf, int len)
{
	const uint8_t *p = buf;
	while (len) {
		int n = (int)write(g_sock, p, len);
		if (n <= 0) return false;
		len -= n;
		p += n;
	}
	return true;
}

static bool recv_all(void *buf, int len)
{
	uint8_t *p = buf;
	while (len) {
		int n = (int)read(g_sock, p, len);
		if (n <= 0) return false;
		len -= n;
		p += n;
	}
	return true;
}

static bool send_cmd(uint32_t cmd, const void *body, uint32_t len)
{
	struct cmd_packet hdr = {PACKET_MAGIC, cmd, len};
	return send_all(&hdr, sizeof(hdr)) && send_all(body, len);
}

static bool recv_status_ok(void)
{
	uint32_t status = 0;
	return recv_all(&status, sizeof(status)) && status == CMD_SUCCESS;
}

// 0x9bc0
static int dbg_status(void)
{
	return recv_status_ok() ? 0 : -1;
}

// 0x9a80
static void dbg_read(int pid, uint64_t addr, void *buf, int len)
{
	struct cmd_proc_rw_packet rp = {pid, addr, len};
	if (!send_cmd(CMD_PROC_READ, &rp, sizeof(rp))) return;
	if (!recv_status_ok()) return;
	recv_all(buf, len);
}

/* M2b: dbg_read that reports failure (game gone / ps5debug gone). */
static bool dbg_read_ok(int pid, uint64_t addr, void *buf, int len)
{
	struct cmd_proc_rw_packet rp = {pid, addr, len};
	if (!send_cmd(CMD_PROC_READ, &rp, sizeof(rp))) return false;
	if (!recv_status_ok()) return false;
	return recv_all(buf, len);
}

/* M2b log pump: the menu writes duo log lines into a ring at CTRL_ADDR + 0x3880 (the game process
 * cannot open files under /data); copy them to /data/leonida_duo/duo.log until the game exits. */
#define DUO_RING (CTRL_ADDR + 0x3880)
#define DUO_RING_MAGIC 0x474e4952u
#define DUO_RING_LINES 14
#define DUO_RING_LEN 128
#define DUO_LOG "/data/leonida_duo/duo.log"
/* M15b26: crash trace and switches (LeonidaMenu/src/np_trace.h) */
#define NPT_NAMES
#include "../../LeonidaMenu/src/np_trace.h"
#include "np_native_names.h"
#define DUO_SWITCHES "/data/leonida_duo/switches.txt"
#define DUO_TRACE "/data/leonida_duo/crash-trace.txt"
static uint64_t g_trace; /* ext + NPT_OFF in the game, 0 until installed */
static char g_swText[480];

static void duo_out(const char *line)
{
	FILE *f = fopen(DUO_LOG, "a");
	if (!f) return;
	fputs(line, f);
	fputc('\n', f);
	fclose(f);
}

/* M12d: player 1's network controller. The game may not listen on a port (EACCES), so the loader does: a thread
 * receives the rig's UDP packets on 9300 and writes each straight into the control page (CTRL + 0x3FA0, after the
 * log ring), where the game's pad callback picks it up. Kernel debug write (mdbg) when allowed, else ps5debug. */
#define LDP_ADDR (CTRL_ADDR + 0x3FA0)
static void dbg_write(int pid, uint64_t addr, const void *buf, int len);
static pthread_mutex_t g_dbgLock = PTHREAD_MUTEX_INITIALIZER;
/* M12f: fastest path first: the game can't listen, but it can send. It says hello ("LDPH") to 127.0.0.1:9300 from its
 * own socket every second; the loader then forwards each controller packet to that address at once (no debug
 * round trip). Without a hello, the control-page write via ps5debug, always with the newest packet only. */
static void *ldp_thread(void *arg)
{
	(void)arg;
	char msg[160];
	int s = socket(AF_INET, SOCK_DGRAM, 0);
	struct sockaddr_in a;
	memset(&a, 0, sizeof(a));
	a.sin_len = sizeof(a);
	a.sin_family = AF_INET;
	a.sin_port = htons(9300);
	a.sin_addr.s_addr = htonl(INADDR_ANY);
	int one = 1;
	if (s >= 0) setsockopt(s, SOL_SOCKET, SO_REUSEADDR, &one, sizeof(one));
	if (s < 0 || bind(s, (struct sockaddr *)&a, sizeof(a)) < 0) {
		snprintf(msg, sizeof msg, "==== ldp: loader could not listen on UDP 9300 (socket %d errno %d) ====", s, errno);
		duo_out(msg);
		return NULL;
	}
	duo_out("==== ldp: loader listening on UDP 9300 ====");
	uint8_t b[64];
	uint32_t blk[6], last[2] = {0, 0}, prev[3] = {0, 0x80808080u, 0};
	int have[2] = {0, 0}, fresh = 0, viaMdbg = -1, fwdErr = 0;
	struct sockaddr_in game;
	memset(&game, 0, sizeof(game));
	struct timespec tw = {0, 0}, th = {0, 0};
	for (;;) {
		struct sockaddr_in from;
		socklen_t fl = sizeof(from);
		/* blocking for the first packet, then drain whatever else is queued: only the newest counts */
		int n = recvfrom(s, b, sizeof b, fresh ? MSG_DONTWAIT : 0, (struct sockaddr *)&from, &fl);
		struct timespec tn;
		clock_gettime(CLOCK_MONOTONIC, &tn);
		if (n >= 4 && !memcmp(b, "LDPH", 4)) { /* hello from the game */
			int isNew = game.sin_port != from.sin_port || game.sin_addr.s_addr != from.sin_addr.s_addr || !game.sin_port;
			game = from;
			th = tn;
			if (isNew) {
				snprintf(msg, sizeof msg, "==== ldp: game said hello from port %u: forwarding packets to it ====", ntohs(from.sin_port));
				duo_out(msg);
			}
			continue;
		}
		if (n >= 20 && !memcmp(b, "LDP1", 4)) {
			uint32_t seq;
			memcpy(&seq, b + 4, 4);
			int sl = b[18] & 1; /* M12h: player 1's and player 2's senders each have their own sequence */
			if (!(have[sl] && (int32_t)(seq - last[sl]) <= 0 && last[sl] - seq < 1000)) { /* not a late packet */
				last[sl] = seq;
				have[sl] = 1;
				blk[0] = 0x3150444cu; /* "LDP1" */
				blk[1] = seq;
				memcpy(&blk[2], b + 8, 12);
				blk[5] = from.sin_addr.s_addr;
				fresh = 1;
				/* forward right away while the game's hello is recent (3 s) */
				long hm = (tn.tv_sec - th.tv_sec) * 1000 + (tn.tv_nsec - th.tv_nsec) / 1000000;
				if (game.sin_port && hm < 3000) {
					if (sendto(s, blk, 24, 0, (struct sockaddr *)&game, sizeof(game)) == 24) { fresh = 0; continue; }
					if (!fwdErr++) { snprintf(msg, sizeof msg, "==== ldp: forward to the game failed (errno %d) ====", errno); duo_out(msg); }
				}
			}
			continue; /* drain on */
		}
		if (n >= 0) continue; /* something else */
		/* queue empty (EAGAIN) with a packet still to deliver: control-page write */
		if (!fresh) continue;
		fresh = 0;
		if (viaMdbg != 0) {
			int r = mdbg_copyin(PID, blk, LDP_ADDR, 24);
			if (viaMdbg < 0) {
				viaMdbg = r == 0;
				snprintf(msg, sizeof msg, "==== ldp: control-page write via %s (rc %d errno %d) ====", viaMdbg ? "kernel debug" : "ps5debug", r, errno);
				duo_out(msg);
			}
			if (viaMdbg) continue;
		}
		long ms = (tn.tv_sec - tw.tv_sec) * 1000 + (tn.tv_nsec - tw.tv_nsec) / 1000000;
		if (!memcmp(prev, &blk[2], 12) && ms < 40) continue;
		memcpy(prev, &blk[2], 12);
		tw = tn;
		pthread_mutex_lock(&g_dbgLock);
		dbg_write(PID, LDP_ADDR, blk, 24);
		pthread_mutex_unlock(&g_dbgLock);
	}
	return NULL;
}


/* M13a: net play relay. The laptop bridge (SixM or ViceLink, SXB1 protocol) talks to UDP 30181 here; the game can't
 * listen, so it says SXB1 HELLO to 127.0.0.1:30181 from its own socket. Bridge -> game: STATUS / PEER / LEFT are
 * passed to the game's port; KNOCK sets the bridge address (switched only after 5 s of silence from the old one).
 * Game -> bridge: HELLO / STATE. Nothing else is passed either way. */
static void *sxb_thread(void *arg)
{
	(void)arg;
	char msg[160];
	int s = socket(AF_INET, SOCK_DGRAM, 0);
	struct sockaddr_in a;
	memset(&a, 0, sizeof(a));
	a.sin_len = sizeof(a);
	a.sin_family = AF_INET;
	a.sin_port = htons(30181);
	a.sin_addr.s_addr = htonl(INADDR_ANY);
	int one = 1;
	if (s >= 0) setsockopt(s, SOL_SOCKET, SO_REUSEADDR, &one, sizeof(one));
	if (s < 0 || bind(s, (struct sockaddr *)&a, sizeof(a)) < 0) {
		snprintf(msg, sizeof msg, "==== net play: loader could not listen on UDP 30181 (socket %d errno %d) ====", s, errno);
		duo_out(msg);
		return NULL;
	}
	duo_out("==== net play: loader listening on UDP 30181 for the bridge ====");
	static uint8_t b[1536]; /* M15a: PANEL / NOTIFY are up to ~1.2 KB */
	struct sockaddr_in game, bridge;
	memset(&game, 0, sizeof(game));
	memset(&bridge, 0, sizeof(bridge));
	struct timespec tb = {0, 0};
	int ours = 0;
	unsigned long toGame = 0, toBridge = 0, dropped = 0, lastLog = 0;
	for (;;) {
		struct sockaddr_in from;
		socklen_t fl = sizeof(from);
		int n = recvfrom(s, b, sizeof b, 0, (struct sockaddr *)&from, &fl);
		if (n < 5 || memcmp(b, "SXB1", 4)) { if (n >= 0) dropped++; continue; }
		struct timespec tn;
		clock_gettime(CLOCK_MONOTONIC, &tn);
		int local = from.sin_addr.s_addr == htonl(INADDR_LOOPBACK);
		if (local) { /* the game */
			if (b[4] == 1 && n == 9) { /* HELLO */
				if (game.sin_port != from.sin_port) {
					snprintf(msg, sizeof msg, "==== net play: game said hello from port %u ====", ntohs(from.sin_port));
					duo_out(msg);
				}
				game = from;
			}
			/* HELLO / STATE / (M15a) PAD / HIT, (M15b5) MIC: 20 ms of 16 kHz mono, exact sizes only */
			if ((b[4] == 0x6f && n >= 57 && n <= 1400 /* M15b76: a game function's answer */) || (b[4] == 13 && n == 8 + 640) || (b[4] == 1 && n == 9) || (b[4] == 2 && n == 101) || (b[4] == 10 && n == 9) || (b[4] == 11 && n == 38) || (b[4] == 16 && n == 9) /* M15b50-pnut: SWING */ || (b[4] >= 0x60 && b[4] <= 0x70 && n >= 8 && n <= 207) /* M15b66: WANTED */ || (b[4] == 12 && n >= 7 && n <= 207 && n == 7 + b[6])) { /* M15b: TEXT */
				if (bridge.sin_port && sendto(s, b, n, 0, (struct sockaddr *)&bridge, sizeof(bridge)) == n) toBridge++;
			} else dropped++;
		} else { /* the network */
			long quiet = (tn.tv_sec - tb.tv_sec) * 1000 + (tn.tv_nsec - tb.tv_nsec) / 1000000;
			int same = bridge.sin_port == from.sin_port && bridge.sin_addr.s_addr == from.sin_addr.s_addr;
			if (!same) {
				if (b[4] != 6 || (bridge.sin_port && quiet < 5000)) { dropped++; continue; } /* only a KNOCK takes over */
				bridge = from;
				/* M15b76: is it on this PS5? The way to one's own address starts at that same address. */
				ours = 0;
				int q = socket(AF_INET, SOCK_DGRAM, 0);
				struct sockaddr_in me;
				socklen_t ml = sizeof(me);
				if (q >= 0) {
					if (!connect(q, (struct sockaddr *)&from, sizeof(from)) && !getsockname(q, (struct sockaddr *)&me, &ml)) ours = me.sin_addr.s_addr == from.sin_addr.s_addr;
					close(q);
				}
				uint8_t ip[4];
				memcpy(ip, &from.sin_addr.s_addr, 4);
				snprintf(msg, sizeof msg, "==== net play: bridge at %u.%u.%u.%u:%u (%s) ====", ip[0], ip[1], ip[2], ip[3], ntohs(from.sin_port), ours ? "this PS5" : "another device: no game functions for scripts");
				duo_out(msg);
			}
			tb = tn;
			/* STATUS / PEER / LEFT, (M15a) PANEL / NOTIFY / CMD, and (M15b5) SPEAK: voice to play, (M15b46) LOOK */
			if (b[4] < 3 || b[4] == 6 || (b[4] > 9 && b[4] != 14 && b[4] != 15) || n > 1400) { if (b[4] != 6) dropped++; continue; }
			if (b[4] == 9 && b[5] == 72 && !ours) { dropped++; continue; } /* M15b76: game functions only for a bridge on this PS5 */
			if (game.sin_port && sendto(s, b, n, 0, (struct sockaddr *)&game, sizeof(game)) == n) toGame++;
		}
		if ((unsigned long)tn.tv_sec >= lastLog + 60) {
			if (lastLog) {
				snprintf(msg, sizeof msg, "==== net play relay: %lu to game, %lu to bridge, %lu dropped ====", toGame, toBridge, dropped);
				duo_out(msg);
			}
			lastLog = tn.tv_sec;
		}
	}
	return NULL;
}

/* M15b26: switches.txt, one word per line (# starts a comment). Defaults are M15b25's. */
static int switches_read(uint32_t *sw, uint32_t *maxp)
{
	*sw = NPS_PNUT_TAGS; /* M15b76: the names over other players show unless "no_tags" says not */
	int noTags = 0;
	*maxp = 8;
	FILE *f = fopen(DUO_SWITCHES, "r");
	if (!f) return 0;
	char line[96];
	while (fgets(line, sizeof line, f)) {
		char *q = line;
		while (*q == ' ' || *q == '\t') q++;
		if (!strncmp(q, "shots", 5)) *sw |= NPS_SHOTS;
		else if (!strncmp(q, "no_cars", 7)) *sw |= NPS_NO_CARS;
		else if (!strncmp(q, "no_weapons", 10)) *sw |= NPS_NO_WEAPONS;
		else if (!strncmp(q, "no_markers", 10)) *sw |= NPS_NO_MARKERS;
		else if (!strncmp(q, "no_trace", 8)) *sw |= NPS_NO_TRACE;
		else if (!strncmp(q, "old_move", 8)) *sw |= NPS_OLD_MOVE;
		else if (!strncmp(q, "b34_move", 8)) *sw |= NPS_B34_MOVE;
		else if (!strncmp(q, "turn_far", 8)) *sw |= NPS_TURN_FAR;
		else if (!strncmp(q, "turn_straight", 13)) *sw |= NPS_TURN_STRAIGHT;
		else if (!strncmp(q, "any_means", 9)) *sw |= NPS_ANY_MEANS;
		else if (!strncmp(q, "no_server_fx", 12)) *sw |= NPS_NO_SERVER_FX; /* M15b43m */
		else if (!strncmp(q, "outfit_probe", 12)) *sw |= NPS_OUTFIT;
		else if (!strncmp(q, "looks", 5)) *sw |= NPS_LOOKS;
		else if (!strncmp(q, "look_fresh", 10)) *sw |= NPS_LOOK_FRESH;
		else if (!strncmp(q, "outfit_any", 10)) *sw |= NPS_OUTFIT_ANY;
		else if (!strncmp(q, "pnut_hits", 9)) *sw |= NPS_PNUT_HITS; /* M15b50-pnut */
		else if (!strncmp(q, "pnut_world", 10)) *sw |= NPS_PNUT_WORLD;
		else if (!strncmp(q, "pnut_tags", 9)) *sw |= NPS_PNUT_TAGS;
		else if (!strncmp(q, "no_tags", 7)) noTags = 1;
		else if (!strncmp(q, "pnut_cars", 9)) *sw |= NPS_PNUT_CARS;
		else if (!strncmp(q, "pnut_swings", 11)) *sw |= NPS_PNUT_SWINGS;
		else if (!strncmp(q, "pnut_guns", 9)) *sw |= NPS_PNUT_GUNS;
		else if (!strncmp(q, "pnut_density", 12)) *sw |= NPS_PNUT_DENSITY;
		else if (!strncmp(q, "panel_text", 10)) *sw |= NPS_PANEL_TEXT; /* XEL port */
		else if (!strncmp(q, "xel_fx", 6)) *sw |= NPS_XEL_FX;
		else if (!strncmp(q, "xel_anim", 8)) *sw |= NPS_XEL_ANIM;
		else if (!strncmp(q, "xel_scene", 9)) *sw |= NPS_XEL_SCENE;
		else if (!strncmp(q, "xel_health", 10)) *sw |= NPS_XEL_HEALTH;
		else if (!strncmp(q, "mark_names", 10)) *sw |= NPS_MARK_NAMES;
		else if (!strncmp(q, "no_xel", 6)) *sw |= NPS_NO_XEL;
		else if (!strncmp(q, "max_puppets", 11)) {
			int v = atoi(q + 11);
			*maxp = (uint32_t)(v < 0 ? 0 : v > 8 ? 8 : v);
		}
	}
	fclose(f);
	if (noTags) *sw &= ~(uint32_t)NPS_PNUT_TAGS;
	return 1;
}

static NpTrace g_trCopy;
static int g_trHave;
static long g_trTick;

static int trace_read(NpTrace *t)
{
	static NpTrace tmp; /* M15b26b: a failed or cleared read must not overwrite the last good copy */
	pthread_mutex_lock(&g_dbgLock);
	int ok = dbg_read_ok(PID, g_trace, &tmp, sizeof(tmp));
	pthread_mutex_unlock(&g_dbgLock);
	if (!ok || tmp.h.magic != NPT_MAGIC) return 0;
	memcpy(t, &tmp, sizeof(tmp));
	return 1;
}

static const char *nat_name(uint32_t fn)
{
	for (unsigned i = 0; i < sizeof(kNpNatives) / sizeof(kNpNatives[0]); ++i)
		if (kNpNatives[i].fn == fn) return kNpNatives[i].name;
	return "?";
}

static void trace_write(const NpTrace *t, const char *why, long ageMs)
{
	FILE *f = fopen(DUO_TRACE, "w");
	if (!f) return;
	time_t now = time(NULL);
	fprintf(f, "==== Leonida Duo M15b76 crash trace, %s", ctime(&now));
	fprintf(f, "why: %s\n", why);
	if (ageMs > 0) fprintf(f, "this copy of the rings was taken %ld ms before that\n", ageMs);
	fprintf(f, "switches: %s\nlast game frame: %u\n\n", g_swText, t->h.frame);
	if (t->h.busy) {
		const NpTraceNat *e = &t->nat[(t->h.busy - 1) % NPT_NATS];
		fprintf(f, "A GAME CALL WAS STILL RUNNING: %s (0x%x) for #%u, %u args, a2=0x%08x a4=0x%08x, frame %u\n\n",
		        nat_name(e->fn), e->fn, e->peer, e->n, e->a2, e->a4, e->frame);
	} else
		fprintf(f, "no net play game call was running: the game stopped somewhere else (its own update, a task, streaming)\n\n");
	uint32_t n = t->h.steps, i = n > NPT_STEPS ? n - NPT_STEPS : 0;
	fprintf(f, "net play steps, oldest first (%u in all):\n", n);
	for (; i < n; ++i) {
		const NpTraceStep *e = &t->step[i % NPT_STEPS];
		fprintf(f, "  [%u] #%u %s a=0x%08x b=0x%08x\n", e->frame, e->peer, e->step < NPT_COUNT ? kNptStep[e->step] : "?", e->a, e->b);
	}
	n = t->h.nats; i = n > NPT_NATS ? n - NPT_NATS : 0;
	fprintf(f, "\nlast game calls, oldest first (%u in all):\n", n);
	for (; i < n; ++i) {
		const NpTraceNat *e = &t->nat[i % NPT_NATS];
		fprintf(f, "  [%u] #%u %s (0x%x) args %u a2=0x%08x a4=0x%08x%s\n", e->frame, e->peer, nat_name(e->fn), e->fn, e->n, e->a2,
		        e->a4, e->done ? "" : "  <- NOT FINISHED");
	}
	fclose(f);
}

static void trace_append(const char *line)
{
	FILE *f = fopen(DUO_TRACE, "a");
	if (!f) return;
	fputs(line, f);
	fputc('\n', f);
	fclose(f);
}

/* the game is gone: keep what we have */
static void trace_final(long tick, int stalled, const char *why)
{
	char msg[160];
	if (stalled) {
		snprintf(msg, sizeof msg, "then: %s (so it was a crash)", why);
		trace_append(msg);
		duo_out("==== crash trace: /data/leonida_duo/crash-trace.txt (taken when the game stopped advancing) ====");
	} else if (g_trHave) {
		trace_write(&g_trCopy, why, (tick - g_trTick) * 50);
		duo_out("==== crash trace: /data/leonida_duo/crash-trace.txt (last copy before the game went) ====");
	}
}

/* M15b66: the game's crash catcher left registers and stack: add them to the trace, raw copy in crash-regs.bin */
static uint64_t g_duoImage, g_duoSize;
static void crash_save(void)
{
	static NpCrash c;
	static int done;
	if (done) return;
	uint32_t m = 0;
	pthread_mutex_lock(&g_dbgLock);
	int ok = dbg_read_ok(PID, g_trace + NPC_OFF + offsetof(NpCrash, magic), &m, 4);
	pthread_mutex_unlock(&g_dbgLock);
	if (!ok || m != NPC_MAGIC) return;
	done = 1;
	usleep(100000); /* its stack copy */
	pthread_mutex_lock(&g_dbgLock);
	ok = dbg_read_ok(PID, g_trace + NPC_OFF, &c, sizeof c);
	pthread_mutex_unlock(&g_dbgLock);
	if (!ok) return;
	FILE *f = fopen("/data/leonida_duo/crash-regs.bin", "wb");
	if (f) { fwrite(&c, 1, sizeof c, f); fclose(f); }
	f = fopen("/data/leonida_duo/crash-regs.txt", "w");
	if (!f) return;
	const uint64_t *r = c.uc + ((c.uc[0xe8 / 8] & 0xffff) == 0x43 ? 8 : 2) /* the code segment tells which layout */;
	static const char *const rn[16] = {"", "rdi", "rsi", "rdx", "rcx", "r8", "r9", "rax", "rbx", "rbp", "r10", "r11", "r12", "r13", "r14", "r15"};
	time_t now = time(NULL);
	fprintf(f, "Leonida Duo crash catcher, %ssignal %u, fault address 0x%lx, trap 0x%lx err 0x%lx\nrip 0x%lx = game+0x%lx", ctime(&now), c.sig, r[0x88 / 8], r[0x80 / 8], r[0x98 / 8], r[0xa0 / 8], r[0xa0 / 8] - GAME_IMAGE_BASE);
	if (r[0xa0 / 8] - g_duoImage < g_duoSize) fprintf(f, " (Duo image+0x%lx)", r[0xa0 / 8] - g_duoImage);
	fprintf(f, "\nrsp 0x%lx\n", r[0xb8 / 8]);
	for (int i = 1; i < 16; ++i) fprintf(f, "%s 0x%lx%s", rn[i], r[i], i % 4 ? "  " : "\n");
	fprintf(f, "\nstack values that point into the game's or Duo's code (return addresses among them):\n");
	for (uint32_t i = 0; i < c.stackLen && i < 1024; ++i) {
		uint64_t v = c.stack[i];
		if (v >= g_duoImage && v - g_duoImage < g_duoSize) fprintf(f, "  +0x%x Duo+0x%lx\n", i * 8, v - g_duoImage);
		else if (v > GAME_IMAGE_BASE && v < GAME_IMAGE_BASE + 0xc000000ul) fprintf(f, "  +0x%x game+0x%lx\n", i * 8, v - GAME_IMAGE_BASE);
	}
	fclose(f);
	duo_out("==== crash caught: /data/leonida_duo/crash-regs.txt ====");
}

static void duo_pump(void)
{
	uint32_t ridx = 0, lastFrame = 0;
	int still = 0, stalled = 0;
	long stallTick = 0;
	char line[DUO_RING_LEN + 1], msg[160];
	duo_out("==== M15b76 log pump started ====");
	for (long tick = 0; tick < 20L * 60 * 60 * 24; ++tick) { /* M15b26: 50 ms ticks; M15b68: log ring every tick (was every 4th: bursts over 14 lines were lost), 24 h max (was 3 h: no log or crash report after that) */
		usleep(50000);
		if (g_trace) {
			crash_save();
			uint32_t fr = 0;
			pthread_mutex_lock(&g_dbgLock);
			int okf = dbg_read_ok(PID, g_trace + offsetof(NpTraceHdr, frame), &fr, sizeof(fr));
			pthread_mutex_unlock(&g_dbgLock);
			if (okf && fr != lastFrame) {
				if (stalled) {
					snprintf(msg, sizeof msg, "then: frames went on again at %u after %ld ms (a pause or loading, not a crash)", fr,
					         (tick - stallTick) * 50);
					trace_append(msg);
					snprintf(msg, sizeof msg, "(game frames stopped for %ld ms, then went on)", (tick - stallTick) * 50);
					duo_out(msg);
				}
				stalled = 0; still = 0; lastFrame = fr;
			} else if (okf && fr && !stalled && ++still >= 20) {
				stalled = 1; stallTick = tick;
				if (trace_read(&g_trCopy)) {
					g_trHave = 1; g_trTick = tick;
					snprintf(msg, sizeof msg, "the game stopped advancing at frame %u (no new frame for 1 s)", fr);
					trace_write(&g_trCopy, msg, 0);
				}
			}
			if ((tick & 3) == 0 && !stalled && trace_read(&g_trCopy)) { g_trHave = 1; g_trTick = tick; }
		}
		/* M15b68: the header and all lines in one read (one read per line lost bursts; a separate header read mixed lines up) */
		static struct { uint32_t magic, w, pad[2]; char line[DUO_RING_LINES][DUO_RING_LEN]; } rg;
		_Static_assert(sizeof(rg) == 16 + DUO_RING_LINES * DUO_RING_LEN, "ring layout");
		pthread_mutex_lock(&g_dbgLock);
		int okh = dbg_read_ok(PID, DUO_RING, &rg, sizeof(rg));
		pthread_mutex_unlock(&g_dbgLock);
		if (!okh) { duo_out("==== game gone, log pump stopped ===="); trace_final(tick, stalled, "the game is gone"); return; }
		if (rg.magic != DUO_RING_MAGIC) { duo_out("==== ring magic lost, log pump stopped ===="); trace_final(tick, stalled, "the game's memory is gone (ring magic lost)"); return; }
		uint32_t w = rg.w;
		if (w - ridx > DUO_RING_LINES) {
			snprintf(msg, sizeof msg, "(log pump: %u lines lost)", w - ridx - DUO_RING_LINES);
			duo_out(msg);
			ridx = w - DUO_RING_LINES;
		}
		for (; ridx != w; ++ridx) {
			memcpy(line, rg.line[ridx % DUO_RING_LINES], DUO_RING_LEN);
			line[DUO_RING_LEN] = 0;
			duo_out(line);
		}
	}
	duo_out("==== log pump: 24 h limit, stopped ====");
}

// 0x9630
static void dbg_write(int pid, uint64_t addr, const void *buf, int len)
{
	struct cmd_proc_rw_packet wp = {pid, addr, len};
	if (!send_cmd(CMD_PROC_WRITE, &wp, sizeof(wp))) return;
	if (!recv_status_ok()) return;
	if (!send_all(buf, len)) return;
	dbg_status();
}

// 0x9520
// Returns false when the request failed or the kernel refused the mprotect; the original discards
// the status and returns nothing (callers there ignore it).
static bool dbg_protect(int pid, uint64_t addr, uint32_t len)
{
	struct cmd_proc_protect_packet pp = {pid, addr, len, 7 /* rwx */};
	if (!send_cmd(CMD_PROC_PROTECT, &pp, sizeof(pp))) return false;
	uint32_t status;
	if (!recv_all(&status, sizeof(status))) return false;
	return status == CMD_SUCCESS;
}

// 0x93d0
static uint64_t dbg_alloc(int pid, uint32_t len)
{
	struct cmd_proc_alloc_packet ap = {pid, len};
	uint64_t addr = 0;
	if (!send_cmd(CMD_PROC_ALLOC, &ap, sizeof(ap))) return 0;
	if (!recv_status_ok()) return 0;
	if (!recv_all(&addr, sizeof(addr))) return 0;
	return addr;
}

/* inlined into main @ 0x8c88..0x8dd3; the server sends the address even on failure */
static uint64_t dbg_alloc_hinted(int pid, uint64_t hint, uint32_t len)
{
	struct cmd_proc_alloc_hinted_packet ap = {pid, hint, len};
	uint64_t addr = 0;
	if (!send_cmd(CMD_PROC_ALLOC_HINTED, &ap, sizeof(ap))) return 0;
	bool ok = recv_status_ok();
	recv_all(&addr, sizeof(addr));
	return ok ? addr : 0;
}

static uint64_t rd64(uint64_t addr)
{
	uint64_t v = 0;
	dbg_read(PID, addr, &v, sizeof(v));
	return v;
}

/*
 * 0x9780 — pick the HUD/UI object the menu draws through. [GAME_HUD_LIST] holds a count (+0x1c) and an array
 * (+0x20) of entries; for the first 64, entry->+0x1348 is a candidate object. A candidate qualifies when the
 * string at [[[obj+0xc0]+0x48]+0x68] contains ",824569,"; its score is the u32 at [[[[obj+0xc0]+0x58]+0xd8]]+0xe0.
 * Highest score wins (later entries win ties); a best score below 10 means "not found".
 */
static uint64_t find_hud(void)
{
	uint64_t list = rd64(GAME_HUD_LIST);
	if (!list) return 0;
	uint32_t count = 0;
	dbg_read(PID, list + 0x1c, &count, sizeof(count));
	uint64_t entries = rd64(list + 0x20);
	if (!count) return 0;

	uint32_t best = 0;
	uint64_t hud = 0;
	for (uint64_t i = 0; i < count && i < 64; ++i, entries += 8) {
		uint64_t obj = rd64(rd64(entries) + 0x1348);
		if (!obj) continue;
		uint64_t desc = rd64(obj + 0xc0);
		if (!desc) continue;
		uint64_t info = rd64(desc + 0x48);
		if (!info) continue;
		char name[0x80];
		dbg_read(PID, rd64(info + 0x68), name, sizeof(name));
		name[sizeof(name) - 1] = 0;
		if (!strstr(name, ",824569,")) continue;

		uint32_t score = 0;
		uint64_t p = rd64(rd64(desc + 0x58) + 0xd8);
		if (p && (p = rd64(p)) != 0) score = (uint32_t)rd64(p + 0xe0);
		if (score >= best) {
			best = score;
			hud = obj;
		}
	}
	return best >= 10 ? hud : 0;
}

/* inlined into main @ 0x8820..0x89c4: pid of the (last) process named eboot.bin, or -1 */
static int find_eboot_pid(void)
{
	int mib[4] = {CTL_KERN, KERN_PROC, KERN_PROC_PROC, 0};
	size_t len = 0;
	if (sysctl(mib, 4, NULL, &len, NULL, 0) != 0 || len == 0) return -1;
	len += len >> 2;
	uint8_t *buf = malloc(len);
	if (!buf || sysctl(mib, 4, buf, &len, NULL, 0) != 0 || len < sizeof(struct kinfo_proc)) {
		free(buf);
		return -1;
	}
	int pid = -1;
	for (size_t off = 0;;) {
		struct kinfo_proc *kp = (struct kinfo_proc *)(buf + off);
		int size = kp->ki_structsize;
		if (size < (int)sizeof(struct kinfo_proc)) break;
		if (!strcmp(kp->ki_comm, "eboot.bin")) pid = kp->ki_pid;
		off += size;
		if (off + sizeof(struct kinfo_proc) > len) break;
	}
	free(buf);
	return pid;
}

static intptr_t resolve(const char *nid)
{
	intptr_t addr = kernel_dynlib_resolve(PID, 1, nid); /* libkernel */
	if (!addr) addr = kernel_dynlib_resolve(PID, 0x2001, nid); /* libkernel_sys */
	return addr;
}

/* What the 0x220-byte control block written to CTRL_ADDR holds (see the menu's ControlBlock). */
struct control_init {
	uint64_t magic;         /* +0x00 "BBSMENL2" */
	uint32_t stop;          /* +0x08 */
	uint32_t loaded;        /* +0x0c */
	uint64_t game_base;     /* +0x10 */
	uint64_t usleep;        /* +0x18 sceKernelUsleep */
	uint64_t image;         /* +0x20 menu image in the game */
	uint64_t image_size;    /* +0x28 */
	uint64_t orig_pad_cb;   /* +0x30 old [GAME_PAD_CALLBACK_SLOT] */
	uint64_t orig_acquire;  /* +0x38 GAME_ONACQUIRE_ORIG */
	uint8_t pad40[0xc0];    /* +0x40 probe area, used by the menu at run time */
	uint64_t hud;           /* +0x100 find_hud() */
	uint32_t pad_status;    /* +0x108 written by the menu at run time */
	uint32_t visual_magic;  /* +0x10c LEONIDA_VISUAL_MAGIC once the visual_sites pages are writable */
	uint8_t pad110[0x110];
};
_Static_assert(sizeof(struct control_init) == 0x220, "control block");

static void put64(uint64_t addr, uint64_t v)
{
	dbg_write(PID, addr, &v, sizeof(v));
}

/* Offset of the `call GAME_NATIVE_LOCK` in PLAYER_PED_ID's first 0x40 bytes, -1 if it isn't there (hooked already). */
static int find_lock_call(const uint8_t *code)
{
	for (int i = 0; i <= 0x3a; ++i) {
		int32_t rel;
		memcpy(&rel, code + i + 1, sizeof(rel));
		if (code[i] == 0xe8 && (int64_t)GAME_PLAYER_PED_ID + i + 5 + rel == GAME_NATIVE_LOCK) return i;
	}
	return -1;
}

// 0x8820
int main(void)
{
	char msg[0x100];

	PID = find_eboot_pid();
	if (PID < 0) {
		LOG("game not running");
		return 1;
	}

	g_sock = socket(AF_INET, SOCK_STREAM, 0);
	struct sockaddr_in sa = {0};
	sa.sin_family = AF_INET;
	sa.sin_port = htons(PS5DEBUG_PORT);
	sa.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
	if (g_sock < 0 || connect(g_sock, (struct sockaddr *)&sa, sizeof(sa)) != 0) {
		LOG("ps5debug not reachable on 744 - load ps5debug first");
		return 2;
	}
	snprintf(msg, sizeof(msg), "pid %d, ps5debug ok", PID);
	LOG(msg);

	if (rd64(CTRL_ADDR) == CTRL_MAGIC) {
		LOG("menu already loaded - restart the game");
		return 0;
	}

	/* M15b62: the menu's per-frame code hangs on one call in the game. If it isn't the game's own, another mod menu
	 * took it (or this is another game version): say so and take nothing, instead of installing a menu that never runs. */
	{
		uint8_t head[0x40];
		if (!dbg_read_ok(PID, GAME_PLAYER_PED_ID, head, sizeof(head))) {
			LOG("ps5debug could not read the game's code - nothing installed. Restart the PS5, load ps5debug-NG and try again");
			return 8;
		}
		if (find_lock_call(head) < 0) {
			char hx[160]; int n = 0;
			for (int i = 0; i < 0x20; ++i) n += snprintf(hx + n, sizeof(hx) - (size_t)n, "%02x", head[i]);
			LOG("nothing installed: another mod menu or trainer already changed the game's script hook, or the game is not 01.002.001. Restart the game without other GTA mods and send this again");
			LOG(hx);
			return 7;
		}
	}

	intptr_t fn_usleep = resolve("1jfXLRVzisc");          /* sceKernelUsleep */
	intptr_t fn_gettimeofday = resolve("ejekcaNQNq0");    /* sceKernelGettimeofday */
	intptr_t fn_utc_to_local = resolve("-o5uEDpN+oY");    /* sceKernelConvertUtcToLocaltime */

	/* Image size = highest PT_LOAD end, rounded up to 16 KiB. */
	const Elf64_Ehdr *eh = (const Elf64_Ehdr *)menu_elf_start;
	const Elf64_Phdr *ph = (const Elf64_Phdr *)(menu_elf_start + eh->e_phoff);
	uint64_t end = 0;
	for (uint64_t i = 0; i < eh->e_phnum; ++i)
		if (ph[i].p_type == PT_LOAD && ph[i].p_vaddr + ph[i].p_memsz > end) end = ph[i].p_vaddr + ph[i].p_memsz;
	uint32_t image_size = ((uint32_t)end + 0x3fff) & ~0x3fffu;

	/* M15b9: the control page first, tried for ~15 s (it did not land 3 times in 5 today, each time after the image,
	 * trampoline and scratch were already taken from the game); nothing else is taken unless it lands */
	uint64_t ctrl = 0;
	for (int t = 0; t < 6 && ctrl != CTRL_ADDR; ++t) {
		if (t) { snprintf(msg, sizeof(msg), "control page not at 0x9200000000 yet (got 0x%lx), trying again", ctrl); LOG(msg); sleep(3); }
		ctrl = dbg_alloc_hinted(PID, CTRL_ADDR, CTRL_PAGE_SIZE);
	}
	if (ctrl != CTRL_ADDR) {
		LOG("control page did not land at 0x9200000000 - nothing taken from the game, cannot continue");
		return 4;
	}
	/* M15b11: the small trampoline first (it must sit near the game's code: rel32 jumps both ways), then the scratch,
	 * then the image, which can be anywhere (only 64-bit pointers lead to it). Image first left the trampoline behind
	 * a 1.1 MB image: with the voice build's 0x118000 image it came back 0x21e (refused, then the game crashed),
	 * as M15b's did at 0x11c000. */
	uint64_t tramp = dbg_alloc(PID, 0x4000);
	uint64_t ext = dbg_alloc(PID, EXT_SIZE);
	/* M15b26b: the crash trace gets its own page (the menu's scratch at ext was cleared under it in the first test),
	 * taken before the image like every allocation */
	uint64_t trace_page = dbg_alloc(PID, 0x4000);
	/* M15b12: the voice threads' stacks before the image too. Every allocation made after the 1.1 MB image has
	 * failed now and then (M15b: 0x21e, M15b10: 0x21e, M15b11: 0 for these stacks), and the game crashed each time,
	 * once a second later: the image is the last thing taken from the game */
	uint64_t voice_stacks = dbg_alloc(PID, 0x20000);
	if (voice_stacks & 0x3fff) voice_stacks = 0;
	uint64_t image = dbg_alloc(PID, image_size);

	snprintf(msg, sizeof(msg), "IMAGE 0x%lx T 0x%lx ext 0x%lx trace 0x%lx ctrl 0x%lx stacks 0x%lx", image, tramp, ext, trace_page, ctrl, voice_stacks);
	LOG(msg);
	if (!image || !tramp || !ext) {
		LOG("alloc failed");
		return 3;
	}
	if (ctrl != CTRL_ADDR) {
		LOG("control page did not land at 0x9200000000 - cannot continue");
		return 4;
	}
	/* M13a: ps5debug once gave back 0x229 / 0x21e as addresses (MultiplayerMod 0.4.0 crash): refuse anything that is
	 * not a 16 KiB page-aligned address (good runs: image 0x4000, T 0xe4000..0x124000), before a byte is written */
	if ((image & 0x3fff) || (tramp & 0x3fff) || (ext & 0x3fff)) {
		LOG("alloc gave back a bad address - nothing written, restart the game and send again");
		return 6;
	}
	if (tramp > 0x7f000000) { /* the hooked call site must reach it with a rel32 */
		LOG("trampoline out of rel32 reach");
		return 5;
	}
	(void)dbg_protect(PID, image, image_size);
	(void)dbg_protect(PID, tramp, 0x4000);

	/* Unlock the eboot text pages holding the menu's post-effect toggle sites (visual_sites.h), one
	   16 KiB protect per distinct page.  The menu writes them only when visual_magic below is set. */
	uint32_t visual_pages = 0, visual_failed = 0;
	for (uint32_t i = 0; i < VISUAL_SITE_COUNT; ++i) {
		uint64_t page = (GAME_IMAGE_BASE + visual_sites[i].offset) & ~(uint64_t)(VISUAL_PAGE_SIZE - 1);
		bool seen = false;
		for (uint32_t j = 0; j < i && !seen; ++j)
			seen = ((GAME_IMAGE_BASE + visual_sites[j].offset) & ~(uint64_t)(VISUAL_PAGE_SIZE - 1)) == page;
		if (seen) continue;
		++visual_pages;
		if (!dbg_protect(PID, page, VISUAL_PAGE_SIZE)) ++visual_failed;
	}
	if (visual_pages && !visual_failed) LOG("visual pages unlocked");

	/* Build the image locally: copy PT_LOAD file contents, apply R_X86_64_RELATIVE relocations. */
	uint8_t *local = calloc(1, image_size);
	for (uint64_t i = 0; i < eh->e_phnum; ++i)
		if (ph[i].p_type == PT_LOAD) memcpy(local + ph[i].p_vaddr, menu_elf_start + ph[i].p_offset, ph[i].p_filesz);
	const Elf64_Shdr *sh = (const Elf64_Shdr *)(menu_elf_start + eh->e_shoff);
	for (uint64_t i = 0; i < eh->e_shnum; ++i) {
		if (sh[i].sh_type != SHT_RELA) continue;
		for (uint64_t off = sh[i].sh_offset; off < sh[i].sh_offset + sh[i].sh_size; off += sizeof(Elf64_Rela)) {
			const Elf64_Rela *r = (const Elf64_Rela *)(menu_elf_start + off);
			if (ELF64_R_TYPE(r->r_info) == R_X86_64_RELATIVE) *(uint64_t *)(local + r->r_offset) = image + r->r_addend;
		}
	}
	dbg_write(PID, image, local, image_size);
	free(local);

	put64(CTRL_ADDR + 0x800, ext);

	uint64_t hud = find_hud();
	snprintf(msg, sizeof(msg), "hud 0x%lx", hud);
	LOG(msg);

	struct control_init cb;
	memset(&cb, 0, sizeof(cb));
	cb.magic = CTRL_MAGIC;
	cb.game_base = GAME_IMAGE_BASE;
	cb.usleep = fn_usleep;
	cb.image = image;
	g_duoImage = image; g_duoSize = image_size;
	cb.image_size = image_size;
	cb.orig_pad_cb = rd64(GAME_PAD_CALLBACK_SLOT);
	cb.orig_acquire = GAME_ONACQUIRE_ORIG;
	cb.hud = hud;
	cb.visual_magic = visual_pages && !visual_failed ? LEONIDA_VISUAL_MAGIC : 0;
	dbg_write(PID, CTRL_ADDR, &cb, sizeof(cb));

	/* Leonida Duo probe: libScePad / libSceUserService entry points inside the game. */
	{
		struct { uint64_t magic, open, get_handle, read_state, close, user_list, k_open, k_write, k_close, reserved_vib, reserved_vib_mode, net_socket, net_bind, net_recvfrom, net_sendto; } duo; /* 0x78 bytes: must end before the ring at 0x3880 */
		memset(&duo, 0, sizeof(duo));
		duo.reserved_vib = trace_page; /* M15b26b: the crash trace page for netplay.c (the old vibration slot) */
		uint32_t hpad = 0, huser = 0;
		if (!kernel_dynlib_handle(PID, "libScePad.sprx", &hpad)) {
			duo.open = kernel_dynlib_dlsym(PID, hpad, "scePadOpen");
			duo.get_handle = kernel_dynlib_dlsym(PID, hpad, "scePadGetHandle");
			duo.read_state = kernel_dynlib_dlsym(PID, hpad, "scePadReadState");
			duo.close = kernel_dynlib_dlsym(PID, hpad, "scePadClose");
			/* M12o/M15b15: no pad output function is ever resolved: the game keeps its own vibration and haptics */
		}
		{ /* M12: libSceNet inside the game, for player 1's network controller (the menu opens the socket itself) */
			uint32_t hnet = 0;
			if (!kernel_dynlib_handle(PID, "libSceNet.sprx", &hnet)) {
				duo.net_socket = kernel_dynlib_dlsym(PID, hnet, "sceNetSocket");
				duo.net_bind = kernel_dynlib_dlsym(PID, hnet, "sceNetBind");
				duo.net_recvfrom = kernel_dynlib_dlsym(PID, hnet, "sceNetRecvfrom");
				duo.net_sendto = kernel_dynlib_dlsym(PID, hnet, "sceNetSendto");
			}
			snprintf(msg, sizeof(msg), "duo: net h=0x%x socket=0x%lx bind=0x%lx recvfrom=0x%lx", hnet,
			    (unsigned long)duo.net_socket, (unsigned long)duo.net_bind, (unsigned long)duo.net_recvfrom);
			LOG(msg);
		}
		if (!kernel_dynlib_handle(PID, "libSceUserService.sprx", &huser))
			duo.user_list = kernel_dynlib_dlsym(PID, huser, "sceUserServiceGetLoginUserIdList");
		duo.k_open = kernel_dynlib_dlsym(PID, 1, "sceKernelOpen");
		duo.k_write = kernel_dynlib_dlsym(PID, 1, "sceKernelWrite");
		duo.k_close = kernel_dynlib_dlsym(PID, 1, "sceKernelClose");
		if (!duo.k_open) duo.k_open = kernel_dynlib_dlsym(PID, 0x2001, "sceKernelOpen");
		if (!duo.k_write) duo.k_write = kernel_dynlib_dlsym(PID, 0x2001, "sceKernelWrite");
		mkdir("/data/leonida_duo", 0777);
		duo.magic = 0x45424f52504f5544ull;
		char duo_line[256];
		snprintf(duo_line, sizeof duo_line, "duo: pad h=0x%x open=0x%lx get=0x%lx read=0x%lx close=0x%lx; user h=0x%x list=0x%lx kopen=0x%lx kwrite=0x%lx",
		    hpad, (unsigned long)duo.open, (unsigned long)duo.get_handle, (unsigned long)duo.read_state,
		    (unsigned long)duo.close, huser, (unsigned long)duo.user_list, (unsigned long)duo.k_open, (unsigned long)duo.k_write);
		LOG(duo_line);
		snprintf(duo_line, sizeof duo_line, "duo: pad vibration and haptics: never touched");
		LOG(duo_line);
		dbg_write(PID, CTRL_ADDR + 0x3800, &duo, sizeof(duo));
		{ /* M15b: the PS5 keyboard (libSceImeDialog) inside the game, for the server scripts' text boxes */
			struct { uint64_t magic, init, status, result, term, abort_; } ime;
			memset(&ime, 0, sizeof ime);
			uint32_t hime = 0;
			int rc = kernel_dynlib_handle(PID, "libSceImeDialog.sprx", &hime);
			if (!rc) {
				ime.init = kernel_dynlib_dlsym(PID, hime, "sceImeDialogInit");
				ime.status = kernel_dynlib_dlsym(PID, hime, "sceImeDialogGetStatus");
				ime.result = kernel_dynlib_dlsym(PID, hime, "sceImeDialogGetResult");
				ime.term = kernel_dynlib_dlsym(PID, hime, "sceImeDialogTerm");
				ime.abort_ = kernel_dynlib_dlsym(PID, hime, "sceImeDialogAbort");
				if (ime.init && ime.status && ime.result && ime.term) ime.magic = 0x31474c44454d49ull;
			}
			snprintf(duo_line, sizeof duo_line, "duo: keyboard (ImeDialog) rc=%d h=0x%x init=0x%lx status=0x%lx result=0x%lx term=0x%lx",
			    rc, hime, (unsigned long)ime.init, (unsigned long)ime.status, (unsigned long)ime.result, (unsigned long)ime.term);
			LOG(duo_line);
			dbg_write(PID, CTRL_ADDR + 0x700, &ime, sizeof ime);
		}
		{ /* M15b5: voice chat. The mic and speaker are opened by the game itself (the app in front, the only one the
		   * console gives audio to while it plays), through libSceAudioIn / libSceAudioOut if the game has them
		   * loaded; nothing is loaded into it here. The menu runs them on two threads of its own. */
			struct { uint64_t magic, in_open, in_input, in_close, out_init, out_open, out_output, out_close, thread_create, usleep,
			         attr_init, attr_stackaddr, attr_stacksize, attr_destroy, stacks, in_init, in_silent, in_hqopen; } vo;
			memset(&vo, 0, sizeof vo);
			uint32_t hin = 0, hout = 0;
			int rin = kernel_dynlib_handle(PID, "libSceAudioIn.sprx", &hin);
			int rout = kernel_dynlib_handle(PID, "libSceAudioOut.sprx", &hout);
			if (!rin) {
				vo.in_open = kernel_dynlib_dlsym(PID, hin, "sceAudioInOpen");
				vo.in_input = kernel_dynlib_dlsym(PID, hin, "sceAudioInInput");
				vo.in_close = kernel_dynlib_dlsym(PID, hin, "sceAudioInClose");
				/* M15b14: as PS5 RetroArch and XPS5: init, the reason an input is silent, the HQ open */
				vo.in_init = kernel_dynlib_dlsym(PID, hin, "sceAudioInInit");
				vo.in_silent = kernel_dynlib_dlsym(PID, hin, "sceAudioInGetSilentState");
				vo.in_hqopen = kernel_dynlib_dlsym(PID, hin, "sceAudioInHqOpen");
			}
			if (!rout) {
				vo.out_init = kernel_dynlib_dlsym(PID, hout, "sceAudioOutInit");
				vo.out_open = kernel_dynlib_dlsym(PID, hout, "sceAudioOutOpen");
				vo.out_output = kernel_dynlib_dlsym(PID, hout, "sceAudioOutOutput");
				vo.out_close = kernel_dynlib_dlsym(PID, hout, "sceAudioOutClose");
			}
			vo.thread_create = kernel_dynlib_dlsym(PID, 1, "scePthreadCreate");
			if (!vo.thread_create) vo.thread_create = kernel_dynlib_dlsym(PID, 0x2001, "scePthreadCreate");
			vo.usleep = kernel_dynlib_dlsym(PID, 1, "sceKernelUsleep");
			if (!vo.usleep) vo.usleep = kernel_dynlib_dlsym(PID, 0x2001, "sceKernelUsleep");
			/* M15b7: M15b6's threads got EAGAIN (0x80020023): the game has no room for their default stacks. They get
			 * two 64 KiB stacks allocated here, as the menu's own image is. */
			static const char* const k_attr[4] = {"scePthreadAttrInit", "scePthreadAttrSetstackaddr", "scePthreadAttrSetstacksize", "scePthreadAttrDestroy"};
			uint64_t* af[4] = {&vo.attr_init, &vo.attr_stackaddr, &vo.attr_stacksize, &vo.attr_destroy};
			for (int k = 0; k < 4; ++k) {
				*af[k] = kernel_dynlib_dlsym(PID, 1, k_attr[k]);
				if (!*af[k]) *af[k] = kernel_dynlib_dlsym(PID, 0x2001, k_attr[k]);
			}
			if (vo.attr_init && vo.attr_stackaddr && vo.attr_stacksize && vo.thread_create) vo.stacks = voice_stacks;
			if (vo.thread_create && vo.usleep && ((vo.in_open && vo.in_input) || (vo.out_open && vo.out_output)))
				vo.magic = 0x314543494f56ull; /* "VOICE1" */
			snprintf(duo_line, sizeof duo_line, "duo: voice audio-in rc=%d open=0x%lx input=0x%lx; audio-out rc=%d open=0x%lx output=0x%lx; thread=0x%lx",
			    rin, (unsigned long)vo.in_open, (unsigned long)vo.in_input, rout, (unsigned long)vo.out_open,
			    (unsigned long)vo.out_output, (unsigned long)vo.thread_create);
			LOG(duo_line);
			snprintf(duo_line, sizeof duo_line, "duo: voice thread attr init=0x%lx stackaddr=0x%lx stacksize=0x%lx; stacks 0x%lx",
			    (unsigned long)vo.attr_init, (unsigned long)vo.attr_stackaddr, (unsigned long)vo.attr_stacksize, (unsigned long)vo.stacks);
			LOG(duo_line);
			snprintf(duo_line, sizeof duo_line, "duo: voice audio-in init=0x%lx silent-state=0x%lx hq-open=0x%lx",
			    (unsigned long)vo.in_init, (unsigned long)vo.in_silent, (unsigned long)vo.in_hqopen);
			LOG(duo_line);
			dbg_write(PID, CTRL_ADDR + 0x740, &vo, sizeof vo); /* 0x90 bytes: ends before the ext pointer at 0x800 */
		}
		static uint8_t ring0[0x710];
		memset(ring0, 0, sizeof(ring0));
		uint32_t rm = DUO_RING_MAGIC;
		memcpy(ring0, &rm, sizeof(rm));
		dbg_write(PID, DUO_RING, ring0, sizeof(ring0));
	}
	/* M15b26: switches and an empty crash trace at the top of the scratch allocation */
	{
		uint32_t sw, maxp;
		int found = switches_read(&sw, &maxp);
		static NpTrace t0;
		memset(&t0, 0, sizeof(t0));
		t0.h.magic = NPT_MAGIC;
		t0.h.sw = sw;
		t0.h.maxPuppets = maxp;
		if (trace_page) {
			dbg_write(PID, trace_page, &t0, sizeof(t0));
			static NpCrash c0; /* M15b66: the crash catcher's functions */
			memset(&c0, 0, sizeof c0);
			uint64_t *cf[3] = {&c0.install, &c0.remove, &c0.usleep};
			static const char *const cn[3] = {"sceKernelInstallExceptionHandler", "sceKernelRemoveExceptionHandler", "sceKernelUsleep"};
			for (int k = 0; k < 3; ++k) {
				*cf[k] = kernel_dynlib_dlsym(PID, 1, cn[k]);
				if (!*cf[k]) *cf[k] = kernel_dynlib_dlsym(PID, 0x2001, cn[k]);
			}
			dbg_write(PID, trace_page + NPC_OFF, &c0, sizeof(c0));
			g_trace = trace_page;
		}
		snprintf(g_swText, sizeof g_swText, "shots %s, cars %s, weapons %s, markers %s, characters up to %u, call trace %s, movement %s, looks %s%s%s, pnut:%s%s%s%s%s%s%s%s (%s)",
		         sw & NPS_SHOTS ? "on (guns only)" : "off", sw & NPS_NO_CARS ? "off" : "on", sw & NPS_NO_WEAPONS ? "off" : "on",
		         sw & NPS_NO_MARKERS ? "off" : "on", maxp, sw & NPS_NO_TRACE ? "off" : "on", sw & NPS_OLD_MOVE ? "old (M15b28)" : sw & NPS_B34_MOVE ? "M15b34" : sw & NPS_ANY_MEANS ? "walker, any-means task" : sw & NPS_TURN_FAR ? "walker, turns as M15b37" : sw & NPS_TURN_STRAIGHT ? "walker, turns as M15b38" : "walker (M15b39)",
		         sw & NPS_LOOKS ? (sw & NPS_LOOK_FRESH ? "on (fresh)" : "on") : "off", sw & NPS_OUTFIT ? " + own-outfit probe" : "", sw & NPS_OUTFIT_ANY ? " any model" : "",
		         sw & NPS_PNUT_HITS ? " hits" : "", sw & NPS_PNUT_WORLD ? " world" : "", sw & NPS_PNUT_DENSITY ? " density" : "", sw & NPS_PNUT_TAGS ? " tags" : "",
		         sw & NPS_PNUT_CARS ? " cars" : "", sw & NPS_PNUT_SWINGS ? " swings" : "", sw & NPS_PNUT_GUNS ? " guns" : "",
		         (sw & (NPS_PNUT_HITS | NPS_PNUT_WORLD | NPS_PNUT_DENSITY | NPS_PNUT_TAGS | NPS_PNUT_CARS | NPS_PNUT_SWINGS | NPS_PNUT_GUNS)) ? "" : " none",
		         found ? DUO_SWITCHES : "no switches.txt: defaults");
		{ static char swl[520]; snprintf(swl, sizeof swl, "duo: switches: %s", g_swText); LOG(swl); } /* M15b50-pnut: msg[160] cut the pnut words off */
		snprintf(msg, sizeof(msg), "duo: crash trace page 0x%lx%s", trace_page, trace_page ? "" : " (allocation failed: no trace)");
		LOG(msg);
	}

	/* Menu globals the menu cannot resolve itself. */
	put64(image + MENU_SYM_g_orig, cb.orig_pad_cb);
	put64(image + MENU_SYM_g_args, CTRL_ADDR);
	put64(image + MENU_SYM_g_fnGettimeofday, fn_gettimeofday);
	put64(image + MENU_SYM_g_fnUtcToLocal, fn_utc_to_local);
	put64(image + MENU_SYM_g_acq_orig, GAME_ONACQUIRE_ORIG);

	/* Hook 1: pad callback. */
	put64(GAME_PAD_CALLBACK_SLOT, image + MENU_SYM_pad_hook);

	/* Hook 2: OnAcquire. */
	if (rd64(GAME_ONACQUIRE_SLOT) != GAME_ONACQUIRE_ORIG) LOG("warn: OnAcquire slot mismatch");
	put64(GAME_ONACQUIRE_SLOT, image + MENU_SYM_acq_hook);

	/* Hook 3: the `call GAME_NATIVE_LOCK` in PLAYER_PED_ID. */
	uint8_t code[0x40];
	dbg_read(PID, GAME_PLAYER_PED_ID, code, sizeof(code));
	int site = find_lock_call(code);
	if (site < 0) {
		LOG("warn: PPID call site not found");
	} else {
		/* T+0:  push rdi; call [rip+0x39] (-> T+0x40 = script_hook); pop rdi; jmp GAME_NATIVE_LOCK */
		uint8_t stub[13] = {0x57, 0xff, 0x15, 0x39, 0x00, 0x00, 0x00, 0x5f, 0xe9};
		int32_t rel = (int32_t)(GAME_NATIVE_LOCK - (tramp + sizeof(stub)));
		memcpy(stub + 9, &rel, sizeof(rel));
		dbg_write(PID, tramp, stub, sizeof(stub));
		put64(tramp + 0x40, image + MENU_SYM_script_hook);
		rel = (int32_t)(tramp - (GAME_PLAYER_PED_ID + site + 5));
		dbg_write(PID, GAME_PLAYER_PED_ID + site + 1, &rel, sizeof(rel));
		int32_t now = 0; /* M15b62: did the write land? */
		if (!dbg_read_ok(PID, GAME_PLAYER_PED_ID + site + 1, &now, sizeof(now)) || now != rel)
			LOG("warn: the script hook did NOT land in the game's code: the menu and net play will not run. Restart the PS5, load ps5debug-NG and try again");
		else
			LOG("script hook in place");
	}
	LOG("menu installed: Leonida Duo M15b76, the FasterMP game side (no menu of its own; see docs/HISTORY.md)");
	LOG("duo: log pump running -> " DUO_LOG);
	{
		static const uint8_t zero[24] = {0};
		dbg_write(PID, LDP_ADDR, zero, sizeof(zero));
		pthread_t th;
		int tr = pthread_create(&th, NULL, ldp_thread, NULL);
		snprintf(msg, sizeof(msg), "duo: network controller thread rc %d", tr);
		LOG(msg);
		pthread_t th2;
		tr = pthread_create(&th2, NULL, sxb_thread, NULL);
		snprintf(msg, sizeof(msg), "net play: relay thread rc %d", tr);
		LOG(msg);
	}
	duo_pump();
	return 0;
}
