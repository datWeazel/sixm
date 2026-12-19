# Gap round 2 — Runtime (runtime.c, runtime.h; one edit in hook_vehicle.inc)

Sizes are `llvm-nm -S` bytes, private build with the project toolchain
(`make clean && make`, no flag changes). "before" = repo state at the start of this pass.

| function | original | before | after | delta |
|---|---|---|---|---|
| `run_probe` 0xc3a0 | 259 | 364 | 261 | +0.8 % |
| `dbg_sample` 0xfea0 | 582 | 651 | 575 | −1.2 % |
| `acq_hook` 0xc4b0 | 343 | 285 | 335 | −2.3 % |
| `become` 0x13700 | 876 | 813 | 859 | −1.9 % |
| `dbg_log` 0x12760 | 139 | **0 (no symbol)** | 125 | symbol restored |
| `objective_pos` 0x13330 | 289 | 216 | 259 | −10.4 % (evidence below) |
| `veh_retire_last` | *no symbol* | 272 out of line | **0 (inlined)** | matches |

Side effects on other owners' symbols (they must re-measure):
`script_hook` 24466 → **24779** (original 24714, +0.3 %) because
`veh_retire_last` is now inlined at its two call sites; `gfx_tick`
14009 → **13865** (original 14478).
`compare_consts` has **no residual for any function in this file** now
(previously `become` +0x4e6e6b28, `free_seat`, `warp_seat`, `tp_start_street`).

## Fixes

1. **`run_probe` — argument/result block copies (0xc3a0).** The original does not
   expand `memcpy` for these: it copies the 16 u64 argument block with *three
   scalar qword moves* (args[0..2], because those become `rdi/rsi/rdx` of the
   negative-count call), *three ymm chunks* (args[3..14]) and *one scalar*
   (args[15]); the 32-byte result is a single ymm load/store shared by both
   branches. `memcpy(args, …)` made clang emit the libcall-style 4×ymm copy and
   SROA'd the result store into a byte/pack sequence (364 B).
   Fixed with element loops (`for (i<16) args[i] = c->probe_args[i]`,
   `for (i<4) c->probe_result[i] = result[i]`), which is what the original's
   copy pattern is: 261 B, instruction sequence identical apart from stack-slot
   offsets.

2. **`dbg_log` — staged event store, and keep the symbol (0x12760).**
   The original materialises the event in a stack temporary and then copies it
   into the ring *field by field* (`mov byte [rsp-0xc],dil` … `movzx eax,byte
   [rsp-0xc]` …), and every inline copy (dbg_sample 0x100a4/0xfef0, acq_hook
   0xc565, gfx_tick 0xf458) has the same shape. A plain
   `g_evt[index] = (DebugEvent){…}` is SROA'd straight into the ring stores
   (94 B, no staging). Writing the slot through a volatile lvalue reproduces the
   staged aggregate exactly, and the ring is read by the loader's debugger, so
   the qualification is semantically right.
   The symbol only exists in the original because the source is one
   non-LTO translation unit where an externally-visible function must be
   emitted; under our LTO + `local:*` it was deleted. `__attribute__((used))`
   keeps the out-of-line body (125 B) while LTO still inlines the body at the
   small call sites (dbg_sample, acq_hook, script_hook, pad_hook), which is the
   original's arrangement except in gfx_tick (see below).

3. **`dbg_sample` — the five debug parameters must be re-read (0xfea0).**
   The original re-reads `g_dbgY` once per pixel, `g_dbgX`/`g_dbgW` for *every*
   loop-bound evaluation and `g_dbgThrW`/`g_dbgThrR` at every compare
   (`ff90 mov ebx,[g_dbgY]`, `1006f mov ebx,[g_dbgX]; add ebx,[g_dbgW]`,
   `10054 cmp r14d,[g_dbgThrW]`, `1005e cmp ebp,[g_dbgThrR]`). Our build hoisted
   all five out of both loops (the loops contain no stores) and spilled them to
   the frame, costing ~100 B. They are written by the loader's debug UI, so both
   loops read them through `dbg_param()` (a volatile load), which is what the
   original does: 575 B and the same per-iteration load pattern.

4. **`become` — `create_ped` block built twice (0x137d3 and 0x1391b).**
   The original builds the whole `{id, x, y, z, 0, 1e9f}` block again for the
   second create call (including `{0.0f, 1e9f}` re-materialised from the .rodata
   pair at 0x2fc00: `vmovsd [rbp-0xb4]`), i.e. it calls an inlined
   `create_ped(id,x,y,z)` twice. Our version wrote only `args[4] = x+1.5f` into
   the leftover block. Factored into
   `static inline __attribute__((always_inline)) create_ped_at()`; the second
   call also restores `args[5..8]`, and `{0.0f,1e9f}` is written as the float
   pair (same bits, same rodata materialisation). 859 B, 0 const residuals.

5. **`objective_pos` — pool header re-read, cached count (0x13330).**
   The original re-reads `pool->base`, `pool->stride` and `pool->count` on every
   fallback-loop iteration (`133b1 mov r10d,[rax+8]; 133b5 mov rsi,[rax];
   133b8 imul r10,r9`, `133ac cmp r9,r8` against the reloaded count) while the
   loop back-edge compares against the count cached in the prologue
   (`133a3 cmp r9,rdx`), and the output is stored as two `vmovss` float pairs.
   Reconstructed with a `BlipPool`/`ObjectiveBlip` pair of structs (offsets
   asserted), the header read through a volatile pointer, a cached `count` for
   the direct-slot test and the loop back-edge, and the output written as
   floats.

6. **`veh_retire_last` (hook_vehicle.inc) — must be inlined.**
   The original has no such symbol; the body is inlined at both call sites in
   `veh_spawn_tick` (the two `mov eax,0x2cca6b0` delete calls at 0x253d/0x27bc
   inside the first spawn-tick range). Ours was emitted out of line (272 B
   symbol). Now `static inline __attribute__((always_inline))`.
   `script_hook` went 24466 → 24779 (original 24714), and the function list of
   the ELF now matches the original's exactly.

## Residuals and evidence

`compare_consts` residuals: none for this file. The only remaining size gaps
are `dbg_log` (−14 B) and `objective_pos` (−30 B); both are encoding/layout
artefacts of the original being a **leaf function without a frame pointer**,
which our target triple (`x86_64-pc-freebsd12-elf`) cannot produce — it defaults
to `-fno-omit-frame-pointer`:

* `dbg_log`: byte-for-byte comparison shows the *same 32 instructions*
  (`mov eax,1; lock; xadd; …`; the residual is: the original's extra `jmp` of
  the `acq` select block, +2 B, and red-zone `[rsp-0xc]` addressing where every
  stack access is one byte longer than our `[rbp-0x4]`, ~+9 B; our 4 B
  `push rbp; mov rbp,rsp` prologue is the only thing the original lacks).
  Original leaf functions that prove the flag difference: `dbg_log`, `sound`,
  `change`, `vehicle_at`, `pv_alive`, `objective_pos` all start with their first
  real instruction, while every non-leaf original function
  (`acq_hook`, `ped_delete`, `menu_entry`, `free_seat`, `run_probe`, …) starts
  `push rbp`. Our triple emits `push rbp; mov rbp,rsp` for *both*
  (`void f(void){g=7;}` with this triple also gets a frame).
* `objective_pos`: instruction-sequence comparison (67 vs 66 instructions; the
  original has a 10-byte loop-alignment `nop`) shows the same operations. The
  original keeps the record pointer in `rsi` and the pool in `rax`; with rbp
  reserved for the frame, clang picks `r8`/`rcx` (REX prefixes: +1 B on eight
  memory operands) and, being then ~25 B smaller, every `jcc` shrinks from
  rel32 to rel8 (−4 B each) and the loop no longer needs its alignment `nop` —
  the −30 B is that self-reinforcing encoding difference, not missing code.
  Tried and rejected: adding `-fomit-frame-pointer` (perturbs the inliner:
  `html_c` 389 → 856) and `-Xclang -mframe-pointer=non-leaf` (same, plus
  `dbg_sample` +19 B); neither is a per-function knob in clang 22.

## Notes for other owners

* `gfx_tick` has **two** out-of-line `call dbg_log` (0x3356, 0x35ab) where the
  original inlines the first site (0xf458) and calls the second (0xf1ed).
  That accounts for ≈130 B of gfx_tick's remaining shortfall; it cannot be
  selected from `dbg_log`'s side (no per-call-site inline attribute in C).
* `veh_spawn_tick`'s retire blocks now expand inline, so `script_hook` spans
  move by ~+313 B.
