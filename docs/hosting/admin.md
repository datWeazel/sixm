# Running the server

## Optional equipment

Set `access` in `resources/weapons/server.luau` to `admins` (default),
`everyone` or `nobody`. Run `restart weapons`. Clients refresh the F3 page
within 30 seconds; permissions are checked again for every request.
Keep the kind headers in `weapons.txt` and at least one named row. Remove
unwanted rows. Only verified IDs in their original kinds are allowed.
Lines starting with # are inactive. Menu, `/weapon` and script requests share
a three-second limit per recipient. No refill command is registered.
Update both server and client for the expanded list.
Stopping the resource ends polling; already issued items belong to the game.
This controls grants, **not** inventory or combat. The server sees a reported
held item, not where it came from. It cannot distinguish an independent
client change from an ordinary pickup, nor revoke it.

[Setup](../../apps/sixm-server/HOSTING.md) · [Settings](server-toml.md) · [Updates](updates.md)

Type these in the **server window**, without a slash. Use lower case and a
space before arguments. A player made admin gets restricted script commands,
not access to the server window. Use Ctrl+C to shut down; `stop` is for a resource.
`restart` on its own restarts the whole server, with an update if there is one;
`restart <name>` restarts one resource.

## Visibility and people

| Server command | Arguments | Result |
| --- | --- | --- |
| `help` | none | Short command reminder. |
| `who` | none, or `home`, `friends`, `everyone` (also `1`, `2`, `3` respectively). `private` is the same as `friends`: not on the public list | Show reach or change it immediately. Tries to save to the active config. Watch for “not saved”. |
| `invite` | none, or `address` | In friends or everyone mode, show joining instructions. The optional argument also shows a known external address. A configured public address appears even without it. Keep this off streams. |
| `introducing` | none | Show how many servers have signed in for introductions, or say the feature is off. |
| `players` | none | Count, IDs, names and shortened public keys. |
| `admin` | none or `list`; `add <player or fluxer:id>`; `remove <player, full public key or fluxer:id>` | Show admin count, file and online admins; grant to an online player or a Fluxer account; or revoke, including offline by key or account. |
| `admins` | same as `admin` | Alias for all three operations. |

### Machine-readable status

For a local supervisor, type `players --json` or `resources --json` in the
server window. After the usual time prefix, each reply is one JSON object
with `sixm_status` set to `1` and either a `players` or a `resources` array.
Player rows contain numeric `id`, `name` and the same short public `key`
shown by `players`. Resource rows contain `name`, `running`, `version` and
`kib` (Luau memory in KiB). Stopped resources have an empty version and
null memory. Ignore unknown fields. Neither command opens a network port.
Older builds may reply in plain text. Treat names as untrusted display
text and short keys as hints, never as proof of identity.

### Choosing an admin

Use `players` first. Match by numeric ID (with or without #), then by exact
name ignoring ASCII case. Prefer an ID: for example, `admin add #7`, then
`admin list` to check, and `admin remove #7` to revoke while still online.

The server reads `admins.txt` beside the settings file at startup: one full public
key per line, ignoring text from # onwards. The console updates the file.
If removal fails to save, it still takes effect until shutdown. A repeated
`--admin` launch option adds grants on every start; remove the corresponding
option too if revoking permanently.

### Admins by Fluxer account

A public key belongs to one PC: an admin on another PC isn't one, and anyone
using an admin's PC is. On a server that requires Fluxer (`fluxer.required`),
an admin can be a Fluxer account instead, which counts on whichever PC they
sign in. There, `admin add <player>` for a player signed in with Fluxer saves
their account as `fluxer:<id>` rather than their key. `admin add fluxer:<id>`
adds an account by its ID, for someone not in the server, and
`admin remove <player>` removes the player's key and account, whichever is
listed. A `fluxer:<id>` line counts only while the server requires Fluxer,
because only then does the server check the account. With Fluxer not
required, such lines are kept but give nobody admin.

## What the F3 menu shows

F3 is one main menu: Vehicles, Characters, pages of other resources, then
the player list, settings and controls. Which of the optional rows players
see is configured in the stock peds resource, in `server.luau` under
`visibility`. `cars` and `looks` are **Find by name** and the pins inside
Vehicles and Characters. Restart the resource after editing. Each of
`cars`, `looks`, `players`, `settings`, `controls` and `scale` accepts
`"all"` or `"admin"`. Omit a key to hide that shortcut. The role is sampled
when opening; a menu already open keeps its rows until closed.
This is **not access control**. It does not disable stock F3 choices,
commands, local settings, model replication or object handling. No extra
shared or admin action is granted. With no matching reply the stock menu
continues unchanged. Missing browser support removes the scale option.

### Shared controls stay at the server console

Install the complete matching peds resource. A newer build updates it
unless you changed it, and then puts the new version in `resources/.new/`
([default resources](updates.md#the-default-resources)). No F3 switch grants world
changes. Use the host console commands below; the chat admin role does
not expose the console. A future menu bridge needs a live connection
check at the point a change is applied. A player ID and admin key may
survive a reconnect. Never use a local menu receipt as that check.

## Restart and update

| Server command | Arguments | Result |
| --- | --- | --- |
| `restart` | none (in 30 seconds), `now`, seconds such as `90`, minutes such as `5m` (an hour at most), or `cancel` | Tell everyone, then stop cleanly and start again, on the latest release when it is a newer build. While the countdown runs, `restart now` skips the rest and `restart cancel` calls it off. |

Only the server window takes it: chat admins and **F3 → Admin** can't restart
the server, as they can't reach any other command here. Players get a private
message when the countdown starts and again at 10, 5 and 2 minutes and 60, 30, 10, 5, 3 and 1 seconds left;
their game reconnects by itself once the server is back. The server list
shows a `restarting` tag during the countdown and is told the server is gone
when it stops, as with Ctrl+C.

The update is looked for while the countdown runs. Nothing is replaced unless
the release key signed the newer build number and the program's hash, and
the downloaded program matches that hash and runs. Otherwise the server
restarts on the build it has, and says why. [Updating a server](updates.md#restart-from-the-console)
covers where the new program goes, Docker, and going back by hand.

A folder in `resources/` named `now`, `cancel` or a number keeps
`restart <that name>` for the resource.

## Kick, ban and announce

These work in the server window, and with a leading slash for admins in chat.
Admins don't wait between these, or between `/car`, `/bug`, `/fix`, `/flip`,
`/meet`, `/goto`, `/bring` and `/zone`; players still do. Everyone keeps the
limit on chat lines, the one-second limit on `/tp` and `/meet` requests, and
the three-second `/weapon` limit.

| Command | Arguments | Result |
| --- | --- | --- |
| `kick` | `#id [reason]` | Disconnect a player, who reads the reason. Admins can only be removed from the server window. |
| `ban` | `#id [reason]` or `fluxer:<id> [reason]` | Disconnect a player and refuse them from now on. Admins can only be banned from the server window. `fluxer:<id>` bans a Fluxer account, online or not, from the server window only. |
| `whitelist` | `[on/off/add/remove/refused/after number]` | Manage invitations privately. |
| `bans` | `[after number]` | Five bans at a time: number, name, Fluxer account if any, day, who and why. |
| `unban` | `number` | Lift a ban by its number in `bans`, not by player ID. |
| `announce` | `message` | A public message in everyone's chat, up to 160 characters. |

For example `kick #7 Please reconnect` and `announce Restart in ten minutes`.
Admins also have **F3 → Admin**, with a list of up to 99 players and a second
step that asks before anyone is removed. If a player reconnects in between,
choose them again. A kicked player may come back.
Ban by command only.

The commands are the [moderation](../../apps/sixm-server/resources/moderation/server.luau)
resource, which new servers have by default. On an older server, copy its folder
from a fresh `init`. `stop moderation` turns the
commands off; bans still hold.

A ban is for the player's key. On a server that requires Fluxer
(`fluxer.required`), it is also for the Fluxer account they signed in with, so
making a new key doesn't get them back in: the same account is refused on any
key. On a server that doesn't require Fluxer, the account isn't checked, so
somebody who makes a new key can join again. SixM doesn't use addresses or
hardware to recognise people. `unban` lifts the key and the account together.
Bans are kept in
`bans.json` beside the settings file. Keep it private, don't share it between
servers, and edit it only while the server is stopped. If the file can't be
read, the server says so at startup and in `bans`, leaves it as it is, and the
saved bans **don't** hold until you repair it. If a ban can't be saved, you are
told, and it holds until the restart. Don't go back to a server from before
account bans with a list that has one: it treats the whole file as unreadable,
so **none** of your bans hold, not only the account ones.

### Admin tags

Admins' chat lines and nameplates show a red `[Admin]` before their name, on
by default, so every player sees who is an admin. Change the server's tag, or
turn tags off, in [`[admin_tag]`](server-toml.md#admin-tags-in-chat).
Each admin can change their own in chat with `/tag`: `/tag text Dev`,
`/tag colour blue`, `/tag bold on`, `/tag off`, and `/tag reset` to go back to
the server's. Their choice is kept in `resources/chat/store.json`, by their key.
An admin can change another admin's the same way, with their number first:
`/tag #5 text Bot`. That admin is told who changed it, and the console logs it.
The tag also shows on their nameplate, before the name, for players whose
game has it (an older game shows the plain nameplate).
Brackets are the same for every admin: any admin's `/tag brackets off` (or
`on`) changes them all, and `/tag brackets default` goes back to server.toml's.

### Invitations

Open by default. Check who is online first: `whitelist on` invites **everyone
connected** and tells you how many it added. Admins always pass the invitation
check, but bans win even for admins. Stopping moderation stops commands only.
`whitelist off` opens the server without deleting invitations.

- `whitelist` shows five at a time. Follow the prompt, e.g. `whitelist 5`.
- `whitelist add #7` invites a connected player. Or use `whitelist add <full key>`
  in the server window. Append an optional short label to either.
- `whitelist refused` shows up to ten recent refusals since startup, one per
  key, at most one new entry every three seconds. If missing, try joining again
  later. Verify the person separately, since names are not proof. Use
  `whitelist add r1` with the current refusal number, not one from a prior run.
- `whitelist remove 2` removes invitation 2. Use kick separately to disconnect.

Keep `whitelist-enabled.json` (true or false) and `whitelist.json` (invitations)
private beside the settings. Back them up together. If enabled and the list is
missing or unreadable, or the switch is damaged, only admins get in. Restore
both while stopped and restart. Losing **both** looks like a fresh open server.

## Visiting and inviting

Use chat in main Free Roam with one admin and one non-admin, both alive.
An admin can visit with `/goto #3` or invite with `/bring #3`. Only the latest
invitation works, for 30 seconds, within the same connections and lives.
Host scripts can already move players and could accept on a player's behalf.
Passengers must exit; drivers must be alone. Old clients or missing updates
can prevent travel. Retry with a new invite. Normal teleport recovery applies.
Stop moderation to disable these commands and other moderation tools.

## World

| Server command | Arguments | Result |
| --- | --- | --- |
| `rules` | [reload] | Show greeting and name filter status, or reread both for future joins. |
| `world` | none | Clock, rate, weather hash or local mode, and ambient state. |
| `time` | `HH:MM` | Set the clock to 00:00–23:59, resetting seconds. |
| `weather` | none; `cycle`; or optional `instant` followed by a name, `0x` hash or `none` | Report the weather cycle, resume it, or stop it and request a fixed type or local weather. A normal change may wait for the current blend. Use `weather instant rain` for an immediate change. |
| `ambient` | `on` or `off` | Enable or disable game traffic and pedestrians. |
| `traffic` | `0` to `1` | Change the free roam traffic cap until restart, e.g. `traffic 0.5`. Existing cars stay until the game removes them. |
| `people` | `0` to `1` | Change the free roam pedestrian cap until restart. `world` shows both settings. `ambient off` overrides both. |
| `objects` | none | Show shared object IDs, kinds, models, owners and positions. |
| `remove` | decimal object ID | Remove the matching shared object, not a player. Check `objects` first. |

These changes don't rewrite the startup world settings.

Admins can do the same from inside the game with `/time 21:30`,
`/time freeze`, `/time run`, `/weather rain`, `/weather rain now` and
`/weather cycle`. The [world](../../apps/sixm-server/resources/world/server.luau)
resource adds them. It comes with every new server; on an older one, copy its
folder from a fresh `init`. The change is for everyone on the server.

## Fix and flip cars

`ACCESS` at the top of the `car-tools` resource's `server.luau` decides who may
use `/fix` and `/flip`: `"admin"` (default), `"all"` or `"off"`. Run
`restart car-tools` after a change. Each player can use one every five seconds; admins don't wait.
`ACCESS` covers only those two commands: a client resource the server runs can
call `car.repair()` and `car.flip()` for its player's own car whatever `ACCESS`
is, and without the five-second wait.

## God mode

An admin types `/god` in chat to switch god mode on or off for their own
character, or `/god on` and `/god off`. While it is on, their character can't
be hurt, by the world or by other players. Chat says whether it is on once
their game confirms it. Only admins can use it: the server checks, not the
game. It goes off when the admin leaves, when they are no longer an admin
(within a second of `admin remove`) and when the `god` resource stops. Stop
`god` to turn the command off for everyone. A game too old for it says to
update SixM.

## Resources

| Server command | Arguments | Result |
| --- | --- | --- |
| `db` | list, backup, restore, import, export | Local stdin only. See [database commands and precautions](../modding/database.md#local-owner-console-only). |
| `resources` | none | Show discovered resources and status; running entries include version and memory. |
| `refresh` | none | Scan and list names only. Does not reload scripts. |
| `start` | resource name | Start unless already running. |
| `restart` | resource name | Load again, or start if stopped. Without a name it restarts the server (above). |
| `ensure` | resource name | Same as restart, including reloading a running resource. |
| `stop` | resource name | Stop that resource and notify clients if it had client content. |

Other lines go to registered [resource commands](../players/commands.md)
as source 0, the console. Player-only actions may do nothing. The stock
restricted commands below also work for admins in chat with a leading slash.

| Restricted command | Arguments | Result |
| --- | --- | --- |
| `say` | message | [Chat](../../apps/sixm-server/resources/chat/server.luau) broadcasts a server announcement. |
| `bugs` | none | [Bug reports](../../apps/sixm-server/resources/bug/server.luau) prints up to ten latest reports in the server log, not a private chat reply. |

[Console dispatch](../../apps/sixm-server/src/main.rs) · [Resource dispatch](../../apps/sixm-server/src/resources.rs)

## Map markers and meetings

The `waypoint` resource comes with every new server; on an older one, copy its
folder from a fresh `init`. It gives `/tp` its meaning on your server (`/tp`
alone goes to your marker, `/tp <name>` to a player), and adds `/meet` and a
page in F3. Run `restart waypoint` after a change; open invitations end with it.

### Teleporting

Each kind of teleport can be on for everyone, for admins only, or off:

| Setting | Where | Values | What it allows |
| --- | --- | --- | --- |
| `travel` | `access` at the top of `resources/waypoint/server.luau` | `"all"` (default), `"admin"`, `"off"` | `/tp` alone, to your marker; accepting a `/meet` invitation |
| `share` | the same | `"all"` (default), `"admin"`, `"off"` | `/meet`, inviting others to your marker |
| `player` | the same | `"all"` (default), `"admin"`, `"off"` | `/tp <name or #id>`, `/tp @p`, `/tp @r` |
| `moves` | top of `resources/moderation/server.luau` | `"admin"` (default), `"off"` | admins moving other players: `/tp <who> <to>` and `@a` |

Set all four to `"off"`, then `restart waypoint` and `restart moderation`
to disable these commands. The server checks travel, sharing and forced
moves. `player` is a client command setting, not a server admission check;
older clients may ignore it. None of these switches controls admin visits
(`/goto`) or invitations via `/bring`.

Admin moves need two explicit values, each a `#id`, `@p` (nearest, possibly
you) or `@r` (random other player). Only the first may be `@a` (group);
only the second may be `@s` (you). For example, `/tp @a @s` requests moves
to you without asking for consent. A name, even two words, is a visit,
as is `/tp player #5`. Admins aren't moved by other
admins unless the command ends in `--force` (`/tp @a @s --force`,
`/tp #5 @s --force`), and both players must be alive in main free roam. A player on an older
SixM isn't moved. A moved player in a car gets out and goes on foot; the car
stays. A group goes on while the admin and the destination stay connected in
main free roam: it lands around where the destination was when it began, even
if they move (up to 500 m) in the meantime. A group takes up to 250 players,
16 every half second after a 1 s wait, in rings 5 m apart from 16 m out. The admin commands, `/time` and `/weather` included, show up
in an admin's chat suggestions, Tab and `/help`.

Only players in free roam in the main zone take part. A friend who accepts
gets the sender's number, name and the place. The server checks that the
numbers are valid, not that the place is a good one.
