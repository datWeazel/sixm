# PS5 bridge

A jailbroken PS5 joins FasterMP servers alongside PC players. **You send one ELF**, `sixm-bridge-ps5.elf`; it carries the other half and puts it into the game itself:

| Part | Where | What it does |
|---|---|---|
| **The game side** (Leonida Duo) | [`game/`](game/), inside the bridge ELF | Runs in GTA: reads your player, shows other players, draws the scripts' panels, opens the PS5 keyboard, relays to the bridge. |
| **The bridge** | [`src/`](src/) | Joins the server with our own network code (`larp-net`), runs the server's client scripts (`sixm-script`), and talks to the game side over the console's own address ([PROTOCOL.md](PROTOCOL.md)). |

At start the bridge sends the game side to the console's ELF loader, which writes it into GTA through ps5debug (see [`src/game_side.rs`](src/game_side.rs)). `bridge.log` says how it went ("game side: installed"); `/data/leonida_loader.log` has the details. If a game side is in the game already (a Duo you sent by hand, or the bridge before a self-update), it stays as it is. `--no-inject` sends nothing.

The bridge is built from the same commit as each release, so it is always on the servers' build.
**It updates itself:** when a server on a newer build turns it away, it downloads that release's bridge, takes it only if the release key signed its hash (in the release's `update.json`), sends it to the console's ELF loader and stops; the new one starts with the same `args.txt` and key. The companion page's address changes with it (a new token, in `bridge.log`). `--no-update` turns this off; `--loader <ip:port>` is the loader it sends to (127.0.0.1:9021 on a PS5).

## On a PS5

Needs a jailbroken PS5 with an ELF loader on port 9021, ps5debug-NG loaded, and the game at PPSA38500 01.002.001 exactly. No other GTA mod menu: the game side refuses to go in after one.

1. Put the settings in `/data/sixm-bridge/args.txt`, one argument per line (`#` starts a comment):
   ```
   # the server: address[:port]
   203.0.113.5:30120
   # pin the server's certificate (the fingerprint is in the server list)
   --fp
   0123abcd...64 hex characters...
   --name
   PS5 Player
   # your identity on the server, made on first run in /data/sixm-bridge
   --key
   ps5.key
   # leave the server by itself after this many seconds
   --exit-after
   1800
   ```
2. Start the game and load into the world.
3. Send `sixm-bridge-ps5.elf` (check it against `sixm-bridge-ps5.elf.sha256`) to port 9021. It puts the game side in, and a few seconds later it joins. (Sent before GTA is up, it tries again every 30 s.)

- **Chat:** L1 + Right opens the chat box and the PS5 keyboard. Circle closes a box. L1 + Left opens the ped menu.
- **Voice:** with Leonida Duo M15b5 or newer, through the DualSense's mic and the TV. **Off unless `--ps5-voice` is in `args.txt`**, until the game side stops its mic by itself when the bridge goes quiet. Hold the touchpad to talk, or press R1 + Left for an open mic, which ends when you leave or change servers or the link drops. The server decides who hears you, as on PC.
- **Your name** always ends in ` [PS5]` on the server, and the join says the client is the PS5 bridge, so server owners can tell PS5 players apart.
- **Outfits and server effects:** with Leonida Duo M15b54 or newer you see other players' outfits, and server scripts can change your skin, teleport you and show notices. `caps.txt` in `/data/sixm-bridge/` decides which effects each server may use (see [PROTOCOL.md](PROTOCOL.md)).
- **Mod menus:** a server mod's web-page menu shows as a list you work with the controller (`ui.menu` in `caps.txt`). Not yet tried on a console.
- **Extras, off by default:** `--pnut` in `args.txt` turns on ported extras one word at a time (`hits world cars swings punch gate mode summon`). See [CREDITS-PNUT.md](CREDITS-PNUT.md).
- **Logs:** `/data/sixm-bridge/bridge.log`, over FTP.
- **Companion page:** `http://<PS5-IP>:30182/?t=<token>` from a phone on the same network, for the server browser and the scripts' log. The token is in `bridge.log`, and every request needs it. `--no-companion` turns it off.
- **Stopping:** nothing can stop a payload from outside. The bridge leaves cleanly at `--exit-after`, or when its main loop hangs for 60 s.
- **Don't run two bridges with one key:** they kick each other off the server.

Not yet: hits from the PS5 on PC players (off in Leonida Duo for now), crouch, and the server browser on the TV.
Test on your own server first.

## Building

- **Linux (for tests):** `cargo build --release -p sixm-ps5-bridge`. Add `--features voice` for a laptop's microphone and speakers (needs ALSA's headers), or `--features voice-link` for the PS5's mic and speakers over the game link (tests with a fake console).
- **A failing resource can't take the bridge down:** [`tests/robust.sh`](tests/robust.sh) (no PS5, no network). The PS5 build makes Luau report errors with longjmp (`-DLUA_USE_LONGJMP=1` in `build-bridge-ps5.sh`) because the payload's unwinder finds no frames, so any C++ throw aborts it.
- **The PS5 payload:** [`ps5/build-bridge-ps5.sh`](ps5/build-bridge-ps5.sh), with Rust nightly and `rust-src`, [ps5-payload-sdk](https://github.com/ps5-payload-dev/sdk) v0.50 and LLVM 18. `PS5_FEATURES=ps5-voice` builds it with voice, as releases do. [`ps5/ci-build.sh`](ps5/ci-build.sh) is what CI runs on Ubuntu.
- **The game side:** `make -C game/LeonidaMenu CLANG=<clang> LD=<ld.lld>`, then `make -C game/LeonidaLoader PS5_PAYLOAD_SDK=<sdk>`; the bridge carries it with `game-side` in `PS5_FEATURES` and `SIXM_GAME_SIDE_ELF=<path to LeonidaLoader.elf>`. CI builds both and keeps `LeonidaLoader.elf` beside the bridge. The menu stays out (`DUO_MENU=0`); local co-op too (`DUO_LOCAL_COOP=0`).
- **The test with no PS5:** [`tests/no_ps5.sh`](tests/no_ps5.sh) runs a private server, a bot as the PC player and a fake PS5 ([`tests/fake_ps5.py`](tests/fake_ps5.py)) on one Linux machine. Nothing leaves it.

## Credits and licences

- **The bridge, its protocol, the fake PS5 and the test:** the community PS5 port (Leonida Duo M15b + bridge), GPL-3.0-or-later.
- **ps5-std-rt:** by neokuze ([ps5-rust](https://github.com/neokuze/ps5-rust)), GPL-3.0-or-later. Vendored unchanged in [`ps5/vendor/ps5-std-rt`](ps5/vendor/ps5-std-rt), with its licence and commit in `SOURCE.txt`.
- **Leonida Duo (the game side, [`game/`](game/)):** by the PS5 port's author, built on the OpenLeonidaLoader reconstruction of AlexZero's LeonidaLoader, with patches from VI-Patch and work by PNUT ([CREDITS-PNUT.md](game/CREDITS-PNUT.md)). Taken unchanged from M15b76, without the old version copies. Its history and notes are in [`game/README-OpenLeonidaLoader.md`](game/README-OpenLeonidaLoader.md) and [`game/LeonidaMenu/notes`](game/LeonidaMenu/notes).
- **Changes here from the port's M15b bridge:**
  - builds from the workspace's crates;
  - voice off by default, except in the PS5 payload (`ps5-voice`);
  - the companion page's token is 16 random bytes, compared whole and in constant time, and the page doesn't start without randomness;
  - request size limits;
  - names cut on a character boundary.
