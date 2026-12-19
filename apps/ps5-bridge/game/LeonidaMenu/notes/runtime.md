# Runtime reconstruction

All addresses are menu virtual addresses unless otherwise stated. Direct game addresses refer to PPSA38500 01.002.001. Reconstruction follows the disassembly and native call-context slot layout; C types for game-private objects remain inferred.

- `memset` 0x0: 128-byte vector blocks, 8-byte blocks, then byte tail. Freestanding `-fno-builtin` prevents recursive lowering.
- `memcpy` 0xd0: forward copy, using the original unsigned 128-byte separation gate, 128-byte vector blocks, 8-byte blocks and byte tail. Overlap remains undefined as in the original.
- `run_probe` 0xc3a0: copies the control-block arguments and invokes the requested raw no-argument function or native-context handler, copies the 32-byte result and updates counters. Handler address is supplied through the control block.
- `acq_hook` 0xc4b0: calls the original acquisition callback, dispatches a matching probe, records the HUD acquisition and invokes `gfx_tick` and `dbg_sample`. Event detail is the return address low 15 bits.
- `dbg_sample` 0xfea0: samples two fixed tiled framebuffers, classifies pixels and logs changes to FNV signatures. Buffers: 0x1055c20000 and 0x1057c00000; swizzle masks and shifts follow the AVX2 instructions.
- `menu_entry` 0x100f0: swaps the game pad callback at base+0xa3ea780, sleeps via the supplied control-block callback until stopped, and restores the callback.
- `dbg_log` 0x12760: reserves a ring event with atomic fetch-add and records frame, acquisition index and RDTSC delta.
- `sound` 0x127f0: queues a sound hash for two frames or calls game 0x2312970 immediately when full, with context 0xd12ad40 and bank 0xc39b8368. Hashes are `kMenuSound`.
- `tp_start_floor` 0x128a0: initializes floor-search state and requests collision via native 0x70d1af0, then plays success sound.
- `warp_seat` 0x12a20: obtains vehicle entity ID (0xc962f0), updates ped config flag 51 (0x703ee80), checks seat state (0x4029d0), starts native 0x6eed140 if needed and records retry state.
- `hero_vehicle` 0x12c90: obtains entity using native 0x719f040, resolves it with 0xaccc70 and gets coordinates via 0x6f5d2e0. Rejects an all-zero XY coordinate.
- `pv_alive` 0x12dc0: validates record entity against game pool 0xdc27180, allocation flags, type and optional generation token.
- `vehicle_at` 0x12e60: scans that pool for a vehicle within unit distance of the supplied coordinates, converting sector-relative XY.
- `free_seat` 0x12f20: uses game 0x422430 and 0x4029d0 to inspect vehicle layout and occupants; returns -99 as a 32-bit sentinel, -1 for driver, otherwise a passenger seat index.
- `tp_start_street` 0x13020: obtains player ped with 0x707c1d0 and coordinates with 0x6f5d2e0, initializes a high-altitude ground search and calls 0x70d1af0.
- `objective_pos` 0x13330: resolves objective handle in blip pool 0xeb69488 using globals 0xb393110 and 0xb392958, falling back to a matching active objective blip.
- `tp_start_place` 0x13460: starts a place teleport; sentinel Z selects ground search and saves current player coordinates through 0x707c1d0/0x6f5d2e0. Requests collision through 0x70d1af0.
- `become` 0x13700: changes player ped through 0x707c7a0, saves and deletes previous ped as appropriate, moves selected and original peds using 0x6f753e0 and entity resolver 0xaccc70. `g_mdl` fields are still byte offsets because the shared state is currently an opaque byte array.
- `ped_delete` 0x13a70: validates the entity using 0xaccc70, passes its indirect handle to 0x7033b20 and clears it.
- `tp_finish` 0x13eb0: moves entity through 0x6f753e0, optionally invokes 0x71b2690, calls 0x70d0b30 and clears teleport active state. The first three arguments are floats passed in XMM0–2, despite Ghidra's incomplete signature.

## Fidelity and uncertainties

The native handlers' semantic names are not all known. The reconstructed code preserves the observed argument counts and packed data; the exact source-level signatures for unknown handlers remain unverified. Pool and framebuffer access assumes the same executable and graphics layout as the payload. C vector loads and stores reproduce the original copy block sizes; they do not promise identical machine instructions. Game-side runtime behavior has not been exercised.

## Foundation requests

None. `kMenuSound` is supplied by the tables module. `TeleportState` requires the padded layout supplied by Foundation.
