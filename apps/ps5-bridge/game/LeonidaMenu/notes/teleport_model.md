# Model tick

`model_tick` is inlined into `teleport_tick` at 0x79da–0x7c91 and 0x88a2–0x94d4, interspersed with unrelated scan blocks. `create_ped` occupies 0x8f31–0x91aa; its 0x400-byte parameter block and 16-byte constant are local statics. The model hash registry uses 0x58-byte buckets and rejects indices present in the exclusion list. Game addresses target PPSA38500 01.002.001.

The request token and several engine calls are named from observed usage rather than engine symbols. The request-start function consumes a zeroed 64-byte by-value stack argument and the 16-byte static zero object. No live game validation was performed.

`preview_refresh` covers 0x94d5–0xa18f. It selects the external preview state at scratch +0x5000 or the local 0x550-byte fallback, initializes invalid magic, and refreshes names only for nonzero identifiers that changed. Each lookup uses the game label function with a `0xffffffff00000000` context. Names are limited to 39 bytes with the original truncation-time UTF-8 boundary handling. A missing label is cached as an empty name.
