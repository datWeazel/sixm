# SixM 192

A big one: smoother fights and cars, voice you can follow, a launcher for every runner, and a lot more for server owners and script makers. Fifteen people built it.

## 🥊 Fights
- **Other players' bodies move evenly, and their punches should show.** Bodies used to freeze now and then because their skeletons had no reserve (about 20% of the time in our tests, now under 1%). Their swings are now drawn from their own skeleton. We saw this with test players, not yet between two real people, so please tell us if punches still don't show.
- **A player you punch no longer locks up on your screen.** After a hit, their body used to stand frozen or stay on the ground and stop following them. Now it is given back to them as soon as they stand, and a body left lying while its player is up is replaced after two seconds.

## 🎙️ Voice
- **See who you hear.** A list top right shows who is talking near you and how far away they are, newest on top. `/voicelist off` hides it.
- **Voice range map on F11:** who is around you and who is inside your voice range.
- **Radios and calls:** scripts can put players in voice channels.

## 🏁 Races
- **Into the car straight from the organizer**, and a move that fails is tried again.
- **Race cars are set down on the ground** before they are held, so they don't drop or sink.
- **No street life in a race's world**, nobody shoots a racer, and only racers stay in it.
- **Far-off race cars keep up:** they are carried along while the game doesn't move them.
- **A car refused for lack of room makes room** instead of not appearing.

## 🧭 Getting around
- **Sky camera** for teleports and server switches, with the game's own switch sounds.
- **Nearby players and their map markers show sooner** after you join.
- **Other players' cars and bikes no longer keep teleporting.** A copy the game wouldn't move now glides along its owner's path, the put-back distance grows with speed, and riders aren't knocked off on your screen (only their own fall takes them off). Measured with a bike at 600 ms ping: 47 put-backs in 2 minutes down to 1, and about 1 m off instead of 28-43 m.
- **Big vehicles spawn beside you, on the ground:** jets no longer sink or appear inside you.

## 🏷️ Names and menus
- **Nameplates are no longer experimental.** They're drawn from pictures made once, so they cost much less, and a long admin tag never hides a name.
- **The server browser closes when you join** and comes back if the join fails. It also has a link to our Fluxer.
- **Barber shops work in free roam**, and other players see your new cut and beard.
- **Keys you type in a SixM box stay there**: they no longer move your character or reach other menus.

## 🚀 Launcher
- **One launcher for every runner.** It finds VODKA, LarpCity and its forks, ReVIctory, MiniXS, Darner and others, and installs SixM where that runner looks. Double-click `launcher.bat` for the new window. Runners that can't load mods (CNF, Gimzzy) are named plainly.
- **Mac and Wine:** SixM falls back to plain UDP when the system refuses its network settings.

## 🖥️ For hosts
- **`/god`** for admins, which only says "on" or "off" once the game really did it.
- **Admin moves are faster and bigger**, `--force` moves other admins too, and players on 191 and 192 land apart.
- **Admins don't wait between chat commands**, and admin tags show in chat and on nameplates.
- **Player IDs in chat** by names (a setting, off by default).
- **About 26% less upload** for the server: smaller skeleton and position packets.
- **Safer:** a bad car position from one player can no longer lock everyone out of a server. The join limit per address works behind a playit.gg tunnel again, private and Docker addresses aren't counted, and a server list address can't hide its real host.
- **SixAdmin:** JSON output for players and resources, and a guide for running a local server with it.
- **Native mods under VODKA:** put them in a `sixm-mods` folder, in subfolders if you like. A folder that can't be read completely unloads nothing.
- **Update your server for this one:** the voice list, race fixes, `/god` and the moves come with the server.

## 📜 For script makers
- **Your character:** `anim.play`, `anim.stop` and `anim.playing`; health, revive and holding the automatic respawn; events when a player dies or respawns.
- **Cars:** `car.repair()`, `car.flip()` and `car.health()` for the car you drive. Calling repair every frame is safe: an undamaged car is left alone.
- **The map:** `map.marks` puts markers on the map for any resource.
- **Input:** `input.hide_pad("up", true)` keeps a gamepad button from the game, for example the phone on T and Up arrow.
- **Pages:** all resource pages share one browser view and load when used, so there is no fixed page limit any more.
- **Voice:** `voice.join` and `voice.leave`.
- **Test bots** can send script events (`--event`, `--args`, `--event-every`).
- **Coding agents:** `AGENTS.md` explains our day-to-day workflow to contributors and their agents.

## 🧪 What we couldn't check
This release passed all our automatic tests, but some of it has not been played by two real people yet:

- Seeing a real player's punches, and punching a real player (also one on 191) and their body getting up again.
- The barber shops seen from both sides, and the new voice list with real voices.
- Two real players riding cars or bikes together with the new glide.
- Jets and other big vehicles spawning from a car, and the launcher's PLAY button.
- The launcher on VODKA and ReVIctory.
- Dropped and thrown items are in this build but **switched off** until the last two problems with them are fixed.

If something here doesn't work for you, please tell us in bug reports.

## ⬆️ Please update
Players get 192 at the next start. Hosts should update too. If you play on VODKA or another runner, take the new ZIP or run the launcher once: the helper file `sixm_host.dll` changed too, and the in-game update only replaces `sixm.dll`.

## 💜 Thank you
**Andy-P4** (admin tools, nameplates, sky camera, server browser), **TideOPL** (six race fixes), **bell-jo** (voice channels, health, car tools, death events, test bots), **jayaye27** (shared page view, native mods folder), **RoxiiCz** (animations, map markers), **ajcorrea** (voice range map, talking list, input), **apkreader** (barber shops), **Spechen** (the server lock-out fix), **TeamViceM** (address and join-limit safety), **ElPistoleroDev** (`input.hide_pad`), and **mkcrw** (SixAdmin). Thanks as well to everyone who reported bugs and tested branches.

<!-- github only -->
## 🔗 Pull requests
- **Fights:** [#235](https://github.com/traidy2222/sixm/pull/235) [#263](https://github.com/traidy2222/sixm/pull/263)
- **Voice:** [#191](https://github.com/traidy2222/sixm/pull/191) [#264](https://github.com/traidy2222/sixm/pull/264) [#281](https://github.com/traidy2222/sixm/pull/281)
- **Races:** [#236](https://github.com/traidy2222/sixm/pull/236) [#244](https://github.com/traidy2222/sixm/pull/244) [#245](https://github.com/traidy2222/sixm/pull/245) [#250](https://github.com/traidy2222/sixm/pull/250) [#252](https://github.com/traidy2222/sixm/pull/252) [#253](https://github.com/traidy2222/sixm/pull/253)
- **Getting around:** [#234](https://github.com/traidy2222/sixm/pull/234) [#248](https://github.com/traidy2222/sixm/pull/248) [#265](https://github.com/traidy2222/sixm/pull/265) [#285](https://github.com/traidy2222/sixm/pull/285)
- **Names and menus:** [#239](https://github.com/traidy2222/sixm/pull/239) [#242](https://github.com/traidy2222/sixm/pull/242) [#251](https://github.com/traidy2222/sixm/pull/251) [#255](https://github.com/traidy2222/sixm/pull/255) [#262](https://github.com/traidy2222/sixm/pull/262) [#269](https://github.com/traidy2222/sixm/pull/269)
- **Launcher and platforms:** [#254](https://github.com/traidy2222/sixm/pull/254) [#267](https://github.com/traidy2222/sixm/pull/267) [#268](https://github.com/traidy2222/sixm/pull/268)
- **Hosts:** [#225](https://github.com/traidy2222/sixm/pull/225) [#256](https://github.com/traidy2222/sixm/pull/256) [#257](https://github.com/traidy2222/sixm/pull/257) [#259](https://github.com/traidy2222/sixm/pull/259) [#260](https://github.com/traidy2222/sixm/pull/260) [#261](https://github.com/traidy2222/sixm/pull/261) [#271](https://github.com/traidy2222/sixm/pull/271) [#280](https://github.com/traidy2222/sixm/pull/280) [#237](https://github.com/traidy2222/sixm/pull/237) [#240](https://github.com/traidy2222/sixm/pull/240)
- **Scripts:** [#231](https://github.com/traidy2222/sixm/pull/231) [#241](https://github.com/traidy2222/sixm/pull/241) [#249](https://github.com/traidy2222/sixm/pull/249) [#266](https://github.com/traidy2222/sixm/pull/266) [#270](https://github.com/traidy2222/sixm/pull/270) [#273](https://github.com/traidy2222/sixm/pull/273) [#274](https://github.com/traidy2222/sixm/pull/274) [#277](https://github.com/traidy2222/sixm/pull/277) [#275](https://github.com/traidy2222/sixm/pull/275)
- **Also:** [#160](https://github.com/traidy2222/sixm/pull/160) [#189](https://github.com/traidy2222/sixm/pull/189) [#226](https://github.com/traidy2222/sixm/pull/226) [#232](https://github.com/traidy2222/sixm/pull/232) [#272](https://github.com/traidy2222/sixm/pull/272) [#276](https://github.com/traidy2222/sixm/pull/276)

