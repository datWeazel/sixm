# Source map

Start with [architecture](architecture.md) for the runtime path. Paths below are relative to the heading. The index calls out individual source files over 18,000 bytes, plus smaller entry points. Generated data and vendored assets are marked separately.

## Repository root

- `Cargo.toml`: Rust workspace membership, shared dependencies, lints and release settings.
- `Cargo.lock`: Resolved dependency versions.
- `.github/workflows/`: Rust and list checks; see [building](building.md).
- `.github/ISSUE_TEMPLATE/`: Issue intake templates.
- `tools/`: Launcher, mod and NUI build helpers, path checks, UI tests and diagnostic analysis.

## apps

- `sixm-launcher/`: Build script, host pin, packaging script and launch shortcuts.
- `sixm-launcher/src/main.rs`: Launcher installation, update and startup flow.
- `sixm-launcher/src/portable_host.rs`: Embedded host handling.
- `sixm-list/`: Next.js site outside Cargo; local entry point in dev.js.
- `sixm-list/app/`: Landing page, server browser, docs and the API routes.
- `sixm-list/routes/`: Heartbeat, listing, news and sign-in HTTP handlers.
- `sixm-list/news.js`: The news the F8 browser shows.
- `sixm-list/lib/`: Listing logic and request limits.
- `sixm-list/lib/store.js`: Storage backend implementations.
- `sixm-list/lib/icons.js`, `sixm-list/routes/icon.js`: Server icons: checks, `/api/icon`.
- `sixm-list/lib/moderation.js`: Checks and applies moderation.json.
- `sixm-list/moderation.json`: Maintainers' blocked addresses and listing rules.
- `sixm-list/test/`: Node API and backend tests.
- `sixm-list/test/limits.test.js`: Limit tests.
- `sixm-list/test/moderation.test.js`: Blocking and listing-rule tests.
- `sixm-list/test/upstash.test.js`: Redis HTTP integration tests.
- `sixm-server/docker/`: Image, entrypoint and Compose configuration.
- `sixm-server/src/main.rs`: Server loop, console, listing and headless bot.
- `sixm-server/src/config.rs`: Settings, initial files and administrator persistence.
- `sixm-server/src/reach.rs`: Visibility policy and router handling.
- `sixm-server/src/resources.rs`: Resource lifecycle and script host.
- `sixm-server/src/resources/tests.rs`: Resource integration in the server host.
- `sixm-server/tests/`: Crash receipt integration test.

## apps/sixm-server/resources

- `bug/`: Bug reporting.
- `car/`: Vehicle spawning.
- `chat/`: Chat and mode-to-zone policy.
- `chat/ui/`: Chat page and menu styles.
- `crash/`: Crash reporting.
- `crash/tests/`: Mock host, checks and Rust runner.
- `flight/`: Flight recorder reports.
- `peds/`: Character and vehicle menu scripts.
- `peds/peds.txt`: Model list data.
- `peds/ui/`: Browser menu.
- `playerblips/`: Map markers.
- `race/`: Car races ([design](races.md)).
- `roster/`: Player list scripts.
- `roster/ui/`: Roster page and assets.
- `save/`: Free-roam position, model, preset and clothing restore.
- `stats/`: Client statistics receiver.
- `traffic/`: Traffic event on mode announcement.
- `voice/`: Voice resource scripts.
- `world/`: Admin commands for the time and weather.

## crates

- `larp-core/src/`: Output policy.
- `larp-game/src/`: Title formats and build-specific data.
- `larp-game/src/hooks.rs`: Per-build hook definitions.
- `larp-game/src/mips.rs`: Streamed texture functions.
- `larp-loader/src/`: Native image runtime.
- `larp-loader/src/console_insn.rs`: Console instruction support.
- `larp-loader/src/crash.rs`: Fault attribution.
- `larp-loader/src/relocate.rs`: Static data relocation.
- `larp-loader/src/windows.rs`: Windows module loading and binding.
- `larp-mod-api/include/`: C interface header.
- `larp-mod-api/natives/`: Native metadata: catalog.tsv, natives.json and ours.json.
- `larp-mod-api/natives/reference/`: Generated reference by namespace.
- `larp-mod-api/src/lib.rs`: Mod ABI and Rust helpers.
- `larp-mod-api/src/catalog.rs`: Registered native metadata.
- `larp-mod-api/src/menu.rs`: Immediate-mode menu.
- `larp-mod-api/src/natives.rs`: Native hash constants.
- `larp-mod-api/src/script.rs`: Typed native calls.
- `larp-net/examples/`: Update signing example.
- `larp-net/src/lib.rs`: Network exports, shared build and tests.
- `larp-net/src/client.rs`: Connection tasks, state view and history.
- `larp-net/src/meet.rs`: Introducer and connection coordination.
- `larp-net/src/list.rs`, `larp-net/src/list/icon.rs`: The server list: heartbeats, the list, server icons.
- `larp-net/src/ping.rs`: The F8 browser's ping: a QUIC handshake, closed before any hello.
- `larp-net/src/proto.rs`: Message schema and datagram codecs.
- `larp-net/src/server.rs`: Admission, zones, authority and relaying.
- `larp-net/tests/`: Network simulations and timing tests.
- `larp-net/tests/support/`: Test relay.
- `larp-pe/src/`: Image and import library analysis.
- `larp-tracy/src/`: Profiling instrumentation.
- `sixm-egui/src/`: In-frame graphical interface.
- `sixm-egui/src/hook.rs`: Swap-chain presentation integration.
- `sixm-egui/src/paint.rs`: Triangle rendering into the game frame.
- `sixm-egui/tests/`: Frame generation tests.
- `sixm-nui-host/examples/`: Composition smoke checks.
- `sixm-nui-host/src/lib.rs`: Composition runtime and DLL interface.
- `sixm-nui-host/src/host.rs`: Browser hosting.
- `sixm-nui-host/src/jquery-3.6.0.min.js`: Vendored browser library.
- `sixm-nui-host/tests/`: Embedded browser smoke tests.
- `sixm-script/src/lib.rs`: Resource runtime.
- `sixm-script/src/fivem/`: Compatibility layer.
- `sixm-script/src/fivem/prelude.luau`: Script compatibility prelude.
- `sixm-script/tests/`: Script integration tests.
- `solo-gpu/src/`: Standalone panel rendering.
- `solo-hle/src/`: Standalone Windows input.

## mods

- `larp-freemode/src/`: Free roam without story missions.
- `sixm-host/src/`: Script update bridge.
- `sixm-host/src/runtime/`: Runtime guards and world support.
- `sixm-host/src/runtime/mods.rs`: DLL lifecycle and mod API dispatch.
- `sixm-host/tools/`: Bridge check, install and launch helpers.
- `sixm/examples/`: Single-window probe.

## mods/sixm/src

- `lib.rs`: Lifecycle, tick dispatch and commands.
- `anim.rs`: Animation clip synchronisation.
- `carinput.rs`: Vehicle control input.
- `car_tune.rs`: `car.tune`: the power, top speed and grip of the car you drive. Power and top speed (road cars and motorbikes only) are put on while you drive and taken off when you leave it; grip (road cars only) is not tyre grip but a per-frame correction of the car's path (the slide trim), with one pure function per rule.
- `combat.rs`: Combat and shared world events.
- `console.rs`: In-game console logic.
- `console_ui/`: HTML console assets.
- `crash_place.rs`: Crash location reports.
- `crashfix.rs`: Title fault guards.
- `direct_car.rs`: Vehicle creation queue.
- `directory/`: The F8 browser page, menu kit, rebinding assets and tests.
- `drive.rs`: Driver controls for remote cars.
- `fatal.rs`: Opt-in terminal fault reports.
- `fivem.rs`: Compatibility script queries.
- `game_input.rs`: Game input capture.
- `keys.rs`: Local binding storage and handling.
- `map_numbers.rs`: `map.numbers`: numbers as icons on the game's own map, fewer the further it is zoomed out.
- `map_zoom.rs`: How far the game's big map is zoomed.
- `menu.rs`: Welcome and server browser logic.
- `model_swap.rs`: Remote character model transitions.
- `native_guards.rs`: Build-specific native guards.
- `net.rs`: Network tick, joining and local state sampling.
- `npcs.rs`: Shared ambient population.
- `nui.rs`: Browser resource lifetimes and focus.
- `objects.rs`: Shared object lifecycle.
- `outfit.rs`: Clothing synchronisation.
- `barber.rs` keeps visible hair and facial hair in large outfit updates.
- `outfit_queue.rs`: Queued clothing application.
- `pool.rs`: Local character pool reads.
- `pose.rs`: Remote body poses.
- `puppets.rs`: Remote character creation and updates.
- `race.rs`: The game's race checkpoints and map markers for races.
- `radio.rs`: Radio playback synchronisation.
- `resources.rs`: Client resource execution.
- `ride.rs`: Passenger entry.
- `sdl_pad.rs`: Controller state through SDL.
- `game_interaction.rs`: The game's own interactions on a person (its world prompt), with a mod's words.
- `game_prompt.rs`: The game's own button prompts with a mod's words.
- `list_menu.rs`: The game's own list menu with a mod's words (lent labels in the game's text table) and the `listmenu` test command.
- `script_markers.rs`: The game's script markers (race checkpoints) and the `marker` test command.
- `takeoff.rs`: Airborne movement and send timing.
- `testdata/`: Recorded driving trace fixture.
- `tp.rs`: Teleport staging and visible state.
- `ui.rs`: egui frame coordination.
- `ui/`: Console, settings and panel views.
- `ui/browser.rs`: The classic (egui) browser and name prompt.
- `update.rs`: Client update scheduling and installation.
- `update_server.rs`: Changing to the build a server asks for, and staying on it.
- `vehicle_lights.rs`: Vehicle indicators, lights, horn and sirens.
- `vehicle_looks.rs`: Vehicle appearance replication.
- `voice.rs`: Nearby voice and audio devices.
- `walk.rs`: On-foot interpolation.
- `world.rs`: Character and vehicle game operations.

## examples

- `fivem_port/`: Compare three versions of a resource.
- `fivem_port/original/`: Source Lua example.
- `fivem_port/quick_port/`: Compatibility port.
- `fivem_port/full_port/`: Native resource port.
- `native_mod/`: Separate Rust example package.
- `native_mod/src/`: Native mod and menu implementation.
- `nui_demo/`: Browser resource demo.
- `nui_demo/ui/`: Demo page and scripts.
- `nui_mod_menu/`: Browser-backed mod menu.
- `nui_mod_menu/ui/`: Menu page and scripts.
- `sixm_bridge/`: Resource event bridge.
