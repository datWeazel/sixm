# server.toml

[Set up a server](../../apps/sixm-server/HOSTING.md) · [Console](admin.md) · [Updates](updates.md)

Edit the file in the working folder, then restart. A matching command-line flag wins.
Use `--config other.toml` to select a different file; it must exist. Unknown keys
stop startup. Put top-level settings **before** `[list]`, `[fluxer]`, `[console]`, `[admin_tag]`, `[convars]`, `[convars_players]` and `[discord]`.

Defaults below mean **key omitted**. The [template](../../apps/sixm-server/server.toml)
written by `sixm-server init` makes three important choices: home, **32** players
and its own placeholder name. With no arguments, an interactive first start
without a file asks for visibility and name, then writes the setup.

## Top level

| Key | Type | Default | Allowed values and effect | Example value |
| --- | --- | --- | --- | --- |
| `who` | string | unset unless listing is enabled | `"home"` for local discovery, `"friends"` or `"private"` (the same) for invites without a public listing, `"everyone"` for invites and listing. These control discovery and reach, not a player allowlist. | `"friends"` |
| `open_port` | boolean | true | true/false: ask the router for a mapping in friends or everyone mode without a public override. False does not turn off introductions. | `false` |
| `introduce` | boolean | false | true/false: act as an introducer for other servers. Leave off for normal hosting. | `false` |
| `bind` | string | all IPv4 interfaces, UDP 30120 | Local address or resolvable host, optional port 0–65535 (0 lets the system choose). Without a public override a busy nonzero port can move up by at most nine. | `"localhost:30120"` |
| `max_players` | integer | 64 | Nonnegative, fits the host's unsigned pointer size and TOML integer (0 admits nobody). Use 1–1024 for the supplied list. | `32` |
| `same_build` | boolean | true, or false when `min_build` is set | true: only games on this server's build get in; a game on another build, newer or older, changes to it by itself and joins again. False lets other builds in by the two settings below. See [updates](updates.md). | `false` |
| `min_build` | integer | server BUILD | 0–4294967295, capped at this server's build. Zero disables the build check only. Setting it turns `same_build` off unless that is set too. | `0` |
| `old_builds` | string | `"warn"` | `"warn"` privately or `"refuse"` clients below the minimum or without a build. Says nothing while `same_build` is on. See [updates](updates.md). | `"refuse"` |
| `welcome` | string | empty | Private stock chat greeting at join. | `"Welcome, {name}!"` |
| `name_filter` | boolean | false | Enable additional whole-word refusals from `names.txt`. | `true` |
| `first_join` | boolean | false | true/false: require unique saved character names across both modes. | `true` |
| `stream_player_kib` | integer | 512 | KiB per second for [resource downloads](stream-files.md) to one player, at least 1. | `1024` |
| `stream_server_kib` | integer | 4096 | KiB per second for resource downloads to all players together, at least 1. Keep it well below your spare upload. | `2048` |
| `time` | string | `"12:00"` | Initial clock, hour 0–23 and minute 0–59 separated by a colon. | `"18:30"` |
| `minute_ms` | integer | 2000 | 0–4294967295 real milliseconds per game minute; 0 freezes time. | `3000` |
| `weather` | string | cycle | Blank or `"cycle"` for shared changes; `"none"` for local weather. Otherwise a name or `0x` hex value up to FFFFFFFF. Names are hashed, not checked against a list. | `"rain"` |
| `ambient` | boolean | true | true/false: game pedestrians and traffic. With `false`, parked cars already there are cleared too, and in free roam the games share none of their own people, traffic and parked cars. | `false` |
| `empty_world` | boolean | false | Free Roam for a custom gamemode. Skips installing default resources and hides built-in map icons for clients that support it. `[empty_world_parts]` turns single parts off. See [Empty world](#empty-world-for-custom-gamemodes). | `true` |
| `empty_world_parts` | table | every part on | With `empty_world`: each part (`hide_cash`, `hide_map_icons`, `hide_map_tabs`, `hide_story_feeds`, `block_weapon_wheel`, `block_phone`, `block_shops`, `unlimited_stamina`, `disable_focus`, `unlock_doors`, `block_atms`, `block_rentals`, `block_car_storage`) is on unless set to `false`. See [Turning parts off](#turning-parts-off). | `{ block_weapon_wheel = false }` |
| `hide_cash` | boolean | false | true/false: hide the game's own cash and bank (BuckMe) on the HUD and the map on any server, empty world or not (`--hide-cash`), so an economy of your own shows one money number. An older game still shows them. Inside an empty world the `hide_cash` part does the same. | `true` |
| `nameplates` | boolean | true | true/false: other players' names, with their health and armour bars, over their heads (`--no-nameplates`). With `false` no game that knows the setting draws them, admins' too; an older game still shows them. Tags in chat lines and a resource's own labels stay. A player's own setting in Settings still hides them where the server shows them. Cosmetic only, not a privacy setting: names still reach every game (player list, chat), and positions too. | `false` |
| `cops` | boolean | true | true/false: the game's own police cars and officers on the streets in free roam (`--no-cops`). With `false` every game that knows the setting stops the game making them, and takes away the game's police near it, with any car only they sit in (the `COP` group, the game's scripts' police and any a resource places included; players are never touched, and people shared from another player's game are left to that game). Where the game puts a guard straight back (a prison's guard posts), the guard is calmed instead: he stays at his post but leaves players alone, so the post isn't refilled. At most 40 police go a minute, nearest first; past that, police within 100 m of the player are calmed the same way; one already fighting within 100 m is calmed at once, whatever the budget (at most 64 calmed at once, 8 a sweep; calming never counts as a removal). Calmed guards are not put back as they were: when police are allowed again, or the game leaves the server, they are swapped for fresh ones the game makes (at the same 40 a minute). An older game keeps them. For servers whose police are players. Wanted levels are separate (`wanted`). | `false` |
| `wanted` | boolean | true | true/false: free roam wanted levels and police (`--no-wanted` turns them off). Players in one shared car share their stars. Never during races. With `false`, or with games and servers from before wanted levels, the police never come. Runtime changes (`wanted on`/`off`, `max_wanted` and per-zone overrides) apply only to updated games; older games ignore them and keep police on or off as negotiated at join (with up to 6 stars when on). | `false` |
| `compact_voice` | boolean | true | true/false: send games that decode Opus and agree to it only the Opus part of each voice frame, about a quarter of the voice bytes (`--no-compact-voice` turns it off). With `false`, or with games and servers from before it, wideband games get each frame whole (8 kHz and Opus), as before. Games without Opus get the 8 kHz part either way. | `false` |
| `traffic` | number | 0.6 | Free roam traffic cap, 0 to 1 (`--traffic`). | `0.5` |
| `idle_heartbeat` | boolean | true | true/false: a player standing still (body and place unchanged) is passed on 4-5 times a second instead of about 20; the first change goes at once. A player standing in the game's idle animation, or sitting in a car, gets every other pose (aiming, shooting and the like at once), and a sitting player's state goes as a still one's while car, seat and driver inputs stay the same. Saves about a fifth of the server's upload with a few players standing about. `false` (or `--no-idle-heartbeat`) passes on every update, as before. Needs no client update; takes effect on restart. | `false` |
| `anticheat` | boolean or string | false | `false`/`"off"`, `"log"`, or `true`/`"on"`/`"kick"` (`--anticheat [off\|log\|kick]`). `"log"` records one structured `ev=anticheat` line per trigger (`action=would_kick`) and near-miss (`action=near_miss`, over half the threshold) using player IDs only (no names or IPs), with damage, hits, HP/armour lost, ping, and state gap, without kicking or announcing. `true`/`"kick"` also kicks detected non-admins and announces in chat when the `chat` resource is loaded. Admins and hits cancelled by server-side `on("impact")` (passive mode, safe zones) bypass the check; custom resources using client `ped.set({invincible = true})` or combat `health.set` should call server-side `anticheat.exempt` / `anticheat.note_heal`. | `"log"` |
| `people` | number | 1.0 | Free roam pedestrian cap, 0 to 1 (`--people`). Both caps need updated clients and servers. `ambient = false` overrides them. | `0.8` |
| `max_wanted` | integer | 6 | 0–6: highest wanted level allowed when `wanted` is true (`--max-wanted`). Applies only to updated games; older games ignore it and keep up to 6 stars whenever wanted is on. | `3` |
| `resources` | string | `"resources"` | Resource directory path. A missing folder means no resources, including chat. | `"resources"` |
| `update_resources` | boolean | true | true/false: a newer build updates the default resources it ships, except files you changed ([Updating a server](updates.md#the-default-resources)). false: it only adds missing files, as before. | `false` |
| `optional` | list of strings | `[]` | Optional resources the build carries but no server gets by default. The only one is `"online"`, FasterMP's own game mode (jobs, wallet, garage, levels): listed, it is written to `resources/online/` and kept up to date; not listed, it never starts ([Optional game mode](#optional-game-mode)). Any other name stops the server with an error. | `["online"]` |
| `key` | string | `"sixm-server.key"` | Server identity file path, created if missing. Keep it private and stable. | `"sixm-server.key"` |

**`bind` to one home-network address** (like `"192.168.1.5:30120"`): games on the same PC no
longer find the server when they join it by its internet address. It answers the search only at
that address, and a join by address alone trusts only an answer from `127.0.0.1` or `::1`, so
the join goes out through the router, which often can't lead it back in. Join it from the list,
by invite code, or at the address it's bound to instead. The default bind, all interfaces,
isn't affected.

## Empty world for custom gamemodes

Set `empty_world = true` at the top level. Use the usual `resources/` folder or
point `resources` to an empty folder when enabling this on an existing server.
Init and startup skip installing or updating bundled defaults in this mode.
Resources already in the selected folder still load under the usual rules,
and an explicitly configured optional resource still works.
The `ambient`, `traffic`, `people` and `wanted` settings work as usual.

Clients that support this mode must join in Free Roam. Free Roam ends the
story's scripts after startup. On the supported title build FasterMP also hides
the game's map icon records and their blips while connected. This mode also
blocks the stock shop interaction script. The map keeps
its Map tab and hides Jason & Lucia, Brief and Progress. BuckMe and cash are
hidden on the map and gameplay HUD. The stock phone and weapon wheel controls
are blocked, and selected story notification feeds are hidden. Focus is disabled
and stamina is unlimited by default. Resources can set their own stamina drain.

Loaded registered doors default to unlocked where the title exposes its door
physics. An empty-world server resource can set a per-door lock with
`SixM.SetDoorLocked` or a synced open ratio with `SixM.SetDoorOpen`. Higher game script overrides still take priority.
Place [sixm-ipl](../../resources/sixm-ipl/README.md) in your server's resources
to choose which IPLs to remove.

Older clients
can still join under the server's build policy and use their usual map.

The game's own ATMs and scooter rentals are switched off, and the stock items
in car trunks are emptied, so players can't get the game's money or items
outside your resources. A trunk's prompt and lid still work.

### Turning parts off

Each part of an empty world is on unless you set it to `false` in an
`[empty_world_parts]` table. `empty_world = true` without the table is every
part, as before. A part set to `false` leaves that part as the game has it.
Joining in Free Roam and skipping the bundled defaults always come with
`empty_world`. A misspelt part stops the server with an error.

```toml
empty_world = true

[empty_world_parts]
block_weapon_wheel = false
hide_map_icons = false
hide_map_tabs = false
```

| Part | What it does while on |
| --- | --- |
| `hide_cash` | Hides the game's cash and bank (BuckMe) on the HUD and the map. |
| `hide_map_icons` | Hides the game's map icon records and their blips. Resources' map marks show either way. |
| `hide_map_tabs` | Hides the map's Jason & Lucia, Brief and Progress tabs. |
| `hide_story_feeds` | Hides selected story notification feeds. |
| `block_weapon_wheel` | Blocks the weapon wheel control. Off, the wheel shows the weapons the player has. |
| `block_phone` | Blocks the stock phone control. |
| `block_shops` | Blocks the stock shop interaction script. |
| `unlimited_stamina` | Stamina never runs out and its HUD bar is hidden. Resources can set a drain with `SetStaminaDrainMultiplier`. Off, stamina is the game's own and that setting does nothing. |
| `disable_focus` | Turns off focus (the player's special ability) and hides its HUD bar. |
| `unlock_doors` | Registered doors default to unlocked. Off, only doors a resource set with `SixM.SetDoorLocked` or `SixM.SetDoorOpen` change. |
| `block_atms` | Switches off the game's own ATMs (its world system `ATMs`). Back on when the part is off or the player leaves. |
| `block_rentals` | Switches off the game's scooter rentals (world system `Rentals`), which spend the game's cash. |
| `block_car_storage` | Empties the stock trunk loot (weapons, bags) of each car in the player's game. The trunk prompt and lid stay. The game keeps an emptied car empty when the part is turned off. |

Games from before these parts treat every part as on. The server log's
world line names the parts that are off.

The `--empty-world` flag takes precedence over `SIXM_EMPTY_WORLD` (`1`/`true` to
enable it, `0`/`false` to disable it). The environment variable takes precedence
over the TOML setting. These choices also apply to `sixm-server init`.

## Listing

The optional `[list]` table defaults to the values below. Use the short spelling
inside the table: for example, write `story = true`, not `list.story = true`.
Text limits here are those of the [included list](../../apps/sixm-list/lib/listing.js),
not TOML limits. It trims text, removes control characters and cuts lengths in
UTF-16 units.

| Key | Type | Default | Allowed values and effect | Example value |
| --- | --- | --- | --- | --- |
| `list.enabled` | boolean | false | true/false: legacy switch. True implies everyone when no explicit visibility is set. Prefer `who`. | `false` |
| `list.site` | string | built-in public list | List site URL for a listed start; blank uses the built-in list. | `"https://example.com"` |
| `list.name` | string | `"a sixm server"` | Nonempty listing title, cut to 48. | `"example.com"` |
| `list.description` | string | `""` | Optional text, cut to 300. | `"Free roam"` |
| `list.icon` | string | unset (initials) | A PNG file, relative to the working folder, that the list keeps for the server, to show instead of its initials in the F8 browser. Square, 128×128 recommended, at most 256×256 pixels and 16 KiB. Checked at start; a file that doesn't pass is named in the log with the reason (`icon icon.png: 300×200, and an icon is square; listed without an icon`) and the server is listed with its initials. Blank means unset. Same as `--icon`. See [Server icon](#server-icon). | `"icon.png"` |
| `list.tags` | string array | `[]` | Commas split tags too. The list lowercases and keeps up to eight nonempty tags of up to 20 each. Allow room for automatic mode and first-join tags. | `["casual", "au"]` |
| `list.public` | string | unset; list uses heartbeat source | External host with optional port. Host: 1–253 ASCII letters, digits, dots, hyphens or colons. Listed port 1–65535; omitted or 0 uses listening port. Blank means unset. | `"example.com:30120"` |
| `list.story` | boolean | false | true/false: separate listings and counts for free roam and story (zone 1). This changes the listing, not the chat resource's zone logic. | `true` |

### Server icon

`list.icon` gives the server a picture, to show on the list and in the F8
browser in place of the tile with its initials.

**Where it shows.** The F8 browser draws it on the server's tile, in the
list, Popular and Recently played. It shows the initials first and swaps the
icon in once the game has fetched it from the list (once a session, in the
background). The list site doesn't draw it yet: there the server keeps its
initials.

**Make it 128×128 pixels.** The F8 browser's server tiles are at most 44 pixels
wide, in a square with rounded corners (32 pixels in the list rows). 128
pixels stays sharp on large and high-DPI screens, where the page is scaled
up. 64×64 is the least that looks right.

| | |
| --- | --- |
| Format | PNG, still (no animated PNG) |
| Shape | square: the same width and height |
| Size | **128×128** recommended; from 1×1 up to 256×256 is taken |
| File | at most **16 KiB** (16,384 bytes) |
| Background | fill the whole square: transparent parts show the page behind |
| Corners | keep text and logos away from the edges: the corners are rounded off |

A logo with a few flat colours at 128×128 is usually 2–10 KiB. A photo or a
gradient often isn't. To get under 16 KiB, export an 8-bit (palette, up to
256 colours) PNG, or run it through a PNG optimiser such as pngquant or
oxipng. Larger pictures are not shrunk for you: a file over 256×256 or
16 KiB, or one that isn't square, is refused at start. The log says why,
for example `icon icon.png: 300×200, and an icon is square; listed without
an icon`, and the server is listed with its initials.

The server sends only the icon's hash with its heartbeat. When the list hasn't got the
picture yet, it asks, and the server sends it once (`icon: sent to the list`
in the log). Change the file and restart to change the icon. Maintainers can
hide an icon on the public list, in which case the server shows its initials
again. Older lists and games show the initials and ignore the setting, and so
does the Classic F8 browser.

`--list` alone overrides file visibility with everyone. An explicit `--who`
other than everyone turns listing off. A file setting for `list.site` isn't
applied when starting unlisted: set visibility in the file and restart if
you want a custom list.

## Fluxer sign-in

The optional `[fluxer]` table. With `required = false` the server neither asks for nor uses a pass. A server needs no Fluxer secret: it checks the
pass a signed-in player's game sends against the server list's key, built into
sixm. A `secret` key in this table stops startup. See
[Fluxer sign-in](../../apps/sixm-server/HOSTING.md#fluxer-sign-in).

| Key | Type | Default | Allowed values and effect | Example value |
| --- | --- | --- | --- | --- |
| `fluxer.required` | boolean | false | true/false: let in only players signed in with Fluxer. Others are refused with a reason that starts `Fluxer sign-in required:`, and the listing gets a `fluxer-required` tag. Players play under their Fluxer display name, or their username when that one is empty or blocked, not the name chosen in the game. Same as `--fluxer-required`. | `true` |
| `fluxer.trust` | string array | `[]` | Public keys of other signers (64 hex digits each) whose passes are taken too. The server list's passes are always taken. A signer can also vouch for your admins' accounts, so only add one you trust that far. Same as `--fluxer-trust`. | `["<64 hex digits>"]` |

[Settings reader](../../apps/sixm-server/src/config.rs) · [Startup defaults](../../apps/sixm-server/src/main.rs) · [Visibility](../../apps/sixm-server/src/reach.rs)

## Admin tags in chat

The optional `[admin_tag]` table: the tag an admin's chat lines and nameplate
show before their name, as `[Admin] Ann: hello`. It needs the
[chat](../../apps/sixm-server/resources/chat/server.luau) resource. Each admin
can change their own tag with `/tag` in chat (word, colour, bold, or hide it);
that is kept, and `/tag reset` goes back to these settings. A colour the server
can't read or a word that is empty or too long stops startup.

**When you upgrade:** tags are on by default, without this table. Every player
is then sent which players are admins, and sees it on their chat lines and on
their nameplates wherever they are, not only once they speak or come near.
To keep admins unmarked, add `[admin_tag]` with `enabled = false` before
starting the new server, or have each admin type `/tag off`.

| Key | Type | Default | Allowed values and effect | Example value |
| --- | --- | --- | --- | --- |
| `admin_tag.enabled` | boolean | true | true/false: admins' lines show a tag. With false there are none, and `/tag` says so. | `false` |
| `admin_tag.text` | string | `"Admin"` | The word in the tag, 1-16 characters on one line. | `"Dev"` |
| `admin_tag.color` | string | `"red"` | `red`, `orange`, `yellow`, `green`, `blue`, `purple`, `pink`, `white`, `grey`, or `"#rrggbb"`. | `"#3080ff"` |
| `admin_tag.brackets` | boolean | true | true: `[Admin]`. false: `Admin`. An admin's `/tag brackets on` or `off` changes it for every admin and is kept over this; `/tag brackets default` goes back to it. | `false` |
| `admin_tag.bold` | boolean | false | true: the tag is bold (the plain text overlay, without the browser helper, shows the colour only). | `true` |

## Settings for scripts (convars)

Two optional tables hold the settings your FiveM-style resources read with
`GetConvar`, `GetConvarInt`, `GetConvarFloat` and `GetConvarBool` (see the
[reference](../modding/reference.md)), so a setting needs no code edit. Each
key is a name and each value is text, a number or true/false, kept as text.
The tables are read at start: change them, then restart. In either table a name
that is empty, over 64 characters or has anything but letters, digits and
`_ . : -`, a value over 1 KiB, or more than 256 keys stops startup.

- `[convars]` is for **your server's scripts only**. Nothing in it is ever sent
  to a player's game, whatever its name: a script running in a player's game
  that asks for one of these names gets its own default. Put a database
  password, a webhook address or a key here, such as `mysql_connection_string`.
  Settings copied over from a FiveM `server.cfg` by name belong here.
- `[convars_players]` is for settings a player's game may read as well. **Every
  player's game is sent all of them** with each FiveM-style resource's files,
  whether or not that resource reads them, and a player can read what their
  game was sent. Put nothing private here. A name starting with `sv_` (any case)
  stops startup here, and so does a name that is in both tables: the message
  names the setting, never its value.

The server's scripts read both tables.

**When you upgrade:** without either table every `GetConvar` call gives the
script's own default, as before, and nothing else changes. A resource that
only runs here (its `resource.toml` and `.luau` scripts, not an `fxmanifest.lua`
one) has no `GetConvar`.

| Key | Type | Default | Allowed values and effect | Example value |
| --- | --- | --- | --- | --- |
| `convars` | table | empty | Names to text, number or true/false values, as above. Read by the server's scripts only; never sent to a player's game. | `mysql_connection_string = "mysql://user:password@localhost/db"` |
| `convars_players` | table | empty | Names to text, number or true/false values, as above. Read by the server's scripts and sent to every player's game. A name starting with `sv_`, or one also in `convars`, stops startup. | `shop_name = "Corner Store"` |

## The console's tools

The optional `[console]` table: who may use each family of the F9 console's
tools. Each is `"all"` (every player, the default: as before), `"admin"` (the
keys in `admins.txt`, as for `/kick`) or `"off"`. Everyday commands and reads
(`players`, `objects`, `report`, `nui status`, `ride`) always stay open.

The server refuses a closed `share` and `drop` itself, whatever the game
says, and nobody drops a car a server script made (`spawn_car`), whoever
drives it. The other families run in the player's own game, which refuses
them when the server says so: a changed game could still use them on its own
screen, but nothing of theirs reaches the server. A player made an admin
while playing gets the console's tools at their next join. Scripts read it
with `console_access(id)` on the server and `console_access()` on the client.

| Key | Type | Default | Allowed values and effect | Example value |
| --- | --- | --- | --- | --- |
| `console.cars` | string | `"all"` | `car`, `share`, `directcars`, `drop`. The server refuses `share` and `drop` itself. | `"admin"` |
| `console.people` | string | `"all"` | `spawn`, `clone`, `walker`, `find`, `walk`, `stop`, `obey`, `health`, `del`. | `"admin"` |
| `console.moves` | string | `"all"` | FasterMP's own `tp` (a resource's `/tp` keeps its own rules) and `spawnpoint`. | `"admin"` |
| `console.code` | string | `"all"` | `eval`, `execute`, `nui press`. | `"off"` |
| `console.tests` | string | `"all"` | `loopback`, `fakelook`, `marker`, `notice`. | `"admin"` |

## Discord

The optional `[discord]` table. Without it, a player's Discord shows SixM and
never your server. With your own Discord application, your client scripts can
show your server's name and their own words on the profiles of players here
([`discord.presence`](../modding/reference.md#client)). Make the application in
Discord's developer portal; its name is what profiles show, and its Rich
Presence art assets are the images scripts can name. Only players who turned
on **Let servers show their own status on Discord** (off by default) show it;
the others show SixM's words, or nothing if they turned Discord off. Older
games ignore it.

| Key | Type | Default | Allowed values and effect | Example value |
| --- | --- | --- | --- | --- |
| `discord.app` | string | unset | Your Discord application ID (digits). Anything else stops startup. | `"1374503052933075015"` |

## A welcome message and your own blocked names

`welcome` is one line of up to 160 characters, for example
`"Welcome, {name}! Join our Discord."`. Only the new player reads it, in the
chat, each time they join. `{name}` becomes their name. It needs the stock chat.

To block more names than FasterMP already does, make a file `names.txt` beside the
settings file with one word per line (letters and digits, what follows a `#` is
ignored), then set `name_filter = true`. A name with one of these words is
refused, and the player can choose another.

- Whole words only: `test` blocks `test` and `My_Test`, but not `contest`.
- Capitals, repeated letters and digits used as letters count as the same:
  `test` also blocks `T33ST`.
- If the filter is on and the file is missing or has a mistake, the server
  doesn't start and says why.

In the server window, `rules` shows what is on, and `rules reload` reads both
again without a restart. With a mistake in them, the old ones stay. Players who
are already here are not affected.

### Resource database
Optional [database] settings and limits: [database guide](../modding/database.md).

## Web requests from scripts ([network])

Without `[network]`, your server's scripts reach nothing on the network:
`http.request` and `PerformHttpRequest` fail with status 0, and `ws.connect`
with an error. With it, they reach only the hosts you list, for web requests
and WebSockets alike. Scripts in a player's game and resource pages
never get any network. For modders, the [network guide](../modding/network.md)
shows how scripts use it.

```toml
[network]
allow = ["discord.com"]

[network.resources]
panel = ["api.example.com"]
bridge = ["127.0.0.1:4000"]
```

- `allow` is for every resource.
- A host under `[network.resources]` is only for the resources that list it.
- A resource may reach both: all of `allow` plus its own. Nothing needs to be
  written twice. Here `panel` reaches `discord.com` and `api.example.com`,
  `bridge` reaches `discord.com` and `127.0.0.1:4000`, and every other
  resource only `discord.com`.
- The same host and port in `allow` and under `[network.resources]` stops
  startup, and the message names it.
- The name under `[network.resources]` is the resource's folder name. A name
  no resource has is not an error: check the spelling if a resource is
  refused.

**An entry is a host and a port.** Write the port, or a scheme that gives it:

| Entry | Frees |
| --- | --- |
| `discord.com` | `discord.com`, port 443 |
| `api.example.com:8443` | that port only |
| `https://api.example.com` or `wss://api.example.com` | port 443 (for both https and wss) |
| `http://192.168.1.5` or `ws://192.168.1.5` | port 80 (for both http and ws) |
| `127.0.0.1:4000`, `localhost:4000`, `[::1]:4000` | that address and port |

The scheme only gives the port: `https://api.example.com` also lets a script
open `wss://api.example.com`. Only `http`, `https`, `ws` and `wss` are taken;
another scheme stops startup. Names are compared in lowercase.

**Public hosts are always encrypted.** A script reaches a host on the internet
only with `https://` or `wss://`, and its certificate must be valid. An
unencrypted entry for a public host, such as `http://example.com`, stops
startup. Each `https://` request and `wss://` socket does a full TLS
handshake: the server keeps no session tickets, because a host chooses their
size and they would stay in memory outside `queued_bytes`. Unencrypted `http://` and `ws://` work only to your own machine and
local network, and only to addresses you list word for word.

**Your own machine and network need their address.** `localhost`, `127.0.0.1`
and private addresses (`192.168.x.x`, `10.x.x.x`, `fd00::...`) are reached only
when an entry names that address and its port. A public name that leads to a
private address is refused: a script can't reach into your network through a
name. A name is looked up once per request, and only the addresses checked are
connected to. `localhost` and `127.0.0.1` are different entries.

**No paths, no wildcards.** An entry such as `https://example.com/panel/` stops
startup, and `*.example.com` is not taken. To let different resources reach
different services, give each service its own port or host name. For example,
behind a reverse proxy on this machine, with services on 3001, 3002 and 3003:

```toml
[network]
allow = ["127.0.0.1:3003"]          # every resource

[network.resources]
panel = ["127.0.0.1:3001"]          # only panel
bridge = ["127.0.0.1:3002"]         # only bridge
```

Redirects to the same origin (scheme, host and port) are followed, at most 5,
and each one is checked like the first request. A script only follows a
redirect to another origin when it asks for that (`redirect = "follow"`), and
then the `Authorization` and `Cookie` headers stay behind. A redirect from a
public host to a local or private address is always refused, so a host you
allow can't steer a request to the services you listed for direct use. A WebSocket never follows a redirect: it fails instead.

**WebSockets** (`ws.connect`) take only text messages. A binary message
closes the socket (code 1003), and so does one larger than `message_bytes`
(1009). The server pings a socket after 20 seconds of quiet and gives it up
after 60 seconds without any answer. A script that is slow to read doesn't
lose messages: the server stops reading from that socket until the script
catches up. Stopping or restarting a resource closes its sockets.

The server window says once when a resource first connects to a host, and
once when a host is refused for a resource, with the reason. Once means once
while the server runs: restarting the resource doesn't say it again.

Limits, each for one resource unless it says otherwise. A request over one
fails with status 0, a socket with an error. The whole server has at most 128
requests and 64 WebSockets open at once.

Local and private addresses have rates of their own (`local_per_second`,
`local_messages_per_second`). They are your own services, such as a game core
next to the server, and may be asked far more often than a host on the
internet, which a script that runs away must not flood. The
[network guide](../modding/network.md#your-own-service) has measured numbers.

| Key | Type | Default | Allowed values and effect | Example value |
| --- | --- | --- | --- | --- |
| `network.allow` | list | empty | Entries every resource may reach, as above. | `["discord.com"]` |
| `network.resources` | table | empty | `[network.resources]`: a resource name to the entries only it may reach. | `bridge = ["127.0.0.1:4000"]` |
| `network.open` | number | 16 | 1 to 128. Requests one resource may have open at once: requests a second × the seconds one takes. Each counts 1112 KiB of `queued_bytes` while it is open. More than that wait in line for a free connection, in call order, within `timeout_ms` from the call; at most 256 of a resource are under way or waiting. All resources together have 128 open, given in the order they are asked for. | `8` |
| `network.per_second` | number | 10 | 1 to 5000. Requests one resource may start in a second to hosts that are not local or private. | `5` |
| `network.local_per_second` | number | 1000 | 1 to 5000. Requests one resource may start in a second to local and private addresses. | `2000` |
| `network.request_bytes` | number | 1048576 (1 MiB) | 1024 to 67108864. The most a request may send: address, headers and body. For a WebSocket, its opening: address and headers. The headers alone are at most 64 KiB, whatever this is. | `65536` |
| `network.response_bytes` | number | 4194304 (4 MiB) | 1024 to 67108864. The most of a reply's body taken; a larger one fails. | `1048576` |
| `network.timeout_ms` | number | 30000 | 1000 to 300000. The longest one request may take, all of it: finding the host, connecting, redirects and the reply. For a WebSocket, the longest opening it may take. | `10000` |
| `network.sockets` | number | 4 | 1 to 16. WebSockets one resource may have open at once. | `2` |
| `network.message_bytes` | number | 65536 (64 KiB) | 1024 to 16777216. The most one WebSocket message may hold, sent or received. A larger one to send is refused; a larger one received closes the socket. | `1048576` |
| `network.messages_per_second` | number | 50 | 1 to 20000. WebSocket messages one resource may send in a second to hosts that are not local or private, all those sockets together. | `20` |
| `network.local_messages_per_second` | number | 10000 | 1 to 20000. WebSocket messages one resource may send in a second to local and private addresses, all those sockets together. | `20000` |
| `network.send_queue` | number | 1024 | 1 to 1024. Messages waiting to go out on one WebSocket: what a script sends in one go has to fit. When it is full, `send` returns `false`. | `256` |
| `network.queued_bytes` | number | 33554432 (32 MiB) | 65536 to 1073741824. The bytes one resource may have in memory for the network, each counted for as long as it is in use. An open request: 1112 KiB for its connection (what the HTTP and TLS code may buffer at the limits the server sets) until the connection is gone, and its headers and body until the reply's head is in. A WebSocket, from `ws.connect` until it has closed: 384 KiB + the larger of 448 KiB and 7 × `message_bytes` + 202 KiB (1034 KiB by default), for its connection and the messages being read and written. Replies (headers and body) and messages not yet handed to its scripts, and messages not yet sent, at their size and 64 bytes each. A request that waits in line for a free connection: its headers, body and 8 KiB; all that wait may take what `queued_bytes` has beyond the least below (about 6 MiB with the defaults; with exactly the least, no request can wait and one over `open` is refused), and on the whole server what `server_queued_bytes` has beyond its least. When it is full, replies and messages wait to be read (the other side waits), and a new request, WebSocket or `send` is refused. Must be at least `open` × 1112 KiB + `sockets` × the WebSocket's count + `response_bytes` + 200 KiB, so a reply always fits in the end: about 25.6 MiB with the defaults. These counts are upper limits: a test measures them against the allocator, and an idle WebSocket really takes about 20 KiB. The start says the number when it is too small. | `67108864` |
| `network.server_queued_bytes` | number | 268435456 (256 MiB) | 65536 to 4294967296. The same for all resources together. Must be at least `response_bytes` more than `queued_bytes`, and than the same sum for the server's 128 requests and 64 WebSockets: about 211.8 MiB with the defaults. The `response_bytes` are set aside for the one reply that may be copied at a time while it is read. | `536870912` |

The settings are read at start: change them, then restart.

## Optional game mode

Add `optional = ["online"]` at the top level of `server.toml` and restart for
[FasterMP's public game mode](../../apps/sixm-server/optional/online/README.md).
A release already contains it. No copying is required. Before enabling it on
an older server, follow the migration steps there and disable overlapping
resources. Existing host folders are not removed or disabled automatically.

The default is `optional = []`. Init never installs the mode. A listed server
writes it to `resources/online/` at startup, even when enabled on the same build.
Edited files stay in place; updates are offered in `resources/.new/online/`.
The optional update record and backup are separate in `resources/.optional/`.
With `update_resources = false` only missing files are added. Remove the entry
and restart to leave the folder and data untouched and disable the reserved
name, including manual starts and refresh.
