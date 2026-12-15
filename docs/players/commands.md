# SixM commands

Press **T** and start with a slash for chat. In **F9** type the command
without a slash or prefix. For example, `/players` asks the server; `players`
shows your client's view. In a runner console that routes mod commands,
use `mod sixm players`. Square brackets below mean optional; replace words
like `id` with a value. See [playing](playing.md) for the keys.

In the chat, **Tab** completes the command you're typing, a player
by name (inserting `#id` for `/tp`, `/move`, `/w`, `/whisper` and `/msg`), a command's own values (`/weather r` gives `/weather
rain`), and the command after `/help`; press it again for the next match. `/help tp` says how a command is typed and what each of its
values means.

## Chat

Anyone can use these with the corresponding [stock resources](../../apps/sixm-server/resources)
running, except the **admin** rows. A server can add, remove or replace
resources. SixM handles settings, rebinds and teleport before asking
scripts; running client scripts get the next chance, then the server.

| Chat command | Arguments | Effect |
|---|---|---|
| `/help` | `[command]` | Show chat controls and every command you can use; with a command, how to type it and what its values mean. Admins see the admin commands too. |
| `/clear` | none | Clear local chat lines, not the server log. |
| `/me` | `action` | Send an action to everyone. |
| `/l` | `text` | Speak within 40 m in your zone. |
| `/near` | `text` | Same as `/l`. |
| `/w` | `#id text` | Whisper through the server. A single-word name also works. |
| `/whisper` | `#id text` | Same as `/w`. |
| `/msg` | `#id text` | Same as `/w`. |
| `/r` | `text` | Reply to your last whisper partner, including someone you wrote to. |
| `/say` | `text` | **Admin:** broadcast as the server. |
| `/time` | `21:30`, `freeze`, `run`, or nothing | **Admin:** set, stop or restart the clock for everyone, or show it. |
| `/weather` | a name and optionally `now`, `cycle`, `none`, or nothing | **Admin:** change the weather for everyone, or show it. `cycle` lets it change by itself. |
| `/tag` | optional `#id` first, then `on`, `off`, `text word`, `colour name` or `#rrggbb`, `bold on`/`off`, `reset`, `brackets on`/`off`/`default`, or nothing | **Admin:** your own tag before your name in chat and on your nameplate, as `[Admin] Ann`: show or hide it, change its word, colour or bold, or go back to the server's tag (`[admin_tag]` in server.toml). With `#id` first, another admin's (`/tag #5 colour green`); they are told. `brackets` is for every admin's tag at once; `default` goes back to server.toml's. Kept for next time. |
| `/ban` | `#id [reason]` | **Admin:** remove a non-admin and refuse their current key, and their Fluxer account where the server requires Fluxer. |
| `/whitelist` | `[on/off/add/remove/refused/after number]` | **Admin:** manage invitations privately. |
| `/bans` | `[after number]` | **Admin:** private list of bans. |
| `/unban` | `number` | **Admin:** remove a ban by its list number. |
| `/kick` | `#id [reason]` | **Admin:** disconnect a non-admin. F3 Admin asks for confirmation; chat acts immediately. |
| `/announce` | `message` | **Admin:** send a public chat notice labelled "An admin" (1-160 characters). |
| `/players` | none | List names and IDs across zones; nonzero zones are marked. |
| `/roster` | none | Toggle the session player list. |
| `/goto` | `#id` | **Admin:** visit a non-admin in main Free Roam. |
| `/bring` | `#id` | **Admin:** invite a non-admin over. Use only on trusted hosts: scripts can accept for you. |
| `/god` | `[on/off]` | **Admin:** god mode for yourself: your character can't be hurt. `/god` alone switches it; chat says whether it is on. It goes off when you leave or stop being an admin. |
| `/acceptbring` | `#id code` | Accept the exact invitation in chat. Travel on foot or as a solo driver. |
| `/zone` | `[#id] [number]` | **Admin:** show your zone or move yourself or a player by number (0–999). Main is 0; 1 is reserved for story players, who cannot switch to other zones here. |
| `/tp` | nothing, `#id`, `name`, `@p` or `@r` | Nothing: go to your waypoint on the pause map (see [map marker and meeting friends](#map-marker-and-meeting-friends)). Otherwise teleport near a visible player: `@p` is the nearest, `@r` anyone. A server can turn either off. |
| `/tp` | `who to` | **Admin:** request moves without consent. Both values must be explicit: `#id`, `@p` (nearest, possibly yourself), `@r` (random other player), `@a` (group, first only) or `@s` (you, second only). Examples: `/tp #2 #4`, `/tp @a @s`. Names and `/tp player #5` remain visits. Admins aren't moved unless you add `--force` (`/tp @a @s --force`); both must be alive in main free roam. A moved player in a car gets out first. |
| `/move` | `who to` | **Admin:** the same as `/tp who to`, which runs it. |
| `/tpwp` | none | Older games: travel to your marker. New games: use `/tp`. |
| `/meet` | `[#id, go or off]` | Invite everyone in free roam, or one player, to your marker; accept or decline. |
| `/blips` | `[on/off/status]` | Toggle, set or check local player radar markers. |
| `/race` | `[join, leave, list or status]`; admins also `new, edit, cp, undo, car, time, weather, save, delete, start, end` | Join a car race, or define one. See [races](#races). |
| `/weapon` | `[kind or name]` | List kinds, list a kind (`/weapon tools`) or choose by name or unique fragment (`/weapon fishing-rod`). All of them are in F3 under Weapons. Admins by default. Alive, on foot, in free roam. Wait three seconds between requests. |
| `/car` | `[model]` | Request a shared car. Default `tulip` or use a nonzero hex model hash (up to 16 digits). One per player; wait three seconds between requests (admins don't wait). |
| `/fix` | none | Repair the car you drive. Stop first. Admins only, unless the host opens it to everyone. |
| `/flip` | none | Turn your overturned car upright. Same rule as `/fix`; nobody may stand right beside it. |
| `/dv` | none | Remove your `/car` vehicle. |
| `/ped` | `[reset]` | Open or close the F3 main menu: Vehicles, Characters, pages of other resources, players nearby, settings and controls. Every row is a button. **Find by name** in Vehicles and Characters narrows the list letter by letter; pick a name to use it or pin it for this session (up to eight cars and eight characters). Browser menus also offer larger text. Ping is yours, not each player’s. A request is not a confirmed spawn; `reset` restores your character model. |
| `/settings` | none | Open SixM settings. |
| `/rebinds` | none | Open the controls page. |
| `/voice` | none | Open voice settings. |
| `/voicerange` | `whisper`, `normal` or `shout` | Change speaking range. |
| `/voicemap` | `[on/off/status]` | Show or hide the voice range map: who is around you, inside your range, and talking. Also F11. Needs the browser UI. |
| `/voicelist` | `[on/off/status]` | Turn the talking list off or on for this session (on by default): who you hear talking, top right, newest on top, up to six with the rest waiting their turn. Needs the browser UI. |
| `/bug` | `description` | Save a report on the server (first 300 bytes, one per 20 seconds; admins don't wait); see [privacy](privacy.md). |
| `/bugs` | none | **Admin:** print up to ten latest reports in the server console, not in chat. |

## F9: everyday use

The [SixM console](../../mods/sixm/src/lib.rs) is local. None of its
built-ins needs a server admin role. Commands that use a session, resource,
game character or runner feature need it available. Server rules still
apply, including permissions on commands sent through `execute`.

| Console command | Arguments | Effect |
|---|---|---|
| `help` | none | Short built-in list, not this full reference. |
| `rules` | none | Show SixM's basic rules. |
| `name` | `[new name]` | Show or save the name for next connection. `name unnamed` reopens setup; close F9. |
| `menu` | `[open/close/classic/enter/switch]` | Toggle browser, open or close it, open classic view, choose the highlighted entry or confirm its mode switch. |
| `site` | `[url]` | Show or set the server list source. Use a trusted HTTPS list. |
| `servers` | none | Fetch or show the numbered list. |
| `join` | `number` or `host:port fingerprint` | Join by list number or with a trusted 64-hex-digit server fingerprint. |
| `connect` | `invite` or `host[:port]` | Connect directly. |
| `autojoin` | `[on/off]` | Show or change whether to rejoin at startup. |
| `discord` | `on` or `off` | Shows SixM on your Discord profile, or stops. On unless you turn it off. |
| `disconnect` | none | Leave and clear the remembered server. |
| `story` | `[on/off]` | Check mode, switch to story (on) or free roam (off). Switching loads your last save. |
| `save` | `[new/own/keep]` | Check which save free roam uses. The next time free roam loads, `new` starts it afresh and `own` starts it from a copy of your story. `keep` undoes either before then. |
| `players` | none | Show your session and visible players, including round trips when measured. |
| `peoplestate` | none | Show the game's counts of people and of requests that wait, for a report about invisible players. |
| `pause` | `[status/trace]` | Show whether the world keeps running behind the pause menu, the game's pause tokens and clock, or the last calls for a pause token (`trace`), for reports about pausing. |
| `ping` | `[id]` or `all` | Request round trips, default all. See `players`. |
| `tp` | `#id` or `name` | Move near another visible player. |
| `skycam` | `[on/off/test/sound/clear/stop]` | Show or change the sky camera: a teleport of 150 m or more, or a switch from one server to another, shows the view rising into the sky, crossing over and dropping back onto you, with the game's own switch sounds. A teleport under 1 km only goes partway up, and is quicker. Only a server's admin can turn it off (saved, and only for when they are an admin): their long teleports then hold the view still and cut to them at the other end. `test` shows it where you stand; `sound name` plays one of the switch's sounds (`In`, `Out`, `Hit_1`, `Hit_2`, `Camera_Move`, `close_range`); `clear` turns every screen effect off; `stop` gives the game's camera back at once. |
| `killcam` | `[on/off/test]` | Show or change the killer camera: when another player kills you, the view turns to them, head and shoulders with their nameplate, for about 4 s and before you respawn. On unless you turn it off (saved). `test` shows the nearest player. |
| `ride` | none | Ask to enter another player's vehicle as a passenger. |
| `settings` | none | Open settings. |
| `rebinds` | none | Open bindings. |
| `bind` | `[action key]` | List bindings or save a keyboard change. See [action IDs](playing.md). |
| `ui` | `size [percent]` | Check or change the egui scale (50–250%). |
| `nameplates` | `[perf]` | Say whether other players' names are shown and how far. `perf` says what they cost over the last 5 seconds: milliseconds a frame, and calls into the game. |
| `voice` | `[status/on/off/diag]`, `hotmic [on/off]`, or `mute id`, `unmute id` | Needs voice resource. Check devices, enable/disable, run a 30-second server diagnostic or mute/unmute a player locally. `hotmic` lets you talk without holding a key (without `on` or `off` it switches over): off by default and saved. Nearby players hear you when you speak, also while a menu is open; it pauses while the game isn't in front. The HOT MIC mark on screen changes to SENDING while your voice goes out. |
| `console` | `[open/close]` | Show status and recent lines, open or close F9. |
| `execute` | `command arguments…` | Run a slash command, e.g. `execute players`. |
| `update` | `[check/now]` | Show build and status, check for updates or explicitly request installation. |
| `reports` | `[on/off]` or `fatal on/off` | Check or change ordinary crash sharing. Fatal metadata is a separate opt-in while connected; see [privacy](privacy.md). |
| `report` | none | Request a manual flight recorder upload to the current server, even with automatic reports off. Not a crash toggle. |

## F9: world and diagnostics

For testing, not required to play. Use a private test session with the
host's permission. These commands are available to any client under the
same rules as above. Some change the world or run code. Don't paste
commands you don't understand.

| Console command | Arguments | Effect |
|---|---|---|
| `objects` | none | Inspect shared objects and their IDs. |
| `slowtime` | none | Show whether the game's menus, scripts, the focus ability and the camera (as when you die) are kept from slowing time (on a server only) and how often they have been, for reports about slow motion. |
| `crashcam` | none | Show whether a car crash's crash camera is kept off (on a server only) and for how many frames it has been, for reports about the camera. |
| `fxtrace` | `start` or `stop` | For developers: records which of the game's functions are called, and with what, until `stop` (or for 3 minutes), to a file in sixm's folder. The game may run slower meanwhile. |
| `share` | `[model [metres]]` | Request a shared vehicle, normally 6 m ahead. |
| `drop` | `object-id` | Ask to remove a shared object; only its owner may. |
| `vehicles` | none | Inspect parked vehicle handling. |
| `paint` | `[#player]` or `@object` | Read vehicle paint slots if supported. Defaults to your current vehicle. |
| `npcs` | none | Report shared population state. |
| `peds` | none | Inspect pedestrian handling. |
| `riders` | none | Inspect NPC riders. |
| `boats` | none | Show boat diagnostics. |
| `fight` | `falls on`, `falls off`, `react on`, `react off`, `pair on` or `pair off` | `falls`: whether a blow from another player can knock you over (on at first). The others are for tests: how reactions to a hit end, and labels for a two-player fight check. |
| `fights` | none | Show combat state. |
| `damage` | none | Show damage diagnostics. |
| `spawnpoint` | `[here/clear]` | Set your respawn point here; clear to respawn where you die. |
| `outfit` | `[numeric-player-id]` | Inspect clothing data, not change clothes. |
| `blips` | none | Report player and race marker state, not toggle it. |
| `blipstyle` | `<style>[:<sprite>] ...`, `clear`, `remove <handle> ...`, `list [n]`, `dump <handle>` | For testing: make blips of a style (a name or `0x` hash, with a sprite after a colon) ahead of you, or list the game's blips nearest you with their style and sprite. |
| `listmenu` | `<row> \| <row> ...`, `hl <n>`, `close` | For testing: the game's own list menu with these rows (up to 12) in mid-screen; `hl` moves its highlight (from 0). |
| `notice` | `<big\|toast\|tip\|card\|banner> <title> [\| line]` | For testing: post one of the game's own HUD notices. |
| `marker` | `<0\|1\|2\|3\|5> [<offset><type>=<value> ...]`, `clear`, `models` | For testing: make one of the game's script markers 8 m ahead (kind 2 is the race checkpoint, kind 0 one of the game's marker models; see `docs/dev/races.md`), remove those made, or list the marker models. A vector field takes `x,y,z`, `here` or `here+dx,dy,dz`. |
| `resources` | none | Inspect client resources. |
| `fivem` | none | Report compatibility layer status. |
| `eval` | `resource code` | Evaluate code in a running client resource. |
| `nui` | `[status/release]` or `press resource route [json]` | Check browser UI, release focus or invoke a resource's UI callback. |
| `puppets` | `[on/off]` | Inspect or enable/disable the local copies of other players. Off removes the copies. |
| `things` | none, or `watch <seconds>` | Show what your own character carries, uses and which hat it last lost. `watch` shows changes for up to 60 seconds. For testing; nothing is shared. |
| `held` | none, `on`, `off`, `inspect`, or `try <model> [bone]` | Test of items in the hand that other players see. Off at first; switch it while disconnected, and the server needs `--held` too. `inspect` describes what you hold, `try` puts an object in your own hand for 20 seconds. |
| `clips` | `[on/off]` | Report or switch animation clip handling. |
| `anim` | `play <dict> <clip> [flags] [ms <duration>] [move]`, `stop [blend]`, `clear`, `state` or `keys` | Test clips on your own character: `play` starts a clip by its names (flags in hex, default `4000`; `ms` ends it after that time, `move` lets walking end it), `stop` ends it, `clear` ends every task of your character, `state` reports what plays and `keys` lists the clip keys your character plays now. |
| `poses` | `[on/off]` | Report or switch pose handling. |
| `npctasks` | `[on/off]` | Switch NPC copy walking tasks; no argument enables. |
| `npcbare` | `[on/off]` | Switch NPC creation-only mode; no argument enables. |
| `clearing` | `[on/off]` | Switch clearing of local people and cars; no argument enables. |
| `directcars` | `[on/off/test]` | Inspect or switch queued vehicle creation; test requests a car. |
| `loopback` | `off` or `on [rtt-ms [offset-m [auto]]]` | Simulate a local copy as player 99. Bare command enables (300 ms, 25 m). |
| `fakelook` | `[hex,hex,…]` | Override loopback clothing items; omit to clear. |
| `cargain` | `[gain]` | Set vehicle copy gain; bare command sets 2. |
| `cardebug` | `[ticks]` | Log a fast vehicle copy for a number of ticks (150 if omitted). |
| `flightlog` | `[on/off]` | Switch flight logging; no argument enables. |
| `record` | `label` or `stop` | Record movement to a local CSV or finish recording. Reusing a label overwrites the file. |

## F9: local entities

Any client. Here `id` refers to the local `list`, **not** a player or
shared object ID. Console model values are hexadecimal hashes or `player`
for the current character model. A queued request doesn't guarantee a spawn.

| Console command | Arguments | Effect |
|---|---|---|
| `model` | none | Show your character model hash or fallback. |
| `spawn` | `[model [metres]]` | Queue a pedestrian (default your model, 3 m ahead). |
| `clone` | none | Request a copy of your character. |
| `walker` | `[metres]` | Queue a pedestrian ahead (default 3 m) to walk 15 m farther. |
| `car` | `[model [metres]]` | Queue a local vehicle (default 6 m ahead), unlike chat `/car`. |
| `cars` | `[radius]` | Sample nearby vehicle model hashes (default 30 m). |
| `find` | `[radius]` | Take a nearby pedestrian into the local list (default 10 m). |
| `list` | none | Show tracked local entities; remove stale entries. |
| `walk` | `id here`, `id ahead metres` or `id x y z`, then optional `speed` | Send a tracked character to that spot. Default speed 1. |
| `stop` | `id` | Stop a tracked character. |
| `obey` | `id` | Ask a tracked character to follow tasks. |
| `flags` | `[count]` | List enabled character config flags within the first 800 or specified count. |
| `health` | `id [hp]` | Read or set health. |
| `del` | `id` or `all` | Request deletion of one or all tracked entities. |
| `delete` | `id` or `all` | Same as `del`. |

## Races

Admins define races once and the server keeps them. Anyone can then run one: one race at a time per
server, in free roam. The server keeps the time and decides who finished where.

**Running a race.** Each race's start is on the map ("Race: airport"). Go there and the panel says
"Press E to start it". Pressing E opens the race and tells everyone in chat; they have 60 seconds to type
`/race join` (or press E at the start). Then a five-second count begins by itself, once everyone is in
their car (it waits up to 20 seconds more for anyone still getting there, and no one else can join
then); whoever opened it can
`/race start` to skip the wait.

When you join:

- You race in the race's own copy of the world: players who are not in it, the traffic, parked cars and
  planes are gone until you leave. Nobody can shoot, punch or blow up a racer or a race car: a race is
  won by driving. Cars still bump.
- The time and weather are the race's own, for you only.
- The race's car appears for you on the grid behind the start line and you are put in the driver's
  seat with the engine running; joined from further away, you are first moved to the grid. It stays still until GO, and you stay in it until you
  finish.
- Stuck, crashed, or missed a checkpoint? Get out of the car. You are put back at the last
  checkpoint you passed (or the start), in your car, fully repaired and facing the next one. Your
  time keeps running. If the car is wrecked beyond repair, a new one appears there for you.
- The server watches every racer: one who jumps somewhere no car could drive in the time, or is out of
  the race's car (or in another one) for 3 seconds, is sent back to their last checkpoint the same
  way, and a checkpoint reached out of the race's car does not count.
- Everyone starts from the same spot: the other racers' cars are ghosts you drive through until
  10 seconds after GO, and turn solid once you are apart.

Drive through each checkpoint in turn: the next one stands as a pink beam with its distance, and all of
them are on your map. The panel on the right shows your time, checkpoints, the distance to the next one and the
standings. Finishes are announced as they happen, then the results in chat. The others get two minutes
after the winner. At the end, or if you `/race leave`, you are back in the shared world and the car goes.

`/race list` names the races, `/race status` says what is on, and `/race end` (whoever opened it, or an
admin) calls it off.

**Defining a race (admins).**

1. `/race new airport` starts a race called airport (up to 24 letters, digits, - or _).
2. `/race cp` where you stand sets the start line. Drive the route and `/race cp` at each checkpoint
   (at least 20 m apart, up to 63). E does the same as `/race cp` (so does D-pad left on an Xbox pad;
   SixM cannot read a PlayStation pad yet), so you can mark the route without stopping; a panel on the
   right shows the race and its checkpoints so far.
   `/race undo` takes the last one back; `/race cp x y z` places one by coordinates.
3. `/race car tulip` (or a model hash), `/race time 21:30` and `/race weather rain` set the car, time
   and weather. The defaults are the tulip, 12:00 and clear. Weathers: sunny, clear, clouds, overcast,
   fog, drizzle, rain, thunder, hurricane. `/race ghost on` makes it a ghost race: the cars pass through
   each other the whole way (off by default: they collide from 10 seconds after GO). `/race organizer`
   puts the race's organizer where you stand, facing the start line; `/race organizer start` puts them
   back beside it (6 m to the right of the start line as the race sets off).
4. `/race save` keeps it, and its start appears on everyone's map. Up to 16 races. Saving ends the
   definition: E goes back to the game until the next `/race new` or `/race edit`.

`/race edit airport` changes a saved race (then `/race save` again) and `/race delete airport` removes it.
Tracks saved by the first version of races are races too, with the defaults.

## Map marker and meeting friends

Set a marker on the pause map first (**A** on a controller), in free roam.

- `/tp` on its own takes you there. If you drive, your car comes along, as
  with `/tp <name>`. (On older games use `/tpwp`.)
- `/meet` invites everyone in free roam to your marker, `/meet #2` only player 2.
- Invited? `/meet go` takes you there, `/meet off` declines. An invitation ends
  after five minutes. Nobody is moved without accepting.
- `/meet off` also takes your own invitations back.

All of it is in **F3 → Map marker** too. If the place can't be reached safely,
you are brought back. A host can turn this off.
