# FasterMP

FasterMP (previously SixM) is a multiplayer mod for PC runners. Join a server, see each other, drive, fight and talk together. Each server's game is made of **resources**: Luau scripts the server sends its players. So anyone can host a server and make their own game mode.

**⭐ Like FasterMP? Star it on GitHub** with the ⭐ Star button at the top of this page. Stars are how mod lists rank projects, so each one helps new players find us.

**Community:** join us on Fluxer at **https://fluxer.gg/5G405E0X** for help, bug reports, servers to play on and news of new builds.

FasterMP isn't tied to one runner. It loads into any runner with a mod loader; runners without a mod loader can't run it. No runner is part of this repository. FasterMP is independent and not affiliated with Rockstar Games, Take-Two Interactive or FiveM.

## Download and play

**Players: download [SixM-Windows-Launcher.zip](https://github.com/traidy2222/FasterMP/releases/latest/download/SixM-Windows-Launcher.zip).**

1. Close the game, extract the ZIP and double-click `launcher.bat`.
2. The launcher finds your runner, puts FasterMP where that runner loads mods from, and starts the game.
3. Press **F8** in the game and choose a server.

**By hand instead:** download [sixm-mod-p11.zip](https://github.com/traidy2222/FasterMP/releases/latest/download/sixm-mod-p11.zip) and copy **both** `sixm.dll` and `sixm_host.dll` into your runner's mods folder. Keep only one copy of each. Which folder each runner uses is in the [launcher guide](apps/sixm-launcher/README.txt).

`p11` is the network protocol: a game and a server must have the same one. After that FasterMP updates itself. New here? Read [getting started](docs/players/getting-started.md). Something doesn't work? See [troubleshooting](docs/players/troubleshooting.md).

## On a PS5

From build 194, a **jailbroken PS5** can join the same servers as PC players: walk, drive, chat with the PS5 keyboard, and use the server browser from a phone.

1. You need a jailbroken PS5 with an ELF loader on port 9021, your own copy of the game at PPSA38500 01.002.001 exactly. The file below carries the in-game part too, so there is nothing else to send.
2. Download **[sixm-bridge-ps5.elf](https://github.com/traidy2222/FasterMP/releases/latest/download/sixm-bridge-ps5.elf)** and its `.sha256` from the latest release. It's built from the same code as that release, so it always matches the servers. You install it once: when a server moves to a newer build, the bridge updates itself.
3. New to this? Read the [PS5 player guide](docs/ps5/README.md) ([Español](docs/ps5/README.es.md), [Português](docs/ps5/README.pt.md)). Details: the [PS5 bridge guide](apps/ps5-bridge/README.md#on-a-ps5): put the server and your name in `/data/sixm-bridge/args.txt`, load into the world, then send the bridge.

Not yet on PS5: hitting PC players, voice, and crouch. It's new, so test on your own server first and tell us what breaks on [Fluxer](https://fluxer.gg/5G405E0X).

## What next?

| I want to | Start here |
|---|---|
| play | [Getting started](docs/players/getting-started.md), [playing together](docs/players/playing.md), [all commands](docs/players/commands.md), [what is sent about you](docs/players/privacy.md) |
| play on a PS5 | [PS5 player guide](docs/ps5/README.md), [bridge details](apps/ps5-bridge/README.md) |
| host a server | [Hosting guide](apps/sixm-server/HOSTING.md), with `sixm-server-p11.zip` from [Releases](https://github.com/traidy2222/FasterMP/releases/latest) |
| make mods | [Your first resource](docs/modding/README.md), [script reference](docs/modding/reference.md), [recipes](docs/modding/recipes.md), [porting a FiveM script](docs/modding/fivem.md) |
| work on FasterMP | [Contributing](CONTRIBUTING.md), [architecture](docs/dev/architecture.md), [building](docs/dev/building.md), [code map](docs/dev/code-map.md) |

**[All guides on one page](docs/README.md)**

## Licence

FasterMP is [GPL-3.0-or-later](LICENSE). Some of it is ported from [GotTwoApples](https://github.com/TideOPL/GotTwoApples) by TideOPL. Empty-world HUD layouts also draw on [KeepMyHUD](https://github.com/neocromicon/KeepMyHUD) by neocromicon (MIT). See the [third-party notices](docs/dev/attribution.md).
