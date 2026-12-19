# Third-party notices

FasterMP's workspace specifies GPL-3.0-or-later. Read the [project licence](../../LICENSE).

- The wanted level and police targeting calls were checked against the local LAW
  catalog and [Kerosene's wanted level research](https://kerosene.gg/research/player/wanted-level/).
- The Free Roam shop handler was identified using LeonidaPedia's
  [World Shops](https://www.leonidapedia.wiki/code/app?p=worldshops) index.
  [Hair and facial hair item IDs](../../mods/sixm/src/barber.rs) were checked
  against the [Kerosene wardrobe database](https://kerosene.gg/research/database/wardrobe/).
- The native catalogue incorporates GTAVI-Native-Database material. See its [MIT licence](../../crates/larp-mod-api/natives/LICENSE) and the [generated reference](../../crates/larp-mod-api/natives/reference/README.md).
- The game's own HUD notices ([game notice module](../../mods/sixm/src/game_notice.rs)) use the addresses, record sizes and field offsets of [VISE](https://github.com/letilav0/VISE)'s native Game UI bridge for build 1.0.2.1, by letilav0, under the [MIT licence](../../mods/sixm/VISE-LICENSE). The game's own prompts, interactions, list menu and the race display's look ([game prompt](../../mods/sixm/src/game_prompt.rs), [game interaction](../../mods/sixm/src/game_interaction.rs), [list menu](../../mods/sixm/src/list_menu.rs), [race HUD](../../mods/sixm/src/ui/race_hud.rs)) follow VISE too.
- Numbers as map icons ([map numbers](../../mods/sixm/src/map_numbers.rs)) use the layout of the game's sprite records, the address of its sprite list and the template record of [VISE](https://github.com/letilav0/VISE) for build 1.0.2.1 (MIT), not its hook. Their digits are drawn from [Barlow Condensed](https://github.com/jpt/barlow) Bold, by The Barlow Project Authors (SIL Open Font License 1.1).
- Giving a texture file a server sent to the game in place of its own ([stream mount](../../mods/sixm/src/stream_mount.rs)) uses the method and the game's calls of [VISE](https://github.com/letilav0/VISE)'s `vise-vfs` loose-file streaming for build 1.0.2.1, by letilav0, under the [MIT licence](../../mods/sixm/VISE-LICENSE): which of the game's functions bind a loose file and replace the slot of an asset it has not loaded. No code of it is copied. The download, its cache and its checks ([streams](../../crates/larp-net/src/streams.rs)) are the work of traidy2222 (pull request 67).
- The list menu's natives and their arguments were also read from [vise-skate](https://github.com/xdyujx/vise-skate) by xdyujx, under the [MIT licence](../../mods/sixm/VISE-SKATE-LICENSE) (its plugin code; not its Apache-2.0 `runtime/`).
- Reading PlayStation and Switch Pro pads from HID ([HID pad module](../../mods/sixm/src/hid_pad.rs)) and keeping them from the game through its GameInput reading ([GameInput hold](../../mods/sixm/src/gameinput_hold.rs)) follow [Kerosene](https://github.com/ACDevkit/Kerosene)'s `src/pads.cpp`, by ACDevkit and the Kerosene contributors, under the [MIT licence](../../mods/sixm/KEROSENE-LICENSE): the approach, the report layouts and how it finds the game's GameInput.
- The empty-world cash, bank, stamina and focus layouts follow [KeepMyHUD v1.0.1](https://github.com/neocromicon/KeepMyHUD/releases/tag/v1.0.1) by neocromicon, under the [MIT licence](../../mods/sixm/KEEPMYHUD-LICENSE).
- Taking a character's clothes off by category for `skin.outfit` with `replace` ([outfit strip module](../../mods/sixm/src/outfit_strip.rs)) follows [Kerosene](https://github.com/ACDevkit/Kerosene)'s MetaPed research (`src/metaped.cpp`), by ACDevkit and the Kerosene contributors, under the [MIT licence](../../mods/sixm/KEROSENE-LICENSE): the game's removal-by-category routine, its first bytes and flags, VODKA's detour over its entry, where a piece's category is kept, and which categories are clothes and which are the body.
- Browser UI ships jQuery 3.6.0 with its MIT notice in the [bundled source](../../crates/sixm-nui-host/src/jquery-3.6.0.min.js).
- Some of FasterMP is ported from [GotTwoApples](https://github.com/TideOPL/GotTwoApples) by TideOPL (GPL-3.0-or-later): among it the Docker files, the server list's limits, how the interface finds the presents and the command queue of a game already running, the brightness it draws at on HDR back buffers, and keeping key messages from the game's window procedure while FasterMP holds the input. Such code names its source in its file's header, including the [Dockerfile](../../apps/sixm-server/docker/Dockerfile), [overlay crate](../../crates/sixm-egui) and [game input module](../../mods/sixm/src/game_input.rs). Preserve those notices when distributing changes.
- The [overlay crate](../../crates/sixm-egui) uses egui; its dependency and font licences are separate from FasterMP's licence.

### Embedded server storage
rusqlite 0.43.0 and libsqlite3-sys 0.40.0 (MIT); SQLite 3.54.1 (public domain).
hashlink 0.12.3, fallible-iterator and fallible-streaming-iterator (MIT or Apache-2.0).
Include the dependency notices in binary distributions.
