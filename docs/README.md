# FasterMP documentation

FasterMP was previously called SixM. File names and commands keep the old name (`sixm.dll`, `sixm-server`, `mod sixm ...`).

Pick what you want to do. FasterMP is independent and is not affiliated with Rockstar Games, Take-Two Interactive or FiveM.

## Play

- [Getting started](players/getting-started.md): Requirements, install, first join, modes and updates.
- [Playing](players/playing.md): Menus, controls, voice, riding, travel and customization.
- [Commands](players/commands.md): Chat and local console commands.
- [Troubleshooting](players/troubleshooting.md): Find the cause of common problems and report one.
- [PS5 guide](ps5/README.md) ([Español](ps5/README.es.md), [Português](ps5/README.pt.md)): Get the one PS5 file, send it and join.
- [Privacy](players/privacy.md): What is sent, what stays local and what you can turn off.
- [Testing a pull request](players/test-builds.md): Install a test build, try it and go back to the release.

## Host

- [Hosting walkthrough](../apps/sixm-server/HOSTING.md): Set up a server and choose who can join.
- [Settings reference](hosting/server-toml.md): Each supported server setting.
- [Administration](hosting/admin.md): Server commands and administrator permissions.
- [Updating a server](hosting/updates.md): Files to replace, build warnings and compatibility.
- [Resource downloads](hosting/stream-files.md): Texture files a server sends, used in place of the game's own while a player is on it.

## Make mods

- [First resource](modding/README.md): Write and run a FasterMP resource.
- [Script reference](modding/reference.md): Resource manifests, APIs, events and compatibility.
- [Recipes](modding/recipes.md): Small complete resources you can adapt.
- [Web requests and WebSockets](modding/network.md): Reach web services from server scripts, to the hosts the owner allows.
- [Map files](modding/maps.md): The format for placed objects; checked and sent, not shown in the game yet.
- [Porting a resource](modding/fivem.md): What the compatibility layer supports.
- [Native mods](modding/native-mods.md): Work with the native mod API rather than Luau.
- [Browser UI](../NUI.md): Build a browser page for a resource.
- [Stream files](modding/stream-files.md): Names, limits and the header a texture file in a resource must have.
- [UI composition](../NUI-COMPOSITION.md): Rendering and composition design notes.
- [Native mod API](../crates/larp-mod-api/README.md): Rust, C and C++ API entry points.
- [Native reference](../crates/larp-mod-api/natives/reference/README.md): Generated title-native catalogue.

## Work on FasterMP

- [Contributing](../CONTRIBUTING.md): Repository workflow and contribution expectations.
- [Architecture](dev/architecture.md): Components, threads and how updates reach another client.
- [Network](dev/network.md): Protocol, transport, zones, ownership and limits.
- [Friend presence proposal](dev/friend-presence.md) for optional sharing on public servers.
- [Building](dev/building.md): Build and test locally.
- [Code map](dev/code-map.md): Find the source for a subsystem.
- [Races](dev/races.md): How car races use the game's markers and stay in sync.
- [Releasing](dev/releasing.md): Public build and release process.
- [Test builds](dev/test-builds.md): The `test-build` label and how a pull request reaches testers.
- [Third-party notices](dev/attribution.md): Licences and attribution.
- [Client notes](../mods/sixm/README.md): The mod's own setup and developer notes.
- [Voice notes](../mods/sixm/VOICE.md): The voice transport and client behavior.
- [Replication notes](../mods/sixm/REPLICATION.md): Client-side movement and entity replication.
- [Client updates](UPDATES.md): How staged client updates work.
- [Credits](CREDITS.md): Other projects whose ideas FasterMP uses.
- [Launcher packaging](../apps/sixm-launcher/README.txt): Optional launcher; not required to install the mod ZIP.
- [World research](world/README.md): Engine research and proposed world work, not a promise of implemented features.
- [Animation research](animation/README.md): Animation engine notes and validation plans.
- [Vehicle replication design](vehicle-replication-system.md): Proposed model and engine requirements.
- [History and working notes](history/README.md): What remains current and what has been superseded.
